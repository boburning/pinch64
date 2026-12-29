// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class DocumentChoiceTest {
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
