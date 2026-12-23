//! Canale cifrato tra due dispositivi: Noise, con la libreria `snow`.
use crate::error::{Error, Result};
use crate::keys::{DeviceId, Key, Seed};
use serde::{Serialize, de::DeserializeOwned};
use snow::{HandshakeState, StatelessTransportState};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream};
use tokio::time::timeout;

pub(crate) trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}
pub(crate) type BoxIo = Box<dyn Io>;

/// IK: chi chiama conosce gia' la chiave dell'altro; chi risponde riconosce il
/// chiamante dal primo messaggio e, se non e' registrato, non risponde nulla.
const LINK: &str = "Noise_IK_25519_ChaChaPoly_BLAKE2s";
/// XXpsk3: i due non si conoscono ancora, ma condividono il segreto dell'invito.
const INVITE: &str = "Noise_XXpsk3_25519_ChaChaPoly_BLAKE2s";
const HANDSHAKE_TIME: Duration = Duration::from_secs(30);
const CHUNK: usize = 16 * 1024;
const MAX_MESSAGE: usize = 256 * 1024;

async fn write_frame<W: AsyncWrite + Unpin>(w: &mut W, b: &[u8]) -> Result<()> {
    let mut v = Vec::with_capacity(b.len() + 2);
    v.extend_from_slice(
        &u16::try_from(b.len())
            .map_err(|_| Error::Closed)?
            .to_be_bytes(),
    );
    v.extend_from_slice(b);
    w.write_all(&v).await?;
    w.flush().await?;
    Ok(())
}
async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> Result<Vec<u8>> {
    let mut l = [0u8; 2];
    r.read_exact(&mut l).await?;
    let mut v = vec![0; usize::from(u16::from_be_bytes(l))];
    r.read_exact(&mut v).await?;
    Ok(v)
}
async fn say(h: &mut HandshakeState, io: &mut BoxIo) -> Result<()> {
    let mut b = [0u8; 1024];
    let n = h.write_message(&[], &mut b)?;
    write_frame(io, &b[..n]).await
}
async fn hear(h: &mut HandshakeState, io: &mut BoxIo) -> Result<()> {
    let m = read_frame(io).await?;
    let mut b = [0u8; 1024];
    h.read_message(&m, &mut b)?;
    Ok(())
}
fn builder<'a>(pattern: &str, prologue: &'a [u8], me: &'a Seed) -> Result<snow::Builder<'a>> {
    Ok(snow::Builder::new(pattern.parse()?)
        .prologue(prologue)?
        .local_private_key(me.bytes())?)
}
async fn limited<T>(f: impl Future<Output = Result<T>>) -> Result<T> {
    timeout(HANDSHAKE_TIME, f)
        .await
        .map_err(|_| Error::Timeout("l'altro dispositivo non risponde"))?
}

pub(crate) async fn dial(
    mut io: BoxIo,
    network: &str,
    me: &Seed,
    peer: &DeviceId,
) -> Result<DuplexStream> {
    limited(async {
        let mut h = builder(LINK, network.as_bytes(), me)?
            .remote_public_key(&peer.0)?
            .build_initiator()?;
        say(&mut h, &mut io).await?;
        hear(&mut h, &mut io).await?;
        Ok(pump(io, h.into_stateless_transport_mode()?))
    })
    .await
}
/// Risponde solo se `allowed` dice di si': un estraneo non riceve nemmeno un byte.
pub(crate) async fn answer(
    mut io: BoxIo,
    network: &str,
    me: &Seed,
    allowed: impl Fn(&DeviceId) -> bool,
) -> Result<(DuplexStream, DeviceId)> {
    limited(async {
        let mut h = builder(LINK, network.as_bytes(), me)?.build_responder()?;
        hear(&mut h, &mut io).await?;
        let id = remote(&h)?;
        if !allowed(&id) {
            return Err(Error::Security("dispositivo non registrato"));
        }
        say(&mut h, &mut io).await?;
        Ok((pump(io, h.into_stateless_transport_mode()?), id))
    })
    .await
}
pub(crate) struct InviteChannel {
    pub io: DuplexStream,
    pub peer: Key,
    /// impronta unica di questo canale: diversa se qualcuno si mette in mezzo
    pub hash: Vec<u8>,
}
pub(crate) async fn invite(
    mut io: BoxIo,
    me: &Seed,
    psk: &[u8; 32],
    guest: bool,
) -> Result<InviteChannel> {
    limited(async {
        let b = builder(INVITE, b"straylight/1/invito", me)?.psk(3, psk)?;
        let mut h = if guest {
            b.build_initiator()?
        } else {
            b.build_responder()?
        };
        if guest {
            say(&mut h, &mut io).await?;
            hear(&mut h, &mut io).await?;
            say(&mut h, &mut io).await?;
        } else {
            hear(&mut h, &mut io).await?;
            say(&mut h, &mut io).await?;
            hear(&mut h, &mut io).await?;
        }
        let (peer, hash) = (remote(&h)?, h.get_handshake_hash().to_vec());
        Ok(InviteChannel {
            io: pump(io, h.into_stateless_transport_mode()?),
            peer,
            hash,
        })
    })
    .await
}
fn remote(h: &HandshakeState) -> Result<Key> {
    let k = h.get_remote_static().and_then(|k| k.try_into().ok());
    k.map(Key).ok_or(Error::Security("chiave mancante"))
}

/// Cifra e decifra in sottofondo. Finisce quando si chiude uno dei due lati.
fn pump(io: BoxIo, noise: StatelessTransportState) -> DuplexStream {
    let (app, inner) = tokio::io::duplex(4 * CHUNK);
    tokio::spawn(async move {
        let (mut plain_r, mut plain_w) = tokio::io::split(inner);
        let (mut net_r, mut net_w) = tokio::io::split(io);
        let out = async {
            let (mut p, mut c) = (vec![0; CHUNK], vec![0; CHUNK + 16]);
            for nonce in 0.. {
                let n = plain_r.read(&mut p).await?;
                if n == 0 {
                    net_w.shutdown().await?;
                    break;
                }
                let m = noise.write_message(nonce, &p[..n], &mut c)?;
                write_frame(&mut net_w, &c[..m]).await?;
            }
            Ok::<_, Error>(())
        };
        let inp = async {
            let mut p = vec![0; usize::from(u16::MAX)];
            for nonce in 0.. {
                let c = read_frame(&mut net_r).await?;
                let n = noise.read_message(nonce, &c, &mut p)?;
                plain_w.write_all(&p[..n]).await?;
            }
            Ok::<_, Error>(())
        };
        let r = tokio::select! { r = out => r, r = inp => r };
        tracing::debug!(?r, "canale chiuso");
    });
    app
}

pub(crate) async fn send<W: AsyncWrite + Unpin, T: Serialize>(w: &mut W, m: &T) -> Result<()> {
    let b = serde_json::to_vec(m)?;
    let len = u32::try_from(b.len()).map_err(|_| Error::Closed)?;
    w.write_all(&[&len.to_be_bytes()[..], &b].concat()).await?;
    w.flush().await?;
    Ok(())
}
pub(crate) async fn receive<R: AsyncRead + Unpin, T: DeserializeOwned>(r: &mut R) -> Result<T> {
    let n = r.read_u32().await? as usize;
    if n > MAX_MESSAGE {
        return Err(Error::Security("messaggio troppo grande"));
    }
    let mut v = vec![0; n];
    r.read_exact(&mut v).await?;
    Ok(serde_json::from_slice(&v)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wire() -> (BoxIo, BoxIo) {
        let (a, b) = tokio::io::duplex(1 << 16);
        (Box::new(a), Box::new(b))
    }
    #[tokio::test]
    async fn registered_devices_talk() {
        let (a, b) = (Seed::generate(), Seed::generate());
        let (x, y) = wire();
        let (pa, pb) = (a.x25519_public(), b.x25519_public());
        let (c, s) = tokio::join!(
            dial(x, "rete", &a, &pb),
            answer(y, "rete", &b, |k| *k == pa)
        );
        let (mut c, (mut s, who)) = (c.unwrap(), s.unwrap());
        assert_eq!(who, pa);
        let data = vec![7u8; 300_000];
        let d2 = data.clone();
        tokio::spawn(async move {
            c.write_all(&d2).await.unwrap();
            c.shutdown().await.unwrap();
            tokio::time::sleep(Duration::from_secs(1)).await;
        });
        let mut got = vec![];
        s.read_to_end(&mut got).await.unwrap();
        assert!(got == data);
    }
    #[tokio::test]
    async fn strangers_get_no_answer() {
        let (a, b) = (Seed::generate(), Seed::generate());
        let pb = b.x25519_public();
        // non registrato; rete sbagliata; chiave del servizio sbagliata
        for (net, key, allow) in [
            ("rete", pb, false),
            ("altra", pb, true),
            ("rete", a.x25519_public(), true),
        ] {
            let (mut x, y) = wire();
            let s = tokio::spawn({
                let b = b.clone();
                async move { answer(y, "rete", &b, |_| allow).await.map(|_| ()) }
            });
            let mut h = builder(LINK, net.as_bytes(), &a)
                .unwrap()
                .remote_public_key(&key.0)
                .unwrap()
                .build_initiator()
                .unwrap();
            say(&mut h, &mut x).await.unwrap();
            assert!(s.await.unwrap().is_err());
            let mut got = vec![];
            x.read_to_end(&mut got).await.unwrap();
            assert!(got.is_empty(), "risposta a un estraneo");
        }
    }
    #[tokio::test]
    async fn invite_needs_the_secret() {
        let (a, b) = (Seed::generate(), Seed::generate());
        let (x, y) = wire();
        let (g, o) = tokio::join!(
            invite(x, &a, &[1; 32], true),
            invite(y, &b, &[1; 32], false)
        );
        assert_eq!(g.unwrap().hash, o.unwrap().hash);
        let (x, y) = wire();
        let (_, o) = tokio::join!(
            invite(x, &a, &[1; 32], true),
            invite(y, &b, &[2; 32], false)
        );
        assert!(o.is_err());
    }
}
