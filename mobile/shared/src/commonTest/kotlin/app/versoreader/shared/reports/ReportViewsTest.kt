package app.versoreader.shared.reports

import kotlin.test.Test
import kotlin.test.assertEquals

class ReportViewsTest {
    @Test
    fun logsAreCutIntoPiecesThatKeepEveryCharacter() {
        assertEquals(listOf("ab\ncd", "ef"), reportBlocks("ab\ncd\nef", limit = 5))
        assertEquals(listOf("ab", "cdefg", "h"), reportBlocks("ab\ncdefgh", limit = 5))
        // A character of two halves stays whole.
        assertEquals(listOf("abcd", "😀"), reportBlocks("abcd😀", limit = 5))
        assertEquals(emptyList(), reportBlocks(""))
    }
}
