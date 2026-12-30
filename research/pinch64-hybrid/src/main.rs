// SPDX-License-Identifier: GPL-3.0-or-later

//! Opt-in headless research tools. Built separately from the ordinary CLI.

#![forbid(unsafe_code)]

#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
mod cartridge_tests;
#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
mod cpu_tests;
#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
mod kernel_tests;
#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
mod rsp_tests;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod trial;

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
use pinch64_hybrid::compile;

use clap::{Parser, Subcommand};
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::process::ExitCode;

/// Headless research tools.
#[derive(Parser)]
enum Command {
    Cartridge {
        #[command(subcommand)]
        action: Cartridge,
    },
}

#[derive(Subcommand)]
enum Cartridge {
    /// Compile a plan from cargo xtask program native-plan with Clang on Linux x86-64.
    /// The output contains the original code. Keep it private.
    NativeBuild {
        plan: PathBuf,
        /// A new directory under an existing private parent.
        directory: PathBuf,
    },
    /// Run an IPL3 cartridge without a renderer, using Cranelift for the RSP.
    /// The JSON report and any recording are private.
    Run {
        #[command(flatten)]
        requests: Requests,
        #[command(flatten)]
        native: Box<Native>,
        /// Create this directory for bus.log and its separate identity.json.
        #[arg(long)]
        record: Option<PathBuf>,
        /// Complete drawing commands without drawing, in their guest time.
        /// A commercial game stops at its first one otherwise. The game
        /// reads memory without the pictures, so compare only runs that agree
        /// on this option.
        #[arg(long)]
        discard_draws: bool,
        #[command(flatten)]
        launch: Launch,
        #[command(flatten)]
        fallback: Fallback,
        rom: PathBuf,
    },
    /// Check a trusted same-build recording through EOF, without devices.
    BusReplay {
        /// The independent identity.json from the recorded run.
        #[arg(long)]
        identity: PathBuf,
        /// Compile these CPU functions in this process. Otherwise interpret.
        #[arg(long)]
        plan: Option<PathBuf>,
        log: PathBuf,
    },
}

#[derive(clap::Args)]
struct Requests {
    /// Number of bounded requests for the next VI field.
    #[arg(long)]
    fields: NonZeroU32,
    /// Report CPU retirements by path for each request since takeover.
    /// Request numbers start at zero at power-on, as in an input script.
    #[arg(long)]
    share_by_request: bool,
}

/// Where compiled CPU code comes from. Without a selection, interpret.
#[derive(clap::Args)]
struct Native {
    /// Compile these CPU functions in this process before the run.
    #[arg(long)]
    plan: Option<PathBuf>,
    /// Start with no plan and learn one: compile code that is interpreted
    /// often while the guest runs, and use it from then on. The run keeps
    /// to the console's speed, so that compiling takes its share of play.
    /// Write everything learned as a plan to this new private file.
    #[arg(long, conflicts_with_all = ["plan", "record", "fallback_record"], value_name = "PLAN")]
    learn: Option<PathBuf>,
    /// Learn while running and reuse this cartridge's plan in a private directory.
    #[arg(long, conflicts_with_all = ["learn", "plan", "record", "fallback_record"], value_name = "DIR")]
    learn_store: Option<PathBuf>,
}

/// What a player adds to the cartridge. The report names all of it.
#[derive(clap::Args)]
struct Launch {
    /// Hold this per-field controller script, as `pinch64 cartridge run
    /// --input` does. Its field 0 is the first request from power-on, so it
    /// also counts the requests before takeover. Without it controller 1
    /// stays neutral.
    #[arg(long, value_name = "SCRIPT")]
    input: Option<PathBuf>,
    /// Boot with these save bytes. The file is not written.
    #[arg(long, value_name = "FILE")]
    save: Option<PathBuf>,
    /// Install the Expansion Pak.
    #[arg(long)]
    expansion_pak: bool,
}

#[derive(clap::Args)]
struct Fallback {
    /// Count noncompiled retirements from takeover. Create a new private file.
    #[arg(long, requires_all = ["plan", "fallback_map"], value_name = "FILE")]
    fallback_record: Option<PathBuf>,
    /// Bind the record to the exact map used to make the plan.
    #[arg(long, requires = "fallback_record", value_name = "MAP")]
    fallback_map: Option<PathBuf>,
    /// Bind a separate map image, only for a plan made from a derived image.
    #[arg(long, requires = "fallback_record", value_name = "IMAGE")]
    derived_image: Option<PathBuf>,
    /// Also write all of RDRAM after the last request to a new private file,
    /// then earlier code that it has lost. The cartridge can lack both.
    #[arg(long, requires = "fallback_record", value_name = "FILE")]
    fallback_memory: Option<PathBuf>,
    /// Maximum distinct PC and word pairs to retain (default and maximum 262144).
    #[arg(long, requires = "fallback_record", value_name = "PAIRS")]
    fallback_limit: Option<NonZeroU32>,
}

fn main() -> ExitCode {
    let Command::Cartridge { action } = Command::parse();
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    match trial::execute(action) {
        Ok(report) => {
            println!("{report}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }

    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
    {
        let _ = action;
        eprintln!("cartridge research commands require Linux x86-64");
        ExitCode::FAILURE
    }
}
