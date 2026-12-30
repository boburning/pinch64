// SPDX-License-Identifier: GPL-3.0-or-later

//! Compare paired runs using the project's declared log-ratio method.
//! A threshold labels the confidence interval. It never sets the exit
//! status or decides what a particular experiment should do next.

use anyhow::{Result, anyhow, ensure};
use pinch64_artifacts::{fields, parse_json, read_input};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::ExitCode,
};

const LIMIT: usize = 4 * 1024 * 1024;
const MIN: usize = 3;
const MAX: usize = 10_000;

/// #2475 found afterwards that its device rounds had no same-build control.
/// Say so in the report and on standard error, so the omission is a choice.
const NO_CONTROL: &str = "No same-build control was read. A bias of the host or of the order \
    of runs cannot be told apart from a difference.";

/// Two-sided 95% Student critical values for 1 through 30 degrees of
/// freedom. For larger samples, retain the expansion used by the gate.
fn critical(freedom: usize) -> f64 {
    const T: [f64; 30] = [
        12.706205, 4.302653, 3.182446, 2.776445, 2.570582, 2.446912, 2.364624, 2.306004, 2.262157,
        2.228139, 2.200985, 2.178813, 2.160369, 2.144787, 2.131450, 2.119905, 2.109816, 2.100922,
        2.093024, 2.085963, 2.079614, 2.073873, 2.068658, 2.063899, 2.059539, 2.055529, 2.051831,
        2.048407, 2.045230, 2.042272,
    ];
    if let Some(&value) = T.get(freedom - 1) {
        return value;
    }
    let z = 1.959964_f64;
    let n = freedom as f64;
    z + (z.powi(3) + z) / (4.0 * n)
        + (5.0 * z.powi(5) + 16.0 * z.powi(3) + 3.0 * z) / (96.0 * n.powi(2))
        + (3.0 * z.powi(7) + 19.0 * z.powi(5) + 17.0 * z.powi(3) - 15.0 * z) / (384.0 * n.powi(3))
}

fn positive(n: f64) -> bool {
    n.is_finite() && n > 0.0
}

fn logs(data: &[u8]) -> Result<Vec<f64>> {
    let doc = parse_json(data)?;
    let rows = doc["rounds"]
        .as_array()
        .ok_or_else(|| anyhow!("expected an object with a list named rounds"))?;
    ensure!(
        (MIN..=MAX).contains(&rows.len()),
        "expected {MIN} to {MAX} paired rounds"
    );
    rows.iter()
        .enumerate()
        .map(|(index, row)| {
            fields(row, &["baseline", "candidate"], "round")?;
            let read = |name: &str| {
                row[name].as_f64().filter(|&n| positive(n)).ok_or_else(|| {
                    anyhow!("round {} {name} is not a positive finite number", index + 1)
                })
            };
            // Avoid overflowing an intermediate quotient.
            Ok(read("baseline")?.ln() - read("candidate")?.ln())
        })
        .collect()
}

/// Neumaier compensated sum. In particular an almost balanced series
/// should not lose a small observation between opposite large terms.
fn sum(values: impl Iterator<Item = f64>) -> f64 {
    let (mut total, mut correction) = (0.0_f64, 0.0);
    for n in values {
        let combined = total + n;
        correction += if total.abs() >= n.abs() {
            (total - combined) + n
        } else {
            (n - combined) + total
        };
        total = combined;
    }
    total + correction
}

struct Interval {
    rounds: usize,
    ratio: f64,
    low: f64,
    high: f64,
    half_width: f64,
    min: f64,
    max: f64,
    spread: f64,
}

fn rounded(value: f64) -> f64 {
    format!("{value:.4}").parse().unwrap()
}

impl Interval {
    fn load(path: &Path) -> Result<Self> {
        Self::summarize(&logs(&read_input(path, LIMIT)?)?)
    }

    fn summarize(logs: &[f64]) -> Result<Self> {
        let rounds = logs.len();
        let n = rounds as f64;
        let mean = sum(logs.iter().copied()) / n;
        let variance = sum(logs.iter().map(|&value| (value - mean).powi(2))) / (n - 1.0);
        let half = critical(rounds - 1) * (variance / n).sqrt();
        let min = logs.iter().copied().reduce(f64::min).unwrap().exp();
        let max = logs.iter().copied().reduce(f64::max).unwrap().exp();
        let low = (mean - half).exp();
        let high = (mean + half).exp();
        let half_width = half.exp();
        ensure!(
            [min, max, low, high, half_width].into_iter().all(positive),
            "the rounds differ by more than a ratio can express"
        );
        Ok(Self {
            rounds,
            ratio: mean.exp(),
            low,
            high,
            half_width,
            min,
            max,
            spread: variance.sqrt(),
        })
    }

    fn report(&self) -> Value {
        json!({"rounds":self.rounds,"ratio":rounded(self.ratio),"low":rounded(self.low),
            "high":rounded(self.high),"half_width":rounded(self.half_width),
            "round_min":rounded(self.min),"round_max":rounded(self.max)})
    }

    /// The interval leaves out 1 only when the estimate is above the
    /// half-width or below its reciprocal. This many rounds at this spread
    /// cannot show a ratio nearer to 1 as a difference.
    fn smallest_difference(&self) -> Value {
        json!({"above":rounded(self.half_width),"below":rounded(self.half_width.recip())})
    }

    fn reading(&self, threshold: f64) -> Result<Value> {
        let needed = threshold * self.half_width;
        ensure!(
            positive(threshold) && needed.is_finite(),
            "expected a positive finite threshold within range"
        );
        let word = if self.low >= threshold {
            "reached"
        } else if self.high < threshold {
            "not_reached"
        } else {
            "undecided"
        };
        Ok(json!({"threshold":threshold,"reading":word,"estimate_needed_to_reach":rounded(needed)}))
    }

    fn resolve(&self, width: f64) -> Result<Value> {
        ensure!(
            width.is_finite() && width > 1.0,
            "expected a finite half-width above one"
        );
        let target = width.ln();
        let count =
            (MIN..=MAX).find(|&n| critical(n - 1) * self.spread / (n as f64).sqrt() <= target);
        Ok(json!({"half_width":width,"rounds_at_this_spread":count}))
    }
}

#[derive(clap::Args)]
pub struct Options {
    /// JSON object with a rounds array of positive baseline and candidate measurements.
    rounds: PathBuf,
    /// Compare the unrounded interval with this ratio.
    #[arg(long)]
    threshold: Option<f64>,
    /// Paired rounds with the same build on both sides.
    #[arg(long)]
    control: Option<PathBuf>,
    /// Estimate how many rounds would narrow the interval to this factor.
    #[arg(long)]
    resolve: Option<f64>,
}

impl Options {
    pub fn run(self) -> Result<ExitCode> {
        let report = self.report().map_err(|e| anyhow!("paired_ratio: {e}"))?;
        super::json_report(&report)?;
        if let Some(note) = report["no_control"].as_str() {
            eprintln!("paired_ratio: {note}");
        }
        Ok(ExitCode::SUCCESS)
    }

    fn report(self) -> Result<Value> {
        let interval = Interval::load(&self.rounds)?;
        let mut result = json!({"schema":1,"confidence":0.95,"comparison":interval.report(),
            "smallest_difference_from_one":interval.smallest_difference()});
        if let Some(threshold) = self.threshold {
            result["threshold"] = interval.reading(threshold)?;
        }
        if let Some(width) = self.resolve {
            result["resolve"] = interval.resolve(width)?;
        }
        if let Some(path) = self.control {
            let control = Interval::load(&path)?;
            result["control"] = control.report();
            result["control"]["contains_one"] = (control.low <= 1.0 && control.high >= 1.0).into();
        } else {
            result["no_control"] = NO_CONTROL.into();
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests;
