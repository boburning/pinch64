// SPDX-License-Identifier: GPL-3.0-or-later

//! Inspect index objects and each outgoing change, including an addition
//! that disappears before the last commit of a push.

use super::install::template;
use super::protection::{PRIVATE, fixture, sensitive};
use super::repo::{Repo, capture, digest, git, git_status, git_timed, observer};
use super::selection::{Change, changes, object_id};
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::io::{self, BufRead, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::{Duration, Instant};

const RAW: &[&str] = &[
    "--no-abbrev",
    "--raw",
    "-z",
    "--no-renames",
    "--no-ext-diff",
];
type Warnings = BTreeSet<&'static str>;

fn blob(repo: &Repo, change: &Change<'_>) -> Result<Vec<u8>> {
    git(
        &repo.root,
        &["cat-file", "blob", std::str::from_utf8(change.oid)?],
    )
}

fn inspect(repo: &Repo, raw: &[u8], warnings: &mut Warnings) -> Result<()> {
    for change in changes(raw).context("Incomplete raw diff")? {
        let path = Path::new(OsStr::from_bytes(change.path));
        if change.status == b'D' || !sensitive(path) {
            continue;
        }
        if let Some(expected) = fixture(path)
            && change.mode == b"100644"
            && digest(blob(repo, &change)?) == expected
        {
            continue;
        }
        warnings.insert(PRIVATE);
        break;
    }
    Ok(())
}

fn remaining(deadline: Instant) -> Duration {
    deadline.saturating_duration_since(Instant::now())
}

fn format_source(
    repo: &Repo,
    data: &[u8],
    deadline: Instant,
) -> Result<(std::process::ExitStatus, Vec<u8>)> {
    // Resolve the formatter outside a mutable checkout. A linked branch's
    // toolchain file cannot redirect the observer to a local executable.
    let mut formatter = observer("rustfmt")?;
    formatter
        .current_dir(&repo.home)
        .env("RUSTUP_AUTO_INSTALL", "0")
        .args([
            "--edition",
            "2024",
            "--emit",
            "stdout",
            "--config",
            "skip_children=true",
        ]);
    if let Some(toolchain) = option_env!("RUSTUP_TOOLCHAIN") {
        formatter.env("RUSTUP_TOOLCHAIN", toolchain);
    }
    capture(&mut formatter, remaining(deadline), Some(data.to_vec()))
}

fn formatting(repo: &Repo, raw: &[u8], deadline: Instant, warnings: &mut Warnings) -> Result<()> {
    for change in changes(raw).context("Incomplete raw diff")? {
        if !change.mode.starts_with(b"100") {
            continue;
        }
        if Instant::now() >= deadline {
            warnings.insert("Formatting budget reached. Run applicable checks separately.");
            break;
        }
        if change.path == b"tools/hooks/codex-hooks.template.json"
            && template(&blob(repo, &change)?).is_err()
        {
            warnings.insert("Check the staged Codex hook template.");
        }
        if !change.path.ends_with(b".rs") {
            continue;
        }
        let data = blob(repo, &change)?;
        match format_source(repo, &data, deadline) {
            Ok((status, _)) if !status.success() => {
                warnings.insert(
                    "Rust formatting check failed to run. Check rustfmt and source syntax.",
                );
            }
            Ok((_, output)) if output != data => {
                warnings.insert("Check Rust formatting on the proposed snapshot.");
            }
            Ok(_) => {}
            Err(_) => {
                warnings.insert(
                    "Rust formatting unavailable. Run cargo fmt --all -- --check separately.",
                );
                break;
            }
        }
    }
    Ok(())
}

fn staged(repo: &Repo, warnings: &mut Warnings) -> Result<()> {
    let deadline = Instant::now() + Duration::from_millis(1500);
    let args = [&["diff", "--cached"][..], RAW].concat();
    let raw = git(&repo.root, &args)?;
    inspect(repo, &raw, warnings)?;
    if !git_status(
        &repo.root,
        &["diff", "--cached", "--check"],
        remaining(deadline),
    )?
    .0
    .success()
    {
        warnings.insert("Review staged whitespace with git diff --cached --check.");
    }
    formatting(repo, &raw, deadline, warnings)
}

fn outgoing(repo: &Repo, warnings: &mut Warnings) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(8);
    for line in io::stdin().lock().split(b'\n') {
        let line = line?;
        let parts: Vec<_> = line
            .split(u8::is_ascii_whitespace)
            .filter(|s| !s.is_empty())
            .collect();
        let [_, local, _, remote] = parts.as_slice() else {
            bail!("Invalid push update")
        };
        for oid in [local, remote] {
            ensure!(
                matches!(oid.len(), 40 | 64) && object_id(oid),
                "Invalid object ID"
            );
        }
        if local.iter().all(|&b| b == b'0') {
            continue;
        }
        let local = std::str::from_utf8(local)?;
        let remote = std::str::from_utf8(remote)?;
        let mut log = vec!["log", "--format=", "--root", "--diff-merges=first-parent"];
        log.extend_from_slice(RAW);
        log.push(local);
        let exclude = format!("^{remote}");
        let mut compare = false;
        if !remote.trim_matches('0').is_empty() {
            let verify = format!("{remote}^{{commit}}");
            if git_status(
                &repo.root,
                &["rev-parse", "--verify", &verify],
                remaining(deadline),
            )?
            .0
            .success()
            {
                log.push(&exclude);
                compare = true;
            } else {
                warnings.insert("Remote base unavailable. Checking all reachable local history.");
            }
        }
        log.push("--");
        if git(&repo.root, &["rev-parse", "--is-shallow-repository"])? == b"true\n" {
            warnings.insert("History checks limited to available shallow commits.");
        }
        inspect(
            repo,
            &git_timed(&repo.root, &log, remaining(deadline))?,
            warnings,
        )?;
        if compare {
            let args = [&["diff"][..], RAW, &[remote, local, "--"]].concat();
            let diff = git_timed(&repo.root, &args, remaining(deadline))?;
            formatting(repo, &diff, deadline, warnings)?;
            if !git_status(
                &repo.root,
                &["diff", "--check", remote, local, "--"],
                remaining(deadline),
            )?
            .0
            .success()
            {
                warnings.insert("Check whitespace on outgoing changes.");
            }
        } else {
            warnings.insert("No comparison base. Verify formatting and targeted tests separately.");
        }
    }
    Ok(())
}

pub fn run(repo: &Repo, action: &str) -> Result<()> {
    let mut warnings = Warnings::new();
    let result = match action {
        "pre-commit" => staged(repo, &mut warnings),
        "pre-push" => outgoing(repo, &mut warnings),
        _ => bail!("Unknown Git event"),
    };
    for warning in warnings {
        let _ = writeln!(io::stderr().lock(), "Pinch64 advisory: {warning}");
    }
    result
}
