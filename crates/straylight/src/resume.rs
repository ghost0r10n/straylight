//! Streams that outlive the link they travel on.
//!
//! Tor paths die, sometimes without telling anyone. Every byte has a number: the
//! sender keeps a copy until the other side has used it, so after a drop both sides
//! carry on over a new link from the last byte received. No cryptography here:
//! links are already encrypted and tied to a device.
use crate::error::{Error, Result};
use crate::link::Stream as Raw;
use std::collections::VecDeque;
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{
    AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf, ReadHalf, WriteHalf,
};
use tokio::sync::{Notify, mpsc};
use tokio::time::timeout;
use tokio_util::sync::{CancellationToken, DropGuard, WaitForCancellationFutureOwned};

/// Bytes on their way, per direction: the most each side keeps in memory.
const WINDOW: usize = 1 << 20;
const CHUNK: usize = 16 * 1024;
const ACK_EVERY: u64 = 64 * 1024;
/// How long a stream waits for a new link before giving up.
pub(crate) const RESUME_FOR: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 150 });

const DATA: u8 = 1;
const ACK: u8 = 2;
/// The end counts as one more byte, so that it gets confirmed too.
const END: u8 = 3;
/// Nobody is reading on the other side any more.
const RESET: u8 = 4;

#[derive(Default)]
struct State {
    /// sent or to be sent, not yet used by the other side; starts at byte `base`
    out: VecDeque<u8>,
    base: u64,
    out_ended: bool,
    end_used: bool,
    /// received, not yet handed to the program
    inbox: VecDeque<u8>,
    got: u64,
    used: u64,
    in_ended: bool,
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
        let n = n.min(self.out_end());
        if n > self.base {
            self.out.drain(..(n - self.base) as usize);
            self.base = n;
        }
        Ok(())
    }
    /// Bytes already received are skipped: two links may overlap for a moment.
    fn received(&mut self, at: u64, b: &[u8]) -> Result<()> {
        let Some(known) = self.got.checked_sub(at) else {
            return Err(Error::Security("missing bytes"));
        };
        let new = b.get(known as usize..).unwrap_or_default();
        if !new.is_empty() {
            if self.in_ended || self.inbox.len() + new.len() > WINDOW {
                return Err(Error::Security("too many bytes"));
            }
            self.inbox.extend(new);
            self.got += new.len() as u64;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    /// something to write on the link
    work: Notify,
    /// room for more bytes from the program
    room: Notify,
    /// bytes for the program
    data: Notify,
}
impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What is left of a link once it stops being useful.
enum Left {
    Finished,
    Reset,
    Broken,
}

/// The rest of the program's grip on a stream.
#[derive(Clone)]
pub(crate) struct Handle {
    shared: Arc<Shared>,
    attach: mpsc::Sender<(Raw, u64)>,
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
    /// Carries on over a new link; `theirs` is how much the other side has.
    pub async fn attach(&self, link: Raw, theirs: u64) -> Result<()> {
        let sent = self.attach.send((link, theirs)).await;
        sent.map_err(|_| Error::Closed)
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
    mut links: mpsc::Receiver<(Raw, u64)>,
    lost: Arc<Notify>,
    cut: CancellationToken,
    gone: CancellationToken,
    failed: DropGuard,
) {
    let (r, w) = tokio::io::split(inner);
    let carry = async {
        loop {
            // the first link arrives by itself, later ones have to be asked for
            let Ok(Some((mut link, mut theirs))) = timeout(RESUME_FOR, links.recv()).await else {
                return false;
            };
            loop {
                let end = tokio::select! {
                    end = travel(link, theirs, &shared, &gone) => end,
                    Some(newer) = links.recv() => { (link, theirs) = newer; continue }
                };
                match end {
                    Ok(Left::Finished) => return true,
                    // they stopped reading after we had read everything: not a failure
                    Ok(Left::Reset) => return shared.lock().read_all(),
                    Ok(Left::Broken) if shared.lock().finished() => return true,
                    Ok(Left::Broken) => break,
                    Err(e) => {
                        tracing::warn!("stream closed: {e}");
                        return false;
                    }
                }
            }
            lost.notify_one();
        }
    };
    let well = tokio::select! {
        biased;
        () = cut.cancelled() => false,
        well = carry => well,
        () = from_program(r, &shared) => false,
        () = to_program(w, &shared) => false,
    };
    if well {
        failed.disarm();
    }
}
async fn from_program(mut r: ReadHalf<DuplexStream>, s: &Shared) {
    let mut b = vec![0; CHUNK];
    loop {
        let room = WINDOW - s.lock().out.len();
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
        s.work.notify_one();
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
            s.work.notify_one();
            return std::future::pending().await;
        }
        if b.is_empty() {
            s.data.notified().await;
        } else {
            s.work.notify_one();
        }
    }
}
/// Uses one link until it breaks or there is nothing left to do.
async fn travel(link: Raw, theirs: u64, s: &Shared, gone: &CancellationToken) -> Result<Left> {
    {
        let st = s.lock();
        if theirs < st.base || theirs > st.out_end() + u64::from(st.out_ended) {
            return Err(Error::Security("impossible resume point"));
        }
    }
    let (r, w) = tokio::io::split(link);
    tokio::select! { x = read_link(r, s) => x, x = write_link(w, theirs, s, gone) => x }
}
async fn read_link(mut r: ReadHalf<Raw>, s: &Shared) -> Result<Left> {
    let mut b = vec![0; CHUNK];
    loop {
        let head = async { Ok::<_, io::Error>((r.read_u8().await?, r.read_u64().await?)) };
        let Ok((what, at)) = head.await else {
            return Ok(Left::Broken);
        };
        match what {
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
                s.data.notify_one();
            }
            END => {
                {
                    let mut st = s.lock();
                    if !st.in_ended {
                        if at != st.got {
                            return Err(Error::Security("missing bytes"));
                        }
                        st.in_ended = true;
                        st.got += 1;
                    }
                }
                s.data.notify_one();
            }
            ACK => {
                s.lock().acked(at)?;
                s.room.notify_one();
                s.work.notify_one();
            }
            RESET => return Ok(Left::Reset),
            _ => return Err(Error::Security("unknown piece")),
        }
    }
}
async fn write_link(
    mut w: WriteHalf<Raw>,
    mut next: u64,
    s: &Shared,
    gone: &CancellationToken,
) -> Result<Left> {
    let mut confirmed = 0;
    let mut frame = Vec::with_capacity(CHUNK + 11);
    loop {
        let mut last = None;
        frame.clear();
        {
            let st = s.lock();
            let mut say = |what: u8, at: u64| {
                frame.push(what);
                frame.extend(at.to_be_bytes());
            };
            // the other side may have used bytes sent over a previous link
            next = next.max(st.base);
            if st.used >= confirmed + ACK_EVERY || (st.read_all() && st.used > confirmed) {
                confirmed = st.used;
                say(ACK, confirmed);
            } else if next < st.out_end() {
                let from = (next - st.base) as usize;
                let n = (st.out.len() - from).min(CHUNK);
                say(DATA, next);
                frame.extend((n as u16).to_be_bytes());
                frame.extend(st.out.range(from..from + n));
                next += n as u64;
            } else if st.out_ended && !st.end_used && next == st.out_end() {
                say(END, next);
                next += 1;
            } else if st.finished() {
                last = Some(Left::Finished);
            } else if st.end_used && gone.is_cancelled() {
                say(RESET, 0);
                last = Some(Left::Reset);
            }
        }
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
                () = s.work.notified() => {}
                () = gone.cancelled(), if !gone.is_cancelled() => {}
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
        s.in_ended = true;
        assert!(s.received(6, b"g").is_err(), "after the end");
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
    }
}
