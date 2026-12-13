// SPDX-License-Identifier: GPL-3.0-or-later

//! Fingerprints the crate's sources for the snapshot schema (`src/snapshot.rs`):
//! a snapshot is restored only by a core built from the same sources.

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

fn sources(directory: &Path, files: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(directory)
        .expect("readable source directory")
        .map(|entry| entry.expect("readable source entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            sources(&path, files);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
}

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source = root.join("src");
    println!("cargo:rerun-if-changed={}", source.display());
    let mut files = Vec::new();
    sources(&source, &mut files);
    let mut hash = Sha256::new();
    for file in files {
        let relative = file.strip_prefix(root).expect("a file under the crate");
        // Separators and line endings must not change the fingerprint.
        let name = relative.to_string_lossy().replace('\\', "/");
        let text = std::fs::read_to_string(&file).expect("UTF-8 source");
        let text = text.replace("\r\n", "\n");
        hash.update((name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        hash.update((text.len() as u64).to_le_bytes());
        hash.update(text.as_bytes());
    }
    let digest: [u8; 32] = hash.finalize().into();
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    std::fs::write(out.join("snapshot_schema.rs"), format!("{digest:?}"))
        .expect("writable OUT_DIR");
}
