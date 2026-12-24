//! Streams that outlive the link they travel on, and can use several at once.
//!
//! Tor paths die, sometimes without telling anyone. Every byte has a number: the
//! sender keeps a copy until the other side has used it, so after a drop both sides
//! carry on over a new link from the last byte received. For the same reason a big
//! transfer can be spread over a few links ("lanes"): pieces are put back in order on
//! arrival. No cryptography here: links are already encrypted and tied to a device.
use crate::error::{Error, Result};
use crate::link::Stream as Raw;
use futures::StreamExt;
use futures::stream::FuturesUnordered;
use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{
    AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf, ReadHalf, WriteHalf,
};
use tokio::sync::{Notify, mpsc, watch};
use tokio::time::{Instant, sleep, sleep_until};
use tokio_util::sync::{CancellationToken, DropGuard, WaitForCancellationFutureOwned};

/// Bytes on their way, per direction: the most each side keeps in memory.
const WINDOW: usize = 1 << 20;
/// The same, once the stream uses several lanes.
const WIDE_WINDOW: usize = 4 << 20;
const CHUNK: usize = 16 * 1024;
const ACK_EVERY: u64 = 64 * 1024;
const GOT_EVERY: u64 = 32 * 1024;
/// How long a stream waits for a new link before giving up.
pub(crate) const RESUME_FOR: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 150 });
/// The most lanes a stream can have, the first included. Measured: more do not help.
pub(crate) const MAX_LANES: usize = 4;
/// An extra lane with nothing to carry is given back after this long.
const LANE_IDLE: Duration = Duration::from_millis(if cfg!(test) { 700 } else { 60_000 });
/// A piece still on its way after this long is sent again on a lane with nothing new
/// to carry; after twice as long on a third one, and so on.
const LATE: Duration = Duration::from_millis(if cfg!(test) { 200 } else { 2000 });
const TICK: Duration = Duration::from_millis(200);
/// When everything has arrived, how long the slower lanes have to say so.
const LAST_WORDS: Duration = Duration::from_secs(5);

const DATA: u8 = 1;
const ACK: u8 = 2;
/// The end counts as one more byte, so that it gets confirmed too.
const END: u8 = 3;
/// Nobody is reading on the other side any more.
const RESET: u8 = 4;
/// How many bytes have arrived on this lane. Only with several lanes.
const GOT: u8 = 5;

/// What is on its way on one link.
struct Lane {
    /// first byte, length, and how much this lane had sent once the piece was gone
    pieces: VecDeque<(u64, u64, u64)>,
    sent: u64,
    /// how much of it is known to have arrived
    done: u64,
    /// bytes received here, and how many of them we have told
    arrived: u64,
    /// bytes per second, as the other side sees them
    rate: f64,
    measured: (Instant, u64),
    last_used: Instant,
}
impl Lane {
    fn new() -> Self {
        Self {
            pieces: VecDeque::new(),
            sent: 0,
            done: 0,
            arrived: 0,
            rate: 170e3,
            measured: (Instant::now(), 0),
            last_used: Instant::now(),
        }
    }
    /// How much to entrust to this lane: about a second and a half of its own pace,
    /// so that a clogged path holds little of what everyone else is waiting for.
    fn room(&self) -> bool {
        let limit = (self.rate * 1.5).clamp(48e3, 384e3) as u64;
        self.sent - self.done < limit
    }
    fn confirmed(&mut self, done: u64) {
        self.done = self.done.max(done);
        let (at, before) = self.measured;
        let t = at.elapsed().as_secs_f64();
        if t > 0.3 {
            let now = (self.done - before) as f64 / t;
            self.rate = now.max(self.rate * 0.7 + now * 0.3);
            self.measured = (Instant::now(), self.done);
        }
    }
}
/// A piece on its way.
struct Piece {
    len: u64,
    since: Instant,
    lanes: u8,
}

#[derive(Default)]
struct State {
    /// sent or to be sent, not yet used by the other side; starts at byte `base`
    out: VecDeque<u8>,
    base: u64,
    /// first byte never sent
    next: u64,
    out_ended: bool,
    end_used: bool,
    /// pieces whose lane died before they were known to have arrived
    again: BTreeMap<u64, u64>,
    flying: BTreeMap<u64, Piece>,
    lanes: BTreeMap<u64, Lane>,
    /// we may send out of order, and more
    wide: bool,

    /// received, not yet handed to the program
    inbox: VecDeque<u8>,
    /// received too early: something before them is missing
    early: BTreeMap<u64, Vec<u8>>,
    early_bytes: usize,
    got: u64,
    used: u64,
    end_at: Option<u64>,
    in_ended: bool,
    /// they may send out of order, and more
    accepts_wide: bool,
}
impl State {
    fn out_end(&self) -> u64 {
        self.base + self.out.len() as u64
    }
    fn finished(&self) -> bool {
        self.end_used && self.read_all()
    }
    fn read_all(&self) -> bool {
        self.in_ended && self.used == self.got
    }
    fn acked(&mut self, n: u64) -> Result<()> {
        if n > self.out_end() + u64::from(self.out_ended) {
            return Err(Error::Security("confirmed bytes never sent"));
        }
        if n > self.out_end() {
            self.end_used = true;
        }
        self.arrived_until(n);
        let n = n.min(self.out_end());
        if n > self.base {
            self.out.drain(..(n - self.base) as usize);
            self.base = n;
            self.next = self.next.max(n);
        }
        Ok(())
    }
    /// With several lanes the point may be a little old: confirmations that left
    /// after it can arrive first, over another lane.
    fn can_resume_from(&self, n: u64) -> bool {
        (self.wide || n >= self.base) && n <= self.out_end() + u64::from(self.out_ended)
    }
    /// The other side has everything before `n`.
    fn arrived_until(&mut self, n: u64) {
        self.flying.retain(|at, p| at + p.len > n);
        self.again.retain(|at, len| *at + *len > n);
        for l in self.lanes.values_mut() {
            while let Some(&(at, len, done)) = l.pieces.front()
                && at + len <= n
            {
                l.pieces.pop_front();
                l.confirmed(done);
            }
        }
    }
    /// The other side has received this many bytes on one lane.
    fn got_on(&mut self, lane: u64, n: u64) -> Result<()> {
        let Some(l) = self.lanes.get_mut(&lane) else {
            return Ok(());
        };
        if n > l.sent {
            return Err(Error::Security("confirmed bytes never sent"));
        }
        l.confirmed(n);
        while let Some(&(at, _, done)) = l.pieces.front()
            && done <= n
        {
            l.pieces.pop_front();
            self.flying.remove(&at);
        }
        Ok(())
    }
    /// What this lane should carry next: first byte and length. The end has the
    /// number right after the last byte.
    fn take(&mut self, lane: u64) -> Option<(u64, u64)> {
        let l = self.lanes.get_mut(&lane)?;
        if self.wide && !l.room() {
            return None;
        }
        let out_end = self.base + self.out.len() as u64;
        let (at, len) = if let Some(piece) = self.again.pop_first() {
            piece
        } else if self.next < out_end {
            (self.next, (out_end - self.next).min(CHUNK as u64))
        } else if self.out_ended && !self.end_used && self.next == out_end {
            (out_end, 1)
        } else if self.wide {
            // nothing new: help with the oldest pieces stuck on another lane, which are
            // probably what everybody is waiting for
            let (at, p) = self.flying.iter_mut().find(|(at, p)| {
                p.since.elapsed() > LATE * u32::from(p.lanes)
                    && l.pieces.iter().all(|(mine, _, _)| mine != *at)
            })?;
            (*at, p.len)
        } else {
            return None;
        };
        self.next = self.next.max(at + len);
        // the beginning may have been used in the meantime
        let from = at.max(self.base);
        l.sent += at + len - from;
        l.pieces.push_back((at, len, l.sent));
        l.last_used = Instant::now();
        let p = self.flying.entry(at).or_insert(Piece {
            len,
            since: Instant::now(),
            lanes: 0,
        });
        p.lanes += 1;
        Some((from, at + len - from))
    }
    /// A lane is gone: what it was carrying goes to the others.
    fn lane_gone(&mut self, lane: u64) {
        let Some(l) = self.lanes.remove(&lane) else {
            return;
        };
        for (at, len, _) in l.pieces {
            if let Some(p) = self.flying.get_mut(&at) {
                p.lanes -= 1;
                if p.lanes == 0 {
                    self.flying.remove(&at);
                    self.again.insert(at, len);
                }
            }
        }
    }
    /// Bytes already received are skipped: lanes may repeat each other.
    fn received(&mut self, at: u64, b: &[u8]) -> Result<()> {
        let limit = if self.accepts_wide {
            WIDE_WINDOW
        } else {
            WINDOW
        } as u64;
        let end = at.checked_add(b.len() as u64);
        let end = end.ok_or(Error::Security("impossible piece"))?;
        if end <= self.got {
            return Ok(());
        }
        if self.in_ended || self.end_at.is_some_and(|e| end > e) || end > self.used + limit {
            return Err(Error::Security("too many bytes"));
        }
        if at > self.got {
            if !self.accepts_wide {
                return Err(Error::Security("missing bytes"));
            }
            if self.early.get(&at).is_none_or(|x| x.len() < b.len()) {
                self.early_bytes += b.len();
                if self.early_bytes > 2 * WIDE_WINDOW {
                    return Err(Error::Security("too many bytes"));
                }
                let old = self.early.insert(at, b.to_vec());
                self.early_bytes -= old.map_or(0, |x| x.len());
            }
            return Ok(());
        }
        self.append(at, b);
        while let Some(e) = self.early.first_entry()
            && *e.key() <= self.got
        {
            let (at, b) = e.remove_entry();
            self.early_bytes -= b.len();
            self.append(at, &b);
        }
        self.maybe_ended();
        Ok(())
    }
    fn append(&mut self, at: u64, b: &[u8]) {
        let new = b.get((self.got - at) as usize..).unwrap_or_default();
        self.inbox.extend(new);
        self.got += new.len() as u64;
    }
    fn ends_at(&mut self, at: u64) -> Result<()> {
        if self.end_at.is_some_and(|e| e == at) {
            return Ok(());
        }
        let beyond = self.early.iter().any(|(a, b)| a + b.len() as u64 > at);
        if self.end_at.is_some() || beyond || at < self.got {
            return Err(Error::Security("two different ends"));
        }
        if at > self.got && !self.accepts_wide {
            return Err(Error::Security("missing bytes"));
        }
        self.end_at = Some(at);
        self.maybe_ended();
        Ok(())
    }
    fn maybe_ended(&mut self) {
        if !self.in_ended && self.end_at == Some(self.got) {
            self.in_ended = true;
            self.got += 1;
        }
    }
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    /// something to write: every lane has a look
    work: watch::Sender<()>,
    /// room for more bytes from the program
    room: Notify,
    /// bytes for the program
    data: Notify,
}
impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn wake(&self) {
        self.work.send_replace(());
    }
}

/// What is left of a link once it stops being useful.
enum Left {
    Finished,
    Reset,
    Broken,
}
/// A link for a stream. `extra`: it goes next to the ones in use instead of
/// replacing the main one; `over` fires when the stream lets go of it.
struct NewLane {
    link: Raw,
    theirs: u64,
    extra: Option<CancellationToken>,
    /// we asked for it, so we are the ones to give it back
    ours: bool,
}

/// The rest of the program's grip on a stream.
#[derive(Clone)]
pub(crate) struct Handle {
    shared: Arc<Shared>,
    attach: mpsc::Sender<NewLane>,
    /// fires when the stream has no link and needs one
    pub lost: Arc<Notify>,
    /// cuts the stream at once, for instance when a permission is withdrawn
    pub cut: CancellationToken,
}
impl Handle {
    /// How many bytes have arrived so far.
    pub fn got(&self) -> u64 {
        self.shared.lock().got
    }
    /// Bytes used at either end, in both directions.
    pub fn moved(&self) -> u64 {
        let s = self.shared.lock();
        s.base + s.used
    }
    /// From now on the other side may use several lanes...
    pub fn accept_wide(&self) {
        self.shared.lock().accepts_wide = true;
    }
    /// ...and so may we. Only after the other side has said it understands.
    pub fn go_wide(&self) {
        let mut s = self.shared.lock();
        (s.accepts_wide, s.wide) = (true, true);
        drop(s);
        self.shared.room.notify_one();
    }
    pub fn is_wide(&self) -> bool {
        self.shared.lock().wide
    }
    /// Carries on over a new link; `theirs` is how much the other side has.
    pub async fn attach(&self, link: Raw, theirs: u64) -> Result<()> {
        self.add(link, theirs, None, false).await.map(drop)
    }
    /// Adds a lane. The result fires when the stream lets go of it.
    pub async fn attach_extra(
        &self,
        link: Raw,
        theirs: u64,
        ours: bool,
    ) -> Result<CancellationToken> {
        let over = CancellationToken::new();
        self.add(link, theirs, Some(over.clone()), ours).await?;
        Ok(over)
    }
    async fn add(
        &self,
        link: Raw,
        theirs: u64,
        extra: Option<CancellationToken>,
        ours: bool,
    ) -> Result<()> {
        let new = NewLane {
            link,
            theirs,
            extra,
            ours,
        };
        self.attach.send(new).await.map_err(|_| Error::Closed)
    }
}

/// A new stream: the end for the program, the handle and the work to be spawned.
pub(crate) fn stream() -> (Stream, Handle, impl Future<Output = ()> + Send) {
    let (app, inner) = tokio::io::duplex(4 * CHUNK);
    let (tx, rx) = mpsc::channel(1);
    let (gone, failed) = (CancellationToken::new(), CancellationToken::new());
    let h = Handle {
        shared: Arc::default(),
        attach: tx,
        lost: Arc::default(),
        cut: CancellationToken::new(),
    };
    let s = Stream {
        io: app,
        failed: Box::pin(failed.clone().cancelled_owned()),
        has_failed: false,
        _gone: gone.clone().drop_guard(),
    };
    let work = run(
        inner,
        h.shared.clone(),
        rx,
        h.lost.clone(),
        h.cut.clone(),
        gone,
        failed.drop_guard(),
    );
    (s, h, work)
}

async fn run(
    inner: DuplexStream,
    shared: Arc<Shared>,
    links: mpsc::Receiver<NewLane>,
    lost: Arc<Notify>,
    cut: CancellationToken,
    gone: CancellationToken,
    failed: DropGuard,
) {
    let (r, w) = tokio::io::split(inner);
    let well = tokio::select! {
        biased;
        () = cut.cancelled() => false,
        well = carry(links, &shared, &lost, &gone) => well,
        () = from_program(r, &shared) => false,
        () = to_program(w, &shared) => false,
    };
    if well {
        failed.disarm();
    }
}
/// Looks after the lanes. True if everything got through, both ways.
async fn carry(
    mut links: mpsc::Receiver<NewLane>,
    shared: &Shared,
    lost: &Notify,
    gone: &CancellationToken,
) -> bool {
    let mut lanes = FuturesUnordered::new();
    let mut main: Option<(u64, CancellationToken)> = None;
    let mut number = 0;
    // the first link arrives by itself, later ones have to be asked for
    let mut deadline = Instant::now() + RESUME_FOR;
    let mut over = false;
    loop {
        let (id, end) = tokio::select! {
            Some(new) = links.recv() => {
                if new.extra.is_some() && lanes.len() >= MAX_LANES {
                    new.extra.inspect(CancellationToken::cancel);
                    continue;
                }
                number += 1;
                let stop = CancellationToken::new();
                {
                    let mut st = shared.lock();
                    if !st.can_resume_from(new.theirs) {
                        tracing::warn!("stream closed: impossible resume point");
                        return false;
                    }
                    if new.extra.is_none()
                        && let Some((old, stop)) = main.replace((number, stop.clone()))
                    {
                        // before the new one starts, or bytes would go out of order
                        st.lane_gone(old);
                        stop.cancel();
                    }
                    st.arrived_until(new.theirs);
                    st.lanes.insert(number, Lane::new());
                }
                lanes.push(travel(number, new, shared, gone, stop));
                continue;
            }
            Some(x) = lanes.next(), if !lanes.is_empty() => x,
            () = sleep_until(deadline), if lanes.is_empty() || over => return over,
        };
        let finished = {
            let mut st = shared.lock();
            st.lane_gone(id);
            st.finished()
        };
        shared.wake();
        match end {
            // they stopped reading after we had read everything: not a failure
            Ok(Left::Reset) => return shared.lock().read_all(),
            Ok(Left::Finished | Left::Broken) if finished => {
                if lanes.is_empty() {
                    return true;
                }
                if !over {
                    (over, deadline) = (true, Instant::now() + LAST_WORDS);
                }
            }
            Ok(_) if lanes.is_empty() => {
                deadline = Instant::now() + RESUME_FOR;
                lost.notify_one();
            }
            Ok(_) => {}
            Err(e) => {
                tracing::warn!("stream closed: {e}");
                return false;
            }
        }
    }
}
async fn from_program(mut r: ReadHalf<DuplexStream>, s: &Shared) {
    let mut b = vec![0; CHUNK];
    loop {
        let room = {
            let st = s.lock();
            let window = if st.wide { WIDE_WINDOW } else { WINDOW };
            window - st.out.len()
        };
        if room == 0 {
            s.room.notified().await;
            continue;
        }
        let n = r.read(&mut b[..room.min(CHUNK)]).await.unwrap_or(0);
        {
            let mut st = s.lock();
            st.out.extend(&b[..n]);
            st.out_ended = n == 0;
        }
        s.wake();
        if n == 0 {
            return std::future::pending().await;
        }
    }
}
async fn to_program(mut w: WriteHalf<DuplexStream>, s: &Shared) {
    // if the program is gone, bytes are thrown away so that the rest can finish
    let mut listening = true;
    loop {
        let (b, end) = {
            let mut st = s.lock();
            let n = st.inbox.len().min(CHUNK);
            let b: Vec<u8> = st.inbox.drain(..n).collect();
            (b, st.in_ended && st.inbox.is_empty())
        };
        if !b.is_empty() {
            listening = listening && w.write_all(&b).await.is_ok();
            s.lock().used += b.len() as u64;
        }
        if end {
            let _ = w.shutdown().await;
            s.lock().used += 1;
            s.wake();
            return std::future::pending().await;
        }
        if b.is_empty() {
            s.data.notified().await;
        } else {
            s.wake();
        }
    }
}
/// Uses one link until it breaks or there is nothing left to do.
async fn travel(
    id: u64,
    new: NewLane,
    s: &Shared,
    gone: &CancellationToken,
    stop: CancellationToken,
) -> (u64, Result<Left>) {
    let _over = new.extra.clone().map(CancellationToken::drop_guard);
    let returns = new.extra.is_some() && new.ours;
    let (r, w) = tokio::io::split(new.link);
    let end = tokio::select! {
        x = read_link(id, r, s) => x,
        x = write_link(id, w, s, gone, returns) => x,
        () = stop.cancelled() => Ok(Left::Broken),
    };
    (id, end)
}
async fn read_link(id: u64, mut r: ReadHalf<Raw>, s: &Shared) -> Result<Left> {
    let mut b = vec![0; CHUNK];
    loop {
        let head = async { Ok::<_, io::Error>((r.read_u8().await?, r.read_u64().await?)) };
        let Ok((what, at)) = head.await else {
            return Ok(Left::Broken);
        };
        let n = match what {
            DATA => {
                let Ok(n) = r.read_u16().await else {
                    return Ok(Left::Broken);
                };
                let n = usize::from(n);
                if n > CHUNK {
                    return Err(Error::Security("piece too large"));
                }
                if r.read_exact(&mut b[..n]).await.is_err() {
                    return Ok(Left::Broken);
                }
                s.lock().received(at, &b[..n])?;
                n as u64
            }
            END => {
                s.lock().ends_at(at)?;
                1
            }
            ACK => {
                s.lock().acked(at)?;
                s.room.notify_one();
                s.wake();
                continue;
            }
            GOT => {
                s.lock().got_on(id, at)?;
                s.wake();
                continue;
            }
            RESET => return Ok(Left::Reset),
            _ => return Err(Error::Security("unknown piece")),
        };
        s.data.notify_one();
        let mut st = s.lock();
        if let Some(l) = st.lanes.get_mut(&id) {
            l.arrived += n;
            l.last_used = Instant::now();
        }
        if st.wide {
            drop(st);
            s.wake(); // to tell how much has arrived
        }
    }
}
async fn write_link(
    id: u64,
    mut w: WriteHalf<Raw>,
    s: &Shared,
    gone: &CancellationToken,
    returns: bool,
) -> Result<Left> {
    let mut work = s.work.subscribe();
    let (mut confirmed, mut told, mut quiet) = (0, 0, false);
    let mut frame = Vec::with_capacity(CHUNK + 11);
    loop {
        let mut last = None;
        // whether to look again soon, even if nobody calls
        let mut soon = false;
        frame.clear();
        {
            let mut st = s.lock();
            let Some(l) = st.lanes.get(&id) else {
                return Ok(Left::Broken); // replaced
            };
            let (arrived, idle) = (l.arrived, l.last_used.elapsed());
            let untold = if st.wide { arrived - told } else { 0 };
            let mut say = |what: u8, at: u64| {
                frame.push(what);
                frame.extend(at.to_be_bytes());
            };
            if st.used >= confirmed + ACK_EVERY || (st.read_all() && st.used > confirmed) {
                confirmed = st.used;
                say(ACK, confirmed);
            } else if untold >= GOT_EVERY || (quiet && untold > 0) {
                told = arrived;
                say(GOT, told);
            } else if let Some((at, len)) = st.take(id) {
                if at == st.out_end() {
                    say(END, at);
                } else {
                    let from = (at - st.base) as usize;
                    say(DATA, at);
                    frame.extend((len as u16).to_be_bytes());
                    frame.extend(st.out.range(from..from + len as usize));
                }
            } else if st.finished() {
                last = Some(Left::Finished);
            } else if st.end_used && gone.is_cancelled() {
                say(RESET, 0);
                last = Some(Left::Reset);
            } else if returns && idle > LANE_IDLE && untold == 0 {
                last = Some(Left::Broken);
            }
            soon |= st.wide && (untold > 0 || !st.flying.is_empty());
        }
        quiet = false;
        if !frame.is_empty() {
            let sent = async {
                w.write_all(&frame).await?;
                w.flush().await
            };
            if sent.await.is_err() {
                return Ok(Left::Broken);
            }
        } else if last.is_none() {
            tokio::select! {
                r = work.changed() => if r.is_err() { return Ok(Left::Broken) },
                () = gone.cancelled(), if !gone.is_cancelled() => {}
                () = sleep(TICK), if soon => quiet = true,
                () = sleep(LANE_IDLE), if returns => {}
            }
        }
        if let Some(l) = last {
            let _ = w.shutdown().await;
            return Ok(l);
        }
    }
}

/// An open stream to a service on another device. If the path drops it carries on
/// over a new one by itself; if the device is removed, or the service withdrawn,
/// reads and writes fail.
pub struct Stream {
    io: DuplexStream,
    failed: Pin<Box<WaitForCancellationFutureOwned>>,
    has_failed: bool,
    _gone: DropGuard,
}
impl Stream {
    fn check(&mut self, cx: &mut Context<'_>) -> io::Result<()> {
        if self.has_failed || self.failed.as_mut().poll(cx).is_ready() {
            self.has_failed = true;
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "connection closed",
            ));
        }
        Ok(())
    }
}
impl AsyncRead for Stream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let r = Pin::new(&mut self.io).poll_read(cx, buf);
        // a cut must never look like a normal end
        if buf.filled().len() == before && buf.remaining() > 0 {
            self.check(cx)?;
        }
        r
    }
}
impl AsyncWrite for Stream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.check(cx)?;
        Pin::new(&mut self.io).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.check(cx)?;
        Pin::new(&mut self.io).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_links_do_not_repeat_bytes() {
        let mut s = State::default();
        s.received(0, b"abcd").unwrap();
        s.received(2, b"cdef").unwrap();
        s.received(0, b"ab").unwrap();
        assert_eq!(s.inbox, *b"abcdef");
        assert_eq!(s.got, 6);
        assert!(s.received(7, b"h").is_err(), "a gap");
        assert!(s.received(6, &vec![0; WINDOW]).is_err(), "too much");
        assert!(s.received(u64::MAX, b"x").is_err());
        assert!(s.ends_at(5).is_err() && s.ends_at(7).is_err());
        s.ends_at(6).unwrap();
        s.ends_at(6).unwrap();
        assert!(s.in_ended && s.got == 7);
        assert!(s.received(6, b"gh").is_err(), "after the end");
    }
    #[test]
    fn only_bytes_really_sent_can_be_confirmed() {
        let mut s = State::default();
        s.out.extend(b"abcd");
        s.acked(3).unwrap();
        s.acked(1).unwrap(); // late, from an old link
        assert_eq!((s.base, s.out.len()), (3, 1));
        assert!(s.acked(5).is_err());
        s.out_ended = true;
        s.acked(5).unwrap();
        assert!(s.end_used && s.out.is_empty());
        s.lanes.insert(1, Lane::new());
        assert!(s.got_on(1, 1).is_err());
    }
    #[test]
    fn pieces_out_of_order_are_put_back() {
        let mut s = State {
            accepts_wide: true,
            ..State::default()
        };
        s.received(4, b"ef").unwrap();
        s.received(2, b"cde").unwrap();
        s.ends_at(8).unwrap();
        assert!(s.inbox.is_empty() && !s.in_ended);
        assert!(s.received(7, b"hi").is_err(), "past the end");
        s.received(0, b"ab").unwrap();
        assert_eq!((s.inbox == *b"abcdef", s.got), (true, 6));
        s.received(6, b"gh").unwrap();
        assert!(s.in_ended && s.early_bytes == 0 && s.early.is_empty());
        assert_eq!(s.inbox, *b"abcdefgh");
    }
    #[test]
    fn an_old_resume_point_is_fine_only_with_several_lanes() {
        let mut s = State::default();
        s.out.extend(b"abcdef");
        s.acked(4).unwrap();
        assert!(s.can_resume_from(4) && s.can_resume_from(6));
        assert!(!s.can_resume_from(3), "those bytes are gone");
        s.wide = true;
        assert!(s.can_resume_from(3));
        s.arrived_until(3);
        assert_eq!((s.base, s.next), (4, 4));
        assert!(!s.can_resume_from(7), "never sent");
    }
    #[test]
    fn early_bytes_have_a_limit() {
        let mut s = State {
            accepts_wide: true,
            ..State::default()
        };
        assert!(s.received(WIDE_WINDOW as u64, b"x").is_err());
        // overlapping pieces, to make us keep the same bytes many times
        let b = vec![0; CHUNK];
        let r = (1..5000u64).try_for_each(|at| s.received(at, &b));
        assert!(r.is_err() && s.early_bytes <= 2 * WIDE_WINDOW + CHUNK);
    }
    #[test]
    fn what_a_dead_lane_carried_is_sent_again() {
        let mut s = State {
            wide: true,
            ..State::default()
        };
        s.out.extend(vec![0; 3 * CHUNK]);
        s.lanes.insert(1, Lane::new());
        s.lanes.insert(2, Lane::new());
        let c = CHUNK as u64;
        assert_eq!(s.take(1), Some((0, c)));
        assert_eq!(s.take(2), Some((c, c)));
        assert_eq!(s.take(1), Some((2 * c, c)));
        assert_eq!(s.take(2), None, "too soon to repeat");
        s.got_on(1, c).unwrap(); // the first one arrived, the third did not
        s.lane_gone(1);
        assert_eq!(s.take(2), Some((2 * c, c)));
        assert_eq!(s.take(2), None);
        // nobody has anything new and a piece is late: a free lane repeats it, once
        s.lanes.insert(3, Lane::new());
        std::thread::sleep(LATE + Duration::from_millis(20));
        assert_eq!(s.take(3), Some((c, c)));
        s.acked(3 * c).unwrap();
        assert!(s.flying.is_empty() && s.lanes[&2].pieces.is_empty());
        assert_eq!(s.take(3), None);
        s.out_ended = true;
        assert_eq!(s.take(3), Some((3 * c, 1)));
        s.lane_gone(3);
        assert_eq!(s.take(2), Some((3 * c, 1)), "the end too");
    }
}
