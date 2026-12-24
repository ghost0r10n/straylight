//! Local demo of the group: four devices inside one program, each with its own Tor,
//! talking through the real library. The page is on 127.0.0.1 and everything stays in a
//! temporary folder that is deleted on exit. Only if whoever starts it asks for it, the
//! page also opens on a second address: `chat 7777 ADDRESS`.
use anyhow::{Context, Result, bail};
use axum::extract::{DefaultBodyLimit, Path, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Serialize;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use straylight::Node;
use straylight_group::{Group, Member, Message};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

/// The first one creates the network.
const NAMES: [&str; 4] = ["casa", "anna", "bruno", "carla"];

#[derive(Clone, Copy, Default, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Phase {
    /// not in the network
    #[default]
    Out,
    /// something is going on
    Busy,
    On,
    Off,
    Removed,
}
#[derive(Clone, Default, Serialize)]
struct View {
    name: &'static str,
    phase: Phase,
    /// what is going on, in words
    doing: &'static str,
    tor: String,
    error: String,
    members: Vec<Member>,
    messages: Vec<Message>,
}
#[derive(Default)]
struct Pc {
    view: View,
    dir: PathBuf,
    on: Option<(Node, Group)>,
}
struct App {
    pcs: Mutex<Vec<Pc>>,
    dir: tempfile::TempDir,
    /// one invite at a time
    inviting: tokio::sync::Mutex<u32>,
    /// names the page may be called by
    hosts: Vec<String>,
}
impl App {
    fn lock(&self) -> MutexGuard<'_, Vec<Pc>> {
        self.pcs.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn doing(&self, who: usize, what: &'static str) {
        self.lock()[who].view.doing = what;
    }
    /// Takes a device for some work, if it is in one of these phases.
    fn take(&self, who: usize, from: &[Phase], what: &'static str) -> Result<Phase> {
        let v = &mut self.lock()[who].view;
        if !from.contains(&v.phase) {
            bail!("{}: non si può fare adesso", v.name);
        }
        v.error.clear();
        v.doing = what;
        Ok(std::mem::replace(&mut v.phase, Phase::Busy))
    }
    fn node(&self, who: usize) -> Option<Node> {
        self.lock()[who].on.as_ref().map(|(n, _)| n.clone())
    }
    /// Work that goes on after the answer. If it fails the page says so.
    fn background(
        self: &Arc<Self>,
        who: usize,
        after_error: Phase,
        f: impl Future<Output = Result<Phase>> + Send + 'static,
    ) {
        let me = self.clone();
        tokio::spawn(async move {
            let r = f.await;
            let v = &mut me.lock()[who].view;
            v.doing = "";
            v.phase = r.unwrap_or_else(|e| {
                v.error = e.to_string();
                after_error
            });
        });
    }
    async fn start(&self, who: usize) -> Result<Phase> {
        self.doing(who, "si collega a Tor");
        let dir = self.lock()[who].dir.clone();
        let node = Node::start(&dir).await?;
        let group = Group::open(&node)?;
        self.lock()[who].on = Some((node, group));
        Ok(Phase::On)
    }
    async fn stop(&self, who: usize) {
        self.refresh();
        let on = self.lock()[who].on.take();
        if let Some((node, group)) = on {
            drop(group);
            node.shutdown().await;
        }
        let v = &mut self.lock()[who].view;
        v.tor.clear();
        v.members.iter_mut().for_each(|m| m.here = false);
    }
    /// The whole invite, with the two numbers compared by the program.
    async fn invite(&self, who: usize) -> Result<Phase> {
        self.doing(who, "aspetta il suo turno");
        let mut n = self.inviting.lock().await;
        *n += 1;
        self.stop(who).await; // an earlier life, if it had been removed
        let dir = self.dir.path().join(format!("{}-{n}", NAMES[who]));
        self.lock()[who].dir.clone_from(&dir);
        self.doing(who, "entra con un invito");
        let invite = self.node(0).context("casa è spenta")?.invite(None).await?;
        let code = invite.code();
        let (tx, rx) = oneshot::channel();
        let mut tx = Some(tx);
        let host = async {
            let c = invite.wait().await?;
            if rx.await.ok().as_deref() != Some(c.number()) {
                c.refuse().await;
                bail!("i due numeri non sono uguali");
            }
            Ok(c.accept().await?)
        };
        let guest = async {
            Node::join(&dir, &code, NAMES[who], move |number| {
                if let Some(tx) = tx.take() {
                    let _ = tx.send(number.to_string());
                }
            })
            .await
            .context("l'invito non è andato a buon fine")
        };
        tokio::try_join!(host, guest)?;
        // the link used to join must let go of the folder first
        tokio::time::sleep(Duration::from_secs(2)).await;
        self.start(who).await
    }
    /// Copies what each device knows into what the page shows.
    fn refresh(&self) {
        for pc in self.lock().iter_mut() {
            if let Some((node, group)) = &pc.on {
                pc.view.tor = node.status().tor;
                pc.view.members = group.members();
                pc.view.messages = group.messages();
            }
        }
    }
}

async fn act(app: &Arc<App>, what: &str, who: &str, text: &str) -> Result<()> {
    let i = NAMES.iter().position(|n| *n == who).context("chi?")?;
    let me = app.clone();
    match what {
        "create" => {
            app.take(0, &[Phase::Out], "crea la rete")?;
            app.background(0, Phase::Out, async move {
                let dir = me.dir.path().join(NAMES[0]);
                me.lock()[0].dir.clone_from(&dir);
                Node::create(&dir, "gruppo", NAMES[0], None)?;
                me.start(0).await
            });
        }
        "invite" => {
            if i == 0 || app.node(0).is_none() {
                bail!("per invitare, casa deve essere accesa");
            }
            app.take(i, &[Phase::Out, Phase::Removed], "entra con un invito")?;
            app.background(i, Phase::Out, async move { me.invite(i).await });
        }
        "remove" => {
            let home = app.node(0).filter(|_| i != 0);
            let home = home.context("per togliere qualcuno, casa deve essere accesa")?;
            let before = app.take(i, &[Phase::On, Phase::Off], "viene tolto")?;
            app.background(i, before, async move {
                home.remove(NAMES[i], None).await?;
                Ok(Phase::Removed)
            });
        }
        "off" => {
            app.take(i, &[Phase::On], "si spegne")?;
            app.background(i, Phase::Off, async move {
                me.stop(i).await;
                Ok(Phase::Off)
            });
        }
        "on" => {
            app.take(i, &[Phase::Off], "si accende")?;
            app.background(i, Phase::Off, async move { me.start(i).await });
        }
        "say" => {
            let text = text.trim();
            if text.is_empty() {
                bail!("scrivi qualcosa");
            }
            let pcs = app.lock();
            let pc = &pcs[i];
            let on = pc.on.as_ref().filter(|_| pc.view.phase == Phase::On);
            on.context("è spento")?.1.say("chat", text)?;
        }
        _ => bail!("azione sconosciuta"),
    }
    Ok(())
}

type Shared = State<Arc<App>>;
async fn action(
    State(app): Shared,
    Path((what, who)): Path<(String, String)>,
    text: String,
) -> Response {
    match act(&app, &what, &who, &text).await {
        Ok(()) => view(State(app)).await.into_response(),
        Err(e) => (StatusCode::CONFLICT, e.to_string()).into_response(),
    }
}
async fn view(State(app): Shared) -> Json<Vec<View>> {
    app.refresh();
    Json(app.lock().iter().map(|p| p.view.clone()).collect())
}
/// Another site open in the browser must not be able to drive the demo.
async fn only_this_page(State(app): Shared, r: Request, next: Next) -> Response {
    let host = r.headers().get(header::HOST);
    let host = host.and_then(|h| h.to_str().ok()).unwrap_or_default();
    let ours = app.hosts.iter().any(|h| h == host);
    if !ours || (r.method() != "GET" && !r.headers().contains_key("x-straylight-demo")) {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(r).await
}

#[allow(clippy::disallowed_methods)] // the demo page, not the private network
async fn listen(ip: IpAddr, port: u16) -> Result<TcpListener> {
    TcpListener::bind((ip, port))
        .await
        .with_context(|| format!("cannot use {ip}:{port}: try another port"))
}

#[tokio::main]
async fn main() -> Result<()> {
    let filter = tracing_subscriber::EnvFilter::try_from_env("STRAYLIGHT_LOG")
        .unwrap_or_else(|_| "off,straylight=warn,straylight_group=warn".into());
    tracing_subscriber::fmt().with_env_filter(filter).init();
    let mut args = std::env::args().skip(1);
    let port = args.next().map_or(Ok(7777), |p| p.parse());
    let port: u16 = port.context("the port must be a number")?;
    let other: Option<IpAddr> = args.next().map(|a| a.parse()).transpose()?;
    if other.is_some_and(|ip| ip.is_unspecified()) {
        bail!("pick one specific address: the demo will not open on every network");
    }
    let page = listen(Ipv4Addr::LOCALHOST.into(), port).await?;
    let mut hosts = vec![format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    let mut second = None;
    if let Some(ip) = other {
        second = Some(listen(ip, port).await?);
        hosts.push(SocketAddr::new(ip, port).to_string());
    }
    let pc = |name| Pc {
        view: View {
            name,
            ..View::default()
        },
        ..Pc::default()
    };
    let app = Arc::new(App {
        pcs: Mutex::new(NAMES.map(pc).into()),
        dir: tempfile::Builder::new()
            .prefix("straylight-chat-")
            .tempdir()?,
        inviting: tokio::sync::Mutex::new(0),
        hosts,
    });
    let font = || async {
        let font = include_bytes!("shantell.woff2").as_slice();
        ([(header::CONTENT_TYPE, "font/woff2")], font)
    };
    let router = Router::new()
        .route("/", get(|| async { Html(include_str!("page.html")) }))
        .route("/shantell.woff2", get(font))
        .route("/state", get(view))
        .route("/do/{what}/{who}", post(action))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::from_fn_with_state(app.clone(), only_this_page))
        .with_state(app.clone());
    println!("Open http://127.0.0.1:{port} in your browser. Ctrl-C to stop.");
    if let Some(l) = second {
        let at = l.local_addr()?;
        println!("Also on http://{at}: anyone who can reach this address can press the buttons.");
        let router = router.clone();
        tokio::spawn(async move { axum::serve(l, router).await });
    }
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        r = axum::serve(page, router) => r?,
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
    for i in 0..NAMES.len() {
        app.stop(i).await;
    }
    Ok(())
}
