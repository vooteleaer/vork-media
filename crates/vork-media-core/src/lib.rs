//! Media on vØrk storage, for the apps that play it: what the libraries hold
//! as films, series, music and audiobooks ([`catalog`]), how far each was
//! played ([`play`]), and the connection to `vorkd` that reads them, the
//! files in pieces as a player asks for them ([`Library`]).
//!
//! The player reads a file straight from the device's own `vorkd`, which
//! fetches what isn't on the device from wherever the library is held: no
//! server between, so the bytes cross the network once
//! (docs/adr/0002-own-player.md).

pub mod catalog;
pub mod play;

use std::collections::HashMap;
use std::path::PathBuf;

use libvork::{AttrValue, Client, Request, Response};
pub use libvork::RecordView;
use serde_json::{json, Value};
use vork_jellyfin::Guid;

pub use catalog::{Catalog, Image, Item, Kind, ViewKind};
pub use play::Play;


/// The user's own address book and the channels aren't media libraries.
const NOT_MEDIA: &str = "me";

/// Opens a connection to `vorkd` some other way than its socket (on
/// Android: from the vØrk storage app's access service).
#[cfg(unix)]
pub type Connector = Box<dyn Fn() -> Result<std::os::unix::net::UnixStream, String> + Send + Sync>;

/// The connection to `vorkd`, blocking (an app calls it off its main thread).
pub struct Library {
    rt: tokio::runtime::Runtime,
    store: PathBuf,
    token: Option<String>,
    /// The connection kept between calls (a film plays as many reads).
    kept: std::cell::RefCell<Option<Client>>,
    #[cfg(unix)]
    connector: Option<Connector>,
}

impl Default for Library {
    fn default() -> Self {
        Self::new()
    }
}

impl Library {
    /// Through the node's own socket, as its owner.
    pub fn new() -> Self {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a tokio runtime");
        Library {
            rt,
            store: libvork::default_store_dir(),
            token: None,
            kept: std::cell::RefCell::new(None),
            #[cfg(unix)]
            connector: None,
        }
    }

    /// Through the node's app socket in `store`, with an app token.
    pub fn with_token(store: PathBuf, token: String) -> Self {
        Library { store, token: Some(token), ..Self::new() }
    }

    /// Connections from `connector` instead of the daemon's socket.
    #[cfg(unix)]
    pub fn with_connector(connector: Connector) -> Self {
        Library { connector: Some(connector), ..Self::new() }
    }

    fn client(&self) -> Result<Client, String> {
        #[cfg(unix)]
        if let Some(connect) = &self.connector {
            let stream = connect()?;
            return self.rt.block_on(async { Client::from_std(stream) }).map_err(|e| e.to_string());
        }
        match &self.token {
            Some(t) => self.rt.block_on(Client::connect_app(&self.store, t)).map_err(|e| e.to_string()),
            None => self.rt.block_on(Client::connect(&self.store)).map_err(|e| e.to_string()),
        }
    }

    /// `req` on the kept connection; once more on a new one if that one broke
    /// (vorkd restarted, the access service handed over a new one).
    fn request(&self, req: Request) -> Result<Response, String> {
        for attempt in 0..2 {
            let kept = self.kept.borrow_mut().take();
            let mut c = match kept {
                Some(c) => c,
                None => self.client()?,
            };
            match self.rt.block_on(c.call(req.clone())) {
                Ok(Response::Error { message }) => {
                    *self.kept.borrow_mut() = Some(c);
                    return Err(message);
                }
                Ok(r) => {
                    *self.kept.borrow_mut() = Some(c);
                    return Ok(r);
                }
                Err(e) if attempt == 1 => return Err(e.to_string()),
                Err(_) => continue,
            }
        }
        unreachable!()
    }

    /// Every library this app may use, by name (not `me` or channels).
    pub fn libraries(&self) -> Result<Vec<String>, String> {
        let mut names = match self.request(Request::Namespaces)? {
            Response::Names { names } => names,
            _ => Vec::new(),
        };
        names.retain(|n| n != NOT_MEDIA && !n.starts_with("ch-"));
        names.sort_by_key(|n| n.to_lowercase());
        Ok(names)
    }

    /// Whether this device may change library `ns`.
    pub fn writable(&self, ns: &str) -> bool {
        match self.request(Request::NsInfo { ns: ns.into() }) {
            Ok(Response::Namespace(v)) => v.writers.iter().any(|(w, r)| *w == v.own_writer && r.iter().any(|x| x == "write")),
            _ => false,
        }
    }

    /// The records of library `ns` matching `terms`, through the program's
    /// cache: what changed since they were last asked, not every one again.
    pub fn query(&self, ns: &str, terms: &[&str]) -> Result<Vec<RecordView>, String> {
        let terms: Vec<String> = terms.iter().map(|t| t.to_string()).collect();
        // Once more on a new connection if this one broke (vorkd restarted,
        // or one from before `Changes` closed it on that).
        for attempt in 0..2 {
            let mut c = self.client()?;
            match self.rt.block_on(libvork::shared_query_cache().lock().unwrap().query(&mut c, ns, &terms)) {
                Ok(r) => return Ok(r),
                Err(libvork::ClientError::Io(_)) if attempt == 0 => continue,
                Err(e) => return Err(e.to_string()),
            }
        }
        unreachable!()
    }

    /// The files of library `ns` (records with a path).
    pub fn files(&self, ns: &str) -> Result<Vec<RecordView>, String> {
        self.query(ns, &["has:path"])
    }

    /// What was played in library `ns`.
    pub fn plays(&self, ns: &str) -> Result<Vec<Play>, String> {
        Ok(self.query(ns, &[&format!("type={}", play::TYPE)])?.iter().filter_map(|r| Play::of(ns, r)).collect())
    }

    /// Writes how far `item` (a file's record ID) in library `ns` was played:
    /// on the record that says so already (`record`), else a new one.
    /// Answers that record's ID.
    pub fn set_play(&self, ns: &str, record: Option<&str>, p: &Play) -> Result<String, String> {
        let attrs = p.attrs();
        let answer = match record {
            Some(id) => self.request(Request::RecordSet { ns: ns.into(), id: id.into(), attrs, unset: Vec::new(), data: None })?,
            None => self.request(Request::RecordCreate { ns: ns.into(), attrs, data: None })?,
        };
        match answer {
            Response::Records { records } => records.first().map(|r| r.id.clone()).ok_or_else(|| "no record in the answer".into()),
            other => Err(format!("unexpected answer: {other:?}")),
        }
    }

    /// Bytes `offset..offset + len` of block `cap` of a record in `ns`
    /// (fewer at its end); what isn't here yet is fetched, for at most `wait_ms`.
    pub fn read_range(&self, ns: &str, cap: &str, offset: u64, len: u64, wait_ms: u64) -> Result<Vec<u8>, String> {
        match self.request(Request::ReadRange { cap: cap.into(), ns: Some(ns.into()), offset, len, wait_ms })? {
            Response::Range { data } => Ok(data),
            other => Err(format!("unexpected answer: {other:?}")),
        }
    }

    /// The whole of block `cap` if at most `max` bytes.
    pub fn read(&self, ns: &str, cap: &str, max: u64) -> Option<Vec<u8>> {
        let size = cap_size(cap)?;
        if size > max {
            return None;
        }
        self.read_range(ns, cap, 0, size, 30_000).ok()
    }

    /// A crash or trouble report to vØrk storage (storage ADR-0036).
    pub fn crash_report(&self, kind: &str, source: &str, text: &str) -> Result<(), String> {
        self.request(Request::CrashReport { kind: kind.into(), source: source.into(), text: text.into() }).map(|_| ())
    }

    /// Each library's change count: an app reads again when these differ.
    pub fn change_counts(&self, libraries: &[String]) -> HashMap<String, u64> {
        let Ok(mut c) = self.client() else { return HashMap::new() };
        libraries
            .iter()
            .filter_map(|ns| match self.rt.block_on(c.call(Request::Watch { ns: ns.clone(), since: 0, timeout_ms: 0 })) {
                Ok(Response::Changed { count }) => Some((ns.clone(), count)),
                _ => None,
            })
            .collect()
    }

    /// Waits until one of the libraries in `known` (with their change counts)
    /// changes, for at most `timeout`: whether one did, the counts in `known`
    /// brought up to date.
    pub fn wait_change(&self, known: &mut HashMap<String, u64>, timeout: std::time::Duration) -> bool {
        let watches: Vec<_> = known.iter().filter_map(|(ns, n)| self.client().ok().map(|c| (c, ns.clone(), *n))).collect();
        if watches.is_empty() {
            std::thread::sleep(timeout.min(std::time::Duration::from_secs(5)));
            return false;
        }
        match self.rt.block_on(libvork::watch_any(watches, timeout)) {
            Ok(Some((ns, count))) => {
                known.insert(ns, count);
                // Changes come in bursts (a sync merging many): one read for them all.
                std::thread::sleep(std::time::Duration::from_secs(2));
                let libraries: Vec<String> = known.keys().cloned().collect();
                known.extend(self.change_counts(&libraries));
                true
            }
            Ok(None) => false,
            Err(_) => {
                std::thread::sleep(std::time::Duration::from_secs(5));
                false
            }
        }
    }
}

/// A read-cap's size: its last field.
pub fn cap_size(cap: &str) -> Option<u64> {
    cap.rsplit(':').next()?.parse().ok()
}

/// An ID as the apps see it: 32 hex digits (a file's is its record's ID).
pub fn hex(id: Guid) -> String {
    id.0.iter().map(|b| format!("{b:02x}")).collect()
}

fn image_json(i: &Option<Image>) -> Value {
    match i {
        Some(i) => json!({ "ns": i.ns, "thumb": i.thumb, "full": i.full }),
        None => Value::Null,
    }
}

fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::View(ViewKind::Movies) => "movies",
        Kind::View(ViewKind::Shows) => "shows",
        Kind::View(ViewKind::Music) => "music",
        Kind::View(ViewKind::Books) => "books",
        Kind::View(ViewKind::HomeVideos) => "homevideos",
        Kind::Video => "video",
        Kind::Movie => "movie",
        Kind::Series => "series",
        Kind::Season => "season",
        Kind::Episode => "episode",
        Kind::MusicArtist => "artist",
        Kind::MusicAlbum => "album",
        Kind::Audio => "track",
        Kind::AudioBook => "book",
    }
}

/// The catalog for an app, as JSON: `{"items": [...], "views": [ids]}`, each
/// item with its kind, names, numbers, parent and, for a file, where to read
/// it and its subtitles.
pub fn catalog_json(c: &Catalog) -> Value {
    let pair = |p: &Option<(Guid, String)>| match p {
        Some((id, name)) => json!({ "id": hex(*id), "name": name }),
        None => Value::Null,
    };
    let items: Vec<Value> = c
        .items
        .values()
        .map(|it| {
            json!({
                "id": hex(it.id),
                "kind": kind_name(it.kind),
                "name": it.name,
                "sort": it.sort_name,
                "parent": it.parent.map(hex),
                "year": it.year,
                "index": it.index,
                "parentIndex": it.parent_index,
                "series": pair(&it.series),
                "season": pair(&it.season),
                "album": pair(&it.album),
                "artist": pair(&it.artist),
                "durationMs": it.run_time_ticks.map(|t| t / 10_000),
                "clip": it.clip.map(|(start, end)| json!({ "start": start, "end": end })),
                "file": it.file.as_ref().map(|f| json!({ "ns": f.ns, "cap": f.cap, "size": cap_size(&f.cap).unwrap_or(f.size), "container": f.container, "mime": f.mime, "path": f.path })),
                "subtitles": it.subtitles.iter().map(|s| json!({ "ns": s.file.ns, "cap": s.file.cap, "format": s.file.container, "language": s.language, "forced": s.forced, "hi": s.hearing_impaired })).collect::<Vec<_>>(),
                "image": image_json(&it.image),
                "backdrop": image_json(&it.backdrop),
                "overview": it.overview,
                "match": it.matched,
            })
        })
        .collect();
    json!({ "items": items, "views": c.views.iter().map(|v| hex(*v)).collect::<Vec<_>>() })
}

/// Plays, as an app reads them.
pub fn plays_json(plays: &[Play]) -> Value {
    Value::Array(plays.iter().map(Play::json).collect())
}

/// An attribute as text.
pub(crate) fn attr_text(r: &RecordView, key: &str) -> Option<String> {
    match &r.attrs.iter().find(|(k, _)| k == key)?.1 {
        AttrValue::Str(s) => Some(s.clone()),
        AttrValue::Int(i) => Some(i.to_string()),
        _ => None,
    }
}

/// An attribute as a whole number.
pub(crate) fn attr_int(r: &RecordView, key: &str) -> Option<i64> {
    match &r.attrs.iter().find(|(k, _)| k == key)?.1 {
        AttrValue::Int(i) => Some(*i),
        AttrValue::Float(f) => Some(*f as i64),
        AttrValue::Str(s) => s.trim().parse().ok(),
        _ => None,
    }
}

pub(crate) fn attr_bool(r: &RecordView, key: &str) -> bool {
    matches!(r.attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v), Some(AttrValue::Bool(true)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use libvork::{AttrValue, RecordView};

    #[test]
    fn the_app_gets_overviews_and_how_sure_matches_are() {
        let r = RecordView {
            id: format!("{:032x}", 1),
            attrs: vec![
                ("path".into(), AttrValue::Str("/Movies/Bean (1997)/Bean (1997).mkv".into())),
                ("media.title".into(), AttrValue::Str("Bean".into())),
                ("media.overview".into(), AttrValue::Str("A museum guard".into())),
                ("media.match".into(), AttrValue::Float(0.61)),
            ],
            blocks: vec!["cap".into()],
        };
        let j = catalog_json(&Catalog::build(&[("t".into(), vec![r])]));
        let film = j["items"].as_array().unwrap().iter().find(|i| i["kind"] == "movie").unwrap().clone();
        assert_eq!(film["overview"], "A museum guard");
        assert_eq!(film["match"], 0.61);
    }
}
