package app.versoreader.shared.playback

import androidx.annotation.OptIn
import androidx.media3.common.TrackSelectionParameters.AudioOffloadPreferences
import androidx.media3.common.util.UnstableApi
import kotlin.test.Test
import kotlin.test.assertEquals

@OptIn(UnstableApi::class)
class Media3BackendTest {
    @Test
    fun aSpeedNeedsAChipThatCanPlayIt() {
        fun asked(sound: Sound) = offloadPreferences(sound).run { audioOffloadMode to isSpeedChangeSupportRequired }
        assertEquals(AudioOffloadPreferences.AUDIO_OFFLOAD_MODE_ENABLED to false, asked(Sound(offload = true)))
        assertEquals(AudioOffloadPreferences.AUDIO_OFFLOAD_MODE_ENABLED to true, asked(Sound(1.5f, offload = true)))
        assertEquals(AudioOffloadPreferences.AUDIO_OFFLOAD_MODE_DISABLED to false, asked(Sound(1.5f)))
    }

    @Test
    fun aFileIsReadAheadBySizeButNeverForLessThanSomeSecondsOfSound() {
        val much = 50 * 1024 * 1024
        assertEquals(true, readsOn(aheadUs = 0, bytes = much), "pictures before the first sound")
        assertEquals(true, readsOn(aheadUs = 300_000_000, bytes = 1024 * 1024))
        assertEquals(false, readsOn(aheadUs = 30_000_000, bytes = 2 * 1024 * 1024))
        assertEquals(false, readsOn(aheadUs = 600_000_000, bytes = 0))
    }
}
