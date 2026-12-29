//! Check a run against a recorded replay trace, one request at a time.

use super::timing::Timing;
use pinch64_core::Engine;
use std::path::Path;

/// The columns of a [`pinch64_host::trace_line`], after the request number.
const COLUMNS: [&str; 3] = ["state", "video", "audio"];
/// A trace line is at most about 230 bytes.
const LINE_LIMIT: u64 = 256;
/// The optional header covers the chosen profile, boot and at most one switch.
const TIMING_LIMIT: u64 = 1024;

/// The first request whose trace line or timing differs from the recording.
struct Divergence {
    request: u32,
    columns: Vec<&'static str>,
    expected: String,
    actual: String,
}

/// A recorded trace with exactly one line per requested field.
pub(super) struct Verifier {
    /// The option that supplied the trace, for messages.
    flag: &'static str,
    lines: Vec<String>,
    pub(super) recorded_timing: Option<Timing>,
    matched: u32,
    divergence: Option<Divergence>,
}

impl Verifier {
    /// Read and check the whole trace before boot. It must name requests
    /// `0..fields` in order, so that a complete match covers the whole run.
    pub(super) fn read(path: &Path, fields: u32, engine: Engine) -> Result<Self, String> {
        let limit = u64::from(fields) * LINE_LIMIT;
        let bytes = crate::case::read_bounded(path, limit + TIMING_LIMIT, "--verify-trace")
            .map_err(|error| error.to_string())?;
        let text = String::from_utf8(bytes)
            .map_err(|_| "--verify-trace: the trace is not UTF-8 text".to_owned())?;
        let (recorded_timing, rows) = match text.split_once('\n') {
            Some((header, rows)) if header.trim_start().starts_with('{') => {
                if header.len() as u64 + 1 > TIMING_LIMIT {
                    return Err("--verify-trace: timing record exceeds its size limit".into());
                }
                (Some(Timing::from_trace(header, engine, fields)?), rows)
            }
            _ => (None, text.as_str()),
        };
        if rows.len() as u64 > limit {
            return Err(format!(
                "--verify-trace: rows exceed the {limit}-byte limit"
            ));
        }
        let lines: Vec<String> = rows.lines().map(str::to_owned).collect();
        if lines.len() != fields as usize {
            return Err(format!(
                "--verify-trace: the trace has {} rows, but --fields asks for {fields}",
                lines.len()
            ));
        }
        let first_line = if recorded_timing.is_some() { 2 } else { 1 };
        for (index, line) in lines.iter().enumerate() {
            pinch64_host::check_trace_line(index as u64, line).map_err(|problem| {
                format!("--verify-trace: line {}: {problem}", index + first_line)
            })?;
        }
        Ok(Self {
            recorded_timing,
            ..Self::new("--verify-trace", lines)
        })
    }

    /// Check against these rows, already checked to be requests `0..` in
    /// the trace format.
    pub(super) fn new(flag: &'static str, lines: Vec<String>) -> Self {
        Self {
            flag,
            lines,
            recorded_timing: None,
            matched: 0,
            divergence: None,
        }
    }

    /// Stop at the first difference in a row or its timing. Later
    /// requests would continue from a different state or clock.
    pub(super) fn check(&mut self, request: u32, actual: &str, running: &Timing) -> bool {
        let expected = &self.lines[request as usize];
        let timing_differs = self
            .recorded_timing
            .as_ref()
            .is_some_and(|recorded| !recorded.matches_through(request, running));
        if expected == actual && !timing_differs {
            self.matched += 1;
            return false;
        }
        let columns = expected
            .split(' ')
            .zip(actual.split(' '))
            .skip(1)
            .zip(COLUMNS)
            .filter_map(|((want, got), column)| (want != got).then_some(column))
            .chain(timing_differs.then_some("timing"))
            .collect();
        self.divergence = Some(Divergence {
            request,
            columns,
            expected: expected.clone(),
            actual: actual.to_owned(),
        });
        true
    }

    pub(super) fn result(&self) -> &'static str {
        if self.divergence.is_some() {
            "diverged"
        } else if self.matched as usize == self.lines.len() {
            "complete"
        } else {
            "stopped"
        }
    }

    /// Why the run fails, if it does not match the whole trace.
    pub(super) fn problem(&self) -> Option<String> {
        match self.result() {
            "complete" => None,
            "diverged" => {
                let divergence = self.divergence.as_ref().expect("diverged");
                Some(format!(
                    "{}: request {} differs in {}",
                    self.flag,
                    divergence.request,
                    divergence.columns.join(", ")
                ))
            }
            _ => Some(format!(
                "{}: the run stopped after {} of {} requests",
                self.flag,
                self.matched,
                self.lines.len()
            )),
        }
    }

    pub(super) fn text(&self) -> String {
        let mut text = format!(
            "Verify {} {} of {} requests matched",
            self.result(),
            self.matched,
            self.lines.len()
        );
        if let Some(divergence) = &self.divergence {
            text += &format!(
                "\nVerify request {} differs in {}\nVerify expected {}\nVerify actual {}",
                divergence.request,
                divergence.columns.join(" "),
                divergence.expected,
                divergence.actual
            );
        }
        text
    }

    pub(super) fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "result": self.result(),
            "requests": self.lines.len(),
            "matched": self.matched,
            "divergence": self.divergence.as_ref().map(|divergence| serde_json::json!({
                "request": divergence.request,
                "columns": divergence.columns,
                "expected": divergence.expected,
                "actual": divergence.actual,
            })),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIGEST: &str = "87dbc3d1060a5c16d8dfaf64ff2043d93ecdc05b828d05b96052b4cf96daad99";

    #[test]
    fn divergence_names_the_first_request_and_its_columns() {
        let other = DIGEST.replace('8', "9");
        let mut verifier = Verifier::new(
            "--verify-trace",
            vec![
                format!("0 {DIGEST} - -"),
                format!("1 {DIGEST} 2x2:{DIGEST} -"),
            ],
        );
        let timing = Timing::new(Engine::Exact);
        assert!(!verifier.check(0, &format!("0 {DIGEST} - -"), &timing));
        assert!(verifier.check(1, &format!("1 {other} 2x2:{DIGEST} 4:{DIGEST}"), &timing));
        let json = verifier.json();
        assert_eq!(json["result"], "diverged");
        assert_eq!(json["matched"], 1);
        assert_eq!(json["divergence"]["request"], 1);
        assert_eq!(
            json["divergence"]["columns"],
            serde_json::json!(["state", "audio"])
        );
    }
}
