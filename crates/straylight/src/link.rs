//! Un solo collegamento tra due dispositivi, con molti canali (`yamux`).
use crate::error::{Error, Result};
use crate::keys::DeviceId;
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, ready};
use tokio::io::{AsyncRead, AsyncWrite, DuplexStream, ReadBuf};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;
use tokio_util::compat::{Compat, FuturesAsyncReadCompatExt, TokioAsyncReadCompatExt};
use tokio_util::sync::{CancellationToken, WaitForCancellationFutureOwned};

pub(crate) struct Link {
    pub peer: DeviceId,
    pub dialed: bool,
    open: mpsc::Sender<oneshot::Sender<yamux::Stream>>,
    pub closed: CancellationToken,
    active: Arc<AtomicUsize>,
    pub last_used: Mutex<Instant>,
}
impl Link {
    pub fn new(
        io: DuplexStream,
        peer: DeviceId,
        dialed: bool,
    ) -> (Arc<Self>, mpsc::Receiver<Stream>) {
        let mut cfg = yamux::Config::default();
        cfg.set_max_num_streams(256);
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
            open,
            closed: CancellationToken::new(),
            active: Arc::default(),
            last_used: Mutex::new(Instant::now()),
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
    /// Chiude subito tutto, compresi i canali aperti.
    pub fn close(&self) {
        self.closed.cancel();
    }
    pub fn active(&self) -> usize {
        self.active.load(Relaxed)
    }
}

async fn drive(
    mut conn: yamux::Connection<Compat<DuplexStream>>,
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
                        let _ = waiting.take().expect("appena controllato").send(s);
                        continue;
                    }
                    Poll::Ready(Err(_)) => return Poll::Ready(()),
                    Poll::Pending => {}
                }
            }
            match conn.poll_next_inbound(cx) {
                // se la coda e' piena il canale viene lasciato, cioe' rifiutato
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

/// Un canale aperto verso un servizio di un altro dispositivo.
/// Se il dispositivo viene tolto, letture e scritture falliscono subito.
pub struct Stream {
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
                "collegamento chiuso",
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
