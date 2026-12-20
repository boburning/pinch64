// SPDX-License-Identifier: GPL-3.0-or-later

//! What the guest wrote to an inserted 64DD disk, for cartridge diagnostics.

use pinch64_core::Machine;
use sha2::{Digest, Sha256};
use std::path::Path;

pub(crate) struct Report {
    written_blocks: usize,
    /// SHA-256 of the NDD image with the guest's writes applied.
    sha256: String,
    // Export errors can contain local paths. Only the outcome goes into JSON.
    export: Option<Result<(), String>>,
}

impl Report {
    pub(crate) fn json(&self) -> serde_json::Value {
        let mut disk = serde_json::json!({
            "written_blocks": self.written_blocks,
            "sha256": self.sha256,
        });
        if let Some(result) = &self.export {
            disk["written"] = result.is_ok().into();
        }
        disk
    }

    pub(crate) fn print(&self) {
        println!("Disk written blocks {}", self.written_blocks);
        println!("Disk SHA-256 {}", self.sha256);
        if let Some(result) = &self.export {
            println!("Disk image written: {}", result.is_ok());
        }
    }

    pub(crate) fn export_error(self) -> Option<String> {
        self.export?.err()
    }
}

/// Summarize the inserted disk and, with `out`, write it as an NDD image
/// with the guest's writes applied to a file that must not exist yet.
pub(crate) fn report(machine: &Machine, out: Option<&Path>) -> Report {
    let (bytes, written_blocks) = machine
        .written_disk_image()
        .expect("a run with --disk holds the disk");
    Report {
        written_blocks,
        sha256: crate::result::lower_hex(&Sha256::digest(&bytes)),
        export: out.map(|path| crate::sd_card::write_image(path, &bytes, "disk output")),
    }
}
