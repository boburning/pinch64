// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import android.media.AudioManager
import android.media.AudioTrack

/** Accessed only under GameAudio's monitor. Only the worker opens tracks.
 * The activity can revoke eligibility before it gets the monitor to stop us.
 */
internal class AudioStream<T : Any>(
    private val focus: AudioFocus<T>,
    private val resumed: () -> Boolean,
    private val open: () -> Track?,
) {
    interface Track {
        fun play()
        fun pauseAndFlush()
        fun release()
        fun write(samples: ShortArray): Int
        fun report(queued: Long, dropped: Long)
    }

    private var track: Track? = null
    private var interrupted = false
    private var retried = false
    private var reportAt = 0L
    private var queued = 0L
    private var dropped = 0L

    fun start(request: T): Boolean {
        stop()
        if (!resumed() || !focus.acquire(request)) return false
        retried = false
        return startTrack(request)
    }

    private fun eligible(request: T) = resumed() && focus.current === request

    private fun startTrack(request: T): Boolean {
        // Even a failed play or a concurrent pause can report this track
        // during cleanup. Never attribute its predecessor's frames to it.
        queued = 0
        dropped = 0
        reportAt = 0
        try {
            val output = if (eligible(request)) open() else null
            track = output
            if (output != null && eligible(request)) {
                output.play()
                return true
            }
        } catch (_: RuntimeException) {
            // Release even a partially started track and abandon the grant.
        }
        stop()
        return false
    }

    fun changeFocus(request: T, change: Int) {
        if (focus.current !== request) return
        val output = track ?: return
        try {
            when (change) {
                AudioManager.AUDIOFOCUS_LOSS -> stop()
                AudioManager.AUDIOFOCUS_LOSS_TRANSIENT,
                AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK -> {
                    output.report(queued, dropped)
                    output.pauseAndFlush()
                    interrupted = true
                    queued = 0
                    dropped = 0
                }
                AudioManager.AUDIOFOCUS_GAIN -> if (interrupted && resumed()) {
                    output.play()
                    interrupted = false
                }
            }
        } catch (_: RuntimeException) {
            stop()
        }
    }

    fun write(samples: ShortArray, now: Long): Int {
        val output = track ?: return AudioTrack.ERROR_INVALID_OPERATION
        if (interrupted || !resumed()) {
            dropped += samples.size / 2
            return 0
        }
        val written = output.write(samples)
        // AudioTrack reports death on a later write if it accepted any
        // samples. Keep that earlier count. Never replay this buffer.
        if (written == AudioTrack.ERROR_DEAD_OBJECT && !retried) {
            val request = focus.current ?: return written
            retried = true
            track = null
            try {
                output.release()
            } catch (_: RuntimeException) {
                stop()
                return written
            }
            if (!startTrack(request)) return written
            dropped = (samples.size / 2).toLong()
            return 0
        }
        if (written < 0) return written
        // Prefer a measured short write to unbounded latency or replaying
        // audio across a focus change. Counts are stereo frames.
        queued += written / 2
        dropped += (samples.size - written) / 2
        if (now >= reportAt) {
            reportAt = now + 3_000
            output.report(queued, dropped)
        }
        return written
    }

    fun stop() {
        val previous = track
        track = null
        interrupted = false
        try {
            previous?.report(queued, dropped)
            previous?.pauseAndFlush()
        } catch (_: RuntimeException) {
            // A lost output still needs releasing.
        }
        try {
            try {
                previous?.release()
            } finally {
                focus.release()
            }
        } catch (_: RuntimeException) {
            android.util.Log.w("Pinch64", "Audio service unavailable during shutdown")
        }
    }
}
