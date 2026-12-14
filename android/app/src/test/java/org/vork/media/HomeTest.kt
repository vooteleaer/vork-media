package org.vork.media

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

private fun row(id: String, attrs: JSONObject, blocks: List<String> = listOf("cap-$id:100"), item: JSONObject? = null, library: String = "lib") =
    Row.of(
        JSONObject().put("library", library).put("id", id).put("key", "").put("attrs", attrs).put("blocks", JSONArray(blocks))
            .apply { if (item != null) put("item", item) },
    )

private fun play(item: String, at: Long, position: Long = 600_000, played: Boolean = false) =
    Play("state", "r-$item", item, position, 5_400_000, played, at)

class HomeTest {
    @Test
    fun a_rows_item_is_the_cores_item_json() {
        val item = JSONObject().put("id", "ab").put("kind", "movie").put("name", "Bean").put("sort", "bean").put("year", 1997)
            .put("file", JSONObject().put("ns", "films").put("cap", "c:1").put("size", 1).put("container", "mkv").put("path", "/Movies/Bean/Bean.mkv"))
        val it = itemOf(row("ab", JSONObject(), item = item))!!
        assertEquals("Bean", it.name)
        assertEquals(Kind.MOVIE, it.kind)
        assertEquals("films", it.file!!.ns)
        assertNull(itemOf(row("cd", JSONObject())))
    }

    /** A film's card: a poster vork-classify fetched, else its folder's (looked for), not its own frame. */
    @Test
    fun a_films_frame_waits_for_its_folders_poster() {
        val frame = JSONObject().put("ns", "films").put("thumb", "frame").put("full", "frame")
        val film = JSONObject().put("id", "ab").put("kind", "movie").put("name", "Bean").put("image", frame)
        assertNull(itemOf(row("ab", JSONObject().put("block:thumb", 1), listOf("c:1", "frame"), item = film))!!.image)
        val poster = JSONObject().put("ns", "films").put("thumb", "p").put("full", "p")
        assertEquals("p", itemOf(row("ab", JSONObject().put("block:poster", 1), listOf("c:1", "p"), item = film.put("image", poster)))!!.image!!.full)
        val video = JSONObject().put("id", "cd").put("kind", "video").put("name", "Birthday").put("image", frame)
        assertEquals("frame", itemOf(row("cd", JSONObject().put("block:thumb", 1), listOf("c:1", "frame"), item = video))!!.image!!.full)
    }

    @Test
    fun a_series_group_is_named_by_its_value_and_shows_the_fetched_poster() {
        val first = row("e1", JSONObject().put("block:poster", 1).put("path", "/Series/Mr. Bean/Season 1/e1.mkv"), listOf("cap-e1:100", "poster-cap"), library = "tv")
        val s = groupItem(Shelf.SERIES, Group("Mr. Bean", 14, first))
        assertEquals("series:Mr. Bean", s.id)
        assertEquals(Kind.SERIES, s.kind)
        assertEquals("Mr. Bean", s.name)
        assertEquals("Mr. Bean", s.group)
        assertEquals(Img("tv", "poster-cap", "poster-cap"), s.image)
        assertEquals("/Series/Mr. Bean/Season 1/e1.mkv", s.rep!!.path)
        assertNull(s.file)
    }

    @Test
    fun an_album_group_takes_its_names_from_its_first_track() {
        val first = row("t1", JSONObject().put("file.album", "A Night at the Opera").put("file.artist", "Queen").put("file.year", 1975).put("block:cover", 1), listOf("t1:5", "cov"))
        val a = groupItem(Shelf.ALBUMS, Group("queen|a night at the opera", 12, first))
        assertEquals("album:queen|a night at the opera", a.id)
        assertEquals(Kind.ALBUM, a.kind)
        assertEquals("A Night at the Opera", a.name)
        assertEquals("Queen", a.artistName)
        assertEquals(1975, a.year)
        assertEquals("cov", a.image!!.full)
        val b = groupItem(Shelf.BOOKS, Group("1984", 3, row("p1", JSONObject().put("file.artist", "Orwell"))))
        assertEquals(Kind.BOOK, b.kind)
        assertEquals("1984", b.name)
        assertNull(b.image)
        val artist = groupItem(Shelf.ARTISTS, Group("queen", 40, first))
        assertEquals(Kind.ARTIST, artist.kind)
        assertEquals("Queen", artist.name)
    }

    @Test
    fun continue_watching_is_the_newest_resumable_plays() {
        val plays = listOf(play("a", 10), play("b", 30), play("c", 20, played = true), play("d", 40, position = 5_000), play("e", 25))
        assertEquals(listOf("b", "e", "a"), continuing(plays).map { it.item })
        assertEquals(listOf("b"), continuing(plays, 1).map { it.item })
    }

    @Test
    fun next_up_asks_from_the_newest_played_only() {
        val plays = (1..80).map { play("p$it", it.toLong(), played = it % 2 == 0) } + play("open", 1000)
        val basis = nextUpBasis(plays, 3)
        assertEquals(listOf("p80", "p78", "p76"), basis.map { it.item })
    }

    /** Next up leaves out what was played to its end (here or elsewhere) and what's started (it's in Continue watching). */
    @Test
    fun next_up_shows_neither_played_nor_started() {
        fun ep(id: String) = seriesItem("S").copy(id = id, kind = Kind.EPISODE)
        val plays = listOf(play("done", 5, played = true), play("started", 6)).associateBy { it.item }
        assertEquals(listOf("new"), nextUpShown(listOf(ep("done"), ep("started"), ep("new")), plays).map { it.id })
    }

    /** Review Focus 4: a library still without derived keys says how many it hasn't sorted. */
    @Test
    fun not_yet_sorted_is_media_files_less_sorted_ones() {
        assertEquals(Count(10, 90), countOf(sorted = 10, media = 100))
        assertEquals(Count(10, 0), countOf(sorted = 10, media = 4))
    }

    /** Review Focus 3: keys follow the row, not its place, so focus stays on it when a row is put in before it. */
    @Test
    fun keys_follow_rows_across_an_insert_and_never_repeat() {
        val before = stableKeys(listOf(0 to "lib|a", 1 to "lib|b", 2 to "lib|c"))
        val after = stableKeys(listOf(0 to "lib|new", 1 to "lib|a", 2 to "lib|b", 3 to "lib|c"))
        val focused = before[1]
        assertEquals(2, after.entries.first { it.value == focused }.key)
        // The same record twice (between two ops): the second gets its place as key.
        val twice = stableKeys(listOf(0 to "lib|a", 1 to "lib|a"))
        assertEquals(setOf("lib|a", "#1"), twice.values.toSet())
    }

    /** Review Focus 3: back on Home, the remote goes to the card opened last (its row and place), else the first card. */
    @Test
    fun focus_returns_to_the_card_opened_last() {
        val rows = listOf(listOf("a", "b"), listOf("c", "d", "e"))
        assertEquals(1 to 2, focusTarget(rows, "e"))
        assertEquals(0 to 0, focusTarget(rows, "gone"))
        assertEquals(0 to 0, focusTarget(rows, null))
        assertNull(focusTarget(emptyList(), "e"))
    }

    /** Home's list positions outlive another screen, but start over when the views are opened anew (a reload, other libraries). */
    @Test
    fun list_positions_start_over_with_a_new_generation() {
        var made = 0
        val lists = Lists { made++ }
        lists.at(1)
        val column = lists.column
        val films = lists.row("Films")
        lists.at(1)
        assertEquals(column, lists.column)
        assertEquals(films, lists.row("Films"))
        lists.at(2)
        assertTrue(column != lists.column)
        assertTrue(films != lists.row("Films"))
    }

    @Test
    fun a_series_folder_is_above_its_season_folder() {
        assertEquals("/Series/Mr. Bean", seriesFolder("/Series/Mr. Bean/Season 1/ep.mkv"))
        assertEquals("/Series/Mr. Bean", seriesFolder("/Series/Mr. Bean/Specials/ep.mkv"))
        assertEquals("/Series/Mr. Bean", seriesFolder("/Series/Mr. Bean/S02/ep.mkv"))
        assertEquals("/Series/Mr. Bean", seriesFolder("/Series/Mr. Bean/ep.mkv"))
        assertEquals("", seriesFolder("ep.mkv"))
    }
}
