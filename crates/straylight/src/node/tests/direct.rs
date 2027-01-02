//! Without Tor, when both allow it.
use super::*;

/// Two devices, a service on the first, and who allows whom.
async fn two(pc_allows: bool, laptop_allows: bool) -> (Pc, Pc, u16) {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let b = join(&hub, &a.node, "laptop").await;
    let port = echo().await;
    a.node.expose(port).unwrap();
    if pc_allows {
        a.node.allow_direct(&["laptop".into()]).unwrap();
    }
    if laptop_allows {
        b.node.allow_direct(&["pc".into()]).unwrap();
    }
    (a, b, port)
}
fn is_direct(p: &Pc, other: &str) -> bool {
    let s = p.node.status();
    s.devices.iter().any(|d| d.name == other && d.direct)
}
/// Sends this much through the echo service and checks that it comes back the same.
async fn echoes(s: &mut Stream, size: usize) -> bool {
    let data: Vec<u8> = (0..size).map(|i| (i / 7 % 251) as u8).collect();
    let (mut r, mut w) = tokio::io::split(s);
    let (sent, mut got) = (data.clone(), vec![0; size]);
    let both = async {
        tokio::join!(
            async {
                w.write_all(&sent).await?;
                w.flush().await
            },
            r.read_exact(&mut got)
        )
    };
    let both = timeout(Duration::from_secs(60), both).await;
    let (x, y) = both.expect("too slow: it says nothing about the bytes");
    x.expect("sending");
    y.expect("receiving");
    got == data
}

#[tokio::test]
async fn direct_when_both_allow_it() {
    let (a, b, port) = two(false, false).await;
    // a long transfer starts over a slow Tor, and moves without losing a byte
    a.net.pace.store(2000, Relaxed);
    b.net.pace.store(2000, Relaxed);
    let mut s = b.node.open("pc", port).await.unwrap();
    a.node.allow_direct(&["laptop".into()]).unwrap();
    b.node.allow_direct(&["pc".into()]).unwrap();
    // how long the agreement waits behind the file varies: go on until it is there
    let moving = async {
        while !(is_direct(&b, "pc") && is_direct(&a, "laptop")) {
            assert!(echoes(&mut s, 2_000_000).await, "bytes lost while moving");
        }
    };
    timeout(Duration::from_secs(60), moving).await.unwrap();
    assert!(echoes(&mut s, 4_000_000).await, "bytes lost after moving");
    let id = a.node.0.me;
    let d = b.node.direct(&id).unwrap();
    assert!(d.carried() > 1_000_000, "the transfer did not move");
    assert_eq!(b.node.status().path, "Tor and direct");
    // both asking at the same moment is fine too
    b.node.expose(port).unwrap();
    d.close();
    let (x, y) = tokio::join!(a.node.open("laptop", port), b.node.open("pc", port));
    let (_x, _y) = (x.unwrap(), y.unwrap());
    eventually("direct again", || {
        is_direct(&b, "pc") && is_direct(&a, "laptop")
    })
    .await;
}
#[tokio::test]
async fn never_direct_if_only_one_allows_it() {
    for (pc, laptop) in [(true, false), (false, true), (false, false)] {
        let (a, b, port) = two(pc, laptop).await;
        let mut s = b.node.open("pc", port).await.unwrap();
        assert!(echoes(&mut s, 300_000).await);
        sleep(Duration::from_millis(1500)).await;
        assert!(!is_direct(&a, "laptop") && !is_direct(&b, "pc"));
        // not even an address, whatever the other one asks
        let (me, other) = if pc { (&a, &b) } else { (&b, &a) };
        let r = me.node.ask(&other.node.0.me, &Request::Direct).await;
        assert!(matches!(r, Ok((_, Reply::Denied(_)))));
    }
}
#[tokio::test]
async fn says_how_it_is_going_and_tries_at_once() {
    let (a, b, _) = two(false, false).await;
    let state = |p: &Pc, other: &str| {
        let s = p.node.status();
        let mut d = s.devices.iter().filter(|d| d.name == other);
        d.next().unwrap().direct_state
    };
    assert_eq!(state(&b, "pc"), DirectState::Off);
    // nothing in use: allowing it is enough to ask
    b.node.allow_direct(&["pc".into()]).unwrap();
    eventually("refused", || state(&b, "pc") == DirectState::Refused).await;
    assert_eq!(state(&a, "laptop"), DirectState::Off);
    // a long wait on the laptop does not matter: now it is the pc that asks
    let later = (Instant::now() + Duration::from_secs(600), 5);
    lock(&b.node.0.direct_tries).insert(a.node.0.me, later);
    a.node.allow_direct(&["laptop".into()]).unwrap();
    eventually("open", || {
        state(&b, "pc") == DirectState::Open && state(&a, "laptop") == DirectState::Open
    })
    .await;
    // what the person sees of the speed
    eventually("an answer was timed", || {
        let s = b.node.status();
        s.devices
            .iter()
            .any(|d| d.name == "pc" && d.delay_ms.is_some())
    })
    .await;
    let bytes = |p: &Pc| {
        let s = p.node.status();
        let d = s.devices.iter().find(|d| !d.this).unwrap();
        (d.received, d.sent)
    };
    let (before, port) = (bytes(&b), echo().await);
    a.node.expose(port).unwrap();
    let mut s = b.node.open("pc", port).await.unwrap();
    assert!(echoes(&mut s, 500_000).await);
    let after = bytes(&b);
    assert!(after.0 - before.0 >= 500_000 && after.1 - before.1 >= 500_000);
    b.node.allow_direct(&[]).unwrap();
    assert_eq!(state(&b, "pc"), DirectState::Off);
}
#[tokio::test]
async fn direct_drops_back_to_tor() {
    let (a, b, port) = two(true, true).await;
    let mut s = b.node.open("pc", port).await.unwrap();
    eventually("direct", || is_direct(&b, "pc")).await;
    assert!(works(&mut s).await);
    // the other one changes its mind: the stream goes on over Tor
    a.node.allow_direct(&[]).unwrap();
    assert!(works(&mut s).await);
    sleep(Duration::from_secs(1)).await;
    assert!(!is_direct(&b, "pc") && !is_direct(&a, "laptop"));
    assert!(works(&mut s).await);
}
#[tokio::test]
async fn removal_closes_direct_links_at_once() {
    let (a, b, port) = two(true, true).await;
    let mut s = b.node.open("pc", port).await.unwrap();
    eventually("direct", || is_direct(&b, "pc") && is_direct(&a, "laptop")).await;
    assert!(works(&mut s).await);
    let l = a.node.direct(&b.node.0.me).unwrap();
    a.node.remove("laptop", None).await.unwrap();
    assert!(!l.is_open());
    assert!(!works(&mut s).await);
    assert!(b.node.open("pc", port).await.is_err());
}
#[tokio::test]
async fn without_tor_nothing_stays_direct() {
    let (a, b, port) = two(true, true).await;
    let _s = b.node.open("pc", port).await.unwrap();
    eventually("direct", || is_direct(&b, "pc") && is_direct(&a, "laptop")).await;
    for p in [&a, &b] {
        p.net.online.send_replace(false);
        p.net.hole.send_replace(());
    }
    eventually("closed", || {
        !is_direct(&b, "pc") && !is_direct(&a, "laptop")
    })
    .await;
    sleep(Duration::from_secs(1)).await;
    assert!(!is_direct(&b, "pc") && !is_direct(&a, "laptop"));
}
#[tokio::test]
async fn calls_that_cross_leave_a_link() {
    let (a, b, port) = two(false, false).await;
    b.node.expose(port).unwrap();
    for _ in 0..20 {
        for p in [&a, &b] {
            lock(&p.node.0.links).iter().for_each(|l| l.close());
        }
        let (x, y) = tokio::join!(a.node.open("laptop", port), b.node.open("pc", port));
        assert!(x.is_ok() && y.is_ok());
    }
}
