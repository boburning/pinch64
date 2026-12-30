// SPDX-License-Identifier: GPL-3.0-or-later

use super::{Mode, Options};
use crate::report::Progress;
use anyhow::{Result, ensure};
use serde::Serialize;
use serde_json::Value;
use std::{fmt::Write as _, path::PathBuf};

// CPU PClock (pinch64-core/src/m1.rs).
const GUEST_TICKS_PER_SECOND: f64 = 93_750_000.0;

#[derive(Serialize)]
pub(crate) struct Summary {
    format: &'static str,
    version: u32,
    requested_fields: u32,
    completed_requests: usize,
    completed_vi_fields: usize,
    guest_ticks: u64,
    halted: bool,
    builds: Vec<Build>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    paired_comparisons: Vec<Comparison>,
    #[serde(skip)]
    pub(super) mixed: Vec<&'static str>,
}

#[derive(Serialize)]
pub(super) struct Build {
    pub path: PathBuf,
    pub executable_sha256: String,
    pub requested_rsp_blocks: Option<Mode>,
    pub wall_seconds: Vec<f64>,
    pub execution_samples: Vec<Value>,
    best_wall_seconds: f64,
    vi_fields_per_second: f64,
    guest_ticks_per_second: f64,
    guest_clock_ratio: f64,
}

impl Build {
    pub(super) fn new(
        path: PathBuf,
        executable_sha256: String,
        requested_rsp_blocks: Option<Mode>,
    ) -> Self {
        Self {
            path,
            executable_sha256,
            requested_rsp_blocks,
            wall_seconds: vec![],
            execution_samples: vec![],
            best_wall_seconds: 0.,
            vi_fields_per_second: 0.,
            guest_ticks_per_second: 0.,
            guest_clock_ratio: 0.,
        }
    }
}

#[derive(Serialize)]
struct Comparison {
    baseline_build_index: usize,
    build_index: usize,
    sample_count: u32,
    descriptive_only: bool,
    process_wall: Changes,
}

#[derive(Serialize)]
pub(super) struct Changes {
    change_seconds: Spread,
    relative_change: Spread,
}

#[derive(Serialize)]
struct Spread {
    samples: Vec<f64>,
    median: f64,
    min: f64,
    max: f64,
}

fn spread(samples: Vec<f64>) -> Result<Spread> {
    let mut sorted = samples.clone();
    sorted.sort_unstable_by(f64::total_cmp);
    let count = sorted.len();
    let middle = count / 2;
    let median = if count.is_multiple_of(2) {
        (sorted[middle - 1] + sorted[middle]) / 2.
    } else {
        sorted[middle]
    };
    ensure!(
        median.is_finite() && samples.iter().all(|v| v.is_finite()),
        "paired elapsed changes must be finite"
    );
    Ok(Spread {
        samples,
        median,
        min: sorted[0],
        max: sorted[count - 1],
    })
}

pub(super) fn paired(before: &[f64], after: &[f64]) -> Result<Changes> {
    ensure!(
        !before.is_empty() && before.len() == after.len(),
        "paired elapsed samples must have the same nonzero count"
    );
    ensure!(
        before.iter().chain(after).all(|&v| v > 0. && v.is_finite()),
        "paired elapsed samples must be finite positive seconds"
    );
    let (seconds, fractions) = before
        .iter()
        .zip(after)
        .map(|(base, next)| {
            let seconds = next - base;
            (seconds, seconds / base)
        })
        .unzip();
    Ok(Changes {
        change_seconds: spread(seconds)?,
        relative_change: spread(fractions)?,
    })
}

impl Summary {
    pub(super) fn new(
        options: &Options,
        progress: Progress,
        mut builds: Vec<Build>,
        mixed: Vec<&'static str>,
    ) -> Result<Self> {
        for build in &mut builds {
            let seconds = build.wall_seconds.iter().copied().reduce(f64::min).unwrap();
            build.best_wall_seconds = seconds;
            build.vi_fields_per_second = progress.fields as f64 / seconds;
            build.guest_ticks_per_second = progress.ticks as f64 / seconds;
            build.guest_clock_ratio = build.guest_ticks_per_second / GUEST_TICKS_PER_SECOND;
            ensure!(
                build.guest_ticks_per_second.is_finite() && build.vi_fields_per_second.is_finite(),
                "throughput must be finite"
            );
        }
        let mut paired_comparisons = vec![];
        if let Some(baseline) = options.baseline {
            for (index, build) in builds.iter().enumerate() {
                if index + 1 == baseline {
                    continue;
                }
                paired_comparisons.push(Comparison {
                    baseline_build_index: baseline,
                    build_index: index + 1,
                    sample_count: options.runs,
                    descriptive_only: true,
                    process_wall: paired(&builds[baseline - 1].wall_seconds, &build.wall_seconds)?,
                });
            }
        }
        Ok(Self {
            format: "pinch64-throughput-benchmark",
            version: 2,
            requested_fields: options.fields,
            completed_requests: progress.requests,
            completed_vi_fields: progress.fields,
            guest_ticks: progress.ticks,
            halted: progress.halted,
            builds,
            paired_comparisons,
            mixed,
        })
    }

    pub(super) fn text(&self) -> String {
        let mut out = String::new();
        for build in &self.builds {
            writeln!(out, "{}: {:.1} VI fields/s ({}/{} requests produced a field); {:.1}M guest ticks/s ({:.2}x guest clock); best {:.3} s of {}; {}{}",
                build.path.display(), build.vi_fields_per_second, self.completed_vi_fields, self.completed_requests,
                build.guest_ticks_per_second / 1e6, build.guest_clock_ratio, build.best_wall_seconds,
                build.wall_seconds.len(),
                if self.mixed.is_empty() { "output same" } else { "common observations match" },
                if self.halted { "; halted on the marker request" } else { "" }).unwrap();
            writeln!(out, "  executable SHA-256 {}", build.executable_sha256).unwrap();
            if build.execution_samples[0]["rsp_blocks"].is_null() {
                writeln!(out, "  RSP generated issue share unavailable").unwrap();
            } else {
                for (n, evidence) in build.execution_samples.iter().enumerate() {
                    let rsp = &evidence["rsp_blocks"];
                    let coverage = evidence["rsp_native_retirement_fraction"]
                        .as_f64()
                        .map_or_else(|| "unavailable".into(), |n| format!("{:.2}%", n * 100.));
                    writeln!(out, "  round {}: RSP blocks {}, generated issue share {coverage}, segment calls {}",
                        n+1, if rsp["enabled"] == true { "on" } else { "off" }, rsp["segment_calls"]).unwrap();
                }
            }
        }
        if let Some(first) = self.paired_comparisons.first() {
            let baseline = first.baseline_build_index;
            writeln!(out, "Paired elapsed changes against baseline BUILD {baseline} ({}): candidate minus baseline; negative is less time.",
                self.builds[baseline-1].path.display()).unwrap();
        }
        for pair in &self.paired_comparisons {
            let index = pair.build_index;
            let samples = if pair.sample_count == 1 {
                "single sample".into()
            } else {
                format!("{} same-round pairs", pair.sample_count)
            };
            writeln!(
                out,
                "  BUILD {index} ({}): {samples}, descriptive only",
                self.builds[index - 1].path.display()
            )
            .unwrap();
            let dt = &pair.process_wall.change_seconds;
            let ratio = &pair.process_wall.relative_change;
            writeln!(out,
                "    process wall: median change {:+} s; range [{:+}, {:+}] s; median relative change {:+.2}%; range [{:+.2}%, {:+.2}%]",
                dt.median, dt.min, dt.max, ratio.median*100., ratio.min*100., ratio.max*100.).unwrap();
        }
        out
    }
}
