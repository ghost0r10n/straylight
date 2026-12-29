//! The device list and the addresses: changing them, telling the others.
use super::*;

impl Node {
    /// The owner key, in memory only while needed.
    pub(super) async fn owner_key(&self, password: Option<&str>) -> Result<Seed> {
        match &self.0.keys.owner {
            Some(k) if self.roster().owner_device == self.0.me => {
                let k = k.clone();
                let p = password.map(|p| zeroize::Zeroizing::new(p.to_owned()));
                // slow on purpose: not on this thread
                tokio::task::spawn_blocking(move || k.open(p.as_ref().map(|p| p.as_str())))
                    .await
                    .map_err(|_| Error::Closed)?
            }
            _ => user("only the owner's device can do this"),
        }
    }
    pub(super) fn settings(&self, change: impl FnOnce(&mut Settings)) -> Result<()> {
        let _one = lock(&self.0.saving);
        let mut new = lock(&self.0.settings).clone();
        change(&mut new);
        self.0.store.save(SETTINGS, &new)?;
        *lock(&self.0.settings) = new;
        Ok(())
    }
    pub(super) async fn add(&self, d: Device, address: Signed, owner: &Seed) -> Result<()> {
        let turn = self.0.updating.clone().lock_owned().await;
        let r = self.roster();
        let mut all = r.devices.clone();
        let id = d.id;
        all.push(d);
        let _turn = self.install(r.next(all, owner)?, turn).await?;
        self.learn([(id, address)].into())
    }
    /// Addresses first, then the list: nobody must get new addresses with a list that still has
    /// the removed device.
    pub(super) fn news(&self) -> News {
        let addresses = lock(&self.0.book)
            .iter()
            .map(|(id, a)| (*id, a.signed.clone()))
            .collect();
        News {
            addresses,
            roster: self.roster().signed.clone(),
        }
    }
    /// Accepts news only if signed and more recent.
    pub(super) async fn offer(&self, from: &DeviceId, n: News) -> Result<()> {
        let mut _turn = self.0.updating.clone().lock_owned().await;
        let mine = self.roster();
        if n.roster != mine.signed {
            let r = n.roster.verify(Some(&mine.network))?;
            if r.stamp() > mine.stamp() {
                _turn = self.install(r, _turn).await?;
            }
        }
        let known = lock(&self.0.book).get(&self.0.me).cloned();
        if let Some(a) = known
            && n.addresses.get(&self.0.me) == Some(&a.signed)
        {
            lock(&self.0.knows_me).insert(*from, a.seq);
        }
        self.learn(n.addresses)?;
        self.tidy_addresses()
    }
    fn changed(&self) {
        let stamp = self.roster().stamp();
        self.0.news.send_modify(|n| *n = (n.0 + 1, stamp));
    }
    fn learn(&self, addresses: Signatures) -> Result<()> {
        let r = self.roster();
        let mut changed = false;
        for (id, s) in addresses {
            let Some(d) = r.device(&id) else { continue };
            let known = lock(&self.0.book).get(&id).cloned();
            if known.as_ref().is_some_and(|a| a.signed == s) {
                continue;
            }
            let Ok(a) = Address::check(s, &d.sign) else {
                tracing::warn!("invalid address for {}: ignored", d.name);
                continue;
            };
            // equal numbers: only the holder of the address decides
            if known
                .as_ref()
                .is_some_and(|k| k.seq > a.seq || (k.seq == a.seq && id != self.0.me))
            {
                continue;
            }
            changed = true;
            if id == self.0.me {
                // the others know a newer address of ours: an old backup was restored here
                let mine = lock(&self.0.mine).after(a.seq);
                self.set_mine(mine)?;
                continue;
            }
            lock(&self.0.book).insert(id, a);
            if let Some(k) = known {
                self.0.transport.forget(&k.onion);
            }
        }
        if changed {
            self.changed();
            self.save_book()?;
        }
        Ok(())
    }
    fn save_book(&self) -> Result<()> {
        self.0.store.save(BOOK, &self.news().addresses)
    }
    pub(super) fn set_mine(&self, m: Mine) -> Result<()> {
        let a = m.signed(&self.0.keys.sign)?;
        // on disk before telling anyone: after a restart we must still answer there
        self.0.store.save(MINE, &m)?;
        *lock(&self.0.mine) = m;
        lock(&self.0.book).insert(self.0.me, a);
        self.refresh_listeners()
    }
    /// After a removal we need an address the removed device does not know.
    pub(super) fn renew_if_cut(&self) -> Result<()> {
        let r = self.roster();
        let mine = lock(&self.0.mine).clone();
        if r.device(&self.0.me).is_some() && mine.is_older_than(r.cut) {
            self.set_mine(mine.renewed(r.stamp()))?;
            tracing::info!("address changed");
        }
        Ok(())
    }
    pub(super) fn tidy_addresses(&self) -> Result<()> {
        let mine = lock(&self.0.mine).clone();
        let everyone = {
            let (r, k) = (self.roster(), lock(&self.0.knows_me));
            r.devices
                .iter()
                .all(|d| d.id == self.0.me || k.get(&d.id) == Some(&mine.seq))
        };
        match mine.tidy(everyone) {
            Some(m) => self.set_mine(m),
            None => Ok(()),
        }
    }
    /// Puts a list into force. Removed devices lose their links at once.
    pub(super) async fn install(&self, r: Roster, turn: Turn) -> Result<Turn> {
        // links before disk: a full disk must not save the removed device
        let r = Arc::new(r);
        self.0.roster.send_replace(r.clone());
        self.cut_forbidden();
        lock(&self.0.book).retain(|id, _| r.device(id).is_some());
        // elsewhere: a slow disk on this thread would hold back the last link to close
        let me = self.clone();
        let saved = tokio::task::spawn_blocking(move || {
            let result = me.after_install(&r);
            me.changed();
            tracing::info!("list version {}: {} devices", r.version, r.devices.len());
            result.map(|()| turn)
        });
        saved.await.map_err(|_| Error::Closed)?
    }
    fn after_install(&self, r: &Roster) -> Result<()> {
        self.refresh_listeners()?;
        self.0.store.save(ROSTER, &r.signed)?;
        self.settings(|s| {
            s.forwards.retain(|f| {
                let keep = r.named(&f.device).is_ok();
                if !keep {
                    lock(&self.0.forwards).remove(&f.local);
                }
                keep
            });
            // open only to the removed device: it closes, it does not open to all
            s.exposed.retain_mut(|e| {
                e.only.as_mut().is_none_or(|o| {
                    o.retain(|id| r.device(id).is_some());
                    !o.is_empty()
                })
            });
        })?;
        self.renew_if_cut()?;
        self.save_book()
    }
    pub(super) fn refresh_listeners(&self) -> Result<()> {
        let r = self.roster();
        let allowed: Vec<_> = r
            .devices
            .iter()
            .filter(|d| d.id != self.0.me)
            .map(|d| d.discovery)
            .collect();
        let mine = lock(&self.0.mine).clone();
        let wanted: HashMap<String, &Seed> = if allowed.is_empty() || r.device(&self.0.me).is_none()
        {
            HashMap::new()
        } else {
            mine.listening().map(|s| (s.onion(), s)).collect()
        };
        let mut on = lock(&self.0.listeners);
        on.retain(|onion, _| wanted.contains_key(onion));
        for (onion, seed) in wanted {
            if let Some((tx, _)) = on.get(&onion) {
                tx.send_if_modified(|a| (*a != allowed).then(|| *a = allowed.clone()).is_some());
                continue;
            }
            // this name ends up in the logs: it must not reveal the address
            let hash = data_encoding::HEXLOWER.encode(&Sha256::digest(&onion)[..6]);
            let l =
                self.0
                    .transport
                    .listen(&format!("straylight-{hash}"), seed, allowed.clone())?;
            on.insert(onion, (l.allowed, l.stop));
            self.spawn(self.clone().accept(l.incoming));
        }
        Ok(())
    }
    /// Exchanges list and addresses with the others, retrying with whoever missed a change.
    pub(super) async fn keep_in_sync(self) {
        let mut plan: HashMap<DeviceId, (Instant, Duration)> = HashMap::new();
        let gate = Instant::now() + GATE_TIME;
        let mut first_round = true;
        let mut news = self.0.news.subscribe();
        let mut told = news.borrow().1;
        loop {
            // a new list goes at once, addresses can travel together
            if news.borrow().1 == told && news.borrow().0 > 1 {
                sleep(GATHER).await;
            }
            let (now_at, stamp) = *news.borrow_and_update();
            told = stamp;
            let r = self.roster();
            plan.retain(|id, _| r.device(id).is_some());
            let mut due = vec![];
            for d in r.devices.iter().filter(|d| d.id != self.0.me) {
                let p = plan.entry(d.id).or_insert((Instant::now(), RETRY_MIN));
                let known = lock(&self.0.acked).get(&d.id) == Some(&now_at);
                if !known && p.0 > Instant::now() + p.1 {
                    *p = (Instant::now(), RETRY_MIN); // news: tell them right away
                }
                if p.0 <= Instant::now() {
                    due.push(d.id);
                }
            }
            let slots = Arc::new(Semaphore::new(4));
            let round = futures::future::join_all(due.iter().map(|id| {
                let (me, slots) = (self.clone(), slots.clone());
                async move {
                    let _slot = slots.acquire().await;
                    let ok = me.sync_with(id).await;
                    if ok.is_ok() {
                        me.0.fresh.send_replace(true);
                    }
                    (*id, ok)
                }
            }));
            // a change must not wait for devices that are off
            let round = tokio::select! {
                x = round => x,
                _ = news.wait_for(|n| n.1 != stamp) => { continue }
                () = tokio::time::sleep_until(gate), if first_round => { first_round = false; self.0.fresh.send_replace(true); continue }
            };
            first_round = false;
            self.0.fresh.send_replace(true);
            for (id, ok) in round {
                let p = plan.entry(id).or_insert((Instant::now(), RETRY_MIN));
                *p = match ok {
                    Ok(()) => (Instant::now() + SYNC_EVERY, RETRY_MIN),
                    Err(e) => {
                        tracing::debug!(?id, "list not exchanged: {e}");
                        (Instant::now() + p.1, (p.1 * 2).min(RETRY_MAX))
                    }
                };
            }
            if news.borrow().0 != now_at {
                continue; // news arrived during the round
            }
            let next = plan
                .values()
                .map(|p| p.0)
                .min()
                .unwrap_or_else(|| Instant::now() + SYNC_EVERY);
            tokio::select! { () = tokio::time::sleep_until(next) => {}, _ = news.changed() => {} }
        }
    }
    async fn sync_with(&self, id: &DeviceId) -> Result<()> {
        let (_, reply) = self.ask(id, &Request::Sync(Box::new(self.news()))).await?;
        let Reply::News(theirs) = reply else {
            return Err(Error::Security("unexpected answer"));
        };
        self.offer(id, (*theirs).clone()).await?;
        if *id == self.roster().owner_device {
            self.settings(|s| s.confirmed = now())?;
        }
        let at = self.0.news.borrow().0;
        if *theirs != self.news() {
            return Err(Error::Timeout("news still differ"));
        }
        lock(&self.0.acked).insert(*id, at);
        Ok(())
    }
    pub(super) async fn wait_fresh(&self) {
        let _ = self.0.fresh.subscribe().wait_for(|f| *f).await;
    }
}
