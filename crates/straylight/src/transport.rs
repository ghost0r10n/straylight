//! The path between two devices. Only Tor today; in tests, a fake in-memory network.
use crate::channel::BoxIo;
use crate::error::Result;
use crate::keys::{Key, Seed};
use std::pin::Pin;
use tokio::sync::{mpsc, watch};
use tokio_util::sync::DropGuard;

pub(crate) type Fut<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

/// A listening address. It goes down when `stop` is dropped.
pub(crate) struct Listener {
    pub incoming: mpsc::Receiver<BoxIo>,
    /// who can discover this address; can be updated while it is up
    pub allowed: watch::Sender<Vec<Key>>,
    pub stop: DropGuard,
}
pub(crate) trait Transport: Send + Sync {
    fn connect<'a>(&'a self, onion: &'a str, discovery: &'a Seed) -> Fut<'a, BoxIo>;
    fn listen(&self, label: &str, onion: &Seed, allowed: Vec<Key>) -> Result<Listener>;
    /// Forgets the key used for a temporary address.
    fn forget(&self, _onion: &str) {}
    /// (ready, description for people)
    fn status(&self) -> (bool, String);
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use crate::error::Error;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
    use tokio_util::sync::CancellationToken;

    type Entry = (
        mpsc::Sender<BoxIo>,
        watch::Receiver<Vec<Key>>,
        CancellationToken,
    );
    /// A fake Internet shared by the devices of a test.
    #[derive(Clone, Default)]
    pub struct Hub(Arc<Mutex<HashMap<String, Entry>>>);
    /// A device on the fake network; `online` simulates its connection.
    pub struct FakeNet {
        pub hub: Hub,
        pub online: watch::Sender<bool>,
        /// each change makes the calls already made go silent, without closing them
        pub hole: watch::Sender<()>,
        /// bytes per hundredth of a second on each new call; 0: no limit
        pub pace: AtomicUsize,
    }
    impl FakeNet {
        pub fn new(hub: &Hub) -> Arc<Self> {
            Arc::new(Self {
                hub: hub.clone(),
                online: watch::Sender::new(true),
                hole: watch::Sender::new(()),
                pace: AtomicUsize::new(0),
            })
        }
    }
    async fn copy(mut r: impl AsyncRead + Unpin, mut w: impl AsyncWrite + Unpin, pace: usize) {
        let mut b = vec![0; if pace == 0 { 1 << 16 } else { pace }];
        while let Ok(n @ 1..) = r.read(&mut b).await {
            if w.write_all(&b[..n]).await.is_err() {
                break;
            }
            if pace > 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        let _ = w.shutdown().await;
    }
    impl Transport for FakeNet {
        fn connect<'a>(&'a self, onion: &'a str, discovery: &'a Seed) -> Fut<'a, BoxIo> {
            Box::pin(async move {
                let off = || Error::Tor("unreachable".into());
                if !*self.online.borrow() {
                    return Err(off());
                }
                let (tx, allowed, stop) = self
                    .hub
                    .0
                    .lock()
                    .unwrap()
                    .get(onion)
                    .cloned()
                    .ok_or_else(off)?;
                if stop.is_cancelled() || !allowed.borrow().contains(&discovery.x25519_public()) {
                    return Err(off());
                }
                let (a, near) = tokio::io::duplex(1 << 16);
                let (far, b) = tokio::io::duplex(1 << 16);
                let mut hole = self.hole.subscribe();
                let pace = self.pace.load(Relaxed);
                tokio::spawn(async move {
                    let (nr, nw) = tokio::io::split(near);
                    let (fr, fw) = tokio::io::split(far);
                    // like a Tor path: when one direction ends, so does the other
                    let both = async {
                        tokio::select! { () = copy(nr, fw, pace) => {}, () = copy(fr, nw, pace) => {} }
                    };
                    tokio::select! {
                        () = both => {}
                        Ok(()) = hole.changed() => std::future::pending().await,
                    }
                });
                tx.send(Box::new(b)).await.map_err(|_| off())?;
                Ok(Box::new(a) as BoxIo)
            })
        }
        fn listen(&self, _: &str, onion: &Seed, allowed: Vec<Key>) -> Result<Listener> {
            let ((tx, incoming), stop) = (mpsc::channel(8), CancellationToken::new());
            let (allowed, rx) = watch::channel(allowed);
            self.hub
                .0
                .lock()
                .unwrap()
                .insert(onion.onion(), (tx, rx, stop.clone()));
            Ok(Listener {
                incoming,
                allowed,
                stop: stop.drop_guard(),
            })
        }
        fn status(&self) -> (bool, String) {
            (*self.online.borrow(), "fake".into())
        }
    }
}
