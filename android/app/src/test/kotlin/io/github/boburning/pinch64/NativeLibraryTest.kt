// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.BeforeClass
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File
import java.io.IOException

/**
 * The real JNI library on the host JVM: the host build of
 * `libpinch64_android.so` (`cargo build -p pinch64-android`), named by the
 * `pinch64.hostLibrary` Gradle property. Without it these tests are skipped
 * and reported as skipped. This exercises the native methods, argument
 * marshalling and handle release; it is not an Android run.
 */
class NativeLibraryTest {
    @get:Rule val temporary = TemporaryFolder()

    companion object {
        private val library: String? = System.getProperty("pinch64.hostLibrary")

        @BeforeClass @JvmStatic
        fun loadLibrary() {
            if (library != null) System.load(File(library).absolutePath)
        }

        /** Samples 1 and 2 of cases/m1-input-video-audio/README.md. */
        val SAMPLE_1 = Controller(0x8800, 32, -16)
        val SAMPLE_2 = Controller(0x4021, 0, 127)

        /** The README framebuffer as opaque ARGB_8888, with the given top-left colour. */
        fun readme(topLeft: Int) = IntArray(320 * 240) { index ->
            val (y, x) = index / 320 to index % 320
            when {
                y < 120 && x < 160 -> topLeft
                y < 120 -> 0xFFFF0000.toInt()
                x < 160 -> 0xFF00FF00.toInt()
                else -> 0xFF0000FF.toInt()
            }
        }
    }

    private fun program(): ByteArray {
        assumeTrue("pinch64.hostLibrary is not set", library != null)
        return File(System.getProperty("pinch64.program")!!).readBytes()
    }

    @Test
    fun aRefusedCheckpointRetainsTheOriginalAndRetryPublishesACompleteState() {
        val session = NativeSession.load(program())
        try {
            val base = File(temporary.root, "m1.state")
            val store = AppStateStore(base)
            session.runField(SAMPLE_1)
            val original = session.saveState()
            assertEquals(StateWrite.Confirmed, store.write(original))
            assertArrayEquals(original, base.readBytes())
            session.runField(SAMPLE_2)
            val next = session.saveState()
            assertFalse(next.contentEquals(original))
            // Block staging in the actual shared writer before it can publish.
            val blocked = temporary.newFolder("m1.state.partial")
            assertThrows(IOException::class.java) { store.write(next) }
            assertArrayEquals(original, base.readBytes())
            assertTrue(blocked.delete())
            assertEquals(StateWrite.Confirmed, store.write(next))
            assertArrayEquals(next, store.read())
            session.restoreState(store.read()!!)
            assertArrayEquals(next, session.saveState())
        } finally {
            session.release()
        }
    }

    @Test
    fun theFixturePresentsItsReadmePictures() {
        val session = NativeSession.load(program())
        try {
            val pixels = IntArray(320 * 240)
            assertEquals(FieldResult.Frame(320, 240), session.runField(SAMPLE_1))
            assertTrue(session.copyFrame(pixels))
            assertArrayEquals(readme(0xFF8C0000.toInt()), pixels)
            assertEquals(FieldResult.Frame(320, 240), session.runField(SAMPLE_2))
            assertTrue(session.copyFrame(pixels))
            assertArrayEquals(readme(0xFF420084.toInt()), pixels)
            assertFalse(session.copyFrame(IntArray(10)))
            assertEquals("", session.videoError())
        } finally {
            session.release()
        }
    }

    @Test
    fun aRestoredStateContinuesWithTheSameTrace() {
        val session = NativeSession.load(program())
        try {
            session.runField(SAMPLE_1)
            val saved = session.saveState()
            fun run() = (1L..5L).map { field -> session.runField(SAMPLE_2); session.traceLine(field) }
            val first = run()
            session.restoreState(saved)
            assertEquals(first, run())
        } finally {
            session.release()
        }
    }

    @Test
    fun rejectionsThrowAndLeaveTheSessionUsable() {
        val program = program()
        val failure = runCatching { NativeSession.load(ByteArray(3)) }.exceptionOrNull()
        assertTrue(failure is IllegalArgumentException)
        val session = NativeSession.load(program)
        try {
            session.runField(SAMPLE_1)
            val before = session.saveState()
            assertTrue(runCatching { session.restoreState(byteArrayOf(1, 2)) }.exceptionOrNull() is IllegalArgumentException)
            assertTrue(runCatching { session.runField(Controller(0x10000, 0, 0)) }.exceptionOrNull() is IllegalArgumentException)
            assertArrayEquals(before, session.saveState())
        } finally {
            session.release()
        }
        // Released: the wrapper refuses further use instead of passing a dead handle.
        assertTrue(runCatching { session.saveState() }.exceptionOrNull() is IllegalStateException)
        // The library itself refuses the null handle.
        for (call in listOf<() -> Unit>(
            { Native.runField(0, 0, 0, 0) },
            { Native.saveState(0) },
            { Native.reset(0) },
            { Native.videoError(0) },
        )) {
            assertTrue(runCatching(call).exceptionOrNull() is IllegalArgumentException)
        }
    }
}
