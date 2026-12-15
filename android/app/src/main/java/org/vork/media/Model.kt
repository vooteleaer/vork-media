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
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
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

    /** As the core names it ([of] reads it back). */
    val wire: String
        get() = when (this) {
            MOVIES -> "movies"
            SHOWS -> "shows"
            MUSIC -> "music"
            BOOKS -> "books"
            VIDEOS -> "homevideos"
            VIDEO -> "video"
            MOVIE -> "movie"
            SERIES -> "series"
            SEASON -> "season"
            EPISODE -> "episode"
            ARTIST -> "artist"
            ALBUM -> "album"
            TRACK -> "track"
            BOOK -> "book"
        }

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

    /** As the core's item JSON ([of] reads it back): kept beside a download, so it opens and plays offline. */
    fun json(): JSONObject {
        fun f(m: MediaFile) = JSONObject().put("ns", m.ns).put("cap", m.cap).put("size", m.size).put("container", m.container).put("mime", m.mime ?: JSONObject.NULL).put("path", m.path)
        fun i(m: Img?) = m?.let { JSONObject().put("ns", it.ns).put("thumb", it.thumb).put("full", it.full) } ?: JSONObject.NULL
        fun named(id: String?, name: String?) = if (id == null && name == null) JSONObject.NULL else JSONObject().put("id", id ?: JSONObject.NULL).put("name", name ?: JSONObject.NULL)
        return JSONObject()
            .put("id", id).put("kind", kind.wire).put("name", name).put("sort", sort)
            .put("parent", parent ?: JSONObject.NULL).put("year", year ?: JSONObject.NULL)
            .put("index", index ?: JSONObject.NULL).put("parentIndex", parentIndex ?: JSONObject.NULL)
            .put("series", named(seriesId, seriesName)).put("season", named(null, seasonName))
            .put("album", named(null, albumName)).put("artist", named(null, artistName))
            .put("durationMs", durationMs ?: JSONObject.NULL)
            .put("file", file?.let { f(it) } ?: JSONObject.NULL)
            .put("subtitles", JSONArray(subtitles.map { s -> JSONObject().put("ns", s.file.ns).put("cap", s.file.cap).put("format", s.format).put("language", s.language ?: JSONObject.NULL).put("forced", s.forced).put("hi", s.hearingImpaired) }))
            .put("image", i(image)).put("backdrop", i(backdrop))
            .put("overview", overview ?: JSONObject.NULL).put("match", match ?: JSONObject.NULL)
            .put("clip", clipStartMs?.let { JSONObject().put("start", it).put("end", clipEndMs ?: JSONObject.NULL) } ?: JSONObject.NULL)
            .put("group", group ?: JSONObject.NULL)
            .put("rep", rep?.let { f(it) } ?: JSONObject.NULL)
    }

    companion object {
        private fun JSONObject.str(k: String): String? = if (isNull(k) || !has(k)) null else optString(k).ifEmpty { null }
        private fun JSONObject.file(k: String): MediaFile? = optJSONObject(k)?.let { MediaFile(it.getString("ns"), it.getString("cap"), it.optLong("size"), it.optString("container"), it.str("mime"), it.optString("path")) }
        private fun JSONObject.int(k: String): Int? = if (isNull(k) || !has(k)) null else optInt(k)
        private fun JSONObject.long(k: String): Long? = if (isNull(k) || !has(k)) null else optLong(k)
        private fun JSONObject.img(k: String): Img? = optJSONObject(k)?.let { Img(it.getString("ns"), it.getString("thumb"), it.getString("full")) }

        fun of(j: JSONObject): Item {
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
                file = j.file("file"),
                subtitles = (0 until subs.length()).map { subs.getJSONObject(it) }.map {
                    Sub(MediaFile(it.getString("ns"), it.getString("cap"), 0, it.optString("format"), null, ""), it.optString("format"), it.str("language"), it.optBoolean("forced"), it.optBoolean("hi"))
                },
                image = j.img("image"),
                backdrop = j.img("backdrop"),
                overview = j.str("overview"),
                match = if (j.isNull("match") || !j.has("match")) null else j.optDouble("match"),
                clipStartMs = j.optJSONObject("clip")?.long("start"),
                clipEndMs = j.optJSONObject("clip")?.long("end"),
                group = j.str("group"),
                rep = j.file("rep"),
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
/** A library the app may use; [writable]: whether this device may change it, null until asked ([Media.readWritable]). */
data class Lib(val name: String, val writable: Boolean? = null)

/** [libs] with library [name]'s [writable] known (unchanged if it's no longer among them). */
fun withWritable(libs: List<Lib>, name: String, writable: Boolean): List<Lib> = libs.map { if (it.name == name) it.copy(writable = writable) else it }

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

/** Where to start an item played as [p] says: where it was left, unless it was finished or barely begun. */
fun startAt(p: Play?): Long = p?.takeIf { it.resumable }?.positionMs ?: 0

/** What reading the plays of the state library [ns] does: the plays to take from there, the ones to write there. */
data class PlayMerge(val take: List<Play>, val write: List<Play>)

/**
 * The plays [there] (the state library [ns]) against those [here]: each
 * item's latest wins (a position written on another device is taken, Review
 * Focus 5); one newer here, or played only here, is written there.
 */
fun mergePlays(here: Map<String, Play>, there: List<Play>, ns: String): PlayMerge {
    val take = mutableListOf<Play>()
    val write = mutableListOf<Play>()
    for (t in there) {
        val h = here[t.item]
        if (h == null || t.atMs >= h.atMs) {
            if (h != t) take.add(t)
        } else if (h.record == null || h.ns != ns) write.add(h.copy(ns = ns, record = t.record))
    }
    val seen = there.map { it.item }.toSet()
    write += here.values.filter { it.item !in seen && (it.ns != ns || it.record == null) }.map { it.copy(ns = ns, record = null) }
    return PlayMerge(take, write)
}

/**
 * A series' seasons from its group view's values (`media.season|file.season`:
 * classify's number for some episodes, the path's for others): one per
 * number, in order, specials (season 0) last (Review Focus 2).
 */
fun seasonNumbers(values: List<String>): List<Long> =
    values.mapNotNull { v -> v.trim().let { it.toLongOrNull() ?: it.toDoubleOrNull()?.toLong() } }.distinct()
        .sortedWith(compareBy<Long> { it == 0L }.thenBy { it })

/**
 * Whether a series' screen read empty: its seasons read and none, or a
 * season's episodes read and none (a vorkd without fallback filter keys
 * finds nothing for `media.series|file.series`). Not while still reading.
 */
fun seriesEmpty(seasonsRead: Boolean, seasons: List<Long>, episodesRead: Boolean, episodes: Int): Boolean =
    seasonsRead && (seasons.isEmpty() || (episodesRead && episodes == 0))

/** The season a series opens at: the one of its episode in [hints] (Next up, Continue watching), else its first. */
fun startSeason(seasons: List<Long>, series: String, hints: List<Item>): Long? =
    hints.firstOrNull { it.kind == Kind.EPISODE && it.seriesName == series && it.parentIndex?.toLong() in seasons }?.parentIndex?.toLong()
        ?: seasons.firstOrNull()

/** Of a season's episodes or a book's parts (in order), the one to play: one started, else the first not played; null when all were. */
fun nextToPlay(items: List<Item>, plays: Map<String, Play>): Item? =
    items.firstOrNull { plays[it.id]?.resumable == true } ?: items.firstOrNull { plays[it.id]?.played != true }

/** What plays from [item] on: itself, then what comes after it in [list] (itself alone if it isn't there). */
fun queueAfter(item: Item, list: List<Item>): List<Item> {
    val i = list.indexOfFirst { it.id == item.id }
    return if (i < 0) listOf(item) else listOf(item) + list.drop(i + 1)
}

/** What plays after [item] once it has started: the rest of its [season], then [next] (the next season's), [cap] in all with it. */
fun restAfter(item: Item, season: List<Item>, next: List<Item>, cap: Int): List<Item> {
    val i = season.indexOfFirst { it.id == item.id }
    if (i < 0) return emptyList()
    return (season.drop(i + 1) + next).take((cap - 1).coerceAtLeast(0))
}

/** The item an ID plays as: a finished download as kept with it (its subtitles were downloaded by that list), else the one seen. */
fun preferredItem(known: Item?, kept: Item?, done: Boolean): Item? = if (done && kept != null) kept else known ?: kept

/** Whether [item], seen, is to be kept beside its finished download: none kept yet, or the kept one has no subtitles and this has. */
fun shouldKeep(kept: Item?, item: Item, done: Boolean): Boolean =
    done && (kept == null || (kept.subtitles.isEmpty() && item.subtitles.isNotEmpty()))

/** A finished download kept without its item (made before items were kept): listed by its file name, removable, playable from the file. */
fun placeholderItem(fileName: String, size: Long): Item = Item(
    id = fileName.substringBefore('.'), kind = Kind.VIDEO, name = fileName, sort = fileName.lowercase(), parent = null, year = null, index = null,
    parentIndex = null, seriesId = null, seriesName = null, seasonName = null, albumName = null, artistName = null, durationMs = null,
    file = MediaFile("", "", size, fileName.substringAfterLast('.', "").lowercase(), null, ""), subtitles = emptyList(), image = null, backdrop = null,
)

/** The season played after [current] ([seasons] as [seasonNumbers] orders them); specials follow none. */
fun nextSeason(seasons: List<Long>, current: Long): Long? {
    val i = seasons.indexOf(current)
    return if (i < 0) null else seasons.getOrNull(i + 1)?.takeIf { it != 0L }
}

/** An album as the core reads it (`Core.album`): its tracks in play order, cue sheets' tracks clipped. */
data class AlbumRead(val name: String, val artist: String?, val year: Int?, val cover: Img?, val tracks: List<Item>)

fun albumRead(j: JSONObject): AlbumRead {
    fun JSONObject.s(k: String): String? = if (isNull(k) || !has(k)) null else optString(k).ifEmpty { null }
    fun JSONObject.l(k: String): Long? = if (isNull(k) || !has(k)) null else optLong(k)
    val cover = j.optJSONObject("cover")?.let { Img(it.getString("ns"), it.getString("thumb"), it.getString("full")) }
    val name = j.optString("name")
    val a = j.optJSONArray("tracks") ?: JSONArray()
    val tracks = (0 until a.length()).map { a.getJSONObject(it) }.map { t ->
        val cap = t.getString("cap")
        val path = t.optString("path")
        Item(
            id = t.getString("id"), kind = Kind.TRACK, name = t.s("title") ?: path.substringAfterLast('/'), sort = "", parent = null,
            year = t.l("year")?.toInt(), index = t.l("track")?.toInt(), parentIndex = t.l("disc")?.toInt(),
            seriesId = null, seriesName = null, seasonName = null, albumName = t.s("album") ?: name, artistName = t.s("artist"),
            durationMs = t.l("duration")?.times(1000),
            file = MediaFile(t.getString("ns"), cap, cap.substringAfterLast(':').toLongOrNull() ?: 0, path.substringAfterLast('.', "").lowercase(), t.s("mime"), path),
            subtitles = emptyList(), image = cover, backdrop = null,
            clipStartMs = t.l("clipStart"), clipEndMs = t.l("clipEnd"),
        )
    }
    return AlbumRead(name, j.s("artist"), j.l("year")?.toInt(), cover, tracks)
}

/** Of a downloads folder's [names], the items whose file is all there (`<id>.<ext>`; not `.part`, a subtitle or the kept item). */
fun downloadedIds(names: List<String>): Set<String> =
    names.filter { !it.endsWith(".part") && !it.endsWith(".json") && it.count { c -> c == '.' } == 1 }.map { it.substringBefore('.') }.toSet()

/** Of a downloads folder's [names], the items kept beside their download (`<id>.json`). */
fun keptItemIds(names: List<String>): Set<String> =
    names.filter { it.endsWith(".json") && it.count { c -> c == '.' } == 1 }.map { it.substringBefore('.') }.toSet()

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
    /** Items read whole (`Core.item`: with their folder's subtitles and pictures), not again. */
    private val readWhole: MutableSet<String> = java.util.concurrent.ConcurrentHashMap.newKeySet()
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
    fun item(id: String?): Item? = id?.let { preferredItem(known[it], Downloads.kept(it), Downloads.progress[it] == 1f) ?: Downloads.placeholder(it) }

    /** Notes an item shown, for the screens that open it. */
    fun know(item: Item): Item {
        known[item.id] = item
        // A download made before items were kept with it gets its item now.
        Downloads.noted(item)
        return item
    }

    /** Notes [item] unless one of its ID is noted already (perhaps read whole: that one stays). */
    fun note(item: Item): Item = known[item.id] ?: know(item)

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
        return know(Item.of(j)).also { readWhole.add(it.id) }
    }

    /** Item [id] read whole from whichever library shown has it (a download kept without its item); null if none answers. */
    suspend fun find(id: String): Item? {
        for (ns in shown) {
            val answer = runCatching { core { Core.item(ns, id) }.trim() }.getOrNull() ?: continue
            if (!answer.startsWith("{")) continue
            val j = JSONObject(answer)
            if (j.has("error")) continue
            return know(Item.of(j)).also { readWhole.add(it.id) }
        }
        return null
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

    // --- What a screen reads whole: a season's episodes, a book's parts, an album ---

    /** The items of row view [spec] over the libraries shown, read once (at most [max]; a season, a book), each noted. */
    suspend fun readAll(spec: JSONObject, max: Long = 2000): List<Item> {
        val libs = shownJson
        val page = JSONObject(core { Core.viewOpen(libs, spec.toString(), 0, max) })
        if (page.has("error")) throw ViewException(page.optString("error"))
        val rows = try {
            page.getJSONArray("rows")
        } finally {
            withContext(NonCancellable) { core { Core.viewClose(page.getLong("view")) } }
        }
        // One read whole already (a screen's, with its subtitles) is kept.
        return (0 until rows.length()).mapNotNull { itemOf(Row.of(rows.getJSONObject(it))) }.map { known[it.id] ?: know(it) }
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    private val wholeReads = Dispatchers.IO.limitedParallelism(4)

    /**
     * [items] read whole (`Core.item`: their folder's subtitles and pictures;
     * one folder's query is cached, so a season costs about one), those not
     * read yet; one that can't be read stays as it was.
     */
    private suspend fun whole(items: List<Item>): List<Item> = coroutineScope {
        val read = items.map { it ->
            async(wholeReads) {
                val f = it.file
                if (f == null || it.id in readWhole) null
                else runCatching { Core.item(f.ns, it.id).trim() }.getOrNull()?.takeIf { a -> a.startsWith("{") }
                    ?.let { a -> JSONObject(a).takeIf { j -> !j.has("error") }?.let { j -> Item.of(j) } }
            }
        }.awaitAll()
        items.zip(read) { it, r -> if (r == null) it else know(r).also { readWhole.add(r.id) } }
    }

    /** A series' seasons (its group value), read once: one per number, specials last. */
    suspend fun seasonsOf(series: String): List<Long> {
        val libs = shownJson
        val g = JSONObject(core { Core.groupOpen(libs, GroupSpec.seasons(series).toString(), 0, 2000) })
        if (g.has("error")) throw ViewException(g.optString("error"))
        val a = try {
            g.getJSONArray("groups")
        } finally {
            withContext(NonCancellable) { core { Core.groupClose(g.getLong("view")) } }
        }
        return seasonNumbers((0 until a.length()).map { a.getJSONObject(it).getString("value") })
    }

    /** Album [key] (`audio.albumkey`) with its tracks, each noted; null if none has it. */
    suspend fun album(key: String): AlbumRead? {
        val libs = shownJson
        val answer = core { Core.album(libs, key) }.trim()
        if (answer == "null") return null
        val j = JSONObject(answer)
        if (j.has("error")) throw ViewException(j.optString("error"))
        return albumRead(j).also { a -> a.tracks.forEach { know(it) } }
    }

    /** How many items a queue holds at most, the one started with included. */
    private const val QUEUE = 30

    /**
     * The item to start playing [item] as: read whole (its folder's
     * subtitles; one read, none when it was), a finished download as kept.
     * Playing starts with this alone; [queueRest] follows.
     */
    suspend fun queueHead(item: Item): Item {
        // A finished download plays as kept, without a read (offline, it would fail slowly).
        if (Downloads.progress[item.id] == 1f) Downloads.kept(item.id)?.let { return it }
        val w = try {
            whole(listOf(item)).first()
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            item
        }
        return item(w.id) ?: w
    }

    /**
     * What plays after [item] once it has started (the player goes on by
     * itself): an episode's season after it, then the next season's episodes
     * (not specials after the last), read whole for their subtitles; a book's
     * next parts; nothing for anything else, or when the views can't be read.
     */
    suspend fun queueRest(item: Item): List<Item> = try {
        when (item.kind) {
            Kind.EPISODE -> {
                val series = item.seriesName
                val season = item.parentIndex?.toLong()
                if (series == null || season == null) emptyList()
                else {
                    val episodes = readAll(Spec.episodes(series, season))
                    val next = nextSeason(seasonsOf(series), season)?.let { readAll(Spec.episodes(series, it)) }.orEmpty()
                    whole(restAfter(item, episodes, next, QUEUE)).map { item(it.id) ?: it }
                }
            }
            Kind.BOOK -> item.albumName?.let { restAfter(item, readAll(Spec.bookParts(it)), emptyList(), QUEUE) }.orEmpty()
            else -> emptyList()
        }
    } catch (e: CancellationException) {
        throw e
    } catch (e: Exception) {
        emptyList()
    }

    /** Where to start `item`: where it was left, unless it was finished. */
    fun startAt(item: Item): Long = startAt(plays[item.id])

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
        libraries = (0 until a.length()).map { a.getJSONObject(it) }.map { Lib(it.getString("name")) }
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

    private var writableAt = -1

    /**
     * Asks which libraries may be written, once per [generation]: for
     * Settings only. vorkd answers it with each library's whole summary
     * (seconds for a big map library on a phone, and vorkd is busy meanwhile),
     * so never on the way to Home.
     */
    fun readWritable() {
        if (writableAt == generation) return
        writableAt = generation
        val read = libraries
        scope.launch {
            for (l in read) {
                val w = try { core { Core.writable(l.name) } } catch (e: CancellationException) { throw e } catch (e: Exception) { continue }
                libraries = withWritable(libraries, l.name, w)
            }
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
        val m = mergePlays(plays.toMap(), (0 until a.length()).map { Play.of(a.getJSONObject(it)) }, ns)
        for (p in m.take) plays[p.item] = p
        val newer = m.write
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

    /** Marks items (one, or a season's episodes shown) played or not. */
    fun markPlayed(targets: List<Item>, on: Boolean) {
        for (t in targets.filter { it.kind.playable }) {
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
