//! vork-media: a media server on vØrk storage that Jellyfin's clients can use.
//!
//! Every operation of the Jellyfin API it follows (`vork_jellyfin::OPERATIONS`)
//! is routed; those not done yet answer 501 with the operation's name, so a
//! client's log says what it missed. See docs/compat.md for what's done.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::Router as Axum;
use vork_jellyfin::operation::Router;
use vork_jellyfin::{Guid, API_VERSION, OPERATIONS};

mod api;
use vork_media_core::catalog;
mod socket;
mod state;
mod transcode;
mod vork;

const USAGE: &str = "usage: vork-media [options] --library NAME [--library NAME ...]

  --library NAME    a vØrk storage library to serve (repeat for more)
  --listen ADDR     where to listen (default 0.0.0.0:8096, Jellyfin's port)
  --base-url /PATH  serve under this path, as Jellyfin's BaseUrl (default none)
  --name NAME       the server's name in clients (default: the host's name)
  --data DIR        where it keeps its own state (default ./vork-media-data)
  --store DIR       the vØrk storage node's store (default: the usual one)
  --token-file F    this app's token for the node (default DATA/token)
  --user NAME       the name to sign in with (default: the OS user)
  --password-file F the password to sign in with (default: none asked)
  --web DIR         a Jellyfin web client build to serve at /web (jellyfin-web's dist)
  --ffmpeg PATH     ffmpeg for transcoding; ffprobe is looked for beside it (default ffmpeg)
  --vaapi DEVICE    the GPU to transcode with, or `none` (default /dev/dri/renderD128 if there)";

pub struct Config {
    pub listen: SocketAddr,
    pub base_url: String,
    pub name: String,
    pub id: Guid,
    pub user: String,
    pub password: Option<String>,
    pub libraries: Vec<String>,
    pub web: Option<PathBuf>,
    pub data: PathBuf,
}

pub struct App {
    pub config: Config,
    router: Router,
    pub vork: vork::Vork,
    pub catalog: RwLock<Arc<catalog::Catalog>>,
    pub state: state::State,
    pub transcoder: transcode::Transcoder,
    /// The token ffmpeg and ffprobe read files with (this process only).
    pub internal: String,
}

struct Args {
    listen: SocketAddr,
    base_url: String,
    name: Option<String>,
    data: PathBuf,
    store: Option<PathBuf>,
    token_file: Option<PathBuf>,
    web: Option<PathBuf>,
    ffmpeg: String,
    vaapi: Option<String>,
    user: Option<String>,
    password_file: Option<PathBuf>,
    libraries: Vec<String>,
}

fn args() -> Result<Args, String> {
    let mut a = Args {
        listen: "0.0.0.0:8096".parse().unwrap(),
        base_url: String::new(),
        name: None,
        data: PathBuf::from("vork-media-data"),
        store: None,
        token_file: None,
        web: None,
        ffmpeg: "ffmpeg".into(),
        vaapi: Some("/dev/dri/renderD128".into()),
        user: None,
        password_file: None,
        libraries: Vec::new(),
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = || it.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--listen" => a.listen = value()?.parse().map_err(|e| format!("--listen: {e}"))?,
            "--base-url" => a.base_url = value()?,
            "--name" => a.name = Some(value()?),
            "--data" => a.data = PathBuf::from(value()?),
            "--store" => a.store = Some(PathBuf::from(value()?)),
            "--token-file" => a.token_file = Some(PathBuf::from(value()?)),
            "--web" => a.web = Some(PathBuf::from(value()?)),
            "--ffmpeg" => a.ffmpeg = value()?,
            "--vaapi" => a.vaapi = Some(value()?).filter(|v| v != "none"),
            "--user" => a.user = Some(value()?),
            "--password-file" => a.password_file = Some(PathBuf::from(value()?)),
            "--library" => a.libraries.push(value()?),
            "-h" | "--help" => return Err(String::new()),
            _ => return Err(format!("unknown argument {arg}")),
        }
    }
    a.base_url = a.base_url.trim_end_matches('/').to_string();
    if !a.base_url.is_empty() && !a.base_url.starts_with('/') {
        return Err("--base-url must start with /".into());
    }
    if a.libraries.is_empty() {
        return Err("name at least one --library".into());
    }
    Ok(a)
}

/// The server's ID, made once and kept in the data folder: clients know a
/// server by it.
fn server_id(data: &std::path::Path) -> std::io::Result<Guid> {
    std::fs::create_dir_all(data)?;
    let file = data.join("server-id");
    if let Ok(s) = std::fs::read_to_string(&file) {
        if let Ok(id) = s.parse() {
            return Ok(id);
        }
    }
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| std::io::Error::other(e.to_string()))?;
    let id = Guid(b);
    std::fs::write(&file, id.to_string())?;
    Ok(id)
}

fn host_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok().map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "vork-media".into())
}

fn fail(msg: String) -> ! {
    eprintln!("{msg}");
    std::process::exit(1);
}

#[tokio::main]
async fn main() {
    let a = match args() {
        Ok(a) => a,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("{e}");
            }
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    };
    let id = server_id(&a.data).unwrap_or_else(|e| fail(format!("data folder {}: {e}", a.data.display())));
    let token_file = a.token_file.clone().unwrap_or_else(|| a.data.join("token"));
    let token = std::fs::read_to_string(&token_file)
        .map(|t| t.trim().to_string())
        .unwrap_or_else(|e| fail(format!("app token {}: {e} (make one with `vork-storage app add`)", token_file.display())));
    let password = a.password_file.as_ref().map(|f| {
        std::fs::read_to_string(f).map(|p| p.trim_end_matches(['\r', '\n']).to_string()).unwrap_or_else(|e| fail(format!("password file {}: {e}", f.display())))
    });
    let user = a.user.clone().or_else(|| std::env::var("USERNAME").ok()).or_else(|| std::env::var("USER").ok()).unwrap_or_else(|| "vork".into());
    let store = a.store.clone().unwrap_or_else(libvork::default_store_dir);
    let config = Config {
        listen: a.listen,
        base_url: a.base_url.clone(),
        name: a.name.clone().unwrap_or_else(host_name),
        id,
        user,
        password,
        libraries: a.libraries.clone(),
        web: a.web.clone(),
        data: a.data.clone(),
    };
    let vaapi = a.vaapi.clone().filter(|d| std::path::Path::new(d).exists());
    let mut internal = [0u8; 24];
    let _ = getrandom::fill(&mut internal);
    let app = Arc::new(App {
        config,
        router: Router::new(OPERATIONS),
        vork: vork::Vork::new(store, token),
        catalog: RwLock::new(Arc::new(catalog::Catalog::default())),
        state: state::State::open(&a.data),
        transcoder: transcode::Transcoder::new(a.ffmpeg.clone(), vaapi.clone(), a.data.join("transcode")),
        internal: internal.iter().map(|b| format!("{b:02x}")).collect(),
    });
    eprintln!("transcoding with {}", vaapi.as_deref().map(|d| format!("VAAPI ({d})")).unwrap_or_else(|| "the CPU".into()));
    {
        let app = app.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                app.transcoder.tend().await;
            }
        });
    }
    if let Err(e) = refresh(&app).await {
        fail(format!("reading the libraries: {e}"));
    }
    for ns in app.config.libraries.clone() {
        tokio::spawn(follow(app.clone(), ns));
    }
    let listener = tokio::net::TcpListener::bind(a.listen).await.unwrap_or_else(|e| fail(format!("listen {}: {e}", a.listen)));
    eprintln!(
        "vork-media {} (Jellyfin API {API_VERSION}, {} operations) on http://{}{}; {} items",
        env!("CARGO_PKG_VERSION"),
        OPERATIONS.len(),
        a.listen,
        app.config.base_url,
        app.catalog.read().unwrap().items.len()
    );
    let svc = Axum::new().fallback(handle).with_state(app.clone());
    if let Err(e) = axum::serve(listener, svc).with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await
    {
        eprintln!("server: {e}");
    }
    app.state.flush();
}

/// Reads every library and builds the catalog anew.
async fn refresh(app: &App) -> Result<(), String> {
    let mut libs = Vec::new();
    for ns in &app.config.libraries {
        libs.push((ns.clone(), app.vork.records(ns).await?));
    }
    let cat = catalog::Catalog::build(&libs);
    *app.catalog.write().unwrap() = Arc::new(cat);
    Ok(())
}

/// Rebuilds the catalog when a library changes (a few seconds after, so a
/// burst of changes is one rebuild).
async fn follow(app: Arc<App>, ns: String) {
    let mut since = 0;
    loop {
        match app.vork.watch(&ns, since, 60_000).await {
            Ok(count) if count != since => {
                let first = since == 0;
                since = count;
                if first {
                    continue;
                }
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                match refresh(&app).await {
                    Ok(()) => eprintln!("{ns} changed: {} items", app.catalog.read().unwrap().items.len()),
                    Err(e) => eprintln!("{ns}: {e}"),
                }
            }
            Ok(_) => {}
            Err(e) => {
                eprintln!("watching {ns}: {e}");
                tokio::time::sleep(std::time::Duration::from_secs(10)).await;
            }
        }
    }
}

/// Every request, logged with its answer: what clients ask for, and what is
/// still missing, is read from this. Web client files are not logged.
async fn handle(State(app): State<Arc<App>>, req: Request) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let agent = if path.ends_with(".m3u8") || path.ends_with(".ts") {
        // Which variant: its size, bitrate and codec (not the token).
        let q = req.uri().query().unwrap_or("");
        let variant: Vec<&str> = q
            .split('&')
            .filter(|p| ["MaxHeight=", "VideoBitrate=", "VideoCodec="].iter().any(|k| p.len() > k.len() && p[..k.len()].eq_ignore_ascii_case(k)))
            .collect();
        let ua = if path.ends_with(".m3u8") { req.headers().get(header::USER_AGENT).and_then(|v| v.to_str().ok()) } else { None };
        format!(" {{{}}}{}", variant.join(" "), ua.map(|a| format!(" [{a}]")).unwrap_or_default())
    } else {
        String::new()
    };
    let started = std::time::Instant::now();
    let response = route(app, req).await;
    let lower = path.to_ascii_lowercase();
    if !lower.contains("/web/") {
        eprintln!("{method} {path} {} {}ms{agent}", response.status().as_u16(), started.elapsed().as_millis());
    }
    response
}

async fn route(app: Arc<App>, req: Request) -> Response {
    let path = req.uri().path();
    let base = &app.config.base_url;
    // Jellyfin serves under its base URL only; a bare `/` goes to the web client.
    let rest = if base.is_empty() {
        Some(path)
    } else if path.len() >= base.len() && path[..base.len()].eq_ignore_ascii_case(base) {
        Some(&path[base.len()..])
    } else {
        None
    };
    let Some(rest) = rest.map(|r| if r.is_empty() { "/" } else { r }) else {
        return api::status(StatusCode::NOT_FOUND, "no such path");
    };
    if req.method() == Method::OPTIONS {
        return cors(StatusCode::NO_CONTENT.into_response());
    }
    if let Some(dir) = &app.config.web {
        if rest == "/" {
            return Redirect::to(&format!("{base}/web/")).into_response();
        }
        if rest.len() >= 4 && rest[..4].eq_ignore_ascii_case("/web") && (rest.len() == 4 || rest.as_bytes()[4] == b'/') {
            return web_file(dir, &rest[4..]).await;
        }
    }
    let matched = match app.router.find(req.method().as_str(), rest) {
        Ok(m) => m,
        Err(true) => return api::status(StatusCode::METHOD_NOT_ALLOWED, "method not allowed"),
        Err(false) => return api::status(StatusCode::NOT_FOUND, "no such path"),
    };
    cors(api::answer(app.clone(), matched, req).await)
}

/// A file of the web client: `rel` is the path after `/web`. Only plain
/// names below `dir` are served; `/` and folders give their index.html.
async fn web_file(dir: &std::path::Path, rel: &str) -> Response {
    let mut path = dir.to_path_buf();
    for part in rel.split('/').filter(|p| !p.is_empty()) {
        let Ok(part) = percent_decode(part) else {
            return api::status(StatusCode::BAD_REQUEST, "bad path");
        };
        if part == "." || part == ".." || part.contains(['/', '\\']) {
            return api::status(StatusCode::BAD_REQUEST, "bad path");
        }
        path.push(part);
    }
    if tokio::fs::metadata(&path).await.map(|m| m.is_dir()).unwrap_or(false) {
        path.push("index.html");
    }
    match tokio::fs::read(&path).await {
        Ok(bytes) => {
            let kind = match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
                "html" => "text/html; charset=utf-8",
                "js" | "mjs" => "text/javascript; charset=utf-8",
                "css" => "text/css; charset=utf-8",
                "json" | "map" => "application/json",
                "svg" => "image/svg+xml",
                "png" => "image/png",
                "jpg" | "jpeg" => "image/jpeg",
                "gif" => "image/gif",
                "ico" => "image/x-icon",
                "webp" => "image/webp",
                "woff" => "font/woff",
                "woff2" => "font/woff2",
                "ttf" => "font/ttf",
                "wasm" => "application/wasm",
                "txt" => "text/plain; charset=utf-8",
                "xml" => "application/xml",
                "webmanifest" => "application/manifest+json",
                _ => "application/octet-stream",
            };
            ([(header::CONTENT_TYPE, kind)], bytes).into_response()
        }
        Err(_) => api::status(StatusCode::NOT_FOUND, "no such file"),
    }
}

fn percent_decode(s: &str) -> Result<String, ()> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = s.get(i + 1..i + 3).ok_or(())?;
            out.push(u8::from_str_radix(h, 16).map_err(|_| ())?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| ())
}

/// The address clients reach this server at: the one they used (clients
/// switch to the advertised address, so it must not be `0.0.0.0`).
pub fn local_address(app: &App, headers: &HeaderMap) -> String {
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .map(str::to_string)
        .unwrap_or_else(|| app.config.listen.to_string());
    format!("http://{host}{}", app.config.base_url)
}

/// Jellyfin allows any origin (its web client may be served elsewhere).
fn cors(mut r: Response) -> Response {
    let h = r.headers_mut();
    h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    h.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static("*"));
    h.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, POST, DELETE, PUT, OPTIONS"));
    r
}
