// SPDX-License-Identifier: GPL-3.0-or-later

//! Compile the same modules at crate root. A nested module would change the
//! meaning of both crate:: imports and pub(in crate::...) visibility.

use quote::quote;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

#[path = "../../../crates/pinch64-core/build/layout.rs"]
mod layout;
#[path = "../../../crates/pinch64-core/build/research_cfg.rs"]
mod research_cfg;

const CORE: &str = "../../../crates/pinch64-core/src";

fn sources(path: &Path, files: &mut Vec<PathBuf>) {
    if path.is_dir() {
        for entry in fs::read_dir(path).unwrap() {
            sources(&entry.unwrap().path(), files);
        }
    } else if matches!(
        path.extension().and_then(|s| s.to_str()),
        Some("rs" | "c" | "h")
    ) {
        files.push(path.into());
    }
}

fn main() {
    println!(
        "cargo:rustc-check-cfg=cfg(feature, values(\"flat-runtime\", \"native-cpu\", \"native-rsp\", \"rdp-output-window\"))"
    );
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let modules = out.join("core");
    if modules.exists() {
        fs::remove_dir_all(&modules).unwrap();
    }
    fs::create_dir(&modules).unwrap();
    let fixture = "tests/fixtures/libdragon-ipl3-compat.z64";
    let source = Path::new(CORE).parent().unwrap().join(fixture);
    println!("cargo:rerun-if-changed={}", source.display());
    fs::create_dir_all(out.join("tests/fixtures")).unwrap();
    fs::copy(source, out.join(fixture)).unwrap();

    let mut files = Vec::new();
    for path in [CORE, "build.rs", "src", "../build.rs", "../src", "../csrc"] {
        println!("cargo:rerun-if-changed={path}");
        sources(Path::new(path), &mut files);
    }
    files.sort();
    let mut hash = Sha256::new_with_prefix(b"pinch64-hybrid-machine\0");
    let mut definitions = layout::Definitions::default();
    for file in files {
        let text = fs::read_to_string(&file).unwrap().replace("\r\n", "\n");
        let name = file.to_str().unwrap();
        for bytes in [name.as_bytes(), text.as_bytes()] {
            hash.update((bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        }
        if let Ok(path) = file.strip_prefix(CORE) {
            let name = path.to_str().unwrap();
            if !name
                .trim_end_matches(".rs")
                .split('/')
                .any(|p| p.ends_with("tests"))
            {
                let text = research_cfg::without_research_cfg(&text);
                definitions.add(&format!("src/{name}"), &text).unwrap();
            }
            let dest = modules.join(path);
            fs::create_dir_all(dest.parent().unwrap()).unwrap();
            if name == "lib.rs" {
                // The outer crate supplies its own docs and forbids unsafe.
                let root = syn::parse_file(&text).unwrap();
                let policy = root.attrs.iter().filter(|a| !a.path().is_ident("doc"));
                assert_eq!(
                    quote!(#(#policy)*).to_string(),
                    quote!(#![forbid(unsafe_code)]).to_string(),
                    "reconcile the core crate attributes with machine/src/lib.rs"
                );
                let items = root.items;
                fs::write(dest, quote!(#(#items)*).to_string()).unwrap();
            } else {
                fs::copy(&file, dest).unwrap();
            }
        }
    }
    let mut layout = Sha256::new_with_prefix(b"pinch64-hybrid-machine\0");
    layout.update(definitions.reached_from("SnapshotState").unwrap());
    for (file, state) in [("snapshot_schema.rs", hash), ("snapshot_layout.rs", layout)] {
        let bytes: [u8; 32] = state.finalize().into();
        fs::write(out.join(file), format!("{bytes:?}")).unwrap();
    }
}
