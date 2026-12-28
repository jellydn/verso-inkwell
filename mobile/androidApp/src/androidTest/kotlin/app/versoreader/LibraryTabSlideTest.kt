package app.versoreader

import android.os.SystemClock
import android.view.Choreographer
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.Color
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import app.versoreader.shared.LocalReducedMotion
import app.versoreader.shared.library.LibraryTabSlide
import app.versoreader.shared.library.rememberLibraryTabSlide
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/** Real Compose draw isolation and ping-pong slides for [LibraryTabSlide]. */
@RunWith(AndroidJUnit4::class)
class LibraryTabSlideTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()

    @Test
    fun slidingDoesNotReRecordActiveAndHandlesMidSlideJump() {
        var pageColor by mutableStateOf(Color.Red)
        val contentDraws = AtomicInteger(0)
        var slideRef: LibraryTabSlide? = null
        var startedBeforeFirstDraw = true

        ActivityScenario.launch(GalleryActivity::class.java).use { scenario ->
            scenario.onActivity { activity ->
                activity.setContent {
                    CompositionLocalProvider(LocalReducedMotion provides false) {
                        val slide = rememberLibraryTabSlide()
                        if (slideRef == null) {
                            slideRef = slide
                            slide.start(forward = true)
                            startedBeforeFirstDraw = slide.running
                        }
                        slide.Run()
                        Box(
                            Modifier
                                .fillMaxSize()
                                .then(slide.modifier())
                                .drawBehind { contentDraws.incrementAndGet() }
                                .background(pageColor),
                        )
                    }
                }
            }

            assertFalse("start before first draw is a no-op", startedBeforeFirstDraw)
            await("initial draw") { contentDraws.get() >= 1 }
            val slide = checkNotNull(slideRef)

            // Start a distant slide synchronously and change the page color as the pager jump does.
            val drawsBeforeSlide = contentDraws.get()
            instrumentation.runOnMainSync {
                slide.start(forward = true)
                pageColor = Color.Blue
            }
            assertTrue("slide starts synchronously", slide.running)

            // Wait for Frame 1 to record the incoming page into the active layer.
            awaitFrame()
            awaitFrame()
            val drawsAfterFirstSlideFrame = contentDraws.get()
            assertTrue("Frame 1 recorded the incoming page", drawsAfterFirstSlideFrame > drawsBeforeSlide)
            assertTrue("still sliding after Frame 1", slide.running)

            // Wait for the slide to finish; outer progress frames must not re-record active.
            await("first slide completes") { !slide.running }
            assertEquals(
                "active was re-recorded during slide frames",
                drawsAfterFirstSlideFrame,
                contentDraws.get(),
            )

            // Start a slide and interrupt it mid-flight with a second distant jump.
            instrumentation.runOnMainSync {
                slide.start(forward = true)
                pageColor = Color.Green
            }
            awaitFrame()
            awaitFrame()
            assertTrue("second slide running before interrupt", slide.running)

            val drawsBeforeInterrupt = contentDraws.get()
            instrumentation.runOnMainSync {
                slide.start(forward = false)
                pageColor = Color.Yellow
            }
            assertTrue("interrupted slide keeps running", slide.running)
            awaitFrame()
            awaitFrame()
            val drawsAfterInterruptFrame = contentDraws.get()
            assertTrue("interrupt frame recorded the new incoming page", drawsAfterInterruptFrame > drawsBeforeInterrupt)

            await("interrupted slide completes") { !slide.running }
            assertEquals(
                "active was re-recorded after mid-slide interrupt",
                drawsAfterInterruptFrame,
                contentDraws.get(),
            )
        }
    }

    private fun awaitFrame() {
        val latch = CountDownLatch(1)
        instrumentation.runOnMainSync {
            Choreographer.getInstance().postFrameCallback { latch.countDown() }
        }
        assertTrue("timed out waiting for frame", latch.await(5, TimeUnit.SECONDS))
    }

    private fun await(what: String, done: () -> Boolean) {
        val deadline = SystemClock.uptimeMillis() + 5_000
        while (!done()) {
            check(SystemClock.uptimeMillis() < deadline) { "timed out: $what" }
            SystemClock.sleep(16)
        }
    }
}
