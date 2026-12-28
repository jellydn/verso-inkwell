package app.versoreader.shared.core

import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.atomic.AtomicInteger
import kotlin.coroutines.resume
import kotlinx.coroutines.suspendCancellableCoroutine
import uniffi.verso_mobile.Subsystem

/** Every subsystem's bit, as Rust says "everything". */
internal const val ALL_SUBSYSTEMS = -1

internal val Subsystem.bit: Int get() = value.toInt()

/**
 * Drains the subsystems whose bits are in [dirty], in Rust's order of them. One that fails leaves
 * the others theirs: nothing would wake them again.
 */
internal fun drainDirty(dirty: Int, drain: (Subsystem) -> Unit) {
    for (subsystem in Subsystem.entries) {
        if (dirty and subsystem.bit == 0) continue
        try {
            drain(subsystem)
        } catch (t: Throwable) {
            VersoLog.e("VersoCore", "$subsystem drain failed: $t")
        }
    }
}

/**
 * The single bridge dispatcher: Rust threads only call [wake], and this one
 * thread runs queued actions and the wake-and-drain callback, which gets the
 * bits of the [Subsystem]s that were woken for. Separate wake calls coalesce;
 * a wake arriving while draining queues another drain.
 */
internal class BridgeDispatcher(
    private val onWake: (dirty: Int) -> Unit,
) {
    private sealed interface Task {
        data object Wake : Task
        data class Run(val block: () -> Unit) : Task
        data object Stop : Task
    }

    private val queue = LinkedBlockingQueue<Task>()

    /**
     * The bits woken for and not yet drained. A `Task.Wake` is queued exactly while there are
     * some: the wake that makes them non-zero queues it, and the thread takes them all at once
     * before it drains. So a wake during a drain, even for what is being drained, finds zero and
     * queues another, and one before the bits are taken is part of that drain. Rust leaves its
     * event before it wakes, so whoever takes the bit finds the event.
     */
    private val dirty = AtomicInteger(0)

    /** Held to queue a task or the stop, so whatever [post] took comes before the stop and runs. */
    private val admission = Any()
    private var stopped = false

    private val thread = Thread({
        try {
            while (true) {
                val task = queue.take() ?: continue
                when (task) {
                    Task.Wake -> {
                        val woken = dirty.getAndSet(0)
                        runTask { onWake(woken) }
                    }
                    is Task.Run -> runTask(task.block)
                    Task.Stop -> break
                }
            }
        } catch (_: InterruptedException) {
            Thread.currentThread().interrupt()
        }
    }, "verso-bridge").apply {
        isDaemon = true
        start()
    }

    val isOnDispatcherThread: Boolean
        get() = Thread.currentThread() === thread

    /** Runs [block] after everything already queued on the dispatcher; false once it is stopped. */
    fun post(block: () -> Unit): Boolean = admit(Task.Run(block))

    /** Runs [block] on the dispatcher and returns its answer; null when it failed or the dispatcher is stopped. */
    suspend fun <T> call(block: () -> T): T? = suspendCancellableCoroutine { continuation ->
        val posted = post {
            if (continuation.isActive) {
                // A caller left waiting would hang its screen.
                val result = try {
                    block()
                } catch (t: Throwable) {
                    VersoLog.e("VersoCore", "bridge call failed: $t")
                    null
                }
                continuation.resume(result)
            }
        }
        if (!posted && continuation.isActive) continuation.resume(null)
    }

    private fun admit(task: Task): Boolean = synchronized(admission) { !stopped && queue.offer(task) }

    /** Called by Rust threads with the bits of what to drain; never waits for a drain. */
    fun wake(bits: Int) {
        if (bits != 0 && dirty.getAndUpdate { it or bits } == 0) admit(Task.Wake)
    }

    fun shutdown() {
        synchronized(admission) {
            if (!stopped) queue.offer(Task.Stop)
            stopped = true
        }
        if (!isOnDispatcherThread) {
            try {
                thread.join(2000)
            } catch (_: InterruptedException) {
                Thread.currentThread().interrupt()
            }
        }
    }

    private fun runTask(block: () -> Unit) {
        try {
            block()
        } catch (t: Throwable) {
            // Keep the dispatcher alive; the failure goes to the log.
            VersoLog.e("BridgeDispatcher", "task failed: $t")
        }
    }
}
