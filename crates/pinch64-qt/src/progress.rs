// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{CONTROLLER_PAK_BYTES, CartridgeImage};
use pinch64_host::{
    Accessory, CartridgeSession, LaunchHardware, WriteStateError, check_output_paths,
    write_owned_state,
};
use std::fs::{self, File, TryLockError};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use crate::player::{PakChoice, Problem};

/// Own the ordinary cartridge save and controller 1's optional Pak while mounted.
pub(crate) struct Progress {
    cartridge: Option<SaveFile>,
    controller_pak: Option<SaveFile>,
}

struct SaveFile {
    path: PathBuf,
    committed: Option<Box<[u8]>>,
    // Unlinking the advisory-lock file could let two writers lock different inodes.
    _lock: File,
}

impl Progress {
    pub(crate) fn boot(
        image: CartridgeImage,
        cartridge: &Path,
        profile: &Path,
        hardware: LaunchHardware,
        pak: PakChoice,
    ) -> Result<(CartridgeSession, Self), Problem> {
        let capacity = image.save_capacity();
        let save_path = capacity.map(|_| {
            let stem: String = image
                .sha256()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            profile.join("saves").join(format!("{stem}.sav"))
        });
        let pak_path =
            (pak == PakChoice::Controller).then(|| profile.join("paks/controller-1.mpk"));
        let save_lock = save_path.as_ref().map(|file| file.with_extension("lock"));
        let pak_lock = pak_path.as_ref().map(|file| file.with_extension("lock"));
        let outputs: Vec<_> = [
            ("cartridge save", save_path.as_deref()),
            ("cartridge save lock", save_lock.as_deref()),
            ("Controller Pak", pak_path.as_deref()),
            ("Controller Pak lock", pak_lock.as_deref()),
        ]
        .into_iter()
        .filter_map(|(label, path)| Some((label, path?)))
        .collect();
        check_output_paths(&[("cartridge image", cartridge)], &outputs).map_err(|error| {
            eprintln!("protect progress paths: {error}");
            Problem::ReadSave
        })?;

        let mut cartridge = save_path
            .zip(capacity)
            .map(|(path, capacity)| {
                SaveFile::open(path, capacity)
                    .map_err(|error| open_problem(error, Problem::ReadSave, Problem::GameInUse))
            })
            .transpose()?;
        let mut controller_pak = pak_path
            .map(|path| {
                SaveFile::open(path, CONTROLLER_PAK_BYTES).map_err(|error| {
                    open_problem(
                        error,
                        Problem::ReadControllerPak,
                        Problem::ControllerPakInUse,
                    )
                })
            })
            .transpose()?;
        let accessory = controller_pak
            .as_ref()
            .map(|file| {
                let bytes = match file.committed.clone() {
                    Some(bytes) => bytes.try_into().map_err(|_| Problem::ReadControllerPak)?,
                    None => Box::new([0; CONTROLLER_PAK_BYTES]),
                };
                Ok(Accessory::ControllerPak(bytes))
            })
            .transpose()?
            .or((pak == PakChoice::Rumble).then_some(Accessory::RumblePak));
        let ordinary = cartridge.as_ref().and_then(|file| file.committed.clone());
        let session = CartridgeSession::boot_image(image, ordinary, hardware, accessory).map_err(
            |error| {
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
            },
        )?;
        if let Some(file) = &mut cartridge
            && file.committed.is_none()
        {
            file.committed = session.save().map(Box::from);
        }
        if let Some(file) = &mut controller_pak
            && file.committed.is_none()
        {
            file.committed = session
                .controller_pak()
                .map(|bytes| Box::from(bytes.as_slice()));
        }
        Ok((
            session,
            Self {
                cartridge,
                controller_pak,
            },
        ))
    }

    pub(crate) fn sync(&mut self, session: &CartridgeSession) -> Result<(), WriteStateError> {
        let cartridge = self
            .cartridge
            .as_mut()
            .map_or(Ok(()), |file| file.sync(session.save()));
        let pak = self.controller_pak.as_mut().map_or(Ok(()), |file| {
            file.sync(session.controller_pak().map(|bytes| bytes.as_slice()))
        });
        cartridge.and(pak)
    }
}

impl SaveFile {
    fn open(path: PathBuf, capacity: usize) -> io::Result<Self> {
        fs::create_dir_all(path.parent().expect("profile media has a directory"))?;
        let lock_path = path.with_extension("lock");
        for file in [&path, &lock_path] {
            match fs::symlink_metadata(file) {
                Ok(metadata) if metadata.is_file() => {}
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "expected a regular profile file",
                    ));
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        lock.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => io::Error::from(io::ErrorKind::WouldBlock),
            TryLockError::Error(error) => error,
        })?;
        let committed = match read_file(&path, capacity) {
            Ok(bytes) => Some(bytes.into_boxed_slice()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        Ok(Self {
            path,
            committed,
            _lock: lock,
        })
    }

    fn sync(&mut self, bytes: Option<&[u8]>) -> Result<(), WriteStateError> {
        if let Some(bytes) = bytes.filter(|bytes| Some(*bytes) != self.committed.as_deref()) {
            if let Err(error) = write_owned_state(&self.path, bytes) {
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

fn open_problem(error: io::Error, unreadable: Problem, busy: Problem) -> Problem {
    if error.kind() == io::ErrorKind::WouldBlock {
        busy
    } else {
        eprintln!("open progress storage: {error}");
        unreadable
    }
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
    use pinch64_host::content::{self, Content};
    use std::sync::atomic::AtomicBool;

    fn boot(
        game: &Path,
        profile: &Path,
        hardware: LaunchHardware,
        pak: PakChoice,
    ) -> Result<(CartridgeSession, Progress), Problem> {
        let Ok(Content::Ready(image)) = content::open(game, &AtomicBool::new(false)) else {
            panic!("expected a launchable fixture");
        };
        Progress::boot(image, game, profile, hardware, pak)
    }

    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn scratch(label: &str) -> Scratch {
        let root = std::env::temp_dir().join(format!("pinch64-qt-{label}-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        Scratch(root)
    }

    #[test]
    fn alternate_dump_orders_share_one_locked_save_and_reject_wrong_size() {
        let scratch = scratch("progress");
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
        let (_, owned) = boot(&z64, &profile, standard, PakChoice::NoPak).unwrap();
        let owned = owned.cartridge.unwrap();
        let save = owned.path.clone();
        assert!(matches!(
            boot(&v64, &profile, expanded, PakChoice::NoPak),
            Err(Problem::GameInUse)
        ));
        drop(owned);

        // A malformed existing file must survive an unsuccessful boot.
        fs::write(&save, b"original").unwrap();
        assert!(matches!(
            boot(&v64, &profile, expanded, PakChoice::NoPak),
            Err(Problem::ReadSave)
        ));
        assert_eq!(fs::read(&save).unwrap(), b"original");

        // An exact-size independently supplied image is restored via the
        // alias, through the same session and save board.
        let expected = vec![0x55; 32 * 1024];
        fs::write(&save, &expected).unwrap();
        let (session, alias) = boot(&v64, &profile, expanded, PakChoice::NoPak).unwrap();
        assert_eq!(alias.cartridge.unwrap().path, save);
        assert!(session.hardware().expansion_pak);
        assert_eq!(session.save(), Some(expected.as_slice()));

        // Some valid cartridges fit exactly in their board's save size.
        // Size alone cannot distinguish their contents from a save.
        let mut original = fs::read(&z64).unwrap();
        original.resize(32 * 1024, 0);
        fs::write(&z64, &original).unwrap();
        let (_, owned) = boot(&z64, &profile, standard, PakChoice::NoPak).unwrap();
        let save = owned.cartridge.unwrap().path.clone();
        fs::hard_link(&z64, &save).unwrap();
        assert!(matches!(
            boot(&z64, &profile, standard, PakChoice::NoPak),
            Err(Problem::ReadSave)
        ));
        assert!(fs::read(&z64).unwrap() == original);
        #[cfg(unix)]
        {
            fs::remove_file(&save).unwrap();
            std::os::unix::fs::symlink(&z64, &save).unwrap();
            assert!(matches!(
                boot(&z64, &profile, standard, PakChoice::NoPak),
                Err(Problem::ReadSave)
            ));
            assert!(fs::read(&z64).unwrap() == original);
        }
    }

    #[test]
    fn controller_pak_is_shared_in_a_profile_and_refuses_a_second_writer() {
        let scratch = scratch("controller-pak");
        let game = scratch.0.join("game.z64");
        let other_game = scratch.0.join("other.z64");
        let profile = scratch.0.join("profile");
        let mut bytes =
            include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
        bytes[0x3c..0x40].copy_from_slice(b"EDE\x00");
        bytes[0x10..0x14].copy_from_slice(&8u32.to_be_bytes());
        bytes.extend_from_slice(&0x1000_ffff_0000_0000u64.to_be_bytes());
        bytes.resize(CONTROLLER_PAK_BYTES, 0);
        fs::write(&game, &bytes).unwrap();
        *bytes.last_mut().unwrap() = 1;
        fs::write(&other_game, bytes).unwrap();
        fs::create_dir_all(profile.join("paks")).unwrap();
        let path = profile.join("paks/controller-1.mpk");
        fs::write(&path, b"keep this malformed card").unwrap();
        let hardware = LaunchHardware::default();
        assert!(matches!(
            boot(&game, &profile, hardware, PakChoice::Controller),
            Err(Problem::ReadControllerPak)
        ));
        assert_eq!(fs::read(&path).unwrap(), b"keep this malformed card");

        let expected = [0x71; CONTROLLER_PAK_BYTES];
        fs::write(&path, expected).unwrap();
        let (session, owner) = boot(&game, &profile, hardware, PakChoice::Controller).unwrap();
        assert!(session.save().is_none());
        assert_eq!(session.controller_pak(), Some(&expected));
        assert!(matches!(
            boot(&other_game, &profile, hardware, PakChoice::Controller),
            Err(Problem::ControllerPakInUse)
        ));
        drop(owner);
        let (reopened, _) = boot(&other_game, &profile, hardware, PakChoice::Controller).unwrap();
        assert_eq!(reopened.controller_pak(), Some(&expected));

        fs::remove_file(&path).unwrap();
        fs::hard_link(&game, &path).unwrap();
        let game_bytes = fs::read(&game).unwrap();
        assert!(matches!(
            boot(&game, &profile, hardware, PakChoice::Controller),
            Err(Problem::ReadSave)
        ));
        assert_eq!(fs::read(&game).unwrap(), game_bytes);

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let unrelated = scratch.0.join("other-game.sav");
            let original = [0x55; CONTROLLER_PAK_BYTES];
            fs::write(&unrelated, original).unwrap();
            fs::remove_file(&path).unwrap();
            symlink(&unrelated, &path).unwrap();
            assert!(matches!(
                boot(&game, &profile, hardware, PakChoice::Controller),
                Err(Problem::ReadControllerPak)
            ));
            assert_eq!(fs::read(&unrelated).unwrap(), original);

            fs::remove_file(&path).unwrap();
            fs::write(&path, expected).unwrap();
            let (_, mut owner) = boot(&game, &profile, hardware, PakChoice::Controller).unwrap();
            fs::remove_file(&path).unwrap();
            symlink(&unrelated, &path).unwrap();
            let mut pending = expected;
            pending[0x7fe0] += 1;
            assert!(matches!(
                owner.controller_pak.as_mut().unwrap().sync(Some(&pending)),
                Err(WriteStateError::BeforeReplacement(_))
            ));
            assert!(fs::symlink_metadata(&path).unwrap().is_symlink());
            assert_eq!(fs::read(&unrelated).unwrap(), original);
        }
    }
}
