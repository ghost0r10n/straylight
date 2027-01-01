//! `stray`: Straylight on the command line. `stray start` keeps the device running; the other
//! commands talk to it through a socket only the user can read.
mod autostart;
mod browsers;
mod control;
mod list;
mod look;
mod networks;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use control::{Answer, Command};
use look::{careful, command, done, faint, key, strong, waiting, warn};
use networks::Place;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use straylight::{Joining, Node};
use tokio::sync::mpsc::UnboundedReceiver;

#[derive(Parser)]
#[command(
    name = "stray",
    version,
    about = "A private network for your own devices, over Tor.",
    disable_help_subcommand = true,
    styles = look::help()
)]
struct Cli {
    /// Which network, if this computer has several: `stray networks` shows their names
    #[arg(
        short,
        long,
        global = true,
        value_name = "NAME",
        conflicts_with = "folder"
    )]
    network: Option<String>,
    /// Folder with keys and settings, for a network kept somewhere else
    #[arg(long, global = true, env = "STRAYLIGHT_FOLDER", hide_env_values = true)]
    folder: Option<PathBuf>,
    #[command(subcommand)]
    action: Action,
}
#[derive(clap::Args)]
struct Paths {
    /// Tor paths a big file may use at once, up to 4, if the other device allows it too. Faster,
    /// but it takes more from the volunteers: some relays may slow you down or refuse you
    #[arg(long, value_name = "NUMBER", default_value_t = 1, value_parser = clap::value_parser!(u8).range(1..=4))]
    paths: u8,
}
#[derive(Subcommand)]
enum Action {
    /// Create a new network: this device becomes its owner
    Create {
        /// Name of the network, for example "home"
        #[arg(id = "new_network", value_name = "NETWORK")]
        network: String,
        /// Name of this device, for example "home-pc"
        #[arg(long)]
        name: String,
    },
    /// Show the networks on this computer
    Networks {
        /// For other programs: the same, as JSON
        #[arg(long)]
        json: bool,
    },
    /// Delete a network from this computer, with its keys
    Delete {
        /// As shown by `stray networks`
        name: Option<String>,
    },
    /// Keep this device running (leave it open; Ctrl-C to stop)
    Start {
        #[command(flatten)]
        paths: Paths,
        /// Allow a direct connection, without Tor, with these devices: much faster, but each
        /// of the two learns the other's IP address. They must allow it too. Not remembered
        #[arg(long, value_name = "NAMES", value_delimiter = ',')]
        direct: Vec<String>,
    },
    /// Start by itself when the computer turns on, and stay up without a terminal
    Autostart {
        /// Stop, and no longer start by itself
        #[arg(long, conflicts_with_all = ["paths", "direct"])]
        off: bool,
        #[command(flatten)]
        paths: Paths,
        /// Allow a direct connection, without Tor, with these devices, every time it starts.
        /// Each of the two learns the other's IP address. They must allow it too
        #[arg(long, value_name = "NAMES", value_delimiter = ',')]
        direct: Vec<String>,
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
    List {
        /// For other programs: the same, as JSON
        #[arg(long)]
        json: bool,
    },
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
        /// Name for its web address, for example "photos"
        #[arg(long = "as", value_name = "NAME", conflicts_with = "close")]
        name: Option<String>,
        /// Close the connection
        #[arg(long)]
        close: bool,
    },
    /// Give web pages addresses like https://photos.home.internal, without port numbers
    Domain {
        /// For example "home.internal"; if missing, the network's name with .internal
        domain: Option<String>,
        /// Go back to addresses under .localhost and take the certificate away
        #[arg(long, conflicts_with = "domain")]
        remove: bool,
    },
    /// Set, change or remove the password that guards invites and removals
    Password,
    /// Make this device the new owner, using the recovery key
    Recover,
}

const BROWSER_WARNING: &str = "Careful: a web page served by another device can reveal your Internet address to\nwhoever runs it. Open it only if you trust that device.";

fn folder(cli: &Cli) -> Result<PathBuf> {
    if let Some(d) = &cli.folder {
        return Ok(d.clone());
    }
    let place = Place::usual()?;
    let chosen = cli.network.as_deref();
    match &cli.action {
        Action::Create { .. } | Action::Join { .. } if chosen.is_some() => {
            bail!("--network chooses among the networks you have: a new one finds its own place")
        }
        Action::Create { network, .. } => Ok(place.new_one(network)),
        Action::Join { .. } => Ok(place.to_join()),
        Action::Delete { name: Some(n) } => place.choose(Some(n)),
        _ => place.choose(chosen),
    }
}
/// Before any question: a password typed for nothing is annoying.
fn must_be_free(dir: &Path) -> Result<()> {
    let Some(s) = Node::saved(dir)? else {
        return Ok(());
    };
    bail!(
        "there is already a network in this folder: “{}”. Leave out --folder, and the new one finds\na place of its own",
        s.network
    )
}
fn user_folder(chosen: &str, usual: &str) -> Option<PathBuf> {
    let chosen = std::env::var_os(chosen).map(PathBuf::from);
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    chosen
        .filter(|p| p.is_absolute())
        .or_else(|| Some(home()?.join(usual)))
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
fn ask_password(question: &str) -> Result<String> {
    if std::io::stdin().is_terminal() {
        Ok(rpassword::prompt_password(question)?)
    } else {
        ask(question)
    }
}
/// Typed twice. Empty: no password.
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

/// Asks for the password only if needed.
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
    Ok(is_yes(&ask(question)?))
}
/// Lines from the keyboard. Its own thread: a pending read must not keep the program open.
fn typed() -> UnboundedReceiver<String> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines() {
            if line.is_err() || tx.send(line.unwrap_or_default()).is_err() {
                return;
            }
        }
    });
    rx
}
async fn compare(
    answers: &tokio::sync::Mutex<UnboundedReceiver<String>>,
    number: String,
    changed: bool,
) -> bool {
    let mut answers = answers.lock().await;
    if changed {
        println!("\nThe number has changed: the one before no longer counts.");
        while answers.try_recv().is_ok() {}
    }
    print!("\n{}\n\n{SAME}", look::number(&number));
    let _ = std::io::stdout().flush();
    let yes = answers.recv().await.is_some_and(|a| is_yes(&a));
    if yes {
        println!("Waiting for the other device to confirm too…");
    }
    yes
}
const SAME: &str = "Does the other screen show the same number? [y/N] ";
fn is_yes(answer: &str) -> bool {
    matches!(answer.trim().to_lowercase().as_str(), "y" | "yes")
}
fn qr(code: &str) {
    if let Ok(q) = qrcode::QrCode::new(code.to_uppercase()) {
        let q = q
            .render::<qrcode::render::unicode::Dense1x2>()
            .quiet_zone(true)
            .build();
        println!("{}\n", look::on_paper(&q));
    }
}

// each thread keeps memory of its own: one per processor is too many
#[tokio::main(worker_threads = 4)]
async fn main() {
    // `stray list | head -1` closes the pipe early: not a crash
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| {
        if p.payload_as_str()
            .is_some_and(|m| m.starts_with("failed printing to stdout: Broken pipe"))
        {
            std::process::exit(141); // what the shell reports for any other command
        }
        usual(p)
    }));
    if let Err(e) = run(Cli::parse()).await {
        eprintln!("{}", look::error(&format!("{e:#}")));
        std::process::exit(1);
    }
}

async fn run(cli: Cli) -> Result<()> {
    let filter = tracing_subscriber::EnvFilter::try_from_env("STRAYLIGHT_LOG")
        .unwrap_or_else(|_| "off,straylight=warn".into());
    // these would write IP addresses in the logs
    let filter = ["quinn=off", "quinn_proto=off", "quinn_udp=off"]
        .into_iter()
        .fold(filter, |f, d| f.add_directive(d.parse().expect("fixed")));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .with_writer(std::io::stderr)
        .init();
    if let Action::Networks { json } = cli.action {
        return networks::show(json);
    }
    let own_place = cli.folder.is_none();
    let dir = folder(&cli)?;
    let joining = own_place && matches!(cli.action, Action::Join { .. });
    let r = act(cli.action, &dir).await;
    if joining && r.is_err() {
        networks::clean_up(&dir);
    }
    // these want the program stopped: say how, if it is ours
    if let Err(e) = &r
        && matches!(e.downcast_ref(), Some(straylight::Error::AlreadyRunning))
        && let Some(unit) = autostart::active(&dir)
    {
        bail!(
            "{e}.\nIt starts by itself. To stop it for now: systemctl --user stop '{unit}'\nTo have it back: systemctl --user start '{unit}'"
        );
    }
    r
}
async fn act(action: Action, dir: &Path) -> Result<()> {
    match action {
        Action::Create { network, name } => {
            must_be_free(dir)?;
            let password = if std::io::stdin().is_terminal() {
                println!("{PASSWORD_NOTE}");
                new_password()?
            } else {
                None
            };
            let recovery = Node::create(dir, &network, &name, password.as_deref())?;
            let flag = networks::flag(dir);
            println!(
                "{}Private network “{}” created. This device is “{name}”, the owner.",
                done(),
                strong(&network)
            );
            if !flag.is_empty() {
                println!("In the next commands, add{flag}: this computer has more than one.");
            }
            println!(
                "\n{} {}\n\n  {}\n",
                strong("RECOVERY KEY"),
                warn("(you will only see it now):"),
                key(&recovery)
            );
            println!(
                "Write it on paper and keep it away from this computer. You need it if this device\nbreaks or gets lost. Whoever has it can take over the network: give it to nobody.\n"
            );
            println!(
                "Now run {} and, from another terminal, {}.",
                command(format!("stray start{flag}")),
                command(format!("stray invite{flag}"))
            );
        }
        Action::Networks { .. } => {}
        Action::Delete { .. } => networks::delete(dir).await?,
        Action::Start { paths, direct } => start(dir, paths.paths, &direct).await?,
        Action::Join { code, name } => {
            must_be_free(dir)?;
            let code = match code {
                Some(c) => c,
                None => ask("Invite code: ")?,
            };
            let show = |s| match s {
                Joining::Looking => println!(
                    "{}Looking for the other device through Tor. Usually it takes seconds, sometimes a few minutes…",
                    waiting()
                ),
                Joining::Interrupted => println!("The line dropped: calling again…"),
                Joining::Back => println!("Found again: the number is still the same."),
                Joining::Confirming => println!(
                    "\nThis device is in. The line dropped before the other one knew: telling it now…"
                ),
                _ => {}
            };
            let answers = tokio::sync::Mutex::new(typed());
            let mut before = false;
            let same = |n: String| {
                let changed = std::mem::replace(&mut before, true);
                compare(&answers, n, changed)
            };
            let joined = Node::join(dir, &code, &name, show, same);
            let network = tokio::select! {
                r = joined => r?,
                _ = tokio::signal::ctrl_c() => bail!("interrupted"),
            };
            let place = Place::usual()?;
            let dir = place.settle(dir.to_owned(), &network)?;
            println!(
                "\n{}Done: “{name}” is in the private network “{}”. Now run {}.",
                done(),
                strong(&network),
                command(format!("stray start{}", networks::flag(&dir)))
            );
        }
        Action::Recover => {
            let code = ask("Recovery key: ")?;
            let password = new_password()?;
            Node::recover(dir, &code, password.as_deref())?;
            println!(
                "This device is the new owner. Run `stray start`, then remove the lost one\nwith `stray remove NAME`."
            );
        }
        Action::Password => {
            let old = match Node::set_password(dir, None, None) {
                Ok(()) => None,
                Err(straylight::Error::PasswordNeeded) => Some(ask_password("Current password: ")?),
                Err(e) => return Err(e.into()),
            };
            println!("{PASSWORD_NOTE}");
            let new = new_password()?;
            Node::set_password(dir, old.as_deref(), new.as_deref())?;
            println!(
                "{}",
                if new.is_some() {
                    "Done: from now on the password is needed."
                } else {
                    "Done: no password."
                }
            );
        }
        Action::Autostart { off: true, .. } => autostart::off(dir)?,
        Action::Autostart { paths, direct, .. } => autostart::on(dir, paths.paths, &direct).await?,
        Action::Invite => invite(dir).await?,
        Action::List { json } => list::list(dir, json).await?,
        Action::Domain { domain, remove } => browsers::domain(dir, domain, remove).await?,
        Action::Remove { name } => {
            let mut c = control::Client::open(dir).await?;
            as_owner(&mut c, |p| Command::Remove(name.clone(), p)).await?;
            println!(
                "{}“{name}” has been removed and its connections are closed.\nThe others change address on their own: the ones “{name}” knew are now useless.\nDevices that are off will learn this when they come back. What “{name}” already copied stays with it.",
                done()
            );
        }
        Action::Expose {
            port,
            only,
            close: false,
        } => {
            control::call(dir, &Command::Expose(port, only.clone())).await?;
            let who = if only.is_empty() {
                "from all your devices, and only from them".into()
            } else {
                format!("only from: {}", only.join(", "))
            };
            println!(
                "{}Port {port} on this computer can be reached {who}.\n{}",
                done(),
                faint(format!(
                    "To stop: stray expose {port} --close{}",
                    networks::flag(dir)
                ))
            );
        }
        Action::Expose {
            port, close: true, ..
        } => {
            control::call(dir, &Command::Unexpose(port)).await?;
            println!("Port {port} can no longer be reached.");
        }
        Action::Connect {
            service,
            local,
            name,
            close,
        } => {
            let (device, port) = service
                .rsplit_once(':')
                .and_then(|(d, p)| Some((d.to_owned(), p.parse::<u16>().ok()?)))
                .context("write the service as NAME:PORT, for example home-pc:8080")?;
            if close {
                control::call(dir, &Command::Disconnect(device, port)).await?;
                println!("Connection to {service} closed.");
            } else if let Answer::Forward(f) =
                control::call(dir, &Command::Connect(device.clone(), port, local)).await?
            {
                if let Some(n) = name {
                    control::call(dir, &Command::Name(device, port, n)).await?;
                }
                let web = list::web_address(dir, &f).await?;
                println!(
                    "{}{service} is open here: {}\nIf it is a web page: {}\n\n{}",
                    done(),
                    strong(format!("127.0.0.1:{}", f.local)),
                    key(web),
                    faint(BROWSER_WARNING)
                );
            }
        }
    }
    Ok(())
}

/// Nothing if there is one path, as usual.
fn many_paths(paths: u8) {
    if paths > 1 {
        println!(
            "{}{} for big files. They take more of the bandwidth volunteers lend:\nsome relays may slow you down or refuse you. It works only if the other device is started\nwith --paths too. To go back: start again without it.\n",
            careful(),
            warn(format!("UP TO {paths} TOR PATHS AT ONCE"))
        );
    }
}

/// Allows a direct connection with the named devices that are in the network now. Returns the
/// missing ones.
fn allow_present(node: &Node, direct: &[String]) -> Result<Vec<String>> {
    let s = node.status();
    let (here, missing): (Vec<_>, Vec<_>) = direct
        .iter()
        .cloned()
        .partition(|n| s.devices.iter().any(|d| d.name == *n));
    if here.iter().any(|n| !s.direct_with.contains(n)) {
        node.allow_direct(&here)?;
    }
    Ok(missing)
}

const OWN_NAME: &str = "--direct wants the name of the other device, not of this one";

fn direct_warning(direct: &[String], back: &str) {
    println!(
        "{}{} with: {}.\nIf they allow it too, they learn the IP address of this device, and whoever runs your\nInternet connection can see that you talk to each other. Removing them later does not\nmake them forget it. Everything else goes through Tor only.\nTo go back: {back}\n",
        careful(),
        warn("DIRECT CONNECTION ALLOWED"),
        direct.join(", ")
    );
}

async fn start(dir: &Path, paths: u8, direct: &[String]) -> Result<()> {
    let node = Node::start(dir).await?;
    node.set_paths(paths.into());
    if node
        .status()
        .devices
        .iter()
        .any(|d| d.this && direct.contains(&d.name))
    {
        node.shutdown().await;
        bail!(OWN_NAME);
    }
    let missing = allow_present(&node, direct)?;
    if let Err(e) = node.serve_names().await {
        eprintln!("Web addresses by name are off: {e}");
    }
    let name = node.status().network;
    many_paths(paths);
    if direct.is_empty() {
        println!(
            "{}Private network “{}”, Tor only. Connecting to Tor…",
            waiting(),
            strong(&name)
        );
    } else {
        direct_warning(direct, "stop, and start again without --direct.");
        for d in &missing {
            println!(
                "{}“{}” is not in this network now: starting anyway. If a device joins with this name,\nthe direct connection is allowed with it too. To let it in: {}\n",
                careful(),
                d.escape_debug(),
                key(format!("stray invite{}", networks::flag(dir)))
            );
        }
        println!("Private network “{name}”. Connecting to Tor…");
    }
    let watch = {
        let node = node.clone();
        async move {
            let (mut last, mut missing) = (None, missing);
            loop {
                // somebody named here may leave, or come back as a new device
                if let Ok(now) = allow_present(&node, direct) {
                    for d in missing.iter().filter(|d| !now.contains(d)) {
                        println!("{}“{d}” is here: direct connection allowed.", done());
                    }
                    missing = now;
                }
                let s = node.status();
                if last != Some(s.tor_ready) {
                    match (s.tor_ready, last) {
                        (true, _) => println!(
                            "{}Connected. The network is up as long as you keep this program open.",
                            done()
                        ),
                        (false, Some(_)) => println!(
                            "{}Tor cannot be reached: connections are paused, no other path will be used.",
                            careful()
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
    if look::fancy() {
        qr(&code);
    }
    println!("Invite code: {}\n", key(&code));
    println!(
        "On the other device: {}\nIt works once, for 10 minutes. It is a secret: give it only to whoever you want in.\n(Ctrl-C to cancel)\n\nGetting the invite ready… The code can already be typed on the other device.",
        key("stray join --name NAME")
    );
    let (name, number) = loop {
        match c.next().await? {
            Answer::InviteReady => println!("{}Ready: the other device can find this one.", done()),
            Answer::Candidate { name, number } => break (name, number),
            _ => bail!("unexpected answer"),
        }
    };
    println!(
        "\n“{}” wants to join.\n\n{}\n",
        strong(&name),
        look::number(&number)
    );
    let ok = tokio::task::spawn_blocking(|| yes(SAME))
        .await?
        .unwrap_or(false);
    c.ask(&Command::Confirm(ok)).await?;
    println!(
        "{}",
        if ok {
            format!("{}Done: “{name}” is in the network.", done())
        } else {
            "Refused. Nobody got in.".into()
        }
    );
    Ok(())
}
