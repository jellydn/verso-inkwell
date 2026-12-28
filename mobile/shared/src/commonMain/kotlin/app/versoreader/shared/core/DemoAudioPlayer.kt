package app.versoreader.shared.core

import androidx.compose.runtime.Composable
import kotlinx.coroutines.flow.StateFlow

/** Playback state of the onboarding Readaloud preview clip. */
data class DemoAudioState(
    val playing: Boolean = false,
    val positionMs: Int = 0,
)

/**
 * Offline player for the onboarding Readaloud preview clip.
 * Isolated from VersoAudioService, AudioSession, and listening stats.
 */
interface DemoAudioPlayer {
    val state: StateFlow<DemoAudioState>
    fun play()
    fun pause()
    fun togglePlayPause() {
        if (state.value.playing) pause() else play()
    }
    fun seekAndPlay(positionMs: Int)
    fun release()
}

@Composable
internal expect fun rememberDemoAudioPlayer(assetPath: String): DemoAudioPlayer
