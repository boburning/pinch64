// SPDX-License-Identifier: GPL-3.0-or-later

mod cleanup;
mod metrics;
mod verify;
mod watch;
mod workflows;

use clap::{Parser, Subcommand};
use pinch64_ci::{GitHub, required_state};
use std::process::ExitCode;

#[derive(Parser)]
#[command(bin_name = "cargo xtask ci")]
struct Args {
    #[command(subcommand)]
    command: Task,
}

#[derive(Subcommand)]
enum Task {
    /// Capture and verify disposable worktree receipts. Never removes a path.
    #[command(subcommand)]
    Cleanup(cleanup::Cleanup),
    /// Wait for an exact candidate from the accepted checkout. No merge.
    Wait(watch::Wait),
    /// Measure a bounded window of runs. Never authorizes delivery.
    Metrics(metrics::Metrics),
    /// Print the status of Required on this exact main push.
    RequiredState { sha: String },
    /// Run one existing workflow step with its pass and negative controls.
    Verify {
        #[arg(value_enum)]
        suite: verify::Suite,
    },
}

fn main() -> anyhow::Result<ExitCode> {
    match Args::parse().command {
        Task::Metrics(metrics) => return Ok(metrics.run()),
        Task::Wait(wait) => return Ok(wait.run()),
        Task::Cleanup(action) => return Ok(action.run()),
        Task::RequiredState { sha } => {
            println!("{}", required_state(&mut GitHub::default(), &sha)?);
        }
        Task::Verify { suite } => suite.run()?,
    }
    Ok(ExitCode::SUCCESS)
}
