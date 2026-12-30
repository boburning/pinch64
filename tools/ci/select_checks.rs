// SPDX-License-Identifier: GPL-3.0-or-later
//! Single-file bootstrap. On PRs the workflow extracts this source from
//! the tested base and runs rustc outside the checkout. No Cargo, project
//! configuration, downloads or PR code can authorize fewer checks.
//!
//! The installed hooks compile in the same parser for advisory suggestions.

use std::collections::HashSet;
use std::env;
use std::process::Command;

#[derive(Debug)]
pub struct Change<'a> {
    pub path: &'a [u8],
    pub mode: &'a [u8],
    pub oid: &'a [u8],
    pub status: u8,
    old_mode: &'a [u8],
}

fn mode(value: &[u8]) -> bool {
    matches!(
        value,
        b"000000" | b"100644" | b"100755" | b"120000" | b"160000"
    )
}

pub fn object_id(value: &[u8]) -> bool {
    // Git can abbreviate object names in a raw diff.
    (4..=64).contains(&value.len())
        && value
            .iter()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c))
}

/// Parse --raw -z --no-renames output without converting filenames to text.
/// A log may contain a path many times. A single diff may not.
pub fn changes(raw: &[u8]) -> Option<Vec<Change<'_>>> {
    if raw.is_empty() {
        return Some(vec![]);
    }
    let mut fields = raw.strip_suffix(b"\0")?.split(|&c| c == 0);
    let mut result = Vec::new();
    while let Some(header) = fields.next() {
        let mut parts = header.split(|&c| c == b' ');
        let old_mode = parts.next()?.strip_prefix(b":")?;
        let mode_new = parts.next()?;
        let old_oid = parts.next()?;
        let oid = parts.next()?;
        let status = match parts.next()? {
            [c @ (b'A' | b'M' | b'T' | b'D')] => *c,
            _ => return None,
        };
        let path = fields.next()?;
        if parts.next().is_some()
            || path
                .split(|&c| c == b'/')
                .any(|segment| matches!(segment, b"" | b"." | b".."))
            || !mode(old_mode)
            || !mode(mode_new)
            || !object_id(old_oid)
            || !object_id(oid)
            || (status == b'A') != (old_mode == b"000000")
            || (status == b'A') != old_oid.iter().all(|&c| c == b'0')
            || (status == b'D') != (mode_new == b"000000")
            || status == b'D' && oid.iter().any(|&c| c != b'0')
        {
            return None;
        }
        result.push(Change {
            path,
            mode: mode_new,
            oid,
            status,
            old_mode,
        });
    }
    Some(result)
}

fn dependency_input(path: &[u8]) -> bool {
    matches!(
        path.rsplit(|&c| c == b'/').next(),
        Some(b"Cargo.lock" | b"Cargo.toml")
    ) || path.starts_with(b".cargo/")
        || path.starts_with(b".github/actions/cargo-deny/")
        || path.starts_with(b"crates/pinch64-package/src/advisories/")
        || path.starts_with(b"crates/pinch64-package/src/inputs/")
        || matches!(
            path,
            b"deny.toml"
                | b".github/workflows/advisories.yml"
                | b"tools/ci/select_checks.rs"
                | b"crates/pinch64-ci/src/github.rs"
                | b"crates/pinch64-ci/src/lib.rs"
                | b"crates/pinch64-xtask/src/main.rs"
                | b"crates/pinch64-repo/src/main.rs"
                | b"crates/pinch64-repo/src/setup.rs"
                | b"tools/ci/aux-tools.toml"
                | b"crates/pinch64-package/build.rs"
                | b"crates/pinch64-package/src/fingerprint.rs"
                | b"crates/pinch64-package/src/interrupt.rs"
                | b"crates/pinch64-package/src/main.rs"
                | b"crates/pinch64-package/src/lib.rs"
                | b"crates/pinch64-package/src/advisories.rs"
                | b"crates/pinch64-package/src/inputs.rs"
        )
}

/// None means the diff cannot justify omitting *either* check.
/// `pr` also allows what only a PR may omit; main runs every check for it.
pub fn classify(raw: &[u8], pr: bool) -> Option<(bool, bool)> {
    let changes = changes(raw)?;
    let mut seen = HashSet::new();
    if changes.is_empty() || changes.iter().any(|c| !seen.insert(c.path)) {
        return None;
    }
    let unrelated = changes.iter().all(|c| {
        matches!(
            (c.old_mode, c.mode, c.status),
            (b"100644", b"100644", b'M') | (b"000000", b"100644", b'A')
        ) && (matches!(c.path, b"README.md" | b"CONTRIBUTING.md" | b"SECURITY.md")
            || c.path.starts_with(b"docs/") && c.path.ends_with(b".md")
            // Only the developer tools read the Android app's files, and the
            // repository checks always test those.
            || pr && c.path.starts_with(b"android/") && !dependency_input(c.path)
            || pr
                && changes.len() == 1
                && c.path == b"docs/compatibility.json"
                && c.status == b'M')
    });
    Some((unrelated, changes.iter().any(|c| dependency_input(c.path))))
}

fn git(args: &[&str]) -> Option<Vec<u8>> {
    let result = Command::new("git").args(args).output().ok()?;
    result.status.success().then_some(result.stdout)
}

fn verified_parent(head: &str, parent: &str) -> Option<bool> {
    if env::var("GITHUB_REPOSITORY").ok()? != "boburning/pinch64"
        || env::var("GITHUB_REF").ok()? != "refs/heads/main"
        || env::var("GITHUB_SHA").ok()? != head
    {
        return Some(false);
    }
    let event = Command::new("jq")
        .args(["-se", "--arg", "head", head, "--arg", "parent", parent])
        .arg(r#"length == 1 and (.[0] | .ref == "refs/heads/main" and .forced == false and .before == $parent and .after == $head)"#)
        .arg(env::var_os("GITHUB_EVENT_PATH")?)
        .output()
        .ok()?;
    if !event.status.success() {
        return Some(false);
    }
    // Only trusted main, and only a single eligible prose commit, reaches
    // the same exact run + Required job check used by preview qualification.
    // A cold rustup, Cargo cache, compiler or network stall must not use
    // the entire five-minute scope job. GNU timeout kills the process
    // group, leaving room to emit the conservative selection on Ubuntu.
    let result = Command::new("timeout")
        .args([
            "--kill-after=5s",
            "120s",
            "cargo",
            "xtask",
            "ci",
            "required-state",
            parent,
        ])
        .output()
        .ok()?;
    Some(result.status.success() && result.stdout == b"success\n")
}

fn select(event: &str) -> Option<(bool, bool)> {
    let pr = match event {
        "pull_request" => true,
        "push" => false,
        _ => return None,
    };
    let revision = String::from_utf8(git(&["rev-list", "-1", "--parents", "HEAD"])?).ok()?;
    let parents: Vec<_> = revision.split_ascii_whitespace().collect();
    if parents.len() != (if pr { 3 } else { 2 })
        || parents
            .iter()
            .any(|id| id.len() != 40 || !object_id(id.as_bytes()))
        || (pr
            && (env::var("GITHUB_BASE_REF").ok()? != "main"
                || env::var("GITHUB_SHA").ok()? != parents[0]
                || env::var("PR_BASE").ok()? != parents[1]
                || env::var("PR_HEAD").ok()? != parents[2]))
    {
        return None;
    }
    let diff = git(&[
        "diff",
        "--raw",
        "-z",
        "--no-renames",
        "--no-ext-diff",
        "--ignore-submodules=none",
        "HEAD^1",
        "HEAD",
        "--",
    ])?;
    let (unrelated, dependencies) = classify(&diff, pr)?;
    let omit_native = unrelated && (pr || verified_parent(parents[0], parents[1])?);
    Some((!omit_native, pr && dependencies))
}

// Also compiled as a module in the optional installed hooks.
#[allow(dead_code)]
fn main() {
    let event = env::var("GITHUB_EVENT_NAME").unwrap_or_default();
    // The advisory monitor owns the unchanged lock on main. Even a broken
    // diff cannot turn its date-dependent result into an integration gate.
    let (native, advisories) = select(&event).unwrap_or((true, event != "push"));
    println!("native={native}\nadvisories={advisories}");
}
