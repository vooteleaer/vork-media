package org.vork.media

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

private fun ep(id: String, season: Int, episode: Int, series: String = "Mr. Bean") = Item(
    id = id, kind = Kind.EPISODE, name = "E$episode", sort = "", parent = null, year = null, index = episode, parentIndex = season,
    seriesId = null, seriesName = series, seasonName = null, albumName = null, artistName = null, durationMs = 1_500_000,
    file = MediaFile("tv", "cap-$id:100", 100, "mkv", "video/x-matroska", "/Series/$series/Season $season/$id.mkv"),
    subtitles = emptyList(), image = null, backdrop = null,
)

private fun play(item: String, at: Long, position: Long = 600_000, played: Boolean = false, ns: String = "state", record: String? = "r-$item") =
    Play(ns, record, item, position, 1_500_000, played, at)

class DetailsTest {
    /** Review Focus 2: seasons from `media.season` for some episodes and `file.season` for others: one per number, specials last. */
    @Test
    fun one_season_per_number_specials_last() {
        assertEquals(listOf(1L, 2L, 10L, 0L), seasonNumbers(listOf("0", "1", "01", "2", " 1", "10", "x", "")))
        assertEquals(emptyList<Long>(), seasonNumbers(emptyList()))
    }

    @Test
    fun the_season_shown_first_is_the_one_being_watched() {
        val seasons = listOf(1L, 2L, 0L)
        assertEquals(2L, startSeason(seasons, "Mr. Bean", listOf(ep("a", 3, 1, "Other"), ep("b", 2, 4))))
        assertEquals("none of this series: the first", 1L, startSeason(seasons, "Mr. Bean", listOf(ep("a", 3, 1, "Other"))))
        assertEquals("a season it no longer has: the first", 1L, startSeason(seasons, "Mr. Bean", listOf(ep("b", 5, 1))))
        assertNull(startSeason(emptyList(), "Mr. Bean", emptyList()))
    }

    @Test
    fun what_plays_next_in_a_season_or_a_book() {
        val eps = listOf(ep("1", 1, 1), ep("2", 1, 2), ep("3", 1, 3))
        assertEquals("1", nextToPlay(eps, emptyMap())!!.id)
        assertEquals("3", nextToPlay(eps, mapOf("1" to play("1", 1, played = true), "2" to play("2", 2, played = true)))!!.id)
        assertEquals("2", nextToPlay(eps, mapOf("2" to play("2", 2)))!!.id)
        assertNull("all seen", nextToPlay(eps, eps.associate { it.id to play(it.id, 1, played = true) }))
    }

    @Test
    fun a_queue_goes_on_from_the_item() {
        val eps = listOf(ep("1", 1, 1), ep("2", 1, 2), ep("3", 1, 3))
        assertEquals(listOf("2", "3", "x"), queueAfter(eps[1], eps + ep("x", 2, 1)).map { it.id })
        assertEquals("not among them: itself only", listOf("9"), queueAfter(ep("9", 1, 9), eps).map { it.id })
        assertEquals(2L, nextSeason(listOf(1L, 2L, 0L), 1))
        assertNull("specials don't follow the last season", nextSeason(listOf(1L, 2L, 0L), 2))
        assertNull(nextSeason(listOf(1L, 2L, 0L), 0))
        assertNull(nextSeason(listOf(1L), 3))
    }

    @Test
    fun an_album_read_whole_with_its_cue_tracks() {
        val j = JSONObject().put("key", "k").put("group", "queen|a night").put("name", "A Night at the Opera").put("artist", "Queen").put("year", 1975)
            .put("cover", JSONObject().put("ns", "m").put("thumb", "t").put("full", "f"))
            .put(
                "tracks", JSONArray()
                    .put(JSONObject().put("ns", "m").put("id", "rec#1").put("title", "Death on Two Legs").put("artist", "Queen").put("album", "A Night at the Opera")
                        .put("track", 1).put("disc", 1).put("duration", 223).put("cap", "c:9000").put("mime", "audio/flac").put("path", "/Music/Queen/Opera/Opera.flac")
                        .put("clipStart", 0).put("clipEnd", 223_000))
                    .put(JSONObject().put("ns", "m").put("id", "rec#2").put("title", "Lazing on a Sunday Afternoon").put("artist", "Queen")
                        .put("track", 2).put("duration", 68).put("cap", "c:9000").put("mime", "audio/flac").put("path", "/Music/Queen/Opera/Opera.flac")
                        .put("clipStart", 223_000).put("clipEnd", JSONObject.NULL)),
            )
        val a = albumRead(j)
        assertEquals("A Night at the Opera", a.name)
        assertEquals(1975, a.year)
        assertEquals("f", a.cover!!.full)
        assertEquals(listOf("rec#1", "rec#2"), a.tracks.map { it.id })
        val t = a.tracks[1]
        assertEquals(Kind.TRACK, t.kind)
        assertEquals("Lazing on a Sunday Afternoon", t.name)
        assertEquals(2, t.index)
        assertEquals(68_000L, t.durationMs)
        assertEquals(223_000L, t.clipStartMs)
        assertNull(t.clipEndMs)
        assertEquals(MediaFile("m", "c:9000", 9000, "flac", "audio/flac", "/Music/Queen/Opera/Opera.flac"), t.file)
        assertEquals("A Night at the Opera", t.albumName)
        assertEquals("a track shows its album's cover", "f", t.image!!.full)
    }

    /** A download keeps its item: the list and the player need no vorkd read (offline). */
    @Test
    fun an_item_kept_with_its_download_reads_back_the_same() {
        val it = ep("ab", 1, 2).copy(
            overview = "Bean goes to town.", match = 0.95, year = 1990, seasonName = "Season 1", seriesId = "s1",
            subtitles = listOf(Sub(MediaFile("tv", "sub:10", 0, "srt", null, ""), "srt", "et", true, false)),
            image = Img("tv", "t", "f"), backdrop = Img("tv", "bt", "bf"), clipStartMs = 5, clipEndMs = null,
        )
        assertEquals(it, Item.of(JSONObject(it.json().toString())))
        val bare = ep("cd", 0, 1).copy(file = null, durationMs = null, index = null)
        assertEquals(bare, Item.of(JSONObject(bare.json().toString())))
    }

    @Test
    fun downloads_done_are_the_media_files_not_their_parts_or_items() {
        val names = listOf("a.mkv", "a.json", "a.sub0.srt", "b.mkv.part", "b.json", "rec#2.flac", "rec#2.json")
        assertEquals(setOf("a", "rec#2"), downloadedIds(names))
        assertEquals(setOf("a", "b", "rec#2"), keptItemIds(names))
    }

    /** Review Focus 5: a position written on another device is taken, and the item resumes there. */
    @Test
    fun a_position_from_another_device_is_where_it_resumes() {
        val here = mapOf("ep" to play("ep", at = 1_000, position = 60_000))
        val there = listOf(play("ep", at = 2_000, position = 900_000, record = "r9"))
        val m = mergePlays(here, there, "state")
        assertEquals(listOf(there[0]), m.take)
        assertTrue(m.write.isEmpty())
        assertEquals(900_000L, startAt(m.take[0]))

        // Newer here: kept here, written there.
        val newer = mergePlays(mapOf("ep" to play("ep", at = 3_000, position = 70_000, record = null)), there, "state")
        assertTrue(newer.take.isEmpty())
        assertEquals(listOf(play("ep", at = 3_000, position = 70_000, record = "r9")), newer.write)
        // Played only here: written there as new.
        val only = mergePlays(mapOf("x" to play("x", at = 5, ns = "", record = null)), emptyList(), "state")
        assertEquals(listOf(play("x", at = 5, ns = "state", record = null)), only.write)
        // Finished or barely started: from the start.
        assertEquals(0L, startAt(play("ep", 1, position = 900_000, played = true)))
        assertEquals(0L, startAt(play("ep", 1, position = 10_000)))
        assertEquals(0L, startAt(null))
    }

    /** Playing starts with the item alone; the rest (its season after it, then the next season) follows, at most [cap] in all. */
    @Test
    fun the_rest_of_a_queue_comes_after() {
        val season = listOf(ep("1", 1, 1), ep("2", 1, 2), ep("3", 1, 3))
        val next = listOf(ep("4", 2, 1), ep("5", 2, 2))
        assertEquals(listOf("3", "4", "5"), restAfter(season[1], season, next, 30).map { it.id })
        assertEquals(listOf("3", "4"), restAfter(season[1], season, next, 3).map { it.id })
        assertEquals("not in its season: nothing after it", emptyList<String>(), restAfter(ep("9", 1, 9), season, next, 30).map { it.id })
    }

    /** A finished download plays as kept (its subtitles downloaded with it); else the item seen. */
    @Test
    fun a_finished_download_is_the_item_played() {
        val seen = ep("a", 1, 1)
        val kept = seen.copy(subtitles = listOf(Sub(MediaFile("tv", "s:1", 0, "srt", null, ""), "srt", "et", false, false)))
        assertEquals(kept, preferredItem(seen, kept, done = true))
        assertEquals(seen, preferredItem(seen, kept, done = false))
        assertEquals(kept, preferredItem(null, kept, done = false))
        assertNull(preferredItem(null, null, done = true))
    }

    /** A download made before items were kept with it: kept once the item is seen; one kept bare gets its subtitles when they're seen. */
    @Test
    fun a_download_without_its_item_gets_it_when_seen() {
        val bare = ep("a", 1, 1)
        val whole = bare.copy(subtitles = listOf(Sub(MediaFile("tv", "s:1", 0, "srt", null, ""), "srt", "et", false, false)))
        assertTrue(shouldKeep(null, bare, done = true))
        assertTrue(shouldKeep(bare, whole, done = true))
        assertTrue(!shouldKeep(whole, bare, done = true))
        assertTrue(!shouldKeep(null, bare, done = false))
        // Listed meanwhile by its file, removable, playable from it.
        val p = placeholderItem("ab12.mkv", 5000)
        assertEquals("ab12", p.id)
        assertEquals("ab12.mkv", p.name)
        assertEquals(Kind.VIDEO, p.kind)
        assertEquals("mkv", p.file!!.container)
        assertEquals("", p.file!!.ns)
    }

    /** Final review Minor 2: a series whose seasons or episodes come back empty (a vorkd without fallback filter keys) says so. */
    @Test
    fun a_series_read_empty_says_so() {
        assertTrue("seasons read, none", seriesEmpty(seasonsRead = true, seasons = emptyList(), episodesRead = false, episodes = 0))
        assertTrue("a season, its episodes read, none", seriesEmpty(seasonsRead = true, seasons = listOf(1L), episodesRead = true, episodes = 0))
        assertFalse("still reading the seasons", seriesEmpty(seasonsRead = false, seasons = emptyList(), episodesRead = false, episodes = 0))
        assertFalse("still reading the episodes", seriesEmpty(seasonsRead = true, seasons = listOf(1L), episodesRead = false, episodes = 0))
        assertFalse("episodes there", seriesEmpty(seasonsRead = true, seasons = listOf(1L), episodesRead = true, episodes = 3))
    }
}
