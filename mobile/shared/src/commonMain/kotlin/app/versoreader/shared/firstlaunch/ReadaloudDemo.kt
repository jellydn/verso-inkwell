package app.versoreader.shared.firstlaunch

/** One sentence of the bundled Readaloud demo clip, with its position in the clip. */
internal data class DemoCue(
    val startMs: Int,
    val endMs: Int,
    val text: String,
    /** False for a sentence that goes on in the paragraph of the one before it. */
    val startsParagraph: Boolean = true,
)

/**
 * The bundled onboarding Readaloud demo: a 17.48 s clip cut from the LibriVox
 * recording of *The Strange Case of Dr Jekyll and Mr Hyde* (read by David
 * Barnes), where Mr. Utterson meets Mr. Hyde (1797.000 s into the first
 * LibriVox MP3). Cue times are the source EPUB's SMIL timings rebased to the
 * clip start. Both ends of the clip fall in pauses, so no word is cut.
 */
internal object ReadaloudDemo {
    const val AUDIO_ASSET = "samples/readaloud_demo.m4a"
    const val COVER_ASSET = "samples/jekyll_hyde_cover.webp"
    const val DURATION_MS = 17_480

    val cues = listOf(
        DemoCue(0, 4_480, "“And now,” said the other, “how did you know me?”"),
        DemoCue(4_480, 7_040, "“By description,” was the reply."),
        DemoCue(7_040, 8_820, "“Whose description?”"),
        DemoCue(8_820, 12_080, "“We have common friends,” said Mr. Utterson."),
        DemoCue(12_080, 15_940, "“Common friends,” echoed Mr. Hyde, a little hoarsely."),
        DemoCue(15_940, DURATION_MS, "“Who are they?”", startsParagraph = false),
    )
}
