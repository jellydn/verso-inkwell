package app.versoreader.shared.firstlaunch

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class ReadaloudDemoTest {
    @Test
    fun cuesAreOrderedNonBlankAndWithinTheClip() {
        val cues = ReadaloudDemo.cues
        assertTrue(cues.isNotEmpty())
        assertEquals(0, cues.first().startMs, "the clip starts at the first cue")
        assertEquals(ReadaloudDemo.DURATION_MS, cues.last().endMs, "the last cue ends at the clip end")
        for (cue in cues) {
            assertTrue(cue.startMs < cue.endMs, "cue runs forwards: ${cue.text}")
            assertTrue(cue.endMs <= ReadaloudDemo.DURATION_MS, "cue stays in the clip: ${cue.text}")
            assertTrue(cue.text.isNotBlank(), "cue text is not blank")
        }
        for ((prev, next) in cues.zipWithNext()) {
            assertTrue(prev.endMs <= next.startMs, "cues do not overlap or go backwards")
        }
    }

    @Test
    fun clipStartsAtTheRequestedSentence() {
        assertEquals(
            "“And now,” said the other, “how did you know me?”",
            ReadaloudDemo.cues.first().text,
        )
        assertTrue(ReadaloudDemo.AUDIO_ASSET.endsWith(".m4a"))
        assertTrue(ReadaloudDemo.COVER_ASSET.endsWith(".webp"))
    }
}
