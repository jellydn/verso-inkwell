package app.versoreader.shared.reader

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.ClipOp
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.clipPath
import androidx.compose.ui.graphics.isSupported
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.isTraversalGroup
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import app.versoreader.shared.core.AudioPlayer
import app.versoreader.shared.core.CueGeometry
import app.versoreader.shared.core.HighlightColor
import app.versoreader.shared.core.PlaybackProblem
import app.versoreader.shared.core.ReadaloudHighlight
import app.versoreader.shared.core.SleepTimer
import app.versoreader.shared.design.IconButton
import app.versoreader.shared.design.Layout
import app.versoreader.shared.design.Space
import app.versoreader.shared.design.VersoIcons
import app.versoreader.shared.design.highlightLine
import app.versoreader.shared.design.inkMatrix
import app.versoreader.shared.design.narrationFill
import app.versoreader.shared.design.narrationInk
import app.versoreader.shared.i18n.tr
import app.versoreader.shared.playback.SoundActions
import kotlin.math.roundToInt

/** The narration's controls in the reader. */
class ReadaloudActions(
    val onPlayOrPause: () -> Unit = {},
    val onSkipBack: () -> Unit = {},
    val onSkipForward: () -> Unit = {},
    /** Shows the player in place of the pages, at the same sentence. */
    val onListenOnly: () -> Unit = {},
    val onClose: () -> Unit = {},
    val onSync: () -> Unit = {},
    /** Plays from the selected text. */
    val onPlaySelection: () -> Unit = {},
    /** Opens the Readaloud sheet, or one of its pages. */
    val onSheet: (ReaderSheet) -> Unit = {},
    /** The player, for that sheet's speed and sleep timer. */
    val player: NarrationPlayer? = null,
    /** Changes a row of `readaloudRows`. */
    val onChoice: (row: String, value: String) -> Unit = { _, _ -> },
    val onToggle: (row: String, on: Boolean) -> Unit = { _, _ -> },
    val onRange: (row: String, value: Int) -> Unit = { _, _ -> },
    val onAudioSettings: () -> Unit = {},
)

/** The app's player and its sleep timer, and what changes how it sounds. */
class NarrationPlayer(val player: AudioPlayer, val timer: SleepTimer, val sound: SoundActions)

/**
 * What the sentence spoken now, of these [cues], is marked with: these areas, in page pixels, in or around
 * which [style] paints.
 */
internal data class NarrationMark(val cues: List<Int>, val style: ReadaloudHighlight, val areas: List<Rect>)

/** An underline's thickness, and how far a tint reaches past a line's ends. */
internal val NARRATION_LINE = 2.5.dp
internal val NARRATION_PADDING = 3.dp

/**
 * The mark for [shape]. An underline runs below the letters' own, where a saved
 * underline is drawn, so both stay visible on one sentence. A tint reaches [padding] past the text where a line
 * starts or ends, but not into the sentence beside it.
 */
internal fun narrationMark(
    shape: CueGeometry,
    style: ReadaloudHighlight,
    thickness: Float,
    padding: Float,
): NarrationMark =
    NarrationMark(
        shape.cues,
        style,
        shape.rects.mapIndexed { index, rect ->
            val area = Rect(
                rect.x.toFloat(), rect.y.toFloat(), (rect.x + rect.width).toFloat(), (rect.y + rect.height).toFloat(),
            )
            if (style == ReadaloudHighlight.Tint) {
                val ends = shape.ends.getOrNull(index) ?: return@mapIndexed area
                return@mapIndexed area.copy(
                    left = if (ends.left) area.left - padding else area.left,
                    right = if (ends.right) area.right + padding else area.right,
                )
            }
            if (style != ReadaloudHighlight.Underline) return@mapIndexed area
            val top = shape.lines.getOrNull(index)?.let { it.baseline + it.underline + thickness } ?: (area.bottom - thickness)
            area.copy(top = top, bottom = top + thickness)
        },
    )

/** What a mark is painted with, made once for its [color], or the [accent], and the page's [paper] and [ink]. */
internal class NarrationPaint(color: HighlightColor?, accent: Color, val paper: Color, ink: Color) {
    val light = paper.luminance() > 0.5f
    // Before Android 10, Multiply falls back to SrcOver and hides the letters.
    val fillBlend = when {
        !light -> BlendMode.Screen
        BlendMode.Multiply.isSupported() -> BlendMode.Multiply
        else -> BlendMode.Modulate
    }
    val fill = narrationFill(color, accent, dark = !light)
    val line = color?.let { highlightLine(it, dark = !light) } ?: accent
    val letters = ColorFilter.colorMatrix(inkMatrix(ink, paper, narrationInk(color, accent, paper)))
}

/** Paints [motion]'s current mark over the page, whose saved highlights show through. [page] is that page's own picture. */
internal fun DrawScope.drawNarration(
    motion: NarrationMotion,
    viewport: ReaderViewport,
    paint: NarrationPaint,
    page: ImageBitmap?,
    /** Rebuilt here; kept by the caller so a slide makes no path each frame. */
    shape: LineShapePath,
) {
    val style = motion.style ?: return
    val left = viewport.left.toFloat()
    val top = viewport.top.toFloat()
    val origin = Offset(left, top)
    // One shape: where areas cross on their way to the next sentence, a tint must not double.
    fun merged(grow: Float): Path {
        shape.lines.clear()
        motion.forEachArea { areaLeft, areaTop, areaRight, areaBottom ->
            shape.lines.add(
                areaLeft + left - grow, areaTop + top - grow,
                areaRight + left + grow, areaBottom + top + grow,
            )
        }
        return shape.build(LINE_CORNER_DP.dp.toPx())
    }
    when (style) {
        // Under the ink on light paper and over dark paper: the letters keep their contrast.
        ReadaloudHighlight.Tint -> {
            drawPath(merged(0f), paint.fill, blendMode = paint.fillBlend)
        }
        // The same pixels again in another color. Where areas cross they are only drawn twice.
        ReadaloudHighlight.Text -> if (page != null) {
            motion.forEachArea { areaLeft, areaTop, areaRight, areaBottom ->
                val x = areaLeft.roundToInt().coerceIn(0, page.width)
                val y = areaTop.roundToInt().coerceIn(0, page.height)
                val size = IntSize(
                    areaRight.roundToInt().coerceIn(x, page.width) - x,
                    areaBottom.roundToInt().coerceIn(y, page.height) - y,
                )
                if (size.width == 0 || size.height == 0) return@forEachArea
                drawImage(
                    image = page,
                    srcOffset = IntOffset(x, y),
                    srcSize = size,
                    dstOffset = IntOffset(viewport.left + x, viewport.top + y),
                    dstSize = size,
                    colorFilter = paint.letters,
                    filterQuality = FilterQuality.None,
                )
            }
        }
        ReadaloudHighlight.Underline -> {
            motion.forEachArea { areaLeft, areaTop, areaRight, areaBottom ->
                val height = areaBottom - areaTop
                drawRoundRect(
                    paint.line,
                    Offset(areaLeft + left, areaTop + top),
                    Size(areaRight - areaLeft, height),
                    CornerRadius(height / 2),
                )
            }
        }
        ReadaloudHighlight.Dim -> {
            clipPath(merged(2.dp.toPx()), ClipOp.Difference) {
                val screen = Size(viewport.screen.width.toFloat(), viewport.screen.height.toFloat())
                drawRect(paint.paper.copy(alpha = 0.6f), origin, screen)
            }
        }
    }
}

/** Whether the page has room for the way back to the audio's place, when there is one. */
internal fun showsSyncPill(state: ReaderUiState, annotations: ReaderAnnotationUi): Boolean =
    state.search == null && !coversPage(state, annotations) &&
        !(syncOfferLayerShown(state, annotations) && syncOfferHidesReturn(state.offerForm))

/** What the controls show; not the place, which changes twice a second. */
private data class NarrationView(val open: Boolean, val active: Boolean, val problem: PlaybackProblem?)

/**
 * Play, the skips and the way to the player, in one direction as every player has them. Without a book in the
 * player only Play and the way there do something, and there is nothing to close.
 */
@Composable
internal fun NarrationControls(
    readaloud: () -> ReadaloudState?,
    skipBackSecs: Int,
    skipForwardSecs: Int,
    actions: ReadaloudActions,
    modifier: Modifier = Modifier,
) {
    val view by remember(readaloud) {
        derivedStateOf {
            readaloud()?.playback.let { NarrationView(it != null, it?.active == true, it?.problem) }
        }
    }
    val label = tr("reader-narration")
    CompositionLocalProvider(LocalLayoutDirection provides LayoutDirection.Ltr) {
        BoxWithConstraints(modifier.fillMaxWidth()) {
            // Give up the centering spacer and then the gaps before narrowing all six buttons equally.
            val centered = maxWidth >= Layout.touchTarget * 7 + Space.m * 2
            val gap = ((maxWidth - Layout.touchTarget * 6) / 2).coerceIn(0.dp, Space.m)
            val button = Modifier.size(minOf(Layout.touchTarget, maxWidth / 6), Layout.touchTarget)
            Row(
                Modifier.fillMaxWidth().semantics {
                    isTraversalGroup = true
                    contentDescription = label
                },
                verticalAlignment = Alignment.CenterVertically,
            ) {
                IconButton(onClick = actions.onListenOnly, modifier = button) {
                    Icon(VersoIcons.Headphones, contentDescription = tr("reader-listen-only"))
                }
                IconButton(
                    onClick = { actions.onSheet(ReaderSheet.Readaloud) },
                    modifier = button,
                ) {
                    Icon(VersoIcons.Sliders, contentDescription = tr("reader-readaloud-options"))
                }
                Row(
                    Modifier.weight(1f),
                    horizontalArrangement = Arrangement.spacedBy(gap, Alignment.CenterHorizontally),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    val problem = view.problem
                    if (problem != null) {
                        Text(
                            text = tr(problem.messageId),
                            modifier = Modifier.weight(1f).semantics { liveRegion = LiveRegionMode.Polite },
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.error,
                            maxLines = 3,
                            overflow = TextOverflow.Ellipsis,
                        )
                    } else {
                        IconButton(
                            onClick = actions.onSkipBack,
                            enabled = view.open,
                            modifier = button,
                        ) {
                            Icon(VersoIcons.SkipBack, contentDescription = tr("audio-skip-back", skipBackSecs.toLong()))
                        }
                    }
                    IconButton(onClick = actions.onPlayOrPause, modifier = button) {
                        Icon(
                            if (view.active) VersoIcons.Pause else VersoIcons.Play,
                            contentDescription = tr(if (view.active) "audio-pause" else "audio-play"),
                            tint = MaterialTheme.colorScheme.primary,
                        )
                    }
                    if (problem == null) {
                        IconButton(
                            onClick = actions.onSkipForward,
                            enabled = view.open,
                            modifier = button,
                        ) {
                            Icon(
                                VersoIcons.SkipForward,
                                contentDescription = tr("audio-skip-forward", skipForwardSecs.toLong()),
                            )
                        }
                    }
                }
                // Weighs as much as the two buttons at the start, so Play stays in the middle.
                if (centered && view.problem == null) Box(button)
                if (view.open) {
                    IconButton(onClick = actions.onClose, modifier = button) {
                        Icon(
                            VersoIcons.Close,
                            contentDescription = tr("audio-close"),
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                } else {
                    Box(button)
                }
            }
        }
    }
}

/**
 * The way back to what is being narrated. It is smaller than the reader's other floating controls and stands
 * in the footer's place, to leave the text free; a finger still has the whole touch height.
 */
@Composable
internal fun NarrationSyncPill(onSync: () -> Unit, modifier: Modifier = Modifier) {
    Surface(
        modifier = modifier.minimumInteractiveComponentSize().height(SYNC_PILL_HEIGHT).blockPointerInput(),
        shape = Layout.controlShape,
        color = MaterialTheme.colorScheme.primaryContainer,
        contentColor = MaterialTheme.colorScheme.primary,
        shadowElevation = 2.dp,
    ) {
        Row(
            Modifier.fillMaxHeight().clickable(role = Role.Button, onClick = onSync).padding(start = Space.s, end = Space.m),
            horizontalArrangement = Arrangement.spacedBy(Space.xs),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(VersoIcons.Headphones, contentDescription = null, modifier = Modifier.size(14.dp))
            Text(
                tr("reader-sync-audio"),
                style = MaterialTheme.typography.labelMedium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

private val SYNC_PILL_HEIGHT = 32.dp
