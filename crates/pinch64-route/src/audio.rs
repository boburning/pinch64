// SPDX-License-Identifier: GPL-3.0-or-later

//! AI capture is drained once per request (pinch64-core/src/m1/ai.rs).
//! A request with no batches has an explicit null, distinct from a missing
//! capture. When rates change the summary carries the last segment's rate.

use crate::unsigned;
use anyhow::{Context, Result, ensure};
use pinch64_artifacts::is_sha;
use serde_json::Value;

pub const MAX_FRAMES: usize = 0x3fff8 / 4;

pub fn digest(audio: &Value) -> Result<(u64, bool)> {
    ensure!(is_sha(&audio["pcm_sha256"]), "invalid audio digest");
    let incomplete = audio["incomplete"]
        .as_bool()
        .context("invalid audio digest")?;
    Ok((
        audio["frames"]
            .as_u64()
            .context("audio frames is not an unsigned integer in range")?,
        incomplete,
    ))
}

fn rate(batch: &Value) -> Result<(u64, u64)> {
    ensure!(batch.is_object(), "invalid audio segment");
    let clock = unsigned(&batch["clock_hz"], u32::MAX.into(), "audio clock")?;
    let divisor = unsigned(&batch["clocks_per_sample"], 0x4000, "clocks per sample")?;
    ensure!(clock > 0 && divisor > 0, "invalid audio rate");
    Ok((clock, divisor))
}

pub fn capture(row: &Value) -> Result<(u64, bool)> {
    let audio = row.get("audio").context("missing request audio")?;
    if audio.is_null() {
        return Ok((0, false));
    }
    let (frames, incomplete) = digest(audio)?;
    let segments = audio["segments"]
        .as_array()
        .context("invalid audio capture")?;
    ensure!(
        !segments.is_empty() && frames <= MAX_FRAMES as u64,
        "invalid audio capture"
    );
    let mut remaining = frames;
    let mut last = None;
    for segment in segments {
        last = Some(rate(segment)?);
        let count = unsigned(&segment["frames"], MAX_FRAMES as u64, "segment frames")?;
        ensure!(count > 0, "empty audio segment");
        remaining = remaining
            .checked_sub(count)
            .context("audio disagrees with its segments")?;
    }
    ensure!(
        remaining == 0 && last == Some(rate(audio)?),
        "audio disagrees with its segments"
    );
    Ok((frames, incomplete))
}

fn count_frames<'a>(
    report: &'a Value,
    align: &str,
    skip: u32,
    fields: u32,
) -> Result<(crate::input::Route<'a>, u64)> {
    let (route, window) = crate::input::play_window(report, align, skip, fields)?;
    let mut total = 0;
    let mut selected = 0;
    let mut lost = false;
    for (index, row) in report["fields"].as_array().unwrap().iter().enumerate() {
        let (frames, incomplete) = capture(row)?;
        total += frames;
        lost |= incomplete;
        if window.contains(&index) {
            ensure!(!incomplete, "incomplete audio in the span");
            selected += frames;
        }
    }
    ensure!(
        digest(&report["audio"])? == (total, lost),
        "run audio disagrees with the requests"
    );
    Ok((route, selected))
}

/// Compare guest audio in equal-length, preselected spans. A one-percent
/// boundary is inclusive. Use integer arithmetic on either side of it.
pub fn compare(
    reference: &Value,
    candidate: &Value,
    align: &str,
    skip: u32,
    fields: u32,
) -> Result<Value> {
    let (a, exact) = count_frames(reference, align, skip, fields)
        .map_err(|e| anyhow::anyhow!("reference report: {e}"))?;
    let (b, measured) = count_frames(candidate, align, skip, fields)
        .map_err(|e| anyhow::anyhow!("candidate report: {e}"))?;
    ensure!(
        crate::timing::exact_reference(reference),
        "the reference timing contract is not Exact"
    );
    crate::input::action_pairs(&a, &b, false)?;
    for (x, y) in a.actions.iter().zip(&b.actions) {
        if let Some((left, right)) = x.hit.zip(y.hit) {
            ensure!(
                left.last - left.first == right.last - right.first,
                "the reports disagree on a matched action's hold"
            );
        }
    }
    ensure!(a.setup == b.setup, "the reports differ in launch settings");
    ensure!(exact > 0, "no reference audio frames in the span");
    // Each of at most u32::MAX requests holds at most MAX_FRAMES frames.
    let difference = measured as i64 - exact as i64;
    let verdict = if difference.unsigned_abs() * 100 <= exact {
        "pass"
    } else {
        "fail"
    };
    Ok(serde_json::json!({
        "format":"pinch64-route-audio","version":1,"timing":crate::timing::compare(a.timing,b.timing),
        "verdict":verdict,"skip":skip,"fields":fields,
        "reference_frames":exact,"candidate_frames":measured,"difference":difference,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn explicit_null_or_exact_segment_totals_and_final_rate() {
        assert!(capture(&json!({})).is_err());
        assert_eq!(capture(&json!({"audio":null})).unwrap(), (0, false));
        let original = json!({"audio":{"clock_hz":2,"clocks_per_sample":1,"pcm_sha256":"f".repeat(64),
            "frames":MAX_FRAMES,"incomplete":true,
            "segments":[{"clock_hz":1,"clocks_per_sample":1,"frames":MAX_FRAMES-1},
                        {"clock_hz":2,"clocks_per_sample":1,"frames":1}]}});
        assert_eq!(capture(&original).unwrap(), (MAX_FRAMES as u64, true));
        for (name, v) in [
            ("clock_hz", json!(1)),
            ("frames", json!(MAX_FRAMES + 1)),
            ("frames", json!(0)),
            ("segments", json!([])),
            ("incomplete", json!(0)),
            ("pcm_sha256", json!("x".repeat(64))),
        ] {
            let mut bad = original.clone();
            bad["audio"][name] = v;
            assert!(capture(&bad).is_err());
        }
    }
}
