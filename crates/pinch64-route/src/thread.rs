// SPDX-License-Identifier: GPL-3.0-or-later

//! Pair a v2 report with the raw PINCH64_FIELD_CPU stderr of the same
//! research run. The log has no run ID. Check provenance separately.

use crate::input;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

#[derive(Default)]
struct Sample {
    cpu: u64,
    elapsed: u64,
    counters: [u64; 8],
}

/// Eleven canonical decimal columns from `report_field_cpu` at f92b2b5b.
fn sample(line: &[u8]) -> Result<Sample> {
    ensure!(
        line.len() <= 240 && line.ends_with(b"\n"),
        "oversize or truncated fieldcpu record"
    );
    let line = std::str::from_utf8(&line[..line.len() - 1])
        .ok()
        .context("invalid fieldcpu record")?;
    let mut parts = line.split(' ');
    ensure!(parts.next() == Some("fieldcpu"), "invalid fieldcpu record");
    let mut values = [0i128; 11];
    for value in &mut values {
        let part = parts.next().context("invalid fieldcpu record")?;
        *value = part.parse().ok().context("invalid fieldcpu number")?;
        ensure!(value.to_string() == part, "invalid fieldcpu spelling");
    }
    ensure!(parts.next().is_none(), "invalid fieldcpu record");
    let [cpu, elapsed, _, _, other, ..] = values;
    // Column five is a difference of independently sampled clocks. It
    // can decrease and cannot identify helper threads.
    let clock = 1..=i128::from(i64::MAX);
    ensure!(
        clock.contains(&cpu) && clock.contains(&elapsed) && i64::try_from(other).is_ok(),
        "invalid fieldcpu clock"
    );
    let mut counters = [0; 8];
    for (dst, value) in counters
        .iter_mut()
        .zip(values[2..4].iter().chain(&values[5..]))
    {
        *dst = u64::try_from(*value)
            .ok()
            .context("invalid fieldcpu counter")?;
    }
    Ok(Sample {
        cpu: cpu as u64,
        elapsed: elapsed as u64,
        counters,
    })
}

pub fn measure(report: &Value, log: &[u8], align: &str, skip: u32, fields: u32) -> Result<Value> {
    let (_, window) = input::play_window(report, align, skip, fields)?;
    let mut count = 0usize;
    let mut previous = Sample::default();
    let mut baseline = (0, 0);
    let mut span = (0, 0);
    for line in log.split_inclusive(|b| *b == b'\n') {
        // Ignore even non-UTF8 diagnostics but never a malformed sample.
        if !line.windows(8).any(|tag| tag == b"fieldcpu") {
            continue;
        }
        let next = sample(line)?;
        ensure!(
            next.cpu > previous.cpu && next.elapsed > previous.elapsed,
            "fieldcpu clocks must advance"
        );
        ensure!(
            next.counters
                .iter()
                .zip(previous.counters)
                .all(|(&new, old)| new >= old),
            "fieldcpu counter went backwards"
        );
        count += 1;
        // Records are cumulative. After `start` requests the baseline is
        // just before the first field counted.
        if count == window.start {
            baseline = (next.cpu, next.elapsed);
        }
        if count == window.end {
            span = (next.cpu - baseline.0, next.elapsed - baseline.1);
        }
        previous = next;
    }
    ensure!(
        count == report["fields"].as_array().unwrap().len(),
        "need one fieldcpu record per request"
    );
    let (cpu, elapsed) = span;
    let divisor = u64::from(fields);
    Ok(json!({
        "format":"pinch64-route-thread","version":1,"skip":skip,"fields":fields,
        "thread_cpu_ns":cpu,"monotonic_ns":elapsed,"cpu_exceeds_monotonic":cpu>elapsed,
        "thread_cpu_ns_per_field":(cpu + divisor / 2) / divisor,
    }))
}
