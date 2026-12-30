// SPDX-License-Identifier: GPL-3.0-or-later

//! Local measurements and evidence. This process is independent of the
//! emulator it observes, including when comparing two different builds.

mod archive;
mod catalog;
mod cold;
#[cfg(target_os = "linux")]
mod library;
mod m64;
mod player;
mod poll;
mod process;
mod ratio;
mod report;
mod routes;
mod run;
mod sm64;
mod survey;
mod sweep;
mod windows;
#[cfg(target_os = "linux")]
mod wsl_clock;

use anyhow::{Result, anyhow};
use clap::Parser;
use pinch64_route::{self as route, audio as route_audio};
use serde::Serialize;
use std::{io::Write as _, process::ExitCode};

#[derive(Parser)]
#[command(bin_name = "cargo xtask bench")]
enum Task {
    /// Compare player reports, or measure one interval between two paused reports.
    Player(player::Options),
    /// Run a synchronous timing batch under the global Windows mutex.
    WindowsLease(windows::Lease),
    /// Launch an installed Windows player and time one operator-driven interval.
    WindowsInterval(windows::Interval),
    /// Compare headless throughput and require matching guest observations.
    Run(run::Options),
    /// Inspect a local M64 recording or replay a pinned prefix.
    #[command(name = "m64")]
    M64(m64::Options),
    /// Verify the opening or castle approach from the pinned SM64 recording.
    #[command(name = "sm64-m64")]
    Sm64M64(sm64::Options),
    /// Verify two scripted boots with only a committed save carried across.
    ColdReturn(cold::Options),
    /// List or prepare an authorized private test input on Linux.
    #[cfg(target_os = "linux")]
    PrivateLibrary(library::Options),
    /// Identify images, survey cold boots or merge confirmed observations.
    #[command(subcommand)]
    Survey(survey::Task),
    /// Compare complete reports across cartridges, resuming matching checkpoints.
    Sweep(sweep::Options),
    /// Bracket one WSL command with Linux clocks and native Windows QPC.
    #[cfg(target_os = "linux")]
    WslClock(wsl_clock::Options),
    /// Compare named route actions and measure completed cartridge runs.
    Route(routes::Options),
    /// Read paired timing rounds as a geometric mean and 95% t interval.
    PairedRatio(ratio::Options),
}

// Preserve printable Unicode labels without invisible separators, direction
// overrides or other format/control characters in local media names.
fn printable(text: &str) -> bool {
    static HIDDEN: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"[\p{C}\p{Z}&&[^ ]]").unwrap());
    !HIDDEN.is_match(text)
}

fn json_report(report: &impl Serialize) -> Result<()> {
    let mut output = std::io::stdout().lock();
    let error = || anyhow!("could not write the report");
    serde_json::to_writer_pretty(&mut output, report).map_err(|_| error())?;
    writeln!(output)
        .and_then(|_| output.flush())
        .map_err(|_| error())?;
    Ok(())
}

fn main() -> ExitCode {
    let task = match Task::try_parse() {
        Ok(task) => task,
        Err(error) if !error.use_stderr() => error.exit(),
        Err(_) => {
            // Command lines can include names of private files.
            eprintln!("invalid arguments, see --help");
            return ExitCode::from(2);
        }
    };
    let outcome = match task {
        Task::WindowsLease(options) => options.run(),
        Task::WindowsInterval(options) => options.run(),
        Task::Player(options) => options.run(),
        Task::Run(options) => options.run(),
        Task::M64(options) => options.run(),
        Task::Sm64M64(options) => options.run(),
        Task::ColdReturn(options) => options.run(),
        #[cfg(target_os = "linux")]
        Task::PrivateLibrary(options) => options.run(),
        Task::Survey(options) => options.run(),
        Task::Sweep(options) => options.run(),
        #[cfg(target_os = "linux")]
        Task::WslClock(options) => options.run(),
        Task::Route(options) => options.run(),
        Task::PairedRatio(options) => options.run(),
    };
    outcome.unwrap_or_else(|error| {
        eprintln!("{error}");
        ExitCode::from(2)
    })
}
