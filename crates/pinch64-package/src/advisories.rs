// SPDX-License-Identifier: GPL-3.0-or-later

//! Inspect both locked graphs and the separately reviewed local patches.
//! A finding and an incomplete check both stop publication. Only a completed
//! lookup writes a report and can change an alert.

use crate::inputs::{PATCHED_SOURCES, field, metadata, sha256, source_tree_sha256};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

mod alert;
#[cfg(test)]
mod tests;

const RESEARCH: &str = "research/pinch64-hybrid/Cargo.toml";
const KINDS: [&str; 5] = [
    "vulnerability",
    "unsound",
    "unmaintained",
    "notice",
    "yanked",
];

#[derive(clap::Args)]
pub struct Advisories {
    #[command(subcommand)]
    action: Action,
}

#[derive(clap::Subcommand)]
enum Action {
    /// Check the committed sources and write a new JSON report.
    Check {
        #[arg(long, default_value = ".")]
        root: PathBuf,
        #[arg(long)]
        report: PathBuf,
    },
    /// Update the workflow-owned issue from the completed main lookup.
    Alert {
        #[arg(long)]
        report: PathBuf,
    },
}

impl Advisories {
    pub fn run(self) -> ExitCode {
        match self.action {
            Action::Check { root, report } => match check(&root, &report) {
                Ok(true) => ExitCode::SUCCESS,
                Ok(false) => ExitCode::FAILURE,
                Err(err) => {
                    eprintln!("The advisory lookup did not complete: {err:#}");
                    ExitCode::from(2)
                }
            },
            Action::Alert { report } => match alert::from_file(&report) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("The advisory alert was not confirmed: {err:#}");
                    ExitCode::FAILURE
                }
            },
        }
    }
}

#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
struct Finding {
    kind: String,
    id: Option<String>,
    package: String,
    title: String,
    used_by: Vec<String>,
    fix: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct Report {
    commit: String,
    findings: Vec<Finding>,
}

// A local patch is not scanned as a registry dependency. Bind its whole
// source tree and the reviewed entries in the exact database used by deny.
struct Review<'a> {
    name: &'a str,
    version: &'a str,
    tree: &'a str,
    entries: &'a [(&'a str, &'a str)],
}

const REVIEWS: &[Review<'_>] = &[
    Review {
        name: "accesskit_unix",
        version: "0.24.2",
        tree: "8565a0bd1dcd8b445790eadc2fb1bb0c59e0ff45d22445b8b5acd2fc49a6ef21",
        entries: &[], // No accesskit_unix directory at RustSec 3231c623.
    },
    Review {
        name: "rfd",
        version: "0.18.0",
        tree: "cefb7a8227b0c1001d883797561b92de841bd846746c969ea8e08dc0d64e08c9",
        entries: &[], // No rfd directory at RustSec a2b2d223.
    },
];

/// Required on every change. Requires only the tested merge and locked sources.
pub fn local_patches() -> Result<()> {
    let root = env::current_dir()?;
    let packages = metadata(&root, &["--offline", "--all-features"])?;
    check_sources(&root, &packages, REVIEWS)?;
    println!("Verified the patched crate sources.");
    Ok(())
}

fn check_sources(root: &Path, packages: &[Value], reviews: &[Review<'_>]) -> Result<()> {
    ensure!(
        reviews.len() == PATCHED_SOURCES.len(),
        "Patch inventory and reviews differ"
    );
    for &(name, version, source) in PATCHED_SOURCES {
        let review = reviews
            .iter()
            .find(|r| r.name == name && r.version == version)
            .with_context(|| format!("Missing patch review for {name} {version}"))?;
        let mut found = packages.iter().filter(|p| p["name"] == name);
        let pkg = found
            .next()
            .with_context(|| format!("Missing patch {name}"))?;
        ensure!(
            found.next().is_none()
                && pkg["version"] == version
                && pkg.get("source") == Some(&Value::Null),
            "Expected exactly one local {name} {version}"
        );
        ensure!(
            source_tree_sha256(&root.join(source))? == review.tree,
            "{name} source changed. Review the patch and package inventory"
        );
    }
    Ok(())
}

fn database(root: &Path) -> Result<PathBuf> {
    let mut db = None;
    for entry in fs::read_dir(root).with_context(|| format!("reading {}", root.display()))? {
        let entry = entry?;
        if entry
            .file_name()
            .as_encoded_bytes()
            .starts_with(b"advisory-db-")
        {
            let path = entry.path().join("crates");
            if path.try_exists()? {
                ensure!(
                    db.is_none() && path.is_dir(),
                    "Expected exactly one RustSec crates directory"
                );
                db = Some(path);
            }
        }
    }
    db.context("Missing RustSec database")
}

fn patch_findings(databases: &Path, reviews: &[Review<'_>]) -> Result<Vec<Finding>> {
    let db = database(databases)?;
    let mut findings = Vec::new();
    for review in reviews {
        let mut entries = BTreeMap::new();
        let directory = db.join(review.name);
        if directory.try_exists()? {
            for entry in fs::read_dir(&directory)? {
                let entry = entry?;
                let name = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("Invalid advisory name"))?;
                entries.insert(name, sha256(&entry.path())?);
            }
        }
        if entries.len() != review.entries.len()
            || review
                .entries
                .iter()
                .any(|&(key, value)| entries.get(key).map(String::as_str) != Some(value))
        {
            let names = if entries.is_empty() {
                "none".into()
            } else {
                entries.into_keys().collect::<Vec<_>>().join(", ")
            };
            findings.push(Finding {
                kind: "patched crate".into(),
                id: None,
                package: format!("{} {}", review.name, review.version),
                title: format!("RustSec entries differ from the reviewed patch: {names}"),
                used_by: vec![],
                fix: Some(
                    "Solution: reassess the patch and update the review in pinch64-package".into(),
                ),
            });
        }
    }
    Ok(findings)
}

fn package(item: &Value) -> Result<String> {
    Ok(format!(
        "{} {}",
        field(item, "name")?,
        field(item, "version")?
    ))
}

fn optional_items<'a>(data: &'a Value, key: &str) -> Result<&'a [Value]> {
    match data.get(key) {
        None => Ok(&[]),
        Some(Value::Array(items)) => Ok(items),
        _ => anyhow::bail!("Invalid {key} in cargo-deny output"),
    }
}

fn findings(ok: bool, stderr: &str) -> Result<Vec<Finding>> {
    let mut errors = Vec::new();
    let mut summaries = Vec::new();
    for line in stderr.lines() {
        let Ok(row) = serde_json::from_str::<Value>(line) else {
            // Cargo may print plain progress or errors alongside deny's JSON.
            eprintln!("{line}");
            continue;
        };
        let data = &row["fields"];
        match row["type"].as_str() {
            Some("summary") => summaries.push(
                data["advisories"]["errors"]
                    .as_u64()
                    .context("Invalid advisory count")?,
            ),
            Some("log") => eprintln!("{}: {}", data["level"], data["message"]),
            Some("diagnostic") if field(data, "severity")? == "error" => {
                let kind = field(data, "code")?;
                ensure!(
                    KINDS.contains(&kind),
                    "Unrecognized cargo-deny error {kind}"
                );
                let graph = &data["graphs"][0];
                errors.push(Finding {
                    kind: kind.into(),
                    id: data["advisory"]["id"].as_str().map(String::from),
                    package: package(&graph["Krate"])?,
                    title: field(data, "message")?.into(),
                    used_by: optional_items(graph, "parents")?
                        .iter()
                        .map(|p| package(&p["Krate"]))
                        .collect::<Result<_>>()?,
                    fix: optional_items(data, "notes")?
                        .iter()
                        .filter_map(Value::as_str)
                        .find(|s| s.starts_with("Solution: "))
                        .map(String::from),
                });
            }
            _ => {}
        }
    }
    ensure!(
        summaries == [errors.len() as u64] && ok == errors.is_empty(),
        "cargo-deny exited without a consistent advisory summary"
    );
    Ok(errors)
}

fn lookup(
    root: &Path,
    databases: &Path,
    mut run: impl FnMut(&mut Command) -> Result<(bool, String)>,
) -> Result<Vec<Finding>> {
    let mut found = Vec::new();
    for research in [false, true] {
        let mut cmd = Command::new("cargo-deny");
        // The planner authenticates the GitHub queries. The candidate Cargo
        // graph and its configuration need no repository credentials.
        cmd.env_remove("GH_TOKEN").env_remove("GITHUB_TOKEN");
        cmd.current_dir(root).args(["--format", "json", "--locked"]);
        if research {
            cmd.arg("--config")
                .arg(root.join("deny.toml"))
                .arg("--manifest-path")
                .arg(root.join(RESEARCH))
                .arg("--workspace");
        }
        let (ok, text) = run(cmd.args(["check", "advisories"]))?;
        for finding in findings(ok, &text)? {
            if !found.contains(&finding) {
                found.push(finding);
            }
        }
    }
    found.extend(patch_findings(databases, REVIEWS)?);
    Ok(found)
}

/// True means clean. Publish no report at all if either graph is inconclusive.
pub fn check(root: &Path, report: &Path) -> Result<bool> {
    let root = root.canonicalize()?;
    let home = env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| env::home_dir().map(|h| h.join(".cargo")))
        .context("Unknown Cargo home")?;
    write_report(&root, report, || {
        lookup(&root, &home.join("advisory-dbs"), |cmd| {
            let output = cmd.output().context("Could not run cargo-deny")?;
            ensure!(output.status.code().is_some(), "cargo-deny interrupted");
            Ok((output.status.success(), String::from_utf8(output.stderr)?))
        })
    })
}

fn write_report(
    root: &Path,
    report: &Path,
    lookup: impl FnOnce() -> Result<Vec<Finding>>,
) -> Result<bool> {
    ensure!(
        !report.try_exists()?,
        "Report already exists at {}",
        report.display()
    );
    let sha = crate::output(Command::new("git").current_dir(root).args([
        "rev-parse",
        "--verify",
        "HEAD^{commit}",
    ]))?;
    let commit = sha.trim().to_owned();
    ensure!(pinch64_ci::valid_sha(&commit), "Invalid commit identity");
    let report_data = Report {
        commit,
        findings: lookup()?,
    };
    let tmp =
        tempfile::NamedTempFile::new_in(report.parent().context("Missing report directory")?)?;
    serde_json::to_writer(tmp.as_file(), &report_data)?;
    tmp.persist_noclobber(report)?;
    for finding in &report_data.findings {
        let name = finding.id.as_deref().unwrap_or(&finding.kind);
        let message = format!("{name} in {}: {}", finding.package, finding.title);
        println!(
            "::error::{}",
            message
                .replace('%', "%25")
                .replace('\r', "%0D")
                .replace('\n', "%0A")
        );
    }
    println!(
        "{} advisory finding(s) for {}.",
        report_data.findings.len(),
        report_data.commit
    );
    Ok(report_data.findings.is_empty())
}
