// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared by the compiled recipe identity and the exported source receipt.

use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256, digest::Output};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

/// The same relative name + NUL + binary digest framing as the rebuild receipt.
pub fn source_tree_sha256(directory: &Path) -> Result<String> {
    let mut digest = Sha256::new();
    for (name, path) in regular_files(directory)? {
        hash_entry(&mut digest, &name, digest_reader(File::open(path)?)?);
    }
    Ok(hex(&digest.finalize()))
}

pub(crate) fn hash_entry(digest: &mut Sha256, name: &str, hash: Output<Sha256>) {
    digest.update(name.as_bytes());
    digest.update([0]);
    digest.update(hash);
}

pub(crate) fn regular_files(directory: &Path) -> Result<Vec<(String, PathBuf)>> {
    let mut files = Vec::new();
    for entry in walkdir::WalkDir::new(directory).follow_root_links(false) {
        let entry = entry?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            ensure!(
                entry.metadata()?.file_attributes() & 0x400 == 0,
                "reparse point {}",
                entry.path().display()
            );
        }
        if entry.file_type().is_dir() {
            continue;
        }
        let path = entry.into_path();
        let name = relative_name(path.strip_prefix(directory)?)?;
        ensure!(
            path.symlink_metadata()?.is_file(),
            "unexpected non-file {}",
            path.display()
        );
        files.push((name, path));
    }
    // On Windows, Path ordering uses components, unlike the archive's slash-delimited names.
    files.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

pub(crate) fn relative_name(path: &Path) -> Result<String> {
    let name = path.to_str().context("expected a UTF-8 package path")?;
    #[cfg(windows)]
    let name = &name.replace('\\', "/");
    check_name(name)?;
    Ok(name.to_string())
}

pub(crate) fn check_name(name: &str) -> Result<()> {
    ensure!(
        !name.contains(['\\', ':', '\0']) && name.split('/').all(|s| !matches!(s, "" | "." | "..")),
        "unexpected package path {name:?}"
    );
    Ok(())
}

pub(crate) fn digest_reader(mut data: impl Read) -> Result<Output<Sha256>> {
    let mut digest = Sha256::new();
    let mut buf = [0; 64 * 1024];
    loop {
        let count = data.read(&mut buf)?;
        if count == 0 {
            break;
        }
        digest.update(&buf[..count]);
    }
    Ok(digest.finalize())
}

pub fn hex(data: &[u8]) -> String {
    use std::fmt::Write;
    let mut result = String::with_capacity(data.len() * 2);
    for byte in data {
        write!(result, "{byte:02x}").unwrap();
    }
    result
}

pub fn sha256(path: &Path) -> Result<String> {
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    Ok(hex(&digest_reader(file)?))
}
