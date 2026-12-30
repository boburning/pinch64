// SPDX-License-Identifier: GPL-3.0-or-later

use clap::{Parser, Subcommand};
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "cargo xtask package",
    about = "Build, check and assemble Pinch64 package inputs"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check the locked application and platform inputs for known advisories.
    Advisories(pinch64_package::advisories::Advisories),
    /// Verify the reviewed source patches used in the application graph.
    LocalPatches,
    /// Build a native libretro core and its separate symbols archive.
    Libretro(pinch64_package::BuildArgs),
    /// Load a locally built core and optionally verify its guest and symbols.
    CheckLibretro(pinch64_package::verify::CheckLibretro),
    #[command(hide = true)]
    Probe(pinch64_package::verify::Probe),
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Advisories(cmd) => return cmd.run(),
        Command::Libretro(args) => args.libretro(),
        Command::CheckLibretro(args) => args.run(),
        Command::Probe(args) => args.run(),
        Command::LocalPatches => pinch64_package::advisories::local_patches(),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("package: {error:#}");
            ExitCode::FAILURE
        }
    }
}
