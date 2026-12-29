// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertNull
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.IOException
import java.util.concurrent.CancellationException

class StorageTest {
    @Test
    fun aDocumentUpToTheLimitIsReadWhole() {
        val bytes = ByteArray(200_000) { it.toByte() }
        assertArrayEquals(bytes, readBounded(ByteArrayInputStream(bytes), bytes.size))
    }

    @Test
    fun aLargerDocumentIsRefused() {
        assertNull(readBounded(ByteArrayInputStream(ByteArray(200_001)), 200_000))
    }

    @Test(expected = IOException::class, timeout = 2_000)
    fun aStalledProviderCannotSpinOnAnEmptyRead() {
        val input = object : ByteArrayInputStream(byteArrayOf(1)) {
            override fun read(bytes: ByteArray, off: Int, len: Int): Int = 0
        }
        readBounded(input, 12)
    }

    @Test(expected = CancellationException::class)
    fun aCanceledReadStopsBetweenChunks() {
        val stream = ByteArrayInputStream(ByteArray(200_000))
        readBounded(stream, 200_000) {
            if (stream.available() < 200_000) throw CancellationException()
        }
    }
}
