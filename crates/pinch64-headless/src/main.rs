// SPDX-License-Identifier: GPL-3.0-or-later

mod case;
mod result;

use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use pinch64_core::{CARTRIDGE_ROM_MAX_BYTES, CartridgeImage};
use result::Budgets;
use std::path::{Path, PathBuf};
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
    /// Raw cartridge images.
    Cartridge {
        #[command(subcommand)]
        action: CartridgeAction,
    },
}

#[derive(Subcommand)]
enum CartridgeAction {
    /// Validate the dump format and report normalized identity and raw header fields.
    ///
    /// Automatic byte-order detection supports the standard PI timing signature.
    Inspect {
        /// A raw z64, v64 or n64 image.
        image: PathBuf,
    },
}

#[derive(Subcommand)]
enum CaseAction {
    /// Run case manifests and compare their declared observations.
    ///
    /// Exits 0 only when at least one case passed and every other case was
    /// explicitly skipped; any fail, unsupported, timed_out or error exits 1.
    Run {
        /// `pinch64-case` manifest files.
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
    match Cli::parse().command {
        Some(Command::Case {
            action:
                CaseAction::Run {
                    manifests,
                    format,
                    instruction_budget,
                    trace_budget,
                    skip,
                },
        }) => run_cases(manifests, format, instruction_budget, trace_budget, skip),
        Some(Command::Cartridge {
            action: CartridgeAction::Inspect { image },
        }) => match inspect_cartridge(&image) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error}");
                ExitCode::FAILURE
            }
        },
        None => {
            let _ = Cli::command().print_help();
            ExitCode::SUCCESS
        }
    }
}

fn inspect_cartridge(path: &Path) -> Result<(), String> {
    let bytes = case::read_bounded(path, CARTRIDGE_ROM_MAX_BYTES as u64, "cartridge image")
        .map_err(|error| error.to_string())?;
    let image = CartridgeImage::from_bytes(bytes)
        .map_err(|error| format!("cartridge image {}: {error}", path.display()))?;
    let header = image.header();
    println!("Bytes {}", image.bytes().len());
    println!("SHA-256 {}", result::lower_hex(&image.sha256()));
    println!("Header entry {}", result::hex32(header.entry_word));
    println!("Game code {}", result::lower_hex(&header.game_code));
    println!("Version {}", header.version);
    let checksum = image.ipl2_checksum(0x3f);
    let check = if checksum == [0xa5, 0x36, 0xc0, 0xf1, 0xd8, 0x59] {
        "match"
    } else {
        "mismatch"
    };
    println!(
        "IPL2 checksum (CIC 6102/7101) {} ({check})",
        result::lower_hex(&checksum)
    );
    Ok(())
}

fn run_cases(
    manifests: Vec<PathBuf>,
    format: Format,
    instruction_budget: Option<u64>,
    trace_budget: usize,
    skip: Vec<String>,
) -> ExitCode {
    let budgets = Budgets {
        instructions: instruction_budget,
        trace_entries: trace_budget,
    };
    let results = manifests
        .iter()
        .map(|manifest| result::run_case(manifest, budgets, &skip))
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
