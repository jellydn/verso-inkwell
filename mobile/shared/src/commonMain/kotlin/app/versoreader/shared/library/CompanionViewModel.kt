/**
 * Book Details' companion: the linked book, the suggestion to link one, and the picker. It asks
 * about the shown book again whenever the pairs or the library change.
 */
package app.versoreader.shared.library

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import app.versoreader.shared.core.CompanionCandidates
import app.versoreader.shared.core.CompanionConsumer
import app.versoreader.shared.core.CompanionEditResult
import app.versoreader.shared.core.CompanionError
import app.versoreader.shared.core.CompanionInfo
import app.versoreader.shared.core.VersoCore
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

data class CompanionUiState(
    /** The book the rest is about. */
    val bookId: String? = null,
    val info: CompanionInfo? = null,
    /** Open while not null. */
    val picker: CompanionPickerState? = null,
    /** An edit is being saved; another waits for it. */
    val busy: Boolean = false,
    /** The message of an edit that failed, until it is shown. */
    val failure: String? = null,
)

data class CompanionPickerState(
    val query: String = "",
    /** Null until the first answer. */
    val result: CompanionCandidates? = null,
    val failed: Boolean = false,
)

class CompanionViewModel(private val core: VersoCore) : ViewModel() {
    private val _state = MutableStateFlow(CompanionUiState())
    val state: StateFlow<CompanionUiState> = _state.asStateFlow()

    /** Counts the edits that changed no pair, as a dismissal, so that the book is asked about again. */
    private val edits = MutableStateFlow(0)

    init {
        val library = combine(core.companions.pairs, core.library.librarySnapshot, edits) { pairs, books, edit ->
            Triple(pairs, books, edit)
        }
        viewModelScope.launch(start = CoroutineStart.UNDISPATCHED) {
            combine(_state.map { it.bookId }.distinctUntilChanged(), library) { id, _ -> id }.collectLatest { id ->
                if (id == null) return@collectLatest
                val info = core.companions.companion(id, CompanionConsumer.Details) ?: return@collectLatest
                _state.update { state ->
                    if (state.bookId != id) state else state.copy(
                        info = info,
                        picker = state.picker.takeIf { info.side != null && info.companion == null },
                    )
                }
            }
        }
        viewModelScope.launch(start = CoroutineStart.UNDISPATCHED) {
            val asked = _state.map { state -> state.picker?.let { state.bookId to it.query } }.distinctUntilChanged()
            combine(asked, library) { ask, _ -> ask }.collectLatest { ask ->
                val (id, query) = ask ?: return@collectLatest
                if (id == null) return@collectLatest
                val result = core.companions.candidates(id, query)
                _state.update { state ->
                    val picker = state.picker
                    if (state.bookId != id || picker?.query != query) return@update state
                    state.copy(
                        picker = picker.copy(
                            result = result?.takeIf { it.error == null },
                            failed = result == null || result.error != null,
                        ),
                    )
                }
            }
        }
    }

    /** Book Details shows [bookId]. */
    fun show(bookId: String) {
        _state.update {
            if (it.bookId == bookId) it else CompanionUiState(bookId = bookId, busy = it.busy, failure = it.failure)
        }
    }

    fun openPicker() {
        _state.update { it.copy(picker = CompanionPickerState()) }
    }

    fun setQuery(query: String) {
        _state.update { state ->
            val picker = state.picker ?: return@update state
            if (picker.query == query) state else state.copy(picker = CompanionPickerState(query))
        }
    }

    fun closePicker() {
        _state.update { it.copy(picker = null) }
    }

    /** Links the shown book with [other], chosen in the picker or suggested. */
    fun link(other: String) = edit("companion-link-failed") { core.companions.link(it, other) }

    fun unlink() = edit("companion-unlink-failed") { core.companions.unlink(it) }

    fun dismiss(other: String) = edit("companion-dismiss-failed", gone = other) { core.companions.dismiss(it, other) }

    fun failureShown() {
        _state.update { it.copy(failure = null) }
    }

    /** [gone] is a suggestion that goes at once when the edit is saved. */
    private fun edit(failed: String, gone: String? = null, change: suspend (String) -> CompanionEditResult?) {
        val id = _state.value.bookId ?: return
        if (_state.value.busy) return
        // Closed at once, so that a failure's notice isn't under the sheet.
        _state.update { it.copy(busy = true, picker = null) }
        viewModelScope.launch {
            val result = change(id)
            val failure = when {
                result?.error == CompanionError.Removed -> "companion-removed"
                result == null || result.error != null -> failed
                else -> null
            }
            _state.update { state ->
                val info = state.info?.takeIf { state.bookId == id && failure == null && gone != null }
                    ?.let { it.copy(suggestions = it.suggestions.filterNot { book -> book.id == gone }) }
                state.copy(busy = false, failure = failure, info = info ?: state.info)
            }
            edits.update { it + 1 }
        }
    }
}
