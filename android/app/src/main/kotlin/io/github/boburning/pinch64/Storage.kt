// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import java.io.File
import java.io.IOException
import java.io.InputStream
import java.nio.file.Files
import java.nio.file.LinkOption
import java.nio.file.NoSuchFileException
import java.nio.file.Path
import java.nio.file.StandardCopyOption
import java.nio.file.attribute.BasicFileAttributes

/**
 * The largest program the app reads from a document: the base RDRAM size. The
 * core still rejects a program that does not fit after its load address; this
 * only bounds what a document read may allocate.
 */
const val MAX_PROGRAM_BYTES = 4 * 1024 * 1024

/** Reads the whole stream if it holds at most [limit] bytes; otherwise returns null. */
fun readBounded(stream: InputStream, limit: Int, checkActive: () -> Unit = {}): ByteArray? {
    val out = java.io.ByteArrayOutputStream()
    val buffer = ByteArray(64 * 1024)
    while (true) {
        checkActive()
        val count = stream.read(buffer)
        if (count == 0) throw IOException("Document stream made no progress")
        if (count < 0) return out.toByteArray()
        if (out.size() + count > limit) return null
        out.write(buffer, 0, count)
    }
}

/** Where saved state lives. */
interface StateStore {
    /** The saved state, or null when there is none. */
    @Throws(IOException::class)
    fun read(): ByteArray?

    /** Throws before replacement. A visible replacement can still need a retry. */
    @Throws(IOException::class)
    fun write(state: ByteArray): StateWrite
}

enum class StateWrite { Confirmed, Unconfirmed }

/** App-private diagnostic state. Only Android knows the old AtomicFile layout. */
class AppStateStore(file: File) : StateStore {
    private val slot = file.absoluteFile.toPath()
    private val backup = slot.resolveSibling("${slot.fileName}.bak")

    // A new activity can have a different view model and the same slot.
    private companion object {
        val lock = Any()
    }

    private fun present(path: Path): Boolean {
        val entry = try {
            Files.readAttributes(path, BasicFileAttributes::class.java, LinkOption.NOFOLLOW_LINKS)
        } catch (_: NoSuchFileException) {
            return false
        }
        if (!entry.isRegularFile) throw IOException("Expected a regular state file")
        return true
    }

    // A legacy .bak predates the interrupted write to the base. Never
    // proceed past a failed recovery or treat a .new stage as committed.
    private fun recover(): Boolean {
        val exists = present(slot)
        if (!present(backup)) return exists
        Files.move(backup, slot, StandardCopyOption.ATOMIC_MOVE)
        // A rename can succeed without removing the source when both
        // names already point to one file. A later read would roll back
        // a confirmed save if the old backup stayed in place.
        if (present(backup)) throw IOException("The state backup could not be recovered")
        return true
    }

    override fun read(): ByteArray? = synchronized(lock) {
        if (recover()) Files.readAllBytes(slot) else null
    }

    override fun write(state: ByteArray): StateWrite = synchronized(lock) {
        recover()
        if (Native.writePrivateFile(slot.toString(), state)) StateWrite.Confirmed else StateWrite.Unconfirmed
    }
}
