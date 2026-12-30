// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import android.media.AudioManager
import android.media.AudioTrack
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class AudioStreamTest {
    private class Player {
        val calls = mutableListOf<String>()
        val focus = AudioFocus<Any>(
            request = { calls.add("grant") },
            abandon = { calls.add("abandon") },
        )
        var foreground = true
        var result: Int? = null
        var opening: () -> Unit = {}
        var failPlay = false
        var failRelease = false
        private var serial = 0

        val stream = AudioStream(focus, { foreground }) {
            val id = ++serial
            calls.add("open $id")
            opening()
            object : AudioStream.Track {
                override fun play() {
                    calls.add("play $id")
                    check(!failPlay)
                }

                override fun pauseAndFlush() {
                    calls.add("pause $id")
                }

                override fun release() {
                    calls.add("release $id")
                    check(!failRelease)
                }

                override fun write(samples: ShortArray): Int {
                    calls.add("write $id ${samples.first()}")
                    return result ?: samples.size
                }

                override fun report(queued: Long, dropped: Long) {
                    calls.add("frames $id $queued $dropped")
                }
            }
        }

        fun write(first: Short, returns: Int? = null): Int {
            result = returns
            return stream.write(shortArrayOf(first, 2, 3, 4, 5, 6), 10L)
        }
    }

    @Test
    fun aDeadTrackIsReplacedWithoutReplayingOrCountingTheFailedBuffer() = with(Player()) {
        val request = Any()
        assertTrue(stream.start(request))
        assertEquals(4, write(1, 4))
        assertEquals(0, write(7, AudioTrack.ERROR_DEAD_OBJECT))
        assertSame(request, focus.current)
        assertEquals(6, write(9))
        assertEquals(
            listOf(
                "grant", "open 1", "play 1", "write 1 1", "frames 1 2 1",
                "write 1 7", "release 1", "open 2", "play 2",
                "write 2 9", "frames 2 3 3",
            ),
            calls,
        )
        stream.stop()
        assertEquals(listOf("frames 2 3 3", "pause 2", "release 2", "abandon"), calls.takeLast(4))
        val stopped = calls.toList()
        stream.stop()
        assertEquals(stopped, calls)
    }

    @Test
    fun onlyANewActivationCanReplaceAnotherTrack() = with(Player()) {
        val request = Any()
        assertTrue(stream.start(request))
        val dead = AudioTrack.ERROR_DEAD_OBJECT
        assertEquals(0, write(1, dead))
        stream.changeFocus(request, AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK)
        assertEquals(0, write(2, dead))
        stream.changeFocus(request, AudioManager.AUDIOFOCUS_GAIN)
        assertEquals(dead, write(3, dead))
        stream.stop()
        assertNull(focus.current)
        assertTrue(stream.start(Any()))
        stream.changeFocus(request, AudioManager.AUDIOFOCUS_LOSS)
        assertEquals(0, write(4, dead))
        assertEquals(6, write(5))
        val writes = calls.filter { it.startsWith("write") }
        assertEquals(listOf("write 1 1", "write 2 3", "write 3 4", "write 4 5"), writes)
        assertEquals(2, calls.count { it == "play 2" })
        assertEquals(2, calls.count { it == "grant" })
    }

    @Test
    fun failureToOpenOrStartAReplacementLeavesNoTrackOrFocus() {
        for (play in listOf(false, true)) with(Player()) {
            assertTrue(stream.start(Any()))
            assertEquals(4, write(7, 4))
            failPlay = play
            if (!play) opening = { error("service unavailable") }
            val dead = AudioTrack.ERROR_DEAD_OBJECT
            assertEquals(dead, write(1, dead))
            assertNull(focus.current)
            assertEquals(AudioTrack.ERROR_INVALID_OPERATION, write(2))
            stream.stop()
            assertEquals(1, calls.count { it == "release 1" })
            assertEquals(if (play) 1 else 0, calls.count { it == "release 2" })
            if (play) assertTrue("frames 2 0 0" in calls)
            assertEquals(1, calls.count { it == "abandon" })
        }
    }

    @Test
    fun pauseDuringConstructionDiscardsTheNewTrackBeforePlay() = with(Player()) {
        val request = Any()
        assertTrue(stream.start(request))
        assertEquals(4, write(7, 4))
        opening = { foreground = false }
        val dead = AudioTrack.ERROR_DEAD_OBJECT
        assertEquals(dead, write(1, dead))
        assertNull(focus.current)
        stream.changeFocus(request, AudioManager.AUDIOFOCUS_GAIN)
        assertTrue("open 2" in calls && "release 2" in calls)
        assertFalse("play 2" in calls)
        assertTrue("frames 2 0 0" in calls)
        assertFalse(stream.start(Any()))
        assertEquals(1, calls.count { it == "grant" })
    }

    @Test
    fun failedReleaseCannotCreateAnOverlappingTrack() = with(Player()) {
        assertTrue(stream.start(Any()))
        failRelease = true
        val dead = AudioTrack.ERROR_DEAD_OBJECT
        assertEquals(dead, write(1, dead))
        assertNull(focus.current)
        assertEquals(listOf("grant", "open 1", "play 1", "write 1 1", "release 1", "abandon"), calls)
    }

    @Test
    fun pauseSuppressesPendingGainAndWritesBeforeStopGetsTheLock() = with(Player()) {
        val request = Any()
        assertTrue(stream.start(request))
        foreground = false
        assertEquals(0, write(1, AudioTrack.ERROR_DEAD_OBJECT))
        stream.changeFocus(request, AudioManager.AUDIOFOCUS_LOSS_TRANSIENT)
        stream.changeFocus(request, AudioManager.AUDIOFOCUS_GAIN)
        assertEquals(0, write(2))
        stream.stop()
        assertFalse(calls.any { it.startsWith("write") })
        assertEquals(1, calls.count { it == "play 1" })
        assertNull(focus.current)
    }

    @Test
    fun otherErrorsAndPermanentFocusLossDoNotReopen() = with(Player()) {
        val request = Any()
        assertTrue(stream.start(request))
        assertEquals(AudioTrack.ERROR_BAD_VALUE, write(1, AudioTrack.ERROR_BAD_VALUE))
        stream.changeFocus(request, AudioManager.AUDIOFOCUS_LOSS)
        stream.changeFocus(request, AudioManager.AUDIOFOCUS_GAIN)
        assertEquals(AudioTrack.ERROR_INVALID_OPERATION, write(2, AudioTrack.ERROR_DEAD_OBJECT))
        assertNull(focus.current)
        assertEquals(1, calls.count { it.startsWith("open") })
        assertEquals(1, calls.count { it.startsWith("write") })
    }
}
