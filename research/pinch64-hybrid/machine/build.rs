// SPDX-License-Identifier: GPL-3.0-or-later

//! Compile the same modules at crate root. A nested module would change the
//! meaning of both crate:: imports and pub(in crate::...) visibility.

#[path = "build/bus.rs"]
mod bus;

use quote::quote;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

#[path = "../../../crates/pinch64-core/build/layout.rs"]
mod layout;

const CORE: &str = "../../../crates/pinch64-core/src";

// Keep one scheduler. Only in this private copy, let an explicitly owned
// cartridge use the C interpreter in place of a Rust burst. The extra host
// state lives with the page map, outside snapshots and guest state. Require
// each integration point to match exactly once when the core changes.
fn replace_once(source: &str, anchor: &str, replacement: &str) -> String {
    assert_eq!(
        source.matches(anchor).count(),
        1,
        "reconcile cartridge hook at {anchor}"
    );
    source.replace(anchor, replacement)
}

// Include private accessors after the module's inner docs and before its tests.
fn with_accessors(mut source: String, path: &str) -> String {
    let at = source
        .find("\nuse ")
        .unwrap_or_else(|| panic!("reconcile imports for {path}"));
    source.insert_str(
        at,
        &format!("\ninclude!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/src/{path}\"));\n"),
    );
    source
}

fn cartridge_hooks(mut source: String) -> String {
    for (anchor, replacement) in [
        // Rewind the log position with the active slice. Like the draft's
        // FlatMode, keep the position out of the canonical guest digest.
        (
            "pub(crate) struct FastState {",
            "pub(crate) struct FastState {\n    pub(crate) position: cartridge::Position,",
        ),
        (
            "profile: PROFILE,",
            "profile: PROFILE,\n            position: cartridge::Position::default(),",
        ),
        (
            "pub(crate) struct PageMap {",
            "pub(crate) struct PageMap {\n    research: Option<cartridge::Cpu>,",
        ),
        (
            "tlb_changed: false,",
            "tlb_changed: false,\n            research: None,",
        ),
        (
            "fn forget_mapped(&mut self) {",
            "fn forget_mapped(&mut self) {\n        if let Some(cpu) = &mut self.research { cpu.invalidate(); }",
        ),
        ("let PageMap {", "let PageMap {\n            research,"),
        (
            "let ran = rsp.run_untimed(words, arrived, &mut self.rsp_blocks);",
            "let ran = cartridge::rsp_words(self.fast_map.as_deref_mut(), rsp, words)
                .unwrap_or_else(|| rsp.run_untimed(words, arrived, &mut self.rsp_blocks));",
        ),
        (
            "let end = burst.run();",
            "let end = match research {
            Some(cpu) => cpu.run(&mut burst, &mut fast.position, self.replay.is_some() && left == 1),
            None => burst.run(),
        };",
        ),
        (
            "Progress::Used((end - now).min(budget))",
            "let charged = (end - now).min(budget);
            cartridge::idle(self, end - now, charged);
            Progress::Used(charged)",
        ),
        (
            "let stepped = self.step::<false, false>(None);",
            "let stepped = cartridge::step(self);",
        ),
    ] {
        source = replace_once(&source, anchor, replacement);
    }
    source.push_str("\npub(crate) mod cartridge;\n");
    source
}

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
        "cargo:rustc-check-cfg=cfg(feature, values(\"native-rsp\", \"compiled-cpu\", \"rdp-output-window\"))"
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
    for path in [
        CORE,
        "build.rs",
        "build",
        "src",
        "../build.rs",
        "../build",
        "../src",
        "../csrc",
        "../../../crates/pinch64-native/src",
        "../../../crates/pinch64-program/src/native_span.rs",
    ] {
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
        if file == Path::new("src/cartridge.rs") {
            definitions
                .add("src/reference/fast/cartridge.rs", &text)
                .unwrap();
        }
        if let Ok(path) = file.strip_prefix(CORE) {
            let name = path.to_str().unwrap();
            // The private FastState carries a position in the snapshot.
            // Resolve its layout from the same source that rustc sees.
            let text = if name == "reference/fast.rs" {
                cartridge_hooks(text)
            } else {
                text
            };
            if !name
                .trim_end_matches(".rs")
                .split('/')
                .any(|p| p.ends_with("tests"))
            {
                definitions.add(&format!("src/{name}"), &text).unwrap();
            }
            let dest = modules.join(path);
            let text = bus::instrument(name, text);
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
            } else if name == "reference.rs" {
                // Use the fetched word. Peeking at the PC again could see
                // different data or cause another translation or bus read.
                let source = replace_once(
                    &text,
                    "self.execute(instruction)",
                    "fast::cartridge::reference(self, instruction)",
                );
                fs::write(dest, with_accessors(source, "bus/reference.rs")).unwrap();
            } else if matches!(name, "machine.rs" | "hidden_rdram.rs") {
                fs::write(dest, text).unwrap();
            } else if name == "dp.rs" {
                // Compare the live and decoded output modes before committing
                // a restore. Extend only the borrowed record, never the DPC
                // or its snapshot layout.
                let source = replace_once(
                    &text,
                    "pub struct RdpStateRecord<'a> {",
                    "pub struct RdpStateRecord<'a> {\n    pub(crate) output: RdpOutput,",
                );
                let source = replace_once(
                    &source,
                    "Some(RdpStateRecord {",
                    "Some(RdpStateRecord {\n            output: self.output,",
                );
                fs::write(dest, with_accessors(source, "checkpoint/dp.rs")).unwrap();
            } else if name == "tlb.rs" {
                fs::write(dest, with_accessors(text, "checkpoint/tlb.rs")).unwrap();
            } else if name == "reference/fast.rs" {
                fs::write(dest, text).unwrap();
                fs::create_dir_all(modules.join("reference/fast")).unwrap();
                let source = fs::read_to_string("src/cartridge.rs").unwrap();
                fs::write(
                    modules.join("reference/fast/cartridge.rs"),
                    with_accessors(source, "bus/execute.rs"),
                )
                .unwrap();
            } else if matches!(
                name,
                "rsp.rs" | "rsp_divider.rs" | "rsp_vector.rs" | "sp_memory.rs"
            ) {
                fs::write(dest, with_accessors(text, &format!("rsp/{name}"))).unwrap();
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
