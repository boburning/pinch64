// SPDX-License-Identifier: GPL-3.0-or-later

//! A small request-boundary witness for a scripted cartridge run.

use super::{CartridgeSession, PhysicalAddress, hex32, lower_hex, parse_memory_range};

/// Bound the optional comparison and report payload, not guest memory. Larger
/// ranges already have the final-only `--memory` digest observation.
const MAX_MARKER_BYTES: usize = 64;

#[derive(Clone, Debug)]
pub struct MemoryObjective {
    physical: u32,
    expected: Vec<u8>,
}

/// Parse `PHYSICAL:HEX`, where HEX is 1–64 literal bytes in memory order.
pub fn parse_memory_objective(text: &str) -> Result<MemoryObjective, String> {
    let (physical, expected) = text
        .split_once(':')
        .ok_or_else(|| String::from("expected PHYSICAL:HEX"))?;
    if expected.is_empty()
        || expected.len() > 2 * MAX_MARKER_BYTES
        || !expected.len().is_multiple_of(2)
        || !expected.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(format!(
            "expected 1 to {MAX_MARKER_BYTES} bytes as pairs of hexadecimal digits, without 0x"
        ));
    }
    let range = parse_memory_range(&format!("{physical}:{}", expected.len() / 2))?;
    let expected = expected
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            u8::from_str_radix(std::str::from_utf8(pair).expect("ASCII hex"), 16)
                .expect("validated byte")
        })
        .collect();
    Ok(MemoryObjective {
        physical: range.physical,
        expected,
    })
}

pub struct MemorySample {
    actual: Option<Vec<u8>>,
    matched: bool,
    halted: bool,
    after_request: u32,
    ticks: u64,
}

impl MemoryObjective {
    pub fn sample(
        &self,
        session: &CartridgeSession,
        after_request: u32,
        halted: bool,
    ) -> MemorySample {
        let actual = session
            .machine()
            .observe_bytes(PhysicalAddress(self.physical), self.expected.len());
        MemorySample {
            matched: actual == Some(self.expected.as_slice()),
            actual: actual.map(<[u8]>::to_vec),
            halted,
            after_request,
            ticks: session.machine().observe_cpu().time.ticks(),
        }
    }

    pub fn json(&self, sample: &MemorySample, budget: u32) -> serde_json::Value {
        serde_json::json!({
            "physical": hex32(self.physical),
            "expected": lower_hex(&self.expected),
            "actual": sample.actual.as_deref().map(lower_hex),
            "matched": sample.matched,
            "status": sample.status(budget),
            "after_request": sample.after_request,
            "ticks": sample.ticks,
        })
    }
}

impl MemorySample {
    pub fn finished(&self) -> bool {
        self.halted || self.matched || self.actual.is_none()
    }

    /// A failed checkpoint can stop between samples with budget left.
    /// A halt takes priority even if the marker was also present.
    pub fn status(&self, budget: u32) -> &'static str {
        if self.halted {
            "halted"
        } else if self.actual.is_none() {
            "unobservable"
        } else if self.matched {
            "matched"
        } else if self.after_request < budget {
            "interrupted"
        } else {
            "budget_exhausted"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interruption_keeps_the_last_observation_with_budget_left() {
        let objective = parse_memory_objective("0x400:ff").unwrap();
        let sample = MemorySample {
            actual: Some(vec![0xab]),
            matched: false,
            halted: false,
            after_request: 1,
            ticks: 123,
        };
        let report = objective.json(&sample, 2);
        assert_eq!(report["status"], "interrupted");
        assert_eq!(report["actual"], "ab");
        assert_eq!(report["after_request"], 1);
        assert_eq!(sample.status(1), "budget_exhausted");
    }
}
