//! Dialogo tra i comandi e `stray avvia`: una riga JSON per messaggio.
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use straylight::{Error, Forward, NetworkStatus, Node};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

#[derive(Serialize, Deserialize)]
pub enum Command {
    Status,
    /// con la password del proprietario, se serve
    Invite(Option<String>),
    Confirm(bool),
    Remove(String, Option<String>),
    /// senza nomi: a tutti i dispositivi
    Expose(u16, Vec<String>),
    Unexpose(u16),
    Connect(String, u16, Option<u16>),
    Disconnect(String, u16),
}
#[derive(Serialize, Deserialize)]
pub enum Answer {
    Done,
    PasswordNeeded,
    Status(Box<NetworkStatus>),
    Invite(String),
    Candidate { name: String, number: String },
    Forward(Forward),
    Error(String),
}
fn socket(dir: &Path) -> PathBuf {
    dir.join("stray.sock")
}

pub struct Client(BufReader<UnixStream>);
impl Client {
    pub async fn open(dir: &Path) -> Result<Self> {
        match UnixStream::connect(socket(dir)).await {
            Ok(s) => Ok(Self(BufReader::new(s))),
            Err(_) if dir.join("impostazioni.json").exists() => {
                bail!("Straylight non è in funzione: lancia «stray avvia» in un altro terminale")
            }
            Err(_) => bail!("qui non c'è ancora una rete: usa «stray crea» oppure «stray entra»"),
        }
    }
    pub async fn ask(&mut self, c: &Command) -> Result<Answer> {
        write(&mut self.0, c).await?;
        self.next().await
    }
    pub async fn next(&mut self) -> Result<Answer> {
        match read(&mut self.0)
            .await?
            .context("Straylight si è fermato")?
        {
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

/// La cartella e' gia' bloccata dal nodo: un socket rimasto li' e' vecchio.
pub async fn serve(dir: &Path, node: Node) -> Result<()> {
    let path = socket(dir);
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).context("canale dei comandi")?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    loop {
        let (s, _) = listener.accept().await?;
        let node = node.clone();
        tokio::spawn(async move {
            let mut s = BufReader::new(s);
            while let Ok(Some(c)) = read::<Command>(&mut s).await {
                let a = match c {
                    Command::Invite(p) => invite(&node, &mut s, p.as_deref()).await,
                    c => handle(&node, c).await,
                };
                let a = a.unwrap_or_else(|e| match e.downcast_ref() {
                    Some(Error::PasswordNeeded) => Answer::PasswordNeeded,
                    _ => Answer::Error(format!("{e:#}")),
                });
                if write(&mut s, &a).await.is_err() {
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
        Command::Disconnect(d, p) => node.disconnect(&d, p)?,
        Command::Invite(_) | Command::Confirm(_) => bail!("nessun invito in corso"),
    }
    Ok(Answer::Done)
}
/// L'invito vive quanto il comando `stray invita`: se si interrompe, decade.
async fn invite(
    node: &Node,
    s: &mut BufReader<UnixStream>,
    password: Option<&str>,
) -> Result<Answer> {
    let inv = node.invite(password).await?;
    write(s, &Answer::Invite(inv.code())).await?;
    let c = tokio::select! {
        c = inv.wait() => c?,
        _ = s.fill_buf() => bail!("invito annullato"),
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
