package app.versoreader.shared.storyteller

import androidx.compose.runtime.Immutable
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import app.versoreader.shared.core.BookItem
import app.versoreader.shared.core.StorytellerBook
import app.versoreader.shared.core.StorytellerCatalogResult
import app.versoreader.shared.core.StorytellerDownload
import app.versoreader.shared.core.StorytellerDownloadEvent
import app.versoreader.shared.core.StorytellerEdition
import app.versoreader.shared.core.StorytellerFile
import app.versoreader.shared.core.StorytellerProblem
import app.versoreader.shared.core.StorytellerRequest
import app.versoreader.shared.core.VersoCore
import app.versoreader.shared.i18n.isolateBidi
import app.versoreader.shared.i18n.safeDisplayName
import app.versoreader.shared.i18n.stripAccents
import app.versoreader.shared.settings.SettingText
import app.versoreader.shared.settings.key
import app.versoreader.shared.settings.storytellerProblemText
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/** Edition/state filter for the Storyteller catalog browser. */
enum class StorytellerFilter { All, Readaloud, Ebook, Audiobook, Downloaded }

/** Identifies one downloadable edition of a Storyteller book. */
data class StorytellerEditionKey(
    val bookUuid: String,
    val edition: StorytellerEdition,
)

/** One-shot snackbar notice shown over the Storyteller browser. */
data class StorytellerBrowserNotice(
    val id: Long,
    val message: SettingText,
    val needsReauth: Boolean = false,
)

@Immutable
data class StorytellerBrowserUiState(
    val visible: Boolean = false,
    val signedIn: Boolean = false,
    val serverId: String? = null,
    val serverAddress: String = "",
    val authPaused: Boolean = false,
    val loading: Boolean = false,
    val books: List<StorytellerBook> = emptyList(),
    val query: String = "",
    val filter: StorytellerFilter = StorytellerFilter.All,
    val error: StorytellerProblem? = null,
    val downloads: Map<StorytellerEditionKey, StorytellerDownload> = emptyMap(),
    val downloaded: Map<StorytellerEditionKey, BookItem> = emptyMap(),
    val notice: StorytellerBrowserNotice? = null,
) {
    /** Books matching the active [filter] and search [query]. */
    val filteredBooks: List<StorytellerBook>
        get() = filterStorytellerBooks(books, query, filter, downloaded)

    /** True when the current catalog error requires re-signing in or replacing the token. */
    val errorNeedsReauth: Boolean
        get() = error.needsReauth()
}

internal fun StorytellerProblem?.needsReauth(): Boolean = when (this) {
    StorytellerProblem.LoginRejected,
    StorytellerProblem.NotAllowed,
    StorytellerProblem.SignedOut,
    -> true
    else -> false
}

/** The available editions of [book] in display order (Readaloud first). */
internal fun StorytellerBook.availableEditions(): List<Pair<StorytellerEdition, StorytellerFile>> = buildList {
    readaloud?.let { add(StorytellerEdition.Readaloud to it) }
    ebook?.let { add(StorytellerEdition.Ebook to it) }
    audiobook?.let { add(StorytellerEdition.Audiobook to it) }
}

internal fun StorytellerBook.fileFor(edition: StorytellerEdition): StorytellerFile? = when (edition) {
    StorytellerEdition.Readaloud -> readaloud
    StorytellerEdition.Ebook -> ebook
    StorytellerEdition.Audiobook -> audiobook
}

internal fun filterStorytellerBooks(
    books: List<StorytellerBook>,
    query: String,
    filter: StorytellerFilter,
    downloaded: Map<StorytellerEditionKey, BookItem>,
): List<StorytellerBook> {
    val needle = normalizeSearch(query)
    return books.filter { book ->
        val matchesFilter = when (filter) {
            StorytellerFilter.All -> true
            StorytellerFilter.Readaloud -> book.readaloud != null
            StorytellerFilter.Ebook -> book.ebook != null
            StorytellerFilter.Audiobook -> book.audiobook != null
            StorytellerFilter.Downloaded -> StorytellerEdition.entries.any { edition ->
                downloaded.containsKey(StorytellerEditionKey(book.uuid, edition))
            }
        }
        if (!matchesFilter) return@filter false
        if (needle.isEmpty()) return@filter true
        matchesQuery(book, needle)
    }
}

private fun matchesQuery(book: StorytellerBook, needle: String): Boolean {
    if (normalizeSearch(book.title).contains(needle)) return true
    if (book.subtitle != null && normalizeSearch(book.subtitle).contains(needle)) return true
    if (book.authors.any { normalizeSearch(it).contains(needle) }) return true
    if (book.narrators.any { normalizeSearch(it).contains(needle) }) return true
    if (book.series.any { normalizeSearch(it.name).contains(needle) }) return true
    return false
}

private fun normalizeSearch(text: String): String =
    stripAccents(safeDisplayName(text)).trim().lowercase()

/**
 * Owns the Storyteller Library browser state: catalog fetch, search and filter,
 * active downloads, downloaded-book matching against the local library, and
 * download completion/failure notices.
 */
class StorytellerBrowserViewModel(private val core: VersoCore) : ViewModel() {
    private val _state = MutableStateFlow(StorytellerBrowserUiState())
    val state: StateFlow<StorytellerBrowserUiState> = _state.asStateFlow()

    private var fetchJob: Job? = null
    private var loadedServerId: String? = null
    private var hasLoaded = false
    private var noticeCounter = 0L
    private val downloadTitles = mutableMapOf<Long, String>()
    private val finishedDownloads = ArrayDeque<Long>()

    private fun recordFinished(downloadId: Long) {
        finishedDownloads.addLast(downloadId)
        while (finishedDownloads.size > 64) finishedDownloads.removeFirst()
    }

    init {
        viewModelScope.launch {
            core.storyteller.setup.collect { setup ->
                val signedIn = setup?.signedIn == true
                val serverId = if (signedIn) setup.serverId else null
                val address = setup?.address.orEmpty()
                val wasSignedIn = _state.value.signedIn
                val previousServerId = _state.value.serverId
                if (!signedIn) {
                    fetchJob?.cancel()
                    fetchJob = null
                    hasLoaded = false
                    loadedServerId = null
                    downloadTitles.clear()
                    finishedDownloads.clear()
                    _state.update {
                        it.copy(
                            signedIn = false,
                            serverId = null,
                            serverAddress = address,
                            loading = false,
                            books = emptyList(),
                            error = null,
                            downloaded = emptyMap(),
                        )
                    }
                } else {
                    val serverChanged = !wasSignedIn || previousServerId != serverId
                    _state.update {
                        it.copy(
                            signedIn = true,
                            serverId = serverId,
                            serverAddress = address,
                            error = if (serverChanged) null else it.error,
                        )
                    }
                    if (_state.value.visible && (serverChanged || !hasLoaded)) {
                        refresh()
                    }
                }
            }
        }
        viewModelScope.launch {
            core.storyteller.syncStatus.collect { status ->
                val wasPaused = _state.value.authPaused
                _state.update { it.copy(authPaused = status.authPaused) }
                if (wasPaused && !status.authPaused && _state.value.visible && _state.value.errorNeedsReauth) {
                    refresh()
                }
            }
        }
        viewModelScope.launch {
            core.storyteller.downloads.collect { list ->
                val booksByUuid = _state.value.books.associateBy { it.uuid }
                for (dl in list) {
                    if (dl.downloadId !in downloadTitles) {
                        booksByUuid[dl.bookUuid]?.title?.let { downloadTitles[dl.downloadId] = it }
                    }
                }
                val map = list.associateBy { StorytellerEditionKey(it.bookUuid, it.edition) }
                _state.update { it.copy(downloads = map) }
            }
        }
        viewModelScope.launch {
            combine(
                core.storyteller.setup,
                core.library.librarySnapshot,
            ) { setup, snapshot ->
                val serverId = if (setup?.signedIn == true) setup.serverId else null
                if (serverId.isNullOrEmpty() || snapshot == null) {
                    emptyMap()
                } else {
                    buildMap {
                        for (book in snapshot.books) {
                            if (!book.available) continue
                            val st = book.storyteller ?: continue
                            if (st.serverId == serverId) {
                                put(StorytellerEditionKey(st.bookUuid, st.edition), book)
                            }
                        }
                    }
                }
            }.collect { matched ->
                _state.update { it.copy(downloaded = matched) }
            }
        }
        viewModelScope.launch {
            core.storyteller.downloadEvents.collect { event ->
                when (event) {
                    is StorytellerDownloadEvent.Downloaded -> {
                        recordFinished(event.downloadId)
                        val title = downloadTitles.remove(event.downloadId)
                            ?: event.bookId?.let { id ->
                                core.library.librarySnapshot.value?.books?.firstOrNull { it.id == id }?.title
                            }
                        if (title != null) {
                            val clean = isolateBidi(safeDisplayName(title))
                            emitNotice(key("storyteller-browser-download-done", "title" to clean))
                        }
                    }
                    is StorytellerDownloadEvent.Failed -> {
                        recordFinished(event.downloadId)
                        downloadTitles.remove(event.downloadId)
                        if (event.problem != StorytellerProblem.Cancelled) {
                            emitNotice(
                                message = storytellerProblemText(event.problem),
                                needsReauth = event.problem.needsReauth(),
                            )
                        }
                    }
                }
            }
        }
    }

    fun open() {
        val current = _state.value
        _state.update { it.copy(visible = true) }
        if (current.signedIn && (!hasLoaded || loadedServerId != current.serverId || current.error != null)) {
            refresh()
        }
    }

    fun close() {
        _state.update { it.copy(visible = false) }
    }

    /** Refreshes the catalog after re-authenticating to the same server while showing an auth error. */
    fun onReauthenticated() {
        val current = _state.value
        if (current.visible && current.signedIn && current.errorNeedsReauth) {
            refresh()
        }
    }

    fun refresh() {
        val current = _state.value
        if (!current.signedIn) {
            fetchJob?.cancel()
            fetchJob = null
            _state.update { it.copy(loading = false, books = emptyList(), error = null) }
            return
        }
        val expectedServerId = current.serverId
        fetchJob?.cancel()
        _state.update { it.copy(loading = true, error = null) }
        fetchJob = viewModelScope.launch {
            val result = core.storyteller.fetchCatalog()
            if (!_state.value.signedIn || _state.value.serverId != expectedServerId) return@launch
            when (result) {
                is StorytellerCatalogResult.Books -> {
                    hasLoaded = true
                    loadedServerId = expectedServerId
                    val uniqueBooks = result.books.distinctBy { it.uuid }
                    _state.update {
                        it.copy(
                            loading = false,
                            books = uniqueBooks,
                            error = null,
                        )
                    }
                }
                is StorytellerCatalogResult.Failed -> {
                    _state.update {
                        it.copy(
                            loading = false,
                            error = result.problem,
                        )
                    }
                }
            }
        }
    }

    fun setQuery(query: String) {
        _state.update { it.copy(query = query) }
    }

    fun setFilter(filter: StorytellerFilter) {
        _state.update { it.copy(filter = filter) }
    }

    fun download(book: StorytellerBook, edition: StorytellerEdition) {
        val file = book.fileFor(edition) ?: return
        viewModelScope.launch {
            val id = core.storyteller.download(
                StorytellerRequest(
                    bookUuid = book.uuid,
                    edition = edition,
                    title = book.title,
                    author = book.authors.firstOrNull().orEmpty(),
                    size = file.size,
                ),
            )
            if (id != null && id !in finishedDownloads) {
                downloadTitles[id] = book.title
            }
        }
    }

    fun cancelDownload(downloadId: Long) {
        viewModelScope.launch {
            core.storyteller.cancelDownload(downloadId)
        }
    }

    fun noticeShown(id: Long) {
        _state.update { if (it.notice?.id == id) it.copy(notice = null) else it }
    }

    private fun emitNotice(message: SettingText, needsReauth: Boolean = false) {
        noticeCounter += 1
        _state.update { it.copy(notice = StorytellerBrowserNotice(noticeCounter, message, needsReauth)) }
    }
}
