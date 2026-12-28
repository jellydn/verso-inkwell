package app.versoreader

import android.app.ActivityManager
import android.app.ApplicationExitInfo
import android.content.Context
import android.os.Build
import java.io.InputStream

/** One entry of Android's record of how this app's processes ended. */
internal class ProcessExit(
    /** One of [ApplicationExitInfo]'s `REASON_` values. */
    val reason: Int,
    val timeMs: Long,
    val pid: Int,
    val status: Int = 0,
    val importance: Int = 0,
    val pssKb: Long = 0,
    val rssKb: Long = 0,
    val description: String? = null,
    val summary: ProcessSummary? = null,
    /** The first bytes of the trace, up to a limit; null when Android has none. */
    val trace: (limit: Int) -> ByteArray? = { null },
)

/** The last five, the newest first. Android 11 is the first to keep them. */
internal fun processExits(context: Context): List<ProcessExit> {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return emptyList()
    val manager = context.getSystemService(ActivityManager::class.java) ?: return emptyList()
    return manager.getHistoricalProcessExitReasons(context.packageName, 0, 5).map { info ->
        ProcessExit(
            reason = info.reason,
            timeMs = info.timestamp,
            pid = info.pid,
            status = info.status,
            importance = info.importance,
            pssKb = info.pss,
            rssKb = info.rss,
            description = info.description,
            summary = ProcessSummary.decode(info.processStateSummary),
            trace = { limit -> info.traceInputStream?.use { it.readAtMost(limit) } },
        )
    }
}

/** Names the running build in the record Android will make of this process's exit. */
internal fun recordProcessSummary(context: Context, summary: ProcessSummary) {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return
    // It throws when it is called too often.
    context.getSystemService(ActivityManager::class.java)?.setProcessStateSummary(summary.encode())
}

internal fun InputStream.readAtMost(limit: Int): ByteArray {
    var bytes = ByteArray(minOf(limit, 64 * 1024))
    var size = 0
    while (size < limit) {
        if (size == bytes.size) bytes = bytes.copyOf(minOf(limit.toLong(), size * 2L).toInt())
        val read = read(bytes, size, bytes.size - size)
        if (read < 0) break
        size += read
    }
    return if (size == bytes.size) bytes else bytes.copyOf(size)
}
