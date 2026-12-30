// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioTrack
import android.os.Build
import android.os.Trace
import android.util.Log

// Synchronous Android app trace sections. Never span a coroutine suspension.
internal inline fun <T> traceControl(name: String, action: () -> T): T {
    Trace.beginSection(name)
    try {
        return action()
    } finally {
        Trace.endSection()
    }
}

/** A request can register its listener before returning a denial or throwing.
 * Called under the same monitor as track creation and focus callbacks.
 */
internal class AudioFocus<T : Any>(
    private val request: (T) -> Boolean,
    private val abandon: (T) -> Unit,
) {
    var current: T? = null
        private set

    fun acquire(value: T): Boolean {
        check(current == null)
        current = value
        var granted = false
        try {
            granted = request(value)
            return granted
        } finally {
            if (!granted) release()
        }
    }

    fun release() {
        val previous = current ?: return
        current = null
        abandon(previous)
    }
}

/** Android owns audio focus and the sink. The Rust worker supplies stereo
 * PCM at pinch64_host::OUTPUT_RATE. Never wait for the mixer or the UI.
 */
class GameAudio(manager: AudioManager, resumed: () -> Boolean) {
    private val attributes = AudioAttributes.Builder()
        .setUsage(AudioAttributes.USAGE_GAME)
        .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
        .build()
    private val stream = AudioStream(
        AudioFocus<AudioFocusRequest>(
            request = { manager.requestAudioFocus(it) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED },
            abandon = { manager.abandonAudioFocusRequest(it) },
        ),
        resumed,
        ::openTrack,
    )

    // Keep the same reentrant monitor for the lifecycle check, track and
    // focus changes. The gap before the inner section includes lock wait.
    private inline fun <T> audio(name: String, action: () -> T): T = traceControl(name) {
        synchronized(this) { traceControl("Pinch64.audio.locked", action) }
    }

    fun start(): Boolean = audio("Pinch64.audio.start") {
        try {
            lateinit var request: AudioFocusRequest
            request = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
                .setAudioAttributes(attributes)
                .setWillPauseWhenDucked(true)
                .setOnAudioFocusChangeListener { change ->
                    audio("Pinch64.audio.focus") { stream.changeFocus(request, change) }
                }
                .build()
            stream.start(request)
        } catch (_: RuntimeException) {
            stop()
            false
        }
    }

    private fun openTrack(): GameTrack? {
        val rate = 48_000
        val mask = AudioFormat.CHANNEL_OUT_STEREO
        val encoding = AudioFormat.ENCODING_PCM_16BIT
        val minBytes = AudioTrack.getMinBufferSize(rate, mask, encoding)
        if (minBytes <= 0) return null
        return GameTrack(
            AudioTrack.Builder()
                .setAudioAttributes(attributes)
                .setAudioFormat(
                    AudioFormat.Builder().setSampleRate(rate)
                        .setChannelMask(mask).setEncoding(encoding).build(),
                )
                .setBufferSizeInBytes(maxOf(minBytes, rate / 10 * 4))
                .setTransferMode(AudioTrack.MODE_STREAM)
                .build(),
        )
    }

    fun write(samples: ShortArray): Int = audio("Pinch64.audio.write") {
        stream.write(samples, android.os.SystemClock.elapsedRealtime())
    }

    fun stop(): Unit = audio("Pinch64.audio.stop") { stream.stop() }
}

private class GameTrack(private val output: AudioTrack) : AudioStream.Track {
    override fun play() = output.play()

    override fun pauseAndFlush() {
        output.pause()
        output.flush()
    }

    override fun release() = output.release()

    override fun write(samples: ShortArray): Int {
        val written = output.write(samples, 0, samples.size, AudioTrack.WRITE_NON_BLOCKING)
        if (written == AudioTrack.ERROR_DEAD_OBJECT) Log.w("Pinch64", "AudioTrack invalidated")
        return written
    }

    override fun report(queued: Long, dropped: Long) {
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
}
