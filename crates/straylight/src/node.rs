//! A running device: list, links, exposed services.
mod join;
mod links;
mod list;
mod meet;
mod status;
mod streams;
mod web;

pub use join::{Candidate, Invitation, Joining};
pub use status::{DeviceStatus, DirectState, Exposure, Forward, NetworkStatus};

use crate::address::{Address, Mine, News, Signatures};
use crate::channel::{self, BoxIo};
use crate::direct::Card;
use crate::error::{Error, Result, user};
use crate::keys::{DeviceId, DeviceKeys, OwnerKey, Seed, Signed, from_code, to_code};
use crate::link::{Link, Stream as Raw, Traffic};
use crate::names::{self, Authority, Names};
use crate::resume::{self, MAX_LANES, RESUME_FOR, Stream};
use crate::roster::{Device, MAX_DEVICES, Mode, Roster, SignedRoster, check_name, now};
use crate::store::Store;
use crate::transport::{Listener, Transport};
use crate::{local, tor::Tor};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, copy_bidirectional};
use tokio::sync::{Mutex as AsyncMutex, Semaphore, mpsc, watch};
use tokio::time::{Instant, sleep, timeout};
use tokio_util::sync::{CancellationToken, DropGuard};

const KEYS: &str = "keys.json";
const ROSTER: &str = "devices.json";
const SETTINGS: &str = "settings.json";
const MINE: &str = "address.json";
const BOOK: &str = "addresses.json";
const WEB: &str = "web-certificate.json";
/// Open while this lives, and what to wait for before the ports are free again.
type Doors = (DropGuard, Vec<tokio::task::JoinHandle<Option<()>>>);

const DIAL_TIME: Duration = Duration::from_secs(75);
/// A call usually takes 3-10 s. After this long we also try another path; the first wins.
const NEXT_CALL: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 15_000 });
const MOST_CALLS: usize = 3;
/// After a network drop Tor may refuse at once for a minute or two: ask again this often.
const ASK_TOR_AGAIN: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 3000 });
const REPLY_TIME: Duration = Duration::from_secs(30);
/// After a restart, how long at most we ask the others whether the list changed.
const GATE_TIME: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 90 });
/// Seconds during which a list confirmed by the owner counts as just read.
const JUST_CONFIRMED: u64 = if cfg!(test) { 0 } else { 120 };
const SYNC_EVERY: Duration = Duration::from_secs(30 * 60);
const RETRY_MIN: Duration = Duration::from_millis(if cfg!(test) { 200 } else { 5000 });
/// The longest a device that missed an address change waits to be called.
const RETRY_MAX: Duration = Duration::from_secs(5 * 60);
/// Gathers several new addresses into one round of updates.
const GATHER: Duration = Duration::from_millis(if cfg!(test) { 10 } else { 1000 });
/// How often links are looked at, and pinged if in use.
const LOOK_EVERY: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 5000 });
const PING_EVERY: Duration = Duration::from_secs(45);
/// A link completely silent for this long after a ping is dead. A slow one still delivers bytes.
const DEAD_AFTER: Duration = Duration::from_millis(if cfg!(test) { 1000 } else { 12_000 });
/// Whoever called pings at least every `PING_EVERY`: past this, they are gone.
const ABANDONED: Duration = Duration::from_secs(180);
/// Per device, towards us.
const MAX_STREAMS: usize = 256;
/// Per device, towards us. It normally has a few, plus some dead ones after network trouble.
const MAX_LINKS: usize = 16;
const IDLE: Duration = Duration::from_secs(180);
/// A transfer is big after this much without a pause...
const BIG: u64 = 512 * 1024;
const LOOK_AT_TRANSFER: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 250 });
/// ...or after this long: it is on a slow path.
const SLOW: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 4000 });
/// The count restarts this often: an endless trickle is not a big transfer.
const COUNT_FOR: Duration = Duration::from_millis(if cfg!(test) { 1000 } else { 12_000 });
/// Per device and hour. Every path shows us to a few more relays: a sender must not control how
/// many.
const EXTRA_PER_HOUR: usize = 24;
/// After a failure to open extra paths. Doubles each time.
const EXTRA_RETRY: Duration = Duration::from_millis(if cfg!(test) { 500 } else { 15_000 });
/// Per device, towards us: these use more memory.
const MAX_WIDE: usize = 8;

/// Without Tor for this long, direct connections close too.
const DIRECT_WITHOUT_TOR: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 60 });

/// Identities, not names: a new device reusing a name does not inherit permissions.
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
    #[serde(default)]
    names: Names,
}

#[derive(Serialize, Deserialize)]
enum Request {
    Sync(Box<News>),
    /// `again`: the stream already exists, `got` is how much of it has arrived.
    Open {
        port: u16,
        id: StreamId,
        got: u64,
        again: bool,
    },
    Ping,
    /// One more lane for a stream. Version 0.3.0 hangs up: then we stay on one path.
    Lane {
        port: u16,
        id: StreamId,
        got: u64,
    },
    /// May we meet without Tor? Carries no address: those come only after a yes.
    Direct,
}
type StreamId = [u8; 16];
struct Session {
    handle: resume::Handle,
    /// the port, if the service is ours
    serves: Option<u16>,
}
#[derive(Serialize, Deserialize)]
enum Reply {
    Ok,
    News(Box<News>),
    Denied(String),
    /// how much of the stream has arrived
    Open(u64),
    Direct(Card),
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Main,
    /// one more path for a big transfer
    Extra,
    /// not over Tor
    Direct,
}

/// held while the list or the addresses change
type Turn = tokio::sync::OwnedMutexGuard<()>;
/// who can discover the address, and its off switch
type Listening = (watch::Sender<Vec<crate::keys::Key>>, DropGuard);

struct Inner {
    store: Store,
    keys: DeviceKeys,
    me: DeviceId,
    transport: Arc<dyn Transport>,
    roster: watch::Sender<Arc<Roster>>,
    settings: Mutex<Settings>,
    /// one writer at a time, while the others go on reading
    saving: Mutex<()>,
    links: Mutex<Vec<Arc<Link>>>,
    sessions: Mutex<HashMap<(DeviceId, StreamId), Session>>,
    /// fires when a link comes up, whoever started it
    arrived: watch::Sender<()>,
    dialing: Mutex<HashMap<DeviceId, Arc<AsyncMutex<()>>>>,
    paths: AtomicUsize,
    dialing_extra: Mutex<HashMap<DeviceId, Arc<AsyncMutex<()>>>>,
    /// when we opened extra paths, towards whom
    opened: Mutex<HashMap<DeviceId, Vec<Instant>>>,
    extra_failures: Mutex<HashMap<DeviceId, u32>>,
    /// devices whose version only knows one path
    narrow: Mutex<HashSet<DeviceId>>,
    /// want a single path; forgotten when they connect again
    one_path: Mutex<HashSet<DeviceId>>,
    traffic: Mutex<HashMap<DeviceId, Arc<Traffic>>>,
    /// devices that may learn our IP address; never saved
    direct: Mutex<HashSet<DeviceId>>,
    /// when to try a direct connection again, and failures so far
    direct_tries: Mutex<HashMap<DeviceId, (Instant, u32)>>,
    /// how the last attempt went, for the person
    direct_states: Mutex<HashMap<DeviceId, DirectState>>,
    /// fires when direct connections are allowed: try at once
    allowed: tokio::sync::Notify,
    /// held while a direct connection is being agreed
    asking: Mutex<HashMap<DeviceId, Arc<AsyncMutex<()>>>>,
    meeting: Mutex<HashMap<DeviceId, Arc<AsyncMutex<()>>>>,
    book: Mutex<BTreeMap<DeviceId, Address>>,
    mine: Mutex<Mine>,
    /// grows with every piece of news; next to it, the list version
    news: watch::Sender<(u64, (u64, u64))>,
    /// how far each device has caught up with the news
    acked: Mutex<HashMap<DeviceId, u64>>,
    /// which of our addresses each device knows
    knows_me: Mutex<HashMap<DeviceId, u64>>,
    fresh: watch::Sender<bool>,
    listeners: Mutex<HashMap<String, Listening>>,
    forwards: Mutex<HashMap<u16, DropGuard>>,
    names: Mutex<Option<Doors>>,
    updating: Arc<AsyncMutex<()>>,
    stop: CancellationToken,
}

/// What a folder holds, running or not. See [`Node::saved`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SavedNetwork {
    pub network: String,
    /// The name of this device; `None` if it has been removed.
    pub device: Option<String>,
    /// Is this device the owner?
    pub owner: bool,
    /// How many devices there are, this one included.
    pub devices: usize,
}
/// A running device of the private network.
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
    // last on purpose: its presence means "this folder has a network"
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
        return user("there is no network here yet: use `stray create` or `stray join`");
    };
    let missing = || Error::User("some of the network's files are missing from this folder".into());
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
        Some(_) => {
            user("this device already belongs to a network: use a different folder for another one")
        }
        None => Ok(()),
    }
}

impl Node {
    /// The network in this folder, if there is one. Starts nothing and writes nothing.
    pub fn saved(dir: &Path) -> Result<Option<SavedNetwork>> {
        let store = Store::look(dir);
        if store.load::<Settings>(SETTINGS)?.is_none() {
            return Ok(None);
        }
        let Saved { keys, roster, .. } = load_network(&store)?;
        let me = keys.device.x25519_public();
        Ok(Some(SavedNetwork {
            device: roster.device(&me).map(|d| d.name.clone()),
            owner: roster.owner_device == me && keys.owner.is_some(),
            devices: roster.devices.len(),
            network: roster.network_name,
        }))
    }
    /// Deletes the network from this computer, keys included. Files that are not ours stay.
    /// The device must be stopped.
    pub fn delete(dir: &Path) -> Result<()> {
        // keys first. Settings last: until then the network is seen, and this can be repeated
        Store::open(dir)?.wipe(&[KEYS, WEB, MINE, BOOK, ROSTER, SETTINGS], &["tor"])
    }
    /// Creates a network. Returns the recovery key, shown only once. With a `password`, every
    /// invite and removal asks for it.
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

    /// Makes this device the owner, using the recovery key. Also for a forgotten password.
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
    /// Sets, changes or removes the owner password. The device must be stopped.
    pub fn set_password(dir: &Path, old: Option<&str>, new: Option<&str>) -> Result<()> {
        let store = Store::open(dir)?;
        let mut keys = load_network(&store)?.keys;
        let Some(owner) = &keys.owner else {
            return user("only the owner's device can do this");
        };
        keys.owner = Some(OwnerKey::new(&owner.open(old)?, new)?);
        store.save(KEYS, &keys)
    }

    /// Starts the device. Tor connects in the background.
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
            mut settings,
            mine,
            book,
        } = load_network(&store)?;
        // connections made before 0.5 have no name
        for f in settings.forwards.iter_mut().filter(|f| f.name.is_empty()) {
            f.name = f.usual_name();
        }
        let me = keys.device.x25519_public();
        if roster.device(&me).is_none() {
            return user("this device is no longer registered in the network");
        }
        let saved = settings.forwards.clone();
        let node = Self(Arc::new(Inner {
            store,
            me,
            transport,
            // the owner need not ask, nor does who just got the list from the owner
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
            saving: Mutex::default(),
            links: Mutex::default(),
            sessions: Mutex::default(),
            arrived: watch::Sender::new(()),
            dialing: Mutex::default(),
            paths: AtomicUsize::new(1),
            dialing_extra: Mutex::default(),
            opened: Mutex::default(),
            extra_failures: Mutex::default(),
            narrow: Mutex::default(),
            one_path: Mutex::default(),
            traffic: Mutex::default(),
            direct: Mutex::default(),
            direct_tries: Mutex::default(),
            direct_states: Mutex::default(),
            allowed: tokio::sync::Notify::new(),
            asking: Mutex::default(),
            meeting: Mutex::default(),
            acked: Mutex::default(),
            listeners: Mutex::default(),
            forwards: Mutex::default(),
            names: Mutex::default(),
            updating: Arc::default(),
            stop: CancellationToken::new(),
        }));
        // we may have stopped halfway through a removal
        node.renew_if_cut()?;
        node.refresh_listeners()?;
        node.spawn(node.clone().keep_in_sync());
        node.spawn(node.clone().keep_links());
        node.spawn(node.clone().try_when_allowed());
        for f in saved {
            if let Err(e) = node.start_forward(&f).await {
                tracing::warn!("local port {}: {e}", f.local);
            }
        }
        Ok(node)
    }
    /// Shuts everything down. The folder can be reused afterwards.
    pub async fn shutdown(self) {
        self.0.stop.cancel();
        for l in lock(&self.0.links).drain(..) {
            l.close();
        }
        lock(&self.0.listeners).clear();
        lock(&self.0.forwards).clear();
        lock(&self.0.names).take();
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
    /// Tor paths a big transfer may use at once, 1 (the default) to 4. More is faster on big files
    /// but takes more of what volunteers lend, and relays may slow down or refuse who overdoes it.
    /// The other device must allow it too.
    pub fn set_paths(&self, n: usize) {
        self.0.paths.store(n.clamp(1, MAX_LANES), Relaxed);
    }

    /// Removes a device and closes its links at once. The others change address, so the ones it
    /// knew become useless.
    pub async fn remove(&self, name: &str, password: Option<&str>) -> Result<()> {
        let owner = self.owner_key(password).await?;
        let turn = self.0.updating.clone().lock_owned().await;
        let r = self.roster();
        let d = r.named(name)?;
        if d.id == r.owner_device {
            return user("the owner's device cannot be removed");
        }
        let rest = r.devices.iter().filter(|x| x.id != d.id).cloned().collect();
        self.install(r.next(rest, &owner)?, turn).await.map(drop)
    }
    /// Makes a local service reachable from every other device.
    pub fn expose(&self, port: u16) -> Result<()> {
        self.set_service(port, None)
    }
    /// Like [`Node::expose`], for the given devices only. Replaces the previous choice.
    pub fn expose_to(&self, port: u16, devices: &[String]) -> Result<()> {
        let r = self.roster();
        let mut only = vec![];
        for name in devices {
            let id = r.named(name)?.id;
            if id == self.0.me {
                return user("this is the device you are already on");
            }
            if !only.contains(&id) {
                only.push(id);
            }
        }
        if only.is_empty() {
            return user("name at least one device");
        }
        self.set_service(port, Some(only))
    }
    fn set_service(&self, port: u16, only: Option<Vec<DeviceId>>) -> Result<()> {
        if port == 0 {
            return user("port 0 is not valid");
        }
        let new = Service { port, only };
        self.settings(|s| {
            s.exposed.retain(|e| e.port != port);
            s.exposed.push(new.clone());
            s.exposed.sort_unstable_by_key(|e| e.port);
        })?;
        self.cut_forbidden();
        Ok(())
    }
    pub fn unexpose(&self, port: u16) -> Result<()> {
        if !lock(&self.0.settings)
            .exposed
            .iter()
            .any(|e| e.port == port)
        {
            return user(format!("port {port} was not exposed"));
        }
        self.settings(|s| s.exposed.retain(|e| e.port != port))?;
        self.cut_forbidden();
        Ok(())
    }
    fn allowed(&self, port: u16, id: &DeviceId) -> bool {
        self.roster().device(id).is_some()
            && lock(&self.0.settings)
                .exposed
                .iter()
                .any(|e| e.port == port && e.allows(id))
    }
    /// Open links and streams must not outlive a permission, not even those waiting for a new
    /// link.
    fn cut_forbidden(&self) {
        let r = self.roster();
        for l in lock(&self.0.links).iter() {
            if r.device(&l.peer).is_none() {
                l.close();
            }
        }
        for ((id, _), s) in lock(&self.0.sessions).iter() {
            let fine = match s.serves {
                Some(port) => self.allowed(port, id),
                None => r.device(id).is_some(),
            };
            if !fine {
                s.handle.cut.cancel();
            }
        }
    }
    /// Opens another device's service on 127.0.0.1. Without `local`: the same port, or a free
    /// one.
    pub async fn connect(&self, device: &str, port: u16, local: Option<u16>) -> Result<Forward> {
        if self.roster().named(device)?.id == self.0.me {
            return user("this is the device you are already on");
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
            name: String::new(),
        };
        f.name = f.usual_name();
        if self.named(&f.name).is_some() {
            // long names may begin in the same way
            f.name = format!("service-{}", names::some_port());
        }
        f.local = match self.start_forward(&f).await {
            Ok(p) => p,
            Err(_) if local.is_none() => {
                self.start_forward(&Forward {
                    local: 0,
                    ..f.clone()
                })
                .await?
            }
            Err(e) => return user(format!("cannot use local port {}: {e}", f.local)),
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
            user(format!("there was no connection to {device}:{port}"))
        }
    }
    fn named(&self, name: &str) -> Option<Forward> {
        let s = lock(&self.0.settings);
        s.forwards.iter().find(|f| f.name == name).cloned()
    }
    /// Sets the web name of a service opened with [`Node::connect`]. Known only on this device.
    pub fn name_service(&self, device: &str, port: u16, name: &str) -> Result<()> {
        check_name(name)?;
        let is_it = |f: &Forward| f.device == device && f.port == port;
        if self.named(name).is_some_and(|f| !is_it(&f)) {
            return user(format!("“{name}” is already the name of another service"));
        }
        let mut found = false;
        self.settings(|s| {
            for f in s.forwards.iter_mut().filter(|f| is_it(f)) {
                found = true;
                f.name = name.into();
            }
        })?;
        if found {
            Ok(())
        } else {
            user(format!("there is no connection to {device}:{port}"))
        }
    }
}

#[cfg(test)]
mod tests;
