//! Tor, tramite Arti, dentro il programma.
use crate::channel::BoxIo;
use crate::error::{Error, Result};
use crate::keys::{Key, Seed};
use crate::transport::{Fut, Listener, Transport};
use arti_client::config::TorClientConfigBuilder;
use arti_client::{IsolationToken, KeystoreSelector, StreamPrefs, TorClient};
use futures::StreamExt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, sleep};
use tokio_util::sync::CancellationToken;
use tor_config::ExplicitOrAuto;
use tor_guardmgr::VanguardMode;
use tor_hscrypto::pk::{HsClientDescEncKey, HsIdKeypair};
use tor_hsservice::config::{OnionServiceConfig, OnionServiceConfigBuilder};
use tor_rtcompat::PreferredRuntime;

const PORT: u16 = 7000;
/// Dopo quanto tempo di irraggiungibilita' si riaccende il servizio.
const RESTART_AFTER: Duration = Duration::from_secs(300);

type Client = Arc<TorClient<PreferredRuntime>>;
pub(crate) struct Tor {
    client: Client,
    isolation: IsolationToken,
    _stop: tokio_util::sync::DropGuard,
}
fn tor_err(e: impl std::fmt::Display) -> Error {
    Error::Tor(e.to_string())
}

impl Tor {
    pub fn start(dir: &Path) -> Result<Arc<Self>> {
        #[allow(deprecated)] // Tor non usa questa parte per la sua cifratura tra nodi e dispositivi
        let _ = rustls::crypto::ring::default_provider().install_default();
        let mut b =
            TorClientConfigBuilder::from_directories(dir.join("tor/stato"), dir.join("tor/cache"));
        b.address_filter().allow_onion_addrs(true);
        // Difende il primo nodo del percorso, quello che vede il nostro IP, da chi
        // prova a risalirci un nodo alla volta. Arti di suo usa la forma leggera.
        b.vanguards()
            .mode(ExplicitOrAuto::Explicit(VanguardMode::Full));
        // La nostra cartella e' gia' controllata da `Store`; qui si evita solo
        // di rifiutare i livelli superiori.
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
                tracing::warn!("Tor non parte, riprovo tra {wait}s: {e}");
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
        Box::pin(async move {
            let id: arti_client::HsId = onion
                .parse()
                .map_err(|_| Error::Security("indirizzo non .onion"))?;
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
            p.set_isolation(self.isolation);
            let s = self
                .client
                .connect_with_prefs((onion, PORT), &p)
                .await
                .map_err(tor_err)?;
            Ok(Box::new(s) as BoxIo)
        })
    }
    fn listen(&self, label: &str, onion: &Seed, allowed: Vec<Key>) -> Result<Listener> {
        config(label, &allowed)?; // errori subito, non in sottofondo
        let (tx, incoming) = mpsc::channel(16);
        let (allowed, rx) = watch::channel(allowed);
        let stop = CancellationToken::new();
        let task = serve(self.client.clone(), label.to_owned(), onion.clone(), rx, tx);
        tokio::spawn(stop.clone().run_until_cancelled_owned(task));
        Ok(Listener {
            incoming,
            allowed,
            stop: stop.drop_guard(),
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
            (true, "collegato a Tor".into())
        } else if let Some(b) = s.blocked() {
            (false, format!("Tor non raggiungibile ({b})"))
        } else {
            (
                false,
                format!("collegamento a Tor in corso, {:.0}%", s.as_frac() * 100.0),
            )
        }
    }
}

fn config(label: &str, allowed: &[Key]) -> Result<OnionServiceConfig> {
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

/// Tiene acceso l'indirizzo, riaccendendolo se resta irraggiungibile.
async fn serve(
    client: Client,
    label: String,
    onion: Seed,
    mut allowed: watch::Receiver<Vec<Key>>,
    tx: mpsc::Sender<BoxIo>,
) {
    let limit = std::env::var("STRAYLIGHT_RIAVVIO_SECONDI")
        .ok()
        .and_then(|s| s.parse().ok())
        .map_or(RESTART_AFTER, Duration::from_secs);
    loop {
        if let Err(e) = run(&client, &label, &onion, &mut allowed, &tx, limit).await {
            tracing::warn!("servizio Tor «{label}»: {e}");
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
    limit: Duration,
) -> Result<()> {
    let keys = allowed.borrow_and_update().clone();
    let pair = HsIdKeypair::from(onion.onion_keypair());
    // La prima volta la chiave entra nel deposito di Arti; poi c'e' gia'.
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
        return Err(Error::Security("indirizzo diverso dal previsto"));
    }
    tracing::info!("servizio Tor «{label}» acceso");
    let mut streams = tor_hsservice::handle_rend_requests(requests).boxed();
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    let mut down_since: Option<Instant> = None;
    loop {
        tokio::select! {
            r = streams.next() => {
                use tor_proto::stream::IncomingStreamRequest as I;
                let Some(r) = r else { return Err(Error::Tor("servizio terminato".into())) };
                if !matches!(r.request(), I::Begin(b) if b.port().get() == PORT) {
                    let _ = r.shutdown_circuit();
                    continue;
                }
                let tx = tx.clone();
                tokio::spawn(async move {
                    if let Ok(s) = r.accept(tor_cell::relaycell::msg::Connected::new_empty()).await {
                        let _ = tx.send(Box::new(s)).await;
                    }
                });
            }
            c = allowed.changed() => {
                if c.is_err() { return Ok(()) }
                let keys = allowed.borrow_and_update().clone();
                svc.reconfigure(config(label, &keys)?, tor_config::Reconfigure::AllOrNothing).map_err(tor_err)?;
            }
            _ = tick.tick() => {
                if svc.status().state().is_fully_reachable() {
                    down_since = None;
                } else if down_since.get_or_insert_with(Instant::now).elapsed() > limit {
                    return Err(Error::Tor(format!("irraggiungibile da {}s, lo riaccendo", limit.as_secs())));
                }
            }
        }
    }
}
