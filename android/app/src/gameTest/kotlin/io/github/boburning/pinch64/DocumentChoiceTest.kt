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
    private fun DocumentChoice.consume(file: GameFile) {
        val request = launch()
        assertTrue(accept(request))
        val selection = Selection(byteArrayOf(42), "")
        finish(request, selection, file)
        assertSame(selection, take())
    }

    @Test
    fun aClosingWorkerDecidesWhichFileTheReplacementCanRemember() {
        val first = GameFile("content://test/a", byteArrayOf(42))
        val second = GameFile("content://test/b", byteArrayOf(42))
        for (eligible in listOf(true, false)) {
            val old = foregroundChoices()
            old.consume(first)
            old.gameClosed(true)
            old.consume(second)
            assertEquals(first, old.lastPlayed())
            old.stopPicker()
            assertNull(old.begin())
            old.gameClosed(eligible)
            val fresh = old.replacement()
            fresh.setForeground(true)
            checkNotNull(fresh.begin())
            assertEquals(if (eligible) second else null, fresh.lastPlayed())
        }
    }

    @Test
    fun forgetCompletingAfterReplacementCannotOfferTheRemovedFile() {
        val old = foregroundChoices()
        val file = GameFile("content://test/a", byteArrayOf(42))
        old.consume(file)
        old.gameClosed(true)
        val fresh = old.replacement()
        assertEquals(file, fresh.lastPlayed())
        old.forget(file.copy())
        assertNull(fresh.lastPlayed())

        val other = GameFile("content://test/b", byteArrayOf(42))
        fresh.setForeground(true)
        fresh.consume(other)
        fresh.gameClosed(true)
        old.forget(file)
        assertEquals(other, fresh.lastPlayed())
    }

    @Test
    fun lateForgetPreservesANewerCleanEndOfTheSameDocument() {
        val file = GameFile("content://test/game", byteArrayOf(42))
        for (playedHere in listOf(true, false)) {
            val old = foregroundChoices()
            if (playedHere) {
                old.consume(file)
                old.gameClosed(true)
            }
            val request = checkNotNull(old.begin())
            assertTrue(old.dispatch(request, ready = true, shortcut = true))

            // Forget passed its cancellation check. While Android releases
            // the grant, the successor uses the ordinary picker independently.
            val fresh = old.replacement().apply { setForeground(true) }
            val selectedAgain = file.copy()
            fresh.consume(selectedAgain)
            fresh.gameClosed(true)
            old.forget(file.copy())
            assertSame(selectedAgain, fresh.lastPlayed())
        }
    }

    @Test
    fun replacementRejectsThePreviousPickerEvenDuringAnotherOpen() {
        val old = DocumentChoice()
        old.setForeground(true)
        val first = checkNotNull(old.begin())
        assertTrue(old.dispatch(first, true, false))
        val fresh = old.replacement()
        fresh.setForeground(true)
        val next = checkNotNull(fresh.begin())
        assertTrue(fresh.dispatch(next, true, false))
        assertFalse(old.accept(first))
        assertFalse(fresh.accept(first))
        old.finish(first, Selection(byteArrayOf(1), ""))
        assertNull(old.take())
        assertNull(fresh.take())
        assertTrue(fresh.accept(next))
        fresh.finish(next, Selection(byteArrayOf(2), ""))
        assertArrayEquals(byteArrayOf(2), fresh.take()?.bytes)
    }

    @Test
    fun replacementCarriesOnlyConsumedFilesForACleanEnd() {
        val selected = Selection(byteArrayOf(1), "")
        val file = GameFile("content://test/game", checkNotNull(selected.bytes))
        fun ready() = DocumentChoice().apply {
            setForeground(true)
            val first = checkNotNull(begin())
            assertTrue(dispatch(first, true, false))
            assertTrue(accept(first))
            finish(first, selected, file)
        }
        val unconsumed = ready()
        val after = unconsumed.replacement()
        assertNull(unconsumed.take())
        assertNull(after.take())
        after.gameClosed(true)
        assertNull(after.lastPlayed())

        val old = ready()
        assertSame(selected, old.take())
        val playing = old.replacement()
        assertNull(playing.lastPlayed())
        old.gameClosed(true)
        assertNull(old.lastPlayed())
        playing.gameClosed(true)
        assertEquals(file, playing.replacement().lastPlayed())

        val stopped = ready()
        assertSame(selected, stopped.take())
        val failed = stopped.replacement()
        failed.gameClosed(false)
        assertNull(failed.lastPlayed())
    }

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
    fun aResultBeforeThePickerLaunchesCannotStartARead() {
        val choices = foregroundChoices()
        val request = choices.begin()!!
        assertFalse(choices.accept(request))
        assertNull(choices.take())
        assertNull(choices.begin())
        assertTrue(choices.dispatch(request, ready = true, shortcut = false))
        assertTrue(choices.accept(request))
    }

    @Test
    fun anInterruptedLaunchStaysCanceledAcrossReturnAndRetry() {
        for (shortcut in listOf(false, true)) {
            val choices = foregroundChoices()
            val first = choices.begin()!!
            choices.setForeground(false)
            choices.setForeground(true)
            assertFalse(choices.dispatch(first, ready = true, shortcut = shortcut))
            assertFalse(choices.accept(first))
            val canceled = choices.take()!!
            assertNull(canceled.bytes)
            assertEquals("Open canceled.", canceled.message)
            assertNull(choices.take())

            val retry = choices.begin()!!
            assertFalse(choices.dispatch(first, ready = false, shortcut = shortcut))
            assertTrue(choices.dispatch(retry, ready = true, shortcut = shortcut))
            assertFalse(choices.dispatch(retry, ready = true, shortcut = shortcut))
            choices.setForeground(false) // The picker or shortcut dialog takes focus.
            assertEquals(!shortcut, choices.accept(retry))
            choices.setForeground(true)
            val ok = Selection(byteArrayOf(42), "")
            choices.finish(retry, ok)
            assertSame(ok, choices.take())
        }
    }

    @Test
    fun aBackgroundClickOrAnUnavailableWindowCannotLaunch() {
        val choices = DocumentChoice()
        val background = choices.begin()!!
        choices.setForeground(true)
        assertFalse(choices.dispatch(background, ready = true, shortcut = false))
        assertEquals("Open canceled.", choices.take()!!.message)

        val queued = choices.begin()!!
        assertFalse(choices.dispatch(queued, ready = false, shortcut = false))
        assertFalse(choices.dispatch(queued, ready = true, shortcut = false))
        assertEquals("Open canceled.", choices.take()!!.message)

        val last = choices.begin()!!
        choices.close()
        assertFalse(choices.dispatch(last, ready = true, shortcut = false))
        assertNull(choices.take())
    }

    private fun foregroundChoices() = DocumentChoice().apply { setForeground(true) }

    private fun DocumentChoice.launch(): Int {
        val request = begin()!!
        assertTrue(dispatch(request, ready = true, shortcut = false))
        return request
    }

    @Test
    fun rejectedLaunchAndObsoleteResultsCannotReplaceTheNextDocument() {
        val choices = foregroundChoices()
        val first = choices.launch()
        val failed = Selection(null, "No picker")
        choices.finish(first, failed)
        assertNull(choices.begin())
        assertSame(failed, choices.take())
        assertNull(choices.take())

        val second = choices.launch()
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
        val choices = foregroundChoices()
        val bytes = byteArrayOf(1, 2, 3)
        val file = GameFile("content://example/document/1", bytes)
        val other = GameFile("content://example/document/2", bytes)
        fun choose(): Int {
            val request = choices.launch()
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
        val temporary = choices.launch()
        assertTrue(choices.accept(temporary))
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
            val choices = foregroundChoices()
            val request = choices.launch()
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
