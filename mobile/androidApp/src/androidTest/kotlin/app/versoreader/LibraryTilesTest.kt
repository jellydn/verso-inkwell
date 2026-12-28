package app.versoreader

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color as AndroidColor
import android.graphics.Rect
import android.os.SystemClock
import android.view.InputDevice
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.accessibility.AccessibilityNodeInfo
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import app.versoreader.shared.LocalReducedMotion
import app.versoreader.shared.core.BookItem
import app.versoreader.shared.core.BookStatus
import app.versoreader.shared.core.LibraryBrowse
import app.versoreader.shared.core.LibraryGroup
import app.versoreader.shared.covers.BookCover
import app.versoreader.shared.design.InterfaceMode
import app.versoreader.shared.design.Palette
import app.versoreader.shared.design.VersoTheme
import app.versoreader.shared.home.HomeSearchScreen
import app.versoreader.shared.home.HomeSearchState
import app.versoreader.shared.i18n.LocalStrings
import app.versoreader.shared.library.LibraryScreen
import app.versoreader.shared.library.LibraryUiState
import app.versoreader.shared.library.LibraryViewMode
import app.versoreader.shared.library.LocalNewerPlaces
import coil3.ImageLoader
import coil3.asImage
import coil3.decode.DataSource
import coil3.fetch.Fetcher
import coil3.fetch.ImageFetchResult
import coil3.key.Keyer
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/** Library's tiles and rows: the progress bar on a cover, what TalkBack hears, the theme's colors, and the actions buttons. */
@RunWith(AndroidJUnit4::class)
class LibraryTilesTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()

    private val whiteCoverLoader = ImageLoader.Builder(instrumentation.targetContext).components {
        add(Keyer<Any> { data, _ -> data.toString() })
        add(
            Fetcher.Factory<Any> { _, _, _ ->
                Fetcher {
                    val art = Bitmap.createBitmap(20, 30, Bitmap.Config.ARGB_8888).apply {
                        eraseColor(AndroidColor.WHITE)
                    }
                    ImageFetchResult(art.asImage(), isSampled = false, dataSource = DataSource.MEMORY)
                }
            },
        )
    }.build()

    @After
    fun shutDown() = whiteCoverLoader.shutdown()

    @Test
    fun coverProgressBarClipsInsideEightDpCornersAndMirrorsInRtl() {
        var progress by mutableStateOf<Float?>(1f)
        var direction by mutableStateOf(LayoutDirection.Ltr)
        var primaryArgb = 0
        val backdropArgb = AndroidColor.rgb(0x20, 0xA0, 0x40)

        ActivityScenario.launch(GalleryActivity::class.java).use { scenario ->
            lateinit var root: View
            scenario.onActivity { activity ->
                val app = activity.application as VersoApplication
                val strings = runBlocking { app.core.strings.filterNotNull().first() }
                activity.setContent {
                    CompositionLocalProvider(
                        LocalStrings provides strings,
                        LocalReducedMotion provides true,
                        LocalLayoutDirection provides direction,
                    ) {
                        VersoTheme(Palette.Modern, InterfaceMode.Light) {
                            primaryArgb = MaterialTheme.colorScheme.primary.toArgb()
                            Box(Modifier.size(120.dp, 180.dp).background(Color(backdropArgb))) {
                                BookCover(
                                    coverKey = "white",
                                    title = "Clip Test",
                                    imageLoader = whiteCoverLoader,
                                    modifier = Modifier.size(120.dp, 180.dp),
                                    elevation = 0.dp,
                                    progress = progress,
                                )
                            }
                        }
                    }
                }
                root = activity.window.decorView.findViewById(android.R.id.content)
            }
            val density = instrumentation.targetContext.resources.displayMetrics.density
            val coverW = (120 * density).roundToInt()
            val coverH = (180 * density).roundToInt()
            val barY = coverH - (1.5f * density).roundToInt().coerceAtLeast(1)

            // Full 100% bar (clamped from > 1f): center of bottom edge is primary, extreme bottom corners are clipped to backdrop.
            instrumentation.runOnMainSync { progress = 1.8f }
            val fullBmp = awaitBitmap(root) { bmp ->
                bmp.width >= coverW && bmp.height >= coverH &&
                    similar(bmp.getPixel(coverW / 2, barY), primaryArgb)
            }
            assertTrue("bottom-left corner stays clipped to 8 dp", similar(fullBmp.getPixel(0, coverH - 1), backdropArgb))
            assertTrue("bottom-right corner stays clipped to 8 dp", similar(fullBmp.getPixel(coverW - 1, coverH - 1), backdropArgb))

            // 50% bar in LTR: left quarter is primary, right quarter is track (darkened white, not primary).
            instrumentation.runOnMainSync {
                direction = LayoutDirection.Ltr
                progress = 0.5f
            }
            val ltrBmp = awaitBitmap(root) { bmp ->
                similar(bmp.getPixel(coverW / 4, barY), primaryArgb) &&
                    !similar(bmp.getPixel(3 * coverW / 4, barY), primaryArgb)
            }
            assertTrue("LTR left filled", similar(ltrBmp.getPixel(coverW / 4, barY), primaryArgb))
            assertTrue("LTR right shows track, not white", !similar(ltrBmp.getPixel(3 * coverW / 4, barY), AndroidColor.WHITE))

            // 1% bar: the fill still shows past the rounded corner.
            instrumentation.runOnMainSync { progress = 0.01f }
            val fillX = (4.5f * density).roundToInt()
            val startedBmp = awaitBitmap(root) { bmp -> !similar(bmp.getPixel(coverW / 4, barY), primaryArgb) }
            assertTrue("a book just started shows some fill", similar(startedBmp.getPixel(fillX, barY), primaryArgb))
            instrumentation.runOnMainSync { progress = 0.5f }

            // 50% bar in RTL: right quarter is primary, left quarter is track.
            instrumentation.runOnMainSync { direction = LayoutDirection.Rtl }
            val rtlBmp = awaitBitmap(root) { bmp ->
                similar(bmp.getPixel(3 * coverW / 4, barY), primaryArgb) &&
                    !similar(bmp.getPixel(coverW / 4, barY), primaryArgb)
            }
            assertTrue("RTL right filled", similar(rtlBmp.getPixel(3 * coverW / 4, barY), primaryArgb))
            assertTrue("RTL left shows track, not white", !similar(rtlBmp.getPixel(coverW / 4, barY), AndroidColor.WHITE))

            // Null progress draws no bar: bottom edge stays white art.
            instrumentation.runOnMainSync { progress = null }
            val noneBmp = awaitBitmap(root) { bmp ->
                similar(bmp.getPixel(coverW / 2, barY), AndroidColor.WHITE)
            }
            assertTrue("no bar when progress is null", similar(noneBmp.getPixel(coverW / 2, barY), AndroidColor.WHITE))
        }
    }

    @Test
    fun gridUsesShownProgressAndSetsStateDescriptionForReadingFinishedAndDnf() {
        val books = listOf(
            book(id = "reading", title = "Reading Book", status = BookStatus.Reading, progress = 1_000, linked = true),
            book(id = "finished", title = "Finished Book", status = BookStatus.Finished, progress = 10_000, linked = false),
            book(id = "dnf", title = "DNF Book", status = BookStatus.DidNotFinish, progress = 3_500, linked = false),
            book(id = "unread", title = "Unread Book", status = BookStatus.Unread, progress = 0, linked = false),
        )
        var browse by mutableStateOf(LibraryBrowse.AllBooks)
        var newerPlaces by mutableStateOf(mapOf("reading" to 7_500))

        ActivityScenario.launch(GalleryActivity::class.java).use { scenario ->
            lateinit var root: View
            scenario.onActivity { activity ->
                val app = activity.application as VersoApplication
                val strings = runBlocking { app.core.strings.filterNotNull().first() }
                activity.setContent {
                    CompositionLocalProvider(
                        LocalStrings provides strings,
                        LocalReducedMotion provides true,
                        LocalNewerPlaces provides newerPlaces,
                    ) {
                        VersoTheme(Palette.Modern, InterfaceMode.Light) {
                            LibraryScreen(
                                state = LibraryUiState(
                                    browse = browse,
                                    books = books,
                                    bookLayout = LibraryViewMode.Grid,
                                ),
                                importStatus = null,
                                imageLoader = whiteCoverLoader,
                                onViewModeChange = {}, onSortChange = {}, onBrowseChange = {}, onOpenGroup = {},
                                onCloseGroup = {}, onOpenSearch = {}, onCloseSearch = {}, onQueryChange = {},
                                onOpenBook = {}, onBookActions = {}, onImport = {},
                            )
                        }
                    }
                }
                root = activity.window.decorView
            }
            await("grid tiles composed") { stateDescriptionFor(root, "Reading Book") == "75% read" }
            assertEquals("Finished", stateDescriptionFor(root, "Finished Book"))
            assertEquals("Did not finish", stateDescriptionFor(root, "DNF Book"))
            assertNull("0% unread has no stateDescription", stateDescriptionFor(root, "Unread Book"))

            // Folders tab appends originLabel ("Original" / "Copy") to stateDescription.
            instrumentation.runOnMainSync { browse = LibraryBrowse.Folders }
            await("folders stateDescription includes origin") {
                stateDescriptionFor(root, "Reading Book") == "75% read · Original"
            }
            assertEquals("Finished · Copy", stateDescriptionFor(root, "Finished Book"))
            assertEquals("Did not finish · Copy", stateDescriptionFor(root, "DNF Book"))
            assertEquals("Copy", stateDescriptionFor(root, "Unread Book"))
        }
    }

    @Test
    fun basicTextLabelsAdaptToLightDarkAndBlackThemes() {
        val books = listOf(book(id = "1", title = "Theme Check Book", authors = "Jane Author"))
        var mode by mutableStateOf(InterfaceMode.Light)
        var onSurfaceArgb = 0

        ActivityScenario.launch(GalleryActivity::class.java).use { scenario ->
            lateinit var root: View
            scenario.onActivity { activity ->
                val app = activity.application as VersoApplication
                val strings = runBlocking { app.core.strings.filterNotNull().first() }
                activity.setContent {
                    CompositionLocalProvider(
                        LocalStrings provides strings,
                        LocalReducedMotion provides true,
                    ) {
                        VersoTheme(Palette.Modern, mode) {
                            onSurfaceArgb = MaterialTheme.colorScheme.onSurface.toArgb()
                            LibraryScreen(
                                state = LibraryUiState(books = books, bookLayout = LibraryViewMode.Grid),
                                importStatus = null,
                                imageLoader = whiteCoverLoader,
                                onViewModeChange = {}, onSortChange = {}, onBrowseChange = {}, onOpenGroup = {},
                                onCloseGroup = {}, onOpenSearch = {}, onCloseSearch = {}, onQueryChange = {},
                                onOpenBook = {}, onBookActions = {}, onImport = {},
                            )
                        }
                    }
                }
                root = activity.window.decorView
            }
            for (next in listOf(InterfaceMode.Light, InterfaceMode.Dark, InterfaceMode.Black)) {
                instrumentation.runOnMainSync { mode = next }
                await("title text in $next") {
                    val rect = textBounds(root, "Theme Check Book") ?: return@await false
                    val bmp = drawView(root)
                    hasPixelMatching(bmp, rect, onSurfaceArgb)
                }
            }
        }
    }

    @Test
    fun homeSearchScreenRendersBookRowAndOpensActions() {
        val books = listOf(
            book(
                id = "s1",
                title = "Search Result Book",
                authors = "Search Author",
                series = "Test Series",
                seriesNumber = "3",
                status = BookStatus.Reading,
                progress = 4_500,
            ),
        )
        val actions = mutableListOf<String>()

        ActivityScenario.launch(GalleryActivity::class.java).use { scenario ->
            scenario.onActivity { activity ->
                val app = activity.application as VersoApplication
                val strings = runBlocking { app.core.strings.filterNotNull().first() }
                activity.setContent {
                    CompositionLocalProvider(
                        LocalStrings provides strings,
                        LocalReducedMotion provides true,
                    ) {
                        VersoTheme(Palette.Modern, InterfaceMode.Light) {
                            HomeSearchScreen(
                                search = HomeSearchState(query = "Search", books = books),
                                imageLoader = whiteCoverLoader,
                                onBack = {},
                                onQueryChange = {},
                                onOpenBook = {},
                                onShowDetails = { actions += it.id },
                            )
                        }
                    }
                }
            }
            await("BookRow title shown") { findAccessibility("Search Result Book") != null }
            assertNotEquals(null, findAccessibility("Search Author"))
            assertNotEquals(null, findAccessibility("45% read"))
            val more = checkNotNull(findAccessibility("Actions for Search Result Book")) { "missing actions button" }
            tap(more)
            await("actions invoked") { actions == listOf("s1") }
        }
    }

    @Test
    fun groupGridItemMoreButtonHas48DpTargetLabelAndHidesInSelectionMode() {
        val groups = listOf(LibraryGroup(key = "g1", name = "Sci-Fi Classics", bookCount = 7))
        var selecting by mutableStateOf(false)
        val actions = mutableListOf<String>()

        ActivityScenario.launch(GalleryActivity::class.java).use { scenario ->
            scenario.onActivity { activity ->
                val app = activity.application as VersoApplication
                val strings = runBlocking { app.core.strings.filterNotNull().first() }
                activity.setContent {
                    CompositionLocalProvider(
                        LocalStrings provides strings,
                        LocalReducedMotion provides true,
                    ) {
                        VersoTheme(Palette.Modern, InterfaceMode.Light) {
                            LibraryScreen(
                                state = LibraryUiState(
                                    browse = LibraryBrowse.Collections,
                                    groups = groups,
                                    books = emptyList(),
                                    groupLayout = LibraryViewMode.Grid,
                                    selectionActive = selecting,
                                ),
                                importStatus = null,
                                imageLoader = whiteCoverLoader,
                                onViewModeChange = {}, onSortChange = {}, onBrowseChange = {}, onOpenGroup = {},
                                onCloseGroup = {}, onOpenSearch = {}, onCloseSearch = {}, onQueryChange = {},
                                onOpenBook = {}, onBookActions = {},
                                onGroupActions = { actions += it.key },
                                onImport = {},
                            )
                        }
                    }
                }
            }
            val label = "Actions for Sci-Fi Classics"
            val bounds = await("group 3-dot button shown") { findAccessibility(label) }
            val minPx = (48 * instrumentation.targetContext.resources.displayMetrics.density).roundToInt() - 1
            assertTrue("width >= 48 dp: ${bounds.width()} < $minPx", bounds.width() >= minPx)
            assertTrue("height >= 48 dp: ${bounds.height()} < $minPx", bounds.height() >= minPx)
            tap(bounds)
            await("group actions invoked") { actions == listOf("g1") }

            instrumentation.runOnMainSync { selecting = true }
            await("group 3-dot button hidden in selection mode") { findAccessibility(label) == null }
        }
    }

    private fun book(
        id: String,
        title: String,
        authors: String = "Author",
        series: String = "",
        seriesNumber: String = "",
        status: BookStatus = BookStatus.Unread,
        progress: Int = 0,
        linked: Boolean = false,
    ) = BookItem(
        id = id,
        title = title,
        authors = authors,
        series = series,
        seriesIndex = seriesNumber,
        seriesNumber = seriesNumber,
        format = "EPUB",
        coverKey = null,
        available = true,
        status = status,
        progress = progress,
        linked = linked,
    )

    private fun composeRoot(view: View): RootForTest? = view as? RootForTest
        ?: (view as? ViewGroup)?.let { group ->
            (0 until group.childCount).firstNotNullOfOrNull { composeRoot(group.getChildAt(it)) }
        }

    private fun stateDescriptionFor(root: View, title: String): String? {
        var result: String? = null
        instrumentation.runOnMainSync {
            val semRoot = composeRoot(root)?.semanticsOwner?.rootSemanticsNode ?: return@runOnMainSync
            fun search(node: SemanticsNode): String? {
                val hasTitle = node.config.getOrNull(SemanticsProperties.Text)?.any { it.text == title } == true
                if (hasTitle) return node.config.getOrNull(SemanticsProperties.StateDescription)
                return node.children.firstNotNullOfOrNull(::search)
            }
            result = search(semRoot)
        }
        return result
    }

    private fun textBounds(root: View, text: String): Rect? {
        var result: Rect? = null
        instrumentation.runOnMainSync {
            val semRoot = composeRoot(root)?.semanticsOwner?.unmergedRootSemanticsNode ?: return@runOnMainSync
            fun search(node: SemanticsNode): Rect? {
                if (node.layoutInfo.isPlaced &&
                    node.config.getOrNull(SemanticsProperties.Text)?.any { it.text == text } == true
                ) {
                    val b = node.boundsInRoot
                    return Rect(b.left.toInt(), b.top.toInt(), b.right.toInt(), b.bottom.toInt())
                }
                return node.children.firstNotNullOfOrNull(::search)
            }
            result = search(semRoot)
        }
        return result
    }

    private fun drawView(view: View): Bitmap {
        lateinit var bitmap: Bitmap
        instrumentation.runOnMainSync {
            bitmap = Bitmap.createBitmap(view.width.coerceAtLeast(1), view.height.coerceAtLeast(1), Bitmap.Config.ARGB_8888)
            view.draw(Canvas(bitmap))
        }
        return bitmap
    }

    private fun awaitBitmap(view: View, predicate: (Bitmap) -> Boolean): Bitmap {
        val deadline = SystemClock.uptimeMillis() + 10_000
        while (true) {
            val bmp = drawView(view)
            if (predicate(bmp)) return bmp
            check(SystemClock.uptimeMillis() < deadline) { "timed out waiting for expected pixels" }
            SystemClock.sleep(50)
        }
    }

    private fun hasPixelMatching(bitmap: Bitmap, rect: Rect, targetArgb: Int): Boolean {
        val left = rect.left.coerceIn(0, bitmap.width - 1)
        val right = rect.right.coerceIn(left, bitmap.width)
        val top = rect.top.coerceIn(0, bitmap.height - 1)
        val bottom = rect.bottom.coerceIn(top, bitmap.height)
        for (y in top until bottom) {
            for (x in left until right) {
                if (similar(bitmap.getPixel(x, y), targetArgb, tolerance = 24)) return true
            }
        }
        return false
    }

    private fun similar(a: Int, b: Int, tolerance: Int = 12): Boolean =
        abs(AndroidColor.red(a) - AndroidColor.red(b)) <= tolerance &&
            abs(AndroidColor.green(a) - AndroidColor.green(b)) <= tolerance &&
            abs(AndroidColor.blue(a) - AndroidColor.blue(b)) <= tolerance

    private fun findAccessibility(label: String): Rect? {
        fun search(node: AccessibilityNodeInfo?): AccessibilityNodeInfo? = when {
            node == null -> null
            node.isVisibleToUser && label in listOf(node.text?.toString(), node.contentDescription?.toString()) -> node
            else -> (0 until node.childCount).firstNotNullOfOrNull { search(node.getChild(it)) }
        }
        return search(instrumentation.uiAutomation.rootInActiveWindow)?.let { Rect().apply(it::getBoundsInScreen) }
    }

    private fun tap(at: Rect) {
        val down = SystemClock.uptimeMillis()
        fun send(action: Int) {
            val event = MotionEvent.obtain(down, SystemClock.uptimeMillis(), action, at.exactCenterX(), at.exactCenterY(), 0)
            event.source = InputDevice.SOURCE_TOUCHSCREEN
            instrumentation.uiAutomation.injectInputEvent(event, true)
            event.recycle()
        }
        send(MotionEvent.ACTION_DOWN)
        SystemClock.sleep(40)
        send(MotionEvent.ACTION_UP)
    }

    private fun <T : Any> await(what: String, value: () -> T?): T {
        val deadline = SystemClock.uptimeMillis() + 10_000
        while (true) {
            value()?.takeIf { it != false }?.let { return it }
            check(SystemClock.uptimeMillis() < deadline) { "timed out: $what" }
            SystemClock.sleep(50)
        }
    }
}
