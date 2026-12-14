// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::IsViewerOutput;

/// The report retains every captured byte, even across gaps in guest output.
#[derive(Default)]
pub(super) struct Transcript {
    pub(super) bytes: Vec<u8>,
    pub(super) dropped: u64,
    contiguous_start: usize,
}

impl Transcript {
    /// Return whether the new bytes complete the requested marker.
    pub(super) fn append(&mut self, drained: IsViewerOutput, marker: Option<&str>) -> bool {
        let previous = self.bytes.len();
        self.bytes.extend_from_slice(&drained.bytes);
        let found = marker.is_some_and(|text| {
            // Only a suffix of the previous uninterrupted output can contribute.
            let start = previous
                .saturating_sub(text.len().saturating_sub(1))
                .max(self.contiguous_start);
            text.is_empty()
                || self.bytes[start..]
                    .windows(text.len())
                    .any(|w| w == text.as_bytes())
        });
        // The board keeps the prefix and drops the tail. A marker can end
        // in this drain, but nothing in it can join the next drain.
        if drained.dropped != 0 {
            self.contiguous_start = self.bytes.len();
            self.dropped += drained.dropped;
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(bytes: &[u8], dropped: u64) -> IsViewerOutput {
        IsViewerOutput {
            bytes: bytes.to_vec(),
            dropped,
        }
    }

    #[test]
    fn a_gap_breaks_overlap_until_fresh_output_can_complete_the_marker() {
        let mut output = Transcript::default();
        let marker = Some("abc");
        assert!(!output.append(chunk(b"a", 3), marker));
        assert!(!output.append(chunk(b"", 0), marker));
        assert!(!output.append(chunk(b"b", 0), marker));
        assert!(!output.append(chunk(b"ca", 0), marker));
        assert!(!output.append(chunk(b"b", 0), marker));
        assert!(output.append(chunk(b"c", 5), marker));
        assert_eq!(output.bytes, b"abcabc");
        assert_eq!(output.dropped, 8);
    }
}
