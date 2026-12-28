package app.versoreader.shared.playback

import androidx.compose.material3.ColorScheme
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.graphics.luminance
import app.versoreader.shared.core.CoverColors

/** The least contrast of text and icons with what is behind them. */
private const val TEXT_CONTRAST = 4.5f

/** How far a tinted background stays from black or white text, which leaves room for colored text on it. */
private const val BACKGROUND_CONTRAST = 11f

/** A filled control has no outline, so its fill must show its shape, as in the app's own palettes. */
private const val FILL_CONTRAST = 1.14f

private fun contrast(a: Color, b: Color): Float {
    val first = a.luminance()
    val second = b.luminance()
    return (maxOf(first, second) + 0.05f) / (minOf(first, second) + 0.05f)
}

/** This color moved toward [end] by [step] at a time until [enough]. */
private inline fun Color.toward(end: Color, step: Float, enough: (Color) -> Boolean): Color {
    var color = this
    var moved = 0f
    while (!enough(color) && moved < 1f) {
        moved = (moved + step).coerceAtMost(1f)
        color = lerp(this, end, moved)
    }
    return color
}

/** This color as light as it gets without paling: a dark cover's hue, fit to show on dark. */
private fun Color.lit(): Color {
    val most = maxOf(red, green, blue)
    return if (most > 0f) Color(red / most, green / most, blue / most) else Color.White
}

private val Color.chroma: Float get() = maxOf(red, green, blue) - minOf(red, green, blue)

/**
 * [base] tinted by a cover's [colors]: the background from its main color, the accent from its more
 * colorful one. Everything written keeps 4.5:1, whatever the cover. Without colors it is [base], and
 * a black background stays black.
 */
internal fun coverScheme(base: ColorScheme, colors: CoverColors?): ColorScheme {
    if (colors == null) return base
    val dominant = Color(0xFF000000.toInt() or colors.dominant)
    val muted = Color(0xFF000000.toInt() or colors.muted)
    val vivid = if (muted.chroma > dominant.chroma) muted else dominant
    val dark = base.background.luminance() < 0.5f
    val paper = if (dark) Color.Black else Color.White
    val ink = if (dark) Color.White else Color.Black
    val background = if (base.background == Color.Black) {
        base.background
    } else {
        (if (dark) lerp(base.background, dominant, 0.4f) else lerp(base.background, lerp(dominant, dominant.lit(), 0.5f), 0.2f))
            .toward(paper, 0.05f) { contrast(it, ink) >= BACKGROUND_CONTRAST }
    }
    val fill = lerp(background, vivid, 0.12f).toward(ink, 0.02f) { contrast(it, background) >= FILL_CONTRAST }
        .let { tinted ->
            // A strong cover color must not take the text's room on the fill.
            if (contrast(tinted, ink) >= TEXT_CONTRAST * 1.5f) tinted
            else background.toward(ink, 0.02f) { contrast(it, background) >= FILL_CONTRAST }
        }
    fun readable(color: Color) = color.toward(ink, 0.05f) {
        contrast(it, background) >= TEXT_CONTRAST && contrast(it, fill) >= TEXT_CONTRAST
    }
    val text = readable(lerp(ink, dominant, 0.12f))
    val quiet = readable(lerp(ink, dominant, 0.4f))
    val lit = if (dark) vivid.toward(vivid.lit(), 0.05f) { contrast(it, fill) >= TEXT_CONTRAST } else vivid
    val accent = readable(lit)
    return base.copy(
        background = background, onBackground = text, surface = background, onSurface = text,
        surfaceVariant = fill, onSurfaceVariant = quiet, surfaceTint = accent,
        surfaceContainerLowest = background, surfaceContainerLow = background, surfaceContainer = background,
        surfaceContainerHigh = fill, surfaceContainerHighest = fill, surfaceBright = fill, surfaceDim = background,
        primary = accent, onPrimary = background, primaryContainer = fill, onPrimaryContainer = accent,
        primaryFixed = accent, onPrimaryFixed = background,
        secondary = accent, onSecondary = background, secondaryContainer = fill, onSecondaryContainer = accent,
        tertiary = accent, onTertiary = background, tertiaryContainer = fill, onTertiaryContainer = accent,
        outline = quiet, outlineVariant = text.copy(alpha = 0.12f),
        inverseSurface = text, inverseOnSurface = background,
        error = readable(base.error), onError = background,
    )
}
