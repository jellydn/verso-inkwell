package app.versoreader.shared.reader

import androidx.compose.animation.core.AnimationConstants
import androidx.compose.animation.core.AnimationState
import androidx.compose.animation.core.animate
import androidx.compose.animation.core.animateTo
import androidx.compose.animation.core.tween
import androidx.compose.runtime.withFrameNanos
import kotlin.math.roundToInt
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

private const val SLIDE_MS = 220

/**
 * Notes the time of each frame between a finger's lift and the slide it starts, so that the slide can
 * count from the frame that first shows it.
 */
internal class LiftFrames {
    /** The latest frame's time; unspecified while no slide is awaited. */
    var last: Long = AnimationConstants.UnspecifiedTime
        private set

    /** Follows the frames until cancelled, or for [millis] when no slide comes. */
    suspend fun follow(millis: Long) {
        try {
            withTimeoutOrNull<Unit>(millis) {
                while (true) withFrameNanos { last = it }
            }
        } finally {
            // A slide that starts later must not count the time since then as its own.
            last = AnimationConstants.UnspecifiedTime
        }
    }
}

/**
 * Moves a slide from [start] to 1; called once the frame that first shows it at [start] is composed.
 * [onShown] follows when that frame has been drawn.
 *
 * A tap's slide stands still for that frame and the next two. After a drag ([start] over 0) the page is
 * already moving, and standing still would show: it goes on in the next frame, with its time counted
 * from [liftFrame], the frame that first shows the slide.
 */
internal suspend fun slidePage(start: Float, liftFrame: Long, onShown: () -> Unit, onProgress: (Float) -> Unit) {
    val duration = ((1f - start) * SLIDE_MS).roundToInt().coerceAtLeast(1)
    val spec = tween<Float>(durationMillis = duration, easing = StandardEasing)
    if (start > 0f) {
        coroutineScope {
            launch {
                withFrameNanos { }
                onShown()
            }
            AnimationState(start, lastFrameTimeNanos = liftFrame)
                .animateTo(1f, spec, sequentialAnimation = true) { onProgress(value) }
        }
    } else {
        withFrameNanos { }
        onShown()
        animate(start, 1f, animationSpec = spec) { value, _ -> onProgress(value) }
    }
}
