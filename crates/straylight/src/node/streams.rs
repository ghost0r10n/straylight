//! Streams towards services: opening, resuming, spreading over more paths, serving.
use super::*;

/// Part of the protocol: whoever hears it stops asking.
const ONE_PATH: &str = "one path only";
impl Node {
    /// Opens a stream to a service, without local ports.
    pub async fn open(&self, device: &str, port: u16) -> Result<Stream> {
        self.wait_fresh().await;
        let id = self.roster().named(device)?.id;
        let name = *crate::keys::random::<16>();
        let started_on = self.direct(&id);
        let mut left = 3;
        let (link, theirs) = loop {
            left -= 1;
            match self.ask_stream(&id, port, name, None).await {
                // the link was dead, or both called at once and each gave up its own call
                Err(Error::Closed | Error::Io(_)) if left > 0 => {}
                // this one is slow: only once more
                Err(Error::Timeout(_)) if left > 1 => left = 1,
                r => break r,
            }
        }
        .map_err(|e| match e {
            Error::User(why) => Error::User(format!("{device}: {why}")),
            e => e,
        })?;
        let (stream, handle, work) = resume::stream();
        handle.attach(link, theirs).await?;
        self.keep_stream(id, name, None, handle.clone(), work);
        let me = self.clone();
        let over = handle.cut.clone();
        self.spawn(async move {
            let both = async {
                tokio::join!(
                    me.widen(id, port, name, handle.clone()),
                    me.reattach(id, port, name, handle.clone()),
                    me.go_direct(id, port, name, handle.clone(), started_on)
                )
            };
            let _ = over.run_until_cancelled(both).await;
        });
        Ok(stream)
    }
    /// Asks for a stream; `got` is set when carrying on with an old one.
    pub(super) async fn ask_stream(
        &self,
        id: &DeviceId,
        port: u16,
        name: StreamId,
        got: Option<u64>,
    ) -> Result<(Raw, u64)> {
        let q = Request::Open {
            port,
            id: name,
            got: got.unwrap_or(0),
            again: got.is_some(),
        };
        match self.ask(id, &q).await? {
            (s, Reply::Open(theirs)) => Ok((s, theirs)),
            (_, Reply::Denied(why)) => user(why.escape_debug().to_string()),
            _ => Err(Error::Security("unexpected answer")),
        }
    }
    /// Whatever happens, `cut` is set at the end.
    fn keep_stream(
        &self,
        peer: DeviceId,
        name: StreamId,
        serves: Option<u16>,
        handle: resume::Handle,
        work: impl Future<Output = ()> + Send + 'static,
    ) {
        let cut = handle.cut.clone();
        lock(&self.0.sessions).insert((peer, name), Session { handle, serves });
        // the permission may have been withdrawn just before we got on the list
        self.cut_forbidden();
        let me = self.clone();
        self.spawn(async move {
            work.await;
            cut.cancel();
            lock(&me.0.sessions).remove(&(peer, name));
        });
    }
    async fn reattach(&self, id: DeviceId, port: u16, name: StreamId, h: resume::Handle) {
        loop {
            h.lost.notified().await;
            let t = Instant::now();
            loop {
                match self.ask_stream(&id, port, name, Some(h.got())).await {
                    Ok((link, theirs)) => {
                        tracing::debug!("stream resumed after {:.1?}", t.elapsed());
                        if h.attach(link, theirs).await.is_err() {
                            return;
                        }
                        break;
                    }
                    Err(e @ (Error::User(_) | Error::Security(_))) => {
                        tracing::debug!("stream not resumed: {e}");
                        return h.cut.cancel();
                    }
                    Err(e) => tracing::debug!("stream not resumed yet: {e}"),
                }
                if t.elapsed() > RESUME_FOR {
                    return h.cut.cancel();
                }
                sleep(RETRY_MIN / 5).await;
            }
        }
    }

    async fn widen(&self, id: DeviceId, port: u16, name: StreamId, h: resume::Handle) {
        let mut lanes: Vec<(Arc<Link>, CancellationToken)> = vec![];
        let (mut start, mut since) = (h.moved(), Instant::now());
        loop {
            sleep(LOOK_AT_TRANSFER).await;
            let (moved, t) = (h.moved() - start, since.elapsed());
            if moved == 0 || t > COUNT_FOR {
                (start, since) = (start + moved, Instant::now());
            }
            let big = moved >= BIG || (moved >= BIG / 4 && t > SLOW);
            let want = self.0.paths.load(Relaxed) - 1;
            lanes.retain(|(_, over)| !over.is_cancelled());
            let other_ways = !lock(&self.0.narrow).contains(&id)
                && !lock(&self.0.one_path).contains(&id)
                && self.direct(&id).is_none();
            if !big || lanes.len() >= want || !other_ways {
                continue;
            }
            self.open_extra(&id, want);
            for link in self.extra(&id) {
                if lanes.len() >= want || lanes.iter().any(|(l, _)| Arc::ptr_eq(l, &link)) {
                    continue;
                }
                // lanes may answer before we hear that they agree
                h.accept_wide();
                let q = Request::Lane {
                    port,
                    id: name,
                    got: h.got(),
                };
                match self.ask_on(&link, &q).await {
                    Ok((s, Reply::Open(theirs))) => {
                        h.go_wide();
                        match h.attach_extra(s, theirs, true).await {
                            Ok(over) => lanes.push((link, over)),
                            Err(_) => return,
                        }
                    }
                    Ok((_, Reply::Denied(why))) if why == ONE_PATH => {
                        lock(&self.0.one_path).insert(id);
                        self.extra(&id).iter().for_each(|l| l.close());
                        return;
                    }
                    Ok(_) => return, // they would rather not
                    Err(e) => {
                        tracing::debug!("no extra lane: {e}");
                        if link.is_open() {
                            lock(&self.0.narrow).insert(id);
                            link.close();
                        }
                    }
                }
            }
        }
    }
    pub(super) fn extra(&self, id: &DeviceId) -> Vec<Arc<Link>> {
        let mut links = lock(&self.0.links);
        links.retain(|l| l.is_open());
        let ours = |l: &&Arc<Link>| l.peer == *id && l.dialed && l.is_extra();
        links.iter().filter(ours).cloned().collect()
    }
    /// Opens the missing extra paths in the background, within the hourly limit.
    pub(super) fn open_extra(&self, id: &DeviceId, want: usize) {
        let line = {
            let mut d = lock(&self.0.dialing_extra);
            d.entry(*id).or_default().clone()
        };
        let Ok(busy) = line.try_lock_owned() else {
            return; // already at it
        };
        let missing = {
            let mut opened = lock(&self.0.opened);
            let o = opened.entry(*id).or_default();
            o.retain(|t| t.elapsed() < Duration::from_secs(3600));
            let n = want
                .saturating_sub(self.extra(id).len())
                .min(EXTRA_PER_HOUR.saturating_sub(o.len()));
            o.extend(std::iter::repeat_n(Instant::now(), n));
            n
        };
        if missing == 0 {
            return;
        }
        let (me, id) = (self.clone(), *id);
        self.spawn(async move {
            let _busy = busy;
            let calls = (0..missing).map(|_| async {
                let t = Instant::now();
                let io = me.call(&id).await?;
                tracing::debug!("extra path ready in {:.1?}", t.elapsed());
                me.register(io, id, true, Kind::Extra)
            });
            let mut failed = 0;
            for r in futures::future::join_all(calls).await {
                if let Err(e) = r {
                    tracing::debug!("extra path: {e}");
                    failed += 1;
                }
            }
            let wait = {
                let mut all = lock(&me.0.extra_failures);
                if failed < missing {
                    all.remove(&id);
                    return;
                }
                let n = all.entry(id).or_insert(0u32);
                *n = (*n + 1).min(6);
                EXTRA_RETRY * 2u32.pow(*n - 1)
            };
            sleep(wait).await;
        });
    }

    pub(super) async fn serve_stream(&self, link: &Link, mut s: Raw) -> Result<()> {
        let q = timeout(REPLY_TIME, channel::receive(&mut s))
            .await
            .map_err(|_| Error::Timeout("request"))??;
        match q {
            Request::Ping => channel::send(&mut s, &Reply::Ok).await,
            Request::Direct => self.meet(link, s).await,
            Request::Sync(n) => {
                self.offer(&link.peer, *n).await?;
                channel::send(&mut s, &Reply::News(Box::new(self.news()))).await
            }
            Request::Open {
                port,
                id,
                got,
                again,
            } => {
                *lock(&link.last_used) = Instant::now();
                self.wait_fresh().await;
                let peer = link.peer;
                if self.roster().device(&peer).is_none() {
                    return Err(Error::Security("device not registered"));
                }
                // checked at every new link
                if !self.allowed(port, &peer) {
                    let why = format!("port {port} is not open to this device");
                    return channel::send(&mut s, &Reply::Denied(why)).await;
                }
                let known = {
                    let all = lock(&self.0.sessions);
                    all.get(&(peer, id))
                        .filter(|x| x.serves == Some(port))
                        .map(|x| x.handle.clone())
                };
                if let Some(h) = known {
                    channel::send(&mut s, &Reply::Open(h.got())).await?;
                    return h.attach(s, got).await;
                }
                let open = |n: &Self| {
                    let all = lock(&n.0.sessions);
                    all.keys().filter(|(p, _)| *p == peer).count()
                };
                if open(self) >= MAX_STREAMS {
                    return Err(Error::Security("too many streams"));
                }
                if again {
                    let why = "the connection was lost".to_owned();
                    return channel::send(&mut s, &Reply::Denied(why)).await;
                }
                let Ok(mut tcp) = local::connect(port).await else {
                    let why = format!("the service on port {port} is off");
                    return channel::send(&mut s, &Reply::Denied(why)).await;
                };
                // many may have been waiting for the service together
                if open(self) >= MAX_STREAMS {
                    return Err(Error::Security("too many streams"));
                }
                let (mut stream, handle, work) = resume::stream();
                self.keep_stream(peer, id, Some(port), handle.clone(), work);
                channel::send(&mut s, &Reply::Open(0)).await?;
                handle.attach(s, got).await?;
                copy_bidirectional(&mut stream, &mut tcp).await?;
                Ok(())
            }
            Request::Lane { port, id, got } => {
                *lock(&link.last_used) = Instant::now();
                let peer = link.peer;
                let h = {
                    let all = lock(&self.0.sessions);
                    let wide = |k: &(DeviceId, StreamId), s: &Session| {
                        k.0 == peer && k.1 != id && s.handle.is_wide()
                    };
                    let many = all.iter().filter(|(k, s)| wide(k, s)).count() >= MAX_WIDE;
                    all.get(&(peer, id))
                        .filter(|x| x.serves == Some(port) && !many)
                        .map(|x| x.handle.clone())
                };
                if self.0.paths.load(Relaxed) == 1 {
                    return channel::send(&mut s, &Reply::Denied(ONE_PATH.into())).await;
                }
                let h = h.filter(|_| self.allowed(port, &peer));
                let Some(h) = h else {
                    let why = "no more lanes for this stream".to_owned();
                    return channel::send(&mut s, &Reply::Denied(why)).await;
                };
                if link.direct {
                    return Err(Error::Security("a direct link has one lane"));
                }
                link.extra.store(true, Relaxed);
                h.go_wide();
                channel::send(&mut s, &Reply::Open(h.got())).await?;
                h.attach_extra(s, got, false).await.map(drop)
            }
        }
    }

    pub(super) async fn start_forward(&self, f: &Forward) -> Result<u16> {
        let listener = local::listen(f.local).await?;
        let port = listener.local_addr()?.port();
        let stop = self.0.stop.child_token();
        lock(&self.0.forwards).insert(port, stop.clone().drop_guard());
        let (me, f, inner) = (self.clone(), f.clone(), stop.clone());
        tokio::spawn(stop.run_until_cancelled_owned(async move {
            me.spawn_warm(&f, &inner);
            loop {
                let mut tcp = local::visitor(&listener).await;
                let (me, f) = (me.clone(), f.clone());
                tokio::spawn(inner.clone().run_until_cancelled_owned(async move {
                    match me.open(&f.device, f.port).await {
                        Ok(mut s) => drop(copy_bidirectional(&mut tcp, &mut s).await),
                        Err(e) => tracing::warn!("{}:{}: {e}", f.device, f.port),
                    }
                }));
            }
        }));
        Ok(port)
    }
    /// Keeps a link ready before it is needed.
    fn spawn_warm(&self, f: &Forward, stop: &CancellationToken) {
        let (me, name) = (self.clone(), f.device.clone());
        tokio::spawn(stop.clone().run_until_cancelled_owned(async move {
            let mut wait = RETRY_MIN;
            loop {
                let Ok(id) = me.roster().named(&name).map(|d| d.id) else {
                    return;
                };
                match me.link_to(&id).await {
                    Ok(l) => {
                        wait = RETRY_MIN;
                        l.closed.cancelled().await;
                        sleep(Duration::from_secs(1)).await;
                    }
                    Err(_) => {
                        sleep(wait).await;
                        wait = (wait * 2).min(Duration::from_secs(300));
                    }
                }
            }
        }));
    }
}
