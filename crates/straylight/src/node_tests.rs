//! Reti intere su una Internet finta in memoria: stesso codice, senza Tor.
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
        // due copie del nodo: la nostra tiene ancora la cartella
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
    let rec = Node::create(dir.path(), "casa", "pc", None).unwrap();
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
    assert_eq!(g.unwrap(), "casa");
    assert_eq!(c, seen);
    let node = Node::start_with(store, net.clone()).await.unwrap();
    Pc { dir, net, node }
}
/// Un servizio locale che ripete cio' che riceve.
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
        s.write_all(b"ciao").await?;
        s.flush().await?;
        let mut b = [0; 4];
        s.read_exact(&mut b).await?;
        Ok::<_, std::io::Error>(b == *b"ciao")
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
    panic!("mai successo: {what}");
}
fn version(p: &Pc) -> (u64, usize) {
    let r = p.node.roster();
    (r.version, r.devices.len())
}

#[tokio::test]
async fn invite_expose_connect() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let b = join(&hub, &a.node, "portatile").await;
    let port = echo().await;
    // non esposta: rifiutata
    assert!(
        b.node
            .open("pc", port)
            .await
            .err()
            .unwrap()
            .to_string()
            .contains("non è aperta")
    );
    a.node.expose(port).unwrap();
    let mut s = b.node.open("pc", port).await.unwrap();
    assert!(works(&mut s).await);
    // porta locale: la stessa e' occupata dal servizio, quindi se ne sceglie un'altra
    let f = b.node.connect("pc", port, None).await.unwrap();
    assert_ne!(f.local, port);
    let mut tcp = local::connect(f.local).await.unwrap();
    assert!(works(&mut tcp).await);
    assert_eq!(b.node.connect("pc", port, None).await.unwrap(), f);
    // togliere l'esposizione chiude anche i canali aperti
    a.node.unexpose(port).unwrap();
    assert!(!works(&mut s).await);
    assert!(b.node.open("pc", port).await.is_err());
    b.node.disconnect("pc", port).unwrap();
    eventually("porta locale chiusa", || {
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
    // rifiutato dal proprietario
    let store = open(d1.path()).await;
    let (_, g) = tokio::join!(
        async { inv.wait().await.unwrap().refuse().await },
        Node::join_with(&store, n1.clone(), &secret, "b", |_| {})
    );
    assert!(g.is_err());
    assert_eq!(version(&a), (1, 1));
    assert!(
        load_network(&store).is_err(),
        "chi e' rifiutato non riceve nulla"
    );
    // lo stesso codice non serve piu'
    assert!(
        n1.connect(&secret.onion().onion(), &secret.discovery())
            .await
            .is_err()
    );
    let b = join(&hub, &a.node, "b").await;
    assert!(b.node.invite(None).await.is_err());
    assert!(b.node.remove("pc", None).await.is_err());
    // nome gia' usato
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
    eventually("b conosce x", || version(&b) == (3, 3)).await;
    let port = echo().await;
    a.node.expose(port).unwrap();
    b.node.expose(port).unwrap();
    let (mut to_a, mut to_b) = (
        x.node.open("pc", port).await.unwrap(),
        x.node.open("b", port).await.unwrap(),
    );
    assert!(works(&mut to_a).await && works(&mut to_b).await);
    // e un canale nell'altro verso
    x.node.expose(port).unwrap();
    let mut from_b = b.node.open("x", port).await.unwrap();
    assert!(works(&mut from_b).await);

    let t = Instant::now();
    a.node.remove("x", None).await.unwrap();
    let mut buf = [0; 1];
    assert!(!matches!(
        timeout(Duration::from_secs(2), to_a.read(&mut buf))
            .await
            .expect("ancora aperto"),
        Ok(1..)
    ));
    assert!(!matches!(
        timeout(Duration::from_secs(5), to_b.read(&mut buf))
            .await
            .expect("ancora aperto su b"),
        Ok(1..)
    ));
    assert!(!matches!(
        timeout(Duration::from_secs(5), from_b.read(&mut buf))
            .await
            .expect("ancora aperto da b"),
        Ok(1..)
    ));
    assert!(t.elapsed() < Duration::from_secs(5));
    assert_eq!(version(&b), (4, 2));
    assert!(x.node.open("pc", port).await.is_err());
    assert!(x.node.open("b", port).await.is_err());
    // b continua a funzionare
    assert!(works(&mut b.node.open("pc", port).await.unwrap()).await);
}

#[tokio::test]
async fn a_device_that_was_off_learns_before_opening() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let mut b = join(&hub, &a.node, "b").await;
    let x = join(&hub, &a.node, "x").await;
    eventually("b conosce x", || version(&b) == (3, 3)).await;
    let port = echo().await;
    b.node.expose(port).unwrap();
    b.net.online.send_replace(false);
    b.node.clone().shutdown().await;
    a.node.remove("x", None).await.unwrap();
    b.net.online.send_replace(true);
    b.restart().await;
    // x ci prova subito, mentre b ha ancora il vecchio elenco su disco
    assert!(x.node.open("b", port).await.is_err());
    eventually("b aggiornato", || version(&b) == (4, 2)).await;
    assert_eq!(
        b.node.status().exposed[0].port,
        port,
        "le impostazioni restano"
    );
}

#[tokio::test]
async fn devices_pass_the_list_on_without_the_owner() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let b = join(&hub, &a.node, "b").await;
    let mut c = join(&hub, &a.node, "c").await;
    let _x = join(&hub, &a.node, "x").await;
    eventually("tutti", || version(&b).0 == 4 && version(&c).0 == 4).await;
    c.net.online.send_replace(false);
    c.node.clone().shutdown().await;
    a.node.remove("x", None).await.unwrap();
    eventually("b aggiornato", || version(&b).0 == 5).await;
    a.net.online.send_replace(false);
    a.node.clone().shutdown().await; // proprietario spento
    c.net.online.send_replace(true);
    c.restart().await;
    eventually("c aggiornato da b", || version(&c) == (5, 3)).await;
}

#[tokio::test]
async fn old_lists_are_ignored() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let b = join(&hub, &a.node, "b").await;
    let (id, old) = (a.node.0.me, b.node.news());
    let _c = join(&hub, &a.node, "c").await;
    eventually("b aggiornato", || version(&b).0 == 3).await;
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
    eventually("b aggiornato", || version(&b).0 == 3).await;
    b.node.clone().shutdown().await;
    let old = std::mem::replace(&mut b.node, a.node.clone());
    drop(old);
    drop(open(b.dir.path()).await);
    assert!(Node::recover(b.dir.path(), "aaaaa-bbbbb", None).is_err());
    Node::recover(b.dir.path(), &recovery, None).unwrap();
    b.node = Node::start_with(open(b.dir.path()).await, b.net.clone())
        .await
        .unwrap();
    eventually("nuovo proprietario ovunque", || {
        [&a, &c].iter().all(|p| p.node.roster().epoch == 1)
    })
    .await;
    assert!(
        a.node.invite(None).await.is_err(),
        "il vecchio proprietario non comanda piu'"
    );
    b.node.remove("pc", None).await.unwrap();
    eventually("c aggiornato", || version(&c).1 == 2).await;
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
    // finche' nessuno legge, il file grosso e' fermo: i messaggi passano lo stesso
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
    eventually("scambio iniziale", || {
        lock(&a.node.0.acked).len() == 1 && lock(&b.node.0.acked).len() == 1
    })
    .await;
    for l in lock(&b.node.0.links).drain(..) {
        l.close()
    }
    eventually("chiuso", || a.node.live(&b.node.0.me).is_none()).await;
    // la chiamata di b resta appesa: qualcuno tiene occupata la linea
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
/// Quale indirizzo di `other` conosce `p`.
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
    eventually("tutti si conoscono", || {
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
    eventually("indirizzi nuovi, noti a tutti, vecchi spenti", || {
        let all = [&a, &b, &c];
        all.iter().zip(&before).all(|(p, old)| {
            onion(p) != *old
                && listening(p) == 1
                && all.iter().all(|q| knows(q, p) == Some(onion(p)))
        })
    })
    .await;
    // chi resta non se ne accorge
    assert!(works(&mut open_before).await);
    assert!(works(&mut c.node.open("b", port).await.unwrap()).await);
    // l'escluso conosce solo indirizzi spenti, anche con la sua chiave Tor
    let known: Vec<_> = lock(&x.node.0.book)
        .values()
        .map(|a| a.onion.clone())
        .collect();
    for (p, old) in [&a, &b, &c].iter().zip(&before) {
        assert!(known.contains(old) && !known.contains(&onion(p)));
        assert!(x.net.connect(old, &x.node.0.keys.discovery).await.is_err());
    }
    // un nuovo ingresso non fa cambiare indirizzo; un riavvio nemmeno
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
    eventually("b conosce x", || version(&b) == (3, 3)).await;
    b.net.online.send_replace(false);
    b.node.clone().shutdown().await;
    a.node.remove("x", None).await.unwrap();
    // con b spento il vecchio indirizzo resta, ma non per sempre
    sleep(Duration::from_millis(300)).await;
    assert_eq!(listening(&a), 2);
    let mut late = serde_json::to_value(&*lock(&a.node.0.mine)).unwrap();
    late["old"][0]["until"] = 0.into();
    *lock(&a.node.0.mine) = serde_json::from_value(late).unwrap();
    a.node.tidy_addresses().unwrap();
    assert_eq!(listening(&a), 1);
    a.restart().await;
    // b torna conoscendo solo indirizzi spenti: lo richiama a
    b.net.online.send_replace(true);
    b.restart().await;
    eventually("b ritrovato e con indirizzo nuovo", || {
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
    eventually("tutti", || {
        lock(&a.node.0.book).len() == 3 && lock(&c.node.0.book).len() == 3
    })
    .await;
    let (id_b, id_c, right) = (b.node.0.me, c.node.0.me, onion(&b));
    // c firma con la propria chiave un indirizzo «di b», con un numero piu' alto
    let fake = Mine::new((9, 9))
        .after(50)
        .signed(&c.node.0.keys.sign)
        .unwrap();
    let mut n = a.node.news();
    n.addresses.insert(id_b, fake.signed);
    a.node.offer(&id_c, n).await.unwrap();
    assert_eq!(knows(&a, &b), Some(right));
    // un numero gia' visto non torna indietro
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
    assert!(to(&[]).is_err() && to(&["nessuno"]).is_err() && to(&["pc"]).is_err());
    assert!(a.node.status().exposed.is_empty());
    to(&["b"]).unwrap();
    let mut s = b.node.open("pc", port).await.unwrap();
    assert!(works(&mut s).await);
    let no = c.node.open("pc", port).await.err().unwrap().to_string();
    assert!(no.contains("non è aperta"), "{no}");
    assert_eq!(a.node.status().exposed[0].only, Some(vec!["b".to_owned()]));
    // cambiare i permessi vale anche per i canali gia' aperti
    to(&["c"]).unwrap();
    assert!(!works(&mut s).await);
    assert!(b.node.open("pc", port).await.is_err());
    assert!(works(&mut c.node.open("pc", port).await.unwrap()).await);
    // tolto l'unico autorizzato, il servizio si chiude: non passa a tutti,
    // e nemmeno a un dispositivo nuovo con lo stesso nome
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
    let right = Some("cavallo giallo");
    Node::set_password(a.dir.path(), None, right).unwrap();
    assert!(Node::set_password(a.dir.path(), Some("altra password"), None).is_err());
    assert!(Node::set_password(b.dir.path(), None, right).is_err());
    a.node = Node::start_with(open(a.dir.path()).await, a.net.clone())
        .await
        .unwrap();
    // senza password la rete funziona, ma non si cambia chi c'e'
    let port = echo().await;
    a.node.expose(port).unwrap();
    assert!(works(&mut b.node.open("pc", port).await.unwrap()).await);
    let asks = |r: Result<()>| matches!(r, Err(Error::PasswordNeeded));
    assert!(asks(a.node.invite(None).await.map(drop)));
    assert!(asks(a.node.remove("b", None).await));
    assert!(a.node.remove("b", Some("cavallo gialla")).await.is_err());
    assert_eq!(version(&a), (2, 2));
    a.node.invite(right).await.unwrap();
    a.node.remove("b", right).await.unwrap();
    assert_eq!(version(&a), (3, 1));
}
