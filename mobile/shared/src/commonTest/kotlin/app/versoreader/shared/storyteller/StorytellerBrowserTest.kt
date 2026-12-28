package app.versoreader.shared.storyteller

import app.versoreader.shared.Destination
import app.versoreader.shared.Tab
import app.versoreader.shared.core.AudioKind
import app.versoreader.shared.core.BookAudio
import app.versoreader.shared.core.BookItem
import app.versoreader.shared.core.BookStoryteller
import app.versoreader.shared.core.LibrarySnapshot
import app.versoreader.shared.core.StorytellerBook
import app.versoreader.shared.core.StorytellerCatalogResult
import app.versoreader.shared.core.StorytellerDownload
import app.versoreader.shared.core.StorytellerDownloadEvent
import app.versoreader.shared.core.StorytellerEdition
import app.versoreader.shared.core.StorytellerFile
import app.versoreader.shared.core.StorytellerProblem
import app.versoreader.shared.core.StorytellerSeries
import app.versoreader.shared.core.StorytellerSetup
import app.versoreader.shared.core.StorytellerStep
import app.versoreader.shared.core.StorytellerSyncStatus
import app.versoreader.shared.core.Strings
import app.versoreader.shared.destination
import app.versoreader.shared.library.LibraryViewModel
import app.versoreader.shared.settings.SettingIds
import app.versoreader.shared.settings.SettingText
import app.versoreader.shared.settings.SettingsPage
import app.versoreader.shared.settings.SettingsStore
import app.versoreader.shared.settings.StorytellerAuthMode
import app.versoreader.shared.settings.StorytellerSettingsViewModel
import app.versoreader.shared.settings.settingsPage
import app.versoreader.shared.settings.storytellerProblemText
import app.versoreader.shared.test.FakeVersoCore
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import kotlin.test.AfterTest
import kotlin.test.BeforeTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

@OptIn(ExperimentalCoroutinesApi::class)
class StorytellerBrowserTest {
    private val dispatcher = StandardTestDispatcher()

    @BeforeTest
    fun setUp() {
        Dispatchers.setMain(dispatcher)
    }

    @AfterTest
    fun tearDown() {
        Dispatchers.resetMain()
    }

    private fun signedInCore(serverId: String = "srv-1"): FakeVersoCore = FakeVersoCore().apply {
        storyteller.setup.value = StorytellerSetup(
            address = "https://books.example.com",
            signedIn = true,
            serverId = serverId,
            syncEnabled = true,
        )
    }

    private fun sampleCatalog(): List<StorytellerBook> = listOf(
        StorytellerBook(
            uuid = "11111111-1111-1111-1111-111111111111",
            title = "Café at the Edge",
            subtitle = "A Readaloud Novel",
            authors = listOf("Ada Lovelace"),
            narrators = listOf("Grace Hopper"),
            series = listOf(StorytellerSeries("Chronicles", 1.0)),
            readaloud = StorytellerFile(size = 42_000_000L, durationMs = 7_200_000L),
            ebook = StorytellerFile(size = 2_000_000L),
        ),
        StorytellerBook(
            uuid = "22222222-2222-2222-2222-222222222222",
            title = "Soundscapes",
            authors = listOf("Alan Turing"),
            narrators = listOf("Katherine Johnson"),
            audiobook = StorytellerFile(size = 120_000_000L, durationMs = 18_000_000L),
        ),
        StorytellerBook(
            uuid = "33333333-3333-3333-3333-333333333333",
            title = "Quiet Pages",
            authors = listOf("Mary Shelley"),
            ebook = StorytellerFile(size = 1_500_000L),
        ),
    )

    private fun localBook(
        id: String,
        title: String,
        serverId: String,
        bookUuid: String,
        edition: StorytellerEdition,
        audioKind: AudioKind? = null,
    ) = BookItem(
        id = id,
        title = title,
        authors = "",
        series = "",
        seriesIndex = "",
        seriesNumber = "",
        format = if (audioKind == AudioKind.Audiobook) "m4b" else "epub",
        coverKey = null,
        available = true,
        audio = audioKind?.let { BookAudio(kind = it) },
        storyteller = BookStoryteller(serverId = serverId, bookUuid = bookUuid, edition = edition),
    )

    @Test
    fun signOutClearsLibraryShortcutAndBrowserState() = runTest(dispatcher) {
        val core = signedInCore()
        core.storyteller.catalogResult = StorytellerCatalogResult.Books(sampleCatalog())
        val libraryVm = LibraryViewModel(core, SettingsStore(core))
        val browserVm = StorytellerBrowserViewModel(core)
        browserVm.open()
        advanceUntilIdle()

        assertTrue(libraryVm.state.value.storytellerConfigured)
        assertTrue(browserVm.state.value.signedIn)
        assertEquals(3, browserVm.state.value.books.size)

        core.storyteller.signOut()
        advanceUntilIdle()

        assertFalse(libraryVm.state.value.storytellerConfigured)
        assertFalse(browserVm.state.value.signedIn)
        assertTrue(browserVm.state.value.books.isEmpty())
        assertTrue(browserVm.state.value.downloaded.isEmpty())
    }

    @Test
    fun downloadProgressAndCancelTransitions() = runTest(dispatcher) {
        val core = signedInCore()
        val catalog = sampleCatalog()
        core.storyteller.catalogResult = StorytellerCatalogResult.Books(catalog)
        val vm = StorytellerBrowserViewModel(core)
        vm.open()
        advanceUntilIdle()

        val book = catalog[0]
        val key = StorytellerEditionKey(book.uuid, StorytellerEdition.Readaloud)
        vm.download(book, StorytellerEdition.Readaloud)
        advanceUntilIdle()

        val queued = vm.state.value.downloads[key]
        assertNotNull(queued)
        assertEquals(StorytellerStep.Queued, queued.step)
        assertNull(downloadFraction(queued.step))

        core.storyteller.downloads.value = listOf(
            StorytellerDownload(
                downloadId = queued.downloadId,
                bookUuid = book.uuid,
                edition = StorytellerEdition.Readaloud,
                step = StorytellerStep.Downloading(done = 21_000_000L, total = 42_000_000L),
            ),
        )
        advanceUntilIdle()

        val downloading = vm.state.value.downloads[key]
        assertNotNull(downloading)
        assertEquals(0.5f, downloadFraction(downloading.step))
        val strings = object : Strings {
            override val code = "en"
            override val name = "English"
            override fun t(id: String): String = id
            override fun fmt(id: String, args: Map<String, String>): String = "$id:${args["percent"]}%:${args["done"]}/${args["total"]}"
            override fun count(id: String, count: Long): String = "$id:$count"
        }
        assertTrue(downloadStepText(downloading.step, strings).contains("50%"))

        vm.cancelDownload(queued.downloadId)
        core.storyteller.emitDownloadEvent(
            StorytellerDownloadEvent.Failed(queued.downloadId, StorytellerProblem.Cancelled),
        )
        advanceUntilIdle()

        assertNull(vm.state.value.downloads[key])
        assertEquals(listOf(queued.downloadId), core.storyteller.cancelledDownloads)
        assertNull(vm.state.value.notice)
    }

    @Test
    fun downloadedMatchingRespectsServerIdAndOpensCorrectDestination() = runTest(dispatcher) {
        val core = signedInCore(serverId = "srv-1")
        val catalog = sampleCatalog()
        core.storyteller.catalogResult = StorytellerCatalogResult.Books(catalog)

        val readaloudLocal = localBook(
            id = "local-ra",
            title = "Café at the Edge",
            serverId = "srv-1",
            bookUuid = catalog[0].uuid,
            edition = StorytellerEdition.Readaloud,
            audioKind = AudioKind.Readaloud,
        )
        val audioLocal = localBook(
            id = "local-audio",
            title = "Soundscapes",
            serverId = "srv-1",
            bookUuid = catalog[1].uuid,
            edition = StorytellerEdition.Audiobook,
            audioKind = AudioKind.Audiobook,
        )
        val unavailableLocal = localBook(
            id = "local-missing",
            title = "Café at the Edge",
            serverId = "srv-1",
            bookUuid = catalog[0].uuid,
            edition = StorytellerEdition.Ebook,
        ).copy(available = false)
        val otherServerBook = localBook(
            id = "local-other",
            title = "Quiet Pages",
            serverId = "srv-other",
            bookUuid = catalog[2].uuid,
            edition = StorytellerEdition.Ebook,
        )
        core.library.librarySnapshot.value = LibrarySnapshot(
            books = listOf(readaloudLocal, audioLocal, unavailableLocal, otherServerBook),
            revision = 1L,
            cached = false,
            partial = false,
        )

        val vm = StorytellerBrowserViewModel(core)
        vm.open()
        advanceUntilIdle()

        val downloaded = vm.state.value.downloaded
        assertEquals(readaloudLocal, downloaded[StorytellerEditionKey(catalog[0].uuid, StorytellerEdition.Readaloud)])
        assertEquals(audioLocal, downloaded[StorytellerEditionKey(catalog[1].uuid, StorytellerEdition.Audiobook)])
        assertNull(downloaded[StorytellerEditionKey(catalog[0].uuid, StorytellerEdition.Ebook)])
        assertNull(downloaded[StorytellerEditionKey(catalog[2].uuid, StorytellerEdition.Ebook)])

        // Verify direct open routing: Readaloud/Ebook -> Reader, Audiobook -> Player, both over StorytellerBrowser.
        assertEquals(
            Destination.Reader,
            destination(
                tab = Tab.Library, group = false, search = false, stats = false,
                details = false, reader = true, dictionaries = false, storytellerBrowser = true,
            ),
        )
        assertEquals(
            Destination.Player,
            destination(
                tab = Tab.Library, group = false, search = false, stats = false,
                details = false, reader = false, dictionaries = false, player = true, storytellerBrowser = true,
            ),
        )
        assertTrue(readaloudLocal.audio?.kind != AudioKind.Audiobook)
        assertEquals(AudioKind.Audiobook, audioLocal.audio?.kind)
    }

    @Test
    fun searchFilterEditionBadgesAndLoginRejectedReauth() = runTest(dispatcher) {
        val core = signedInCore()
        val catalog = sampleCatalog()
        core.storyteller.catalogResult = StorytellerCatalogResult.Books(catalog)
        core.library.librarySnapshot.value = LibrarySnapshot(
            books = listOf(
                localBook(
                    id = "local-eb",
                    title = "Quiet Pages",
                    serverId = "srv-1",
                    bookUuid = catalog[2].uuid,
                    edition = StorytellerEdition.Ebook,
                ),
            ),
            revision = 1L,
            cached = false,
            partial = false,
        )

        val vm = StorytellerBrowserViewModel(core)
        vm.open()
        advanceUntilIdle()

        // Edition order and badge label IDs.
        assertEquals(
            listOf(StorytellerEdition.Readaloud, StorytellerEdition.Ebook),
            catalog[0].availableEditions().map { it.first },
        )
        assertEquals("storyteller-edition-readaloud", editionLabelId(StorytellerEdition.Readaloud))
        assertEquals("storyteller-edition-ebook", editionLabelId(StorytellerEdition.Ebook))
        assertEquals("storyteller-edition-audiobook", editionLabelId(StorytellerEdition.Audiobook))

        // Accent-insensitive title search & narrator search.
        vm.setQuery("cafe")
        assertEquals(listOf(catalog[0].uuid), vm.state.value.filteredBooks.map { it.uuid })
        vm.setQuery("katherine")
        assertEquals(listOf(catalog[1].uuid), vm.state.value.filteredBooks.map { it.uuid })
        vm.setQuery("")

        // Edition & downloaded filters.
        vm.setFilter(StorytellerFilter.Audiobook)
        assertEquals(listOf(catalog[1].uuid), vm.state.value.filteredBooks.map { it.uuid })
        vm.setFilter(StorytellerFilter.Downloaded)
        assertEquals(listOf(catalog[2].uuid), vm.state.value.filteredBooks.map { it.uuid })
        vm.setFilter(StorytellerFilter.All)
        assertEquals(3, vm.state.value.filteredBooks.size)

        // LoginRejected triggers reauth action; Offline does not.
        core.storyteller.catalogResult = StorytellerCatalogResult.Failed(StorytellerProblem.LoginRejected)
        vm.refresh()
        advanceUntilIdle()
        assertEquals(StorytellerProblem.LoginRejected, vm.state.value.error)
        assertTrue(vm.state.value.errorNeedsReauth)
        assertNotNull(storytellerProblemText(StorytellerProblem.LoginRejected))

        core.storyteller.catalogResult = StorytellerCatalogResult.Failed(StorytellerProblem.NotAllowed)
        vm.refresh()
        advanceUntilIdle()
        assertTrue(vm.state.value.errorNeedsReauth)

        core.storyteller.catalogResult = StorytellerCatalogResult.Failed(StorytellerProblem.Offline)
        vm.refresh()
        advanceUntilIdle()
        assertFalse(vm.state.value.errorNeedsReauth)
    }

    @Test
    fun untrustedCatalogDuplicatesAndExtremeMetricsAreHandledSafely() = runTest(dispatcher) {
        val core = signedInCore()
        val catalog = sampleCatalog()
        // Duplicate UUID from a misbehaving server must not crash LazyColumn keyed by uuid.
        core.storyteller.catalogResult = StorytellerCatalogResult.Books(catalog + catalog[0].copy(title = "Duplicate"))
        val vm = StorytellerBrowserViewModel(core)
        vm.open()
        advanceUntilIdle()

        assertEquals(3, vm.state.value.books.size)
        assertEquals("Café at the Edge", vm.state.value.books.first().title)

        val strings = object : Strings {
            override val code = "en"
            override val name = "English"
            override fun t(id: String) = id
            override fun fmt(id: String, args: Map<String, String>) =
                args.entries.joinToString(",") { "${it.key}=${it.value}" }
            override fun count(id: String, count: Long) = "$id:$count"
        }
        val huge = editionDetails(
            StorytellerFile(size = 1_000_000_000_000_000_000L, durationMs = Long.MAX_VALUE),
            strings,
        )
        assertNotNull(huge)
        assertFalse(huge.contains("-"), "huge duration/size must not overflow negative: $huge")
        assertEquals("\u2068Chronicles\u2069", formatSeries(StorytellerSeries("Chronicles", Double.NaN)))
    }

    @Test
    fun downloadCompletedAndFailedEventsEmitExpectedNotices() = runTest(dispatcher) {
        val core = signedInCore()
        val catalog = sampleCatalog()
        core.storyteller.catalogResult = StorytellerCatalogResult.Books(catalog)
        val vm = StorytellerBrowserViewModel(core)
        vm.open()
        advanceUntilIdle()

        // Completed download emits a snackbar naming the book without re-auth.
        vm.download(catalog[0], StorytellerEdition.Readaloud)
        advanceUntilIdle()
        val dl1 = assertNotNull(vm.state.value.downloads[StorytellerEditionKey(catalog[0].uuid, StorytellerEdition.Readaloud)])
        core.storyteller.emitDownloadEvent(StorytellerDownloadEvent.Downloaded(dl1.downloadId, "local-ra"))
        advanceUntilIdle()
        val doneNotice = assertNotNull(vm.state.value.notice)
        val doneKey = doneNotice.message as SettingText.Key
        assertEquals("storyteller-browser-download-done", doneKey.id)
        assertTrue(doneKey.args["title"]?.contains("Café at the Edge") == true)
        assertFalse(doneNotice.needsReauth)
        vm.noticeShown(doneNotice.id)
        assertNull(vm.state.value.notice)

        // Auth failure emits a snackbar with the re-auth action.
        vm.download(catalog[0], StorytellerEdition.Ebook)
        advanceUntilIdle()
        val dl2 = assertNotNull(vm.state.value.downloads[StorytellerEditionKey(catalog[0].uuid, StorytellerEdition.Ebook)])
        core.storyteller.emitDownloadEvent(
            StorytellerDownloadEvent.Failed(dl2.downloadId, StorytellerProblem.LoginRejected),
        )
        advanceUntilIdle()
        val authNotice = assertNotNull(vm.state.value.notice)
        assertEquals("storyteller-problem-login", (authNotice.message as SettingText.Key).id)
        assertTrue(authNotice.needsReauth)

        // Non-auth failure emits a snackbar without the re-auth action.
        vm.download(catalog[1], StorytellerEdition.Audiobook)
        advanceUntilIdle()
        val dl3 = assertNotNull(vm.state.value.downloads[StorytellerEditionKey(catalog[1].uuid, StorytellerEdition.Audiobook)])
        core.storyteller.emitDownloadEvent(
            StorytellerDownloadEvent.Failed(dl3.downloadId, StorytellerProblem.Offline),
        )
        advanceUntilIdle()
        val offlineNotice = assertNotNull(vm.state.value.notice)
        assertEquals("sync-problem-offline", (offlineNotice.message as SettingText.Key).id)
        assertFalse(offlineNotice.needsReauth)
    }

    @Test
    fun reauthFlowRevealsInlineFormAndAutoRefreshesBrowser() = runTest(dispatcher) {
        val core = signedInCore(serverId = "srv-1")
        core.storyteller.signInServerId = "srv-1"
        val catalog = sampleCatalog()
        core.storyteller.catalogResult = StorytellerCatalogResult.Failed(StorytellerProblem.NotAllowed)

        val browserVm = StorytellerBrowserViewModel(core)
        val settingsVm = StorytellerSettingsViewModel(core)
        browserVm.open()
        advanceUntilIdle()

        assertEquals(StorytellerProblem.NotAllowed, browserVm.state.value.error)
        assertTrue(browserVm.state.value.errorNeedsReauth)
        assertFalse(browserVm.state.value.authPaused)

        // Tapping "Sign in again" reveals the inline re-auth form even when authPaused is false.
        settingsVm.requestReauth()
        advanceUntilIdle()
        assertTrue(settingsVm.state.value.reauthRequested)
        val reauthRows = settingsPage(
            SettingsPage.Storyteller,
            core.settings.phoneSettings,
            storyteller = settingsVm.state.value,
        ).rows
        assertTrue(reauthRows.any { it.id == SettingIds.StorytellerSignIn })

        // Re-authenticating to the same server clears reauthRequested and refreshes the browser.
        core.storyteller.catalogResult = StorytellerCatalogResult.Books(catalog)
        settingsVm.setAuthMode(StorytellerAuthMode.Token)
        settingsVm.signIn("full-access-token")
        advanceUntilIdle()
        assertFalse(settingsVm.state.value.reauthRequested)
        assertEquals(1L, settingsVm.signInSuccessToken.value)
        browserVm.onReauthenticated()
        advanceUntilIdle()
        assertNull(browserVm.state.value.error)
        assertEquals(3, browserVm.state.value.books.size)

        // Clearing authPaused (true -> false) also auto-refreshes a browser stuck on an auth error.
        core.storyteller.syncStatus.value = StorytellerSyncStatus(authPaused = true)
        core.storyteller.catalogResult = StorytellerCatalogResult.Failed(StorytellerProblem.LoginRejected)
        browserVm.refresh()
        advanceUntilIdle()
        assertTrue(browserVm.state.value.authPaused)
        assertEquals(StorytellerProblem.LoginRejected, browserVm.state.value.error)

        core.storyteller.catalogResult = StorytellerCatalogResult.Books(catalog)
        core.storyteller.syncStatus.value = StorytellerSyncStatus(authPaused = false)
        advanceUntilIdle()
        assertFalse(browserVm.state.value.authPaused)
        assertNull(browserVm.state.value.error)
        assertEquals(3, browserVm.state.value.books.size)

        // Leaving Storyteller settings clears reauthRequested.
        settingsVm.requestReauth()
        advanceUntilIdle()
        assertTrue(settingsVm.state.value.reauthRequested)
        settingsVm.clearReauth()
        advanceUntilIdle()
        assertFalse(settingsVm.state.value.reauthRequested)
    }
}
