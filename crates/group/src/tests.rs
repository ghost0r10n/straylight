use super::*;
use crate::{Book, talk::talk};
use std::sync::Arc;
use tempfile::TempDir;
use tokio::task::JoinHandle;

struct Pc {
    name: &'static str,
    pen: Pen,
    dir: TempDir,
    book: Arc<Book>,
}
impl Pc {
    fn new(name: &'static str) -> Self {
        let (pen, dir) = (Pen::generate(), TempDir::new().unwrap());
        let book = open(&dir, &pen).unwrap();
        Self {
            name,
            pen,
            dir,
            book,
        }
    }
    fn file(&self) -> std::path::PathBuf {
        self.dir.path().join("n")
    }
    /// Switched off and on again.
    fn restart(&mut self) {
        self.book = open(&self.dir, &self.pen).unwrap();
    }
    fn say(&self, text: &str) {
        self.book.change(|b| b.say("chat", text)).unwrap();
    }
    fn reads(&self) -> Vec<String> {
        let m = self.book.lock().messages();
        m.into_iter().map(|m| m.text).collect()
    }
    fn key(&self) -> Key {
        self.pen.key()
    }
    fn cheats(&self) -> Vec<Key> {
        self.book.lock().proofs().map(|(k, _)| *k).collect()
    }
}
fn open(dir: &TempDir, pen: &Pen) -> Result<Arc<Book>> {
    let n = Notebook::open(&dir.path().join("n"), "net", pen.clone())?;
    Ok(Arc::new(Book::new(n, pen)))
}
/// These are on the network's list; the first one is the owner.
fn list(all: &[&Pc]) {
    for me in all {
        tell(me, all);
    }
}
fn tell(me: &Pc, all: &[&Pc]) {
    let devices = all.iter().enumerate().map(|(i, p)| Device {
        id: p.key(),
        name: p.name.into(),
        sign: p.key(),
        owner: i == 0,
        this: p.key() == me.key(),
    });
    let devices = devices.collect();
    me.book.change(|b| b.set_present(devices)).unwrap();
}
fn line(a: &Pc, b: &Pc) -> [JoinHandle<Result<()>>; 2] {
    let (x, y) = tokio::io::duplex(1000);
    let (ba, bb, ka, kb) = (a.book.clone(), b.book.clone(), a.key(), b.key());
    [
        tokio::spawn(async move { talk(&ba, &kb, x).await }),
        tokio::spawn(async move { talk(&bb, &ka, y).await }),
    ]
}
/// They are on together until they have nothing more to say.
async fn meet(a: &Pc, b: &Pc) {
    let l = line(a, b);
    let mut calm = 0;
    let mut before = (0, 0);
    while calm < 10 {
        tokio::time::sleep(Duration::from_millis(20)).await;
        let now = (a.book.lock().version, b.book.lock().version);
        let settled = a.book.lock().is_settled() && b.book.lock().is_settled();
        calm = if now == before && settled {
            calm + 1
        } else {
            0
        };
        before = now;
    }
    l.iter().for_each(JoinHandle::abort);
}
/// Owner, anna and bruno, who already know each other.
async fn three() -> (Pc, Pc, Pc) {
    let (o, a, b) = (Pc::new("owner"), Pc::new("anna"), Pc::new("bruno"));
    list(&[&o, &a, &b]);
    meet(&o, &a).await;
    meet(&o, &b).await;
    meet(&a, &b).await;
    (o, a, b)
}

#[tokio::test]
async fn a_message_arrives_through_someone_else() {
    let (o, mut a, b) = three().await;
    a.say("ciao");
    meet(&a, &o).await;
    a.restart(); // it is off from here on
    meet(&o, &b).await;
    assert_eq!(b.reads(), ["ciao"]);
    assert_eq!(b.book.lock().messages()[0].from, "anna");
}

#[tokio::test]
async fn it_goes_on_without_the_owner() {
    let (_o, a, b) = three().await;
    a.say("one");
    meet(&a, &b).await;
    b.say("two");
    meet(&a, &b).await;
    assert_eq!(a.reads(), ["one", "two"]);
    assert_eq!(b.reads(), ["one", "two"]);
}

#[tokio::test]
async fn new_pages_flow_while_the_line_is_open() {
    let (o, a, _b) = three().await;
    let l = line(&o, &a);
    for i in 0..50 {
        (if i % 2 == 0 { &o } else { &a }).say(&i.to_string());
    }
    let done = async {
        while o.reads().len() < 50 || a.reads().len() < 50 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), done)
        .await
        .unwrap();
    assert_eq!(o.reads(), a.reads());
    l.iter().for_each(JoinHandle::abort);
}

#[tokio::test]
async fn a_newcomer_reads_from_when_it_enters() {
    let (o, a, b) = three().await;
    a.say("before");
    o.say("before too");
    meet(&a, &o).await;
    let c = Pc::new("carla");
    list(&[&o, &a, &b, &c]);
    // somebody who does not know from where it may read gives it nothing
    meet_unsettled(&b, &c).await;
    assert!(c.reads().is_empty());
    meet(&o, &c).await;
    meet(&o, &a).await;
    a.say("after");
    meet(&a, &c).await;
    assert_eq!(c.reads(), ["after"]);
    c.say("hello");
    meet(&c, &b).await;
    meet(&c, &a).await;
    assert_eq!(a.reads().last().unwrap(), "hello");
    // nor do the raw pages on its disk hold anything from before
    let disk = std::fs::read_to_string(c.file()).unwrap();
    assert!(!disk.contains("before too") && disk.contains("after"));
}
async fn meet_unsettled(a: &Pc, b: &Pc) {
    let l = line(a, b);
    tokio::time::sleep(Duration::from_millis(800)).await;
    l.iter().for_each(JoinHandle::abort);
}

#[tokio::test]
async fn whoever_is_removed_gets_and_adds_nothing_more() {
    let (o, a, b) = three().await;
    b.say("good");
    meet(&o, &b).await;
    // bruno goes on writing after being removed, and still thinks it belongs
    for me in [&o, &a] {
        tell(me, &[&o, &a]);
    }
    a.say("secret");
    b.say("late");
    meet_unsettled(&a, &b).await;
    meet_unsettled(&o, &b).await;
    assert_eq!(b.reads(), ["good", "late"]);
    meet(&o, &a).await;
    assert_eq!(o.reads(), ["good", "secret"]);
    assert_eq!(a.reads(), ["good", "secret"]);
    let gone = a.book.lock().members();
    assert!(gone.contains(&(b.key(), true, false)));
    // and its late page is refused even if someone else brings it
    let late = b.book.lock().chains[&b.key()]
        .pages
        .last()
        .unwrap()
        .page
        .clone();
    let v = a.book.change(|n| n.receive(late)).unwrap();
    assert_eq!(v, Verdict::Refused("written after leaving"));
}

#[tokio::test]
async fn changed_and_forged_pages_are_refused() {
    let (o, a, b) = three().await;
    a.say("pay 10");
    let good = a.book.lock().chains[&a.key()]
        .pages
        .last()
        .unwrap()
        .page
        .clone();
    let mut p = good.clone();
    p.content = p.content.replace("10", "99");
    let v = b.book.change(|n| n.receive(p)).unwrap();
    assert_eq!(v, Verdict::Refused("the content was changed"));
    let mut p = good.clone();
    p.top.body = p.top.body.replace("\"number\":1", "\"number\":2");
    assert!(b.book.change(|n| n.receive(p)).is_err());
    // owner signs a page that says it comes from anna
    let mut p = good.clone();
    p.top = o.pen.sign(PURPOSE, p.top.body);
    assert!(b.book.change(|n| n.receive(p)).is_err());
    // a page of the same people in another network
    let mut p = good.clone();
    let body = p.top.body.replace("\"net\"", "\"other\"");
    p.top = a.pen.sign(PURPOSE, body);
    assert!(b.book.change(|n| n.receive(p)).is_err());
    // a stranger is not even considered
    let s = Pc::new("stranger");
    tell(&s, &[&s]);
    s.book.change(|n| n.meet(0)).unwrap();
    s.say("hi");
    let p = s.book.lock().chains[&s.key()].pages[0].page.clone();
    assert_eq!(b.book.change(|n| n.receive(p)).unwrap(), Verdict::NotYet);
    assert!(b.reads().is_empty() && b.cheats().is_empty());
    assert_eq!(b.book.change(|n| n.receive(good)).unwrap(), Verdict::New);
    assert_eq!(b.reads(), ["pay 10"]);
}

#[tokio::test]
async fn a_power_cut_loses_and_doubles_nothing() {
    let (_o, mut a, b) = three().await;
    a.say("first");
    let whole = std::fs::read(a.file()).unwrap();
    a.say("second");
    let after = std::fs::read(a.file()).unwrap();
    for cut in whole.len()..after.len() {
        std::fs::write(a.file(), &after[..cut]).unwrap();
        a.restart();
        assert_eq!(a.reads(), ["first"], "cut at {cut}");
        assert_eq!(std::fs::read(a.file()).unwrap(), whole);
    }
    std::fs::write(a.file(), &after).unwrap();
    a.restart();
    assert_eq!(a.reads(), ["first", "second"]);
    tell(&a, &[&_o, &a, &b]);
    // written after a restart: it waits, survives another one, and goes out once
    a.say("third");
    assert!(a.book.lock().messages()[2].waiting);
    a.restart();
    tell(&a, &[&_o, &a, &b]);
    meet(&a, &b).await;
    a.restart();
    assert_eq!(a.reads(), ["first", "second", "third"]);
    assert_eq!(b.reads(), ["first", "second", "third"]);
    // damage in the middle is not hidden
    let text = std::fs::read_to_string(a.file()).unwrap();
    std::fs::write(a.file(), text.replace("first", "fir5t")).unwrap();
    assert!(open(&a.dir, &a.pen).is_err());
}

/// The program is killed again and again while it writes: whatever it had confirmed is
/// there, once and in order.
#[test]
fn killed_while_writing() {
    use std::io::{BufRead, BufReader};
    const ME: &str = "notebook::tests::killed_while_writing";
    if let Ok(dir) = std::env::var("NOTEBOOK_KILL") {
        let mut n = Notebook::open(&Path::new(&dir).join("n"), "net", Pen::generate()).unwrap();
        for i in n.messages().len().. {
            n.say("chat", &i.to_string()).unwrap();
            println!("said {i}");
        }
    }
    let dir = TempDir::new().unwrap();
    let mut told = 0;
    for round in 0..15 {
        let mut c = std::process::Command::new(std::env::current_exe().unwrap())
            .args([ME, "--exact", "--nocapture"])
            .env("NOTEBOOK_KILL", dir.path())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut out = BufReader::new(c.stdout.take().unwrap());
        std::thread::sleep(Duration::from_millis(60 + round * 7));
        c.kill().unwrap();
        c.wait().unwrap();
        let mut line = String::new();
        while out.read_line(&mut line).unwrap() > 0 {
            if let Some(n) = line
                .trim()
                .split("said ")
                .nth(1)
                .and_then(|n| n.parse::<usize>().ok())
            {
                told = told.max(n + 1);
            }
            line.clear();
        }
        let n = Notebook::open(&dir.path().join("n"), "net", Pen::generate()).unwrap();
        let m = n.messages();
        assert!(m.len() >= told, "{} of {told}", m.len());
        assert!(m.iter().enumerate().all(|(i, m)| m.text == i.to_string()));
        told = m.len();
    }
    assert!(told > 15, "it wrote too little to say anything: {told}");
}

/// Two copies of anna's folder that go on separately.
fn twin(a: &Pc) -> Pc {
    let dir = TempDir::new().unwrap();
    std::fs::copy(a.file(), dir.path().join("n")).unwrap();
    let book = open(&dir, &a.pen).unwrap();
    book.lock().settled = true;
    Pc {
        name: a.name,
        pen: a.pen.clone(),
        dir,
        book,
    }
}

#[tokio::test]
async fn telling_different_stories_is_found_out() {
    let (o, a, b) = three().await;
    a.say("start");
    meet(&a, &o).await;
    meet(&a, &b).await;
    let two = twin(&a);
    tell(&two, &[&o, &a, &b]);
    a.say("I pay");
    two.say("you pay");
    meet_unsettled(&a, &o).await;
    meet_unsettled(&two, &b).await;
    assert!(o.cheats().is_empty() && b.cheats().is_empty());
    // the two who were told different things meet, and both know
    meet(&o, &b).await;
    assert_eq!(o.cheats(), [a.key()]);
    assert_eq!(b.cheats(), [a.key()]);
    let m = b.book.lock().messages();
    assert!(m.iter().all(|m| m.doubtful));
    // the proof reaches the others too, and stays after a restart
    let c = Pc::new("carla");
    list(&[&o, &a, &b, &c]);
    meet(&o, &c).await;
    assert_eq!(c.cheats(), [a.key()]);
    let again = open(&c.dir, &c.pen).unwrap();
    assert_eq!(again.lock().proofs().count(), 1);
    // the others go on
    b.say("so what");
    meet(&b, &o).await;
    assert_eq!(o.reads().last().unwrap(), "so what");
}

#[tokio::test]
async fn nobody_can_be_accused_without_reason() {
    let (o, a, b) = three().await;
    a.say("one");
    a.say("two");
    a.say("three");
    b.say("one");
    let top = |p: &Pc, i: usize| p.book.lock().chains[&p.key()].pages[i].page.top.clone();
    for (x, y) in [
        (top(&a, 0), top(&a, 0)),
        (top(&a, 0), top(&a, 1)),
        (top(&a, 1), top(&a, 0)),
        (top(&a, 0), top(&a, 2)),
        (top(&a, 0), top(&b, 0)),
    ] {
        assert!(o.book.change(|n| n.accuse((x, y))).is_err());
    }
    assert!(o.cheats().is_empty());
}

#[tokio::test]
async fn an_old_copy_put_back_finds_its_own_pages_again() {
    let (o, mut a, b) = three().await;
    a.say("one");
    let old = std::fs::read(a.file()).unwrap();
    a.say("two");
    a.say("three");
    meet(&a, &o).await;
    std::fs::write(a.file(), old).unwrap();
    a.restart();
    tell(&a, &[&o, &a, &b]);
    a.say("four");
    meet(&a, &o).await;
    assert_eq!(a.reads(), ["one", "two", "three", "four"]);
    assert_eq!(o.reads(), a.reads());
    assert!(o.cheats().is_empty());
}

#[tokio::test]
async fn made_up_heads_do_not_block_us() {
    let (_o, mut a, b) = three().await;
    a.restart();
    tell(&a, &[&_o, &a, &b]);
    a.say("hey");
    a.book.change(|n| n.meet(1000)).unwrap();
    assert!(a.book.lock().messages()[0].waiting);
    meet(&a, &b).await;
    assert_eq!(b.reads(), ["hey"]);
}

#[tokio::test]
async fn someone_who_left_keeps_its_name() {
    // anna and bruno enter one before the other, whatever the order of their keys
    let (o, a, b, c) = (
        Pc::new("owner"),
        Pc::new("anna"),
        Pc::new("bruno"),
        Pc::new("carla"),
    );
    list(&[&o, &a]);
    meet(&o, &a).await;
    list(&[&o, &a, &b]);
    meet(&o, &b).await;
    list(&[&o, &a, &b, &c]);
    meet(&o, &c).await;
    a.say("hi");
    // the owner is off, and anna has never heard of carla: the last to enter passes it on to the one before
    meet(&a, &c).await;
    meet(&c, &b).await;
    assert_eq!(b.reads(), ["hi"]);
    assert_eq!(open(&a.dir, &a.pen).unwrap().lock().name(&c.key()), "carla");
    // a ticket written by somebody who is not the owner is worth nothing
    let s = Pc::new("stranger");
    let what = What::Welcome {
        key: s.key(),
        name: "x".into(),
        from: Heads::new(),
        with: BTreeMap::new(),
    };
    let d = Draft {
        time: now(),
        content: content(what).unwrap(),
    };
    c.book.change(|n| n.sign(d)).unwrap();
    let p = c.book.lock().chains[&c.key()]
        .pages
        .last()
        .unwrap()
        .page
        .clone();
    a.book.change(|n| n.receive(p)).unwrap();
    assert!(!a.book.lock().people.contains_key(&s.key()));
    list(&[&o, &b, &c]);
    meet(&o, &b).await;
    meet(&o, &c).await;
    for p in [&b, &c] {
        assert_eq!(p.book.lock().name(&a.key()), "anna");
        assert!(p.book.lock().members().contains(&(a.key(), true, false)));
    }
}

#[tokio::test]
async fn an_answer_comes_after_its_question() {
    let (o, a, b) = three().await;
    a.say("question?");
    meet(&a, &b).await;
    // bruno's clock is an hour late
    let d = Draft {
        time: now() - 3_600_000,
        content: content(What::Say {
            topic: "chat".into(),
            text: "answer".into(),
        })
        .unwrap(),
    };
    b.book.change(|n| n.sign(d)).unwrap();
    meet(&b, &o).await;
    assert_eq!(o.reads(), ["question?", "answer"]);
    assert_eq!(b.reads(), o.reads());
}

#[tokio::test]
async fn nobody_fills_the_disk_of_the_others() {
    let (o, a, _b) = three().await;
    let text = "x".repeat(MAX_TEXT);
    let full = (0..200).find_map(|_| a.book.change(|b| b.say("chat", &text)).err());
    assert!(full.is_some());
    assert!(
        a.book
            .change(|b| b.say("chat", &(text.clone() + "x")))
            .is_err()
    );
    meet(&a, &o).await;
    assert_eq!(o.reads().len(), a.reads().len());
    assert!(std::fs::metadata(o.file()).unwrap().len() < 2 * MAX_PER_AUTHOR as u64);
}

/// Everybody writes, meets somebody, restarts, in any order. In the end they all read
/// the same, each message once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whatever_happens_they_end_up_equal() {
    let seeds = (0..12u64).map(|seed| tokio::spawn(random_life(seed)));
    for s in seeds.collect::<Vec<_>>() {
        s.await.unwrap();
    }
}
async fn random_life(seed: u64) {
    let mut x = seed * 7919 + 1;
    let mut dice = move |n: usize| {
        x = x
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(x >> 33).unwrap() % n
    };
    let mut all: Vec<Pc> = ["o", "a", "b", "c", "d"].map(Pc::new).into();
    list(&all.iter().collect::<Vec<_>>());
    for i in 1..all.len() {
        meet(&all[0], &all[i]).await;
    }
    let mut said = vec![];
    for i in 0..40 {
        let who = dice(all.len());
        match dice(6) {
            0..=2 => {
                all[who].say(&format!("{i}"));
                said.push(format!("{i}"));
            }
            3 => {
                all[who].restart();
                tell(&all[who], &all.iter().collect::<Vec<_>>());
            }
            _ => {
                let other = (who + 1 + dice(all.len() - 1)) % all.len();
                // often the line drops halfway
                let l = line(&all[who], &all[other]);
                tokio::time::sleep(Duration::from_millis(dice(60) as u64)).await;
                l.iter().for_each(JoinHandle::abort);
                for h in l {
                    let _ = h.await;
                }
            }
        }
    }
    for _ in 0..2 {
        for i in 1..all.len() {
            meet(&all[0], &all[i]).await;
        }
    }
    let first = all[0].reads();
    let mut sorted = first.clone();
    sorted.sort();
    said.sort();
    assert_eq!(sorted, said, "seed {seed}");
    for p in &all {
        assert_eq!(p.reads(), first, "seed {seed}");
        assert!(p.cheats().is_empty(), "seed {seed}");
    }
}
