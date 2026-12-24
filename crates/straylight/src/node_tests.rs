//! Whole networks on a fake in-memory Internet: same code, without Tor.
use super::*;
use crate::transport::fake::{FakeNet, Hub};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Pc {
    dir: TempDir,
    net: Arc<FakeNet>,
    node: Node,
}
impl Pc {
    async fn restart(&mut self) {
        self.node.clone().shutdown().await;
        // two copies of the node: ours still holds the folder
        let placeholder = tmp();
        Node::create(placeholder.path(), "x", "x", None).unwrap();
        self.node = Node::start_with(Store::open(placeholder.path()).unwrap(), self.net.clone())
            .await
            .unwrap();
        self.node = Node::start_with(open(self.dir.path()).await, self.net.clone())
            .await
            .unwrap();
    }
}
async fn open(p: &Path) -> Store {
    for _ in 0..100 {
        if let Ok(s) = Store::open(p) {
            return s;
        }
        sleep(Duration::from_millis(20)).await;
    }
    Store::open(p).unwrap()
}
async fn owner(hub: &Hub) -> (Pc, String) {
    let (dir, net) = (tmp(), FakeNet::new(hub));
    let rec = Node::create(dir.path(), "home", "pc", None).unwrap();
    let node = Node::start_with(open(dir.path()).await, net.clone())
        .await
        .unwrap();
    (Pc { dir, net, node }, rec)
}
async fn join(hub: &Hub, owner: &Node, name: &str) -> Pc {
    let (dir, net) = (tmp(), FakeNet::new(hub));
    let inv = owner.invite(None).await.unwrap();
    let secret = Secret::parse(&inv.code()).unwrap();
    let store = open(dir.path()).await;
    let mut seen = String::new();
    let (c, g) = tokio::join!(
        async {
            let c = inv.wait().await.unwrap();
            assert_eq!(c.name(), name);
            let n = c.number().to_owned();
            c.accept().await.unwrap();
            n
        },
        Node::join_with(&store, net.clone(), &secret, name, |n| seen = n.into())
    );
    assert_eq!(g.unwrap(), "home");
    assert_eq!(c, seen);
    let node = Node::start_with(store, net.clone()).await.unwrap();
    Pc { dir, net, node }
}
/// A local service that echoes what it receives.
#[allow(clippy::disallowed_methods)]
async fn echo() -> u16 {
    let l = local::listen(0).await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            tokio::spawn(async move {
                let (mut r, mut w) = s.split();
                let _ = tokio::io::copy(&mut r, &mut w).await;
            });
        }
    });
    port
}
async fn works(s: &mut (impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin)) -> bool {
    let f = async {
        s.write_all(b"ping").await?;
        s.flush().await?;
        let mut b = [0; 4];
        s.read_exact(&mut b).await?;
        Ok::<_, std::io::Error>(b == *b"ping")
    };
    matches!(timeout(Duration::from_secs(5), f).await, Ok(Ok(true)))
}
async fn eventually(what: &str, f: impl Fn() -> bool) {
    for _ in 0..500 {
        if f() {
            return;
        }
        sleep(Duration::from_millis(20)).await;
    }
    panic!("never happened: {what}");
}
fn version(p: &Pc) -> (u64, usize) {
    let r = p.node.roster();
    (r.version, r.devices.len())
}

#[tokio::test]
async fn invite_expose_connect() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let b = join(&hub, &a.node, "laptop").await;
    let port = echo().await;
    // not exposed: refused
    assert!(
        b.node
            .open("pc", port)
            .await
            .err()
            .unwrap()
            .to_string()
            .contains("is not open")
    );
    a.node.expose(port).unwrap();
    let mut s = b.node.open("pc", port).await.unwrap();
    assert!(works(&mut s).await);
    // local port: the same one is taken by the service, so another is picked
    let f = b.node.connect("pc", port, None).await.unwrap();
    assert_ne!(f.local, port);
    let mut tcp = local::connect(f.local).await.unwrap();
    assert!(works(&mut tcp).await);
    assert_eq!(b.node.connect("pc", port, None).await.unwrap(), f);
    // withdrawing the service also closes streams that are already open
    a.node.unexpose(port).unwrap();
    assert!(!works(&mut s).await);
    assert!(b.node.open("pc", port).await.is_err());
    b.node.disconnect("pc", port).unwrap();
    eventually("local port closed", || {
        std::net::TcpListener::bind_ok(f.local)
    })
    .await;
}
trait BindOk {
    fn bind_ok(port: u16) -> bool;
}
impl BindOk for std::net::TcpListener {
    #[allow(clippy::disallowed_methods)]
    fn bind_ok(port: u16) -> bool {
        Self::bind(("127.0.0.1", port)).is_ok()
    }
}

#[tokio::test]
async fn invites_work_once_and_only_for_the_owner() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let inv = a.node.invite(None).await.unwrap();
    let code = inv.code();
    let secret = Secret::parse(&code).unwrap();
    let (d1, n1) = (tmp(), FakeNet::new(&hub));
    // refused by the owner
    let store = open(d1.path()).await;
    let (_, g) = tokio::join!(
        async { inv.wait().await.unwrap().refuse().await },
        Node::join_with(&store, n1.clone(), &secret, "b", |_| {})
    );
    assert!(g.is_err());
    assert_eq!(version(&a), (1, 1));
    assert!(
        load_network(&store).is_err(),
        "a refused device receives nothing"
    );
    // the same code is now useless
    assert!(
        n1.connect(&secret.onion().onion(), &secret.discovery())
            .await
            .is_err()
    );
    let b = join(&hub, &a.node, "b").await;
    assert!(b.node.invite(None).await.is_err());
    assert!(b.node.remove("pc", None).await.is_err());
    // name already taken
    let inv = a.node.invite(None).await.unwrap();
    let secret = Secret::parse(&inv.code()).unwrap();
    let (o, g) = tokio::join!(
        inv.wait(),
        Node::join_with(&store, n1, &secret, "b", |_| {})
    );
    assert!(o.is_err() && g.is_err());
}

#[tokio::test]
async fn removal_cuts_open_streams_everywhere() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let b = join(&hub, &a.node, "b").await;
    let x = join(&hub, &a.node, "x").await;
    eventually("b knows x", || version(&b) == (3, 3)).await;
    let port = echo().await;
    a.node.expose(port).unwrap();
    b.node.expose(port).unwrap();
    let (mut to_a, mut to_b) = (
        x.node.open("pc", port).await.unwrap(),
        x.node.open("b", port).await.unwrap(),
    );
    assert!(works(&mut to_a).await && works(&mut to_b).await);
    // and a stream the other way round
    x.node.expose(port).unwrap();
    let mut from_b = b.node.open("x", port).await.unwrap();
    assert!(works(&mut from_b).await);

    let t = Instant::now();
    let (id, serving) = (x.node.0.me, |p: &Pc, id| {
        lock(&p.node.0.sessions).keys().any(|(d, _)| *d == id)
    });
    assert!(serving(&a, id) && serving(&b, id));
    a.node.remove("x", None).await.unwrap();
    // those who stay hang up at once, x only notices when it cannot come back
    eventually("a hung up", || !serving(&a, id)).await;
    assert!(t.elapsed() < Duration::from_secs(1));
    eventually("b hung up", || !serving(&b, id)).await;
    assert!(t.elapsed() < Duration::from_secs(5));
    let mut buf = [0; 1];
    assert!(!matches!(
        timeout(Duration::from_secs(5), to_a.read(&mut buf))
            .await
            .expect("still open"),
        Ok(1..)
    ));
    assert!(!matches!(
        timeout(Duration::from_secs(5), to_b.read(&mut buf))
            .await
            .expect("still open on b"),
        Ok(1..)
    ));
    assert!(!matches!(
        timeout(Duration::from_secs(5), from_b.read(&mut buf))
            .await
            .expect("still open from b"),
        Ok(1..)
    ));
    assert_eq!(version(&b), (4, 2));
    assert!(x.node.open("pc", port).await.is_err());
    assert!(x.node.open("b", port).await.is_err());
    // b keeps working
    assert!(works(&mut b.node.open("pc", port).await.unwrap()).await);
}

#[tokio::test]
async fn a_device_that_was_off_learns_before_opening() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let mut b = join(&hub, &a.node, "b").await;
    let x = join(&hub, &a.node, "x").await;
    eventually("b knows x", || version(&b) == (3, 3)).await;
    let port = echo().await;
    b.node.expose(port).unwrap();
    b.net.online.send_replace(false);
    b.node.clone().shutdown().await;
    a.node.remove("x", None).await.unwrap();
    b.net.online.send_replace(true);
    b.restart().await;
    // x tries at once, while b still has the old list on disk
    assert!(x.node.open("b", port).await.is_err());
    eventually("b updated", || version(&b) == (4, 2)).await;
    assert_eq!(b.node.status().exposed[0].port, port, "settings survive");
}

#[tokio::test]
async fn devices_pass_the_list_on_without_the_owner() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let b = join(&hub, &a.node, "b").await;
    let mut c = join(&hub, &a.node, "c").await;
    let _x = join(&hub, &a.node, "x").await;
    eventually("everyone", || version(&b).0 == 4 && version(&c).0 == 4).await;
    c.net.online.send_replace(false);
    c.node.clone().shutdown().await;
    a.node.remove("x", None).await.unwrap();
    eventually("b updated", || version(&b).0 == 5).await;
    a.net.online.send_replace(false);
    a.node.clone().shutdown().await; // owner switched off
    c.net.online.send_replace(true);
    c.restart().await;
    eventually("c updated by b", || version(&c) == (5, 3)).await;
}

#[tokio::test]
async fn old_lists_are_ignored() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let b = join(&hub, &a.node, "b").await;
    let (id, old) = (a.node.0.me, b.node.news());
    let _c = join(&hub, &a.node, "c").await;
    eventually("b updated", || version(&b).0 == 3).await;
    b.node.offer(&id, old).await.unwrap();
    assert_eq!(version(&b).0, 3);
    let (other, _) = owner(&Hub::default()).await;
    assert!(b.node.offer(&id, other.node.news()).await.is_err());
}

#[tokio::test]
async fn recovery_key_makes_a_new_owner() {
    let hub = Hub::default();
    let (a, recovery) = owner(&hub).await;
    let mut b = join(&hub, &a.node, "b").await;
    let c = join(&hub, &a.node, "c").await;
    eventually("b updated", || version(&b).0 == 3).await;
    b.node.clone().shutdown().await;
    let old = std::mem::replace(&mut b.node, a.node.clone());
    drop(old);
    drop(open(b.dir.path()).await);
    assert!(Node::recover(b.dir.path(), "aaaaa-bbbbb", None).is_err());
    Node::recover(b.dir.path(), &recovery, None).unwrap();
    b.node = Node::start_with(open(b.dir.path()).await, b.net.clone())
        .await
        .unwrap();
    eventually("new owner everywhere", || {
        [&a, &c].iter().all(|p| p.node.roster().epoch == 1)
    })
    .await;
    assert!(
        a.node.invite(None).await.is_err(),
        "the former owner is no longer in charge"
    );
    b.node.remove("pc", None).await.unwrap();
    eventually("c updated", || version(&c).1 == 2).await;
}

#[tokio::test]
async fn no_connection_when_the_path_is_down() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let b = join(&hub, &a.node, "b").await;
    let port = echo().await;
    a.node.expose(port).unwrap();
    b.net.online.send_replace(false);
    for l in lock(&b.node.0.links).iter() {
        l.close()
    }
    a.net.online.send_replace(false);
    for l in lock(&a.node.0.links).iter() {
        l.close()
    }
    sleep(Duration::from_millis(100)).await;
    assert!(b.node.open("pc", port).await.is_err());
    assert!(!b.node.status().tor_ready);
    b.net.online.send_replace(true);
    a.net.online.send_replace(true);
    assert!(works(&mut b.node.open("pc", port).await.unwrap()).await);
}

#[tokio::test]
async fn big_transfer_does_not_block_messages() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let b = join(&hub, &a.node, "b").await;
    let port = echo().await;
    a.node.expose(port).unwrap();
    let big = b.node.open("pc", port).await.unwrap();
    let (mut r, mut w) = tokio::io::split(big);
    let data: Vec<u8> = (0..8_000_000u32).map(|i| (i % 251) as u8).collect();
    let sent = data.clone();
    let up = tokio::spawn(async move {
        w.write_all(&sent).await.unwrap();
        w.shutdown().await.unwrap()
    });
    // until someone reads, the big file is stuck: messages still get through
    sleep(Duration::from_millis(200)).await;
    assert!(!up.is_finished());
    assert!(works(&mut b.node.open("pc", port).await.unwrap()).await);
    let mut got = vec![];
    r.read_to_end(&mut got).await.unwrap();
    assert!(got == data);
}
fn tmp() -> TempDir {
    use std::os::unix::fs::PermissionsExt;
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

#[tokio::test]
async fn a_call_that_hangs_uses_the_link_that_arrives() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let b = join(&hub, &a.node, "b").await;
    eventually("first exchange", || {
        lock(&a.node.0.acked).len() == 1 && lock(&b.node.0.acked).len() == 1
    })
    .await;
    for l in lock(&b.node.0.links).drain(..) {
        l.close()
    }
    eventually("closed", || a.node.live(&b.node.0.me).is_none()).await;
    // b's call hangs: something is keeping the line busy
    let line = lock(&b.node.0.dialing)
        .entry(a.node.0.me)
        .or_default()
        .clone();
    let _busy = line.lock().await;
    let (bn, an, id) = (b.node.clone(), a.node.0.me, b.node.0.me);
    let call = tokio::spawn(async move { bn.link_to(&an).await.is_ok() });
    sleep(Duration::from_millis(100)).await;
    assert!(!call.is_finished());
    a.node.link_to(&id).await.unwrap();
    assert!(
        timeout(Duration::from_secs(2), call)
            .await
            .unwrap()
            .unwrap()
    );
}

fn onion(p: &Pc) -> String {
    lock(&p.node.0.book)[&p.node.0.me].onion.clone()
}
/// Which address of `other` does `p` know.
fn knows(p: &Pc, other: &Pc) -> Option<String> {
    let b = lock(&p.node.0.book);
    b.get(&other.node.0.me).map(|a| a.onion.clone())
}
fn listening(p: &Pc) -> usize {
    lock(&p.node.0.listeners).len()
}

#[tokio::test]
async fn removal_gives_everyone_a_new_address() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let mut b = join(&hub, &a.node, "b").await;
    let c = join(&hub, &a.node, "c").await;
    let x = join(&hub, &a.node, "x").await;
    eventually("everyone knows everyone", || {
        [&a, &b, &c, &x]
            .iter()
            .all(|p| version(p).0 == 4 && lock(&p.node.0.book).len() == 4)
    })
    .await;
    let port = echo().await;
    b.node.expose(port).unwrap();
    let mut open_before = c.node.open("b", port).await.unwrap();
    let before = [onion(&a), onion(&b), onion(&c)];
    a.node.remove("x", None).await.unwrap();
    eventually("new addresses, known to all, old ones off", || {
        let all = [&a, &b, &c];
        all.iter().zip(&before).all(|(p, old)| {
            onion(p) != *old
                && listening(p) == 1
                && all.iter().all(|q| knows(q, p) == Some(onion(p)))
        })
    })
    .await;
    // those who stay do not notice
    assert!(works(&mut open_before).await);
    assert!(works(&mut c.node.open("b", port).await.unwrap()).await);
    // the removed device only knows dead addresses, even with its Tor key
    let known: Vec<_> = lock(&x.node.0.book)
        .values()
        .map(|a| a.onion.clone())
        .collect();
    for (p, old) in [&a, &b, &c].iter().zip(&before) {
        assert!(known.contains(old) && !known.contains(&onion(p)));
        assert!(x.net.connect(old, &x.node.0.keys.discovery).await.is_err());
    }
    // a new device does not change addresses; neither does a restart
    let now = onion(&b);
    let _d = join(&hub, &a.node, "d").await;
    b.restart().await;
    assert_eq!(onion(&b), now);
    assert!(works(&mut c.node.open("b", port).await.unwrap()).await);
}

#[tokio::test]
async fn who_was_off_is_found_after_everyone_moved() {
    let hub = Hub::default();
    let (mut a, _) = owner(&hub).await;
    let mut b = join(&hub, &a.node, "b").await;
    let _x = join(&hub, &a.node, "x").await;
    eventually("b knows x", || version(&b) == (3, 3)).await;
    b.net.online.send_replace(false);
    b.node.clone().shutdown().await;
    a.node.remove("x", None).await.unwrap();
    // with b off the old address stays, but not forever
    sleep(Duration::from_millis(300)).await;
    assert_eq!(listening(&a), 2);
    let mut late = serde_json::to_value(&*lock(&a.node.0.mine)).unwrap();
    late["old"][0]["until"] = 0.into();
    *lock(&a.node.0.mine) = serde_json::from_value(late).unwrap();
    a.node.tidy_addresses().unwrap();
    assert_eq!(listening(&a), 1);
    a.restart().await;
    // b comes back knowing only dead addresses: a calls it
    b.net.online.send_replace(true);
    b.restart().await;
    eventually("b found again, with a new address", || {
        version(&b) == (4, 2)
            && knows(&b, &a) == Some(onion(&a))
            && knows(&a, &b) == Some(onion(&b))
            && listening(&b) == 1
    })
    .await;
}

#[tokio::test]
async fn others_cannot_change_an_address() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let b = join(&hub, &a.node, "b").await;
    let c = join(&hub, &a.node, "c").await;
    eventually("everyone", || {
        lock(&a.node.0.book).len() == 3 && lock(&c.node.0.book).len() == 3
    })
    .await;
    let (id_b, id_c, right) = (b.node.0.me, c.node.0.me, onion(&b));
    // c signs an address "of b" with its own key and a higher number
    let fake = Mine::new((9, 9))
        .after(50)
        .signed(&c.node.0.keys.sign)
        .unwrap();
    let mut n = a.node.news();
    n.addresses.insert(id_b, fake.signed);
    a.node.offer(&id_c, n).await.unwrap();
    assert_eq!(knows(&a, &b), Some(right));
    // a number already seen does not go backwards
    let old = a.node.news();
    let newer = lock(&b.node.0.mine).renewed((0, 3));
    b.node.set_mine(newer).unwrap();
    a.node.offer(&id_b, b.node.news()).await.unwrap();
    let now = onion(&b);
    a.node.offer(&id_c, old).await.unwrap();
    assert_eq!(knows(&a, &b), Some(now));
}

#[tokio::test]
async fn services_can_be_for_some_devices_only() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let b = join(&hub, &a.node, "b").await;
    let c = join(&hub, &a.node, "c").await;
    let port = echo().await;
    let to = |names: &[&str]| {
        let v: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        a.node.expose_to(port, &v)
    };
    assert!(to(&[]).is_err() && to(&["nobody"]).is_err() && to(&["pc"]).is_err());
    assert!(a.node.status().exposed.is_empty());
    to(&["b"]).unwrap();
    let mut s = b.node.open("pc", port).await.unwrap();
    assert!(works(&mut s).await);
    let no = c.node.open("pc", port).await.err().unwrap().to_string();
    assert!(no.contains("is not open"), "{no}");
    assert_eq!(a.node.status().exposed[0].only, Some(vec!["b".to_owned()]));
    // changing permissions also affects open streams
    to(&["c"]).unwrap();
    assert!(!works(&mut s).await);
    assert!(b.node.open("pc", port).await.is_err());
    assert!(works(&mut c.node.open("pc", port).await.unwrap()).await);
    // with the only allowed device gone the service closes: it does not open to
    // everyone, nor to a new device with the same name
    a.node.remove("c", None).await.unwrap();
    assert!(a.node.status().exposed.is_empty());
    let c2 = join(&hub, &a.node, "c").await;
    assert!(c2.node.open("pc", port).await.is_err());
    assert!(b.node.open("pc", port).await.is_err());
}

#[tokio::test]
async fn owner_password_guards_invites_and_removals() {
    let hub = Hub::default();
    let (mut a, _) = owner(&hub).await;
    let b = join(&hub, &a.node, "b").await;
    a.node.clone().shutdown().await;
    let old = std::mem::replace(&mut a.node, b.node.clone());
    drop(old);
    drop(open(a.dir.path()).await);
    let right = Some("yellow horse");
    Node::set_password(a.dir.path(), None, right).unwrap();
    assert!(Node::set_password(a.dir.path(), Some("other password"), None).is_err());
    assert!(Node::set_password(b.dir.path(), None, right).is_err());
    a.node = Node::start_with(open(a.dir.path()).await, a.net.clone())
        .await
        .unwrap();
    // without the password the network works, but membership cannot change
    let port = echo().await;
    a.node.expose(port).unwrap();
    assert!(works(&mut b.node.open("pc", port).await.unwrap()).await);
    let asks = |r: Result<()>| matches!(r, Err(Error::PasswordNeeded));
    assert!(asks(a.node.invite(None).await.map(drop)));
    assert!(asks(a.node.remove("b", None).await));
    assert!(a.node.remove("b", Some("yellow house")).await.is_err());
    assert_eq!(version(&a), (2, 2));
    a.node.invite(right).await.unwrap();
    a.node.remove("b", right).await.unwrap();
    assert_eq!(version(&a), (3, 1));
}

/// Sends numbered bytes through an echo and does something halfway.
async fn halfway(b: &Pc, port: u16, what: impl AsyncFnOnce()) -> std::io::Result<bool> {
    let (mut r, mut w) = tokio::io::split(b.node.open("pc", port).await.unwrap());
    let data: Vec<u8> = (0..6_000_000u32).map(|i| (i % 251) as u8).collect();
    let sent = data.clone();
    let up = tokio::spawn(async move {
        w.write_all(&sent).await?;
        w.shutdown().await
    });
    let mut got = vec![0; 2_000_000];
    r.read_exact(&mut got).await?;
    what().await;
    r.read_to_end(&mut got).await?;
    up.await.unwrap()?;
    Ok(got == data)
}
fn drop_links(p: &Pc) {
    for l in lock(&p.node.0.links).iter() {
        l.close();
    }
}

#[tokio::test]
async fn a_transfer_survives_broken_links() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let b = join(&hub, &a.node, "b").await;
    let port = echo().await;
    a.node.expose(port).unwrap();
    // cut from either side, and again before things settle
    let r = halfway(&b, port, async || {
        drop_links(&b);
        sleep(Duration::from_millis(60)).await;
        drop_links(&a);
        sleep(Duration::from_millis(5)).await;
        drop_links(&b);
    });
    assert!(r.await.unwrap(), "bytes lost, repeated or out of order");
    // nothing is left behind
    eventually("streams forgotten", || {
        lock(&a.node.0.sessions).is_empty() && lock(&b.node.0.sessions).is_empty()
    })
    .await;
}

#[tokio::test]
async fn a_path_that_goes_silent_is_replaced() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let b = join(&hub, &a.node, "b").await;
    let port = echo().await;
    a.node.expose(port).unwrap();
    let r = halfway(&b, port, async || {
        a.net.hole.send_replace(());
        b.net.hole.send_replace(());
    });
    let r = timeout(Duration::from_secs(20), r).await;
    assert!(r.expect("stuck").unwrap());
}

#[tokio::test]
async fn a_paused_stream_does_not_outlive_its_permission() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let b = join(&hub, &a.node, "b").await;
    let (one, two) = (echo().await, echo().await);
    a.node.expose(one).unwrap();
    a.node.expose(two).unwrap();
    let mut s1 = b.node.open("pc", one).await.unwrap();
    let mut s2 = b.node.open("pc", two).await.unwrap();
    assert!(works(&mut s1).await && works(&mut s2).await);
    // b is unreachable, its streams wait. Meanwhile one service is withdrawn
    b.net.online.send_replace(false);
    a.net.online.send_replace(false);
    drop_links(&b);
    drop_links(&a);
    a.node.unexpose(one).unwrap();
    eventually("hung up on the service", || {
        lock(&a.node.0.sessions).len() == 1
    })
    .await;
    b.net.online.send_replace(true);
    a.net.online.send_replace(true);
    assert!(!works(&mut s1).await);
    assert!(works(&mut s2).await, "the other one is not affected");
    // a cut never looks like a normal end
    assert!(s1.read(&mut [0; 1]).await.is_err());
}

#[tokio::test]
async fn nobody_can_take_over_a_stream() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let b = join(&hub, &a.node, "b").await;
    let c = join(&hub, &a.node, "c").await;
    let port = echo().await;
    a.node.expose(port).unwrap();
    let mut s = b.node.open("pc", port).await.unwrap();
    assert!(works(&mut s).await);
    let (id, name) = (
        a.node.0.me,
        lock(&b.node.0.sessions).keys().next().unwrap().1,
    );
    // c knows the name of b's stream, and that is not enough
    let r = c.node.ask_stream(&id, port, name, Some(4)).await;
    assert!(r.err().unwrap().to_string().contains("was lost"));
    // nor does it work on another port, or with bytes that do not exist
    assert!(
        b.node
            .ask_stream(&id, port + 1, name, Some(4))
            .await
            .is_err()
    );
    assert!(works(&mut s).await);
    let (_link, _) = b.node.ask_stream(&id, port, name, Some(999)).await.unwrap();
    assert!(!works(&mut s).await);
}

#[tokio::test]
async fn who_stops_reading_frees_the_other_side() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let b = join(&hub, &a.node, "b").await;
    let port = echo().await;
    a.node.expose(port).unwrap();
    let mut s = b.node.open("pc", port).await.unwrap();
    s.write_all(&[7; 900_000]).await.unwrap();
    drop(s);
    eventually("streams forgotten", || {
        lock(&a.node.0.sessions).is_empty() && lock(&b.node.0.sessions).is_empty()
    })
    .await;
}

/// Two devices on slow paths, a service, and b's network.
async fn slow_pair() -> (Pc, Pc, u16) {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let b = join(&hub, &a.node, "b").await;
    let port = echo().await;
    a.node.expose(port).unwrap();
    // about 0.5 MB/s for each path, like Tor, whoever calls
    for p in [&a, &b] {
        p.net.pace.store(6 * 1024, Relaxed);
    }
    drop_links(&a);
    drop_links(&b);
    (a, b, port)
}
fn lanes(p: &Pc) -> usize {
    let l = lock(&p.node.0.links);
    l.iter().filter(|l| l.is_open() && l.is_extra()).count()
}

#[tokio::test]
async fn big_transfers_use_more_paths() {
    let (a, b, port) = slow_pair().await;
    // a message does not open any
    let mut s = b.node.open("pc", port).await.unwrap();
    assert!(works(&mut s).await);
    sleep(Duration::from_millis(200)).await;
    assert_eq!((lanes(&a), lanes(&b)), (0, 0));
    assert!(
        halfway(&b, port, async || {
            assert_eq!((lanes(&a), lanes(&b)), (3, 3));
        })
        .await
        .unwrap()
    );
    // bytes and not seconds: on a slow computer the processor is the limit
    let all: Vec<_> = lock(&b.node.0.links).iter().cloned().collect();
    let total: u64 = all.iter().map(|l| l.carried()).sum();
    let extra = all.iter().filter(|l| l.is_extra());
    for l in extra {
        let share = l.carried() * 100 / total;
        assert!(share >= 10, "an extra path carried only {share}%");
    }
    // the other streams stay on the main path and still work
    assert!(works(&mut s).await);
    let main = b.node.live(&a.node.0.me).unwrap();
    assert!(!main.is_extra());
    b.node.set_paths(1);
    for l in b.node.extra(&a.node.0.me) {
        l.close();
    }
    assert!(
        halfway(&b, port, async || assert_eq!(lanes(&b), 0))
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn bytes_stay_in_order_while_paths_come_and_go() {
    let (a, b, port) = slow_pair().await;
    let r = halfway(&b, port, async || {
        // an extra one, then the main one, then all of them
        b.node.extra(&a.node.0.me)[0].close();
        sleep(Duration::from_millis(50)).await;
        b.node.live(&a.node.0.me).unwrap().close();
        sleep(Duration::from_millis(100)).await;
        drop_links(&a);
    });
    assert!(r.await.unwrap());
    // the paths in use go silent without closing
    let r = halfway(&b, port, async || {
        a.net.hole.send_replace(());
        b.net.hole.send_replace(());
    });
    assert!(
        timeout(Duration::from_secs(25), r)
            .await
            .expect("stuck")
            .unwrap()
    );
    eventually("streams forgotten", || {
        lock(&a.node.0.sessions).is_empty() && lock(&b.node.0.sessions).is_empty()
    })
    .await;
}

#[tokio::test]
async fn extra_paths_obey_permissions_too() {
    let (a, b, port) = slow_pair().await;
    let r = halfway(&b, port, async || {
        assert_eq!(lanes(&a), 3);
        a.node.unexpose(port).unwrap();
        eventually("cut", || lock(&a.node.0.sessions).is_empty()).await;
    });
    assert!(r.await.is_err());
    // the extra links are there, and useless
    let id = a.node.0.me;
    let link = b.node.extra(&id).pop().unwrap();
    let q = Request::Lane {
        port,
        id: [0; 16],
        got: 0,
    };
    let (_, r) = b.node.ask_on(&link, &q).await.unwrap();
    assert!(matches!(r, Reply::Denied(_)));
    // a removed device loses them at once
    a.node.expose(port).unwrap();
    let r = halfway(&b, port, async || {
        a.node.remove("b", None).await.unwrap();
        assert_eq!(lanes(&a), 0);
        assert!(lock(&a.node.0.links).iter().all(|l| !l.is_open()));
    });
    assert!(r.await.is_err());
}

#[tokio::test]
async fn extra_paths_are_few_and_refusable() {
    let (a, b, port) = slow_pair().await;
    // the other side prefers a single one
    a.node.set_paths(1);
    assert!(halfway(&b, port, async || {}).await.unwrap());
    a.node.set_paths(4);
    // however many transfers there are, the hourly limit holds
    let id = a.node.0.me;
    for _ in 0..12 {
        b.node.open_extra(&id, 3);
        sleep(Duration::from_millis(30)).await;
        b.node.extra(&id).iter().for_each(|l| l.close());
    }
    assert_eq!(lock(&b.node.0.opened)[&id].len(), EXTRA_PER_HOUR);
    assert!(
        halfway(&b, port, async || assert_eq!(lanes(&b), 0))
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn failed_extra_paths_wait_before_trying_again() {
    let (a, b, port) = slow_pair().await;
    // the link in use still works, new ones cannot be opened
    let mut s = b.node.open("pc", port).await.unwrap();
    assert!(works(&mut s).await);
    b.net.online.send_replace(false);
    assert!(
        halfway(&b, port, async || assert_eq!(lanes(&b), 0))
            .await
            .unwrap()
    );
    // about 12 seconds: at once, then after 0.5, 1.5, 3.5 and 7.5; without waiting, 24
    let tried = lock(&b.node.0.opened)[&a.node.0.me].len();
    assert!((6..=18).contains(&tried), "{tried}");
}

#[tokio::test]
async fn a_trickle_is_not_a_big_transfer() {
    let (_a, b, port) = slow_pair().await;
    let mut s = b.node.open("pc", port).await.unwrap();
    // more than a big transfer in all, but little at a time
    let mut some = [1; 8000];
    for _ in 0..50 {
        s.write_all(&some).await.unwrap();
        s.read_exact(&mut some).await.unwrap();
        sleep(Duration::from_millis(250)).await;
    }
    assert_eq!(lanes(&b), 0);
}

#[tokio::test]
async fn a_quiet_stream_gives_its_lanes_back() {
    let (a, b, port) = slow_pair().await;
    let mut s = b.node.open("pc", port).await.unwrap();
    let (mut r, mut w) = tokio::io::split(&mut s);
    let data = vec![5; 3_000_000];
    let mut got = vec![0; 3_000_000];
    let (x, y) = tokio::join!(w.write_all(&data), r.read_exact(&mut got));
    assert!(x.is_ok() && y.is_ok() && got == data);
    let id = a.node.0.me;
    assert!(b.node.extra(&id).iter().any(|l| l.active() > 0));
    eventually("lanes given back", || {
        b.node.extra(&id).iter().all(|l| l.active() == 0)
    })
    .await;
    // and the stream is still fine
    assert!(works(&mut s).await);
}

#[tokio::test]
async fn a_channel_inside_the_program() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let mut b = join(&hub, &a.node, "b").await;
    let mut inbound = a.node.accept_on(1).unwrap();
    assert!(a.node.accept_on(1).is_err() && a.node.expose(1).is_err());
    let mut s = b.node.open("pc", 1).await.unwrap();
    let (who, mut t) = inbound.next().await.unwrap();
    // the program knows who is calling, and can check what they sign
    let caller = a.node.devices().into_iter().find(|d| d.id == who).unwrap();
    assert_eq!((caller.name.as_str(), caller.this), ("b", false));
    let signed = b.node.pen().sign("test", "hello".into());
    assert_eq!(signed.text(&caller.sign, "test").unwrap(), "hello");
    assert!(signed.text(&caller.sign, "other").is_err());
    assert!(
        signed.verify(&caller.sign, "app/test").is_ok()
            && signed.verify(&caller.sign, "list").is_err()
    );
    s.write_all(b"ping").await.unwrap();
    let mut got = [0; 4];
    t.read_exact(&mut got).await.unwrap();
    assert_eq!(&got, b"ping");
    // whoever is removed is cut off here too
    a.node.remove("b", None).await.unwrap();
    assert!(t.read_exact(&mut got).await.is_err());
    // once dropped, the channel is closed and the folder can be used again
    drop(inbound);
    eventually("closed", || lock(&a.node.0.inside).is_empty()).await;
    a.node.expose(1).unwrap();
    let _again = b.node.accept_on(1).unwrap();
    b.restart().await;
}
