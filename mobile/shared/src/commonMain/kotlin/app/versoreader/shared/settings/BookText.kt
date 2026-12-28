package app.versoreader.shared.settings

import androidx.compose.material3.LocalTextStyle
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.LineHeightStyle
import androidx.compose.ui.unit.em
import app.versoreader.shared.core.BookFont
import app.versoreader.shared.core.HighlightStyle
import app.versoreader.shared.core.TypographySettings
import app.versoreader.shared.design.BookFontFace
import app.versoreader.shared.design.FALLBACK_UNDERLINE
import app.versoreader.shared.design.rememberBookFontFace
import kotlin.math.roundToInt

/** About the interface typeface's own, which stands in for a font that isn't loaded. */
private const val FALLBACK_LINE_HEIGHT = 1.3f

/** The engine's own for a font without an x. */
private const val FALLBACK_X_HEIGHT = 0.5f

/** The engine's points are physical: 72 to an inch of 160 dp, whatever the system's font size. */
internal fun bookTextDp(sizePt: Float): Float = sizePt * 160f / 72f

/**
 * The engine's line height in pixels for a book without line heights of its own: [spacing] percent of the
 * font's natural height (`natural`, in em), not of its size.
 */
internal fun bookLineHeight(fontPx: Int, natural: Float, spacing: Int): Int =
    (fontPx * natural).roundToInt() * (1024 * spacing / 100) / 1024 // Its scale is in 1024ths, rounded down.

/** The thickness of a saved underline or strikethrough on a page of [dpi], as the reader's `MarkLook`. */
internal fun highlightLineThickness(dpi: Float): Int = (0.2f * dpi / 25.4f).roundToInt().coerceAtLeast(1) * 3 / 2

/**
 * The top of the line [style] draws in a line of text from [top] to [bottom], in pixels; null for a fill. The
 * same rule as verso-core's `Style::line`: at the font's underline offset, or through the middle of its x-height.
 */
internal fun highlightLineTop(
    style: HighlightStyle,
    top: Int,
    bottom: Int,
    baseline: Int,
    fontPx: Float,
    face: BookFontFace?,
    thickness: Int,
): Int? {
    val y = when (style) {
        HighlightStyle.Highlight -> return null
        HighlightStyle.Underline ->
            baseline + (fontPx * (face?.underline ?: FALLBACK_UNDERLINE)).roundToInt().coerceAtLeast(1)
        HighlightStyle.Strikethrough ->
            baseline - ((fontPx * (face?.xHeight ?: FALLBACK_X_HEIGHT)).roundToInt() + thickness) / 2
    }
    return y.coerceIn(top, maxOf(top, bottom - thickness))
}

/** Book text as the engine sets it with [typography], for the samples Compose draws. */
@Composable
internal fun bookTextStyle(typography: TypographySettings, fonts: List<BookFont>): TextStyle {
    val face = rememberBookFontFace(fonts.firstOrNull { it.name == effectiveTypeface(typography.font, false) })
    val density = LocalDensity.current
    val book = remember(face, typography, density) {
        val fontPx = (bookTextDp(typography.sizePt) * density.density).roundToInt()
        val linePx = bookLineHeight(fontPx, face?.lineHeight ?: FALLBACK_LINE_HEIGHT, typography.lineSpacing)
        TextStyle(
            fontFamily = face?.family,
            fontWeight = FontWeight(typography.weight.coerceIn(1, 1000)),
            fontSize = with(density) { fontPx.toFloat().toSp() },
            // In em, since the system's font scaling isn't linear in sp. Compose rounds a line up to whole pixels.
            lineHeight = ((linePx - 0.5f) / fontPx).em,
            // Every line gets its whole height, the first and last too, with the letters in its middle.
            lineHeightStyle = LineHeightStyle(LineHeightStyle.Alignment.Center, LineHeightStyle.Trim.None),
        )
    }
    return LocalTextStyle.current.merge(book)
}
