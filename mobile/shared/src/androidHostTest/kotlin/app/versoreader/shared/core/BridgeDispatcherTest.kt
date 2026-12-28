package app.versoreader.shared.core

import java.util.concurrent.CountDownLatch
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import kotlin.concurrent.thread
import kotlin.test.Test
import kotlin.test.assertEquals
import uniffi.verso_mobile.Subsystem

class BridgeDispatcherTest {
    @Test
    fun whateverIsTakenWhileStoppingStillRuns() = repeat(200) {
        val ran = AtomicInteger()
        val dispatcher = BridgeDispatcher {}
        var taken = 0
        val posting = thread { while (dispatcher.post { ran.incrementAndGet() }) taken++ }
        dispatcher.shutdown()
        posting.join()
        assertEquals(taken, ran.get())
    }

    @Test
    fun wakesCoalesceAndOneDuringADrainBringsAnother() {
        val drains = LinkedBlockingQueue<Int>()
        val go = CountDownLatch(1)
        val dispatcher = BridgeDispatcher {
            drains += it
            go.await()
        }
        val next = { drains.poll(5, TimeUnit.SECONDS) }
        dispatcher.wake(Subsystem.LIBRARY.bit)
        assertEquals(Subsystem.LIBRARY.bit, next())
        // The drain is still running: the same bit again isn't part of it.
        dispatcher.wake(Subsystem.LIBRARY.bit)
        dispatcher.wake(Subsystem.READER.bit or Subsystem.AUDIO.bit)
        go.countDown()
        assertEquals(Subsystem.LIBRARY.bit or Subsystem.READER.bit or Subsystem.AUDIO.bit, next())
        dispatcher.shutdown()
        assertEquals(null, drains.poll())
    }

    @Test
    fun onlyTheWokenAreDrainedInOrderAndAFailureStopsNoOther() {
        fun drained(dirty: Int) = buildList {
            drainDirty(dirty) {
                add(it)
                if (it == Subsystem.READER) error("test")
            }
        }
        for (subsystem in Subsystem.entries) assertEquals(listOf(subsystem), drained(subsystem.bit))
        assertEquals(
            listOf(Subsystem.READER, Subsystem.AUDIO, Subsystem.NOTES),
            drained(Subsystem.NOTES.bit or Subsystem.AUDIO.bit or Subsystem.READER.bit),
        )
        assertEquals(Subsystem.entries.toList(), drained(ALL_SUBSYSTEMS))
    }
}
