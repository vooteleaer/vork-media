//! vØrk storage, as this app reaches it: its app token on the node's app
//! socket, a few connections kept open (a connection answers one request at
//! a time).

use std::path::PathBuf;

use libvork::{Client, RecordView, Request, Response};
use tokio::sync::Mutex;

/// How long a range read waits for chunks that aren't here yet.
const READ_WAIT_MS: u64 = 30_000;

pub struct Vork {
    store: PathBuf,
    token: String,
    idle: Mutex<Vec<Client>>,
}

impl Vork {
    pub fn new(store: PathBuf, token: String) -> Vork {
        Vork { store, token, idle: Mutex::new(Vec::new()) }
    }

    /// One request; the connection goes back for reuse unless it failed.
    /// A kept connection may have died with the node (a restart): then the
    /// request goes again on a new one, and the other kept ones are dropped.
    pub async fn call(&self, req: Request) -> Result<Response, String> {
        let kept = self.idle.lock().await.pop();
        let fresh = kept.is_none();
        let mut c = match kept {
            Some(c) => c,
            None => self.connect().await?,
        };
        match c.call(req.clone()).await {
            Ok(r) => {
                self.keep(c).await;
                Ok(r)
            }
            Err(libvork::ClientError::Daemon(m)) => {
                self.keep(c).await;
                Err(m)
            }
            Err(e) if fresh => Err(e.to_string()),
            Err(_) => {
                self.idle.lock().await.clear();
                let mut c = self.connect().await?;
                let r = c.call(req).await;
                match r {
                    Ok(r) => {
                        self.keep(c).await;
                        Ok(r)
                    }
                    Err(libvork::ClientError::Daemon(m)) => {
                        self.keep(c).await;
                        Err(m)
                    }
                    Err(e) => Err(e.to_string()),
                }
            }
        }
    }

    async fn connect(&self) -> Result<Client, String> {
        Client::connect_app(&self.store, &self.token).await.map_err(|e| e.to_string())
    }

    async fn keep(&self, c: Client) {
        let mut idle = self.idle.lock().await;
        if idle.len() < 32 {
            idle.push(c);
        }
    }

    /// Every record of a library.
    pub async fn records(&self, ns: &str) -> Result<Vec<RecordView>, String> {
        match self.call(Request::Query { ns: ns.into(), terms: Vec::new(), at: None }).await? {
            Response::Records { records } => Ok(records),
            other => Err(format!("unexpected answer {other:?}")),
        }
    }

    /// Bytes `offset..offset + len` of a file in library `ns`.
    pub async fn read(&self, ns: &str, cap: &str, offset: u64, len: u64) -> Result<Vec<u8>, String> {
        let req = Request::ReadRange { cap: cap.into(), ns: Some(ns.into()), offset, len, wait_ms: READ_WAIT_MS };
        match self.call(req).await? {
            Response::Range { data } => Ok(data),
            other => Err(format!("unexpected answer {other:?}")),
        }
    }

    /// Waits up to `timeout_ms` for library `ns` to change past `since`;
    /// the change count now.
    pub async fn watch(&self, ns: &str, since: u64, timeout_ms: u64) -> Result<u64, String> {
        // A watch holds its connection while it waits: its own, not a pooled one.
        let mut c = Client::connect_app(&self.store, &self.token).await.map_err(|e| e.to_string())?;
        match c.call(Request::Watch { ns: ns.into(), since, timeout_ms }).await.map_err(|e| e.to_string())? {
            Response::Changed { count } => Ok(count),
            other => Err(format!("unexpected answer {other:?}")),
        }
    }
}
