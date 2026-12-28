package app.versoreader.shared.design

import androidx.compose.material3.ColorScheme
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorMatrix
import androidx.compose.ui.graphics.colorspace.ColorSpaces
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.graphics.luminance
import app.versoreader.shared.core.CollectionPreviews
import app.versoreader.shared.core.CoverColors
import app.versoreader.shared.core.HighlightColor
import app.versoreader.shared.core.Theme
import app.versoreader.shared.covers.titleCoverColors
import app.versoreader.shared.home.heroColors
import app.versoreader.shared.library.groupTileColors
import app.versoreader.shared.playback.coverScheme
import app.versoreader.shared.reader.barAlpha
import app.versoreader.shared.reader.syncCardSurface
import app.versoreader.shared.reader.readerColorScheme
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow
import kotlin.math.sqrt
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertSame
import kotlin.test.assertTrue

class ThemeContrastTest {
    private fun linear(channel: Float): Double {
        val value = channel.toDouble()
        return if (value <= 0.04045) value / 12.92 else ((value + 0.055) / 1.055).pow(2.4)
    }

    private fun luminance(color: Color): Double =
        0.2126 * linear(color.red) + 0.7152 * linear(color.green) + 0.0722 * linear(color.blue)

    private fun contrast(foreground: Color, background: Color): Double {
        val first = luminance(foreground)
        val second = luminance(background)
        return (max(first, second) + 0.05) / (min(first, second) + 0.05)
    }

    private fun assertContrast(foreground: Color, background: Color, minimum: Double, label: String) {
        val ratio = contrast(foreground, background)
        assertTrue(ratio >= minimum, "$label contrast is $ratio, below $minimum")
    }

    @Test
    fun everyReadingThemeMeetsReadableContrast() {
        for (theme in Theme.entries) {
            val colors = paperPreviewColors(theme)
            assertContrast(colors.text, colors.background, 7.0, "$theme text")
            if (theme != Theme.Light && theme != Theme.Sepia) {
                assertNotNull(colors.link, "$theme sets a link colour")
            }
            colors.link?.let { assertContrast(it, colors.background, 4.5, "$theme link") }
        }
    }

    /** A theme left out of the rows could not be picked. */
    @Test
    fun thePickersListEveryReadingThemeOnceAsLightOrDark() {
        assertEquals(Theme.entries.sortedBy { it.ordinal }, paperRows.flatten().sortedBy { it.ordinal })
        val (light, dark) = paperRows
        for (theme in light) assertTrue(luminance(paperPreviewColors(theme).background) > 0.5, "$theme is light")
        for (theme in dark) assertTrue(luminance(paperPreviewColors(theme).background) < 0.5, "$theme is dark")
    }

    /** The sync card asks over the page in every reading paper, and its pill is its inverse. */
    @Test
    fun syncOverlayStaysReadableInEveryReadingTheme() {
        for (theme in Theme.entries) {
            val paper = paperPreviewColors(theme)
            val ink = if (theme == Theme.Light) Color(0xFF191922) else paper.text
            val card = syncCardSurface(paper.background, ink)
            assertContrast(ink, card, 4.5, "$theme sync card text")
            assertContrast(paper.background, ink, 4.5, "$theme sync pill text")
        }
    }

    /** Black and white are the worst a page can put behind a bar: every other color falls between. */
    @Test
    fun readerBarsStayReadableOverAnyPageInEveryTheme() {
        for (palette in Palette.entries) {
            for (mode in listOf(InterfaceMode.Light, InterfaceMode.Dark, InterfaceMode.Black)) {
                for (theme in Theme.entries) {
                    val scheme = readerColorScheme(theme, interfaceScheme(palette, mode, systemDark = false))
                    val bar = scheme.surface.copy(alpha = barAlpha(scheme))
                    for (page in listOf(Color.Black, Color.White)) {
                        val behind = bar.compositeOver(page)
                        assertContrast(scheme.onSurface, behind, 4.5, "$palette $mode $theme bar text")
                        assertContrast(scheme.onSurfaceVariant, behind, 4.5, "$palette $mode $theme quiet bar text")
                    }
                }
            }
        }
        val modern = interfaceScheme(Palette.Modern, InterfaceMode.Light, systemDark = false)
        assertTrue(barAlpha(modern) < 1f, "a theme with contrast to spare is see-through")
        assertEquals(1f, barAlpha(modern.copy(onSurfaceVariant = Color(0xFF747474))), "one without stays opaque")
    }

    /**
     * The drawn title cover sits on the tile behind it, so both must separate in
     * every theme; on a reading page the card or its outline must, whichever
     * holds when the app's mode and the reading theme differ.
     */
    @Test
    fun drawnTitleCoversStandOutFromEveryGroupTile() {
        for (palette in Palette.entries) {
            for (mode in listOf(InterfaceMode.Light, InterfaceMode.Dark, InterfaceMode.Black)) {
                val scheme = interfaceScheme(palette, mode, systemDark = false)
                val (card, ink) = titleCoverColors(scheme)
                assertContrast(ink, card, 4.5, "$palette $mode title cover letter")
                for (previews in CollectionPreviews.entries) {
                    for (tile in groupTileColors(previews, scheme)) {
                        assertContrast(card, tile, 4.5, "$palette $mode title cover against a $previews tile")
                    }
                }
                // Black and white are the worst a page can put behind the cover.
                for (page in listOf(Color.Black, Color.White)) {
                    assertTrue(
                        contrast(card, page) >= 4.5 || contrast(ink, page) >= 4.5,
                        "$palette $mode title cover neither card nor outline separates from $page",
                    )
                }
            }
        }
    }

    /** Home's card is the app's own background, so its parts must read on that. */
    @Test
    fun homeCardReadsOnTheAppBackgroundInEveryTheme() {
        for (palette in Palette.entries) {
            for (mode in listOf(InterfaceMode.Light, InterfaceMode.Dark, InterfaceMode.Black)) {
                val scheme = interfaceScheme(palette, mode, systemDark = false)
                val hero = heroColors(scheme)
                val label = "$palette $mode Home card"
                assertEquals(scheme.background, hero.card, "$label color")
                assertContrast(hero.accent, hero.card, 4.5, "$label label and pin")
                assertContrast(hero.title, hero.card, 4.5, "$label title and percent")
                assertContrast(hero.author, hero.card, 4.5, "$label author")
                assertContrast(hero.accent, hero.track, 3.0, "$label progress bar")
            }
        }
    }

    private fun ColorMatrix.applied(color: Color): Color {
        fun row(row: Int): Float {
            val sum = this[row, 0] * color.red + this[row, 1] * color.green + this[row, 2] * color.blue
            return (sum + this[row, 4] / 255f).coerceIn(0f, 1f)
        }
        return Color(row(0), row(1), row(2))
    }

    private fun apart(one: Color, other: Color): Float {
        val (a, b) = listOf(one, other).map { it.convert(ColorSpaces.Oklab) }
        return sqrt((a.red - b.red).pow(2) + (a.green - b.green).pow(2) + (a.blue - b.blue).pow(2))
    }

    private fun forEverySpokenColor(check: (Theme, HighlightColor?, Color) -> Unit) {
        val accents = Palette.entries.flatMap { palette ->
            listOf(InterfaceMode.Light, InterfaceMode.Dark).map { interfaceScheme(palette, it, systemDark = false).primary }
        }
        for (theme in Theme.entries) {
            for (color in HighlightColor.entries) check(theme, color, Color.Red)
            for (accent in accents) check(theme, null, accent)
        }
    }

    /** The accent too, which can come from an app mode opposite to the paper. */
    @Test
    fun spokenLettersReadAndDifferFromTheInkOnEveryPaper() = forEverySpokenColor { theme, color, accent ->
        val paper = paperPreviewColors(theme)
        val dark = paper.background.luminance() < 0.5f
        val label = "$theme ${color ?: accent}"
        val target = narrationInk(color, accent, paper.background)
        assertContrast(target, paper.background, 4.5, "$label letters")
        assertTrue(apart(target, paper.text) >= 0.1f, "$label is ${apart(target, paper.text)} from the ink")
        val matrix = inkMatrix(paper.text, paper.background, target)
        assertTrue(apart(matrix.applied(paper.text), target) < 0.01f, "$label ink takes the color")
        assertTrue(apart(matrix.applied(paper.background), paper.background) < 0.01f, "$label paper stays")
        for (saved in HighlightColor.entries) {
            val (page, ink) = listOf(paper.background, paper.text).map { savedOver(it, highlightFill(saved, dark), dark) }
            // On dark papers a saved highlight leaves the ink itself little contrast.
            val minimum = if (dark) min(2.1, contrast(ink, page) * 0.85) else 3.2
            assertContrast(matrix.applied(ink), matrix.applied(page), minimum, "$label letters on saved $saved")
        }
    }

    /** Both the paper and the ink take the fill, as they do on the page. */
    @Test
    fun spokenFillsKeepTheTextReadableAndShowOverASavedHighlight() = forEverySpokenColor { theme, color, accent ->
        val paper = paperPreviewColors(theme)
        val dark = paper.background.luminance() < 0.5f
        val fill = narrationFill(color, accent, dark)
        fun filled(under: Color) = if (dark) {
            Color(1 - (1 - under.red) * (1 - fill.red), 1 - (1 - under.green) * (1 - fill.green), 1 - (1 - under.blue) * (1 - fill.blue))
        } else {
            Color(under.red * fill.red, under.green * fill.green, under.blue * fill.blue)
        }
        val label = "$theme ${color ?: accent} fill"
        assertContrast(filled(paper.text), filled(paper.background), if (dark) 3.7 else 5.0, label)
        if (color != null) {
            val saved = savedOver(paper.background, highlightFill(color, dark), dark)
            assertTrue(apart(filled(saved), saved) >= 0.07f, "$label is ${apart(filled(saved), saved)} from a saved one")
        }
    }

    /** A saved highlight's fill, as `verso-core` paints it. */
    private fun savedOver(under: Color, fill: Color, dark: Boolean): Color {
        fun pick(a: Float, b: Float) = if (dark) max(a, b) else min(a, b)
        return Color(pick(under.red, fill.red), pick(under.green, fill.green), pick(under.blue, fill.blue))
    }

    private fun assertReadable(scheme: ColorScheme, label: String) {
        // A filled control has no outline, so the fill itself must show its shape.
        assertContrast(scheme.primaryContainer, scheme.surface, 1.14, "$label fill/surface")
        assertContrast(scheme.onSurface, scheme.surface, 4.5, "$label onSurface/surface")
        assertContrast(scheme.onSurface, scheme.surfaceVariant, 4.5, "$label onSurface/surfaceVariant")
        assertContrast(scheme.onSurfaceVariant, scheme.surface, 4.5, "$label onSurfaceVariant/surface")
        assertContrast(scheme.onSurfaceVariant, scheme.surfaceVariant, 4.5, "$label onSurfaceVariant/surfaceVariant")
        assertContrast(scheme.primary, scheme.surface, 4.5, "$label primary/surface")
        assertContrast(scheme.primary, scheme.primaryContainer, 4.5, "$label primary/primaryContainer")
        assertContrast(scheme.onPrimary, scheme.primary, 4.5, "$label onPrimary/primary")
        assertContrast(scheme.onAccentFill, scheme.accentFill, 4.5, "$label onAccentFill/accentFill")
        assertContrast(scheme.accentFill, scheme.surface, 3.0, "$label accentFill/surface")
        assertContrast(scheme.onPrimaryContainer, scheme.primaryContainer, 4.5, "$label onPrimaryContainer/primaryContainer")
        assertContrast(scheme.inverseOnSurface, scheme.inverseSurface, 4.5, "$label inverseOnSurface/inverseSurface")
    }

    private val modes = listOf(InterfaceMode.Light, InterfaceMode.Dark, InterfaceMode.Black)

    @Test
    fun everyAppPaletteMeetsReadableContrastInEveryMode() {
        for (palette in Palette.entries) {
            for (mode in modes) assertReadable(interfaceScheme(palette, mode, systemDark = false), "$palette $mode")
        }
    }

    /** Whatever the cover, also a single flat color. */
    @Test
    fun thePlayerStaysReadableInEveryCoversColorsAndKeepsTheAppsWithoutACover() {
        val steps = listOf(0x00, 0x40, 0x80, 0xC0, 0xFF)
        val covers = steps.flatMap { r -> steps.flatMap { g -> steps.map { b -> (r shl 16) or (g shl 8) or b } } }
        for (palette in Palette.entries) {
            for (mode in modes) {
                val app = interfaceScheme(palette, mode, systemDark = false)
                assertSame(app, coverScheme(app, null))
                covers.forEachIndexed { index, dominant ->
                    val colors = CoverColors(dominant, covers[(index * 37 + 11) % covers.size])
                    val scheme = coverScheme(app, colors)
                    assertReadable(scheme, "$palette $mode $colors")
                    assertContrast(scheme.error, scheme.surface, 4.5, "$palette $mode $colors error/surface")
                }
            }
        }
    }
}
