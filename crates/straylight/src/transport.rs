//! La strada tra due dispositivi. Oggi solo Tor; nei test, una rete finta in memoria.
use crate::channel::BoxIo;
use crate::error::Result;
use crate::keys::{Key, Seed};
use std::pin::Pin;
use tokio::sync::{mpsc, watch};
use tokio_util::sync::DropGuard;

pub(crate) type Fut<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

/// Un indirizzo in ascolto. Si spegne quando `stop` viene lasciato.
pub(crate) struct Listener {
    pub incoming: mpsc::Receiver<BoxIo>,
    /// chi puo' scoprire questo indirizzo; si aggiorna mentre e' acceso
    pub allowed: watch::Sender<Vec<Key>>,
    pub stop: DropGuard,
}
pub(crate) trait Transport: Send + Sync {
    fn connect<'a>(&'a self, onion: &'a str, discovery: &'a Seed) -> Fut<'a, BoxIo>;
    fn listen(&self, label: &str, onion: &Seed, allowed: Vec<Key>) -> Result<Listener>;
    /// Dimentica la chiave usata per un indirizzo temporaneo.
    fn forget(&self, _onion: &str) {}
    /// (pronto, descrizione per le persone)
    fn status(&self) -> (bool, String);
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use crate::error::Error;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use tokio_util::sync::CancellationToken;

    type Entry = (
        mpsc::Sender<BoxIo>,
        watch::Receiver<Vec<Key>>,
        CancellationToken,
    );
    /// Internet finta condivisa dai dispositivi di un test.
    #[derive(Clone, Default)]
    pub struct Hub(Arc<Mutex<HashMap<String, Entry>>>);
    /// Un dispositivo sulla rete finta; `online` simula la connessione.
    pub struct FakeNet {
        pub hub: Hub,
        pub online: watch::Sender<bool>,
    }
    impl FakeNet {
        pub fn new(hub: &Hub) -> Arc<Self> {
            Arc::new(Self {
                hub: hub.clone(),
                online: watch::Sender::new(true),
            })
        }
    }
    impl Transport for FakeNet {
        fn connect<'a>(&'a self, onion: &'a str, discovery: &'a Seed) -> Fut<'a, BoxIo> {
            Box::pin(async move {
                let off = || Error::Tor("irraggiungibile".into());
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
                let (a, b) = tokio::io::duplex(1 << 16);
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
            (*self.online.borrow(), "finta".into())
        }
    }
}
