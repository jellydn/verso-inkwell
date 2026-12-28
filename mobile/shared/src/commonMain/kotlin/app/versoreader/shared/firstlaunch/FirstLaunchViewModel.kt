package app.versoreader.shared.firstlaunch

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import app.versoreader.shared.core.FirstLaunchStep
import app.versoreader.shared.core.VersoCore
import app.versoreader.shared.imports.FolderPick
import app.versoreader.shared.imports.Importer
import app.versoreader.shared.settings.SettingsStore
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

data class FirstLaunchState(
    /** Null while the library and saved settings are still loading. */
    val show: Boolean? = null,
    /** The screen to show while [show] is true. */
    val step: FirstLaunchStep = FirstLaunchStep.Welcome,
    /** Whether at least one folder is linked; controls Back from Look and the books counter. */
    val hasLinkedFolder: Boolean = false,
    /** A picked folder whose grant was only temporary, named for the explanation. */
    val temporaryFolder: String? = null,
)

/**
 * Decides whether this install still needs first launch, and walks a new one
 * through its screens. A new install has a saved step and continues from it.
 * Without one, an install with managed or linked books is never shown as new,
 * and the welcome screen is the only one. Opening a book or importing a shared
 * file ends it anywhere; choosing a folder or tapping Next moves on.
 */
class FirstLaunchViewModel(
    private val core: VersoCore,
    private val importer: Importer,
    private val settings: SettingsStore,
) : ViewModel() {
    private val _state = MutableStateFlow(FirstLaunchState())
    val state: StateFlow<FirstLaunchState> = _state.asStateFlow()

    init {
        viewModelScope.launch(start = CoroutineStart.UNDISPATCHED) { decide() }
    }

    private suspend fun decide() {
        // Decided from the settings alone, so later starts don't wait for the library.
        // Null is settings that can't be read: an install, not a new one.
        val saved = settings.load()
        if (saved == null || saved.firstLaunchDone) {
            _state.update { it.copy(show = false) }
            return
        }
        // Books and folders may already be there by now, so a saved step goes first.
        saved.firstLaunchStep?.let { step ->
            val linked = core.linked.linkedFolders().isNotEmpty()
            _state.update { if (it.show != null) it else it.copy(show = true, step = step, hasLinkedFolder = linked) }
            return
        }
        // A partial listing may still be empty although the install has books.
        val snapshot = core.library.librarySnapshot.filterNotNull().first { it.books.isNotEmpty() || !it.partial }
        val linked = core.linked.linkedFolders().isNotEmpty()
        val seen = snapshot.books.isNotEmpty() || linked
        if (seen) markSeen()
        // A late pick or import may have completed while the library was being read.
        _state.update { if (it.show != null) it else it.copy(show = !seen, hasLinkedFolder = linked) }
    }

    /** Leaves a page for the one after it; the last one ends first launch. */
    fun next() {
        val current = _state.value
        if (current.show != true) return
        viewModelScope.launch {
            if (current.step == FirstLaunchStep.Welcome) {
                // Only a new install with a saved step enters the tour; legacy installs complete.
                afterFolder()
                return@launch
            }
            val step = FirstLaunchStep.entries.getOrNull(current.step.ordinal + 1)
            if (step == null) complete() else goTo(step)
        }
    }

    /** Returns to the page before; from [FirstLaunchStep.Look] it returns to Welcome only without a linked folder. */
    fun back() {
        val current = _state.value
        if (current.show != true) return
        val earliest = if (current.hasLinkedFolder) FirstLaunchStep.Look else FirstLaunchStep.Welcome
        if (current.step <= earliest) return
        viewModelScope.launch { goTo(FirstLaunchStep.entries[current.step.ordinal - 1]) }
    }

    /** A book was opened or imported, also from another app; it ends first launch on any step. */
    fun bookImported() {
        viewModelScope.launch { complete() }
    }

    /** Opens the tree picker, links the chosen folder and starts its scan. */
    fun chooseFolder(onLinked: () -> Unit = {}) {
        viewModelScope.launch {
            when (val pick = importer.pickFolder()) {
                is FolderPick.Linked -> {
                    core.linked.saveLinkedFolder(pick.folder)
                    core.linked.scanLinkedFolders(listOf(pick.folder))
                    _state.update { it.copy(hasLinkedFolder = true) }
                    afterFolder()
                    onLinked()
                }
                is FolderPick.Temporary -> _state.update { it.copy(temporaryFolder = pick.name) }
                null -> Unit
            }
        }
    }

    /** A folder arrived from a picker whose caller was gone (for example after a restart). */
    fun folderLinked() {
        viewModelScope.launch {
            _state.update { it.copy(hasLinkedFolder = true) }
            val saved = settings.load()
            when (saved?.firstLaunchStep) {
                null, FirstLaunchStep.Welcome -> afterFolder()
                // Already past the folder.
                else -> Unit
            }
        }
    }

    fun folderTemporary(name: String) {
        _state.update { it.copy(temporaryFolder = name) }
    }

    fun dismissTemporary() {
        _state.update { it.copy(temporaryFolder = null) }
    }

    /** A new install goes to the pages; any other is done. */
    private suspend fun afterFolder() {
        val saved = settings.load()
        if (_state.value.show == false) return
        if (saved?.firstLaunchDone == false && saved.firstLaunchStep != null) {
            goTo(FirstLaunchStep.Look)
        } else {
            complete()
        }
    }

    private suspend fun goTo(step: FirstLaunchStep) {
        var moved = false
        _state.update {
            if (it.show == false) {
                it
            } else {
                moved = true
                it.copy(show = true, step = step, temporaryFolder = null)
            }
        }
        if (!moved) return
        settings.edit { if (it.firstLaunchDone) it else it.copy(firstLaunchStep = step) }
    }

    private suspend fun complete() {
        _state.update { it.copy(show = false, temporaryFolder = null) }
        markSeen()
    }

    private suspend fun markSeen() {
        if (settings.load()?.firstLaunchDone != true) {
            settings.edit { it.copy(firstLaunchDone = true, firstLaunchStep = null) }
        }
    }
}
