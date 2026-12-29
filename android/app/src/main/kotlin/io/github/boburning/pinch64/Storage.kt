// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import android.util.AtomicFile
import java.io.File
import java.io.FileNotFoundException
import java.io.IOException
import java.io.InputStream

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

    @Throws(IOException::class)
    fun write(state: ByteArray)
}

/**
 * One state file in app-specific storage. The platform's [AtomicFile] writes
 * through a temporary file, syncs it and replaces the previous state only when
 * the write completes.
 */
class AppStateStore(file: File) : StateStore {
    private val file = AtomicFile(file)

    /** Through [AtomicFile], which also recovers a backup an interrupted write left. */
    override fun read(): ByteArray? = try {
        file.readFully()
    } catch (e: FileNotFoundException) {
        null
    }

    override fun write(state: ByteArray) {
        val stream = file.startWrite()
        try {
            stream.write(state)
            file.finishWrite(stream)
        } catch (e: IOException) {
            file.failWrite(stream)
            throw e
        }
    }
}
