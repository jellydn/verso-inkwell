package app.versoreader.shared.design

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorMatrix
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import app.versoreader.shared.core.HighlightColor

/** The dot a colour picker shows for [color]: the saved-passages cue's swatch. */
internal fun highlightSwatch(color: HighlightColor): Color = when (color) {
    HighlightColor.Yellow -> Color(0xFFFDD835)
    HighlightColor.Orange -> Color(0xFFFB8C00)
    HighlightColor.Blue -> Color(0xFF64B5F6)
    HighlightColor.Pink -> Color(0xFFF06292)
    HighlightColor.Green -> Color(0xFF66BB6A)
}

/**
 * The fill a saved highlight paints under its text, for the light or dark
 * page ([dark]); the same values `verso-core`'s `Tint` uses, so a preview
 * shows what the page will.
 */
internal fun highlightFill(color: HighlightColor, dark: Boolean): Color = when (color) {
    HighlightColor.Yellow -> if (dark) Color(0xFF917000) else Color(0xFFFFD830)
    HighlightColor.Orange -> if (dark) Color(0xFFAC4C00) else Color(0xFFFFB87A)
    HighlightColor.Blue -> if (dark) Color(0xFF1458D0) else Color(0xFFA0D0FF)
    HighlightColor.Pink -> if (dark) Color(0xFFA02070) else Color(0xFFFFAAD5)
    HighlightColor.Green -> if (dark) Color(0xFF187A14) else Color(0xFFA0EB6E)
}

/** The line an underline or strikethrough paints; the same `Tint` values as [highlightFill]. */
internal fun highlightLine(color: HighlightColor, dark: Boolean): Color = when (color) {
    HighlightColor.Yellow -> if (dark) Color(0xFFF0C828) else Color(0xFFC89600)
    HighlightColor.Orange -> if (dark) Color(0xFFFF9632) else Color(0xFFE66E00)
    HighlightColor.Blue -> if (dark) Color(0xFF6EAAFF) else Color(0xFF1E64DC)
    HighlightColor.Pink -> if (dark) Color(0xFFFF78BE) else Color(0xFFD23282)
    HighlightColor.Green -> if (dark) Color(0xFF78D26E) else Color(0xFF28963C)
}

/**
 * What a readaloud's spoken sentence is filled with: multiplied into a light page and screened onto a [dark]
 * one, so it still shows over a saved highlight of its color. No [color] is the app's [accent].
 */
internal fun narrationFill(color: HighlightColor?, accent: Color, dark: Boolean): Color = when (color) {
    HighlightColor.Yellow -> if (dark) Color(0xFF684C00) else Color(0xFFFFD628)
    HighlightColor.Orange -> if (dark) Color(0xFF762C00) else Color(0xFFFFB25A)
    HighlightColor.Blue -> if (dark) Color(0xFF083C96) else Color(0xFF91C8FF)
    HighlightColor.Pink -> if (dark) Color(0xFF700E48) else Color(0xFFFFA0CD)
    HighlightColor.Green -> if (dark) Color(0xFF084E0E) else Color(0xFF96E26E)
    null -> if (dark) {
        accent.vivid().toward(Color.Black) { it.luminance() <= 0.045f }
    } else {
        accent.vivid().toward(Color.White) { it.luminance() >= 0.55f }
    }
}

/**
 * The letters of a readaloud's spoken sentence on [paper], deeper or lighter than [highlightLine], which is
 * too faint to read. No [color] is the app's [accent], whose mode may be the opposite of the paper's.
 */
internal fun narrationInk(color: HighlightColor?, accent: Color, paper: Color): Color {
    val dark = paper.luminance() < 0.5f
    return when (color) {
        HighlightColor.Yellow -> if (dark) Color(0xFFF0C828) else Color(0xFF7A5C00)
        HighlightColor.Orange -> if (dark) Color(0xFFFF9632) else Color(0xFFA84300)
        HighlightColor.Blue -> if (dark) Color(0xFF5A9CFF) else Color(0xFF1450C8)
        HighlightColor.Pink -> if (dark) Color(0xFFFF78BE) else Color(0xFFB01468)
        HighlightColor.Green -> if (dark) Color(0xFF78D26E) else Color(0xFF14702C)
        // A dark page's ink can be as pale as a dark mode's accent, so there it is made vivid first.
        null -> if (dark) {
            accent.vivid().toward(Color.White) { contrastRatio(it, paper) >= 6f }
        } else {
            accent.toward(Color.Black) { contrastRatio(it, paper) >= 4.6f }
        }
    }
}

/**
 * Turns a page's [ink] into [target] and leaves its [paper], with the shades between them, for smooth letter
 * edges. How far a pixel is from the paper is told by its luma: saved highlights' fills are all about as
 * light, so none of them comes near the letters. Half of a pixel's own color stays, to tell the fills apart.
 */
internal fun inkMatrix(ink: Color, paper: Color, target: Color): ColorMatrix {
    val weights = floatArrayOf(0.3f, 0.59f, 0.11f)
    val from = floatArrayOf(paper.red, paper.green, paper.blue)
    val inks = floatArrayOf(ink.red, ink.green, ink.blue)
    val to = floatArrayOf(target.red, target.green, target.blue)
    val matrix = ColorMatrix()
    val span = (0..2).fold(0f) { sum, i -> sum + weights[i] * (inks[i] - from[i]) }
    if (span == 0f) return matrix
    for (row in 0..2) {
        val change = (to[row] - from[row] - OWN_COLOR * (inks[row] - from[row])) / span
        var offset = from[row]
        for (column in 0..2) {
            val part = change * weights[column] + if (row == column) OWN_COLOR else 0f
            matrix[row, column] = part
            offset -= part * from[column]
        }
        matrix[row, 4] = offset * 255f
    }
    return matrix
}

private const val OWN_COLOR = 0.5f

/** This hue with most of its gray taken out, as bright as it gets. */
private fun Color.vivid(): Color {
    val gray = minOf(red, green, blue) * 0.7f
    val top = maxOf(red, green, blue) - gray
    return if (top <= 0f) this else Color((red - gray) / top, (green - gray) / top, (blue - gray) / top)
}

/** The first color on the way to [end] that is [enough]. */
private inline fun Color.toward(end: Color, enough: (Color) -> Boolean): Color {
    for (step in 0 until 40) lerp(this, end, step / 40f).let { if (enough(it)) return it }
    return end
}

private fun contrastRatio(one: Color, other: Color): Float {
    val (low, high) = listOf(one.luminance(), other.luminance()).sorted()
    return (high + 0.05f) / (low + 0.05f)
}

/** The app's own colour as a first choice beside the highlight colours. */
internal class AccentDot(val label: String, val onPick: () -> Unit)

/**
 * A row of 48 dp colour dots, the selected one ringed. The reader's sheets
 * and Settings share it; each dot names its colour. With [accent], no colour
 * [selected] is the app's own.
 */
@Composable
internal fun HighlightColorDots(
    selected: HighlightColor?,
    labels: (HighlightColor) -> String,
    onPick: (HighlightColor) -> Unit,
    modifier: Modifier = Modifier,
    accent: AccentDot? = null,
) {
    Row(
        modifier = modifier.selectableGroup(),
        // Six dots touch, to fit a narrow phone.
        horizontalArrangement = Arrangement.spacedBy(if (accent == null) 4.dp else 0.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        // Share a short row evenly so the last color always gets a target.
        val dot = if (accent != null) Modifier.weight(1f, fill = false) else Modifier
        if (accent != null) ColorDot(MaterialTheme.colorScheme.primary, selected == null, accent.label, dot, accent.onPick)
        HighlightColor.entries.forEach { color ->
            ColorDot(highlightSwatch(color), color == selected, labels(color), dot) { onPick(color) }
        }
    }
}

@Composable
private fun ColorDot(color: Color, picked: Boolean, label: String, modifier: Modifier, onPick: () -> Unit) {
    Box(
        modifier = modifier
            .size(48.dp)
            .clip(CircleShape)
            .selectable(selected = picked, role = Role.RadioButton, onClick = onPick)
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Box(
            modifier = Modifier
                .size(26.dp)
                .clip(CircleShape)
                .background(color)
                .border(
                    width = if (picked) 3.dp else 1.dp,
                    color = if (picked) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.outline,
                    shape = CircleShape,
                ),
        )
    }
}
