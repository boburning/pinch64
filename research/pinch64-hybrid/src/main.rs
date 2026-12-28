// SPDX-License-Identifier: GPL-3.0-or-later

//! Opt-in headless research tools. Only the tests execute generated code.

#![forbid(unsafe_code)]

#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
mod cartridge_tests;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod compile;
#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
mod cpu_tests;
#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
mod kernel_tests;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod native;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod region;
#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
mod rsp_tests;

use clap::{Parser, Subcommand};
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
}

fn main() -> ExitCode {
    let Command::Cartridge {
        action: Cartridge::NativeBuild { plan, directory },
    } = Command::parse();

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        let plan = match std::fs::read_to_string(&plan) {
            Ok(text) => text,
            Err(error) => {
                eprintln!("{}: {error}", plan.display());
                return ExitCode::FAILURE;
            }
        };
        match compile::build(&plan, &directory) {
            Ok(built) => {
                println!("{}", serde_json::to_string(&built).expect("counts"));
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("native-build: {error}");
                ExitCode::FAILURE
            }
        }
    }

    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
    {
        let _ = (plan, directory);
        eprintln!("native-build requires Linux x86-64");
        ExitCode::FAILURE
    }
}
