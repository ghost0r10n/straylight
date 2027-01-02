//! A single link between two devices, carrying many streams (`yamux`).
use crate::error::{Error, Result};
use crate::keys::DeviceId;
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, ready};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, DuplexStream, ReadBuf};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;
use tokio_util::compat::{Compat, FuturesAsyncReadCompatExt, TokioAsyncReadCompatExt};
use tokio_util::sync::{CancellationToken, WaitForCancellationFutureOwned};

/// Bytes exchanged with a device, over all its links since we started.
#[derive(Default)]
pub(crate) struct Traffic {
    pub down: AtomicU64,
    pub up: AtomicU64,
}
pub(crate) struct Link {
    pub peer: DeviceId,
    pub dialed: bool,
    /// for big transfers only
    pub extra: AtomicBool,
    pub direct: bool,
    pub since: Instant,
    open: mpsc::Sender<oneshot::Sender<yamux::Stream>>,
    pub closed: CancellationToken,
    active: Arc<AtomicUsize>,
    pub last_used: Mutex<Instant>,
    /// when the last byte arrived, whatever it was
    heard: Arc<Mutex<Instant>>,
    pinging: AtomicBool,
    /// bytes in both directions, and how many there were after the last ping
    moved: Arc<AtomicU64>,
    moved_at_ping: AtomicU64,
    /// of the last ping, in milliseconds plus one; 0: none yet
    delay: AtomicU64,
}
impl Link {
    pub fn new(
        io: DuplexStream,
        peer: DeviceId,
        dialed: bool,
        extra: bool,
        direct: bool,
        traffic: Arc<Traffic>,
    ) -> (Arc<Self>, mpsc::Receiver<Stream>) {
        let mut cfg = yamux::Config::default();
        cfg.set_max_num_streams(256);
        let heard = Arc::new(Mutex::new(Instant::now()));
        let moved = Arc::new(AtomicU64::new(0));
        let io = Heard(io, heard.clone(), moved.clone(), traffic);
        let conn = yamux::Connection::new(
            io.compat(),
            cfg,
            if dialed {
                yamux::Mode::Client
            } else {
                yamux::Mode::Server
            },
        );
        let (open, open_rx) = mpsc::channel(16);
        let (in_tx, in_rx) = mpsc::channel(256);
        let link = Arc::new(Self {
            peer,
            dialed,
            extra: AtomicBool::new(extra),
            direct,
            since: Instant::now(),
            open,
            closed: CancellationToken::new(),
            active: Arc::default(),
            last_used: Mutex::new(Instant::now()),
            heard,
            pinging: AtomicBool::new(false),
            moved,
            moved_at_ping: AtomicU64::new(0),
            delay: AtomicU64::new(0),
        });
        tokio::spawn(drive(
            conn,
            open_rx,
            in_tx,
            link.closed.clone(),
            link.active.clone(),
        ));
        (link, in_rx)
    }
    pub async fn open(&self) -> Result<Stream> {
        let (tx, rx) = oneshot::channel();
        self.open.send(tx).await.map_err(|_| Error::Closed)?;
        let s = rx.await.map_err(|_| Error::Closed)?;
        Ok(Stream::new(s, &self.closed, &self.active))
    }
    pub fn is_open(&self) -> bool {
        !self.closed.is_cancelled()
    }
    /// Open streams included.
    pub fn close(&self) {
        self.closed.cancel();
    }
    pub fn note_delay(&self, d: Duration) {
        self.delay.store(d.as_millis() as u64 + 1, Relaxed);
    }
    pub fn delay(&self) -> Option<Duration> {
        let ms = self.delay.load(Relaxed).checked_sub(1)?;
        Some(Duration::from_millis(ms))
    }
    /// One ping at a time.
    pub fn start_ping(&self) -> bool {
        !self.pinging.swap(true, Relaxed)
    }
    pub fn end_ping(&self) {
        self.moved_at_ping.store(self.moved.load(Relaxed), Relaxed);
        self.pinging.store(false, Relaxed);
    }
    /// Waking a phone up for an idle link has a price.
    pub fn has_worked(&self) -> bool {
        self.moved.load(Relaxed) > self.moved_at_ping.load(Relaxed) + 400
    }
    pub fn silent_for(&self) -> Duration {
        self.heard
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .elapsed()
    }
    #[cfg(test)]
    pub fn carried(&self) -> u64 {
        self.moved.load(Relaxed)
    }
    pub fn is_extra(&self) -> bool {
        self.extra.load(Relaxed)
    }
    pub fn active(&self) -> usize {
        self.active.load(Relaxed)
    }
}

/// Tells a slow link from a dead one.
struct Heard(
    DuplexStream,
    Arc<Mutex<Instant>>,
    Arc<AtomicU64>,
    Arc<Traffic>,
);
impl AsyncRead for Heard {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let r = Pin::new(&mut self.0).poll_read(cx, buf);
        if r.is_ready() {
            let n = (buf.filled().len() - before) as u64;
            self.2.fetch_add(n, Relaxed);
            self.3.down.fetch_add(n, Relaxed);
            *self.1.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
        }
        r
    }
}
impl AsyncWrite for Heard {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let r = Pin::new(&mut self.0).poll_write(cx, buf);
        if let Poll::Ready(Ok(n)) = r {
            self.2.fetch_add(n as u64, Relaxed);
            self.3.up.fetch_add(n as u64, Relaxed);
        }
        r
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

async fn drive(
    mut conn: yamux::Connection<Compat<Heard>>,
    mut open: mpsc::Receiver<oneshot::Sender<yamux::Stream>>,
    inbound: mpsc::Sender<Stream>,
    closed: CancellationToken,
    active: Arc<AtomicUsize>,
) {
    let mut waiting = None;
    let work = std::future::poll_fn(|cx| {
        loop {
            if waiting.is_none() {
                match open.poll_recv(cx) {
                    Poll::Ready(Some(tx)) => waiting = Some(tx),
                    Poll::Ready(None) => return Poll::Ready(()),
                    Poll::Pending => {}
                }
            }
            if waiting.is_some() {
                match conn.poll_new_outbound(cx) {
                    Poll::Ready(Ok(s)) => {
                        let _ = waiting.take().expect("just checked").send(s);
                        continue;
                    }
                    Poll::Ready(Err(_)) => return Poll::Ready(()),
                    Poll::Pending => {}
                }
            }
            match conn.poll_next_inbound(cx) {
                // a full queue refuses the stream
                Poll::Ready(Some(Ok(s))) => {
                    drop(inbound.try_send(Stream::new(s, &closed, &active)))
                }
                Poll::Ready(_) => return Poll::Ready(()),
                Poll::Pending => return Poll::Pending,
            }
        }
    });
    tokio::select! { () = work => {}, () = closed.cancelled() => {} }
    closed.cancel();
}

/// Dies with the link.
pub(crate) struct Stream {
    io: Compat<yamux::Stream>,
    closed: Pin<Box<WaitForCancellationFutureOwned>>,
    is_closed: bool,
    active: Arc<AtomicUsize>,
}
impl Stream {
    fn new(s: yamux::Stream, closed: &CancellationToken, active: &Arc<AtomicUsize>) -> Self {
        active.fetch_add(1, Relaxed);
        Self {
            io: s.compat(),
            closed: Box::pin(closed.clone().cancelled_owned()),
            is_closed: false,
            active: active.clone(),
        }
    }
    fn check(&mut self, cx: &mut Context<'_>) -> io::Result<()> {
        if self.is_closed || self.closed.as_mut().poll(cx).is_ready() {
            self.is_closed = true;
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "connection closed",
            ));
        }
        Ok(())
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Relaxed);
    }
}
impl AsyncRead for Stream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.check(cx)?;
        Pin::new(&mut self.io).poll_read(cx, buf)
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
        self.check(cx)?;
        ready!(Pin::new(&mut self.io).poll_shutdown(cx))?;
        Poll::Ready(Ok(()))
    }
}
