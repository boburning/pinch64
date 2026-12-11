// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{CARTRIDGE_ROM_MAX_BYTES, CartridgeImage};
use pinch64_host::{
    CartridgeSession, LaunchHardware, WriteStateError, check_output_paths, write_state,
};
use std::fs::{self, File, TryLockError};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use crate::player::Problem;

/// Own the canonical cartridge's ordinary save for one standalone session.
pub(crate) struct Progress {
    path: PathBuf,
    committed: Option<Box<[u8]>>,
    // The lock file stays in place when the OS releases its advisory lock.
    // Unlinking it could let two running processes lock different inodes.
    _lock: File,
}

impl Progress {
    pub(crate) fn boot(
        cartridge: &Path,
        profile: &Path,
        hardware: LaunchHardware,
    ) -> Result<(CartridgeSession, Option<Self>), Problem> {
        let bytes = read_file(cartridge, CARTRIDGE_ROM_MAX_BYTES).map_err(|error| {
            eprintln!("read cartridge: {error}");
            Problem::ReadGame
        })?;
        let image = CartridgeImage::from_bytes(bytes).map_err(|error| {
            eprintln!("recognize cartridge: {error}");
            Problem::Boot
        })?;
        let Some(capacity) = image.save_capacity() else {
            return Ok((boot(image, None, hardware)?, None));
        };
        let stem: String = image
            .sha256()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let dir = profile.join("saves");
        fs::create_dir_all(&dir).map_err(save_problem)?;
        let path = dir.join(format!("{stem}.sav"));
        let lock_path = path.with_extension("lock");
        check_output_paths(
            &[("cartridge image", cartridge)],
            &[("save", &path), ("save lock", &lock_path)],
        )
        .map_err(|error| save_problem(io::Error::other(error)))?;
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)
            .map_err(save_problem)?;
        lock.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => Problem::GameInUse,
            TryLockError::Error(error) => save_problem(error),
        })?;
        let existing = match read_file(&path, capacity) {
            Ok(bytes) => Some(bytes.into_boxed_slice()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(save_problem(error)),
        };
        let session = boot(image, existing.clone(), hardware)?;
        let committed = existing.or_else(|| session.save().map(Box::from));
        Ok((
            session,
            Some(Self {
                path,
                committed,
                _lock: lock,
            }),
        ))
    }

    pub(crate) fn sync(&mut self, session: &CartridgeSession) -> Result<(), WriteStateError> {
        if let Some(bytes) = session
            .save()
            .filter(|bytes| Some(*bytes) != self.committed.as_deref())
        {
            if let Err(error) = write_state(&self.path, bytes) {
                if matches!(error, WriteStateError::DirectorySync(_)) {
                    self.committed = None;
                }
                return Err(error);
            }
            self.committed = Some(Box::from(bytes));
        }
        Ok(())
    }
}

fn boot(
    image: CartridgeImage,
    save: Option<Box<[u8]>>,
    hardware: LaunchHardware,
) -> Result<CartridgeSession, Problem> {
    CartridgeSession::boot_image(image, save, hardware).map_err(|error| {
        eprintln!("boot game: {error}");
        if matches!(
            error,
            pinch64_host::CartridgeLoadError::Boot(
                pinch64_core::Ipl3BootError::SaveSizeMismatch { .. }
            )
        ) {
            Problem::ReadSave
        } else {
            Problem::Boot
        }
    })
}

fn save_problem(error: io::Error) -> Problem {
    eprintln!("open save storage: {error}");
    Problem::ReadSave
}

fn read_file(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    if !fs::metadata(path)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a regular file",
        ));
    }
    let mut file = File::open(path)?.take((limit + 1) as u64);
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file exceeds supported size",
        ));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alternate_dump_orders_share_one_locked_save_and_reject_wrong_size() {
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        let root = std::env::temp_dir().join(format!("pinch64-qt-progress-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let scratch = Scratch(root);
        let profile = scratch.0.join("player");
        let z64 = scratch.0.join("same.z64");
        let v64 = scratch.0.join("alias.v64");
        // The redistributable libdragon compatibility IPL3 with a 32 KiB
        // SRAM header. The guest need not run to test save-file ownership.
        let mut bytes =
            include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
        bytes[0x3c..0x40].copy_from_slice(b"EDE\x30");
        bytes[0x10..0x14].copy_from_slice(&8u32.to_be_bytes());
        bytes.extend_from_slice(&0x1000_ffff_0000_0000u64.to_be_bytes());
        fs::write(&z64, &bytes).unwrap();
        for pair in bytes.as_chunks_mut::<2>().0 {
            pair.reverse();
        }
        fs::write(&v64, &bytes).unwrap();

        let standard = LaunchHardware::default();
        let expanded = LaunchHardware {
            expansion_pak: true,
            ..standard
        };
        let (_, owned) = Progress::boot(&z64, &profile, standard).unwrap();
        let owned = owned.unwrap();
        let save = owned.path.clone();
        assert!(matches!(
            Progress::boot(&v64, &profile, expanded),
            Err(Problem::GameInUse)
        ));
        drop(owned);

        // A malformed existing file must survive an unsuccessful boot.
        fs::write(&save, b"original").unwrap();
        assert!(matches!(
            Progress::boot(&v64, &profile, expanded),
            Err(Problem::ReadSave)
        ));
        assert_eq!(fs::read(&save).unwrap(), b"original");

        // An exact-size independently supplied image is restored via the
        // alias, through the same session and save board.
        let expected = vec![0x55; 32 * 1024];
        fs::write(&save, &expected).unwrap();
        let (session, alias) = Progress::boot(&v64, &profile, expanded).unwrap();
        assert_eq!(alias.unwrap().path, save);
        assert!(session.hardware().expansion_pak);
        assert_eq!(session.save(), Some(expected.as_slice()));

        // Some valid cartridges fit exactly in their board's save size.
        // Size alone cannot distinguish their contents from a save.
        let mut original = fs::read(&z64).unwrap();
        original.resize(32 * 1024, 0);
        fs::write(&z64, &original).unwrap();
        let (_, owned) = Progress::boot(&z64, &profile, standard).unwrap();
        let save = owned.unwrap().path.clone();
        fs::hard_link(&z64, &save).unwrap();
        assert!(matches!(
            Progress::boot(&z64, &profile, standard),
            Err(Problem::ReadSave)
        ));
        assert!(fs::read(&z64).unwrap() == original);
        #[cfg(unix)]
        {
            fs::remove_file(&save).unwrap();
            std::os::unix::fs::symlink(&z64, &save).unwrap();
            assert!(matches!(
                Progress::boot(&z64, &profile, standard),
                Err(Problem::ReadSave)
            ));
            assert!(fs::read(&z64).unwrap() == original);
        }
    }
}
