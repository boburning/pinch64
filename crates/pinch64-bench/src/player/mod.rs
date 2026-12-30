// SPDX-License-Identifier: GPL-3.0-or-later

//! Compare desktop reports without linking the player. Keep the external
//! observer independent of the code that records worker and audio counters.

pub(crate) mod interval;
mod observation;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result, anyhow, ensure};
use clap::Args;
use observation::{Observation, SLINT, counter, counters, required};
use pinch64_artifacts::{is_sha, parse_json};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::ExitCode,
};

#[derive(Args)]
pub struct Options {
    /// Original Slint or historical Qt report.
    baseline: PathBuf,
    /// One or more further reports. Keep all comparisons within one frontend.
    #[arg(required = true, num_args = 1..)]
    runs: Vec<PathBuf>,
    /// Use the five Windows performance counter markers from a single interval.
    #[arg(long, num_args = 5, value_names = ["HZ", "RESUME", "PLAYING", "PAUSE", "PAUSED"], allow_negative_numbers=true)]
    qpc: Option<Vec<String>>,
}

impl Options {
    fn evaluate(self) -> Result<Value> {
        if let Some(qpc) = self.qpc {
            ensure!(self.runs.len() == 1, "expected exactly two paused reports");
            let clock = interval::Clock::parse(&qpc)?;
            interval::measure(&read(&self.baseline, 1)?, &read(&self.runs[0], 2)?, clock)
        } else {
            compare(
                std::iter::once(self.baseline)
                    .chain(self.runs)
                    .enumerate()
                    .map(|(i, path)| read(&path, i + 1)),
            )
        }
    }

    pub fn run(self) -> Result<ExitCode> {
        match self.evaluate() {
            Ok(result) => {
                crate::json_report(&result)?;
                Ok(ExitCode::SUCCESS)
            }
            Err(error) => {
                eprintln!("{error:#}");
                Ok(ExitCode::FAILURE)
            }
        }
    }
}

pub(crate) fn read(path: &Path, number: usize) -> Result<Value> {
    // A parser failure can include private input, even an unknown field name.
    std::fs::read(path)
        .ok()
        .and_then(|bytes| parse_json(&bytes).ok())
        .ok_or_else(|| anyhow!("report {number}: unreadable or invalid player report"))
}

fn sample(report: &Value) -> Result<(Value, Value)> {
    let Observation {
        mut identity,
        mut pacing,
        audio,
    } = Observation::read(report)?;
    ensure!(
        identity["timing"]["last_restore"].is_null(),
        "expected a session without a state restore"
    );
    let session = &report["session"];
    ensure!(
        is_sha(&session["input_sha256"]),
        "invalid input_sha256 (set PINCH64_INPUT_DIGEST=1)"
    );
    let window = required(session, "worker_window")?;
    let guest = counter(window, "guest_ns")?;
    let work = counter(window, "work_ns")?;
    ensure!(
        guest >= 1_000_000_000
            && (1..=pacing["work_ns"]).contains(&work)
            && window["sustained_over_budget"].is_boolean(),
        "invalid completed worker window"
    );
    ensure!(
        audio["batches"] > 0 && audio["callback_requests"] > 0,
        "no active audio demand"
    );

    // These fields constrain the comparison. Only the counters and build
    // identity below are public. In particular, never emit the input digest.
    identity["input_sha256"] = session["input_sha256"].clone();
    identity["requests"] = json!(pacing.remove("requests").unwrap());
    identity["last_window_guest_ns"] = json!(guest);
    identity["guest_audio_batches"] = json!(audio["batches"] + audio["unavailable_batches"]);
    identity["eeprom_activity"] = session["eeprom_activity"].clone();
    if identity["scope"] == SLINT {
        identity["guest_ticks"] = json!(counter(&session["worker_pacing"], "guest_ticks")?);
    }
    pacing.extend(audio);
    pacing.insert("last_window_work_ns", work);
    Ok((
        identity,
        json!({
            "executable_sha256":report["build"]["executable_sha256"],
            "sustained_over_budget":window["sustained_over_budget"],
            "counters":pacing,
        }),
    ))
}

fn compare(reports: impl Iterator<Item = Result<Value>>) -> Result<Value> {
    let mut samples: Vec<Value> = Vec::new();
    let mut baseline = Value::Null;
    let mut trims_by_build = BTreeMap::new();
    for (i, report) in reports.enumerate() {
        let number = i + 1;
        let (matched, mut current) =
            sample(&report?).with_context(|| format!("report {number}"))?;
        let metrics = current["counters"].as_object().unwrap();
        let trims = metrics.contains_key("trimmed_frames");
        let build = current["executable_sha256"].as_str().unwrap().to_owned();
        if let Some(first) = samples.first() {
            ensure!(
                matched["scope"] == baseline["scope"],
                "report {number}: scope differs from first report"
            );
            for (key, value) in matched.as_object().unwrap() {
                ensure!(
                    value == &baseline[key],
                    "report {number}: {key} differs from first report"
                );
            }
            // Each metric fits in a non-negative i64. Comparing two samples
            // can yield a negative delta. Older producers can lack trim counts.
            let mut delta = json!({});
            for (name, value) in metrics {
                if let Some(old) = first["counters"][name].as_i64() {
                    delta[name] = json!(value.as_i64().unwrap() - old);
                }
            }
            current["delta_from_first"] = delta;
        } else {
            baseline = matched;
        }
        ensure!(
            *trims_by_build.entry(build).or_insert(trims) == trims,
            "report {number}: trim counter availability changed for the same executable"
        );
        samples.push(current);
    }
    let slint = baseline["scope"] == SLINT;
    let toolkit = if slint { "Slint" } else { "Qt" };
    let mut result = json!({
        "scope":format!("{toolkit} worker and queue counters only. Verify game, guest output and playback separately."),
        "requests":baseline["requests"],"guest_audio_batches":baseline["guest_audio_batches"],
        "last_window_guest_ns":baseline["last_window_guest_ns"],"samples":samples
    });
    if slint {
        result["timing"] = baseline["timing"].clone();
    }
    Ok(result)
}

#[cfg(any(windows, test))]
pub(crate) fn paused(report: &Value, digest: &str) -> Result<()> {
    let observed = Observation::read(report)?;
    ensure!(
        observed.identity["scope"] == SLINT
            && observed.identity["phase"] == "Paused"
            && report["build"]["executable_sha256"] == digest
            && report["backend"]["window_system"] == "win32",
        "expected a paused report from this Windows player"
    );
    Ok(())
}
