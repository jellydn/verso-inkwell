package app.versoreader.shared.firstlaunch

import app.versoreader.shared.core.InstalledSample
import app.versoreader.shared.core.SampleError
import app.versoreader.shared.core.SampleFailure
import app.versoreader.shared.core.SampleInfo
import app.versoreader.shared.core.SampleStep
import app.versoreader.shared.core.SampleWorking
import app.versoreader.shared.core.SamplesSnapshot
import kotlin.test.Test
import kotlin.test.assertEquals

class SampleReadaloudCardTest {
    private val id = "jekyll-hyde"
    private val sample = SampleInfo(id, "Title", "Author", "", "en", 60, 100, "story.epub", "0".repeat(64))
    private val ready = SamplesSnapshot(1, false, false, null, listOf(sample), null, emptyList(), null)

    @Test
    fun retryFetchesMissingSamplesAndReusesValidEntries() {
        val missing = ready.copy(samples = listOf(sample.copy(id = "other")))
        assertEquals(SampleOffer.Loading, sampleOffer(null))
        assertEquals(SampleOffer.Loading, sampleOffer(missing.copy(fetching = true)))
        assertEquals(SampleOffer.Retry(SampleError.NotFound, true), sampleOffer(missing))
        assertEquals(SampleOffer.Retry(SampleError.Timeout, true), sampleOffer(missing.copy(catalogError = SampleError.Timeout)))
        assertEquals(SampleOffer.Retry(SampleError.Offline, true), sampleOffer(missing.copy(offline = true)))
        assertEquals(SampleOffer.Retry(SampleError.Offline, false), sampleOffer(ready.copy(offline = true)))
        val failed = ready.copy(failed = SampleFailure(id, SampleError.SpaceFull))
        assertEquals(SampleOffer.Retry(SampleError.SpaceFull, false), sampleOffer(failed))
    }

    @Test
    fun staleDownloadsRetryTheCatalogEvenWithCachedMetadata() {
        for (error in listOf(
            SampleError.HttpStatus(404), SampleError.HttpStatus(410), SampleError.IntegrityMismatch,
            SampleError.TooLarge, SampleError.NotFound,
        )) {
            val stale = ready.copy(failed = SampleFailure(id, error))
            assertEquals(SampleOffer.Retry(error, true), sampleOffer(stale))
            assertEquals(SampleOffer.Loading, sampleOffer(stale.copy(fetching = true)))
            val timeout = stale.copy(catalogError = SampleError.Timeout)
            assertEquals(SampleOffer.Retry(SampleError.Timeout, true), sampleOffer(timeout))
            assertEquals(SampleOffer.Retry(SampleError.Offline, true), sampleOffer(stale.copy(offline = true)))
            assertEquals(SampleOffer.Ready(100), sampleOffer(ready.copy(failed = SampleFailure("other", error))))
        }
        val server = SampleError.HttpStatus(503)
        assertEquals(SampleOffer.Retry(server, false), sampleOffer(ready.copy(failed = SampleFailure(id, server))))
    }

    @Test
    fun transferCanBeCancelledAndInstalledBooksStayVisibleOffline() {
        assertEquals(SampleOffer.Ready(100), sampleOffer(ready))
        val step = SampleStep.Downloading(40, 100)
        assertEquals(SampleOffer.Active(step), sampleOffer(ready.copy(working = SampleWorking(id, step))))
        val cancelled = ready.copy(failed = SampleFailure(id, SampleError.Cancelled))
        assertEquals(SampleOffer.Ready(100), sampleOffer(cancelled))
        val installed = ready.copy(installed = listOf(InstalledSample(id, "book")), offline = true)
        assertEquals(SampleOffer.Installed, sampleOffer(installed))
    }
}
