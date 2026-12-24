//! `stray`: Straylight on the command line.
//!
//! `stray start` keeps the device running; the other commands talk to it
//! through a local socket that only the user can read.
mod control;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use control::{Answer, Command};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use straylight::{NetworkStatus, Node};

#[derive(Parser)]
#[command(
    name = "stray",
    version,
    about = "A private network for your own devices, over Tor.",
    disable_help_subcommand = true
)]
struct Cli {
    /// Folder with keys and settings (one for each network)
    #[arg(long, global = true, env = "STRAYLIGHT_FOLDER", hide_env_values = true)]
    folder: Option<PathBuf>,
    #[command(subcommand)]
    action: Action,
}
#[derive(Subcommand)]
enum Action {
    /// Create a new network: this device becomes its owner
    Create {
        /// Name of the network, for example "home"
        network: String,
        /// Name of this device, for example "home-pc"
        #[arg(long)]
        name: String,
    },
    /// Keep this device running (leave it open; Ctrl-C to stop)
    Start {
        /// Tor paths a big file may use at once. More is faster, one is a bit more discreet
        #[arg(long, default_value_t = 4, value_parser = clap::value_parser!(u8).range(1..=4))]
        paths: u8,
    },
    /// Invite a device: shows a code that works once, for 10 minutes
    Invite,
    /// Join a network with an invite code
    Join {
        /// The code; if missing you are asked for it, so it stays out of your shell history
        code: Option<String>,
        /// Name of this device, for example "laptop"
        #[arg(long)]
        name: String,
    },
    /// Show the network, its devices and the path in use
    List,
    /// Remove a device and close its connections at once
    Remove { name: String },
    /// Make a service on this computer reachable from your other devices
    Expose {
        port: u16,
        /// Only for these devices, for example "--to laptop,phone"
        #[arg(
            long = "to",
            value_name = "NAMES",
            value_delimiter = ',',
            conflicts_with = "close"
        )]
        only: Vec<String>,
        /// Stop exposing it
        #[arg(long)]
        close: bool,
    },
    /// Open another device's service on this computer
    Connect {
        /// For example "home-pc:8080"
        service: String,
        /// Port to use on this computer (normally the same one)
        #[arg(long = "port", value_name = "PORT")]
        local: Option<u16>,
        /// Close the connection
        #[arg(long)]
        close: bool,
    },
    /// Set, change or remove the password that guards invites and removals
    Password,
    /// Make this device the new owner, using the recovery key
    Recover,
}

const BROWSER_WARNING: &str = "Careful: a web page served by another device can reveal your Internet address to\nwhoever runs it. Open it only if you trust that device.";

fn folder(chosen: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(d) = chosen {
        return Ok(d);
    }
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    Ok(base
        .context("cannot find your home folder: use --folder")?
        .join("straylight"))
}
fn ask(question: &str) -> Result<String> {
    print!("{question}");
    std::io::stdout().flush()?;
    let mut s = String::new();
    if std::io::stdin().read_line(&mut s)? == 0 {
        bail!("no answer");
    }
    Ok(s.trim().to_owned())
}
/// Does not show what is typed.
fn ask_password(question: &str) -> Result<String> {
    if std::io::stdin().is_terminal() {
        Ok(rpassword::prompt_password(question)?)
    } else {
        ask(question)
    }
}
/// A new password, typed twice. Empty: no password.
fn new_password() -> Result<Option<String>> {
    let p = ask_password("Owner password (press Enter for none): ")?;
    if p.is_empty() {
        return Ok(None);
    }
    if ask_password("Type it again: ")? != p {
        bail!("the two passwords differ");
    }
    Ok(Some(p))
}
const PASSWORD_NOTE: &str = "The password is needed to invite and remove devices. If you forget it, there is the recovery key.";

/// Runs an owner command, asking for the password only if needed.
async fn as_owner(
    c: &mut control::Client,
    command: impl Fn(Option<String>) -> Command,
) -> Result<Answer> {
    match c.ask(&command(None)).await? {
        Answer::PasswordNeeded => {
            let p = tokio::task::spawn_blocking(|| ask_password("Owner password: "));
            c.ask(&command(Some(p.await??))).await
        }
        a => Ok(a),
    }
}
fn yes(question: &str) -> Result<bool> {
    Ok(matches!(
        ask(question)?.to_lowercase().as_str(),
        "y" | "yes"
    ))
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
fn show(s: &NetworkStatus) {
    println!(
        "Private network “{}” · {} · path in use: {}",
        s.network,
        s.mode,
        if s.tor_ready { s.path.as_str() } else { "none" }
    );
    println!(
        "{}",
        if s.tor_ready {
            "Connected to Tor.".into()
        } else {
            format!("Not connected: {}.", s.tor)
        }
    );
    println!(
        "Device list checked with the owner: {}\n",
        ago(s.list_confirmed)
    );
    let w = s.devices.iter().map(|d| d.name.len()).max().unwrap_or(0);
    for d in &s.devices {
        let state = if d.this {
            "this device"
        } else if d.connected {
            "connected"
        } else {
            "not connected right now"
        };
        println!(
            "  {:w$}  {state}{}",
            d.name,
            if d.owner { ", owner" } else { "" }
        );
    }
    if !s.exposed.is_empty() {
        println!("\nServices on this computer open to your devices:");
        for e in &s.exposed {
            match &e.only {
                None => println!("  port {}  →  everyone", e.port),
                Some(o) => println!("  port {}  →  only {}", e.port, o.join(", ")),
            }
        }
    }
    if !s.forwards.is_empty() {
        println!("\nServices on your other devices, open here:");
        for f in &s.forwards {
            println!("  {}:{}  →  127.0.0.1:{}", f.device, f.port, f.local);
        }
    }
}
fn qr(code: &str) {
    if let Ok(q) = qrcode::QrCode::new(code.to_uppercase()) {
        println!(
            "{}",
            q.render::<qrcode::render::unicode::Dense1x2>()
                .quiet_zone(true)
                .build()
        );
    }
}

#[tokio::main]
async fn main() {
    // a plain message, without needless technical detail
    if let Err(e) = run(Cli::parse()).await {
        eprintln!("Error: {e:#}");
        std::process::exit(1);
    }
}

async fn run(cli: Cli) -> Result<()> {
    let filter = tracing_subscriber::EnvFilter::try_from_env("STRAYLIGHT_LOG")
        .unwrap_or_else(|_| "off,straylight=warn".into());
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .with_writer(std::io::stderr)
        .init();
    let dir = folder(cli.folder)?;
    match cli.action {
        Action::Create { network, name } => {
            let password = if std::io::stdin().is_terminal() {
                println!("{PASSWORD_NOTE}");
                new_password()?
            } else {
                None
            };
            let recovery = Node::create(&dir, &network, &name, password.as_deref())?;
            println!("Private network “{network}” created. This device is “{name}”, the owner.\n");
            println!("RECOVERY KEY (you will only see it now):\n\n  {recovery}\n");
            println!(
                "Write it on paper and keep it away from this computer. You need it if this device\nbreaks or gets lost. Whoever has it can take over the network: give it to nobody.\n"
            );
            println!("Now run `stray start` and, from another terminal, `stray invite`.");
        }
        Action::Start { paths } => start(&dir, paths).await?,
        Action::Join { code, name } => {
            let code = match code {
                Some(c) => c,
                None => ask("Invite code: ")?,
            };
            println!("Connecting through Tor: this can take a few minutes…");
            let joined = Node::join(&dir, &code, &name, |n| {
                println!(
                    "\n  Check number: {n}\n\nWhoever invited you must see the same number. If it differs, press Ctrl-C.\nWaiting for them to confirm…"
                );
            });
            let network = tokio::select! {
                r = joined => r?,
                _ = tokio::signal::ctrl_c() => bail!("interrupted"),
            };
            println!(
                "\nDone: “{name}” is in the private network “{network}”. Now run `stray start`."
            );
        }
        Action::Recover => {
            let code = ask("Recovery key: ")?;
            let password = new_password()?;
            Node::recover(&dir, &code, password.as_deref())?;
            println!(
                "This device is the new owner. Run `stray start`, then remove the lost one\nwith `stray remove NAME`."
            );
        }
        Action::Password => {
            // try without one first: if no password is set yet, do not ask for it
            let old = match Node::set_password(&dir, None, None) {
                Ok(()) => None,
                Err(straylight::Error::PasswordNeeded) => Some(ask_password("Current password: ")?),
                Err(e) => return Err(e.into()),
            };
            println!("{PASSWORD_NOTE}");
            let new = new_password()?;
            Node::set_password(&dir, old.as_deref(), new.as_deref())?;
            println!(
                "{}",
                if new.is_some() {
                    "Done: from now on the password is needed."
                } else {
                    "Done: no password."
                }
            );
        }
        Action::Invite => invite(&dir).await?,
        Action::List => match control::call(&dir, &Command::Status).await? {
            Answer::Status(s) => show(&s),
            _ => bail!("unexpected answer"),
        },
        Action::Remove { name } => {
            let mut c = control::Client::open(&dir).await?;
            as_owner(&mut c, |p| Command::Remove(name.clone(), p)).await?;
            println!(
                "“{name}” has been removed and its connections are closed.\nThe others change address on their own: the ones “{name}” knew are now useless.\nDevices that are off will learn this when they come back. What “{name}” already copied stays with it."
            );
        }
        Action::Expose {
            port,
            only,
            close: false,
        } => {
            control::call(&dir, &Command::Expose(port, only.clone())).await?;
            let who = if only.is_empty() {
                "from all your devices, and only from them".into()
            } else {
                format!("only from: {}", only.join(", "))
            };
            println!(
                "Port {port} on this computer can be reached {who}.\nTo stop: stray expose {port} --close"
            );
        }
        Action::Expose {
            port, close: true, ..
        } => {
            control::call(&dir, &Command::Unexpose(port)).await?;
            println!("Port {port} can no longer be reached.");
        }
        Action::Connect {
            service,
            local,
            close,
        } => {
            let (device, port) = service
                .rsplit_once(':')
                .and_then(|(d, p)| Some((d.to_owned(), p.parse::<u16>().ok()?)))
                .context("write the service as NAME:PORT, for example home-pc:8080")?;
            if close {
                control::call(&dir, &Command::Disconnect(device, port)).await?;
                println!("Connection to {service} closed.");
            } else if let Answer::Forward(f) =
                control::call(&dir, &Command::Connect(device, port, local)).await?
            {
                println!(
                    "{service} is open here: 127.0.0.1:{}\nIf it is a web page: http://127.0.0.1:{}\n\n{BROWSER_WARNING}",
                    f.local, f.local
                );
            }
        }
    }
    Ok(())
}

async fn start(dir: &Path, paths: u8) -> Result<()> {
    let node = Node::start(dir).await?;
    node.set_paths(paths.into());
    let name = node.status().network;
    println!("Private network “{name}”, Tor only. Connecting to Tor…");
    let watch = {
        let node = node.clone();
        async move {
            let mut last = None;
            loop {
                let s = node.status();
                if last != Some(s.tor_ready) {
                    match (s.tor_ready, last) {
                        (true, _) => println!(
                            "Connected. The network is up as long as you keep this program open."
                        ),
                        (false, Some(_)) => println!(
                            "Tor cannot be reached: connections are paused, no other path will be used."
                        ),
                        (false, None) => {}
                    }
                    last = Some(s.tor_ready);
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    };
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let result = tokio::select! {
        r = control::serve(dir, node.clone()) => r,
        () = watch => Ok(()),
        _ = tokio::signal::ctrl_c() => Ok(()),
        _ = term.recv() => Ok(()),
    };
    node.shutdown().await;
    println!("Stopped.");
    result
}

async fn invite(dir: &Path) -> Result<()> {
    let mut c = control::Client::open(dir).await?;
    let Answer::Invite(code) = as_owner(&mut c, Command::Invite).await? else {
        bail!("unexpected answer")
    };
    if std::io::stdout().is_terminal() {
        qr(&code);
    }
    println!("Invite code: {code}\n");
    println!(
        "On the other device: stray join --name NAME\nIt works once, for 10 minutes. It is a secret: give it only to whoever you want in.\nWaiting… (Ctrl-C to cancel)"
    );
    let Answer::Candidate { name, number } = c.next().await? else {
        bail!("unexpected answer")
    };
    println!("\n“{name}” wants to join.\n\n  Check number: {number}\n");
    let ok =
        tokio::task::spawn_blocking(|| yes("Does the other screen show the same number? [y/N] "))
            .await?
            .unwrap_or(false);
    c.ask(&Command::Confirm(ok)).await?;
    println!(
        "{}",
        if ok {
            format!("Done: “{name}” is in the network.")
        } else {
            "Refused. Nobody got in.".into()
        }
    );
    Ok(())
}
