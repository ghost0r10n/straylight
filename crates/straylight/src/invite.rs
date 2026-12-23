//! Inviti: un segreto da 16 byte da cui si ricava tutto il necessario.
//!
//! Il numero di controllo mostrato sui due schermi usa lo schema noto
//! "impegno, poi rivelazione" (come ZRTP e l'abbinamento Bluetooth): chi si
//! mettesse in mezzo avrebbe una possibilita' su un milione, senza poter provare
//! molte combinazioni.
use crate::address::News;
use crate::channel::{self, InviteChannel};
use crate::error::{Error, Result};
use crate::keys::{Key, Seed, Signed, from_code, random, to_code};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::time::timeout;
use zeroize::Zeroizing;

pub(crate) const VALID_FOR: Duration = Duration::from_secs(600);
const STEP: Duration = Duration::from_secs(60);

pub(crate) struct Secret(Zeroizing<[u8; 16]>);
impl Secret {
    pub fn generate() -> Self {
        Self(random())
    }
    pub fn code(&self) -> Zeroizing<String> {
        to_code(&*self.0)
    }
    pub fn parse(code: &str) -> Result<Self> {
        Ok(Self(from_code(code)?))
    }
    fn derive(&self, label: &str) -> Seed {
        let mut out = Zeroizing::new([0u8; 32]);
        Hkdf::<Sha256>::new(Some(b"straylight/1/invito"), &*self.0)
            .expand(label.as_bytes(), out.as_mut())
            .expect("32 byte sono sempre validi");
        Seed::from_bytes(*out)
    }
    pub fn onion(&self) -> Seed {
        self.derive("onion")
    }
    pub fn discovery(&self) -> Seed {
        self.derive("scoperta")
    }
    pub fn psk(&self) -> Seed {
        self.derive("psk")
    }
}

/// Cio' che il nuovo dispositivo dice di se'.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Hello {
    pub name: String,
    pub discovery: Key,
    pub sign: Key,
    pub address: Signed,
}
#[derive(Serialize, Deserialize)]
enum Step {
    Commit(Key),
    Nonce(Key),
    Reveal(Key, Hello),
}
#[derive(Serialize, Deserialize)]
pub(crate) enum Verdict {
    Welcome(Box<News>),
    Refused(String),
}
#[derive(Serialize, Deserialize)]
pub(crate) struct Joined;

fn commitment(nonce: &Key) -> Key {
    Key(Sha256::digest([b"straylight/1/impegno\0", &nonce.0[..]].concat()).into())
}
fn check_number(c: &InviteChannel, guest: &Key, owner: &Key) -> String {
    let h = Sha256::digest([b"straylight/1/numero\0", &c.hash[..], &guest.0, &owner.0].concat());
    let n = u64::from_be_bytes(h[..8].try_into().expect("8 byte")) % 1_000_000;
    format!("{:03} {:03}", n / 1000, n % 1000)
}
async fn step(c: &mut InviteChannel) -> Result<Step> {
    timeout(STEP, channel::receive(&mut c.io))
        .await
        .map_err(|_| Error::Timeout("invito interrotto"))?
}
const BAD: Error = Error::Security("invito non valido");

pub(crate) async fn guest(c: &mut InviteChannel, me: Hello) -> Result<String> {
    let mine = Key(*random());
    channel::send(&mut c.io, &Step::Commit(commitment(&mine))).await?;
    let Step::Nonce(theirs) = step(c).await? else {
        return Err(BAD);
    };
    channel::send(&mut c.io, &Step::Reveal(mine, me)).await?;
    Ok(check_number(c, &mine, &theirs))
}
pub(crate) async fn owner(c: &mut InviteChannel) -> Result<(String, Hello)> {
    let Step::Commit(promise) = step(c).await? else {
        return Err(BAD);
    };
    let mine = Key(*random());
    channel::send(&mut c.io, &Step::Nonce(mine)).await?;
    let Step::Reveal(theirs, hello) = step(c).await? else {
        return Err(BAD);
    };
    if commitment(&theirs) != promise {
        return Err(BAD);
    }
    Ok((check_number(c, &theirs, &mine), hello))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn pair() -> (InviteChannel, InviteChannel) {
        let (x, y) = tokio::io::duplex(4096);
        let (a, b) = (Seed::generate(), Seed::generate());
        let (g, o) = tokio::join!(
            channel::invite(Box::new(x), &a, &[1; 32], true),
            channel::invite(Box::new(y), &b, &[1; 32], false)
        );
        (g.unwrap(), o.unwrap())
    }
    fn hello() -> Hello {
        Hello {
            name: "b".into(),
            discovery: Key([0; 32]),
            sign: Key([0; 32]),
            address: Signed::new(&Seed::generate(), "prova", String::new()),
        }
    }
    #[tokio::test]
    async fn same_number_on_both_screens() {
        let (mut g, mut o) = pair().await;
        let (a, b) = tokio::join!(guest(&mut g, hello()), owner(&mut o));
        assert_eq!(a.unwrap(), b.unwrap().0);
    }
    #[tokio::test]
    async fn someone_in_the_middle_shows_different_numbers() {
        // chi ruba il codice fa due canali e ripassa gli stessi messaggi
        let ((mut g, mut m1), (mut m2, mut o)) = (pair().await, pair().await);
        let relay = async {
            tokio::io::copy_bidirectional(&mut m1.io, &mut m2.io)
                .await
                .ok()
        };
        let both = async { tokio::join!(guest(&mut g, hello()), owner(&mut o)) };
        let (a, b) = tokio::select! { r = both => r, _ = relay => unreachable!() };
        assert_ne!(a.unwrap(), b.unwrap().0);
    }
    #[tokio::test]
    async fn changing_the_revealed_value_is_caught() {
        let (mut g, mut o) = pair().await;
        let cheat = async {
            channel::send(&mut g.io, &Step::Commit(commitment(&Key([1; 32]))))
                .await
                .unwrap();
            step(&mut g).await.unwrap();
            channel::send(&mut g.io, &Step::Reveal(Key([2; 32]), hello()))
                .await
                .unwrap();
        };
        assert!(tokio::join!(cheat, owner(&mut o)).1.is_err());
    }
    #[test]
    fn code_gives_the_same_keys() {
        let s = Secret::generate();
        let t = Secret::parse(&s.code()).unwrap();
        assert_eq!(s.onion().onion(), t.onion().onion());
        assert_ne!(s.discovery().bytes(), s.psk().bytes());
    }
}
