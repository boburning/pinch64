// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::Path;

/// Write a state file through a temporary file and a rename, so a failed
/// write leaves the previous state in place and no temporary file it created
/// behind. The data is flushed to disk before the rename, and on Unix the
/// rename itself after it; a failure of that last step is reported but does
/// not fail the save, which has already replaced the file. The new file
/// takes the mode (on Windows, the read-only flag) of the one it replaces,
/// and a failure to set it fails the write; owner and ACLs are not copied. A
/// symlinked path keeps its link: the file it names is replaced. The caller
/// serializes access to the destination and its adjacent temporary file.
pub fn write_state(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    #[cfg(unix)]
    let shown = path;
    let resolved;
    let path = if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        match std::fs::canonicalize(path) {
            Ok(target) => {
                resolved = target;
                &resolved
            }
            // A dangling link is replaced by the new file.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => path,
            Err(e) => return Err(e),
        }
    } else {
        path
    };
    // The replacement takes the mode (on Windows, the read-only flag) of the
    // file it replaces.
    let permissions = match std::fs::metadata(path) {
        Ok(metadata) => Some(metadata.permissions()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let partial = path.with_added_extension("partial");
    let mut file = std::fs::File::create(&partial)?;
    // Before any data, so a private save is never readable by others. Write
    // access was fixed when the file was opened, so a read-only mode does not
    // stop the writes below.
    let written = match permissions {
        Some(permissions) => file.set_permissions(permissions),
        None => Ok(()),
    }
    .and_then(|()| file.write_all(bytes))
    .and_then(|()| file.sync_all())
    .and_then(|()| {
        drop(file);
        std::fs::rename(&partial, path)
    });
    // Only the temporary file this call opened (and truncated) is removed.
    if let Err(e) = written {
        let _ = std::fs::remove_file(&partial);
        return Err(e);
    }
    #[cfg(unix)]
    {
        let dir = path.parent().filter(|dir| !dir.as_os_str().is_empty());
        if let Err(e) =
            std::fs::File::open(dir.unwrap_or(Path::new("."))).and_then(|d| d.sync_all())
        {
            eprintln!(
                "saved {}, but the directory of the file it names could not be synced: {e}",
                shown.display()
            );
        }
    }
    Ok(())
}
