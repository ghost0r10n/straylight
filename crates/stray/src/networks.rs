//! The networks of this computer: where they are, which one is meant, how one goes away.
use crate::control::{self, Command};
use crate::look::{self, faint, key, strong};
use crate::{ask, autostart, browsers};
use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;
use straylight::{Error, Node, SavedNetwork};

/// Folder of a network whose name is not known yet.
const JOINING: &str = "joining-";

pub struct Found {
    /// The name on this computer: the network's own, or with a number after it.
    pub label: String,
    pub dir: PathBuf,
    pub saved: Result<SavedNetwork, Error>,
}
pub struct Place {
    first: PathBuf,
    others: PathBuf,
}
impl Place {
    pub fn usual() -> Result<Self> {
        let base = crate::user_folder("XDG_DATA_HOME", ".local/share");
        Ok(Self::under(
            &base.context("cannot find your home folder: use --folder")?,
        ))
    }
    fn under(base: &Path) -> Self {
        Self {
            first: base.join("straylight"),
            others: base.join("straylight-networks"),
        }
    }
    pub fn first(&self) -> &Path {
        &self.first
    }
    pub fn all(&self) -> Vec<Found> {
        let mut all: Vec<Found> = std::fs::read_dir(&self.others)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| look_at(e.path(), e.file_name().into_string().ok()))
            .collect();
        all.extend(look_at(self.first.clone(), None));
        all.sort_by(|a, b| a.label.cmp(&b.label));
        all
    }
    /// The folder of the network called `name`; without a name, of the only one there is.
    pub fn choose(&self, name: Option<&str>) -> Result<PathBuf> {
        let mut all = self.all();
        if let Some(n) = name {
            if let Some(i) = all.iter().position(|f| f.label == n) {
                return Ok(all.swap_remove(i).dir);
            }
            if all.is_empty() {
                bail!("there is no network here yet: use `stray create` or `stray join`");
            }
            bail!("there is no network “{n}” here. {}", names(&all));
        }
        match all.len() {
            0 => Ok(self.first.clone()),
            1 => Ok(all.remove(0).dir),
            _ => bail!(
                "which network? Add --network NAME (or -n NAME). {}",
                names(&all)
            ),
        }
    }
    /// A free label for a network with this name.
    fn label(&self, name: &str) -> String {
        let all = self.all();
        let taken = |l: &str| {
            all.iter().any(|f| f.label == l) || self.others.join(l).symlink_metadata().is_ok()
        };
        std::iter::once(name.to_owned())
            .chain((2..).map(|i| format!("{name}-{i}")))
            .find(|l| !taken(l))
            .expect("numbers do not end")
    }
    /// Where a new network goes. The first one has always lived in a folder of its own.
    pub fn new_one(&self, name: &str) -> PathBuf {
        if self.all().is_empty() {
            self.first.clone()
        } else {
            self.others.join(self.label(name))
        }
    }
    /// The name is known only after joining: until then, a folder that [`Place::settle`] renames.
    pub fn to_join(&self) -> PathBuf {
        self.new_one(&format!("{JOINING}{}", std::process::id()))
    }
    pub fn settle(&self, dir: PathBuf, network: &str) -> Result<PathBuf> {
        let provisional = dir.file_name().and_then(|n| n.to_str());
        if dir.parent() != Some(&self.others)
            || !provisional.is_some_and(|n| n.starts_with(JOINING))
        {
            return Ok(dir);
        }
        let to = self.others.join(self.label(network));
        std::fs::rename(&dir, &to)?;
        Ok(to)
    }
}
fn look_at(dir: PathBuf, label: Option<String>) -> Option<Found> {
    let saved = match Node::saved(&dir) {
        Ok(None) => return None,
        Ok(Some(s)) => Ok(s),
        Err(e) => Err(e),
    };
    let own = saved.as_ref().ok().map(|s| s.network.clone());
    Some(Found {
        label: label.or(own).unwrap_or_else(|| "straylight".into()),
        dir,
        saved,
    })
}
fn names(all: &[Found]) -> String {
    let all: Vec<_> = all.iter().map(|f| f.label.as_str()).collect();
    format!("Here you have: {}", all.join(", "))
}
/// What to add to a command so that it means this network: often nothing.
pub fn flag(dir: &Path) -> String {
    let all = Place::usual().map(|p| p.all()).unwrap_or_default();
    match all.iter().find(|f| f.dir == dir) {
        Some(_) if all.len() == 1 => String::new(),
        Some(f) => format!(" -n {}", f.label),
        None => format!(" --folder '{}'", dir.display()),
    }
}
/// After a join that failed: only what we made, and only if no network came of it.
pub fn clean_up(dir: &Path) {
    // the first folder stays: what Tor has downloaded makes the next try faster
    let first = Place::usual().is_ok_and(|p| p.first() == dir);
    if !first && matches!(Node::saved(dir), Ok(None)) {
        let _ = Node::delete(dir);
    }
}
fn running(dir: &Path) -> bool {
    UnixStream::connect(control::socket(dir)).is_ok()
}

/// What `--json` prints. Other programs read it: add fields, never rename or remove them.
#[derive(Serialize)]
struct Json {
    name: String,
    folder: PathBuf,
    running: bool,
    autostart: bool,
    /// `null` when the files cannot be read
    network: Option<String>,
    device: Option<String>,
    owner: Option<bool>,
    devices: Option<usize>,
}
pub fn show(json: bool) -> Result<()> {
    let all = Place::usual()?.all();
    if json {
        let one = |f: Found| {
            let s = f.saved.ok();
            Json {
                running: running(&f.dir),
                autostart: autostart::active(&f.dir).is_some(),
                name: f.label,
                folder: f.dir,
                device: s.as_ref().and_then(|s| s.device.clone()),
                owner: s.as_ref().map(|s| s.owner),
                devices: s.as_ref().map(|s| s.devices),
                network: s.map(|s| s.network),
            }
        };
        let all: Vec<_> = all.into_iter().map(one).collect();
        println!("{}", serde_json::to_string_pretty(&all)?);
        return Ok(());
    }
    if all.is_empty() {
        println!(
            "No networks on this computer yet.\n\n  {}   makes one\n  {}           enters one with an invite code",
            key("stray create home --name home-pc"),
            key("stray join --name laptop")
        );
        return Ok(());
    }
    println!("{}\n", strong("Networks on this computer"));
    let wide = |f: fn(&Found) -> usize| all.iter().map(f).max().unwrap_or(0);
    let (w, d) = (wide(|f| f.label.len()), wide(|f| device(f).len()));
    for f in &all {
        let on = running(&f.dir);
        let name = strong(format!("{:w$}", f.label));
        let s = match &f.saved {
            Ok(s) => s,
            Err(e) => {
                println!("  {}{name}  cannot be read: {e}", look::careful());
                continue;
            }
        };
        let count = match s.devices {
            1 => "1 device".into(),
            n => format!("{n} devices"),
        };
        let mut state = vec![if on { "running" } else { "off" }.to_owned()];
        if autostart::active(&f.dir).is_some() {
            state.push("starts by itself".into());
        }
        if s.network != f.label {
            state.push(format!("the others call it “{}”", s.network));
        }
        println!(
            "  {}{name}  {:d$}  {}  {count:10}  {}",
            look::light(on),
            device(f),
            if s.owner { "owner " } else { "member" },
            faint(state.join(", "))
        );
    }
    Ok(())
}
fn device(f: &Found) -> &str {
    let d = f.saved.as_ref().ok().and_then(|s| s.device.as_deref());
    d.unwrap_or("(removed)")
}

pub async fn delete(dir: &Path) -> Result<()> {
    let saved = match Node::saved(dir) {
        Ok(None) => bail!("there is no network here"),
        Ok(Some(s)) => Some(s),
        Err(_) => None,
    };
    let flag = flag(dir);
    if browsers::has_domain(dir) {
        bail!(
            "this network gives its own names to web pages. First take them away, with the network\nrunning: stray domain --remove{flag}"
        );
    }
    let all = Place::usual().map(|p| p.all()).unwrap_or_default();
    let label = all.into_iter().find(|f| f.dir == dir).map(|f| f.label);
    let label = label
        .or_else(|| saved.as_ref().map(|s| s.network.clone()))
        .unwrap_or_else(|| "delete".into());
    println!(
        "{}{} the keys of “{label}” on this computer will be deleted, and cannot be brought back.",
        look::careful(),
        look::warn("Careful:")
    );
    match &saved {
        Some(s) if s.owner && s.devices > 1 => println!(
            "This device is the owner. The others stay connected to each other, but nobody will be\nable to invite or remove devices, unless one of them runs `stray recover` with the\nrecovery key."
        ),
        Some(s) if !s.owner && s.device.is_some() => println!(
            "The others will still have it on their list: the owner can run\n`stray remove {}`.",
            s.device.as_deref().unwrap_or_default()
        ),
        _ => {}
    }
    if ask(&format!("\nTo go on, write {}: ", strong(&label)))? != label {
        bail!("nothing was deleted");
    }
    autostart::forget(dir)?;
    if running(dir) {
        control::call(dir, &Command::Stop).await?;
    }
    let gone = async {
        // the program lets go of the folder a moment after answering
        loop {
            match Node::delete(dir) {
                Err(Error::AlreadyRunning) => tokio::time::sleep(Duration::from_millis(100)).await,
                r => return r,
            }
        }
    };
    let gone = tokio::time::timeout(Duration::from_secs(20), gone).await;
    gone.context("it does not stop: close its `stray start`, then run this again")??;
    println!(
        "{}Done: “{label}” is no longer on this computer.",
        look::done()
    );
    let _ = std::fs::remove_file(control::socket(dir));
    if std::fs::remove_dir(dir).is_err() && dir.exists() {
        println!("Some other files were left in {}", dir.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn make(dir: &Path, name: &str) {
        Node::create(dir, name, "pc", None).unwrap();
    }
    #[test]
    fn each_network_has_its_place_and_none_is_guessed() {
        let t = std::env::temp_dir().join(format!("stray-networks-{}", std::process::id()));
        let p = Place::under(&t);
        assert!(p.all().is_empty());
        // the first where it has always been
        assert_eq!(p.new_one("home"), t.join("straylight"));
        make(&p.new_one("home"), "home");
        assert_eq!(p.choose(None).unwrap(), t.join("straylight"));
        // a friend's one with the same name
        let second = p.new_one("home");
        assert!(second.ends_with("straylight-networks/home-2"));
        make(&second, "home");
        let e = p.choose(None).unwrap_err().to_string();
        assert!(e.contains("home, home-2"), "{e}");
        assert_eq!(p.choose(Some("home-2")).unwrap(), second);
        assert!(p.choose(Some("office")).is_err());
        // joined under a provisional name
        let j = p.to_join();
        make(&j, "office");
        let j = p.settle(j, "office").unwrap();
        assert_eq!(p.choose(Some("office")).unwrap(), j);
        // what is not ours stays
        std::fs::write(j.join("notes.txt"), "mine").unwrap();
        Node::delete(&j).unwrap();
        assert!(j.join("notes.txt").exists() && p.all().len() == 2);
        Node::delete(&second).unwrap();
        assert!(!second.exists());
        assert_eq!(p.choose(None).unwrap(), t.join("straylight"));
        std::fs::remove_dir_all(&t).unwrap();
    }
}
