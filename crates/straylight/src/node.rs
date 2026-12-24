//! A running device: list, links, exposed services.
use crate::address::{Address, Mine, News, Signatures};
use crate::channel::{self, BoxIo, InviteChannel};
use crate::error::{Error, Result, user};
use crate::invite::{self, Hello, Joined, Secret, Verdict};
use crate::keys::{DeviceId, DeviceKeys, OwnerKey, Seed, Signed, from_code, to_code};
use crate::link::{Link, Stream as Raw};
use crate::resume::{self, MAX_LANES, RESUME_FOR, Stream};
use crate::roster::{Device as Entry, MAX_DEVICES, Mode, Roster, SignedRoster, check_name, now};
use crate::store::Store;
use crate::transport::{Listener, Transport};
use crate::{local, tor::Tor};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::io::copy_bidirectional;
use tokio::sync::{Mutex as AsyncMutex, Semaphore, mpsc, watch};
use tokio::time::{Instant, sleep, timeout};
use tokio_util::sync::{CancellationToken, DropGuard};

const KEYS: &str = "keys.json";
const ROSTER: &str = "devices.json";
const SETTINGS: &str = "settings.json";
const MINE: &str = "address.json";
const BOOK: &str = "addresses.json";

const DIAL_TIME: Duration = Duration::from_secs(75);
/// When joining, retrying soon beats hanging on a broken path.
const INVITE_DIAL_TIME: Duration = Duration::from_secs(25);
const REPLY_TIME: Duration = Duration::from_secs(30);
/// After a restart we ask the others whether the list changed, at most for this long.
const GATE_TIME: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 90 });
/// seconds during which a list confirmed by the owner counts as just read
const JUST_CONFIRMED: u64 = if cfg!(test) { 0 } else { 120 };
const SYNC_EVERY: Duration = Duration::from_secs(30 * 60);
const RETRY_MIN: Duration = Duration::from_millis(if cfg!(test) { 200 } else { 5000 });
/// Whoever comes back after everybody moved has to wait to be called:
/// this is the longest wait.
const RETRY_MAX: Duration = Duration::from_secs(5 * 60);
/// Gathers several new addresses into one round of updates.
const GATHER: Duration = Duration::from_millis(if cfg!(test) { 10 } else { 1000 });
/// How often links are looked at. Those in use are also asked for a sign of life.
const LOOK_EVERY: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 5000 });
const PING_EVERY: Duration = Duration::from_secs(45);
/// After a ping, a link that stays completely silent for this long is dead. A slow
/// one is not: its bytes keep coming, even if the answer is stuck behind a big file.
const DEAD_AFTER: Duration = Duration::from_millis(if cfg!(test) { 1000 } else { 12_000 });
/// Whoever called pings at least every `PING_EVERY`: past this, they are gone.
const ABANDONED: Duration = Duration::from_secs(180);
/// Streams a single device can have open towards us.
const MAX_STREAMS: usize = 256;
const IDLE: Duration = Duration::from_secs(180);
/// A transfer is big once this much has gone through without a pause.
const BIG: u64 = 512 * 1024;
const LOOK_AT_TRANSFER: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 250 });
/// A transfer that has gone on for this long needs help even if it is not big yet:
/// it is on a slow path.
const SLOW: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 4000 });
/// The count starts again this often: a trickle that never ends is not a big transfer.
const COUNT_FOR: Duration = Duration::from_millis(if cfg!(test) { 1000 } else { 12_000 });
/// Extra paths we open towards a device in one hour. Every path shows a few more
/// relays that we exist: whoever sends us data must not be able to make us open many.
const EXTRA_PER_HOUR: usize = 24;
/// After extra paths could not be opened: doubles each time, so that a device that
/// is hard to reach does not use up the hour's worth in a few seconds.
const EXTRA_RETRY: Duration = Duration::from_millis(if cfg!(test) { 500 } else { 15_000 });
/// Streams with several lanes a single device can have towards us: they use more memory.
const MAX_WIDE: usize = 8;

/// A service on another device, opened on 127.0.0.1.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Forward {
    pub device: String,
    pub port: u16,
    pub local: u16,
}
/// A service on this device, open to the others.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exposure {
    pub port: u16,
    /// the devices that may use it; `None`: every device in the network
    pub only: Option<Vec<String>>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeviceStatus {
    pub name: String,
    pub this: bool,
    pub owner: bool,
    pub connected: bool,
}
/// A device of the network, for programs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: DeviceId,
    pub name: String,
    /// checks what the device signs with its [`crate::Pen`]
    pub sign: crate::keys::Key,
    pub owner: bool,
    pub this: bool,
}
/// Streams that arrive on a channel opened with [`Node::accept_on`].
pub struct Incoming {
    streams: mpsc::Receiver<(DeviceId, Stream)>,
    _open: DropGuard,
}
impl Incoming {
    /// The next one, with the device it comes from. `None` when the node stops.
    pub async fn next(&mut self) -> Option<(DeviceId, Stream)> {
        self.streams.recv().await
    }
}
/// Tells when it is worth looking again at the devices or trying to call them.
pub struct Changes {
    list: watch::Receiver<Arc<Roster>>,
    links: watch::Receiver<()>,
}
impl Changes {
    /// Returns when the list changes or a link comes up. False when the node is gone.
    pub async fn next(&mut self) -> bool {
        tokio::select! { r = self.list.changed() => r.is_ok(), r = self.links.changed() => r.is_ok() }
    }
}
/// The state to show to people.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NetworkStatus {
    pub network: String,
    pub mode: String,
    /// the path in use; in Tor only mode it is always Tor
    pub path: String,
    pub tor_ready: bool,
    pub tor: String,
    pub list_version: u64,
    pub list_issued: u64,
    /// last time the owner confirmed the list
    pub list_confirmed: u64,
    pub devices: Vec<DeviceStatus>,
    pub exposed: Vec<Exposure>,
    pub forwards: Vec<Forward>,
}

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
    /// One more lane for a stream that exists. Version 0.3.0 does not know this one:
    /// it hangs up, and we stay on a single path.
    Lane {
        port: u16,
        id: StreamId,
        got: u64,
    },
}
type StreamId = [u8; 16];
/// A stream towards another device, or from it to one of our services.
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
}

/// who can discover the address, and the switch that turns it off
type Listening = (watch::Sender<Vec<crate::keys::Key>>, DropGuard);

struct Inner {
    store: Store,
    keys: DeviceKeys,
    me: DeviceId,
    transport: Arc<dyn Transport>,
    roster: watch::Sender<Arc<Roster>>,
    settings: Mutex<Settings>,
    links: Mutex<Vec<Arc<Link>>>,
    sessions: Mutex<HashMap<(DeviceId, StreamId), Session>>,
    /// channels that end inside this program
    inside: Mutex<HashMap<u16, mpsc::Sender<(DeviceId, Stream)>>>,
    /// fires when a link comes up, whichever side started it
    arrived: watch::Sender<()>,
    dialing: Mutex<HashMap<DeviceId, Arc<AsyncMutex<()>>>>,
    /// how many paths a big transfer may use, the first included
    paths: AtomicUsize,
    dialing_extra: Mutex<HashMap<DeviceId, Arc<AsyncMutex<()>>>>,
    /// when we opened extra paths, towards whom
    opened: Mutex<HashMap<DeviceId, Vec<Instant>>>,
    /// how many times in a row that failed
    extra_failures: Mutex<HashMap<DeviceId, u32>>,
    /// devices whose version only knows one path
    narrow: Mutex<HashSet<DeviceId>>,
    /// known addresses, ours included
    book: Mutex<BTreeMap<DeviceId, Address>>,
    mine: Mutex<Mine>,
    /// grows with every piece of news to tell; next to it, the list version
    news: watch::Sender<(u64, (u64, u64))>,
    /// how far each device has caught up with the news
    acked: Mutex<HashMap<DeviceId, u64>>,
    /// which of our addresses each device knows
    knows_me: Mutex<HashMap<DeviceId, u64>>,
    /// true once the list has been rechecked after starting
    fresh: watch::Sender<bool>,
    /// one listener for each of our addresses that is still valid
    listeners: Mutex<HashMap<String, Listening>>,
    forwards: Mutex<HashMap<u16, DropGuard>>,
    /// serialises changes to the list and to the addresses
    updating: AsyncMutex<()>,
    stop: CancellationToken,
}

/// A running device of the private network.
#[derive(Clone)]
pub struct Node(Arc<Inner>);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
/// Asks for a sign of life. Any byte will do, the answer itself may be in a queue.
async fn still_alive(l: &Link) -> bool {
    let ping = async {
        let mut s = l.open().await?;
        channel::send(&mut s, &Request::Ping).await?;
        channel::receive::<_, Reply>(&mut s).await
    };
    let start = Instant::now();
    let silence = async {
        while l.silent_for().min(start.elapsed()) < DEAD_AFTER {
            sleep(DEAD_AFTER / 12).await;
        }
    };
    tokio::select! { r = ping => matches!(r, Ok(Reply::Ok)), () = silence => false }
}
fn describe(name: &str, k: &DeviceKeys) -> Entry {
    Entry {
        name: name.into(),
        id: k.device.x25519_public(),
        discovery: k.discovery.x25519_public(),
        sign: k.sign.sign_public(),
    }
}
/// Everything that lives on disk.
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
    /// Creates a network. Returns the recovery key, to be shown only once.
    /// With a `password`, every invite and removal will ask for it.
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

    /// Joins a network with an invite. `show` receives the check number.
    /// Returns the name of the network.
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
                    .map_err(|_| Error::Timeout("invite"))??;
                channel::invite(io, &keys.device, secret.psk().bytes(), true).await
            };
            match attempt.await {
                Ok(c) => break c,
                Err(e) if Instant::now() > deadline => {
                    tracing::debug!("invite: {e}");
                    return user(
                        "cannot reach whoever invited you: the code may have expired or been used already",
                    );
                }
                Err(e) => tracing::info!("invite, retrying: {e}"),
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
            .map_err(|_| Error::Timeout("no answer from the owner"))?;
        net.forget(&onion);
        match verdict {
            Ok(Verdict::Welcome(n)) => {
                let r = n.roster.verify(None)?;
                if r.device(&me.id) != Some(&me) || r.owner_device != c.peer {
                    return Err(Error::Security(
                        "the list received does not match the invite",
                    ));
                }
                let mut book = n.addresses;
                book.retain(|id, s| {
                    r.device(id)
                        .is_some_and(|d| Address::check(s.clone(), &d.sign).is_ok())
                });
                // this address was born just now: no removed device can know it
                save_network(store, &keys, &r, &mine.since(r.stamp()), &book)?;
                channel::send(&mut c.io, &Joined).await?;
                // let the confirmation leave before closing
                let _ = timeout(REPLY_TIME, channel::receive::<_, Joined>(&mut c.io)).await;
                Ok(r.network_name)
            }
            Ok(Verdict::Refused(why)) => {
                user(format!("the owner did not accept: {}", why.escape_debug()))
            }
            Err(_) => user("the invite was interrupted: ask for a new code"),
        }
    }

    /// Makes this device the new owner, using the recovery key.
    /// Also the way out for a forgotten owner password.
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
            settings,
            mine,
            book,
        } = load_network(&store)?;
        let me = keys.device.x25519_public();
        if roster.device(&me).is_none() {
            return user("this device is no longer registered in the network");
        }
        let saved = settings.forwards.clone();
        let node = Self(Arc::new(Inner {
            store,
            me,
            transport,
            // the owner decides the list and need not ask anyone. Whoever just
            // received it from the owner need not ask again.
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
            sessions: Mutex::default(),
            inside: Mutex::default(),
            arrived: watch::Sender::new(()),
            dialing: Mutex::default(),
            paths: AtomicUsize::new(MAX_LANES),
            dialing_extra: Mutex::default(),
            opened: Mutex::default(),
            extra_failures: Mutex::default(),
            narrow: Mutex::default(),
            acked: Mutex::default(),
            listeners: Mutex::default(),
            forwards: Mutex::default(),
            updating: AsyncMutex::default(),
            stop: CancellationToken::new(),
        }));
        // in case we stopped right in the middle of a removal
        node.renew_if_cut()?;
        node.refresh_listeners()?;
        node.spawn(node.clone().keep_in_sync());
        node.spawn(node.clone().keep_links());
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
        // background tasks let go of the folder as soon as they stop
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

    // ---------- things a person asks for ----------

    /// How many Tor paths a big transfer may use at once, from 1 to 4 (the default).
    /// One is slower and shows a little less of this device to the network.
    pub fn set_paths(&self, n: usize) {
        self.0.paths.store(n.clamp(1, MAX_LANES), Relaxed);
    }

    pub fn status(&self) -> NetworkStatus {
        let (r, s) = (self.roster(), lock(&self.0.settings).clone());
        let (tor_ready, tor) = self.0.transport.status();
        let owner = r.owner_device == self.0.me;
        NetworkStatus {
            network: r.network_name.clone(),
            mode: match r.mode {
                Mode::TorOnly => "Tor only".into(),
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
    // ---------- for programs ----------

    /// The devices of the network, this one included.
    pub fn devices(&self) -> Vec<Device> {
        let r = self.roster();
        let device = |d: &Entry| Device {
            id: d.id,
            name: d.name.clone(),
            sign: d.sign,
            owner: d.id == r.owner_device,
            this: d.id == self.0.me,
        };
        r.devices.iter().map(device).collect()
    }
    pub fn changes(&self) -> Changes {
        Changes {
            list: self.0.roster.subscribe(),
            links: self.0.arrived.subscribe(),
        }
    }
    /// The name of the network that cannot be faked or repeated.
    pub fn network(&self) -> String {
        self.roster().network.clone()
    }
    /// The folder of this network, private to the user: apps can keep files here.
    pub fn folder(&self) -> &Path {
        self.0.store.dir()
    }
    pub fn pen(&self) -> crate::keys::Pen {
        crate::keys::Pen::of(&self.0.keys.sign)
    }
    /// Like a service, but it ends inside this program: no port on this computer, so
    /// other programs cannot get in. Every device of the network can. It closes when
    /// the result is dropped.
    pub fn accept_on(&self, port: u16) -> Result<Incoming> {
        let exposed = |s: &Settings| s.exposed.iter().any(|e| e.port == port);
        let (tx, streams) = mpsc::channel(16);
        {
            let mut all = lock(&self.0.inside);
            if all.contains_key(&port) || exposed(&lock(&self.0.settings)) {
                return user(format!("port {port} is already in use"));
            }
            all.insert(port, tx);
        }
        let open = CancellationToken::new();
        let (me, over) = (self.clone(), open.clone());
        // not `spawn`: it has to tidy up even while stopping
        let stop = self.0.stop.clone();
        tokio::spawn(async move {
            tokio::select! { () = over.cancelled() => {}, () = stop.cancelled() => {} }
            lock(&me.0.inside).remove(&port);
            me.cut_forbidden();
        });
        Ok(Incoming {
            streams,
            _open: open.drop_guard(),
        })
    }

    /// Creates an invite: it works once and expires in ten minutes.
    /// If a password is needed and missing, returns [`Error::PasswordNeeded`].
    pub async fn invite(&self, password: Option<&str>) -> Result<Invitation> {
        let owner = self.owner_key(password).await?;
        if self.roster().devices.len() >= MAX_DEVICES {
            return user(format!(
                "the network already has {MAX_DEVICES} devices, the maximum"
            ));
        }
        let secret = Secret::generate();
        let label = format!("invite-{}", &secret.onion().onion()[..12]);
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
    /// Removes a device and closes its links at once.
    /// All the others change address: the ones it knew become useless.
    pub async fn remove(&self, name: &str, password: Option<&str>) -> Result<()> {
        let owner = self.owner_key(password).await?;
        let _guard = self.0.updating.lock().await;
        let r = self.roster();
        let d = r.named(name)?;
        if d.id == r.owner_device {
            return user("the owner's device cannot be removed");
        }
        let rest = r.devices.iter().filter(|x| x.id != d.id).cloned().collect();
        self.install(r.next(rest, &owner)?)
    }
    /// Makes a service on this computer reachable from every other device.
    pub fn expose(&self, port: u16) -> Result<()> {
        self.set_service(port, None)
    }
    /// Like [`Node::expose`], but only for the given devices. Replaces the
    /// previous choice for that port.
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
        if lock(&self.0.inside).contains_key(&port) {
            return user(format!("port {port} is already in use"));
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
            && (lock(&self.0.inside).contains_key(&port)
                || lock(&self.0.settings)
                    .exposed
                    .iter()
                    .any(|e| e.port == port && e.allows(id)))
    }
    /// Links and streams that are already open must not outlive a revoked
    /// permission, not even streams that are waiting for a new link.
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
    /// Opens another device's service on 127.0.0.1. Without `local` it tries the
    /// same port and, if that is taken, picks a free one.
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
    /// For programs: opens a stream to a service, without local ports.
    pub async fn open(&self, device: &str, port: u16) -> Result<Stream> {
        self.wait_fresh().await;
        let id = self.roster().named(device)?.id;
        let name = *crate::keys::random::<16>();
        let (link, theirs) = match self.ask_stream(&id, port, name, None).await {
            // the link was already dead: once more, on a new one
            Err(Error::Closed | Error::Timeout(_) | Error::Io(_)) => {
                self.ask_stream(&id, port, name, None).await
            }
            r => r,
        }
        .map_err(|e| match e {
            Error::User(why) => Error::User(format!("{device}: {why}")),
            e => e,
        })?;
        let (stream, handle, work) = resume::stream();
        handle.attach(link, theirs).await?;
        self.keep_stream(id, name, None, handle.clone(), work);
        let me = self.clone();
        let over = handle.cut.clone();
        self.spawn(async move {
            let both = async {
                tokio::join!(
                    me.widen(id, port, name, handle.clone()),
                    me.reattach(id, port, name, handle.clone())
                )
            };
            let _ = over.run_until_cancelled(both).await;
        });
        Ok(stream)
    }
    /// Asks for a stream, new or (with `got`) one to carry on with.
    async fn ask_stream(
        &self,
        id: &DeviceId,
        port: u16,
        name: StreamId,
        got: Option<u64>,
    ) -> Result<(Raw, u64)> {
        let q = Request::Open {
            port,
            id: name,
            got: got.unwrap_or(0),
            again: got.is_some(),
        };
        match self.ask(id, &q).await? {
            (s, Reply::Open(theirs)) => Ok((s, theirs)),
            (_, Reply::Denied(why)) => user(why.escape_debug().to_string()),
            _ => Err(Error::Security("unexpected answer")),
        }
    }
    /// Runs a stream and forgets it when it ends. Whatever happens, `cut` is set.
    fn keep_stream(
        &self,
        peer: DeviceId,
        name: StreamId,
        serves: Option<u16>,
        handle: resume::Handle,
        work: impl Future<Output = ()> + Send + 'static,
    ) {
        let cut = handle.cut.clone();
        lock(&self.0.sessions).insert((peer, name), Session { handle, serves });
        // the permission may have been withdrawn just before we got on the list
        self.cut_forbidden();
        let me = self.clone();
        self.spawn(async move {
            work.await;
            cut.cancel();
            lock(&me.0.sessions).remove(&(peer, name));
        });
    }
    /// Finds a new link for a stream every time it loses the one it had.
    async fn reattach(&self, id: DeviceId, port: u16, name: StreamId, h: resume::Handle) {
        loop {
            h.lost.notified().await;
            let t = Instant::now();
            loop {
                match self.ask_stream(&id, port, name, Some(h.got())).await {
                    Ok((link, theirs)) => {
                        tracing::debug!("stream resumed after {:.1?}", t.elapsed());
                        if h.attach(link, theirs).await.is_err() {
                            return;
                        }
                        break;
                    }
                    Err(e @ (Error::User(_) | Error::Security(_))) => {
                        tracing::debug!("stream not resumed: {e}");
                        return h.cut.cancel();
                    }
                    Err(e) => tracing::debug!("stream not resumed yet: {e}"),
                }
                if t.elapsed() > RESUME_FOR {
                    return h.cut.cancel();
                }
                sleep(RETRY_MIN / 5).await;
            }
        }
    }

    /// Gives a stream more lanes while a lot is going through.
    async fn widen(&self, id: DeviceId, port: u16, name: StreamId, h: resume::Handle) {
        let mut lanes: Vec<(Arc<Link>, CancellationToken)> = vec![];
        let (mut start, mut since) = (h.moved(), Instant::now());
        loop {
            sleep(LOOK_AT_TRANSFER).await;
            let (moved, t) = (h.moved() - start, since.elapsed());
            if moved == 0 || t > COUNT_FOR {
                (start, since) = (start + moved, Instant::now());
            }
            let big = moved >= BIG || (moved >= BIG / 4 && t > SLOW);
            let want = self.0.paths.load(Relaxed) - 1;
            lanes.retain(|(_, over)| !over.is_cancelled());
            if !big || lanes.len() >= want || lock(&self.0.narrow).contains(&id) {
                continue;
            }
            self.open_extra(&id, want);
            for link in self.extra(&id) {
                if lanes.len() >= want || lanes.iter().any(|(l, _)| Arc::ptr_eq(l, &link)) {
                    continue;
                }
                // they may answer on every lane before we hear that they agree
                h.accept_wide();
                let q = Request::Lane {
                    port,
                    id: name,
                    got: h.got(),
                };
                match self.ask_on(&link, &q).await {
                    Ok((s, Reply::Open(theirs))) => {
                        h.go_wide();
                        match h.attach_extra(s, theirs, true).await {
                            Ok(over) => lanes.push((link, over)),
                            Err(_) => return,
                        }
                    }
                    Ok(_) => return, // they would rather not
                    Err(e) => {
                        tracing::debug!("no extra lane: {e}");
                        if link.is_open() {
                            lock(&self.0.narrow).insert(id);
                            link.close();
                        }
                    }
                }
            }
        }
    }
    fn extra(&self, id: &DeviceId) -> Vec<Arc<Link>> {
        let mut links = lock(&self.0.links);
        links.retain(|l| l.is_open());
        let ours = |l: &&Arc<Link>| l.peer == *id && l.dialed && l.is_extra();
        links.iter().filter(ours).cloned().collect()
    }
    /// Opens the missing extra paths in the background, within the hourly limit.
    fn open_extra(&self, id: &DeviceId, want: usize) {
        let line = {
            let mut d = lock(&self.0.dialing_extra);
            d.entry(*id).or_default().clone()
        };
        let Ok(busy) = line.try_lock_owned() else {
            return; // already at it
        };
        let missing = {
            let mut opened = lock(&self.0.opened);
            let o = opened.entry(*id).or_default();
            o.retain(|t| t.elapsed() < Duration::from_secs(3600));
            let n = want
                .saturating_sub(self.extra(id).len())
                .min(EXTRA_PER_HOUR.saturating_sub(o.len()));
            o.extend(std::iter::repeat_n(Instant::now(), n));
            n
        };
        if missing == 0 {
            return;
        }
        let (me, id) = (self.clone(), *id);
        self.spawn(async move {
            let _busy = busy;
            let calls = (0..missing).map(|_| async {
                let t = Instant::now();
                let io = me.call(&id).await?;
                tracing::debug!("extra path ready in {:.1?}", t.elapsed());
                me.register(io, id, true, true)
            });
            let mut failed = 0;
            for r in futures::future::join_all(calls).await {
                if let Err(e) = r {
                    tracing::debug!("extra path: {e}");
                    failed += 1;
                }
            }
            let wait = {
                let mut all = lock(&me.0.extra_failures);
                if failed < missing {
                    all.remove(&id);
                    return;
                }
                let n = all.entry(id).or_insert(0u32);
                *n = (*n + 1).min(6);
                EXTRA_RETRY * 2u32.pow(*n - 1)
            };
            // nobody else tries in the meantime
            sleep(wait).await;
        });
    }

    // ---------- device list ----------

    /// The owner key, in memory only for the requested operation.
    async fn owner_key(&self, password: Option<&str>) -> Result<Seed> {
        match &self.0.keys.owner {
            Some(k) if self.roster().owner_device == self.0.me => {
                let k = k.clone();
                let p = password.map(|p| zeroize::Zeroizing::new(p.to_owned()));
                // opening the key keeps a CPU busy: not on this thread
                tokio::task::spawn_blocking(move || k.open(p.as_ref().map(|p| p.as_str())))
                    .await
                    .map_err(|_| Error::Closed)?
            }
            _ => user("only the owner's device can do this"),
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
    async fn add(&self, d: Entry, address: Signed, owner: &Seed) -> Result<()> {
        let _guard = self.0.updating.lock().await;
        let r = self.roster();
        let mut all = r.devices.clone();
        let id = d.id;
        all.push(d);
        self.install(r.next(all, owner)?)?;
        self.learn([(id, address)].into())
    }
    /// What we know. Addresses first, then the list: that way nobody gets new
    /// addresses together with a list that still contains the removed device.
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
    /// News from another device: accepted only if signed and more recent.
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
    /// Notes that there is something new to tell the others.
    fn changed(&self) {
        let stamp = self.roster().stamp();
        self.0.news.send_modify(|n| *n = (n.0 + 1, stamp));
    }

    // ---------- addresses ----------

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
                tracing::warn!("invalid address for {}: ignored", d.name);
                continue;
            };
            if known.as_ref().is_some_and(|k| {
                // with equal numbers, only the address holder can decide
                k.seq > a.seq || (k.seq == a.seq && id != self.0.me)
            }) {
                continue;
            }
            changed = true;
            if id == self.0.me {
                // the others remember an address of ours that is gone here,
                // for instance after restoring an old backup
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
        // on disk before telling anyone: after a restart we must still answer there
        self.0.store.save(MINE, &m)?;
        *lock(&self.0.mine) = m;
        lock(&self.0.book).insert(self.0.me, a);
        self.refresh_listeners()
    }
    /// If somebody was removed since last time, we need an address they do not know.
    fn renew_if_cut(&self) -> Result<()> {
        let r = self.roster();
        let mine = lock(&self.0.mine).clone();
        if r.device(&self.0.me).is_some() && mine.is_older_than(r.cut) {
            self.set_mine(mine.renewed(r.stamp()))?;
            tracing::info!("address changed");
        }
        Ok(())
    }
    /// Turns off old addresses once nobody needs them.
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
    /// Puts a list into force. Whoever is no longer on it loses their links at once.
    fn install(&self, r: Roster) -> Result<()> {
        // security first, disk second: a full disk must not save the removed device
        let r = Arc::new(r);
        self.0.roster.send_replace(r.clone());
        self.cut_forbidden();
        lock(&self.0.book).retain(|id, _| r.device(id).is_some());
        let result = self.after_install(&r);
        self.changed();
        tracing::info!("list version {}: {} devices", r.version, r.devices.len());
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
            // a service open only to the removed device closes: it does not open to all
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
    /// Only the devices on the list can discover our addresses.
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
            // Tor wants a name for each address: one that does not reveal it in the logs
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
    /// Passes the list and addresses to the others and asks for theirs. After each
    /// change it retries with whoever has not received it yet.
    async fn keep_in_sync(self) {
        let mut plan: HashMap<DeviceId, (Instant, Duration)> = HashMap::new();
        let gate = Instant::now() + GATE_TIME;
        let mut first_round = true;
        let mut news = self.0.news.subscribe();
        let mut told = news.borrow().1;
        loop {
            // a new list must be told at once, addresses can travel together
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
                    *p = (Instant::now(), RETRY_MIN); // news: tell them right away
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
            // a change during the round must not wait for devices that are off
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
                        tracing::debug!(?id, "list not exchanged: {e}");
                        (Instant::now() + p.1, (p.1 * 2).min(RETRY_MAX))
                    }
                };
            }
            if news.borrow().0 != now_at {
                continue; // news arrived during the round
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
            return Err(Error::Security("unexpected answer"));
        };
        self.offer(id, (*theirs).clone()).await?;
        if *id == self.roster().owner_device {
            self.settings(|s| s.confirmed = now())?;
        }
        let at = self.0.news.borrow().0;
        if *theirs != self.news() {
            return Err(Error::Timeout("news still differ"));
        }
        lock(&self.0.acked).insert(*id, at);
        Ok(())
    }
    async fn wait_fresh(&self) {
        let _ = self.0.fresh.subscribe().wait_for(|f| *f).await;
    }

    // ---------- links ----------

    fn live(&self, id: &DeviceId) -> Option<Arc<Link>> {
        let mut links = lock(&self.0.links);
        links.retain(|l| l.is_open());
        links
            .iter()
            .rev()
            .find(|l| l.peer == *id && !l.is_extra())
            .cloned()
    }
    /// The link to a device. The first to come up wins: our call,
    /// or theirs if they called us in the meantime.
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
        let _one = one.lock().await; // one call at a time per device
        if let Some(l) = self.live(id) {
            return Ok(l);
        }
        let io = self.call(id).await?;
        self.register(io, *id, true, false)
    }
    /// A new path to a device.
    async fn call(&self, id: &DeviceId) -> Result<tokio::io::DuplexStream> {
        let r = self.roster();
        let d = r
            .device(id)
            .ok_or(Error::Security("device not registered"))?;
        let onion = lock(&self.0.book).get(&d.id).map(|a| a.onion.clone());
        let onion = onion.ok_or(Error::Timeout("address not known yet"))?;
        let dial = async {
            let io = self
                .0
                .transport
                .connect(&onion, &self.0.keys.discovery)
                .await?;
            channel::dial(io, &r.network, &self.0.keys.device, id).await
        };
        timeout(DIAL_TIME, dial)
            .await
            .map_err(|_| Error::Timeout("device cannot be reached"))?
    }
    fn register(
        &self,
        io: tokio::io::DuplexStream,
        id: DeviceId,
        dialed: bool,
        extra: bool,
    ) -> Result<Arc<Link>> {
        let (link, inbound) = Link::new(io, id, dialed, extra);
        lock(&self.0.links).push(link.clone());
        // check again after inserting: the list may have changed meanwhile
        if self.roster().device(&id).is_none() || self.0.stop.is_cancelled() {
            link.close();
            return Err(Error::Security("device not registered"));
        }
        self.spawn(self.clone().serve_link(link.clone(), inbound));
        self.0.arrived.send_replace(());
        Ok(link)
    }
    async fn ask(&self, id: &DeviceId, q: &Request) -> Result<(Raw, Reply)> {
        let link = self.link_to(id).await?;
        self.ask_on(&link, q).await
    }
    async fn ask_on(&self, link: &Link, q: &Request) -> Result<(Raw, Reply)> {
        *lock(&link.last_used) = Instant::now();
        let talk = async {
            let mut s = link.open().await?;
            channel::send(&mut s, q).await?;
            let reply = channel::receive(&mut s).await?;
            Ok((s, reply))
        };
        // the other side may have to recheck the list first
        let limit = if matches!(q, Request::Open { .. }) {
            REPLY_TIME + GATE_TIME
        } else {
            REPLY_TIME
        };
        match timeout(limit, talk).await {
            Ok(r) => r,
            Err(_) => {
                link.close(); // silent: next time a new one is opened
                Err(Error::Timeout("device cannot be reached"))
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
                match r.and_then(|(io, id)| me.register(io, id, false, false)) {
                    Ok(l) => tracing::debug!(peer = ?l.peer, "connected"),
                    Err(e) => tracing::info!("entry refused: {e}"),
                }
            });
        }
    }
    async fn serve_link(self, link: Arc<Link>, mut inbound: mpsc::Receiver<Raw>) {
        while let Some(s) = inbound.recv().await {
            let (me, link) = (self.clone(), link.clone());
            self.spawn(async move {
                if let Err(e) = me.serve_stream(&link, s).await {
                    tracing::debug!("stream: {e}");
                }
            });
        }
    }
    async fn serve_stream(&self, link: &Link, mut s: Raw) -> Result<()> {
        let q = timeout(REPLY_TIME, channel::receive(&mut s))
            .await
            .map_err(|_| Error::Timeout("request"))??;
        match q {
            Request::Ping => channel::send(&mut s, &Reply::Ok).await,
            Request::Sync(n) => {
                self.offer(&link.peer, *n).await?;
                channel::send(&mut s, &Reply::News(Box::new(self.news()))).await
            }
            Request::Open {
                port,
                id,
                got,
                again,
            } => {
                *lock(&link.last_used) = Instant::now();
                self.wait_fresh().await;
                let peer = link.peer;
                if self.roster().device(&peer).is_none() {
                    return Err(Error::Security("device not registered"));
                }
                // checked again every time a stream moves to a new link
                if !self.allowed(port, &peer) {
                    let why = format!("port {port} is not open to this device");
                    return channel::send(&mut s, &Reply::Denied(why)).await;
                }
                let known = {
                    let all = lock(&self.0.sessions);
                    all.get(&(peer, id))
                        .filter(|x| x.serves == Some(port))
                        .map(|x| x.handle.clone())
                };
                if let Some(h) = known {
                    channel::send(&mut s, &Reply::Open(h.got())).await?;
                    return h.attach(s, got).await;
                }
                let open = |n: &Self| {
                    let all = lock(&n.0.sessions);
                    all.keys().filter(|(p, _)| *p == peer).count()
                };
                if open(self) >= MAX_STREAMS {
                    return Err(Error::Security("too many streams"));
                }
                if again {
                    let why = "the connection was lost".to_owned();
                    return channel::send(&mut s, &Reply::Denied(why)).await;
                }
                let inside = lock(&self.0.inside).get(&port).cloned();
                if let Some(program) = inside {
                    let (stream, handle, work) = resume::stream();
                    self.keep_stream(peer, id, Some(port), handle.clone(), work);
                    channel::send(&mut s, &Reply::Open(0)).await?;
                    handle.attach(s, got).await?;
                    // if the program is too busy the stream is dropped, that is, closed
                    let _ = program.try_send((peer, stream));
                    return Ok(());
                }
                let Ok(mut tcp) = local::connect(port).await else {
                    let why = format!("the service on port {port} is off");
                    return channel::send(&mut s, &Reply::Denied(why)).await;
                };
                let (mut stream, handle, work) = resume::stream();
                self.keep_stream(peer, id, Some(port), handle.clone(), work);
                channel::send(&mut s, &Reply::Open(0)).await?;
                handle.attach(s, got).await?;
                copy_bidirectional(&mut stream, &mut tcp).await?;
                Ok(())
            }
            Request::Lane { port, id, got } => {
                *lock(&link.last_used) = Instant::now();
                let peer = link.peer;
                let h = {
                    let all = lock(&self.0.sessions);
                    let wide = |k: &(DeviceId, StreamId), s: &Session| {
                        k.0 == peer && k.1 != id && s.handle.is_wide()
                    };
                    let many = all.iter().filter(|(k, s)| wide(k, s)).count() >= MAX_WIDE;
                    all.get(&(peer, id))
                        .filter(|x| x.serves == Some(port) && !many)
                        .map(|x| x.handle.clone())
                };
                let h = h.filter(|_| self.0.paths.load(Relaxed) > 1 && self.allowed(port, &peer));
                let Some(h) = h else {
                    let why = "no more lanes for this stream".to_owned();
                    return channel::send(&mut s, &Reply::Denied(why)).await;
                };
                link.extra.store(true, Relaxed);
                h.go_wide();
                channel::send(&mut s, &Reply::Open(h.got())).await?;
                h.attach_extra(s, got, false).await.map(drop)
            }
        }
    }
    /// Keeps useful links alive, lets go of the others.
    async fn keep_links(self) {
        // by link: a device can have several
        let mut pinged: HashMap<usize, Instant> = HashMap::new();
        loop {
            sleep(LOOK_EVERY).await;
            {
                let _guard = self.0.updating.lock().await;
                if let Err(e) = self.tidy_addresses() {
                    tracing::warn!("old addresses: {e}");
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
            let key = |l: &Arc<Link>| Arc::as_ptr(l) as usize;
            pinged.retain(|k, _| links.iter().any(|l| key(l) == *k));
            for l in links.into_iter().filter(|l| l.is_open()) {
                let used = l.active() > 0;
                // silence after real traffic: is it a pause, or did the path die?
                let doubt = used && l.has_worked() && l.silent_for() > LOOK_EVERY;
                let idle = !used && lock(&l.last_used).elapsed() > IDLE;
                let due = pinged
                    .get(&key(&l))
                    .is_none_or(|t| t.elapsed() > PING_EVERY);
                if (l.dialed && idle && (l.is_extra() || !wanted.contains(&l.peer)))
                    || (!l.dialed && l.silent_for() > ABANDONED)
                {
                    l.close();
                } else if (doubt || ((used || l.dialed) && due)) && l.start_ping() {
                    pinged.insert(key(&l), Instant::now());
                    self.spawn(async move {
                        if !still_alive(&l).await {
                            tracing::debug!(peer = ?l.peer, "link dead");
                            l.close();
                        }
                        l.end_ping();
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
    /// Prepares the link before it is needed and rebuilds it if it drops.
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

/// An invite waiting for the new device.
pub struct Invitation {
    node: Node,
    owner: Seed,
    secret: Secret,
    listener: Listener,
    deadline: Instant,
}
impl Invitation {
    /// The code to give to the new device. It is a secret.
    pub fn code(&self) -> String {
        self.secret.code().to_string()
    }
    /// Waits for the new device. The invite is spent whatever happens.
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
                    Err(e) => tracing::info!("invite, invalid attempt: {e}"),
                }
            }
        };
        let mut channel = match tokio::time::timeout_at(self.deadline, found).await {
            Ok(c) => c?,
            Err(_) => return user("the invite expired before anyone used it"),
        };
        let (number, h) = invite::owner(&mut channel).await?;
        let device = Entry {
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
        // obvious problems: tell both sides right away
        let r = c.node.roster();
        let problem = if check_name(&c.device.name).is_err() {
            Some("the device name cannot be used")
        } else if r.named(&c.device.name).is_ok() {
            Some("there is already a device with this name")
        } else if Address::check(c.address.clone(), &c.device.sign).is_err() {
            Some("the device address is not valid")
        } else {
            None
        };
        if let Some(p) = problem {
            c.say(&Verdict::Refused(p.into())).await;
            return user(format!("{p}: create a new invite"));
        }
        Ok(c)
    }
}

/// A device asking to come in: it needs the owner's confirmation.
pub struct Candidate {
    node: Node,
    owner: Seed,
    device: Entry,
    address: Signed,
    number: String,
    channel: InviteChannel,
    _stop: DropGuard,
}
impl Candidate {
    pub fn name(&self) -> &str {
        &self.device.name
    }
    /// Must match the one shown on the other screen.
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
                "“{}” is registered but did not confirm: if it does not connect, remove it and invite it again",
                self.device.name
            )),
        }
    }
    pub async fn refuse(mut self) {
        self.say(&Verdict::Refused(
            "the numbers differ, or the owner did not recognise you".into(),
        ))
        .await;
    }
}

#[cfg(test)]
#[path = "node_tests.rs"]
mod tests;
