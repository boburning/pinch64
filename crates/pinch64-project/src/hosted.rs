// SPDX-License-Identifier: GPL-3.0-or-later

//! Project-board workflow adapters. The workflow builds first. Only the
//! already-built executable receives the credential for a particular step.

use crate::api::{Api, Client, Request, Scope};
use crate::model::id;
use crate::snapshot;
use crate::sync::{self, Trigger};
use anyhow::{Context, Result, ensure};
use clap::{Args, Subcommand};
use pinch64_ci::{REPO, WEB, valid_sha};
use serde_json::{Value, json};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use time::{OffsetDateTime, PrimitiveDateTime, format_description::well_known::Rfc3339};

pub fn summary(message: &str) -> Result<()> {
    if let Some(path) = env::var_os("GITHUB_STEP_SUMMARY").filter(|s| !s.is_empty()) {
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        writeln!(file, "{message}")?;
    }
    Ok(())
}

fn trusted_main() -> Result<()> {
    ensure!(
        env::var("GITHUB_REPOSITORY")? == REPO && env::var("GITHUB_REF")? == "refs/heads/main",
        "Run this hosted operation on boburning/pinch64 main"
    );
    let head = env::var("GITHUB_SHA")?;
    ensure!(
        valid_sha(&head) && git(Path::new("."), &["rev-parse", "HEAD"], None)? == head,
        "The checked out commit differs from the hosted event"
    );
    Ok(())
}

fn credential_metadata(scopes: &str, expiry: &str, now: OffsetDateTime) -> Vec<String> {
    let mut warnings = Vec::new();
    if scopes != "project" {
        warnings
            .push("PROJECT_TOKEN should be a classic token with only the project scope.".into());
    }
    if !expiry.is_empty() {
        let when = OffsetDateTime::parse(expiry, &Rfc3339).or_else(|_| {
            PrimitiveDateTime::parse(
                expiry,
                time::macros::format_description!(
                    "[year]-[month]-[day] [hour]:[minute]:[second] UTC"
                ),
            )
            .map(PrimitiveDateTime::assume_utc)
        });
        match when {
            Err(_) => warnings.push("Cannot read PROJECT_TOKEN expiry.".into()),
            Ok(when) if when - now < time::Duration::days(14) => warnings
                .push("PROJECT_TOKEN expires within 14 days. Replace it before then.".into()),
            _ => {}
        }
    }
    warnings
}

pub fn credential(api: &mut dyn Api) -> Result<()> {
    trusted_main()?;
    ensure!(
        env::var_os("PROJECT_TOKEN").is_some_and(|v| !v.is_empty()),
        "Missing PROJECT_TOKEN. See docs/DEVELOPMENT.md#project-status-labels."
    );
    let Ok(reply) = api.send(Request {
        path: "user",
        method: "GET",
        scope: Scope::Credential,
        payload: None,
    }) else {
        println!(
            "::warning::Could not read PROJECT_TOKEN metadata. The next step still checks the token."
        );
        return Ok(());
    };
    let scopes = reply
        .headers
        .get("x-oauth-scopes")
        .map_or("", String::as_str);
    let expiry = reply
        .headers
        .get("github-authentication-token-expiration")
        .map_or("", String::as_str);
    let report = format!(
        "PROJECT_TOKEN scopes '{}', expiry '{}'.",
        if scopes.is_empty() {
            "none reported"
        } else {
            scopes
        },
        if expiry.is_empty() {
            "none reported"
        } else {
            expiry
        }
    );
    println!("{report}");
    summary(&report)?;
    for warning in credential_metadata(scopes, expiry, OffsetDateTime::now_utc()) {
        println!("::warning::{warning}");
    }
    Ok(())
}

#[derive(Args)]
pub struct Status {
    #[arg(long)]
    pub summary: bool,
    #[command(subcommand)]
    pub operation: Operation,
}

#[derive(Subcommand)]
pub enum Operation {
    /// Apply a live GitHub issue event.
    Event,
    /// Repair one explicitly observed card.
    Repair {
        #[arg(long)]
        issue: u64,
        #[arg(long)]
        status: String,
        #[arg(long)]
        expected_status: String,
    },
}

pub fn status(api: &mut Client, args: Status) -> Result<ExitCode> {
    trusted_main()?;
    ensure!(
        ["PROJECT_TOKEN", "ISSUES_TOKEN"]
            .iter()
            .all(|key| env::var_os(key).is_some_and(|v| !v.is_empty())),
        "The hosted status controller requires both Project and issue credentials"
    );
    let mut number = None;
    let attempt = (|| -> Result<Value> {
        let (n, trigger) = match args.operation {
            Operation::Event => {
                ensure!(
                    env::var("GITHUB_EVENT_NAME")? == "issues",
                    "Expected an issues event"
                );
                let event: Value = serde_json::from_slice(&fs::read(
                    env::var_os("GITHUB_EVENT_PATH").context("Missing issue event")?,
                )?)?;
                ensure!(
                    event["repository"]["full_name"] == REPO
                        && matches!(
                            event["action"].as_str(),
                            Some("labeled" | "closed" | "reopened")
                        ),
                    "Unexpected issue event or repository"
                );
                (id(&event["issue"]["number"])?, Trigger::Event(event))
            }
            Operation::Repair {
                issue,
                status,
                expected_status,
            } => {
                ensure!(
                    env::var("GITHUB_EVENT_NAME")? == "workflow_dispatch",
                    "Repair requires manual dispatch"
                );
                (
                    issue,
                    Trigger::Repair {
                        status,
                        expected: expected_status,
                    },
                )
            }
        };
        number = Some(n);
        let run = env::var("GITHUB_RUN_ID")?.parse::<u64>()?;
        sync::reconcile(api, n, &trigger, &format!("{WEB}/actions/runs/{run}"))
    })();
    let success = attempt.is_ok();
    let mut result = attempt.unwrap_or_else(
        |err| json!({"repository":REPO,"issue":number,"result":"failed","error":err.to_string()}),
    );
    result["api_reads"] = json!(api.reads);
    result["api_writes"] = json!(api.writes);
    let body = serde_json::to_string_pretty(&result)?;
    println!("{body}");
    if args.summary {
        summary(&format!(
            "\n### Project status request\n\n```json\n{body}\n```"
        ))?;
    }
    Ok(if success {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn git(root: &Path, args: &[&str], input: Option<&[u8]>) -> Result<String> {
    let mut cmd = Command::new("git");
    cmd.current_dir(root)
        .args([
            "-c",
            "user.name=github-actions[bot]",
            "-c",
            "user.email=41898282+github-actions[bot]@users.noreply.github.com",
            "-c",
            "credential.helper=!gh auth git-credential",
        ])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn()?;
    let sent = input.map(|bytes| child.stdin.take().unwrap().write_all(bytes));
    let result = child.wait_with_output()?;
    sent.transpose()?;
    ensure!(
        result.status.success(),
        "Git {} failed. Inspect the snapshot branch before retrying.",
        args[0]
    );
    Ok(String::from_utf8(result.stdout)?.trim().to_owned())
}

/// Publish a one-file tree with only the previous snapshot as its parent.
/// A concurrent publisher can win. A non-fast-forward must fail normally.
fn publish(root: &Path, remote: &str, bytes: &[u8]) -> Result<()> {
    snapshot::validate_export(bytes)?;
    let branch = "refs/heads/project-snapshot";
    let run = |args: &[&str]| git(root, args, None);
    let advertised = run(&["ls-remote", "--refs", remote, branch])?;
    let parent = if advertised.is_empty() {
        None
    } else {
        run(&["fetch", "--no-tags", "--depth=1", remote, branch])?;
        let head = run(&["rev-parse", "FETCH_HEAD"])?;
        ensure!(
            valid_sha(&head) && advertised == format!("{head}\t{branch}"),
            "Snapshot branch changed while fetching"
        );
        Some(head)
    };
    let blob = git(root, &["hash-object", "-w", "--stdin"], Some(bytes))?;
    let tree = git(
        root,
        &["mktree"],
        Some(format!("100644 blob {blob}\tproject.json\n").as_bytes()),
    )?;
    let mut args = vec!["commit-tree", &tree, "-m", "Refresh Project #3 snapshot"];
    if let Some(head) = parent.as_deref() {
        args.extend(["-p", head]);
    }
    let commit = run(&args)?;
    ensure!(valid_sha(&commit), "Invalid snapshot commit");
    run(&["push", remote, &format!("{commit}:{branch}")])?;
    Ok(())
}

pub fn publish_snapshot() -> Result<()> {
    trusted_main()?;
    ensure!(
        env::var_os("GH_TOKEN").is_some_and(|s| !s.is_empty()),
        "The hosted snapshot publisher needs its workflow credential"
    );
    let path = PathBuf::from(
        env::var_os("RUNNER_TEMP").context("Expected the hosted runner's temporary directory")?,
    )
    .join("project.json");
    publish(Path::new("."), WEB, &fs::read(path)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::PROJECT;

    #[test]
    fn credential_warnings_only_use_scope_and_expiry() {
        let time = OffsetDateTime::parse("2026-12-01T10:00:00Z", &Rfc3339).unwrap();
        assert!(credential_metadata("project", "", time).is_empty());
        assert!(credential_metadata("project", "2026-12-15 10:00:00 UTC", time).is_empty());
        assert_eq!(
            credential_metadata("project,repo", "2026-12-15T09:59:59Z", time).len(),
            2
        );
        assert_eq!(credential_metadata("project", "unknown", time).len(), 1);
    }

    #[test]
    fn publication_is_a_one_file_fast_forward_on_an_isolated_branch() {
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().join("local");
        let bare = dir.path().join("remote.git");
        fs::create_dir(&work).unwrap();
        fs::create_dir(&bare).unwrap();
        git(&work, &["init"], None).unwrap();
        git(&bare, &["init", "--bare"], None).unwrap();
        fs::write(work.join("unrelated.txt"), "local only").unwrap();
        let branch = "refs/heads/project-snapshot";
        let run = |args: &[&str]| git(&bare, args, None).unwrap();
        let remote = bare.to_str().unwrap();
        let mut data = json!({"project":PROJECT,"schema":1,"read_started_at":"2026-12-24T12:00:00Z",
            "issues":{"1":{"status":"Ready","size":null,"priority":null}}});
        publish(&work, remote, data.to_string().as_bytes()).unwrap();
        let initial = run(&["rev-parse", branch]);
        data["issues"]["1"]["status"] = json!("Review");
        publish(&work, remote, data.to_string().as_bytes()).unwrap();
        assert_eq!(run(&["rev-parse", &format!("{branch}^")]), initial);
        assert_eq!(run(&["ls-tree", "--name-only", branch]), "project.json");
        assert_eq!(
            run(&["show", &format!("{branch}:project.json")]),
            data.to_string()
        );
        let confirmed = run(&["rev-parse", branch]);
        data["issues"]["1"]["body"] = json!("Unexpected private field");
        assert!(publish(&work, remote, data.to_string().as_bytes()).is_err());
        assert_eq!(run(&["rev-parse", branch]), confirmed);
        assert!(work.join("unrelated.txt").exists());
        assert!(!work.join("project.json").exists());
    }
}
