// SPDX-License-Identifier: GPL-3.0-or-later

//! The two archive downloads shared with the existing Ubuntu jobs. Cargo
//! and rustup already know how to install the other tools and targets.

use std::{env, fs, path::Path, process::Command};

use anyhow::{Context, Result, ensure};
use clap::Subcommand;
use sha2::{Digest, Sha256};

use crate::{Pins, Release, TARGETS};

#[derive(Subcommand)]
pub enum Tools {
    /// Install both Linux x86-64 CI binaries (including on WSL).
    Ci {
        #[arg(long, default_value = ".local/bin")]
        bin_dir: std::path::PathBuf,
    },
    /// Install only cargo-deny. On other hosts use cargo install --locked.
    Deny {
        /// Linux x86-64 destination. Defaults to .local/bin.
        #[arg(long)]
        bin_dir: Option<std::path::PathBuf>,
    },
    /// Add the two Android targets and install cargo-ndk in Cargo's bin directory.
    Android {
        /// Also fetch the two checked Skia archives for local cartridge builds.
        #[arg(long)]
        game: bool,
    },
}

fn run(command: &mut Command) -> Result<()> {
    let tool = command.get_program().to_string_lossy().into_owned();
    let status = command.status().with_context(|| format!("Run {tool}"))?;
    ensure!(status.success(), "{tool} failed with {status}");
    Ok(())
}

fn cargo_install(name: &str, version: &str) -> Result<()> {
    run(
        Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into())).args([
            "install",
            "--locked",
            &format!("{name}@{version}"),
        ]),
    )
}

fn check_archive(path: &Path, release: &Release) -> Result<()> {
    let digest = Sha256::digest(fs::read(path)?);
    ensure!(
        hex::encode(digest) == release.linux_x64_sha256,
        "SHA-256 mismatch for {}",
        path.display()
    );
    Ok(())
}

fn download(url: &str, archive: &Path) -> Result<()> {
    run(Command::new("curl")
        .args([
            "-q",
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--retry",
            "2",
            "--retry-all-errors",
            "--max-filesize",
            "33554432",
            "--proto",
            "=https",
            "--max-time",
            "180",
            url,
            "--output",
        ])
        .arg(archive))
}

fn install(bin: &Path, release: &Release, url: &str, member: &str) -> Result<()> {
    fs::create_dir_all(bin)?;
    let temp = tempfile::tempdir_in(bin)?;
    let archive = temp.path().join("tool.tar.gz");
    download(url, &archive)?;
    check_archive(&archive, release)?;
    run(Command::new("tar")
        .args(["-xzf"])
        .arg(&archive)
        .arg("-C")
        .arg(temp.path())
        .arg(member))?;
    let source = temp.path().join(member);
    let destination = bin.join(source.file_name().unwrap());
    fs::rename(source, &destination)?;
    println!("Installed {} {}", destination.display(), release.version);
    Ok(())
}

fn deny(bin: &Path, pin: &Release) -> Result<()> {
    let version = &pin.version;
    let asset = format!("cargo-deny-{version}-x86_64-unknown-linux-musl");
    install(
        bin,
        pin,
        &format!(
            "https://github.com/EmbarkStudios/cargo-deny/releases/download/{version}/{asset}.tar.gz"
        ),
        &format!("{asset}/cargo-deny"),
    )
}

impl Tools {
    pub fn install(self, pins: &Pins) -> Result<()> {
        const LINUX_X64: bool = cfg!(all(target_arch = "x86_64", target_os = "linux"));
        match self {
            Self::Android { game } => {
                run(Command::new("rustup").args(["target", "add"]).args(TARGETS))?;
                cargo_install("cargo-ndk", &pins.cargo_ndk.version)?;
                if game {
                    skia()?;
                }
                Ok(())
            }
            Self::Deny { bin_dir } if LINUX_X64 => deny(
                bin_dir
                    .as_deref()
                    .unwrap_or_else(|| Path::new(".local/bin")),
                &pins.cargo_deny,
            ),
            Self::Deny { bin_dir } => {
                ensure!(
                    bin_dir.is_none(),
                    "Set CARGO_INSTALL_ROOT for cargo install on this platform"
                );
                cargo_install("cargo-deny", &pins.cargo_deny.version)
            }
            Self::Ci { bin_dir } => {
                ensure!(
                    LINUX_X64,
                    "Repository CI uses Linux x86-64. Use WSL or install cargo-deny with setup deny."
                );
                let tag = &pins.actionlint.version;
                let v = tag
                    .strip_prefix('v')
                    .context("Expected an actionlint release tag")?;
                install(
                    &bin_dir,
                    &pins.actionlint,
                    &format!(
                        "https://github.com/rhysd/actionlint/releases/download/{tag}/actionlint_{v}_linux_amd64.tar.gz"
                    ),
                    "actionlint",
                )?;
                deny(&bin_dir, &pins.cargo_deny)
            }
        }
    }
}

fn skia() -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Lock {
        package: Vec<Package>,
    }
    #[derive(serde::Deserialize)]
    struct Package {
        name: String,
        version: String,
    }
    let lock: Lock = toml::from_str(&fs::read_to_string("Cargo.lock")?)?;
    let mut releases = lock.package.iter().filter(|p| p.name == "skia-bindings");
    let version = &releases
        .next()
        .context("Missing skia-bindings in Cargo.lock")?
        .version;
    ensure!(
        releases.next().is_none(),
        "Review multiple skia-bindings versions"
    );
    let root = Path::new(".local/skia");
    fs::create_dir_all(root)?;
    let source = fs::read_to_string("android/skia.sha256")?;
    let mut targets = TARGETS.to_vec();
    for line in source.lines() {
        let (digest, name) = line
            .split_once("  ")
            .context("Inspect android/skia.sha256")?;
        let index = targets
            .iter()
            .position(|target| name.contains(&format!("-{target}-")))
            .context("Missing or unexpected Skia target")?;
        targets.remove(index);
        ensure!(
            name.starts_with("skia-binaries-")
                && name.ends_with(".tar.gz")
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)),
            "Invalid Skia asset name"
        );
        let path = root.join(name);
        let check = |path: &Path| -> Result<()> {
            ensure!(
                hex::encode(Sha256::digest(fs::read(path)?)) == digest,
                "Wrong digest for {name}. Inspect the cached inputs."
            );
            Ok(())
        };
        if path.try_exists()? {
            check(&path)?;
        } else {
            let staged = tempfile::NamedTempFile::new_in(root)?;
            download(
                &format!(
                    "https://github.com/rust-skia/skia-binaries/releases/download/{version}/{name}"
                ),
                staged.path(),
            )?;
            check(staged.path())?;
            staged.persist_noclobber(&path)?;
        }
        println!("Verified {name}");
    }
    ensure!(targets.is_empty(), "Incomplete android/skia.sha256");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skia_bindgen_and_prettyplease_share_syn() {
        // bindgen passes a syn::File to prettyplease. A lock refresh can
        // split their versions even when the desktop build still passes.
        let lock = include_str!("../../../Cargo.lock")
            .parse::<toml::Table>()
            .unwrap();
        let syn = |name: &str| {
            let mut edges = lock["package"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|p| p["name"].as_str() == Some(name))
                .flat_map(|p| p["dependencies"].as_array().unwrap())
                .map(|id| id.as_str().unwrap())
                .filter(|id| id.split_ascii_whitespace().next() == Some("syn"));
            let edge = edges
                .next()
                .unwrap_or_else(|| panic!("missing {name} → syn"));
            assert!(edges.next().is_none(), "review multiple {name} → syn edges");
            edge
        };
        assert_eq!(syn("bindgen"), syn("prettyplease"));
    }

    #[test]
    fn archive_verification_rejects_modified_content_and_an_unpinned_digest() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("changed.tar.gz");
        let mut pin = crate::pins().unwrap().actionlint;
        fs::write(&path, b"abc").unwrap();
        assert!(check_archive(&path, &pin).is_err());
        pin.linux_x64_sha256 =
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into();
        check_archive(&path, &pin).unwrap();
        fs::write(&path, b"abcd").unwrap();
        assert!(check_archive(&path, &pin).is_err());
    }
}
