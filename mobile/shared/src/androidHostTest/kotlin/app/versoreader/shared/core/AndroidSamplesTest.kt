package app.versoreader.shared.core

import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import uniffi.verso_mobile.InstalledSample as RustInstalledSample
import uniffi.verso_mobile.MobileException
import uniffi.verso_mobile.NoHandle
import uniffi.verso_mobile.SampleError as RustSampleError
import uniffi.verso_mobile.SampleFailure as RustSampleFailure
import uniffi.verso_mobile.SampleInfo as RustSampleInfo
import uniffi.verso_mobile.SampleStep as RustSampleStep
import uniffi.verso_mobile.SampleWorking as RustSampleWorking
import uniffi.verso_mobile.Samples as RustSamples
import uniffi.verso_mobile.SamplesEvent as Event
import uniffi.verso_mobile.SamplesSnapshot as RustSamplesSnapshot

class AndroidSamplesTest {
    private class Worker : RustSamples(NoHandle) {
        var panics = false
        var refreshed = 0
        val downloaded = mutableListOf<String>()
        val cancelled = mutableListOf<String>()
        var ready = emptyList<Event>()
        var current = RustSamplesSnapshot(
            revision = 1u,
            fetching = false,
            offline = false,
            catalogError = null,
            samples = emptyList(),
            working = RustSampleWorking("speckled-band", RustSampleStep.Downloading(done = 512u, total = 1024u)),
            installed = emptyList(),
            failed = null,
        )

        override fun snapshot(): RustSamplesSnapshot {
            if (panics) throw MobileException.Panicked("test")
            return current
        }

        override fun refresh() {
            if (panics) throw MobileException.Panicked("test")
            refreshed++
            current = current.copy(fetching = true)
        }

        override fun download(id: String) {
            if (panics) throw MobileException.Panicked("test")
            downloaded += id
        }

        override fun cancel(id: String) {
            if (panics) throw MobileException.Panicked("test")
            cancelled += id
        }

        override fun drain(): List<Event> {
            if (panics) throw MobileException.Panicked("test")
            return ready.also { ready = emptyList() }
        }
    }

    private val dispatcher = BridgeDispatcher {}
    private val opened = mutableListOf<Worker>()
    private val samples = AndroidSamples(dispatcher) { Worker().also { opened += it } }

    @AfterTest
    fun stop() = dispatcher.shutdown()

    private suspend fun drain(change: Worker.() -> Unit) {
        dispatcher.call {
            opened.last().change()
            samples.drain()
        }
    }

    @Test
    fun lazyUntilFirstUseAndDrainsMappedSnapshots() = runBlocking {
        withTimeout(5_000) {
            // Draining or cancelling before first use does not open the Rust object.
            dispatcher.call { samples.drain() }
            samples.cancel("speckled-band")
            assertTrue(opened.isEmpty())
            assertNull(samples.snapshot.value)

            samples.refresh()
            assertEquals(1, opened.size)
            assertEquals(1, opened.single().refreshed)
            assertTrue(samples.snapshot.value!!.fetching)

            val info = RustSampleInfo(
                id = "speckled-band",
                title = "The Adventure of the Speckled Band",
                author = "Arthur Conan Doyle",
                description = "Readaloud sample",
                language = "en",
                durationSeconds = 3120u,
                sizeBytes = 18_000_000u,
                filename = "speckled-band.epub",
                sha256 = "a".repeat(64),
            )
            drain {
                ready = listOf(
                    Event.Snapshot(
                        RustSamplesSnapshot(
                            revision = 2u,
                            fetching = false,
                            offline = true,
                            catalogError = RustSampleError.HttpStatus(503u),
                            samples = listOf(info),
                            working = RustSampleWorking("speckled-band", RustSampleStep.Finishing),
                            installed = listOf(RustInstalledSample("speckled-band", "book-1")),
                            failed = RustSampleFailure("speckled-band", RustSampleError.IntegrityMismatch),
                        ),
                    ),
                )
            }
            val snap = samples.snapshot.value!!
            assertEquals(2L, snap.revision)
            assertFalse(snap.fetching)
            assertTrue(snap.offline)
            assertEquals(SampleError.HttpStatus(503), snap.catalogError)
            assertEquals(1, snap.samples.size)
            assertEquals("speckled-band", snap.samples.single().id)
            assertEquals(3120L, snap.samples.single().durationSeconds)
            assertEquals(18_000_000L, snap.samples.single().sizeBytes)
            assertEquals(SampleWorking("speckled-band", SampleStep.Finishing), snap.working)
            assertEquals(listOf(InstalledSample("speckled-band", "book-1")), snap.installed)
            assertEquals(SampleFailure("speckled-band", SampleError.IntegrityMismatch), snap.failed)

            samples.download("speckled-band")
            samples.cancel("speckled-band")
            assertEquals(listOf("speckled-band"), opened.single().downloaded)
            assertEquals(listOf("speckled-band"), opened.single().cancelled)

            dispatcher.call { samples.close() }
            assertNull(samples.snapshot.value)
        }
    }

    @Test
    fun failedFirstRefreshCanBeRetried() = runBlocking {
        val samples = AndroidSamples(dispatcher) { Worker().apply { panics = opened.isEmpty() }.also { opened += it } }
        samples.refresh()
        val failed = checkNotNull(samples.snapshot.value)
        assertFalse(failed.fetching)
        assertTrue(failed.catalogError != null)
        samples.refresh()
        assertTrue(samples.snapshot.value!!.fetching)
    }

    @Test
    fun onLostAndWorkerGoneSettleStateCleanlyWhileResting() = runBlocking {
        withTimeout(5_000) {
            samples.refresh()
            assertEquals(1, opened.size)
            assertTrue(samples.snapshot.value!!.fetching)
            assertEquals(
                SampleWorking("speckled-band", SampleStep.Downloading(done = 512L, total = 1024L)),
                samples.snapshot.value!!.working,
            )

            // First loss settles immediately and reloads on a replacement object.
            drain { ready = listOf(Event.WorkerGone) }
            dispatcher.call {}
            assertEquals(2, opened.size)
            assertEquals(1, opened.last().refreshed)
            assertTrue(samples.snapshot.value!!.fetching)

            // A replacement has no catalog. Retry must fetch it before offering a download.
            drain {
                val info = RustSampleInfo("speckled-band", "Title", "Author", "", "en", 60u, 100u, "story.epub", "0".repeat(64))
                ready = listOf(Event.Snapshot(current.copy(fetching = false, samples = listOf(info))))
            }
            drain { panics = true }
            dispatcher.call {}
            val settled = samples.snapshot.value!!
            assertFalse(settled.fetching)
            assertNull(settled.working)
            assertTrue(settled.samples.isEmpty())
            assertEquals(2, opened.size)
        }
    }
}
