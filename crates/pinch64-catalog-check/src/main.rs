// SPDX-License-Identifier: GPL-3.0-or-later

//! Offline catalog inspection. The program never executes the source it reads.

#![forbid(unsafe_code)]

mod ares;
mod dat;
mod hardware;
mod rust;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    bin_name = "cargo xtask catalog",
    about = "Check cartridge and hardware catalogs offline"
)]
struct Options {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Inspect the pinned No-Intro catalog or preview a replacement DAT.
    Dat {
        /// Unpacked No-Intro BigEndian XML export for comparison.
        candidate: Option<PathBuf>,
        /// Include public revisions without a confirmed match.
        #[arg(long)]
        unlinked: bool,
    },
    /// Verify a separately filtered BigEndian export and print retail selection fields.
    Retail { filtered: PathBuf },
    /// Check exact-image hardware tables against their cleared records.
    Hardware {
        #[arg(long, default_value = "crates/pinch64-host/src/cartridge.rs")]
        rust: PathBuf,
        #[arg(long, default_value = "docs/HARDWARE_RESEARCH.md")]
        doc: PathBuf,
        /// Optionally check local images. Keep the resulting report private.
        #[arg(long)]
        images: Option<PathBuf>,
    },
    /// Compare the save table with local ares mia/medium/nintendo-64.cpp at 99a40a4.
    SaveBoards {
        ares: PathBuf,
        #[arg(long, default_value = "crates/pinch64-core/src/save_boards.rs")]
        rust: PathBuf,
    },
    /// Compare the Rumble Pak table with local ares mia/medium/nintendo-64.cpp at v134.
    RumbleGames {
        ares: PathBuf,
        #[arg(long, default_value = "crates/pinch64-host/src/rumble_games.rs")]
        rust: PathBuf,
    },
}

fn run() -> Result<ExitCode> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    match Options::parse().command {
        Command::Dat {
            candidate,
            unlinked,
        } => {
            if let Err(error) = dat::inspect(&root, candidate.as_deref(), unlinked) {
                eprintln!("{error:#}");
                return Ok(ExitCode::from(2));
            }
        }
        Command::Retail { filtered } => dat::retail(&root, &filtered)?,
        Command::Hardware { rust, doc, images } => hardware::check(&rust, &doc, images.as_deref())?,
        Command::SaveBoards { ares, rust } => return ares::verify(ares::Kind::Save, &ares, &rust),
        Command::RumbleGames { ares, rust } => {
            return ares::verify(ares::Kind::Rumble, &ares, &rust);
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    run().unwrap_or_else(|error| {
        eprintln!("{error:#}");
        ExitCode::FAILURE
    })
}
