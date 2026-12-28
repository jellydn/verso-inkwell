package app.versoreader

import android.app.ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND_SERVICE
import android.app.ApplicationExitInfo
import app.versoreader.shared.core.CapturedBuild
import app.versoreader.shared.core.ExitReport
import app.versoreader.shared.core.ReportResult
import app.versoreader.shared.core.Reports
import java.io.File
import java.io.IOException

private const val DAY_MS = 24 * 60 * 60 * 1000L

/** Rust's queue drops what is older. */
private const val MAX_AGE_MS = 7 * DAY_MS

/** Android may show its crash dialog, for up to five minutes, before the process ends. */
private const val DEATH_WAIT_MS = 10 * 60 * 1000L

/** As many as Rust's queue holds. */
private const val MAX_MARKERS = 5

/** Raw, before Rust's filter: cut shorter, the threads at its end would be missing. */
internal const val TOMBSTONE_LIMIT = 8 * 1024 * 1024
internal const val ANR_LIMIT = 256 * 1024

private const val MAX_FAILURES = 3
private const val PANIC_MARKER = "pending-panic.txt"
private val unknownBuild = CapturedBuild("unknown", "unknown")

/**
 * Hands what earlier runs left to [Reports]: the crash markers in [dir] and Android's own record of
 * the app's exits. Run once per process, after the first draw and off the main thread.
 *
 * It goes from the oldest to the newest and stops at the first that fails, so the watermark never
 * passes one that isn't saved. The next launch goes on there, and gives one up that failed in three.
 * With nothing left behind it makes no call on [Reports], whose first call starts a worker.
 *
 * A marker is renamed before it is read, to a name of its own, so a crash in the meantime neither
 * changes what is read nor is deleted with it.
 */
internal class ReportCheck(
    /** The active storage's `verso/reports`. */
    private val dir: File,
    /** Whether [dir] is a debug scenario's; those exits and the real library's are kept apart. */
    private val isolated: Boolean,
    private val running: CapturedBuild,
    /** When this build was installed. An older exit counts only if it names its build. */
    private val installedAtMs: Long,
    private val exits: () -> List<ProcessExit>,
    private val log: (String) -> Unit,
    private val now: () -> Long = System::currentTimeMillis,
) {
    private val state = CheckState(File(dir, "last-exit-ts"))

    /** A marker, an exit, or a Kotlin crash that left both. */
    private class Item(val marker: Marker?, val exit: ProcessExit?) {
        // The exit's, so that the watermark only rises.
        val timeMs = exit?.timeMs ?: marker!!.timeMs
        val key = marker?.file?.name ?: "exit-$timeMs"
    }

    /** [text] is null when it can't be read now. */
    private class Marker(val file: File, val timeMs: Long, val jvm: Boolean, val text: String?)

    suspend fun run(reports: Reports) {
        val items = try {
            pending()
        } catch (e: Exception) {
            log("looking for crashes failed: $e")
            return
        }
        if (items.isEmpty() && !hasQueue()) return
        for (item in items) {
            if (!ingest(item, reports)) break
        }
        reports.flushIfEnabled()
    }

    private fun hasQueue(): Boolean = File(dir, "queue").list().orEmpty().any { !it.endsWith(".tmp") }

    private fun pending(): List<Item> {
        val time = now()
        // The clock was set back: a watermark ahead of it would hide every new crash.
        if (state.watermark > time) state.save(watermark = time)
        val exits = exits().filter { wanted(it, time) }.toMutableList()
        val marked = markers(time).map { marker ->
            val pid = if (marker.jvm) marker.text?.let(::markerPid) else null
            // One crash may be recorded twice: when it happens, and when the process ends after its dialog.
            val own = exits.filter {
                it.reason == ApplicationExitInfo.REASON_CRASH && it.pid == pid &&
                    it.timeMs - marker.timeMs in -DEATH_WAIT_MS..DEATH_WAIT_MS
            }
            exits.removeAll(own)
            Item(marker, own.maxByOrNull { it.timeMs })
        }
        return (marked + exits.map { Item(null, it) }).sortedBy { it.timeMs }
    }

    private fun wanted(exit: ProcessExit, time: Long): Boolean =
        exit.timeMs > state.watermark && exit.timeMs <= time && time - exit.timeMs < MAX_AGE_MS &&
            // Without one it may be from before Verso reported crashes, which nobody should be asked about.
            (exit.summary != null || exit.timeMs > installedAtMs) &&
            (exit.summary?.isolated == true) == isolated &&
            when (exit.reason) {
                ApplicationExitInfo.REASON_CRASH, ApplicationExitInfo.REASON_CRASH_NATIVE,
                ApplicationExitInfo.REASON_ANR,
                -> true
                // Android ends apps in the background all the time.
                ApplicationExitInfo.REASON_LOW_MEMORY -> exit.importance <= IMPORTANCE_FOREGROUND_SERVICE
                else -> false
            }

    /** Takes the new markers, and returns them with those an earlier launch took and didn't finish. */
    private fun markers(time: Long): List<Marker> {
        take(File(dir, JVM_MARKER), "jvm")
        take(File(dir, PANIC_MARKER), "panic")
        val taken = dir.listFiles().orEmpty().mapNotNull { file ->
            val (kind, at) = takenName.matchEntire(file.name)?.destructured ?: return@mapNotNull null
            // A crash from before the clock was set back is still the newest.
            Triple(file, minOf(at.toLongOrNull() ?: 0, time), kind == "jvm")
        }.sortedByDescending { it.second }
        return taken.mapIndexedNotNull { index, (file, at, jvm) ->
            val text = if (index < MAX_MARKERS && time - at < MAX_AGE_MS) read(file) else ""
            if (text != "") return@mapIndexedNotNull Marker(file, at, jvm, text)
            file.delete()
            null
        }
    }

    /** Unlike a rename in Java, one here replaces what has the name already. */
    private fun take(marker: File, kind: String) {
        if (!marker.exists()) return
        var time = marker.lastModified()
        while (taken(kind, time).exists()) time++
        if (!marker.renameTo(taken(kind, time))) log("cannot rename $marker")
    }

    private fun taken(kind: String, time: Long) = File(dir, "taken-$kind-$time.txt")

    private fun read(file: File): String? = try {
        file.inputStream().use { it.readAtMost(MARKER_LIMIT) }.decodeToString()
    } catch (e: IOException) {
        log("cannot read ${file.name}: $e")
        null
    }

    /** Whether to go on with the next one. */
    private suspend fun ingest(item: Item, reports: Reports): Boolean {
        val build = item.exit?.summary?.build ?: if (item.timeMs > installedAtMs) running else unknownBuild
        // It waits for the saved logins without a limit, which is not a failure. As this is the only
        // caller and hands over one at a time, a worker never refuses for having too many.
        val report = report(item)
        val result = if (report == null) ReportResult.Failed else reports.ingestExit(report, build)
        when (result) {
            ReportResult.Done -> return finish(item)
            // It never got to the worker, so that says nothing about this one.
            null -> log("reports are not available")
            else -> {
                val failures = state.failures(item.key) + 1
                log("${item.key} failed ($result) in $failures launches")
                if (failures >= MAX_FAILURES) finish(item) else save { state.save(failing = item.key, failures = failures) }
            }
        }
        return false
    }

    /** Null for a marker that can't be read. */
    private fun report(item: Item): ExitReport? {
        item.marker?.let { marker ->
            return marker.text?.let { if (marker.jvm) ExitReport.Jvm(it) else ExitReport.Panic(it) }
        }
        val exit = item.exit!!
        val json = exitJson(exit)
        return when (exit.reason) {
            ApplicationExitInfo.REASON_CRASH_NATIVE -> ExitReport.Crash(json, trace(exit, TOMBSTONE_LIMIT))
            ApplicationExitInfo.REASON_ANR -> ExitReport.Anr(json, trace(exit, ANR_LIMIT)?.let(::wholeLines))
            ApplicationExitInfo.REASON_LOW_MEMORY -> ExitReport.Oom(json)
            else -> ExitReport.Crash(json, null)
        }
    }

    private fun trace(exit: ProcessExit, limit: Int): ByteArray? = try {
        exit.trace(limit)
    } catch (e: IOException) {
        log("cannot read an exit's trace: $e")
        null
    }

    /** First the watermark, then the marker: a stop in between can't report the same crash as an exit. */
    private fun finish(item: Item): Boolean = save {
        state.save(watermark = maxOf(state.watermark, item.exit?.timeMs ?: 0))
        if (item.marker?.file?.delete() == false) throw IOException("cannot delete ${item.key}")
    }

    private fun save(block: () -> Unit): Boolean = try {
        block()
        true
    } catch (e: IOException) {
        log("cannot save what was reported: $e")
        false
    }

    private companion object {
        val takenName = Regex("taken-(jvm|panic)-(\\d+)\\.txt")
    }
}

/** An ANR's text, without the line that the limit cut: half a secret would escape the redaction. */
private fun wholeLines(bytes: ByteArray): String {
    val text = bytes.decodeToString()
    return if (bytes.size < ANR_LIMIT) text else text.substringBeforeLast('\n', "")
}

/** Two lines: the time of the last exit dealt with, and what keeps failing with its count. */
private class CheckState(private val file: File) {
    var watermark = 0L
        private set
    private var failing: String? = null
    private var failures = 0

    init {
        val lines = try {
            file.readLines()
        } catch (_: IOException) {
            emptyList()
        }
        watermark = lines.firstOrNull()?.toLongOrNull() ?: 0
        lines.getOrNull(1)?.split(' ')?.takeIf { it.size == 2 }?.let { (key, count) ->
            failing = key
            failures = count.toIntOrNull() ?: 0
        }
    }

    fun failures(key: String): Int = if (key == failing) failures else 0

    fun save(watermark: Long = this.watermark, failing: String? = null, failures: Int = 0) {
        this.watermark = watermark
        this.failing = failing
        this.failures = failures
        writeAtomically(file, "$watermark\n" + if (failing == null) "" else "$failing $failures\n")
    }
}

private fun exitJson(exit: ProcessExit): String {
    val reason = when (exit.reason) {
        ApplicationExitInfo.REASON_CRASH -> "crash"
        ApplicationExitInfo.REASON_CRASH_NATIVE -> "crash_native"
        ApplicationExitInfo.REASON_ANR -> "anr"
        ApplicationExitInfo.REASON_LOW_MEMORY -> "low_memory"
        else -> "other"
    }
    return """{"reason":"$reason","status":${exit.status},"timestamp_ms":${exit.timeMs},"pid":${exit.pid},""" +
        """"importance":${exit.importance},"pss_kb":${exit.pssKb},"rss_kb":${exit.rssKb},""" +
        """"description":${exit.description?.let(::jsonString)}}"""
}

private fun jsonString(text: String): String = buildString {
    append('"')
    for (char in text) {
        when {
            char == '"' || char == '\\' -> append('\\').append(char)
            char < ' ' -> append("\\u%04x".format(char.code))
            else -> append(char)
        }
    }
    append('"')
}
