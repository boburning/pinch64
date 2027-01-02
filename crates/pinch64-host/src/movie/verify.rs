// SPDX-License-Identifier: GPL-3.0-or-later

//! Compare the canonical state, fresh video and guest PCM in request order.
const COLUMNS: [&str; 3] = ["state", "video", "audio"];

/// The first request whose trace line or timing differs from the recording.
pub struct Divergence {
    pub request: u32,
    pub columns: Vec<&'static str>,
    pub expected: String,
    pub actual: String,
}

/// Rows validated at load time by Movie or the standalone trace reader.
pub struct TraceVerifier {
    lines: Vec<String>,
    matched: u32,
    divergence: Option<Divergence>,
}

impl TraceVerifier {
    pub fn new(lines: Vec<String>) -> Self {
        Self {
            lines,
            matched: 0,
            divergence: None,
        }
    }

    pub fn requests(&self) -> usize {
        self.lines.len()
    }
    pub fn matched(&self) -> u32 {
        self.matched
    }
    pub fn divergence(&self) -> Option<&Divergence> {
        self.divergence.as_ref()
    }

    /// Check the next row. Stop on the first difference, including any
    /// separate timing record supplied by the standalone trace reader.
    pub fn check(&mut self, actual: &str, timing_differs: bool) -> bool {
        self.check_request(
            self.matched,
            actual,
            if timing_differs { &["timing"] } else { &[] },
        )
    }

    /// Check one absolute request, including separately recorded outcomes.
    pub fn check_request(
        &mut self,
        request: u32,
        actual: &str,
        differences: &[&'static str],
    ) -> bool {
        if self.divergence.is_some() {
            return true;
        }
        let expected = &self.lines[self.matched as usize];
        if expected == actual && differences.is_empty() {
            self.matched += 1;
            return false;
        }
        let columns = expected
            .split(' ')
            .zip(actual.split(' '))
            .skip(1)
            .zip(COLUMNS)
            .filter_map(|((want, got), column)| (want != got).then_some(column))
            .chain(differences.iter().copied())
            .collect();
        self.divergence = Some(Divergence {
            request,
            columns,
            expected: expected.clone(),
            actual: actual.to_owned(),
        });
        true
    }

    pub fn complete(&self) -> bool {
        self.matched as usize == self.lines.len() && self.divergence.is_none()
    }

    pub fn result(&self) -> &'static str {
        if self.divergence.is_some() {
            "diverged"
        } else if self.complete() {
            "complete"
        } else {
            "stopped"
        }
    }
}
