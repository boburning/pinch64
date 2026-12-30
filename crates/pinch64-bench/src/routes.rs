// SPDX-License-Identifier: GPL-3.0-or-later

//! Local report comparisons. Only the action table and the detailed
//! comparison JSON can name actions. Keep diagnostics safe for private runs.

use anyhow::{Result, anyhow};
use clap::{Args, Subcommand};
use pinch64_artifacts::read_input;
use pinch64_route::{ComparisonOptions, LIMIT, audio, compare, frames, load, save, thread};
use std::{io::Write, path::PathBuf, process::ExitCode};

#[derive(Args)]
pub struct Options {
    #[command(subcommand)]
    command: Command,
}

#[derive(Args)]
struct Span {
    /// Measure after the first match of this action.
    #[arg(long, value_name = "NAME")]
    align: String,
    #[arg(long, value_name="N", default_value="0", value_parser=decimal)]
    skip: u32,
    #[arg(long, value_name="N", value_parser=decimal)]
    fields: u32,
}

#[derive(Args)]
struct Endpoints {
    /// Starting action, seed only.
    #[arg(long, value_name = "NAME")]
    start: String,
    /// Final action, included.
    #[arg(long, value_name = "NAME")]
    end: String,
}

#[derive(Subcommand)]
enum Command {
    /// Compare named actions from two v2 cartridge run reports.
    Compare {
        reference: PathBuf,
        candidate: PathBuf,
        /// Align here instead of the earliest common match.
        #[arg(long, value_name = "NAME")]
        align: Option<String>,
        /// Largest passing aligned request difference, inclusive.
        #[arg(long, value_name="REQUESTS", default_value="30", value_parser=decimal)]
        window: u32,
        /// Admit a different route digest with the same ordered action names and kinds.
        #[arg(long)]
        same_actions: bool,
        /// Allow earlier matches but fail changes of order.
        #[arg(long)]
        earlier: bool,
        #[arg(long)]
        json: bool,
        /// Omit names, digests and other private detail.
        #[arg(long)]
        counts_only: bool,
    },
    /// Check audio frames against the Exact run in equal spans of play.
    Audio {
        #[command(flatten)]
        span: Span,
        exact: PathBuf,
        candidate: PathBuf,
    },
    /// Count VI flips to a different picture between actions.
    Frames {
        #[command(flatten)]
        range: Endpoints,
        report: PathBuf,
    },
    /// Measure emulation-thread CPU from the same run's raw PINCH64_FIELD_CPU stderr.
    Thread {
        #[command(flatten)]
        span: Span,
        report: PathBuf,
        log: PathBuf,
    },
    /// Check committed progress against two otherwise identical cold Exact boots.
    Save {
        #[command(flatten)]
        range: Endpoints,
        /// Progress mark on both boots.
        #[arg(long, value_name = "NAME")]
        resume: String,
        /// Carry a Controller Pak in port 1 to 4 instead of the cartridge save.
        #[arg(long, value_name="PORT", value_parser=clap::value_parser!(u8).range(1..=4))]
        pak: Option<u8>,
        play: PathBuf,
        before: PathBuf,
        after: PathBuf,
        control: PathBuf,
        reload: PathBuf,
    },
}

fn decimal(s: &str) -> Result<u32, &'static str> {
    const MESSAGE: &str = "expected a decimal count without a sign or leading zero";
    if s != "0" && (s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit())) {
        return Err(MESSAGE);
    }
    s.parse().map_err(|_| MESSAGE)
}

fn verdict(passed: bool) -> ExitCode {
    if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

impl Options {
    pub fn run(self) -> Result<ExitCode> {
        let report = match self.command {
            Command::Compare {
                reference,
                candidate,
                align,
                window,
                same_actions,
                earlier,
                json,
                counts_only,
            } => {
                let reference = load(&reference).map_err(|e| anyhow!("reference report: {e}"))?;
                let candidate = load(&candidate).map_err(|e| anyhow!("candidate report: {e}"))?;
                let comparison = compare(
                    &reference,
                    &candidate,
                    ComparisonOptions {
                        align: align.as_deref(),
                        window,
                        same_actions,
                        earlier,
                    },
                )?;
                if json {
                    // Serialize directly so signed offsets spanning u64 are exact.
                    if counts_only {
                        super::json_report(&comparison.summary)?;
                    } else {
                        super::json_report(&comparison)?;
                    }
                } else {
                    let mut output = std::io::stdout().lock();
                    if counts_only {
                        writeln!(output, "{}", comparison.summary)
                    } else {
                        writeln!(output, "{comparison}")
                    }
                    .and_then(|()| output.flush())
                    .map_err(|_| anyhow!("could not write the report"))?;
                }
                return Ok(verdict(comparison.summary.passed()));
            }
            Command::Audio {
                span,
                exact,
                candidate,
            } => audio::compare(
                &load(&exact)?,
                &load(&candidate)?,
                &span.align,
                span.skip,
                span.fields,
            )?,
            Command::Frames { range, report } => {
                frames::measure(&load(&report)?, &range.start, &range.end)?
            }
            Command::Thread { span, report, log } => thread::measure(
                &load(&report)?,
                &read_input(&log, LIMIT)?,
                &span.align,
                span.skip,
                span.fields,
            )?,
            Command::Save {
                range,
                resume,
                pak,
                play,
                before,
                after,
                control,
                reload,
            } => save::compare(
                [play, before, after, control, reload]
                    .iter()
                    .map(|path| load(path)),
                &range.start,
                &range.end,
                &resume,
                pak,
            )?,
        };
        super::json_report(&report)?;
        Ok(verdict(report["verdict"] != "fail"))
    }
}
