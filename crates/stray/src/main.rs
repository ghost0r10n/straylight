//! `stray`: Straylight da riga di comando.
//!
//! `stray avvia` tiene in funzione il dispositivo; gli altri comandi gli
//! parlano attraverso un socket locale leggibile solo dall'utente.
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
    about = "Una rete privata per i tuoi dispositivi, sopra Tor.",
    disable_help_subcommand = true
)]
struct Cli {
    /// Cartella con chiavi e impostazioni (una per ogni rete)
    #[arg(
        long,
        global = true,
        env = "STRAYLIGHT_CARTELLA",
        hide_env_values = true
    )]
    cartella: Option<PathBuf>,
    #[command(subcommand)]
    cosa: Cosa,
}
#[derive(Subcommand)]
enum Cosa {
    /// Crea una rete nuova: questo dispositivo ne diventa il proprietario
    Crea {
        /// Nome della rete, per esempio «casa»
        rete: String,
        /// Nome di questo dispositivo, per esempio «pc-casa»
        #[arg(long)]
        nome: String,
    },
    /// Tiene in funzione questo dispositivo (lascialo aperto; Ctrl-C per fermarlo)
    Avvia,
    /// Invita un dispositivo: mostra un codice che vale una volta per 10 minuti
    Invita,
    /// Entra in una rete con il codice di un invito
    Entra {
        /// Il codice; se manca viene chiesto, così non resta nella cronologia
        codice: Option<String>,
        /// Nome di questo dispositivo, per esempio «portatile»
        #[arg(long)]
        nome: String,
    },
    /// Mostra la rete, i dispositivi e la strada in uso
    Lista,
    /// Toglie un dispositivo e chiude subito i suoi collegamenti
    Togli { nome: String },
    /// Rende un servizio di questo PC raggiungibile dagli altri dispositivi
    Esponi {
        porta: u16,
        /// Solo per questi dispositivi, per esempio «--a portatile,telefono»
        #[arg(
            long = "a",
            value_name = "NOMI",
            value_delimiter = ',',
            conflicts_with = "chiudi"
        )]
        solo: Vec<String>,
        /// Smette di esporlo
        #[arg(long)]
        chiudi: bool,
    },
    /// Apre su questo PC il servizio di un altro dispositivo
    Collega {
        /// Per esempio «pc-casa:8080»
        servizio: String,
        /// Porta da usare su questo PC (normalmente la stessa)
        #[arg(long)]
        porta: Option<u16>,
        /// Chiude il collegamento
        #[arg(long)]
        chiudi: bool,
    },
    /// Mette, cambia o toglie la password che protegge inviti e rimozioni
    Password,
    /// Rende questo dispositivo il nuovo proprietario, con la chiave di recupero
    Recupera,
}

const BROWSER_WARNING: &str = "Attenzione: una pagina web aperta da un altro dispositivo può far scoprire il tuo\nindirizzo Internet a chi la gestisce. Aprila solo se ti fidi di quel dispositivo.";

fn folder(chosen: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(d) = chosen {
        return Ok(d);
    }
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    Ok(base
        .context("non trovo la tua cartella personale: usa --cartella")?
        .join("straylight"))
}
fn ask(question: &str) -> Result<String> {
    print!("{question}");
    std::io::stdout().flush()?;
    let mut s = String::new();
    if std::io::stdin().read_line(&mut s)? == 0 {
        bail!("nessuna risposta");
    }
    Ok(s.trim().to_owned())
}
/// Non mostra cio' che si scrive.
fn ask_password(question: &str) -> Result<String> {
    if std::io::stdin().is_terminal() {
        Ok(rpassword::prompt_password(question)?)
    } else {
        ask(question)
    }
}
/// Una password nuova, scritta due volte. Vuota: nessuna password.
fn new_password() -> Result<Option<String>> {
    let p = ask_password("Password del proprietario (Invio per non metterla): ")?;
    if p.is_empty() {
        return Ok(None);
    }
    if ask_password("Ripetila: ")? != p {
        bail!("le due password sono diverse");
    }
    Ok(Some(p))
}
const PASSWORD_NOTE: &str = "La password serve per invitare e togliere dispositivi. Se la dimentichi, c'è la chiave di recupero.";

/// Esegue un comando del proprietario, chiedendo la password solo se serve.
async fn as_owner(
    c: &mut control::Client,
    command: impl Fn(Option<String>) -> Command,
) -> Result<Answer> {
    match c.ask(&command(None)).await? {
        Answer::PasswordNeeded => {
            let p = tokio::task::spawn_blocking(|| ask_password("Password del proprietario: "));
            c.ask(&command(Some(p.await??))).await
        }
        a => Ok(a),
    }
}
fn yes(question: &str) -> Result<bool> {
    Ok(matches!(
        ask(question)?.to_lowercase().as_str(),
        "s" | "si" | "sì"
    ))
}
fn ago(t: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    match now.saturating_sub(t) {
        0..=119 => "adesso".into(),
        s @ 120..=7199 => format!("{} minuti fa", s / 60),
        s @ 7200..=172_799 => format!("{} ore fa", s / 3600),
        s => format!("{} giorni fa", s / 86400),
    }
}
fn show(s: &NetworkStatus) {
    println!(
        "Rete privata «{}» · {} · strada in uso: {}",
        s.network,
        s.mode,
        if s.tor_ready {
            s.path.as_str()
        } else {
            "nessuna"
        }
    );
    println!(
        "{}",
        if s.tor_ready {
            "Collegato a Tor.".into()
        } else {
            format!("Non collegato: {}.", s.tor)
        }
    );
    println!(
        "Elenco controllato con il proprietario: {}\n",
        ago(s.list_confirmed)
    );
    let w = s.devices.iter().map(|d| d.name.len()).max().unwrap_or(0);
    for d in &s.devices {
        let state = if d.this {
            "questo dispositivo"
        } else if d.connected {
            "collegato"
        } else {
            "non collegato ora"
        };
        println!(
            "  {:w$}  {state}{}",
            d.name,
            if d.owner { ", proprietario" } else { "" }
        );
    }
    if !s.exposed.is_empty() {
        println!("\nServizi di questo PC aperti ai tuoi dispositivi:");
        for e in &s.exposed {
            match &e.only {
                None => println!("  porta {}  →  tutti", e.port),
                Some(o) => println!("  porta {}  →  solo {}", e.port, o.join(", ")),
            }
        }
    }
    if !s.forwards.is_empty() {
        println!("\nServizi degli altri dispositivi, aperti qui:");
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
    // un messaggio semplice, senza dettagli tecnici inutili
    if let Err(e) = run(Cli::parse()).await {
        eprintln!("Errore: {e:#}");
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
    let dir = folder(cli.cartella)?;
    match cli.cosa {
        Cosa::Crea { rete, nome } => {
            let password = if std::io::stdin().is_terminal() {
                println!("{PASSWORD_NOTE}");
                new_password()?
            } else {
                None
            };
            let recovery = Node::create(&dir, &rete, &nome, password.as_deref())?;
            println!(
                "Rete privata «{rete}» creata. Questo dispositivo è «{nome}», il proprietario.\n"
            );
            println!("CHIAVE DI RECUPERO (la vedi solo adesso):\n\n  {recovery}\n");
            println!(
                "Scrivila su carta e tienila lontano da questo PC. Serve se questo dispositivo si\nrompe o si perde. Chi ce l'ha può comandare la rete: non darla a nessuno.\n"
            );
            println!("Ora lancia «stray avvia» e, da un altro terminale, «stray invita».");
        }
        Cosa::Avvia => start(&dir).await?,
        Cosa::Entra { codice, nome } => {
            let code = match codice {
                Some(c) => c,
                None => ask("Codice dell'invito: ")?,
            };
            println!("Mi collego attraverso Tor: può servire qualche minuto…");
            let joined = Node::join(&dir, &code, &nome, |n| {
                println!(
                    "\n  Numero di controllo: {n}\n\nChi ti ha invitato deve vedere lo stesso numero. Se è diverso, premi Ctrl-C.\nAspetto la sua conferma…"
                );
            });
            let network = tokio::select! {
                r = joined => r?,
                _ = tokio::signal::ctrl_c() => bail!("interrotto"),
            };
            println!(
                "\nFatto: «{nome}» è nella rete privata «{network}». Ora lancia «stray avvia»."
            );
        }
        Cosa::Recupera => {
            let code = ask("Chiave di recupero: ")?;
            let password = new_password()?;
            Node::recover(&dir, &code, password.as_deref())?;
            println!(
                "Questo dispositivo è il nuovo proprietario. Lancia «stray avvia», poi togli quello\nperso con «stray togli NOME»."
            );
        }
        Cosa::Password => {
            // prova prima senza: se non c'e' ancora una password non va chiesta
            let old = match Node::set_password(&dir, None, None) {
                Ok(()) => None,
                Err(straylight::Error::PasswordNeeded) => Some(ask_password("Password attuale: ")?),
                Err(e) => return Err(e.into()),
            };
            println!("{PASSWORD_NOTE}");
            let new = new_password()?;
            Node::set_password(&dir, old.as_deref(), new.as_deref())?;
            println!(
                "{}",
                if new.is_some() {
                    "Fatto: da ora serve la password."
                } else {
                    "Fatto: nessuna password."
                }
            );
        }
        Cosa::Invita => invite(&dir).await?,
        Cosa::Lista => match control::call(&dir, &Command::Status).await? {
            Answer::Status(s) => show(&s),
            _ => bail!("risposta inattesa"),
        },
        Cosa::Togli { nome } => {
            let mut c = control::Client::open(&dir).await?;
            as_owner(&mut c, |p| Command::Remove(nome.clone(), p)).await?;
            println!(
                "«{nome}» è stato tolto e i suoi collegamenti sono chiusi.\nGli altri cambiano indirizzo da soli: quelli che «{nome}» conosceva non servono più.\nI dispositivi spenti lo sapranno quando tornano in rete. Ciò che «{nome}» ha già copiato resta suo."
            );
        }
        Cosa::Esponi {
            porta,
            solo,
            chiudi: false,
        } => {
            control::call(&dir, &Command::Expose(porta, solo.clone())).await?;
            let who = if solo.is_empty() {
                "da tutti i tuoi dispositivi, e solo da loro".into()
            } else {
                format!("solo da: {}", solo.join(", "))
            };
            println!(
                "La porta {porta} di questo PC è raggiungibile {who}.\nPer smettere: stray esponi {porta} --chiudi"
            );
        }
        Cosa::Esponi {
            porta,
            chiudi: true,
            ..
        } => {
            control::call(&dir, &Command::Unexpose(porta)).await?;
            println!("La porta {porta} non è più raggiungibile.");
        }
        Cosa::Collega {
            servizio,
            porta,
            chiudi,
        } => {
            let (device, port) = servizio
                .rsplit_once(':')
                .and_then(|(d, p)| Some((d.to_owned(), p.parse::<u16>().ok()?)))
                .context("scrivi il servizio come NOME:PORTA, per esempio pc-casa:8080")?;
            if chiudi {
                control::call(&dir, &Command::Disconnect(device, port)).await?;
                println!("Collegamento a {servizio} chiuso.");
            } else if let Answer::Forward(f) =
                control::call(&dir, &Command::Connect(device, port, porta)).await?
            {
                println!(
                    "{servizio} è aperto qui: 127.0.0.1:{}\nSe è una pagina web: http://127.0.0.1:{}\n\n{BROWSER_WARNING}",
                    f.local, f.local
                );
            }
        }
    }
    Ok(())
}

async fn start(dir: &Path) -> Result<()> {
    let node = Node::start(dir).await?;
    let name = node.status().network;
    println!("Rete privata «{name}», modalità Solo Tor. Mi collego a Tor…");
    let watch = {
        let node = node.clone();
        async move {
            let mut last = None;
            loop {
                let s = node.status();
                if last != Some(s.tor_ready) {
                    match (s.tor_ready, last) {
                        (true, _) => println!(
                            "Collegato. La rete è attiva finché lasci aperto questo programma."
                        ),
                        (false, Some(_)) => println!(
                            "Tor non è raggiungibile: i collegamenti sono fermi, non uso altre strade."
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
    println!("Fermato.");
    result
}

async fn invite(dir: &Path) -> Result<()> {
    let mut c = control::Client::open(dir).await?;
    let Answer::Invite(code) = as_owner(&mut c, Command::Invite).await? else {
        bail!("risposta inattesa")
    };
    if std::io::stdout().is_terminal() {
        qr(&code);
    }
    println!("Codice dell'invito: {code}\n");
    println!(
        "Sull'altro dispositivo: stray entra --nome NOME\nVale una volta, per 10 minuti. È un segreto: dallo solo a chi vuoi far entrare.\nAspetto… (Ctrl-C per annullare)"
    );
    let Answer::Candidate { name, number } = c.next().await? else {
        bail!("risposta inattesa")
    };
    println!("\n«{name}» chiede di entrare.\n\n  Numero di controllo: {number}\n");
    let ok = tokio::task::spawn_blocking(|| yes("L'altro schermo mostra lo stesso numero? [s/N] "))
        .await?
        .unwrap_or(false);
    c.ask(&Command::Confirm(ok)).await?;
    println!(
        "{}",
        if ok {
            format!("Fatto: «{name}» è nella rete.")
        } else {
            "Rifiutato. Nessuno è entrato.".into()
        }
    );
    Ok(())
}
