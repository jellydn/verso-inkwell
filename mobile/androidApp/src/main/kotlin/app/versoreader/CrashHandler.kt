package app.versoreader

import app.versoreader.shared.core.CapturedBuild
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.util.Collections
import java.util.IdentityHashMap
import java.util.concurrent.atomic.AtomicBoolean

/** Both marker files hold at most this much, as Rust's panic hook writes them. */
internal const val MARKER_LIMIT = 64 * 1024

internal const val JVM_MARKER = "pending-jvm.txt"

private const val BUILD_PREFIX = "verso-build"
private const val PID_PREFIX = "PID: "

/**
 * Leaves [JVM_MARKER] for the next launch when Kotlin code crashes, then always goes on to the
 * handler before it, which ends the process. It writes the file itself: neither the bridge nor the
 * Rust library can be counted on in a crash.
 */
internal class CrashHandler(
    private val build: CapturedBuild,
    private val pid: Int,
    private val previous: Thread.UncaughtExceptionHandler?,
) : Thread.UncaughtExceptionHandler {
    private val captured = AtomicBoolean(false)

    /** The active storage's `verso/reports`, which a debug scenario changes. */
    @Volatile
    var reportsDir: File? = null

    override fun uncaughtException(thread: Thread, error: Throwable) {
        try {
            val dir = reportsDir
            if (dir != null && captured.compareAndSet(false, true)) {
                val line = buildLine(build) + "\n"
                writeAtomically(File(dir, JVM_MARKER), line + crashText(thread.name, pid, error, MARKER_LIMIT - utf8Size(line)))
            }
        } catch (_: Throwable) {
            // The disk may be full, or no memory left. The crash itself matters more.
        } finally {
            previous?.uncaughtException(thread, error)
        }
    }
}

/** The first line of a marker, as `CapturedBuild::marker_line` in Rust, without its line feed. */
internal fun buildLine(build: CapturedBuild): String = "$BUILD_PREFIX ${build.appVersion} ${build.buildId}"

/**
 * What a process leaves with Android for the record of its exit, which allows 128 bytes. A debug
 * scenario's exits say so, as they aren't the real library's to report.
 */
internal data class ProcessSummary(val build: CapturedBuild, val isolated: Boolean) {
    fun encode(): ByteArray = (buildLine(build) + if (isolated) " isolated" else "").toByteArray()

    companion object {
        fun decode(bytes: ByteArray?): ProcessSummary? {
            val parts = bytes?.decodeToString()?.split(' ') ?: return null
            if (parts.size !in 3..4 || parts[0] != BUILD_PREFIX) return null
            return ProcessSummary(CapturedBuild(parts[1], parts[2]), isolated = parts.getOrNull(3) == "isolated")
        }
    }
}

/** The process a JVM marker is from. */
internal fun markerPid(marker: String): Int? =
    marker.lineSequence().drop(1).firstOrNull()?.takeIf { it.startsWith(PID_PREFIX) }?.removePrefix(PID_PREFIX)?.toIntOrNull()

/**
 * The stack trace in Java's own format, which retrace reads, in at most [limit] bytes. Every cause
 * gets an equal share, so the root cause is always there, and a long stack (a StackOverflowError's)
 * loses its middle. Only whole lines are left out: half a secret would escape the redaction.
 */
internal fun crashText(threadName: String, pid: Int, error: Throwable, limit: Int): String {
    val start = "$PID_PREFIX$pid\n"
    val causes = causes(error)
    val share = (limit - utf8Size(start)) / causes.size
    return causes.withIndex().joinToString("", prefix = start) { (index, cause) ->
        val lead = if (index == 0) "Exception in thread \"${threadName.lines().first().take(100)}\" " else "Caused by: "
        stackSection(lead, cause, share)
    }
}

/** At most eight, with the root causes kept; a cause can lead back to itself. */
private fun causes(error: Throwable): List<Throwable> {
    val seen: MutableSet<Throwable> = Collections.newSetFromMap(IdentityHashMap())
    val all = generateSequence(error) { it.cause }.takeWhile(seen::add).toList()
    return if (all.size <= 8) all else all.take(4) + all.takeLast(4)
}

private fun stackSection(lead: String, error: Throwable, limit: Int): String {
    val described = "$lead$error\n"
    val header = if (utf8Size(described) <= limit / 2) described else "$lead${error.javaClass.name}: (message too long)\n"
    val frames = error.stackTrace.map { "\tat $it\n" }
    val sizes = frames.map(::utf8Size)
    var room = limit - utf8Size(header)
    if (sizes.sum() <= room) return header + frames.joinToString("")
    room -= 40 // the line that says how many are missing
    var last = frames.size
    while (last > 0 && frames.size - last < 20 && sizes[last - 1] <= room / 2) room -= sizes[--last]
    var first = 0
    while (first < last && sizes[first] <= room) room -= sizes[first++]
    return header + frames.take(first).joinToString("") + "\t... ${last - first} frames left out\n" +
        frames.drop(last).joinToString("")
}

private fun utf8Size(text: String): Int = text.toByteArray().size

/** Whoever reads [file] finds all of [text] or the file as it was. */
internal fun writeAtomically(file: File, text: String) {
    file.parentFile?.mkdirs()
    val temporary = File(file.path + ".tmp")
    FileOutputStream(temporary).use {
        it.write(text.toByteArray())
        it.fd.sync()
    }
    if (!temporary.renameTo(file)) throw IOException("cannot rename $temporary")
}
