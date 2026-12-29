// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioTrack
import android.os.Build
import android.util.Log

/** Android owns audio focus and the sink. The Rust worker supplies stereo
 * PCM at pinch64_host::OUTPUT_RATE. Never wait for the mixer or the UI.
 */
class GameAudio(private val manager: AudioManager) {
    private val attributes = AudioAttributes.Builder()
        .setUsage(AudioAttributes.USAGE_GAME)
        .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
        .build()
    private var focus: AudioFocusRequest? = null
    private var track: AudioTrack? = null
    private var interrupted = false
    private var reportAt = 0L
    private var queued = 0L
    private var dropped = 0L

    @Synchronized
    fun start(): Boolean {
        stop()
        val rate = 48_000
        val mask = AudioFormat.CHANNEL_OUT_STEREO
        val encoding = AudioFormat.ENCODING_PCM_16BIT
        val minBytes = AudioTrack.getMinBufferSize(rate, mask, encoding)
        if (minBytes <= 0) return false
        try {
            lateinit var request: AudioFocusRequest
            request = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
                .setAudioAttributes(attributes)
                .setWillPauseWhenDucked(true)
                .setOnAudioFocusChangeListener { change -> changeFocus(request, change) }
                .build()
            if (manager.requestAudioFocus(request) != AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
                return false
            }
            focus = request
            val output = AudioTrack.Builder()
                .setAudioAttributes(attributes)
                .setAudioFormat(
                    AudioFormat.Builder().setSampleRate(rate)
                        .setChannelMask(mask).setEncoding(encoding).build(),
                )
                .setBufferSizeInBytes(maxOf(minBytes, rate / 10 * 4))
                .setTransferMode(AudioTrack.MODE_STREAM)
                .build()
            track = output
            output.play()
            return true
        } catch (_: RuntimeException) {
            stop()
            return false
        }
    }

    @Synchronized
    private fun changeFocus(request: AudioFocusRequest, change: Int) {
        if (focus !== request) return
        val output = track ?: return
        try {
            when (change) {
                AudioManager.AUDIOFOCUS_LOSS -> stop()
                AudioManager.AUDIOFOCUS_LOSS_TRANSIENT,
                AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK -> {
                    report(output)
                    output.pause()
                    output.flush()
                    interrupted = true
                    queued = 0
                    dropped = 0
                }
                AudioManager.AUDIOFOCUS_GAIN -> if (interrupted) {
                    output.play()
                    interrupted = false
                }
            }
        } catch (_: RuntimeException) {
            stop()
        }
    }

    @Synchronized
    fun write(samples: ShortArray): Int {
        val output = track ?: return AudioTrack.ERROR_INVALID_OPERATION
        if (interrupted) {
            dropped += samples.size / 2
            return 0
        }
        val written = output.write(samples, 0, samples.size, AudioTrack.WRITE_NON_BLOCKING)
        if (written < 0) return written
        // Prefer a measured short write to unbounded latency or replaying
        // audio across a focus change. Counts are stereo frames.
        queued += written / 2
        dropped += (samples.size - written) / 2
        val now = android.os.SystemClock.elapsedRealtime()
        if (now >= reportAt) {
            reportAt = now + 3_000
            report(output)
        }
        return written
    }

    private fun report(output: AudioTrack) {
        val types = if (Build.VERSION.SDK_INT >= 36) {
            output.routedDevices.map { it.type }
        } else {
            listOfNotNull(output.routedDevice?.type)
        }
        Log.i(
            "Pinch64",
            "AudioTrack route=$types played=${output.playbackHeadPosition.toUInt()} " +
                "underruns=${output.underrunCount} queued=$queued dropped=$dropped",
        )
    }

    @Synchronized
    fun stop() {
        val previous = track
        val request = focus
        track = null
        focus = null
        interrupted = false
        try {
            if (previous != null) {
                report(previous)
                previous.pause()
                previous.flush()
            }
        } catch (_: IllegalStateException) {
            // A lost output still needs releasing.
        } finally {
            previous?.release()
            if (request != null) manager.abandonAudioFocusRequest(request)
            queued = 0
            dropped = 0
            reportAt = 0
        }
    }
}
