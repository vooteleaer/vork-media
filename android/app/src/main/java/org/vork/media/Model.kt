package org.vork.media

import android.content.Context
import android.net.Uri
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import org.json.JSONArray
import org.json.JSONObject

/** A file in a library: where to read it. */
data class MediaFile(val ns: String, val cap: String, val size: Long, val container: String, val mime: String?, val path: String) {
    fun uri(): Uri = Uri.Builder().scheme(SCHEME).authority("file").appendQueryParameter("ns", ns).appendQueryParameter("cap", cap).build()

    companion object {
        const val SCHEME = "vork"
    }
}

/** The app, for its texts in the device's language (set by [Media.start]). */
lateinit var appContext: Context

/** Text `id` in the device's language (English where there's no translation). */
fun tr(id: Int, vararg args: Any): String = appContext.getString(id, *args)

/** A subtitle file beside a video. */
data class Sub(val file: MediaFile, val format: String, val language: String?, val forced: Boolean, val hearingImpaired: Boolean) {
    val label: String
        get() = listOfNotNull(language?.let { java.util.Locale(it).displayLanguage.ifEmpty { it } } ?: tr(R.string.subtitles), tr(R.string.forced).takeIf { forced }, "SDH".takeIf { hearingImpaired }).joinToString(" · ")
}

/** A picture: its small block and its whole content. */
data class Img(val ns: String, val thumb: String, val full: String)

enum class Kind { MOVIES, SHOWS, MUSIC, BOOKS, VIDEOS, MOVIE, SERIES, SEASON, EPISODE, ARTIST, ALBUM, TRACK, BOOK, VIDEO;

    val playable: Boolean get() = this == MOVIE || this == EPISODE || this == TRACK || this == BOOK || this == VIDEO
    val video: Boolean get() = this == MOVIE || this == EPISODE || this == VIDEO
    /** Shown as a tall poster (else square, as a cover). */
    val tall: Boolean get() = this == MOVIE || this == SERIES || this == SEASON || this == EPISODE
    /** Its own picture is a frame of it: wide. */
    val wide: Boolean get() = this == EPISODE || this == VIDEO

    companion object {
        fun of(s: String): Kind = when (s) {
            "movies" -> MOVIES
            "shows" -> SHOWS
            "music" -> MUSIC
            "books" -> BOOKS
            "homevideos" -> VIDEOS
            "video" -> VIDEO
            "movie" -> MOVIE
            "series" -> SERIES
            "season" -> SEASON
            "episode" -> EPISODE
            "artist" -> ARTIST
            "album" -> ALBUM
            "track" -> TRACK
            else -> BOOK
        }
    }
}

/** Something in the catalog: a view, a film, a series, a season, an episode, an artist, an album, a track, a book. */
data class Item(
    val id: String,
    val kind: Kind,
    val name: String,
    val sort: String,
    val parent: String?,
    val year: Int?,
    val index: Int?,
    val parentIndex: Int?,
    val seriesId: String?,
    val seriesName: String?,
    val seasonName: String?,
    val albumName: String?,
    val artistName: String?,
    val durationMs: Long?,
    val file: MediaFile?,
    val subtitles: List<Sub>,
    val image: Img?,
    val backdrop: Img?,
    /** What a catalogue (TMDB) says about it. */
    val overview: String? = null,
    /** How sure its catalogue match is; null when unmatched. */
    val match: Double? = null,
    /** A track in a whole-album file: its start and end there in ms (end null: to the file's end). */
    val clipStartMs: Long? = null,
    val clipEndMs: Long? = null,
) {
    /** A match a person may want to check (vork-classify's sure is 0.9). */
    val possibleMatch: Boolean get() = match != null && match < 0.9

    /** A line under its name. */
    val subtitle: String
        get() = when (kind) {
            Kind.EPISODE -> listOfNotNull(seriesName, "S%02dE%02d".format(parentIndex ?: 0, index ?: 0)).joinToString(" · ")
            Kind.TRACK -> listOfNotNull(artistName, albumName).joinToString(" · ")
            Kind.ALBUM, Kind.BOOK -> listOfNotNull(artistName, year?.toString()).joinToString(" · ")
            else -> listOfNotNull(year?.toString(), durationMs?.let { duration(it / 1000) }).joinToString(" · ")
        }

    companion object {
        private fun JSONObject.str(k: String): String? = if (isNull(k) || !has(k)) null else optString(k).ifEmpty { null }
        private fun JSONObject.int(k: String): Int? = if (isNull(k) || !has(k)) null else optInt(k)
        private fun JSONObject.long(k: String): Long? = if (isNull(k) || !has(k)) null else optLong(k)
        private fun JSONObject.img(k: String): Img? = optJSONObject(k)?.let { Img(it.getString("ns"), it.getString("thumb"), it.getString("full")) }

        fun of(j: JSONObject): Item {
            val f = j.optJSONObject("file")
            val subs = j.optJSONArray("subtitles") ?: JSONArray()
            return Item(
                id = j.getString("id"),
                kind = Kind.of(j.getString("kind")),
                name = j.optString("name"),
                sort = j.optString("sort"),
                parent = j.str("parent"),
                year = j.int("year"),
                index = j.int("index"),
                parentIndex = j.int("parentIndex"),
                seriesId = j.optJSONObject("series")?.str("id"),
                seriesName = j.optJSONObject("series")?.str("name"),
                seasonName = j.optJSONObject("season")?.str("name"),
                albumName = j.optJSONObject("album")?.str("name"),
                artistName = j.optJSONObject("artist")?.str("name"),
                durationMs = j.long("durationMs"),
                file = f?.let { MediaFile(it.getString("ns"), it.getString("cap"), it.optLong("size"), it.optString("container"), it.str("mime"), it.optString("path")) },
                subtitles = (0 until subs.length()).map { subs.getJSONObject(it) }.map {
                    Sub(MediaFile(it.getString("ns"), it.getString("cap"), 0, it.optString("format"), null, ""), it.optString("format"), it.str("language"), it.optBoolean("forced"), it.optBoolean("hi"))
                },
                image = j.img("image"),
                backdrop = j.img("backdrop"),
                overview = j.str("overview"),
                match = if (j.isNull("match") || !j.has("match")) null else j.optDouble("match"),
                clipStartMs = j.optJSONObject("clip")?.long("start"),
                clipEndMs = j.optJSONObject("clip")?.long("end"),
            )
        }
    }
}

/** How far an item was played (vork-media-core's play record). */
data class Play(
    val ns: String,
    val record: String?,
    val item: String,
    val positionMs: Long,
    val durationMs: Long,
    val played: Boolean,
    val atMs: Long,
) {
    /** Where to continue from: somewhere past the start and not finished. */
    val resumable: Boolean get() = !played && positionMs >= 30_000 && (durationMs <= 0 || positionMs < durationMs - 30_000)
    val progress: Float get() = if (durationMs > 0) (positionMs.toFloat() / durationMs).coerceIn(0f, 1f) else 0f

    fun json(): JSONObject = JSONObject().put("ns", ns).put("record", record ?: JSONObject.NULL).put("item", item)
        .put("positionMs", positionMs).put("durationMs", durationMs).put("played", played).put("atMs", atMs)

    companion object {
        fun of(j: JSONObject) = Play(
            ns = j.optString("ns"),
            record = if (j.isNull("record")) null else j.optString("record").ifEmpty { null },
            item = j.getString("item"),
            positionMs = j.optLong("positionMs"),
            durationMs = j.optLong("durationMs"),
            played = j.optBoolean("played"),
            atMs = j.optLong("atMs"),
        )
    }
}

/** A library this app may use. */
data class Lib(val name: String, val writable: Boolean)

/**
 * The app's state, one for the process: the libraries, their catalog, what
 * was played (kept on this device at once, written to vØrk storage when
 * playing pauses or stops), and the downloads.
 */
object Media {
    private lateinit var context: Context
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)

    var libraries by mutableStateOf<List<Lib>>(emptyList())
    var items by mutableStateOf<Map<String, Item>>(emptyMap())
    var children by mutableStateOf<Map<String, List<Item>>>(emptyMap())
    var views by mutableStateOf<List<Item>>(emptyList())
    var loading by mutableStateOf(false)
    var loaded by mutableStateOf(false)
    var error by mutableStateOf("")
    /** By item ID. */
    val plays = mutableStateMapOf<String, Play>()
    private var counts = JSONObject()
    private val syncing = Mutex()

    fun start(context: Context) {
        appContext = context.applicationContext
        this.context = context.applicationContext
        loadLocalPlays()
        Downloads.start(context)
    }

    private fun prefs() = context.getSharedPreferences("media", Context.MODE_PRIVATE)

    /** Where plays are written in vØrk storage: a library the user chose, or null for this device only. */
    /** The subtitle language last picked in the player ("" for none), else the device's. */
    var subtitleLanguage: String?
        get() = prefs().getString("subtitleLanguage", null)
        set(v) {
            prefs().edit().putString("subtitleLanguage", v?.let { if (it.isEmpty()) it else language(it) }).apply()
        }

    /** A language code as two letters where there are such (`est` → `et`), so one language is one choice. */
    fun language(code: String): String {
        val c = code.lowercase().substringBefore('-').substringBefore('_')
        if (c.length != 3) return c
        return twoLetter.getOrPut(c) {
            java.util.Locale.getISOLanguages().firstOrNull { runCatching { java.util.Locale(it).isO3Language == c }.getOrDefault(false) } ?: c
        }
    }
    private val twoLetter = HashMap<String, String>()

    var stateLibrary: String?
        get() = prefs().getString("stateLibrary", null)
        set(v) {
            prefs().edit().putString("stateLibrary", v).apply()
        }

    fun item(id: String?): Item? = id?.let { items[it] }

    fun childrenOf(id: String): List<Item> = children[id].orEmpty()

    fun view(kind: Kind): Item? = views.find { it.kind == kind }

    /** Every item of `kind` below the view of `view`. */
    fun all(view: Kind, kind: Kind): List<Item> = items.values.filter { it.kind == kind && under(it, view) }.sortedBy { it.sort }

    private fun under(it: Item, view: Kind): Boolean {
        var p = it.parent
        while (p != null) {
            val i = items[p] ?: return false
            if (i.kind == view) return true
            p = i.parent
        }
        return false
    }

    /** Reads the libraries, their catalog and their plays. */
    /** Asked to read again while reading: done once that ends. */
    private var again = false

    /** After the app was let in to other libraries: read them, on new connections. */
    fun reload() {
        scope.launch {
            core { Core.reconnect() }
            load()
        }
    }

    /** Reads the libraries again, in the app's own time (not a screen's: leaving it doesn't stop this). */
    fun refresh() {
        scope.launch { load() }
    }

    suspend fun load() {
        if (loading) {
            again = true
            return
        }
        loading = true
        try {
            do {
                again = false
                loadOnce()
            } while (again)
        } finally {
            loading = false
        }
    }

    private suspend fun loadOnce() {
        try {
            val answer = core { Core.libraries() }
            if (answer.trimStart().startsWith("{")) {
                error = JSONObject(answer).optString("error")
                return
            }
            val a = JSONArray(answer)
            libraries = (0 until a.length()).map { a.getJSONObject(it) }.map { Lib(it.getString("name"), it.optBoolean("writable")) }
            val names = JSONArray(libraries.map { it.name }).toString()
            val cat = JSONObject(core { Core.catalog(names) })
            val list = cat.getJSONArray("items")
            val read = HashMap<String, Item>(list.length())
            for (i in 0 until list.length()) {
                val it = Item.of(list.getJSONObject(i))
                read[it.id] = it
            }
            val kids = read.values.filter { it.parent != null }.groupBy { it.parent!! }.mapValues { (_, l) -> l.sortedWith(order) }
            items = read
            children = kids
            val v = cat.getJSONArray("views")
            views = (0 until v.length()).mapNotNull { read[v.getString(it)] }
            val errors = cat.optJSONObject("errors")
            error = errors?.keys()?.asSequence()?.joinToString("; ") { "$it: ${errors.getString(it)}" } ?: ""
            counts = JSONObject(core { Core.changeCounts(names) })
            syncPlays()
            loaded = true
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (e: Exception) {
            // An answer that couldn't be read: said, and read again at the next change.
            error = e.message ?: e.toString()
        }
    }

    private val order = compareBy<Item>({ it.parentIndex ?: 0 }, { it.index ?: Int.MAX_VALUE }, { it.sort })

    /** Reads again whenever a library changes, here or on another device. */
    suspend fun watch() {
        var known = JSONObject()
        while (true) {
            if (libraries.isEmpty()) {
                delay(5_000)
                continue
            }
            val w = JSONObject()
            for (l in libraries) {
                if (known.has(l.name)) w.put(l.name, known.getLong(l.name)) else if (counts.has(l.name)) w.put(l.name, counts.getLong(l.name))
            }
            val r = JSONObject(core { Core.waitChange(w.toString(), 60_000) })
            known = r.optJSONObject("known") ?: JSONObject()
            if (r.optBoolean("changed")) load()
        }
    }

    // --- Plays ---

    private fun loadLocalPlays() {
        val saved = prefs().getString("plays", null) ?: return
        runCatching {
            val o = JSONObject(saved)
            for (k in o.keys()) plays[k] = Play.of(o.getJSONObject(k))
        }
    }

    private fun saveLocalPlays() {
        val o = JSONObject()
        for ((k, p) in plays) o.put(k, p.json())
        prefs().edit().putString("plays", o.toString()).apply()
    }

    /** Reads the plays in the state library; each item's latest (here or there) wins. */
    suspend fun syncPlays() = syncing.withLock {
        val ns = stateLibrary ?: return@withLock
        val answer = core { Core.plays(ns) }
        if (answer.trimStart().startsWith("{")) return@withLock
        val a = JSONArray(answer)
        val newer = mutableListOf<Play>()
        for (i in 0 until a.length()) {
            val there = Play.of(a.getJSONObject(i))
            val here = plays[there.item]
            if (here == null || there.atMs >= here.atMs) plays[there.item] = there
            else if (here.record == null || here.ns != ns) newer.add(here.copy(ns = ns, record = there.record))
        }
        // What was played here and isn't there yet.
        val seen = (0 until a.length()).map { a.getJSONObject(it).getString("item") }.toSet()
        newer += plays.values.filter { it.item !in seen && (it.ns != ns || it.record == null) }.map { it.copy(ns = ns, record = null) }
        saveLocalPlays()
        for (p in newer) write(p)
    }

    /**
     * Notes how far `item` was played: at once on this device; to vØrk
     * storage too when `flush` (playing paused, stopped or ended).
     */
    fun played(item: Item, positionMs: Long, durationMs: Long, ended: Boolean, flush: Boolean) {
        // A song is heard again from its start: keeping where each stopped would only fill the library's history.
        if (item.kind == Kind.TRACK) return
        val had = plays[item.id]
        val dur = if (durationMs > 0) durationMs else item.durationMs ?: 0
        val finished = ended || (dur > 0 && positionMs >= dur * 0.92) || (item.kind.video && dur > 0 && positionMs >= dur - 120_000 && dur > 600_000)
        val p = Play(
            ns = stateLibrary ?: had?.ns ?: "",
            record = had?.record?.takeIf { had.ns == stateLibrary },
            item = item.id,
            positionMs = if (finished) 0 else positionMs,
            durationMs = dur,
            played = finished,
            atMs = System.currentTimeMillis(),
        )
        plays[item.id] = p
        saveLocalPlays()
        if (flush && stateLibrary != null) scope.launch { syncing.withLock { write(p) } }
    }

    /** Marks an item (and, for a series or season, everything in it) played or not. */
    fun markPlayed(item: Item, on: Boolean) {
        val targets = if (item.kind.playable) listOf(item) else descendants(item.id).filter { it.kind.playable }
        for (t in targets) {
            val had = plays[t.id]
            val p = Play(stateLibrary ?: "", had?.record?.takeIf { had.ns == stateLibrary }, t.id, 0, t.durationMs ?: had?.durationMs ?: 0, on, System.currentTimeMillis())
            plays[t.id] = p
            if (stateLibrary != null) scope.launch { syncing.withLock { write(p) } }
        }
        saveLocalPlays()
    }

    private suspend fun write(p: Play) {
        if (p.ns.isEmpty()) return
        val r = core { Core.setPlay(p.json().toString()) }
        if (!r.startsWith("error: ") && r.isNotEmpty()) {
            val now = plays[p.item]
            if (now != null && now.atMs == p.atMs) plays[p.item] = now.copy(record = r, ns = p.ns)
            saveLocalPlays()
        }
    }

    fun descendants(id: String): List<Item> {
        val out = mutableListOf<Item>()
        val stack = ArrayDeque(listOf(id))
        while (stack.isNotEmpty()) for (c in childrenOf(stack.removeLast())) {
            out.add(c)
            stack.add(c.id)
        }
        return out
    }

    /** Started and not finished, latest first. */
    fun continuing(): List<Item> = plays.values.filter { it.resumable }.sortedByDescending { it.atMs }.mapNotNull { items[it.item] }

    /** For each series watched lately: its first episode not played after the last one played. */
    fun nextUp(): List<Item> {
        val bySeries = plays.values.filter { it.played }.mapNotNull { p -> items[p.item]?.takeIf { it.kind == Kind.EPISODE }?.let { it to p } }
            .groupBy { it.first.seriesId }
        val out = mutableListOf<Pair<Item, Long>>()
        for ((series, list) in bySeries) {
            if (series == null) continue
            val episodes = episodesOf(series)
            val last = list.maxByOrNull { it.second.atMs } ?: continue
            val at = episodes.indexOfFirst { it.id == last.first.id }
            val next = episodes.drop(at + 1).firstOrNull { plays[it.id]?.played != true } ?: continue
            if (plays[next.id]?.resumable == true) continue
            out.add(next to last.second.atMs)
        }
        return out.sortedByDescending { it.second }.map { it.first }
    }

    /** A series' episodes in order, seasons first to last (specials last). */
    fun episodesOf(series: String): List<Item> = childrenOf(series).sortedBy { if ((it.index ?: 0) == 0) Int.MAX_VALUE else it.index!! }
        .flatMap { childrenOf(it.id) }

    /** What plays after `item`: the rest of its season or album, the next season's episodes. */
    fun following(item: Item): List<Item> = when (item.kind) {
        Kind.EPISODE -> item.seriesId?.let { s -> episodesOf(s).dropWhile { it.id != item.id }.drop(1) }.orEmpty()
        Kind.TRACK -> item.parent?.let { p -> childrenOf(p).dropWhile { it.id != item.id }.drop(1) }.orEmpty()
        else -> emptyList()
    }

    /** Where to start `item`: where it was left, unless it was finished. */
    fun startAt(item: Item): Long = plays[item.id]?.takeIf { it.resumable }?.positionMs ?: 0
}

fun duration(seconds: Long): String {
    val h = seconds / 3600
    val m = seconds / 60 % 60
    val s = seconds % 60
    return if (h > 0) "%d:%02d:%02d".format(h, m, s) else "%d:%02d".format(m, s)
}
