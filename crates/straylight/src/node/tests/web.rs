//! Pages by name.
use super::*;

/// A web page that says its name and the address it was asked for.
#[allow(clippy::disallowed_methods)]
async fn site(says: &'static str) -> u16 {
    let l = local::listen(0).await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let head = names::read_head(&mut s).await.unwrap_or_default();
            let b = format!("{says} for {}", names::host(&head).unwrap_or_default());
            let a = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
                b.len()
            );
            let _ = s.write_all(a.as_bytes()).await;
        }
    });
    port
}
async fn ask(s: &mut (impl AsyncRead + AsyncWrite + Unpin), host: &str) -> String {
    ask_for(s, host, 5).await
}
async fn ask_for(s: &mut (impl AsyncRead + AsyncWrite + Unpin), host: &str, secs: u64) -> String {
    let q = format!("GET /a?b HTTP/1.1\r\nHost: {host}\r\n\r\n");
    s.write_all(q.as_bytes()).await.unwrap();
    s.flush().await.unwrap();
    let mut a = vec![];
    let r = timeout(Duration::from_secs(secs), s.read_to_end(&mut a)).await;
    let _ = r.expect("an answer, and then the end");
    String::from_utf8(a).unwrap()
}
async fn browse(port: u16, host: &str) -> String {
    ask(&mut local::connect(port).await.unwrap(), host).await
}

#[tokio::test]
async fn pages_answer_by_name() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let mut b = join(&hub, &a.node, "laptop").await;
    let (photos, notes) = (site("photos").await, site("notes").await);
    a.node.expose(photos).unwrap();
    a.node.expose(notes).unwrap();
    let f = b.node.connect("pc", photos, None).await.unwrap();
    b.node.connect("pc", notes, None).await.unwrap();
    assert_eq!(f.name, format!("pc-{photos}"));
    assert_eq!(b.node.status().address(&f, false), None); // the door is not open yet
    let door = b.node.serve_names().await.unwrap().http;
    b.node.name_service("pc", photos, "photos").unwrap();
    assert!(b.node.name_service("pc", notes, "photos").is_err());
    assert!(b.node.name_service("pc", 1, "x").is_err());
    assert!(b.node.name_service("pc", notes, "a.b").is_err());

    let page = browse(door, "photos.home.localhost").await;
    assert!(page.ends_with("photos for photos.home.localhost"), "{page}");
    let page = browse(door, &format!("pc-{notes}.home.localhost:{door}")).await;
    assert!(page.contains("notes for pc-"), "{page}");
    let s = b.node.status();
    let f = s.forwards.iter().find(|f| f.name == "photos").unwrap();
    let web = format!("http://photos.home.localhost:{door}");
    assert_eq!(s.address(f, false), Some(web.clone()));
    // the list, a name that does not exist, and somebody else's name pointed at us
    assert!(browse(door, "home.localhost").await.contains(&web));
    let page = browse(door, "nothing.home.localhost").await;
    assert!(page.starts_with("HTTP/1.1 404"), "{page}");
    for evil in ["evil.com", "photos.evil.com", "127.0.0.1", "localhost"] {
        let page = browse(door, evil).await;
        assert!(page.starts_with("HTTP/1.1 421"), "{evil}: {page}");
        assert!(!page.contains("photos"), "{evil}: {page}");
    }
    // same name and same port after a restart
    b.restart().await;
    assert_eq!(b.node.serve_names().await.unwrap().http, door);
    let page = browse(door, "photos.home.localhost").await;
    assert!(page.ends_with("photos for photos.home.localhost"), "{page}");
    // taken back by its owner: a page that explains, not a silent end
    a.node.unexpose(photos).unwrap();
    let page = browse(door, "photos.home.localhost").await;
    assert!(page.starts_with("HTTP/1.1 502"), "{page}");
    assert!(page.contains("is not open to this device"), "{page}");
}

#[tokio::test]
#[allow(clippy::disallowed_methods)]
async fn a_domain_with_its_certificate() {
    use tokio_util::compat::{FuturesAsyncReadCompatExt, TokioAsyncReadCompatExt};
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let b = join(&hub, &a.node, "laptop").await;
    let photos = site("photos").await;
    a.node.expose(photos).unwrap();
    b.node.connect("pc", photos, None).await.unwrap();
    b.node.name_service("pc", photos, "photos").unwrap();
    assert!(b.node.set_domain(Some("example")).await.is_err());
    let set = b.node.set_domain(Some("home.internal")).await.unwrap();
    let (pem, script) = set.unwrap();
    let again = b.node.set_domain(Some("home.internal")).await.unwrap();
    assert_eq!(again.unwrap().0, pem, "same domain, same certificate");
    let n = b.node.status().names.unwrap();
    assert!(script.contains(&format!("dport 443 redirect to :{}", n.https)));

    let https = async |name: &'static str| {
        let tcp = local::connect(n.https).await.unwrap().compat();
        let who = name.try_into().unwrap();
        let tls = names::browser(&pem).connect(who, tcp).await?;
        Ok::<_, std::io::Error>(ask(&mut tls.compat(), name).await)
    };
    let page = https("photos.home.internal").await.unwrap();
    assert!(page.ends_with("photos for photos.home.internal"), "{page}");
    assert!(https("photos.example.com").await.is_err());
    // without the padlock: sent to the address that has it
    let page = browse(n.http, "photos.home.internal").await;
    let to = "Location: https://photos.home.internal/a?b\r\n";
    assert!(
        page.starts_with("HTTP/1.1 308") && page.contains(to),
        "{page}"
    );
    // the DNS, for real
    let u = tokio::net::UdpSocket::bind(("127.0.0.1", 0)).await.unwrap();
    let q = b"\x01\x02\x01\0\0\x01\0\0\0\0\0\0\x06photos\x04home\x08internal\0\0\x01\0\x01";
    u.send_to(q, ("127.0.0.1", n.dns)).await.unwrap();
    let mut r = [0; 512];
    let got = timeout(Duration::from_secs(5), u.recv(&mut r)).await;
    assert!(r[..got.unwrap().unwrap()].ends_with(&names::HERE.octets()));

    // the key is readable by the user only, and goes away with the domain
    let key = b.dir.path().join(WEB);
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(&key).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert!(b.node.set_domain(None).await.unwrap().is_none());
    assert!(!key.exists());
    assert_eq!(b.node.status().names.unwrap().https, 0);
    let page = browse(n.http, "photos.home.localhost").await;
    assert!(page.contains("photos for"), "{page}");
}

#[tokio::test]
async fn a_browser_is_told_to_wait() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let b = join(&hub, &a.node, "laptop").await;
    let photos = site("photos").await;
    a.node.expose(photos).unwrap();
    b.node.connect("pc", photos, None).await.unwrap();
    b.node.name_service("pc", photos, "photos").unwrap();
    let door = b.node.serve_names().await.unwrap().http;
    // from now on nobody gets through Tor
    let slow = |n| {
        for p in [&a, &b] {
            p.net.lost.store(n, std::sync::atomic::Ordering::Relaxed);
        }
    };
    slow(1_000_000);
    for l in lock(&b.node.0.links).drain(..) {
        l.close()
    }
    let gone = || a.node.live(&b.node.0.me).is_none() && b.node.live(&a.node.0.me).is_none();
    eventually("closed", gone).await;
    let visit = "photos.home.localhost\r\nAccept: text/html,*/*";
    let page = ask_for(&mut local::connect(door).await.unwrap(), visit, 20).await;
    assert!(page.starts_with("HTTP/1.1 503"), "{page}");
    assert!(page.contains("\r\nRefresh: 2\r\n"), "{page}");
    slow(0);
    for _ in 0..10 {
        let page = ask_for(&mut local::connect(door).await.unwrap(), visit, 20).await;
        if page.contains("photos for") {
            return;
        }
        assert!(page.starts_with("HTTP/1.1 503"), "{page}");
    }
    panic!("the page never came");
}

#[tokio::test]
async fn the_doors_keep_their_ports() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let ports = |n: Names| (n.http, n.https, n.dns);
    a.node.set_domain(Some("home.internal")).await.unwrap();
    let first = ports(a.node.status().names.unwrap());
    for _ in 0..20 {
        a.node.set_domain(Some("home.internal")).await.unwrap();
        assert_eq!(ports(a.node.status().names.unwrap()), first);
    }
    // somebody else has the port for a moment, as when we are started again too soon
    let mine = first.0;
    lock(&a.node.0.names).take();
    let mut other = None;
    for _ in 0..50 {
        other = local::listen(mine).await.ok();
        if other.is_some() {
            break;
        }
        sleep(Duration::from_millis(10)).await;
    }
    let other = other.unwrap();
    let (n, ()) = tokio::join!(a.node.serve_names(), async {
        sleep(Duration::from_millis(500)).await;
        drop(other);
    });
    assert_eq!(ports(n.unwrap()), first);
}
