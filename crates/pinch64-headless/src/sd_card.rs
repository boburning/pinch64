// SPDX-License-Identifier: GPL-3.0-or-later

//! The SummerCart64 SD card image for cartridge diagnostics.

use pinch64_core::{Machine, SdCardImage};
use sha2::{Digest, Sha256};
use std::{io::Write, path::Path, sync::Arc};

/// The largest image read into memory. The core keeps the whole image.
const MAX_IMAGE_BYTES: u64 = 1 << 30;

pub(crate) struct Report {
    written_sectors: usize,
    /// SHA-256 of the image with the guest's writes applied.
    sha256: String,
    // Export errors can contain local paths. Only the outcome goes into JSON.
    export: Option<Result<(), String>>,
}

impl Report {
    pub(crate) fn json(&self) -> serde_json::Value {
        let mut card = serde_json::json!({
            "written_sectors": self.written_sectors,
            "sha256": self.sha256,
        });
        if let Some(result) = &self.export {
            card["written"] = result.is_ok().into();
        }
        card
    }

    pub(crate) fn print(&self) {
        println!("SD card written sectors {}", self.written_sectors);
        println!("SD card SHA-256 {}", self.sha256);
        if let Some(result) = &self.export {
            println!("SD card image written: {}", result.is_ok());
        }
    }

    pub(crate) fn export_error(self) -> Option<String> {
        self.export?.err()
    }
}

pub(crate) fn read(path: &Path) -> Result<SdCardImage, String> {
    let error = |detail: String| format!("SD card image {}: {detail}", path.display());
    let length = std::fs::metadata(path)
        .map_err(|source| error(source.to_string()))?
        .len();
    if length > MAX_IMAGE_BYTES {
        return Err(error(format!(
            "{length} bytes is larger than the {MAX_IMAGE_BYTES}-byte limit"
        )));
    }
    let bytes = std::fs::read(path).map_err(|source| error(source.to_string()))?;
    SdCardImage::new(Arc::from(bytes)).map_err(|source| error(source.to_string()))
}

pub(crate) fn same_file(input: &Path, output: &Path) -> bool {
    match (input.canonicalize(), output.canonicalize()) {
        (Ok(input), Ok(output)) => input == output,
        _ => false,
    }
}

/// Summarize the card and, with `out`, write the image with the guest's
/// writes applied to a file that must not exist yet.
pub(crate) fn report(machine: &Machine, out: Option<&Path>) -> Report {
    let image = machine
        .sd_card_image()
        .expect("an attached SummerCart64 board holds the card");
    let mut bytes = image.bytes().to_vec();
    let mut written_sectors = 0;
    for (sector, data) in machine.sd_card_written_sectors() {
        let start = sector as usize * data.len();
        bytes[start..start + data.len()].copy_from_slice(data);
        written_sectors += 1;
    }
    Report {
        written_sectors,
        sha256: crate::result::lower_hex(&Sha256::digest(&bytes)),
        export: out.map(|path| write_image(path, &bytes, "SD card output")),
    }
}

/// Write `bytes` to `out`, which must not exist yet; errors start with
/// `what`.
pub(crate) fn write_image(out: &Path, bytes: &[u8], what: &str) -> Result<(), String> {
    let error = |detail: String| format!("{what} {}: {detail}", out.display());
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(out)
        .map_err(|source| error(source.to_string()))?;
    if let Err(source) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        // This run created the file, so a partial copy is removed.
        let _ = std::fs::remove_file(out);
        return Err(error(source.to_string()));
    }
    Ok(())
}
