//! Links between devices: calling, answering, keeping alive, letting go.
use super::*;

/// Any byte will do: the answer itself may be stuck in a queue.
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

impl Node {
    pub(super) fn live(&self, id: &DeviceId) -> Option<Arc<Link>> {
        let mut links = lock(&self.0.links);
        links.retain(|l| l.is_open());
        // direct ones first, then the latest
        let ours = links.iter().filter(|l| l.peer == *id && !l.is_extra());
        ours.max_by_key(|l| l.direct).cloned()
    }
    /// The link to a device: our call or theirs, whichever comes up first.
    pub(super) async fn link_to(&self, id: &DeviceId) -> Result<Arc<Link>> {
        if let Some(l) = self.live(id) {
            return Ok(l);
        }
        let mut news = self.0.arrived.subscribe();
        let theirs = async {
            loop {
                if let Some(l) = self.live(id) {
                    return l;
                }
                let _ = news.changed().await;
            }
        };
        let (me, to) = (self.clone(), *id);
        let mut ours = Box::pin(async move { me.dial(&to).await });
        tokio::select! {
            biased;
            l = theirs => {
                // if both called at once and both gave up, no link would be left: one goes on
                if self.0.me < *id {
                    self.spawn(async move { drop(ours.await) });
                }
                Ok(l)
            }
            r = &mut ours => r,
        }
    }
    async fn dial(&self, id: &DeviceId) -> Result<Arc<Link>> {
        let one = lock(&self.0.dialing).entry(*id).or_default().clone();
        let _one = one.lock().await; // one call at a time per device
        if let Some(l) = self.live(id) {
            return Ok(l);
        }
        let io = self.call_until_answered(id).await?;
        self.register(io, *id, true, Kind::Main)
    }
    /// Tries more paths while nobody answers. Keeps asking if the trouble is our own Tor; stops
    /// at once if it is the other device, which may be off.
    async fn call_until_answered(&self, id: &DeviceId) -> Result<tokio::io::DuplexStream> {
        use futures::stream::{FuturesUnordered, StreamExt};
        let call = |wait| async move {
            sleep(wait).await;
            self.call(id).await
        };
        let mut calls = FuturesUnordered::from_iter([call(Duration::ZERO)]);
        let mut made = 1;
        let race = async {
            let mut next = tokio::time::interval_at(Instant::now() + NEXT_CALL, NEXT_CALL);
            loop {
                tokio::select! {
                    Some(r) = calls.next() => {
                        match r {
                            Err(e) if !calls.is_empty() => {
                                tracing::debug!(?id, "one call failed, another is under way: {e}");
                            }
                            Err(Error::NoTor(e)) => {
                                tracing::debug!(?id, "no way into Tor, asking again: {e}");
                                calls.push(call(ASK_TOR_AGAIN));
                            }
                            r => return r,
                        }
                    }
                    _ = next.tick(), if made < MOST_CALLS => {
                        made += 1;
                        tracing::debug!(?id, "no answer yet, call number {made}");
                        calls.push(call(Duration::ZERO));
                    }
                }
            }
        };
        timeout(DIAL_TIME, race)
            .await
            .map_err(|_| Error::Timeout("device cannot be reached"))?
    }
    pub(super) async fn call(&self, id: &DeviceId) -> Result<tokio::io::DuplexStream> {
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
    pub(super) fn register(
        &self,
        io: tokio::io::DuplexStream,
        id: DeviceId,
        dialed: bool,
        kind: Kind,
    ) -> Result<Arc<Link>> {
        let (extra, direct) = (kind == Kind::Extra, kind == Kind::Direct);
        let traffic = lock(&self.0.traffic).entry(id).or_default().clone();
        let (link, inbound) = Link::new(io, id, dialed, extra, direct, traffic);
        {
            let mut links = lock(&self.0.links);
            links.retain(|l| l.is_open());
            let theirs = |l: &&Arc<Link>| l.peer == id && !l.dialed;
            if !dialed && links.iter().filter(theirs).count() >= MAX_LINKS {
                // the most silent is probably dead already
                let old = links.iter().filter(theirs).max_by_key(|l| l.silent_for());
                old.inspect(|l| l.close());
            }
            links.push(link.clone());
        }
        // the list may have changed meanwhile
        let allowed = self.roster().device(&id).is_some() && (!direct || self.may_go_direct(&id));
        if !allowed || self.0.stop.is_cancelled() {
            link.close();
            return Err(Error::Security("device not registered"));
        }
        if kind == Kind::Main {
            lock(&self.0.direct_tries).remove(&id);
            lock(&self.0.one_path).remove(&id);
        }
        self.spawn(self.clone().serve_link(link.clone(), inbound));
        self.0.arrived.send_replace(());
        Ok(link)
    }
    pub(super) async fn ask(&self, id: &DeviceId, q: &Request) -> Result<(Raw, Reply)> {
        let link = self.link_to(id).await?;
        self.ask_on(&link, q).await
    }
    pub(super) async fn ask_on(&self, link: &Link, q: &Request) -> Result<(Raw, Reply)> {
        *lock(&link.last_used) = Instant::now();
        let talk = async {
            let mut s = link.open().await?;
            channel::send(&mut s, q).await?;
            let reply = channel::receive(&mut s).await?;
            Ok((s, reply))
        };
        // the other side may be rechecking the list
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
    pub(super) async fn accept(self, mut incoming: mpsc::Receiver<BoxIo>) {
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
                match r.and_then(|(io, id)| me.register(io, id, false, Kind::Main)) {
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
    pub(super) async fn keep_links(self) {
        let mut pinged: HashMap<usize, Instant> = HashMap::new();
        let mut tor_seen = Instant::now();
        loop {
            sleep(LOOK_EVERY).await;
            if self.0.transport.status().0 {
                tor_seen = Instant::now();
            }
            let without_tor = tor_seen.elapsed() > DIRECT_WITHOUT_TOR;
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
                // silence after real traffic: a pause, or a dead path?
                let doubt = used && l.has_worked() && l.silent_for() > LOOK_EVERY;
                let idle = !used && lock(&l.last_used).elapsed() > IDLE;
                let due = pinged
                    .get(&key(&l))
                    .is_none_or(|t| t.elapsed() > PING_EVERY);
                let kept = !l.is_extra() && !l.direct && wanted.contains(&l.peer);
                if (l.dialed && idle && !kept)
                    || (l.direct && without_tor)
                    || (!l.dialed && l.silent_for() > ABANDONED)
                {
                    l.close();
                } else if (doubt || ((used || l.dialed || l.direct) && due)) && l.start_ping() {
                    pinged.insert(key(&l), Instant::now());
                    self.spawn(async move {
                        let start = Instant::now();
                        if still_alive(&l).await {
                            l.note_delay(start.elapsed());
                        } else {
                            tracing::debug!(peer = ?l.peer, "link dead");
                            l.close();
                        }
                        l.end_ping();
                    });
                }
            }
        }
    }
}
