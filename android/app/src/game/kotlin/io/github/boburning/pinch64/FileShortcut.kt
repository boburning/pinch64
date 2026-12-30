// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import java.io.IOException
import java.nio.file.Files
import java.nio.file.LinkOption
import java.nio.file.NoSuchFileException
import java.nio.file.Path
import java.nio.file.attribute.BasicFileAttributes
import java.security.MessageDigest
import java.util.Base64

private fun digest(bytes: ByteArray): String =
    Base64.getEncoder().encodeToString(MessageDigest.getInstance("SHA-256").digest(bytes))

/** A guard on the exact source bytes. Only the shared cartridge loader
 * identifies games and selects their progress after a successful read.
 */
internal data class GameFile(val uri: String, private val hash: String) {
    init {
        require(supported(uri))
    }

    constructor(uri: String, bytes: ByteArray) : this(uri, digest(bytes))

    override fun toString() = "GameFile"

    fun check(document: Selection): Selection {
        val bytes = document.bytes ?: return document
        if (digest(bytes) == hash) return document
        return Selection(null, "File changed. Choose the game again with Open game.")
    }

    fun encode(): ByteArray {
        val data = "1\n$hash\n$uri".toByteArray()
        return digest(data).toByteArray() + data
    }

    companion object {
        // ContentResolver separates the source user from the decoded
        // authority. The persisted list cannot match that original URI.
        private val provider = Regex("content://[A-Za-z0-9_.-]+/")

        // UTF-8 encoding replaces unpaired surrogates. The stored URI must
        // name exactly the permission we take and later release on Forget.
        fun supported(uri: String): Boolean =
            provider.matchesAt(uri, 0) && uri.none { it.isISOControl() } &&
                Charsets.UTF_8.newEncoder().canEncode(uri)

        fun decode(bytes: ByteArray): GameFile {
            // SHA-256 is 44 Base64 characters. Check the entire record
            // before trusting a locator to open a file or release a grant.
            val header = 44
            require(bytes.size > header)
            val data = bytes.copyOfRange(header, bytes.size)
            require(digest(data) == String(bytes, 0, header, Charsets.US_ASCII))
            val parts = data.decodeToString(throwOnInvalidSequence = true).split('\n', limit = 3)
            require(parts.size == 3 && parts[0] == "1" && parts[1].length == header)
            return GameFile(parts[2], parts[1]).also { require(it.encode().contentEquals(bytes)) }
        }
    }
}

/** Only the shortcut owns persisted access. Temporary picker grants are independent. */
internal interface FileGrants {
    enum class Access { None, ReadOnly, Other }

    fun persisted(uri: String): Access
    fun takeRead(uri: String)
    fun releaseRead(uri: String)
}

/** There is one shortcut per app, including during activity replacement.
 * Publish its ownership before asking Android to persist a grant. Reverse
 * this order on Forget. An interruption can leave a shortcut without a
 * grant, which can be explicitly forgotten. Never guess from a list of URIs.
 */
internal class FileShortcut(
    private val path: Path,
    private val grants: FileGrants,
    private val write: (String, ByteArray) -> Boolean = Native::writePrivateFile,
) {
    private companion object {
        val lock = Any()
        val empty = "No shortcut\n".toByteArray()
        const val LIMIT = 64 * 1024
    }

    fun current(): GameFile? = synchronized(lock) {
        val attributes = try {
            Files.readAttributes(path, BasicFileAttributes::class.java, LinkOption.NOFOLLOW_LINKS)
        } catch (_: NoSuchFileException) {
            return null
        }
        if (!attributes.isRegularFile || attributes.size() > LIMIT) throw IOException()
        val bytes = Files.readAllBytes(path)
        if (bytes.contentEquals(empty)) null else GameFile.decode(bytes)
    }

    fun granted(file: GameFile): Boolean = synchronized(lock) {
        current() == file && grants.persisted(file.uri) == FileGrants.Access.ReadOnly
    }

    fun remember(file: GameFile, checkActive: () -> Unit = {}) = synchronized(lock) {
        // Leave existing shortcuts and permissions alone, even for the same URI.
        check(current() == null && grants.persisted(file.uri) == FileGrants.Access.None)
        val record = file.encode()
        checkActive()
        if (record.size > LIMIT || !write(path.toString(), record)) throw IOException()
        checkActive()
        grants.takeRead(file.uri)
        check(granted(file))
    }

    fun forget(file: GameFile, checkActive: () -> Unit = {}) = synchronized(lock) {
        check(current() == file)
        val access = grants.persisted(file.uri)
        checkActive()
        when (access) {
            FileGrants.Access.Other -> throw IOException()
            FileGrants.Access.ReadOnly -> {
                grants.releaseRead(file.uri)
                check(grants.persisted(file.uri) == FileGrants.Access.None)
            }
            FileGrants.Access.None -> Unit
        }
        if (!write(path.toString(), empty)) throw IOException()
    }
}
