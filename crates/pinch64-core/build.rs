// SPDX-License-Identifier: GPL-3.0-or-later

//! Fingerprints the crate's sources and enabled features for the snapshot
//! schema (`src/snapshot.rs`): a snapshot is restored only by a core built
//! from the same sources with the same features.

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
    // Cargo runs build scripts in the package root. A shared target directory
    // can reuse the executable from another checkout, so never bake that
    // checkout's path into either the source walk or the rebuild trigger.
    let root = Path::new(".");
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
    // A feature may change which fields exist; Postcard's wire format is
    // stable within its major version.
    let mut features: Vec<_> = std::env::vars()
        .filter_map(|(name, _)| name.strip_prefix("CARGO_FEATURE_").map(str::to_owned))
        .collect();
    features.sort();
    for feature in features {
        hash.update((feature.len() as u64).to_le_bytes());
        hash.update(feature.as_bytes());
    }
    let digest: [u8; 32] = hash.finalize().into();
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    std::fs::write(out.join("snapshot_schema.rs"), format!("{digest:?}"))
        .expect("writable OUT_DIR");
}
