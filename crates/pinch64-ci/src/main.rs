// SPDX-License-Identifier: GPL-3.0-or-later

mod verify;

use clap::{Parser, Subcommand};
use pinch64_ci::{GitHub, required_state};

#[derive(Parser)]
#[command(bin_name = "cargo xtask ci")]
struct Args {
    #[command(subcommand)]
    command: Task,
}

#[derive(Subcommand)]
enum Task {
    /// Print the status of Required on this exact main push.
    RequiredState { sha: String },
    /// Run one existing workflow step with its pass and negative controls.
    Verify {
        #[arg(value_enum)]
        suite: verify::Suite,
    },
}

fn main() -> anyhow::Result<()> {
    match Args::parse().command {
        Task::RequiredState { sha } => {
            println!("{}", required_state(&mut GitHub::default(), &sha)?);
            Ok(())
        }
        Task::Verify { suite } => suite.run(),
    }
}
