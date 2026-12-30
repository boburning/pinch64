// SPDX-License-Identifier: GPL-3.0-or-later

use super::{Checked, Mark, NANO};
use num_rational::BigRational;
use serde::Serialize;
use serde_json::{Value, json};
use std::process::ExitCode;

#[derive(Clone, Copy, Debug, Serialize)]
pub(super) struct Reading {
    pub before: Mark,
    pub after: Mark,
    pub qpc_hz: u64,
    pub qpc_ticks: u64,
}

impl Reading {
    pub fn validate(self) -> Checked<()> {
        if self.qpc_hz == 0 || self.qpc_hz > i64::MAX as u64 || self.qpc_ticks > i64::MAX as u64 {
            return Err("invalid native QPC frequency or counter");
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Work {
    pub before: Mark,
    pub after: Mark,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Verdict {
    Agree,
    Uncertain,
    Disagree,
}

impl Verdict {
    pub fn exit_code(self) -> ExitCode {
        match self {
            Self::Agree => ExitCode::SUCCESS,
            Self::Disagree => ExitCode::FAILURE,
            Self::Uncertain => ExitCode::from(3),
        }
    }
}

pub(super) struct Analysis {
    pub elapsed: Value,
    pub ratios: Value,
    pub verdict: Verdict,
}

pub(super) fn tolerance(text: &str) -> Checked<BigRational> {
    const INVALID: &str = "choose an explicit tolerance percent from 0 to below 100";
    let (whole, fraction) = match text.split_once('.') {
        None => (text, ""),
        Some((whole, fraction)) if (1..=6).contains(&fraction.len()) => (whole, fraction),
        _ => return Err(INVALID),
    };
    if !(1..=2).contains(&whole.len())
        || whole.len() == 2 && whole.starts_with('0')
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return Err(INVALID);
    }
    let numerator = format!("{whole}{fraction}")
        .parse::<u32>()
        .map_err(|_| INVALID)?;
    Ok(BigRational::new(
        numerator.into(),
        10u32.pow(fraction.len() as u32).into(),
    ))
}

fn interval(lower: u64, upper: u64) -> Checked<[u64; 2]> {
    // Allow one tick of endpoint quantization at each end.
    match (lower.checked_sub(2), upper.checked_add(2)) {
        (Some(lo), Some(hi)) if lo > 0 && lo <= hi => Ok([lo, hi]),
        _ => Err("nonpositive or unordered elapsed bounds"),
    }
}

#[derive(Serialize)]
struct Ratio {
    lower_percent: String,
    upper_percent: String,
    verdict: Verdict,
}

fn ratio(numerator: [u64; 2], denominator: [u64; 2], tolerance: &BigRational, hz: u64) -> Ratio {
    // Cross the long and short endpoints and compare exact fractions.
    // Large native frequencies and marks can overflow fixed-width
    // products long before the reduced answer is displayed.
    let scale = BigRational::new(hz.into(), (NANO / 100).into());
    let lower = &scale * BigRational::new(numerator[0].into(), denominator[1].into());
    let upper = &scale * BigRational::new(numerator[1].into(), denominator[0].into());
    let center = BigRational::from_integer(100.into());
    let low = &center - tolerance;
    let high = &center + tolerance;
    let verdict = if low <= lower && upper <= high {
        Verdict::Agree
    } else if upper < low || lower > high {
        Verdict::Disagree
    } else {
        Verdict::Uncertain
    };
    Ratio {
        lower_percent: lower.to_string(),
        upper_percent: upper.to_string(),
        verdict,
    }
}

pub(super) fn analyse(
    first: Reading,
    work: Work,
    last: Reading,
    tolerance: &BigRational,
) -> Checked<Analysis> {
    first.validate()?;
    last.validate()?;
    if first.qpc_hz != last.qpc_hz || first.qpc_ticks >= last.qpc_ticks {
        return Err("invalid or changed native QPC frequency or counter");
    }
    let marks = [
        first.before,
        first.after,
        work.before,
        work.after,
        last.before,
        last.after,
    ];
    if !marks.iter().map(|m| m.raw_ns).is_sorted()
        || !marks
            .iter()
            .flat_map(|m| [m.monotonic_before_ns, m.monotonic_after_ns])
            .is_sorted()
    {
        return Err("Linux clock marks are negative or backward");
    }

    // Each process samples QPC between two Linux marks. Use the closest
    // available endpoint for each Linux clock on either side.
    let ticks = last.qpc_ticks - first.qpc_ticks;
    let qpc = interval(ticks, ticks)?;
    let mono = interval(
        last.before.monotonic_after_ns - first.after.monotonic_before_ns,
        last.after.monotonic_before_ns - first.before.monotonic_after_ns,
    )?;
    let raw = interval(
        last.before.raw_ns - first.after.raw_ns,
        last.after.raw_ns - first.before.raw_ns,
    )?;
    let work_mono = interval(
        work.after.monotonic_before_ns - work.before.monotonic_after_ns,
        work.after.monotonic_after_ns - work.before.monotonic_before_ns,
    )?;
    let elapsed = work.after.raw_ns - work.before.raw_ns;
    let work_raw = interval(elapsed, elapsed)?;
    let monotonic = ratio(mono, qpc, tolerance, first.qpc_hz);
    let raw_qpc = ratio(raw, qpc, tolerance, first.qpc_hz);
    let work_ratio = ratio(work_mono, work_raw, tolerance, NANO);
    let verdict = monotonic
        .verdict
        .max(raw_qpc.verdict)
        .max(work_ratio.verdict);
    Ok(Analysis {
        elapsed: json!({"qpc_ticks":qpc,"monotonic_ns":mono,"raw_ns":raw,
            "work_monotonic_ns":work_mono,"work_raw_ns":work_raw}),
        ratios: json!({"monotonic_to_qpc":monotonic,"raw_to_qpc":raw_qpc,"work_monotonic_to_raw":work_ratio}),
        verdict,
    })
}

#[cfg(test)]
mod tests;
