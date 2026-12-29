//! How commands talk to `stray start`: one JSON line per message.
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use straylight::{Error, Forward, NetworkStatus, Node};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Notify;

#[derive(Serialize, Deserialize)]
pub enum Command {
    Status,
    Invite(Option<String>),
    Confirm(bool),
    Remove(String, Option<String>),
    /// no names: open to every device
    Expose(u16, Vec<String>),
    Unexpose(u16),
    Connect(String, u16, Option<u16>),
    Disconnect(String, u16),
    /// device, port, name for its web address
    Name(String, u16, String),
    Domain(Option<String>),
    DomainWorks,
    /// ends `stray start`
    Stop,
}
#[derive(Serialize, Deserialize)]
pub enum Answer {
    Done,
    PasswordNeeded,
    Status(Box<NetworkStatus>),
    Invite(String),
    /// the invite can certainly be found
    InviteReady,
    Candidate {
        name: String,
        number: String,
    },
    Forward(Forward),
    Domain(Option<(String, String)>),
    DomainWorks(bool),
    Error(String),
}
pub fn socket(dir: &Path) -> PathBuf {
    dir.join("stray.sock")
}

pub struct Client(BufReader<UnixStream>);
impl Client {
    pub async fn open(dir: &Path) -> Result<Self> {
        match UnixStream::connect(socket(dir)).await {
            Ok(s) => Ok(Self(BufReader::new(s))),
            Err(_) if dir.join("settings.json").exists() => {
                bail!(
                    "Straylight is not running: run `stray start{}` in another terminal",
                    crate::networks::flag(dir)
                )
            }
            Err(_) => bail!("there is no network here yet: use `stray create` or `stray join`"),
        }
    }
    pub async fn ask(&mut self, c: &Command) -> Result<Answer> {
        write(&mut self.0, c).await?;
        self.next().await
    }
    pub async fn next(&mut self) -> Result<Answer> {
        // after an update the old program may still be running
        let other = "Straylight has stopped, or it is another version: start it again";
        match read(&mut self.0).await.context(other)?.context(other)? {
            Answer::Error(e) => bail!(e),
            a => Ok(a),
        }
    }
}
pub async fn call(dir: &Path, c: &Command) -> Result<Answer> {
    Client::open(dir).await?.ask(c).await
}

async fn write<T: Serialize>(s: &mut BufReader<UnixStream>, m: &T) -> Result<()> {
    let mut b = serde_json::to_vec(m)?;
    b.push(b'\n');
    s.get_mut().write_all(&b).await?;
    Ok(())
}
async fn read<T: serde::de::DeserializeOwned>(s: &mut BufReader<UnixStream>) -> Result<Option<T>> {
    let mut line = Vec::new();
    s.take(1 << 20).read_until(b'\n', &mut line).await?;
    if line.is_empty() {
        Ok(None)
    } else {
        Ok(Some(serde_json::from_slice(&line)?))
    }
}

/// The node already holds the folder lock: a socket left here is stale.
pub async fn serve(dir: &Path, node: Node) -> Result<()> {
    let path = socket(dir);
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).context("command channel")?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    let stop = Arc::new(Notify::new());
    loop {
        let visitor = tokio::select! {
            v = listener.accept() => v,
            () = stop.notified() => return Ok(()),
        };
        let Ok((s, _)) = visitor else {
            // passing trouble, e.g. too many open files
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let (node, stop) = (node.clone(), stop.clone());
        tokio::spawn(async move {
            let mut s = BufReader::new(s);
            while let Ok(Some(c)) = read::<Command>(&mut s).await {
                let last = matches!(c, Command::Stop);
                let a = match c {
                    Command::Invite(p) => invite(&node, &mut s, p.as_deref()).await,
                    c => handle(&node, c).await,
                };
                let a = a.unwrap_or_else(|e| match e.downcast_ref() {
                    Some(Error::PasswordNeeded) => Answer::PasswordNeeded,
                    _ => Answer::Error(format!("{e:#}")),
                });
                let told = write(&mut s, &a).await;
                if last {
                    stop.notify_one();
                }
                if last || told.is_err() {
                    break;
                }
            }
        });
    }
}
async fn handle(node: &Node, c: Command) -> Result<Answer> {
    match c {
        Command::Status => return Ok(Answer::Status(Box::new(node.status()))),
        Command::Connect(d, p, l) => return Ok(Answer::Forward(node.connect(&d, p, l).await?)),
        Command::Remove(n, p) => node.remove(&n, p.as_deref()).await?,
        Command::Expose(p, only) if only.is_empty() => node.expose(p)?,
        Command::Expose(p, only) => node.expose_to(p, &only)?,
        Command::Unexpose(p) => node.unexpose(p)?,
        Command::Name(d, p, n) => node.name_service(&d, p, &n)?,
        Command::Domain(d) => return Ok(Answer::Domain(node.set_domain(d.as_deref()).await?)),
        Command::DomainWorks => return Ok(Answer::DomainWorks(node.domain_works().await)),
        Command::Disconnect(d, p) => node.disconnect(&d, p)?,
        Command::Stop => {}
        Command::Invite(_) | Command::Confirm(_) => bail!("no invite in progress"),
    }
    Ok(Answer::Done)
}
/// The invite lives as long as `stray invite`: interrupt it and it is void.
async fn invite(
    node: &Node,
    s: &mut BufReader<UnixStream>,
    password: Option<&str>,
) -> Result<Answer> {
    let inv = node.invite(password).await?;
    write(s, &Answer::Invite(inv.code())).await?;
    let ready = inv.ready();
    let (mut ready, mut found) = (std::pin::pin!(ready), std::pin::pin!(inv.wait()));
    let mut told = false;
    let c = loop {
        tokio::select! {
            c = &mut found => break c?,
            () = &mut ready, if !told => told = true,
            _ = s.fill_buf() => bail!("invite cancelled"),
        }
        write(s, &Answer::InviteReady).await?;
    };
    write(
        s,
        &Answer::Candidate {
            name: c.name().into(),
            number: c.number().into(),
        },
    )
    .await?;
    match read(s).await {
        Ok(Some(Command::Confirm(true))) => c.accept().await?,
        _ => c.refuse().await,
    }
    Ok(Answer::Done)
}
