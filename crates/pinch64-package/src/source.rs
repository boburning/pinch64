// SPDX-License-Identifier: GPL-3.0-or-later
//! One export and one corresponding-source format for the core, player and driver fixtures.

use crate::{
    EXPORT, SUBMODULE, archive,
    inputs::{PATCHED_SOURCES, check_name, digest_reader, hash_entry, hex, regular_files},
    output,
};
use anyhow::{Context, Result, ensure};
use pinch64_ci::{WEB, valid_sha};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const CONFIG: &str = ".cargo/config.toml";
pub(crate) const VENDOR: &str = r#"# Build from the crates in vendor/ without the network.
[source.crates-io]
replace-with = "vendored-sources"

[source.vendored-sources]
directory = "vendor"
"#;

pub(crate) fn note(commit: &str, renderer: &str) -> String {
    let patches = PATCHED_SOURCES
        .iter()
        .map(|&(_, _, p)| format!("‘{p}/PINCH64.md’"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        include_str!("source.md.in"),
        commit = commit,
        renderer = renderer,
        patches = patches,
        web = WEB,
        submodule = SUBMODULE,
        export = EXPORT
    )
}

#[derive(Debug)]
pub(crate) struct Revision {
    pub repo: PathBuf,
    pub commit: String,
    pub renderer: String,
    pub epoch: u32,
}

impl Revision {
    pub fn resolve(repo: &Path, revision: &str) -> Result<Self> {
        ensure!(
            repo.join(SUBMODULE).join(".git").exists(),
            "first run git submodule update --init {SUBMODULE}"
        );
        let git = |args: &[&str]| -> Result<String> {
            Ok(output(
                Command::new("git")
                    .current_dir(repo)
                    .arg("--no-replace-objects")
                    .args(args),
            )?
            .trim()
            .to_owned())
        };
        let commit = git(&[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{revision}^{{commit}}"),
        ])?;
        let renderer = git(&["rev-parse", &format!("{commit}:{SUBMODULE}")])?;
        ensure!(
            valid_sha(&commit) && valid_sha(&renderer),
            "expected full commit ids"
        );
        let epoch = git(&["show", "-s", "--format=%ct", &commit])?.parse()?;
        Ok(Self {
            repo: repo.to_path_buf(),
            commit,
            renderer,
            epoch,
        })
    }

    fn visit_git(
        &self,
        mut visit: impl FnMut(&str, u32, &mut dyn Read) -> Result<()>,
    ) -> Result<()> {
        // Use git archive for both export and the final collection. Re-read the
        // commit so no files a build wrote can enter corresponding source.
        let renderer_prefix = format!("{SUBMODULE}/");
        for (prefix, dir, rev) in [
            ("", self.repo.clone(), &self.commit),
            (
                renderer_prefix.as_str(),
                self.repo.join(SUBMODULE),
                &self.renderer,
            ),
        ] {
            crate::interrupt::check()?;
            let result = crate::interrupt::capture(Command::new("git").current_dir(&dir).args([
                "--no-replace-objects",
                "-c",
                "core.autocrlf=false",
                "archive",
                "--format=tar",
                rev,
            ]))
            .with_context(|| format!("git archive {rev} failed in {}", dir.display()))?;
            let mut tar = tar::Archive::new(std::io::BufReader::new(result));
            for entry in tar.entries()? {
                let mut entry = entry?;
                let header = entry.header();
                if header.entry_type().is_dir() || header.entry_type().is_pax_global_extensions() {
                    continue;
                }
                let mode = if header.mode()? & 0o111 == 0 {
                    0o644
                } else {
                    0o755
                };
                let path = entry.path_bytes();
                let name = format!("{prefix}{}", std::str::from_utf8(&path)?);
                check_name(&name)?;
                ensure!(
                    entry.header().entry_type().is_file(),
                    "unexpected non-file {name}"
                );
                visit(&name, mode, &mut entry)?;
            }
        }
        Ok(())
    }

    pub fn export(&self, dest: &Path) -> Result<()> {
        fs::create_dir(dest)?;
        self.visit_git(|name, mode, data| archive::unpack(dest, name, mode, data))
    }

    pub fn write_archive(&self, env: &mut Command, work: &Path, out: &Path) -> Result<PathBuf> {
        crate::interrupt::check()?;
        let vendor = work.join("vendor");
        // Keep Cargo's progress chatter out of successful builds. Preserve
        // the diagnostics on failure without a blocking output pipe.
        let mut errors = tempfile::tempfile()?;
        let status = crate::interrupt::run(
            env.current_dir(work.join("src"))
                .args(["vendor", "--locked", "--offline", "--versioned-dirs"])
                .arg(&vendor)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(errors.try_clone()?),
        )?;
        if !status.success() {
            std::io::Seek::rewind(&mut errors)?;
            anyhow::bail!(
                "cargo vendor failed with {status}: {}",
                std::io::read_to_string(errors)?
            );
        }
        let mut entries = BTreeMap::new();
        self.visit_git(|name, mode, data| {
            let mut body = Vec::new();
            data.read_to_end(&mut body)?;
            add(&mut entries, name, Entry::Bytes(mode, body))
        })?;
        prepare(&mut entries, &self.commit, &self.renderer, &vendor)?;
        let prefix = format!("pinch64-{}", &self.commit[..12]);
        let archive = out.join(format!("{prefix}-source.tar.gz"));
        write(&entries, &prefix, &archive, self.epoch)?;
        Ok(archive)
    }
}

enum Entry {
    Bytes(u32, Vec<u8>),
    Vendor(PathBuf),
}

fn add(entries: &mut BTreeMap<String, Entry>, name: &str, entry: Entry) -> Result<()> {
    ensure!(
        entries.insert(name.to_owned(), entry).is_none(),
        "duplicate source path {name}"
    );
    Ok(())
}

fn check_alias(input: &[u8]) -> Result<()> {
    let tables = toml::from_str::<toml::Table>(std::str::from_utf8(input)?)?;
    ensure!(
        tables.len() == 1
            && tables
                .get("alias")
                .and_then(toml::Value::as_table)
                .is_some_and(|a| a.len() == 1
                    && a.get("xtask")
                        .and_then(toml::Value::as_str)
                        .is_some_and(|s| !s.trim().is_empty())),
        "review the source archive's Cargo configuration"
    );
    Ok(())
}

fn prepare(
    entries: &mut BTreeMap<String, Entry>,
    commit: &str,
    renderer: &str,
    vendor: &Path,
) -> Result<()> {
    for (name, path) in regular_files(vendor)? {
        add(entries, &format!("vendor/{name}"), Entry::Vendor(path))?;
    }
    // Preserve the selected checkout's alias. Refuse to combine unknown
    // Cargo settings with source replacement until their effect is reviewed.
    ensure!(
        !entries.contains_key(".cargo/config"),
        "legacy .cargo/config shadows config.toml"
    );
    let mut config = Vec::new();
    if let Some(Entry::Bytes(_, aliases)) = entries.remove(CONFIG) {
        check_alias(&aliases)?;
        config.extend_from_slice(&aliases);
        config.push(b'\n');
    }
    config.extend_from_slice(VENDOR.as_bytes());
    add(entries, CONFIG, Entry::Bytes(0o644, config))?;
    add(
        entries,
        "SOURCE.md",
        Entry::Bytes(0o644, note(commit, renderer).into_bytes()),
    )
}

fn write(entries: &BTreeMap<String, Entry>, prefix: &str, out: &Path, epoch: u32) -> Result<()> {
    archive::write_tar(out, epoch, 9, |tar| {
        for (name, entry) in entries {
            let name = format!("{prefix}/{name}");
            match entry {
                Entry::Bytes(mode, data) => archive::append_bytes(tar, &name, epoch, *mode, data)?,
                Entry::Vendor(path) => {
                    let file = File::open(path)?;
                    let meta = file.metadata()?;
                    #[cfg(unix)]
                    let executable = {
                        use std::os::unix::fs::PermissionsExt;
                        meta.permissions().mode() & 0o111 != 0
                    };
                    #[cfg(not(unix))]
                    let executable = false;
                    archive::append(
                        tar,
                        &name,
                        epoch,
                        if executable { 0o755 } else { 0o644 },
                        meta.len(),
                        file,
                    )?;
                }
            }
        }
        Ok(())
    })
}

/// Vendor permissions and tar metadata differ between hosts. Hash every sorted
/// regular file name and body. During a rebuild, install exactly those bytes.
pub(crate) fn receipt(
    path: &Path,
    commit: &str,
    renderer: &str,
    dest: Option<&Path>,
) -> Result<String> {
    ensure!(
        valid_sha(commit) && valid_sha(renderer),
        "expected full commit ids"
    );
    let prefix = format!("pinch64-{}/", &commit[..12]);
    let mut required = BTreeSet::from([
        "Cargo.toml",
        "Cargo.lock",
        CONFIG,
        "SOURCE.md",
        "crates/pinch64-libretro/Cargo.toml",
        "crates/pinch64-player/Cargo.toml",
        "crates/pinch64-slint/Cargo.toml",
        "vendor",
        SUBMODULE,
    ]);
    if let Some(dir) = dest {
        fs::create_dir(dir)?;
    }
    let mut previous = String::new();
    let mut digest = Sha256::new();
    archive::read_tar(path, |name, header, data| {
        let name = name
            .strip_prefix(&prefix)
            .context("incorrect source root")?;
        ensure!(
            name > previous.as_str(),
            "unexpected or duplicate source entry {name}"
        );
        previous = name.into();
        if name != "vendor" && name != SUBMODULE {
            required.remove(name);
        }
        if name.starts_with("vendor/") {
            required.remove("vendor");
        }
        if name.starts_with(&format!("{SUBMODULE}/")) {
            required.remove(SUBMODULE);
        }
        ensure!(
            name != ".cargo/config",
            "legacy .cargo/config shadows config.toml"
        );
        let hash = if name == CONFIG {
            let mut config = Vec::new();
            data.read_to_end(&mut config)?;
            let aliases = config
                .strip_suffix(VENDOR.as_bytes())
                .context("missing vendored source configuration")?;
            // Older commits predate xtask and supply no aliases.
            if !aliases.is_empty() {
                check_alias(aliases)?;
            }
            if let Some(dest) = dest {
                archive::unpack(dest, name, header.mode()?, config.as_slice())?;
            }
            Sha256::digest(&config)
        } else if let Some(dest) = dest {
            archive::unpack(dest, name, header.mode()?, data)?;
            digest_reader(File::open(dest.join(name))?)?
        } else {
            digest_reader(data)?
        };
        if name == "SOURCE.md" {
            ensure!(
                hash == Sha256::digest(note(commit, renderer)),
                "mismatched SOURCE.md"
            );
        }
        hash_entry(&mut digest, name, hash);
        Ok(())
    })?;
    ensure!(required.is_empty(), "missing source inputs {required:?}");
    Ok(hex(&digest.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    pub const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    pub const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn sample(vendor: &Path) -> Result<BTreeMap<String, Entry>> {
        fs::create_dir_all(vendor.join("demo"))?;
        fs::write(vendor.join("demo/data"), b"crate")?;
        let mut entries = BTreeMap::new();
        for name in [
            "Cargo.toml",
            "Cargo.lock",
            "crates/pinch64-libretro/Cargo.toml",
            "crates/pinch64-player/Cargo.toml",
            "crates/pinch64-slint/Cargo.toml",
            "third_party/parallel-rdp-standalone/COMMIT",
        ] {
            add(
                &mut entries,
                name,
                Entry::Bytes(0o644, name.as_bytes().to_vec()),
            )?;
        }
        add(
            &mut entries,
            CONFIG,
            Entry::Bytes(
                0o644,
                include_bytes!("../../../.cargo/config.toml").to_vec(),
            ),
        )?;
        prepare(&mut entries, A, B, vendor)?;
        Ok(entries)
    }

    #[test]
    fn rebuild_keeps_alias_renderer_vendored_inputs_and_both_recipes() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let entries = sample(&tmp.path().join("vendor"))?;
        let mut sums = BTreeSet::new();
        for index in 0..2 {
            let out = tmp.path().join(format!("{index}.tar.gz"));
            write(&entries, "pinch64-aaaaaaaaaaaa", &out, 1_700_000_000)?;
            sums.insert(crate::inputs::sha256(&out)?);
            let unpacked = tmp.path().join(format!("install-{index}"));
            let first = receipt(&out, A, B, Some(&unpacked))?;
            assert_eq!(receipt(&out, A, B, None)?, first);
            assert_eq!(crate::inputs::source_tree_sha256(&unpacked)?, first);
            assert!(receipt(&out, A, A, None).is_err());
            assert!(receipt(&out, B, B, None).is_err());
            let config =
                toml::from_str::<toml::Table>(&fs::read_to_string(unpacked.join(CONFIG))?)?;
            assert!(
                config["alias"]["xtask"]
                    .as_str()
                    .unwrap()
                    .contains("pinch64-xtask")
            );
            assert_eq!(
                config["source"]["vendored-sources"]["directory"].as_str(),
                Some("vendor")
            );
            let notes = fs::read_to_string(unpacked.join("SOURCE.md"))?;
            for part in [
                A,
                B,
                "third_party/accesskit_unix-0.24.2/",
                "third_party/rfd-0.18.0/",
                "cargo build --offline --locked --release -p pinch64-libretro",
                "cargo build --frozen --release -p pinch64-slint --no-default-features --features player --bin pinch64",
            ] {
                assert!(notes.contains(part), "{part}");
            }
        }
        assert_eq!(sums.len(), 1);
        Ok(())
    }

    #[test]
    fn missing_duplicate_or_incompatible_source_inputs_fail() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let vendor = tmp.path().join("vendor");
        let mut entries = sample(&vendor)?;
        let out = tmp.path().join("incomplete.tar.gz");
        for bad in [
            b"[alias]\nxtask = \"bad\"\n".to_vec(),
            format!("[build]\ntarget = \"test\"\n{VENDOR}").into_bytes(),
            format!("[alias]\nxtask = \"\"\n{VENDOR}").into_bytes(),
        ] {
            entries.insert(CONFIG.into(), Entry::Bytes(0o644, bad));
            let bad_out = tmp.path().join("bad.toml.tar.gz");
            write(&entries, "pinch64-aaaaaaaaaaaa", &bad_out, 1)?;
            assert!(receipt(&bad_out, A, B, None).is_err());
            fs::remove_file(bad_out)?;
        }
        entries.insert(
            CONFIG.into(),
            Entry::Bytes(0o644, VENDOR.as_bytes().to_vec()),
        );
        entries.remove("vendor/demo/data");
        write(&entries, "pinch64-aaaaaaaaaaaa", &out, 1)?;
        assert!(receipt(&out, A, B, None).is_err());
        for name in ["SOURCE.md", CONFIG, ".cargo/config", "vendor/demo/data"] {
            let mut entries = BTreeMap::new();
            add(
                &mut entries,
                name,
                Entry::Bytes(0o644, b"[source.crates-io]\n".to_vec()),
            )?;
            assert!(prepare(&mut entries, A, B, &vendor).is_err());
        }
        Ok(())
    }
}
