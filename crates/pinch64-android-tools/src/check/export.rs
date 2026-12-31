// SPDX-License-Identifier: GPL-3.0-or-later

use crate::digest;
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    env, fs, io,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};
use tempfile::NamedTempFile;

/// Keep the final name unavailable until the check and its cleanup succeed.
pub(super) struct GameApk<'a> {
    destination: &'a Path,
    file: NamedTempFile,
}

impl<'a> GameApk<'a> {
    pub(super) fn new(destination: &'a Path) -> Result<Self> {
        let parent = destination
            .parent()
            .context("Expected a game APK file name")?;
        let checkout = env::current_dir()?;
        let parent = checkout.join(parent).canonicalize()?;
        ensure!(
            !parent.starts_with(checkout),
            "Keep the game APK outside the checkout"
        );
        ensure!(
            matches!(destination.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound),
            "Expected a new game APK file"
        );
        Ok(Self {
            destination,
            file: NamedTempFile::new_in(parent)?,
        })
    }

    pub(super) fn stage(&mut self, apk: &Path) -> Result<()> {
        io::copy(&mut fs::File::open(apk)?, &mut self.file)?;
        Ok(())
    }

    pub(super) fn publish(self, expected: &Value, stop: &AtomicBool) -> Result<()> {
        ensure!(
            *expected == digest(self.file.path())?,
            "Game APK differs from the checked package"
        );
        // A build can take several minutes. Recheck any directory aliases
        // before publishing, and refuse even a last-moment name collision.
        let parent = self
            .destination
            .parent()
            .context("Missing game APK directory")?;
        ensure!(
            self.file.path().parent() == Some(parent.canonicalize()?.as_path()),
            "Game APK directory changed"
        );
        ensure!(!stop.load(Ordering::Relaxed), "Build interrupted");
        self.file
            .persist_noclobber(self.destination)
            .context("Cannot keep the checked game APK")?;
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    // printf 'game debug' | sha256sum
    const SHA: &str = "7dc34a382560d3fbc1847094921de250a230ded71431f092bbffd849d70a42a5";

    fn staged<'a>(destination: &'a Path, bytes: &[u8]) -> Result<GameApk<'a>> {
        let build = tempfile::tempdir()?;
        let debug = build.path().join("app-debug.apk");
        fs::write(&debug, bytes)?;
        let mut export = GameApk::new(destination)?;
        export.stage(&debug)?;
        build.close()?;
        assert!(!destination.try_exists()?);
        Ok(export)
    }

    #[test]
    fn only_the_checked_bytes_survive_build_cleanup() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let apk = dir.path().join("game debug.apk");
        let run = AtomicBool::new(false);
        let early = staged(&apk, b"unfinished")?;
        let error = early.publish(&Value::from(SHA), &run).unwrap_err();
        assert!(error.to_string().contains("differs"));
        assert_eq!(fs::read_dir(dir.path())?.count(), 0);

        let canceled = staged(&apk, b"game debug")?;
        let error = canceled
            .publish(&Value::from(SHA), &AtomicBool::new(true))
            .unwrap_err();
        assert_eq!(error.to_string(), "Build interrupted");
        assert_eq!(fs::read_dir(dir.path())?.count(), 0);

        staged(&apk, b"game debug")?.publish(&Value::from(SHA), &run)?;
        assert_eq!(fs::read(&apk)?, b"game debug");
        assert_eq!(apk.metadata()?.permissions().mode() & 0o077, 0);
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn existing_files_and_dangling_links_survive_even_a_late_collision() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let apk = dir.path().join("game.apk");
        for link in [false, true] {
            let export = staged(&apk, b"game debug")?;
            if link {
                symlink("missing", &apk)?;
            } else {
                fs::write(&apk, b"keep")?;
            }
            assert!(GameApk::new(&apk).is_err());
            assert!(
                export
                    .publish(&Value::from(SHA), &AtomicBool::new(false))
                    .is_err()
            );
            assert_eq!(fs::read_dir(dir.path())?.count(), 1);
            if link {
                assert_eq!(fs::read_link(&apk)?, Path::new("missing"));
            } else {
                assert_eq!(fs::read(&apk)?, b"keep");
            }
            fs::remove_file(&apk)?;
        }
        Ok(())
    }

    #[test]
    fn a_directory_alias_cannot_redirect_the_export() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let other = tempfile::tempdir()?;
        let alias = dir.path().join("out");
        let apk = alias.join("game.apk");
        symlink(env::current_dir()?, &alias)?;
        assert!(GameApk::new(&apk).is_err());
        fs::remove_file(&alias)?;
        symlink(dir.path(), &alias)?;
        let export = staged(&apk, b"game debug")?;
        fs::remove_file(&alias)?;
        symlink(other.path(), &alias)?;
        assert!(
            export
                .publish(&Value::from(SHA), &AtomicBool::new(false))
                .is_err()
        );
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        assert_eq!(fs::read_dir(other.path())?.count(), 0);
        Ok(())
    }
}
