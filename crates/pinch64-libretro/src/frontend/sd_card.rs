// SPDX-License-Identifier: GPL-3.0-or-later

//! The SD card of the SummerCart64 subsystem and the file in the frontend's
//! save directory that keeps what the guest writes to it.
//!
//! A card image is never written. What the guest writes to a card named
//! `<name>.img` goes to `<name>.pinch64-sd` in the save directory, in the
//! format of [`SdCardWrites::to_file`]: within [`SAVE_RUNS`] runs of a
//! change and when the content is unloaded. Each save replaces the
//! [file](SaveFile) whole. Loading the card again puts the file's
//! writes back before the console runs, so the card keeps its identity and
//! states saved in an earlier session still load. A file that holds writes
//! to another image, or that cannot be read, is left as it is, and the
//! card's writes are not saved. The player is told on screen.

use core::ffi::CStr;
use std::ffi::OsStr;
use std::path::Path;
use std::sync::Arc;

use pinch64_core::{SdCardImage, SdCardWrites};
use pinch64_host::CartridgeSession;

use super::disk::{SAVE_RUNS, path_of, read_bounded};
use super::save_file::{SaveFile, Warning};

/// The extension of a card's save file.
const SAVE_EXTENSION: &str = "pinch64-sd";

/// The card, where its writes are saved, and what was saved there.
pub(super) struct SdCard {
    image: SdCardImage,
    /// `None` without a save directory or a card name, or when the file
    /// there must be left as it is.
    file: Option<SaveFile>,
    saved: SdCardWrites,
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
    ) -> Result<(Self, Option<Warning>), String> {
        let image = SdCardImage::new(Arc::from(bytes)).map_err(|error| error.to_string())?;
        let path = path.map(path_of);
        let stem = path.as_deref().and_then(Path::file_stem);
        let (file, saved, warning) = open(saves, stem, &image);
        Ok((
            Self {
                image,
                file,
                saved,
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
    /// they were not saved, or not for certain.
    pub(super) fn save(&mut self, session: &CartridgeSession) -> Option<Warning> {
        self.file.as_ref()?;
        // Compare in place: copying a large card's writes on every check
        // would stall the run.
        if self.saved.matches(session.machine()) {
            return None;
        }
        self.keep(session.machine().sd_card_writes()?)
    }

    /// Put `writes` in the file, and remember them once they are there.
    fn keep(&mut self, writes: SdCardWrites) -> Option<Warning> {
        let file = self.file.as_mut()?;
        let (saved, warning) = file.write("the SD card", &writes.to_file(&self.image));
        if saved {
            self.saved = writes;
        }
        warning
    }

    /// Count a run, and save new writes every [`SAVE_RUNS`] runs.
    pub(super) fn after_run(&mut self, session: &CartridgeSession) -> Option<Warning> {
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
) -> (Option<SaveFile>, SdCardWrites, Option<Warning>) {
    let (Some(directory), Some(stem)) = (directory, stem) else {
        return (None, SdCardWrites::default(), None);
    };
    let mut name = stem.to_owned();
    name.push(".");
    name.push(SAVE_EXTENSION);
    let file = SaveFile::new(directory.join(name));
    let read = match read_bounded(file.target(), SdCardWrites::max_file_bytes(image)) {
        Ok(bytes) => SdCardWrites::from_file(image, &bytes).map_err(|error| error.to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(SdCardWrites::default()),
        Err(error) => Err(error.to_string()),
    };
    match read {
        Ok(saved) => (Some(file), saved, None),
        Err(reason) => (
            None,
            SdCardWrites::default(),
            Some(Warning::unsaved(format!(
                "Pinch64: {}: {reason}. The file is left as it is, and the SD card's writes will not be saved.\n",
                file.path().display()
            ))),
        ),
    }
}

/// Log `warning` about the card's writes, and tell the player on screen.
/// Call it without the frontend lock.
pub(super) fn report(warning: &Warning) {
    warning.report(
        c"SD card progress\nis not being saved.",
        c"SD card progress\nmay not survive a power cut.",
    );
}

#[cfg(test)]
mod tests {
    use super::super::save_file::Kind;
    use super::*;

    fn image() -> SdCardImage {
        SdCardImage::new(Arc::from(vec![7; 4 * 512])).unwrap()
    }

    #[test]
    fn writes_count_as_saved_once_they_are_in_the_file() {
        let directory = std::env::temp_dir().join(format!("p64-sd-keep-{}", std::process::id()));
        let blocked = directory.join("card.pinch64-sd/kept");
        std::fs::create_dir_all(&blocked).unwrap();
        let image = image();
        let mut card = SdCard {
            file: Some(SaveFile::new(directory.join("card.pinch64-sd"))),
            image: image.clone(),
            saved: SdCardWrites::default(),
            runs: 0,
        };
        // Sector 1, as the file format lays it out.
        let mut file = SdCardWrites::default().to_file(&image);
        file[40..44].copy_from_slice(&1u32.to_be_bytes());
        file.extend(1u32.to_be_bytes());
        file.extend([9; 512]);
        let writes = SdCardWrites::from_file(&image, &file).unwrap();
        assert_eq!(card.keep(writes.clone()).unwrap().kind, Kind::Unsaved);
        assert!(card.saved.is_empty());
        std::fs::remove_dir_all(directory.join("card.pinch64-sd")).unwrap();
        assert_eq!(card.keep(writes.clone()), None);
        assert_eq!(card.saved.to_file(&image), writes.to_file(&image));
        assert_eq!(
            std::fs::read(directory.join("card.pinch64-sd")).unwrap(),
            file
        );
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn a_missing_file_starts_empty_and_a_foreign_one_is_left_alone() {
        let directory = std::env::temp_dir().join(format!("p64-sd-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let image = image();
        let (file, saved, warning) = open(Some(&directory), Some(OsStr::new("card")), &image);
        assert_eq!(file.unwrap().path(), directory.join("card.pinch64-sd"));
        assert!(saved.is_empty() && warning.is_none());

        let other = SdCardImage::new(Arc::from(vec![0; 512])).unwrap();
        std::fs::write(
            directory.join("card.pinch64-sd"),
            SdCardWrites::default().to_file(&other),
        )
        .unwrap();
        let (file, _, warning) = open(Some(&directory), Some(OsStr::new("card")), &image);
        assert!(file.is_none());
        assert!(warning.unwrap().text.contains("another SD card image"));
        // No directory or no name: nothing is saved and nothing is said.
        assert!(open(None, Some(OsStr::new("card")), &image).0.is_none());
        assert!(open(Some(&directory), None, &image).2.is_none());
        std::fs::remove_dir_all(&directory).unwrap();
    }
}
