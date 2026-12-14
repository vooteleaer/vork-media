package org.vork.media

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/**
 * The media core (Rust, `android/jni`). Every call blocks: call it off the
 * main thread. Answers are JSON; errors are a string, "" when fine.
 */
object Core {
    init {
        System.loadLibrary("vork_media")
    }

    /** `vork`: the class whose static `connect()` gives connections. */
    external fun init(vork: Class<*>)
    /** Keeps the query cache in [path] across starts (ADR-0040). */
    external fun keepQueryCache(path: String)
    /** The libraries this app may use: `[{name, writable}]`, or `{"error"}`. */
    /** New connections from now on (after the app was let in to other libraries). */
    external fun reconnect()

    external fun libraries(): String
    /** The catalog of the libraries named (a JSON array): `{items, views, errors}`. */
    external fun catalog(libraries: String): String
    /** Opens a row view (ADR-0041) and reads rows `pos..pos+len`: `{view, version, total, start, rows}`, or `{"error"}`. */
    external fun viewOpen(libraries: String, spec: String, pos: Long, len: Long): String
    external fun viewRead(view: Long, pos: Long, len: Long): String
    /** Waits up to `timeoutMs` for the view to pass `version`: `{version, total, ops}`, `{reset: page}` or `{"error"}`. */
    external fun viewWait(view: Long, version: Long, pos: Long, len: Long, timeoutMs: Long): String
    external fun viewClose(view: Long)
    external fun groupOpen(libraries: String, spec: String, pos: Long, len: Long): String
    external fun groupRead(view: Long, pos: Long, len: Long): String
    external fun groupWait(view: Long, version: Long, pos: Long, len: Long, timeoutMs: Long): String
    external fun groupClose(view: Long)
    /** Item `id` of library `ns` with its folder's pictures and subtitles: the item JSON, `null`, or `{"error"}`. */
    external fun item(ns: String, id: String): String
    /** The album with `audio.albumkey` `key` and its tracks, `null`, or `{"error"}`. */
    external fun album(libraries: String, key: String): String
    /** Next up (`plays` as [Play.json] gives, a JSON array): `[item]`. */
    external fun nextUp(libraries: String, plays: String): String
    /** What was played, from library `ns`: `[play]`, or `{"error"}`. */
    external fun plays(ns: String): String
    /** Writes a play (JSON) to its library: its record's ID, or `error: …`. */
    external fun setPlay(play: String): String
    /** Bytes `offset..offset+len` of `cap` (fewer at its end), or null if not had within `waitMs`. */
    external fun readRange(ns: String, cap: String, offset: Long, len: Long, waitMs: Long): ByteArray?
    /** Block `cap` of a record in `ns` if at most `max` bytes, else null. */
    external fun read(ns: String, cap: String, max: Long): ByteArray?
    /** `{library: change count}`. */
    external fun changeCounts(libraries: String): String
    /** Waits (at most `timeoutMs`) until a library in `known` changes: `{changed, known}`. */
    external fun waitChange(known: String, timeoutMs: Long): String
    /** Where the core writes its own panics (a folder, and the header each report starts with). */
    external fun crashDir(dir: String, header: String)
    /** A crash or trouble report to vØrk storage (`kind`, from `source`): true once it took it. */
    external fun crashReport(kind: String, source: String, text: String): Boolean
}

suspend fun <T> core(work: () -> T): T = withContext(Dispatchers.IO) { work() }
