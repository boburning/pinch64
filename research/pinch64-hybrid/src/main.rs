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
    /// Compile a native_plan.py plan with Clang on Linux x86-64.
    /// The output contains the original code. Keep it private.
    NativeBuild {
        plan: PathBuf,
        /// A new directory under an existing private parent.
        directory: PathBuf,
    },
    /// Run an IPL3 cartridge without a renderer, using Cranelift for the RSP.
    /// The JSON report and any recording are private.
    Run {
        /// Number of bounded requests for the next VI field.
        #[arg(long)]
        fields: NonZeroU32,
        /// Compile these CPU functions in this process. Otherwise interpret.
        #[arg(long)]
        plan: Option<PathBuf>,
        /// Create this directory for bus.log and its separate identity.json.
        #[arg(long)]
        record: Option<PathBuf>,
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
