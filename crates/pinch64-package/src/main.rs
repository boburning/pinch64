// SPDX-License-Identifier: GPL-3.0-or-later

use clap::{Parser, Subcommand};
use pinch64_package::release::Release;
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
    /// Build a standalone native Slint player.
    Player(pinch64_package::Player),
    /// Package the offline Vulkan driver qualification kit from committed HEAD.
    Rdp(pinch64_package::Driver),
    /// Load a locally built core and optionally verify its guest and symbols.
    CheckLibretro(pinch64_package::verify::CheckLibretro),
    /// Check a player archive or exercise a local development player.
    CheckPlayer(pinch64_package::verify::CheckPlayer),
    #[command(hide = true)]
    Probe(pinch64_package::verify::Probe),
    /// Find a published preview. With --state, request or resume a release.
    Preview(pinch64_package::release::Preview),
    /// Prepare and verify the Linux AppImage runtime and its sources.
    #[command(name = "appimage", subcommand)]
    AppImage(pinch64_package::appimage::AppImage),
    /// Select a preview or assemble and verify artifact sets.
    #[command(subcommand)]
    Release(Release),
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Advisories(cmd) => return cmd.run(),
        Command::Libretro(args) => args.libretro(),
        Command::Player(args) => args.run(),
        Command::Rdp(args) => args.run(),
        Command::CheckLibretro(args) => args.run(),
        Command::CheckPlayer(args) => args.run(),
        Command::Probe(args) => args.run(),
        Command::Preview(cmd) => return cmd.run(),
        Command::LocalPatches => pinch64_package::advisories::local_patches(),
        Command::AppImage(cmd) => cmd.run(),
        Command::Release(cmd) => return cmd.run(),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("package: {error:#}");
            ExitCode::FAILURE
        }
    }
}
