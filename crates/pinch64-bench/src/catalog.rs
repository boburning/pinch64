// SPDX-License-Identifier: GPL-3.0-or-later

//! Private associations with the pinned No-Intro export. SHA-1 alone can
//! suggest a candidate. M64 replay requires a direct, verified association.

use anyhow::{Result, ensure};
use md5::Md5;
use pinch64_artifacts::{cartridge::Cartridge, hash_hex};
use pinch64_catalog::{Manifest, Row, load_catalog};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use std::{collections::HashSet, path::Path};

pub(crate) struct Catalog {
    pub manifest: Manifest,
    pub rows: Vec<Row>,
}

/// Match the legacy checksums stored in the DAT. They are used only for
/// compatibility with the pinned export.
pub(crate) fn sha1(bytes: &[u8]) -> String {
    hash_hex(Sha1::digest(bytes))
}

impl Catalog {
    pub(crate) fn load() -> Result<Self> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let (manifest, rows) = load_catalog(&root)?;
        Ok(Self { manifest, rows })
    }

    /// Some bad dumps in the pinned DAT carry only a SHA-1.
    pub(crate) fn bad_digests(&self) -> HashSet<&str> {
        self.rows
            .iter()
            .filter(|row| row.status == "baddump")
            .flat_map(|row| [row.sha1.as_str(), row.sha256.as_str()])
            .filter(|s| !s.is_empty())
            .collect()
    }

    pub(crate) fn association(&self, image: &Cartridge, sha1: &str) -> Result<Option<Value>> {
        let mut matches = self
            .rows
            .iter()
            .filter(|row| row.sha1 == sha1 || row.sha256 == image.digest);
        let Some(row) = matches.next() else {
            return Ok(None);
        };
        ensure!(matches.next().is_none(), "ambiguous catalog match");
        ensure!(
            row.size == image.bytes.len().to_string()
                && (row.sha256.is_empty() || row.sha256 == image.digest)
                && (row.sha1.is_empty() || row.sha1 == sha1)
                && (row.md5.is_empty() || row.md5 == hash_hex(Md5::digest(&image.bytes)))
                && (row.crc.is_empty()
                    || row.crc == format!("{:08x}", crc32fast::hash(&image.bytes))),
            "conflicting catalog size or checksum"
        );
        Ok(Some(json!({
            "system":self.manifest.system_id,
            "dat_version":self.manifest.version,
            "dat_sha256":self.manifest.sha256,
            "archive_id":row.id,
            "image_sha256":image.digest,
            "result":if row.sha256.is_empty() {"candidate"} else {"direct"},
            "dump_status":if row.status.is_empty() {"unmarked"} else {&row.status},
        })))
    }
}
