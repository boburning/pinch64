// SPDX-License-Identifier: GPL-3.0-or-later

//! These commands must run in a native Windows process, including from
//! WSL. A filesystem lock in one distribution cannot coordinate the host.

use anyhow::Result;
use clap::Args;
use std::{ffi::OsString, path::PathBuf, process::ExitCode};

#[cfg(windows)]
mod desktop;
#[cfg(windows)]
mod lease;
#[cfg(any(windows, test))]
mod measurement;

#[derive(Args)]
pub struct Lease {
    /// Maximum wait for the host lease. Default to an immediate decision.
    #[arg(long, default_value_t=0, value_parser=clap::value_parser!(u32).range(0..=86400))]
    wait_seconds: u32,

    /// Program and arguments. The child must finish the batch before exiting.
    #[arg(last=true, required=true, num_args=1..)]
    command: Vec<OsString>,
}

#[derive(Args)]
pub struct Interval {
    /// Installed pinch64.exe. This command holds the lease until it exits.
    #[arg(long)]
    player: PathBuf,
    /// Disposable game profile directory.
    #[arg(long)]
    profile: PathBuf,
    /// Directory for the operator's before.json and after.json exports.
    #[arg(long)]
    reports: PathBuf,
    /// Duration of play between observing Pause and invoking it.
    #[arg(long, value_parser=clap::value_parser!(u32).range(1..=3600))]
    seconds: u32,
    /// Maximum wait for the host lease.
    #[arg(long, default_value_t=0, value_parser=clap::value_parser!(u32).range(0..=86400))]
    wait_seconds: u32,
}

impl Lease {
    #[cfg(windows)]
    pub fn run(self) -> Result<ExitCode> {
        use anyhow::Context;
        let status = {
            let _lease = lease::acquire(self.wait_seconds)?;
            let mut command = std::process::Command::new(&self.command[0]);
            command
                .args(&self.command[1..])
                .status()
                .context("cannot run the benchmark command")?
        };
        // Windows exit codes are 32-bit. Release the mutex and close the
        // handle before forwarding even a code that does not fit in a u8.
        std::process::exit(status.code().unwrap_or(1))
    }

    #[cfg(not(windows))]
    pub fn run(self) -> Result<ExitCode> {
        anyhow::bail!("run this command with the native Windows benchmark executable")
    }
}

impl Interval {
    #[cfg(windows)]
    pub fn run(self) -> Result<ExitCode> {
        desktop::run(self)?;
        Ok(ExitCode::SUCCESS)
    }

    #[cfg(not(windows))]
    pub fn run(self) -> Result<ExitCode> {
        anyhow::bail!(
            "installed-player intervals require native Windows and an interactive desktop"
        )
    }
}

#[cfg(test)]
mod arguments {
    use crate::Task;
    use clap::Parser;
    #[test]
    fn prevent_implicit_shells_and_unbounded_waits() {
        assert!(Task::try_parse_from(["bench", "windows-lease", "cmd.exe"]).is_err());
        for delay in ["-1", "86401", "1.5"] {
            assert!(
                Task::try_parse_from([
                    "bench",
                    "windows-lease",
                    "--wait-seconds",
                    delay,
                    "--",
                    "cargo"
                ])
                .is_err()
            );
        }
        let Task::WindowsLease(args) = Task::try_parse_from([
            "bench",
            "windows-lease",
            "--",
            r"C:\test path\tool.exe",
            "--flag",
            "a & b",
            "",
        ])
        .unwrap() else {
            panic!()
        };
        assert_eq!(args.wait_seconds, 0);
        assert_eq!(
            args.command,
            [r"C:\test path\tool.exe", "--flag", "a & b", ""]
        );
        let parse = |seconds: &str| {
            Task::try_parse_from([
                "bench",
                "windows-interval",
                "--player",
                "x",
                "--profile",
                "y",
                "--reports",
                "z",
                "--seconds",
                seconds,
            ])
        };
        for input in ["0", "3601", "-1"] {
            assert!(parse(input).is_err());
        }
        for input in ["1", "3600"] {
            assert!(parse(input).is_ok());
        }
    }
}
