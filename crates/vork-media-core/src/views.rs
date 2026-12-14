//! Live views of media (ADR-0041): which records and groups each row and
//! screen of vØrk Media asks the daemon for, built from the derived keys
//! (`file.kind`, `file.*`, `sort.*`, `find`, `when`, `audio.albumkey`) with
//! vork-classify's `media.*` first where both say the same thing; and an
//! item's own screen read from its record and its folder only.
//!
//! Kinds are filtered by `file.kind` (a filter takes one key); what is shown
//! and grouped takes `media.*` first: `media.series|file.series`,
//! `media.season|file.season`, `media.episode|file.episode`. A filter on a
//! series or season takes the same fallback key (`a|b="v"`: vorkd compares
//! the first key a record has), so an episode is in one series and season.

use std::collections::HashSet;

use libvork::{GroupOpView, GroupRow, RecordView, Request, Response, ViewOp, ViewRow, WindowSpec};
use vork_jellyfin::Guid;

use crate::catalog::{self, blank, made_id, split_name, File, Image, Item, Kind, Subtitle, ViewKind};
use crate::music::{self, Album, Rec};
use crate::{attr_int, attr_text, Library, Play};

/// What a row carries: the derived keys, vork-classify's, the file's own and
/// its named blocks (posters, thumbnails, covers); `media.*` also carries a
/// play record's position.
pub const ROW_KEYS: &[&str] = &[
    "file.*", "media.*", "audio.*", "sort.title", "sort.artist", "when", "taken", "mtime", "duration", "mime", "path", "size", "type", "block:*",
];
/// What a group's first row carries.
pub const GROUP_KEYS: &[&str] = ROW_KEYS;

const SERIES_KEYS: [&str; 2] = ["media.series", "file.series"];
const SEASON_KEYS: [&str; 2] = ["media.season", "file.season"];
const EPISODE_KEYS: [&str; 2] = ["media.episode", "file.episode"];
const SERIES_KEY: &str = "media.series|file.series";
const SEASON_KEY: &str = "media.season|file.season";
const EPISODE_KEY: &str = "media.episode|file.episode";

/// How the films row is ordered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilmOrder {
    /// By title (`sort.title`).
    Title,
    /// Newest first (`mtime desc`): "Recently added".
    Added,
}

/// A row view the app opens.
#[derive(Debug, Clone, PartialEq)]
pub enum Spec {
    Films { order: FilmOrder },
    /// One season's episodes, in order; `series` is the group value of
    /// [`GroupSpec::Series`].
    Episodes { series: String, season: i64 },
    /// One's own videos, newest first.
    HomeVideos,
    /// An audiobook's parts (`file.title`), by path.
    BookParts { title: String },
    /// Every sorted media file matching each word (≥ 2 characters) of `q`.
    Search { q: String },
    /// Play records not played to their end, newest first.
    Continue,
    /// The media files with derived keys (`file.kind`), for a count.
    Library,
    /// Every video and audio file with a path, derived keys or not, for a
    /// count: less [`Spec::Library`]'s, the ones not yet sorted.
    Unsorted,
}

/// A group view the app opens.
#[derive(Debug, Clone, PartialEq)]
pub enum GroupSpec {
    Series,
    /// A series' seasons (`series` as [`Spec::Episodes`]).
    Seasons { series: String },
    Albums,
    Artists,
    /// One artist's albums; `artist` is the `sort.artist` value.
    ArtistAlbums { artist: String },
    /// Audiobooks by title.
    Books,
}

/// `find^=<word>` for each word of `q` (lowercased, all must match); words
/// shorter than 2 characters are dropped.
pub fn search_terms(q: &str) -> Vec<String> {
    q.split_whitespace().map(str::to_lowercase).filter(|w| w.chars().count() >= 2).map(|w| format!("find^={w}")).collect()
}

/// `key="value"`: a quoted value stays a string (`2019` is not a number). A
/// value containing " | " is split by vorkd into alternatives: a known,
/// accepted limitation.
pub fn quoted(key: &str, value: &str) -> String {
    format!("{key}=\"{value}\"")
}

/// A series filter by its fallback key: `media.series|file.series="v"`.
fn series_term(series: &str) -> String {
    quoted(SERIES_KEY, series)
}

/// A season filter by its fallback key (a number, unquoted).
fn season_term(season: i64) -> String {
    format!("{SEASON_KEY}={season}")
}

fn kind(k: &str) -> String {
    format!("file.kind={k}")
}

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// The `ViewOpen` for `spec`; `len` 0 for the counts.
pub fn view_request(libraries: &[String], spec: &Spec, pos: u64, len: u64) -> Request {
    let (terms, order, len): (Vec<String>, Vec<&str>, u64) = match spec {
        Spec::Films { order: FilmOrder::Title } => (vec![kind("movie")], vec!["sort.title"], len),
        Spec::Films { order: FilmOrder::Added } => (vec![kind("movie")], vec!["mtime desc"], len),
        Spec::Episodes { series, season } => (vec![kind("episode"), series_term(series), season_term(*season)], vec![EPISODE_KEY, "path"], len),
        Spec::HomeVideos => (vec![kind("personal")], vec!["when desc"], len),
        Spec::BookParts { title } => (vec![kind("audiobook"), quoted("file.title", title)], vec!["path"], len),
        Spec::Search { q } => {
            let mut terms = vec!["has:file.kind".to_string()];
            terms.extend(search_terms(q));
            (terms, vec!["sort.title"], len)
        }
        Spec::Continue => (vec![format!("type={}", crate::play::TYPE), "media.played=false".to_string()], vec!["media.at desc"], len),
        Spec::Library => (vec!["has:file.kind".to_string()], vec!["sort.title"], 0),
        Spec::Unsorted => (strings(&["has:path", "mime^=video/ | mime^=audio/"]), vec!["path"], 0),
    };
    Request::ViewOpen { libraries: libraries.to_vec(), terms, order: strings(&order), keys: strings(ROW_KEYS), blocks: true, window: WindowSpec::Start { pos, len } }
}

/// The `GroupOpen` for `spec`: groups by value, ascending.
pub fn group_request(libraries: &[String], spec: &GroupSpec, pos: u64, len: u64) -> Request {
    let (terms, key, order): (Vec<String>, &str, Vec<&str>) = match spec {
        GroupSpec::Series => (vec![kind("episode")], SERIES_KEY, vec![SEASON_KEY, EPISODE_KEY]),
        GroupSpec::Seasons { series } => (vec![kind("episode"), series_term(series)], SEASON_KEY, vec![EPISODE_KEY]),
        GroupSpec::Albums => (vec![kind("music")], "audio.albumkey", vec![]),
        GroupSpec::Artists => (vec![kind("music")], "sort.artist", vec![]),
        GroupSpec::ArtistAlbums { artist } => (vec![kind("music"), quoted("sort.artist", artist)], "audio.albumkey", vec![]),
        GroupSpec::Books => (vec![kind("audiobook")], "file.title", vec!["path"]),
    };
    Request::GroupOpen {
        libraries: libraries.to_vec(),
        terms,
        key: key.to_string(),
        bucket: "value".to_string(),
        order: strings(&order),
        desc: false,
        keys: strings(GROUP_KEYS),
        blocks: true,
        window: WindowSpec::Start { pos, len },
    }
}

/// A window of a row view.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    pub view: u64,
    pub version: u64,
    pub total: u64,
    pub start: u64,
    pub rows: Vec<ViewRow>,
}

/// What a wait on a row view answers.
#[derive(Debug, Clone, PartialEq)]
pub enum Wait {
    /// The view moved on (or timed out: same version, no ops).
    Ops { version: u64, total: u64, ops: Vec<ViewOp> },
    /// Too much changed: the window, read again.
    Reset(Page),
}

/// A window of a group view.
#[derive(Debug, Clone, PartialEq)]
pub struct Groups {
    pub view: u64,
    pub version: u64,
    pub total: u64,
    pub start: u64,
    pub groups: Vec<GroupRow>,
}

/// What a wait on a group view answers.
#[derive(Debug, Clone, PartialEq)]
pub enum GroupWait {
    Ops { version: u64, total: u64, ops: Vec<GroupOpView> },
    Reset(Groups),
}

fn window(pos: u64, len: u64) -> WindowSpec {
    WindowSpec::Start { pos, len }
}

fn page(r: Response) -> Result<Page, String> {
    match r {
        Response::View { view, version, total, start, rows } => Ok(Page { view, version, total, start, rows }),
        _ => Err("unexpected answer".into()),
    }
}

fn groups(r: Response) -> Result<Groups, String> {
    match r {
        Response::Groups { view, version, total, start, groups } => Ok(Groups { view, version, total, start, groups }),
        _ => Err("unexpected answer".into()),
    }
}

/// A text attribute; blank counts as absent.
fn text(r: &RecordView, key: &str) -> Option<String> {
    attr_text(r, key).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn first_text(r: &RecordView, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| text(r, k))
}

fn first_int(r: &RecordView, keys: &[&str]) -> Option<i64> {
    keys.iter().find_map(|k| attr_int(r, k))
}

fn number(r: &RecordView, key: &str) -> Option<f64> {
    match &r.attrs.iter().find(|(k, _)| k == key)?.1 {
        libvork::AttrValue::Int(i) => Some(*i as f64),
        libvork::AttrValue::Float(f) => Some(*f),
        libvork::AttrValue::Str(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// A record's named block (`block:poster` = 1 → its second block).
fn named_block(r: &RecordView, key: &str) -> Option<String> {
    attr_int(r, key).filter(|i| *i > 0).and_then(|i| r.blocks.get(i as usize)).cloned()
}

/// An episode's series, season and episode, `media.*` first.
pub fn episode_of(r: &RecordView) -> Option<(String, i64, i64)> {
    if text(r, "file.kind").as_deref() != Some("episode") {
        return None;
    }
    Some((first_text(r, &SERIES_KEYS)?, first_int(r, &SEASON_KEYS)?, first_int(r, &EPISODE_KEYS)?))
}

/// The folder a path is in ("" at the library's root).
fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map(|(f, _)| f).unwrap_or("")
}

/// `2020-12-16 15:44` from a `when` (`2020-12-16T15:44:00`).
fn when_name(when: &str) -> Option<String> {
    (when.len() >= 16).then(|| format!("{} {}", &when[..10], &when[11..16]))
}

/// One record as an item, its pictures and subtitles found among the records
/// of its own folder (`folder`; others are ignored): a poster vork-classify
/// fetched (`block:poster`), else the folder's (`<video>-poster.jpg`,
/// `poster.jpg`, …; not a folder several films share), else its own frame
/// (`block:thumb`) or cover (`block:cover`); subtitles whose name is the
/// video's (`Film.et.forced.srt` beside `Film.mkv`). Names, years and numbers
/// take `media.*` first, then the derived `file.*`.
pub fn item_of_records(ns: &str, r: &RecordView, folder: &[RecordView]) -> Item {
    let id: Guid = r.id.parse().unwrap_or_else(|_| made_id("record", &r.id));
    let path = text(r, "path").unwrap_or_default();
    let (_, _, stem, ext) = split_name(&path);
    let kind = match text(r, "file.kind").as_deref() {
        Some("movie") => Kind::Movie,
        Some("episode") => Kind::Episode,
        Some("personal") => Kind::Video,
        Some("music") => Kind::Audio,
        Some("audiobook") => Kind::AudioBook,
        _ if catalog::BOOK_AUDIO.contains(&ext.as_str()) => Kind::AudioBook,
        _ if catalog::AUDIO.contains(&ext.as_str()) => Kind::Audio,
        _ => Kind::Video,
    };
    let view = made_id(
        "view",
        match kind {
            Kind::Movie => ViewKind::Movies,
            Kind::Episode => ViewKind::Shows,
            Kind::Audio => ViewKind::Music,
            Kind::AudioBook => ViewKind::Books,
            _ => ViewKind::HomeVideos,
        }
        .name(),
    );
    let name = match kind {
        Kind::Movie => first_text(r, &["media.title", "file.title"]),
        Kind::Episode => first_text(r, &["media.title", "file.title"]).or_else(|| first_int(r, &EPISODE_KEYS).map(|n| format!("Episode {n}"))),
        Kind::Video => first_text(r, &["media.title", "file.title"]).or_else(|| text(r, "when").and_then(|w| when_name(&w))),
        Kind::AudioBook => first_text(r, &["media.title", "file.title", "audio.album"]),
        _ => first_text(r, &["file.title", "audio.title"]),
    }
    .unwrap_or_else(|| stem.clone());
    let mut it = blank(id, kind, name, Some(view), view);
    if let Some(s) = text(r, "sort.title") {
        it.sort_name = s;
    }
    it.year = first_int(r, &["media.year", "file.year"]).map(|y| y as i32);
    it.run_time_ticks = number(r, "duration").map(|s| (s * 10_000_000.0) as i64);
    it.overview = text(r, "media.overview");
    it.matched = number(r, "media.match");
    it.file = r.blocks.first().map(|cap| File { ns: ns.to_string(), cap: cap.clone(), size: number(r, "size").unwrap_or(0.0) as u64, path: path.clone(), container: ext.clone(), mime: text(r, "mime") });
    match kind {
        Kind::Episode => {
            let season = first_int(r, &SEASON_KEYS).map(|n| n as i32);
            let episode = first_int(r, &EPISODE_KEYS).map(|n| n as i32);
            it.index = episode;
            it.parent_index = season;
            it.sort_name = format!("{:04}-{:04}", season.unwrap_or(0), episode.unwrap_or(0));
            if let Some(series) = first_text(r, &SERIES_KEYS) {
                let series_id = made_id("Series", &series);
                if let Some(n) = season {
                    let season_name = if n == 0 { "Specials".to_string() } else { format!("Season {n}") };
                    let season_id = made_id("Season", &format!("{series}/{n}"));
                    it.season = Some((season_id, season_name));
                    it.parent = Some(season_id);
                }
                it.series = Some((series_id, series));
            }
        }
        Kind::Audio => {
            it.index = attr_int(r, "file.track").map(|n| n as i32);
            it.parent_index = attr_int(r, "file.disc").map(|n| n as i32);
            let artist = text(r, "file.artist");
            if let Some(a) = &artist {
                it.artist = Some((made_id("MusicArtist", a), a.clone()));
            }
            if let Some(album) = text(r, "file.album") {
                let album_id = made_id("MusicAlbum", &format!("{}/{album}", artist.clone().unwrap_or_default()));
                it.album = Some((album_id, album));
                it.parent = Some(album_id);
            }
        }
        Kind::AudioBook => {
            it.artist = text(r, "file.artist").map(|a| (made_id("person", &a), a));
            // Its book: the books view's group value, so a part goes on with the next ones.
            it.album = text(r, "file.title").map(|t| (made_id("book", &t), t));
        }
        _ => {}
    }

    // Its folder's own files (a `path^` query also finds those below it).
    let here = folder_of(&path);
    let own: Vec<&RecordView> = folder.iter().filter(|f| f.id != r.id && text(f, "path").is_some_and(|p| folder_of(&p) == here)).collect();
    let stem_lc = stem.to_lowercase();
    let mut images: Vec<(String, Image)> = Vec::new();
    let mut videos = 1;
    let mut subs: Vec<Subtitle> = Vec::new();
    for f in &own {
        let fpath = text(f, "path").unwrap_or_default();
        let (_, _, fstem, fext) = split_name(&fpath);
        let Some(cap) = f.blocks.first() else { continue };
        let file = || File { ns: ns.to_string(), cap: cap.clone(), size: number(f, "size").unwrap_or(0.0) as u64, path: fpath.clone(), container: fext.clone(), mime: text(f, "mime") };
        if catalog::IMAGE.contains(&fext.as_str()) {
            let thumb = named_block(f, "block:thumb").unwrap_or_else(|| cap.clone());
            images.push((fstem.to_lowercase(), Image { ns: ns.to_string(), thumb, full: cap.clone() }));
        } else if catalog::SUBTITLE.contains(&fext.as_str()) {
            let (base, language, forced, hi) = catalog::subtitle_parts(&fstem);
            if base.eq_ignore_ascii_case(&stem) || fstem.to_lowercase().starts_with(&format!("{stem_lc}.")) {
                subs.push(Subtitle { file: file(), language, forced, hearing_impaired: hi });
            }
        } else if catalog::VIDEO.contains(&fext.as_str()) {
            videos += 1;
        }
    }
    subs.sort_by(|a, b| a.language.cmp(&b.language));
    it.subtitles = subs;
    // Several films in one folder: its pictures are none of theirs.
    let shared = !(kind == Kind::Movie && videos > 1);
    let named = |names: &[String]| names.iter().find_map(|n| images.iter().find(|(s, _)| s == n)).map(|(_, i)| i.clone());
    let own_names = [format!("{stem_lc}-poster"), format!("{stem_lc}-thumb"), stem_lc.clone()];
    let poster_names: Vec<String> = catalog::POSTER.iter().map(|s| s.to_string()).collect();
    let backdrop_names: Vec<String> = catalog::BACKDROP.iter().map(|s| s.to_string()).collect();
    it.image = named_block(r, "block:poster")
        .map(|p| Image { ns: ns.to_string(), thumb: p.clone(), full: p })
        .or_else(|| named(&own_names))
        .or_else(|| if shared { named(&poster_names) } else { None })
        .or_else(|| named_block(r, "block:thumb").map(|t| Image { ns: ns.to_string(), full: named_block(r, "block:preview").unwrap_or_else(|| t.clone()), thumb: t }))
        .or_else(|| named_block(r, "block:cover").map(|c| Image { ns: ns.to_string(), thumb: c.clone(), full: c }));
    it.backdrop = named(&[format!("{stem_lc}-fanart")]).or_else(|| if shared { named(&backdrop_names) } else { None });
    it
}

/// Of the records found under `folder` (a `path^` query), the picture of the
/// folder itself named first in `names` (`cover`, `poster`, …): its small
/// block as the thumb when it has one.
pub fn picture_named(ns: &str, folder: &str, found: &[RecordView], names: &[String]) -> Option<Image> {
    let folder = folder.trim_end_matches('/');
    let images: Vec<(String, &RecordView)> = found
        .iter()
        .filter_map(|r| {
            let path = text(r, "path")?;
            if folder_of(&path) != folder {
                return None;
            }
            let (_, _, stem, ext) = split_name(&path);
            catalog::IMAGE.contains(&ext.as_str()).then(|| (stem.to_lowercase(), r))
        })
        .collect();
    let r = names.iter().find_map(|n| images.iter().find(|(s, _)| s == &n.to_lowercase()).map(|(_, r)| *r))?;
    let full = r.blocks.first()?.clone();
    Some(Image { ns: ns.to_string(), thumb: named_block(r, "block:thumb").unwrap_or_else(|| full.clone()), full })
}

/// The record IDs played to their end. By ID alone: a play is kept in the
/// library chosen for plays, its file may be in another (record IDs are
/// 128-bit, one library's never another's).
pub fn played_items(plays: &[Play]) -> HashSet<String> {
    plays.iter().filter(|p| p.played).map(|p| p.item.clone()).collect()
}

/// Of a series' `episodes` (library and record, any order), the first after
/// season and episode `last` whose record ID isn't `played`.
pub fn next_after(last: (i64, i64), episodes: &[(String, RecordView)], played: &HashSet<String>) -> Option<(String, RecordView)> {
    episodes
        .iter()
        .filter_map(|(ns, r)| {
            let (_, s, e) = episode_of(r)?;
            ((s, e) > last && !played.contains(&r.id)).then_some(((s, e), ns, r))
        })
        .min_by_key(|(at, ..)| *at)
        .map(|(_, ns, r)| (ns.clone(), r.clone()))
}

/// How many seasons or episodes a series' view reads at once.
const WHOLE: u64 = 2000;

impl Library {
    /// A call on a connection of its own (a wait blocks its connection).
    fn call_alone(&self, req: Request) -> Result<Response, String> {
        let mut c = self.client()?;
        match self.rt.block_on(c.call(req)).map_err(|e| e.to_string())? {
            Response::Error { message } => Err(message),
            r => Ok(r),
        }
    }

    /// Opens a row view (ADR-0041) and reads its window. Views live in the
    /// daemon: close it with [`Library::view_close`].
    pub fn view_open(&self, libraries: &[String], spec: &Spec, pos: u64, len: u64) -> Result<Page, String> {
        page(self.request(view_request(libraries, spec, pos, len))?)
    }

    pub fn view_read(&self, view: u64, pos: u64, len: u64) -> Result<Page, String> {
        page(self.request(Request::ViewRead { view, window: window(pos, len) })?)
    }

    /// Waits up to `timeout` for the view to pass `version`.
    pub fn view_wait(&self, view: u64, version: u64, pos: u64, len: u64, timeout: std::time::Duration) -> Result<Wait, String> {
        let req = Request::ViewWait { view, version, window: window(pos, len), timeout_ms: timeout.as_millis() as u64 };
        match self.call_alone(req)? {
            Response::ViewChanged { version, total, ops: Some(ops) } => Ok(Wait::Ops { version, total, ops }),
            Response::ViewChanged { ops: None, .. } => Ok(Wait::Reset(self.view_read(view, pos, len)?)),
            _ => Err("unexpected answer".into()),
        }
    }

    pub fn view_close(&self, view: u64) {
        let _ = self.request(Request::ViewClose { view });
    }

    /// Opens a group view and reads its window.
    pub fn group_open(&self, libraries: &[String], spec: &GroupSpec, pos: u64, len: u64) -> Result<Groups, String> {
        groups(self.request(group_request(libraries, spec, pos, len))?)
    }

    pub fn group_read(&self, view: u64, pos: u64, len: u64) -> Result<Groups, String> {
        groups(self.request(Request::GroupRead { view, window: window(pos, len) })?)
    }

    pub fn group_wait(&self, view: u64, version: u64, pos: u64, len: u64, timeout: std::time::Duration) -> Result<GroupWait, String> {
        let req = Request::GroupWait { view, version, window: window(pos, len), timeout_ms: timeout.as_millis() as u64 };
        match self.call_alone(req)? {
            Response::GroupsChanged { version, total, ops: Some(ops) } => Ok(GroupWait::Ops { version, total, ops }),
            Response::GroupsChanged { ops: None, .. } => Ok(GroupWait::Reset(self.group_read(view, pos, len)?)),
            _ => Err("unexpected answer".into()),
        }
    }

    pub fn group_close(&self, view: u64) {
        let _ = self.request(Request::GroupClose { view });
    }

    /// One record of library `ns` by its ID; None when there is none.
    fn record(&self, ns: &str, id: &str) -> Result<Option<RecordView>, String> {
        match self.request(Request::RecordGet { ns: ns.into(), id: id.into() }) {
            Ok(Response::Records { records }) => Ok(records.into_iter().next()),
            Ok(_) => Err("unexpected answer".into()),
            Err(e) if e.contains("no such record") => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The records in the folder of `path` in library `ns` (its own files
    /// only); none at the library's root (that would read the whole library).
    fn folder_records(&self, ns: &str, path: &str) -> Result<Vec<RecordView>, String> {
        let folder = folder_of(path);
        if folder.trim_matches('/').is_empty() {
            return Ok(Vec::new());
        }
        let found = self.query(ns, &[&quoted("path^", &format!("{folder}/"))])?;
        Ok(found.into_iter().filter(|r| text(r, "path").is_some_and(|p| folder_of(&p) == folder)).collect())
    }

    /// Item `id` (a file's record ID) of library `ns` with its folder's
    /// pictures and subtitles ([`item_of_records`]); None when there is no
    /// such record.
    pub fn item(&self, ns: &str, id: &str) -> Result<Option<Item>, String> {
        let Some(r) = self.record(ns, id)? else { return Ok(None) };
        let folder = match text(&r, "path") {
            Some(p) => self.folder_records(ns, &p)?,
            None => Vec::new(),
        };
        Ok(Some(item_of_records(ns, &r, &folder)))
    }

    /// The picture of `folder` in library `ns` named first in `names` (one
    /// `path^` query; none at the library's root): a card's poster or cover
    /// when its row has none of its own.
    pub fn folder_picture(&self, ns: &str, folder: &str, names: &[String]) -> Result<Option<Image>, String> {
        let folder = folder.trim_end_matches('/');
        if folder.trim_matches('/').is_empty() {
            return Ok(None);
        }
        let found = self.query(ns, &[&quoted("path^", &format!("{folder}/"))])?;
        Ok(picture_named(ns, folder, &found, names))
    }

    /// The album whose tracks carry `audio.albumkey` `key` in any of
    /// `libraries`, as vork-music reads it: its tracks, then the images and
    /// cue sheets of their folders (only those folders' own files; none for a
    /// track at the root).
    pub fn album(&self, libraries: &[String], key: &str) -> Result<Option<Album>, String> {
        let mut recs: Vec<Rec> = Vec::new();
        for ns in libraries {
            let found = self.query(ns, &[&kind("music"), &quoted("audio.albumkey", key)])?;
            recs.extend(found.iter().map(|r| Rec::from_view(ns, r)));
        }
        for (ns, folder) in music::folder_scans(&recs) {
            for r in self.query(&ns, &[&quoted("path^", &format!("{folder}/"))])? {
                let rec = Rec::from_view(&ns, &r);
                if music::in_folder(&rec, &folder) && !recs.iter().any(|x| x.ns == rec.ns && x.id == rec.id) {
                    recs.push(rec);
                }
            }
        }
        Ok(music::album_of_records(&recs, key))
    }

    /// Next up: for the series of the 10 newest played episodes, the first
    /// unplayed episode after the one played last, read from the series'
    /// season and episode views (not from a whole library).
    pub fn next_up(&self, libraries: &[String], plays: &[Play]) -> Vec<Item> {
        let played = played_items(plays);
        let mut newest: Vec<&Play> = plays.iter().filter(|p| p.played).collect();
        newest.sort_by(|a, b| b.at_ms.cmp(&a.at_ms));
        let mut seen: Vec<String> = Vec::new();
        let mut out = Vec::new();
        for p in newest {
            if seen.len() >= 10 {
                break;
            }
            // A play is kept in the library the user chose for them, the file may be in another.
            let Some(r) = std::iter::once(&p.ns).chain(libraries.iter().filter(|l| **l != p.ns)).find_map(|ns| self.record(ns, &p.item).ok().flatten()) else { continue };
            let Some((series, season, episode)) = episode_of(&r) else { continue };
            if seen.contains(&series) {
                continue;
            }
            seen.push(series.clone());
            if let Some((ns, next)) = self.next_in_series(libraries, &series, (season, episode), &played) {
                out.push(item_of_records(&ns, &next, &[]));
            }
        }
        out
    }

    /// The first unplayed episode of `series` after `last`, a season at a time.
    fn next_in_series(&self, libraries: &[String], series: &str, last: (i64, i64), played: &HashSet<String>) -> Option<(String, RecordView)> {
        let g = self.group_open(libraries, &GroupSpec::Seasons { series: series.into() }, 0, WHOLE).ok()?;
        self.group_close(g.view);
        let mut seasons: Vec<i64> = g.groups.iter().filter_map(|g| g.value.trim().parse().ok()).filter(|s| *s >= last.0).collect();
        seasons.sort();
        seasons.dedup();
        for season in seasons {
            let Ok(p) = self.view_open(libraries, &Spec::Episodes { series: series.into(), season }, 0, WHOLE) else { continue };
            self.view_close(p.view);
            let episodes: Vec<(String, RecordView)> = p.rows.into_iter().map(|r| (r.library, r.record)).collect();
            if let Some(next) = next_after(last, &episodes, played) {
                return Some(next);
            }
        }
        None
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use libvork::{Request, WindowSpec};

    fn libs() -> Vec<String> {
        vec!["films".to_string(), "tv".to_string()]
    }

    fn view(spec: &Spec, pos: u64, len: u64) -> (Vec<String>, Vec<String>, Vec<String>, bool, WindowSpec) {
        match view_request(&libs(), spec, pos, len) {
            Request::ViewOpen { libraries, terms, order, keys, blocks, window } => {
                assert_eq!(libraries, libs());
                (terms, order, keys, blocks, window)
            }
            _ => panic!(),
        }
    }

    fn group(spec: &GroupSpec) -> (Vec<String>, String, String, Vec<String>, bool, Vec<String>) {
        match group_request(&libs(), spec, 0, 200) {
            Request::GroupOpen { libraries, terms, key, bucket, order, desc, keys, window, .. } => {
                assert_eq!(libraries, libs());
                assert_eq!(window, WindowSpec::Start { pos: 0, len: 200 });
                (terms, key, bucket, order, desc, keys)
            }
            _ => panic!(),
        }
    }

    #[test]
    fn films_by_title_and_recently_added() {
        let (terms, order, keys, blocks, window) = view(&Spec::Films { order: FilmOrder::Title }, 200, 200);
        assert_eq!(terms, vec!["file.kind=movie"]);
        assert_eq!(order, vec!["sort.title"]);
        assert!(blocks);
        assert_eq!(window, WindowSpec::Start { pos: 200, len: 200 });
        for k in ["file.*", "media.*", "path", "duration", "block:*"] {
            assert!(keys.iter().any(|x| x == k), "{k}");
        }
        let (terms, order, _, _, window) = view(&Spec::Films { order: FilmOrder::Added }, 0, 20);
        assert_eq!(terms, vec!["file.kind=movie"]);
        assert_eq!(order, vec!["mtime desc"]);
        assert_eq!(window, WindowSpec::Start { pos: 0, len: 20 });
    }

    #[test]
    fn a_seasons_episodes_by_fallback_keys() {
        let (terms, order, ..) = view(&Spec::Episodes { series: "Mr. Bean".into(), season: 1 }, 0, 200);
        assert_eq!(terms, vec!["file.kind=episode", "media.series|file.series=\"Mr. Bean\"", "media.season|file.season=1"]);
        assert_eq!(order, vec!["media.episode|file.episode", "path"]);
    }

    #[test]
    fn a_series_named_by_a_number_stays_a_name() {
        let (terms, ..) = view(&Spec::Episodes { series: "2019".into(), season: 0 }, 0, 200);
        assert_eq!(terms[1], "media.series|file.series=\"2019\"");
        assert_eq!(terms[2], "media.season|file.season=0");
        let (terms, ..) = group(&GroupSpec::Seasons { series: "2019".into() });
        assert_eq!(terms, vec!["file.kind=episode", "media.series|file.series=\"2019\""]);
    }

    #[test]
    fn home_videos_books_search_continue() {
        let (terms, order, ..) = view(&Spec::HomeVideos, 0, 200);
        assert_eq!((terms, order), (vec!["file.kind=personal".to_string()], vec!["when desc".to_string()]));
        let (terms, order, ..) = view(&Spec::BookParts { title: "1984".into() }, 0, 200);
        assert_eq!((terms, order), (vec!["file.kind=audiobook".to_string(), "file.title=\"1984\"".to_string()], vec!["path".to_string()]));
        let (terms, order, ..) = view(&Spec::Search { q: "mr  b bean".into() }, 0, 200);
        assert_eq!(terms, vec!["has:file.kind", "find^=mr", "find^=bean"]);
        assert_eq!(order, vec!["sort.title"]);
        let (terms, order, keys, _, window) = view(&Spec::Continue, 0, 20);
        assert_eq!(terms, vec!["type=media.play", "media.played=false"]);
        assert_eq!(order, vec!["media.at desc"]);
        assert!(keys.iter().any(|k| k == "media.*"));
        assert_eq!(window, WindowSpec::Start { pos: 0, len: 20 });
    }

    /// Review Focus 4: a library's media with derived keys, and its media files with or without.
    #[test]
    fn counts_of_sorted_and_all_media_files() {
        let (terms, _, _, _, window) = view(&Spec::Library, 5, 200);
        assert_eq!(terms, vec!["has:file.kind"]);
        assert_eq!(window, WindowSpec::Start { pos: 5, len: 0 });
        let (terms, _, _, _, window) = view(&Spec::Unsorted, 0, 200);
        assert_eq!(terms, vec!["has:path", "mime^=video/ | mime^=audio/"]);
        assert!(!terms.iter().any(|t| t.contains("file.kind")));
        assert_eq!(window, WindowSpec::Start { pos: 0, len: 0 });
    }

    #[test]
    fn series_and_their_seasons() {
        let (terms, key, bucket, order, desc, keys) = group(&GroupSpec::Series);
        assert_eq!(terms, vec!["file.kind=episode"]);
        assert_eq!((key.as_str(), bucket.as_str(), desc), ("media.series|file.series", "value", false));
        assert_eq!(order, vec!["media.season|file.season", "media.episode|file.episode"]);
        assert!(keys.iter().any(|k| k == "block:*"));
        let (terms, key, _, order, ..) = group(&GroupSpec::Seasons { series: "Mr. Bean".into() });
        assert_eq!(terms, vec!["file.kind=episode", "media.series|file.series=\"Mr. Bean\""]);
        assert_eq!(key, "media.season|file.season");
        assert_eq!(order, vec!["media.episode|file.episode"]);
    }

    #[test]
    fn music_and_books() {
        let (terms, key, bucket, ..) = group(&GroupSpec::Albums);
        assert_eq!((terms, key.as_str(), bucket.as_str()), (vec!["file.kind=music".to_string()], "audio.albumkey", "value"));
        let (terms, key, ..) = group(&GroupSpec::Artists);
        assert_eq!((terms, key.as_str()), (vec!["file.kind=music".to_string()], "sort.artist"));
        let (terms, key, ..) = group(&GroupSpec::ArtistAlbums { artist: "queen".into() });
        assert_eq!((terms, key.as_str()), (vec!["file.kind=music".to_string(), "sort.artist=\"queen\"".to_string()], "audio.albumkey"));
        let (terms, key, bucket, order, desc, _) = group(&GroupSpec::Books);
        assert_eq!((terms, key.as_str(), bucket.as_str(), desc), (vec!["file.kind=audiobook".to_string()], "file.title", "value", false));
        assert_eq!(order, vec!["path"]);
    }
}
