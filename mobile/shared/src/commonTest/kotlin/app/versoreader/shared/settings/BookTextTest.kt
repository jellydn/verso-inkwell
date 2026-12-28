package app.versoreader.shared.settings

import app.versoreader.shared.core.HighlightStyle
import kotlin.test.Test
import kotlin.test.assertEquals

class BookTextTest {
    @Test
    fun lineSpacingScalesTheFontsNaturalHeightAsTheEngineDoes() {
        // Font pixels, natural height in em, spacing; Literata's natural height is 1.485 em.
        for ((given, line) in listOf(
            Triple(41, 1.485f, 100) to 61,
            Triple(41, 1.485f, 120) to 73,
            Triple(41, 1f, 120) to 49,
        )) assertEquals(line, bookLineHeight(given.first, given.second, given.third), "$given")
    }

    @Test
    fun savedLinesFollowTheFontAsTheEngineDrawsThem() {
        // The fallback metrics: an underline 0.125 em below the baseline, an x of 0.5 em. The line box is 73 px.
        fun top(style: HighlightStyle, bottom: Int = 73) =
            highlightLineTop(style, top = 0, bottom, baseline = 50, fontPx = 40f, face = null, thickness = 4)
        assertEquals(null, top(HighlightStyle.Highlight))
        assertEquals(55, top(HighlightStyle.Underline))
        assertEquals(38, top(HighlightStyle.Strikethrough))
        assertEquals(52, top(HighlightStyle.Underline, bottom = 56), "kept inside a tight line")
        assertEquals(4, highlightLineThickness(420f))
    }
}
