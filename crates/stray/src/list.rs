//! `stray list`, for people and for programs.
use crate::autostart;
use crate::control::{self, Answer, Command};
use crate::look::{careful, done, faint, key, light, strong};
use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::path::Path;
use straylight::{DirectState, Exposure, Forward, NetworkStatus};

/// What `--json` prints. Other programs read it: add fields, never rename or remove them.
#[derive(Serialize)]
struct Json {
    network: String,
    tor_ready: bool,
    /// seconds since 1970
    list_confirmed: u64,
    direct_allowed_with: Vec<String>,
    devices: Vec<Device>,
    exposed: Vec<Exposure>,
    connections: Vec<Connection>,
    autostart: bool,
}
#[derive(Serialize)]
struct Device {
    name: String,
    this: bool,
    owner: bool,
    /// `null` when not connected
    path: Option<&'static str>,
}
#[derive(Serialize)]
struct Connection {
    device: String,
    port: u16,
    local_port: u16,
    web: Option<String>,
}
impl Json {
    fn new(s: NetworkStatus, works: bool, autostart: bool) -> Self {
        let connection = |f: &Forward| Connection {
            device: f.device.clone(),
            port: f.port,
            local_port: f.local,
            web: s.address(f, !works),
        };
        let connections = s.forwards.iter().map(connection).collect();
        let device = |d: straylight::DeviceStatus| Device {
            path: match (d.direct, d.connected) {
                (true, _) => Some("direct"),
                (_, true) => Some("tor"),
                _ => None,
            },
            name: d.name,
            this: d.this,
            owner: d.owner,
        };
        Self {
            network: s.network,
            tor_ready: s.tor_ready,
            list_confirmed: s.list_confirmed,
            direct_allowed_with: s.direct_with,
            devices: s.devices.into_iter().map(device).collect(),
            exposed: s.exposed,
            connections,
            autostart,
        }
    }
}
pub async fn list(dir: &Path, json: bool) -> Result<()> {
    let (s, works) = status(dir).await?;
    if json {
        let j = Json::new(s, works, autostart::active(dir).is_some());
        println!("{}", serde_json::to_string_pretty(&j)?);
        return Ok(());
    }
    show(&s, works);
    if let Some(l) = autostart::line(dir) {
        println!("\n{}", faint(l));
    }
    Ok(())
}

fn going(s: DirectState) -> Option<&'static str> {
    Some(match s {
        DirectState::Ready => "starts when you use one of its services",
        DirectState::Trying => "trying, over Tor meanwhile",
        DirectState::Refused => "it does not allow it yet, over Tor meanwhile",
        DirectState::Blocked => "both allow it, but the networks in between do not let it through",
        DirectState::Open => "open",
        _ => return None,
    })
}
fn ago(t: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    match now.saturating_sub(t) {
        0..=119 => "just now".into(),
        s @ 120..=7199 => format!("{} minutes ago", s / 60),
        s @ 7200..=172_799 => format!("{} hours ago", s / 3600),
        s => format!("{} days ago", s / 86400),
    }
}
pub async fn status(dir: &Path) -> Result<(NetworkStatus, bool)> {
    let mut c = control::Client::open(dir).await?;
    let Answer::Status(s) = c.ask(&Command::Status).await? else {
        bail!("unexpected answer")
    };
    let domain = s.names.as_ref().is_some_and(|n| n.domain.is_some());
    let works = domain
        && matches!(
            c.ask(&Command::DomainWorks).await?,
            Answer::DomainWorks(true)
        );
    Ok((*s, works))
}
/// The best web address that works now.
pub async fn web_address(dir: &Path, f: &Forward) -> Result<String> {
    let (s, works) = status(dir).await?;
    let f = s
        .forwards
        .iter()
        .find(|x| x.device == f.device && x.port == f.port);
    let f = f.context("the connection was closed meanwhile")?;
    let usual = format!("http://127.0.0.1:{}", f.local);
    Ok(s.address(f, !works).unwrap_or(usual))
}
fn show(s: &NetworkStatus, works: bool) {
    println!(
        "Private network “{}” · {}",
        strong(&s.network),
        faint(format!(
            "{} · path in use: {}",
            s.mode,
            if s.tor_ready { s.path.as_str() } else { "none" }
        ))
    );
    println!(
        "{}",
        if s.tor_ready {
            format!("{}Connected to Tor.", done())
        } else {
            format!("{}Not connected: {}.", careful(), s.tor)
        }
    );
    println!(
        "{}\n",
        faint(format!(
            "Device list checked with the owner: {}",
            ago(s.list_confirmed)
        ))
    );
    let w = s.devices.iter().map(|d| d.name.len()).max().unwrap_or(0);
    for d in &s.devices {
        let state = if d.this {
            "this device"
        } else if d.direct {
            "connected, DIRECT: it knows this device's IP address"
        } else if d.connected {
            "connected, over Tor"
        } else {
            "not connected right now"
        };
        println!(
            "  {}{}  {state}{}",
            light(d.this || d.connected || d.direct),
            strong(format!("{:w$}", d.name)),
            if d.owner { ", owner" } else { "" }
        );
    }
    if !s.direct_with.is_empty() {
        println!(
            "\nDirect connection allowed with: {}",
            s.direct_with.join(", ")
        );
        for d in &s.devices {
            if let Some(how) = going(d.direct_state) {
                println!("  {}: {how}", d.name);
            }
        }
    }
    if !s.exposed.is_empty() {
        println!(
            "\n{}",
            strong("Services on this computer open to your devices:")
        );
        for e in &s.exposed {
            match &e.only {
                None => println!("  port {}  →  everyone", e.port),
                Some(o) => println!("  port {}  →  only {}", e.port, o.join(", ")),
            }
        }
    }
    if !s.forwards.is_empty() {
        println!("\n{}", strong("Services on your other devices, open here:"));
        for f in &s.forwards {
            println!("  {}:{}  →  127.0.0.1:{}", f.device, f.port, f.local);
            if let Some(a) = s.address(f, !works) {
                println!("      web: {}", key(a));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use straylight::DeviceStatus;

    #[test]
    fn programs_find_the_same_fields_in_every_version() {
        let device = |name: &str, this, connected, direct| DeviceStatus {
            name: name.into(),
            this,
            owner: this,
            connected,
            direct,
            direct_state: DirectState::default(),
            delay_ms: None,
            received: 0,
            sent: 0,
        };
        let s = NetworkStatus {
            network: "home".into(),
            mode: String::new(),
            path: String::new(),
            direct_with: vec!["tv".into()],
            tor_ready: true,
            tor: String::new(),
            list_version: 3,
            list_issued: 1,
            list_confirmed: 2,
            devices: vec![
                device("pc", true, false, false),
                device("nas", false, true, false),
                device("tv", false, true, true),
            ],
            exposed: vec![Exposure {
                port: 80,
                only: None,
            }],
            forwards: vec![Forward {
                device: "nas".into(),
                port: 8080,
                local: 8081,
                name: "photos".into(),
            }],
            names: None,
        };
        let expected = r#"{"network":"home","tor_ready":true,"list_confirmed":2,"direct_allowed_with":["tv"],"devices":[{"name":"pc","this":true,"owner":true,"path":null},{"name":"nas","this":false,"owner":false,"path":"tor"},{"name":"tv","this":false,"owner":false,"path":"direct"}],"exposed":[{"port":80,"only":null}],"connections":[{"device":"nas","port":8080,"local_port":8081,"web":null}],"autostart":false}"#;
        let j = serde_json::to_string(&Json::new(s, false, false)).unwrap();
        assert_eq!(j, expected);
    }
}
