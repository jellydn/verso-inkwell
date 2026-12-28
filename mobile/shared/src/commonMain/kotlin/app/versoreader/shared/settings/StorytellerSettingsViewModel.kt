package app.versoreader.shared.settings

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import app.versoreader.shared.core.StorytellerAnswer
import app.versoreader.shared.core.StorytellerBrowserSignIn
import app.versoreader.shared.core.StorytellerBrowserStart
import app.versoreader.shared.core.StorytellerBrowserStep
import app.versoreader.shared.core.StorytellerProblem
import app.versoreader.shared.core.VersoCore
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/** A one-shot message over Settings from Storyteller, shown as a notice and never kept. */
data class StorytellerNotice(val id: Long, val message: SettingText)

/** The field a Storyteller problem names, for the focus hint. */
internal fun StorytellerProblem.field(mode: StorytellerAuthMode): StorytellerField? = when (this) {
    StorytellerProblem.NoAddress,
    StorytellerProblem.AddressSpaces,
    StorytellerProblem.AddressScheme,
    StorytellerProblem.AddressHasLogin,
    StorytellerProblem.AddressInvalid,
    StorytellerProblem.Redirected,
    StorytellerProblem.NotStoryteller,
    StorytellerProblem.NotSecure,
    StorytellerProblem.NoBrowserSignIn,
    -> StorytellerField.Address
    StorytellerProblem.NotAllowed -> if (mode == StorytellerAuthMode.Token) StorytellerField.Token else null
    StorytellerProblem.LoginRejected,
    StorytellerProblem.BadLogin,
    -> when (mode) {
        StorytellerAuthMode.Browser -> null
        StorytellerAuthMode.Token -> StorytellerField.Token
        StorytellerAuthMode.Password -> StorytellerField.Password
    }
    else -> null
}

/**
 * Owns the Storyteller settings page's live state: the saved setup and sync
 * status from the core, the sign-in method and non-secret fields being typed,
 * and the last sign-in or connection test result.
 *
 * API tokens and passwords are never kept here: [SettingsScreen] holds the
 * secret field locally and passes it to [signIn]. A browser sign-in is timed
 * here: the page opens, and the core is asked until the user approved it.
 */
class StorytellerSettingsViewModel(private val core: VersoCore) : ViewModel() {
    private val _authMode = MutableStateFlow(StorytellerAuthMode.Browser)
    private val _address = MutableStateFlow<String?>(null)
    private val _username = MutableStateFlow("")
    private val _tested = MutableStateFlow<StorytellerTestResult?>(null)
    private val _busy = MutableStateFlow(false)
    private val _reauthRequested = MutableStateFlow(false)
    private val _notice = MutableStateFlow<StorytellerNotice?>(null)
    private val _focus = MutableStateFlow<Pair<StorytellerField, Long>?>(null)
    private val _signInSuccessToken = MutableStateFlow(0L)
    private val _browserSignIn = MutableStateFlow<StorytellerBrowserSignIn?>(null)
    private val _browserLink = MutableStateFlow<String?>(null)

    val focus: StateFlow<Pair<StorytellerField, Long>?> = _focus.asStateFlow()
    val notice: StateFlow<StorytellerNotice?> = _notice.asStateFlow()
    /** Increments after every successful sign-in so callers like the browser can refresh. */
    val signInSuccessToken: StateFlow<Long> = _signInSuccessToken.asStateFlow()

    /** A sign-in page to open now; [browserLinkOpened] takes it back. */
    val browserLink: StateFlow<String?> = _browserLink.asStateFlow()

    private var browserJob: Job? = null
    private var noticeCounter = 0L
    private var focusCounter = 0L
    private val requests = Mutex()
    private var attempt = 0L

    val state: StateFlow<StorytellerPageData> = combine(
        core.storyteller.setup,
        core.storyteller.syncStatus,
        core.storyteller.syncOffers,
        _authMode,
        _address,
    ) { setup, status, offers, authMode, address ->
        StorytellerPageData(
            setup = setup,
            status = status,
            offers = offers,
            authMode = authMode,
            address = address,
        )
    }.combine(_username) { data, username -> data.copy(username = username) }
        .combine(_tested) { data, tested -> data.copy(tested = tested) }
        .combine(_busy) { data, busy -> data.copy(busy = busy) }
        .combine(_reauthRequested) { data, reauthRequested -> data.copy(reauthRequested = reauthRequested) }
        .combine(_browserSignIn) { data, browserSignIn -> data.copy(browserSignIn = browserSignIn) }
        .stateIn(viewModelScope, SharingStarted.Eagerly, StorytellerPageData())

    /** Reveals the inline re-authentication form even when sync isn't auth-paused. */
    fun requestReauth() {
        _reauthRequested.value = true
    }

    /** Hides an explicitly requested re-authentication form (e.g. on leaving the page). */
    fun clearReauth() {
        _reauthRequested.value = false
        // A page the user left must not open the browser later. The sign-in itself may go on.
        _browserLink.value = null
    }

    fun browserLinkOpened() {
        _browserLink.value = null
    }

    /** A row's switch; false when it isn't one of Storyteller's. */
    fun onToggle(rowId: String, on: Boolean): Boolean {
        if (rowId != SettingIds.StorytellerSyncOn) return false
        setSyncEnabled(on)
        return true
    }

    /** A row's choice; false when it isn't one of Storyteller's. */
    fun onChoice(rowId: String, value: String): Boolean {
        if (rowId != SettingIds.StorytellerAuthMode) return false
        storytellerAuthModeFromValue(value)?.let(::setAuthMode)
        return true
    }

    /** A row's action; false when it isn't one of Storyteller's. */
    fun onAction(rowId: String): Boolean {
        when (rowId) {
            SettingIds.StorytellerTest -> testConnection()
            SettingIds.StorytellerSyncNow -> syncNow()
            SettingIds.StorytellerSignOut -> signOut()
            SettingIds.StorytellerWebCancel -> cancelBrowserSignIn()
            else -> return false
        }
        return true
    }

    /** A field was typed in; false when it isn't one of Storyteller's. */
    fun fieldEdited(rowId: String, value: String): Boolean {
        when (rowId) {
            SettingIds.StorytellerAddress -> _address.value = value
            SettingIds.StorytellerUsername -> _username.value = value
            SettingIds.StorytellerToken, SettingIds.StorytellerPassword -> Unit
            else -> return false
        }
        forgetTest()
        return true
    }

    fun setAuthMode(mode: StorytellerAuthMode) {
        if (_authMode.value == mode) return
        _authMode.value = mode
        forgetTest()
    }

    fun setSyncEnabled(enabled: Boolean) {
        request {
            val problem = core.storyteller.setSyncEnabled(enabled).problem
            if (problem != null) notice(storytellerProblemText(problem))
        }
    }

    /**
     * Validates the form and signs in with the browser, an API token or username
     * and password. [secret] comes from the screen's field and is never stored here.
     */
    fun signIn(secret: String) {
        if (_busy.value) return
        cancelBrowserSignIn()
        forgetTest()
        val current = attempt
        val mode = _authMode.value
        val typedAddress = _address.value
        val typedUsername = _username.value
        request {
            val setup = core.storyteller.setup.value
            val address = (typedAddress ?: setup?.address.orEmpty()).trim()
            val addressProblem = validateStorytellerAddress(address)
            if (addressProblem != null) {
                if (current == attempt) {
                    _tested.value = StorytellerTestResult(
                        problem = addressProblem,
                        field = StorytellerField.Address,
                        source = StorytellerTestSource.SignIn,
                    )
                    focus(StorytellerField.Address)
                }
                return@request
            }
            val answer = when (mode) {
                StorytellerAuthMode.Browser -> {
                    val start = core.storyteller.startBrowserSignIn(address)
                    if (current != attempt) return@request
                    when (start) {
                        is StorytellerBrowserStart.Started -> {
                            awaitApproval(start.signIn, typedAddress)
                            return@request
                        }
                        is StorytellerBrowserStart.Failed -> StorytellerAnswer(start.problem)
                    }
                }
                StorytellerAuthMode.Token -> {
                    val token = secret.trim()
                    if (token.isEmpty()) {
                        if (current == attempt) {
                            _tested.value = StorytellerTestResult(
                                problem = null,
                                field = StorytellerField.Token,
                                message = key("storyteller-token-required"),
                                source = StorytellerTestSource.SignIn,
                            )
                            focus(StorytellerField.Token)
                        }
                        return@request
                    }
                    core.storyteller.signInWithToken(address, token)
                }
                StorytellerAuthMode.Password -> {
                    val username = typedUsername.trim()
                    if (username.isEmpty()) {
                        if (current == attempt) {
                            _tested.value = StorytellerTestResult(
                                problem = null,
                                field = StorytellerField.Username,
                                message = key("sync-username-required"),
                                source = StorytellerTestSource.SignIn,
                            )
                            focus(StorytellerField.Username)
                        }
                        return@request
                    }
                    if (secret.isEmpty()) {
                        if (current == attempt) {
                            _tested.value = StorytellerTestResult(
                                problem = null,
                                field = StorytellerField.Password,
                                message = key("sync-password-required"),
                                source = StorytellerTestSource.SignIn,
                            )
                            focus(StorytellerField.Password)
                        }
                        return@request
                    }
                    core.storyteller.signIn(address, username, secret)
                }
            }
            if (current != attempt) return@request
            if (answer.problem == null && _username.value == typedUsername) _username.value = ""
            signInEnded(answer.problem, mode, typedAddress)
        }
    }

    private fun signInEnded(problem: StorytellerProblem?, mode: StorytellerAuthMode, typedAddress: String?) {
        val field = problem?.field(mode)
        if (problem == null) {
            _reauthRequested.value = false
            if (_address.value == typedAddress) _address.value = null
            _signInSuccessToken.value += 1L
        }
        _tested.value = StorytellerTestResult(problem, field, source = StorytellerTestSource.SignIn)
        notice(problem?.let(::storytellerProblemText) ?: key("storyteller-signed-in"))
        focus(field)
    }

    /**
     * Opens the page and asks until it is approved, outside [request]: the user
     * may take minutes, and the rest of the page goes on working.
     */
    private fun awaitApproval(signIn: StorytellerBrowserSignIn, typedAddress: String?) {
        _browserSignIn.value = signIn
        _browserLink.value = signIn.link
        browserJob = viewModelScope.launch {
            var step: StorytellerBrowserStep
            do {
                delay(signIn.intervalMs)
                step = core.storyteller.checkBrowserSignIn()
            } while (step == StorytellerBrowserStep.Waiting)
            browserJob = null
            _browserSignIn.value = null
            _browserLink.value = null
            signInEnded((step as? StorytellerBrowserStep.Failed)?.problem, StorytellerAuthMode.Browser, typedAddress)
        }
    }

    private fun cancelBrowserSignIn() {
        val job = browserJob ?: return
        browserJob = null
        job.cancel()
        _browserSignIn.value = null
        _browserLink.value = null
        viewModelScope.launch { core.storyteller.cancelBrowserSignIn() }
    }

    /** Checks the saved Storyteller server and token without syncing. */
    fun testConnection() {
        if (_busy.value) return
        forgetTest()
        val current = attempt
        val mode = _authMode.value
        request {
            val problem = core.storyteller.testConnection().problem
            if (current != attempt) return@request
            val field = problem?.field(mode)
            if (problem == StorytellerProblem.LoginRejected || problem == StorytellerProblem.NotAllowed) {
                _reauthRequested.value = true
            }
            _tested.value = StorytellerTestResult(problem, field, source = StorytellerTestSource.Test)
            notice(problem?.let(::storytellerProblemText) ?: key("storyteller-test-connected"))
            focus(field)
        }
    }

    /** Flushes pending Storyteller pushes and pulls the open Storyteller book if any. */
    fun syncNow() {
        if (_busy.value) return
        request {
            val problem = core.storyteller.syncNow().problem
            notice(problem?.let(::storytellerProblemText) ?: key("sync-now-synced"))
        }
    }

    /** Signs out of Storyteller, cancelling downloads and clearing sync offers. */
    fun signOut() {
        if (_busy.value) return
        cancelBrowserSignIn()
        _address.value = null
        _username.value = ""
        _reauthRequested.value = false
        forgetTest()
        request {
            val problem = core.storyteller.signOut().problem
            notice(problem?.let(::storytellerProblemText) ?: key("sync-signed-out"))
        }
    }

    fun noticeShown(id: Long) {
        if (_notice.value?.id == id) _notice.value = null
    }

    fun focusShown(token: Long) {
        if (_focus.value?.second == token) _focus.value = null
    }

    private fun forgetTest() {
        attempt += 1
        _tested.value = null
        _focus.value = null
    }

    private fun request(work: suspend () -> Unit) {
        viewModelScope.launch {
            requests.withLock {
                _busy.value = true
                try {
                    work()
                } finally {
                    _busy.value = false
                }
            }
        }
    }

    private fun focus(field: StorytellerField?) {
        if (field == null) return
        focusCounter += 1
        _focus.value = field to focusCounter
    }

    private fun notice(message: SettingText) {
        noticeCounter += 1
        _notice.value = StorytellerNotice(noticeCounter, message)
    }
}

/** Local check of a Storyteller server URL before sending credentials. */
internal fun validateStorytellerAddress(address: String): StorytellerProblem? {
    val trimmed = address.trim()
    if (trimmed.isEmpty()) return StorytellerProblem.NoAddress
    if (trimmed.any { it.isWhitespace() || it.isISOControl() }) return StorytellerProblem.AddressSpaces
    val rest = when {
        trimmed.startsWith("https://", ignoreCase = true) -> trimmed.drop(8)
        trimmed.startsWith("http://", ignoreCase = true) -> trimmed.drop(7)
        else -> return StorytellerProblem.AddressScheme
    }
    val authority = rest.substringBefore('/').substringBefore('?').substringBefore('#')
    if (authority.isEmpty()) return StorytellerProblem.AddressScheme
    if ('@' in authority) return StorytellerProblem.AddressHasLogin
    return null
}
