package app.versoreader.shared.playback

/** Tells when the phone is shaken, between [start] and [stop] only. Used on the main thread. */
interface ShakeSource {
    /** Does nothing on a phone that can't tell. */
    fun start(onShake: () -> Unit)
    fun stop()
}

/**
 * Finds a shake in an accelerometer's samples: for [WINDOW_NS], most of them are well above gravity.
 * One knock, or turning over in bed, isn't long enough.
 */
class ShakeDetector {
    private class Sample(val atNs: Long, val strong: Boolean)

    private val samples = ArrayDeque<Sample>()

    /** Takes the next sample, in m/s². True when it completes a shake; the next one starts anew. */
    fun add(x: Float, y: Float, z: Float, atNs: Long): Boolean {
        samples.addLast(Sample(atNs, x * x + y * y + z * z > STRONG * STRONG))
        while (samples.first().atNs < atNs - WINDOW_NS) samples.removeFirst()
        val shaken = atNs - samples.first().atNs >= WINDOW_NS / 2 && samples.size >= FEWEST &&
            samples.count { it.strong } * 4 >= samples.size * 3
        if (shaken) samples.clear()
        return shaken
    }

    private companion object {
        const val WINDOW_NS = 500_000_000L

        /** Gravity alone is 9.8. */
        const val STRONG = 13f
        const val FEWEST = 4
    }
}
