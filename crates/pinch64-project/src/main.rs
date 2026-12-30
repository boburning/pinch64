// SPDX-License-Identifier: GPL-3.0-or-later

//! GitHub issues, pull requests and the live Project remain the authority.
//! Local output describes observations and explicit operations.

#![forbid(unsafe_code)]

mod api;
mod audit;
mod board;
mod context;
mod delivery;
mod finish;
mod hosted;
mod model;
mod next;
mod snapshot;
mod source;
mod sync;
mod update;

use anyhow::{Context, Result};
use api::Client;
use clap::{Parser, Subcommand};
use serde_json::json;
use std::process::ExitCode;
use std::time::{Duration, Instant};

#[derive(Parser)]
#[command(
    bin_name = "cargo xtask project",
    about = "Read Pinch64 issues and coordinate work on Project #3"
)]
struct Options {
    /// Use unauthenticated, read-only public REST access.
    #[arg(long)]
    public: bool,
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Rank current candidates. Check ownership and claims before starting.
    Next(next::Options),
    /// Inspect a bounded task context, including pointers, relationships and related PRs.
    Context(context::Options),
    /// Create or update one explicit cooperative claim.
    Checkpoint(update::Checkpoint),
    /// Request a fresh phase, then check its receipt and current intent.
    RequestStatus(update::RequestStatus),
    /// Handle events and guarded repairs in the Project status workflow.
    Status(hosted::Status),
    /// Report Project credential metadata in the trusted hosted job.
    Credential,
    /// Publish the validated snapshot in the trusted hosted job.
    PublishSnapshot,
    /// Preview or explicitly apply a disposition to this issue.
    Finish(finish::Options),
    /// Report bounded Project observations without making changes.
    Audit(audit::Options),
    /// Export public Pinch64 cards from the user Project.
    Snapshot,
}

/// Only the two whole-backlog reads carry a deadline, each from its own
/// `--timeout`. Past it they report what they did not read.
fn deadline(action: &Action, started: Instant) -> Result<Option<Instant>> {
    let seconds = match action {
        Action::Next(args) => args.timeout,
        Action::Audit(args) => args.timeout,
        _ => return Ok(None),
    };
    started
        .checked_add(Duration::from_secs(seconds))
        .map(Some)
        .context("Invalid --timeout")
}

fn main() -> Result<ExitCode> {
    let options = Options::parse();
    let started = Instant::now();
    let summary = matches!(&options.action, Action::Audit(args) if args.summary);
    let deadline = deadline(&options.action, started)?;
    let mut api = Client::new(options.public, deadline);
    if matches!(&options.action, Action::Finish(args) if args.example) {
        println!("{}", serde_json::to_string_pretty(&finish::example())?);
        return Ok(ExitCode::SUCCESS);
    }
    if options.public
        && !matches!(
            options.action,
            Action::Next(_)
                | Action::Context(_)
                | Action::Audit(_)
                | Action::Finish(finish::Options { apply: false, .. })
        )
    {
        use clap::CommandFactory;
        Options::command()
            .error(
                clap::error::ErrorKind::ArgumentConflict,
                "--public permits reads and finish previews only",
            )
            .exit();
    }
    let action = match options.action {
        Action::Audit(args) => audit::inspect(&mut api, args.limit, deadline.unwrap()),
        Action::Finish(args) => finish::run(&mut api, &args),
        Action::Next(args) => next::candidates(&mut api, &args),
        Action::Context(args) => context::inspect(&mut api, &args),
        Action::Checkpoint(args) => update::checkpoint(&mut api, &args),
        Action::RequestStatus(args) => update::request_status(&mut api, &args),
        Action::Status(args) => return hosted::status(&mut api, args),
        Action::Snapshot => {
            println!("{}", snapshot::export(&mut api)?);
            return Ok(ExitCode::SUCCESS);
        }
        Action::Credential => return hosted::credential(&mut api).map(|_| ExitCode::SUCCESS),
        Action::PublishSnapshot => return hosted::publish_snapshot().map(|_| ExitCode::SUCCESS),
    };
    let mut result = match action {
        Ok(value) => value,
        Err(error) => {
            eprintln!(
                "{}",
                json!({"result":"unconfirmed","error":error.to_string(),"reads":api.reads,"writes":api.writes})
            );
            return Ok(ExitCode::FAILURE);
        }
    };
    result["operations"] = json!({"reads":api.reads,"writes":api.writes,"elapsed_seconds":started.elapsed().as_millis() as f64 / 1000.0});
    let rendered = serde_json::to_string_pretty(&result)?;
    println!("{rendered}");
    if summary {
        hosted::summary(&format!(
            "## Project reconciliation (report only)\n\n~~~json\n{rendered}\n~~~"
        ))?;
    }
    Ok(
        if result["result"] == "unconfirmed" || result["projection"]["confirmed"] == false {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        },
    )
}

#[cfg(test)]
mod tests;
