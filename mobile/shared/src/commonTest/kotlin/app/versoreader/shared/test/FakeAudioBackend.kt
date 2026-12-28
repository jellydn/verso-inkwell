package app.versoreader.shared.test

import app.versoreader.shared.core.AudioPoint
import app.versoreader.shared.core.AudioSource
import app.versoreader.shared.core.PlaybackProblem
import app.versoreader.shared.playback.AudioBackend
import app.versoreader.shared.playback.NowPlaying
import app.versoreader.shared.playback.Sound

/**
 * An [AudioBackend] without sound that tells of changes in the order ExoPlayer does. Time passes only
 * through [playTo], or with [clock] while it sounds, but no track ends by itself. While [slow],
 * loading and jumps end with [land].
 */
class FakeAudioBackend : AudioBackend {
    override var listener: AudioBackend.Listener? = null

    /** In milliseconds. */
    var clock: (() -> Long)? = null
    private var since = 0L
    override var at = AudioPoint(0, 0)
        get() {
            val now = clock?.takeIf { sounding }?.invoke() ?: return field
            return field.copy(positionMs = field.positionMs + ((now - since) * (sound?.speed ?: 1f)).toLong())
        }
        set(value) {
            field = value
            since = clock?.invoke() ?: 0
        }
    override var durationMs = 60_000L
    var slow = false
    var tracks: List<AudioSource>? = null
        private set
    var sound: Sound? = null
        private set
    var volume = 1f
        private set
    var shown: NowPlaying? = null
        private set
    val seeks = mutableListOf<AudioPoint>()
    var sounding = false
        private set
    private var wanted = false
    private var ready = false
    private var interrupted = false

    override fun load(tracks: List<AudioSource>, start: AudioPoint, sound: Sound) {
        this.tracks = tracks
        this.sound = sound
        at = start
        wanted = false
        ready = false
        if (!slow) land()
    }

    override fun play() {
        wanted = true
        if (interrupted) {
            interrupted = false
            listener?.onInterrupted(false)
        }
        settle()
    }

    override fun pause() {
        wanted = false
        settle()
    }

    override fun seekTo(at: AudioPoint) {
        seeks += at
        this.at = at
        ready = false
        settle()
        if (!slow) land()
    }

    fun land() {
        ready = true
        listener?.onReady()
        settle()
    }

    private fun settle() {
        val sounds = wanted && ready && !interrupted
        if (sounds == sounding) return
        at = at
        sounding = sounds
        listener?.onSound(sounds)
    }

    override fun setSound(sound: Sound) {
        at = at
        this.sound = sound
    }

    override fun setVolume(volume: Float) {
        this.volume = volume
    }

    override fun show(playing: NowPlaying) {
        shown = playing
    }

    override fun unload() {
        tracks = null
        shown = null
        pause()
    }

    fun playTo(positionMs: Long) {
        at = at.copy(positionMs = positionMs)
    }

    /** The phone slept and wakes for more sound. */
    fun wake() {
        listener?.onWoke()
    }

    fun nextTrack() {
        at = AudioPoint(at.track + 1, 0)
        listener?.onNextTrack()
    }

    fun end() {
        at = at.copy(positionMs = durationMs)
        ready = false
        listener?.onEnd()
        settle()
    }

    /** The file is read too slowly; [land] ends it. */
    fun starve() {
        ready = false
        settle()
    }

    fun interrupt(on: Boolean) {
        interrupted = on
        listener?.onInterrupted(on)
        settle()
    }

    /** Another app plays now, or the headphones are gone. */
    fun stop() {
        wanted = false
        listener?.onStopped()
        settle()
    }

    fun fail(problem: PlaybackProblem) {
        ready = false
        wanted = false
        listener?.onProblem(problem)
        settle()
    }
}
