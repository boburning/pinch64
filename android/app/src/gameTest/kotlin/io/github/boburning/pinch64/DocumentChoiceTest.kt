// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import java.io.ByteArrayInputStream
import java.io.PipedInputStream
import java.io.PipedOutputStream
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class DocumentChoiceTest {
    @Test(timeout = 2_000)
    fun aProviderPipeWithAnIdleWriterIsRejectedBeforeReadingAndRetryWorks() {
        PipedInputStream().use { reader ->
            PipedOutputStream(reader).use {
                val result = readCartridge(false, 64, { reader }) {}
                assertNull(result.bytes)
                assertTrue(result.message.contains("local file"))
            }
        }
        val bytes = byteArrayOf(42)
        val result = readCartridge(true, 64, { ByteArrayInputStream(bytes) }) {}
        assertArrayEquals(bytes, result.bytes)
    }

    @Test
    fun rejectedLaunchAndObsoleteResultsCannotReplaceTheNextDocument() {
        val choices = DocumentChoice()
        val first = choices.begin()!!
        val failed = Selection(null, "No picker")
        choices.finish(first, failed)
        assertNull(choices.begin())
        assertSame(failed, choices.take())
        assertNull(choices.take())

        val second = choices.begin()!!
        assertFalse(choices.accept(first))
        assertTrue(choices.accept(second))
        assertFalse(choices.accept(second))
        choices.finish(first, failed)
        assertNull(choices.take())
        val ok = Selection(byteArrayOf(42), "")
        choices.finish(second, ok)
        choices.finish(second, failed)
        assertSame(ok, choices.take())
    }

    @Test
    fun destroyedActivityCannotPublishAReadOrKeepAnUnreadResult() {
        for (alreadyRead in listOf(true, false)) {
            val choices = DocumentChoice()
            val request = choices.begin()!!
            assertTrue(choices.accept(request))
            val document = Selection(byteArrayOf(1), "")
            if (alreadyRead) choices.finish(request, document)
            choices.close()
            choices.finish(request, document)
            assertNull(choices.take())
            assertNull(choices.begin())
        }
    }
}
