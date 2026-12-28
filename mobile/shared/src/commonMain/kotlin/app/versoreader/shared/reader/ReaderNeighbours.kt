package app.versoreader.shared.reader

import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.ImageBitmap

/**
 * The drawn pages before and after the shown one, for swiping and the next turn. Outside
 * [ReaderUiState], since they arrive one by one, also as a slide starts: read them only while drawing
 * or handling a touch, so that one that arrives draws the page again without composing the reader.
 */
@Stable
class ReaderNeighbours {
    var previous: ReaderPageImage? by mutableStateOf(null)
        private set
    var next: ReaderPageImage? by mutableStateOf(null)
        private set

    fun show(previous: ReaderPageImage?, next: ReaderPageImage?) {
        this.previous = previous
        this.next = next
    }

    internal fun towards(forward: Boolean): ReaderPageImage? = if (forward) next else previous

    /**
     * The pictures to draw a pixel of under [state]'s page while it rests. The first frame that draws a
     * hardware bitmap imports it, which would cost a slide its first frame that shows the new page.
     * None without a page on top to hide the pixel, nor in Continuous, which draws at every scroll.
     */
    internal inline fun forEachToWarm(state: ReaderUiState, action: (ImageBitmap) -> Unit) {
        if (state.page?.bitmap == null || state.layout?.continuous == true) return
        previous?.bitmap?.let(action)
        next?.bitmap?.let(action)
    }
}
