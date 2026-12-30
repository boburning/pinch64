// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import android.content.res.AssetFileDescriptor
import android.os.Build
import android.system.ErrnoException
import android.system.Os
import android.system.OsConstants
import java.io.IOException
import java.util.concurrent.CancellationException
import java.util.concurrent.atomic.AtomicReference

class Selection(val bytes: ByteArray?, val message: String)

// An open descriptor can outlive the grant. Check again after closing it,
// before handing the bytes to the worker. Keep provider details out of the UI.
internal fun readSelection(granted: () -> Boolean, read: () -> Selection): Selection {
    val denied = Selection(null, "Read access lost. Choose the file again.")
    return try {
        if (!granted()) return denied
        val document = read()
        if (granted()) document else denied
    } catch (canceled: CancellationException) {
        throw canceled
    } catch (_: SecurityException) {
        denied
    } catch (_: ErrnoException) {
        Selection(null, "Could not access the game. Choose a local file.")
    } catch (_: IOException) {
        Selection(null, "Could not read the game. Choose the file again.")
    } catch (_: RuntimeException) {
        Selection(null, "Document unavailable. Choose the file again.")
    }
}

internal fun readCartridge(
    asset: AssetFileDescriptor,
    limit: Int,
    checkActive: () -> Unit,
): Selection {
    val fd = asset.fileDescriptor
    val before = Os.fstat(fd)
    val extent = CartridgeExtent(
        OsConstants.S_ISREG(before.st_mode), before.st_size, asset.startOffset, asset.declaredLength,
    )
    return extent.read(limit, checkActive, unchanged = {
        val after = Os.fstat(fd)
        after.st_size == before.st_size && if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O_MR1) {
            after.st_mtim == before.st_mtim && after.st_ctim == before.st_ctim
        } else {
            after.st_mtime == before.st_mtime && after.st_ctime == before.st_ctime
        }
    }) { bytes, count, offset ->
        // Neither depend on the provider's current position nor move it.
        Os.pread(fd, bytes, 0, count, offset)
    }
}

/** A provider can expose just a range of a larger file. Never read outside it. */
internal class CartridgeExtent(
    private val regular: Boolean,
    private val fileSize: Long,
    private val start: Long,
    private val declared: Long,
) {
    fun read(
        limit: Int,
        checkActive: () -> Unit,
        unchanged: () -> Boolean,
        readAt: (ByteArray, Int, Long) -> Int,
    ): Selection {
        // A pipe can block before the first cancellation check after a read.
        if (!regular) return Selection(null, "Choose a local file. Streaming documents are unsupported.")
        val changed = Selection(null, "Incomplete or changed document. Choose the file again.")
        val wholeFile = declared == AssetFileDescriptor.UNKNOWN_LENGTH.toLong()
        if (start !in 0..fileSize || (wholeFile && start != 0L)) return changed
        val length = if (wholeFile) fileSize else declared
        if (length !in 0..(fileSize - start)) return changed
        if (length > limit) return Selection(null, "Game exceeds the ${limit shr 20} MiB limit.")

        checkActive()
        val bytes = ByteArray(length.toInt())
        val buffer = ByteArray(64 * 1024)
        var pos = 0
        while (pos < bytes.size) {
            checkActive()
            val count = minOf(buffer.size, bytes.size - pos)
            val got = readAt(buffer, count, start + pos)
            if (got !in 1..count) return changed
            buffer.copyInto(bytes, pos, 0, got)
            pos += got
        }
        checkActive()
        if (wholeFile && readAt(buffer, 1, length) != 0) return changed
        if (!unchanged()) return changed
        checkActive()
        return Selection(bytes, "")
    }
}

/** One request per activity, from the worker's Open through result consumption.
 * Late or duplicate Android callbacks must not replace a more recent choice.
 */
internal class DocumentChoice(
    // Successive activities share the offer from one clean End. A confirmed
    // Forget can still revoke that offer on the IO thread after replacement.
    private var played: AtomicReference<GameFile?> = AtomicReference(),
) {
    private enum class Phase { Queued, Picker, Reading }

    private var next = 1
    private var pending = 0
    private var phase: Phase? = null
    private var inForeground = false
    private var result: Selection? = null
    private var candidate: GameFile? = null
    private var accepting = true
    private var closed = false

    // Losing focus can cancel a touch that Slint reports as Open. Once
    // launched, the picker itself normally takes focus and pauses us.
    @Synchronized
    fun setForeground(available: Boolean) {
        inForeground = available
        if (!available && phase == Phase.Queued) cancelLaunch()
    }

    private fun cancelLaunch() = finish(pending, Selection(null, "Open canceled."))

    @Synchronized
    fun begin(): Int? {
        if (!accepting || pending != 0) return null
        candidate = null
        pending = next
        next = next % 65535 + 1
        phase = Phase.Queued
        if (!inForeground) cancelLaunch()
        return pending
    }

    // Claim the launch on the UI thread, without holding this lock across
    // Android calls. A delayed callback must not act on a later request.
    @Synchronized
    fun dispatch(request: Int, ready: Boolean, shortcut: Boolean): Boolean {
        if (request != pending || phase != Phase.Queued) return false
        if (!ready) {
            cancelLaunch()
            return false
        }
        phase = if (shortcut) Phase.Reading else Phase.Picker
        return true
    }

    @Synchronized
    fun accept(request: Int): Boolean {
        if (request != pending || phase != Phase.Picker) return false
        phase = Phase.Reading
        return true
    }

    @Synchronized
    fun finish(request: Int, document: Selection, offered: GameFile? = null) {
        if (request != pending || pending == 0 || result != null) return
        phase = null
        result = document
        if (document.bytes != null) candidate = offered
    }

    @Synchronized
    fun take(): Selection? {
        val document = result ?: return null
        result = null
        pending = 0
        return document
    }

    // Only the session worker can confirm a successful game and clean End.
    @Synchronized
    fun gameClosed(eligible: Boolean) {
        if (closed || pending != 0) return
        // Even the same URI and contents can be selected and played again.
        // Give this End its own offer, out of reach of earlier activities.
        played = AtomicReference(if (eligible) candidate else null)
        candidate = null
    }

    @Synchronized
    fun lastPlayed(): GameFile? = if (closed) null else played.get()

    @Synchronized
    fun forget(file: GameFile) {
        played.updateAndGet { if (it == file) null else it }
    }

    // Stop new opens and discard unconsumed choices before waiting for
    // NativeActivity. The worker can still finish an End already in flight.
    @Synchronized
    fun stopPicker() {
        accepting = false
        if (pending != 0) candidate = null
        phase = null
        pending = 0
        result = null
    }

    // Only after the old native loop exits. A replacement may still
    // receive an old picker result, so continue the request sequence.
    @Synchronized
    fun replacement(): DocumentChoice {
        stopPicker()
        val fresh = DocumentChoice(played)
        fresh.next = next
        fresh.candidate = candidate
        close()
        return fresh
    }

    @Synchronized
    fun close() {
        stopPicker()
        closed = true
        candidate = null
    }
}
