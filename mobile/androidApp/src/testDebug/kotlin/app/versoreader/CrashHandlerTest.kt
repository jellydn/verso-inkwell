package app.versoreader

import app.versoreader.shared.core.CapturedBuild
import java.io.File
import java.nio.file.Files
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class CrashHandlerTest {
    private val root = Files.createTempDirectory("verso-crash-test").toFile()
    private val build = CapturedBuild("1.2.3", "7:abc")
    private val chained = mutableListOf<Throwable>()

    @After
    fun clean() {
        root.deleteRecursively()
    }

    private fun handler(dir: File?) = CrashHandler(build, 42) { _, error -> chained += error }.apply { reportsDir = dir }

    /** What the marker in [dir] says after [error]. */
    private fun crash(dir: File, error: Throwable): String {
        handler(dir).uncaughtException(Thread.currentThread(), error)
        return File(dir, JVM_MARKER).readText()
    }

    @Test
    fun aCrashLeavesTheBuildAndWholeStackInTheActiveStorageAndGoesOn() {
        val handler = handler(File(root, "old"))
        val active = File(root, "active/verso/reports")
        handler.reportsDir = active
        val error = IllegalStateException("outer", RuntimeException("root cause"))
        handler.uncaughtException(Thread.currentThread(), error)

        val lines = File(active, JVM_MARKER).readLines()
        // Rust's CapturedBuild::split_marker reads this line.
        assertEquals("verso-build 1.2.3 7:abc", lines[0])
        assertEquals(42, markerPid(lines.joinToString("\n")))
        assertTrue(lines[2].endsWith("java.lang.IllegalStateException: outer"))
        assertEquals("\tat ${error.stackTrace[0]}", lines[3])
        assertTrue("Caused by: java.lang.RuntimeException: root cause" in lines)
        assertFalse(File(root, "old").exists())
        assertEquals(listOf<Throwable>(error), chained)

        // Another thread that crashes meanwhile doesn't replace the first.
        handler.uncaughtException(Thread.currentThread(), RuntimeException("second"))
        assertEquals(lines, File(active, JVM_MARKER).readLines())
        assertEquals(2, chained.size)
    }

    @Test
    fun longStacksAndMessagesStayWithinTheLimitAndKeepBothEndsAndTheRootCause() {
        fun endless(depth: Int): Int = endless(depth + 1) + 1
        val overflow = try {
            endless(0)
            throw AssertionError("no overflow")
        } catch (e: StackOverflowError) {
            // Hotspot keeps 1024 frames, Android all of them.
            e.apply { stackTrace = Array(8) { stackTrace }.flatten().toTypedArray() + StackTraceElement("Main", "entry", "Main.kt", 1) }
        }
        val loop = RuntimeException("loop")
        val wrapped = (0..20).fold<Int, Throwable>(RuntimeException("the root", overflow)) { cause, n -> RuntimeException("n$n", cause) }
        for (error in listOf(overflow, wrapped)) {
            val text = crash(File(root, "long"), error)
            assertTrue(text.toByteArray().size <= MARKER_LIMIT)
            assertTrue("java.lang.StackOverflowError" in text && "frames left out" in text)
            assertTrue("\tat ${overflow.stackTrace[0]}\n" in text && text.endsWith("\tat Main.entry(Main.kt:1)\n"))
        }

        val secret = crash(File(root, "secret"), RuntimeException("長".repeat(MARKER_LIMIT)))
        assertTrue(secret.toByteArray().size <= MARKER_LIMIT)
        assertTrue("java.lang.RuntimeException: (message too long)" in secret && "長" !in secret)

        loop.initCause(RuntimeException("inner", loop))
        assertTrue("Caused by: java.lang.RuntimeException: inner" in crash(File(root, "loop"), loop))
    }

    @Test
    fun aMarkerThatCannotBeWrittenStillGoesOn() {
        val file = File(root, "file").apply { writeText("not a folder") }
        for (dir in listOf(File(file, "reports"), null)) {
            handler(dir).uncaughtException(Thread.currentThread(), RuntimeException())
        }
        handler(root).uncaughtException(Thread.currentThread(), object : RuntimeException() {
            override val message: String get() = throw IllegalStateException()
        })
        assertEquals(3, chained.size)
    }

    @Test
    fun theProcessSummaryComesBackAndFits() {
        for (isolated in listOf(true, false)) {
            val summary = ProcessSummary(CapturedBuild("10.20.30-beta.40", "1234567890:0123456789ab"), isolated)
            assertTrue(summary.encode().size <= 128)
            assertEquals(summary, ProcessSummary.decode(summary.encode()))
        }
        assertNull(ProcessSummary.decode(null))
        assertNull(ProcessSummary.decode("something else".toByteArray()))
    }
}
