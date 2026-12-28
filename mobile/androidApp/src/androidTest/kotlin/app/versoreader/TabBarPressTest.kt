package app.versoreader

import android.graphics.Color as AndroidColor
import android.graphics.Rect
import android.os.SystemClock
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.accessibility.AccessibilityNodeInfo
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import app.versoreader.shared.LocalReducedMotion
import app.versoreader.shared.Tab
import app.versoreader.shared.TabBar
import app.versoreader.shared.core.Strings
import app.versoreader.shared.design.InterfaceMode
import app.versoreader.shared.design.VersoTheme
import app.versoreader.shared.i18n.LocalStrings
import java.lang.reflect.Proxy
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/** The bottom bar's press indication: no ripple on press, focus and reduced-motion fill stay. */
@RunWith(AndroidJUnit4::class)
class TabBarPressTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()

    @Test
    fun aPressOnTheBarStartsNoRipple() {
        var tapped: Tab? = null
        bar(reduced = false, onSelect = { tapped = it }) { bounds ->
            val probeX = bounds.left + 8
            val probeY = bounds.top + 8
            val before = pixel(probeX, probeY)
            assertEquals("unselected tab starts on plain white", AndroidColor.WHITE, before)

            val downTime = SystemClock.uptimeMillis()
            touch(downTime, MotionEvent.ACTION_DOWN, bounds.centerX().toFloat(), bounds.centerY().toFloat())
            SystemClock.sleep(150)
            assertEquals("no ripple while held", before, pixel(probeX, probeY))

            touch(downTime, MotionEvent.ACTION_UP, bounds.centerX().toFloat(), bounds.centerY().toFloat())
            SystemClock.sleep(100)
            assertEquals("no ripple after release", before, pixel(probeX, probeY))
            assertEquals("the tap still selected the tab", Tab.Notes, tapped)
        }
    }

    @Test
    fun focusStillShowsOnTheBar() {
        instrumentation.setInTouchMode(false)
        try {
            bar(reduced = false) { bounds ->
                val probeX = bounds.left + 8
                val probeY = bounds.top + 8
                val before = pixel(probeX, probeY)
                assertEquals("unselected tab starts on plain white", AndroidColor.WHITE, before)

                var after = before
                for (step in 1..6) {
                    instrumentation.sendKeyDownUpSync(KeyEvent.KEYCODE_TAB)
                    SystemClock.sleep(250)
                    after = pixel(probeX, probeY)
                    if (brightness(after) < brightness(before) - 5) break
                }
                assertTrue(
                    "focus overlay darkened the tab (before=${before.hex()}, after=${after.hex()})",
                    brightness(after) < brightness(before) - 5,
                )
            }
        } finally {
            instrumentation.setInTouchMode(true)
        }
    }

    @Test
    fun reducedMotionStillShowsThePressFill() {
        bar(reduced = true) { bounds ->
            val probeX = bounds.left + 8
            val probeY = bounds.top + 8
            val before = pixel(probeX, probeY)
            assertEquals("unselected tab starts on plain white", AndroidColor.WHITE, before)

            val downTime = SystemClock.uptimeMillis()
            touch(downTime, MotionEvent.ACTION_DOWN, bounds.centerX().toFloat(), bounds.centerY().toFloat())
            SystemClock.sleep(150)
            val held = pixel(probeX, probeY)
            assertTrue(
                "reduced-motion fill darkened the tab (before=${before.hex()}, held=${held.hex()})",
                brightness(held) < brightness(before) - 5,
            )

            touch(downTime, MotionEvent.ACTION_UP, bounds.centerX().toFloat(), bounds.centerY().toFloat())
            SystemClock.sleep(150)
            assertEquals("fill clears after release", before, pixel(probeX, probeY))
        }
    }

    private fun bar(
        reduced: Boolean,
        onSelect: (Tab) -> Unit = {},
        test: (Rect) -> Unit,
    ) {
        ActivityScenario.launch(GalleryActivity::class.java).use { scenario ->
            scenario.onActivity { activity ->
                activity.setContent {
                    VersoTheme(mode = InterfaceMode.Light) {
                        CompositionLocalProvider(
                            LocalStrings provides testStrings(),
                            LocalReducedMotion provides reduced,
                        ) {
                            Box(
                                Modifier.fillMaxSize().background(Color.White),
                                contentAlignment = Alignment.BottomCenter,
                            ) {
                                TabBar(tab = Tab.Home, position = { 0f }, select = onSelect)
                            }
                        }
                    }
                }
            }
            instrumentation.waitForIdleSync()
            val node = awaitNotesNode()
            val bounds = Rect()
            node.getBoundsInScreen(bounds)
            test(bounds)
        }
    }

    private fun awaitNotesNode(): AccessibilityNodeInfo {
        val deadline = SystemClock.uptimeMillis() + 5_000
        while (SystemClock.uptimeMillis() < deadline) {
            notesNode()?.let { return it }
            SystemClock.sleep(50)
        }
        error("Notes tab not found")
    }

    private fun notesNode(): AccessibilityNodeInfo? {
        fun below(node: AccessibilityNodeInfo): Sequence<AccessibilityNodeInfo> = sequenceOf(node) +
            (0 until node.childCount).asSequence().mapNotNull(node::getChild).filter { it.refresh() }.flatMap(::below)
        val root = instrumentation.uiAutomation.rootInActiveWindow?.takeIf { it.refresh() } ?: return null
        return below(root).firstOrNull { it.text?.toString() == "Notes" }
    }

    private fun pixel(x: Int, y: Int): Int {
        val screenshot = checkNotNull(instrumentation.uiAutomation.takeScreenshot())
        return screenshot.getPixel(x, y)
    }

    private fun touch(downTime: Long, action: Int, x: Float, y: Float) {
        val event = MotionEvent.obtain(downTime, SystemClock.uptimeMillis(), action, x, y, 0)
        try {
            instrumentation.sendPointerSync(event)
        } finally {
            event.recycle()
        }
    }

    private fun brightness(color: Int): Int =
        (AndroidColor.red(color) + AndroidColor.green(color) + AndroidColor.blue(color)) / 3

    private fun Int.hex(): String = "#%08X".format(this)

    private fun testStrings(): Strings = Proxy.newProxyInstance(
        Strings::class.java.classLoader,
        arrayOf(Strings::class.java),
    ) { _, method, args ->
        when (method.name) {
            "t" -> when (args?.firstOrNull() as? String) {
                "nav-home" -> "Home"
                "nav-library" -> "Library"
                "nav-notes" -> "Notes"
                else -> args?.firstOrNull() as? String ?: ""
            }
            else -> ""
        }
    } as Strings
}
