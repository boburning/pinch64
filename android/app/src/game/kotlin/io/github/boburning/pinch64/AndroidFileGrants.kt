// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import android.content.ContentResolver
import android.content.Intent
import androidx.core.net.toUri

internal class AndroidFileGrants(private val resolver: ContentResolver) : FileGrants {
    override fun persisted(uri: String): FileGrants.Access {
        val key = uri.toUri()
        val grants = resolver.persistedUriPermissions.filter { it.uri == key }
        if (grants.isEmpty()) return FileGrants.Access.None
        val grant = grants.singleOrNull()
        return if (grant != null && grant.isReadPermission && !grant.isWritePermission) {
            FileGrants.Access.ReadOnly
        } else {
            FileGrants.Access.Other
        }
    }

    override fun takeRead(uri: String) {
        resolver.takePersistableUriPermission(uri.toUri(), Intent.FLAG_GRANT_READ_URI_PERMISSION)
    }

    override fun releaseRead(uri: String) {
        resolver.releasePersistableUriPermission(uri.toUri(), Intent.FLAG_GRANT_READ_URI_PERMISSION)
    }
}
