//! The `/socket` WebSocket: clients keep it open for server messages.
//! Only keep-alives so far; library and user-data changes come later.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts, Request};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use crate::App;

pub async fn upgrade(_app: Arc<App>, signed_in: bool, req: Request) -> Response {
    if !signed_in {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let (mut parts, _) = req.into_parts();
    match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
        Ok(ws) => ws.on_upgrade(run),
        Err(e) => e.into_response(),
    }
}

fn message(kind: &str, data: Value) -> Message {
    let mut id = [0u8; 16];
    let _ = getrandom::fill(&mut id);
    let text = json!({ "MessageType": kind, "MessageId": vork_jellyfin::Guid(id).to_string(), "Data": data }).to_string();
    Message::Text(text.into())
}

async fn run(mut ws: WebSocket) {
    // Jellyfin asks for a keep-alive within 60 s of a client's last message.
    if ws.send(message("ForceKeepAlive", json!(60))).await.is_err() {
        return;
    }
    loop {
        match tokio::time::timeout(Duration::from_secs(120), ws.recv()).await {
            Ok(Some(Ok(Message::Text(t)))) => {
                let kind = serde_json::from_str::<Value>(&t).ok().and_then(|v| v["MessageType"].as_str().map(str::to_string));
                if kind.as_deref() == Some("KeepAlive") && ws.send(message("KeepAlive", Value::Null)).await.is_err() {
                    return;
                }
            }
            Ok(Some(Ok(Message::Close(_)))) | Ok(None) | Ok(Some(Err(_))) | Err(_) => return,
            Ok(Some(Ok(_))) => {}
        }
    }
}
