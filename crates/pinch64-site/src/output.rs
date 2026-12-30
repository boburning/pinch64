// SPDX-License-Identifier: GPL-3.0-or-later

//! Only replace an empty directory or a prior site with the exact producer
//! marker and no unrelated files. Stage on the same filesystem. Keep the
//! previous tree recoverable even if installation and rollback both fail.

use crate::source::read_json;
use anyhow::{Context, Result, bail, ensure};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

pub const PRODUCER: &str = "pinch64-public-site/v1";
const FILES: [&str; 8] = [
    "index.html",
    "catalog.html",
    "catalog.js",
    "style.css",
    "app.js",
    "site.json",
    ".nojekyll",
    "n64.csv",
];

fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Reject directory junctions and other reparse points too.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

fn destination(root: &Path, path: &Path) -> Result<PathBuf> {
    ensure!(
        !path.as_os_str().is_empty()
            && !path.components().any(|c| matches!(c, Component::ParentDir)),
        "output needs an explicit directory without '..'"
    );
    let path = std::path::absolute(path)?;
    let root = fs::canonicalize(root)?;
    let mut existing = path.as_path();
    for part in path.ancestors() {
        match fs::symlink_metadata(part) {
            Ok(meta) => ensure!(
                meta.is_dir() && !linked(&meta),
                "output must be a directory without symbolic links"
            ),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                existing = part.parent().context("missing output volume")?
            }
            Err(e) => return Err(e.into()),
        }
    }
    let actual = fs::canonicalize(existing)?.join(path.strip_prefix(existing)?);
    ensure!(
        !root.starts_with(&actual),
        "output must not replace the repository or an ancestor"
    );
    if actual.starts_with(&root) {
        let target = root.join("target");
        ensure!(
            actual != target && actual.starts_with(target),
            "outputs inside the checkout must be below target/"
        );
    }
    Ok(path)
}

fn owned(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_dir() && !linked(&meta),
        "output must be a regular directory"
    );
    let mut empty = true;
    for item in fs::read_dir(path)? {
        let item = item?;
        let meta = fs::symlink_metadata(item.path())?;
        ensure!(
            meta.is_file()
                && !linked(&meta)
                && item
                    .file_name()
                    .to_str()
                    .is_some_and(|s| FILES.contains(&s)),
            "output contains files not owned by the public-site generator"
        );
        empty = false;
    }
    if !empty {
        let marker = read_json(&path.join("site.json"))?;
        ensure!(
            marker["producer"] == PRODUCER,
            "existing output is not a generated Pinch64 site"
        );
    }
    Ok(())
}

pub fn publish(root: &Path, path: &Path, files: [(&str, Vec<u8>); 8]) -> Result<()> {
    replace(root, path, &files, |src, dst| fs::rename(src, dst))
}

fn replace(
    root: &Path,
    path: &Path,
    files: &[(&str, Vec<u8>)],
    install: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> Result<()> {
    let output = destination(root, path)?;
    let parent = output.parent().context("missing output parent")?;
    let exists = output.try_exists()?;
    if exists {
        owned(&output)?;
    }
    fs::create_dir_all(parent)?;
    let stage = tempfile::Builder::new()
        .prefix(".pinch64-site-")
        .tempdir_in(parent)?;
    let ready = stage.path().join("new");
    fs::create_dir(&ready)?;
    for (name, contents) in files {
        ensure!(FILES.contains(name), "unrecognized publication filename");
        fs::write(ready.join(name), contents)?;
    }
    // Refuse to clear an output that picked up unrelated files while the
    // new site was staging. A failed second rename restores that tree.
    let previous = stage.path().join("previous");
    if exists {
        fs::rename(&output, &previous)?;
    }
    let result = (|| -> Result<()> {
        if exists {
            owned(&previous)?;
        }
        install(&ready, &output)?;
        Ok(())
    })();
    if let Err(error) = result {
        if exists && let Err(restore) = fs::rename(&previous, &output) {
            let _ = stage.keep();
            bail!(
                "publication failed ({error:#}) and rollback failed ({restore}). Previous output preserved under {}",
                previous.display()
            );
        }
        return Err(error);
    }
    stage.close()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn site() -> [(&'static str, Vec<u8>); 2] {
        [
            ("index.html", b"old".to_vec()),
            (
                "site.json",
                format!(r#"{{"producer":"{PRODUCER}"}}"#).into_bytes(),
            ),
        ]
    }
    fn put(root: &Path, out: &Path) -> Result<()> {
        replace(root, out, &site(), |src, dst| fs::rename(src, dst))
    }

    #[test]
    fn unrelated_work_and_ancestors_are_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        fs::create_dir(&root).unwrap();
        for out in [
            dir.path().to_owned(),
            root.clone(),
            root.join("site"),
            root.join("target"),
            root.join("target/../docs"),
        ] {
            assert!(put(&root, &out).is_err());
        }
        let out = root.join("target/site");
        put(&root, &out).unwrap();
        fs::write(out.join("keep"), "valuable").unwrap();
        assert!(put(&root, &out).is_err());
        assert_eq!(fs::read_to_string(out.join("keep")).unwrap(), "valuable");
        fs::remove_file(out.join("keep")).unwrap();
        fs::write(out.join("site.json"), br#"{"producer":"other"}"#).unwrap();
        assert!(put(&root, &out).is_err());
    }

    #[test]
    fn failed_final_rename_restores_previous_artifact() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("target/site");
        put(dir.path(), &out).unwrap();
        assert!(
            replace(
                dir.path(),
                &out,
                &[("index.html", b"new".to_vec())],
                |_, _| Err(io::Error::other("refused"))
            )
            .is_err()
        );
        assert_eq!(fs::read(out.join("index.html")).unwrap(), b"old");
        assert_eq!(fs::read_dir(out.parent().unwrap()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn reject_output_links_linked_parents_and_borrowed_markers() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        fs::create_dir_all(root.join("target")).unwrap();
        let external = dir.path().join("external");
        put(&root, &external).unwrap();
        let linked = root.join("target/linked");
        symlink(&external, &linked).unwrap();
        assert!(put(&root, &linked).is_err());
        assert!(put(&root, &linked.join("child")).is_err());
        assert!(!external.join("child").exists());
        let out = root.join("target/site");
        fs::create_dir(&out).unwrap();
        symlink(external.join("site.json"), out.join("site.json")).unwrap();
        assert!(put(&root, &out).is_err());
        assert!(out.join("site.json").is_symlink());
    }
}
