// SPDX-License-Identifier: GPL-3.0-or-later

//! Builds the pinned paraLLEl-RDP standalone export and the Pinch64 C ABI shim.
//!
//! The source and include lists come from upstream's own `config.mk`, so a pin
//! update follows the exported manifest instead of a second hand-kept list.
//!
//! The export's own `parallel-rdp/shaders/slangmosh.hpp` came from an unrecorded
//! generator. Pinch64 embeds a pinned bank from `generated/`, regenerated from
//! recorded inputs (see `docs/DEPENDENCIES.md`). Upstream includes the bank as
//! `"shaders/slangmosh.hpp"` relative to each source file, so the export's
//! `parallel-rdp/` sources are staged in `OUT_DIR` beside the regenerated bank.
//! The staged Granite sources use the local instance-dispatch patch and pinned
//! Volk input. The upstream submodule remains unmodified.

use sha2::{Digest, Sha256};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

const UPSTREAM: &str = "../../third_party/parallel-rdp-standalone";
const PREFIX: &str = "$(PARALLEL_RDP_IMPLEMENTATION)/";

fn main() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("Cargo sets this"));
    let upstream = manifest.join(UPSTREAM);
    let config = upstream.join("config.mk");
    let config_text = fs::read_to_string(&config).unwrap_or_else(|error| {
        panic!(
            "cannot read {}: {error}. Fetch the pinned source with \
             `git submodule update --init third_party/parallel-rdp-standalone`.",
            config.display()
        )
    });
    // Cargo scans a directory recursively, covering headers, COMMIT and sources
    // added to the wildcard directory by a pin update. The compiled shader bank
    // is the committed one below, not the export's.
    println!("cargo:rerun-if-changed={}", upstream.display());
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let storage32 = target_os == "android" && cfg!(feature = "android-storage32");
    println!("cargo:rustc-check-cfg=cfg(pinch64_storage32)");
    let (bank, expected_bank) = if storage32 {
        println!("cargo:rustc-cfg=pinch64_storage32");
        // Developer comparison for #12. A build embeds just one bank.
        if android_trial("PINCH64_ANDROID_SHADER_TRIAL") {
            (
                "generated/storage32-trial.hpp",
                "03bf8ced80816c33764b9d7091434fb4ef848691861993755198cc031ddd6e90",
            )
        } else {
            (
                "generated/storage32.hpp",
                "924fee08483c3592f449b01c75e6969ccce57141c5c3b9c145136306d4401dac",
            )
        }
    } else {
        (
            "generated/slangmosh.hpp",
            "d3e99b8ca44405d260c031a91917fd5da077b4c520089d3f6546548f685dab01",
        )
    };
    println!("cargo:rerun-if-changed={bank}");
    println!("cargo:rerun-if-changed=native/shim.cpp");
    println!("cargo:rerun-if-changed=native/shim.h");
    println!("cargo:rerun-if-changed=native/capabilities.hpp");
    let volk = manifest.join("native/volk");
    println!("cargo:rerun-if-changed={}", volk.display());
    let renderer_patches = [
        "native/host-texture-block.patch",
        "native/continuation.patch",
        "native/texture-load-tile-state.patch",
        "native/host-import.patch",
        "native/vi-staging-allocation.patch",
        "native/repeat-scanout.patch",
        "native/vi-deinterlace.patch",
        "native/llvmpipe-shader.patch",
        "native/upload-only.patch",
        "native/indirect-update.patch",
        "native/snapshot-readback.patch",
        "native/queued-render-pass.patch",
        "native/frontend-workers.patch",
        "native/command-ring-wait.patch",
        "native/command-batch.patch",
        "native/cycle1-texel1.patch",
        "native/mirror-read-pages.patch",
        "native/cold-rasterizer.patch",
    ];
    let granite_patches = [
        "native/host-texture-allocation.patch",
        "native/empty-render-pass-attachments.patch",
        "native/instance-table.patch",
        "native/checked-readback.patch",
        "native/imported-address.patch",
        "native/queued-compute-pipeline.patch",
        "native/legacy-host-query-reset.patch",
        "native/drain-idle.patch",
    ];

    let staging = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets this"));
    let renderer = stage_renderer(
        &upstream.join("parallel-rdp"),
        &manifest.join(bank),
        &staging.join("parallel-rdp"),
    );
    // The submodule can be checked out as CRLF on Windows independently of
    // Pinch64's attributes. Match the patches against staged LF sources.
    for file in [
        "rdp_common.hpp",
        "command_ring.hpp",
        "command_ring.cpp",
        "worker_thread.hpp",
        "rdp_device.hpp",
        "rdp_device.cpp",
        "rdp_renderer.hpp",
        "rdp_renderer.cpp",
        "video_interface.hpp",
        "video_interface.cpp",
    ] {
        normalize_source(&renderer.join(file));
    }
    apply_patches(&manifest, &renderer, "-p1", &renderer_patches);
    apply_patches(
        &manifest,
        &renderer,
        "-p1",
        &[
            "native/host-tile-overlap.patch",
            "native/rdram-readback.patch",
            "native/render-pass-count.patch",
            "native/upscaled-hidden.patch",
            "native/upscaled-allocation.patch",
            "native/scratch-reuse.patch",
            "native/instance-reuse.patch",
            "native/queued-mirror-upload.patch",
            "native/prepared-pipelines.patch",
            "native/frontend-fences.patch",
            "native/mirror-load-tail.patch",
            "native/mirror-host-writes.patch",
        ],
    );

    let granite = staging.join("vulkan");
    if granite.exists() {
        fs::remove_dir_all(&granite).expect("remove previous Granite staging");
    }
    stage_granite(&upstream.join("vulkan"), &granite);
    apply_patches(&manifest, &granite, "-p2", &granite_patches);

    apply_patches(&manifest, &staging, "-p1", &["native/host-flush.patch"]);
    apply_patches(&manifest, &staging, "-p1", &["native/device-profile.patch"]);

    if storage32 {
        apply_patches(&manifest, &renderer, "-p1", &["native/storage32.patch"]);
        if env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("aarch64") {
            // Include the helper in the staged source digest for this target.
            println!("cargo:rerun-if-changed=native/masked_copy.hpp");
            fs::copy(
                manifest.join("native/masked_copy.hpp"),
                renderer.join("masked_copy.hpp"),
            )
            .expect("stage the Android readback helper");
            apply_patches(
                &manifest,
                &renderer,
                "-p1",
                &["native/arm64-readback.patch"],
            );
            if android_trial("PINCH64_ANDROID_LITERAL_TRIAL") {
                assert_eq!(
                    bank, "generated/storage32-trial.hpp",
                    "the literal trial requires PINCH64_ANDROID_SHADER_TRIAL=1"
                );
                // The patch identifies the rasterizer by its exact bytes in this bank.
                let shader = fs::read_to_string(manifest.join(bank)).expect("read shader bank");
                assert!(shader.contains(
                    "this->rasterizer = device.request_program(spirv_bank + 189342, 267492, &layout);"
                ));
                println!("cargo:rerun-if-changed=native/literal_rasterizer.hpp");
                fs::copy(
                    manifest.join("native/literal_rasterizer.hpp"),
                    renderer.join("literal_rasterizer.hpp"),
                )
                .expect("stage the Android literal trial");
                apply_patches(
                    &manifest,
                    &staging,
                    "-p1",
                    &["native/literal-rasterizer.patch"],
                );
            }
            if android_trial("PINCH64_ANDROID_DIRECT_TRIAL") {
                apply_patches(
                    &manifest,
                    &renderer,
                    "-p1",
                    &["native/direct-commands.patch"],
                );
            }
        }
    }

    let upstream_renderer = upstream.join("parallel-rdp");
    let upstream_granite = upstream.join("vulkan");
    let upstream_volk = upstream.join("volk");
    let restage = |paths: Vec<PathBuf>| -> Vec<PathBuf> {
        paths
            .into_iter()
            .map(|path| {
                for (source, selected) in [
                    (&upstream_renderer, &renderer),
                    (&upstream_granite, &granite),
                    (&upstream_volk, &volk),
                ] {
                    if let Ok(relative) = path.strip_prefix(source) {
                        return selected.join(relative);
                    }
                }
                path
            })
            .collect()
    };
    let cxx_sources = restage(make_list(
        &config_text,
        "PARALLEL_RDP_SOURCES_CXX",
        &upstream,
    ));
    let c_sources = restage(make_list(&config_text, "PARALLEL_RDP_SOURCES_C", &upstream));
    let includes = restage(make_list(
        &config_text,
        "PARALLEL_RDP_INCLUDE_DIRS",
        &upstream,
    ));
    assert!(
        cxx_sources.len() > 10 && c_sources.len() == 1 && includes.len() == 5,
        "unexpected paraLLEl-RDP config.mk layout: {} C++ sources, {} C sources, {} include dirs",
        cxx_sources.len(),
        c_sources.len(),
        includes.len()
    );

    fingerprint(
        &[
            ("out", staging.as_path()),
            ("upstream", upstream.as_path()),
            ("crate", manifest.as_path()),
        ],
        includes
            .iter()
            .chain(&cxx_sources)
            .chain(&c_sources)
            .cloned()
            .chain(
                [
                    "native/shim.cpp",
                    "native/shim.h",
                    "native/capabilities.hpp",
                ]
                .into_iter()
                .map(|path| manifest.join(path)),
            ),
        &staging.join("source_digest.rs"),
        expected_bank,
    );

    let mut c = cc::Build::new();
    c.files(&c_sources).includes(&includes).warnings(false);
    let mut cxx = cc::Build::new();
    cxx.cpp(true)
        .std("c++17")
        .files(&cxx_sources)
        .file("native/shim.cpp")
        .includes(&includes)
        .include("native")
        // Upstream warnings are not Pinch64 diagnostics.
        .warnings(false);
    if storage32 {
        cxx.define("PINCH64_RDP_STORAGE32", None);
    }
    if target_os == "windows" {
        c.define("VK_USE_PLATFORM_WIN32_KHR", None);
        cxx.define("VK_USE_PLATFORM_WIN32_KHR", None);
    }
    // A libretro core exports only C symbols, so on Android it links the
    // NDK's C++ runtime statically and ships no libc++_shared.so. A module
    // that already links c++_shared, such as a Qt for Android app, must not
    // add a second runtime: setting cc's CXXSTDLIB (for example
    // CXXSTDLIB=c++_shared) keeps cc's choice instead.
    let static_cxx = target_os == "android" && !cxx_stdlib_overridden();
    if static_cxx {
        cxx.cpp_link_stdlib(None);
    }
    c.compile("pinch64_volk");
    cxx.compile("pinch64_parallel_rdp");

    // config.mk: -pthread, plus -ldl off Windows (volk loads the Vulkan loader
    // at run time). Bionic has no separate pthread library; the standard
    // library already links its libdl.
    match target_os.as_str() {
        "windows" => println!("cargo:rustc-link-lib=winmm"),
        "android" => {
            if static_cxx {
                println!("cargo:rustc-link-lib=static:-bundle=c++_static");
                println!("cargo:rustc-link-lib=static:-bundle=c++abi");
            }
        }
        _ => {
            println!("cargo:rustc-link-lib=pthread");
            println!("cargo:rustc-link-lib=dl");
        }
    }
}

/// Writes the SHA-256 of every file the renderer is compiled from to
/// `digest`: each listed file, and every file under each listed directory,
/// once, after staging and patches, with CRLF read as LF. Each file is named
/// relative to the first root that holds it, so a checkout's location never
/// changes the digest. Compiler, flags and Vulkan driver are not included,
/// and the crate's Rust sources count in `pinch64-host`'s build digest, so a
/// change to them does not compile the renderer again.
fn fingerprint(
    roots: &[(&str, &Path)],
    paths: impl Iterator<Item = PathBuf>,
    digest: &Path,
    expected_bank: &str,
) {
    fn hex(bytes: &[u8]) -> String {
        use std::fmt::Write;
        let mut text = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            write!(text, "{byte:02x}").unwrap();
        }
        text
    }
    fn walk(path: &Path, files: &mut Vec<PathBuf>) {
        if path.is_dir() {
            for entry in fs::read_dir(path).expect("readable renderer directory") {
                walk(&entry.expect("readable renderer entry").path(), files);
            }
        } else {
            files.push(path.to_path_buf());
        }
    }
    let mut named = std::collections::BTreeMap::new();
    for path in paths {
        let mut files = Vec::new();
        walk(&path, &mut files);
        for file in files {
            let (label, relative) = roots
                .iter()
                .find_map(|(label, root)| {
                    file.strip_prefix(root)
                        .ok()
                        .map(|relative| (label, relative))
                })
                .expect("a renderer file under a known root");
            let name = format!("{label}/{}", relative.to_string_lossy().replace('\\', "/"));
            named.insert(name, file);
        }
    }
    let mut hash = Sha256::new();
    for (name, file) in named {
        let bytes = fs::read(&file).expect("readable renderer file");
        let mut text = Vec::with_capacity(bytes.len());
        for (index, &byte) in bytes.iter().enumerate() {
            if !(byte == b'\r' && bytes.get(index + 1) == Some(&b'\n')) {
                text.push(byte);
            }
        }
        if name == "out/parallel-rdp/shaders/slangmosh.hpp" {
            // The limits in src/policy.rs were checked against this bank.
            let bank = hex(&Sha256::digest(&text));
            assert_eq!(
                bank, expected_bank,
                "review RDP device requirements against the new shader bank"
            );
            println!("cargo:rustc-env=PINCH64_RDP_SHADER_BANK={bank}");
        }
        hash.update((name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        hash.update((text.len() as u64).to_le_bytes());
        hash.update(&text);
    }
    let digest_bytes = hash.finalize();
    println!("cargo:rustc-env=PINCH64_RDP_SOURCE={}", hex(&digest_bytes));
    let value: [u8; 32] = digest_bytes.into();
    fs::write(digest, format!("{value:?}")).expect("writable OUT_DIR");
}

fn android_trial(name: &str) -> bool {
    println!("cargo:rerun-if-env-changed={name}");
    match env::var(name) {
        Err(env::VarError::NotPresent) => false,
        Ok(value) if value == "1" => true,
        _ => panic!("unset {name} or set it to 1"),
    }
}

/// Whether one of the variables cc reads for the C++ runtime is set.
fn cxx_stdlib_overridden() -> bool {
    let target = env::var("TARGET").unwrap_or_default();
    [
        format!("CXXSTDLIB_{target}"),
        format!("CXXSTDLIB_{}", target.replace('-', "_")),
        "TARGET_CXXSTDLIB".to_owned(),
        "CXXSTDLIB".to_owned(),
    ]
    .iter()
    .any(|name| {
        println!("cargo:rerun-if-env-changed={name}");
        env::var_os(name).is_some()
    })
}

fn normalize_source(path: &Path) {
    let source = fs::read_to_string(path).expect("read staged native source");
    if source.contains("\r\n") {
        fs::write(path, source.replace("\r\n", "\n")).expect("normalize staged native source");
    }
}

/// Stage Vulkan sources beside their matching Granite headers. A source's
/// quoted includes must see the same class layouts as the RDP and shim do.
fn stage_granite(source: &Path, destination: &Path) {
    fs::create_dir_all(destination).expect("create Granite staging directory");
    for entry in fs::read_dir(source).expect("export Granite directory") {
        let entry = entry.expect("readable directory");
        let path = entry.path();
        let staged = destination.join(entry.file_name());
        if path.is_dir() {
            stage_granite(&path, &staged);
        } else {
            fs::copy(&path, &staged).expect("stage Granite file");
            if matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("cpp" | "hpp")
            ) {
                normalize_source(&staged);
            }
        }
    }
}

fn apply_patches(manifest: &Path, staged: &Path, strip_prefix: &str, patches: &[&str]) {
    for patch in patches {
        println!("cargo:rerun-if-changed={patch}");
    }
    let status = Command::new("git")
        .current_dir(staged)
        // OUT_DIR may be under the Pinch64 working tree. Apply to the staged
        // export without Git discovering or consulting that index.
        .env(
            "GIT_CEILING_DIRECTORIES",
            staged.parent().expect("staging parent"),
        )
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .args([
            "apply",
            "--no-index",
            "--whitespace=error-all",
            strip_prefix,
        ])
        .args(patches.iter().map(|patch| manifest.join(patch)))
        .status()
        .expect("Git is needed to apply the pinned paraLLEl-RDP patches");
    assert!(status.success(), "paraLLEl-RDP patch failed");
}

/// Copies the export's top-level renderer sources and headers into `staged`, with
/// the regenerated bank as `staged/shaders/slangmosh.hpp`, and returns `staged`.
fn stage_renderer(source: &Path, bank: &Path, staged: &Path) -> PathBuf {
    let shaders = staged.join("shaders");
    if staged.exists() {
        fs::remove_dir_all(staged).expect("remove previous staging");
    }
    fs::create_dir_all(&shaders).expect("create staging directory");
    for entry in fs::read_dir(source).expect("export renderer directory") {
        let path = entry.expect("readable directory").path();
        if path.is_file() {
            fs::copy(&path, staged.join(path.file_name().expect("file name")))
                .expect("stage renderer file");
        }
    }
    fs::copy(bank, shaders.join("slangmosh.hpp")).expect("stage regenerated shader bank");
    staged.to_path_buf()
}

/// Collects one Make variable's continued value, expanding the source wildcard.
fn make_list(config: &str, variable: &str, upstream: &Path) -> Vec<PathBuf> {
    let mut lines = config.lines();
    let mut value = String::new();
    for line in lines.by_ref() {
        if let Some(rest) = line.trim_start().strip_prefix(variable)
            && let Some(rest) = rest.trim_start().strip_prefix(":=")
        {
            value.push_str(rest);
            break;
        }
    }
    let mut continued = value.trim_end().ends_with('\\');
    while continued {
        let Some(line) = lines.next() else { break };
        value.push(' ');
        value.push_str(line);
        continued = line.trim_end().ends_with('\\');
    }
    let mut paths = Vec::new();
    for token in value.split_whitespace() {
        let token = token.trim_start_matches("-I");
        // `$(wildcard` opens a function whose pattern is the next token.
        if token == "$(wildcard" {
            continue;
        }
        let token = token.trim_end_matches(')');
        let Some(relative) = token.strip_prefix(PREFIX) else {
            continue;
        };
        if let Some(directory) = relative.strip_suffix("/*.cpp") {
            let mut found: Vec<_> = fs::read_dir(upstream.join(directory))
                .expect("wildcard directory exists")
                .map(|entry| entry.expect("readable directory").path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "cpp"))
                .collect();
            found.sort();
            paths.extend(found);
        } else {
            paths.push(upstream.join(relative));
        }
    }
    paths
}
