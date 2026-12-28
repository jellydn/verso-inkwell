package app.versoreader.shared.core

import kotlinx.coroutines.flow.StateFlow

/**
 * Pauses the [AudioPlayer] after a time or at a chapter's end, fading the sound out before. It lives
 * as long as the player, for the main thread only.
 *
 * The time runs only while audio plays, on the clock and not in the book's time. A pause, a call or
 * a wait for the file holds it. It ends by itself when the book ends or closes, when the listener
 * pauses during the fade, and after a pause of half an hour.
 */
interface SleepTimer {
    val state: StateFlow<SleepTimerState>

    /** Pauses after [minutes] of playing, 1 to [MAX_MINUTES]. Replaces a running timer; does nothing without an open book. */
    fun start(minutes: Int)

    /** Pauses at the end of the chapter playing now, or of the track in a book without chapters. */
    fun startAtChapterEnd()

    /**
     * What a shake does: the chosen time starts again, or the timer goes on to the end of the next
     * chapter. Within the moment after the timer paused, this plays on with the same timer.
     */
    fun extend()

    /** Ends the timer, and the sound is as loud as before at once. */
    fun cancel()

    companion object {
        const val MAX_MINUTES = 720
    }
}

sealed interface SleepTimerState {
    data object Off : SleepTimerState

    /** It counts, or holds while nothing plays. */
    data class Running(
        /** Until the pause at the current speed, rounded up; null while a chapter's end isn't known. */
        val leftSecs: Int?,
        val chapterEnd: Boolean,
        /** The sound is going down. */
        val fading: Boolean = false,
        /** False where [SleepTimer.extend] has nothing to add: it runs to the end of the book. */
        val canExtend: Boolean = true,
    ) : SleepTimerState

    /** The timer paused the book just now: [SleepTimer.extend] or a shake still plays on. */
    data object JustPaused : SleepTimerState
}
