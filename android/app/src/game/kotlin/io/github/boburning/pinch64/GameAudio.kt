// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioTrack
import android.util.Log

/** Android owns audio focus and the real sink. The Rust session supplies
 * interleaved stereo PCM at pinch64_host::OUTPUT_RATE. Writes never wait
 * for the mixer or for an activity callback.
 */
class GameAudio(private val manager: AudioManager) {
    private val attributes = AudioAttributes.Builder()
        .setUsage(AudioAttributes.USAGE_GAME)
        .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
        .build()
    private var focus: AudioFocusRequest? = null
    private var track: AudioTrack? = null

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
                .setOnAudioFocusChangeListener(object : AudioManager.OnAudioFocusChangeListener {
                    override fun onAudioFocusChange(change: Int) {
                        synchronized(this@GameAudio) {
                            if (change < 0 && focus === request) stop()
                        }
                    }
                })
                .build()
            if (manager.requestAudioFocus(request) != AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
                return false
            }
            focus = request
            val output = AudioTrack.Builder()
                .setAudioAttributes(attributes)
                .setAudioFormat(AudioFormat.Builder().setSampleRate(rate)
                    .setChannelMask(mask).setEncoding(encoding).build())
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
    fun write(samples: ShortArray): Int {
        val output = track ?: return AudioTrack.ERROR_INVALID_OPERATION
        return output.write(samples, 0, samples.size, AudioTrack.WRITE_NON_BLOCKING)
    }

    @Synchronized
    fun stop() {
        val previous = track
        track = null
        if (previous != null) {
            Log.i("Pinch64", "AudioTrack played=${previous.playbackHeadPosition} underruns=${previous.underrunCount}")
            previous.release()
        }
        val request = focus
        focus = null
        if (request != null) manager.abandonAudioFocusRequest(request)
    }
}
