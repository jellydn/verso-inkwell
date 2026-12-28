package app.versoreader.shared.core

import android.media.AudioManager
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest

@OptIn(ExperimentalCoroutinesApi::class)
class AndroidDemoAudioPlayerTest {
    private class FakeMediaHandle : DemoMediaHandle {
        override var currentPosition: Int = 0
        var positionReads = 0
        var startCount = 0
        var pauseCount = 0
        var releaseCount = 0
        val seeks = mutableListOf<Int>()

        override fun seekTo(positionMs: Int) {
            seeks += positionMs
            currentPosition = positionMs
        }

        override fun start() {
            startCount++
        }

        override fun pause() {
            pauseCount++
        }

        override fun release() {
            releaseCount++
        }
    }

    private class FakePlaybackHost : DemoPlaybackHost {
        var grantFocus = true
        var failOpen = false
        var focusRequests = 0
        var focusAbandons = 0
        var noisyRegistrations = 0
        var noisyUnregistrations = 0
        val openedAssets = mutableListOf<String>()
        val handles = mutableListOf<FakeMediaHandle>()
        var onCompletion: (() -> Unit)? = null
        var onError: (() -> Unit)? = null
        var onFocusChange: ((Int) -> Unit)? = null
        var onNoisy: (() -> Unit)? = null

        override fun open(assetPath: String, onCompletion: () -> Unit, onError: () -> Unit): DemoMediaHandle? {
            openedAssets += assetPath
            if (failOpen) return null
            this.onCompletion = onCompletion
            this.onError = onError
            return FakeMediaHandle().also { handles += it }
        }

        override fun requestFocus(onFocusChange: (Int) -> Unit): Boolean {
            focusRequests++
            if (!grantFocus) return false
            this.onFocusChange = onFocusChange
            return true
        }

        override fun abandonFocus() {
            focusAbandons++
        }

        override fun registerNoisy(onNoisy: () -> Unit) {
            noisyRegistrations++
            this.onNoisy = onNoisy
        }

        override fun unregisterNoisy() {
            noisyUnregistrations++
        }
    }

    private fun TestScope.player(host: FakePlaybackHost) =
        AndroidDemoAudioPlayer("samples/readaloud_demo.m4a", host, backgroundScope)

    @Test
    fun neverAutoPlaysOnCreation() = runTest {
        val host = FakePlaybackHost()
        val demo = player(host)
        advanceTimeBy(500)
        assertEquals(DemoAudioState(playing = false, positionMs = 0), demo.state.value)
        assertEquals(0, host.focusRequests)
        assertTrue(host.openedAssets.isEmpty())
    }

    @Test
    fun playPollsOnlyWhilePlayingAndStopsOnPause() = runTest {
        val host = FakePlaybackHost()
        val demo = player(host)

        demo.play()
        assertTrue(demo.state.value.playing)
        assertEquals(listOf("samples/readaloud_demo.m4a"), host.openedAssets)
        assertEquals(1, host.focusRequests)
        assertEquals(1, host.noisyRegistrations)

        val handle = host.handles.single()
        handle.currentPosition = 1_250
        advanceTimeBy(60)
        assertEquals(1_250, demo.state.value.positionMs)

        demo.pause()
        assertFalse(demo.state.value.playing)
        assertEquals(1, handle.pauseCount)
        assertEquals(1, host.focusAbandons)
        assertEquals(1, host.noisyUnregistrations)

        handle.currentPosition = 9_999
        advanceTimeBy(500)
        assertEquals(1_250, demo.state.value.positionMs)
    }

    @Test
    fun seekAndPlaySeeksAndStartsPlayback() = runTest {
        val host = FakePlaybackHost()
        val demo = player(host)

        demo.seekAndPlay(11_140)
        assertEquals(DemoAudioState(playing = true, positionMs = 11_140), demo.state.value)
        assertEquals(listOf(11_140), host.handles.single().seeks)

        demo.seekAndPlay(0)
        assertEquals(DemoAudioState(playing = true, positionMs = 0), demo.state.value)
        assertEquals(1, host.handles.size)
        assertEquals(listOf(11_140, 0), host.handles.single().seeks)
    }

    @Test
    fun tappingTheFirstSentenceWhilePausedGoesBackToIt() = runTest {
        val host = FakePlaybackHost()
        val demo = player(host)
        demo.play()
        val handle = host.handles.single()
        handle.currentPosition = 12_000
        demo.pause()
        assertEquals(12_000, demo.state.value.positionMs)

        demo.seekAndPlay(0)
        assertEquals(0, handle.currentPosition)
        assertEquals(DemoAudioState(playing = true, positionMs = 0), demo.state.value)
    }

    @Test
    fun positionNeverFallsBeforeTheTappedSentence() = runTest {
        val host = FakePlaybackHost()
        val demo = player(host)
        demo.seekAndPlay(11_140)
        val handle = host.handles.single()

        handle.currentPosition = 11_099
        advanceTimeBy(60)
        assertEquals(11_140, demo.state.value.positionMs)

        handle.currentPosition = 11_300
        advanceTimeBy(60)
        assertEquals(11_300, demo.state.value.positionMs)
    }

    @Test
    fun completionResetsToZeroAndReleasesFocus() = runTest {
        val host = FakePlaybackHost()
        val demo = player(host)
        demo.seekAndPlay(11_140)

        host.onCompletion!!.invoke()
        runCurrent()

        assertEquals(DemoAudioState(playing = false, positionMs = 0), demo.state.value)
        assertEquals(1, host.focusAbandons)
        assertEquals(1, host.noisyUnregistrations)

        demo.play()
        assertEquals(DemoAudioState(playing = true, positionMs = 0), demo.state.value)
    }

    @Test
    fun focusLossNoisyAndErrorStopAndReleaseAudio() = runTest {
        val host = FakePlaybackHost()
        val demo = player(host)

        demo.play()
        host.onFocusChange!!.invoke(AudioManager.AUDIOFOCUS_LOSS)
        runCurrent()
        assertFalse(demo.state.value.playing)
        assertEquals(1, host.handles.single().releaseCount)
        assertEquals(1, host.focusAbandons)

        demo.play()
        assertEquals(2, host.handles.size)
        host.onFocusChange!!.invoke(AudioManager.AUDIOFOCUS_LOSS_TRANSIENT)
        runCurrent()
        assertFalse(demo.state.value.playing)
        assertEquals(1, host.handles.last().releaseCount)

        demo.play()
        host.onNoisy!!.invoke()
        runCurrent()
        assertFalse(demo.state.value.playing)
        assertEquals(1, host.handles.last().pauseCount)

        demo.play()
        host.handles.last().currentPosition = 4_000
        host.onError!!.invoke()
        runCurrent()
        assertEquals(DemoAudioState(playing = false, positionMs = 0), demo.state.value)
        assertEquals(1, host.handles.last().releaseCount)

        host.grantFocus = false
        demo.play()
        assertFalse(demo.state.value.playing)
    }

    @Test
    fun releaseStopsAndReleasesIdempotently() = runTest {
        val host = FakePlaybackHost()
        val demo = player(host)
        demo.play()

        demo.release()
        demo.release()

        assertFalse(demo.state.value.playing)
        assertEquals(1, host.handles.single().releaseCount)
        assertEquals(2, host.focusAbandons)
        assertEquals(2, host.noisyUnregistrations)
    }
}
