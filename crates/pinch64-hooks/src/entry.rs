// SPDX-License-Identifier: GPL-3.0-or-later

mod checkpoint;
mod events;
mod git_hooks;
mod install;
mod protection;
mod repo;
#[path = "../../../tools/ci/select_checks.rs"]
mod selection;
mod verification;

use anyhow::{Context, Result, bail, ensure};
use clap::{Parser, Subcommand};
use repo::Repo;
use serde_json::{Value, json};
use std::env;
use std::io::{self, Read, Write};
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "pinch64-hooks",
    about = "Optional, advisory local Pinch64 hooks"
)]
struct Cli {
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    #[command(flatten)]
    Manage(install::Action),
    /// Replace notes from one JSON line, or inspect or clear the local handoff.
    Checkpoint(checkpoint::Options),
    /// Run an explicit check once and record its exit without capturing output.
    Run(verification::Options),
}

fn discover(key: Option<&str>) -> Result<Repo> {
    let repo = Repo::discover()?;
    ensure!(key.is_none_or(|key| repo.key == key), "Different clone");
    Ok(repo)
}

fn emit(value: &Value) {
    let _ = writeln!(io::stdout().lock(), "{value}");
}

/// Advisory events never grant permission, deny a tool or expose an input
/// through diagnostics. Only explicit local commands propagate errors.
fn advisory(key: &str, action: &str) -> Result<()> {
    if action == "codex" {
        let mut input = Vec::new();
        const MAX: u64 = 8 * 1024 * 1024;
        io::stdin().take(MAX + 1).read_to_end(&mut input)?;
        ensure!(input.len() as u64 <= MAX, "Oversized event");
        let payload: Value = serde_json::from_slice(&input)?;
        if events::routine_read(&payload) {
            return Ok(());
        }
        if let Some(value) = events::handle(&discover(Some(key))?, &payload)? {
            emit(&value);
        }
    } else {
        git_hooks::run(&discover(Some(key))?, action)?;
    }
    Ok(())
}

pub fn run() -> Result<ExitCode> {
    let mut args = env::args_os().skip(1);
    let installed = args.next().as_deref() == Some("installed".as_ref());
    let (key, cli) = if installed {
        let key = args
            .next()
            .context("Missing clone key")?
            .into_string()
            .ok()
            .context("Invalid key")?;
        let action = args.next().context("Missing action")?;
        if action != "local" {
            let action = action.to_str().unwrap_or_default();
            if let Err(error) = advisory(&key, action) {
                let message = if error.is::<checkpoint::InvalidCheckpoint>() {
                    "Pinch64 checkpoint unavailable. Inspect local state before clearing."
                } else {
                    "Pinch64 hook unavailable. Check local installation with doctor."
                };
                if action == "codex" {
                    emit(&json!({"systemMessage":message}));
                } else {
                    let _ = writeln!(io::stderr().lock(), "{message}");
                }
            }
            return Ok(ExitCode::SUCCESS);
        }
        (
            Some(key),
            Cli::parse_from(std::iter::once("pinch64-hooks".into()).chain(args)),
        )
    } else {
        (None, Cli::parse())
    };

    let repo = discover(key.as_deref())?;
    match cli.action {
        Action::Manage(action) if !installed => install::manage(&repo, action)?,
        Action::Manage(_) => bail!("Use pinch64-hooks run or checkpoint"),
        Action::Checkpoint(options) => checkpoint::manual(&repo, options)?,
        Action::Run(options) => return verification::run(&repo, options),
    }
    Ok(ExitCode::SUCCESS)
}
