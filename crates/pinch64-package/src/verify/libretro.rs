// SPDX-License-Identifier: GPL-3.0-or-later

use super::{probe::Boot, single, wait};
use crate::{
    archive, core,
    inputs::{field, regular_files, sha256},
    output,
    platform::{CORE, Platform, SYMBOLS},
};
use anyhow::{Context, Result, ensure};
use pinch64_ci::valid_sha;
use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

#[derive(clap::Args)]
pub struct CheckLibretro {
    /// Locally built libretro ZIP.
    #[arg(required_unless_present = "built", conflicts_with = "built")]
    archive: Option<PathBuf>,
    /// Check the matching debug symbols and locate retro_run.
    #[arg(long, requires = "archive")]
    symbols: Option<PathBuf>,
    /// Require exactly one package and its symbols archive in this directory.
    #[arg(long)]
    built: Option<PathBuf>,
    /// Boot the public smoke cartridge and check SRAM, optionally checking video.
    #[arg(long, value_enum)]
    boot: Option<Boot>,
}

fn validate(dir: &Path, platform: Platform) -> Result<Value> {
    let info: Value = serde_json::from_slice(&fs::read(dir.join("MANIFEST.json"))?)?;
    ensure!(
        info["format"] == CORE
            && info["target"] == platform.target()
            && valid_sha(field(&info, "commit")?),
        "invalid libretro package identity"
    );
    ensure!(
        info["missing_license_texts"] == json!([]),
        "missing license files or license check"
    );
    let files = info["files"]
        .as_object()
        .context("missing file inventory")?;
    for name in [
        "SBOM.cdx.json",
        "THIRD_PARTY.md",
        platform.core_file(),
        "pinch64_libretro.info",
        "COPYING",
        "COPYING.md",
    ] {
        ensure!(files.contains_key(name), "package lacks {name}");
    }
    let entries = regular_files(dir)?;
    ensure!(
        entries.len() == files.len() + 1,
        "archive inventory differs from manifest"
    );
    for (name, path) in entries {
        if name != "MANIFEST.json" {
            ensure!(
                info["files"][&name] == sha256(&path)?,
                "SHA-256 mismatch for {name}"
            );
        }
    }
    Ok(info)
}

fn hex(text: &str) -> Result<u64> {
    Ok(u64::from_str_radix(text.trim_start_matches("0x"), 16)?)
}

// Read independently of the producer's PE parser. The key is the content
// stamp followed by SizeOfImage. A matching path alone proves neither.
fn windows_id(headers: &str) -> Result<String> {
    let stamp = Regex::new(r"TimeDateStamp: .*\((0x[0-9A-Fa-f]+)\)")?
        .captures(headers)
        .context("missing time stamp")?;
    let size = Regex::new(r"SizeOfImage: (\d+)")?
        .captures(headers)
        .context("missing size of image")?;
    Ok(format!(
        "{:08X}{:x}",
        hex(&stamp[1])?,
        size[1].parse::<u64>()?
    ))
}

fn map_line(headers: &str, exports: &str, map: &str) -> Result<String> {
    let base = Regex::new(r"ImageBase: (0x[0-9A-Fa-f]+)")?
        .captures(headers)
        .context("missing image base")?;
    let base = hex(&base[1])?;
    let load = Regex::new(r"Preferred load address is ([0-9A-Fa-f]+)")?
        .captures(map)
        .context("missing load address")?;
    ensure!(
        hex(&load[1])? == base,
        "map load address differs from DLL image base"
    );
    let mut symbols = BTreeMap::new();
    let row = Regex::new(r"^\s*[0-9a-fA-F]{4}:[0-9a-fA-F]{8}\s+(\S+)\s+([0-9a-fA-F]{16})(?:\s|$)")?;
    for line in map.lines() {
        if let Some(item) = row.captures(line) {
            symbols.insert((item[1].to_owned(), hex(&item[2])?), line.trim());
        }
    }
    let mut found = None;
    for item in Regex::new(r"Name: (\S+)\s+RVA: (0x[0-9A-Fa-f]+)")?.captures_iter(exports) {
        let name = &item[1];
        let address = base.checked_add(hex(&item[2])?).context("bad RVA")?;
        let line = symbols
            .get(&(name.to_owned(), address))
            .with_context(|| format!("no {name} at {address:#x}"))?;
        if name == "retro_run" {
            found = Some(line.to_string());
        }
    }
    found.context("missing retro_run export")
}

fn symbols(path: &Path, core: &Path, platform: Platform, info: &Value, dir: &Path) -> Result<()> {
    let llvm = |arg: &str| output(Command::new("llvm-readobj").arg(arg).arg(core));
    let headers = if platform == Platform::Windows {
        llvm("--file-headers")?
    } else {
        String::new()
    };
    let key = match platform {
        Platform::Linux => core::build_id(platform, core)?,
        Platform::Windows => windows_id(&headers)?,
    };
    ensure!(
        info["build_id"] == key,
        "manifest build ID differs from core"
    );
    let name = core::symbols_path(platform, &key);
    let debug = dir.join("debug");
    archive::extract(path, &debug)?;
    ensure!(
        regular_files(&debug)?.len() == 2,
        "unexpected symbols archive contents"
    );
    let record: Value = serde_json::from_slice(&fs::read(debug.join("SYMBOLS.json"))?)?;
    let expected = json!({"format":SYMBOLS,"core":platform.core_file(),"target":platform.target(),"commit":info["commit"],
        "core_sha256":sha256(core)?,"build_id":key,"debug_file":name,"debug_sha256":sha256(&debug.join(&name))?});
    ensure!(
        record == expected,
        "symbols archive does not match the package"
    );
    let line = match platform {
        Platform::Linux => {
            let sections = output(Command::new("readelf").arg("-S").arg(core))?;
            ensure!(
                !sections.contains(".debug_info") && !sections.contains(".debug_line"),
                "packaged core still contains debug info"
            );
            let info = output(
                Command::new("gdb")
                    .args([
                        "-batch",
                        "-nx",
                        "-iex",
                        "set debuginfod enabled off",
                        "-iex",
                    ])
                    .arg(format!("set debug-file-directory {}", debug.display()))
                    .args(["-ex", "info line retro_run"])
                    .arg(core)
                    .env("LC_ALL", "C"),
            )?;
            ensure!(
                info.contains("frontend.rs"),
                "no source line for retro_run: {}",
                info.trim()
            );
            info.trim().lines().last().unwrap_or_default().to_owned()
        }
        Platform::Windows => map_line(
            &headers,
            &llvm("--coff-exports")?,
            &fs::read_to_string(debug.join(name))?,
        )?,
    };
    println!("symbols {key} match {}: {line}", platform.core_file());
    Ok(())
}

impl CheckLibretro {
    pub fn run(self) -> Result<()> {
        crate::interrupt::listen()?;
        let platform = Platform::host()?;
        let (archive, symbols_file) = if let Some(dir) = self.built {
            let suffix = format!("-{}-x86_64", platform.os());
            (
                single(&dir, "pinch64_libretro-", &format!("{suffix}.zip"))?,
                Some(single(
                    &dir,
                    "pinch64_libretro-",
                    &format!("{suffix}-symbols.zip"),
                )?),
            )
        } else {
            (self.archive.context("missing archive")?, self.symbols)
        };
        let tmp = tempfile::tempdir()?;
        let dir = dunce::canonicalize(tmp.path())?;
        let contents = dir.join("verified");
        archive::extract(&archive, &contents)?;
        let info = validate(&contents, platform)?;
        // Only the DLL itself and .info may sit on its loader search path.
        let core = dir.join(platform.core_file());
        for name in [platform.core_file(), "pinch64_libretro.info"] {
            fs::copy(contents.join(name), dir.join(name))?;
        }
        for boot in std::iter::once(None).chain(self.boot.map(Some)) {
            let mut cmd = Command::new(env::current_exe()?);
            cmd.arg("probe")
                .arg(&core)
                .arg(field(&info, "commit")?)
                .current_dir(&dir);
            for key in [
                "LD_LIBRARY_PATH",
                "LD_PRELOAD",
                "LD_AUDIT",
                "GH_TOKEN",
                "GITHUB_TOKEN",
            ] {
                cmd.env_remove(key);
            }
            if let Some(mode) = boot {
                cmd.arg("--boot").arg(mode.name());
            }
            let status = wait(&mut cmd, Duration::from_secs(300))?;
            ensure!(status.success(), "libretro probe exited with {status}");
        }
        if let Some(path) = symbols_file {
            symbols(&path, &core, platform, &info, &dir)?;
        }
        println!(
            "verified and loaded {} ({})",
            platform.core_file(),
            platform.target()
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ms_map_must_cover_every_export_at_the_actual_image_base() -> Result<()> {
        let headers =
            "ImageBase: 0x180000000\nTimeDateStamp: stamp (0xAABBCC)\nSizeOfImage: 65536\n";
        assert_eq!(windows_id(headers)?, "00AABBCC10000");
        let exports = "Name: retro_run\n RVA: 0x1234\nName: load\n RVA: 0x1000";
        let map = "Preferred load address is 180000000\n 0001:00000000 retro_run 0000000180001234\n 0001:00000000 load 0000000180001000";
        assert!(map_line(headers, exports, map)?.contains("retro_run"));
        assert!(map_line(headers, exports, &map.replace("1000", "1100")).is_err());
        assert!(map_line(headers, exports, &map.replace("180000000", "180001000")).is_err());
        Ok(())
    }

    #[test]
    fn compare_every_file_with_the_manifest_before_loading() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let mut files = BTreeMap::new();
        for name in [
            "SBOM.cdx.json",
            "THIRD_PARTY.md",
            "pinch64_libretro.so",
            "pinch64_libretro.info",
            "COPYING",
            "COPYING.md",
        ] {
            fs::write(dir.join(name), name)?;
            files.insert(name, sha256(&dir.join(name))?);
        }
        fs::write(
            dir.join("MANIFEST.json"),
            json!({"format":CORE,"target":Platform::Linux.target(),
            "commit":"a".repeat(40),"missing_license_texts":[],"files":files})
            .to_string(),
        )?;
        validate(dir, Platform::Linux)?;
        fs::write(dir.join("extra"), "unexpected")?;
        assert!(validate(dir, Platform::Linux).is_err());
        fs::remove_file(dir.join("extra"))?;
        fs::write(dir.join("COPYING"), "changed")?;
        assert!(validate(dir, Platform::Linux).is_err());
        Ok(())
    }
}
