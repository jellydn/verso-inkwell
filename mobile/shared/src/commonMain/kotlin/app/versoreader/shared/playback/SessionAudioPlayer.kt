package app.versoreader.shared.playback

import app.versoreader.shared.core.AudioChapter
import app.versoreader.shared.core.AudioEvent
import app.versoreader.shared.core.AudioFinish
import app.versoreader.shared.core.AudioFailure
import app.versoreader.shared.core.AudioKind
import app.versoreader.shared.core.AudioPlayer
import app.versoreader.shared.core.AudioPoint
import app.versoreader.shared.core.AudioSession
import app.versoreader.shared.core.AudioSource
import app.versoreader.shared.core.AudioTrack
import app.versoreader.shared.core.BookStatus
import app.versoreader.shared.core.LanguagePlatform
import app.versoreader.shared.core.LibraryQuery
import app.versoreader.shared.core.LibraryQuerySource
import app.versoreader.shared.core.LibrarySort
import app.versoreader.shared.core.OpenAudioResult
import app.versoreader.shared.core.PhoneSettings
import app.versoreader.shared.core.PlaybackProblem
import app.versoreader.shared.core.PlaybackState
import app.versoreader.shared.core.PlaybackStatus
import app.versoreader.shared.core.VersoCore
import app.versoreader.shared.core.resolveAppLanguage
import app.versoreader.shared.covers.CoverLoader
import app.versoreader.shared.i18n.safeDisplayName
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.job
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/**
 * The rules of listening, the same on every platform: [backend] makes the sound, and the book's
 * [AudioSession] keeps the place, the status and the time listened.
 *
 * - The session hears only of places that really played or that a jump reached. It is told when sound
 *   starts, every [REPORT_MS] while it goes on ([HIDDEN_REPORT_MS] off the screen), at each new track and
 *   at every stop. Its calls are made in the order things happened ([save] starts each before returning).
 * - While sound goes on, [state] is told anew every [TICK_MS]. Off the screen ([visible]) only for a
 *   report and at a chapter's start, which the media controls name; they take the place itself from the
 *   backend.
 * - The phone may sleep while the sound goes on ([Sound.offload]), so off the screen both can be late, until
 *   it wakes for more sound ([onWoke]). What must be on time asks for [timed]; a readaloud on the screen
 *   marks sentences and stays awake too. Allowing it again waits for a silence or for the app to be off the
 *   screen for a while, as the change can be heard.
 * - A book ends here when its session does: deleted or replaced.
 * - [stoppedAt][Book.stoppedAt] tells how long a pause was. A jump clears it, as the listener chose
 *   that place exactly; a book opened at its saved place counts as paused for long.
 * - A failed book stays, with its message and place, until Play or a jump opens it anew ([reopen]).
 *
 * [scope] runs on the main thread, without dispatching when already there. [clock] is in
 * milliseconds and counts the time the device sleeps.
 */
class SessionAudioPlayer(
    private val core: VersoCore,
    private val backend: AudioBackend,
    private val languages: LanguagePlatform,
    private val scope: CoroutineScope,
    private val clock: () -> Long,
) : AudioPlayer, AudioBackend.Listener {
    private inner class Book(val id: String) {
        val scope = CoroutineScope(this@SessionAudioPlayer.scope.run { coroutineContext + SupervisorJob(coroutineContext.job) })
        var opening: Job? = null
        var session: AudioSession? = null
        var title = ""
        var authors = ""
        var cover: ByteArray? = null
        var tracks = emptyList<AudioTrack>()
        var narrated = false
        var chapters = emptyList<AudioChapter>()
        var ownSpeed: Float? = null

        /** A place the listener chose that isn't reached yet: a jump still being read, or where to open. */
        var asked: AudioPoint? = null
        val landing get() = asked != null

        /** Where it failed, shown until the backend has the book again. */
        var failedAt = AudioPoint(0, 0)

        /** Was to play when it failed. */
        var resumes = false
        var loaded = false

        /** Should play: the last thing asked for, and nothing stopped it since. */
        var wanted = true
        var sounding = false
        var interrupted = false
        var jumps = 0

        /** [Sound.offload] as last told to the backend. */
        var offload = false

        /** The audio stands at the end of the last track; [ended] when it played out. */
        var atEnd = false
        var ended = false
        var stoppedAt: Long? = null

        /** The last place told to the session while it plays; null once told that it stopped. */
        var heard: AudioPoint? = null
        var heardWhen = 0L
        var ticks: Job? = null
        var stall: Job? = null
        var problem: PlaybackProblem? = null
        var saveFailed = false

        val status: PlaybackStatus
            get() = when {
                problem != null -> PlaybackStatus.Failed
                ended -> PlaybackStatus.Ended
                !wanted -> PlaybackStatus.Paused
                interrupted -> PlaybackStatus.Interrupted
                sounding -> PlaybackStatus.Playing
                else -> PlaybackStatus.Loading
            }
    }

    private var book: Book? = null
    private var volume = 1f
    private var shown: List<Any?>? = null

    /** The app is on the screen. */
    var visible = true
        set(value) {
            if (field == value) return
            field = value
            val book = book ?: return
            // Whoever looks again sees the place at once, and so does the session, which a sync and the
            // ebook ask for it.
            if (value && book.ticks?.isActive == true) look(book)
            applySound(book)
            if (book.ticks?.isActive != true) return
            book.ticks?.cancel()
            book.ticks = book.scope.launch { tick(book) }
        }

    /** Something waits for a moment of the sound, as the sleep timer does, so the phone must stay awake. */
    var timed = false
        set(value) {
            if (field == value) return
            field = value
            book?.let { applySound(it) }
        }

    private val _state = MutableStateFlow<PlaybackState?>(null)
    override val state: StateFlow<PlaybackState?> = _state.asStateFlow()
    private val _finished = MutableStateFlow<AudioFinish?>(null)
    override val finished: StateFlow<AudioFinish?> = _finished.asStateFlow()
    private val _saves = MutableSharedFlow<String>(extraBufferCapacity = 16, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    override val saves: SharedFlow<String> = _saves.asSharedFlow()

    override fun play(bookId: String, at: AudioPoint?) {
        val open = book
        if (open != null && open.id == bookId) {
            // Before the jump, which opens a failed one anew as it was.
            open.resumes = true
            if (at != null) seekTo(at)
            play()
            return
        }
        open?.let { leave(it) }
        dismissFinish()
        begin(Book(bookId).also { it.asked = at })
    }

    override fun open(bookId: String) {
        if (book?.id == bookId) return
        book?.let { leave(it) }
        dismissFinish()
        begin(Book(bookId).also { it.wanted = false })
    }

    override fun dismissFinish() {
        _finished.value = null
    }

    override suspend fun undoFinish(): Boolean {
        val finish = _finished.value ?: return false
        dismissFinish()
        val session = book?.takeIf { it.id == finish.bookId }?.session ?: return false
        return session.undoFinish()
    }

    private fun begin(next: Book) {
        book = next
        backend.listener = this
        publish(next)
        next.opening = next.scope.launch { open(next) }
    }

    /** Opens a failed book again, at [at] or its saved place. Its files may have been listed again since. */
    private fun reopen(failed: Book, at: AudioPoint?, plays: Boolean) {
        leave(failed)
        begin(
            Book(failed.id).also {
                it.title = failed.title
                it.authors = failed.authors
                it.tracks = failed.tracks
                it.chapters = failed.chapters
                it.ownSpeed = failed.ownSpeed
                it.jumps = failed.jumps
                it.failedAt = failed.failedAt
                it.asked = at
                it.wanted = plays
            },
        )
    }

    override fun play() {
        // Listening on leaves the finish behind.
        dismissFinish()
        val book = book
        when {
            book == null -> scope.launch { playLast() }
            book.problem != null -> reopen(book, book.asked, plays = true)
            !book.wanted -> {
                book.wanted = true
                if (book.loaded) start(book) else publish(book)
            }
            // Who has the sound may never give it back.
            book.interrupted -> backend.play()
        }
    }

    override fun pause() {
        val book = book?.takeIf { it.wanted } ?: return
        book.wanted = false
        if (book.loaded) backend.pause()
        stopped(book)
    }

    override fun seekTo(at: AudioPoint) {
        val book = book ?: return
        dismissFinish()
        if (book.problem != null) {
            book.jumps++
            return reopen(book, at, book.resumes)
        }
        if (book.loaded) jump(book, at) else book.asked = at
        publish(book)
    }

    override fun skipBack() = skip { -it.skipBackSecs }

    override fun skipForward() = skip { it.skipForwardSecs }

    private fun skip(seconds: (PhoneSettings) -> Int) {
        val book = book?.takeIf { it.tracks.isNotEmpty() } ?: return
        val step = seconds(core.settings.current.value ?: return)
        seekTo(moved(place(book), step * 1_000L, book.tracks))
    }

    override fun previousChapter() {
        val book = book?.takeIf { it.tracks.isNotEmpty() } ?: return
        seekTo(previousStart(place(book), book.chapters, book.tracks))
    }

    override fun nextChapter() {
        val book = book?.takeIf { it.tracks.isNotEmpty() } ?: return
        nextStart(place(book), book.chapters, book.tracks)?.let(::seekTo)
    }

    override fun setSpeed(speed: Float?) {
        val book = book ?: return
        val session = book.session?.takeIf { book.loaded } ?: return
        if (speed?.isNaN() == true) return
        book.ownSpeed = speed?.coerceIn(SLOWEST, FASTEST)
        session.setSpeed(book.ownSpeed)
        applySound(book)
        publish(book)
    }

    override fun setVolume(volume: Float) {
        this.volume = volume.coerceIn(0f, 1f)
        if (book?.loaded == true) backend.setVolume(this.volume)
    }

    override fun position(): AudioPoint? = book?.let(::place)

    override suspend fun playLast(): Boolean {
        if (book == null) {
            // The app's screens do this, but a headset starts the app without them.
            val settings = core.settings.current.value ?: core.settings.load()
            resolveAppLanguage(core, languages, settings?.language)
            val query = LibraryQuery(sort = LibrarySort.RecentlyRead)
            val listing = withTimeoutOrNull(LIBRARY_WAIT_MS) {
                var found = core.library.libraryListing(query, LibraryQuerySource.Player)
                while (found == null) {
                    delay(LIBRARY_RETRY_MS)
                    found = core.library.libraryListing(query, LibraryQuerySource.Player)
                }
                found
            }
            val last = listing?.books?.firstOrNull {
                // A readaloud has time left to play only when it was listened to after it was read.
                it.available && it.status == BookStatus.Reading &&
                    (it.audio?.kind == AudioKind.Audiobook || it.audio?.timeLeftMs != null)
            }
            // Another one may have been opened meanwhile.
            if (book == null) play((last ?: return false).id)
        } else {
            play()
        }
        val playing = book ?: return false
        playing.opening?.join()
        return book === playing && playing.problem == null
    }

    override suspend fun flush(): Boolean {
        val book = book ?: return true
        if (book.sounding && !book.landing) report(book)
        return save(book) { flush() }.await()
    }

    override suspend fun close(): Boolean {
        val book = book ?: return true
        silence(book)
        book.scope.cancel()
        val closed = save(book) { close() }
        gone(book)
        return closed.await()
    }

    /** Lets the backend go without saving, once the core is closed, which saves the open book itself. */
    fun dispose() {
        scope.launch {
            book?.let(::gone)
            scope.cancel()
        }
    }

    private suspend fun open(book: Book) {
        if (core.settings.current.value == null) core.settings.load()
        var result = core.openAudio(book.id)
        withTimeoutOrNull(LIBRARY_WAIT_MS) {
            while (result == OpenAudioResult.NotReady) {
                delay(LIBRARY_RETRY_MS)
                result = core.openAudio(book.id)
            }
        }
        val session = when (val answer = result) {
            is OpenAudioResult.Opened -> answer.session
            OpenAudioResult.UnknownBook -> return failed(book, PlaybackProblem.Missing)
            OpenAudioResult.NotReady, is OpenAudioResult.Failed -> return failed(book, PlaybackProblem.Failed)
        }
        book.session = session
        book.scope.launch { session.events.collect { on(book, it) } }
        core.library.librarySnapshot.value?.books?.firstOrNull { it.id == book.id }?.let {
            book.title = safeDisplayName(it.title)
            book.authors = safeDisplayName(it.authors)
        }
        publish(book)
        val opened = session.opened.filterNotNull().first()
        if (opened.tracks.isEmpty()) return failed(book, PlaybackProblem.Unsupported)
        book.tracks = opened.tracks
        book.narrated = opened.kind == AudioKind.Readaloud
        book.ownSpeed = opened.speed
        val asked = book.asked
        val start = within(book, asked ?: opened.place ?: AudioPoint(0, 0))
        // A narrated sentence should still match the reader after a restart.
        val back = if (asked == null && !book.narrated) {
            rewindMs(Long.MAX_VALUE, core.settings.current.value?.autoRewindSecs ?: 0)
        } else 0
        book.offload = mayOffload(book)
        backend.load(book.tracks.map { it.source }, start.earlier(back), sound(book))
        backend.setVolume(volume)
        book.loaded = true
        // A pause asked for meanwhile stopped nothing.
        book.stoppedAt = null
        if (book.wanted) start(book) else publish(book)
        book.scope.launch {
            // The session says so once for each finish it makes, and never for one made before. It may
            // say so only after listening went on, which leaves the finish behind.
            session.finish.collect { undo -> if (undo != null && book.ended) _finished.value = AudioFinish(book.id, undo) }
        }
        book.scope.launch {
            session.chapters.collect {
                book.chapters = it?.list ?: book.chapters
                publish(book)
            }
        }
        book.scope.launch {
            combine(core.settings.current, core.strings) { settings, _ -> settings }.collect {
                applySound(book)
                publish(book)
            }
        }
        book.scope.launch {
            book.cover = CoverLoader(core).loadPlayer(book.id)
            publish(book)
        }
    }

    private fun on(book: Book, event: AudioEvent) {
        when (event) {
            is AudioEvent.OpenFailed -> failed(book, event.reason.toProblem())
            is AudioEvent.SaveFailed -> {
                book.saveFailed = true
                publish(book)
            }
            AudioEvent.SaveRecovered -> {
                book.saveFailed = false
                publish(book)
            }
            AudioEvent.WorkerGone -> failed(book, PlaybackProblem.Failed)
            is AudioEvent.Closed -> {
                if (event.saved) _saves.tryEmit(book.id)
                book.session = null
                // One that failed stays, with its message.
                if (book.problem == null) gone(book)
            }
        }
    }

    /** Goes on from where it stands, or over from the start after the end. */
    private fun start(book: Book) {
        if (book.atEnd && !book.ended) return finish(book)
        if (book.ended) jump(book, AudioPoint(0, 0)) else rewind(book)
        applySound(book)
        backend.play()
        publish(book)
    }

    private fun rewind(book: Book) {
        val stopped = book.stoppedAt ?: return
        book.stoppedAt = null
        if (book.narrated) return
        val back = rewindMs(clock() - stopped, core.settings.current.value?.autoRewindSecs ?: 0)
        if (back > 0) backend.seekTo(backend.at.earlier(back))
    }

    private fun jump(book: Book, at: AudioPoint) {
        book.atEnd = false
        book.ended = false
        book.stoppedAt = null
        // The last report may be long ago, and a stop before the jump arrives tells that place.
        if (!visible && book.sounding && !book.landing) report(book)
        book.jumps++
        val to = within(book, at)
        book.asked = to
        // A jump interrupts the sound anyway.
        applySound(book, silent = true)
        backend.seekTo(to)
    }

    override fun onReady() {
        val book = sounded()?.takeIf { it.landing } ?: return
        landed(book)
        publish(book)
    }

    private fun landed(book: Book) {
        book.asked = null
        val (track, position) = backend.at
        val duration = backend.durationMs
        save(book) { seeked(track, position, duration) }
        if (book.heard != null) book.heard = backend.at
    }

    override fun onSound(on: Boolean) {
        val book = sounded() ?: return
        book.sounding = on
        book.stall?.cancel()
        book.ticks?.cancel()
        if (on) {
            if (book.landing) landed(book)
            book.stoppedAt = null
            report(book)
            book.ticks = book.scope.launch { tick(book) }
        } else if (book.wanted && !book.interrupted) {
            // Waiting for its file isn't listening.
            book.stall = book.scope.launch {
                delay(STALL_MS)
                tellStopped(book)
            }
        }
        publish(book)
    }

    private suspend fun tick(book: Book) {
        // A jump, a new speed or chapters read only now move the next wake.
        _state.collectLatest {
            while (true) {
                delay(nextTickMs(book))
                look(book)
            }
        }
    }

    private fun look(book: Book) {
        val every = if (visible) REPORT_MS else HIDDEN_REPORT_MS
        if (!book.landing && clock() - book.heardWhen >= every) {
            report(book)
            // Off the screen for a while: sleeping from now on is worth one short silence.
            if (!visible) applySound(book, silent = true)
        }
        publish(book)
    }

    override fun onWoke() {
        sounded()?.takeIf { it.sounding }?.let(::look)
    }

    private fun nextTickMs(book: Book): Long {
        if (visible || book.landing) return TICK_MS
        val at = backend.at
        // An unknown duration is found out by looking, and the sleep timer may be waiting for it.
        if ((book.tracks.getOrNull(at.track)?.durationMs ?: 0) <= 0) return TICK_MS
        var next = book.heardWhen + HIDDEN_REPORT_MS - clock()
        val chapter = book.chapters.firstOrNull { it.track == at.track && it.startMs > at.positionMs }
        if (chapter != null) next = minOf(next, ((chapter.startMs - at.positionMs) / sound(book).speed).toLong())
        return next.coerceAtLeast(TICK_MS)
    }

    override fun onNextTrack() {
        val book = sounded() ?: return
        if (book.sounding) report(book)
        publish(book)
    }

    override fun onInterrupted(on: Boolean) {
        val book = sounded() ?: return
        book.interrupted = on
        if (on) stopped(book) else if (book.wanted) rewind(book)
        publish(book)
    }

    override fun onStopped() {
        val book = sounded() ?: return
        book.wanted = false
        stopped(book)
    }

    override fun onEnd() {
        val book = sounded() ?: return
        book.atEnd = true
        if (book.landing) landed(book)
        // A jump to the end while paused finishes nothing until it is played.
        if (book.wanted) finish(book) else publish(book)
    }

    private fun finish(book: Book) {
        silence(book)
        book.ended = true
        book.stoppedAt = null
        book.heard = null
        val duration = backend.durationMs
        save(book) { ended(duration) }
        publish(book)
    }

    override fun onProblem(problem: PlaybackProblem) {
        val book = sounded() ?: return
        val linked = book.tracks.any {
            val source = it.source
            source is AudioSource.Document || source is AudioSource.Zip && source.epub is AudioSource.Document
        }
        if (linked && problem != PlaybackProblem.Damaged) core.linked.scanAgain(book.id)
        remember(book)
        book.wanted = false
        // The backend tells that the sound stopped only after this, when nobody listens to it.
        book.sounding = false
        book.problem = if (linked && problem == PlaybackProblem.Missing) PlaybackProblem.Changed else problem
        stopped(book)
    }

    /** It never came to play, or its session broke. */
    private fun failed(book: Book, problem: PlaybackProblem) {
        remember(book)
        book.opening?.cancel()
        silence(book)
        book.problem = problem
        // Tracks it can't play still opened a session.
        save(book) { close() }
        book.loaded = false
        unload()
        publish(book)
    }

    private fun remember(failing: Book) {
        // Its session may break after its track did.
        if (failing.problem != null) return
        failing.failedAt = place(failing)
        failing.resumes = failing.wanted
    }

    /** Remembers when it stopped and tells the session, whatever the reason was. */
    private fun stopped(book: Book) {
        book.stoppedAt = book.stoppedAt ?: clock()
        tellStopped(book)
        publish(book)
    }

    private fun tellStopped(book: Book) {
        book.stall?.cancel()
        book.ticks?.cancel()
        val heard = book.heard ?: return
        book.heard = null
        // A jump that didn't arrive was never heard.
        val at = if (book.landing) heard else place(book)
        val duration = if (book.landing || !book.loaded) 0 else backend.durationMs
        save(book) { paused(at.track, at.positionMs, duration) }
    }

    private fun report(book: Book) {
        val at = backend.at
        book.heard = at
        book.heardWhen = clock()
        book.session?.playing(at.track, at.positionMs, backend.durationMs)
    }

    /** Stops the sound for good, without a status to go back to. */
    private fun silence(book: Book) {
        book.wanted = false
        if (book.loaded) backend.pause()
        if (!book.atEnd) tellStopped(book)
        book.stall?.cancel()
        book.ticks?.cancel()
    }

    /** Saves and closes a book another one replaces, before that one opens. */
    private fun leave(book: Book) {
        silence(book)
        book.scope.cancel()
        save(book) { close() }
    }

    private fun gone(book: Book) {
        book.scope.cancel()
        if (this.book !== book) return
        dismissFinish()
        this.book = null
        _state.value = null
        unload()
    }

    /** The backend forgets the texts of the media controls too. */
    private fun unload() {
        shown = null
        backend.unload()
    }

    /**
     * Makes the call before it returns, so calls stay in order, and tells once it is written. It
     * goes on when who asked for it is gone, as the service is after a close.
     */
    private fun save(book: Book, write: suspend AudioSession.() -> Boolean): Deferred<Boolean> =
        scope.async(start = CoroutineStart.UNDISPATCHED) {
            val session = book.session ?: return@async true
            session.write().also { if (it) _saves.tryEmit(book.id) }
        }

    /** The backend may still tell of the book before, while the next one opens. */
    private fun sounded(): Book? = book?.takeIf { it.loaded && it.problem == null }

    private fun place(book: Book): AudioPoint =
        if (book.loaded && book.problem == null) backend.at else book.asked ?: book.failedAt

    private fun within(book: Book, at: AudioPoint): AudioPoint {
        if (at.track > book.tracks.lastIndex) return AudioPoint(book.tracks.lastIndex, 0)
        val duration = book.tracks[at.track.coerceAtLeast(0)].durationMs
        val position = at.positionMs.coerceIn(0, if (duration > 0) duration else Long.MAX_VALUE)
        return AudioPoint(at.track.coerceAtLeast(0), position)
    }

    private fun sound(book: Book): Sound {
        val settings = core.settings.current.value ?: return Sound(book.ownSpeed ?: 1f)
        return Sound(book.ownSpeed ?: settings.playbackSpeed, settings.skipSilence, settings.volumeBoost, book.offload)
    }

    private fun mayOffload(book: Book): Boolean {
        val settings = core.settings.current.value ?: return false
        return settings.audioOffload && !timed && !(visible && book.narrated) && !settings.skipSilence && !settings.volumeBoost
    }

    /** Forbids [Sound.offload] at once, but allows it again only when the change isn't heard. */
    private fun applySound(book: Book, silent: Boolean = !book.sounding) {
        if (!book.loaded) return
        book.offload = mayOffload(book) && (book.offload || silent)
        backend.setSound(sound(book))
    }

    private fun publish(book: Book) {
        if (this.book !== book) return
        val at = place(book)
        if (book.loaded && book.problem == null) learnDuration(book, at.track, backend.durationMs)
        val sound = sound(book)
        val state = PlaybackState(
            bookId = book.id,
            title = book.title,
            authors = book.authors,
            status = book.status,
            tracks = book.tracks,
            at = at,
            chapters = book.chapters,
            speed = sound.speed,
            skipsSilence = sound.skipSilence,
            ownSpeed = book.ownSpeed != null,
            canSetOwnSpeed = book.loaded && book.session != null,
            problem = book.problem,
            saveFailed = book.saveFailed,
            jumps = book.jumps,
        )
        _state.value = state
        if (book.loaded) show(book, state)
    }

    private fun learnDuration(book: Book, track: Int, durationMs: Long) {
        val known = book.tracks.getOrNull(track) ?: return
        if (known.durationMs > 0 || durationMs <= 0) return
        book.tracks = book.tracks.toMutableList().also { it[track] = known.copy(durationMs = durationMs) }
    }

    /** Gives the media controls their texts, only when one changed. */
    private fun show(book: Book, state: PlaybackState) {
        val strings = core.strings.value ?: return
        val settings = core.settings.current.value ?: return
        val subtitle = state.problem?.let { strings.t(it.messageId) }
            ?: state.chapter?.chapter?.title?.let(::safeDisplayName)
            ?: state.authors
        val next = listOf(state.title, subtitle, book.cover, strings, settings.skipBackSecs, settings.skipForwardSecs)
        if (next == shown) return
        shown = next
        val controls = ControlTexts(
            channel = strings.t("audio-notifications"),
            play = strings.t("audio-play"),
            pause = strings.t("audio-pause"),
            skipBack = strings.count("audio-skip-back", settings.skipBackSecs.toLong()),
            skipForward = strings.count("audio-skip-forward", settings.skipForwardSecs.toLong()),
            skipBackSecs = settings.skipBackSecs,
            skipForwardSecs = settings.skipForwardSecs,
        )
        backend.show(NowPlaying(state.title, subtitle, book.cover, controls))
    }

    private companion object {
        const val TICK_MS = 500L

        /** After a jump, listening time is lost beyond a minute without a report. */
        const val REPORT_MS = 5_000L
        const val HIDDEN_REPORT_MS = 30_000L
        const val STALL_MS = 2_000L

        /** The library's index is read soon after the app starts. */
        const val LIBRARY_WAIT_MS = 15_000L
        const val LIBRARY_RETRY_MS = 250L
        const val SLOWEST = 0.5f
        const val FASTEST = 3f
    }
}

private fun AudioPoint.earlier(ms: Long) = copy(positionMs = (positionMs - ms).coerceAtLeast(0))

private fun AudioFailure.toProblem() = when (this) {
    AudioFailure.Missing -> PlaybackProblem.Missing
    AudioFailure.StateUnreadable -> PlaybackProblem.StateUnreadable
    AudioFailure.Access -> PlaybackProblem.Access
    AudioFailure.Changed -> PlaybackProblem.Changed
    AudioFailure.Unavailable -> PlaybackProblem.Unavailable
}
