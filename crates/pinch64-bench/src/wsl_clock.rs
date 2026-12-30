// SPDX-License-Identifier: GPL-3.0-or-later

//! Evidence of clock agreement around one existing workload. Do not
//! adjust its result, infer player pace or relabel work as QPC seconds.

mod bounds;

use crate::process;
use anyhow::{Context, Result, anyhow};
use bounds::{Reading, Work};
use clap::Args;
use num_rational::BigRational;
use rustix::time::{ClockId, DynamicClockId, clock_gettime_dynamic};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    fs::OpenOptions,
    io::Write,
    os::unix::{fs::OpenOptionsExt, process::ExitStatusExt},
    path::PathBuf,
    process::{Command, ExitCode},
    time::Duration,
};

const NANO: u64 = 1_000_000_000;
type Checked<T> = std::result::Result<T, &'static str>;

#[derive(Args)]
pub(crate) struct Options {
    /// Preselected maximum disagreement percent, up to six decimals.
    #[arg(long, value_name = "PERCENT")]
    tolerance_percent: String,
    /// New owner-only JSON evidence file.
    #[arg(long, value_name = "JSON")]
    out: PathBuf,
    /// Existing timed command and its arguments after --.
    #[arg(required=true,num_args=1..,trailing_var_arg=true)]
    command: Vec<OsString>,
}

impl Options {
    pub fn run(self) -> Result<ExitCode> {
        let tolerance = bounds::tolerance(&self.tolerance_percent).map_err(|e| anyhow!(e))?;
        process::interruptible()?;
        const FAILURE: &str = "could not create or write the clock-evidence file";
        // Reserve the file before starting any command. An interrupted
        // collection cannot overwrite evidence or publish an old verdict.
        let mut out = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&self.out)
            .context(FAILURE)?;
        let mut report = json!({"format":"pinch64-wsl-clock-evidence","version":1,
            "tolerance_percent":self.tolerance_percent,"before":null,"work":null,"after":null,"verdict":"invalid"});
        let code = match collect(&self.command, &tolerance, &mut report) {
            Ok(verdict) => {
                report["verdict"] = json!(verdict);
                verdict.exit_code()
            }
            Err(reason) => {
                report["reason"] = json!(reason);
                ExitCode::from(2)
            }
        };
        process::check_running().context("clock evidence interrupted")?;
        serde_json::to_writer_pretty(&mut out, &report).context(FAILURE)?;
        writeln!(out).and_then(|()| out.flush()).context(FAILURE)?;
        Ok(code)
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
struct Mark {
    monotonic_before_ns: u64,
    raw_ns: u64,
    monotonic_after_ns: u64,
}

fn mark() -> Checked<Mark> {
    fn nanos(id: ClockId) -> Checked<u64> {
        const INVALID: &str = "Linux monotonic and monotonic raw clocks are unavailable";
        let ts = clock_gettime_dynamic(DynamicClockId::Known(id)).map_err(|_| INVALID)?;
        u64::try_from(ts.tv_sec)
            .ok()
            .and_then(|s| s.checked_mul(NANO))
            .and_then(|ns| ns.checked_add(u64::try_from(ts.tv_nsec).ok()?))
            .ok_or(INVALID)
    }
    // Bracket the RAW read itself to bound both Linux clocks over one
    // common command interval, including process launch and exit costs.
    Ok(Mark {
        monotonic_before_ns: nanos(ClockId::Monotonic)?,
        raw_ns: nanos(ClockId::MonotonicRaw)?,
        monotonic_after_ns: nanos(ClockId::Monotonic)?,
    })
}

// WSL cannot read Windows QPC in-process. Keep the installed native
// adapter to a single invariant-culture frequency and counter read.
const POWERSHELL: &str = r#"
if ($env:OS -ne 'Windows_NT' -or ![System.Diagnostics.Stopwatch]::IsHighResolution) { exit 2 }
$culture = [System.Globalization.CultureInfo]::InvariantCulture
$frequency = [System.Diagnostics.Stopwatch]::Frequency
$ticks = [System.Diagnostics.Stopwatch]::GetTimestamp()
[Console]::WriteLine($frequency.ToString($culture) + ' ' + $ticks.ToString($culture))
"#;

fn sample() -> Checked<Reading> {
    const INVALID: &str = "could not read native Windows QPC";
    let mut command = Command::new("powershell.exe");
    command.args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        POWERSHELL,
    ]);
    let before = mark()?;
    let bytes =
        process::pipe(&mut command, None, 128, Duration::from_secs(15)).map_err(|_| INVALID)?;
    let after = mark()?;
    let line = std::str::from_utf8(&bytes)
        .map_err(|_| INVALID)?
        .trim_ascii();
    let (hz, ticks) = line.split_once(' ').ok_or(INVALID)?;
    let number = |s: &str| {
        if !(1..=19).contains(&s.len()) || !s.bytes().all(|b| b.is_ascii_digit()) {
            return Err(INVALID);
        }
        s.parse::<u64>().map_err(|_| INVALID)
    };
    let reading = Reading {
        before,
        after,
        qpc_hz: number(hz)?,
        qpc_ticks: number(ticks)?,
    };
    reading.validate()?;
    Ok(reading)
}

fn collect(
    command: &[OsString],
    tolerance: &BigRational,
    report: &mut Value,
) -> Checked<bounds::Verdict> {
    let first = sample()?;
    report["before"] = json!(first);
    let mut child = Command::new(&command[0]);
    child.args(&command[1..]);
    let start = mark()?;
    let (status, _) =
        process::timed(&mut child, None).map_err(|_| "could not launch the timed command")?;
    let end = mark();
    let exit = status
        .code()
        .unwrap_or_else(|| -status.signal().unwrap_or(1));
    report["work"] = json!({"before":start,"after":end.ok(),"exit_status":exit});
    let work = Work {
        before: start,
        after: end?,
    };
    let last = sample()?;
    report["after"] = json!(last);
    let result = bounds::analyse(first, work, last, tolerance)?;
    report["elapsed_bounds"] = result.elapsed;
    report["ratios"] = result.ratios;
    if !status.success() {
        return Err("the timed command did not complete successfully");
    }
    Ok(result.verdict)
}
