// SPDX-License-Identifier: GPL-3.0-or-later

//! Fingerprints for the snapshot header (`src/snapshot.rs`): one of the
//! crate's sources and enabled features, which identifies the build, and one
//! of the definitions that decide the snapshot's layout.

#[path = "build/layout.rs"]
mod layout;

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
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build");
    let mut files = Vec::new();
    sources(&source, &mut files);
    let mut hash = Sha256::new();
    let mut definitions = layout::Definitions::default();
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
        let text = without_research_cfg(&text);
        // Tests define types and constants of their own.
        let mut parts = name.trim_end_matches(".rs").split('/');
        if !parts.any(|part| part.ends_with("tests")) {
            definitions
                .add(&name, &text)
                .unwrap_or_else(|error| panic!("{name}: {error}"));
        }
    }
    // A feature may change which fields exist; Postcard's wire format is
    // stable within its major version.
    let mut features: Vec<_> = std::env::vars()
        .filter_map(|(name, _)| name.strip_prefix("CARGO_FEATURE_").map(str::to_owned))
        .collect();
    features.sort();
    let layout = definitions
        .reached_from("SnapshotState")
        .unwrap_or_else(|error| panic!("snapshot layout: {error}"));
    for feature in features {
        hash.update((feature.len() as u64).to_le_bytes());
        hash.update(feature.as_bytes());
    }
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let write = |name: &str, text: String| {
        std::fs::write(out.join(name), text).expect("writable OUT_DIR");
    };
    let digest = |hash: Sha256| <[u8; 32]>::from(hash.finalize());
    write("snapshot_schema.rs", format!("{:?}", digest(hash)));
    write(
        "snapshot_layout.rs",
        format!("{:?}", digest(Sha256::new_with_prefix(&layout))),
    );
    // To see what the layout covers, or why it changed.
    write("snapshot_layout.txt", layout);
}

/// The layout follows no `cfg`. The research runtime has one on its modules,
/// on imports and on one snapshot field, so show only what this build compiles.
fn without_research_cfg(text: &str) -> String {
    const CFG: &str = "#[cfg(feature = \"flat-runtime\")]";
    let built = std::env::var_os("CARGO_FEATURE_FLAT_RUNTIME").is_some();
    let mut shown = String::with_capacity(text.len());
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        // Imports and the field, all on one line.
        let one_line = lines.peek().is_some_and(|next| {
            next.ends_with(';') || next.trim_start().starts_with("flat_mode: crate::")
        });
        if line.trim() == CFG && (built || one_line) {
            if !built {
                lines.next();
            }
            continue;
        }
        shown.push_str(line);
        shown.push('\n');
    }
    shown
}
