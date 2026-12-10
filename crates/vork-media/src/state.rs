//! What the server keeps of its own, in its data folder: the user, the
//! sign-in tokens it gave out, and per item what was played and how far.
//!
//! Play state belongs in vØrk (records every device shares); it's kept here
//! until app tokens can be scoped per library (a library this app may write
//! its own keys in), see docs/adr/0001-jellyfin-api.md.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use vork_jellyfin::Guid;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Played {
    pub position_ticks: i64,
    pub play_count: i32,
    pub played: bool,
    pub favorite: bool,
    /// Milliseconds since the epoch.
    pub last_played_ms: Option<u64>,
}

/// A device signed in with a token.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Session {
    pub device_id: String,
    pub device_name: String,
    pub client: String,
    pub version: String,
    pub last_ms: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    tokens: BTreeMap<String, Session>,
    played: BTreeMap<String, Played>,
    #[serde(default)]
    display: BTreeMap<String, serde_json::Value>,
}

pub struct State {
    file: PathBuf,
    saved: Mutex<Saved>,
    last_write: Mutex<Option<Instant>>,
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

impl State {
    pub fn open(dir: &Path) -> State {
        let file = dir.join("state.json");
        let saved = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        State { file, saved: Mutex::new(saved), last_write: Mutex::new(None) }
    }

    fn write(&self, saved: &Saved, now: bool) {
        let mut last = self.last_write.lock().unwrap();
        if !now && last.is_some_and(|t| t.elapsed() < Duration::from_secs(30)) {
            return;
        }
        *last = Some(Instant::now());
        if let Ok(bytes) = serde_json::to_vec_pretty(saved) {
            let tmp = self.file.with_extension("tmp");
            if std::fs::write(&tmp, bytes).is_ok() {
                let _ = std::fs::rename(&tmp, &self.file);
            }
        }
    }

    pub fn new_token(&self, session: Session) -> String {
        let mut b = [0u8; 16];
        let _ = getrandom::fill(&mut b);
        let token = Guid(b).to_string();
        let mut s = self.saved.lock().unwrap();
        s.tokens.insert(token.clone(), session);
        self.write(&s, true);
        token
    }

    pub fn session(&self, token: &str) -> Option<Session> {
        let mut s = self.saved.lock().unwrap();
        let sess = s.tokens.get_mut(token)?;
        sess.last_ms = now_ms();
        Some(sess.clone())
    }

    pub fn end_token(&self, token: &str) {
        let mut s = self.saved.lock().unwrap();
        s.tokens.remove(token);
        self.write(&s, true);
    }

    pub fn played(&self, id: Guid) -> Played {
        self.saved.lock().unwrap().played.get(&id.to_string()).cloned().unwrap_or_default()
    }

    pub fn all_played(&self) -> HashMap<Guid, Played> {
        self.saved
            .lock()
            .unwrap()
            .played
            .iter()
            .filter_map(|(k, v)| Some((k.parse().ok()?, v.clone())))
            .collect()
    }

    /// Changes an item's play state; `now`: write it at once (a stop, a
    /// favourite), else at most every 30 s (progress reports).
    pub fn update(&self, id: Guid, now: bool, f: impl FnOnce(&mut Played)) -> Played {
        let mut s = self.saved.lock().unwrap();
        let p = s.played.entry(id.to_string()).or_default();
        f(p);
        let out = p.clone();
        self.write(&s, now);
        out
    }

    /// Writes what progress reports left unwritten (at exit).
    pub fn flush(&self) {
        let s = self.saved.lock().unwrap();
        self.write(&s, true);
    }

    pub fn display(&self, key: &str) -> Option<serde_json::Value> {
        self.saved.lock().unwrap().display.get(key).cloned()
    }

    pub fn set_display(&self, key: &str, v: serde_json::Value) {
        let mut s = self.saved.lock().unwrap();
        s.display.insert(key.to_string(), v);
        self.write(&s, true);
    }
}
