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
