package app.versoreader.shared.library

import androidx.compose.foundation.pager.PagerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.runtime.withFrameNanos
import app.versoreader.shared.core.LibraryBrowse
import kotlin.math.abs
import kotlinx.coroutines.flow.collectLatest

/**
 * Whether [page] needs its covers and buttons in the frame that builds it: it is in view, is where
 * the pager is going, or a finger may bring it in. [offset] is the pager's from [current], in pages.
 */
internal fun fillsAtOnce(
    page: Int,
    selected: Int,
    current: Int,
    target: Int,
    offset: Float,
    dragging: Boolean,
    hidden: Boolean,
): Boolean = when {
    // Nobody sees it, and what was in view before keeps what it had.
    hidden -> false
    page == selected || page == current || page == target -> true
    dragging -> abs(page - current) <= 1
    // Less than a pixel is only rounding.
    else -> page == current + 1 && offset > 0.001f || page == current - 1 && offset < -0.001f
}

/** Page indices ordered by distance from [from] (`from, +1, -1, +2, -2, …`). */
internal fun warmOrder(from: Int, count: Int = LibraryBrowse.entries.size): List<Int> = buildList {
    add(from)
    for (distance in 1 until count) {
        if (from + distance < count) add(from + distance)
        if (from - distance >= 0) add(from - distance)
    }
}

/**
 * Keeps all seven Library tab pages alive and warms off-screen ones lazily in distance order from
 * the active tab. Unbuilt off-screen pages stay held until nothing moves; once unheld, their items
 * start as shells with their final size (preserving scroll place) and fill one a frame while
 * resting. See [holdUnbuilt] and [resetOffscreen].
 */
internal class LibraryFill(
    private val pager: PagerState,
    private val browse: State<LibraryBrowse>,
    private val hidden: State<Boolean>,
) {
    /** A finger holds the pager. */
    var dragging by mutableStateOf(false)
    private val pages = LibraryBrowse.entries.map { Page(it.ordinal) }

    fun page(tab: LibraryBrowse): Page = pages[tab.ordinal]

    /**
     * Holds every unbuilt page other than [target] until nothing moves, so neither neighbour
     * slides nor distant jumps build an off-screen page during the motion.
     */
    fun holdUnbuilt(target: LibraryBrowse) {
        for (page in pages) {
            if (page.index != target.ordinal && !page.built) page.held = true
        }
    }

    /**
     * Resets affected off-screen pages back to held so a layout toggle or bulk change rebuilds
     * only the visible page immediately and re-warms hidden tabs lazily during idle.
     */
    fun resetOffscreen(active: LibraryBrowse?, affected: (LibraryBrowse) -> Boolean) {
        for (tab in LibraryBrowse.entries) {
            if (tab != active && affected(tab)) pages[tab.ordinal].reset()
        }
    }

    /**
     * Warms unbuilt pages in distance order from the active tab (one page shell per frame, then
     * one tile per frame) while [resting] says that nothing moves and [canWarm] says the page's
     * listing is ready.
     */
    @Composable
    fun Run(resting: () -> Boolean, canWarm: (LibraryBrowse) -> Boolean = { true }) {
        val latestResting by rememberUpdatedState(resting)
        val latestCanWarm by rememberUpdatedState(canWarm)
        LaunchedEffect(this) {
            snapshotFlow {
                val warmable = latestCanWarm
                val active = browse.value.ordinal
                val settled = pager.currentPage == active &&
                    pager.settledPage == active &&
                    abs(pager.currentPageOffsetFraction) <= 0.001f
                pages.any { (it.held && warmable(LibraryBrowse.entries[it.index])) || it.hasWaiting } &&
                    settled && !pager.isScrollInProgress && !dragging && latestResting()
            }.collectLatest { go ->
                while (go) {
                    withFrameNanos { }
                    if (!step(latestCanWarm)) break
                }
            }
        }
    }

    private fun step(canWarm: (LibraryBrowse) -> Boolean): Boolean {
        for (index in warmOrder(browse.value.ordinal)) {
            val page = pages[index]
            if (page.held) {
                if (canWarm(LibraryBrowse.entries[index])) {
                    page.held = false
                    return true
                }
                continue
            }
            if (page.fillNext()) return true
        }
        return false
    }

    private class Item(filled: Boolean) {
        /** Never goes back, so an item that was seen stays whole. */
        var filled by mutableStateOf(filled)
    }

    inner class Page(val index: Int) {
        /** Its content waits to be built. */
        var held by mutableStateOf(true)

        /** Its content is there. */
        var built = false
            private set

        private val waiting = mutableStateListOf<Item>()

        val hasWaiting: Boolean get() = waiting.isNotEmpty()

        /** Whether this page is currently visible or sliding into view and should be placed. */
        val visible by derivedStateOf {
            fillsAtOnce(
                page = index,
                selected = browse.value.ordinal,
                current = pager.currentPage,
                target = pager.targetPage,
                offset = pager.currentPageOffsetFraction,
                dragging = dragging,
                hidden = false,
            )
        }

        private val atOnce by derivedStateOf { !hidden.value && visible }

        fun fillNext(): Boolean {
            if (waiting.isEmpty()) return false
            waiting.removeAt(0).filled = true
            return true
        }

        fun reset() {
            held = true
            waiting.clear()
        }

        /**
         * Whether the pager's page shows its content yet. Once it shows a [loaded] listing, it
         * keeps it; an unloaded page shown on screen does not mark itself built or clear [held].
         */
        @Composable
        fun builds(loaded: Boolean = true): Boolean {
            if (held && !atOnce) return false
            if (loaded) {
                SideEffect { held = false }
                DisposableEffect(this) {
                    built = true
                    onDispose { built = false }
                }
            }
            return true
        }

        /** Whether the list item that calls this shows everything, or is still a shell. */
        @Composable
        fun itemFilled(): Boolean {
            // Unobserved, or every item would recompose when its page goes out of view.
            val item = remember { Item(Snapshot.withoutReadObservation { atOnce }) }
            if (item.filled) return true
            if (atOnce) {
                SideEffect { item.filled = true }
                return true
            }
            DisposableEffect(item) {
                waiting += item
                onDispose { waiting -= item }
            }
            return false
        }
    }
}
