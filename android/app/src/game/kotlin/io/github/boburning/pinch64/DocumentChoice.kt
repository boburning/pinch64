// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

class Selection(val bytes: ByteArray?, val message: String)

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
