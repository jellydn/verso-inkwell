package app.versoreader.shared.core

import kotlinx.coroutines.CompletableDeferred

/**
 * A session's requests of one kind that wait for their event; [lost] answers those it never comes
 * for. Used on the bridge dispatcher.
 */
internal class Pending<T>(val lost: T) {
    private val waiting = mutableMapOf<ULong, CompletableDeferred<T>>()

    fun add(request: ULong, answer: CompletableDeferred<T>) {
        waiting[request] = answer
    }

    fun answer(request: ULong, result: T) {
        waiting.remove(request)?.complete(result)
    }

    fun lose() {
        waiting.values.forEach { it.complete(lost) }
        waiting.clear()
    }
}
