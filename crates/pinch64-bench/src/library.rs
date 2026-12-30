// SPDX-License-Identifier: GPL-3.0-or-later

//! Opt-in preparation of a single private Linux test input. Keep verified
//! sources separate from mutable working files. Neither remote paths nor
//! archive member names ever become local destinations.

mod archive;
mod transport;

use crate::{printable, process};
use anyhow::{Context, Result, anyhow, ensure};
use clap::{Args, Subcommand};
use pinch64_artifacts::{digest, is_sha, parse_json, read_input, write_new};
use std::{
    collections::BTreeMap,
    env,
    io::Write,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::ExitCode,
};
use unicase::UniCase;

const LIMIT: usize = 128 * 1024 * 1024;
const CATALOG_LIMIT: usize = 4 * 1024 * 1024;
const INDEX: &str = "pinch64-testing/catalog.json";
const EXTENSIONS: &[&str] = &[
    "bin", "rom", "z64", "v64", "n64", "gb", "gbc", "ndd", "mpk", "srm", "sav", "eep", "fla",
    "sra", "txt",
];

#[derive(Args)]
pub(crate) struct Options {
    /// Only read already cached and verified inputs.
    #[arg(long)]
    offline: bool,
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// List matching catalog names by case-insensitive substring.
    List { query: String },
    /// Regenerate one working copy and print its local path.
    Get { name: String },
}

impl Options {
    pub fn run(self) -> Result<ExitCode> {
        process::interruptible()?;
        let home = env::home_dir().context("could not locate the home directory")?;
        let cache = private_cache(&home)?;
        let entries = catalog(&cache, self.offline)?;
        let mut out = std::io::stdout().lock();
        match self.action {
            Action::List { query } => {
                let query = UniCase::new(query).to_folded_case();
                for name in entries.keys() {
                    process::check_running()?;
                    if UniCase::new(name).to_folded_case().contains(&query) {
                        writeln!(out, "{name}")?;
                    }
                }
            }
            Action::Get { name } => {
                let hash = entries.get(&name).context("input absent from catalog")?;
                let path = prepare(&cache, &name, hash, self.offline)?;
                out.write_all(path.as_os_str().as_encoded_bytes())?;
                writeln!(out)?;
            }
        }
        Ok(ExitCode::SUCCESS)
    }
}

fn private_cache(home: &Path) -> Result<PathBuf> {
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()?;
    let mut dir = home.canonicalize()?;
    // Resolve existing parents one by one. If ~/.cache points into a
    // checkout, refuse it before creating anything there.
    for part in [".cache", "pinch64", "private-library"] {
        ensure!(
            !dir.starts_with(&checkout) && !dir.join(".git").try_exists()?,
            "private cache must be outside the checkout"
        );
        let next = dir.join(part);
        if part == "private-library" {
            ensure!(!next.is_symlink(), "refusing a redirected private cache");
        }
        if !next.try_exists()? {
            pinch64_artifacts::cache_directory(&next)?;
        }
        dir = next
            .canonicalize()
            .context("could not locate the private cache")?;
        ensure!(
            dir.is_dir()
                && !dir.starts_with(&checkout)
                && !dir
                    .ancestors()
                    .any(|p| p.join(".git").try_exists().unwrap_or(true)),
            "private cache must be outside the checkout"
        );
    }
    let info = dir.metadata()?;
    ensure!(
        info.uid() == rustix::process::geteuid().as_raw() && info.mode() & 0o077 == 0,
        "use an owner-only private cache directory"
    );
    Ok(dir)
}

fn replace(path: &Path, data: &[u8]) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().context("invalid cache path")?)?;
    temp.write_all(data)?;
    temp.flush()?;
    process::check_running()?;
    temp.persist(path)
        .context("could not publish private input")?;
    Ok(())
}

fn cached(path: &Path, limit: usize) -> Result<Vec<u8>> {
    ensure!(!path.is_symlink(), "refusing a redirected cache entry");
    let data = read_input(path, limit)?;
    ensure!(!data.is_empty(), "empty or oversized input");
    Ok(data)
}

fn parse_catalog(data: &[u8]) -> Result<BTreeMap<String, String>> {
    let document = parse_json(data)?;
    let mut entries = BTreeMap::new();
    for (name, hash) in document.as_object().context("expected a library catalog")? {
        ensure!(
            ["roms/", "bios/", "pinch64-testing/"]
                .iter()
                .any(|prefix| name.starts_with(prefix))
                && printable(name)
                && !name.contains('\\')
                && name
                    .split('/')
                    .all(|part| !part.is_empty() && !part.starts_with('.'))
                && is_sha(hash),
            "invalid library catalog entry"
        );
        entries.insert(name.clone(), hash.as_str().unwrap().to_owned());
    }
    Ok(entries)
}

fn catalog(cache: &Path, offline: bool) -> Result<BTreeMap<String, String>> {
    let path = cache.join("catalog.json");
    let data = if offline {
        cached(&path, CATALOG_LIMIT)?
    } else {
        transport::download(INDEX, CATALOG_LIMIT)?
    };
    let entries = parse_catalog(&data)?;
    if !offline {
        replace(&path, &data)?;
    }
    Ok(entries)
}

fn extension(name: &str) -> Result<String> {
    Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .context("unsupported test input type")
}

fn prepare(cache: &Path, name: &str, hash: &str, offline: bool) -> Result<PathBuf> {
    let source = cache.join(format!("{hash}.source"));
    let data = if source.try_exists()? {
        let bytes = cached(&source, LIMIT)?;
        ensure!(
            digest(&bytes) == hash,
            "corrupt cached source, remove it and retry"
        );
        bytes
    } else {
        ensure!(!offline, "source unavailable offline");
        let bytes = transport::download(name, LIMIT)?;
        ensure!(digest(&bytes) == hash, "download SHA-256 mismatch");
        process::check_running()?;
        write_new(&source, &bytes, "verified source")?;
        bytes
    };
    let suffix = extension(name)?;
    let (suffix, bytes) = match suffix.as_str() {
        "zip" => {
            archive::zip(&source, &data).map_err(|_| anyhow!("expected one bounded ZIP member"))?
        }
        "7z" => archive::seven(&source)?,
        _ => (suffix, data),
    };
    ensure!(
        EXTENSIONS.contains(&suffix.as_str()),
        "unsupported test input type"
    );
    let path = cache.join(format!("{hash}.{suffix}"));
    replace(&path, &bytes)?;
    Ok(path)
}

#[cfg(test)]
mod tests;
