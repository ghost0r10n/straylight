//! Broken, silent and slow paths; several paths at once.
use super::*;

/// Sends numbered bytes through an echo and does something halfway.
async fn halfway(b: &Pc, port: u16, what: impl AsyncFnOnce()) -> std::io::Result<bool> {
    transfer(b, port, 6_000_000, what).await
}
async fn transfer(b: &Pc, port: u16, n: u32, what: impl AsyncFnOnce()) -> std::io::Result<bool> {
    let (mut r, mut w) = tokio::io::split(b.node.open("pc", port).await.unwrap());
    let data: Vec<u8> = (0..n).map(|i| (i % 251) as u8).collect();
    let sent = data.clone();
    let up = tokio::spawn(async move {
        w.write_all(&sent).await?;
        w.shutdown().await
    });
    let mut got = vec![0; n as usize / 3];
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
async fn calls_without_an_answer_are_helped_by_another() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let b = join(&hub, &a.node, "b").await;
    let port = echo().await;
    a.node.expose(port).unwrap();
    works(&mut b.node.open("pc", port).await.unwrap()).await;
    // only b can call, and its first two calls are lost
    a.net.online.send_replace(false);
    b.net.stuck.store(2, std::sync::atomic::Ordering::Relaxed);
    drop_links(&a);
    drop_links(&b);
    let s = timeout(Duration::from_secs(5), b.node.open("pc", port)).await;
    assert!(works(&mut s.expect("stuck").unwrap()).await);
    assert_eq!(b.net.stuck.load(std::sync::atomic::Ordering::Relaxed), 0);
}

#[tokio::test]
async fn trouble_with_our_own_tor_is_waited_out() {
    use std::sync::atomic::Ordering::Relaxed;
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let b = join(&hub, &a.node, "b").await;
    let port = echo().await;
    a.node.expose(port).unwrap();
    works(&mut b.node.open("pc", port).await.unwrap()).await;
    a.net.online.send_replace(false);
    b.net.lost.store(5, Relaxed);
    drop_links(&a);
    drop_links(&b);
    let mut s = b.node.open("pc", port).await.unwrap();
    assert!(works(&mut s).await);
    assert_eq!(b.net.lost.load(Relaxed), 0);
    // the other device is off: that is said right away
    b.net.online.send_replace(false);
    drop_links(&a);
    drop_links(&b);
    let r = timeout(Duration::from_secs(1), b.node.open("pc", port)).await;
    assert!(r.expect("waited for nothing").is_err());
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
        p.node.set_paths(4);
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
async fn one_path_unless_both_ask_for_more() {
    let (a, b, port) = slow_pair().await;
    let id = a.node.0.me;
    let opened = || lock(&b.node.0.opened).get(&id).map_or(0, Vec::len);
    let small = async || transfer(&b, port, 1_500_000, async || {}).await.unwrap();
    b.node.set_paths(1);
    assert!(small().await);
    assert_eq!(opened(), 0);
    // refused once: no more paths are wasted on it
    a.node.set_paths(1);
    b.node.set_paths(4);
    for _ in 0..3 {
        assert!(small().await);
    }
    assert_eq!((opened(), lanes(&b)), (3, 0));
    // the other changes its mind and connects again
    a.node.set_paths(4);
    drop_links(&a);
    drop_links(&b);
    let r = halfway(&b, port, async || assert_eq!(lanes(&b), 3));
    assert!(r.await.unwrap());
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

// ---------- direct connections: real UDP, on 127.0.0.1 only ----------

/// A registered device cannot fill our memory with links. The new one always gets in.
#[tokio::test]
async fn links_from_one_device_have_a_limit() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let b = join(&hub, &a.node, "b").await;
    let mut kept = vec![];
    for _ in 0..3 * MAX_LINKS {
        let io = b.node.call(&a.node.0.me).await.unwrap();
        kept.push(Link::new(
            io,
            a.node.0.me,
            true,
            false,
            false,
            Arc::default(),
        ));
    }
    let open = || {
        let links = lock(&a.node.0.links);
        links.iter().filter(|l| l.is_open() && !l.dialed).count()
    };
    eventually("old links closed", || open() <= MAX_LINKS).await;
    let (last, _) = kept.last().unwrap();
    let (_, r) = b.node.ask_on(last, &Request::Ping).await.unwrap();
    assert!(matches!(r, Reply::Ok));
}
