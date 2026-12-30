// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import io.github.boburning.pinch64.FileGrants.Access
import java.io.IOException
import java.util.concurrent.CancellationException
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class FileShortcutTest {
    private var visible: GameFile? = null
    private val bytes = byteArrayOf(0x41, 0x42, 0x43)
    private val first = GameFile("content://example/document/1", bytes)
    private val second = GameFile("content://example/document/2", bytes)
    private var takes = 0
    private var releases = 0
    private val access = mutableMapOf<String, Access>()
    private var failAfterTake = false
    private var refuseRelease = false
    private val grants: FileGrants = object : FileGrants {
        override fun persisted(uri: String) = access[uri] ?: Access.None

        override fun takeRead(uri: String) {
            // The record must already be visible to a fresh reader.
            assertEquals(uri, store().current()?.uri)
            takes++
            access[uri] = Access.ReadOnly
            if (failAfterTake) throw SecurityException()
        }

        override fun releaseRead(uri: String) {
            assertEquals(uri, store().current()?.uri)
            releases++
            if (!refuseRelease) access.remove(uri)
        }
    }

    private fun store() = FileShortcut(grants, { visible }) {
        visible = it
        true
    }

    @Test
    fun forgetRevokesEligibilityBeforeClearingTheShortcut() {
        store().remember(first)
        var forgotten: GameFile? = null
        val shortcut = FileShortcut(grants, { visible }) {
            assertNull(it)
            assertEquals(first, forgotten)
            visible = it
            true
        }
        shortcut.forget(first, onForgotten = {
            assertEquals(Access.None, grants.persisted(it.uri))
            forgotten = it
        })
        assertNull(store().current())
    }

    @Test
    fun coldReopenRequiresTheSameBytesAndThePersistedGrant() {
        store().remember(first)
        val cold = store()
        val saved = cold.current()!!
        assertEquals(first, saved)
        assertTrue(cold.granted(saved))
        val good = Selection(bytes, "")
        assertSame(good, saved.check(good))
        assertNull(saved.check(Selection(byteArrayOf(0x41, 0x42, 0x44), "")).bytes)
        val refused = Selection(null, "Unavailable")
        assertSame(refused, saved.check(refused))
        // A still-open descriptor or a fresh temporary grant cannot
        // substitute for the shortcut's grant after revocation.
        val lost = readSelection({ cold.granted(saved) }) {
            access.clear()
            good
        }
        assertNull(lost.bytes)
        assertFalse(cold.granted(saved))
        cold.forget(saved)
        assertNull(store().current())
        assertEquals(0, releases)
    }

    @Test
    fun aProfileOrEncodedAuthorityCannotLeaveAnUntrackedGrant() {
        // Android removes the user ID and rebuilds the decoded authority.
        // A subsequent inventory would only list the plain provider name.
        for (authority in listOf("10@example", "10%40example", "%65xample", "")) {
            assertThrows(IllegalArgumentException::class.java) {
                store().remember(GameFile("content://$authority/document/1", bytes))
            }
            assertEquals(0, takes)
            assertNull(store().current())
        }
        // Escapes, supplementary characters and literal replacement
        // characters in the document ID must survive a cold read and Forget.
        for (id in listOf("a%40b%2Fc", "\uD83C\uDF31%2F\uFFFD?x=1")) {
            val uri = "content://local.example_1/document/$id"
            val ok = GameFile(uri, bytes)
            store().remember(ok)
            val cold = store()
            val saved = cold.current()!!
            assertEquals(uri, saved.uri)
            assertTrue(cold.granted(ok))
            cold.forget(saved)
            assertTrue(access.isEmpty())
        }
        assertEquals(2, takes)
        assertEquals(2, releases)
    }

    @Test
    fun aLossyUriCannotOwnAnUnmatchedGrant() {
        // On the JVM, encoding an unpaired surrogate can turn the
        // selected URI into one for which we already have permission.
        val prefix = "content://example/document/"
        val existing = prefix + "a?b"
        access[existing] = Access.ReadOnly
        for (id in listOf("a\uD800b", "a\uDC00b", "a\uD800", "\uDC00\uD800")) {
            val uri = prefix + id
            assertThrows(IllegalArgumentException::class.java) {
                store().remember(GameFile(uri, bytes))
            }
            assertFalse(GameFile.supported(uri))
            assertNull(store().current())
            assertEquals(0, takes)
            assertEquals(0, releases)
            assertEquals(mapOf(existing to Access.ReadOnly), access)
        }
    }

    @Test
    fun neverAdoptAnExistingPermissionOrReplaceAnotherShortcut() {
        for (mode in listOf(Access.ReadOnly, Access.Other)) {
            access[first.uri] = mode
            assertThrows(IllegalStateException::class.java) { store().remember(first) }
            assertNull(store().current())
            assertEquals(mode, access[first.uri])
        }
        assertEquals(0, takes)
        access.clear()
        store().remember(first)
        val original = visible
        assertThrows(IllegalStateException::class.java) { store().remember(second) }
        assertSame(original, visible)
        assertEquals(1, takes)
        access[first.uri] = Access.Other
        assertFalse(store().granted(first))
        assertThrows(IOException::class.java) { store().forget(first) }
        assertEquals(0, releases)
    }

    @Test
    fun interruptedWritesNeverTakeAccessWithoutAConfirmedOwner() {
        val refused = FileShortcut(grants, { visible }) { throw IOException() }
        assertThrows(IOException::class.java) { refused.remember(first) }
        assertEquals(0, takes)
        assertNull(store().current())
        val uncertain = FileShortcut(grants, { visible }) {
            visible = it
            false
        }
        assertThrows(IOException::class.java) { uncertain.remember(first) }
        assertEquals(0, takes)
        assertFalse(store().granted(first))
        store().forget(first)
        assertEquals(0, releases)

        failAfterTake = true
        assertThrows(SecurityException::class.java) { store().remember(first) }
        assertTrue(store().granted(first))
        store().forget(first)
        assertEquals(1, releases)
        assertTrue(access.isEmpty())
    }

    @Test
    fun destructionBeforeThePermissionCallCannotTakeOrReleaseIt() {
        for (whenCanceled in 1..2) {
            var calls = 0
            assertThrows(CancellationException::class.java) {
                store().remember(first) {
                    if (++calls == whenCanceled) throw CancellationException()
                }
            }
            assertEquals(0, takes)
            if (whenCanceled == 1) assertNull(store().current()) else store().forget(first)
        }
        store().remember(first)
        assertThrows(CancellationException::class.java) {
            store().forget(first) { throw CancellationException() }
        }
        assertTrue(store().granted(first))
        assertEquals(0, releases)
    }

    @Test
    fun forgetVerifiesReleaseBeforeClearingAndCanBeRetried() {
        access[second.uri] = Access.ReadOnly
        store().remember(first)
        refuseRelease = true
        assertThrows(IllegalStateException::class.java) { store().forget(first) }
        assertTrue(store().granted(first))
        refuseRelease = false
        val failed = FileShortcut(grants, { visible }) {
            assertFalse(access.containsKey(first.uri))
            throw IOException()
        }
        assertThrows(IOException::class.java) { failed.forget(first) }
        assertFalse(store().granted(first))
        store().forget(first)
        assertNull(store().current())
        assertEquals(2, releases)
        assertEquals(mapOf(second.uri to Access.ReadOnly), access)
    }

    @Test
    fun aStaleConfirmationCannotRemoveTheNewShortcut() {
        store().remember(first)
        val old = store().current()!!
        store().forget(first)
        store().remember(second)
        assertFalse(store().granted(old))
        assertThrows(IllegalStateException::class.java) { store().forget(old) }
        assertEquals(1, releases)
        assertTrue(store().granted(second))
    }

    @Test
    fun aFailedReadBlocksBothPermissionChanges() {
        val unavailable = FileShortcut(grants, { throw IOException() }) { error("must not write") }
        assertThrows(IOException::class.java) { unavailable.remember(first) }
        access[first.uri] = Access.ReadOnly
        assertThrows(IOException::class.java) { unavailable.forget(first) }
        assertEquals(0, takes)
        assertEquals(0, releases)
        assertEquals(Access.ReadOnly, access[first.uri])
    }
}
