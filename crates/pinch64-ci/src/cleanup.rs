// SPDX-License-Identifier: GPL-3.0-or-later

//! Read-only retirement receipts. No path in a receipt is ever a deletion
//! request. Check both names because a worktree can be moved or recreated.

use anyhow::{Context, Result, ensure};
use clap::Subcommand;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    env, fs, io,
    path::{Component, Path, PathBuf},
    process::{Command, ExitCode},
};

#[derive(Subcommand)]
pub enum Cleanup {
    /// Record the other, owned linked checkouts as a private JSON receipt.
    Capture {
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
    /// Read the original receipt on stdin and verify absence.
    Verify,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    common: PathBuf,
    trees: BTreeMap<String, PathBuf>,
}

fn git(root: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .current_dir(root)
        .arg("--no-optional-locks")
        .args(args)
        .output()?;
    ensure!(
        out.status.success(),
        "Git failed to inspect {}",
        root.display()
    );
    Ok(String::from_utf8(out.stdout)?)
}

fn git_path(root: &Path, which: &str) -> Result<PathBuf> {
    let text = git(root, &["rev-parse", "--path-format=absolute", which])?;
    Ok(dunce::canonicalize(
        text.strip_suffix('\n').unwrap_or(&text),
    )?)
}

fn registered() -> Result<HashSet<PathBuf>> {
    let text = git(Path::new("."), &["worktree", "list", "--porcelain", "-z"])?;
    let records = text
        .strip_suffix("\0\0")
        .context("Incomplete Git worktree list")?;
    records
        .split("\0\0")
        .map(|record| {
            let path = record
                .split('\0')
                .next()
                .and_then(|s| s.strip_prefix("worktree "))
                .context("Invalid Git worktree record")?;
            ensure!(Path::new(path).is_absolute(), "Relative checkout path");
            Ok(PathBuf::from(path))
        })
        .collect()
}

fn capture(common: PathBuf, paths: &[PathBuf], registered: &HashSet<PathBuf>) -> Result<Receipt> {
    let current = dunce::canonicalize(".")?;
    let mut trees = BTreeMap::new();
    for raw in paths {
        let path = std::path::absolute(raw)?;
        ensure!(
            dunce::canonicalize(&path)? == path,
            "Use the canonical checkout path: {}",
            path.display()
        );
        ensure!(
            path != current && registered.contains(&path),
            "Expected another registered worktree: {}",
            path.display()
        );
        let admin = git_path(&path, "--absolute-git-dir")?;
        ensure!(
            admin.parent() == Some(common.join("worktrees").as_path())
                && git_path(&path, "--git-common-dir")? == common
                && git_path(&path, "--show-toplevel")? == path,
            "Expected a linked worktree of this repository: {}",
            path.display()
        );
        let key = admin
            .file_name()
            .and_then(|s| s.to_str())
            .context("Invalid worktree metadata name")?;
        ensure!(
            trees.insert(key.to_owned(), path).is_none(),
            "Duplicate worktree: {key}"
        );
    }
    Ok(Receipt { common, trees })
}

fn present(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn redirected(path: &Path) -> Result<bool> {
    for part in path.ancestors() {
        if present(part)? {
            // A dangling link counts as a hold, even for a removed child.
            return Ok(part.is_symlink() || dunce::canonicalize(part)? != part);
        }
    }
    Ok(true)
}

fn verify(common: PathBuf, registered: &HashSet<PathBuf>, record: Receipt) -> Result<ExitCode> {
    ensure!(
        record.common == common,
        "Receipt belongs to another repository"
    );
    ensure!(!record.trees.is_empty(), "Empty worktree inventory");
    let mut pending = false;
    for (key, path) in &record.trees {
        ensure!(
            Path::new(key).file_name() == Some(key.as_ref())
                && path.is_absolute()
                && !path.components().any(|part| part == Component::ParentDir),
            "Invalid worktree entry"
        );
        let mut reasons = Vec::new();
        if redirected(path)? {
            reasons.push("redirected path");
        }
        if present(path)? {
            reasons.push("directory entry remains");
        }
        if registered.contains(path) {
            reasons.push("still registered");
        }
        if present(&common.join("worktrees").join(key))? {
            reasons.push("Git metadata remains (possibly moved or reused)");
        }
        if !reasons.is_empty() {
            eprintln!("{}: {}", path.display(), reasons.join(", "));
            pending = true;
        }
    }
    if pending {
        Ok(ExitCode::FAILURE)
    } else {
        println!(
            "Verified removal of {} recorded worktree(s).",
            record.trees.len()
        );
        Ok(ExitCode::SUCCESS)
    }
}

impl Cleanup {
    fn check(self) -> Result<ExitCode> {
        ensure!(
            ["GIT_DIR", "GIT_COMMON_DIR", "GIT_WORK_TREE"]
                .iter()
                .all(|k| env::var_os(k).is_none()),
            "Run outside Git hooks without repository overrides"
        );
        let common = git_path(Path::new("."), "--git-common-dir")?;
        let registered = registered()?;
        match self {
            Self::Capture { paths } => {
                println!(
                    "{}",
                    serde_json::to_string(&capture(common, &paths, &registered)?)?
                );
                Ok(ExitCode::SUCCESS)
            }
            Self::Verify => verify(
                common,
                &registered,
                serde_json::from_reader(io::stdin().lock())?,
            ),
        }
    }

    pub fn run(self) -> ExitCode {
        self.check().unwrap_or_else(|error| {
            eprintln!("Cleanup unverified: {error:#}");
            ExitCode::from(2)
        })
    }
}
