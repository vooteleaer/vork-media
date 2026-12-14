//! vØrk Media for Android: the media core to Kotlin through JNI
//! (`org.vork.media.Core`), answers as JSON (Kotlin parses them with
//! org.json).
//!
//! vorkd's socket is in the vØrk storage app's files, out of this app's reach:
//! every connection comes from the vØrk storage app's access service, asked
//! through `org.vork.media.Vork.connect()` (a descriptor, or -1).
#![cfg(unix)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::os::fd::FromRawFd;
use std::sync::OnceLock;

use jni::objects::{GlobalRef, JByteArray, JClass, JString};
use jni::sys::{jbyteArray, jlong, jstring};
use libvork::{AttrValue, GroupOpView, GroupRow, ViewOp, ViewRow};
use vork_media_core::music::{Album, Track};
use vork_media_core::views::{FilmOrder, GroupSpec, GroupWait, Groups, Page, Spec, Wait};
use jni::{JNIEnv, JavaVM};
use serde_json::{json, Value};
use vork_media_core::{play, Catalog, Library, Play};

static VM: OnceLock<(JavaVM, GlobalRef)> = OnceLock::new();

thread_local! {
    /// A core per thread (each with its own small runtime and kept connection),
    /// and the [`GENERATION`] it was made in.
    static LIB: RefCell<Option<(u64, Library)>> = const { RefCell::new(None) };
}

/// Raised when the app was let in to other libraries: every thread's core is
/// made again, so its connections carry what the app may use now.
static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Each library's files as last read, with its change count then: one that
/// hasn't changed since isn't read again.
static FILES: std::sync::Mutex<Option<HashMap<String, (u64, Vec<vork_media_core::RecordView>)>>> = std::sync::Mutex::new(None);

fn connect() -> Result<std::os::unix::net::UnixStream, String> {
    let (vm, class) = VM.get().ok_or("not set up")?;
    let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
    let class: &JClass = class.as_obj().into();
    let fd = env.call_static_method(class, "connect", "()I", &[]).and_then(|v| v.i()).map_err(|e| e.to_string())?;
    if fd < 0 {
        return Err("vØrk storage hasn't let this app in, or isn't running".into());
    }
    // SAFETY: the descriptor was detached from its ParcelFileDescriptor for us.
    Ok(unsafe { std::os::unix::net::UnixStream::from_raw_fd(fd) })
}

fn with<T>(f: impl FnOnce(&Library) -> T) -> T {
    let now = GENERATION.load(std::sync::atomic::Ordering::SeqCst);
    LIB.with(|l| {
        let mut l = l.borrow_mut();
        if l.as_ref().is_none_or(|(g, _)| *g != now) {
            *l = Some((now, Library::with_connector(Box::new(connect))));
        }
        f(&l.as_ref().unwrap().1)
    })
}

fn arg(env: &mut JNIEnv, s: &JString) -> String {
    env.get_string(s).map(Into::into).unwrap_or_default()
}

fn out(env: &mut JNIEnv, s: impl Into<String>) -> jstring {
    env.new_string(s.into()).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}

fn bytes(env: &mut JNIEnv, data: Option<Vec<u8>>) -> jbyteArray {
    match data {
        Some(d) => env.byte_array_from_slice(&d).map(JByteArray::into_raw).unwrap_or(std::ptr::null_mut()),
        None => std::ptr::null_mut(),
    }
}

/// The app was let in to other libraries: new connections from now on.
#[no_mangle]
pub extern "system" fn Java_org_vork_media_Core_reconnect<'l>(_: JNIEnv<'l>, _: JClass<'l>) {
    GENERATION.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

/// Called once: the class whose static `connect()` gives connections.
#[no_mangle]
pub extern "system" fn Java_org_vork_media_Core_init<'l>(env: JNIEnv<'l>, _: JClass<'l>, vork: JClass<'l>) {
    if VM.get().is_some() {
        return;
    }
    if let (Ok(vm), Ok(class)) = (env.get_java_vm(), env.new_global_ref(vork)) {
        let _ = VM.set((vm, class));
    }
}

/// The libraries this app was let in to: `[{name, writable}]`, or `{"error"}`.
#[no_mangle]
pub extern "system" fn Java_org_vork_media_Core_libraries<'l>(mut env: JNIEnv<'l>, _: JClass<'l>) -> jstring {
    let r = with(|l| match l.libraries() {
        Ok(names) => Value::Array(names.iter().map(|n| json!({ "name": n, "writable": l.writable(n) })).collect()),
        Err(e) => json!({ "error": e }),
    });
    out(&mut env, r.to_string())
}

fn track_json(t: &Track) -> Value {
    json!({
        "ns": t.ns, "id": t.id, "title": t.title, "artist": t.artist, "album": t.album,
        "albumartist": t.albumartist, "track": t.track, "disc": t.disc, "year": t.year,
        "genre": t.genre, "duration": t.duration, "cap": t.cap, "mime": t.mime, "favorite": t.favorite,
        "clipStart": t.start_ms, "clipEnd": t.end_ms,
    })
}

fn album_json(a: &Album) -> Value {
    json!({
        "key": a.key, "group": a.group, "sortArtist": a.sort_artist, "name": a.name, "artist": a.artist, "year": a.year,
        "cover": a.cover.as_ref().map(|c| json!({ "ns": c.ns, "thumb": c.thumb, "full": c.full })),
        "artistCover": a.artist_cover.as_ref().map(|c| json!({ "ns": c.ns, "thumb": c.thumb, "full": c.full })),
        "tracks": a.tracks.iter().map(track_json).collect::<Vec<_>>(),
    })
}

fn list(env: &mut JNIEnv, s: &JString) -> Vec<String> {
    serde_json::from_str(&arg(env, s)).unwrap_or_default()
}

fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        s.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    s
}

fn attr_json(v: &AttrValue) -> Value {
    match v {
        AttrValue::Null => Value::Null,
        AttrValue::Bool(b) => json!(b),
        AttrValue::Int(i) => json!(i),
        AttrValue::Float(f) => json!(f),
        AttrValue::Str(s) => json!(s),
        AttrValue::Bytes(b) => json!(base64(b)),
        AttrValue::List(l) => Value::Array(l.iter().map(attr_json).collect()),
    }
}

/// A row of a view: `{library, id, key (base64), attrs, blocks}`.
fn row_json(r: &ViewRow) -> Value {
    let attrs: serde_json::Map<String, Value> = r.record.attrs.iter().map(|(k, v)| (k.clone(), attr_json(v))).collect();
    json!({ "library": r.library, "id": r.record.id, "key": base64(&r.key), "attrs": attrs, "blocks": r.record.blocks })
}

fn group_json(g: &GroupRow) -> Value {
    json!({ "value": g.value, "count": g.count, "first": row_json(&g.first) })
}

fn page_json(p: &Page) -> Value {
    json!({ "view": p.view, "version": p.version, "total": p.total, "start": p.start, "rows": p.rows.iter().map(row_json).collect::<Vec<_>>() })
}

fn groups_json(g: &Groups) -> Value {
    json!({ "view": g.view, "version": g.version, "total": g.total, "start": g.start, "groups": g.groups.iter().map(group_json).collect::<Vec<_>>() })
}

fn wait_json(w: Result<Wait, String>) -> Value {
    match w {
        Ok(Wait::Ops { version, total, ops }) => {
            let ops: Vec<Value> = ops
                .iter()
                .map(|o| match o {
                    ViewOp::Insert { pos, row } => json!({ "op": "insert", "pos": pos, "row": row.as_ref().map(row_json) }),
                    ViewOp::Remove { pos } => json!({ "op": "remove", "pos": pos, "row": null }),
                    ViewOp::Update { pos, row } => json!({ "op": "update", "pos": pos, "row": row.as_ref().map(row_json) }),
                })
                .collect();
            json!({ "version": version, "total": total, "ops": ops })
        }
        Ok(Wait::Reset(p)) => json!({ "reset": page_json(&p) }),
        Err(e) => json!({ "error": e }),
    }
}

fn group_wait_json(w: Result<GroupWait, String>) -> Value {
    match w {
        Ok(GroupWait::Ops { version, total, ops }) => {
            let ops: Vec<Value> = ops
                .iter()
                .map(|o| match o {
                    GroupOpView::Upsert { pos, group } => json!({ "op": "upsert", "pos": pos, "group": group_json(group) }),
                    GroupOpView::Remove { pos } => json!({ "op": "remove", "pos": pos, "group": null }),
                })
                .collect();
            json!({ "version": version, "total": total, "ops": ops })
        }
        Ok(GroupWait::Reset(g)) => json!({ "reset": groups_json(&g) }),
        Err(e) => json!({ "error": e }),
    }
}

/// A row view's spec as Kotlin gives it (see `Spec` in Views.kt).
fn spec_of(v: &Value) -> Result<Spec, String> {
    if let Some(o) = v["films"].as_str() {
        Ok(Spec::Films { order: if o == "added" { FilmOrder::Added } else { FilmOrder::Title } })
    } else if let Some(e) = v["episodes"].as_object() {
        let series = e.get("series").and_then(Value::as_str).ok_or("no series")?.to_string();
        Ok(Spec::Episodes { series, season: e.get("season").and_then(Value::as_i64).ok_or("no season")? })
    } else if v["homeVideos"].as_bool() == Some(true) {
        Ok(Spec::HomeVideos)
    } else if let Some(title) = v["bookParts"].as_str() {
        Ok(Spec::BookParts { title: title.to_string() })
    } else if let Some(q) = v["search"].as_str() {
        Ok(Spec::Search { q: q.to_string() })
    } else if v["continue"].as_bool() == Some(true) {
        Ok(Spec::Continue)
    } else if v["library"].as_bool() == Some(true) {
        Ok(Spec::Library)
    } else if v["unsorted"].as_bool() == Some(true) {
        Ok(Spec::Unsorted)
    } else {
        Err("unknown view spec".into())
    }
}

/// A group view's spec: `{"series":true}`, `{"seasons":s}`, `{"albums":true}`,
/// `{"artists":true}`, `{"artistAlbums":a}` or `{"books":true}`.
fn group_spec_of(v: &Value) -> Result<GroupSpec, String> {
    if v["series"].as_bool() == Some(true) {
        Ok(GroupSpec::Series)
    } else if let Some(series) = v["seasons"].as_str() {
        Ok(GroupSpec::Seasons { series: series.to_string() })
    } else if v["albums"].as_bool() == Some(true) {
        Ok(GroupSpec::Albums)
    } else if v["artists"].as_bool() == Some(true) {
        Ok(GroupSpec::Artists)
    } else if let Some(artist) = v["artistAlbums"].as_str() {
        Ok(GroupSpec::ArtistAlbums { artist: artist.to_string() })
    } else if v["books"].as_bool() == Some(true) {
        Ok(GroupSpec::Books)
    } else {
        Err("unknown group spec".into())
    }
}

/// Opens a row view (ADR-0041) on `libraries` (a JSON array) and reads rows
/// `pos .. pos + len`: `{view, version, total, start, rows}`, or `{"error"}`.
#[no_mangle]
pub extern "system" fn Java_org_vork_media_Core_viewOpen<'l>(mut env: JNIEnv<'l>, _: JClass<'l>, libraries: JString<'l>, spec: JString<'l>, pos: jlong, len: jlong) -> jstring {
    let libraries = list(&mut env, &libraries);
    let spec: Value = serde_json::from_str(&arg(&mut env, &spec)).unwrap_or_default();
    let r = match spec_of(&spec) {
        Ok(s) => with(|l| l.view_open(&libraries, &s, pos.max(0) as u64, len.max(0) as u64)).map(|p| page_json(&p)),
        Err(e) => Err(e),
    };
    out(&mut env, r.unwrap_or_else(|e| json!({ "error": e })).to_string())
}

/// Rows `pos .. pos + len` of row view `view`, as `viewOpen` answers.
#[no_mangle]
pub extern "system" fn Java_org_vork_media_Core_viewRead<'l>(mut env: JNIEnv<'l>, _: JClass<'l>, view: jlong, pos: jlong, len: jlong) -> jstring {
    let r = with(|l| l.view_read(view as u64, pos.max(0) as u64, len.max(0) as u64)).map(|p| page_json(&p));
    out(&mut env, r.unwrap_or_else(|e| json!({ "error": e })).to_string())
}

/// Waits up to `timeout_ms` for row view `view` to pass `version`: `{version, total, ops}`, `{reset: page}` or `{"error"}`.
#[no_mangle]
pub extern "system" fn Java_org_vork_media_Core_viewWait<'l>(mut env: JNIEnv<'l>, _: JClass<'l>, view: jlong, version: jlong, pos: jlong, len: jlong, timeout_ms: jlong) -> jstring {
    let r = with(|l| l.view_wait(view as u64, version.max(0) as u64, pos.max(0) as u64, len.max(0) as u64, std::time::Duration::from_millis(timeout_ms.max(0) as u64)));
    out(&mut env, wait_json(r).to_string())
}

/// Lets row view `view` go.
#[no_mangle]
pub extern "system" fn Java_org_vork_media_Core_viewClose<'l>(_: JNIEnv<'l>, _: JClass<'l>, view: jlong) {
    with(|l| l.view_close(view as u64));
}

/// Opens a group view and reads groups `pos .. pos + len`: `{view, version, total, start, groups}`.
#[no_mangle]
pub extern "system" fn Java_org_vork_media_Core_groupOpen<'l>(mut env: JNIEnv<'l>, _: JClass<'l>, libraries: JString<'l>, spec: JString<'l>, pos: jlong, len: jlong) -> jstring {
    let libraries = list(&mut env, &libraries);
    let spec: Value = serde_json::from_str(&arg(&mut env, &spec)).unwrap_or_default();
    let r = match group_spec_of(&spec) {
        Ok(s) => with(|l| l.group_open(&libraries, &s, pos.max(0) as u64, len.max(0) as u64)).map(|g| groups_json(&g)),
        Err(e) => Err(e),
    };
    out(&mut env, r.unwrap_or_else(|e| json!({ "error": e })).to_string())
}

#[no_mangle]
pub extern "system" fn Java_org_vork_media_Core_groupRead<'l>(mut env: JNIEnv<'l>, _: JClass<'l>, view: jlong, pos: jlong, len: jlong) -> jstring {
    let r = with(|l| l.group_read(view as u64, pos.max(0) as u64, len.max(0) as u64)).map(|g| groups_json(&g));
    out(&mut env, r.unwrap_or_else(|e| json!({ "error": e })).to_string())
}

#[no_mangle]
pub extern "system" fn Java_org_vork_media_Core_groupWait<'l>(mut env: JNIEnv<'l>, _: JClass<'l>, view: jlong, version: jlong, pos: jlong, len: jlong, timeout_ms: jlong) -> jstring {
    let r = with(|l| l.group_wait(view as u64, version.max(0) as u64, pos.max(0) as u64, len.max(0) as u64, std::time::Duration::from_millis(timeout_ms.max(0) as u64)));
    out(&mut env, group_wait_json(r).to_string())
}

#[no_mangle]
pub extern "system" fn Java_org_vork_media_Core_groupClose<'l>(_: JNIEnv<'l>, _: JClass<'l>, view: jlong) {
    with(|l| l.group_close(view as u64));
}

/// The album whose tracks carry `audio.albumkey` `key` in `libraries` (a JSON
/// array): `{key, group, sortArtist, name, artist, year, cover, artistCover, tracks}`; `null` when there is none.
#[no_mangle]
pub extern "system" fn Java_org_vork_media_Core_album<'l>(mut env: JNIEnv<'l>, _: JClass<'l>, libraries: JString<'l>, key: JString<'l>) -> jstring {
    let libraries = list(&mut env, &libraries);
    let key = arg(&mut env, &key);
    let r = match with(|l| l.album(&libraries, &key)) {
        Ok(Some(a)) => album_json(&a),
        Ok(None) => Value::Null,
        Err(e) => json!({ "error": e }),
    };
    out(&mut env, r.to_string())
}

/// Item `id` of library `ns` with its folder's pictures and subtitles: the item JSON, `null`, or `{"error"}`.
#[no_mangle]
pub extern "system" fn Java_org_vork_media_Core_item<'l>(mut env: JNIEnv<'l>, _: JClass<'l>, ns: JString<'l>, id: JString<'l>) -> jstring {
    let (ns, id) = (arg(&mut env, &ns), arg(&mut env, &id));
    let r = match with(|l| l.item(&ns, &id)) {
        Ok(Some(it)) => vork_media_core::item_json(&it),
        Ok(None) => Value::Null,
        Err(e) => json!({ "error": e }),
    };
    out(&mut env, r.to_string())
}

/// Next up for `libraries` from the plays (a JSON array as `Play.json` gives): `[item]`.
#[no_mangle]
pub extern "system" fn Java_org_vork_media_Core_nextUp<'l>(mut env: JNIEnv<'l>, _: JClass<'l>, libraries: JString<'l>, plays: JString<'l>) -> jstring {
    let libraries = list(&mut env, &libraries);
    let plays: Vec<Value> = serde_json::from_str(&arg(&mut env, &plays)).unwrap_or_default();
    let plays: Vec<Play> = plays.iter().filter_map(Play::from_json).collect();
    let r: Vec<Value> = with(|l| l.next_up(&libraries, &plays)).iter().map(vork_media_core::item_json).collect();
    out(&mut env, Value::Array(r).to_string())
}

/// The catalog of the libraries in `libraries` (a JSON array of names):
/// `{"items", "views", "errors": {library: error}}`.
#[no_mangle]
pub extern "system" fn Java_org_vork_media_Core_catalog<'l>(mut env: JNIEnv<'l>, _: JClass<'l>, libraries: JString<'l>) -> jstring {
    let names: Vec<String> = serde_json::from_str(&arg(&mut env, &libraries)).unwrap_or_default();
    let r = with(|l| {
        let mut read = Vec::new();
        let mut errors = serde_json::Map::new();
        // The counts first: a change while the files are read is read again next time.
        let counts = l.change_counts(&names);
        for ns in names {
            let count = counts.get(&ns).copied();
            let kept = FILES.lock().unwrap().as_ref().and_then(|m| m.get(&ns)).filter(|(c, _)| Some(*c) == count).map(|(_, f)| f.clone());
            if let Some(files) = kept {
                read.push((ns, files));
                continue;
            }
            match l.files(&ns) {
                Ok(files) => {
                    if let Some(c) = count {
                        FILES.lock().unwrap().get_or_insert_with(HashMap::new).insert(ns.clone(), (c, files.clone()));
                    }
                    read.push((ns, files))
                }
                Err(e) => {
                    errors.insert(ns, Value::String(e));
                }
            }
        }
        let mut j = vork_media_core::catalog_json(&Catalog::build(&read));
        j["errors"] = Value::Object(errors);
        j
    });
    out(&mut env, r.to_string())
}

/// What was played, from library `ns` (the latest of each item): `[play]`, or `{"error"}`.
#[no_mangle]
pub extern "system" fn Java_org_vork_media_Core_plays<'l>(mut env: JNIEnv<'l>, _: JClass<'l>, ns: JString<'l>) -> jstring {
    let ns = arg(&mut env, &ns);
    let r = with(|l| match l.plays(&ns) {
        Ok(plays) => Value::Array(play::latest(plays).values().map(Play::json).collect()),
        Err(e) => json!({ "error": e }),
    });
    out(&mut env, r.to_string())
}

/// Writes a play (its JSON) to its library: its record's ID, or `error: …`.
#[no_mangle]
pub extern "system" fn Java_org_vork_media_Core_setPlay<'l>(mut env: JNIEnv<'l>, _: JClass<'l>, play: JString<'l>) -> jstring {
    let v: Value = serde_json::from_str(&arg(&mut env, &play)).unwrap_or(Value::Null);
    let r = match Play::from_json(&v) {
        Some(p) => with(|l| l.set_play(&p.ns, p.record.as_deref(), &p)).unwrap_or_else(|e| format!("error: {e}")),
        None => "error: not a play".into(),
    };
    out(&mut env, r)
}

/// Bytes `offset..offset + len` of `cap` in `ns` (fewer at its end, empty
/// past it), or null if they couldn't be had within `waitMs`.
#[no_mangle]
pub extern "system" fn Java_org_vork_media_Core_readRange<'l>(mut env: JNIEnv<'l>, _: JClass<'l>, ns: JString<'l>, cap: JString<'l>, offset: jlong, len: jlong, wait_ms: jlong) -> jbyteArray {
    let (ns, cap) = (arg(&mut env, &ns), arg(&mut env, &cap));
    let data = with(|l| l.read_range(&ns, &cap, offset.max(0) as u64, len.max(0) as u64, wait_ms.max(0) as u64)).ok();
    bytes(&mut env, data)
}

/// Block `cap` of a record in `ns` if at most `max` bytes, else null.
#[no_mangle]
pub extern "system" fn Java_org_vork_media_Core_read<'l>(mut env: JNIEnv<'l>, _: JClass<'l>, ns: JString<'l>, cap: JString<'l>, max: jlong) -> jbyteArray {
    let (ns, cap) = (arg(&mut env, &ns), arg(&mut env, &cap));
    let data = with(|l| l.read(&ns, &cap, max.max(0) as u64));
    bytes(&mut env, data)
}

/// Each library's change count (`libraries` a JSON array): `{name: count}`.
#[no_mangle]
pub extern "system" fn Java_org_vork_media_Core_changeCounts<'l>(mut env: JNIEnv<'l>, _: JClass<'l>, libraries: JString<'l>) -> jstring {
    let libraries: Vec<String> = serde_json::from_str(&arg(&mut env, &libraries)).unwrap_or_default();
    let r = with(|l| json!(l.change_counts(&libraries)));
    out(&mut env, r.to_string())
}

/// Waits until a library in `known` (`{name: count}`) changes, for at most
/// `timeout_ms`: `{"changed", "known"}`, the counts brought up to date.
#[no_mangle]
pub extern "system" fn Java_org_vork_media_Core_waitChange<'l>(mut env: JNIEnv<'l>, _: JClass<'l>, known: JString<'l>, timeout_ms: jlong) -> jstring {
    let mut known: HashMap<String, u64> = serde_json::from_str(&arg(&mut env, &known)).unwrap_or_default();
    let changed = with(|l| l.wait_change(&mut known, std::time::Duration::from_millis(timeout_ms.max(0) as u64)));
    out(&mut env, json!({ "changed": changed, "known": known }).to_string())
}

/// Where the core's own panics are written (storage ADR-0036): `dir`, each
/// report starting with `header`; the app sends them at its next start.
#[no_mangle]
pub extern "system" fn Java_org_vork_media_Core_crashDir<'l>(mut env: JNIEnv<'l>, _: JClass<'l>, dir: JString<'l>, header: JString<'l>) {
    let (dir, header) = (arg(&mut env, &dir), arg(&mut env, &header));
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
        let text = format!("{header}Panic in the media core, thread '{thread}': {info}\n\n--- backtrace ---\n{}", std::backtrace::Backtrace::force_capture());
        let part = format!("{dir}/.{ms}-app_panic.txt.part");
        if std::fs::write(&part, text).is_ok() {
            let _ = std::fs::rename(&part, format!("{dir}/{ms}-app_panic.txt"));
        }
    }));
}

/// A crash or trouble report to vØrk storage: whether it took it.
#[no_mangle]
pub extern "system" fn Java_org_vork_media_Core_crashReport<'l>(mut env: JNIEnv<'l>, _: JClass<'l>, kind: JString<'l>, source: JString<'l>, text: JString<'l>) -> jni::sys::jboolean {
    let (kind, source, text) = (arg(&mut env, &kind), arg(&mut env, &source), arg(&mut env, &text));
    with(|l| l.crash_report(&kind, &source, &text).is_ok()) as jni::sys::jboolean
}

/// Keeps libvork's query cache in `path` (the app's cache folder), so the
/// next start asks vorkd only what changed since (ADR-0040).
#[no_mangle]
pub extern "system" fn Java_org_vork_media_Core_keepQueryCache<'l>(mut env: JNIEnv<'l>, _: JClass<'l>, path: JString<'l>) {
    if let Ok(path) = env.get_string(&path) {
        libvork::keep_query_cache(std::path::PathBuf::from(String::from(path)));
    }
}
