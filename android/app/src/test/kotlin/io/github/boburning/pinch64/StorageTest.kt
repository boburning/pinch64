// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertNull
import org.junit.Test
import java.io.ByteArrayInputStream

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
}
