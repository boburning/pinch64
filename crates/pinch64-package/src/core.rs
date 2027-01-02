// SPDX-License-Identifier: GPL-3.0-or-later
//! The core keeps line tables in a separate .build-id directory on Linux.
//! MSVC targets use a deterministic linker map instead of a path-bearing PDB.

use crate::{
    EXPORT,
    build::{Artifacts, Build, registry_dir},
    check,
    inputs::{regular_files, sha256},
    json_bytes,
    notices::{self, Subject},
    output,
    platform::{CORE, Platform, SYMBOLS},
    runtime,
    stage::Stage,
    training,
};
use anyhow::{Context, Result, ensure};
use pinch64_ci::WEB;
use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub(crate) const PACKAGE: &[&str] = &["-p", "pinch64-libretro", "--features", "rdp"];
const MAP: &str = "pinch64_libretro.map";

fn flags(build: &mut Build<'_>, registry: Option<&str>) -> Result<()> {
    let windows = build.platform == Platform::Windows;
    let (mut rust, mut native) = if windows {
        (
            vec![
                "-Clinker=lld-link".into(),
                "-Clink-arg=/Brepro".into(),
                "-Clink-arg=/DEBUG:NONE".into(),
                "-Clink-arg=/MAP".into(),
                // LLD 20 to 23 key this order by symbol name while walking a map
                // of pointers, so private functions that share a name move.
                "-Clink-arg=/call-graph-profile-sort:no".into(),
            ],
            Vec::new(),
        )
    } else {
        (
            vec!["-Clink-arg=-Wl,--build-id=sha1".into()],
            vec!["-g1".into()],
        )
    };
    let mut maps = vec![
        (build.source.clone(), "/pinch64".to_owned()),
        (build.target.clone(), "/target".to_owned()),
        (build.home.clone(), "/cargo".to_owned()),
    ];
    if let Some(index) = registry {
        // The last matching Rust/GCC map wins. Clang chooses the longest match.
        let dir = Path::new("/cargo").join("registry").join("src").join(index);
        maps.push((build.source.join("vendor"), dir.display().to_string()));
    }
    for (root, label) in &maps {
        let path = root.to_str().context("non-UTF-8 build path")?;
        ensure!(
            !path.contains(char::is_whitespace),
            "use build and Cargo paths without spaces: {path}"
        );
        rust.push(format!("--remap-path-prefix={path}={label}"));
        native.push(format!(
            "{}-ffile-prefix-map={path}={label}",
            if windows { "/clang:" } else { "" }
        ));
    }
    build.set("RUSTFLAGS", rust.join(" "));
    build.set("CFLAGS", native.join(" "));
    if windows {
        build.set("CC", "clang-cl");
        build.set("CXX", "clang-cl");
        native.push("/EHsc".into());
    }
    build.set("CXXFLAGS", native.join(" "));
    build.set("PINCH64_COMMIT", &build.revision.commit);
    Ok(())
}

pub(crate) fn build_id(platform: Platform, library: &Path) -> Result<String> {
    if platform == Platform::Windows {
        return runtime::pe_key(&fs::read(library)?);
    }
    let notes = output(
        Command::new("readelf")
            .arg("-n")
            .arg(library)
            .env("LC_ALL", "C"),
    )?;
    let regex = Regex::new(r"Build ID: ([0-9a-f]{40})\b")?;
    let mut ids = regex.captures_iter(&notes);
    let id = ids.next().context("missing GNU build ID")?;
    ensure!(ids.next().is_none(), "expected only one GNU build ID");
    Ok(id[1].into())
}

pub(crate) fn symbols_path(platform: Platform, id: &str) -> String {
    match platform {
        Platform::Windows => format!("{}/{id}/{MAP}", platform.core_file()),
        Platform::Linux => format!(".build-id/{}/{}.debug", &id[..2], &id[2..]),
    }
}

fn split(build: &Build<'_>) -> Result<(PathBuf, PathBuf, String)> {
    let bin = build.target.join("release");
    let library = bin.join(if build.platform == Platform::Windows {
        build.platform.core_file()
    } else {
        "libpinch64_libretro.so"
    });
    let id = build_id(build.platform, &library)?;
    if build.platform == Platform::Windows {
        let files = regular_files(&bin)?;
        let mut maps = files
            .into_iter()
            .filter(|(_, p)| p.file_name().is_some_and(|v| v == MAP));
        let (_, map) = maps.next().context("missing core linker map")?;
        ensure!(maps.next().is_none(), "ambiguous core linker maps");
        return Ok((library, map, id));
    }
    let stripped = build.work.join(build.platform.core_file());
    let debug = build.work.join(format!("{}.debug", &id[2..]));
    check(
        Command::new("objcopy")
            .arg("--only-keep-debug")
            .arg(&library)
            .arg(&debug),
    )?;
    check(
        Command::new("objcopy")
            .arg("--strip-all")
            .arg(&library)
            .arg(&stripped),
    )?;
    Ok((stripped, debug, id))
}

fn archive_symbols(
    build: &Build<'_>,
    debug: &Path,
    id: &str,
    binary_sha: &str,
    path: &Path,
) -> Result<()> {
    let stage = Stage::new(build.work.join("symbols"))?;
    let name = symbols_path(build.platform, id);
    stage.copy(debug, &name)?;
    let record = json!({"format":SYMBOLS,"commit":build.revision.commit,"target":build.platform.target(),
        "core":build.platform.core_file(),"core_sha256":binary_sha,"build_id":id,"debug_file":name,"debug_sha256":sha256(debug)?});
    stage.put("SYMBOLS.json", json_bytes(&record)?)?;
    stage.pack(path, build.revision.epoch)
}

fn license_files(build: &Build<'_>, stage: &Stage, packages: &[Value]) -> Result<String> {
    notices::workspace(build, stage, "COPYING")?;
    let linked = notices::linked(build, packages, PACKAGE, false)?;
    let notices = notices::collect(build, stage, &linked)?;
    notices.write_sbom(
        stage,
        build.revision,
        Subject {
            name: "pinch64_libretro",
            file: build.platform.core_file(),
            kind: "library",
            license: "GPL-3.0-or-later",
        },
    )?;
    let platform = match build.platform {
        Platform::Windows => {
            "The core uses the Microsoft C and C++ runtimes and loads the system Vulkan loader at run time. These DLLs are not bundled. See runtime_floor.needed in MANIFEST.json for direct DLL imports."
        }
        Platform::Linux => {
            "The core loads the system Vulkan loader at run time and links the system C and C++ runtimes (glibc, libstdc++, libgcc_s) dynamically. The host supplies them. The GCC Runtime Library Exception covers libstdc++ and libgcc_s."
        }
    };
    let body = format!(
        include_str!("core.md.in"),
        rows = notices.rows,
        platform = platform,
        web = WEB,
        commit = build.revision.commit,
        export = EXPORT,
        renderer = build.revision.renderer
    );
    stage.put("THIRD_PARTY.md", body)?;
    Ok(notices.rustc)
}

fn command(platform: Platform) -> Vec<&'static str> {
    let mut args = vec!["build", "--locked", "--release"];
    args.extend_from_slice(PACKAGE);
    if platform == Platform::Linux {
        args.extend([
            "--config",
            "profile.release.debug=\"line-tables-only\"",
            "--config",
            "profile.release.strip=\"none\"",
        ]);
    }
    args
}

pub(crate) fn build(build: &mut Build<'_>, registry: Option<&str>, pgo: bool) -> Result<Artifacts> {
    flags(build, registry)?;
    let platform = build.platform;
    let windows = platform == Platform::Windows;
    let rev = build.revision;
    let args = command(platform);
    // Also check the graph on untrained pull requests. They must not make
    // the next release incompatible with the headless trainer.
    training::features(build, PACKAGE)?;
    let profile = if pgo {
        Some(training::train(build, &args)?)
    } else {
        None
    };
    // Omitting --target on this native build lets the maps reach proc macros.
    check(build.command("cargo").args(&args))?;
    let (library, debug, id) = split(build)?;
    let packages = build.metadata(&["--offline"])?;
    let stage = Stage::new(build.work.join("stage"))?;
    let file = platform.core_file();
    stage.copy(&library, file)?;
    stage.executable(file)?;
    stage.copy(
        &build
            .source
            .join("crates/pinch64-libretro/pinch64_libretro.info"),
        "pinch64_libretro.info",
    )?;
    let rustc = license_files(build, &stage, &packages)?;
    let mut files = BTreeMap::new();
    for (name, path) in regular_files(&stage.path)? {
        files.insert(name, sha256(&path)?);
    }
    let binary_sha = files[file].clone();
    let tool = |name: &str| build.version(name).unwrap_or_else(|_| "unavailable".into());
    let mut manifest = json!({
        "format":CORE,"commit":rev.commit,"parallel_rdp_export":rev.renderer,"source_date_epoch":rev.epoch,
        "target":platform.target(),"cargo_command":training::describe(&args),"rustc":rustc,"cargo":build.version("cargo")?,
        "cc":tool(build.get("CC","cc")),"cxx":tool(build.get("CXX","c++")),"ld":tool(if windows{"lld-link"}else{"ld"}),
        "packager":concat!("pinch64-package ",env!("CARGO_PKG_VERSION")),"compression":"flate2/zlib-rs",
        "runtime_floor":runtime::floor(platform,&library)?,"build_id":id,"missing_license_texts":[],"files":files
    });
    if let Some(profile) = profile {
        manifest["profile_guided"] = profile;
    }
    let rust = "path prefixes mapped to /pinch64, /target and /cargo";
    if windows {
        manifest["rustflags"] = json!(format!(
            "{rust}, lld-link /Brepro /DEBUG:NONE /call-graph-profile-sort:no, /MAP moved to the symbols archive"
        ));
        manifest["c_flags"] = json!(format!("{rust}, /EHsc for C++"));
        manifest["msvc_tools"] =
            json!(std::env::var("VCToolsVersion").unwrap_or_else(|_| "unavailable".into()));
        manifest["windows_sdk"] =
            json!(std::env::var("WindowsSDKVersion").unwrap_or_else(|_| "unavailable".into()));
    } else {
        manifest["rustflags"] = json!(format!("{rust}, line tables moved to the symbols archive"));
        manifest["c_flags"] = json!(format!("{rust}, -g1 moved to the symbols archive"));
        manifest["ldflags"] = json!("--build-id=sha1");
    }
    stage.manifest(&manifest)?;
    let base = platform.core_base(&rev.commit[..12]);
    let archive = build.work.join(format!("{base}.zip"));
    let symbols = build.work.join(format!("{base}-symbols.zip"));
    stage.pack(&archive, rev.epoch)?;
    archive_symbols(build, &debug, &id, &binary_sha, &symbols)?;
    println!("build id {id}, imports {}", manifest["runtime_floor"]);
    Ok(Artifacts {
        files: vec![archive, symbols],
        binary_sha,
        registry: registry_dir(&packages)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_core_features_without_instrumenting_the_final_library() {
        for platform in [Platform::Linux, Platform::Windows] {
            assert!(
                !command(platform)
                    .iter()
                    .any(|arg| matches!(*arg, "--lib" | "--bin" | "--bins" | "--all-targets"))
            );
        }
    }
}
