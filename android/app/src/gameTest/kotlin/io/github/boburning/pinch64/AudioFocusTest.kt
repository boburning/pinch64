// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class AudioFocusTest {
    @Test
    fun everyFailedRequestReleasesItsListenerAndAGrantLastsUntilStop() {
        val registered = mutableSetOf<Any>()
        val granted = Any()
        val failure = Any()
        val focus = AudioFocus<Any>(
            request = {
                assertTrue(registered.add(it))
                if (it === failure) throw IllegalStateException()
                it === granted
            },
            abandon = { assertTrue(registered.remove(it)) },
        )
        repeat(3) {
            assertFalse(focus.acquire(Any()))
            assertNull(focus.current)
            assertTrue(registered.isEmpty())
        }
        assertThrows(IllegalStateException::class.java) { focus.acquire(failure) }
        assertNull(focus.current)
        assertTrue(registered.isEmpty())
        assertTrue(focus.acquire(granted))
        assertSame(granted, focus.current)
        assertSame(granted, registered.single())
        focus.release()
        focus.release()
        assertTrue(registered.isEmpty())
    }
}
