// SPDX-License-Identifier: GPL-3.0-or-later

//! Launch settings belong to the normalized, patched game in the base profile.
//! Never fall back to another writable save if a present record is unusable.

use super::{SavePaths, read_file};
use crate::{ConsoleChoices, Problem, SaveChip, TvChoice};
use pinch64_core::CartridgeImage;
use pinch64_host::{WriteStateError, write_owned_state};
use std::{fs, io, path::Path};

fn paths(profile: &Path, digest: [u8; 32]) -> io::Result<SavePaths> {
    if profile.as_os_str().is_empty() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    match fs::metadata(profile) {
        Ok(meta) if meta.is_dir() => (),
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error),
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    }
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(SavePaths::new(profile.join(format!("console-{hex}.bin"))))
}

fn record(digest: [u8; 32], choices: ConsoleChoices) -> Vec<u8> {
    let mut bytes = b"P64CON\x01".to_vec();
    bytes.extend(digest);
    bytes.extend([choices.save as u8, choices.tv as u8]);
    bytes
}

pub(crate) fn load(profile: &Path, digest: [u8; 32]) -> io::Result<ConsoleChoices> {
    let path = paths(profile, digest)?.data;
    let bad = io::ErrorKind::InvalidData;
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(error) => return Err(error),
        Ok(meta) if !meta.is_file() => return Err(bad.into()),
        _ => (),
    }
    let bytes = read_file(&path, 41)?;
    let [save, tv] = bytes
        .strip_prefix(b"P64CON\x01")
        .and_then(|rest| rest.strip_prefix(&digest))
        .ok_or(bad)?
    else {
        return Err(bad.into());
    };
    Ok(ConsoleChoices {
        save: *SaveChip::ALL.get(usize::from(*save)).ok_or(bad)?,
        tv: *TvChoice::ALL.get(usize::from(*tv)).ok_or(bad)?,
    })
}

pub(crate) fn apply(profile: &Path, image: &mut CartridgeImage) -> Result<(), Problem> {
    let choices = load(profile, image.sha256()).map_err(|error| {
        report_error!("read console settings: {error}");
        Problem::ReadSave
    })?;
    image.set_console(choices);
    Ok(())
}

pub(crate) fn save(
    profile: &Path,
    digest: [u8; 32],
    old: ConsoleChoices,
    next: ConsoleChoices,
) -> Result<(), WriteStateError> {
    let paths = paths(profile, digest)?;
    let _lock = paths.open_lock()?;
    if load(profile, digest)? != old {
        return Err(
            io::Error::new(io::ErrorKind::AlreadyExists, "console settings changed").into(),
        );
    }
    write_owned_state(&paths.data, &record(digest, next))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn console_settings_follow_a_linked_profile_but_never_a_linked_record() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path().join("real");
        let alias = temp.path().join("alias");
        fs::create_dir(&profile).unwrap();
        symlink(&profile, &alias).unwrap();
        let auto = ConsoleChoices::default();
        let game = [42; 32];
        assert_eq!(load(&alias, game).unwrap(), auto);
        let next = ConsoleChoices {
            tv: TvChoice::Pal,
            ..auto
        };
        save(&alias, game, auto, next).unwrap();
        assert_eq!(load(&profile, game).unwrap(), next);
        let other = [13; 32];
        symlink(
            paths(&profile, game).unwrap().data,
            paths(&alias, other).unwrap().data,
        )
        .unwrap();
        assert!(load(&alias, other).is_err());
    }

    #[test]
    fn seeded_reader_wrong_console_records_stay_in_place() {
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path();
        let game = [7; 32];
        let path = paths(profile, game).unwrap().data;
        let choices = ConsoleChoices::default();
        let good = record(game, choices);
        for sample in crate::reader_cases::samples() {
            let mut swapped = good.clone();
            swapped.swap(sample % 6, 7 + sample % 32);
            for bytes in [
                swapped,
                good[..sample % good.len()].to_vec(),
                good.repeat(2),
            ] {
                fs::write(&path, &bytes).unwrap();
                assert!(load(profile, game).is_err());
                assert!(save(profile, game, choices, choices).is_err());
                assert_eq!(fs::read(&path).unwrap(), bytes);
            }
        }
    }

    #[test]
    fn console_settings_bind_the_game_and_refuse_stale_or_damaged_records() {
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path();
        let game = [7; 32];
        let other = [8; 32];
        let auto = ConsoleChoices::default();
        let next = ConsoleChoices {
            save: SaveChip::LinearSram,
            tv: TvChoice::Mpal,
        };
        assert_eq!(load(profile, game).unwrap(), auto);
        assert_eq!(fs::read_dir(profile).unwrap().count(), 0);
        save(profile, game, auto, next).unwrap();
        assert!(save(profile, game, auto, auto).is_err());
        assert_eq!(load(profile, game).unwrap(), next);
        assert_eq!(load(profile, other).unwrap(), auto);
        let path = paths(profile, other).unwrap().data;
        let mut damaged = record(other, next);
        damaged[39] = 255;
        for bytes in [record(game, next), damaged, vec![0; 42]] {
            fs::write(&path, &bytes).unwrap();
            assert!(load(profile, other).is_err());
            assert!(save(profile, other, auto, next).is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }
}
