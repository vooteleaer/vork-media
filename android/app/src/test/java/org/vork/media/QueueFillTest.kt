package org.vork.media

import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Test

private fun track(id: String, file: Boolean = true) = Item(
    id = id, kind = Kind.BOOK, name = id, sort = "", parent = null, year = null, index = null, parentIndex = null,
    seriesId = null, seriesName = null, seasonName = null, albumName = "1984", artistName = null, durationMs = null,
    file = if (file) MediaFile("b", "c-$id:1", 1, "mp3", "audio/mpeg", "/B/$id.mp3") else null,
    subtitles = emptyList(), image = null, backdrop = null,
)

private class Fake(vararg ids: String) : QueueTarget {
    val list = ids.toMutableList()
    override fun ids() = list.toList()
    override fun append(items: List<Item>) {
        list += items.map { it.id }
    }
}

class QueueFillTest {
    /** The rest goes to whatever player plays the queue then (the session's, the activity may be gone), as each item resolves. */
    @Test
    fun the_rest_goes_to_the_player_playing_the_head_then() {
        val target = Fake("p1")
        var asked = 0
        val n = runBlocking {
            fillQueue("p1", { listOf(track("p2"), track("x", file = false), track("p3")) }, { it.copy(name = "resolved") }) { asked++; target }
        }
        assertEquals(2, n)
        assertEquals(listOf("p1", "p2", "p3"), target.list)
        assertEquals("the player is asked for once the rest is read", 1, asked)
    }

    @Test
    fun nothing_goes_to_a_player_playing_something_else_or_none() {
        val other = Fake("a1", "a2")
        assertEquals(0, runBlocking { fillQueue("p1", { listOf(track("p2")) }, { it }) { other } })
        assertEquals(listOf("a1", "a2"), other.list)
        assertEquals(0, runBlocking { fillQueue("p1", { listOf(track("p2")) }, { it }) { null } })
    }

    @Test
    fun items_are_resolved_before_they_go() {
        val target = Fake("p1")
        var seen = listOf<String>()
        val t = object : QueueTarget by target {
            override fun append(items: List<Item>) {
                seen = items.map { it.name }
                target.append(items)
            }
        }
        runBlocking { fillQueue("p1", { listOf(track("p2")) }, { it.copy(name = "kept") }) { t } }
        assertEquals(listOf("kept"), seen)
    }
}
