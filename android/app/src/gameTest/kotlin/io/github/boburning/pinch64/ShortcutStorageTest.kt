// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import io.github.boburning.pinch64.FileGrants.Access
import java.io.File
import java.io.IOException
import java.nio.file.Files
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

/** Run the real game storage JNI methods against a disposable private directory. */
class ShortcutStorageTest {
    @get:Rule val temporary = TemporaryFolder()
    private val path get() = temporary.root.toPath().resolve("game.shortcut")
    private val bytes = byteArrayOf(0x41, 0x42, 0x43)
    private val first = GameFile("content://example/document/1", bytes)
    private val second = GameFile("content://example/document/2", bytes)
    private val access = mutableMapOf<String, Access>()
    private var releases = 0
    private val grants: FileGrants = object : FileGrants {
        override fun persisted(uri: String) = access[uri] ?: Access.None

        override fun takeRead(uri: String) {
            assertEquals(uri, store().current()?.uri)
            access[uri] = Access.ReadOnly
        }

        override fun releaseRead(uri: String) {
            assertEquals(uri, store().current()?.uri)
            releases++
            access.remove(uri)
        }
    }

    @Before
    fun loadLibrary() {
        val library = System.getProperty("pinch64.hostLibrary")
        assumeTrue(library != null)
        System.load(File(library!!).absolutePath)
    }

    private fun store(): FileShortcut = FileShortcut(path, grants)

    @Test
    fun theLegacyRecordSurvivesColdOpenAndForget() {
        val legacy = (
            "LCSOqAyVklXvr+FluDAEON5nu4HYc4v0mO33aboIkZQ=1\n" +
                "tdQEXD9Gb6kf4sxqvnkjKhpXzfEE96JucW4KHieJ33g=\ncontent://example/document/1"
        ).toByteArray()
        assertNull(store().current())
        Files.write(path, legacy)
        assertEquals(first, store().current())
        access[first.uri] = Access.ReadOnly
        assertTrue(store().granted(first))
        store().forget(first)
        assertArrayEquals("No shortcut\n".toByteArray(), Files.readAllBytes(path))
        assertNull(store().current())
        store().remember(first)
        assertArrayEquals(legacy, Files.readAllBytes(path))
        assertTrue(store().granted(first))
    }

    @Test
    fun aUnicodeLocatorRoundTripsAndOversizeCannotPublish() {
        val prefix = "content://local.example_1/document/"
        for (id in listOf("a\uD800b", "a\uDC00b", "a\uD800", "\uDC00\uD800")) {
            assertThrows(IllegalArgumentException::class.java) {
                store().remember(GameFile(prefix + id, bytes))
            }
            assertFalse(Files.exists(path))
        }
        for (id in listOf("a%40b%2Fc", "\uD83C\uDF31%2F\uFFFD?x=1", "日本語%2F🎮")) {
            val unicode = GameFile(prefix + id, bytes)
            store().remember(unicode)
            val cold = store()
            val saved = cold.current()!!
            assertEquals(unicode, saved)
            assertTrue(cold.granted(saved))
            cold.forget(saved)
            assertTrue(access.isEmpty())
        }
        val huge = GameFile("content://example/" + "🎮".repeat(16384), bytes)
        assertThrows(IOException::class.java) { store().remember(huge) }
        assertNull(store().current())
        assertTrue(access.isEmpty())
    }

    @Test
    fun aDamagedRecordCannotSelectADifferentPermission() {
        access[second.uri] = Access.ReadOnly
        store().remember(first)
        val raw = Files.readAllBytes(path)
        assertEquals('1'.code.toByte(), raw.last())
        raw[raw.lastIndex] = '2'.code.toByte()
        Files.write(path, raw)
        assertThrows(IllegalArgumentException::class.java) { store().forget(second) }
        assertThrows(IllegalArgumentException::class.java) { store().current() }
        Files.write(path, raw.copyOf(10))
        assertThrows(IllegalArgumentException::class.java) { store().current() }
        // Valid v1 checksum but a profile-qualified provider. Storage
        // integrity alone cannot authorize release of the other grant.
        Files.write(
            path,
            (
                "FZUlM+0MmNTzeB+g28DVjOv70DHl4T0Fqq5C0xXzukQ=1\n" +
                    "tdQEXD9Gb6kf4sxqvnkjKhpXzfEE96JucW4KHieJ33g=\ncontent://10@example/document/1"
            ).toByteArray(),
        )
        assertThrows(IllegalArgumentException::class.java) { store().current() }
        assertThrows(IllegalArgumentException::class.java) { store().forget(first) }
        Files.write(path, ByteArray(65537))
        assertThrows(IOException::class.java) { store().current() }
        val moved = Files.move(path, path.resolveSibling("other"))
        Files.createSymbolicLink(path, moved)
        assertThrows(IOException::class.java) { store().forget(first) }
        assertEquals(0, releases)
    }
}
