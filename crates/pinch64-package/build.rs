// SPDX-License-Identifier: GPL-3.0-or-later

//! Identify the packager that actually ran. A caller may use a different
//! checkout for the player, or run an already built packaging executable.

#[path = "src/fingerprint.rs"]
mod fingerprint;

use std::path::Path;

fn main() -> anyhow::Result<()> {
    for (name, path) in [
        ("SRC", "src"),
        ("MANIFEST", "Cargo.toml"),
        ("BUILD", "build.rs"),
    ] {
        println!("cargo::rerun-if-changed={path}");
        let path = Path::new(path);
        let hash = if path.is_dir() {
            fingerprint::source_tree_sha256(path)?
        } else {
            fingerprint::sha256(path)?
        };
        println!("cargo::rustc-env=PINCH64_PACKAGER_{name}={hash}");
    }
    Ok(())
}
