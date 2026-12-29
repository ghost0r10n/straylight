//! `stray domain`: addresses without port numbers, and the certificate for browsers. On Linux
//! each user has a list of authorities: adding ours needs no administrator.
use crate::control::{self, Answer, Command};
use anyhow::{Context, Result, bail};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command as Program;

const SCRIPT: &str = "names.sh";
const CERTIFICATE: &str = "browsers.pem";

fn write(p: &Path, text: &str, mode: u32) -> Result<()> {
    let _ = std::fs::remove_file(p);
    let mut f = std::fs::OpenOptions::new();
    let mut f = f.write(true).create_new(true).mode(mode).open(p)?;
    Ok(f.write_all(text.as_bytes())?)
}
fn lists() -> Vec<(&'static str, PathBuf)> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return vec![];
    };
    let mut all = vec![("Chromium, Chrome, Brave…", home.join(".pki/nssdb"))];
    for base in [
        ".mozilla/firefox",
        ".config/mozilla/firefox",
        "snap/firefox/common/.mozilla/firefox",
        ".var/app/org.mozilla.firefox/.mozilla/firefox",
    ] {
        let profiles = std::fs::read_dir(home.join(base)).into_iter().flatten();
        for p in profiles.flatten().map(|p| p.path()) {
            if p.join("cert9.db").exists() {
                all.push(("Firefox", p));
            }
        }
    }
    all
}
fn certutil(list: &Path, args: &[&str]) -> std::io::Result<bool> {
    let mut c = Program::new("certutil");
    c.arg("-d")
        .arg(format!("sql:{}", list.display()))
        .args(args);
    Ok(c.output()?.status.success())
}
/// On every certificate we add, to find it again.
fn nickname(domain: &str) -> String {
    format!("Straylight {domain}")
}
fn trust(domain: &str, pem: &Path) -> Result<()> {
    let (nick, pem) = (nickname(domain), pem.to_string_lossy());
    for (who, list) in lists() {
        if !list.exists() {
            std::fs::create_dir_all(&list)?;
            if let Ok(false) = certutil(&list, &["-N", "--empty-password"]) {
                println!("  {who}: could not create its list");
                continue;
            }
        }
        while let Ok(true) = certutil(&list, &["-D", "-n", &nick]) {}
        match certutil(&list, &["-A", "-t", "C,,", "-n", &nick, "-i", &pem]) {
            Ok(true) => println!("  {who}: certificate added"),
            Ok(false) => println!("  {who}: could not add the certificate"),
            Err(_) => {
                println!(
                    "  The program `certutil` is missing (package libnss3-tools, nss-tools or nss.tools).\n  Install it and run this again, or import this file in your browser as an authority\n  for websites: {pem}"
                );
                break;
            }
        }
    }
    println!("  Close and reopen the browsers.");
    Ok(())
}
fn forget(domain: &str) {
    for (_, list) in lists().into_iter().filter(|(_, l)| l.exists()) {
        while let Ok(true) = certutil(&list, &["-D", "-n", &nickname(domain)]) {}
    }
}

pub fn has_domain(dir: &Path) -> bool {
    dir.join(CERTIFICATE).exists()
}
pub async fn domain(dir: &Path, domain: Option<String>, remove: bool) -> Result<()> {
    let (s, _) = crate::list::status(dir).await?;
    let old = s.names.as_ref().and_then(|n| n.domain.clone());
    let script = dir.join(SCRIPT);
    if remove {
        let old = old.context("no domain was set")?;
        control::call(dir, &Command::Domain(None)).await?;
        forget(&old);
        let _ = std::fs::remove_file(dir.join(CERTIFICATE));
        println!(
            "Done: certificate and key are gone, addresses are under .localhost again.\nTo take away the system's part too:\n\n  sudo sh {} undo",
            script.display()
        );
        return Ok(());
    }
    let new = domain.unwrap_or_else(|| format!("{}.internal", s.network));
    let Answer::Domain(Some((pem, text))) =
        control::call(dir, &Command::Domain(Some(new.clone()))).await?
    else {
        bail!("unexpected answer")
    };
    if let Some(old) = old.filter(|o| *o != new) {
        forget(&old);
    }
    if !new.ends_with(".internal") {
        println!(
            "Careful: only names under .internal are reserved for private networks. If somebody\nowns “{new}” on the Internet, you will not reach it from here; and until the system's\npart is done, your browser may ask for it outside.\n"
        );
    }
    println!("1. Certificate, valid only for {new} and only on this computer:");
    let certificate = dir.join(CERTIFICATE);
    write(&certificate, &pem, 0o600)?;
    trust(&new, &certificate)?;
    write(&script, &text, 0o700)?;
    println!(
        "\n2. Once, as administrator (it is short: read it first):\n\n  sudo sh {}\n\nThen `stray list` shows the new addresses. Until then the ones under .localhost work.\nIf your browser uses its own “secure DNS” (DNS over HTTPS), turn that off or make an\nexception for {new}: otherwise it asks an outside company for these names.",
        script.display()
    );
    Ok(())
}
