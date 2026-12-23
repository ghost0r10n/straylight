//! Un dispositivo in funzione: elenco, collegamenti, servizi esposti.
use crate::address::{Address, Mine, News, Signatures};
use crate::channel::{self, BoxIo, InviteChannel};
use crate::error::{Error, Result, user};
use crate::invite::{self, Hello, Joined, Secret, Verdict};
use crate::keys::{DeviceId, DeviceKeys, OwnerKey, Seed, Signed, from_code, to_code};
use crate::link::{Link, Stream};
use crate::roster::{Device, MAX_DEVICES, Mode, Roster, SignedRoster, check_name, now};
use crate::store::Store;
use crate::transport::{Listener, Transport};
use crate::{local, tor::Tor};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::io::copy_bidirectional;
use tokio::sync::{Mutex as AsyncMutex, Semaphore, mpsc, watch};
use tokio::time::{Instant, sleep, timeout};
use tokio_util::sync::{CancellationToken, DropGuard};

const KEYS: &str = "chiavi.json";
const ROSTER: &str = "elenco.json";
const SETTINGS: &str = "impostazioni.json";
const MINE: &str = "indirizzo.json";
const BOOK: &str = "indirizzi.json";

const DIAL_TIME: Duration = Duration::from_secs(75);
/// Per entrare e' meglio riprovare presto che restare appesi a un percorso guasto.
const INVITE_DIAL_TIME: Duration = Duration::from_secs(25);
const REPLY_TIME: Duration = Duration::from_secs(30);
/// Al ritorno si chiede agli altri se l'elenco e' cambiato, al massimo per questo tempo.
const GATE_TIME: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 90 });
/// secondi entro cui un elenco confermato dal proprietario vale come appena letto
const JUST_CONFIRMED: u64 = if cfg!(test) { 0 } else { 120 };
const SYNC_EVERY: Duration = Duration::from_secs(30 * 60);
const RETRY_MIN: Duration = Duration::from_millis(if cfg!(test) { 200 } else { 5000 });
/// Chi torna dopo che tutti hanno cambiato indirizzo aspetta di essere chiamato:
/// questa e' l'attesa peggiore.
const RETRY_MAX: Duration = Duration::from_secs(5 * 60);
/// Raccoglie piu' indirizzi nuovi in un solo giro di avvisi.
const GATHER: Duration = Duration::from_millis(if cfg!(test) { 10 } else { 1000 });
const PING_EVERY: Duration = Duration::from_secs(45);
const IDLE: Duration = Duration::from_secs(180);

/// Un servizio di un altro dispositivo, aperto su 127.0.0.1.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Forward {
    pub device: String,
    pub port: u16,
    pub local: u16,
}
/// Un servizio di questo dispositivo, aperto agli altri.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exposure {
    pub port: u16,
    /// i dispositivi che possono usarlo; `None`: tutti quelli della rete
    pub only: Option<Vec<String>>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeviceStatus {
    pub name: String,
    pub this: bool,
    pub owner: bool,
    pub connected: bool,
}
/// Lo stato da mostrare alle persone.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NetworkStatus {
    pub network: String,
    pub mode: String,
    /// la strada in uso; in Solo Tor e' sempre Tor
    pub path: String,
    pub tor_ready: bool,
    pub tor: String,
    pub list_version: u64,
    pub list_issued: u64,
    /// ultima volta in cui il proprietario ha confermato l'elenco
    pub list_confirmed: u64,
    pub devices: Vec<DeviceStatus>,
    pub exposed: Vec<Exposure>,
    pub forwards: Vec<Forward>,
}

/// Identita' e non nomi: un dispositivo nuovo con un nome gia' usato non eredita permessi.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Service {
    port: u16,
    only: Option<Vec<DeviceId>>,
}
impl Service {
    fn allows(&self, id: &DeviceId) -> bool {
        self.only.as_ref().is_none_or(|o| o.contains(id))
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
struct Settings {
    network: String,
    #[serde(default)]
    confirmed: u64,
    #[serde(default)]
    exposed: Vec<Service>,
    #[serde(default)]
    forwards: Vec<Forward>,
}

#[derive(Serialize, Deserialize)]
enum Request {
    Sync(Box<News>),
    Open(u16),
    Ping,
}
#[derive(Serialize, Deserialize)]
enum Reply {
    Ok,
    News(Box<News>),
    Denied(String),
}

/// chi puo' scoprire l'indirizzo, e l'interruttore per spegnerlo
type Listening = (watch::Sender<Vec<crate::keys::Key>>, DropGuard);

struct Inner {
    store: Store,
    keys: DeviceKeys,
    me: DeviceId,
    transport: Arc<dyn Transport>,
    roster: watch::Sender<Arc<Roster>>,
    settings: Mutex<Settings>,
    links: Mutex<Vec<Arc<Link>>>,
    /// avvisa quando arriva un collegamento, da qualunque parte sia partito
    arrived: watch::Sender<()>,
    dialing: Mutex<HashMap<DeviceId, Arc<AsyncMutex<()>>>>,
    /// indirizzi conosciuti, compreso il nostro
    book: Mutex<BTreeMap<DeviceId, Address>>,
    mine: Mutex<Mine>,
    /// cresce a ogni novita' da raccontare; accanto, la versione dell'elenco
    news: watch::Sender<(u64, (u64, u64))>,
    /// fino a quale novita' ciascun dispositivo e' aggiornato
    acked: Mutex<HashMap<DeviceId, u64>>,
    /// quale nostro indirizzo conosce ciascun dispositivo
    knows_me: Mutex<HashMap<DeviceId, u64>>,
    /// vero quando l'elenco e' stato ricontrollato dopo l'avvio
    fresh: watch::Sender<bool>,
    /// un ascolto per ogni nostro indirizzo ancora valido
    listeners: Mutex<HashMap<String, Listening>>,
    forwards: Mutex<HashMap<u16, DropGuard>>,
    /// serializza le modifiche all'elenco e agli indirizzi
    updating: AsyncMutex<()>,
    stop: CancellationToken,
}

/// Un dispositivo della rete privata, in funzione.
#[derive(Clone)]
pub struct Node(Arc<Inner>);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
fn describe(name: &str, k: &DeviceKeys) -> Device {
    Device {
        name: name.into(),
        id: k.device.x25519_public(),
        discovery: k.discovery.x25519_public(),
        sign: k.sign.sign_public(),
    }
}
/// Tutto cio' che sta su disco.
struct Saved {
    keys: DeviceKeys,
    roster: Roster,
    settings: Settings,
    mine: Mine,
    book: BTreeMap<DeviceId, Address>,
}
fn save_network(
    store: &Store,
    keys: &DeviceKeys,
    roster: &Roster,
    mine: &Mine,
    book: &Signatures,
) -> Result<()> {
    store.save(KEYS, keys)?;
    store.save(ROSTER, &roster.signed)?;
    store.save(MINE, mine)?;
    store.save(BOOK, book)?;
    // per ultimo: la sua presenza significa "questa cartella ha una rete"
    store.save(
        SETTINGS,
        &Settings {
            network: roster.network.clone(),
            confirmed: now(),
            ..Settings::default()
        },
    )
}
fn load_network(store: &Store) -> Result<Saved> {
    let Some(settings) = store.load::<Settings>(SETTINGS)? else {
        return user("qui non c'è ancora una rete: usa «stray crea» oppure «stray entra»");
    };
    let missing = || Error::User("mancano dei file della rete in questa cartella".into());
    let keys = store.load::<DeviceKeys>(KEYS)?.ok_or_else(missing)?;
    let roster = store.load::<SignedRoster>(ROSTER)?.ok_or_else(missing)?;
    let roster = roster.verify(Some(&settings.network))?;
    let mine = store.load::<Mine>(MINE)?.ok_or_else(missing)?;
    let mut book = BTreeMap::new();
    for (id, s) in store.load::<Signatures>(BOOK)?.unwrap_or_default() {
        if let Some(d) = roster.device(&id) {
            book.insert(id, Address::check(s, &d.sign)?);
        }
    }
    book.insert(keys.device.x25519_public(), mine.signed(&keys.sign)?);
    Ok(Saved {
        keys,
        roster,
        settings,
        mine,
        book,
    })
}
fn must_be_empty(store: &Store) -> Result<()> {
    match store.load::<Settings>(SETTINGS)? {
        Some(_) => user(
            "questo dispositivo fa già parte di una rete: per un'altra usa una cartella diversa",
        ),
        None => Ok(()),
    }
}

impl Node {
    /// Crea una rete. Restituisce la chiave di recupero, da mostrare una volta sola.
    /// Con `password`, inviti e rimozioni la chiederanno ogni volta.
    pub fn create(
        dir: &Path,
        network: &str,
        device: &str,
        password: Option<&str>,
    ) -> Result<String> {
        check_name(network)?;
        check_name(device)?;
        let store = Store::open(dir)?;
        must_be_empty(&store)?;
        let (owner, recovery) = (Seed::generate(), Seed::generate());
        let keys = DeviceKeys {
            owner: Some(OwnerKey::new(&owner, password)?),
            ..DeviceKeys::generate()
        };
        let roster = Roster::create(network, describe(device, &keys), &owner, &recovery)?;
        let mine = Mine::new(roster.stamp());
        save_network(&store, &keys, &roster, &mine, &Signatures::new())?;
        Ok(to_code(recovery.bytes()).to_string())
    }

    /// Entra in una rete con un invito. `show` riceve il numero di controllo.
    /// Restituisce il nome della rete.
    pub async fn join(
        dir: &Path,
        code: &str,
        device: &str,
        show: impl FnOnce(&str) + Send,
    ) -> Result<String> {
        let secret = Secret::parse(code)?;
        check_name(device)?;
        let store = Store::open(dir)?;
        must_be_empty(&store)?;
        let tor = Tor::start(store.dir())?;
        Self::join_with(&store, tor, &secret, device, show).await
    }
    pub(crate) async fn join_with(
        store: &Store,
        net: Arc<dyn Transport>,
        secret: &Secret,
        device: &str,
        show: impl FnOnce(&str) + Send,
    ) -> Result<String> {
        let keys = DeviceKeys::generate();
        let me = describe(device, &keys);
        let mine = Mine::new((0, 0));
        let onion = secret.onion().onion();
        let deadline = Instant::now() + invite::VALID_FOR;
        let mut c = loop {
            let attempt = async {
                let io = timeout(INVITE_DIAL_TIME, net.connect(&onion, &secret.discovery()))
                    .await
                    .map_err(|_| Error::Timeout("invito"))??;
                channel::invite(io, &keys.device, secret.psk().bytes(), true).await
            };
            match attempt.await {
                Ok(c) => break c,
                Err(e) if Instant::now() > deadline => {
                    tracing::debug!("invito: {e}");
                    return user(
                        "non riesco a raggiungere chi ti ha invitato: il codice può essere scaduto o già usato",
                    );
                }
                Err(e) => tracing::info!("invito, riprovo: {e}"),
            }
            sleep(Duration::from_secs(if cfg!(test) { 0 } else { 3 })).await;
        };
        let number = invite::guest(
            &mut c,
            Hello {
                name: me.name.clone(),
                discovery: me.discovery,
                sign: me.sign,
                address: mine.signed(&keys.sign)?.signed,
            },
        )
        .await?;
        show(&number);
        let verdict = timeout(invite::VALID_FOR, channel::receive(&mut c.io))
            .await
            .map_err(|_| Error::Timeout("nessuna risposta dal proprietario"))?;
        net.forget(&onion);
        match verdict {
            Ok(Verdict::Welcome(n)) => {
                let r = n.roster.verify(None)?;
                if r.device(&me.id) != Some(&me) || r.owner_device != c.peer {
                    return Err(Error::Security(
                        "l'elenco ricevuto non corrisponde all'invito",
                    ));
                }
                let mut book = n.addresses;
                book.retain(|id, s| {
                    r.device(id)
                        .is_some_and(|d| Address::check(s.clone(), &d.sign).is_ok())
                });
                // l'indirizzo e' nato adesso: nessun escluso puo' conoscerlo
                save_network(store, &keys, &r, &mine.since(r.stamp()), &book)?;
                channel::send(&mut c.io, &Joined).await?;
                // lascia partire la conferma prima di chiudere
                let _ = timeout(REPLY_TIME, channel::receive::<_, Joined>(&mut c.io)).await;
                Ok(r.network_name)
            }
            Ok(Verdict::Refused(why)) => user(format!(
                "il proprietario non ha accettato: {}",
                why.escape_debug()
            )),
            Err(_) => user("l'invito è stato interrotto: chiedi un codice nuovo"),
        }
    }

    /// Rende questo dispositivo il nuovo proprietario, con la chiave di recupero.
    /// Vale anche per chi ha dimenticato la password del proprietario.
    pub fn recover(dir: &Path, code: &str, password: Option<&str>) -> Result<()> {
        let recovery = Seed::from_bytes(*from_code::<32>(code)?);
        let store = Store::open(dir)?;
        let Saved {
            mut keys, roster, ..
        } = load_network(&store)?;
        let owner = Seed::generate();
        let next = roster.recover(&recovery, &owner, keys.device.x25519_public())?;
        keys.owner = Some(OwnerKey::new(&owner, password)?);
        store.save(KEYS, &keys)?;
        store.save(ROSTER, &next.signed)
    }
    /// Mette, cambia o toglie la password del proprietario. A dispositivo fermo.
    pub fn set_password(dir: &Path, old: Option<&str>, new: Option<&str>) -> Result<()> {
        let store = Store::open(dir)?;
        let mut keys = load_network(&store)?.keys;
        let Some(owner) = &keys.owner else {
            return user("solo il dispositivo del proprietario può farlo");
        };
        keys.owner = Some(OwnerKey::new(&owner.open(old)?, new)?);
        store.save(KEYS, &keys)
    }

    /// Mette in funzione il dispositivo. Tor si collega in sottofondo.
    pub async fn start(dir: &Path) -> Result<Self> {
        let store = Store::open(dir)?;
        load_network(&store)?;
        let tor = Tor::start(store.dir())?;
        Self::start_with(store, tor).await
    }
    pub(crate) async fn start_with(store: Store, transport: Arc<dyn Transport>) -> Result<Self> {
        let Saved {
            keys,
            roster,
            settings,
            mine,
            book,
        } = load_network(&store)?;
        let me = keys.device.x25519_public();
        if roster.device(&me).is_none() {
            return user("questo dispositivo non è più registrato nella rete");
        }
        let saved = settings.forwards.clone();
        let node = Self(Arc::new(Inner {
            store,
            me,
            transport,
            // il proprietario decide l'elenco: non deve chiederlo a nessuno.
            // Chi l'ha appena ricevuto da lui non deve richiederlo.
            fresh: watch::Sender::new(
                roster.owner_device == me
                    || now() < settings.confirmed.saturating_add(JUST_CONFIRMED),
            ),
            keys,
            news: watch::Sender::new((1, roster.stamp())),
            book: Mutex::new(book),
            mine: Mutex::new(mine),
            knows_me: Mutex::default(),
            roster: watch::Sender::new(Arc::new(roster)),
            settings: Mutex::new(settings),
            links: Mutex::default(),
            arrived: watch::Sender::new(()),
            dialing: Mutex::default(),
            acked: Mutex::default(),
            listeners: Mutex::default(),
            forwards: Mutex::default(),
            updating: AsyncMutex::default(),
            stop: CancellationToken::new(),
        }));
        // se ci si era fermati proprio durante una rimozione
        node.renew_if_cut()?;
        node.refresh_listeners()?;
        node.spawn(node.clone().keep_in_sync());
        node.spawn(node.clone().keep_links());
        for f in saved {
            if let Err(e) = node.start_forward(&f).await {
                tracing::warn!("porta locale {}: {e}", f.local);
            }
        }
        Ok(node)
    }
    /// Spegne tutto. Dopo, la cartella puo' essere riusata.
    pub async fn shutdown(self) {
        self.0.stop.cancel();
        for l in lock(&self.0.links).drain(..) {
            l.close();
        }
        lock(&self.0.listeners).clear();
        lock(&self.0.forwards).clear();
        // le attivita' in sottofondo lasciano la cartella appena si fermano
        for _ in 0..100 {
            if Arc::strong_count(&self.0) == 1 {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
    }
    fn spawn(&self, f: impl Future<Output = ()> + Send + 'static) {
        tokio::spawn(self.0.stop.clone().run_until_cancelled_owned(f));
    }
    fn roster(&self) -> Arc<Roster> {
        self.0.roster.borrow().clone()
    }

    // ---------- cose che una persona chiede ----------

    pub fn status(&self) -> NetworkStatus {
        let (r, s) = (self.roster(), lock(&self.0.settings).clone());
        let (tor_ready, tor) = self.0.transport.status();
        let owner = r.owner_device == self.0.me;
        NetworkStatus {
            network: r.network_name.clone(),
            mode: match r.mode {
                Mode::TorOnly => "Solo Tor".into(),
            },
            path: "Tor".into(),
            tor_ready,
            tor,
            list_version: r.version,
            list_issued: r.issued,
            list_confirmed: if owner { now() } else { s.confirmed },
            devices: r
                .devices
                .iter()
                .map(|d| DeviceStatus {
                    name: d.name.clone(),
                    this: d.id == self.0.me,
                    owner: d.id == r.owner_device,
                    connected: self.live(&d.id).is_some(),
                })
                .collect(),
            exposed: s
                .exposed
                .iter()
                .map(|e| Exposure {
                    port: e.port,
                    only: e.only.as_ref().map(|o| {
                        o.iter()
                            .filter_map(|id| r.device(id).map(|d| d.name.clone()))
                            .collect()
                    }),
                })
                .collect(),
            forwards: s.forwards,
        }
    }
    /// Crea un invito: vale una volta e scade in dieci minuti.
    /// Senza la password, se serve, risponde [`Error::PasswordNeeded`].
    pub async fn invite(&self, password: Option<&str>) -> Result<Invitation> {
        let owner = self.owner_key(password).await?;
        if self.roster().devices.len() >= MAX_DEVICES {
            return user(format!(
                "la rete ha già {MAX_DEVICES} dispositivi, il massimo"
            ));
        }
        let secret = Secret::generate();
        let label = format!("invito-{}", &secret.onion().onion()[..12]);
        let listener = self.0.transport.listen(
            &label,
            &secret.onion(),
            vec![secret.discovery().x25519_public()],
        )?;
        Ok(Invitation {
            deadline: Instant::now() + invite::VALID_FOR,
            node: self.clone(),
            owner,
            secret,
            listener,
        })
    }
    /// Toglie un dispositivo e chiude subito i suoi collegamenti.
    /// Tutti gli altri cambiano indirizzo: quelli che conosceva non gli servono piu'.
    pub async fn remove(&self, name: &str, password: Option<&str>) -> Result<()> {
        let owner = self.owner_key(password).await?;
        let _guard = self.0.updating.lock().await;
        let r = self.roster();
        let d = r.named(name)?;
        if d.id == r.owner_device {
            return user("il dispositivo del proprietario non si può togliere");
        }
        let rest = r.devices.iter().filter(|x| x.id != d.id).cloned().collect();
        self.install(r.next(rest, &owner)?)
    }
    /// Rende raggiungibile da tutti gli altri dispositivi un servizio di questo PC.
    pub fn expose(&self, port: u16) -> Result<()> {
        self.set_service(port, None)
    }
    /// Come [`Node::expose`], ma solo per i dispositivi indicati. Sostituisce
    /// la scelta precedente per quella porta.
    pub fn expose_to(&self, port: u16, devices: &[String]) -> Result<()> {
        let r = self.roster();
        let mut only = vec![];
        for name in devices {
            let id = r.named(name)?.id;
            if id == self.0.me {
                return user("questo è il dispositivo su cui sei già");
            }
            if !only.contains(&id) {
                only.push(id);
            }
        }
        if only.is_empty() {
            return user("indica almeno un dispositivo");
        }
        self.set_service(port, Some(only))
    }
    fn set_service(&self, port: u16, only: Option<Vec<DeviceId>>) -> Result<()> {
        if port == 0 {
            return user("la porta 0 non è valida");
        }
        let new = Service { port, only };
        let mut before = None;
        self.settings(|s| {
            before = s.exposed.iter().find(|e| e.port == port).cloned();
            s.exposed.retain(|e| e.port != port);
            s.exposed.push(new.clone());
            s.exposed.sort_unstable_by_key(|e| e.port);
        })?;
        if let Some(old) = before {
            self.close_links(|id| old.allows(id) && !new.allows(id));
        }
        Ok(())
    }
    pub fn unexpose(&self, port: u16) -> Result<()> {
        if !lock(&self.0.settings)
            .exposed
            .iter()
            .any(|e| e.port == port)
        {
            return user(format!("la porta {port} non era esposta"));
        }
        self.settings(|s| s.exposed.retain(|e| e.port != port))?;
        self.close_links(|_| true);
        Ok(())
    }
    /// I canali gia' aperti non devono sopravvivere a un permesso tolto.
    fn close_links(&self, whose: impl Fn(&DeviceId) -> bool) {
        for l in lock(&self.0.links).iter().filter(|l| whose(&l.peer)) {
            l.close();
        }
    }
    /// Apre su 127.0.0.1 il servizio di un altro dispositivo. Senza `local`
    /// prova la stessa porta e, se e' occupata, ne sceglie una libera.
    pub async fn connect(&self, device: &str, port: u16, local: Option<u16>) -> Result<Forward> {
        if self.roster().named(device)?.id == self.0.me {
            return user("questo è il dispositivo su cui sei già");
        }
        if let Some(f) = lock(&self.0.settings)
            .forwards
            .iter()
            .find(|f| f.device == device && f.port == port && local.is_none_or(|l| l == f.local))
        {
            return Ok(f.clone());
        }
        let mut f = Forward {
            device: device.into(),
            port,
            local: local.unwrap_or(port),
        };
        f.local = match self.start_forward(&f).await {
            Ok(p) => p,
            Err(_) if local.is_none() => {
                self.start_forward(&Forward {
                    local: 0,
                    ..f.clone()
                })
                .await?
            }
            Err(e) => return user(format!("non posso usare la porta locale {}: {e}", f.local)),
        };
        self.settings(|s| s.forwards.push(f.clone()))?;
        Ok(f)
    }
    pub fn disconnect(&self, device: &str, port: u16) -> Result<()> {
        let mut found = false;
        self.settings(|s| {
            s.forwards.retain(|f| {
                let hit = f.device == device && f.port == port;
                if hit {
                    found = true;
                    lock(&self.0.forwards).remove(&f.local);
                }
                !hit
            })
        })?;
        if found {
            Ok(())
        } else {
            user(format!("non c'era nessun collegamento a {device}:{port}"))
        }
    }
    /// Per i programmi: apre un canale verso un servizio, senza porte locali.
    pub async fn open(&self, device: &str, port: u16) -> Result<Stream> {
        self.wait_fresh().await;
        let id = self.roster().named(device)?.id;
        let (s, reply) = self.ask(&id, &Request::Open(port)).await?;
        match reply {
            Reply::Ok => Ok(s),
            Reply::Denied(why) => user(format!("{device}: {}", why.escape_debug())),
            Reply::News(_) => Err(Error::Security("risposta inattesa")),
        }
    }

    // ---------- elenco ----------

    /// La chiave del proprietario, in memoria solo per l'operazione richiesta.
    async fn owner_key(&self, password: Option<&str>) -> Result<Seed> {
        match &self.0.keys.owner {
            Some(k) if self.roster().owner_device == self.0.me => {
                let k = k.clone();
                let p = password.map(|p| zeroize::Zeroizing::new(p.to_owned()));
                // aprire la chiave tiene occupato un processore: non qui
                tokio::task::spawn_blocking(move || k.open(p.as_ref().map(|p| p.as_str())))
                    .await
                    .map_err(|_| Error::Closed)?
            }
            _ => user("solo il dispositivo del proprietario può farlo"),
        }
    }
    fn settings(&self, change: impl FnOnce(&mut Settings)) -> Result<()> {
        let mut s = lock(&self.0.settings);
        let mut new = s.clone();
        change(&mut new);
        self.0.store.save(SETTINGS, &new)?;
        *s = new;
        Ok(())
    }
    async fn add(&self, d: Device, address: Signed, owner: &Seed) -> Result<()> {
        let _guard = self.0.updating.lock().await;
        let r = self.roster();
        let mut all = r.devices.clone();
        let id = d.id;
        all.push(d);
        self.install(r.next(all, owner)?)?;
        self.learn([(id, address)].into())
    }
    /// Cio' che sappiamo. Prima gli indirizzi e poi l'elenco: cosi' nessuno riceve
    /// indirizzi nuovi insieme a un elenco che contiene ancora l'escluso.
    fn news(&self) -> News {
        let addresses = lock(&self.0.book)
            .iter()
            .map(|(id, a)| (*id, a.signed.clone()))
            .collect();
        News {
            addresses,
            roster: self.roster().signed.clone(),
        }
    }
    /// Novita' da un altro dispositivo: valgono solo se firmate e piu' recenti.
    async fn offer(&self, from: &DeviceId, n: News) -> Result<()> {
        let _guard = self.0.updating.lock().await;
        let mine = self.roster();
        if n.roster != mine.signed {
            let r = n.roster.verify(Some(&mine.network))?;
            if r.stamp() > mine.stamp() {
                self.install(r)?;
            }
        }
        let known = lock(&self.0.book).get(&self.0.me).cloned();
        if let Some(a) = known
            && n.addresses.get(&self.0.me) == Some(&a.signed)
        {
            lock(&self.0.knows_me).insert(*from, a.seq);
        }
        self.learn(n.addresses)?;
        self.tidy_addresses()
    }
    /// Segna che c'e' qualcosa di nuovo da raccontare agli altri.
    fn changed(&self) {
        let stamp = self.roster().stamp();
        self.0.news.send_modify(|n| *n = (n.0 + 1, stamp));
    }

    // ---------- indirizzi ----------

    fn learn(&self, addresses: Signatures) -> Result<()> {
        let r = self.roster();
        let mut changed = false;
        for (id, s) in addresses {
            let Some(d) = r.device(&id) else { continue };
            let known = lock(&self.0.book).get(&id).cloned();
            if known.as_ref().is_some_and(|a| a.signed == s) {
                continue;
            }
            let Ok(a) = Address::check(s, &d.sign) else {
                tracing::warn!("indirizzo non valido per «{}»: ignorato", d.name);
                continue;
            };
            if known.as_ref().is_some_and(|k| {
                // a parita' di numero, solo il titolare puo' decidere
                k.seq > a.seq || (k.seq == a.seq && id != self.0.me)
            }) {
                continue;
            }
            changed = true;
            if id == self.0.me {
                // gli altri ricordano un nostro indirizzo che qui non c'e' piu',
                // per esempio dopo il ripristino di una vecchia copia
                let mine = lock(&self.0.mine).after(a.seq);
                self.set_mine(mine)?;
                continue;
            }
            lock(&self.0.book).insert(id, a);
            if let Some(k) = known {
                self.0.transport.forget(&k.onion);
            }
        }
        if changed {
            self.changed();
            self.save_book()?;
        }
        Ok(())
    }
    fn save_book(&self) -> Result<()> {
        self.0.store.save(BOOK, &self.news().addresses)
    }
    fn set_mine(&self, m: Mine) -> Result<()> {
        let a = m.signed(&self.0.keys.sign)?;
        // su disco prima di dirlo in giro: dopo un riavvio bisogna ancora rispondere li'
        self.0.store.save(MINE, &m)?;
        *lock(&self.0.mine) = m;
        lock(&self.0.book).insert(self.0.me, a);
        self.refresh_listeners()
    }
    /// Se dall'ultima volta qualcuno e' stato tolto, serve un indirizzo che non conosce.
    fn renew_if_cut(&self) -> Result<()> {
        let r = self.roster();
        let mine = lock(&self.0.mine).clone();
        if r.device(&self.0.me).is_some() && mine.is_older_than(r.cut) {
            self.set_mine(mine.renewed(r.stamp()))?;
            tracing::info!("indirizzo cambiato");
        }
        Ok(())
    }
    /// Spegne i vecchi indirizzi quando nessuno ne ha piu' bisogno.
    fn tidy_addresses(&self) -> Result<()> {
        let mine = lock(&self.0.mine).clone();
        let everyone = {
            let (r, k) = (self.roster(), lock(&self.0.knows_me));
            r.devices
                .iter()
                .all(|d| d.id == self.0.me || k.get(&d.id) == Some(&mine.seq))
        };
        match mine.tidy(everyone) {
            Some(m) => self.set_mine(m),
            None => Ok(()),
        }
    }
    /// Mette in vigore un elenco. Chi non c'e' piu' perde subito i collegamenti.
    fn install(&self, r: Roster) -> Result<()> {
        // prima la sicurezza, poi il disco: un disco pieno non deve salvare l'escluso
        let r = Arc::new(r);
        self.0.roster.send_replace(r.clone());
        self.close_links(|id| r.device(id).is_none());
        lock(&self.0.book).retain(|id, _| r.device(id).is_some());
        let result = self.after_install(&r);
        self.changed();
        tracing::info!(
            "elenco versione {}: {} dispositivi",
            r.version,
            r.devices.len()
        );
        result
    }
    fn after_install(&self, r: &Roster) -> Result<()> {
        self.refresh_listeners()?;
        self.0.store.save(ROSTER, &r.signed)?;
        self.settings(|s| {
            s.forwards.retain(|f| {
                let keep = r.named(&f.device).is_ok();
                if !keep {
                    lock(&self.0.forwards).remove(&f.local);
                }
                keep
            });
            // un servizio aperto solo all'escluso si chiude: non diventa di tutti
            s.exposed.retain_mut(|e| {
                e.only.as_mut().is_none_or(|o| {
                    o.retain(|id| r.device(id).is_some());
                    !o.is_empty()
                })
            });
        })?;
        self.renew_if_cut()?;
        self.save_book()
    }
    /// Solo i dispositivi dell'elenco possono scoprire i nostri indirizzi.
    fn refresh_listeners(&self) -> Result<()> {
        let r = self.roster();
        let allowed: Vec<_> = r
            .devices
            .iter()
            .filter(|d| d.id != self.0.me)
            .map(|d| d.discovery)
            .collect();
        let mine = lock(&self.0.mine).clone();
        let wanted: HashMap<String, &Seed> = if allowed.is_empty() || r.device(&self.0.me).is_none()
        {
            HashMap::new()
        } else {
            mine.listening().map(|s| (s.onion(), s)).collect()
        };
        let mut on = lock(&self.0.listeners);
        on.retain(|onion, _| wanted.contains_key(onion));
        for (onion, seed) in wanted {
            if let Some((tx, _)) = on.get(&onion) {
                tx.send_if_modified(|a| (*a != allowed).then(|| *a = allowed.clone()).is_some());
                continue;
            }
            // Tor vuole un nome per ogni indirizzo: uno che non lo riveli nei registri
            let hash = data_encoding::HEXLOWER.encode(&Sha256::digest(&onion)[..6]);
            let l =
                self.0
                    .transport
                    .listen(&format!("straylight-{hash}"), seed, allowed.clone())?;
            on.insert(onion, (l.allowed, l.stop));
            self.spawn(self.clone().accept(l.incoming));
        }
        Ok(())
    }
    /// Passa elenco e indirizzi agli altri e chiede i loro. Dopo ogni modifica riprova
    /// con chi non l'ha ancora ricevuta.
    async fn keep_in_sync(self) {
        let mut plan: HashMap<DeviceId, (Instant, Duration)> = HashMap::new();
        let gate = Instant::now() + GATE_TIME;
        let mut first_round = true;
        let mut news = self.0.news.subscribe();
        let mut told = news.borrow().1;
        loop {
            // un elenco nuovo va detto subito, gli indirizzi possono viaggiare insieme
            if news.borrow().1 == told && news.borrow().0 > 1 {
                sleep(GATHER).await;
            }
            let (now_at, stamp) = *news.borrow_and_update();
            told = stamp;
            let r = self.roster();
            plan.retain(|id, _| r.device(id).is_some());
            let mut due = vec![];
            for d in r.devices.iter().filter(|d| d.id != self.0.me) {
                let p = plan.entry(d.id).or_insert((Instant::now(), RETRY_MIN));
                let known = lock(&self.0.acked).get(&d.id) == Some(&now_at);
                if !known && p.0 > Instant::now() + p.1 {
                    *p = (Instant::now(), RETRY_MIN); // novita': avvisa subito
                }
                if p.0 <= Instant::now() {
                    due.push(d.id);
                }
            }
            let slots = Arc::new(Semaphore::new(4));
            let round = futures::future::join_all(due.iter().map(|id| {
                let (me, slots) = (self.clone(), slots.clone());
                async move {
                    let _slot = slots.acquire().await;
                    let ok = me.sync_with(id).await;
                    if ok.is_ok() {
                        me.0.fresh.send_replace(true);
                    }
                    (*id, ok)
                }
            }));
            // una modifica durante il giro non deve aspettare i dispositivi spenti
            let round = tokio::select! {
                x = round => x,
                _ = news.wait_for(|n| n.1 != stamp) => { continue }
                () = tokio::time::sleep_until(gate), if first_round => { first_round = false; self.0.fresh.send_replace(true); continue }
            };
            first_round = false;
            self.0.fresh.send_replace(true);
            for (id, ok) in round {
                let p = plan.entry(id).or_insert((Instant::now(), RETRY_MIN));
                *p = match ok {
                    Ok(()) => (Instant::now() + SYNC_EVERY, RETRY_MIN),
                    Err(e) => {
                        tracing::debug!(?id, "elenco non scambiato: {e}");
                        (Instant::now() + p.1, (p.1 * 2).min(RETRY_MAX))
                    }
                };
            }
            if news.borrow().0 != now_at {
                continue; // novita' arrivate durante il giro
            }
            let next = plan
                .values()
                .map(|p| p.0)
                .min()
                .unwrap_or_else(|| Instant::now() + SYNC_EVERY);
            tokio::select! { () = tokio::time::sleep_until(next) => {}, _ = news.changed() => {} }
        }
    }
    async fn sync_with(&self, id: &DeviceId) -> Result<()> {
        let (_, reply) = self.ask(id, &Request::Sync(Box::new(self.news()))).await?;
        let Reply::News(theirs) = reply else {
            return Err(Error::Security("risposta inattesa"));
        };
        self.offer(id, (*theirs).clone()).await?;
        if *id == self.roster().owner_device {
            self.settings(|s| s.confirmed = now())?;
        }
        let at = self.0.news.borrow().0;
        if *theirs != self.news() {
            return Err(Error::Timeout("novità non ancora uguali"));
        }
        lock(&self.0.acked).insert(*id, at);
        Ok(())
    }
    async fn wait_fresh(&self) {
        let _ = self.0.fresh.subscribe().wait_for(|f| *f).await;
    }

    // ---------- collegamenti ----------

    fn live(&self, id: &DeviceId) -> Option<Arc<Link>> {
        let mut links = lock(&self.0.links);
        links.retain(|l| l.is_open());
        links.iter().rev().find(|l| l.peer == *id).cloned()
    }
    /// Il collegamento con un dispositivo. Vale il primo che arriva: la nostra
    /// chiamata oppure la sua, se nel frattempo ci ha chiamato lui.
    async fn link_to(&self, id: &DeviceId) -> Result<Arc<Link>> {
        let mut news = self.0.arrived.subscribe();
        let theirs = async {
            loop {
                if let Some(l) = self.live(id) {
                    return l;
                }
                let _ = news.changed().await;
            }
        };
        tokio::select! { biased; l = theirs => Ok(l), r = self.dial(id) => r }
    }
    async fn dial(&self, id: &DeviceId) -> Result<Arc<Link>> {
        let one = lock(&self.0.dialing).entry(*id).or_default().clone();
        let _one = one.lock().await; // una chiamata alla volta per dispositivo
        if let Some(l) = self.live(id) {
            return Ok(l);
        }
        let r = self.roster();
        let d = r
            .device(id)
            .ok_or(Error::Security("dispositivo non registrato"))?;
        let onion = lock(&self.0.book).get(&d.id).map(|a| a.onion.clone());
        let onion = onion.ok_or(Error::Timeout("indirizzo non ancora noto"))?;
        let dial = async {
            let io = self
                .0
                .transport
                .connect(&onion, &self.0.keys.discovery)
                .await?;
            channel::dial(io, &r.network, &self.0.keys.device, id).await
        };
        let io = timeout(DIAL_TIME, dial)
            .await
            .map_err(|_| Error::Timeout("dispositivo non raggiungibile"))??;
        self.register(io, *id, true)
    }
    fn register(
        &self,
        io: tokio::io::DuplexStream,
        id: DeviceId,
        dialed: bool,
    ) -> Result<Arc<Link>> {
        let (link, inbound) = Link::new(io, id, dialed);
        lock(&self.0.links).push(link.clone());
        // ricontrolla dopo l'inserimento: l'elenco puo' essere cambiato nel frattempo
        if self.roster().device(&id).is_none() || self.0.stop.is_cancelled() {
            link.close();
            return Err(Error::Security("dispositivo non registrato"));
        }
        self.spawn(self.clone().serve_link(link.clone(), inbound));
        self.0.arrived.send_replace(());
        Ok(link)
    }
    async fn ask(&self, id: &DeviceId, q: &Request) -> Result<(Stream, Reply)> {
        let link = self.link_to(id).await?;
        *lock(&link.last_used) = Instant::now();
        let talk = async {
            let mut s = link.open().await?;
            channel::send(&mut s, q).await?;
            let reply = channel::receive(&mut s).await?;
            Ok((s, reply))
        };
        // l'altro puo' dover prima ricontrollare l'elenco
        let limit = if matches!(q, Request::Open(_)) {
            REPLY_TIME + GATE_TIME
        } else {
            REPLY_TIME
        };
        match timeout(limit, talk).await {
            Ok(r) => r,
            Err(_) => {
                link.close(); // muto: la prossima volta se ne apre uno nuovo
                Err(Error::Timeout("dispositivo non raggiungibile"))
            }
        }
    }
    async fn accept(self, mut incoming: mpsc::Receiver<BoxIo>) {
        let slots = Arc::new(Semaphore::new(32));
        while let Some(io) = incoming.recv().await {
            let Ok(slot) = slots.clone().try_acquire_owned() else {
                continue;
            };
            let me = self.clone();
            self.spawn(async move {
                let _slot = slot;
                let network = me.roster().network.clone();
                let r = channel::answer(io, &network, &me.0.keys.device, |id| {
                    me.roster().device(id).is_some()
                })
                .await;
                match r.and_then(|(io, id)| me.register(io, id, false)) {
                    Ok(l) => tracing::debug!(peer = ?l.peer, "collegato"),
                    Err(e) => tracing::info!("ingresso rifiutato: {e}"),
                }
            });
        }
    }
    async fn serve_link(self, link: Arc<Link>, mut inbound: mpsc::Receiver<Stream>) {
        while let Some(s) = inbound.recv().await {
            let (me, link) = (self.clone(), link.clone());
            self.spawn(async move {
                if let Err(e) = me.serve_stream(&link, s).await {
                    tracing::debug!("canale: {e}");
                }
            });
        }
    }
    async fn serve_stream(&self, link: &Link, mut s: Stream) -> Result<()> {
        let q = timeout(REPLY_TIME, channel::receive(&mut s))
            .await
            .map_err(|_| Error::Timeout("richiesta"))??;
        match q {
            Request::Ping => channel::send(&mut s, &Reply::Ok).await,
            Request::Sync(n) => {
                self.offer(&link.peer, *n).await?;
                channel::send(&mut s, &Reply::News(Box::new(self.news()))).await
            }
            Request::Open(port) => {
                *lock(&link.last_used) = Instant::now();
                self.wait_fresh().await;
                if self.roster().device(&link.peer).is_none() {
                    return Err(Error::Security("dispositivo non registrato"));
                }
                let allowed = lock(&self.0.settings)
                    .exposed
                    .iter()
                    .any(|e| e.port == port && e.allows(&link.peer));
                if !allowed {
                    return channel::send(
                        &mut s,
                        &Reply::Denied(format!(
                            "la porta {port} non è aperta a questo dispositivo"
                        )),
                    )
                    .await;
                }
                let Ok(mut tcp) = local::connect(port).await else {
                    return channel::send(
                        &mut s,
                        &Reply::Denied(format!("il servizio sulla porta {port} è spento")),
                    )
                    .await;
                };
                channel::send(&mut s, &Reply::Ok).await?;
                copy_bidirectional(&mut s, &mut tcp).await?;
                Ok(())
            }
        }
    }
    /// Tiene vivi i collegamenti che servono, lascia andare quelli inutili.
    async fn keep_links(self) {
        let mut pinged: HashMap<DeviceId, Instant> = HashMap::new();
        loop {
            sleep(Duration::from_secs(15)).await;
            {
                let _guard = self.0.updating.lock().await;
                if let Err(e) = self.tidy_addresses() {
                    tracing::warn!("vecchi indirizzi: {e}");
                }
            }
            let wanted: Vec<_> = {
                let (r, s) = (self.roster(), lock(&self.0.settings));
                s.forwards
                    .iter()
                    .filter_map(|f| r.named(&f.device).ok().map(|d| d.id))
                    .collect()
            };
            let links = lock(&self.0.links).clone();
            for l in links.into_iter().filter(|l| l.is_open()) {
                let idle = l.active() == 0 && lock(&l.last_used).elapsed() > IDLE;
                if l.dialed && idle && !wanted.contains(&l.peer) {
                    l.close();
                } else if l.dialed && pinged.get(&l.peer).is_none_or(|t| t.elapsed() > PING_EVERY) {
                    pinged.insert(l.peer, Instant::now());
                    self.spawn(async move {
                        let ping = async {
                            let mut s = l.open().await?;
                            channel::send(&mut s, &Request::Ping).await?;
                            channel::receive::<_, Reply>(&mut s).await
                        };
                        if !matches!(timeout(REPLY_TIME, ping).await, Ok(Ok(Reply::Ok))) {
                            l.close();
                        }
                    });
                }
            }
        }
    }
    async fn start_forward(&self, f: &Forward) -> Result<u16> {
        let listener = local::listen(f.local).await?;
        let port = listener.local_addr()?.port();
        let stop = self.0.stop.child_token();
        lock(&self.0.forwards).insert(port, stop.clone().drop_guard());
        let (me, f, inner) = (self.clone(), f.clone(), stop.clone());
        tokio::spawn(stop.run_until_cancelled_owned(async move {
            me.spawn_warm(&f, &inner);
            while let Ok((mut tcp, _)) = listener.accept().await {
                let (me, f) = (me.clone(), f.clone());
                tokio::spawn(inner.clone().run_until_cancelled_owned(async move {
                    match me.open(&f.device, f.port).await {
                        Ok(mut s) => drop(copy_bidirectional(&mut tcp, &mut s).await),
                        Err(e) => tracing::warn!("{}:{}: {e}", f.device, f.port),
                    }
                }));
            }
        }));
        Ok(port)
    }
    /// Prepara il collegamento prima che serva e lo rifa' se cade.
    fn spawn_warm(&self, f: &Forward, stop: &CancellationToken) {
        let (me, name) = (self.clone(), f.device.clone());
        tokio::spawn(stop.clone().run_until_cancelled_owned(async move {
            let mut wait = RETRY_MIN;
            loop {
                let Ok(id) = me.roster().named(&name).map(|d| d.id) else {
                    return;
                };
                match me.link_to(&id).await {
                    Ok(l) => {
                        wait = RETRY_MIN;
                        l.closed.cancelled().await;
                        sleep(Duration::from_secs(1)).await;
                    }
                    Err(_) => {
                        sleep(wait).await;
                        wait = (wait * 2).min(Duration::from_secs(300));
                    }
                }
            }
        }));
    }
}

/// Un invito in attesa del nuovo dispositivo.
pub struct Invitation {
    node: Node,
    owner: Seed,
    secret: Secret,
    listener: Listener,
    deadline: Instant,
}
impl Invitation {
    /// Il codice da dare al nuovo dispositivo. E' un segreto.
    pub fn code(&self) -> String {
        self.secret.code().to_string()
    }
    /// Aspetta il nuovo dispositivo. L'invito si consuma comunque vada.
    pub async fn wait(mut self) -> Result<Candidate> {
        let found = async {
            loop {
                let io = self.listener.incoming.recv().await.ok_or(Error::Closed)?;
                match channel::invite(
                    io,
                    &self.node.0.keys.device,
                    self.secret.psk().bytes(),
                    false,
                )
                .await
                {
                    Ok(c) => return Ok::<_, Error>(c),
                    Err(e) => tracing::info!("invito, tentativo non valido: {e}"),
                }
            }
        };
        let mut channel = match tokio::time::timeout_at(self.deadline, found).await {
            Ok(c) => c?,
            Err(_) => return user("l'invito è scaduto senza che nessuno lo usasse"),
        };
        let (number, h) = invite::owner(&mut channel).await?;
        let device = Device {
            name: h.name,
            id: channel.peer,
            discovery: h.discovery,
            sign: h.sign,
        };
        let mut c = Candidate {
            node: self.node,
            owner: self.owner,
            address: h.address,
            device,
            number,
            channel,
            _stop: self.listener.stop,
        };
        // problemi evidenti: si dicono subito a entrambi
        let r = c.node.roster();
        let problem = if check_name(&c.device.name).is_err() {
            Some("il nome del dispositivo non va bene")
        } else if r.named(&c.device.name).is_ok() {
            Some("esiste già un dispositivo con questo nome")
        } else if Address::check(c.address.clone(), &c.device.sign).is_err() {
            Some("l'indirizzo del dispositivo non è valido")
        } else {
            None
        };
        if let Some(p) = problem {
            c.say(&Verdict::Refused(p.into())).await;
            return user(format!("{p}: crea un nuovo invito"));
        }
        Ok(c)
    }
}

/// Un dispositivo che chiede di entrare: serve la conferma del proprietario.
pub struct Candidate {
    node: Node,
    owner: Seed,
    device: Device,
    address: Signed,
    number: String,
    channel: InviteChannel,
    _stop: DropGuard,
}
impl Candidate {
    pub fn name(&self) -> &str {
        &self.device.name
    }
    /// Deve essere uguale a quello mostrato sull'altro schermo.
    pub fn number(&self) -> &str {
        &self.number
    }
    async fn say(&mut self, v: &Verdict) {
        if channel::send(&mut self.channel.io, v).await.is_ok() {
            let _ = timeout(
                Duration::from_secs(5),
                channel::receive::<_, Joined>(&mut self.channel.io),
            )
            .await;
        }
    }
    pub async fn accept(mut self) -> Result<()> {
        self.node
            .add(self.device.clone(), self.address.clone(), &self.owner)
            .await?;
        let welcome = Verdict::Welcome(Box::new(self.node.news()));
        let talk = async {
            channel::send(&mut self.channel.io, &welcome).await?;
            channel::receive::<_, Joined>(&mut self.channel.io).await?;
            channel::send(&mut self.channel.io, &Joined).await
        };
        match timeout(REPLY_TIME, talk).await {
            Ok(Ok(())) => Ok(()),
            _ => user(format!(
                "«{}» è registrato ma non ha confermato: se non si collega, toglilo e invitalo di nuovo",
                self.device.name
            )),
        }
    }
    pub async fn refuse(mut self) {
        self.say(&Verdict::Refused(
            "i numeri non coincidono o non ti ha riconosciuto".into(),
        ))
        .await;
    }
}

#[cfg(test)]
#[path = "node_tests.rs"]
mod tests;
