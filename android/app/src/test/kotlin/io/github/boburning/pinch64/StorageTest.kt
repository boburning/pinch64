// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.ByteArrayInputStream
import java.io.File
import java.io.IOException
import java.nio.file.Files
import java.util.concurrent.CancellationException

class StorageTest {
    @get:Rule val temporary = TemporaryFolder()

    @Test
    fun aLegacyBackupWinsOverAnInterruptedBaseAndNewIsNeverPromoted() {
        val base = File(temporary.root, "m1.state")
        val staged = temporary.newFile("m1.state.new").apply { writeBytes(byteArrayOf(9)) }
        val store = AppStateStore(base)
        assertNull(store.read())
        base.writeBytes(byteArrayOf(2))
        assertArrayEquals(byteArrayOf(2), store.read())
        val backup = temporary.newFile("m1.state.bak").apply { writeBytes(byteArrayOf(1)) }
        assertArrayEquals(byteArrayOf(1), store.read())
        assertArrayEquals(byteArrayOf(1), base.readBytes())
        assertFalse(backup.exists())
        assertArrayEquals(byteArrayOf(9), staged.readBytes())
    }

    @Test
    fun anUncertainBackupBlocksReadingAndWritingTheBase() {
        val base = temporary.newFile("m1.state").apply { writeBytes(byteArrayOf(1)) }
        val backup = temporary.newFolder("m1.state.bak")
        val store = AppStateStore(base)
        assertThrows(IOException::class.java) { store.read() }
        assertThrows(IOException::class.java) { store.write(byteArrayOf(2)) }
        assertTrue(backup.isDirectory)
        assertArrayEquals(byteArrayOf(1), base.readBytes())
    }

    @Test
    fun anAliasedBackupCannotRollBackTheNextSave() {
        val base = temporary.newFile("m1.state").apply { writeBytes(byteArrayOf(1)) }
        val backup = base.toPath().resolveSibling("m1.state.bak")
        Files.createLink(backup, base.toPath())
        val store = AppStateStore(base)
        assertThrows(IOException::class.java) { store.read() }
        assertThrows(IOException::class.java) { store.write(byteArrayOf(2)) }
        assertTrue(Files.isSameFile(backup, base.toPath()))
        assertArrayEquals(byteArrayOf(1), base.readBytes())
    }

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
