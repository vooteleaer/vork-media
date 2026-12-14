package org.vork.media

import android.content.Context
import android.net.Uri
import android.os.SystemClock
import android.util.Log
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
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

/** Something shown: a view, a film, a series, a season, an episode, an artist, an album, a track, a book. */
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
    /** A series', album's, artist's or book's group value in its group view (`media.series|file.series`, `audio.albumkey`, `sort.artist`, `file.title`). */
    val group: String? = null,
    /** A group's representative file (a series' first episode, an album's first track): where its folder is. */
    val rep: MediaFile? = null,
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

/** The rows of Home and the "All" screens, each a view of vorkd (ADR-0041). */
enum class Shelf { FILMS, SERIES, VIDEOS, ALBUMS, ARTISTS, BOOKS }

/**
 * The item a view's row is (the core's own reading of its record), null for
 * a row without one. A film shows a poster vork-classify fetched; without
 * one its folder's is looked for ([Pictures]) before its own frame.
 */
fun itemOf(r: Row): Item? {
    val it = r.item?.let { runCatching { Item.of(it) }.getOrNull() } ?: return null
    return if (it.kind == Kind.MOVIE && blockImg(r, "poster") == null) it.copy(image = null) else it
}

/** The picture a row's `block:<role>` names (a poster or cover vork-classify fetched). */
fun blockImg(r: Row, role: String): Img? {
    val i = r.int("block:$role")?.toInt() ?: return null
    if (i <= 0) return null
    val cap = r.blocks.getOrNull(i) ?: return null
    return Img(r.library, cap, cap)
}

/** A row's file (where its folder is), without a name of its own. */
private fun fileOf(r: Row): MediaFile? {
    val cap = r.blocks.firstOrNull() ?: return null
    val path = r.text("path").orEmpty()
    return MediaFile(r.library, cap, r.int("size") ?: 0, path.substringAfterLast('.', "").lowercase(), r.text("mime"), path)
}

/** A series, album, artist or audiobook: a group of its group view, as a card shows it (its first row stands for it). */
fun groupItem(shelf: Shelf, g: Group): Item {
    val r = g.first
    val (prefix, kind) = when (shelf) {
        Shelf.SERIES -> "series" to Kind.SERIES
        Shelf.ALBUMS -> "album" to Kind.ALBUM
        Shelf.ARTISTS -> "artist" to Kind.ARTIST
        Shelf.BOOKS -> "book" to Kind.BOOK
        Shelf.FILMS -> "film" to Kind.MOVIE
        Shelf.VIDEOS -> "video" to Kind.VIDEO
    }
    val name = when (shelf) {
        Shelf.ALBUMS -> r.text("file.album") ?: g.value
        Shelf.ARTISTS -> r.text("file.artist") ?: g.value
        else -> g.value
    }
    val image = when (shelf) {
        Shelf.SERIES -> blockImg(r, "poster")
        Shelf.ALBUMS -> blockImg(r, "cover")
        Shelf.ARTISTS -> blockImg(r, "artist") ?: blockImg(r, "cover")
        else -> blockImg(r, "cover") ?: blockImg(r, "poster")
    }
    return Item(
        id = "$prefix:${g.value}",
        kind = kind,
        name = name,
        sort = g.value.lowercase(),
        parent = null,
        year = if (shelf == Shelf.ALBUMS) r.int("file.year")?.toInt()?.takeIf { it > 0 } else null,
        index = null,
        parentIndex = null,
        seriesId = null,
        seriesName = null,
        seasonName = null,
        albumName = null,
        artistName = if (shelf == Shelf.ALBUMS || shelf == Shelf.BOOKS) r.text("file.artist") else null,
        durationMs = null,
        file = null,
        subtitles = emptyList(),
        image = image,
        backdrop = null,
        group = g.value,
        rep = fileOf(r),
    )
}

/** A series by its name (its group value), as an episode's screen opens it. */
fun seriesItem(name: String): Item = Item(
    id = "series:$name", kind = Kind.SERIES, name = name, sort = name.lowercase(), parent = null, year = null, index = null, parentIndex = null,
    seriesId = null, seriesName = null, seasonName = null, albumName = null, artistName = null, durationMs = null, file = null,
    subtitles = emptyList(), image = null, backdrop = null, group = name,
)

/** The album a song row is on (a search finds songs; its card opens the album), null without `audio.albumkey`. */
fun albumOf(r: Row): Item? = r.text("audio.albumkey")?.let { groupItem(Shelf.ALBUMS, Group(it, 0, r)) }

/** Continue watching: the newest plays started and not finished, at most [n]. */
fun continuing(plays: Collection<Play>, n: Int = 20): List<Play> = plays.filter { it.resumable }.sortedByDescending { it.atMs }.take(n)

/** What Next up is asked from: the newest plays played to their end, at most [n] (the core reads each one's record). */
fun nextUpBasis(plays: Collection<Play>, n: Int = 50): List<Play> = plays.filter { it.played }.sortedByDescending { it.atMs }.take(n)

/** Of the core's Next up, those to show: not played to their end (here or on another device), not started (Continue watching has those). */
fun nextUpShown(items: List<Item>, plays: Map<String, Play>): List<Item> =
    items.filter { plays[it.id]?.played != true && plays[it.id]?.resumable != true }

/** A library's media files sorted (with derived keys), and those not yet. */
data class Count(val sorted: Int, val notSorted: Int)

/** From a library's count views: its files with `file.kind`, and all its video and audio files. */
fun countOf(sorted: Int, media: Int) = Count(sorted, (media - sorted).coerceAtLeast(0))

/**
 * Keys for a list's rows by position: each row's own (`library|id`), so a
 * row keeps its key, and the focus on it, when rows are put in before it; a
 * key seen already (the same record twice, between two ops) gets its place.
 */
fun stableKeys(held: List<Pair<Int, String>>): Map<Int, String> {
    val seen = HashSet<String>()
    val out = HashMap<Int, String>(held.size)
    for ((pos, k) in held.sortedBy { it.first }) out[pos] = if (seen.add(k)) k else "#$pos"
    return out
}

/**
 * Where the remote goes when Home shows: the row and place of the card
 * [focusOn] (opened last) if a row still has it, else the first card; null
 * without cards. [rows] are the rows' item IDs.
 */
fun focusTarget(rows: List<List<String>>, focusOn: String?): Pair<Int, Int>? {
    if (rows.none { it.isNotEmpty() }) return null
    rows.forEachIndexed { r, ids -> ids.indexOf(focusOn).takeIf { focusOn != null && it >= 0 }?.let { return r to it } }
    return rows.indexOfFirst { it.isNotEmpty() } to 0
}

/**
 * Where a screen's lists were ([make] makes one list's state): held while
 * another screen shows, made anew at a new [generation][at] (the views
 * opened anew: what was there may be gone).
 */
class Lists<S>(private val make: () -> S) {
    private var generation = -1
    var column: S = make()
        private set
    private val rows = HashMap<String, S>()

    /** At generation [g]: the states it had, or new ones if it's another. */
    fun at(g: Int): Lists<S> {
        if (g != generation) {
            generation = g
            column = make()
            rows.clear()
        }
        return this
    }

    fun row(title: String): S = rows.getOrPut(title) { make() }
}

/** The folder of a series an episode at [path] is in: the one above its season's (`Season 1`, `Specials`, `S02`), else its own. */
fun seriesFolder(path: String): String {
    val own = path.substringBeforeLast('/', "")
    val name = own.substringAfterLast('/').lowercase()
    val season = name.startsWith("season") || name.startsWith("specials") || (name.length > 1 && name[0] == 's' && name.drop(1).all { it.isDigit() })
    return if (season) own.substringBeforeLast('/', "") else own
}

/** The time from the activity's start to the first Home row shown, logged once (ADR-0041's 2 s). */
object Startup {
    var created = 0L
    private var logged = false

    fun firstRows() {
        if (logged || created == 0L) return
        logged = true
        Log.i("vork-media", "vork-media: first rows in ${SystemClock.elapsedRealtime() - created} ms")
    }
}

/**
 * The app's state, one for the process: the libraries, vorkd's live views of
 * them that Home and the lists show (ADR-0041: only the rows on screen are
 * read, the views tell what changes; nothing reads a whole library), what was
 * played (kept on this device at once, written to vØrk storage when playing
 * pauses or stops), and the items seen, for the screens that open them.
 *
 * Threading: everything here is called on Main; blocking calls run on IO.
 */
object Media {
    private lateinit var context: Context
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)

    var libraries by mutableStateOf<List<Lib>>(emptyList())
    /** The libraries have been read (vØrk storage answers). */
    var loaded by mutableStateOf(false)
    var error by mutableStateOf("")
    /** By item ID. */
    val plays = mutableStateMapOf<String, Play>()
    private val syncing = Mutex()
    private val loading = Mutex()

    /** The card opened last: the remote is put back on it when Home shows again. */
    var focusOn by mutableStateOf<String?>(null)

    /** Every item a screen showed, by ID: what a details screen, the player and downloads open. */
    private val known = HashMap<String, Item>()
    /** Item IDs no library has (a play of a file since deleted): not looked for again until a reload. */
    private val missing = HashSet<String>()

    // The views Home shows; the "All" screens of series, music and books page the same group views.
    var recent by mutableStateOf<RowSource?>(null)
        private set
    var films by mutableStateOf<RowSource?>(null)
        private set
    var videos by mutableStateOf<RowSource?>(null)
        private set
    var series by mutableStateOf<GroupSource?>(null)
        private set
    var albums by mutableStateOf<GroupSource?>(null)
        private set
    var books by mutableStateOf<GroupSource?>(null)
        private set
    /** The play records not played to their end: their changes (here or on another device) read the plays again. */
    private var playsView by mutableStateOf<RowSource?>(null)

    /** A library's count views: its media files with derived keys, and all its video and audio files. */
    private var countViews by mutableStateOf<Map<String, Pair<RowSource, RowSource>>>(emptyMap())
    /** Per library, once counted. */
    val counts: Map<String, Count> by derivedStateOf {
        countViews.filterValues { (a, b) -> a.version > 0 && b.version > 0 }.mapValues { (_, v) -> countOf(v.first.total, v.second.total) }
    }

    /** Continue watching and Next up, as items. */
    var continuing by mutableStateOf<List<Item>>(emptyList())
        private set
    var nextUp by mutableStateOf<List<Item>>(emptyList())
        private set

    /** The views are being opened (Home says nothing's there only after). */
    var opening by mutableStateOf(false)
        private set

    /** Bumped when the views are opened anew. */
    var generation by mutableIntStateOf(0)
        private set

    private val troubles = HashMap<Any, Trouble>()

    fun start(context: Context) {
        appContext = context.applicationContext
        this.context = context.applicationContext
        loadLocalPlays()
        Downloads.start(context)
    }

    private fun prefs() = context.getSharedPreferences("media", Context.MODE_PRIVATE)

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

    /** Where plays are written in vØrk storage: a library the user chose, or null for this device only. */
    var stateLibrary: String?
        get() = prefs().getString("stateLibrary", null)
        set(v) {
            prefs().edit().putString("stateLibrary", v).apply()
        }

    val shown: List<String> get() = libraries.map { it.name }
    private val shownJson: String get() = JSONArray(shown).toString()

    /** An item a screen showed. */
    fun item(id: String?): Item? = id?.let { known[it] }

    /** Notes an item shown, for the screens that open it. */
    fun know(item: Item): Item {
        known[item.id] = item
        return item
    }

    /** The items seen so far (their subtitle languages, for Settings). */
    fun knownItems(): Collection<Item> = known.values

    /** Item [id] of library [ns] with its folder's pictures and subtitles, read now; null if none (or an error, shown). */
    suspend fun fetch(ns: String, id: String): Item? {
        val answer = core { Core.item(ns, id) }
        if (answer.trim() == "null") return null
        val j = JSONObject(answer)
        if (j.has("error")) {
            error = j.optString("error")
            return null
        }
        return know(Item.of(j))
    }

    /** The item a play is of: in the play's library first, else in another shown. */
    private suspend fun itemOfPlay(p: Play): Item? {
        known[p.item]?.let { return it }
        if (p.item in missing) return null
        for (ns in (listOf(p.ns) + shown).distinct().filter { it.isNotEmpty() && it in shown }) {
            val answer = core { Core.item(ns, p.item) }
            if (answer.trim() == "null") continue
            val j = JSONObject(answer)
            if (j.has("error")) return null
            return know(Item.of(j))
        }
        missing.add(p.item)
        return null
    }

    // --- The children of what's seen (Task 4 reads them from views) ---

    fun childrenOf(id: String): List<Item> = known.values.filter { it.parent == id }.sortedWith(order)

    private val order = compareBy<Item>({ it.parentIndex ?: 0 }, { it.index ?: Int.MAX_VALUE }, { it.sort })

    fun descendants(id: String): List<Item> {
        val out = mutableListOf<Item>()
        val stack = ArrayDeque(listOf(id))
        while (stack.isNotEmpty()) for (c in childrenOf(stack.removeLast())) {
            out.add(c)
            stack.add(c.id)
        }
        return out
    }

    /** A series' episodes seen, in order, seasons first to last (specials last). */
    fun episodesOf(series: String): List<Item> = known.values.filter { it.kind == Kind.EPISODE && it.seriesId == series }
        .sortedWith(compareBy<Item>({ if ((it.parentIndex ?: 0) == 0) Int.MAX_VALUE else it.parentIndex!! }, { it.index ?: Int.MAX_VALUE }))

    /** What plays after `item`: the rest of its season or album, the next season's episodes. */
    fun following(item: Item): List<Item> = when (item.kind) {
        Kind.EPISODE -> item.seriesId?.let { s -> episodesOf(s).dropWhile { it.id != item.id }.drop(1) }.orEmpty()
        Kind.TRACK -> item.parent?.let { p -> childrenOf(p).dropWhile { it.id != item.id }.drop(1) }.orEmpty()
        else -> emptyList()
    }

    /** Where to start `item`: where it was left, unless it was finished. */
    fun startAt(item: Item): Long = plays[item.id]?.takeIf { it.resumable }?.positionMs ?: 0

    // --- The views ---

    /** A row view of the libraries shown (an "All" list, a search): [release] it when its screen leaves. */
    fun rows(spec: JSONObject): RowSource = RowSource(shown, spec)

    /** A group view of the libraries shown (an artist's albums): [release] it when its screen leaves. */
    fun groups(spec: JSONObject): GroupSource = GroupSource(shown, spec)

    /** The group view an "All" screen of [shelf] pages (Home's own), null for the row views. */
    fun groupsOf(shelf: Shelf): GroupSource? = when (shelf) {
        Shelf.SERIES -> series
        Shelf.ALBUMS -> albums
        Shelf.BOOKS -> books
        else -> null
    }

    /** The row view spec of [shelf]'s "All" screen. */
    fun specOf(shelf: Shelf): JSONObject? = when (shelf) {
        Shelf.FILMS -> Spec.films()
        Shelf.VIDEOS -> Spec.homeVideos()
        else -> null
    }

    /** Lets a view go, off Main. */
    fun release(source: Any) {
        troubles.remove(source)?.over()
        scope.launch {
            runCatching {
                when (source) {
                    is RowSource -> source.release()
                    is GroupSource -> source.release()
                }
            }
        }
    }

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

    /** Reads the libraries and opens the views of them anew. */
    suspend fun load() = loading.withLock { loadNow() }

    private suspend fun loadNow() {
        val answer = try {
            core { Core.libraries() }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            error = e.message ?: e.toString()
            return
        }
        if (answer.trimStart().startsWith("{")) {
            error = JSONObject(answer).optString("error")
            return
        }
        error = ""
        val a = JSONArray(answer)
        libraries = (0 until a.length()).map { a.getJSONObject(it) }.map { Lib(it.getString("name"), it.optBoolean("writable")) }
        loaded = true
        missing.clear()
        Pictures.clear()
        opening = true
        try {
            openViews()
        } finally {
            opening = false
            generation += 1
        }
    }

    /**
     * Opens Home's views and each library's counts, and lets the old ones go.
     * Each is held as soon as it is made: one that fails to open is opened by
     * its follow loop later.
     */
    private suspend fun openViews() = coroutineScope {
        val names = shown
        val old = listOfNotNull(recent, films, videos, series, albums, books, playsView) + countViews.values.flatMap { listOf(it.first, it.second) }
        if (names.isEmpty()) {
            recent = null; films = null; videos = null; series = null; albums = null; books = null; playsView = null
            countViews = emptyMap()
            old.forEach { release(it) }
            return@coroutineScope
        }
        val rec = RowSource(names, Spec.films(added = true), pageSize = 20)
        val fi = RowSource(names, Spec.films(), pageSize = 40)
        val vi = RowSource(names, Spec.homeVideos(), pageSize = 40)
        val se = GroupSource(names, GroupSpec.series())
        val al = GroupSource(names, GroupSpec.albums())
        val bo = GroupSource(names, GroupSpec.books())
        val pl = RowSource(names, Spec.continueWatching(), pageSize = 20)
        val counts = libraries.associate { l -> l.name to (RowSource(listOf(l.name), Spec.library()) to RowSource(listOf(l.name), Spec.unsorted())) }
        recent = rec; films = fi; videos = vi; series = se; albums = al; books = bo; playsView = pl
        countViews = counts
        old.forEach { release(it) }
        // All at once: each on its own connection, the first rows come as soon as their view answers.
        for (s in listOf(rec, fi, vi, pl)) launch { tryOpen(s) { s.open(); s.ensure(0) } }
        for (g in listOf(se, al, bo)) launch { tryOpen(g) { g.open() } }
        for ((x, y) in counts.values) for (v in listOf(x, y)) launch { tryOpen(v) { v.open() } }
    }

    /** Opens [source] with [open] now; if that fails, the error shows and its follow loop opens it later. */
    private suspend fun tryOpen(source: Any, open: suspend () -> Unit) {
        val trouble = troubles.getOrPut(source) { Trouble() }
        try {
            open()
            trouble.over()
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            trouble.show(e)
        }
    }

    /**
     * Waits on [s] while it's held, applying what it says; opens it first if
     * that hasn't worked yet ([rows]: and reads its first page).
     */
    suspend fun follow(s: RowSource, rows: Boolean = false) = keep(s, { s.closed }) {
        if (s.version == 0) {
            s.open()
            if (rows) s.ensure(0)
        } else {
            s.waitAndApply(60_000)
        }
    }

    suspend fun follow(g: GroupSource) = keep(g, { g.closed }) {
        if (g.version == 0) g.open() else g.waitAndApply(60_000)
    }

    /**
     * Follows every view Home holds, one wait loop each, and keeps Continue
     * watching and Next up current, until cancelled (a new [generation], or
     * the app leaves the screen).
     */
    suspend fun followAll() = coroutineScope {
        listOfNotNull(recent, films, videos, playsView).forEach { s -> launch { follow(s, rows = true) } }
        listOfNotNull(series, albums, books).forEach { g -> launch { follow(g) } }
        countViews.values.forEach { (a, b) -> launch { follow(a) }; launch { follow(b) } }
        // A play record changed (here or on another device): the plays read again.
        playsView?.let { pv ->
            launch {
                snapshotFlow { pv.version }.collectLatest { v -> if (v > 0) guarded(playsTrouble) { syncPlays() } }
            }
        }
        launch {
            snapshotFlow { continuing(plays.values).map { it.item to it.atMs } }.collectLatest { guarded(continueTrouble) { refreshContinuing() } }
        }
        launch {
            snapshotFlow { nextUpBasis(plays.values).map { it.item } to plays.values.filter { it.resumable }.map { it.item }.toSet() }
                .collectLatest {
                    // Plays come in bursts (a sync): asked once they settle.
                    delay(500)
                    guarded(nextUpTrouble) { refreshNextUp() }
                }
        }
    }

    private suspend fun refreshContinuing() {
        var failed: Exception? = null
        // One play that can't be read leaves out only itself; the error shows.
        continuing = continuing(plays.values).mapNotNull { p ->
            try {
                itemOfPlay(p)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                failed = e
                null
            }
        }
        failed?.let { throw it }
    }

    private val playsTrouble = Trouble()
    private val continueTrouble = Trouble()
    private val nextUpTrouble = Trouble()

    /**
     * Runs [work]; an error shows through [trouble] (gone once it works
     * again) instead of ending [followAll]. A cancellation (a newer value
     * came) goes on up.
     */
    private suspend fun guarded(trouble: Trouble, work: suspend () -> Unit) {
        try {
            work()
            trouble.over()
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            trouble.show(e)
        }
    }

    private suspend fun refreshNextUp() {
        val basis = nextUpBasis(plays.values)
        if (basis.isEmpty() || shown.isEmpty()) {
            nextUp = emptyList()
            return
        }
        val libs = shownJson
        val ps = JSONArray(basis.map { it.json() }).toString()
        val answer = core { Core.nextUp(libs, ps) }
        if (!answer.trimStart().startsWith("[")) {
            throw ViewException(if (answer.trimStart().startsWith("{")) JSONObject(answer).optString("error") else answer)
        }
        val a = JSONArray(answer)
        // The core knows only the newest played; one played earlier or started is left out here.
        nextUp = nextUpShown((0 until a.length()).map { know(Item.of(a.getJSONObject(it))) }, plays)
    }

    /**
     * Runs [step] again and again until [done]; an error shows, and it tries
     * again a little later. The error it showed goes once a step works again,
     * or once [source] is let go.
     */
    private suspend fun keep(source: Any, done: () -> Boolean, step: suspend () -> Unit) {
        val trouble = troubles.getOrPut(source) { Trouble() }
        while (!done()) {
            try {
                step()
                trouble.over()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                if (done()) return
                trouble.show(e)
                delay(5_000)
            }
        }
    }

    /** An error one loop shows, taken away when that loop works again (unless another took its place). */
    class Trouble {
        private var shown: String? = null

        fun show(e: Exception) = show(e.message ?: e.toString())

        fun show(m: String) {
            error = m
            shown = m
        }

        fun over() {
            val m = shown ?: return
            if (error == m) error = ""
            shown = null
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
            if (here == null || there.atMs >= here.atMs) {
                if (here != there) plays[there.item] = there
            } else if (here.record == null || here.ns != ns) newer.add(here.copy(ns = ns, record = there.record))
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

    /** Marks an item (and, for a series or season, everything of it seen) played or not. */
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
}

/** A folder's poster, the first preferred (the core's `POSTER`). */
val POSTER_NAMES = listOf("poster", "folder", "cover", "movie", "show", "front", "albumart", "artist", "default")
/** An album folder's cover. */
val COVER_NAMES = listOf("cover", "folder", "front", "album", "albumart")

/**
 * The picture a card shows when its row has none of its own: a film's,
 * video's or episode's from its folder (its item read: one `path^` query), a
 * series' poster from its folder, an album's or book's cover from theirs.
 * Each found once, kept until the views are opened anew.
 */
object Pictures {
    private val found = HashMap<String, Img?>()

    @OptIn(ExperimentalCoroutinesApi::class)
    private val lookups = Dispatchers.IO.limitedParallelism(4)

    fun cached(item: Item): Img? = item.image ?: found[item.id]

    fun clear() = found.clear()

    private fun answer(s: String): Img? {
        val t = s.trim()
        if (!t.startsWith("{")) return null
        val j = JSONObject(t)
        if (j.has("error")) throw ViewException(j.optString("error"))
        return Img(j.getString("ns"), j.getString("thumb"), j.getString("full"))
    }

    private fun folderPicture(f: MediaFile, folder: String, names: List<String>): Img? =
        if (folder.isEmpty()) null else answer(Core.folderPicture(f.ns, folder, JSONArray(names).toString()))

    /** [item]'s picture, looked for (once) if its row had none. */
    suspend fun of(item: Item): Img? {
        item.image?.let { return it }
        if (found.containsKey(item.id)) return found[item.id]
        val img = try {
            withContext(lookups) {
                val f = item.file
                val rep = item.rep
                when {
                    f != null && item.kind.video -> {
                        val a = Core.item(f.ns, item.id).trim()
                        if (a.startsWith("{")) JSONObject(a).let { j -> if (j.has("error")) throw ViewException(j.optString("error")) else Item.of(j).image } else null
                    }
                    rep == null -> null
                    item.kind == Kind.SERIES -> folderPicture(rep, seriesFolder(rep.path), POSTER_NAMES)
                    item.kind == Kind.ALBUM -> folderPicture(rep, rep.path.substringBeforeLast('/', ""), COVER_NAMES)
                    item.kind == Kind.BOOK -> folderPicture(rep, rep.path.substringBeforeLast('/', ""), POSTER_NAMES)
                    else -> null
                }
            }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            // Not found now (vorkd away): looked for again the next time it shows.
            return null
        }
        found[item.id] = img
        return img
    }
}

fun duration(seconds: Long): String {
    val h = seconds / 3600
    val m = seconds / 60 % 60
    val s = seconds % 60
    return if (h > 0) "%d:%02d:%02d".format(h, m, s) else "%d:%02d".format(m, s)
}
