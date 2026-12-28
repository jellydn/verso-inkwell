package app.versoreader.shared.library

import androidx.lifecycle.viewModelScope
import app.versoreader.shared.core.BookItem
import app.versoreader.shared.core.CompanionCandidate
import app.versoreader.shared.core.CompanionCandidates
import app.versoreader.shared.core.CompanionError
import app.versoreader.shared.core.CompanionInfo
import app.versoreader.shared.core.CompanionPair
import app.versoreader.shared.core.CompanionSide
import app.versoreader.shared.test.FakeVersoCore
import kotlin.test.AfterTest
import kotlin.test.BeforeTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancel
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain

@OptIn(ExperimentalCoroutinesApi::class)
class CompanionViewModelTest {
    private val dispatcher = StandardTestDispatcher()

    @BeforeTest
    fun setUp() {
        Dispatchers.setMain(dispatcher)
    }

    @AfterTest
    fun tearDown() {
        Dispatchers.resetMain()
    }

    private fun book(id: String) = BookItem(
        id = id,
        title = id,
        authors = "",
        series = "",
        seriesIndex = "",
        seriesNumber = "",
        format = "",
        coverKey = null,
        available = true,
    )

    /** An ebook with two audiobooks, the first suggested for it. */
    private fun core() = FakeVersoCore().apply {
        companions.infos["ebook"] = CompanionInfo(CompanionSide.Ebook, suggestions = listOf(book("audio")))
        companions.infos["audio"] = CompanionInfo(CompanionSide.Audio)
        companions.infos["other"] = CompanionInfo(CompanionSide.Audio)
        listOf("audio", "other").forEach { companions.books[it] = book(it) }
    }

    private fun TestScope.shown(core: FakeVersoCore): CompanionViewModel {
        val viewModel = CompanionViewModel(core)
        viewModel.show("ebook")
        advanceUntilIdle()
        return viewModel
    }

    @Test
    fun aSuggestionIsLinkedAndUnlinkedAgain() = runTest(dispatcher) {
        val core = core()
        val viewModel = shown(core)
        viewModel.openPicker()
        advanceUntilIdle()
        core.companions.pairs.value = listOf(CompanionPair("ebook", "other", auto = true))
        advanceUntilIdle()
        assertNull(viewModel.state.value.picker, "already linked during the scan")
        core.companions.pairs.value = emptyList()
        advanceUntilIdle()
        viewModel.link("audio")
        advanceUntilIdle()
        assertEquals(listOf(CompanionPair("ebook", "audio")), core.companions.pairs.value)
        assertEquals("audio", viewModel.state.value.info?.companion?.book?.id)

        viewModel.unlink()
        advanceUntilIdle()
        assertEquals(emptyList(), core.companions.pairs.value)
        assertNull(viewModel.state.value.info?.companion)
        viewModel.viewModelScope.cancel()
    }

    @Test
    fun aDismissedSuggestionGoes() = runTest(dispatcher) {
        val core = core()
        val viewModel = shown(core)
        // The next answer leaves the pair out, as the core does.
        core.companions.infos["ebook"] = CompanionInfo(CompanionSide.Ebook)
        viewModel.dismiss("audio")
        advanceUntilIdle()
        assertEquals(listOf("ebook" to "audio"), core.companions.dismissed)
        assertTrue(viewModel.state.value.info?.suggestions?.isEmpty() == true)
        viewModel.viewModelScope.cancel()
    }

    @Test
    fun thePickerFollowsItsQueryAndLinksTheChosenBook() = runTest(dispatcher) {
        val core = core()
        core.companions.onCandidates = { _, query ->
            val ids = listOf("audio", "other").filter { query in it }
            CompanionCandidates(ids.map { CompanionCandidate(book(it), likely = false) }, ids.size)
        }
        val viewModel = shown(core)
        viewModel.openPicker()
        advanceUntilIdle()
        assertEquals(2, viewModel.state.value.picker?.result?.total)
        viewModel.setQuery("oth")
        assertNull(viewModel.state.value.picker?.result, "old choices must not stay tappable")
        advanceUntilIdle()
        assertEquals(listOf("other"), viewModel.state.value.picker?.result?.books?.map { it.book.id })

        viewModel.link("other")
        advanceUntilIdle()
        assertNull(viewModel.state.value.picker)
        assertEquals(listOf(CompanionPair("ebook", "other")), core.companions.pairs.value)
        viewModel.viewModelScope.cancel()
    }

    @Test
    fun aFailedOrRefusedEditIsToldAndChangesNothing() = runTest(dispatcher) {
        val core = core()
        val viewModel = shown(core)
        fun failure(edit: () -> Unit): String? {
            edit()
            advanceUntilIdle()
            return viewModel.state.value.failure.also { viewModel.failureShown() }
        }
        core.companions.editError = CompanionError.Failed("disk full")
        assertEquals("companion-link-failed", failure { viewModel.link("audio") })
        assertEquals("companion-dismiss-failed", failure { viewModel.dismiss("audio") })
        assertEquals(listOf("audio"), viewModel.state.value.info?.suggestions?.map { it.id })
        core.companions.editError = CompanionError.Removed
        assertEquals("companion-removed", failure { viewModel.unlink() })
        core.companions.available = false
        assertEquals("companion-unlink-failed", failure { viewModel.unlink() })
        assertEquals(emptyList(), core.companions.pairs.value)
        viewModel.viewModelScope.cancel()
    }
}
