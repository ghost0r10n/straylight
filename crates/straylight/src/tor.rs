//! Tor, through Arti, inside the program.
use crate::channel::BoxIo;
use crate::error::{Error, Result};
use crate::keys::{Key, Seed};
use crate::transport::{Fut, Listener, Transport};
use arti_client::config::TorClientConfigBuilder;
use arti_client::{ErrorKind, HasKind, IsolationToken, KeystoreSelector, StreamPrefs, TorClient};
use futures::StreamExt;
use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, sleep, timeout};
use tokio_util::sync::CancellationToken;
use tor_config::ExplicitOrAuto;
use tor_guardmgr::VanguardMode;
use tor_hscrypto::pk::{HsClientDescEncKey, HsIdKeypair};
use tor_hsservice::config::{OnionServiceConfig, OnionServiceConfigBuilder};
use tor_hsservice::status::State;
use tor_linkspec::HasRelayIds;
use tor_rtcompat::PreferredRuntime;

const PORT: u16 = 7000;
/// How long a service may be unreachable before it is restarted.
const RESTART_UNREACHABLE: Duration = Duration::from_secs(300);
/// The same when Arti is unsure: it often is about services that work. A restart loses its work.
const RESTART_UNSURE: Duration = Duration::from_secs(15 * 60);
/// For an invite somebody is waiting, and there is little work to lose.
const RESTART_INVITE_UNREACHABLE: Duration = Duration::from_secs(60);
const RESTART_INVITE_UNSURE: Duration = Duration::from_secs(120);
/// Every useless restart doubles the wait, up to this many times.
const MOST_DOUBLINGS: u32 = 4;

/// Milliseconds. Arti learns too short a limit for building paths and drops good ones (its issue
/// 1792): we raise the minimum with the network parameter meant for that.
const LEAST_PATH_TIME_MS: i32 = 1000;

/// How long we look for two relays that agree. Right after the start only one may be ready.
const ASK_OUTSIDE_TIME: Duration = Duration::from_secs(8);
const ASK_OUTSIDE_EVERY: Duration = Duration::from_millis(300);

type Client = Arc<TorClient<PreferredRuntime>>;
pub(crate) struct Tor {
    client: Client,
    isolation: IsolationToken,
    _stop: tokio_util::sync::DropGuard,
}
fn tor_err(e: impl std::fmt::Display) -> Error {
    Error::Tor(e.to_string())
}
/// Tells our own trouble with Tor from a device that is off.
fn connect_err(e: arti_client::Error) -> Error {
    match e.kind() {
        ErrorKind::TorAccessFailed
        | ErrorKind::TorNetworkTimeout
        | ErrorKind::TransientFailure
        | ErrorKind::CircuitCollapse => Error::NoTor(e.to_string()),
        _ => tor_err(e),
    }
}

impl Tor {
    pub fn start(dir: &Path) -> Result<Arc<Self>> {
        #[allow(deprecated)]
        // not used for Tor's own encryption between relays and devices
        let _ = rustls::crypto::ring::default_provider().install_default();
        let mut b =
            TorClientConfigBuilder::from_directories(dir.join("tor/state"), dir.join("tor/cache"));
        b.address_filter().allow_onion_addrs(true);
        // Protects our first relay, which sees our IP address, from being traced. Arti defaults
        // to the light form.
        b.vanguards()
            .mode(ExplicitOrAuto::Explicit(VanguardMode::Full));
        b.override_net_params()
            .insert("cbtmintimeout".into(), LEAST_PATH_TIME_MS);
        // `Store` has checked our folder; this only accepts the ones above it.
        b.storage().permissions().ignore_prefix(dir.to_path_buf());
        let config = b.build().map_err(tor_err)?;
        let client = TorClient::builder()
            .config(config)
            .create_unbootstrapped()
            .map_err(tor_err)?;
        let stop = CancellationToken::new();
        let (c, s) = (client.clone(), stop.clone());
        tokio::spawn(s.run_until_cancelled_owned(async move {
            let mut wait = 2;
            while let Err(e) = c.bootstrap().await {
                tracing::warn!("Tor does not start, retrying in {wait}s: {e}");
                sleep(Duration::from_secs(wait)).await;
                wait = (wait * 2).min(60);
            }
        }));
        Ok(Arc::new(Self {
            client,
            isolation: IsolationToken::new(),
            _stop: stop.drop_guard(),
        }))
    }
}

impl Transport for Tor {
    fn connect<'a>(&'a self, onion: &'a str, discovery: &'a Seed) -> Fut<'a, BoxIo> {
        self.call(onion, discovery, self.isolation)
    }
    fn connect_apart<'a>(&'a self, onion: &'a str, discovery: &'a Seed) -> Fut<'a, BoxIo> {
        self.call(onion, discovery, IsolationToken::new())
    }
    fn listen(&self, label: &str, onion: &Seed, allowed: Vec<Key>) -> Result<Listener> {
        config(label, &allowed)?; // errors now, not in the background
        let (tx, incoming) = mpsc::channel(16);
        let (allowed, rx) = watch::channel(allowed);
        let (up, ready) = watch::channel(false);
        let stop = CancellationToken::new();
        let (client, label, onion) = (self.client.clone(), label.to_owned(), onion.clone());
        let task = serve(client, label, onion, rx, tx, up);
        tokio::spawn(stop.clone().run_until_cancelled_owned(task));
        Ok(Listener {
            incoming,
            allowed,
            ready,
            stop: stop.drop_guard(),
        })
    }
    /// Relays tell clients the address they see. We ask only our entry relays, which see it
    /// anyway. Two must agree: a liar could name itself and learn the address of our peer.
    fn outside(&self) -> Fut<'_, Ipv4Addr> {
        #[cfg(feature = "test-outside")]
        if let Some(f) = std::env::var_os("STRAYLIGHT_TEST_OUTSIDE") {
            let a = std::fs::read_to_string(f).ok();
            let a = a.and_then(|a| a.trim().parse().ok());
            return Box::pin(async move { a.ok_or(Error::Closed) });
        }
        Box::pin(async move {
            let ask = async {
                let mut seen = HashMap::new();
                loop {
                    match self.ask_outside().await {
                        Ok((relay, a)) => {
                            let new = seen.insert(relay, a).is_none();
                            if seen.values().filter(|x| **x == a).count() > 1 {
                                return a;
                            }
                            if new {
                                continue;
                            }
                        }
                        Err(e) => tracing::debug!("outside address: {e}"),
                    }
                    sleep(ASK_OUTSIDE_EVERY).await;
                }
            };
            let a = timeout(ASK_OUTSIDE_TIME, ask).await;
            a.map_err(|_| Error::Timeout("no two relays agree on our address"))
        })
    }
    fn forget(&self, onion: &str) {
        if let Ok(id) = onion.parse() {
            let _ = self
                .client
                .remove_service_discovery_key(KeystoreSelector::Primary, id);
        }
    }
    fn status(&self) -> (bool, String) {
        let s = self.client.bootstrap_status();
        if s.ready_for_traffic() {
            (true, "connected to Tor".into())
        } else if let Some(b) = s.blocked() {
            (false, format!("Tor cannot be reached ({b})"))
        } else {
            (
                false,
                format!("connecting to Tor, {:.0}%", s.as_frac() * 100.0),
            )
        }
    }
}

impl Tor {
    fn call<'a>(
        &'a self,
        onion: &'a str,
        discovery: &'a Seed,
        isolation: IsolationToken,
    ) -> Fut<'a, BoxIo> {
        Box::pin(async move {
            let id: arti_client::HsId = onion
                .parse()
                .map_err(|_| Error::Security("not an .onion address"))?;
            if self
                .client
                .get_service_discovery_key(id)
                .map_err(tor_err)?
                .is_none()
            {
                self.client
                    .insert_service_discovery_key(
                        KeystoreSelector::Primary,
                        id,
                        discovery.x25519().into(),
                    )
                    .map_err(tor_err)?;
            }
            let mut p = StreamPrefs::new();
            p.set_isolation(isolation);
            let s = self
                .client
                .connect_with_prefs((onion, PORT), &p)
                .await
                .map_err(connect_err)?;
            Ok(Box::new(s) as BoxIo)
        })
    }
    async fn ask_outside(&self) -> Result<(String, Ipv4Addr)> {
        let dir = self.client.dirmgr().map_err(tor_err)?;
        let dir = dir.timely_netdir().map_err(tor_err)?;
        // any small document will do: a relay's description
        let r = u16::from_be_bytes(*crate::keys::random::<2>());
        let mut relays = dir.relays().skip(usize::from(r) % 4000);
        let relay = relays.next().ok_or(Error::Closed)?;
        let name = data_encoding::BASE64_NOPAD.encode(relay.rs().md_digest());

        let ways = self.client.circmgr().map_err(tor_err)?;
        let way = ways
            .get_or_launch_dir((&*dir).into())
            .await
            .map_err(tor_err)?;
        // or the next question would go to the same relay
        ways.retire_circ(&way.unique_id());
        let who = way.first_hop();
        let who = who.ed_identity().ok_or(Error::Closed)?.to_string();
        let mut s = way.begin_dir_stream().await.map_err(tor_err)?;
        s.write_all(format!("GET /tor/micro/d/{name} HTTP/1.0\r\n\r\n").as_bytes())
            .await?;
        s.flush().await?;
        let mut answer = vec![];
        s.take(4096).read_to_end(&mut answer).await?;
        Ok((who, address_in(&answer).ok_or(Error::Closed)?))
    }
}
fn address_in(answer: &[u8]) -> Option<Ipv4Addr> {
    let answer = String::from_utf8_lossy(answer);
    let head = answer.split("\r\n\r\n").next()?;
    let mut lines = head.lines().filter_map(|l| l.split_once(':'));
    let (_, a) = lines.find(|(k, _)| k.eq_ignore_ascii_case("x-your-address-is"))?;
    a.trim().parse().ok()
}

pub(crate) fn config(label: &str, allowed: &[Key]) -> Result<OnionServiceConfig> {
    let mut b = OnionServiceConfigBuilder::default();
    b.nickname(label.parse().map_err(tor_err)?);
    b.max_concurrent_streams_per_circuit(4);
    let r = b.restricted_discovery();
    r.enabled(true);
    for k in allowed {
        let nick = format!("d{}", k.to_string()[..20].to_lowercase())
            .parse()
            .map_err(tor_err)?;
        let key: HsClientDescEncKey = format!("descriptor:x25519:{k}").parse().map_err(tor_err)?;
        r.static_keys().access().push((nick, key));
    }
    b.build().map_err(tor_err)
}

#[derive(Default)]
struct Patience {
    /// not known to work since
    unsure: Option<Instant>,
    /// known not to work since
    unreachable: Option<Instant>,
    /// useless restarts in a row
    restarts: u32,
    /// somebody is waiting in front of the screen
    hurry: bool,
}
impl Patience {
    /// It works: no more hurry.
    fn good(&mut self) {
        *self = Self::default();
    }
    fn see(&mut self, state: State, now: Instant) {
        if state.is_fully_reachable() {
            let hurry = self.hurry;
            self.good();
            self.hurry = hurry;
            return;
        }
        self.unsure.get_or_insert(now);
        // Arti says `Bootstrapping` at every attempt: not good news
        if matches!(
            state,
            State::Broken | State::Shutdown | State::DegradedUnreachable
        ) {
            self.unreachable.get_or_insert(now);
        }
    }
    /// How long it has been down, if it is time to restart.
    fn over(&mut self, now: Instant) -> Option<Duration> {
        let longer = 2u32.pow(self.restarts.min(MOST_DOUBLINGS));
        let (unreachable, unsure) = if self.hurry {
            (RESTART_INVITE_UNREACHABLE, RESTART_INVITE_UNSURE)
        } else {
            (RESTART_UNREACHABLE, RESTART_UNSURE)
        };
        let past = |since: Option<Instant>, limit| since.is_some_and(|t| now - t > limit * longer);
        if !past(self.unreachable, unreachable) && !past(self.unsure, unsure) {
            return None;
        }
        let down = self.unsure.map(|t| now - t);
        *self = Self {
            restarts: self.restarts + 1,
            hurry: self.hurry,
            ..Self::default()
        };
        down
    }
}

async fn serve(
    client: Client,
    label: String,
    onion: Seed,
    mut allowed: watch::Receiver<Vec<Key>>,
    tx: mpsc::Sender<BoxIo>,
    up: watch::Sender<bool>,
) {
    let mut patience = Patience {
        hurry: label.starts_with("invite-"),
        ..Patience::default()
    };
    loop {
        if let Err(e) = run(
            &client,
            &label,
            &onion,
            &mut allowed,
            &tx,
            &up,
            &mut patience,
        )
        .await
        {
            tracing::warn!("Tor service {label}: {e}");
        }
        if tx.is_closed() {
            return;
        }
        sleep(Duration::from_secs(3)).await;
    }
}
async fn run(
    client: &Client,
    label: &str,
    onion: &Seed,
    allowed: &mut watch::Receiver<Vec<Key>>,
    tx: &mpsc::Sender<BoxIo>,
    up: &watch::Sender<bool>,
    patience: &mut Patience,
) -> Result<()> {
    let keys = allowed.borrow_and_update().clone();
    let pair = HsIdKeypair::from(onion.onion_keypair());
    // Only the first time: later the key is in Arti's keystore.
    let (svc, requests) = match client.launch_onion_service_with_hsid(config(label, &keys)?, pair) {
        Ok(Some(x)) => (x.0, x.1.boxed()),
        _ => client
            .launch_onion_service(config(label, &keys)?)
            .map_err(tor_err)?
            .map(|x| (x.0, x.1.boxed()))
            .ok_or(Error::Closed)?,
    };
    use safelog::DisplayRedacted;
    if svc
        .onion_address()
        .map(|a| a.display_unredacted().to_string())
        != Some(onion.onion())
    {
        return Err(Error::Security("unexpected address"));
    }
    tracing::info!("Tor service {label} is up");
    let mut streams = tor_hsservice::handle_rend_requests(requests).boxed();
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    let mut states = svc.status_events();
    loop {
        tokio::select! {
            r = streams.next() => {
                use tor_proto::stream::IncomingStreamRequest as I;
                let Some(r) = r else { return Err(Error::Tor("service ended".into())) };
                if !matches!(r.request(), I::Begin(b) if b.port().get() == PORT) {
                    let _ = r.shutdown_circuit();
                    continue;
                }
                patience.good();
                let tx = tx.clone();
                tokio::spawn(async move {
                    if let Ok(s) = r.accept(tor_cell::relaycell::msg::Connected::new_empty()).await {
                        let _ = tx.send(Box::new(s)).await;
                    }
                });
            }
            // nobody may want to change it later: not a reason to stop
            Ok(()) = allowed.changed() => {
                let keys = allowed.borrow_and_update().clone();
                svc.reconfigure(config(label, &keys)?, tor_config::Reconfigure::AllOrNothing).map_err(tor_err)?;
            }
            Some(st) = states.next() => {
                tracing::debug!("Tor service {label}: {:?}", st.state());
                up.send_if_modified(|u| !*u && { *u = st.state().is_fully_reachable(); *u });
                patience.see(st.state(), Instant::now());
            }
            _ = tick.tick() => {
                patience.see(svc.status().state(), Instant::now());
                if let Some(t) = patience.over(Instant::now()) {
                    return Err(Error::Tor(format!("unreachable for {}s, restarting it", t.as_secs())));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_invite_is_restarted_soon_unless_somebody_came() {
        use State::{Bootstrapping as Trying, Broken};
        let start = Instant::now();
        let at = |p: &mut Patience, state, sec| {
            let now = start + Duration::from_secs(sec);
            p.see(state, now);
            p.over(now).is_some()
        };
        let new = || Patience {
            hurry: true,
            ..Patience::default()
        };
        let mut p = new();
        assert!(!at(&mut p, Broken, 0) && !at(&mut p, Trying, 60) && at(&mut p, Trying, 61));
        assert!(!at(&mut p, Trying, 70) && !at(&mut p, Trying, 310) && at(&mut p, Trying, 311));
        let mut p = new();
        assert!(!at(&mut p, Trying, 0));
        p.good();
        assert!(!at(&mut p, Trying, 1) && !at(&mut p, Trying, 600));
    }
    #[test]
    fn a_service_is_not_restarted_lightly() {
        use State::{Bootstrapping as Trying, DegradedUnreachable as Lost, Running};
        let (mut p, start) = (Patience::default(), Instant::now());
        let mut at = |state, min: u64| {
            let now = start + Duration::from_secs(min * 60);
            p.see(state, now);
            p.over(now).is_some()
        };
        // Arti is still trying: the longer wait
        assert!(!at(Trying, 0));
        assert!(!at(Trying, 14));
        assert!(!at(Running, 15));
        assert!(!at(Trying, 20));
        assert!(!at(Trying, 34));
        assert!(at(Trying, 36));
        assert!(!at(Trying, 40));
        assert!(!at(Trying, 69));
        assert!(at(Trying, 71));
        // for an invite: sooner
        assert!(!at(Running, 100));
        assert!(!at(Lost, 200));
        assert!(!at(Trying, 204));
        assert!(at(Trying, 206));
        p.restarts = 1000;
        let now = start + Duration::from_secs(300 * 60);
        p.see(Trying, now);
        assert!(p.over(now + RESTART_UNSURE * 16).is_none());
        let late = now + RESTART_UNSURE * 16 + Duration::from_secs(1);
        assert!(p.over(late).is_some());
    }
}

#[cfg(test)]
mod outside_tests {
    use super::*;
    #[test]
    fn address_in_an_answer() {
        let a = |s: &str| address_in(s.as_bytes());
        let ok = "HTTP/1.0 200 OK\r\nDate: x\r\nX-Your-Address-Is: 203.0.113.7\r\n\r\nonion-key";
        assert_eq!(a(ok), Some(Ipv4Addr::new(203, 0, 113, 7)));
        assert_eq!(
            a("HTTP/1.0 404 Not found\r\n\r\nX-Your-Address-Is: 1.2.3.4"),
            None
        );
        assert_eq!(a("X-Your-Address-Is: 2001:db8::1\r\n\r\n"), None);
        assert_eq!(a(""), None);
    }
    /// Prints whether it worked, never the address. PROBE: a new folder, private.
    #[tokio::test]
    #[ignore = "uses the real Tor network"]
    async fn two_real_relays_agree() {
        let dir = std::env::var("PROBE").unwrap();
        let t = Tor::start(Path::new(&dir)).unwrap();
        while !t.client.bootstrap_status().ready_for_traffic() {
            sleep(Duration::from_millis(200)).await;
        }
        let mut relays = std::collections::HashSet::new();
        for _ in 0..8 {
            let start = Instant::now();
            assert!(t.outside().await.is_ok());
            eprintln!("OUTSIDE known after {:.1?}", start.elapsed());
            relays.insert(t.ask_outside().await.unwrap().0);
        }
        eprintln!("OUTSIDE different relays: {}", relays.len());
        // after a while there is no circuit ready, or only one
        for n in 0..4 {
            sleep(Duration::from_secs(1)).await;
            let ways = t.client.circmgr().unwrap();
            let dir = t.client.dirmgr().unwrap().timely_netdir().unwrap();
            for _ in 0..12 {
                let w = ways.get_or_launch_dir((&*dir).into()).await.unwrap();
                ways.retire_circ(&w.unique_id());
            }
            let start = Instant::now();
            let ok = t.outside().await.is_ok();
            eprintln!("OUTSIDE cold {n}: {ok} after {:.1?}", start.elapsed());
        }
        assert!(relays.len() > 1);
    }
}
