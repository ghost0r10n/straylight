//! Local demo: a "home PC" and a "laptop" in one program, over real Tor. Uses 127.0.0.1 and a
//! temporary folder. `demo 7777 ADDRESS` opens the page on a second address too.
use anyhow::{Context, Result, bail};
use axum::extract::{Path, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Serialize;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use straylight::Node;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

#[derive(Clone, Default, Serialize)]
struct View {
    /// off, starting, on
    pc: &'static str,
    /// out, joining, confirm, waiting, starting, in, removed
    laptop: &'static str,
    tor_pc: String,
    tor_laptop: String,
    recovery_key: String,
    code: String,
    number_pc: String,
    number_laptop: String,
    photos: bool,
    port: Option<u16>,
    linked: bool,
    error: String,
}
#[derive(Default)]
struct Demo {
    view: View,
    pc: Option<Node>,
    laptop: Option<Node>,
    confirm: Option<oneshot::Sender<bool>>,
    /// the same question, on the laptop
    same: Option<oneshot::Sender<bool>>,
    /// changes at every restart, so old work does not touch the new state
    run: u32,
    laptops: u32,
}
#[derive(Clone)]
struct App {
    demo: Arc<Mutex<Demo>>,
    dir: Arc<tempfile::TempDir>,
    /// accepted `Host` names
    hosts: Arc<Vec<String>>,
    photos_port: u16,
}
impl App {
    fn lock(&self) -> MutexGuard<'_, Demo> {
        self.demo
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    /// Only if this is still the same run.
    fn update(&self, run: u32, f: impl FnOnce(&mut Demo)) -> bool {
        let mut d = self.lock();
        let same = d.run == run;
        if same {
            f(&mut d);
        }
        same
    }
    fn folder(&self, name: &str, run: u32) -> std::path::PathBuf {
        self.dir.path().join(format!("{name}-{run}"))
    }
    fn background(
        &self,
        run: u32,
        on_error: fn(&mut Demo),
        f: impl Future<Output = Result<()>> + Send + 'static,
    ) {
        let me = self.clone();
        tokio::spawn(async move {
            if let Err(e) = f.await {
                me.update(run, |d| {
                    d.view.error = e.to_string();
                    on_error(d);
                });
            }
        });
    }
}

const PC: &str = "home-pc";
const LAPTOP: &str = "laptop";

async fn act(app: &App, what: &str) -> Result<()> {
    let (run, pc, laptop) = {
        let mut d = app.lock();
        d.view.error.clear();
        (d.run, d.pc.clone(), d.laptop.clone())
    };
    match what {
        "create" => {
            app.update(run, |d| d.view.pc = "starting");
            let me = app.clone();
            app.background(run, |d| d.view.pc = "off", async move {
                let dir = me.folder(PC, run);
                let recovery = Node::create(&dir, "home", PC, None)?;
                let node = Node::start(&dir).await?;
                let kept = me.update(run, |d| {
                    d.view.recovery_key = recovery;
                    d.view.pc = "on";
                    d.pc = Some(node.clone());
                });
                if !kept {
                    node.shutdown().await;
                }
                Ok(())
            });
        }
        "invite" => {
            let inv = pc.context("create the network first")?.invite(None).await?;
            app.update(run, |d| {
                d.view.code = inv.code();
                d.view.laptop = "out";
            });
            let me = app.clone();
            app.background(run, forget_invite, async move {
                let c = inv.wait().await?;
                let (tx, rx) = oneshot::channel();
                me.update(run, |d| {
                    d.view.number_pc = c.number().into();
                    d.confirm = Some(tx);
                });
                if rx.await.unwrap_or(false) {
                    c.accept().await?
                } else {
                    c.refuse().await
                }
                me.update(run, forget_invite);
                Ok(())
            });
        }
        "join" => {
            let (code, n) = {
                let mut d = app.lock();
                if d.view.code.is_empty() {
                    bail!("an invite from the home PC is needed");
                }
                d.laptops += 1;
                d.view.laptop = "joining";
                (d.view.code.clone(), d.laptops)
            };
            let me = app.clone();
            app.background(
                run,
                |d| {
                    d.view.laptop = "out";
                    d.view.number_laptop.clear();
                },
                async move {
                    if let Some(old) = laptop {
                        old.shutdown().await;
                    }
                    let dir = me.folder(LAPTOP, run * 1000 + n);
                    let shown = me.clone();
                    let same = move |number| {
                        let (tx, rx) = oneshot::channel();
                        shown.update(run, |d| {
                            d.view.number_laptop = number;
                            d.view.laptop = "confirm";
                            d.same = Some(tx);
                        });
                        async { rx.await.unwrap_or(false) }
                    };
                    Node::join(&dir, &code, LAPTOP, |_| {}, same).await?;
                    me.update(run, |d| {
                        d.view.laptop = "starting";
                        d.view.number_laptop.clear();
                    });
                    // the joining link must let go of the folder first
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    let node = Node::start(&dir).await?;
                    if !me.update(run, |d| {
                        d.laptop = Some(node.clone());
                        d.view.laptop = "in";
                    }) {
                        node.shutdown().await;
                    }
                    Ok(())
                },
            );
        }
        "confirm" | "refuse" => {
            let tx = app
                .lock()
                .confirm
                .take()
                .context("nobody is asking to join")?;
            let _ = tx.send(what == "confirm");
        }
        "same" | "differs" => {
            let mut d = app.lock();
            let tx = d.same.take().context("the laptop is not joining")?;
            let _ = tx.send(what == "same");
            d.view.laptop = "waiting";
        }
        "photos" => {
            let pc = pc.context("create the network first")?;
            let on = !app.lock().view.photos;
            if on {
                pc.expose(app.photos_port)?
            } else {
                pc.unexpose(app.photos_port)?
            }
            app.update(run, |d| d.view.photos = on);
        }
        "look" => {
            let f = laptop
                .context("the laptop is not in the network")?
                .connect(PC, app.photos_port, None)
                .await?;
            app.update(run, |d| d.view.port = Some(f.local));
        }
        "remove" => {
            pc.context("create the network first")?
                .remove(LAPTOP, None)
                .await?;
            app.update(run, |d| d.view.laptop = "removed");
        }
        "restart" => {
            {
                let mut d = app.lock();
                *d = Demo {
                    run: run + 1,
                    ..fresh()
                };
            }
            for n in [pc, laptop].into_iter().flatten() {
                n.shutdown().await;
            }
        }
        _ => bail!("unknown action"),
    }
    Ok(())
}
fn fresh() -> Demo {
    Demo {
        view: View {
            pc: "off",
            laptop: "out",
            ..View::default()
        },
        ..Demo::default()
    }
}
fn forget_invite(d: &mut Demo) {
    d.view.code.clear();
    d.view.number_pc.clear();
    d.confirm = None;
}

async fn action(State(app): State<App>, Path(what): Path<String>) -> Response {
    match act(&app, &what).await {
        Ok(()) => view(State(app)).await.into_response(),
        Err(e) => {
            app.lock().view.error = e.to_string();
            (StatusCode::CONFLICT, view(State(app)).await).into_response()
        }
    }
}
async fn view(State(app): State<App>) -> Json<View> {
    let d = app.lock();
    let mut v = d.view.clone();
    let tor = |n: &Option<Node>| n.as_ref().map(|n| n.status().tor).unwrap_or_default();
    (v.tor_pc, v.tor_laptop) = (tor(&d.pc), tor(&d.laptop));
    v.linked = d.pc.as_ref().is_some_and(|n| {
        n.status()
            .devices
            .iter()
            .any(|x| x.name == LAPTOP && x.connected)
    });
    Json(v)
}
/// Another site open in the browser must not drive the demo.
async fn only_this_page(State(app): State<App>, r: Request, next: Next) -> Response {
    let host = r
        .headers()
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or_default();
    let ours = app.hosts.iter().any(|h| h == host);
    if !ours || (r.method() != "GET" && !r.headers().contains_key("x-straylight-demo")) {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(r).await
}

/// Drawn landscapes, one per number.
async fn photo(Path(n): Path<u32>) -> Response {
    let scenes = [
        ("#ffd9a0", "#ff9e6d", "#fff3c9", "#5d6b9c", "#38436b"),
        ("#bfe3f2", "#7fbfe0", "#ffffff", "#5f9a78", "#2f6650"),
        ("#f6c6d0", "#c58bb8", "#ffe9d6", "#6b5a8c", "#3d3560"),
        ("#d8efe0", "#9fd3c4", "#fffbe0", "#4c8a8b", "#24565f"),
        ("#27375e", "#4a5c92", "#f7f1cf", "#1d2946", "#121a30"),
        ("#fbe7a8", "#f4b860", "#ffffff", "#b5793f", "#74472a"),
    ];
    let Some((top, low, sun, far, near)) = scenes.get(n as usize) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let (x, y, k) = (90 + n * 43 % 240, 70 + n * 29 % 60, n * 17 % 50);
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 300"><defs><linearGradient id="c" x2="0" y2="1"><stop stop-color="{top}"/><stop offset="1" stop-color="{low}"/></linearGradient></defs><rect width="400" height="300" fill="url(#c)"/><circle cx="{x}" cy="{y}" r="26" fill="{sun}"/><path d="M0 {a}L70 {b}L130 {a}L215 {c}L300 {a}L350 {b}L400 {a}V300H0Z" fill="{far}"/><path d="M0 {d}Q100 {e} 200 {d}T400 {d}V300H0Z" fill="{near}"/></svg>"#,
        a = 200 - k / 3,
        b = 150 - k / 2,
        c = 110 + k,
        d = 235 - k / 4,
        e = 195 + k / 2,
    );
    (
        [
            (header::CONTENT_TYPE, "image/svg+xml"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        svg,
    )
        .into_response()
}

/// Fetches the photo through the port opened on the laptop, over real Tor.
async fn arrived(State(app): State<App>, Path(n): Path<u32>) -> Response {
    let Some(port) = app.lock().view.port else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match tokio::time::timeout(Duration::from_secs(60), fetch(port, n)).await {
        Ok(Ok(svg)) => (
            [
                (header::CONTENT_TYPE, "image/svg+xml"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            svg,
        )
            .into_response(),
        _ => StatusCode::BAD_GATEWAY.into_response(),
    }
}
#[allow(clippy::disallowed_methods)] // 127.0.0.1 only
async fn fetch(port: u16, n: u32) -> Result<String> {
    let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
    let ask = format!("GET /photo/{n} HTTP/1.1\r\nHost: {PC}\r\nConnection: close\r\n\r\n");
    c.write_all(ask.as_bytes()).await?;
    let mut all = String::new();
    c.read_to_string(&mut all).await?;
    match all.split_once("\r\n\r\n") {
        Some((head, svg)) if head.starts_with("HTTP/1.1 200") && svg.ends_with("</svg>") => {
            Ok(svg.into())
        }
        _ => bail!("photo did not arrive"),
    }
}

#[allow(clippy::disallowed_methods)] // the demo page, not the private network
async fn listen(ip: IpAddr, port: u16) -> Result<(TcpListener, u16)> {
    let l = TcpListener::bind((ip, port)).await.with_context(|| {
        format!("cannot use {ip}:{port}: try another port, for example `demo 7788`")
    })?;
    let p = l.local_addr()?.port();
    Ok((l, p))
}

#[tokio::main]
async fn main() -> Result<()> {
    let filter = tracing_subscriber::EnvFilter::try_from_env("STRAYLIGHT_LOG")
        .unwrap_or_else(|_| "off,straylight=warn".into());
    tracing_subscriber::fmt().with_env_filter(filter).init();
    let port = std::env::args()
        .nth(1)
        .map_or(Ok(7777), |p| p.parse())
        .context("the port must be a number")?;
    let other: Option<IpAddr> = std::env::args()
        .nth(2)
        .map(|a| a.parse())
        .transpose()
        .context("the second value must be an IP address")?;
    if other.is_some_and(|ip| ip.is_unspecified()) {
        bail!("pick one specific address: the demo will not open on every network");
    }
    let home = IpAddr::from(Ipv4Addr::LOCALHOST);
    let (page, port) = listen(home, port).await?;
    let (photos, photos_port) = listen(home, 0).await?;
    let mut hosts = vec![format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    let mut second = None;
    if let Some(ip) = other {
        second = Some(listen(ip, port).await?.0);
        hosts.push(SocketAddr::new(ip, port).to_string());
    }
    let gallery = Router::new().route("/photo/{n}", get(photo));
    tokio::spawn(async move { axum::serve(photos, gallery).await });
    let dir = tempfile::Builder::new()
        .prefix("straylight-demo-")
        .tempdir()?;
    let app = App {
        demo: Arc::new(Mutex::new(fresh())),
        dir: Arc::new(dir),
        hosts: Arc::new(hosts),
        photos_port,
    };
    let router = Router::new()
        .route("/", get(|| async { Html(include_str!("page.html")) }))
        .route("/state", get(view))
        .route("/photo/{n}", get(arrived))
        .route("/action/{name}", post(action))
        .layer(middleware::from_fn_with_state(app.clone(), only_this_page))
        .with_state(app.clone());
    println!("Open http://127.0.0.1:{port} in your browser. Ctrl-C to stop.");
    if let Some(l) = second {
        println!(
            "Also open on http://{}: anyone who can reach this address can press the buttons.",
            l.local_addr()?
        );
        let router = router.clone();
        tokio::spawn(async move { axum::serve(l, router).await });
    }
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        r = axum::serve(page, router) => r?,
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
    let _ = act(&app, "restart").await;
    Ok(())
}
