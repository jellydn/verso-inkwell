package app.versoreader.shared.library

import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.MotionDurationScale
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.drawscope.ContentDrawScope
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.layer.CompositingStrategy
import androidx.compose.ui.graphics.layer.GraphicsLayer
import androidx.compose.ui.graphics.layer.drawLayer
import androidx.compose.ui.graphics.rememberGraphicsLayer
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.LayoutDirection
import app.versoreader.shared.STANDARD_MS
import app.versoreader.shared.traced
import kotlin.math.min
import kotlinx.coroutines.currentCoroutineContext

/** Where the page left and the page opened are drawn, from their own places, in pixels. */
internal data class TabSlideOffsets(val leaving: Float, val arriving: Float)

/** The two pages side by side at [progress]; a later tab ([forward]) comes from the end side. */
internal fun tabSlideOffsets(progress: Float, width: Float, forward: Boolean, rtl: Boolean): TabSlideOffsets {
    val side = if (forward != rtl) width else -width
    return TabSlideOffsets(leaving = -side * progress, arriving = side * (1f - progress))
}

/** The most one frame moves a tab jump on. */
private const val MAX_STEP_NANOS = 20_000_000L

/**
 * Runs a tab jump's motion from 0 to 1. Building the page jumped to holds up
 * frames for longer than the whole motion lasts, so a late frame counts as one
 * step here; an ordinary animation would be over before it was seen.
 */
internal suspend fun animateTabJump(onProgress: (Float) -> Unit) {
    val scale = currentCoroutineContext()[MotionDurationScale]?.scaleFactor ?: 1f
    val duration = STANDARD_MS * 1_000_000f * scale
    var last = withFrameNanos { it }
    var played = 0L
    while (played < duration) {
        withFrameNanos { now ->
            played += min(now - last, MAX_STEP_NANOS)
            last = now
            onProgress(FastOutSlowInEasing.transform((played / duration).coerceAtMost(1f)))
        }
    }
    onProgress(1f)
}

/** Minimal layer surface used by [LibraryTabSlide], backed by [GraphicsLayer] in production. */
internal interface TabSlideLayer {
    val hasContent: Boolean
    var compositingStrategy: CompositingStrategy
    fun invalidateContent()
    fun record(scope: ContentDrawScope)
    fun draw(scope: DrawScope)
}

private class GraphicsTabSlideLayer(private val layer: GraphicsLayer) : TabSlideLayer {
    private var stale = false
    override val hasContent: Boolean get() = !stale && layer.size != IntSize.Zero
    override var compositingStrategy: CompositingStrategy
        get() = layer.compositingStrategy
        set(value) {
            layer.compositingStrategy = value
        }

    override fun invalidateContent() {
        stale = true
    }

    override fun record(scope: ContentDrawScope) {
        with(scope) {
            layer.record { scope.drawContent() }
        }
        stale = false
    }

    override fun draw(scope: DrawScope) {
        scope.drawLayer(layer)
    }
}

/**
 * Slides straight from one Library tab to a distant one. The pager can't: it
 * would show the tabs in between. So it jumps, and only the drawing moves: two
 * [GraphicsLayer]s ping-pong so the page left stays recorded in the leaving
 * layer while the pager, already at rest on the new page, records into the
 * active layer and slides in beside it without a bitmap readback.
 */
class LibraryTabSlide internal constructor(first: TabSlideLayer, second: TabSlideLayer) {
    private class Leaving(val layer: TabSlideLayer, val forward: Boolean) {
        var progress by mutableFloatStateOf(0f)
    }

    private var active by mutableStateOf(first)
    private var spare = second
    private var leaving by mutableStateOf<Leaving?>(null)
    val running: Boolean get() = leaving != null

    /**
     * Hands the last drawn page to the leaving layer and swaps in the spare
     * layer for the incoming page synchronously. The pager has to jump right
     * after, before the next frame.
     */
    fun start(forward: Boolean) {
        leaving?.let(::finish)
        if (!active.hasContent) return
        traced("verso.tab.picture") {
            val captured = active
            active = spare
            spare = captured
            active.invalidateContent()
            captured.compositingStrategy = CompositingStrategy.Offscreen
            leaving = Leaving(captured, forward)
        }
    }

    /** Cancels any slide in flight and resets the leaving layer's compositing strategy. */
    fun cancel() {
        leaving?.let(::finish)
    }

    /** Runs the slides that [start] begins. */
    @Composable
    fun Run() {
        val current = leaving
        LaunchedEffect(current) {
            if (current != null) run(current)
        }
    }

    internal suspend fun runCurrent() {
        val current = leaving ?: return
        run(current)
    }

    private suspend fun run(current: Leaving) {
        try {
            animateTabJump { current.progress = it }
        } finally {
            finish(current)
        }
    }

    private fun finish(current: Leaving) {
        if (leaving === current) {
            current.layer.compositingStrategy = CompositingStrategy.Auto
            leaving = null
        }
    }

    private val slideModifier: Modifier = Modifier
        .drawWithContent {
            val current = leaving
            if (current == null) {
                drawContent()
            } else {
                val rtl = layoutDirection == LayoutDirection.Rtl
                val at = tabSlideOffsets(current.progress, size.width, current.forward, rtl)
                clipRect {
                    translate(left = at.arriving) { this@drawWithContent.drawContent() }
                    translate(left = at.leaving) { current.layer.draw(this) }
                }
            }
        }
        .graphicsLayer()
        .drawWithContent {
            val target = active
            target.record(this)
            target.draw(this)
        }

    /**
     * Draws the slide over the pager, and keeps the current page recorded in
     * the active layer behind a [graphicsLayer] boundary so per-frame progress
     * updates replay the cached inner node without re-recording the incoming
     * page.
     */
    fun modifier(): Modifier = slideModifier
}

@Composable
fun rememberLibraryTabSlide(): LibraryTabSlide {
    val first = rememberGraphicsLayer()
    val second = rememberGraphicsLayer()
    return remember(first, second) {
        LibraryTabSlide(GraphicsTabSlideLayer(first), GraphicsTabSlideLayer(second))
    }
}
