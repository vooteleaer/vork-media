package org.vork.media

import org.junit.Assert.assertEquals
import org.junit.Test

class LibrariesTest {
    @Test
    fun withWritableMarksOnlyTheNamedLibrary() {
        val libs = listOf(Lib("music"), Lib("photos"))
        assertEquals(listOf(Lib("music", true), Lib("photos")), withWritable(libs, "music", true))
        assertEquals(listOf(Lib("music"), Lib("photos", false)), withWritable(libs, "photos", false))
    }

    @Test
    fun aLibraryIsNotKnownWritableUntilAsked() {
        assertEquals(null, Lib("music").writable)
    }

    @Test
    fun withWritableLeavesTheListWhenTheLibraryIsGone() {
        // The libraries were read again meanwhile and this one isn't among them.
        val libs = listOf(Lib("photos"))
        assertEquals(libs, withWritable(libs, "music", true))
    }
}
