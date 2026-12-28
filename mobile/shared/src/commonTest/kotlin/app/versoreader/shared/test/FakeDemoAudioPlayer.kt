package app.versoreader.shared.test

import app.versoreader.shared.core.DemoAudioPlayer
import app.versoreader.shared.core.DemoAudioState
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/** In-memory [DemoAudioPlayer] for onboarding tests. */
class FakeDemoAudioPlayer(private val durationMs: Int) : DemoAudioPlayer {
    private val _state = MutableStateFlow(DemoAudioState())
    override val state: StateFlow<DemoAudioState> = _state.asStateFlow()

    var playCount = 0
        private set
    var pauseCount = 0
        private set
    var releaseCount = 0
        private set
    val seeks = mutableListOf<Int>()

    override fun play() {
        playCount++
        _state.value = _state.value.copy(playing = true)
    }

    override fun pause() {
        pauseCount++
        _state.value = _state.value.copy(playing = false)
    }

    override fun seekAndPlay(positionMs: Int) {
        val target = positionMs.coerceIn(0, durationMs)
        seeks += target
        playCount++
        _state.value = DemoAudioState(playing = true, positionMs = target)
    }

    override fun release() {
        releaseCount++
        _state.value = _state.value.copy(playing = false)
    }

    /** Advances simulated playback position; reaching [durationMs] resets to 0 ms. */
    fun advanceTo(positionMs: Int) {
        if (!_state.value.playing) return
        if (positionMs >= durationMs) {
            _state.value = DemoAudioState(playing = false, positionMs = 0)
        } else {
            _state.value = DemoAudioState(playing = true, positionMs = positionMs.coerceAtLeast(0))
        }
    }
}
