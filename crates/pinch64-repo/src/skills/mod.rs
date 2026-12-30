// SPDX-License-Identifier: GPL-3.0-or-later

//! Offline checks for the repository's instruction-only skill profile.
//! Only the canonical .agents tree is an input to mirror generation.

mod links;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result, bail, ensure};
use clap::Args;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(Args)]
pub struct Options {
    /// Refresh known generated files. Never delete extras.
    #[arg(long)]
    write: bool,
    /// Checkout to validate.
    #[arg(long, default_value = ".")]
    root: PathBuf,
}

impl Options {
    pub fn run(&self) -> Result<()> {
        let (count, drift) = maintain(&self.root, self.write).context("skills")?;
        let status = if self.write {
            format!("{drift} mirrored files refreshed")
        } else {
            "mirrors match".into()
        };
        println!("skills: {count} valid; {status}");
        let guides = guides(&self.root).context("guides")?;
        println!("guides: local links and headings resolve in {guides} files");
        Ok(())
    }
}

type Files = BTreeMap<PathBuf, Vec<u8>>;

fn directory(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ordinary(&meta, path)?;
            ensure!(meta.is_dir(), "Expected directory at {}", path.display());
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn ordinary(meta: &fs::Metadata, path: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Also reject junctions. FileType::is_symlink does not include these.
        ensure!(
            meta.file_attributes() & 0x400 == 0,
            "Unsupported reparse point at {}",
            path.display()
        );
    }
    ensure!(
        !meta.is_symlink(),
        "Unsupported symlink at {}",
        path.display()
    );
    Ok(())
}

fn inventory(root: &Path, base: &str, required: bool) -> Result<Files> {
    let parent = root.join(base);
    let folder = parent.join("skills");
    let mut files = Files::new();
    if directory(&parent)? && directory(&folder)? {
        for entry in fs::read_dir(&folder)? {
            let dir = entry?.path();
            let name = dir
                .file_name()
                .and_then(|n| n.to_str())
                .context("Expected skill directory name")?;
            ensure!(
                directory(&dir)?
                    && name.len() <= 64
                    && name.split('-').all(|s| !s.is_empty()
                        && s.bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())),
                "Invalid skill directory {name}"
            );
            for entry in fs::read_dir(&dir)? {
                let path = entry?.path();
                let meta = path.symlink_metadata()?;
                ordinary(&meta, &path)?;
                ensure!(
                    meta.is_file()
                        && matches!(
                            path.file_name().and_then(|s| s.to_str()),
                            Some("SKILL.md" | "LICENSE.txt")
                        ),
                    "Unexpected skill component {}",
                    path.display()
                );
                files.insert(path.strip_prefix(&folder)?.to_owned(), fs::read(&path)?);
            }
            ensure!(
                !required || files.contains_key(&Path::new(name).join("SKILL.md")),
                "Missing SKILL.md in {name}"
            );
        }
    }
    ensure!(!required || !files.is_empty(), "No canonical skills found");
    Ok(files)
}

#[derive(Deserialize)]
struct Record {
    version: u32,
    adaptations: Vec<Adaptation>,
}

#[derive(Deserialize)]
struct Adaptation {
    skill: String,
    revision: String,
    source_sha256: String,
    license_sha256: String,
}

fn validate(root: &Path, files: &Files) -> Result<usize> {
    let mut headings = BTreeMap::new();
    let mut names = BTreeSet::new();
    let mut notices = BTreeSet::new();
    for (relative, bytes) in files {
        let name = relative
            .parent()
            .and_then(Path::to_str)
            .context("Invalid skill directory")?;
        if relative.ends_with("LICENSE.txt") {
            notices.insert(name);
            continue;
        }
        let text = std::str::from_utf8(bytes)?;
        let lines: Vec<_> = text.lines().collect();
        ensure!(
            lines.len() >= 6
                && lines[0] == "---"
                && lines[1] == format!("name: {name}")
                && lines[3] == "---",
            "{name} requires only name and quoted description frontmatter"
        );
        let value = lines[2]
            .strip_prefix("description: ")
            .context("Missing description")?;
        let description: String = serde_json::from_str(value)?;
        ensure!(
            !description.trim().is_empty()
                && description.chars().count() <= 1024
                && !description.contains(['\n', '\r']),
            "Invalid description for {name}"
        );
        let body = lines[4..].join("\n");
        ensure!(
            !body.trim().is_empty() && !body.contains("[TODO"),
            "Empty or unfinished body for {name}"
        );
        ensure!(
            !body.contains("!`"),
            "Dynamic shell commands are outside the instruction-only profile for {name}"
        );
        links::check(
            root,
            &root.join(".agents/skills").join(relative),
            &body,
            &mut headings,
            false,
        )
        .with_context(|| format!("Invalid reference in {name}"))?;
        names.insert(name);
    }
    let record: Record =
        serde_json::from_slice(&fs::read(root.join("tools/skills/provenance.json"))?)?;
    ensure!(record.version == 1, "Unsupported provenance record");
    let digest = |s: &str, n| {
        s.len() == n
            && s.bytes()
                .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
    };
    for entry in record.adaptations {
        let name = entry.skill.as_str();
        ensure!(
            names.contains(name) && notices.remove(name),
            "Unknown or duplicate adaptation or missing license for {name}"
        );
        ensure!(
            digest(&entry.revision, 40) && digest(&entry.source_sha256, 64),
            "Unpinned adaptation for {name}"
        );
        let bytes = &files[&Path::new(name).join("LICENSE.txt")];
        ensure!(
            !bytes.is_empty() && hex::encode(Sha256::digest(bytes)) == entry.license_sha256,
            "Empty or altered license for {name}"
        );
    }
    ensure!(
        notices.is_empty(),
        "Every bundled license needs an adaptation provenance record"
    );
    Ok(names.len())
}

/// The guides that agents and contributors start from: the root documents,
/// `docs/*.md` and each tool's or crate's README. Dated records under
/// `docs/audits` describe an earlier revision and stay out.
fn guide_files(root: &Path) -> Result<Vec<PathBuf>> {
    let mut found: Vec<PathBuf> = ["AGENTS.md", "CONTRIBUTING.md", "README.md", "SECURITY.md"]
        .iter()
        .map(|name| root.join(name))
        .filter(|path| path.is_file())
        .collect();
    let markdown = |path: &Path| path.extension().is_some_and(|e| e == "md") && path.is_file();
    if directory(&root.join("docs"))? {
        for entry in fs::read_dir(root.join("docs"))? {
            let path = entry?.path();
            if markdown(&path) {
                found.push(path);
            }
        }
    }
    for parent in ["tools", "crates"] {
        if directory(&root.join(parent))? {
            for entry in fs::read_dir(root.join(parent))? {
                let path = entry?.path().join("README.md");
                if markdown(&path) {
                    found.push(path);
                }
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Check that every relative link in the guides names a file in the checkout
/// and, for Markdown, a heading in it. A renamed heading or a moved file then
/// fails here, not in a later reader's session.
fn guides(root: &Path) -> Result<usize> {
    let root = root.canonicalize()?;
    let mut headings = BTreeMap::new();
    let files = guide_files(&root)?;
    for path in &files {
        let name = path.strip_prefix(&root)?.display().to_string();
        let text = fs::read_to_string(path).with_context(|| format!("Read {name}"))?;
        links::check(&root, path, &text, &mut headings, true)
            .with_context(|| format!("Invalid reference in {name}"))?;
    }
    Ok(files.len())
}

fn maintain(root: &Path, write: bool) -> Result<(usize, usize)> {
    let root = root.canonicalize()?;
    let files = inventory(&root, ".agents", true)?;
    let count = validate(&root, &files)?;
    let mirror = inventory(&root, ".claude", false)?;
    if let Some(extra) = mirror.keys().find(|p| !files.contains_key(*p)) {
        bail!(
            "Unexpected mirror file {}. Inspect and remove explicitly.",
            extra.display()
        );
    }
    let drift: Vec<_> = files
        .iter()
        .filter(|(k, v)| mirror.get(*k) != Some(v))
        .collect();
    if write {
        for (name, content) in &drift {
            let path = root.join(".claude/skills").join(name);
            let folder = path.parent().unwrap();
            fs::create_dir_all(folder)?;
            // Replace this entry atomically. In-place truncation would modify
            // unrelated files if a mirror had been hard-linked by a reader.
            let mut staged = tempfile::NamedTempFile::new_in(folder)?;
            staged.write_all(content)?;
            staged.persist(path)?;
        }
    } else if !drift.is_empty() {
        let files = drift
            .iter()
            .map(|(p, _)| p.display().to_string())
            .collect::<Vec<_>>();
        bail!(
            "Mirror drift in {}. Run cargo xtask skills --write",
            files.join(", ")
        );
    }
    Ok((count, drift.len()))
}
