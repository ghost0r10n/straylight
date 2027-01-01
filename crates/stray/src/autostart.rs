//! `stray autostart`: a systemd service of the user. Nothing runs as root.
use crate::control;
use crate::look;
use anyhow::{Context, Result, bail};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command as Program;
use std::time::Duration;

/// Without this first line the file is not ours: hands off.
const OURS: &str = "# Made by `stray autostart`. To remove it: stray autostart --off\n";
/// Written when we turned on the start before login, so that `--off` can mention it.
const LINGER: &str = "# It also allowed your programs to start before you log in\n";
const START_TIME: Duration = Duration::from_secs(30);

fn folder() -> Result<PathBuf> {
    let base = crate::user_folder("XDG_CONFIG_HOME", ".config");
    Ok(base
        .context("cannot find your home folder")?
        .join("systemd/user"))
}
/// One service per network. Other folders carry their path, escaped as systemd does.
fn unit(dir: &Path) -> String {
    let usual = crate::networks::Place::usual().and_then(|p| Ok(p.first().canonicalize()?));
    if usual.is_ok_and(|u| u == dir) {
        return "straylight.service".into();
    }
    let path = dir.as_os_str().as_bytes();
    let path: String = path[1..]
        .iter()
        .map(|&b| match b {
            b'/' => "-".into(),
            b if b.is_ascii_alphanumeric() || b == b'_' => char::from(b).to_string(),
            b => format!("\\x{b:02x}"),
        })
        .collect();
    format!("straylight-{path}.service")
}
/// systemd has its own quotes, variables and % codes.
fn quoted(p: &Path) -> Result<String> {
    let s = p.to_str().filter(|s| !s.chars().any(char::is_control));
    let s = s.with_context(|| format!("systemd cannot use this path: {}", p.display()))?;
    let s = s.replace('\\', "\\\\").replace('"', "\\\"");
    Ok(format!("\"{}\"", s.replace('%', "%%").replace('$', "$$")))
}
fn service(program: &Path, dir: &Path, linger: bool, options: &str) -> Result<String> {
    if program.as_os_str().as_bytes().contains(&b'$') {
        bail!("systemd cannot use this path: {}", program.display());
    }
    Ok(format!(
        "{OURS}{}[Unit]\nDescription=Straylight, private network over Tor\nStartLimitIntervalSec=0\n\n[Service]\nExecStart={} --folder {} start{}\nRestart=always\nRestartSec=5\nRestartSteps=6\nRestartMaxDelaySec=300\nUMask=0077\nNoNewPrivileges=yes\n\n[Install]\nWantedBy=default.target\n",
        if linger { LINGER } else { "" },
        quoted(program)?,
        quoted(dir)?,
        options
    ))
}

/// What to write after `start`. The names end up in a systemd file: only real ones get there.
fn options(paths: u8, direct: &[String]) -> Result<String> {
    let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
    let real = |n: &str| !n.is_empty() && !n.starts_with('-') && n.bytes().all(plain);
    if let Some(n) = direct.iter().find(|n| !real(n)) {
        bail!("“{}” cannot be the name of a device", n.escape_debug());
    }
    let mut s = String::new();
    if paths > 1 {
        s += &format!(" --paths {paths}");
    }
    if !direct.is_empty() {
        s += &format!(" --direct {}", direct.join(","));
    }
    Ok(s)
}
fn systemctl(args: &[&str]) -> Result<String> {
    let out = Program::new("systemctl").arg("--user").args(args).output();
    let out = out.context("there is no systemd here")?;
    if !out.status.success() {
        bail!(
            "systemctl --user {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}
fn reach_systemd() -> Result<()> {
    if let Err(e) = systemctl(&["show", "-p", "Version"]) {
        bail!("cannot talk to your user's systemd: nothing was changed\n({e:#})");
    }
    Ok(())
}
/// Do this user's services start before login?
fn before_login() -> bool {
    let Ok(me) = std::fs::metadata("/proc/self") else {
        return false;
    };
    let ask = Program::new("loginctl")
        .args(["show-user", &me.uid().to_string(), "-p", "Linger"])
        .output();
    ask.is_ok_and(|o| o.stdout.starts_with(b"Linger=yes"))
}
/// Is the service running this very program? After an update it may run the old one.
fn up_to_date(unit: &str, program: &Path) -> bool {
    let pid = systemctl(&["show", unit, "-p", "MainPID", "--value"]);
    pid.is_ok_and(|p| std::fs::read_link(format!("/proc/{p}/exe")).is_ok_and(|e| e == program))
}
/// An error if somebody else made it.
fn ours(path: &Path) -> Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(s) if s.starts_with(OURS) => Ok(Some(s)),
        Ok(_) => bail!(
            "{} exists already and was not made by this command: it is left as it is",
            path.display()
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
pub fn active(dir: &Path) -> Option<String> {
    let (base, unit) = (folder().ok()?, unit(&dir.canonicalize().ok()?));
    let linked = base.join("default.target.wants").join(&unit).exists();
    (linked && matches!(ours(&base.join(&unit)), Ok(Some(_)))).then_some(unit)
}
/// For `stray list`.
pub fn line(dir: &Path) -> Option<&'static str> {
    active(dir)?;
    Some(if before_login() {
        "Starts by itself when the computer turns on."
    } else {
        "Starts by itself when you log in."
    })
}

fn take_away(path: &Path, unit: &str) -> Result<()> {
    systemctl(&["disable", "--now", unit])?;
    std::fs::remove_file(path)?;
    systemctl(&["daemon-reload"])?;
    let _ = systemctl(&["reset-failed", unit]); // an error if it had not failed
    Ok(())
}

pub async fn on(dir: &Path, paths: u8, direct: &[String]) -> Result<()> {
    let Some(saved) = straylight::Node::saved(dir)? else {
        bail!("there is no network here yet: use `stray create` or `stray join`");
    };
    if saved.device.is_some_and(|d| direct.contains(&d)) {
        bail!(crate::OWN_NAME);
    }
    let options = &options(paths, direct)?;
    let dir = &dir.canonicalize()?;
    let program = std::env::current_exe()?;
    if !program.exists() {
        bail!("the program was replaced while it was running: try again");
    }
    let (base, unit) = (folder()?, unit(dir));
    let path = base.join(&unit);
    let before = ours(&path)?;
    service(&program, dir, false, options)?; // errors now, before touching anything
    reach_systemd()?;
    let running = systemctl(&["is-active", &unit]).is_ok();
    if !running && control::Client::open(dir).await.is_ok() {
        bail!(
            "`stray start` is open in a terminal: stop it there with Ctrl-C, then run this again"
        );
    }

    let mut linger = before.as_ref().is_some_and(|s| s.contains(LINGER));
    if !before_login() {
        // our own user only; if not allowed, we say what to run
        let _ = Program::new("loginctl")
            .args(["--no-ask-password", "enable-linger"])
            .output();
        linger |= before_login();
    }
    let text = service(&program, dir, linger, options)?;
    let same = before.as_ref() == Some(&text);
    std::fs::create_dir_all(&base)?;
    std::fs::write(&path, &text)?;
    let start = async {
        systemctl(&["daemon-reload"])?;
        systemctl(&["enable", &unit])?;
        if !(same && running && up_to_date(&unit, &program)) {
            systemctl(&["restart", &unit])?;
        }
        let answers = async {
            while control::Client::open(dir).await.is_err() {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        };
        let r = tokio::time::timeout(START_TIME, answers).await;
        r.context("it does not start. Try `stray start` to see why")
    };
    if let Err(e) = start.await {
        take_away(&path, &unit).context(format!("{e:#}. Taking it away failed too"))?;
        bail!("{e:#}. Autostart is off again");
    }

    println!(
        "{}Done: Straylight is running, and you can close this terminal.",
        look::done()
    );
    if before_login() {
        println!("It starts by itself when the computer turns on, even before you log in.");
    } else {
        println!(
            "It starts by itself when you log in. To have it as soon as the computer turns on,\nrun this once:\n\n  sudo loginctl enable-linger \"$(id -un)\"\n"
        );
    }
    println!();
    crate::many_paths(paths);
    if direct.is_empty() {
        println!("Tor only.\n");
    } else {
        crate::direct_warning(direct, "run `stray autostart` again without --direct.");
        let (s, _) = crate::list::status(dir).await?;
        for d in direct {
            if !s.devices.iter().any(|x| x.name == *d) {
                println!(
                    "{}“{d}” is not in this network now. If a device joins with this name, the direct\nconnection is allowed with it too.\n",
                    look::careful()
                );
            }
        }
    }
    println!(
        "The program must stay where it is: {}\nIf you move or update it, run again: stray autostart{options}{}\n\nTo stop it for now: systemctl --user stop '{unit}'\nTo go back:         stray autostart --off{}",
        program.display(),
        crate::networks::flag(dir),
        crate::networks::flag(dir)
    );
    Ok(())
}

/// Stops the service and takes it away. `None` if there was none.
pub fn forget(dir: &Path) -> Result<Option<String>> {
    // the network may be gone already: its service must still be removable
    let dir = std::path::absolute(dir)?;
    let dir = dir.canonicalize().unwrap_or(dir);
    let (base, unit) = (folder()?, unit(&dir));
    let path = base.join(&unit);
    let Some(text) = ours(&path)? else {
        return Ok(None);
    };
    reach_systemd()?;
    take_away(&path, &unit)?;
    Ok(Some(text))
}
pub fn off(dir: &Path) -> Result<()> {
    let Some(text) = forget(dir)? else {
        println!("Autostart was not on.");
        return Ok(());
    };
    println!(
        "Done: the network is stopped and no longer starts by itself. Keys and settings are\nstill here: `stray start{}` opens it again.",
        crate::networks::flag(dir)
    );
    if text.contains(LINGER) && before_login() {
        println!(
            "\nYour programs may still start before you log in: other ones may count on it by now.\nIf none does: loginctl disable-linger"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paths_reach_systemd_whole() {
        let p = Path::new("/home/ann/my \"50%\" $HOME\\x");
        assert_eq!(quoted(p).unwrap(), r#""/home/ann/my \"50%%\" $$HOME\\x""#);
        assert!(quoted(Path::new("/a\nExecStart=/bin/evil")).is_err());
        assert!(service(Path::new("/a$b/stray"), p, false, "").is_err());
        assert_eq!(
            unit(Path::new("/home/ann/my-net")),
            r"straylight-home-ann-my\x2dnet.service"
        );
    }
    #[test]
    fn direct_only_if_asked() {
        let line = |paths, direct: &[&str]| {
            let direct: Vec<_> = direct.iter().map(|&d| d.to_owned()).collect();
            let s = options(paths, &direct)?;
            service(Path::new("/bin/stray"), Path::new("/n"), true, &s)
        };
        let s = line(1, &[]).unwrap();
        assert!(s.contains("ExecStart=\"/bin/stray\" --folder \"/n\" start\n"));
        assert!(s.starts_with(OURS) && s.contains(LINGER));
        let s = line(4, &["laptop", "ver-n49"]).unwrap();
        assert!(s.contains(" start --paths 4 --direct laptop,ver-n49\n"));
        for bad in ["", "-x", "a b", "a\nExecStart=/bin/evil", "%h", "$HOME"] {
            assert!(line(1, &[bad]).is_err());
        }
    }
}
