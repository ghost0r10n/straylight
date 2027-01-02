//! Meeting without Tor, only if both sides want it. The connection itself is in `direct.rs`.
use super::*;
use crate::direct::{Card, Door};

/// Wait after a failed direct connection. Doubles each time.
const DIRECT_RETRY: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 60_000 });
const DIRECT_RETRY_MAX: Duration = Duration::from_secs(10 * 60);
/// After lasting this long, the next attempt need not wait.
const DIRECT_GOOD: Duration = Duration::from_secs(120);
/// Part of the protocol: it allows it, but cannot answer now.
const BUSY: &str = "not now";

impl Node {
    /// Allows a direct connection, without Tor, with these devices only. It opens if they allow
    /// it too, and each learns the other's IP address. Not remembered after a restart.
    /// Tries at once, even if it was waiting after a failure.
    pub fn allow_direct(&self, devices: &[String]) -> Result<()> {
        let r = self.roster();
        let mut ids = HashSet::new();
        for name in devices {
            let id = r.named(name)?.id;
            if id == self.0.me {
                return user("this is the device you are already on");
            }
            ids.insert(id);
        }
        lock(&self.0.direct_tries).clear();
        lock(&self.0.direct_states).retain(|_, s| *s == DirectState::Trying);
        *lock(&self.0.direct) = ids;
        for l in lock(&self.0.links).iter() {
            if l.direct && !self.may_go_direct(&l.peer) {
                l.close();
            }
        }
        self.0.allowed.notify_one();
        Ok(())
    }
    pub(super) async fn try_when_allowed(self) {
        loop {
            self.0.allowed.notified().await;
            while !self.0.transport.status().0 {
                sleep(Duration::from_secs(1)).await;
            }
            let ids = lock(&self.0.direct).clone();
            for id in ids.into_iter().filter(|id| self.may_go_direct(id)) {
                if self.direct(&id).is_none() {
                    self.try_direct(id);
                }
            }
        }
    }
    pub(super) fn direct_state(&self, id: &DeviceId) -> DirectState {
        if self.direct(id).is_some() {
            DirectState::Open
        } else if !self.may_go_direct(id) {
            DirectState::Off
        } else {
            let all = lock(&self.0.direct_states);
            all.get(id).copied().unwrap_or(DirectState::Ready)
        }
    }
    fn note(&self, id: DeviceId, s: DirectState) {
        lock(&self.0.direct_states).insert(id, s);
    }

    pub(super) fn may_go_direct(&self, id: &DeviceId) -> bool {
        lock(&self.0.direct).contains(id) && self.roster().device(id).is_some()
    }
    pub(super) fn direct(&self, id: &DeviceId) -> Option<Arc<Link>> {
        self.live(id).filter(|l| l.direct)
    }
    /// Moves a stream to a direct link when there is one. Meanwhile it goes on over Tor.
    pub(super) async fn go_direct(
        &self,
        id: DeviceId,
        port: u16,
        name: StreamId,
        h: resume::Handle,
        mut on: Option<Arc<Link>>,
    ) {
        let mut news = self.0.arrived.subscribe();
        loop {
            if !self.may_go_direct(&id) {
                // allowed halfway through a file, it moves too
                let _ = news.changed().await;
                continue;
            }
            let Some(link) = self.direct(&id) else {
                self.try_direct(id);
                let _ = timeout(DIRECT_RETRY / 10, news.changed()).await;
                continue;
            };
            if on.as_ref().is_none_or(|l| !Arc::ptr_eq(l, &link)) {
                let q = Request::Open {
                    port,
                    id: name,
                    got: h.got(),
                    again: true,
                };
                if let Ok((s, Reply::Open(theirs))) = self.ask_on(&link, &q).await {
                    if h.attach(s, theirs).await.is_err() {
                        return;
                    }
                    // pieces on slow paths would hold up the others
                    for l in self.extra(&id) {
                        l.close();
                    }
                }
                on = Some(link.clone());
            }
            link.closed.cancelled().await;
        }
    }
    /// Asks over Tor for a direct connection, unless it is too soon.
    fn try_direct(&self, id: DeviceId) {
        let line = lock(&self.0.asking).entry(id).or_default().clone();
        let Ok(busy) = line.try_lock_owned() else {
            return; // already at it
        };
        {
            let mut all = lock(&self.0.direct_tries);
            let (next, failures) = all.entry(id).or_insert((Instant::now(), 0));
            if *next > Instant::now() {
                return;
            }
            let wait = DIRECT_RETRY * 2u32.pow((*failures).min(10));
            *next = Instant::now() + wait.min(DIRECT_RETRY_MAX);
            *failures += 1;
        }
        self.note(id, DirectState::Trying);
        let me = self.clone();
        self.spawn(async move {
            let mut state = DirectState::Ready;
            let r = me.ask_direct(&id, &mut state).await;
            drop(busy);
            match r {
                Ok(l) => me.watch_direct(l).await,
                Err(e) => {
                    me.note(id, state);
                    if state != DirectState::Blocked
                        && let Some(t) = lock(&me.0.direct_tries).get_mut(&id)
                    {
                        // asking again costs little
                        *t = (Instant::now() + DIRECT_RETRY, 0);
                    }
                    tracing::debug!("no direct connection: {e}");
                }
            }
        });
    }
    /// `state`: what an error means.
    async fn ask_direct(&self, id: &DeviceId, state: &mut DirectState) -> Result<Arc<Link>> {
        let link = self.link_to(id).await?;
        if link.direct {
            return Ok(link);
        }
        let (mut s, theirs) = match self.ask_on(&link, &Request::Direct).await? {
            (s, Reply::Direct(theirs)) => (s, theirs),
            (_, Reply::Denied(why)) if why == BUSY => {
                return Err(Error::Timeout("the other device is busy"));
            }
            _ => {
                *state = DirectState::Refused;
                return Err(Error::Timeout("the other device does not allow it"));
            }
        };
        *state = DirectState::Blocked;
        // they agreed: only now do they get our address
        let door = self.door().await?;
        channel::send(&mut s, &door.card()).await?;
        let io = door.call(theirs).await?;
        let r = self.roster();
        let io = channel::dial(io, &r.network, &self.0.keys.device, id).await?;
        self.register(io, *id, true, Kind::Direct)
    }
    async fn door(&self) -> Result<Door> {
        Door::open(self.0.transport.outside().await.ok())
    }
    pub(super) async fn meet(&self, link: &Link, mut s: Raw) -> Result<()> {
        let id = link.peer;
        // both asked at once: one request is enough
        let line = lock(&self.0.asking).entry(id).or_default().clone();
        let ours_goes_first = self.0.me < id && line.try_lock().is_err();
        let one = lock(&self.0.meeting).entry(id).or_default().clone();
        let one = one.try_lock_owned();
        if link.direct
            || !self.may_go_direct(&id)
            || self.direct(&id).is_some()
            || ours_goes_first
            || one.is_err()
            || !self.0.transport.status().0
        {
            let why = if self.may_go_direct(&id) {
                BUSY
            } else {
                "no direct connection with this device"
            };
            return channel::send(&mut s, &Reply::Denied(why.into())).await;
        }
        self.note(id, DirectState::Trying);
        match self.receive_direct(id, &mut s).await {
            Ok(l) => {
                drop((one, s)); // the link over Tor is free to rest
                self.watch_direct(l).await;
                Ok(())
            }
            Err(e) => {
                self.note(id, DirectState::Blocked);
                Err(e)
            }
        }
    }
    async fn receive_direct(&self, id: DeviceId, s: &mut Raw) -> Result<Arc<Link>> {
        let door = self.door().await?;
        channel::send(s, &Reply::Direct(door.card())).await?;
        let theirs: Card = timeout(REPLY_TIME, channel::receive(s))
            .await
            .map_err(|_| Error::Timeout("request"))??;
        let io = door.wait(theirs).await?;
        let network = self.roster().network.clone();
        let (io, _) = channel::answer(io, &network, &self.0.keys.device, |x| {
            *x == id && self.may_go_direct(x)
        })
        .await?;
        self.register(io, id, false, Kind::Direct)
    }
    async fn watch_direct(&self, l: Arc<Link>) {
        tracing::info!("direct connection open");
        l.closed.cancelled().await;
        tracing::info!("direct connection closed, back to Tor");
        self.note(l.peer, DirectState::Ready);
        if l.since.elapsed() > DIRECT_GOOD {
            lock(&self.0.direct_tries).remove(&l.peer);
        }
    }
}
