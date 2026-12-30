// SPDX-License-Identifier: GPL-3.0-or-later

//! Independent evidence from the guest ROM, cross SDK and Khronos tools.
//! No emulator code or renderer is linked into these checks.

mod layout;
mod process;
mod shader;
mod walk;

use anyhow::Result;
use clap::Parser;
use std::process::ExitCode;

#[derive(Parser)]
#[command(bin_name = "cargo xtask conformance")]
enum Task {
    /// Run the pinned nemu64-test suite or resume a diagnostic walk.
    Walk(walk::Options),
    /// Verify both delay-slot ELF layouts and their repacked ROMs.
    VerifyLayout(layout::Options),
    /// Check every embedded module with Khronos SPIRV-Tools.
    ShaderBank(shader::Options),
}

fn run(task: Task) -> Result<()> {
    process::listen()?;
    match task {
        Task::Walk(options) => options.run(),
        Task::VerifyLayout(options) => options.run(),
        Task::ShaderBank(options) => options.run(),
    }
}

fn main() -> ExitCode {
    match run(Task::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) if error.is::<clap::Error>() => {
            eprintln!("{error}");
            ExitCode::from(2)
        }
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}
