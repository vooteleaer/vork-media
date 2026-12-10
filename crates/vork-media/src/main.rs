//! vork-media: a media server on vØrk storage that Jellyfin's clients can use.
//!
//! Every operation of the Jellyfin API it follows (`vork_jellyfin::OPERATIONS`)
//! is routed; those not done yet answer 501 with the operation's name, so a
//! client's log says what it missed. See docs/compat.md for what's done.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Router as Axum;
use serde_json::{json, Value};
use vork_jellyfin::operation::{Matched, Router};
use vork_jellyfin::{models, Guid, API_VERSION, OPERATIONS};

const USAGE: &str = "usage: vork-media [--listen ADDR] [--base-url /PATH] [--name NAME] [--data DIR]

  --listen ADDR     where to listen (default 0.0.0.0:8096, Jellyfin's port)
  --base-url /PATH  serve under this path, as Jellyfin's BaseUrl (default none)
  --name NAME       the server's name in clients (default: the host's name)
  --data DIR        where it keeps its own state (default ./vork-media-data)";

struct Config {
    listen: SocketAddr,
    base_url: String,
    name: String,
    id: Guid,
}

struct App {
    config: Config,
    router: Router,
}

fn args() -> Result<(SocketAddr, String, Option<String>, PathBuf), String> {
    let mut listen: SocketAddr = "0.0.0.0:8096".parse().unwrap();
    let mut base_url = String::new();
    let mut name = None;
    let mut data = PathBuf::from("vork-media-data");
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut value = || it.next().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--listen" => listen = value()?.parse().map_err(|e| format!("--listen: {e}"))?,
            "--base-url" => base_url = value()?,
            "--name" => name = Some(value()?),
            "--data" => data = PathBuf::from(value()?),
            "-h" | "--help" => return Err(String::new()),
            _ => return Err(format!("unknown argument {a}")),
        }
    }
    let base_url = base_url.trim_end_matches('/').to_string();
    if !base_url.is_empty() && !base_url.starts_with('/') {
        return Err("--base-url must start with /".into());
    }
    Ok((listen, base_url, name, data))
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

#[tokio::main]
async fn main() {
    let (listen, base_url, name, data) = match args() {
        Ok(a) => a,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("{e}");
            }
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    };
    let id = match server_id(&data) {
        Ok(id) => id,
        Err(e) => {
            eprintln!("data folder {}: {e}", data.display());
            std::process::exit(1);
        }
    };
    let config = Config { listen, base_url, name: name.unwrap_or_else(host_name), id };
    let app = Arc::new(App { config, router: Router::new(OPERATIONS) });
    let listener = match tokio::net::TcpListener::bind(listen).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("listen {listen}: {e}");
            std::process::exit(1);
        }
    };
    eprintln!(
        "vork-media {} (Jellyfin API {API_VERSION}, {} operations) on http://{listen}{}",
        env!("CARGO_PKG_VERSION"),
        OPERATIONS.len(),
        app.config.base_url
    );
    let svc = Axum::new().fallback(handle).with_state(app);
    if let Err(e) = axum::serve(listener, svc).with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await
    {
        eprintln!("server: {e}");
    }
}

async fn handle(State(app): State<Arc<App>>, req: Request) -> Response {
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
        return status(StatusCode::NOT_FOUND, "no such path");
    };
    if req.method() == Method::OPTIONS {
        return cors(StatusCode::NO_CONTENT.into_response());
    }
    let matched = match app.router.find(req.method().as_str(), rest) {
        Ok(m) => m,
        Err(true) => return status(StatusCode::METHOD_NOT_ALLOWED, "method not allowed"),
        Err(false) => return status(StatusCode::NOT_FOUND, "no such path"),
    };
    cors(answer(&app, &matched, &req))
}

/// The answer to one matched operation.
fn answer(app: &App, m: &Matched, req: &Request) -> Response {
    match m.op.id {
        "GetPublicSystemInfo" => json_response(&public_info(app, req)),
        "GetPingSystem" | "PostPingSystem" => json_response(&json!(app.config.name)),
        "GetPublicUsers" => json_response(&Vec::<models::UserDto>::new()),
        "GetQuickConnectEnabled" => json_response(&json!(false)),
        "GetBrandingOptions" => json_response(&models::BrandingOptionsDto::default()),
        _ => not_done(m),
    }
}

/// The address clients reach this server at: the one they used (clients
/// switch to the advertised address, so it must not be `0.0.0.0`).
fn local_address(app: &App, req: &Request) -> String {
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .map(str::to_string)
        .unwrap_or_else(|| app.config.listen.to_string());
    format!("http://{host}{}", app.config.base_url)
}

fn public_info(app: &App, req: &Request) -> models::PublicSystemInfo {
    models::PublicSystemInfo {
        local_address: Some(local_address(app, req)),
        server_name: Some(app.config.name.clone()),
        version: Some(API_VERSION.into()),
        product_name: Some("vork-media".into()),
        operating_system: Some(String::new()),
        id: Some(app.config.id.to_string()),
        startup_wizard_completed: Some(true),
        ..Default::default()
    }
}

fn not_done(m: &Matched) -> Response {
    let body = json!({ "error": "not implemented in vork-media yet", "operation": m.op.id });
    let mut r = json_response(&body);
    *r.status_mut() = StatusCode::NOT_IMPLEMENTED;
    r
}

fn json_response<T: serde::Serialize>(v: &T) -> Response {
    match serde_json::to_vec(v) {
        Ok(bytes) => {
            let mut r = Response::new(Body::from(bytes));
            r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json; charset=utf-8"));
            r
        }
        Err(e) => status(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

fn status(code: StatusCode, msg: &str) -> Response {
    let mut r = json_response(&Value::from(msg));
    *r.status_mut() = code;
    r
}

/// Jellyfin allows any origin (its web client may be served elsewhere).
fn cors(mut r: Response) -> Response {
    let h = r.headers_mut();
    h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    h.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static("*"));
    h.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, POST, DELETE, PUT, OPTIONS"));
    r
}
