// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import java.io.IOException
import java.io.InterruptedIOException
import java.io.PipedInputStream
import java.io.PipedOutputStream
import java.util.concurrent.CancellationException
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class DocumentChoiceTest {
    @Test(timeout = 2_000)
    fun aProviderPipeWithAnIdleWriterIsRejectedBeforeReadingAndRetryWorks() {
        PipedInputStream().use { reader ->
            PipedOutputStream(reader).use {
                val pipe = CartridgeExtent(false, 1, 0, -1)
                val result = pipe.read(64, {}, { true }) { buffer, count, _ ->
                    reader.read(buffer, 0, count)
                }
                assertNull(result.bytes)
                assertTrue(result.message.contains("local file"))
            }
        }
        val result = CartridgeExtent(true, 1, 0, -1).read(64, {}, { true }) { bytes, _, offset ->
            bytes[0] = 42
            if (offset == 0L) 1 else 0
        }
        assertArrayEquals(byteArrayOf(42), result.bytes)
    }

    @Test
    fun onlyTheDeclaredSliceIsReadEvenWithShortTransfers() {
        val calls = mutableListOf<Pair<Long, Int>>()
        // A large surrounding file, a four-byte asset and no access beyond it.
        val start = 1L shl 34
        val asset = CartridgeExtent(true, start + 200, start, 4)
        val result = asset.read(4, {}, { true }) { bytes, count, offset ->
            calls.add(offset to count)
            when (offset) {
                start -> {
                    bytes[0] = 1
                    1
                }
                start + 1 -> {
                    byteArrayOf(2, 3, 4).copyInto(bytes)
                    3
                }
                else -> error("read outside the selected slice")
            }
        }
        assertArrayEquals(byteArrayOf(1, 2, 3, 4), result.bytes)
        assertEquals(listOf(start to 4, start + 1 to 3), calls)
    }

    @Test
    fun aRangeOutsideTheFileOrOverBudgetNeverReads() {
        for (extent in listOf(
            CartridgeExtent(true, 8, 0, 9),
            CartridgeExtent(true, 8, -1, 4),
            CartridgeExtent(true, 8, 1, -1),
            CartridgeExtent(true, 8, 0, -2),
            CartridgeExtent(true, -1, 0, -1),
            CartridgeExtent(true, Long.MAX_VALUE, Long.MAX_VALUE - 2, 4),
            CartridgeExtent(true, Long.MAX_VALUE, 0, -1),
            CartridgeExtent(true, 9, 0, -1),
        )) {
            assertNull(extent.read(8, {}, { true }) { _, _, _ -> error("unexpected read") }.bytes)
        }
    }

    @Test
    fun aShortOrChangedGameNeverReturnsItsPrefix() {
        val extent = CartridgeExtent(true, 8, 0, -1)
        val original = byteArrayOf(0x80.toByte(), 0x37, 0x12, 0x40, 1, 2, 3, 4)
        fun read(source: ByteArray, sameMetadata: Boolean) =
            extent.read(8, {}, { sameMetadata }) { bytes, count, offset ->
                val begin = offset.toInt()
                val end = minOf(begin + count, source.size)
                source.copyInto(bytes, 0, begin, end)
                end - begin
            }
        for (result in listOf(
            read(original.copyOf(4), true), read(original.copyOf(9), true), read(original, false),
        )) {
            assertNull(result.bytes)
            assertTrue(result.message.contains("Choose"))
        }
        assertArrayEquals(original, read(original, true).bytes)
    }

    @Test
    fun aLostGrantOrInterruptedProviderCannotPublishButRetryWorks() {
        val document = Selection(byteArrayOf(42), "")
        var granted = false
        val missing = readSelection({ granted }) { throw AssertionError("opened without permission") }
        assertNull(missing.bytes)
        assertTrue(missing.message.contains("access"))
        granted = true
        val revoked = readSelection({ granted }) {
            granted = false
            document
        }
        assertNull(revoked.bytes)
        assertTrue(revoked.message.contains("access"))
        granted = true
        for (failure in listOf(
            SecurityException("private"), InterruptedIOException("private"),
            IOException("private"), IllegalArgumentException("private"),
        )) {
            val refused = readSelection({ granted }) { throw failure }
            assertNull(refused.bytes)
            assertFalse(refused.message.contains("private"))
        }
        assertSame(document, readSelection({ granted }) { document })
    }

    @Test
    fun cancellationAfterAChunkCannotPublishOrReadAnotherChunk() {
        for (size in listOf(4L, 200_000L)) {
            var reads = 0
            val extent = CartridgeExtent(true, size, 0, -1)
            assertThrows(CancellationException::class.java) {
                readSelection({ true }) {
                    extent.read(200_000, { if (reads != 0) throw CancellationException() }, { true }) { _, count, _ ->
                        assertTrue(count in 1..65_536)
                        reads++
                        count
                    }
                }
            }
            assertEquals(1, reads)
        }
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
    fun onlyTheWorkerClosingAPlayedGameCanOfferItsFile() {
        val choices = DocumentChoice()
        val bytes = byteArrayOf(1, 2, 3)
        val file = GameFile("content://example/document/1", bytes)
        val other = GameFile("content://example/document/2", bytes)
        fun choose(): Int {
            val request = choices.begin()!!
            assertTrue(choices.accept(request))
            choices.finish(request, Selection(bytes, ""), file)
            return request
        }
        val stale = choose()
        choices.gameClosed(true) // No game has consumed this choice.
        assertNull(choices.lastPlayed())
        choices.take()
        assertNull(choices.lastPlayed()) // The worker rejects this load.
        choose()
        choices.take()
        choices.gameClosed(false) // Never reached a field or halted.
        assertNull(choices.lastPlayed())
        choose()
        choices.finish(stale, Selection(bytes, ""), other)
        choices.take()
        choices.gameClosed(true)
        assertEquals(file, choices.lastPlayed())
        choices.forget(other)
        assertEquals(file, choices.lastPlayed())
        choices.forget(file)
        assertNull(choices.lastPlayed())
        choose()
        choices.take()
        choices.gameClosed(true)
        val temporary = choices.begin()!!
        choices.finish(temporary, Selection(bytes, ""))
        choices.take()
        choices.gameClosed(true)
        assertNull(choices.lastPlayed())
        choose()
        choices.take()
        choices.close()
        choices.gameClosed(true)
        assertNull(choices.lastPlayed())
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
