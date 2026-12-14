//! What the libraries hold, as Jellyfin's items: films, series with their
//! seasons and episodes, music by artist and album, audiobooks.
//!
//! Built from the records' paths and attributes (`path`, `mime`, `duration`,
//! `audio.*`), the way Jellyfin reads a folder: `Title (Year)/Title.mkv`,
//! `Series/Season 1/Series - S01E02 - Name.mkv`, `Artist/Album/01 Track.flac`,
//! a subtitle file beside its video (`Film.et.srt`). A file's item ID is its
//! record's ID; folders' (views, series, seasons, albums, artists) are made
//! from their names, so they stay the same across rebuilds.

use std::collections::HashMap;

use libvork::{AttrValue, RecordView};
use regex::Regex;
use sha2::{Digest, Sha256};
use vork_jellyfin::Guid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    View(ViewKind),
    Movie,
    Series,
    Season,
    Episode,
    MusicArtist,
    MusicAlbum,
    Audio,
    AudioBook,
    /// One's own video: from a phone or camera, or kept with one's photos.
    Video,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ViewKind {
    Movies,
    Shows,
    Music,
    Books,
    HomeVideos,
}

impl ViewKind {
    pub fn name(self) -> &'static str {
        match self {
            ViewKind::Movies => "Movies",
            ViewKind::Shows => "Shows",
            ViewKind::Music => "Music",
            ViewKind::Books => "Books",
            ViewKind::HomeVideos => "Home videos",
        }
    }
}

/// A file's content, where to read it.
#[derive(Debug, Clone)]
pub struct File {
    pub ns: String,
    pub cap: String,
    pub size: u64,
    pub path: String,
    /// Its extension, lowercased: what Jellyfin calls the container.
    pub container: String,
    pub mime: Option<String>,
}

/// A picture for an item: an image record's small block (`thumb`, storage
/// ADR-0026; the content itself when it has none) and its whole content.
#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    pub ns: String,
    pub thumb: String,
    pub full: String,
}

/// A subtitle file beside a video.
#[derive(Debug, Clone)]
pub struct Subtitle {
    pub file: File,
    pub language: Option<String>,
    pub forced: bool,
    pub hearing_impaired: bool,
}

#[derive(Debug, Clone)]
pub struct Item {
    pub id: Guid,
    pub kind: Kind,
    pub name: String,
    pub sort_name: String,
    pub parent: Option<Guid>,
    /// The view (top folder) it's in.
    pub view: Guid,
    pub year: Option<i32>,
    /// Episode, track or season number.
    pub index: Option<i32>,
    /// An episode's season, a track's disc.
    pub parent_index: Option<i32>,
    pub series: Option<(Guid, String)>,
    pub season: Option<(Guid, String)>,
    pub album: Option<(Guid, String)>,
    pub artist: Option<(Guid, String)>,
    pub run_time_ticks: Option<i64>,
    pub file: Option<File>,
    pub subtitles: Vec<Subtitle>,
    pub children: Vec<Guid>,
    /// Its poster or cover: `poster.jpg`, `folder.jpg`, `cover.jpg`, … in its
    /// folder (Jellyfin's and Kodi's names), or `<video>-poster.jpg`.
    pub image: Option<Image>,
    /// A wide picture behind it: `fanart.jpg`, `backdrop.jpg`, …
    pub backdrop: Option<Image>,
    /// What a catalogue says about it (`media.overview`, vork-classify).
    pub overview: Option<String>,
    /// How sure its catalogue match is (`media.match`); None when unmatched.
    pub matched: Option<f64>,
    /// A track in a whole-album file: its start and end there, in ms (from the
    /// cue sheet beside it); the end None for the last track.
    pub clip: Option<(i64, Option<i64>)>,
}

#[derive(Default)]
pub struct Catalog {
    pub items: HashMap<Guid, Item>,
    /// The views in a fixed order.
    pub views: Vec<Guid>,
}

pub(crate) const VIDEO: &[&str] = &["mkv", "mp4", "m4v", "avi", "mov", "webm", "ts", "m2ts", "wmv", "mpg", "mpeg", "ogv", "3gp"];
pub(crate) const AUDIO: &[&str] = &["mp3", "flac", "m4a", "ogg", "opus", "wav", "aac", "wma", "alac", "aiff", "ape", "wv"];
pub(crate) const BOOK_AUDIO: &[&str] = &["m4b"];
pub(crate) const SUBTITLE: &[&str] = &["srt", "vtt", "ass", "ssa", "sub"];
pub(crate) const IMAGE: &[&str] = &["jpg", "jpeg", "png", "webp"];
/// A folder's poster, the first preferred.
pub(crate) const POSTER: &[&str] = &["poster", "folder", "cover", "movie", "show", "front", "albumart", "artist", "default"];
pub(crate) const BACKDROP: &[&str] = &["fanart", "backdrop", "background", "art"];

/// A stable ID for a folder-like item: from its kind and name.
pub fn made_id(kind: &str, key: &str) -> Guid {
    let h = Sha256::digest(format!("vork-media/{kind}/{}", key.to_lowercase()).as_bytes());
    let mut b = [0u8; 16];
    b.copy_from_slice(&h[..16]);
    Guid(b)
}

/// A record's named block (`block:poster` = 1 → its second block).
fn block_of(r: &RecordView, key: &str) -> Option<String> {
    match attr(r, key) {
        Some(AttrValue::Int(i)) if *i > 0 => r.blocks.get(*i as usize).cloned(),
        _ => None,
    }
}

/// What vork-classify wrote about a film or an episode: its name, year,
/// overview and how sure the match is. True when it named the item.
fn catalogue(item: &mut Item, r: &RecordView) -> bool {
    item.overview = attr_str(r, "media.overview");
    item.matched = attr_num(r, "media.match");
    if let Some(y) = attr_num(r, "media.year") {
        item.year = Some(y as i32);
    }
    match attr_str(r, "media.title") {
        Some(t) => {
            if item.kind == Kind::Movie {
                item.sort_name = sort_name(&t);
            }
            item.name = t;
            true
        }
        None => false,
    }
}

fn attr<'a>(r: &'a RecordView, key: &str) -> Option<&'a AttrValue> {
    r.attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn attr_str(r: &RecordView, key: &str) -> Option<String> {
    match attr(r, key)? {
        AttrValue::Str(s) => Some(s.clone()),
        AttrValue::Int(i) => Some(i.to_string()),
        AttrValue::List(l) => l.first().and_then(|v| if let AttrValue::Str(s) = v { Some(s.clone()) } else { None }),
        _ => None,
    }
}

fn attr_num(r: &RecordView, key: &str) -> Option<f64> {
    match attr(r, key)? {
        AttrValue::Int(i) => Some(*i as f64),
        AttrValue::Float(f) => Some(*f),
        AttrValue::Str(s) => s.split('/').next()?.trim().parse().ok(),
        _ => None,
    }
}

/// The name a sort goes by: without a leading article, lowercased.
pub(crate) fn sort_name(name: &str) -> String {
    let l = name.to_lowercase();
    for a in ["the ", "a ", "an "] {
        if let Some(rest) = l.strip_prefix(a) {
            return rest.to_string();
        }
    }
    l
}

struct Patterns {
    episode: Regex,
    year: Regex,
    quality: Regex,
    season_dir: Regex,
    track: Regex,
    /// A phone's or camera's video by its name: `VID_20231201_…`, `PXL_…`,
    /// `IMG_1234`, `20231201_123456`, `VID-20231201-WA0001`.
    camera_file: Regex,
    /// A name that's only an ID (Immich's, a phone gallery's).
    uuid: Regex,
}

impl Patterns {
    fn new() -> Patterns {
        Patterns {
            episode: Regex::new(r"(?i)\bS(\d{1,2})\s?E(\d{1,3})(?:-?E\d{1,3})?\b").unwrap(),
            year: Regex::new(r"^(.*?)\s*\((\d{4})\)\s*$").unwrap(),
            quality: Regex::new(r"(?i)\s+(?:[\[(]?(?:WEB-?Rip|WEB-?DL|Blu-?Ray|BDRip|BRRip|HDTV|DVDRip|Remux|\d{3,4}p)\b).*$").unwrap(),
            season_dir: Regex::new(r"(?i)^(?:season\s*(\d+)|specials|s(\d+))$").unwrap(),
            track: Regex::new(r"^(?:(\d{1,2})-)?(\d{1,3})[\s._-]+(.+)$").unwrap(),
            uuid: Regex::new(r"(?i)^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}").unwrap(),
            camera_file: Regex::new(r"(?i)^(?:(?:VID|IMG|PXL|MOV|MVI|DSC|DJI|GOPR|GX\d{2}|Screen[_ ]?Recording)[_-]?\d|\d{8}[_-]\d{6})").unwrap(),
        }
    }

    /// `Title (2023) WEBRip-1080p` → (`Title`, 2023).
    fn title_year(&self, s: &str) -> (String, Option<i32>) {
        let s = self.quality.replace(s, "").trim().to_string();
        match self.year.captures(&s) {
            Some(c) => (c[1].trim().to_string(), c[2].parse().ok()),
            None => (s, None),
        }
    }
}

/// Whether a video is one's own rather than a film or an episode: so marked
/// (`media.kind = personal`), else as it looks while nothing marks it: taken
/// by a camera (`taken`, `camera`), from a photo library (`immich.id`), named
/// as a phone names them, or in a `2023/` or `2023/05/` folder.
fn personal(r: &RecordView, p: &Patterns, dirs: &[&str], stem: &str) -> bool {
    match attr_str(r, "media.kind").as_deref() {
        Some("personal") => return true,
        Some(_) => return false,
        None => {}
    }
    // A creation time alone says nothing: encoders write one into films too.
    attr(r, "camera").is_some()
        || attr(r, "geo").is_some()
        || attr(r, "immich.id").is_some()
        || p.camera_file.is_match(stem)
        || dirs.iter().any(|d| d.len() == 4 && (d.starts_with("19") || d.starts_with("20")) && d.chars().all(|c| c.is_ascii_digit()))
}

/// `2020-12-16 15:44` (UTC) from milliseconds since 1970.
fn date_time(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil from days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", rem / 3600, rem % 3600 / 60)
}

/// A folder's key: its library and path (`ns\0a/b`).
fn folder_key(ns: &str, dirs: &[&str]) -> String {
    format!("{ns}\u{0}{}", dirs.join("/"))
}

/// A subtitle file's stem as its video's stem, language, forced and
/// hearing-impaired flags: `Film.et.srt`, `Film.et.sdh.srt`, `Film.en.forced.srt`.
pub(crate) fn subtitle_parts(stem: &str) -> (String, Option<String>, bool, bool) {
    let mut parts: Vec<&str> = stem.split('.').collect();
    let mut language = None;
    let (mut forced, mut hi) = (false, false);
    while parts.len() > 1 {
        let last = parts[parts.len() - 1].to_lowercase();
        match last.as_str() {
            "forced" => forced = true,
            "sdh" | "hi" | "cc" => hi = true,
            l if (l.len() == 2 || l.len() == 3) && l.chars().all(|ch| ch.is_ascii_alphabetic()) => {
                language.get_or_insert(l.to_string());
            }
            _ => break,
        }
        parts.pop();
    }
    (parts.join("."), language, forced, hi)
}

pub(crate) fn split_name(path: &str) -> (Vec<&str>, &str, String, String) {
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    let file = parts.last().copied().unwrap_or("");
    let (stem, ext) = match file.rfind('.') {
        Some(i) => (file[..i].to_string(), file[i + 1..].to_lowercase()),
        None => (file.to_string(), String::new()),
    };
    (parts[..parts.len().saturating_sub(1)].to_vec(), file, stem, ext)
}

impl Catalog {
    /// The catalog of these libraries' records.
    pub fn build(libraries: &[(String, Vec<RecordView>)]) -> Catalog {
        let p = Patterns::new();
        let mut c = Catalog::default();
        let mut subs: Vec<(String, String, Subtitle)> = Vec::new(); // (folder, stem, sub)
        let mut videos_by_folder: HashMap<String, Vec<Guid>> = HashMap::new();
        // Pictures by folder (lowercased stem → picture), and the folder each
        // item made from a folder stands for.
        let mut images: HashMap<String, Vec<(String, Image)>> = HashMap::new();
        // Pictures a catalogue gave (TMDB posters, a video's own frame):
        // used when its folder has none of its own.
        let mut catalogued: HashMap<Guid, Image> = HashMap::new();
        let mut named: std::collections::HashSet<Guid> = std::collections::HashSet::new();
        let mut folder_of: HashMap<Guid, String> = HashMap::new();
        let mut movies_by_folder: HashMap<String, Vec<(Guid, String)>> = HashMap::new();
        for (ns, records) in libraries {
            // Cue sheets: a whole album in one file is shown as its tracks.
            let sheets: Vec<libvork::cue::Sheet> = records
                .iter()
                .filter_map(|r| libvork::cue::Sheet::new(&attr_str(r, "path")?, attr_str(r, "cue.title"), attr_str(r, "cue.performer"), attr_str(r, "cue.file"), &attr_str(r, "cue.tracks")?))
                .collect();
            for r in records {
                let Some(path) = attr_str(r, "path") else { continue };
                let Some(cap) = r.blocks.first() else { continue };
                let Ok(id) = r.id.parse::<Guid>() else { continue };
                let (dirs, _file, stem, ext) = split_name(&path);
                let file = File {
                    ns: ns.clone(),
                    cap: cap.clone(),
                    size: attr_num(r, "size").unwrap_or(0.0) as u64,
                    path: path.clone(),
                    container: ext.clone(),
                    mime: attr_str(r, "mime"),
                };
                let ticks = attr_num(r, "duration").map(|s| (s * 10_000_000.0) as i64);
                let top = dirs.first().map(|d| d.to_lowercase()).unwrap_or_default();
                // A folder by library and path: two libraries' `Music/01` are two folders.
                let folder = folder_key(ns, &dirs);
                if IMAGE.contains(&ext.as_str()) {
                    let thumb = match attr(r, "block:thumb") {
                        Some(AttrValue::Int(i)) if *i > 0 => r.blocks.get(*i as usize).cloned(),
                        _ => None,
                    };
                    let image = Image { ns: ns.clone(), thumb: thumb.unwrap_or_else(|| cap.clone()), full: cap.clone() };
                    images.entry(folder.to_lowercase()).or_default().push((stem.to_lowercase(), image));
                } else if SUBTITLE.contains(&ext.as_str()) {
                    let (base, language, forced, hi) = subtitle_parts(&stem);
                    subs.push((folder, base, Subtitle { file, language, forced, hearing_impaired: hi }));
                } else if BOOK_AUDIO.contains(&ext.as_str()) || (top == "books" && AUDIO.contains(&ext.as_str())) {
                    let view = c.view(ViewKind::Books);
                    // `Books/Author/Book/…` (a folder per book), `Books/Author/Book.m4b` (one file per
                    // book, named by it), `Books/Book/part 1.mp3`, `Books/Book.m4b`.
                    let inner: Vec<&str> = dirs.iter().copied().skip(if top == "books" { 1 } else { 0 }).collect();
                    let one_file = BOOK_AUDIO.contains(&ext.as_str());
                    let (name, folder_author) = match inner.len() {
                        0 => (stem.to_string(), None),
                        1 if one_file => (stem.to_string(), Some(inner[0].to_string())),
                        1 => (inner[0].to_string(), None),
                        n => (inner[n - 1].to_string(), Some(inner[n - 2].to_string())),
                    };
                    let author = folder_author.or_else(|| attr_str(r, "audio.artist"));
                    // "Author - Title.m4b": the title alone.
                    let name = match &author {
                        Some(a) => name.strip_prefix(&format!("{a} - ")).map(str::to_string).unwrap_or(name),
                        None => name,
                    };
                    let (title, year) = p.title_year(&name);
                    let mut item = c.file_item(id, Kind::AudioBook, attr_str(r, "audio.album").unwrap_or(title), view, file, ticks);
                    item.year = year.or_else(|| attr_num(r, "audio.year").map(|y| y as i32));
                    item.artist = author.map(|a| (made_id("person", &a), a));
                    folder_of.insert(id, folder.clone());
                    c.insert_under(item, view);
                } else if AUDIO.contains(&ext.as_str()) {
                    let view = c.view(ViewKind::Music);
                    let sheet = libvork::cue::sheet_for(&path, attr_num(r, "duration"), &sheets);
                    let artist = sheet
                        .and_then(|sh| sh.performer.clone())
                        .or_else(|| attr_str(r, "audio.albumartist"))
                        .or_else(|| attr_str(r, "audio.artist"))
                        .or_else(|| if dirs.len() >= 3 { Some(dirs[dirs.len() - 2].to_string()) } else { None })
                        .unwrap_or_else(|| "Unknown artist".into());
                    let album_name = sheet.and_then(|sh| sh.title.clone()).or_else(|| attr_str(r, "audio.album")).or_else(|| dirs.last().map(|d| d.to_string())).unwrap_or_else(|| "Unknown album".into());
                    let (album_title, album_year) = p.title_year(&album_name);
                    let artist_id = c.folder(Kind::MusicArtist, &artist, &artist, view, view);
                    let album_id = c.folder(Kind::MusicAlbum, &format!("{artist}/{album_title}"), &album_title, artist_id, view);
                    folder_of.entry(album_id).or_insert_with(|| folder.clone());
                    // `Artist/Album/…`: the artist's picture is in the folder above.
                    if dirs.len() >= 2 && dirs[dirs.len() - 2].eq_ignore_ascii_case(&artist) {
                        folder_of.entry(artist_id).or_insert_with(|| folder_key(ns, &dirs[..dirs.len() - 1]));
                    }
                    if let Some(a) = c.items.get_mut(&album_id) {
                        a.year = a.year.or(album_year).or_else(|| attr_num(r, "audio.year").map(|y| y as i32));
                        a.artist = Some((artist_id, artist.clone()));
                    }
                    // The cover vork-classify fetched (one block shared by the album's tracks).
                    if let Some(cv) = block_of(r, "block:cover") {
                        catalogued.entry(album_id).or_insert(Image { ns: ns.clone(), thumb: cv.clone(), full: cv.clone() });
                    }
                    // The artist's photo vork-classify fetched.
                    if let Some(ph) = block_of(r, "block:artist") {
                        catalogued.entry(artist_id).or_insert(Image { ns: ns.clone(), thumb: ph.clone(), full: ph });
                    }
                    if let Some(sh) = sheet {
                        let whole_ms = ticks.map(|t| t / 10_000);
                        for part in &sh.parts {
                            let pid = made_id("cue-track", &format!("{}/{}", r.id, part.n));
                            let name = part.title.clone().unwrap_or_else(|| format!("Track {}", part.n));
                            let len = part.end_ms.or(whole_ms).map(|e| (e - part.start_ms) * 10_000);
                            let mut item = c.file_item(pid, Kind::Audio, name, view, file.clone(), len);
                            item.index = Some(part.n as i32);
                            item.clip = Some((part.start_ms, part.end_ms));
                            item.album = Some((album_id, album_title.clone()));
                            item.artist = Some((artist_id, part.performer.clone().unwrap_or_else(|| artist.clone())));
                            item.year = c.items.get(&album_id).and_then(|a| a.year);
                            c.insert_under(item, album_id);
                        }
                        continue;
                    }
                    let (num, title) = match p.track.captures(&stem) {
                        Some(cap) => (cap[2].parse().ok(), cap[3].to_string()),
                        None => (None, stem.clone()),
                    };
                    let mut item = c.file_item(id, Kind::Audio, attr_str(r, "audio.title").unwrap_or(title), view, file, ticks);
                    item.index = attr_num(r, "audio.track").map(|n| n as i32).or(num);
                    item.parent_index = attr_num(r, "audio.disc").map(|n| n as i32);
                    item.album = Some((album_id, album_title));
                    item.artist = Some((artist_id, artist));
                    item.year = attr_num(r, "audio.year").map(|y| y as i32);
                    c.insert_under(item, album_id);
                } else if VIDEO.contains(&ext.as_str()) {
                    // One's own videos (`media.kind = personal`, or so they look
                    // until something says): by date, not among the films.
                    if personal(r, &p, &dirs, &stem) {
                        let view = c.view(ViewKind::HomeVideos);
                        let at = attr_num(r, "taken").or_else(|| attr_num(r, "mtime")).map(|t| if t > 1e11 { t as i64 } else { (t * 1000.0) as i64 });
                        let named = !(p.camera_file.is_match(&stem) || p.uuid.is_match(&stem));
                        let name = match at {
                            Some(ms) if !named => date_time(ms),
                            _ => stem.clone(),
                        };
                        let mut item = c.file_item(id, Kind::Video, name, view, file, ticks);
                        item.year = at.map(|ms| date_time(ms)[..4].parse().unwrap_or(0)).filter(|y| *y > 0);
                        // Newest first.
                        item.sort_name = format!("{:015}", 999_999_999_999_999i64 - at.unwrap_or(0));
                        // Its own small picture (vØrk Photos' thumbnail).
                        let block = |k: &str| match attr(r, k) {
                            Some(AttrValue::Int(i)) if *i > 0 => r.blocks.get(*i as usize).cloned(),
                            _ => None,
                        };
                        if let Some(thumb) = block("block:thumb") {
                            item.image = Some(Image { ns: ns.clone(), full: block("block:preview").unwrap_or_else(|| thumb.clone()), thumb });
                        }
                        c.insert_under(item, view);
                        continue;
                    }
                    if let Some(ep) = p.episode.captures(&stem) {
                        let view = c.view(ViewKind::Shows);
                        let season_no: i32 = ep[1].parse().unwrap_or(1);
                        let episode_no: i32 = ep[2].parse().unwrap_or(0);
                        // The series is the folder above `Season N`/`Specials`, else the file's folder.
                        let (series_dir, series_folder) = match dirs.iter().rposition(|d| p.season_dir.is_match(d)) {
                            Some(i) if i > 0 => (dirs[i - 1], folder_key(ns, &dirs[..i])),
                            _ => (dirs.last().copied().unwrap_or(&stem), folder.clone()),
                        };
                        let (series_name, series_year) = p.title_year(series_dir);
                        let series_id = c.folder(Kind::Series, &series_name, &series_name, view, view);
                        folder_of.entry(series_id).or_insert(series_folder);
                        if let Some(s) = c.items.get_mut(&series_id) {
                            s.year = s.year.or(series_year);
                        }
                        let season_name = if season_no == 0 { "Specials".to_string() } else { format!("Season {season_no}") };
                        let season_id = c.folder(Kind::Season, &format!("{series_name}/{season_no}"), &season_name, series_id, view);
                        if dirs.last().is_some_and(|d| p.season_dir.is_match(d)) {
                            folder_of.entry(season_id).or_insert_with(|| folder.clone());
                        }
                        if let Some(s) = c.items.get_mut(&season_id) {
                            s.index = Some(season_no);
                            s.series = Some((series_id, series_name.clone()));
                            s.sort_name = format!("{season_no:04}");
                        }
                        // `Series - S01E02 - Name WEBDL-1080p` → `Name`
                        let after = stem[ep.get(0).unwrap().end()..].trim_start_matches([' ', '-', '.', '_']);
                        let (title, _) = p.title_year(after);
                        let title = if title.is_empty() { format!("Episode {episode_no}") } else { title };
                        let mut item = c.file_item(id, Kind::Episode, title, view, file, ticks);
                        item.index = Some(episode_no);
                        item.parent_index = Some(season_no);
                        item.sort_name = format!("{season_no:04}-{episode_no:04}");
                        if catalogue(&mut item, r) {
                            named.insert(id);
                        }
                        // The catalogue's number (TVDB's and TMDB's differ in specials).
                        if let Some(n) = attr_num(r, "media.episode").map(|n| n as i32) {
                            item.index = Some(n);
                            item.sort_name = format!("{season_no:04}-{n:04}");
                        }
                        if let Some(thumb) = block_of(r, "block:thumb") {
                            catalogued.insert(id, Image { ns: ns.clone(), full: block_of(r, "block:preview").unwrap_or_else(|| thumb.clone()), thumb });
                        }
                        if let Some(p) = block_of(r, "block:poster") {
                            catalogued.entry(series_id).or_insert(Image { ns: ns.clone(), thumb: p.clone(), full: p });
                        }
                        item.series = Some((series_id, series_name));
                        item.season = Some((season_id, season_name));
                        c.insert_under(item, season_id);
                        videos_by_folder.entry(folder).or_default().push(id);
                    } else {
                        let view = c.view(ViewKind::Movies);
                        // `Movies/Title (Year)/file.mkv`: the folder names it; a file
                        // straight in a top folder names itself.
                        let name_from = if dirs.len() >= 2 { dirs[dirs.len() - 1] } else { &stem };
                        let (title, year) = p.title_year(name_from);
                        let mut item = c.file_item(id, Kind::Movie, title, view, file, ticks);
                        item.year = year;
                        if catalogue(&mut item, r) {
                            named.insert(id);
                        }
                        if let Some(p) = block_of(r, "block:poster") {
                            catalogued.insert(id, Image { ns: ns.clone(), thumb: p.clone(), full: p });
                        }
                        // A film alone in its folder: the folder's pictures are its own
                        // (one of several isn't, below).
                        if dirs.len() >= 2 {
                            folder_of.insert(id, folder.clone());
                        }
                        c.insert_under(item, view);
                        movies_by_folder.entry(folder.clone()).or_default().push((id, stem.clone()));
                        videos_by_folder.entry(folder).or_default().push(id);
                    }
                }
            }
        }
        // Several films in one folder: each named by its own file, and the
        // folder's pictures are none of theirs.
        for list in movies_by_folder.values().filter(|l| l.len() > 1) {
            for (id, stem) in list {
                folder_of.remove(id);
                if named.contains(id) {
                    continue;
                }
                let (title, year) = p.title_year(stem);
                if let Some(it) = c.items.get_mut(id) {
                    it.sort_name = sort_name(&title);
                    it.name = title;
                    it.year = year;
                }
            }
        }
        // Subtitles go with the video in their folder whose file name they start with.
        for (folder, stem, sub) in subs {
            let Some(ids) = videos_by_folder.get(&folder) else { continue };
            let target = ids
                .iter()
                .filter_map(|id| c.items.get(id).map(|it| (id, it)))
                .find(|(_, it)| it.file.as_ref().is_some_and(|f| split_name(&f.path).2.eq_ignore_ascii_case(&stem)))
                .or_else(|| if ids.len() == 1 { c.items.get(&ids[0]).map(|it| (&ids[0], it)) } else { None })
                .map(|(id, _)| *id);
            if let Some(id) = target {
                c.items.get_mut(&id).unwrap().subtitles.push(sub);
            }
        }
        for it in c.items.values_mut() {
            it.subtitles.sort_by(|a, b| a.language.cmp(&b.language));
            // `<video>-poster.jpg`, `<video>-thumb.jpg` or `<video>.jpg` beside a video.
            if let Some(f) = &it.file {
                let (dirs, _, stem, _) = split_name(&f.path);
                let stem = stem.to_lowercase();
                if let Some(list) = images.get(&folder_key(&f.ns, &dirs).to_lowercase()) {
                    let own = [format!("{stem}-poster"), format!("{stem}-thumb"), stem.clone()];
                    // A picture beside it wins; else the one it came with (a home video's thumbnail).
                    it.image = own.iter().find_map(|n| list.iter().find(|(s, _)| s == n)).map(|(_, i)| i.clone()).or(it.image.take());
                    it.backdrop = list.iter().find(|(s, _)| *s == format!("{stem}-fanart")).map(|(_, i)| i.clone()).or(it.backdrop.take());
                }
            }
            if let Some(list) = folder_of.get(&it.id).and_then(|f| images.get(&f.to_lowercase())) {
                let pick = |names: &[&str]| names.iter().find_map(|n| list.iter().find(|(s, _)| s == n)).map(|(_, i)| i.clone());
                it.image = it.image.take().or_else(|| pick(POSTER));
                it.backdrop = it.backdrop.take().or_else(|| pick(BACKDROP));
            }
        }
        for (id, image) in catalogued {
            if let Some(it) = c.items.get_mut(&id) {
                it.image = it.image.take().or(Some(image));
            }
        }
        // A season without its own poster shows its series'; an episode, its season's.
        let ids: Vec<Guid> = c.items.keys().copied().collect();
        for kind in [Kind::Season, Kind::Episode] {
            for id in &ids {
                let it = &c.items[id];
                if it.kind != kind || it.image.is_some() {
                    continue;
                }
                let from = it.parent.and_then(|p| c.items.get(&p)).map(|p| (p.image.clone(), p.backdrop.clone()));
                if let Some((image, backdrop)) = from {
                    let it = c.items.get_mut(id).unwrap();
                    it.image = image;
                    it.backdrop = it.backdrop.take().or(backdrop);
                }
            }
        }
        // An artist without a picture of their own shows their newest album's cover.
        for id in &ids {
            let it = &c.items[id];
            if it.kind != Kind::MusicArtist || it.image.is_some() {
                continue;
            }
            let cover = it
                .children
                .iter()
                .filter_map(|a| c.items.get(a))
                .filter(|a| a.image.is_some())
                .max_by_key(|a| a.year.unwrap_or(0))
                .and_then(|a| a.image.clone());
            c.items.get_mut(id).unwrap().image = cover;
        }
        let order = [ViewKind::Movies, ViewKind::Shows, ViewKind::Music, ViewKind::Books];
        c.views.sort_by_key(|v| match c.items.get(v).map(|i| i.kind) {
            Some(Kind::View(k)) => order.iter().position(|o| *o == k).unwrap_or(9),
            _ => 9,
        });
        c
    }

    fn view(&mut self, kind: ViewKind) -> Guid {
        let id = made_id("view", kind.name());
        if !self.items.contains_key(&id) {
            self.items.insert(id, blank(id, Kind::View(kind), kind.name().to_string(), None, id));
            self.views.push(id);
        }
        id
    }

    fn folder(&mut self, kind: Kind, key: &str, name: &str, parent: Guid, view: Guid) -> Guid {
        let id = made_id(&format!("{kind:?}"), key);
        if !self.items.contains_key(&id) {
            self.items.insert(id, blank(id, kind, name.to_string(), Some(parent), view));
            if let Some(p) = self.items.get_mut(&parent) {
                p.children.push(id);
            }
        }
        id
    }

    fn file_item(&self, id: Guid, kind: Kind, name: String, view: Guid, file: File, ticks: Option<i64>) -> Item {
        let mut it = blank(id, kind, name, None, view);
        it.file = Some(file);
        it.run_time_ticks = ticks;
        it
    }

    fn insert_under(&mut self, mut item: Item, parent: Guid) {
        item.parent = Some(parent);
        let id = item.id;
        self.items.insert(id, item);
        if let Some(p) = self.items.get_mut(&parent) {
            p.children.push(id);
        }
    }

    /// Every item below `id`, at any depth.
    pub fn descendants(&self, id: Guid) -> Vec<Guid> {
        let mut out = Vec::new();
        let mut stack = vec![id];
        while let Some(i) = stack.pop() {
            if let Some(it) = self.items.get(&i) {
                for ch in &it.children {
                    out.push(*ch);
                    stack.push(*ch);
                }
            }
        }
        out
    }

    /// The item's ancestors, nearest first.
    pub fn ancestors(&self, id: Guid) -> Vec<Guid> {
        let mut out = Vec::new();
        let mut at = self.items.get(&id).and_then(|i| i.parent);
        while let Some(p) = at {
            out.push(p);
            at = self.items.get(&p).and_then(|i| i.parent);
        }
        out
    }
}

pub(crate) fn blank(id: Guid, kind: Kind, name: String, parent: Option<Guid>, view: Guid) -> Item {
    Item {
        id,
        kind,
        sort_name: sort_name(&name),
        name,
        parent,
        view,
        year: None,
        index: None,
        parent_index: None,
        series: None,
        season: None,
        album: None,
        artist: None,
        run_time_ticks: None,
        file: None,
        subtitles: Vec::new(),
        children: Vec::new(),
        image: None,
        backdrop: None,
        overview: None,
        matched: None,
        clip: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(id: u8, path: &str, extra: &[(&str, AttrValue)]) -> RecordView {
        let mut attrs = vec![("path".to_string(), AttrValue::Str(path.into()))];
        attrs.extend(extra.iter().map(|(k, v)| (k.to_string(), v.clone())));
        RecordView { id: format!("{id:032x}"), attrs, blocks: vec![format!("cap{id}")] }
    }

    fn rec_with(id: u8, path: &str, extra: &[(&str, AttrValue)], blocks: &[&str]) -> RecordView {
        let mut r = rec(id, path, extra);
        r.blocks.extend(blocks.iter().map(|b| b.to_string()));
        r
    }

    #[test]
    fn catalogued_names_overviews_and_posters() {
        let s = |v: &str| AttrValue::Str(v.into());
        let records = vec![
            rec_with(1, "/Movies/Society of the Snow (2023)/Society of the Snow (2023) WEBRip-1080p.mkv", &[("media.kind", s("movie")), ("media.title", s("Lumeühiskond")), ("media.year", AttrValue::Int(2023)), ("media.overview", s("On October 13")), ("media.match", AttrValue::Float(1.0)), ("block:poster", AttrValue::Int(1))], &["poster1"]),
            rec_with(2, "/Movies/Heat (1995)/Heat (1995).mkv", &[("media.kind", s("movie")), ("media.title", s("Heat")), ("media.match", AttrValue::Float(0.3)), ("block:poster", AttrValue::Int(1))], &["poster2"]),
            rec(3, "/Movies/Heat (1995)/poster.jpg", &[]),
            rec_with(4, "/Series/Mr. Bean/Season 1/Mr. Bean - S01E03 - Curse WEBDL-1080p.mkv", &[("media.kind", s("episode")), ("media.title", s("The Curse of Mr. Bean")), ("media.overview", s("pool")), ("media.season", AttrValue::Int(1)), ("media.episode", AttrValue::Int(3)), ("media.match", AttrValue::Float(0.91)), ("block:poster", AttrValue::Int(1)), ("block:thumb", AttrValue::Int(2))], &["seriesposter", "frame4"]),
            rec_with(5, "/Series/Mr. Bean/Specials/Mr. Bean - S00E15 - Happy Birthday Mr. Bean.mp4", &[("media.kind", s("episode")), ("media.title", s("Happy Birthday Mr Bean")), ("media.season", AttrValue::Int(0)), ("media.episode", AttrValue::Int(14)), ("block:poster", AttrValue::Int(1))], &["seriesposter"]),
        ];
        let c = Catalog::build(&[("t".into(), records)]);
        let get = |n: u8| &c.items[&format!("{n:032x}").parse().unwrap()];
        let snow = get(1);
        assert_eq!((snow.name.as_str(), snow.year, snow.overview.as_deref(), snow.matched), ("Lumeühiskond", Some(2023), Some("On October 13"), Some(1.0)));
        assert_eq!(snow.image.as_ref().map(|i| (i.thumb.as_str(), i.full.as_str())), Some(("poster1", "poster1")));
        let heat = get(2);
        assert_eq!(heat.image.as_ref().map(|i| i.full.as_str()), Some("cap3"), "the folder's own poster is kept");
        assert_eq!(heat.matched, Some(0.3));
        let ep = get(4);
        assert_eq!((ep.name.as_str(), ep.overview.as_deref()), ("The Curse of Mr. Bean", Some("pool")));
        assert_eq!(ep.image.as_ref().map(|i| i.thumb.as_str()), Some("frame4"), "an episode shows its own frame");
        assert_eq!(c.items[&ep.series.as_ref().unwrap().0].image.as_ref().map(|i| i.full.as_str()), Some("seriesposter"));
        let special = get(5);
        assert_eq!((special.index, special.sort_name.as_str()), (Some(14), "0000-0014"));
        assert_eq!(special.image.as_ref().map(|i| i.full.as_str()), Some("seriesposter"), "no frame: the series' poster");
    }

    #[test]
    fn films_series_music_books() {
        let records = vec![
            rec(1, "/Movies/Society of the Snow (2023)/Society of the Snow (2023) WEBRip-1080p.mkv", &[("duration", AttrValue::Int(8640))]),
            rec(2, "/Movies/Society of the Snow (2023)/Society of the Snow (2023) WEBRip-1080p.et.srt", &[]),
            rec(3, "/Series/Mr. Bean/Season 1/Mr. Bean - S01E06 - Mr. Bean Rides Again WEBDL-1080p.mkv", &[]),
            rec(4, "/Series/Mr. Bean/Specials/Mr. Bean - S00E08 - Bean Bluray-1080p.mp4", &[]),
            rec(5, "/Music/Aphex Twin/Selected Ambient Works 85–92 (1992)/01 Xtal.flac", &[]),
            rec(6, "/Books/Richard Ayoade/The Grip of Film/Richard Ayoade - The Grip of Film.m4b", &[]),
            rec(7, "/Movies/Society of the Snow (2023)/poster.jpg", &[]),
            rec(8, "/Series/Mr. Bean/folder.jpg", &[]),
            rec(9, "/Series/Mr. Bean/fanart.png", &[]),
        ];
        let c = Catalog::build(&[("t".into(), records)]);
        let film = &c.items[&format!("{:032x}", 1).parse().unwrap()];
        assert_eq!((film.name.as_str(), film.year, film.kind), ("Society of the Snow", Some(2023), Kind::Movie));
        assert_eq!(film.run_time_ticks, Some(86_400_000_000));
        assert_eq!(film.subtitles.len(), 1);
        assert_eq!(film.subtitles[0].language.as_deref(), Some("et"));
        let ep = &c.items[&format!("{:032x}", 3).parse().unwrap()];
        assert_eq!((ep.name.as_str(), ep.index, ep.parent_index), ("Mr. Bean Rides Again", Some(6), Some(1)));
        assert_eq!(ep.series.as_ref().unwrap().1, "Mr. Bean");
        let special = &c.items[&format!("{:032x}", 4).parse().unwrap()];
        assert_eq!(special.season.as_ref().unwrap().1, "Specials");
        let track = &c.items[&format!("{:032x}", 5).parse().unwrap()];
        assert_eq!((track.name.as_str(), track.index), ("Xtal", Some(1)));
        assert_eq!(track.album.as_ref().unwrap().1, "Selected Ambient Works 85–92");
        assert_eq!(track.artist.as_ref().unwrap().1, "Aphex Twin");
        let book = &c.items[&format!("{:032x}", 6).parse().unwrap()];
        assert_eq!((book.kind, book.name.as_str()), (Kind::AudioBook, "The Grip of Film"));
        assert_eq!(film.image.as_ref().map(|i| i.full.as_str()), Some("cap7"));
        assert_eq!(ep.image.as_ref().map(|i| i.full.as_str()), Some("cap8"), "an episode shows its series' poster");
        assert_eq!(ep.backdrop.as_ref().map(|i| i.full.as_str()), Some("cap9"));
        assert_eq!(c.items[&ep.series.as_ref().unwrap().0].image.as_ref().map(|i| i.full.as_str()), Some("cap8"));
        assert!(c.items.values().all(|i| i.kind != Kind::Movie || i.name != "poster"), "pictures aren't films");
        assert_eq!(c.views.len(), 4);
        assert_eq!(c.items[&c.views[0]].name, "Movies");
    }

    #[test]
    fn albums_take_the_fetched_cover_when_their_folder_has_none() {
        let s = |v: &str| AttrValue::Str(v.into());
        let music = vec![
            rec_with(1, "/Aphex Twin/Drukqs/01 Jynweythek.flac", &[("audio.album", s("Drukqs")), ("audio.albumartist", s("Aphex Twin")), ("block:cover", AttrValue::Int(1))], &["fetched1"]),
            rec_with(2, "/Aphex Twin/Drukqs/02 Vordhosbn.flac", &[("audio.album", s("Drukqs")), ("audio.albumartist", s("Aphex Twin")), ("block:cover", AttrValue::Int(1))], &["fetched1"]),
            rec_with(3, "/Boards of Canada/Geogaddi/01 Ready.flac", &[("audio.album", s("Geogaddi")), ("audio.albumartist", s("Boards of Canada")), ("block:cover", AttrValue::Int(1))], &["fetched3"]),
            rec(4, "/Boards of Canada/Geogaddi/cover.jpg", &[]),
        ];
        let c = Catalog::build(&[("music".into(), music)]);
        let album = |n: &str| c.items.values().find(|i| i.kind == Kind::MusicAlbum && i.name == n).unwrap();
        assert_eq!(album("Drukqs").image.as_ref().map(|i| i.thumb.as_str()), Some("fetched1"));
        assert_ne!(album("Geogaddi").image.as_ref().map(|i| i.thumb.as_str()), Some("fetched3"), "the folder's own picture first");
        assert!(album("Geogaddi").image.is_some());
    }

    #[test]
    fn a_whole_album_file_is_cut_into_its_cue_tracks() {
        let s = |v: &str| AttrValue::Str(v.into());
        let tracks = r#"[{"n":1,"title":"Tempi moderni","performer":"Finisterre","start":0},{"n":2,"title":"Wittgenstein mon amour","performer":"","start":312493},{"n":3,"title":"Phaedra","performer":"","start":600000}]"#;
        let music = vec![
            rec(1, "/Finisterre/In ogni luogo (1995)/Finisterre - In Ogni Luogo - 01 - Tempi moderni.flac", &[("audio.album", s("Sony Mini LP 2011)")), ("duration", AttrValue::Float(2400.0))]),
            rec(2, "/Finisterre/In ogni luogo (1995)/Finisterre - In ogni luogo.cue", &[("cue.title", s("In ogni luogo")), ("cue.performer", s("Finisterre")), ("cue.file", s("Finisterre - In ogni luogo.flac")), ("cue.tracks", s(tracks))]),
        ];
        let c = Catalog::build(&[("music".into(), music)]);
        let album = c.items.values().find(|i| i.kind == Kind::MusicAlbum).unwrap();
        assert_eq!(album.name, "In ogni luogo", "the sheet's title over a wrong tag");
        let mut songs: Vec<&Item> = album.children.iter().map(|id| &c.items[id]).collect();
        songs.sort_by_key(|i| i.index);
        let names: Vec<&str> = songs.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["Tempi moderni", "Wittgenstein mon amour", "Phaedra"]);
        assert_eq!(songs[1].clip, Some((312_493, Some(600_000))));
        assert_eq!(songs[2].clip, Some((600_000, None)));
        assert_eq!(songs[1].run_time_ticks, Some(287_507 * 10_000));
        assert_eq!(songs[2].run_time_ticks, Some(1_800_000 * 10_000), "the last runs to the file's end");
        assert_eq!(songs[0].file.as_ref().unwrap().cap, "cap1");
        assert!(c.items.values().all(|i| !i.file.as_ref().is_some_and(|f| f.path.ends_with(".cue"))), "the sheet is no item");
    }

    #[test]
    fn artists_take_their_folders_picture_else_their_newest_albums_cover() {
        let s = |v: &str| AttrValue::Str(v.into());
        let music = vec![
            rec(1, "/Asia/Aqua/01 Aqua.mp3", &[("audio.album", s("Aqua")), ("audio.albumartist", s("Asia")), ("audio.year", AttrValue::Int(1992))]),
            rec(2, "/Asia/Aqua/cover.jpg", &[]),
            rec(3, "/Asia/folder.jpg", &[]),
            rec(4, "/Finisterre/In limine/01 Asia.mp3", &[("audio.album", s("In limine")), ("audio.albumartist", s("Finisterre")), ("audio.year", AttrValue::Int(1996))]),
            rec(5, "/Finisterre/In limine/cover.jpg", &[]),
            rec(6, "/Finisterre/XXV/01 Aqua.mp3", &[("audio.album", s("XXV")), ("audio.albumartist", s("Finisterre")), ("audio.year", AttrValue::Int(2019))]),
            rec(7, "/Finisterre/XXV/cover.jpg", &[]),
            rec(8, "/Nobody/Nothing/01 x.mp3", &[("audio.album", s("Nothing")), ("audio.albumartist", s("Nobody"))]),
        ];
        let c = Catalog::build(&[("music".into(), music)]);
        let artist = |n: &str| c.items.values().find(|i| i.kind == Kind::MusicArtist && i.name == n).unwrap();
        assert_eq!(artist("Asia").image.as_ref().map(|i| i.full.as_str()), Some("cap3"), "the artist folder's own picture");
        assert_eq!(artist("Finisterre").image.as_ref().map(|i| i.full.as_str()), Some("cap7"), "else the newest album's cover");
        assert!(artist("Nobody").image.is_none());
    }

    #[test]
    fn an_artists_fetched_photo_comes_before_an_album_cover() {
        let s = |v: &str| AttrValue::Str(v.into());
        let music = vec![
            rec_with(1, "/Finisterre/XXV/01 Aqua.mp3", &[("audio.album", s("XXV")), ("audio.albumartist", s("Finisterre")), ("block:artist", AttrValue::Int(1))], &["photo"]),
            rec(2, "/Finisterre/XXV/cover.jpg", &[]),
        ];
        let c = Catalog::build(&[("music".into(), music)]);
        let artist = c.items.values().find(|i| i.kind == Kind::MusicArtist).unwrap();
        assert_eq!(artist.image.as_ref().map(|i| i.full.as_str()), Some("photo"));
    }

    #[test]
    fn a_home_video_keeps_its_thumbnail_among_photos() {
        let photos = vec![
            rec_with(1, "/2025/12/VID_20251227_170546.mp4", &[("media.kind", AttrValue::Str("personal".into())), ("block:thumb", AttrValue::Int(1)), ("block:preview", AttrValue::Int(2))], &["thumb1", "preview1"]),
            rec(2, "/2025/12/IMG_20251227_170000.jpg", &[]),
        ];
        let c = Catalog::build(&[("photos".into(), photos)]);
        let v = c.items.values().find(|i| i.kind == Kind::Video).unwrap();
        assert_eq!(v.image.as_ref().map(|i| (i.thumb.as_str(), i.full.as_str())), Some(("thumb1", "preview1")));
    }

    #[test]
    fn photos_libraries_dont_mix_with_films() {
        let photos = vec![
            rec(1, "/2023/01/VID_20230101_120000.mp4", &[]),
            rec(2, "/2023/01/clip with taken.mp4", &[("taken", AttrValue::Int(1))]),
            rec(3, "/2023/01/cover.jpg", &[]),
        ];
        let films = vec![
            rec(4, "/Holiday/Beach Day.mp4", &[]),
            rec(5, "/Holiday/Mountain Day (2021).mkv", &[]),
            rec(6, "/Holiday/folder.jpg", &[]),
        ];
        let music = vec![rec(7, "/2023/01/01 Song.mp3", &[])];
        let c = Catalog::build(&[("photos".into(), photos), ("films".into(), films), ("music".into(), music)]);
        let movies: Vec<&Item> = c.items.values().filter(|i| i.kind == Kind::Movie).collect();
        let mut names: Vec<&str> = movies.iter().map(|i| i.name.as_str()).collect();
        names.sort();
        assert_eq!(names, ["Beach Day", "Mountain Day"], "camera videos left out; several films in a folder named by their files");
        assert!(movies.iter().all(|i| i.image.is_none()), "a crowded folder's picture is none of its films'");
        assert!(c.items.values().filter(|i| i.kind == Kind::MusicAlbum).all(|i| i.image.is_none()), "another library's picture isn't the album's");
        let mut own: Vec<&str> = c.items.values().filter(|i| i.kind == Kind::Video).map(|i| i.name.as_str()).collect();
        own.sort();
        assert_eq!(own, ["VID_20230101_120000", "clip with taken"], "one's own videos are home videos");
        assert_eq!(date_time(1_608_133_492_000), "2020-12-16 15:44");
    }

    #[test]
    fn books_laid_out_every_way() {
        let records = vec![
            rec(1, "/Books/Test Author/Test Book.m4b", &[]),
            rec(2, "/Books/Some Author/Some Author - Other Book (2019).m4b", &[]),
            rec(3, "/Books/A Book in Parts/01.mp3", &[]),
            rec(4, "/Books/Lone Book.m4b", &[]),
        ];
        let c = Catalog::build(&[("t".into(), records)]);
        let get = |i: u8| &c.items[&format!("{i:032x}").parse().unwrap()];
        let who = |i: u8| get(i).artist.as_ref().map(|a| a.1.clone());
        assert_eq!((get(1).name.as_str(), who(1).as_deref()), ("Test Book", Some("Test Author")));
        assert_eq!((get(2).name.as_str(), get(2).year, who(2).as_deref()), ("Other Book", Some(2019), Some("Some Author")));
        assert_eq!((get(3).name.as_str(), who(3)), ("A Book in Parts", None));
        assert_eq!(get(4).name, "Lone Book");
    }
}
