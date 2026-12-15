// SPDX-License-Identifier: GPL-3.0-or-later

//! Opt-in native CPU measurement from one request boundary to the end.

use pinch64_core::{NativeCpu, NativeCpuStats};
use std::time::Instant;

#[derive(Clone, Copy, Debug)]
pub struct CpuInterval {
    pub(super) after_request: u32,
    stop: bool,
}

pub fn parse_cpu_interval(text: &str) -> Result<CpuInterval, String> {
    let invalid = || "expected demand:N or stop:N with a decimal request count".to_owned();
    let (mode, count) = text.split_once(':').ok_or_else(invalid)?;
    if !count.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid());
    }
    Ok(CpuInterval {
        after_request: count.parse().map_err(|_| invalid())?,
        stop: match mode {
            "demand" => false,
            "stop" => true,
            _ => return Err(invalid()),
        },
    })
}

impl CpuInterval {
    pub(super) fn begin(self, engine: &mut NativeCpu) -> (NativeCpuStats, Instant) {
        if self.stop {
            engine.stop_compiling();
        }
        (engine.stats(), Instant::now())
    }

    pub(super) fn report(
        self,
        start: Option<(NativeCpuStats, Instant)>,
        end: NativeCpuStats,
        problems: &mut Vec<String>,
    ) -> serde_json::Value {
        let policy = if self.stop { "stop" } else { "demand" };
        let after = self.after_request;
        let Some((before, time)) = start else {
            problems.push(format!(
                "--cpu-interval {policy}:{after}: run stopped before continuation"
            ));
            return serde_json::json!({
                "after_request": after, "policy": policy, "status": "not_reached",
            });
        };
        let elapsed_ns = time.elapsed().as_nanos();
        let attempts = end.compilation_attempts - before.compilation_attempts;
        if self.stop && attempts != 0 {
            problems.push(format!(
                "CPU compiler called {attempts} times after the requested stop"
            ));
        }
        serde_json::json!({
            "after_request": after,
            "policy": policy,
            "status": "measured",
            "elapsed_ns": elapsed_ns as u64,
            "compilation_attempts": attempts,
            "compiled_regions": end.compiled_regions - before.compiled_regions,
            "compiled_bytes": end.compiled_bytes - before.compiled_bytes,
            "compilation_ns": (end.compilation_ns - before.compilation_ns) as u64,
            "entries": end.entries - before.entries,
            "zero_retirement_entries": end.zero_retirement_entries - before.zero_retirement_entries,
            "native_retired": end.retired - before.retired,
            "reference_retired": end.reference_retired - before.reference_retired,
        })
    }
}
