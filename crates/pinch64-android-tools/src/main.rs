// SPDX-License-Identifier: GPL-3.0-or-later

mod check;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
mod smoke;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::Path,
    process::{Command, ExitCode},
};

const PACKAGE: &str = "io.github.boburning.pinch64";

#[derive(Parser)]
#[command(bin_name = "cargo xtask android")]
struct Cli {
    #[command(subcommand)]
    command: Task,
}

#[derive(Subcommand)]
enum Task {
    /// Check both configurations in fresh directories on prepared x86-64 Linux.
    Check { revision: String },
    /// Install or reuse the diagnostic and verify neutral input on an authorized Linux USB device.
    #[cfg(target_os = "linux")]
    Smoke(smoke::Options),
}

fn digest(path: &Path) -> Result<String> {
    let mut hasher = Sha256::new();
    let mut input = fs::File::open(path)?;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn nonce() -> Result<String> {
    let mut data = [0; 8];
    getrandom::fill(&mut data).context("Random name unavailable")?;
    Ok(hex::encode(data))
}

fn checkout(revision: &str, renderer: bool) -> Result<()> {
    let git = |args: &[&str]| -> Result<Vec<u8>> {
        let result = Command::new("git").args(args).output()?;
        ensure!(result.status.success(), "Cannot inspect checkout");
        Ok(result.stdout)
    };
    ensure!(
        revision.len() == 40 && String::from_utf8(git(&["rev-parse", "HEAD"])?)?.trim() == revision,
        "Wrong revision"
    );
    ensure!(
        git(&["status", "--porcelain", "-uall", "--ignore-submodules=none"])?.is_empty(),
        "Dirty checkout"
    );
    if renderer {
        ensure!(
            git(&[
                "submodule",
                "status",
                "--",
                "third_party/parallel-rdp-standalone"
            ])?
            .starts_with(b" "),
            "Initialize the pinned renderer submodule"
        );
    }
    Ok(())
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Task::Check { revision } => check::run(&revision),
        #[cfg(target_os = "linux")]
        Task::Smoke(options) => options.run(),
    }
}
