package app.versoreader.shared.test

import app.versoreader.shared.core.Samples
import app.versoreader.shared.core.SamplesSnapshot
import kotlinx.coroutines.flow.MutableStateFlow

class FakeSamples : Samples {
    override val snapshot = MutableStateFlow<SamplesSnapshot?>(null)
    var refreshes = 0
    val downloads = mutableListOf<String>()
    val cancellations = mutableListOf<String>()

    override suspend fun refresh() {
        refreshes += 1
    }

    override suspend fun download(id: String) {
        downloads += id
    }

    override suspend fun cancel(id: String) {
        cancellations += id
    }
}
