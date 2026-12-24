//! What everyone wrote, one signed chain of pages for each author.
//!
//! A page carries its number, the fingerprint of the page before it and of its own
//! content, and how far its author had read everyone else. Nobody can change, drop or
//! slip in a page without it showing. Whoever signs two different pages with the same
//! number leaves a proof that anyone can check.
//!
//! The owner of the network writes two special pages: a welcome, which says from where
//! a new member may read, and a goodbye, which says up to where the pages of whoever
//! left are good.
//!
//! After starting, nothing is signed until we have met somebody: what is written waits
//! as a draft. If an old copy of this folder was put back, that somebody gives us our
//! own lost pages first, and we do not sign other ones in their place.
use data_encoding::BASE32_NOPAD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use straylight::{Device, Error, Key, Pen, Result, Signed};

const PURPOSE: &str = "notebook/1";
pub(crate) const MAX_TEXT: usize = 16 * 1024;
const MAX_CONTENT: usize = 128 * 1024;
/// So that a single member cannot fill everybody's disk.
const MAX_PER_AUTHOR: usize = if cfg!(test) { 1 << 20 } else { 64 << 20 };

/// How long to wait for our own lost pages, if somebody says there are more of them.
const CATCH_UP: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 20_000 });

/// A SHA-256 fingerprint.
pub(crate) type Hash = String;
pub(crate) type Heads = BTreeMap<Key, (u64, Hash)>;

fn hash(what: &str, text: &str) -> Hash {
    BASE32_NOPAD.encode(&Sha256::digest(
        [
            b"straylight/notebook/",
            what.as_bytes(),
            b"\0",
            text.as_bytes(),
        ]
        .concat(),
    ))
}
fn now() -> u64 {
    let t = SystemTime::now().duration_since(UNIX_EPOCH);
    t.map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// The part that gets signed.
#[derive(Clone, Serialize, Deserialize)]
struct Top {
    network: String,
    author: Key,
    number: u64,
    /// the page before, if there is one
    before: Option<Hash>,
    time: u64,
    /// fingerprint of the content, which is kept apart
    content: Hash,
    /// what the author had read of the others, when it changed since the last page
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    read: Heads,
}
#[derive(Clone, Serialize, Deserialize)]
pub(crate) enum What {
    Say {
        topic: String,
        text: String,
    },
    Welcome {
        key: Key,
        name: String,
        /// it reads what comes after these pages
        from: Heads,
        /// who was in already, with their names: they may read all that it may
        with: BTreeMap<Key, String>,
    },
    Goodbye {
        key: Key,
        last: u64,
        hash: Option<Hash>,
    },
}
#[derive(Serialize, Deserialize)]
struct Content {
    /// without it, a short text could be guessed from its fingerprint
    salt: String,
    what: serde_json::Value,
}
/// A page as it travels and as it stays on disk.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Page {
    top: Signed,
    content: String,
}
impl Page {
    /// Author and number, if the signature is good.
    pub fn place(&self, book: &Notebook) -> Option<(Key, u64)> {
        let (top, _) = read_top(&self.top, &book.network).ok()?;
        Some((top.author, top.number))
    }
}
/// Two signed tops that cannot both be true.
pub(crate) type Proof = (Signed, Signed);

#[derive(Serialize, Deserialize)]
enum Line {
    Page(Page),
    /// a welcome shown to us by whoever it is for: we lack the owner's pages before it
    Ticket(Page),
    /// whoever owns the network, or did
    Owner(Key),
    Cheat(Proof),
    Draft(Draft),
}
/// Written here and not signed yet.
#[derive(Clone, Serialize, Deserialize)]
struct Draft {
    time: u64,
    content: String,
}

struct Kept {
    top: Top,
    hash: Hash,
    /// `None`: written by a newer version, kept without understanding it
    what: Option<What>,
    page: Page,
}
#[derive(Default)]
struct Chain {
    /// what comes before the first page we have
    start: u64,
    before: Option<Hash>,
    pages: Vec<Kept>,
    size: usize,
}
impl Chain {
    fn last(&self) -> (u64, Option<Hash>) {
        let hash = self.pages.last().map(|p| p.hash.clone());
        (
            self.start + self.pages.len() as u64,
            hash.or(self.before.clone()),
        )
    }
    fn get(&self, number: u64) -> Option<&Kept> {
        self.pages
            .get(usize::try_from(number.checked_sub(self.start + 1)?).ok()?)
    }
}
struct Welcome {
    by: Key,
    number: u64,
    from: Heads,
}
#[derive(Default)]
struct Person {
    name: String,
    welcome: Option<Welcome>,
    /// was in before us
    earlier: bool,
    goodbye: Option<(u64, Option<Hash>)>,
}

/// What became of a page that arrived.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    New,
    Known,
    /// something is missing before it, or we cannot tell yet whether it is good
    NotYet,
    /// its author signed something else in its place
    Cheat,
    Refused(&'static str),
}

/// Something somebody said.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Message {
    /// the author's key and the number of the page: different for every message
    pub id: String,
    pub from: String,
    pub mine: bool,
    /// milliseconds since 1970, by the author's clock
    pub time: u64,
    pub topic: String,
    pub text: String,
    /// others may not have it: written on the way out, or by someone who cheated
    pub doubtful: bool,
    /// ours, and it waits to meet another device
    pub waiting: bool,
}

pub(crate) struct Notebook {
    network: String,
    pen: Pen,
    me: Key,
    chains: BTreeMap<Key, Chain>,
    people: BTreeMap<Key, Person>,
    owners: BTreeSet<Key>,
    /// the devices on the network's list right now
    present: BTreeMap<Key, Device>,
    cheats: BTreeMap<Key, Proof>,
    drafts: Vec<Draft>,
    /// when we met somebody, and how many pages of ours they said there are
    met: Option<(Instant, u64)>,
    /// we may sign new pages
    settled: bool,
    /// grows at every change
    pub version: u64,
    /// the version of the last change about people
    pub people_version: u64,
    file: File,
    size: u64,
}

fn read_top(s: &Signed, network: &str) -> Result<(Top, Hash)> {
    let top: Top = serde_json::from_str(&s.body)?;
    s.text(&top.author, PURPOSE)?;
    if top.network != network {
        return Err(Error::Security("page from another network"));
    }
    if top.number == 0 || (top.number == 1) != top.before.is_none() {
        return Err(Error::Security("impossible page"));
    }
    Ok((top, hash("page", &s.body)))
}
/// Who signed two pages that cannot both be true, if that is so.
fn cheater(p: &Proof, network: &str) -> Result<Key> {
    let ((a, ha), (b, hb)) = (read_top(&p.0, network)?, read_top(&p.1, network)?);
    let same_place = a.number == b.number && ha != hb;
    let broken = |a: &Top, ha: &Hash, b: &Top| {
        b.number.checked_sub(1) == Some(a.number) && b.before.as_ref() != Some(ha)
    };
    if a.author == b.author && (same_place || broken(&a, &ha, &b) || broken(&b, &hb, &a)) {
        Ok(a.author)
    } else {
        Err(Error::Security("this proof proves nothing"))
    }
}

fn content(what: What) -> Result<String> {
    let mut salt = [0; 16];
    getrandom::fill(&mut salt).map_err(|e| Error::Io(e.into()))?;
    Ok(serde_json::to_string(&Content {
        salt: BASE32_NOPAD.encode(&salt),
        what: serde_json::to_value(what)?,
    })?)
}

impl Notebook {
    pub fn open(path: &Path, network: &str, pen: Pen) -> Result<Self> {
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path)?;
        if file.metadata()?.mode() & 0o077 != 0 {
            return Err(Error::User(format!(
                "{} can be read by other users: fix its permissions before going on",
                path.display()
            )));
        }
        if let Some(dir) = path.parent() {
            File::open(dir)?.sync_all()?;
        }
        let mut all = vec![];
        file.read_to_end(&mut all)?;
        let me = pen.key();
        let mut n = Self {
            network: network.into(),
            pen,
            me,
            chains: BTreeMap::new(),
            people: BTreeMap::new(),
            owners: BTreeSet::new(),
            present: BTreeMap::new(),
            cheats: BTreeMap::new(),
            drafts: vec![],
            met: None,
            settled: false,
            version: 0,
            people_version: 0,
            file,
            size: 0,
        };
        // a power failure can leave half a line at the end: it was never told to anyone
        for line in all.split_inclusive(|b| *b == b'\n') {
            if !line.ends_with(b"\n") {
                tracing::warn!("the notebook ended halfway through a page: dropped");
                break;
            }
            match serde_json::from_slice(line)? {
                Line::Owner(k) => {
                    n.owners.insert(k);
                }
                Line::Cheat(p) => {
                    n.cheats.insert(cheater(&p, network)?, p);
                }
                Line::Draft(d) => n.drafts.push(d),
                Line::Ticket(p) => {
                    let t = n.ticket(&p)?;
                    let (key, name, w) = t.ok_or(Error::Security("damaged notebook"))?;
                    n.admit(key, &name, w);
                }
                Line::Page(p) => match n.check(&p, false)? {
                    Ok(kept) => n.keep(kept),
                    Err(v) => {
                        tracing::warn!("damaged notebook: {v:?}");
                        return Err(Error::Security("the notebook on disk is damaged"));
                    }
                },
            }
            n.size += line.len() as u64;
        }
        n.file.set_len(n.size)?;
        n.file.seek(SeekFrom::Start(n.size))?;
        Ok(n)
    }
    /// One line at the end of the file. If it does not fit, nothing is left of it.
    fn save(&mut self, line: &Line, surely: bool) -> Result<()> {
        let mut b = serde_json::to_vec(line)?;
        b.push(b'\n');
        let mut done = self.file.write_all(&b);
        if surely {
            done = done.and_then(|()| self.file.sync_data());
        }
        if let Err(e) = done {
            self.file.set_len(self.size)?;
            self.file.seek(SeekFrom::Start(self.size))?;
            return Err(e.into());
        }
        self.size += b.len() as u64;
        Ok(())
    }

    // ---------- reading what arrives ----------

    /// Checks a page without keeping it. `live`: it comes from another device, not
    /// from our disk.
    fn check(&self, p: &Page, live: bool) -> Result<Result<Kept, Verdict>> {
        let no = |why| Ok(Err(Verdict::Refused(why)));
        if p.content.len() > MAX_CONTENT || p.top.body.len() > MAX_CONTENT {
            return no("too long");
        }
        let (top, hash_) = read_top(&p.top, &self.network)?;
        if hash("content", &p.content) != top.content {
            return no("the content was changed");
        }
        let c: Content = serde_json::from_str(&p.content)?;
        let what: Option<What> = serde_json::from_value(c.what).ok();
        let a = &top.author;
        if live {
            if self.cheats.contains_key(a) {
                return no("its author has cheated");
            }
            let left = self.people.get(a).and_then(|p| p.goodbye.as_ref());
            match left {
                Some((last, _)) if top.number > *last => return no("written after leaving"),
                Some((last, h)) if top.number == *last && h.as_ref() != Some(&hash_) => {
                    return no("not the last page the owner had");
                }
                Some(_) => {}
                None if *a == self.me
                    || self.present.contains_key(a)
                    || self.owners.contains(a) => {}
                None => return Ok(Err(Verdict::NotYet)),
            }
        }
        if let Some(chain) = self.chains.get(a) {
            let (last, before) = chain.last();
            if top.number <= last {
                return Ok(Err(match chain.get(top.number) {
                    Some(k) if k.hash != hash_ => Verdict::Cheat,
                    _ => Verdict::Known,
                }));
            }
            if top.number > last + 1 {
                return Ok(Err(Verdict::NotYet));
            }
            if top.before != before {
                // only a page we hold proves it, not a start we were told about
                let proof = !chain.pages.is_empty();
                return Ok(Err(if proof {
                    Verdict::Cheat
                } else {
                    Verdict::Refused("it does not follow the start")
                }));
            }
            if chain.size + p.content.len() + p.top.body.len() > MAX_PER_AUTHOR {
                return no("its author wrote too much");
            }
        } else if *a != self.me && !self.owners.contains(&self.me) {
            // we read from where the owner says, not from where somebody else would like
            let start = match self.people.get(&self.me).and_then(|p| p.welcome.as_ref()) {
                None => {
                    self.owners.contains(a)
                        && matches!(&what, Some(What::Welcome { key, .. }) if *key == self.me)
                }
                Some(w) => match w.from.get(a) {
                    Some((n, h)) => (*n + 1, Some(h)) == (top.number, top.before.as_ref()),
                    None => top.number == 1,
                },
            };
            if !start {
                return Ok(Err(Verdict::NotYet));
            }
        } else if top.number != 1 {
            return Ok(Err(Verdict::NotYet));
        }
        Ok(Ok(Kept {
            top,
            hash: hash_,
            what,
            page: p.clone(),
        }))
    }
    fn admit(&mut self, key: Key, name: &str, w: Welcome) {
        let p = self.people.entry(key).or_default();
        p.name = name.into();
        p.welcome.get_or_insert(w);
    }
    /// The welcome on this page, if an owner really wrote it for somebody else.
    fn ticket(&self, p: &Page) -> Result<Option<(Key, String, Welcome)>> {
        let (top, _) = read_top(&p.top, &self.network)?;
        if hash("content", &p.content) != top.content || !self.owners.contains(&top.author) {
            return Ok(None);
        }
        let c: Content = serde_json::from_str(&p.content)?;
        Ok(match serde_json::from_value(c.what) {
            Ok(What::Welcome {
                key, name, from, ..
            }) if key != self.me => Some((
                key,
                name,
                Welcome {
                    by: top.author,
                    number: top.number,
                    from,
                },
            )),
            _ => None,
        })
    }
    /// The page that let us in, to show to whoever has not heard of us.
    pub fn our_ticket(&self) -> Option<Page> {
        let w = self.people.get(&self.me)?.welcome.as_ref()?;
        Some(self.chains.get(&w.by)?.get(w.number)?.page.clone())
    }
    fn keep(&mut self, k: Kept) {
        let a = k.top.author;
        self.version += 1;
        if a == self.me {
            self.drafts.retain(|d| d.content != k.page.content);
        }
        if self.owners.contains(&a) {
            if !matches!(&k.what, Some(What::Say { .. })) {
                self.people_version = self.version;
            }
            match &k.what {
                Some(What::Welcome {
                    key,
                    name,
                    from,
                    with,
                }) => {
                    if *key == self.me {
                        for (k, name) in with {
                            let p = self.people.entry(*k).or_default();
                            p.name.clone_from(name);
                            p.earlier = true;
                        }
                    }
                    let w = Welcome {
                        by: a,
                        number: k.top.number,
                        from: from.clone(),
                    };
                    self.admit(*key, name, w);
                }
                Some(What::Goodbye { key, last, hash }) => {
                    let p = self.people.entry(*key).or_default();
                    if p.goodbye.is_none() {
                        p.goodbye = Some((*last, hash.clone()));
                    }
                }
                _ => {}
            }
        }
        let chain = self.chains.entry(a).or_insert_with(|| Chain {
            start: k.top.number - 1,
            before: k.top.before.clone(),
            ..Chain::default()
        });
        chain.size += k.page.content.len() + k.page.top.body.len();
        chain.pages.push(k);
    }
    /// A page from another device.
    pub fn receive(&mut self, p: Page) -> Result<Verdict> {
        match self.check(&p, true)? {
            Ok(k) => {
                self.save(&Line::Page(p), false)?;
                self.keep(k);
                Ok(Verdict::New)
            }
            Err(Verdict::Cheat) => {
                let (top, _) = read_top(&p.top, &self.network)?;
                let ours = self.chains.get(&top.author).and_then(|c| {
                    let at = top.number.min(c.last().0);
                    c.get(at).map(|k| k.page.top.clone())
                });
                if let Some(ours) = ours {
                    self.accuse((ours, p.top))?;
                }
                Ok(Verdict::Cheat)
            }
            Err(Verdict::NotYet) => {
                let unknown = |k: &Key| self.people.get(k).is_none_or(|p| p.welcome.is_none());
                if let Some((key, name, w)) = self.ticket(&p)?.filter(|(k, ..)| unknown(k)) {
                    self.save(&Line::Ticket(p), false)?;
                    self.admit(key, &name, w);
                    self.version += 1;
                    self.people_version = self.version;
                }
                Ok(Verdict::NotYet)
            }
            Err(v) => Ok(v),
        }
    }
    /// Keeps a proof, ours or received, if it holds. True if it is new.
    pub fn accuse(&mut self, p: Proof) -> Result<bool> {
        let who = cheater(&p, &self.network)?;
        if self.cheats.contains_key(&who) {
            return Ok(false);
        }
        self.save(&Line::Cheat(p.clone()), true)?;
        self.cheats.insert(who, p);
        self.version += 1;
        self.people_version = self.version;
        Ok(true)
    }

    // ---------- writing ----------

    /// Says something to the group. If we have not met anybody yet, it waits.
    pub fn say(&mut self, topic: &str, text: &str) -> Result<()> {
        if text.len() > MAX_TEXT || topic.len() > 64 {
            return Err(Error::User(format!("too long: {MAX_TEXT} bytes at most")));
        }
        self.honest()?;
        let d = Draft {
            time: now(),
            content: content(What::Say {
                topic: topic.into(),
                text: text.into(),
            })?,
        };
        if self.settled {
            return self.sign(d);
        }
        self.save(&Line::Draft(d.clone()), true)?;
        self.drafts.push(d);
        self.version += 1;
        Ok(())
    }
    fn honest(&self) -> Result<()> {
        if self.cheats.contains_key(&self.me) {
            return Err(Error::User(
                "this device signed two different pages in the same place, probably because an old copy of its folder was put back: remove it from the network and invite it again".into(),
            ));
        }
        Ok(())
    }
    fn sign(&mut self, d: Draft) -> Result<()> {
        self.honest()?;
        let (last, before) = self.chains.get(&self.me).map_or((0, None), Chain::last);
        let mut told = BTreeMap::new();
        for k in self.chains.get(&self.me).iter().flat_map(|c| &c.pages) {
            told.extend(k.top.read.iter().map(|(k, (n, _))| (*k, *n)));
        }
        let mut read = self.heads();
        read.retain(|k, (n, _)| *k != self.me && told.get(k) != Some(n));
        let top = Top {
            network: self.network.clone(),
            author: self.me,
            number: last + 1,
            before,
            time: d.time,
            content: hash("content", &d.content),
            read,
        };
        let page = Page {
            top: self.pen.sign(PURPOSE, serde_json::to_string(&top)?),
            content: d.content,
        };
        let Ok(kept) = self.check(&page, false)? else {
            return Err(Error::User("this device wrote too much".into()));
        };
        // on disk for sure before anyone hears about it: writing another page with the
        // same number after a power failure would look like cheating
        self.save(&Line::Page(page), true)?;
        self.keep(kept);
        Ok(())
    }
    /// Another device told us how far it got. `ours`: how many pages of ours it has.
    pub fn meet(&mut self, ours: u64) -> Result<()> {
        let (at, most) = self.met.unwrap_or((Instant::now(), 0));
        self.met = Some((at, most.max(ours)));
        self.settle()
    }
    pub fn is_settled(&self) -> bool {
        self.settled
    }
    /// Signs what was waiting, once we have our own pages back.
    pub fn settle(&mut self) -> Result<()> {
        let Some((at, ours)) = self.met.filter(|_| !self.settled) else {
            return Ok(());
        };
        let have = self.chains.get(&self.me).map_or(0, |c| c.last().0);
        // whoever announces pages that do not exist only makes us wait a little
        if have < ours && at.elapsed() < CATCH_UP {
            return Ok(());
        }
        self.settled = true;
        for d in self.drafts.clone() {
            self.sign(d)?;
        }
        self.greet()
    }

    // ---------- who is in the group ----------

    /// The network's list has changed, or we have just started.
    pub fn set_present(&mut self, devices: Vec<Device>) -> Result<()> {
        for d in devices.iter().filter(|d| d.owner) {
            if !self.owners.contains(&d.sign) {
                self.save(&Line::Owner(d.sign), true)?;
                self.owners.insert(d.sign);
            }
        }
        let present = devices.into_iter().map(|d| (d.sign, d)).collect();
        if self.present != present {
            self.present = present;
            self.version += 1;
            self.people_version = self.version;
        }
        self.greet()
    }
    /// The owner writes who came and who went.
    fn greet(&mut self) -> Result<()> {
        if !self.settled || !self.present.get(&self.me).is_some_and(|d| d.owner) {
            return Ok(());
        }
        let new = self.present.values().filter(|d| d.sign != self.me);
        let new: Vec<_> = new.map(|d| (d.sign, d.name.clone())).collect();
        for (key, name) in new {
            if self.people.get(&key).is_some_and(|p| p.welcome.is_some()) {
                continue;
            }
            let mut from = self.heads();
            from.retain(|k, _| *k != key && *k != self.me);
            let with = self.people.iter();
            let with = with.filter(|(_, p)| p.welcome.is_some() && p.goodbye.is_none());
            let with = with.map(|(k, p)| (*k, p.name.clone())).collect();
            self.sign(Draft {
                time: now(),
                content: content(What::Welcome {
                    key,
                    name,
                    from,
                    with,
                })?,
            })?;
        }
        let mut say = vec![];
        for (key, p) in &self.people {
            if !self.present.contains_key(key) && p.goodbye.is_none() {
                let (last, hash) = self.chains.get(key).map_or((0, None), Chain::last);
                say.push(What::Goodbye {
                    key: *key,
                    last,
                    hash,
                });
            }
        }
        for what in say {
            self.sign(Draft {
                time: now(),
                content: content(what)?,
            })?;
        }
        Ok(())
    }
    pub fn is_present(&self, k: &Key) -> bool {
        self.present.contains_key(k)
    }
    pub fn name(&self, k: &Key) -> String {
        let present = self.present.get(k).map(|d| d.name.clone());
        let known = || self.people.get(k).map(|p| p.name.clone());
        let name = present.or_else(known).filter(|n| !n.is_empty());
        name.unwrap_or_else(|| k.to_string()[..8].to_lowercase())
    }
    /// Name, and whether it left and whether it cheated.
    pub fn members(&self) -> Vec<(Key, bool, bool)> {
        let mut all: BTreeSet<Key> = self.present.keys().copied().collect();
        all.extend(self.people.keys());
        all.into_iter()
            .map(|k| {
                (
                    k,
                    !self.present.contains_key(&k),
                    self.cheats.contains_key(&k),
                )
            })
            .collect()
    }

    // ---------- passing pages on ----------

    pub fn heads(&self) -> Heads {
        let heads = self.chains.iter().filter_map(|(k, c)| {
            let (n, h) = c.last();
            Some((*k, (n, h?)))
        });
        heads.collect()
    }
    /// Up to where `peer` is not meant to read, for an author. `None`: we do not know
    /// yet, so it gets nothing from us.
    fn hidden(&self, peer: &Key, author: &Key) -> Option<u64> {
        if peer == author {
            return Some(0);
        }
        match self.people.get(peer).and_then(|p| p.welcome.as_ref()) {
            Some(w) if w.by == *author => Some(w.number - 1),
            Some(w) => Some(w.from.get(author).map_or(0, |(n, _)| *n)),
            // whatever we have, whoever was in before us may read
            None => {
                let earlier = self.people.get(peer).is_some_and(|p| p.earlier);
                (earlier || self.owners.contains(peer)).then_some(0)
            }
        }
    }
    /// Some of the pages `peer` lacks, knowing how far it has got. The owner's come
    /// first, because they explain the others.
    pub fn missing(
        &self,
        peer: &Key,
        has: &BTreeMap<Key, u64>,
        most: usize,
    ) -> Vec<(Key, u64, Page)> {
        let mut out = vec![];
        if !self.is_present(peer) {
            return out;
        }
        for owners in [true, false] {
            for (author, chain) in &self.chains {
                if self.owners.contains(author) != owners || self.cheats.contains_key(author) {
                    continue;
                }
                let Some(hidden) = self.hidden(peer, author) else {
                    continue;
                };
                let from = hidden.max(has.get(author).copied().unwrap_or(0));
                let left = self.people.get(author).and_then(|p| p.goodbye.as_ref());
                let to = chain.last().0.min(left.map_or(u64::MAX, |(n, _)| *n));
                if from < chain.start {
                    continue; // we started reading later than that
                }
                for n in from + 1..=to {
                    if out.len() == most {
                        return out;
                    }
                    out.extend(chain.get(n).map(|k| (*author, n, k.page.clone())));
                }
            }
        }
        out
    }
    /// The pages where somebody else's heads contradict ours: seeing them, the other
    /// side can prove who cheated.
    pub fn contradicting(&self, heads: &Heads) -> Vec<Page> {
        let other = heads.iter().filter_map(|(k, (n, h))| {
            let ours = self.chains.get(k)?.get(*n)?;
            (ours.hash != *h).then(|| ours.page.clone())
        });
        other.collect()
    }
    pub fn proofs(&self) -> impl Iterator<Item = (&Key, &Proof)> {
        self.cheats.iter()
    }

    // ---------- showing ----------

    /// Everything that was said, in an order that is the same for everybody who has the
    /// same pages: an answer never comes before what its author had read.
    pub fn messages(&self) -> Vec<Message> {
        let mut when: BTreeMap<Key, Vec<u64>> = BTreeMap::new();
        let mut going = true;
        while going {
            going = false;
            for (a, c) in &self.chains {
                loop {
                    let done = when.get(a).map_or(0, Vec::len);
                    let Some(k) = c.pages.get(done) else { break };
                    let mut t = k.top.time;
                    if let Some(prev) = when.get(a).and_then(|v| v.last()) {
                        t = t.max(prev.saturating_add(1));
                    }
                    let mut wait = false;
                    for (b, (n, h)) in &k.top.read {
                        let Some(c) = self.chains.get(b) else {
                            continue;
                        };
                        if c.get(*n).is_none_or(|k| k.hash != *h) {
                            continue;
                        }
                        let i = usize::try_from(n - c.start - 1).unwrap_or(usize::MAX);
                        match when.get(b).and_then(|v| v.get(i)) {
                            Some(x) => t = t.max(x.saturating_add(1)),
                            None => wait = true,
                        }
                    }
                    if wait {
                        break;
                    }
                    when.entry(*a).or_default().push(t);
                    going = true;
                }
            }
        }
        let mut out = vec![];
        for (a, c) in &self.chains {
            let left = self.people.get(a).and_then(|p| p.goodbye.as_ref());
            for (i, k) in c.pages.iter().enumerate() {
                let Some(What::Say { topic, text }) = &k.what else {
                    continue;
                };
                let t = when.get(a).and_then(|v| v.get(i)).copied();
                let m = Message {
                    id: format!("{a}/{}", k.top.number),
                    from: self.name(a),
                    mine: *a == self.me,
                    time: k.top.time,
                    topic: topic.clone(),
                    text: text.clone(),
                    doubtful: self.cheats.contains_key(a)
                        || left.is_some_and(|(n, _)| k.top.number > *n),
                    waiting: false,
                };
                out.push(((t.unwrap_or(u64::MAX), *a, k.top.number), m));
            }
        }
        out.sort_by_key(|(k, _)| *k);
        let mut out: Vec<_> = out.into_iter().map(|(_, m)| m).collect();
        for (i, d) in self.drafts.iter().enumerate() {
            let c = serde_json::from_str::<Content>(&d.content);
            let what = c.and_then(|c| serde_json::from_value(c.what));
            if let Ok(What::Say { topic, text }) = what {
                out.push(Message {
                    id: format!("{}/waiting-{i}", self.me),
                    from: self.name(&self.me),
                    mine: true,
                    time: d.time,
                    topic,
                    text,
                    doubtful: false,
                    waiting: true,
                });
            }
        }
        out
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
