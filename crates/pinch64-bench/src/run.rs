// SPDX-License-Identifier: GPL-3.0-or-later

//! Compare the same headless workload in rotated rounds. The first guest
//! report is the reference even when the timing baseline is another arm.

mod compare;
mod difference;
mod rsp;
mod summary;

use crate::{
    json_report,
    process::{capture, fingerprint, seconds},
    report,
};
use anyhow::{Result, anyhow, bail, ensure};
use clap::{Args, ValueEnum};
use serde::Serialize;
use serde_json::Value;
use std::{
    ffi::OsString,
    io::{self, Write},
    path::{Path, PathBuf, absolute},
    process::{Command, ExitCode},
    time::Duration,
};
use summary::{Build, Summary};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mode {
    On,
    Off,
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum Format {
    Text,
    Json,
}

#[derive(Args)]
pub(crate) struct Options {
    #[arg(long, default_value = "120", value_parser=clap::value_parser!(u32).range(1..))]
    pub fields: u32,
    #[arg(long, default_value = "3", value_parser=clap::value_parser!(u32).range(1..))]
    pub runs: u32,
    /// Wall-clock limit per invocation.
    #[arg(long, value_name = "SECONDS", value_parser = seconds)]
    pub timeout: Option<Duration>,
    #[arg(long, value_enum, default_value = "text")]
    pub format: Format,
    /// Compare elapsed times against this one-based BUILD position.
    #[arg(long, value_name = "BUILD_INDEX")]
    pub baseline: Option<usize>,
    /// Select RSP blocks once per BUILD, in build order.
    #[arg(long, value_enum)]
    pub rsp_blocks: Vec<Mode>,
    /// Extra cartridge run option, such as --arg=--controller-polls.
    #[arg(long, value_name = "EXTRA")]
    pub arg: Vec<OsString>,
    pub rom: PathBuf,
    /// File paths to the headless executables, including bare names in this directory.
    #[arg(required = true, value_name = "BUILD")]
    pub builds: Vec<PathBuf>,
}

impl Options {
    pub fn run(self) -> Result<ExitCode> {
        self.validate()?;
        crate::process::interruptible()?;
        let summary = match self.measure(|_, _| Ok(())) {
            Ok(summary) => summary,
            Err(error) => {
                eprintln!("{error}");
                return Ok(ExitCode::FAILURE);
            }
        };
        for field in &summary.mixed {
            eprintln!("Some builds omit {field}. Compared it only where available.");
        }
        match self.format {
            Format::Json => json_report(&summary)?,
            Format::Text => io::stdout().lock().write_all(summary.text().as_bytes())?,
        }
        Ok(ExitCode::SUCCESS)
    }

    pub(crate) fn validate(&self) -> Result<()> {
        if let Some(index) = self.baseline {
            ensure!(
                self.builds.len() > 1 && (1..=self.builds.len()).contains(&index),
                "--baseline must name a 1-based BUILD position, with at least two BUILDs"
            );
        }
        if !self.rsp_blocks.is_empty() {
            ensure!(
                self.rsp_blocks.len() == self.builds.len(),
                "supply one --rsp-blocks for each BUILD, in build order"
            );
            ensure!(
                !self.requires_segment() || !self.rsp_blocks.contains(&Mode::Off),
                "--require-rsp-segment conflicts with --rsp-blocks off"
            );
        }
        Ok(())
    }

    fn requires_segment(&self) -> bool {
        self.arg.iter().any(|arg| arg == "--require-rsp-segment")
    }

    pub(crate) fn measure(
        &self,
        check: impl FnMut(&Value, &Value) -> Result<()>,
    ) -> Result<Summary> {
        self.measure_with(check, fingerprint, launch)
    }

    fn measure_with(
        &self,
        mut check: impl FnMut(&Value, &Value) -> Result<()>,
        mut hash: impl FnMut(&Path) -> Result<String>,
        mut execute: impl FnMut(&mut Command, Option<Duration>, u32) -> Result<(Value, f64)>,
    ) -> Result<Summary> {
        // Never search PATH after fingerprinting a local bare filename.
        let paths = self
            .builds
            .iter()
            .map(absolute)
            .collect::<io::Result<Vec<_>>>()?;
        let mut builds = vec![];
        for (index, path) in paths.iter().enumerate() {
            builds.push(Build::new(
                self.builds[index].clone(),
                hash(path)?,
                self.rsp_blocks.get(index).copied(),
            ));
        }
        let require_segment = self.requires_segment();
        let explicit = require_segment || self.arg.iter().any(|arg| arg == "--rsp-block-stats");
        let mut common = compare::Common::default();
        let mut reference = None;
        let mut progress = None;
        for round in 0..self.runs {
            for offset in 0..builds.len() {
                let index = (round as usize + offset) % builds.len();
                let build = &mut builds[index];
                let mode = build.requested_rsp_blocks;
                let mut command = Command::new(&paths[index]);
                command
                    .args(["cartridge", "run", "--format", "json", "--fields"])
                    .arg(self.fields.to_string())
                    .args(&self.arg);
                if let Some(mode) = mode {
                    command.env(
                        "PINCH64_NATIVE_RSP",
                        if mode == Mode::On { "1" } else { "0" },
                    );
                    if !explicit {
                        command.arg("--rsp-block-stats");
                    }
                }
                command.arg(&self.rom);
                let mut sample = || -> Result<(Value, Value, f64)> {
                    let (mut report, elapsed) = execute(&mut command, self.timeout, round + 1)?;
                    ensure!(
                        elapsed.is_finite() && elapsed > 0.0,
                        "process wall time must be finite and positive"
                    );
                    let first = match progress {
                        None => *progress.insert(report::progress(&report, self.fields)?),
                        Some(progress) => progress,
                    };
                    let evidence = rsp::evidence(
                        &mut report,
                        explicit || mode.is_some(),
                        mode,
                        require_segment,
                    )?;
                    check(&report, &evidence)?;
                    common.check(
                        &build.executable_sha256,
                        &mut report,
                        &evidence,
                        first.ticks,
                    )?;
                    if let Some(detail) = reference
                        .as_ref()
                        .and_then(|before| difference::describe(before, &report))
                    {
                        bail!(
                            "cartridge report differs from {}{detail}",
                            self.builds[0].display()
                        );
                    }
                    Ok((report, evidence, elapsed))
                };
                let (report, evidence, elapsed) =
                    sample().map_err(|error| anyhow!("{}: {error}", build.path.display()))?;
                reference.get_or_insert(report);
                build.wall_seconds.push(elapsed);
                build.execution_samples.push(evidence);
            }
        }
        for (path, build) in paths.iter().zip(&builds) {
            ensure!(
                hash(path)? == build.executable_sha256,
                "executable changed during the comparison"
            );
        }
        Summary::new(self, progress.unwrap(), builds, common.mixed())
    }
}

fn launch(command: &mut Command, timeout: Option<Duration>, round: u32) -> Result<(Value, f64)> {
    let (output, elapsed) = capture(command, timeout).map_err(|error| {
        if error.kind() == io::ErrorKind::TimedOut
            && let Some(limit) = timeout
        {
            anyhow!(
                "exceeded the {} s timeout in round {round}",
                limit.as_secs_f64()
            )
        } else {
            anyhow!("could not start or wait for cartridge run: {error}")
        }
    })?;
    if !output.status.success() {
        let bytes = if output.stderr.is_empty() {
            output.stdout
        } else {
            output.stderr
        };
        let diagnostic = String::from_utf8_lossy(&bytes);
        let detail = diagnostic.trim();
        let code = output
            .status
            .code()
            .map_or_else(|| output.status.to_string(), |code| code.to_string());
        bail!(
            "failed with status {code}: {}",
            if detail.is_empty() {
                "no output"
            } else {
                detail
            }
        );
    }
    Ok((report::read(&output.stdout)?, elapsed.as_secs_f64()))
}

#[cfg(test)]
mod tests;
