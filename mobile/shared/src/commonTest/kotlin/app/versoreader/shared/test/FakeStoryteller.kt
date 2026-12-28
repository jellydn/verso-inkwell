package app.versoreader.shared.test

import app.versoreader.shared.core.Storyteller
import app.versoreader.shared.core.StorytellerAnswer
import app.versoreader.shared.core.StorytellerBook
import app.versoreader.shared.core.StorytellerBrowserSignIn
import app.versoreader.shared.core.StorytellerBrowserStart
import app.versoreader.shared.core.StorytellerBrowserStep
import app.versoreader.shared.core.StorytellerCatalogResult
import app.versoreader.shared.core.StorytellerCoverResult
import app.versoreader.shared.core.StorytellerDownload
import app.versoreader.shared.core.StorytellerDownloadEvent
import app.versoreader.shared.core.StorytellerProblem
import app.versoreader.shared.core.StorytellerRequest
import app.versoreader.shared.core.StorytellerSetup
import app.versoreader.shared.core.StorytellerStep
import app.versoreader.shared.core.StorytellerSyncOffer
import app.versoreader.shared.core.StorytellerSyncStatus
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asSharedFlow

/** In-memory [Storyteller] for common view-model tests. */
class FakeStoryteller(initial: StorytellerSetup? = StorytellerSetup()) : Storyteller {
    override val setup = MutableStateFlow(initial)
    override val syncStatus = MutableStateFlow(StorytellerSyncStatus())
    override val syncOffers = MutableStateFlow<List<StorytellerSyncOffer>>(emptyList())
    override val downloads = MutableStateFlow<List<StorytellerDownload>>(emptyList())
    private val downloadEventFlow = MutableSharedFlow<StorytellerDownloadEvent>(
        extraBufferCapacity = 32,
        onBufferOverflow = BufferOverflow.DROP_OLDEST,
    )
    override val downloadEvents: Flow<StorytellerDownloadEvent> = downloadEventFlow.asSharedFlow()

    var signInAnswer = StorytellerAnswer(null)
    var signInServerId: String = "fake-server-id"
    var browserStart: StorytellerBrowserStart = StorytellerBrowserStart.Started(
        StorytellerBrowserSignIn("https://storyteller.example/device?user_code=ABCD-2345", "ABCD-2345", 5_000),
    )
    var browserStep: StorytellerBrowserStep = StorytellerBrowserStep.SignedIn
    val browserSignIns = mutableListOf<String>()
    var browserChecks = 0
    var browserCancels = 0
    var signOutAnswer = StorytellerAnswer(null)
    var testConnectionAnswer = StorytellerAnswer(null)
    var setSyncEnabledAnswer = StorytellerAnswer(null)
    var syncNowAnswer = StorytellerAnswer(null)
    var catalogResult: StorytellerCatalogResult = StorytellerCatalogResult.Books(emptyList())
    var coverResult: StorytellerCoverResult = StorytellerCoverResult.Failed(StorytellerProblem.NotFound)

    val signIns = mutableListOf<Triple<String, String, String>>()
    val tokenSignIns = mutableListOf<Pair<String, String>>()
    var signOutCalls = 0
    var testConnectionCalls = 0
    val syncEnabledCalls = mutableListOf<Boolean>()
    var syncNowCalls = 0
    var returnedCalls = 0
    var catalogCalls = 0
    val coverCalls = mutableListOf<Triple<String, Boolean, Int>>()
    val downloadRequests = mutableListOf<StorytellerRequest>()
    val cancelledDownloads = mutableListOf<Long>()
    private var nextDownloadId = 1L

    fun emitDownloadEvent(event: StorytellerDownloadEvent) {
        downloadEventFlow.tryEmit(event)
    }

    override suspend fun signIn(address: String, username: String, password: String): StorytellerAnswer {
        signIns += Triple(address, username, password)
        if (signInAnswer.problem == null) {
            setup.value = (setup.value ?: StorytellerSetup()).copy(
                address = address,
                signedIn = true,
                serverId = signInServerId,
            )
            syncStatus.value = syncStatus.value.copy(authPaused = false, lastProblem = null)
        }
        return signInAnswer
    }

    override suspend fun signInWithToken(address: String, token: String): StorytellerAnswer {
        tokenSignIns += address to token
        if (signInAnswer.problem == null) {
            setup.value = (setup.value ?: StorytellerSetup()).copy(
                address = address,
                signedIn = true,
                serverId = signInServerId,
            )
            syncStatus.value = syncStatus.value.copy(authPaused = false, lastProblem = null)
        }
        return signInAnswer
    }

    override suspend fun startBrowserSignIn(address: String): StorytellerBrowserStart {
        browserSignIns += address
        return browserStart
    }

    override suspend fun checkBrowserSignIn(): StorytellerBrowserStep {
        browserChecks++
        if (browserStep == StorytellerBrowserStep.SignedIn) {
            setup.value = (setup.value ?: StorytellerSetup()).copy(
                address = browserSignIns.last(),
                signedIn = true,
                serverId = signInServerId,
            )
            syncStatus.value = syncStatus.value.copy(authPaused = false, lastProblem = null)
        }
        return browserStep
    }

    override suspend fun cancelBrowserSignIn() {
        browserCancels++
    }

    override suspend fun signOut(): StorytellerAnswer {
        signOutCalls++
        if (signOutAnswer.problem == null) {
            setup.value = (setup.value ?: StorytellerSetup()).copy(signedIn = false, serverId = null)
            syncOffers.value = emptyList()
            syncStatus.value = StorytellerSyncStatus()
            downloads.value = emptyList()
        }
        return signOutAnswer
    }

    override suspend fun testConnection(): StorytellerAnswer {
        testConnectionCalls++
        return testConnectionAnswer
    }

    override suspend fun setSyncEnabled(enabled: Boolean): StorytellerAnswer {
        syncEnabledCalls += enabled
        if (setSyncEnabledAnswer.problem == null) {
            setup.value = (setup.value ?: StorytellerSetup()).copy(syncEnabled = enabled)
        }
        return setSyncEnabledAnswer
    }

    override suspend fun syncNow(): StorytellerAnswer {
        syncNowCalls++
        return syncNowAnswer
    }

    override suspend fun returned() {
        returnedCalls++
    }

    override suspend fun fetchCatalog(): StorytellerCatalogResult {
        catalogCalls++
        return catalogResult
    }

    override suspend fun fetchCover(bookUuid: String, audiobook: Boolean, size: Int): StorytellerCoverResult {
        coverCalls += Triple(bookUuid, audiobook, size)
        return coverResult
    }

    override suspend fun download(request: StorytellerRequest): Long? {
        downloadRequests += request
        if (downloads.value.any { it.bookUuid == request.bookUuid && it.edition == request.edition }) {
            return null
        }
        val id = nextDownloadId++
        downloads.value = downloads.value + StorytellerDownload(
            downloadId = id,
            bookUuid = request.bookUuid,
            edition = request.edition,
            step = StorytellerStep.Queued,
        )
        return id
    }

    override suspend fun cancelDownload(downloadId: Long) {
        cancelledDownloads += downloadId
        downloads.value = downloads.value.filterNot { it.downloadId == downloadId }
    }
}
