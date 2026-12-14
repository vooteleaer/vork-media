//! Music albums read by their key (ADR-0041), as vork-music reads them: a
//! copy of vork-music's `core/src/lib.rs` (`Rec`, `Track`, `Album`,
//! `albums_of`, `album_of_records`, `folder_scans`), so an album screen here
//! shows the same tracks, cue-sheet parts and covers as vØrk Music.
//!
//! - A track is a record whose `mime` is `audio/…` (or, before the extractor
//!   has seen it, whose `path` ends like an audio file), with its content.
//! - Its tags are the extractor's (`audio.*`, `duration`); each one missing
//!   comes from the path, `Artist/Album (Year)/NN - Title.ext`.
//! - An album's cover is an image record in its folder (`cover.*`,
//!   `folder.*`, `front.*`, …), or one that says `cover.album=<album key>`,
//!   else the one vork-classify fetched (`block:cover`).

use std::collections::{BTreeMap, HashMap};

use libvork::{AttrValue, RecordView};
use sha2::{Digest, Sha256};

const AUDIO_EXT: &[&str] = &["mp3", "flac", "ogg", "oga", "opus", "m4a", "m4b", "aac", "wav", "aif", "aiff", "alac", "wma", "ape", "wv", "mka", "dsf"];
const IMAGE_EXT: &[&str] = &["jpg", "jpeg", "png", "webp", "gif"];
/// Names a folder's cover goes by, the first preferred.
pub(crate) const COVER_NAMES: &[&str] = &["cover", "folder", "front", "album", "albumart", "artist"];

/// A record as read: where it lives, its attributes and blocks.
#[derive(Debug, Clone, PartialEq)]
pub struct Rec {
    pub ns: String,
    pub id: String,
    pub attrs: BTreeMap<String, AttrValue>,
    pub blocks: Vec<String>,
}

impl Rec {
    pub fn from_view(ns: &str, r: &RecordView) -> Rec {
        Rec { ns: ns.into(), id: r.id.clone(), attrs: r.attrs.iter().cloned().collect(), blocks: r.blocks.clone() }
    }

    pub fn text(&self, key: &str) -> Option<String> {
        match self.attrs.get(key)? {
            AttrValue::Str(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
            AttrValue::Int(n) => Some(n.to_string()),
            AttrValue::Float(f) => Some(f.to_string()),
            _ => None,
        }
    }

    pub fn int(&self, key: &str) -> Option<i64> {
        match self.attrs.get(key)? {
            AttrValue::Int(n) if *n > 0 => Some(*n),
            AttrValue::Float(f) if *f > 0.0 => Some(f.round() as i64),
            // "3/12" (track of tracks) or "1999-05-01".
            AttrValue::Str(s) => s.trim().split(['/', '-']).next()?.trim().parse().ok().filter(|n| *n > 0),
            _ => None,
        }
    }

    fn path(&self) -> String {
        self.text("path").unwrap_or_default()
    }

    fn ext(&self) -> String {
        let path = self.path();
        let base = path.rsplit('/').next().unwrap_or("");
        match base.rsplit_once('.') {
            Some((_, e)) => e.to_lowercase(),
            None => String::new(),
        }
    }

    fn mime(&self) -> String {
        self.text("mime").unwrap_or_default().to_lowercase()
    }

    pub fn is_audio(&self) -> bool {
        let mime = self.mime();
        !self.blocks.is_empty() && (mime.starts_with("audio/") || (mime.is_empty() && AUDIO_EXT.contains(&self.ext().as_str())))
    }

    pub fn is_image(&self) -> bool {
        let mime = self.mime();
        !self.blocks.is_empty() && (mime.starts_with("image/") || (mime.is_empty() && IMAGE_EXT.contains(&self.ext().as_str())))
    }

    /// The block for `role` (`thumb`, `preview`; storage ADR-0026), else the content.
    pub fn block(&self, role: &str) -> Option<&String> {
        let i = match self.attrs.get(&format!("block:{role}")) {
            Some(AttrValue::Int(i)) if *i > 0 => *i as usize,
            _ => 0,
        };
        self.blocks.get(i).or_else(|| self.blocks.first())
    }

    pub fn favorite(&self) -> bool {
        matches!(self.attrs.get("favorite"), Some(AttrValue::Bool(true)))
    }
}

/// What a path says: `Artist/Album (Year)/[D-]NN - Title.ext`, with an
/// optional `CD 2` folder.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct PathTags {
    pub title: Option<String>,
    pub track: Option<i64>,
    pub disc: Option<i64>,
    pub album: Option<String>,
    pub albumartist: Option<String>,
    pub year: Option<i64>,
}

pub fn from_path(path: &str) -> PathTags {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let mut out = PathTags::default();
    let Some((file, mut folders)) = parts.split_last() else { return out };
    let mut stem = match file.rsplit_once('.') {
        Some((s, _)) if !s.is_empty() => s,
        _ => file,
    };
    // `NN - Title`, `NN. Title`, `D-NN Title`, `D.NN_Title`.
    if let Some((disc, track, rest)) = track_prefix(stem) {
        out.disc = disc;
        out.track = Some(track);
        stem = rest;
    }
    out.title = Some(stem.trim().to_string()).filter(|s| !s.is_empty());
    if let Some((last, rest)) = folders.split_last() {
        let l = last.to_lowercase();
        let word = ["cd", "disc", "disk"].iter().find(|w| l.starts_with(**w));
        if let Some(w) = word {
            let n = l[w.len()..].trim();
            if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) {
                out.disc = out.disc.or(n.parse().ok());
                folders = rest;
            }
        }
    }
    if let Some((album, rest)) = folders.split_last() {
        let mut album = album.trim();
        // `Album (1975)` or `Album [1975]`.
        let b = album.as_bytes();
        if b.len() >= 6 && matches!(b[b.len() - 1], b')' | b']') && matches!(b[b.len() - 6], b'(' | b'[') && album[b.len() - 5..b.len() - 1].chars().all(|c| c.is_ascii_digit()) {
            out.year = album[b.len() - 5..b.len() - 1].parse().ok();
            album = album[..b.len() - 6].trim_end();
        }
        out.album = Some(album.to_string()).filter(|s| !s.is_empty());
        if let Some(artist) = rest.last() {
            out.albumartist = Some(artist.trim().to_string()).filter(|s| !s.is_empty());
        }
    }
    out
}

/// `(disc, track, rest)` from the start of a file name.
fn track_prefix(stem: &str) -> Option<(Option<i64>, i64, &str)> {
    let s = stem.trim_start();
    let digits = |s: &str| s.chars().take_while(|c| c.is_ascii_digit()).count();
    let n = digits(s);
    if n == 0 || n > 3 {
        return None;
    }
    let (mut disc, mut track, mut rest) = (None, s[..n].parse().ok()?, &s[n..]);
    // `1-03` / `1.03`: a disc, then the track.
    if n <= 2 && (rest.starts_with('-') || rest.starts_with('.')) {
        let m = digits(&rest[1..]);
        if (1..=3).contains(&m) {
            disc = Some(track);
            track = rest[1..1 + m].parse().ok()?;
            rest = &rest[1 + m..];
        }
    }
    // Then a separator, and something after it.
    let after = rest.trim_start_matches(|c: char| c == '-' || c == '.' || c == '_' || c == ' ');
    if after.len() == rest.len() || after.trim().is_empty() {
        return None;
    }
    Some((disc, track, after))
}

/// A track: a record and its tags.
#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub ns: String,
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub albumartist: Option<String>,
    pub track: Option<i64>,
    pub disc: Option<i64>,
    pub year: Option<i64>,
    pub genre: Option<String>,
    /// Seconds.
    pub duration: Option<i64>,
    /// Its content: a read-cap (the size is its last field).
    pub cap: String,
    pub mime: String,
    pub path: String,
    pub favorite: bool,
    /// A track in a whole-album file: its start and end there in ms (from
    /// the cue sheet beside it; the end None for the last). Its `id` is then
    /// `<record>#<n>`.
    pub start_ms: Option<i64>,
    pub end_ms: Option<i64>,
}

/// The record a track's `id` is in (a cue track's is `<record>#<n>`).
pub fn record_id(id: &str) -> &str {
    id.split_once('#').map(|(r, _)| r).unwrap_or(id)
}

impl Track {
    pub fn of(r: &Rec) -> Option<Track> {
        if !r.is_audio() {
            return None;
        }
        let path = r.path();
        let p = from_path(&path);
        let albumartist = r.text("audio.albumartist").or(p.albumartist);
        let title = r.text("audio.title").or(p.title).or_else(|| r.text("name")).unwrap_or_else(|| r.id.chars().take(8).collect());
        let artist = r.text("audio.artist").or_else(|| albumartist.clone()).unwrap_or_default();
        Some(Track {
            ns: r.ns.clone(),
            id: r.id.clone(),
            title,
            artist,
            album: r.text("audio.album").or(p.album),
            albumartist,
            track: r.int("audio.track").or(p.track),
            disc: r.int("audio.disc").or(p.disc),
            year: r.int("audio.year").or(p.year),
            genre: r.text("audio.genre"),
            duration: r.int("duration"),
            cap: r.blocks[0].clone(),
            mime: r.mime(),
            path,
            favorite: r.favorite(),
            start_ms: None,
            end_ms: None,
        })
    }

    /// A whole-album file's tracks, as its cue sheet cuts it.
    fn parts(self, sheet: &libvork::cue::Sheet) -> Vec<Track> {
        let whole_ms = self.duration.map(|d| d * 1000);
        let album = sheet.title.clone().or_else(|| self.album.clone());
        let albumartist = sheet.performer.clone().or_else(|| self.albumartist.clone());
        sheet
            .parts
            .iter()
            .map(|p| Track {
                id: format!("{}#{}", self.id, p.n),
                title: p.title.clone().unwrap_or_else(|| format!("Track {}", p.n)),
                artist: p.performer.clone().or_else(|| albumartist.clone()).unwrap_or_else(|| self.artist.clone()),
                album: album.clone(),
                albumartist: albumartist.clone(),
                track: Some(p.n as i64),
                disc: None,
                duration: p.end_ms.or(whole_ms).map(|e| ((e - p.start_ms) as f64 / 1000.0).round() as i64),
                start_ms: Some(p.start_ms),
                end_ms: p.end_ms,
                ..self.clone()
            })
            .collect()
    }

    fn folder(&self) -> &str {
        self.path.rsplit_once('/').map(|(f, _)| f).unwrap_or("")
    }

    /// The artist its album goes under: the album artist, else its first artist.
    pub fn album_artist(&self) -> String {
        self.albumartist.clone().unwrap_or_else(|| first_artist(&self.artist).unwrap_or_else(|| "Various Artists".into()))
    }
}

/// The first of the artists a tag names (`A; B`, `A / B`).
fn first_artist(s: &str) -> Option<String> {
    s.replace(" / ", ";").split(';').map(str::trim).find(|a| !a.is_empty()).map(String::from)
}

/// An album key as the Music Assistant provider makes it: sha256 of the
/// parts (lower case, trimmed, NUL between), its first 20 hex digits.
pub fn album_key(artist: &str, name: &str) -> String {
    let joined = [artist, name].iter().map(|p| p.trim().to_lowercase()).collect::<Vec<_>>().join("\0");
    Sha256::digest(joined.as_bytes()).iter().take(10).map(|b| format!("{b:02x}")).collect()
}

/// An album cover: an image record, its small block and its whole content.
#[derive(Debug, Clone, PartialEq)]
pub struct Cover {
    pub ns: String,
    pub thumb: String,
    pub full: String,
}

impl Cover {
    fn of(r: &Rec) -> Option<Cover> {
        Some(Cover { ns: r.ns.clone(), thumb: r.block("thumb")?.clone(), full: r.blocks.first()?.clone() })
    }
}

/// An album: tracks with one album name and album artist (in any library).
#[derive(Debug, Clone, PartialEq)]
pub struct Album {
    /// [`album_key`]; "" for the tracks without an album.
    pub key: String,
    /// The `audio.albumkey` its tracks carry (derived keys); "" when they have none.
    pub group: String,
    /// The `sort.artist` its tracks carry (an artist's screen opens by it); "" when they have none.
    pub sort_artist: String,
    pub name: String,
    pub artist: String,
    pub year: Option<i64>,
    pub cover: Option<Cover>,
    /// A picture of its artist: `folder.jpg` (or `artist.jpg`, …) in the
    /// folder above the album's, when that folder is named for the artist.
    pub artist_cover: Option<Cover>,
    /// In play order: disc, track, title.
    pub tracks: Vec<Track>,
}

impl Album {
    pub fn duration(&self) -> i64 {
        self.tracks.iter().filter_map(|t| t.duration).sum()
    }
}

/// The tracks in `recs` as albums (the cover of each found among them),
/// sorted by artist, year and name; the tracks without an album last.
pub fn albums_of(recs: &[Rec]) -> Vec<Album> {
    // Covers by folder (the best name wins) and by the key they say they're for.
    let mut by_folder: HashMap<(String, String), (usize, &Rec)> = HashMap::new();
    let mut by_key: HashMap<String, &Rec> = HashMap::new();
    for r in recs.iter().filter(|r| r.is_image()) {
        if let Some(k) = r.text("cover.album") {
            by_key.insert(k, r);
        }
        let path = r.path();
        let (folder, file) = path.rsplit_once('/').unwrap_or(("", &path));
        let stem = file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file).to_lowercase();
        if let Some(rank) = COVER_NAMES.iter().position(|n| *n == stem) {
            let slot = by_folder.entry((r.ns.clone(), folder.to_string())).or_insert((rank, r));
            if rank < slot.0 {
                *slot = (rank, r);
            }
        }
    }
    // Cue sheets: a whole album in one file goes in as its tracks.
    let mut sheets: HashMap<String, Vec<libvork::cue::Sheet>> = HashMap::new();
    for r in recs {
        if let Some(sh) = r.text("cue.tracks").and_then(|t| libvork::cue::Sheet::new(&r.path(), r.text("cue.title"), r.text("cue.performer"), r.text("cue.file"), &t)) {
            sheets.entry(r.ns.clone()).or_default().push(sh);
        }
    }
    let none = Vec::new();
    let tracks = recs.iter().filter_map(|r| Some((r, Track::of(r)?))).flat_map(|(r, t)| {
        let in_ns = sheets.get(&r.ns).unwrap_or(&none);
        match libvork::cue::sheet_for(&t.path, t.duration.map(|d| d as f64), in_ns) {
            Some(sh) => t.parts(sh).into_iter().map(|p| (r, p)).collect::<Vec<_>>(),
            None => vec![(r, t)],
        }
    });
    let mut albums: BTreeMap<String, Album> = BTreeMap::new();
    let mut seen = std::collections::HashSet::new();
    for (r, t) in tracks {
        if !seen.insert((t.ns.clone(), t.id.clone())) {
            continue;
        }
        let (key, name, artist) = match &t.album {
            Some(name) => {
                let artist = t.album_artist();
                (album_key(&artist, name), name.clone(), artist)
            }
            None => (String::new(), "Other tracks".to_string(), String::new()),
        };
        let a = albums.entry(key.clone()).or_insert_with(|| Album { key: key.clone(), group: String::new(), sort_artist: String::new(), name, artist, year: None, cover: None, artist_cover: None, tracks: Vec::new() });
        a.year = a.year.or(t.year);
        if a.group.is_empty() {
            a.group = r.text("audio.albumkey").unwrap_or_default();
        }
        if a.sort_artist.is_empty() {
            a.sort_artist = r.text("sort.artist").unwrap_or_default();
        }
        if a.cover.is_none() && !key.is_empty() {
            let found = by_key.get(&key).copied().or_else(|| by_folder.get(&(t.ns.clone(), t.folder().to_string())).map(|(_, r)| *r));
            a.cover = found.and_then(Cover::of);
        }
        if a.artist_cover.is_none() && !key.is_empty() {
            if let Some((above, name)) = t.folder().rsplit_once('/').map(|(above, _)| above).map(|above| (above, above.rsplit('/').next().unwrap_or(above))) {
                if name.eq_ignore_ascii_case(&a.artist) {
                    a.artist_cover = by_folder.get(&(t.ns.clone(), above.to_string())).and_then(|(_, r)| Cover::of(r));
                }
            }
        }
        // The artist's photo vork-classify fetched, when their folder has none.
        if a.artist_cover.is_none() && !key.is_empty() {
            if let Some(f) = r.int("block:artist").filter(|i| *i > 0).and_then(|i| r.blocks.get(i as usize)) {
                a.artist_cover = Some(Cover { ns: r.ns.clone(), thumb: f.clone(), full: f.clone() });
            }
        }
        // The cover vork-classify fetched, when the album has none of its own.
        if a.cover.is_none() && !key.is_empty() {
            if let Some(f) = r.int("block:cover").filter(|i| *i > 0).and_then(|i| r.blocks.get(i as usize)) {
                a.cover = Some(Cover { ns: r.ns.clone(), thumb: f.clone(), full: f.clone() });
            }
        }
        a.tracks.push(t);
    }
    let mut out: Vec<Album> = albums.into_values().collect();
    for a in &mut out {
        a.tracks.sort_by(|x, y| {
            (x.disc.unwrap_or(1), x.track.unwrap_or(i64::MAX), x.title.to_lowercase()).cmp(&(y.disc.unwrap_or(1), y.track.unwrap_or(i64::MAX), y.title.to_lowercase()))
        });
    }
    out.sort_by(|x, y| {
        (x.key.is_empty(), sort_name(&x.artist), x.year.unwrap_or(0), x.name.to_lowercase()).cmp(&(y.key.is_empty(), sort_name(&y.artist), y.year.unwrap_or(0), y.name.to_lowercase()))
    });
    out
}

/// The album of `recs` (tracks, cue sheets and images read for it) whose
/// tracks carry `audio.albumkey` `key`; cue sheets cut a whole-album file into
/// its parts.
pub fn album_of_records(recs: &[Rec], key: &str) -> Option<Album> {
    // The folder's other tracks (another album's) are not this album's.
    let own: Vec<Rec> = recs.iter().filter(|r| !r.is_audio() || r.text("audio.albumkey").as_deref() == Some(key)).cloned().collect();
    albums_of(&own).into_iter().find(|a| a.group == key)
}

/// The folder of a record's path ("" at the library's root).
fn folder_of(r: &Rec) -> String {
    r.path().rsplit_once('/').map(|(f, _)| f.to_string()).unwrap_or_default()
}

/// Whether `r` lies in `folder` itself (not in a folder below it).
pub fn in_folder(r: &Rec, folder: &str) -> bool {
    folder_of(r) == folder
}

/// The folders an album's tracks `found` lie in, by library, to read their
/// covers and cue sheets from. A track at a library's root has none: reading
/// its "folder" would read the whole library.
pub fn folder_scans(found: &[Rec]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for r in found {
        let folder = folder_of(r);
        if folder.trim_matches('/').is_empty() {
            continue;
        }
        if !out.iter().any(|(ns, f)| *ns == r.ns && *f == folder) {
            out.push((r.ns.clone(), folder));
        }
    }
    out
}

/// An artist as sorted: without a leading "The ".
fn sort_name(s: &str) -> String {
    let l = s.trim().to_lowercase();
    l.strip_prefix("the ").map(String::from).unwrap_or(l)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(ns: &str, id: &str, attrs: &[(&str, AttrValue)], blocks: &[&str]) -> Rec {
        Rec { ns: ns.into(), id: id.into(), attrs: attrs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(), blocks: blocks.iter().map(|s| s.to_string()).collect() }
    }

    fn s(v: &str) -> AttrValue {
        AttrValue::Str(v.into())
    }

    #[test]
    fn paths_say_artist_album_year_and_track() {
        let p = from_path("Bob Dylan/Blood on the Tracks (1975)/03 - You're a Big Girl Now.flac");
        assert_eq!(p.albumartist.as_deref(), Some("Bob Dylan"));
        assert_eq!(p.album.as_deref(), Some("Blood on the Tracks"));
        assert_eq!(p.year, Some(1975));
        assert_eq!(p.track, Some(3));
        assert_eq!(p.title.as_deref(), Some("You're a Big Girl Now"));
        let p = from_path("/music/Pink Floyd/The Wall/CD 2/1-04 Hey You.mp3");
        assert_eq!((p.album.as_deref(), p.albumartist.as_deref(), p.disc, p.track), (Some("The Wall"), Some("Pink Floyd"), Some(1), Some(4)));
        let p = from_path("Artist/Album/CD2/05. Song.mp3");
        assert_eq!((p.disc, p.track, p.title.as_deref()), (Some(2), Some(5), Some("Song")));
        // A number that is the title.
        assert_eq!(from_path("1999.mp3").title.as_deref(), Some("1999"));
        assert_eq!(from_path("Prince/1999 [1982]/01 1999.mp3").title.as_deref(), Some("1999"));
    }

    #[test]
    fn albums_take_their_cover_from_the_folder_or_a_saved_one() {
        let recs = vec![
            rec("music", "t2", &[("path", s("Dylan/Blood (1975)/02 - Two.flac")), ("mime", s("audio/flac"))], &["c2"]),
            rec("music", "t1", &[("path", s("Dylan/Blood (1975)/01 - One.flac")), ("audio.title", s("Tangled")), ("duration", AttrValue::Int(300))], &["c1"]),
            rec("music", "i1", &[("path", s("Dylan/Blood (1975)/folder.jpg")), ("mime", s("image/jpeg")), ("block:thumb", AttrValue::Int(1))], &["full", "thumb"]),
            rec("music", "i2", &[("path", s("Dylan/Blood (1975)/cover.jpg")), ("mime", s("image/jpeg"))], &["cover"]),
            rec("music", "t3", &[("path", s("X/Y/01 - Z.mp3")), ("mime", s("audio/mpeg"))], &["c3"]),
            rec("music", "i3", &[("path", s("Covers/y.jpg")), ("mime", s("image/jpeg")), ("cover.album", s(&album_key("X", "Y")))], &["ycover"]),
            rec("music", "t4", &[("path", s("loose.mp3"))], &["c4"]),
            rec("music", "n", &[("path", s("notes.txt"))], &["c5"]),
        ];
        let albums = albums_of(&recs);
        let names: Vec<_> = albums.iter().map(|a| (a.artist.as_str(), a.name.as_str())).collect();
        assert_eq!(names, vec![("Dylan", "Blood"), ("X", "Y"), ("", "Other tracks")]);
        let blood = &albums[0];
        assert_eq!(blood.year, Some(1975));
        assert_eq!(blood.tracks.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), vec!["Tangled", "Two"]);
        assert_eq!(blood.cover.as_ref().map(|c| c.thumb.as_str()), Some("cover"));
        assert_eq!(blood.duration(), 300);
        assert_eq!(albums[1].cover.as_ref().map(|c| c.full.as_str()), Some("ycover"));
        assert!(albums[2].cover.is_none());
    }

    #[test]
    fn albums_without_a_cover_of_their_own_take_the_fetched_one() {
        let recs = vec![
            rec("music", "t1", &[("path", s("Aphex/Drukqs/01 - A.flac")), ("mime", s("audio/flac")), ("block:cover", AttrValue::Int(1))], &["c1", "fetched"]),
            rec("music", "t2", &[("path", s("BoC/Geogaddi/01 - B.flac")), ("mime", s("audio/flac")), ("block:cover", AttrValue::Int(1))], &["c2", "fetched2"]),
            rec("music", "i2", &[("path", s("BoC/Geogaddi/cover.jpg")), ("mime", s("image/jpeg"))], &["own"]),
        ];
        let albums = albums_of(&recs);
        let cover = |n: &str| albums.iter().find(|a| a.name == n).unwrap().cover.clone().map(|c| (c.thumb, c.full));
        assert_eq!(cover("Drukqs"), Some(("fetched".to_string(), "fetched".to_string())));
        assert_eq!(cover("Geogaddi"), Some(("own".to_string(), "own".to_string())), "the folder's own cover first");
    }

    #[test]
    fn a_whole_album_file_is_cut_into_its_cue_tracks() {
        let tracks = r#"[{"n":1,"title":"Tempi moderni","performer":"Finisterre","start":0},{"n":2,"title":"Wittgenstein mon amour","performer":"","start":312493},{"n":3,"title":"Phaedra","performer":"","start":600000}]"#;
        let recs = vec![
            rec("music", "w1", &[("path", s("Finisterre/In ogni luogo/Finisterre - In Ogni Luogo - 01 - Tempi moderni.flac")), ("mime", s("audio/flac")), ("audio.album", s("Sony Mini LP 2011)")), ("duration", AttrValue::Int(2400))], &["cap"]),
            rec("music", "c1", &[("path", s("Finisterre/In ogni luogo/Finisterre - In ogni luogo.cue")), ("mime", s("application/x-cue")), ("cue.title", s("In ogni luogo")), ("cue.performer", s("Finisterre")), ("cue.tracks", s(tracks))], &["cuecap"]),
        ];
        let albums = albums_of(&recs);
        assert_eq!(albums.len(), 1);
        let a = &albums[0];
        assert_eq!((a.name.as_str(), a.artist.as_str()), ("In ogni luogo", "Finisterre"));
        let titles: Vec<&str> = a.tracks.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles, ["Tempi moderni", "Wittgenstein mon amour", "Phaedra"]);
        let t = &a.tracks[1];
        assert_eq!((t.id.as_str(), t.cap.as_str(), t.track), ("w1#2", "cap", Some(2)));
        assert_eq!((t.start_ms, t.end_ms, t.duration), (Some(312_493), Some(600_000), Some(288)));
        assert_eq!((a.tracks[2].end_ms, a.tracks[2].duration), (None, Some(1800)), "the last runs to the file's end");
        assert_eq!(record_id("w1#2"), "w1");
        assert_eq!(record_id("w1"), "w1");
    }

    #[test]
    fn albums_carry_their_artists_folder_picture() {
        let recs = vec![
            rec("music", "t1", &[("path", s("Asia/Aqua/01 - Aqua.mp3")), ("mime", s("audio/mpeg"))], &["c1"]),
            rec("music", "i1", &[("path", s("Asia/folder.jpg")), ("mime", s("image/jpeg"))], &["asia"]),
            rec("music", "t2", &[("path", s("Various/Hits/01 - A.mp3")), ("mime", s("audio/mpeg")), ("audio.albumartist", s("Someone"))], &["c2"]),
            rec("music", "i2", &[("path", s("Various/folder.jpg")), ("mime", s("image/jpeg"))], &["various"]),
        ];
        let albums = albums_of(&recs);
        let pic = |n: &str| albums.iter().find(|a| a.name == n).unwrap().artist_cover.clone().map(|c| c.full);
        assert_eq!(pic("Aqua"), Some("asia".to_string()));
        assert_eq!(pic("Hits"), None, "a folder not named for the artist is not theirs");
    }

    #[test]
    fn albums_carry_the_fetched_artist_photo() {
        let recs = vec![rec("music", "t1", &[("path", s("Asia/Aqua/01 - Aqua.mp3")), ("mime", s("audio/mpeg")), ("block:artist", AttrValue::Int(1))], &["c1", "photo"])];
        assert_eq!(albums_of(&recs)[0].artist_cover.clone().map(|c| c.full), Some("photo".to_string()));
    }

    #[test]
    fn album_keys_match_the_music_assistant_provider() {
        // Python: hashlib.sha256("bob dylan\0blood on the tracks".encode()).hexdigest()[:20]
        let want: String = Sha256::digest(b"bob dylan\0blood on the tracks").iter().take(10).map(|b| format!("{b:02x}")).collect();
        assert_eq!(album_key(" Bob Dylan", "Blood on the Tracks "), want);
        assert_eq!(want.len(), 20);
        // From Python, as the provider computes it.
        assert_eq!(album_key("X", "Y"), "ce3890a816f5237a17aa");
    }

    #[test]
    fn tags_win_over_the_path() {
        let r = rec(
            "m",
            "t",
            &[("path", s("A/B/01 - C.mp3")), ("mime", s("audio/mpeg")), ("audio.artist", s("D; E")), ("audio.album", s("F")), ("audio.track", s("7/12"))],
            &["cap"],
        );
        let t = Track::of(&r).unwrap();
        assert_eq!((t.artist.as_str(), t.album.as_deref(), t.track, t.album_artist()), ("D; E", Some("F"), Some(7), "A".to_string()));
        let r = rec("m", "t", &[("mime", s("audio/mpeg")), ("audio.artist", s("D / E"))], &["cap"]);
        assert_eq!(Track::of(&r).unwrap().album_artist(), "D");
    }

    #[test]
    fn an_album_read_by_key_keeps_only_its_own_tracks() {
        let recs = vec![
            rec("music", "t1", &[("path", s("A/X/01 - One.mp3")), ("mime", s("audio/mpeg")), ("audio.albumkey", s("k1"))], &["c1"]),
            rec("music", "t2", &[("path", s("A/X/01 - Other.mp3")), ("mime", s("audio/mpeg")), ("audio.album", s("Y")), ("audio.albumkey", s("k2"))], &["c2"]),
            rec("music", "i1", &[("path", s("A/X/cover.jpg")), ("mime", s("image/jpeg"))], &["cov"]),
        ];
        let a = album_of_records(&recs, "k1").unwrap();
        assert_eq!(a.tracks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), vec!["t1"], "the folder's other album is not this one's");
        assert_eq!(a.cover.map(|c| c.full), Some("cov".to_string()));
        assert!(album_of_records(&recs, "nope").is_none());
    }

    #[test]
    fn a_track_at_the_root_reads_no_folder() {
        let recs = vec![
            rec("music", "t1", &[("path", s("loose.mp3"))], &["c1"]),
            rec("music", "t2", &[("path", s("/A/X/01 - One.mp3"))], &["c2"]),
            rec("music", "t3", &[("path", s("/A/X/02 - Two.mp3"))], &["c3"]),
        ];
        assert_eq!(folder_scans(&recs), vec![("music".to_string(), "/A/X".to_string())]);
        assert!(in_folder(&recs[1], "/A/X"));
        assert!(!in_folder(&recs[1], "/A"));
    }
}
