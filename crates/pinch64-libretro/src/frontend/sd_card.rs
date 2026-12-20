// SPDX-License-Identifier: GPL-3.0-or-later

//! The SD card of the SummerCart64 subsystem and the file in the frontend's
//! save directory that keeps what the guest writes to it.
//!
//! A card image is never written. What the guest writes to a card named
//! `<name>.img` goes to `<name>.pinch64-sd` in the save directory, in the
//! format of [`SdCardWrites::to_file`]: within [`SAVE_RUNS`] runs of a
//! change and when the content is unloaded. Each save replaces the file
//! whole, as a 64DD disk's does. Loading the card again puts the file's
//! writes back before the console runs, so the card keeps its identity and
//! states saved in an earlier session still load. A file that holds writes
//! to another image, or that cannot be read, is left as it is, and the
//! card's writes are not saved. The player is told on screen.

use core::ffi::CStr;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use pinch64_core::{SdCardImage, SdCardWrites};
use pinch64_host::CartridgeSession;

use super::disk::{SAVE_RUNS, path_of, read_bounded, replace_file};
use super::{environment, notify_warning, warn_text};

/// The extension of a card's save file.
const SAVE_EXTENSION: &str = "pinch64-sd";

/// The card, where its writes are saved, and what was saved there.
pub(super) struct SdCard {
    image: SdCardImage,
    /// `None` without a save directory or a card name, or when the file
    /// there must be left as it is.
    file: Option<PathBuf>,
    saved: SdCardWrites,
    /// Whether the last save failed and was reported, so a failure that
    /// repeats is reported once.
    failing: bool,
    runs: u32,
}

impl SdCard {
    /// The card in `bytes`, the content at `path`, with the writes its
    /// save file in `saves` holds. The warning names a save file that is
    /// left as it is.
    pub(super) fn read(
        bytes: &[u8],
        path: Option<&CStr>,
        saves: Option<&Path>,
    ) -> Result<(Self, Option<String>), String> {
        let image = SdCardImage::new(Arc::from(bytes)).map_err(|error| error.to_string())?;
        let path = path.map(path_of);
        let stem = path.as_deref().and_then(Path::file_stem);
        let (file, saved, warning) = open(saves, stem, &image);
        Ok((
            Self {
                image,
                file,
                saved,
                failing: false,
                runs: 0,
            },
            warning,
        ))
    }

    /// Whether the card's writes go to a save file.
    pub(super) fn saves(&self) -> bool {
        self.file.is_some()
    }

    pub(super) fn image(&self) -> &SdCardImage {
        &self.image
    }

    /// What the guest wrote in earlier sessions, as the save file held.
    pub(super) fn saved(&self) -> &SdCardWrites {
        &self.saved
    }

    /// Save the session's writes if they changed. The warning says why
    /// they were not saved.
    pub(super) fn save(&mut self, session: &CartridgeSession) -> Option<String> {
        let file = self.file.as_ref()?;
        // Compare in place: copying a large card's writes on every check
        // would stall the run.
        if self.saved.matches(session.machine()) {
            return None;
        }
        let writes = session.machine().sd_card_writes()?;
        match replace_file(file, &writes.to_file(&self.image)) {
            Ok(()) => {
                self.saved = writes;
                self.failing = false;
                None
            }
            Err(error) => (!std::mem::replace(&mut self.failing, true)).then(|| {
                format!(
                    "Pinch64: the SD card's writes were not saved to {}: {error}\n",
                    file.display()
                )
            }),
        }
    }

    /// Count a run, and save new writes every [`SAVE_RUNS`] runs.
    pub(super) fn after_run(&mut self, session: &CartridgeSession) -> Option<String> {
        self.runs += 1;
        if self.runs < SAVE_RUNS {
            return None;
        }
        self.runs = 0;
        self.save(session)
    }
}

/// The save file for `image`, whose content file is named `stem`, in
/// `directory`, and what it holds. The warning names a file that is left
/// as it is.
fn open(
    directory: Option<&Path>,
    stem: Option<&OsStr>,
    image: &SdCardImage,
) -> (Option<PathBuf>, SdCardWrites, Option<String>) {
    let (Some(directory), Some(stem)) = (directory, stem) else {
        return (None, SdCardWrites::default(), None);
    };
    let mut name = stem.to_owned();
    name.push(".");
    name.push(SAVE_EXTENSION);
    let file = directory.join(name);
    let read = match read_bounded(&file, SdCardWrites::max_file_bytes(image)) {
        Ok(bytes) => SdCardWrites::from_file(image, &bytes).map_err(|error| error.to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(SdCardWrites::default()),
        Err(error) => Err(error.to_string()),
    };
    match read {
        Ok(saved) => (Some(file), saved, None),
        Err(reason) => (
            None,
            SdCardWrites::default(),
            Some(format!(
                "Pinch64: {}: {reason}. The file is left as it is, and the SD card's writes will not be saved.\n",
                file.display()
            )),
        ),
    }
}

/// Log `warning`, which says that the card's writes are not saved, and
/// tell the player on screen. Call it without the frontend lock.
pub(super) fn report(warning: &str) {
    warn_text(warning);
    if let Some(environment) = environment() {
        notify_warning(environment, c"SD card progress\nis not being saved.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image() -> SdCardImage {
        SdCardImage::new(Arc::from(vec![7; 4 * 512])).unwrap()
    }

    #[test]
    fn a_missing_file_starts_empty_and_a_foreign_one_is_left_alone() {
        let directory = std::env::temp_dir().join(format!("p64-sd-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let image = image();
        let (file, saved, warning) = open(Some(&directory), Some(OsStr::new("card")), &image);
        assert_eq!(file, Some(directory.join("card.pinch64-sd")));
        assert!(saved.is_empty() && warning.is_none());

        let other = SdCardImage::new(Arc::from(vec![0; 512])).unwrap();
        std::fs::write(
            directory.join("card.pinch64-sd"),
            SdCardWrites::default().to_file(&other),
        )
        .unwrap();
        let (file, _, warning) = open(Some(&directory), Some(OsStr::new("card")), &image);
        assert_eq!(file, None);
        assert!(warning.unwrap().contains("another SD card image"));
        // No directory or no name: nothing is saved and nothing is said.
        assert!(open(None, Some(OsStr::new("card")), &image).0.is_none());
        assert!(open(Some(&directory), None, &image).2.is_none());
        std::fs::remove_dir_all(&directory).unwrap();
    }
}
