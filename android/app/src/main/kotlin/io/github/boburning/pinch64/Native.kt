// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

/**
 * Native methods of `libpinch64_android.so` (crates/pinch64-android/src/jni.rs).
 *
 * A handle from [load] stays valid until [release]. The caller uses each handle
 * from one thread at a time and releases it exactly once; [NativeSession] keeps
 * that contract for the app.
 */
internal object Native {
    fun loadLibrary() = System.loadLibrary("pinch64_android")

    /** Loads a program; throws IllegalArgumentException when it does not load. */
    @JvmStatic external fun load(program: ByteArray): Long

    /** `width shl 16 or height` for a new scanout, 0 for none, -1 when halted. */
    @JvmStatic external fun runField(handle: Long, buttons: Int, x: Int, y: Int): Int

    @JvmStatic external fun copyFrame(handle: Long, pixels: IntArray): Boolean

    @JvmStatic external fun haltReason(handle: Long): String

    /** Why the last field's scanout was not shown (outside the diagnostic subset); empty otherwise. */
    @JvmStatic external fun videoError(handle: Long): String

    @JvmStatic external fun traceLine(handle: Long, field: Long): String

    @JvmStatic external fun reset(handle: Long)

    @JvmStatic external fun saveState(handle: Long): ByteArray

    /** Only for the app-owned diagnostic slot. Throws before replacement.
     * False means replacement succeeded but its directory sync did not. */
    @Throws(java.io.IOException::class)
    @JvmStatic external fun writeCheckpoint(path: String, state: ByteArray): Boolean

    /** Throws IllegalArgumentException, leaving the session unchanged, on rejection. */
    @JvmStatic external fun restoreState(handle: Long, state: ByteArray)

    @JvmStatic external fun release(handle: Long)

    @JvmStatic external fun fieldRate(): Double
}

/** How one field request ended. */
sealed interface FieldResult {
    data class Frame(val width: Int, val height: Int) : FieldResult
    data object NoFrame : FieldResult
    data object Halted : FieldResult
}

/** One loaded program, as the lifecycle owner uses it. */
interface DiagnosticSession {
    fun runField(input: Controller): FieldResult
    /** Copies the last field's new scanout; false when there is none or the size differs. */
    fun copyFrame(pixels: IntArray): Boolean
    fun haltReason(): String
    /** Why the last field's scanout was not shown; empty when it was, or there was none. */
    fun videoError(): String
    fun traceLine(field: Long): String
    fun reset()
    fun saveState(): ByteArray
    /** Throws IllegalArgumentException, leaving the session unchanged, on rejection. */
    fun restoreState(state: ByteArray)
    fun release()
}

fun interface SessionLoader {
    /** Throws IllegalArgumentException when the program does not load. */
    fun load(program: ByteArray): DiagnosticSession
}

/** A [DiagnosticSession] over one native handle. Not thread-safe: one caller at a time. */
class NativeSession private constructor(private var handle: Long) : DiagnosticSession {
    companion object : SessionLoader {
        override fun load(program: ByteArray): DiagnosticSession = NativeSession(Native.load(program))
    }

    private fun live(): Long = handle.also { check(it != 0L) { "session released" } }

    override fun runField(input: Controller): FieldResult =
        when (val result = Native.runField(live(), input.buttons, input.x, input.y)) {
            -1 -> FieldResult.Halted
            0 -> FieldResult.NoFrame
            else -> FieldResult.Frame(result ushr 16, result and 0xFFFF)
        }

    override fun copyFrame(pixels: IntArray) = Native.copyFrame(live(), pixels)
    override fun haltReason() = Native.haltReason(live())
    override fun videoError() = Native.videoError(live())
    override fun traceLine(field: Long) = Native.traceLine(live(), field)
    override fun reset() = Native.reset(live())
    override fun saveState() = Native.saveState(live())
    override fun restoreState(state: ByteArray) = Native.restoreState(live(), state)

    override fun release() {
        if (handle != 0L) {
            Native.release(handle)
            handle = 0
        }
    }
}
