// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import java.io.InputStream

class Selection(val bytes: ByteArray?, val message: String)

// CancellationSignal only covers opening the descriptor. A provider pipe
// can block on its first read forever, before any coroutine cancellation check.
internal fun readCartridge(
    regular: Boolean,
    limit: Int,
    stream: () -> InputStream,
    checkActive: () -> Unit,
): Selection {
    if (!regular) return Selection(null, "Choose a local file. Streaming documents are unsupported.")
    val bytes = stream().use { readBounded(it, limit, checkActive) }
        ?: return Selection(null, "Game exceeds the ${limit shr 20} MiB limit.")
    return Selection(bytes, "")
}

/** One request per activity, from the worker's Open through result consumption.
 * Late or duplicate Android callbacks must not replace a more recent choice.
 */
internal class DocumentChoice {
    private var next = 1
    private var pending = 0
    private var reading = false
    private var result: Selection? = null
    private var closed = false

    @Synchronized
    fun begin(): Int? {
        if (closed || pending != 0) return null
        pending = next
        next = next % 65535 + 1
        return pending
    }

    @Synchronized
    fun accept(request: Int): Boolean {
        if (request == 0 || request != pending || reading || result != null) return false
        reading = true
        return true
    }

    @Synchronized
    fun finish(request: Int, document: Selection) {
        if (request == pending && pending != 0 && result == null) result = document
    }

    @Synchronized
    fun take(): Selection? {
        val document = result ?: return null
        result = null
        pending = 0
        reading = false
        return document
    }

    @Synchronized
    fun close() {
        closed = true
        result = null
        pending = 0
    }
}
