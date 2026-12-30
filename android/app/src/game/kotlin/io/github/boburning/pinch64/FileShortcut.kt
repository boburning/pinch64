// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import java.io.IOException
import java.nio.file.Path
import java.security.MessageDigest
import java.util.Base64

private fun digest(bytes: ByteArray): String =
    Base64.getEncoder().encodeToString(MessageDigest.getInstance("SHA-256").digest(bytes))

/** A guard on the exact source bytes. Only the shared cartridge loader
 * identifies games and selects their progress after a successful read.
 */
internal data class GameFile(val uri: String, val hash: String) {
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

    companion object {
        // ContentResolver separates the source user from the decoded
        // authority. The persisted list cannot match that original URI.
        private val provider = Regex("content://[A-Za-z0-9_.-]+/")

        // UTF-8 encoding replaces unpaired surrogates. The stored URI must
        // name exactly the permission we take and later release on Forget.
        fun supported(uri: String): Boolean =
            provider.matchesAt(uri, 0) && uri.none { it.isISOControl() } &&
                Charsets.UTF_8.newEncoder().canEncode(uri)
    }
}

/** Only the locator and the guard cross JNI. The document bytes stay
 * with the picker until the worker consumes the selection.
 */
private object ShortcutFile {
    @JvmStatic external fun read(path: String): Array<String>?
    @JvmStatic external fun write(path: String, uri: String?, hash: String?): Boolean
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
    private val grants: FileGrants,
    private val read: () -> GameFile?,
    private val write: (GameFile?) -> Boolean,
) {
    constructor(path: Path, grants: FileGrants) : this(
        grants,
        { ShortcutFile.read(path.toString())?.let { (uri, hash) -> GameFile(uri, hash) } },
        { file -> ShortcutFile.write(path.toString(), file?.uri, file?.hash) },
    )

    private companion object {
        val lock = Any()
    }

    fun current(): GameFile? = synchronized(lock, read)

    fun granted(file: GameFile): Boolean = synchronized(lock) {
        current() == file && grants.persisted(file.uri) == FileGrants.Access.ReadOnly
    }

    fun remember(file: GameFile, checkActive: () -> Unit = {}) = synchronized(lock) {
        // Leave existing shortcuts and permissions alone, even for the same URI.
        check(current() == null && grants.persisted(file.uri) == FileGrants.Access.None)
        checkActive()
        if (!write(file)) throw IOException()
        checkActive()
        grants.takeRead(file.uri)
        check(granted(file))
    }

    fun forget(
        file: GameFile,
        onForgotten: (GameFile) -> Unit = {},
        checkActive: () -> Unit = {},
    ) = synchronized(lock) {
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
        // A replacement checking current() must never see an empty slot
        // with the forgotten file still eligible for Remember.
        onForgotten(file)
        if (!write(null)) throw IOException()
    }
}
