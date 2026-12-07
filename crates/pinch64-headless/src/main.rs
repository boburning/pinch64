// SPDX-License-Identifier: GPL-3.0-or-later

mod case;
mod result;

use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use result::Budgets;
use std::path::PathBuf;
use std::process::ExitCode;

/// Pinch64 headless foundation.
#[derive(Parser)]
#[command(name = "pinch64", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Diagnostic cases.
    Case {
        #[command(subcommand)]
        action: CaseAction,
    },
}

#[derive(Subcommand)]
enum CaseAction {
    /// Run case manifests and compare their declared observations.
    ///
    /// Exits 0 only when at least one case passed and every other case was
    /// explicitly skipped; any fail, unsupported, timed_out or error exits 1.
    Run {
        /// `pinch64-case` v1 manifest files.
        #[arg(required = true)]
        manifests: Vec<PathBuf>,
        /// Output encoding.
        #[arg(long, value_enum, default_value_t = Format::Text)]
        format: Format,
        /// Override each case's instruction budget (retired instructions).
        #[arg(long, value_name = "N")]
        instruction_budget: Option<u64>,
        /// Record up to N executed PCs per case; zero disables tracing.
        #[arg(long, value_name = "N", default_value_t = 0)]
        trace_budget: usize,
        /// Skip cases with this id. Skips are reported and establish nothing.
        #[arg(long, value_name = "CASE_ID")]
        skip: Vec<String>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Text,
    Json,
}

fn main() -> ExitCode {
    let Some(Command::Case {
        action:
            CaseAction::Run {
                manifests,
                format,
                instruction_budget,
                trace_budget,
                skip,
            },
    }) = Cli::parse().command
    else {
        let _ = Cli::command().print_help();
        return ExitCode::SUCCESS;
    };

    let budgets = Budgets {
        instructions: instruction_budget,
        trace_entries: trace_budget,
    };
    let results = manifests
        .iter()
        .map(|manifest| {
            if case::load(manifest).is_ok_and(|case| skip.contains(&case.id)) {
                result::skipped(manifest, budgets)
            } else {
                result::run_case(manifest, budgets)
            }
        })
        .collect();
    let report = result::report(results);
    match format {
        Format::Text => print!("{}", report.to_text()),
        Format::Json => println!("{}", report.to_json()),
    }
    if report.succeeded() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
