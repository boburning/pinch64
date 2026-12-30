// SPDX-License-Identifier: GPL-3.0-or-later
//! Bind the four verified packages to a single revision, renderer and offline
//! source tree before any public name is assigned. Only the Linux core's source
//! is eligible. The Windows core can produce another archive with the same name.

use super::{SUMS, changes::Changes, inventory, is_digest, version_numbers};
use crate::{
    appimage, archive,
    inputs::{field, sha256},
    platform::{CORE, PLAYER, Platform, SYMBOLS},
    source,
};
use anyhow::{Context, Result, ensure};
use pinch64_ci::valid_sha;
use serde_json::Value;
use std::{
    fs::{self, File},
    io::{self, BufWriter, Read, Write},
    path::{Path, PathBuf},
};
use zip::ZipWriter;

pub(super) const NOTES: &str = "NOTES.md";

#[derive(clap::Args)]
pub struct Args {
    #[arg(long)]
    commit: String,
    #[arg(long)]
    tag: String,
    /// JSON produced by the changes command.
    #[arg(long)]
    changes: PathBuf,
    #[arg(long)]
    out: PathBuf,
    /// Artifact directories, Linux core first.
    #[arg(required = true)]
    inputs: Vec<PathBuf>,
}

struct Host {
    platform: Platform,
    player: PathBuf,
    core: PathBuf,
    symbols: PathBuf,
}

fn regular(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|info| info.is_file())
}

fn find(inputs: &[PathBuf], name: &str) -> Result<PathBuf> {
    let mut found = inputs
        .iter()
        .map(|dir| dir.join(name))
        .filter(|p| regular(p));
    let path = found
        .next()
        .with_context(|| format!("missing release input {name}"))?;
    ensure!(found.next().is_none(), "ambiguous release input {name}");
    Ok(path)
}

fn record(path: &Path, schema: &str, commit: &str, target: &str) -> Result<Value> {
    let name = if schema == SYMBOLS {
        "SYMBOLS.json"
    } else {
        "MANIFEST.json"
    };
    let data: Value = if path.extension().is_some_and(|e| e == "zip") {
        let mut archive = archive::read_zip(path)?;
        let mut data = Vec::new();
        archive.by_name(name)?.read_to_end(&mut data)?;
        serde_json::from_slice(&data)?
    } else {
        let mut found = None;
        archive::read_tar(path, |entry, _, reader| {
            if entry == name {
                ensure!(found.is_none(), "duplicate {name}");
                found = Some(serde_json::from_reader(reader)?);
            }
            Ok(())
        })?;
        found.with_context(|| format!("missing {name}"))?
    };
    ensure!(
        data["format"] == schema && data["commit"] == commit && data["target"] == target,
        "{} does not match {schema}, {commit} and {target}",
        path.display()
    );
    Ok(data)
}

impl Host {
    fn find(inputs: &[PathBuf], platform: Platform, short: &str) -> Result<Self> {
        let core = platform.core_base(short);
        let folders = if platform == Platform::Linux {
            &inputs[..1]
        } else {
            inputs
        };
        Ok(Self {
            platform,
            player: find(inputs, &platform.player_name(short))?,
            core: find(folders, &format!("{core}.zip"))?,
            symbols: find(inputs, &format!("{core}-symbols.zip"))?,
        })
    }

    fn check(&self, commit: &str) -> Result<(String, String)> {
        let target = self.platform.target();
        let player = record(&self.player, PLAYER, commit, target)?;
        let core = record(&self.core, CORE, commit, target)?;
        let symbols = record(&self.symbols, SYMBOLS, commit, target)?;
        let renderer = field(&player, "parallel_rdp_export")?;
        for data in [&player, &core] {
            ensure!(
                data["missing_license_texts"]
                    .as_array()
                    .is_some_and(Vec::is_empty),
                "missing license texts or no license result for {target}"
            );
            ensure!(
                valid_sha(renderer) && data["parallel_rdp_export"] == renderer,
                "invalid or inconsistent renderer commit for {target}"
            );
            let training = &data["profile_guided"];
            ensure!(
                training["inputs"].as_array().is_some_and(|a| !a.is_empty())
                    && training["profile_text_sha256"]
                        .as_str()
                        .is_some_and(is_digest),
                "missing profile-guided build receipt for {target}"
            );
        }
        let slint = field(&player, "slint")?;
        ensure!(
            version_numbers(slint).is_some() && player["license"] == "GPL-3.0-only",
            "unexpected Slint version or license for {target}"
        );
        let id = field(&symbols, "build_id")?;
        ensure!(
            !id.is_empty() && core["build_id"] == id,
            "symbols do not match the {target} core"
        );
        Ok((renderer.into(), slint.into()))
    }
}

fn check_receipt(file: &Path, suffix: &str, expected: &[u8]) -> Result<()> {
    let mut receipt = file.as_os_str().to_owned();
    receipt.push(suffix);
    let receipt = PathBuf::from(receipt);
    ensure!(
        regular(&receipt) && fs::read(&receipt)? == expected,
        "missing or stale {}",
        receipt.display()
    );
    Ok(())
}

fn merge_symbols(hosts: &[&Host], out: &Path) -> Result<()> {
    let mut merged = ZipWriter::new(BufWriter::new(File::create_new(out)?));
    for host in hosts {
        let mut zip = archive::read_zip(&host.symbols)?;
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i)?;
            let stamp = entry.last_modified().context("invalid symbols timestamp")?;
            let options = archive::zip_options(stamp, entry.unix_mode().unwrap_or(0o644));
            merged.start_file(
                format!("{}-x64/{}", host.platform.os(), entry.name()?),
                options,
            )?;
            io::copy(&mut entry, &mut merged)?;
        }
    }
    merged.finish()?.flush()?;
    Ok(())
}

fn checksums(dir: &Path, names: &[String]) -> Result<String> {
    let mut records = String::new();
    for name in names.iter().take_while(|n| *n != SUMS) {
        let hash = sha256(&dir.join(name))?;
        records.push_str(&format!("{hash}  {name}\n"));
    }
    Ok(records)
}

/// The publishing step derives its list again and fails closed on a stale or
/// changed manifest. No wildcards, machine-specific paths or notes are uploaded.
pub(super) fn verify(dir: &Path, tag: &str) -> Result<Vec<String>> {
    let names = inventory(tag)?;
    let mut expected = names.clone();
    expected.push(NOTES.into());
    expected.sort();
    let mut found = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        ensure!(entry.file_type()?.is_file(), "unexpected release entry");
        found.push(
            entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("invalid release filename"))?,
        );
    }
    found.sort();
    ensure!(found == expected, "unexpected release inventory");
    ensure!(
        fs::read(dir.join(SUMS))? == checksums(dir, &names)?.as_bytes(),
        "release checksum mismatch"
    );
    Ok(names)
}

impl Args {
    pub fn assemble(&self) -> Result<Vec<String>> {
        let Self {
            commit,
            tag,
            changes,
            out,
            inputs,
        } = self;
        let changes: Changes = serde_json::from_slice(&fs::read(changes)?)?;
        changes.check(tag, commit)?;
        let short = &commit[..12];
        let linux = Host::find(inputs, Platform::Linux, short)?;
        let windows = Host::find(inputs, Platform::Windows, short)?;
        let (renderer, slint) = linux.check(commit)?;
        ensure!(
            windows.check(commit)? == (renderer.clone(), slint.clone()),
            "inconsistent renderer or Slint versions"
        );
        let source = find(&inputs[..1], &format!("pinch64-{short}-source.tar.gz"))?;
        let digest = source::receipt(&source, commit, &renderer, None)?;
        for host in [&linux, &windows] {
            let expected = format!("{} {digest}\n", sha256(&host.player)?);
            check_receipt(&host.player, ".source-sha256", expected.as_bytes())?;
        }
        let folder = linux
            .player
            .parent()
            .context("missing Linux player folder")?;
        let image = folder.join(format!(
            "pinch64-player-{short}-{}.AppImage",
            linux.platform.target()
        ));
        ensure!(regular(&image), "missing Linux AppImage");
        check_receipt(
            &image,
            ".inputs.json",
            &appimage::pack_receipt(&linux.player, &image, folder)?,
        )?;

        let release = out.join("release");
        ensure!(
            !release.try_exists()?,
            "release output already exists: {}",
            release.display()
        );
        fs::create_dir_all(out)?;
        let staging = tempfile::tempdir_in(out)?;
        let dir = staging.path();
        let names = inventory(tag)?;
        for (built, name) in [
            &windows.player,
            &linux.player,
            &windows.core,
            &linux.core,
            &source,
            &image,
        ]
        .iter()
        .zip(&names)
        {
            fs::copy(built, dir.join(name))?;
        }
        appimage::bundle(folder, &dir.join(&names[6]), tag, commit)?;
        merge_symbols(&[&linux, &windows], &dir.join(&names[7]))?;
        fs::write(dir.join(SUMS), checksums(dir, &names)?)?;
        fs::write(dir.join(NOTES), changes.notes(&slint)?)?;
        fs::rename(dir, release)?;
        Ok(names)
    }
}

#[cfg(test)]
mod tests;
