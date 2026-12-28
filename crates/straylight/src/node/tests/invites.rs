//! Joining on a bad line.
use super::*;
use tokio::sync::oneshot;

/// The line goes silent while the two people compare the numbers.
#[tokio::test]
async fn an_invite_survives_a_broken_line() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    for (name, decide_first) in [("before", false), ("after", true)] {
        let inv = a.node.invite(None).await.unwrap();
        let secret = Secret::parse(&inv.code()).unwrap();
        let (dir, net) = (tmp(), FakeNet::new(&hub));
        let store = open(dir.path()).await;
        let steps = Mutex::new(Vec::new());
        let (n, g) = tokio::join!(
            async {
                let c = inv.wait().await.unwrap();
                eventually("number shown", || !lock(&steps).is_empty()).await;
                net.hole.send(()).unwrap();
                if !decide_first {
                    eventually("back", || lock(&steps).contains(&"back".into())).await;
                }
                let n = c.number().to_owned();
                c.accept().await.unwrap();
                n
            },
            Node::join_with(
                &store,
                net.clone(),
                &secret,
                name,
                |s| if s == Joining::Back {
                    lock(&steps).push("back".into())
                },
                |n| {
                    lock(&steps).push(n);
                    ready(true)
                }
            )
        );
        g.unwrap();
        // the same number, shown once
        assert_eq!(*lock(&steps), [n, "back".into()]);
        assert!(load_network(&store).is_ok());
    }
    assert_eq!(version(&a), (3, 3));
}
/// Two calls get no answer: the third gets through, and the invite has not lost a try.
#[tokio::test]
async fn joining_does_not_wait_for_a_stuck_call() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let inv = a.node.invite(None).await.unwrap();
    let secret = Secret::parse(&inv.code()).unwrap();
    let (dir, net) = (tmp(), FakeNet::new(&hub));
    net.stuck.store(2, Relaxed);
    let store = open(dir.path()).await;
    let start = Instant::now();
    let (_, g) = tokio::join!(
        async { inv.wait().await.unwrap().accept().await.unwrap() },
        Node::join_with(&store, net.clone(), &secret, "b", |_| {}, |_| ready(true))
    );
    g.unwrap();
    assert!(start.elapsed() < Duration::from_secs(10));
}
/// Two invites at once, two devices with the same name: the second one hears a clear no.
#[tokio::test]
async fn whoever_cannot_be_added_is_told() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let (one, two) = (
        a.node.invite(None).await.unwrap(),
        a.node.invite(None).await.unwrap(),
    );
    let guest = async |code: String| {
        let (dir, net) = (tmp(), FakeNet::new(&hub));
        let store = open(dir.path()).await;
        Node::join_with(
            &store,
            net,
            &Secret::parse(&code).unwrap(),
            "b",
            |_| {},
            |_| ready(true),
        )
        .await
    };
    let (c1, c2) = (one.code(), two.code());
    let start = Instant::now();
    let (first, second, ()) = tokio::join!(guest(c1), guest(c2), async {
        let (x, y) = tokio::join!(one.wait(), two.wait());
        x.unwrap().accept().await.unwrap();
        assert!(y.unwrap().accept().await.is_err());
    });
    assert_eq!(first.unwrap(), "home");
    let e = second.unwrap_err().to_string();
    assert!(e.contains("did not accept"), "{e}");
    assert!(start.elapsed() < invite::COME_BACK);
}
/// The new device gets the yes, but its thanks are lost.
#[tokio::test]
async fn the_owner_hears_of_a_late_confirmation() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let inv = a.node.invite(None).await.unwrap();
    let secret = Secret::parse(&inv.code()).unwrap();
    let (dir, net) = (tmp(), FakeNet::new(&hub));
    let store = open(dir.path()).await;
    let (_, g) = tokio::join!(
        async {
            let c = inv.wait().await.unwrap();
            let cut = async {
                while !dir.path().join(ROSTER).exists() {
                    tokio::task::yield_now().await;
                }
                net.hole.send(()).unwrap();
            };
            tokio::join!(async { c.accept().await.unwrap() }, cut);
        },
        Node::join_with(&store, net.clone(), &secret, "b", |_| {}, |_| ready(true))
    );
    g.unwrap();
}
/// Whoever comes back must be the same device, with the same key.
#[tokio::test]
async fn nobody_else_takes_the_place_of_a_candidate() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    let inv = a.node.invite(None).await.unwrap();
    let secret = Secret::parse(&inv.code()).unwrap();
    let (d1, d2, net) = (tmp(), tmp(), FakeNet::new(&hub));
    let (s1, s2) = (open(d1.path()).await, open(d2.path()).await);
    let thief = FakeNet::new(&hub);
    let (_, g) = tokio::join!(
        async {
            let c = inv.wait().await.unwrap();
            assert_eq!(c.name(), "b");
            net.hole.send(()).unwrap();
            let steal = Node::join_with(
                &s2,
                thief,
                &secret,
                "b",
                |_| {},
                |_| -> std::future::Ready<bool> { panic!("the thief got a number") },
            );
            let _ = timeout(Duration::from_millis(1500), steal).await;
            c.accept().await.unwrap();
        },
        Node::join_with(&s1, net.clone(), &secret, "b", |_| {}, |_| ready(true))
    );
    g.unwrap();
    assert!(load_network(&s2).is_err());
    let n = load_network(&s1).unwrap();
    assert_eq!(
        a.node.roster().named("b").unwrap().id.0,
        n.keys.device.x25519_public().0
    );
}
/// The code was stolen, and the thief answers in the owner's place. Accepting at once must not be
/// enough: the person has to compare the numbers first.
#[tokio::test]
async fn nothing_is_saved_before_the_new_device_says_yes() {
    let hub = Hub::default();
    let (a, _) = owner(&hub).await;
    for answer in [false, true] {
        let inv = a.node.invite(None).await.unwrap();
        let secret = Secret::parse(&inv.code()).unwrap();
        let (dir, net) = (tmp(), FakeNet::new(&hub));
        let store = open(dir.path()).await;
        let (say, said) = oneshot::channel();
        let mut said = Some(said);
        let before = a.node.roster().devices.len();
        let (_, g) = tokio::join!(
            async {
                let c = inv.wait().await.unwrap();
                let person = async {
                    let accepted = || a.node.roster().devices.len() > before;
                    eventually("accepted", accepted).await;
                    sleep(Duration::from_millis(500)).await;
                    assert!(load_network(&store).is_err(), "nobody said yes yet");
                    say.send(answer).unwrap();
                };
                tokio::join!(c.accept(), person)
            },
            Node::join_with(
                &store,
                net,
                &secret,
                if answer { "yes" } else { "no" },
                |_| {},
                |_| {
                    let said = said.take().unwrap();
                    async move { said.await.unwrap() }
                }
            )
        );
        assert_eq!(g.is_ok(), answer);
        assert_eq!(load_network(&store).is_ok(), answer);
    }
}
/// A yes is worth only for the number it was given to.
#[tokio::test]
async fn a_new_number_is_asked_again() {
    let (number, numbers) = watch::channel(Some("1".to_owned()));
    let (agreed, mut agreement) = watch::channel(None);
    let asked = Mutex::new(vec![]);
    let asking = super::super::join::ask_until_no(numbers, agreed, |n| {
        lock(&asked).push(n.clone());
        async move {
            match n.as_str() {
                "1" => true,
                "2" => std::future::pending().await,
                _ => false,
            }
        }
    });
    let person = async {
        agreement
            .wait_for(|a| a.as_deref() == Some("1"))
            .await
            .unwrap();
        for n in ["2", "3"] {
            number.send_replace(Some(n.into()));
            eventually("asked", || lock(&asked).last().is_some_and(|x| x == n)).await;
        }
        std::future::pending::<()>().await
    };
    tokio::select! { () = asking => {}, () = person => {} }
    assert_eq!(*lock(&asked), ["1", "2", "3"]);
    assert_eq!(agreement.borrow().as_deref(), Some("1"));
}
