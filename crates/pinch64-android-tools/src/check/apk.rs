// SPDX-License-Identifier: GPL-3.0-or-later

use super::LIBRARY;
use crate::{PACKAGE, digest};
use anyhow::{Context, Result, ensure};
use pinch64_repo::android_versions;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs::File,
    io::{self, BufReader},
    path::Path,
    process::Command,
};
use zip::ZipArchive;

const ABIS: [(&str, &str); 2] = [
    ("arm64-v8a", "AArch64"),
    ("x86_64", "Advanced Micro Devices X86-64"),
];
const JNI: &str = include_str!("jni.txt");

fn read(cmd: &mut Command) -> Result<String> {
    let output = cmd
        .output()
        .with_context(|| format!("Cannot launch {:?}", cmd.get_program()))?;
    ensure!(
        output.status.success(),
        "{:?} failed. {}",
        cmd.get_program(),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?)
}

fn launchers(badging: &str, game: bool) -> Result<Vec<String>> {
    let actual = badging
        .lines()
        .filter_map(|s| s.strip_prefix("launchable-activity: name='"))
        .filter_map(|s| s.split_once('\''))
        .map(|(name, _)| name.to_owned())
        .collect::<Vec<_>>();
    let mut expected = vec![format!("{PACKAGE}.MainActivity")];
    if game {
        expected.push(format!("{PACKAGE}.CartridgeActivity"));
    }
    let mut sorted = actual.clone();
    sorted.sort();
    expected.sort();
    ensure!(sorted == expected, "Wrong launchers {actual:?}");
    Ok(actual)
}

fn elf(text: &str, abi: &str, machine: &str, game: bool) -> Result<()> {
    let field = |label: &str| {
        text.lines()
            .filter_map(|l| l.trim_start().strip_prefix(label))
            .map(str::trim)
            .next()
    };
    ensure!(
        field("Class:") == Some("ELF64")
            && field("Machine:") == Some(machine)
            && field("Type:").and_then(|t| t.split_whitespace().next()) == Some("DYN"),
        "Wrong library type for {abi}"
    );
    let mut loads = 0;
    let mut exports = BTreeSet::new();
    for line in text.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields.as_slice() {
            ["LOAD", .., alignment] => {
                let n = u64::from_str_radix(alignment.trim_start_matches("0x"), 16)?;
                ensure!(
                    n >= 16384 && n.is_power_of_two(),
                    "Bad LOAD alignment for {abi}"
                );
                loads += 1;
            }
            [_, _, _, "FUNC", "GLOBAL", "DEFAULT", section, name, ..]
                if section.parse::<u32>().is_ok() =>
            {
                exports.insert(*name);
            }
            _ => (),
        }
    }
    ensure!(loads > 0, "Missing LOAD segments for {abi}");
    for method in JNI.lines() {
        let name = format!("Java_io_github_boburning_pinch64_Native_{method}");
        ensure!(
            exports.contains(name.as_str()),
            "Missing JNI {method} on {abi}"
        );
    }
    for symbol in [
        "ANativeActivity_onCreate",
        "Java_io_github_boburning_pinch64_CartridgeActivity_retireUnclaimed",
        "Java_io_github_boburning_pinch64_ShortcutFile_read",
        "Java_io_github_boburning_pinch64_ShortcutFile_write",
    ] {
        ensure!(
            exports.contains(symbol) == game,
            "Wrong game export {symbol} on {abi}"
        );
    }
    Ok(())
}

fn native_libraries(apk: &Path) -> Result<ZipArchive<BufReader<File>>> {
    let archive = ZipArchive::new(BufReader::new(File::open(apk)?))?;
    ensure!(!archive.has_duplicate_names(), "Duplicate APK member");
    let mut actual = BTreeSet::new();
    for index in 0..archive.len() {
        let member = archive.by_index_data(index)?;
        let name = std::str::from_utf8(member.name_raw())?;
        if name.starts_with("lib/") && name.ends_with(".so") {
            actual.insert(name.to_owned());
        }
    }
    let expected = ABIS
        .map(|(abi, _)| format!("lib/{abi}/{LIBRARY}"))
        .into_iter()
        .collect();
    ensure!(
        actual == expected,
        "Wrong native libraries in {}",
        apk.display()
    );
    Ok(archive)
}

pub(super) fn inspect(apk: &Path, sdk: &Path, game: bool, scratch: &Path) -> Result<Value> {
    let versions = android_versions()?;
    let tools = sdk.join("build-tools").join(versions.build_tools);
    let readelf = sdk
        .join("ndk")
        .join(versions.ndk)
        .join("toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-readelf");
    read(
        Command::new(tools.join("zipalign"))
            .args(["-c", "-P", "16", "4"])
            .arg(apk),
    )?;
    let badging = read(
        Command::new(tools.join("aapt"))
            .args(["dump", "badging"])
            .arg(apk),
    )?;
    let activities = launchers(&badging, game)?;
    let mut archive = native_libraries(apk)?;
    let mut libraries = json!({});
    for (abi, machine) in ABIS {
        let mut member = archive.by_name(&format!("lib/{abi}/{LIBRARY}"))?;
        let mut staged = tempfile::NamedTempFile::new_in(scratch)?;
        let size = io::copy(&mut member, staged.as_file_mut())?;
        ensure!(size == member.size(), "Incomplete Android library");
        let info = read(
            Command::new(&readelf)
                .args(["-W", "-h", "-l", "--dyn-syms"])
                .arg(staged.path()),
        )?;
        elf(&info, abi, machine, game)?;
        libraries[abi] = json!(digest(staged.path())?);
    }
    Ok(json!({"apk_sha256":digest(apk)?,"library_sha256":libraries,"launchers":activities}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn machine_alignment_and_defined_global_function_exports_are_required() {
        let mut info =
            "Class: ELF64\n Type: DYN (Shared object file)\n Machine: AArch64\n LOAD 0 0x4000\n"
                .to_owned();
        for name in JNI.lines() {
            info.push_str(&format!(
                " 1: 0001 4 FUNC GLOBAL DEFAULT 13 Java_io_github_boburning_pinch64_Native_{name}\n"
            ));
        }
        let check = |s: &str| elf(s, "arm64-v8a", "AArch64", false);
        check(&info).unwrap();
        for (from, to) in [
            ("0x4000", "0x1000"),
            ("0x4000", "0x4001"),
            ("DYN", "EXEC"),
            ("ELF64", "ELF32"),
            ("AArch64", "ARM"),
            ("13 Java", "UND Java"),
            ("Native_load", "Native_loadOther"),
            ("GLOBAL", "WEAK"),
        ] {
            assert!(check(&info.replace(from, to)).is_err(), "{from}");
        }
        assert!(elf(&info, "arm64-v8a", "AArch64", true).is_err());
        info.push_str("2: 0001 4 FUNC GLOBAL DEFAULT 13 ANativeActivity_onCreate\n");
        assert!(check(&info).is_err());
        let cleanup = "Java_io_github_boburning_pinch64_CartridgeActivity_retireUnclaimed";
        info.push_str(&format!(" 4: 0001 4 FUNC GLOBAL DEFAULT 13 {cleanup}\n"));
        for name in ["read", "write"] {
            assert!(elf(&info, "arm64-v8a", "AArch64", true).is_err());
            info.push_str(&format!(" 3: 0001 4 FUNC GLOBAL DEFAULT 13 Java_io_github_boburning_pinch64_ShortcutFile_{name}\n"));
        }
        elf(&info, "arm64-v8a", "AArch64", true).unwrap();
        assert!(
            elf(
                &info.replace(cleanup, "other"),
                "arm64-v8a",
                "AArch64",
                true
            )
            .is_err()
        );
    }

    #[test]
    fn launchers_and_both_noninterchangeable_abis_are_mandatory() -> Result<()> {
        let main = format!("launchable-activity: name='{PACKAGE}.MainActivity' label=''\n");
        let both = format!("{main}launchable-activity: name='{PACKAGE}.CartridgeActivity'\n");
        assert!(launchers(&main, true).is_err());
        assert!(launchers(&both, false).is_err());
        assert_eq!(launchers(&both, true)?.len(), 2);
        for names in [
            &["arm64-v8a"][..],
            &["arm64-v8a", "x86_64"],
            &["arm64-v8a", "x86_64", "x86"],
        ] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("check.apk");
            let mut out = zip::ZipWriter::new(File::create(&path)?);
            for name in names {
                out.start_file(
                    format!("lib/{name}/{LIBRARY}"),
                    zip::write::SimpleFileOptions::default(),
                )?;
            }
            out.finish()?;
            assert_eq!(native_libraries(&path).is_ok(), names.len() == 2);
        }
        Ok(())
    }
}
