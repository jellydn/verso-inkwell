package app.versoreader

import android.graphics.Rect
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.Choreographer
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.accessibility.AccessibilityNodeInfo
import androidx.activity.compose.setContent
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import app.versoreader.shared.LocalPageShown
import app.versoreader.shared.LocalReducedMotion
import app.versoreader.shared.LocalSurfaceMoving
import app.versoreader.shared.core.BookItem
import app.versoreader.shared.core.LibraryBrowse
import app.versoreader.shared.core.LibraryGroup
import app.versoreader.shared.design.VersoTheme
import app.versoreader.shared.i18n.LocalStrings
import app.versoreader.shared.library.LibraryPosition
import app.versoreader.shared.library.LibraryScreen
import app.versoreader.shared.library.LibrarySegment
import app.versoreader.shared.library.LibraryTabListing
import app.versoreader.shared.library.LibraryUiState
import app.versoreader.shared.library.LibraryViewMode
import coil3.EventListener
import coil3.ImageLoader
import coil3.request.ImageRequest
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/** Library's tabs while a group or search covers them, and the pages beside the one in view. */
@RunWith(AndroidJUnit4::class)
class LibraryCoverTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()

    /** Each tab's books are named after it. */
    private val listings = LibraryBrowse.entries.associateWith { tab -> LibraryTabListing(books = books(tab.name, 60)) }
    private var state by mutableStateOf(top(LibraryBrowse.AllBooks))
    private var pageShown by mutableStateOf(true)
    private var surfaceMoving by mutableStateOf(false)

    /** What the screen asked for. */
    private val seen = mutableListOf<String>()
    private val positions = mutableMapOf<String, LibraryPosition>()
    private val history = CopyOnWriteArrayList<Pair<String, LibraryPosition>>()
    private var saved = LibraryPosition()

    /** The covers that started to load, by title: an item that is still a shell has none. */
    private val covers = CopyOnWriteArrayList<String>()
    private val loader = ImageLoader.Builder(instrumentation.targetContext).eventListener(
        object : EventListener() {
            override fun onStart(request: ImageRequest) {
                covers += request.data.toString().substringAfter("key=").substringBefore(',')
            }
        },
    ).build()

    @After
    fun shutDown() = loader.shutdown()

    @Test
    fun aSwipeStillSettlingNeverChangesTheTabUnderACover() = library { _ ->
        swipeToNextTab()
        await("the swipe alone picks the next tab") { "swipe Folders" in seen }
        for (cover in listOf(group(LibraryBrowse.AllBooks), search(LibraryBrowse.AllBooks))) {
            show(top(LibraryBrowse.AllBooks))
            SystemClock.sleep(SETTLE_MS)
            seen.clear()
            swipeToNextTab()
            show(cover)
            SystemClock.sleep(SETTLE_MS)
            show(top(LibraryBrowse.AllBooks))
            await("the tab again") { find("AllBooks 0") != null }
            SystemClock.sleep(SETTLE_MS)
            assertEquals(emptyList<String>(), seen.toList())
        }
    }

    @Test
    fun backKeepsTheTabsScrollPlace() {
        saved = LibraryPosition(index = 24, offset = 37)
        library { _ ->
            await("first layout") { positions["AllBooks||List|books"] == saved }
            val before = await("the tab") { find("AllBooks 26") }
            // A page built again would start here instead.
            saved = LibraryPosition()
            for (cover in listOf(group(LibraryBrowse.AllBooks), search(LibraryBrowse.AllBooks))) {
                show(cover)
                await("the cover") { find("Covering 0") != null }
                SystemClock.sleep(SETTLE_MS)
                show(top(LibraryBrowse.AllBooks))
                await("the tab again") { find("AllBooks 26") != null }
                SystemClock.sleep(SETTLE_MS)
                assertEquals(before, find("AllBooks 26"))
            }
        }
    }

    @Test
    fun aTabFarFromAGroupsSortGoesToTheTopOfItsNewOrder() {
        saved = LibraryPosition(index = 24)
        library { _ ->
            await("the tab") { find("AllBooks 26") }
            show(top(LibraryBrowse.Status))
            SystemClock.sleep(SETTLE_MS)
            // A sort forgets the scroll places.
            saved = LibraryPosition()
            show(group(LibraryBrowse.Status).copy(sortRevision = 1))
            SystemClock.sleep(SETTLE_MS)
            positions.clear()
            // The old order shows until the new one arrives.
            show(top(LibraryBrowse.AllBooks).copy(sortRevision = 1))
            await("the old order") { positions.isNotEmpty() }
            val books = listings.getValue(LibraryBrowse.AllBooks).books!!.reversed()
            show(
                top(LibraryBrowse.AllBooks).copy(
                    sortRevision = 1,
                    books = books,
                    tabListings = listings + (LibraryBrowse.AllBooks to LibraryTabListing(books = books)),
                    tabRevisions = mapOf(LibraryBrowse.AllBooks to 1L),
                ),
            )
            SystemClock.sleep(SETTLE_MS)
            assertEquals(LibraryPosition(), positions["AllBooks||List|books"])
        }
    }

    @Test
    fun aTabChangedUnderACoverIsThereAtOnce() = library { root ->
        val to = LibraryBrowse.Folders
        for (from in listOf(top(LibraryBrowse.AllBooks), group(LibraryBrowse.AllBooks))) {
            // Uncovered both before and after the pager has moved by itself.
            for (wait in listOf(100L, SETTLE_MS)) {
                show(top(LibraryBrowse.AllBooks))
                SystemClock.sleep(SETTLE_MS)
                show(from)
                SystemClock.sleep(SETTLE_MS)
                show(group(to))
                SystemClock.sleep(wait)
                val frames = framesAfter(root, top(to)) { left(it, "Covering 0") to left(it, "Folders 0") }
                val uncovered = frames.dropWhile { it.first != null }.map { it.second }
                assertTrue("uncovered", uncovered.isNotEmpty())
                assertEquals("where the tab was in each frame", setOf(uncovered.last()), uncovered.toSet())
                assertTrue("the tab shows", uncovered.last() != null)
            }
        }
    }

    @Test
    fun aCoveredPageTakesNoFocusTouchOrTalkBack() = library { _ ->
        for (cover in listOf(group(LibraryBrowse.AllBooks), search(LibraryBrowse.AllBooks))) {
            show(top(LibraryBrowse.AllBooks))
            val place = await("the tab") { find("AllBooks 4") }
            // Focus a book, as a keyboard does.
            seen.clear()
            var tabs = 0
            while (seen.none { it.startsWith("open") }) {
                check(tabs++ < 40) { "no book took focus" }
                key(KeyEvent.KEYCODE_TAB)
                if (focusedBook()) key(KeyEvent.KEYCODE_ENTER)
            }
            show(cover)
            await("the cover") { find("Covering 0") != null }
            SystemClock.sleep(SETTLE_MS)
            seen.clear()
            assertEquals(null, find("AllBooks 4"))
            key(KeyEvent.KEYCODE_ENTER)
            // The cover has one book, so there is nothing of its own here.
            tap(place)
            SystemClock.sleep(SETTLE_MS)
            assertEquals(emptyList<String>(), seen.toList())
        }
    }

    @Test
    fun aPageBesideFillsBitByBitOnceTheSlideIsOver() {
        // Both a neighbour slide (Books -> Folders, holding Authors) and a distant jump
        // (Books -> Genres, holding Series and Status) hold unbuilt pages until the slide ends.
        for ((to, beside, slide) in listOf(
            Triple(LibraryBrowse.Folders, listOf(LibraryBrowse.Authors), SLIDE_MS),
            Triple(LibraryBrowse.Genres, listOf(LibraryBrowse.Series, LibraryBrowse.Status), SLIDE_MS),
        )) {
            state = top(LibraryBrowse.AllBooks)
            library(shown = false) { root ->
                SystemClock.sleep(200)
                covers.clear()
                var live = 0L
                val frames = framesAfter(root, top(to), count = 80, showPage = true) {
                    if (live == 0L && items(it, to.name).isNotEmpty()) live = SystemClock.uptimeMillis()
                    // How long the page has been live, or -1.
                    (if (live == 0L) -1 else SystemClock.uptimeMillis() - live) to beside.map(::coversOf)
                }
                for ((index, tab) in beside.withIndex()) {
                    val counts = frames.map { it.second[index] }
                    assertTrue("$tab fills by itself", counts.last() > 4)
                    val first = frames.first { it.second[index] > 0 }.first
                    assertTrue("$tab began to fill during the slide, at $first ms", first >= slide)
                    val steps = counts.zipWithNext { before, after -> after - before }
                    assertTrue("$tab filled in steps of $steps", steps.max() <= 2)
                }
            }
        }
    }

    @Test
    fun aJumpBuildsThePagesBesideItLaterAndOneAFrame() {
        val beside = listOf(LibraryBrowse.Series, LibraryBrowse.Status)
        for (reduced in listOf(false, true)) {
            state = top(LibraryBrowse.AllBooks)
            library(reduced, shown = false) { root ->
                SystemClock.sleep(200)
                var live = 0L
                val frames = framesAfter(root, top(LibraryBrowse.Genres), count = 80, showPage = true) {
                    val shown = items(it, "Genres")
                    if (live == 0L && shown.isNotEmpty()) live = SystemClock.uptimeMillis()
                    val built = beside.count { tab -> items(it, tab.name, includeUnplaced = true).isNotEmpty() }
                    Triple(SystemClock.uptimeMillis() - live, shown.all { item -> item.second }, built)
                }.filter { it.first < SETTLE_MS * 10 }
                assertTrue("reduced $reduced: the page jumped to is whole: $frames", frames.all { it.second })
                assertEquals("reduced $reduced: pages built beside it: $frames", listOf(0, 1, 2), frames.map { it.third }.distinct())
                val first = frames.first { it.third > 0 }.first
                if (!reduced) assertTrue("built during the slide, at $first ms", first >= SLIDE_MS)
            }
        }
    }

    @Test
    fun aPageBuiltAlreadyStaysWhenAJumpEndsBesideIt() {
        saved = LibraryPosition(index = 24, offset = 37)
        state = top(LibraryBrowse.Folders)
        library { root ->
            await("Authors warmed") {
                val snap = framesAfter(root, state, count = 1) { items(it, "Authors", includeUnplaced = true) }.single()
                snap.isNotEmpty() && snap.all { it.second }
            }
            fun read(node: SemanticsNode) = items(node, "Authors", includeUnplaced = true) to left(node, "Authors 26")
            val before = framesAfter(root, state, count = 1, read = ::read).single()
            assertTrue("whole and unplaced off-screen: $before", before.second == null && before.first.all { it.second })
            val after = framesAfter(root, top(LibraryBrowse.Series), count = 60) { read(it).first }
            assertEquals(setOf(before.first), after.toSet())
        }
    }

    @Test
    fun aDragRightAfterAJumpUncoversAWholePage() {
        for ((beside, step) in listOf(LibraryBrowse.Series to 0.06f, LibraryBrowse.Status to -0.06f)) {
            state = top(LibraryBrowse.AllBooks)
            library(shown = false) { root ->
                SystemClock.sleep(200)
                val down = SystemClock.uptimeMillis()
                var touches = 0
                var start = 0f
                val frames = framesAfter(root, top(LibraryBrowse.Genres), count = 14, showPage = true) {
                    val at = left(it, "Genres 4")?.takeIf { x -> x in 0f..root.width.toFloat() }
                        ?: return@framesAfter null
                    if (touches == 0) start = at
                    // Still within the slide, a step each frame.
                    val action = if (touches == 0) MotionEvent.ACTION_DOWN else MotionEvent.ACTION_MOVE
                    val x = root.width * ((if (step > 0) 0.2f else 0.8f) + step * minOf(touches++, 9))
                    val event = MotionEvent.obtain(down, SystemClock.uptimeMillis(), action, x, root.height * 0.6f, 0)
                    event.source = InputDevice.SOURCE_TOUCHSCREEN
                    root.dispatchTouchEvent(event)
                    event.recycle()
                    val page = items(it, beside.name)
                    (at != start) to (page.isNotEmpty() && page.all { item -> item.second })
                }.filterNotNull()
                assertTrue("$beside waits at first: $frames", !frames.first().second)
                val moved = frames.filter { it.first }
                assertTrue("the finger moves the page: $frames", moved.isNotEmpty())
                assertTrue("$beside is empty or has shells in view: $frames", moved.all { it.second })
            }
        }
    }

    @Test
    fun aSlideOrAnArrivingCoverHoldsTheFillUp() {
        for (next in listOf(top(LibraryBrowse.AllBooks), group(LibraryBrowse.Folders))) {
            state = top(LibraryBrowse.AllBooks)
            library(shown = false) { root ->
                SystemClock.sleep(200)
                covers.clear()
                var since = 0L
                val frames = framesAfter(root, top(LibraryBrowse.Folders), count = 80, showPage = true) {
                    val filled = coversOf(LibraryBrowse.Authors)
                    if (since == 0L && filled >= 2) {
                        since = SystemClock.uptimeMillis()
                        state = next
                    }
                    (if (since == 0L) -1 else SystemClock.uptimeMillis() - since) to filled
                }
                val during = frames.filter { it.first in 0..SLIDE_MS }.map { it.second }
                // The frames until the motion begins may still fill two.
                assertTrue("filled during the motion: $frames", during.last() <= during.first() + 2)
                // Under a cover it goes on once the cover settles.
                if (next.path.isNotEmpty()) assertTrue("goes on after: $frames", frames.last().second > during.last())
            }
        }
    }

    @Test
    fun aDragFillsThePagesBesideAtOnce() {
        // A drag fills only the adjacent pages (current ± 1), never distant tabs.
        val early = List(5) {
            state = top(LibraryBrowse.AllBooks)
            var hit = false
            library(shown = false) { _ ->
                SystemClock.sleep(200)
                covers.clear()
                instrumentation.runOnMainSync {
                    pageShown = true
                    state = top(LibraryBrowse.Folders)
                }
                await("the page beside begins to fill") { coversOf(LibraryBrowse.Authors) > 0 }
                val metrics = instrumentation.targetContext.resources.displayMetrics
                val y = metrics.heightPixels * 0.6f
                val down = SystemClock.uptimeMillis()
                val before = coversOf(LibraryBrowse.Authors)
                touch(MotionEvent.ACTION_DOWN, down, metrics.widthPixels * 0.4f, y)
                // Toward the tab before, so that nothing brings this page into view.
                touch(MotionEvent.ACTION_MOVE, down, metrics.widthPixels * 0.5f, y)
                touch(MotionEvent.ACTION_MOVE, down, metrics.widthPixels * 0.55f, y)
                // Held, the pager never rests, so nothing fills bit by bit and distant tabs stay cold.
                SystemClock.sleep(SETTLE_MS)
                val held = coversOf(LibraryBrowse.Authors)
                val distantWhileHeld = listOf(
                    LibraryBrowse.Series, LibraryBrowse.Genres, LibraryBrowse.Status, LibraryBrowse.Collections,
                ).sumOf(::coversOf)
                touch(MotionEvent.ACTION_UP, down, metrics.widthPixels * 0.55f, y)
                SystemClock.sleep(SETTLE_MS)
                assertEquals("covers while held, then after", held, coversOf(LibraryBrowse.Authors))
                assertEquals("distant tabs stay cold during drag", 0, distantWhileHeld)
                hit = before < held
            }
            hit
        }
        assertTrue("a touch came before the page was full", early.any { it })
    }

    @Test
    fun warmingPausesWhileOnOtherTabsOrDuringNavigationTransitions() {
        state = top(LibraryBrowse.AllBooks)
        library(shown = false) { root ->
            SystemClock.sleep(500)
            val whileHidden = framesAfter(root, state, count = 1) { node ->
                LibraryBrowse.entries.drop(1).count { items(node, it.name, includeUnplaced = true).isNotEmpty() }
            }.single()
            assertEquals("nothing warms while on Home/Notes", 0, whileHidden)

            instrumentation.runOnMainSync {
                pageShown = true
                surfaceMoving = true
            }
            SystemClock.sleep(500)
            val whileMoving = framesAfter(root, state, count = 1) { node ->
                LibraryBrowse.entries.drop(1).count { items(node, it.name, includeUnplaced = true).isNotEmpty() }
            }.single()
            assertEquals("nothing warms while navigation surface moves", 0, whileMoving)

            instrumentation.runOnMainSync { surfaceMoving = false }
            val warmed = await("warming resumes once shown and resting") {
                framesAfter(root, state, count = 1) { items(it, "Folders", includeUnplaced = true).isNotEmpty() }.single()
            }
            assertTrue(warmed)
        }
    }

    @Test
    fun unloadedOffscreenTabsWaitUntilListingArrivesAndNeverSpin() {
        val initialListings = mapOf(
            LibraryBrowse.AllBooks to listings.getValue(LibraryBrowse.AllBooks),
            LibraryBrowse.Folders to listings.getValue(LibraryBrowse.Folders),
        )
        state = top(LibraryBrowse.AllBooks).copy(tabListings = initialListings)
        library { root ->
            await("Folders warms while distant tabs remain unloaded") {
                framesAfter(root, state, count = 1) { items(it, "Folders", includeUnplaced = true).isNotEmpty() }.single()
            }
            SystemClock.sleep(300)
            // No off-screen unloaded tab may compose a CircularProgressIndicator.
            val spinners = framesAfter(root, state, count = 1, read = ::progressBarCount).single()
            assertEquals("no off-screen spinners while distant tabs wait to load", 0, spinners)

            // Delivering Authors' listing while surface is moving must keep Authors held (not pre-built).
            instrumentation.runOnMainSync {
                surfaceMoving = true
                state = state.copy(tabListings = initialListings + (LibraryBrowse.Authors to listings.getValue(LibraryBrowse.Authors)))
            }
            SystemClock.sleep(200)
            val builtWhileMoving = framesAfter(root, state, count = 1) {
                items(it, "Authors", includeUnplaced = true)
            }.single()
            assertEquals("Authors stays held while moving", emptyList<Pair<String, Boolean>>(), builtWhileMoving)

            // Once resting, Authors warms lazily.
            instrumentation.runOnMainSync { surfaceMoving = false }
            val warmed = await("Authors warms once loaded and resting") {
                framesAfter(root, state, count = 1) { items(it, "Authors", includeUnplaced = true).isNotEmpty() }.single()
            }
            assertTrue(warmed)
        }
    }

    @Test
    fun allSevenTabsWarmLazilyAndStayBuiltPreservingScrollPlace() {
        saved = LibraryPosition(index = 24, offset = 37)
        state = top(LibraryBrowse.AllBooks)
        library { root ->
            await("all seven tabs warm lazily") {
                framesAfter(root, state, count = 1) { node ->
                    LibraryBrowse.entries.all { items(node, it.name, includeUnplaced = true).isNotEmpty() }
                }.single()
            }
            val placedOffscreen = framesAfter(root, state, count = 1) { node ->
                LibraryBrowse.entries.drop(1).count { items(node, it.name, includeUnplaced = false).isNotEmpty() }
            }.single()
            assertEquals("off-screen warmed tabs stay unplaced", 0, placedOffscreen)

            // Jump to Genres (at saved index 24), clear saved, jump away and back: scroll place holds.
            show(top(LibraryBrowse.Genres))
            await("Genres at saved place") { find("Genres 26") != null }
            saved = LibraryPosition()
            show(top(LibraryBrowse.AllBooks))
            await("back on AllBooks") { find("AllBooks 26") != null }
            show(top(LibraryBrowse.Genres))
            await("Genres kept its scroll place") { find("Genres 26") != null }
            assertEquals(LibraryPosition(index = 24, offset = 37), positions["Genres||List|books"])
        }
    }

    @Test
    fun layoutToggleAndSortResetHiddenTabsAndPreserveSortScrollReset() {
        saved = LibraryPosition(index = 24)
        state = top(LibraryBrowse.AllBooks)
        library { root ->
            await("AllBooks at index 24") { find("AllBooks 26") != null }
            show(top(LibraryBrowse.Status))
            await("Status shown") { find("Status 26") != null }

            // Toggling bookLayout resets hidden AllBooks in the same frame instead of rebuilding it.
            val afterLayout = framesAfter(root, top(LibraryBrowse.Status).copy(bookLayout = LibraryViewMode.Grid), count = 1) { node ->
                items(node, "AllBooks", includeUnplaced = true)
            }.single()
            assertEquals("hidden tab is held on layout toggle", emptyList<Pair<String, Boolean>>(), afterLayout)

            // Wait for AllBooks to re-warm in Grid mode, then sort while on Status.
            await("AllBooks re-warms in Grid") {
                framesAfter(root, state, count = 1) { items(it, "AllBooks", includeUnplaced = true).isNotEmpty() }.single()
            }
            val afterSort = framesAfter(root, state.copy(sortRevision = 1), count = 1) { node ->
                items(node, "AllBooks", includeUnplaced = true)
            }.single()
            assertEquals("hidden tab is held on sort", emptyList<Pair<String, Boolean>>(), afterSort)

            // Return to AllBooks with saved still at 24 (old order), then deliver the new sorted listing:
            // preserved SortResetState must still scroll AllBooks to the top.
            show(top(LibraryBrowse.AllBooks).copy(bookLayout = LibraryViewMode.Grid, sortRevision = 1))
            await("AllBooks shows old order") { find("AllBooks 26") != null }
            val reversed = listings.getValue(LibraryBrowse.AllBooks).books!!.reversed()
            show(
                top(LibraryBrowse.AllBooks).copy(
                    bookLayout = LibraryViewMode.Grid,
                    sortRevision = 1,
                    books = reversed,
                    tabListings = listings + (LibraryBrowse.AllBooks to LibraryTabListing(books = reversed)),
                    tabRevisions = mapOf(LibraryBrowse.AllBooks to 1L),
                ),
            )
            val reset = await("hidden tab scrolls to top when new order arrives") {
                positions["AllBooks||Grid|books"] == LibraryPosition()
            }
            assertTrue(reset)
        }
    }

    @Test
    fun hiddenWarmedTabsTakeNoFocusTouchOrTalkBack() {
        state = top(LibraryBrowse.AllBooks)
        library { root ->
            await("all seven tabs warm") {
                framesAfter(root, state, count = 1) { node ->
                    LibraryBrowse.entries.all { items(node, it.name, includeUnplaced = true).isNotEmpty() }
                }.single()
            }
            // TalkBack cannot see any hidden warmed tab's items.
            assertTrue("active tab visible to TalkBack", find("AllBooks 0") != null)
            for (tab in LibraryBrowse.entries.drop(1)) {
                assertEquals("$tab hidden from TalkBack", null, find("${tab.name} 0"))
            }
            // Keyboard focus and Enter only reach AllBooks.
            seen.clear()
            var tabs = 0
            while (seen.none { it.startsWith("open") }) {
                check(tabs++ < 40) { "no book took focus" }
                key(KeyEvent.KEYCODE_TAB)
                if (focusedBook()) key(KeyEvent.KEYCODE_ENTER)
            }
            assertTrue("only AllBooks took focus: $seen", seen.isNotEmpty() && seen.all { " AllBooks-" in it })

            // Touch hits only AllBooks.
            seen.clear()
            val place = await("AllBooks row") { find("AllBooks 2") }
            tap(place)
            await("AllBooks opened") { seen.isNotEmpty() }
            assertTrue("only AllBooks took touch: $seen", seen.all { it.startsWith("open AllBooks-") })
        }
    }

    @Test
    fun aPageInViewIsNeverAShell() {
        val sequences = listOf(
            "turned back" to listOf(top(LibraryBrowse.Folders), top(LibraryBrowse.AllBooks)),
            "sent on" to listOf(top(LibraryBrowse.Folders), top(LibraryBrowse.Authors)),
            "covered midway" to listOf(
                top(LibraryBrowse.Folders), group(LibraryBrowse.Folders), top(LibraryBrowse.Folders),
            ),
            "another tab under a cover" to listOf(group(LibraryBrowse.Status), top(LibraryBrowse.Status)),
        )
        for (reduced in listOf(false, true)) {
            library(reduced) { root ->
                for ((name, states) in sequences) {
                    // Before, during and after a slide, a cover's arrival and the fill.
                    for (wait in listOf(30L, 120L, 320L, 400L)) {
                        show(top(LibraryBrowse.AllBooks))
                        SystemClock.sleep(SETTLE_MS)
                        for (next in states.dropLast(1)) {
                            show(next)
                            SystemClock.sleep(wait)
                        }
                        val tab = states.last().browse.name
                        val frames = framesAfter(root, states.last()) { items(it, tab) }
                        val shown = frames.filter { it.isNotEmpty() }
                        assertTrue("$name after $wait ms: the page shows", shown.isNotEmpty())
                        assertEquals("$name after $wait ms: shells", emptyList<String>(), shown.flatten().filter { !it.second })
                    }
                }
            }
        }
    }

    @Test
    fun booksThatArriveWhileSearchFadesTheTabOutAreWhole() = library { root ->
        SystemClock.sleep(SETTLE_MS)
        val books = books("AllBooks", 120).drop(60)
        val arrived = listings + (LibraryBrowse.AllBooks to LibraryTabListing(books = books))
        show(search(LibraryBrowse.AllBooks))
        val frames = framesAfter(root, search(LibraryBrowse.AllBooks).copy(tabListings = arrived)) { items(it, "AllBooks") }
        val new = frames.flatten().filter { it.first.substringAfter(' ').toInt() >= 60 }
        assertTrue("the new books show", new.isNotEmpty())
        assertEquals("shells", emptyList<String>(), new.filter { !it.second })
    }

    @Test
    fun aScrollPlaceSurvivesTheShell() {
        // At the very end the place is what the last items' heights leave.
        saved = LibraryPosition(index = 60)
        for (mode in LibraryViewMode.entries) {
            for (withGroups in listOf(false, true)) {
                val listing = mixedListing(withGroups)
                val folders = listings + (LibraryBrowse.Folders to listing)
                fun at(tab: LibraryBrowse) = folders.getValue(tab).let {
                    LibraryUiState(
                        browse = tab, books = it.books, groups = it.groups, tabListings = folders,
                        bookLayout = mode, groupLayout = mode,
                    )
                }
                val key = "Folders||${mode.name}|${if (withGroups) "groups" else "books"}"
                val places = listOf(at(LibraryBrowse.Folders), at(LibraryBrowse.AllBooks)).map { first ->
                    state = first
                    history.clear()
                    library { _ ->
                        await(key) { history.any { it.first == key } }
                        SystemClock.sleep(SETTLE_MS)
                    }
                    history.filter { it.first == key }.map { it.second }
                }
                assertEquals("$key, whole and then from a shell", places[0], places[1])
            }
        }
    }

    /** Items of every height: long and short titles, with and without the lines below them. */
    private fun mixedListing(withGroups: Boolean): LibraryTabListing {
        fun name(index: Int) =
            "Folders $index" + if (index % 3 == 0) " with a name that needs a second line in any layout there is" else ""
        val books = books("Folders", if (withGroups) 4 else 40).mapIndexed { index, book ->
            book.copy(
                title = name(index), authors = if (index % 4 == 0) "" else "An Author",
                series = if (index % 5 == 0) "A Series" else "", seriesNumber = "1", progress = if (index % 7 == 0) 5_000 else 0, linked = index % 2 == 0,
            )
        }
        val groups = if (withGroups) List(30) { LibraryGroup(key = "$it", name = name(it), bookCount = it) } else emptyList()
        return LibraryTabListing(books = books, groups = groups)
    }

    private fun coversOf(tab: LibraryBrowse) = covers.count { it.startsWith("${tab.name} ") }

    private fun books(name: String, count: Int) = (0 until count).map { index ->
        BookItem(
            id = "$name-$index", title = "$name $index", authors = "", series = "", seriesIndex = "",
            seriesNumber = "", format = "EPUB", coverKey = "$name $index", available = true,
        )
    }

    private fun top(tab: LibraryBrowse) = LibraryUiState(
        browse = tab, books = listings.getValue(tab).books, tabListings = listings, bookLayout = LibraryViewMode.List,
    )

    private fun group(tab: LibraryBrowse) =
        top(tab).copy(path = listOf(LibrarySegment("group", "Group")), books = books("Covering", 1))

    private fun search(tab: LibraryBrowse) = top(tab).copy(searchActive = true, books = books("Covering", 1))

    private fun library(reduced: Boolean = false, shown: Boolean = true, test: (root: View) -> Unit) {
        positions.clear()
        pageShown = shown
        surfaceMoving = false
        ActivityScenario.launch(GalleryActivity::class.java).use { scenario ->
            lateinit var root: View
            scenario.onActivity { activity ->
                val app = activity.application as VersoApplication
                val strings = runBlocking { app.core.strings.filterNotNull().first() }
                activity.setContent {
                    CompositionLocalProvider(
                        LocalStrings provides strings,
                        LocalReducedMotion provides reduced,
                        LocalPageShown provides pageShown,
                        LocalSurfaceMoving provides { surfaceMoving },
                    ) {
                        VersoTheme {
                            LibraryScreen(
                                state = state,
                                importStatus = null,
                                imageLoader = loader,
                                onViewModeChange = {}, onSortChange = {}, onBrowseChange = {}, onOpenGroup = {},
                                onCloseGroup = {}, onOpenSearch = {}, onCloseSearch = {}, onQueryChange = {},
                                onOpenBook = { seen += "open ${it.id}" }, onBookActions = { seen += "actions ${it.id}" },
                                onImport = {},
                                savedPosition = { saved },
                                onPositionChange = { key, position ->
                                    positions[key] = position
                                    history += key to position
                                },
                                onBrowseSwipe = { _, to ->
                                    seen += "swipe ${to.name}"
                                    state = top(to)
                                },
                            )
                        }
                    }
                }
                root = activity.window.decorView
            }
            await("first layout") { positions.isNotEmpty() }
            test(root)
        }
    }

    private fun show(next: LibraryUiState) = instrumentation.runOnMainSync { state = next }

    /** Shows [next], then what [read] finds on screen after each of the next frames. */
    private fun <T> framesAfter(
        root: View,
        next: LibraryUiState,
        count: Int = 40,
        showPage: Boolean? = null,
        read: (SemanticsNode) -> T,
    ): List<T> {
        val frames = mutableListOf<T>()
        val done = CountDownLatch(1)
        val handler = Handler(Looper.getMainLooper())
        fun sample(): Unit = Choreographer.getInstance().postFrameCallback {
            // Behind the frame's own layout and drawing.
            handler.postAtFrontOfQueue {
                frames += read(checkNotNull(composeRoot(root)).semanticsOwner.unmergedRootSemanticsNode)
                if (frames.size < count) sample() else done.countDown()
            }
        }
        instrumentation.runOnMainSync {
            if (showPage != null) pageShown = showPage
            state = next
            sample()
        }
        check(done.await(10, TimeUnit.SECONDS)) { "no frames" }
        return frames
    }

    private fun composeRoot(view: View): RootForTest? = view as? RootForTest
        ?: (view as? ViewGroup)?.let { group ->
            (0 until group.childCount).firstNotNullOfOrNull { composeRoot(group.getChildAt(it)) }
        }

    private fun left(node: SemanticsNode, text: String): Float? =
        if (node.layoutInfo.isPlaced && node.config.getOrNull(SemanticsProperties.Text)?.any { it.text == text } == true) {
            node.positionInRoot.x
        } else {
            node.children.firstNotNullOfOrNull { left(it, text) }
        }

    /** Counts any progress indicators (placed or unplaced) in the semantics tree. */
    private fun progressBarCount(node: SemanticsNode): Int {
        val self = if (node.config.getOrNull(SemanticsProperties.ProgressBarRangeInfo) != null) 1 else 0
        return self + node.children.sumOf(::progressBarCount)
    }

    /** The titles of [tab]'s items, each with whether its cover is there. */
    private fun items(root: SemanticsNode, tab: String, includeUnplaced: Boolean = false): List<Pair<String, Boolean>> {
        val titles = mutableListOf<String>()
        val covers = mutableSetOf<String>()
        fun read(node: SemanticsNode) {
            if (!includeUnplaced && !node.layoutInfo.isPlaced) return
            node.config.getOrNull(SemanticsProperties.Text)?.forEach { if (it.text.startsWith("$tab ")) titles += it.text }
            node.config.getOrNull(SemanticsProperties.ContentDescription)?.forEach { covers += it.removePrefix("Cover of ") }
            node.children.forEach(::read)
        }
        read(root)
        return titles.map { it to (it in covers) }
    }

    /** Lets go halfway to the next tab, so that the pager settles on it by itself. */
    private fun swipeToNextTab() {
        val metrics = instrumentation.targetContext.resources.displayMetrics
        val from = metrics.widthPixels * 0.9f
        val y = metrics.heightPixels * 0.6f
        val down = SystemClock.uptimeMillis()
        for (step in 0..10) {
            touch(if (step == 0) MotionEvent.ACTION_DOWN else MotionEvent.ACTION_MOVE, down, from - from * 0.07f * step, y)
            SystemClock.sleep(10)
        }
        touch(MotionEvent.ACTION_UP, down, from * 0.3f, y)
    }

    private fun tap(at: Rect) {
        val down = SystemClock.uptimeMillis()
        touch(MotionEvent.ACTION_DOWN, down, at.exactCenterX(), at.exactCenterY())
        touch(MotionEvent.ACTION_UP, down, at.exactCenterX(), at.exactCenterY())
    }

    private fun touch(action: Int, down: Long, x: Float, y: Float) {
        val event = MotionEvent.obtain(down, SystemClock.uptimeMillis(), action, x, y, 0)
        event.source = InputDevice.SOURCE_TOUCHSCREEN
        instrumentation.uiAutomation.injectInputEvent(event, true)
        event.recycle()
    }

    private fun key(code: Int) {
        instrumentation.sendKeyDownUpSync(code)
        SystemClock.sleep(100)
    }

    private fun focusedBook(): Boolean {
        val node = instrumentation.uiAutomation.rootInActiveWindow?.findFocus(AccessibilityNodeInfo.FOCUS_INPUT)
        fun named(at: AccessibilityNodeInfo): Boolean = at.text?.startsWith("AllBooks ") == true ||
            (0 until at.childCount).any { index -> at.getChild(index)?.let(::named) == true }
        return node != null && node.isClickable && named(node)
    }

    private fun find(text: String): Rect? {
        fun find(node: AccessibilityNodeInfo?): AccessibilityNodeInfo? = when {
            node == null -> null
            node.isVisibleToUser && node.text?.toString() == text -> node
            else -> (0 until node.childCount).firstNotNullOfOrNull { find(node.getChild(it)) }
        }
        return find(instrumentation.uiAutomation.rootInActiveWindow)?.let { Rect().apply(it::getBoundsInScreen) }
    }

    private fun <T : Any> await(what: String, value: () -> T?): T {
        val deadline = SystemClock.uptimeMillis() + 10_000
        while (true) {
            value()?.takeIf { it != false }?.let { return it }
            check(SystemClock.uptimeMillis() < deadline) { "timed out: $what" }
            SystemClock.sleep(50)
        }
    }

    private companion object {
        /** Longer than a swipe's settling and the wait before a covered pager moves. */
        const val SETTLE_MS = 1_000L

        /** Most of a slide between tabs, which takes 200 ms. */
        const val SLIDE_MS = 150L
    }
}
