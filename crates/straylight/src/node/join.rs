//! Letting a new device in, on both sides. The secret and the check number are in `invite.rs`.
use super::*;
use crate::channel::InviteChannel;
use crate::invite::{self, Hello, Joined, Secret, Verdict};
use crate::transport::Fut;
use tokio::sync::oneshot;

/// Some relays take minutes to answer: a new call soon is likely to ask a different one.
const INVITE_DIAL_TIME: Duration = Duration::from_secs(45);
const NEXT_INVITE_CALL: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 8000 });
const INVITE_PAUSE: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 3000 });

impl Node {
    /// Joins a network with an invite and returns its name. `show` gets the progress. Calls again
    /// by itself if the line drops.
    ///
    /// `same` gets the check number and must ask the person whether the other screen shows it too:
    /// it is the only defence from a thief of the code who answers first. Nothing is saved before
    /// a `true`. If the number changes, the question is dropped and asked again.
    pub async fn join<F: Future<Output = bool> + Send>(
        dir: &Path,
        code: &str,
        device: &str,
        show: impl FnMut(Joining) + Send,
        same: impl FnMut(String) -> F + Send,
    ) -> Result<String> {
        let secret = Secret::parse(code)?;
        check_name(device)?;
        let store = Store::open(dir)?;
        must_be_empty(&store)?;
        let tor = Tor::start(store.dir())?;
        Self::join_with(&store, tor, &secret, device, show, same).await
    }
    pub(crate) async fn join_with<F: Future<Output = bool> + Send>(
        store: &Store,
        net: Arc<dyn Transport>,
        secret: &Secret,
        device: &str,
        show: impl FnMut(Joining) + Send,
        same: impl FnMut(String) -> F + Send,
    ) -> Result<String> {
        let onion = secret.onion().onion();
        let r = Self::talk_to_owner(store, &*net, &onion, secret, device, show, same).await;
        net.forget(&onion); // a temporary address, whatever happened
        r
    }
    async fn talk_to_owner<F: Future<Output = bool> + Send>(
        store: &Store,
        net: &dyn Transport,
        onion: &str,
        secret: &Secret,
        device: &str,
        mut show: impl FnMut(Joining) + Send,
        same: impl FnMut(String) -> F + Send,
    ) -> Result<String> {
        let keys = DeviceKeys::generate();
        let me = describe(device, &keys);
        let mine = Mine::new((0, 0));
        let hello = Hello {
            name: me.name.clone(),
            discovery: me.discovery,
            sign: me.sign,
            address: mine.signed(&keys.sign)?.signed,
            patient: true,
        };
        let mut limit = Instant::now() + invite::VALID_FOR;
        // version 0.4 does not answer again after an interruption
        let mut patient = false;
        let mut owner = None;
        let mut drawn = invite::Drawn::default();
        let (number, numbers) = watch::channel(None);
        let (agreed, mut agreement) = watch::channel(None);
        let (discovery, psk) = (secret.discovery(), secret.psk());
        let call = async || {
            let io = first_to_answer(|| net.connect_apart(onion, &discovery)).await?;
            channel::invite(io, &keys.device, psk.bytes(), true).await
        };
        show(Joining::Looking);
        let talk = async {
            loop {
                let attempt = async {
                    let mut c = call().await?;
                    match owner {
                        None => invite::guest(&mut c, hello.clone(), &mut drawn).await?,
                        Some(o) if o != c.peer => {
                            return Err(Error::Security("somebody else answers the invite"));
                        }
                        Some(_) => invite::guest_again(&mut c, hello.clone(), &mut drawn).await?,
                    }
                    Ok(c)
                };
                let r = match attempt.await {
                    Ok(mut c) => {
                        owner = Some(c.peer);
                        limit = Instant::now() + invite::VALID_FOR;
                        if *number.borrow() == drawn.number {
                            show(Joining::Back);
                        } else {
                            number.send_replace(drawn.number.clone());
                        }
                        let v = verdict(&mut c, &mut patient).await;
                        if v.is_err() {
                            // it was there a moment ago: if not back soon, it is gone
                            limit = Instant::now() + invite::COME_BACK;
                            show(Joining::Interrupted);
                        }
                        v.map(|v| (v, c))
                    }
                    Err(e) => Err(e),
                };
                match r {
                    Ok(x) => return Ok(x),
                    Err(e @ Error::Security(_)) if owner.is_some() || drawn.tries > 0 => {
                        return Err(e);
                    }
                    Err(e) if Instant::now() > limit => {
                        tracing::debug!("invite: {e}");
                        return user(if owner.is_some() {
                            "the invite was interrupted: ask for a new code"
                        } else {
                            "cannot reach whoever invited you: the code may have expired or been used already"
                        });
                    }
                    Err(e) => tracing::info!("invite, retrying: {e}"),
                }
                sleep(INVITE_PAUSE).await;
            }
        };
        let work = async {
            let done: (Verdict, InviteChannel) = talk.await?;
            if let Verdict::Welcome(_) = done.0 {
                let now = number.borrow().clone();
                let yes = agreement.wait_for(|a| a.is_some() && *a == now).await;
                yes.map_err(|_| Error::Closed)?;
            }
            Ok::<_, Error>(done)
        };
        let (answer, mut c) = tokio::select! {
            r = work => r?,
            () = ask_until_no(numbers, agreed, same) => {
                return user("not confirmed: nothing was saved. Answer no on the other device too, then make a new invite");
            }
        };
        match answer {
            Verdict::Welcome(n) => {
                let r = n.roster.verify(None)?;
                if r.device(&me.id) != Some(&me) || r.owner_device != c.peer {
                    return Err(Error::Security(
                        "the list received does not match the invite",
                    ));
                }
                let mut book = n.addresses;
                book.retain(|id, s| {
                    r.device(id)
                        .is_some_and(|d| Address::check(s.clone(), &d.sign).is_ok())
                });
                // just born: no removed device can know this address
                save_network(store, &keys, &r, &mine.since(r.stamp()), &book)?;
                // we are in anyway, but the owner should know
                let tell = async {
                    while let Err(e) = invite::confirm(&mut c).await {
                        tracing::info!("invite, confirming again: {e}");
                        if !patient {
                            return;
                        }
                        show(Joining::Confirming);
                        c = loop {
                            match call().await {
                                Ok(mut n) if n.peer == c.peer => {
                                    let again = async {
                                        invite::guest_again(&mut n, hello.clone(), &mut drawn)
                                            .await?;
                                        verdict(&mut n, &mut true).await
                                    };
                                    if matches!(again.await, Ok(Verdict::Welcome(_))) {
                                        break n;
                                    }
                                }
                                _ => {}
                            }
                            sleep(INVITE_PAUSE).await;
                        };
                    }
                };
                let _ = timeout(invite::COME_BACK, tell).await;
                Ok(r.network_name)
            }
            Verdict::Refused(why) => {
                let _ = channel::send(&mut c.io, &Joined).await;
                user(format!("the owner did not accept: {}", why.escape_debug()))
            }
            Verdict::Wait => Err(Error::Closed),
        }
    }
    /// Creates an invite: it works once, for ten minutes. [`Error::PasswordNeeded`] if a password
    /// is missing.
    pub async fn invite(&self, password: Option<&str>) -> Result<Invitation> {
        let owner = self.owner_key(password).await?;
        if self.roster().devices.len() >= MAX_DEVICES {
            return user(format!(
                "the network already has {MAX_DEVICES} devices, the maximum"
            ));
        }
        let secret = Secret::generate();
        let label = format!("invite-{}", &secret.onion().onion()[..12]);
        let Listener {
            incoming,
            ready,
            stop,
            ..
        } = self.0.transport.listen(
            &label,
            &secret.onion(),
            vec![secret.discovery().x25519_public()],
        )?;
        Ok(Invitation {
            deadline: Instant::now() + invite::VALID_FOR,
            node: self.clone(),
            owner,
            callers: invite::answer(incoming, self.0.keys.device.clone(), secret.psk()),
            secret,
            ready,
            stop,
        })
    }
}

/// What happens while joining, for the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Joining {
    /// Looking for the device that made the invite: from seconds to minutes.
    Looking,
    Interrupted,
    /// Found again, and the number is still the same.
    Back,
    /// We are in, but the owner may not know yet. Can be interrupted without harm.
    Confirming,
}
/// Asks about each number drawn and notes every yes. Ends only at a no.
pub(super) async fn ask_until_no<F: Future<Output = bool>>(
    mut numbers: watch::Receiver<Option<String>>,
    agreed: watch::Sender<Option<String>>,
    mut same: impl FnMut(String) -> F,
) {
    loop {
        let n = numbers.borrow_and_update().clone();
        if let Some(n) = n {
            tokio::select! {
                yes = same(n.clone()) => {
                    if !yes {
                        return;
                    }
                    agreed.send_replace(Some(n));
                }
                Ok(()) = numbers.changed() => continue,
            }
        }
        if numbers.changed().await.is_err() {
            std::future::pending().await
        }
    }
}
/// Races a few calls; the first to get through wins. The others are dropped before saying a word,
/// so they do not count as tries.
async fn first_to_answer<'a>(call: impl Fn() -> Fut<'a, BoxIo>) -> Result<BoxIo> {
    use futures::stream::{FuturesUnordered, StreamExt};
    let race = async {
        let mut calls = FuturesUnordered::from_iter([call()]);
        let mut next =
            tokio::time::interval_at(Instant::now() + NEXT_INVITE_CALL, NEXT_INVITE_CALL);
        loop {
            tokio::select! {
                Some(r) = calls.next() => match r {
                    Err(e) if !calls.is_empty() => tracing::debug!("invite, one call failed: {e}"),
                    r => return r,
                },
                _ = next.tick(), if calls.len() < MOST_CALLS => {
                    tracing::debug!("invite: no answer yet, calling again");
                    calls.push(call());
                }
            }
        }
    };
    let r = timeout(INVITE_DIAL_TIME, race).await;
    r.map_err(|_| Error::Timeout("invite"))?
}
async fn verdict(c: &mut InviteChannel, patient: &mut bool) -> Result<Verdict> {
    // version 0.4 says nothing until the owner decides
    let mut patience = invite::VALID_FOR;
    loop {
        match timeout(patience, channel::receive(&mut c.io)).await {
            Ok(Ok(Verdict::Wait)) => (patience, *patient) = (invite::SILENCE, true),
            Ok(v) => return v,
            Err(_) => return Err(Error::Timeout("no answer from the owner")),
        }
    }
}

pub struct Invitation {
    node: Node,
    owner: Seed,
    secret: Secret,
    callers: invite::Callers,
    ready: watch::Receiver<bool>,
    stop: DropGuard,
    deadline: Instant,
}
impl Invitation {
    /// The code for the new device. It is a secret.
    pub fn code(&self) -> String {
        self.secret.code().to_string()
    }
    /// Ends when Tor says the invite can be found. Often late: the code can be used before.
    pub fn ready(&self) -> impl Future<Output = ()> + Send + use<> {
        let mut ready = self.ready.clone();
        async move {
            if ready.wait_for(|r| *r).await.is_err() {
                std::future::pending().await
            }
        }
    }
    /// Waits for the new device, even across drops. The invite is spent whatever happens.
    pub async fn wait(mut self) -> Result<Candidate> {
        let found = invite::meet(&mut self.callers);
        let (channel, number, h) = match tokio::time::timeout_at(self.deadline, found).await {
            Ok(c) => c?,
            Err(_) => return user("the invite expired before anyone used it"),
        };
        let device = Device {
            name: h.name,
            id: channel.peer,
            discovery: h.discovery,
            sign: h.sign,
        };
        let (say, verdict) = oneshot::channel();
        let (heard, told) = oneshot::channel();
        tokio::spawn(invite::attend(
            channel,
            self.callers,
            h.patient,
            verdict,
            heard,
            self.stop,
        ));
        let c = Candidate {
            node: self.node,
            owner: self.owner,
            address: h.address,
            device,
            number,
            say,
            told,
        };
        let r = c.node.roster();
        let problem = if check_name(&c.device.name).is_err() {
            Some("the device name cannot be used")
        } else if r.named(&c.device.name).is_ok() {
            Some("there is already a device with this name")
        } else if Address::check(c.address.clone(), &c.device.sign).is_err() {
            Some("the device address is not valid")
        } else {
            None
        };
        if let Some(p) = problem {
            c.tell(Verdict::Refused(p.into())).await;
            return user(format!("{p}: create a new invite"));
        }
        Ok(c)
    }
}

/// A device asking to come in.
pub struct Candidate {
    node: Node,
    owner: Seed,
    device: Device,
    address: Signed,
    number: String,
    say: oneshot::Sender<Verdict>,
    /// did it get the answer?
    told: oneshot::Receiver<bool>,
}
impl Candidate {
    pub fn name(&self) -> &str {
        &self.device.name
    }
    /// Must match the other screen.
    pub fn number(&self) -> &str {
        &self.number
    }
    async fn tell(self, v: Verdict) -> bool {
        self.say.send(v).is_ok() && self.told.await.unwrap_or(false)
    }
    /// If the line drops, waits up to three minutes for the device to come back.
    pub async fn accept(self) -> Result<()> {
        let (d, a) = (self.device.clone(), self.address.clone());
        if let Err(e) = self.node.add(d, a, &self.owner).await {
            // for instance, somebody with the same name came in meanwhile
            if self.node.roster().device(&self.device.id).is_none() {
                let why = "this device could not be added to the list";
                self.tell(Verdict::Refused(why.into())).await;
            }
            return Err(e);
        }
        let welcome = Verdict::Welcome(Box::new(self.node.news()));
        let name = self.device.name.clone();
        if self.tell(welcome).await {
            return Ok(());
        }
        user(format!(
            "“{name}” is registered but did not confirm: if it does not connect, remove it and invite it again"
        ))
    }
    pub async fn refuse(self) {
        self.tell(Verdict::Refused(
            "the numbers differ, or the owner did not recognise you".into(),
        ))
        .await;
    }
}
