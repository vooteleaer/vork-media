package org.vork.media

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.util.TreeMap

/** The JNI calls the views use (ADR-0041): the seam the unit tests fake. */
interface ViewApi {
    fun viewOpen(libraries: String, spec: String, pos: Long, len: Long): String
    fun viewRead(view: Long, pos: Long, len: Long): String
    fun viewWait(view: Long, version: Long, pos: Long, len: Long, timeoutMs: Long): String
    fun viewClose(view: Long)
    fun groupOpen(libraries: String, spec: String, pos: Long, len: Long): String
    fun groupRead(view: Long, pos: Long, len: Long): String
    fun groupWait(view: Long, version: Long, pos: Long, len: Long, timeoutMs: Long): String
    fun groupClose(view: Long)
}

object CoreViewApi : ViewApi {
    override fun viewOpen(libraries: String, spec: String, pos: Long, len: Long) = Core.viewOpen(libraries, spec, pos, len)
    override fun viewRead(view: Long, pos: Long, len: Long) = Core.viewRead(view, pos, len)
    override fun viewWait(view: Long, version: Long, pos: Long, len: Long, timeoutMs: Long) = Core.viewWait(view, version, pos, len, timeoutMs)
    override fun viewClose(view: Long) = Core.viewClose(view)
    override fun groupOpen(libraries: String, spec: String, pos: Long, len: Long) = Core.groupOpen(libraries, spec, pos, len)
    override fun groupRead(view: Long, pos: Long, len: Long) = Core.groupRead(view, pos, len)
    override fun groupWait(view: Long, version: Long, pos: Long, len: Long, timeoutMs: Long) = Core.groupWait(view, version, pos, len, timeoutMs)
    override fun groupClose(view: Long) = Core.groupClose(view)
}

/**
 * A row of a view as the core gives it: its record's attributes and blocks,
 * where it is, and the record as a screen shows it ([item], the core's
 * `item_json` of the row alone).
 */
class Row(val library: String, val id: String, val key: String, val attrs: JSONObject, val blocks: List<String>, val item: JSONObject? = null) {
    fun text(k: String): String? = attrs.optString(k, "").takeIf { it.isNotEmpty() && !attrs.isNull(k) }
    fun int(k: String): Long? = if (attrs.has(k) && !attrs.isNull(k)) attrs.optLong(k) else null

    companion object {
        fun of(j: JSONObject): Row {
            val b = j.optJSONArray("blocks") ?: JSONArray()
            return Row(j.getString("library"), j.getString("id"), j.optString("key"), j.optJSONObject("attrs") ?: JSONObject(), List(b.length()) { b.getString(it) }, j.optJSONObject("item"))
        }
    }
}

/** The row views the app opens (ADR-0041), as `viewOpen` takes them. */
object Spec {
    /** Films by title, or newest first ("Recently added"). */
    fun films(added: Boolean = false): JSONObject = JSONObject().put("films", if (added) "added" else "title")
    /** One season's episodes in order; [series] is the group value of [GroupSpec.series]. */
    fun episodes(series: String, season: Long): JSONObject = JSONObject().put("episodes", JSONObject().put("series", series).put("season", season))
    fun homeVideos(): JSONObject = JSONObject().put("homeVideos", true)
    /** An audiobook's parts. */
    fun bookParts(title: String): JSONObject = JSONObject().put("bookParts", title)
    /** Every sorted file matching each word of [q]. */
    fun search(q: String): JSONObject = JSONObject().put("search", q)
    /** Play records not played to their end, newest first. */
    fun continueWatching(): JSONObject = JSONObject().put("continue", true)
    /** The files with derived keys: for a count only (a window of length 0). */
    fun library(): JSONObject = JSONObject().put("library", true)
    /** Every video and audio file with a path, sorted or not: for a count only. */
    fun unsorted(): JSONObject = JSONObject().put("unsorted", true)
}

/** The group views the app opens, as `groupOpen` takes them. */
object GroupSpec {
    fun series(): JSONObject = JSONObject().put("series", true)
    fun seasons(series: String): JSONObject = JSONObject().put("seasons", series)
    fun albums(): JSONObject = JSONObject().put("albums", true)
    fun artists(): JSONObject = JSONObject().put("artists", true)
    /** One artist's albums; [artist] is the `sort.artist` value. */
    fun artistAlbums(artist: String): JSONObject = JSONObject().put("artistAlbums", artist)
    fun books(): JSONObject = JSONObject().put("books", true)
}

/** Raised for an `{"error"}` answer. */
class ViewException(message: String) : Exception(message)

private fun parse(answer: String): JSONObject {
    val j = JSONObject(answer)
    if (j.has("error")) throw ViewException(j.optString("error"))
    return j
}

private fun isGone(e: ViewException) = e.message?.contains("no such view") == true

/**
 * A row view of vorkd that keeps only a window of its rows: the pages around
 * where the screen is, [keepPages] of them at most. Rows are held by their
 * position; ops from vorkd move them.
 *
 * Threading: the suspend functions must be called from Main (Compose's
 * scopes). Their blocking JNI calls run on [io]; every change to the held
 * rows and to the Compose state happens back on the caller's dispatcher, so
 * [get] on Main never races them. The rows held are always all of one
 * version of the view: a page read at a newer version than the rows makes the
 * other rows go (they are read again), so ops never apply twice.
 */
class RowSource(
    val libraries: List<String>,
    val spec: JSONObject,
    private val api: ViewApi = CoreViewApi,
    val pageSize: Int = 200,
    val keepPages: Int = 8,
    private val io: CoroutineDispatcher = Dispatchers.IO,
) {
    /** How many rows the view has. */
    var total by mutableIntStateOf(0)
        private set

    /** Bumped on every change, so the screen recomposes. */
    var version by mutableIntStateOf(0)
        private set

    private var view = -1L
    private var viewVersion = 0L
    private val rows = TreeMap<Int, Row>()

    /** Let go ([release]): it never opens again, and its waits end. */
    var closed = false
        private set
    /** The pages asked for, the least recent first. */
    private val recent = LinkedHashSet<Int>()
    private var lastPage = 0

    /** A position [get] found missing, for the loader to [ensure]. */
    @Volatile
    var wantedPos: Int = -1
        private set

    private val libs get() = JSONArray(libraries).toString()

    private fun bump() {
        version += 1
    }

    /** Opens the view (no rows yet: [ensure] reads them). */
    suspend fun open() {
        reopen()
        bump()
    }

    /** Opens the view anew: no rows held, its version and total. */
    private suspend fun reopen() {
        if (closed) throw ViewException("closed")
        val libs = libs
        val spec = spec.toString()
        val j = parse(withContext(io) { api.viewOpen(libs, spec, 0, 0) })
        view = j.getLong("view")
        viewVersion = j.getLong("version")
        total = j.getInt("total")
        rows.clear()
    }

    /** The row at [pos] if its page is held; else null, and the page is wanted. */
    fun get(pos: Int): Row? {
        val p = rows[pos]
        if (p == null && pos in 0 until total) wantedPos = pos
        return p
    }

    /** The row at [pos] if held, without asking for its page (for keys and Home's first rows). */
    fun peek(pos: Int): Row? = rows[pos]

    /** The rows held, by position. */
    fun held(): List<Pair<Int, Row>> = rows.entries.map { it.key to it.value }

    /** Where row [library]/[id] is among the rows held, the nearest to [near] if twice; null if not held. */
    fun indexOf(library: String, id: String, near: Int): Int? =
        rows.entries.filter { it.value.library == library && it.value.id == id }.minByOrNull { kotlin.math.abs(it.key - near) }?.key

    /** A count only (`library`, `unsorted`): no rows, its waits ask for none. */
    private val countOnly = spec.optBoolean("library") || spec.optBoolean("unsorted")

    /** How many pages hold rows now. */
    fun heldPages(): Int = rows.keys.map { it / pageSize }.toSet().size

    private fun valid(page: Int) = page == 0 || page * pageSize < total

    private fun complete(page: Int): Boolean {
        val from = page * pageSize
        val to = minOf(total, from + pageSize)
        return (from until to).all { rows.containsKey(it) }
    }

    private fun store(page: JSONObject) {
        val start = page.getInt("start")
        val a = page.getJSONArray("rows")
        for (i in 0 until a.length()) rows[start + i] = Row.of(a.getJSONObject(i))
    }

    /** Reads [page]; if the daemon forgot the view, opens it anew and reads again. */
    private suspend fun readPage(page: Int): JSONObject {
        suspend fun once(): JSONObject {
            val v = view
            return parse(withContext(io) { api.viewRead(v, (page * pageSize).toLong(), pageSize.toLong()) })
        }
        return try {
            once()
        } catch (e: ViewException) {
            if (!isGone(e)) throw e
            reopen()
            once()
        }
    }

    private suspend fun loadPage(page: Int) {
        val j = readPage(page)
        val ver = j.getLong("version")
        // Older than the rows held (another load got there first): read again.
        if (ver < viewVersion) return
        // Newer: the other rows are of a version gone by; they are read again.
        if (ver > viewVersion) {
            rows.clear()
            viewVersion = ver
        }
        total = j.getInt("total")
        store(j)
    }

    /** Reads the pages in [pages] that aren't held (again, if the view moved on meanwhile). */
    private suspend fun fill(pages: List<Int>) {
        repeat(6) {
            if (closed) return
            val missing = pages.filter { valid(it) && !complete(it) }
            if (missing.isEmpty()) return
            for (p in missing) if (valid(p) && !complete(p)) loadPage(p)
        }
    }

    /** Makes the page of [pos] and its neighbours held, and lets the least recent pages go. */
    suspend fun ensure(pos: Int) {
        if (closed) return
        if (view < 0) open()
        val centre = (pos.coerceAtLeast(0)) / pageSize
        lastPage = centre
        wantedPos = -1
        var changed = false
        val wanted = ((centre - 1)..(centre + 1)).filter { it >= 0 && valid(it) }
        for (p in wanted) {
            recent.remove(p)
            recent.add(p)
        }
        if (wanted.any { !complete(it) }) {
            fill(wanted)
            changed = true
        }
        // The pages just wanted are the newest; the oldest go.
        while (recent.size > keepPages) {
            val old = recent.first()
            recent.remove(old)
            rows.subMap(old * pageSize, old * pageSize + pageSize).clear()
            changed = true
        }
        if (changed) bump()
    }

    /** Loads what [get] found missing. */
    suspend fun ensureWanted() {
        val w = wantedPos
        if (w >= 0) ensure(w)
    }

    private fun shift(from: Int, by: Int) {
        val moved = rows.tailMap(from, true).toList()
        for ((k, _) in moved) rows.remove(k)
        for ((k, v) in moved) rows[k + by] = v
    }

    private fun apply(op: JSONObject) {
        val pos = op.getInt("pos")
        val row = op.optJSONObject("row")?.let { Row.of(it) }
        when (op.getString("op")) {
            "insert" -> {
                shift(pos, 1)
                if (row != null) rows[pos] = row
            }
            "remove" -> {
                rows.remove(pos)
                shift(pos + 1, -1)
            }
            "update" -> if (row != null) rows[pos] = row else rows.remove(pos)
        }
    }

    /** One wait on the view for the window around the last [ensure]d position, and what it says applied. */
    suspend fun waitAndApply(timeoutMs: Long) {
        if (view < 0 || closed) return
        val pos = maxOf(0, lastPage - 1) * pageSize
        val v = view
        val sent = viewVersion
        val answer = try {
            parse(withContext(io) { api.viewWait(v, sent, pos.toLong(), if (countOnly) 0L else (3 * pageSize).toLong(), timeoutMs) })
        } catch (e: ViewException) {
            if (closed) return
            if (!isGone(e)) throw e
            reopen()
            fill(recent.toList())
            bump()
            return
        }
        if (closed) return
        val reset = answer.optJSONObject("reset")
        if (reset != null) {
            rows.clear()
            viewVersion = reset.getLong("version")
            total = reset.getInt("total")
            store(reset)
            val start = reset.getInt("start")
            val n = reset.getJSONArray("rows").length()
            recent.clear()
            for (p in start / pageSize..(start + n - 1).coerceAtLeast(start) / pageSize) if (complete(p)) recent.add(p)
            bump()
            return
        }
        val newVersion = answer.getLong("version")
        // A load moved the rows to another version while this waited: these ops are of the one before.
        if (viewVersion != sent || newVersion == viewVersion) return
        val ops = answer.getJSONArray("ops")
        for (i in 0 until ops.length()) apply(ops.getJSONObject(i))
        viewVersion = newVersion
        total = answer.getInt("total")
        // Rows beyond the end are gone; rows that slid in without an op are read again.
        rows.tailMap(total, true).clear()
        fill(recent.toList())
        bump()
    }

    fun close() {
        closed = true
        if (view >= 0) api.viewClose(view)
        view = -1
        rows.clear()
        recent.clear()
    }

    /** As [close], from Main: the state at once, the blocking call on [io]. */
    suspend fun release() {
        closed = true
        val v = view
        view = -1
        rows.clear()
        recent.clear()
        if (v >= 0) withContext(io) { api.viewClose(v) }
    }
}

/** A group of a group view: its value, how many records it holds, the first of them. */
data class Group(val value: String, val count: Int, val first: Row) {
    companion object {
        fun of(j: JSONObject) = Group(j.getString("value"), j.getInt("count"), Row.of(j.getJSONObject("first")))
    }
}

/**
 * A group view of vorkd. Up to [wholeLimit] groups it is held whole (series,
 * albums: usually some hundreds); above that, as [RowSource] holds rows,
 * only the pages around where the screen is ([ensure]), [keepPages] of them
 * at most. The daemon tells what changes. Threading as [RowSource]: suspend
 * functions from Main, the blocking calls on [io].
 */
class GroupSource(
    val libraries: List<String>,
    val spec: JSONObject,
    private val api: ViewApi = CoreViewApi,
    private val io: CoroutineDispatcher = Dispatchers.IO,
    val pageSize: Int = 500,
    val wholeLimit: Int = 2000,
    val keepPages: Int = 8,
) {
    /** The groups held, in order: all of them when the view is held whole. */
    var groups: List<Group> by androidx.compose.runtime.mutableStateOf(emptyList())
        private set

    /** How many groups the view has. */
    var total by mutableIntStateOf(0)
        private set

    var version by mutableIntStateOf(0)
        private set

    /** Whether every group is held (at most [wholeLimit] when opened). */
    var whole = true
        private set

    private var view = -1L
    private var viewVersion = 0L
    private val held = TreeMap<Int, Group>()
    private val recent = LinkedHashSet<Int>()
    private var lastPage = 0
    private val libs get() = JSONArray(libraries).toString()

    /** Let go ([release]): it never opens again, and its waits end. */
    var closed = false
        private set

    /** A position [get] found missing, for the loader to [ensure]. */
    @Volatile
    var wantedPos: Int = -1
        private set

    private fun publish() {
        groups = held.values.toList()
        version += 1
    }

    /** The group at [pos] if held; else null, and its page is wanted. */
    fun get(pos: Int): Group? {
        val g = held[pos]
        if (g == null && pos in 0 until total) wantedPos = pos
        return g
    }

    /** The group at [pos] if held, without asking for its page. */
    fun peek(pos: Int): Group? = held[pos]

    /** The groups held, by position. */
    fun heldAt(): List<Pair<Int, Group>> = held.entries.map { it.key to it.value }

    /** The held group of [value], if any. */
    fun find(value: String): Group? = held.values.firstOrNull { it.value == value }

    /** How many pages hold groups now. */
    fun heldPages(): Int = held.keys.map { it / pageSize }.toSet().size

    private fun store(j: JSONObject) {
        val start = j.getInt("start")
        val a = j.getJSONArray("groups")
        for (i in 0 until a.length()) held[start + i] = Group.of(a.getJSONObject(i))
    }

    private suspend fun openView(): JSONObject {
        if (closed) throw ViewException("closed")
        val libs = libs
        val spec = spec.toString()
        return parse(withContext(io) { api.groupOpen(libs, spec, 0, pageSize.toLong()) })
    }

    /** Opens the view; reads all its groups (all of one version) if they are few, else its first page. */
    private suspend fun openAndRead() {
        var first = openView()
        repeat(6) {
            view = first.getLong("view")
            val ver = first.getLong("version")
            val n = first.getInt("total")
            held.clear()
            store(first)
            if (n > wholeLimit) {
                whole = false
                viewVersion = ver
                total = n
                recent.add(0)
                return
            }
            whole = true
            var same = true
            while (held.size < n && same) {
                val v = view
                val at = held.size.toLong()
                val j = try {
                    parse(withContext(io) { api.groupRead(v, at, pageSize.toLong()) })
                } catch (e: ViewException) {
                    if (!isGone(e)) throw e
                    // The view went: begin again with a new one.
                    first = openView()
                    same = false
                    null
                }
                if (j == null) break
                if (j.getLong("version") != ver || j.getJSONArray("groups").length() == 0) {
                    // It changed while reading (or ended short): begin again at the newer version.
                    val v2 = view
                    first = parse(withContext(io) { api.groupRead(v2, 0, pageSize.toLong()) })
                    same = false
                } else {
                    store(j)
                }
            }
            if (same) {
                viewVersion = ver
                total = n
                return
            }
        }
        throw ViewException("the group view kept changing")
    }

    suspend fun open() {
        openAndRead()
        publish()
    }

    private fun valid(page: Int) = page == 0 || page * pageSize < total

    private fun complete(page: Int): Boolean {
        val from = page * pageSize
        val to = minOf(total, from + pageSize)
        return (from until to).all { held.containsKey(it) }
    }

    /** Reads [page]; if the daemon forgot the view, opens it anew and reads again. */
    private suspend fun loadPage(page: Int) {
        suspend fun once(): JSONObject {
            val v = view
            return parse(withContext(io) { api.groupRead(v, (page * pageSize).toLong(), pageSize.toLong()) })
        }
        val j = try {
            once()
        } catch (e: ViewException) {
            if (!isGone(e)) throw e
            openAndRead()
            if (whole) return
            once()
        }
        val ver = j.getLong("version")
        if (ver < viewVersion) return
        if (ver > viewVersion) {
            held.clear()
            viewVersion = ver
        }
        total = j.getInt("total")
        store(j)
    }

    private suspend fun fill(pages: List<Int>) {
        repeat(6) {
            if (closed || whole) return
            val missing = pages.filter { valid(it) && !complete(it) }
            if (missing.isEmpty()) return
            for (p in missing) if (valid(p) && !complete(p)) loadPage(p)
        }
    }

    /** Windowed: makes the page of [pos] and its neighbours held, and lets the least recent pages go. Whole: nothing to do. */
    suspend fun ensure(pos: Int) {
        if (closed) return
        if (view < 0) open()
        wantedPos = -1
        if (whole) return
        val centre = pos.coerceAtLeast(0) / pageSize
        lastPage = centre
        var changed = false
        val wanted = ((centre - 1)..(centre + 1)).filter { it >= 0 && valid(it) }
        for (p in wanted) {
            recent.remove(p)
            recent.add(p)
        }
        if (wanted.any { !complete(it) }) {
            fill(wanted)
            changed = true
        }
        while (recent.size > keepPages) {
            val old = recent.first()
            recent.remove(old)
            held.subMap(old * pageSize, old * pageSize + pageSize).clear()
            changed = true
        }
        if (changed) publish()
    }

    /** Loads what [get] found missing. */
    suspend fun ensureWanted() {
        val w = wantedPos
        if (w >= 0) ensure(w)
    }

    private fun shift(from: Int, by: Int) {
        val moved = held.tailMap(from, true).toList()
        for ((k, _) in moved) held.remove(k)
        for ((k, v) in moved) held[k + by] = v
    }

    /** Applies the ops; false when one can't be told (an upsert where no group is held, above held ones). */
    private fun apply(ops: JSONArray): Boolean {
        for (i in 0 until ops.length()) {
            val op = ops.getJSONObject(i)
            val pos = op.getInt("pos")
            when (op.getString("op")) {
                "upsert" -> {
                    val g = Group.of(op.getJSONObject("group"))
                    val here = held[pos]
                    when {
                        here != null && here.value == g.value -> held[pos] = g
                        here != null || whole -> {
                            shift(pos, 1)
                            held[pos] = g
                        }
                        // Not held: a replace or an insert. Nothing held after it: no matter.
                        held.isEmpty() || held.lastKey() < pos -> {}
                        else -> return false
                    }
                }
                "remove" -> {
                    held.remove(pos)
                    shift(pos + 1, -1)
                }
            }
        }
        return true
    }

    suspend fun waitAndApply(timeoutMs: Long) {
        if (view < 0 || closed) return
        val v = view
        val sent = viewVersion
        val from = if (whole) 0L else (maxOf(0, lastPage - 1) * pageSize).toLong()
        val answer = try {
            parse(withContext(io) { api.groupWait(v, sent, from, 3L * pageSize, timeoutMs) })
        } catch (e: ViewException) {
            if (closed) return
            if (!isGone(e)) throw e
            reopen()
            return
        }
        if (closed) return
        val reset = answer.optJSONObject("reset")
        if (reset != null) {
            if (whole && reset.getInt("total") > reset.getJSONArray("groups").length()) {
                reopen()
                return
            }
            held.clear()
            viewVersion = reset.getLong("version")
            total = reset.getInt("total")
            store(reset)
            fill(recent.toList())
            publish()
            return
        }
        val newVersion = answer.getLong("version")
        if (viewVersion != sent || newVersion == viewVersion) return
        val known = apply(answer.getJSONArray("ops"))
        viewVersion = newVersion
        total = answer.getInt("total")
        if (!known) held.clear()
        held.tailMap(total, true).clear()
        fill(recent.toList())
        publish()
    }

    /** Opens anew (the daemon forgot the view), letting the old one go. */
    private suspend fun reopen() {
        val old = view
        view = -1
        if (old >= 0) withContext(io) { runCatching { api.groupClose(old) } }
        val pages = recent.toList()
        openAndRead()
        if (!whole) {
            recent.addAll(pages)
            fill(pages)
        }
        publish()
    }

    fun close() {
        closed = true
        if (view >= 0) api.groupClose(view)
        view = -1
        held.clear()
    }

    /** As [close], from Main: the blocking call on [io]. */
    suspend fun release() {
        closed = true
        val v = view
        view = -1
        held.clear()
        if (v >= 0) withContext(io) { api.groupClose(v) }
    }
}
