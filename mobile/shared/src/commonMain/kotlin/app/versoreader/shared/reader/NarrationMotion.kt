package app.versoreader.shared.reader

import androidx.compose.animation.core.animate
import androidx.compose.animation.core.tween
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.lerp
import androidx.compose.ui.util.lerp
import app.versoreader.shared.core.ReadaloudHighlight

/** How long the mark slides, in milliseconds; 0 for not at all. Slower, it would trail behind the voice. */
internal fun markSlideMillis(chosenMs: Int?, reducedMotion: Boolean): Int = if (reducedMotion) 0 else chosenMs ?: 700

/** A sentence too short to be seen between two looks at the audio may be passed over. */
private const val NEXT_CUES = 3

/**
 * Slides the mark of the spoken sentence to the next one, on one page: a new page or layout takes a new
 * [NarrationMotion]. [style] and [forEachArea] are read only while drawing, so a slide composes and allocates nothing.
 */
internal class NarrationMotion {
    internal var from by mutableStateOf(emptyList<Rect>())
        private set
    internal var target by mutableStateOf<NarrationMark?>(null)
        private set
    internal var progress by mutableFloatStateOf(1f)
        private set

    /** The style of the mark to paint now, or null when nothing is marked. */
    val style: ReadaloudHighlight?
        get() = target?.style

    /** The mark to paint now, snapshotted when starting or interrupting a slide. */
    val shown: NarrationMark?
        get() = target?.let { if (progress == 1f) it else it.copy(areas = slidAreas(from, it.areas, progress)) }

    /** Visits each area `(left, top, right, bottom)` of the mark to paint now, allocating nothing. */
    inline fun forEachArea(block: (left: Float, top: Float, right: Float, bottom: Float) -> Unit) {
        val to = target?.areas ?: return
        val part = progress
        val start = from
        if (part == 1f || start.isEmpty() || to.isEmpty()) {
            for (index in to.indices) {
                val area = to[index]
                block(area.left, area.top, area.right, area.bottom)
            }
            return
        }
        val count = maxOf(start.size, to.size)
        for (index in 0 until count) {
            val a = start[index.coerceAtMost(start.lastIndex)]
            val b = to[index.coerceAtMost(to.lastIndex)]
            block(
                lerp(a.left, b.left, part),
                lerp(a.top, b.top, part),
                lerp(a.right, b.right, part),
                lerp(a.bottom, b.bottom, part),
            )
        }
    }

    /** Moves the mark to [mark] in [slideMs]. Cancelled by the next one, which goes on from where this got to. */
    suspend fun show(mark: NarrationMark?, slideMs: Int) {
        val now = shown
        if (now == mark) return
        val slides = slideMs > 0 && now != null && mark != null && (mark == target || slidesTo(now, mark))
        from = if (slides) now.areas else emptyList()
        target = mark
        progress = if (slides) 0f else 1f
        if (slides) animate(0f, 1f, animationSpec = tween(slideMs, easing = StandardEasing)) { value, _ -> progress = value }
    }
}

/**
 * Whether the mark slides from [from] to [to]: only to what is read next, and not up to the top of a second
 * column or page. A skip or another style shows at once.
 */
internal fun slidesTo(from: NarrationMark, to: NarrationMark): Boolean {
    if (from.style != to.style) return false
    val last = from.cues.maxOrNull() ?: return false
    val next = to.cues.minOrNull() ?: return false
    val old = from.areas.firstOrNull() ?: return false
    val new = to.areas.firstOrNull() ?: return false
    return next - last in 1..NEXT_CUES && new.bottom > old.top
}

/** The areas at [part] of the way, line by line. Lines only one side has grow out of the other's last, or shrink into it. */
internal fun slidAreas(from: List<Rect>, to: List<Rect>, part: Float): List<Rect> {
    if (from.isEmpty() || to.isEmpty()) return to
    return List(maxOf(from.size, to.size)) { lerp(from.getOrElse(it) { from.last() }, to.getOrElse(it) { to.last() }, part) }
}
