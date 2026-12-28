package app.versoreader.shared.playback

import app.versoreader.shared.core.AudioPlayer
import app.versoreader.shared.core.AudioPoint
import app.versoreader.shared.core.PhoneSettings
import app.versoreader.shared.core.PlaybackState
import app.versoreader.shared.core.PlaybackStatus
import app.versoreader.shared.core.SleepTimer
import app.versoreader.shared.core.SleepTimerState
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

/**
 * The rules of the sleep timer over any [AudioPlayer]. [advance] looks at the player and the clock,
 * does what is due and sleeps until something can be due next; every change of the player or the
 * settings also calls it.
 *
 * - The time left is in clock time: a chapter's is what is left of it at the current speed.
 * - The fade follows the time left, so it is silent exactly at the pause. When the time left jumps,
 *   the sound goes down from where it is.
 * - A chapter's end is found again from [Timer.from] each time, as chapters and durations may be
 *   read only while the book plays.
 * - While it is on ([onActive]), the phone must not sleep through the sound: the fade and the pause wait
 *   with `delay`, which stands still then.
 *
 * [scope] runs on the main thread, without dispatching when already there. [clock] is in
 * milliseconds and counts the time the device sleeps.
 */
class PlayerSleepTimer(
    private val player: AudioPlayer,
    private val settings: StateFlow<PhoneSettings?>,
    private val shakes: ShakeSource,
    private val scope: CoroutineScope,
    private val clock: () -> Long,
    private val onActive: (Boolean) -> Unit,
) : SleepTimer {
    /** [chosenMs] is null for a chapter's end. */
    private class Timer(val chosenMs: Long?, val bookId: String) {
        /** Of the chosen time. */
        var leftMs = chosenMs ?: 0

        /** In the chapter that ends the timer, or [further] chapters before it; null until the book plays. */
        var from: AudioPoint? = null
        var further = 0
        var jumps = 0
        var fading = false

        /** When it was last seen playing; null while it holds. */
        var playedAt: Long? = null
        var pausedAt: Long? = null

        /** The same one again; a chapter's end moves on by a chapter. */
        fun again(bookId: String = this.bookId) = Timer(chosenMs, bookId).also {
            it.from = from
            it.further = further + 1
            it.jumps = jumps
        }
    }

    private var timer: Timer? = null

    /** The timer that just paused the book, until [pausedUntil]. */
    private var paused: Timer? = null
    private var pausedUntil = 0L
    private var wake: Job? = null
    private var level = 1f
    private var listening = false
    private var shookAt: Long? = null
    private var active = false

    /** The app is on the screen, where the time left is shown. Off it, only what is due wakes the timer. */
    var visible = true
        set(value) {
            if (field == value) return
            field = value
            advance()
        }

    private val _state = MutableStateFlow<SleepTimerState>(SleepTimerState.Off)
    override val state: StateFlow<SleepTimerState> = _state.asStateFlow()

    init {
        scope.launch(start = CoroutineStart.UNDISPATCHED) { player.state.collect { advance() } }
        scope.launch(start = CoroutineStart.UNDISPATCHED) { settings.collect { advance() } }
    }

    override fun start(minutes: Int) = begin(minutes.coerceIn(1, SleepTimer.MAX_MINUTES) * 60_000L)

    override fun startAtChapterEnd() = begin(chosenMs = null)

    private fun begin(chosenMs: Long?) {
        val book = player.state.value?.takeIf { it.status != PlaybackStatus.Ended } ?: return
        val next = Timer(chosenMs, book.bookId)
        // Before the book is open, its place isn't known.
        if (book.tracks.isNotEmpty()) next.from = player.position()
        next.jumps = book.jumps
        begin(next)
    }

    private fun begin(next: Timer) {
        paused = null
        timer = next
        setActive(true)
        setLevel(1f)
        advance()
    }

    override fun extend() {
        val before = paused
        if (before != null) {
            begin(before.again())
            player.play()
            return
        }
        val running = timer ?: return
        val book = player.state.value ?: return
        if (!canExtend(running, book)) return
        begin(running.again())
    }

    override fun cancel() {
        done()
    }

    /** Lets the sensor go, when the player it follows goes. */
    fun dispose() {
        scope.launch {
            done()
            scope.cancel()
        }
    }

    private fun onShake() {
        val now = clock()
        // One shake may be told more than once.
        if (shookAt?.let { now - it < SHAKE_PAUSE_MS } == true) return
        shookAt = now
        extend()
    }

    private fun advance() {
        wake?.cancel()
        val next = when {
            timer != null -> count(timer!!)
            paused != null -> waitAfterPause()
            else -> return
        } ?: return
        wake = scope.launch {
            delay(next.coerceAtLeast(1))
            advance()
        }
    }

    /** How long until something can be due; null once the timer is over. */
    private fun count(timer: Timer): Long? {
        val book = player.state.value
        if (book == null || book.status == PlaybackStatus.Ended) return done()
        val now = clock()
        val passed = timer.playedAt?.let { now - it } ?: 0
        timer.leftMs -= passed
        timer.playedAt = null
        if (book.bookId != timer.bookId) {
            // Whoever changes the book while the sound goes down is awake.
            if (timer.fading) return done()
            val next = Timer(timer.chosenMs, book.bookId)
            next.leftMs = timer.leftMs
            this.timer = next
            return count(next)
        }
        return when (book.status) {
            PlaybackStatus.Playing -> playing(timer, book, now, passed)
            PlaybackStatus.Paused, PlaybackStatus.Failed -> {
                val since = timer.pausedAt ?: now.also { timer.pausedAt = it }
                // A pause during the fade means the same as the timer's; playing on is then a new wish.
                if (timer.fading || now - since >= HOLD_MS) return done()
                hold(timer, book)
                HOLD_MS - (now - since)
            }
            // The sound comes back by itself, as loud as the fade left it.
            else -> {
                hold(timer, book)
                HOLD_MS
            }
        }
    }

    private fun hold(timer: Timer, book: PlaybackState) {
        listen(false)
        tell(timer, book, if (timer.chosenMs != null) timer.leftMs else timer.from?.let { chapterLeft(timer, book) })
    }

    private fun playing(timer: Timer, book: PlaybackState, now: Long, passed: Long): Long? {
        if (timer.pausedAt?.let { now - it >= HOLD_MS } == true) return done()
        timer.pausedAt = null
        timer.playedAt = now
        val left = if (timer.chosenMs != null) timer.leftMs else chapterLeft(timer, book)
        // The last chapter plays out: the player ends the book then, and counts it as finished.
        val last = timer.chosenMs == null && target(timer, book).track > book.tracks.lastIndex
        if (left == null || last) {
            timer.fading = false
            setLevel(1f)
            listen(false)
            tell(timer, book, left)
            return if (left == null) TICK_MS else shown(left.coerceAtLeast(TICK_MS))
        }
        if (left <= 0) {
            pause(timer, book)
            return null
        }
        timer.fading = left <= FADE_MS
        // A straight line from the level now to silence when nothing is left. After a jump back it is
        // as loud again as a fade is at that time.
        setLevel(if (timer.fading) maxOf(level * left / (left + passed), left.toFloat() / FADE_MS) else 1f)
        listen(left <= SHAKE_BEFORE_MS)
        tell(timer, book, left)
        return when {
            left <= FADE_MS -> minOf(left, FADE_STEP_MS)
            left <= SHAKE_BEFORE_MS -> shown(left - FADE_MS)
            else -> shown(left - SHAKE_BEFORE_MS)
        }
    }

    private fun shown(waitMs: Long) = if (visible) minOf(waitMs, TICK_MS) else waitMs

    private fun pause(timer: Timer, book: PlaybackState) {
        this.timer = null
        paused = timer
        pausedUntil = clock() + SHAKE_AFTER_MS
        _state.value = SleepTimerState.JustPaused
        val end = if (timer.chosenMs == null) target(timer, book) else null
        val at = player.position()
        player.pause()
        // Woken a little late, the next chapter had begun.
        if (end != null && at != null && at.isAfter(end)) player.seekTo(end)
        setLevel(1f)
        advance()
    }

    private fun waitAfterPause(): Long? {
        val left = pausedUntil - clock()
        if (left <= 0 || player.state.value?.status != PlaybackStatus.Paused) return done()
        listen(true)
        return left
    }

    private fun done(): Long? {
        wake?.cancel()
        timer = null
        paused = null
        listen(false)
        setLevel(1f)
        _state.value = SleepTimerState.Off
        setActive(false)
        return null
    }

    /** The clock time to the end of the chosen chapter; null while a duration on the way is unknown. */
    private fun chapterLeft(timer: Timer, book: PlaybackState): Long? {
        val at = player.position()?.takeIf { book.tracks.isNotEmpty() } ?: return null
        val from = timer.from
        if (from == null || (timer.jumps != book.jumps && leaves(timer, from, at, book))) {
            timer.from = at
            timer.further = 0
        }
        timer.jumps = book.jumps
        val end = target(timer, book)
        if (!end.isAfter(at)) return 0
        return timeBetween(at, end, book.tracks)?.let { (it / book.speed).toLong() }
    }

    /** A step back over the chapter's start doesn't end the timer at that start. */
    private fun leaves(timer: Timer, from: AudioPoint, at: AudioPoint, book: PlaybackState): Boolean {
        val start = chapterStart(from, book.chapters)
        return !target(timer, book).isAfter(at) || moved(start, -STEP_BACK_MS, book.tracks).isAfter(at)
    }

    private fun target(timer: Timer, book: PlaybackState): AudioPoint =
        chapterEnd(timer.from ?: book.at, timer.further, book.chapters, book.tracks)

    /** After the last chapter comes nothing. */
    private fun canExtend(timer: Timer, book: PlaybackState) =
        timer.chosenMs != null || target(timer, book).track <= book.tracks.lastIndex

    private fun tell(timer: Timer, book: PlaybackState, leftMs: Long?) {
        val seconds = leftMs?.let { ((it + 999) / 1_000).toInt() }
        _state.value = SleepTimerState.Running(seconds, timer.chosenMs == null, timer.fading, canExtend(timer, book))
    }

    private fun setActive(on: Boolean) {
        if (on == active) return
        active = on
        onActive(on)
    }

    private fun setLevel(level: Float) {
        if (level == this.level) return
        this.level = level
        player.setVolume(level)
    }

    private fun listen(on: Boolean) {
        val wanted = on && settings.value?.sleepShakeExtend == true
        if (wanted == listening) return
        listening = wanted
        if (wanted) shakes.start(::onShake) else shakes.stop()
    }

    private companion object {
        const val FADE_MS = 10_000L
        const val FADE_STEP_MS = 50L
        const val TICK_MS = 500L
        const val SHAKE_BEFORE_MS = 30_000L
        const val SHAKE_AFTER_MS = 20_000L
        const val SHAKE_PAUSE_MS = 3_000L

        /** After a pause this long the night is over. */
        const val HOLD_MS = 30 * 60_000L
        const val STEP_BACK_MS = 60_000L
    }
}
