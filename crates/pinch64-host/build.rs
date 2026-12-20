// SPDX-License-Identifier: GPL-3.0-or-later

//! Fingerprints the host code a session runs for its contract
//! (`src/session.rs`): this crate's sources and enabled features and, with
//! `rdp`, the renderer boundary's Rust sources. The renderer's native
//! sources have their own digest (`pinch64_rdp::SOURCE_DIGEST`).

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
    // Paths stay relative to the package root, as in pinch64-core's script,
    // so a checkout's location never changes the digest.
    let mut roots = vec![PathBuf::from("src")];
    let rdp = std::env::var_os("CARGO_FEATURE_RDP").is_some();
    if rdp {
        roots.push(PathBuf::from("../pinch64-rdp/src"));
    }
    let mut hash = Sha256::new();
    for root in &roots {
        println!("cargo:rerun-if-changed={}", root.display());
        let mut files = Vec::new();
        sources(root, &mut files);
        for file in files {
            // Separators and line endings must not change the fingerprint.
            let name = file.to_string_lossy().replace('\\', "/");
            let text = std::fs::read_to_string(&file).expect("UTF-8 source");
            let text = text.replace("\r\n", "\n");
            hash.update((name.len() as u64).to_le_bytes());
            hash.update(name.as_bytes());
            hash.update((text.len() as u64).to_le_bytes());
            hash.update(text.as_bytes());
        }
    }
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
    std::fs::write(out.join("host_build.rs"), format!("{digest:?}")).expect("writable OUT_DIR");
}
