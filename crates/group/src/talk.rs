//! Two devices meet and give each other the pages they lack, then stay on the line and
//! pass on new ones as they come.
use crate::Book;
use crate::notebook::{Heads, Page, Proof, Verdict};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;
use straylight::{Error, Key, Result};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::Notify;

const MAX_FRAME: usize = 512 * 1024;
/// Pages taken from the notebook at a time.
const BATCH: usize = 32;

#[derive(Serialize, Deserialize)]
enum Say {
    /// how far each chain goes. Can be said again: the other side starts over from there
    Have(Heads),
    Page(Page),
    Cheat(Proof),
}
async fn say(w: &mut (impl AsyncWrite + Unpin), s: &Say) -> Result<()> {
    let b = serde_json::to_vec(s)?;
    w.write_u32(u32::try_from(b.len()).map_err(|_| Error::Security("too long"))?)
        .await?;
    w.write_all(&b).await?;
    Ok(w.flush().await?)
}
async fn hear<T: DeserializeOwned>(r: &mut (impl AsyncRead + Unpin)) -> Result<T> {
    let n = r.read_u32().await? as usize;
    if n > MAX_FRAME {
        return Err(Error::Security("too long"));
    }
    let mut b = vec![0; n];
    r.read_exact(&mut b).await?;
    Ok(serde_json::from_slice(&b)?)
}

/// What we know of the other side.
#[derive(Default)]
struct Them {
    /// `None` until they say it
    has: Option<BTreeMap<Key, u64>>,
    contradicting: Vec<Page>,
    /// we refused something we may want later, when this was the version of the people
    refused: Option<u64>,
}

/// Returns when the line drops, or the other device is no longer in the network.
pub(crate) async fn talk(
    book: &Book,
    peer: &Key,
    io: impl AsyncRead + AsyncWrite + Send,
) -> Result<()> {
    let (mut r, mut w) = tokio::io::split(io);
    let (them, news) = (Mutex::new(Them::default()), Notify::new());
    let them = || them.lock().unwrap_or_else(PoisonError::into_inner);
    let reading = async {
        loop {
            match hear(&mut r).await? {
                Say::Have(heads) => {
                    let wrong = book.lock().contradicting(&heads);
                    let ours = heads.get(&book.me).map_or(0, |(n, _)| *n);
                    book.change(|b| b.meet(ours))?;
                    let mut t = them();
                    t.contradicting.extend(wrong);
                    t.has = Some(heads.into_iter().map(|(k, (n, _))| (k, n)).collect());
                }
                Say::Page(p) => {
                    let place = p.place(&book.lock());
                    let (verdict, people) = book.change(|b| {
                        let people = b.people_version;
                        let verdict = b.receive(p)?;
                        b.settle()?;
                        Ok((verdict, people))
                    })?;
                    if let Verdict::Refused(why) = verdict {
                        tracing::info!("page refused: {why}");
                    }
                    if let (Verdict::New | Verdict::Known, Some((author, number))) =
                        (&verdict, place)
                        && let Some(has) = them().has.as_mut()
                    {
                        // no need to give it back
                        let n = has.entry(author).or_default();
                        *n = number.max(*n);
                    }
                    if verdict == Verdict::NotYet {
                        them().refused = Some(people);
                    }
                }
                Say::Cheat(p) => {
                    if book.change(|b| b.accuse(p))? {
                        tracing::warn!("somebody signed two different pages in the same place");
                    }
                }
            }
            news.notify_one();
        }
    };
    let writing = async {
        let mut changes = book.changes();
        let (mut proved, mut first) = (BTreeSet::new(), true);
        let mut shown = false;
        loop {
            changes.borrow_and_update();
            if !book.lock().is_present(peer) {
                return Ok(());
            }
            // once at the start, and again when something refused may have become good
            let people = book.lock().people_version;
            let again = them().refused.take_if(|v| *v < people).is_some();
            if first || again {
                first = false;
                let heads = book.lock().heads();
                say(&mut w, &Say::Have(heads)).await?;
            }
            let ticket = book.lock().our_ticket().filter(|_| !shown);
            if let Some(p) = ticket {
                shown = true;
                say(&mut w, &Say::Page(p)).await?;
            }
            let wrong = std::mem::take(&mut them().contradicting);
            for p in wrong {
                say(&mut w, &Say::Page(p)).await?;
            }
            let new: Vec<_> = {
                let b = book.lock();
                let new = b.proofs().filter(|(k, _)| !proved.contains(*k));
                new.map(|(k, p)| (*k, p.clone())).collect()
            };
            for (k, p) in new {
                proved.insert(k);
                say(&mut w, &Say::Cheat(p)).await?;
            }
            let pages = {
                let b = book.lock();
                let mut t = them();
                t.has.as_mut().map_or(vec![], |has| {
                    let pages = b.missing(peer, has, BATCH);
                    for (author, number, _) in &pages {
                        has.insert(*author, *number);
                    }
                    pages
                })
            };
            let more = !pages.is_empty();
            for (_, _, p) in pages {
                say(&mut w, &Say::Page(p)).await?;
            }
            if !more {
                let settled = book.lock().is_settled();
                tokio::select! {
                    r = changes.changed() => if r.is_err() { return Ok(()) },
                    () = news.notified() => {}
                    () = tokio::time::sleep(Duration::from_millis(500)), if !settled => {
                        book.change(|b| b.settle())?;
                    }
                }
                // several changes at once make a single round
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    };
    tokio::select! { r = reading => r, r = writing => r }
}
