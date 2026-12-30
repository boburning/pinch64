// SPDX-License-Identifier: GPL-3.0-or-later

//! A quick check of tools for one job. Building and running the actual
//! target remains the test for linkers, native libraries, drivers and devices.

use std::{env, ffi::OsStr, path::PathBuf, process::Command};

use anyhow::{Context, Result, bail, ensure};
use clap::ValueEnum;
use pinch64_repo::android_versions;

use crate::{Pins, TARGETS};

#[derive(Clone, Copy, ValueEnum)]
pub enum Workflow {
    /// Check Cargo and rustc against rust-toolchain.toml.
    Rust,
    /// Check the tools for the opt-in native compiler.
    Native,
    /// Check the desktop build tools and renderer submodule.
    Desktop,
    /// Check the tools used for workflow and dependency checks.
    Ci,
    /// Check Android cross-build targets, JDK and SDK paths.
    Android,
}

fn output(program: impl AsRef<OsStr>, args: &[&str]) -> Result<String> {
    let name = program.as_ref().to_string_lossy();
    let out = Command::new(&program)
        .args(args)
        .output()
        .with_context(|| format!("Run {name}"))?;
    ensure!(
        out.status.success(),
        "{name} failed with {}. {}",
        out.status,
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(String::from_utf8(out.stdout)?)
}

fn version(program: impl AsRef<OsStr>, expected: Option<&str>) -> Result<()> {
    check_version(&output(program, &["--version"])?, expected)
}

fn check_version(out: &str, expected: Option<&str>) -> Result<()> {
    let line = out.lines().next().context("Missing version")?;
    println!("{line}");
    if let Some(expected) = expected {
        ensure!(
            line.split_ascii_whitespace()
                .take(2)
                .any(|word| word == expected),
            "Expected {expected}, found {line}"
        );
    }
    Ok(())
}

fn check_rust() -> Result<()> {
    let file: toml::Table = toml::from_str(include_str!("../../../rust-toolchain.toml"))?;
    let channel = file["toolchain"]["channel"]
        .as_str()
        .context("Missing pinned toolchain")?;
    for (var, name) in [("RUSTC", "rustc"), ("CARGO", "cargo")] {
        let path = env::var_os(var).unwrap_or_else(|| name.into());
        version(path, Some(channel)).with_context(|| {
            format!(
                "Check the selected {name}, including RUSTUP_TOOLCHAIN, rustup overrides and {var}"
            )
        })?;
    }
    Ok(())
}

fn check_jdk(line: &str) -> Result<()> {
    let major = line
        .strip_prefix("javac ")
        .and_then(|text| text.split('.').next()?.parse::<u32>().ok());
    ensure!(
        major.is_some_and(|v| v >= 17),
        "Need JDK 17 or newer. Found {line}"
    );
    Ok(())
}

fn android(pins: &Pins) -> Result<()> {
    let mut errors = vec![];
    let mut probe = |result: Result<()>| {
        if let Err(err) = result {
            errors.push(format!("{err:#}"));
        }
    };
    let javac = env::var_os("JAVA_HOME")
        .map(|home| PathBuf::from(home).join("bin/javac"))
        .unwrap_or_else(|| "javac".into());
    probe(output(javac, &["-version"]).and_then(|v| {
        println!("{}", v.trim());
        check_jdk(v.trim())
    }));
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    probe(
        output(cargo, &["ndk", "--version"])
            .and_then(|v| check_version(&v, Some(&pins.cargo_ndk.version)))
            .context("Check cargo-ndk with cargo ndk --version"),
    );
    let installed = output("rustup", &["target", "list", "--installed"])?;
    for target in TARGETS {
        if !installed.lines().any(|line| line == target) {
            errors.push(format!("Missing Rust target {target}"));
        }
    }

    if let Some(home) = env::var_os("ANDROID_HOME").filter(|x| !x.is_empty()) {
        let sdk = PathBuf::from(home);
        let versions = android_versions()?;
        let platform = versions.compile_sdk;
        let ndk = versions.ndk;
        let tools = versions.build_tools;
        if !sdk
            .join("build-tools")
            .join(&tools)
            .join("source.properties")
            .is_file()
        {
            errors.push(format!(
                "Missing build tools {tools} under {}",
                sdk.display()
            ));
        }
        if !["", ".0"].iter().any(|suffix| {
            sdk.join(format!("platforms/android-{platform}{suffix}/android.jar"))
                .is_file()
        }) {
            errors.push(format!(
                "Missing Android platform {platform} under {}",
                sdk.display()
            ));
        }
        if !sdk
            .join("ndk")
            .join(&ndk)
            .join("source.properties")
            .is_file()
        {
            errors.push(format!("Missing NDK {ndk} under {}", sdk.display()));
        }
    } else {
        errors.push("Set ANDROID_HOME to the SDK used by Gradle for this check".into());
    }
    if !errors.is_empty() {
        bail!("{}\nSee android/README.md for setup.", errors.join("\n"));
    }
    Ok(())
}

pub fn check(workflow: Workflow, pins: &Pins) -> Result<()> {
    check_rust()?;
    match workflow {
        Workflow::Rust => (),
        Workflow::Native => {
            version("clang", None)?;
            version("readelf", None)?;
        }
        Workflow::Desktop => {
            version("cmake", None)?;
            if cfg!(target_os = "linux") {
                version("pkg-config", None)?;
            }
            ensure!(
                std::path::Path::new("third_party/parallel-rdp-standalone/config.mk").is_file(),
                "Initialize the renderer submodule with git submodule update --init third_party/parallel-rdp-standalone"
            );
        }
        Workflow::Ci => {
            version("git", None)?;
            version("shellcheck", None)?;
            version(
                "actionlint",
                Some(pins.actionlint.version.trim_start_matches('v')),
            )?;
            version("cargo-deny", Some(&pins.cargo_deny.version))?;
        }
        Workflow::Android => android(pins)?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_checks_use_whole_fields_and_the_first_line() {
        check_version("1.2.3\nrelease build\n", Some("1.2.3")).unwrap();
        check_version("cargo 1.2.3 (abcdef)\n", Some("1.2.3")).unwrap();
        assert!(check_version("rustc 1.2.30\n", Some("1.2.3")).is_err());
        assert!(check_version("cargo 1.2.0\n1.2.3\n", Some("1.2.3")).is_err());
        assert!(check_version("", None).is_err());
    }

    #[test]
    fn jre_or_old_compiler_is_insufficient() {
        check_jdk("javac 17.0.12").unwrap();
        check_jdk("javac 21").unwrap();
        assert!(check_jdk("javac 11.0.24").is_err());
        assert!(check_jdk("openjdk 21.0.1").is_err());
    }

    #[test]
    fn android_uses_the_gradle_inputs() {
        let script = include_str!("../../../android/app/build.gradle.kts");
        let versions = android_versions().unwrap();
        assert!(versions.compile_sdk.parse::<u32>().is_ok());
        for version in [versions.ndk, versions.build_tools] {
            assert!(version.split('.').all(|n| n.parse::<u32>().is_ok()));
        }
        for setting in [
            "compileSdk = libs.versions.compileSdk.get().toInt()",
            "ndkVersion = libs.versions.ndk.get()",
            "buildToolsVersion = libs.versions.buildTools.get()",
        ] {
            assert!(script.contains(setting), "Expected {setting}");
        }
    }
}
