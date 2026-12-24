//! A group with no central computer, on top of a Straylight network.
//!
//! Everybody keeps a signed notebook of what they write and a copy of everybody
//! else's. When two devices meet they only pass on what the other lacks, so a message
//! arrives even if its author has been switched off in the meantime, as long as
//! somebody got it. It carries short texts sorted by topic: a chat, notes, a shopping
//! list.
//!
//! Limits to know: at least two devices have to be on together now and then; what
//! somebody has read stays on their device; copies on disk are readable by whoever can
//! read the user's files, exactly like the network's keys.
mod notebook;
mod talk;

pub use notebook::Message;

use notebook::Notebook;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use straylight::{Device, DeviceId, Key, Node, Pen, Result, Stream};
use tokio::sync::watch;
use tokio::time::{sleep, timeout};
use tokio_util::sync::{CancellationToken, DropGuard};

/// The channel between devices. It ends inside the program, not on a local port.
const PORT: u16 = 1;
const RETRY: (Duration, Duration) = (Duration::from_secs(5), Duration::from_secs(300));
/// Of two devices one calls first; the other only if nothing happens.
const YOUR_TURN: Duration = Duration::from_secs(20);

/// The notebook, and who wants to know when it changes.
struct Book {
    me: Key,
    notebook: Mutex<Notebook>,
    version: watch::Sender<u64>,
}
impl Book {
    fn new(notebook: Notebook, pen: &Pen) -> Self {
        Self {
            me: pen.key(),
            notebook: Mutex::new(notebook),
            version: watch::Sender::new(0),
        }
    }
    fn lock(&self) -> MutexGuard<'_, Notebook> {
        self.notebook.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn changes(&self) -> watch::Receiver<u64> {
        self.version.subscribe()
    }
    fn change<T>(&self, f: impl FnOnce(&mut Notebook) -> Result<T>) -> Result<T> {
        let mut n = self.lock();
        let r = f(&mut n);
        let new = n.version;
        drop(n);
        self.version.send_if_modified(|v| {
            let changed = *v < new;
            *v = new.max(*v);
            changed
        });
        r
    }
}

/// Someone in the group, now or in the past.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Member {
    pub name: String,
    pub this: bool,
    pub owner: bool,
    /// passing pages with us right now
    pub here: bool,
    pub left: bool,
    /// signed different things for different people: there is proof
    pub cheated: bool,
}

struct Inner {
    node: Node,
    book: Book,
    /// open conversations with each device
    talking: watch::Sender<HashMap<DeviceId, usize>>,
    stop: CancellationToken,
}
/// The group of a running [`Node`]. Every device that takes part has to open it.
pub struct Group {
    inner: Arc<Inner>,
    _stop: DropGuard,
}

impl Group {
    pub fn open(node: &Node) -> Result<Self> {
        let path = node.folder().join("notebook.jsonl");
        let mut incoming = node.accept_on(PORT)?;
        let mut notebook = Notebook::open(&path, &node.network(), node.pen())?;
        notebook.set_present(node.devices())?;
        let inner = Arc::new(Inner {
            node: node.clone(),
            book: Book::new(notebook, &node.pen()),
            talking: watch::Sender::default(),
            stop: CancellationToken::new(),
        });
        let me = inner.clone();
        inner.spawn(async move {
            while let Some((id, s)) = incoming.next().await {
                let you = me.clone();
                me.spawn(async move { you.talk(id, s).await });
            }
        });
        inner.spawn(inner.clone().follow());
        Ok(Self {
            _stop: inner.stop.clone().drop_guard(),
            inner,
        })
    }
    /// Says something to everybody. It is on this disk when it returns; it reaches the
    /// others when they are met.
    pub fn say(&self, topic: &str, text: &str) -> Result<()> {
        self.inner.book.change(|b| b.say(topic, text))
    }
    pub fn messages(&self) -> Vec<Message> {
        self.inner.book.lock().messages()
    }
    pub fn members(&self) -> Vec<Member> {
        let devices = self.inner.node.devices();
        let talking = self.inner.talking.borrow().clone();
        let b = self.inner.book.lock();
        let member = |(key, left, cheated)| {
            let d = devices.iter().find(|d| d.sign == key);
            Member {
                name: b.name(&key),
                this: d.is_some_and(|d| d.this),
                owner: d.is_some_and(|d| d.owner),
                here: d.is_some_and(|d| talking.contains_key(&d.id)),
                left,
                cheated,
            }
        };
        b.members().into_iter().map(member).collect()
    }
    /// Changes every time there is something new to show.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.inner.book.changes()
    }
}

impl Inner {
    fn spawn(&self, f: impl Future<Output = ()> + Send + 'static) {
        tokio::spawn(self.stop.clone().run_until_cancelled_owned(f));
    }
    /// Follows the network's list and keeps a line open with everybody on it.
    async fn follow(self: Arc<Self>) {
        let mut changes = self.node.changes();
        let calling: Arc<Mutex<HashSet<DeviceId>>> = Arc::default();
        loop {
            let devices = self.node.devices();
            if let Err(e) = self.book.change(|b| b.set_present(devices.clone())) {
                tracing::warn!("notebook: {e}");
            }
            for d in devices.into_iter().filter(|d| !d.this) {
                let mut c = calling.lock().unwrap_or_else(PoisonError::into_inner);
                if c.insert(d.id) {
                    let (me, calling) = (self.clone(), calling.clone());
                    self.spawn(async move {
                        me.call(&d).await;
                        let mut c = calling.lock().unwrap_or_else(PoisonError::into_inner);
                        c.remove(&d.id);
                    });
                }
            }
            if !changes.next().await {
                return;
            }
        }
    }
    /// Calls a device again and again until it leaves the network.
    async fn call(&self, d: &Device) {
        let me = self.node.devices().into_iter().find(|d| d.this);
        let first = me.is_some_and(|m| m.id < d.id);
        let mut talking = self.talking.subscribe();
        let mut changes = self.node.changes();
        let mut wait = RETRY.0;
        loop {
            // while they talk to us there is no need to call
            let gone = talking.wait_for(|t| !t.contains_key(&d.id)).await.is_err();
            if gone || !self.node.devices().iter().any(|x| x.id == d.id) {
                return;
            }
            if !first {
                let called = talking.wait_for(|t| t.contains_key(&d.id));
                if timeout(YOUR_TURN, called).await.is_ok() {
                    continue;
                }
            }
            match self.node.open(&d.name, PORT).await {
                Ok(s) => {
                    wait = RETRY.0;
                    self.talk(d.id, s).await;
                    sleep(Duration::from_secs(1)).await;
                }
                Err(e) => {
                    tracing::debug!("{}: {e}", d.name);
                    // a link that comes up is a good moment to try again
                    sleep(RETRY.0).await;
                    let _ = timeout(wait, changes.next()).await;
                    wait = (wait * 2).min(RETRY.1);
                }
            }
        }
    }
    async fn talk(&self, id: DeviceId, s: Stream) {
        let Some(d) = self.node.devices().into_iter().find(|d| d.id == id) else {
            return;
        };
        self.talking.send_modify(|t| *t.entry(id).or_default() += 1);
        let _here = Here(self, id);
        self.book.version.send_modify(|_| ());
        let r = talk::talk(&self.book, &d.sign, s).await;
        tracing::debug!("{}: end of the conversation: {r:?}", d.name);
    }
}
/// Counts a conversation out, however it ends.
struct Here<'a>(&'a Inner, DeviceId);
impl Drop for Here<'_> {
    fn drop(&mut self) {
        self.0.talking.send_modify(|t| {
            if let Some(n) = t.get_mut(&self.1) {
                *n -= 1;
                if *n == 0 {
                    t.remove(&self.1);
                }
            }
        });
        // so that whoever shows the members looks again
        self.0.book.version.send_modify(|_| ());
    }
}
