// SPDX-License-Identifier: GPL-3.0-or-later

//! Per-field controller scripts for repeatable runs.
//!
//! The adapter samples input once per guest field, so a script is keyed by
//! field index: each line `FIELD BUTTONS X Y` holds that state from that field
//! on. `BUTTONS` is `0x`-prefixed hexadecimal; `X` and `Y` are signed stick
//! bytes. `#` starts a comment. Field indices must increase strictly.
//! Recording writes the same format, one line per change.

use pinch64_core::ControllerState;
use std::fmt::Write as _;

#[derive(Debug, PartialEq, Eq)]
pub struct Script {
    changes: Vec<(u64, ControllerState)>,
}

impl Script {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut changes: Vec<(u64, ControllerState)> = Vec::new();
        for (index, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let bad = || format!("line {}: expected `FIELD 0xBUTTONS X Y`: {raw}", index + 1);
            let fields: Vec<&str> = line.split_whitespace().collect();
            let [field, buttons, x, y] = fields[..] else {
                return Err(bad());
            };
            let field: u64 = field.parse().map_err(|_| bad())?;
            let buttons = buttons
                .strip_prefix("0x")
                .and_then(|hex| u16::from_str_radix(hex, 16).ok())
                .ok_or_else(bad)?;
            let state = ControllerState {
                buttons,
                x: x.parse().map_err(|_| bad())?,
                y: y.parse().map_err(|_| bad())?,
            };
            if changes.last().is_some_and(|(last, _)| *last >= field) {
                return Err(format!(
                    "line {}: field {field} does not increase",
                    index + 1
                ));
            }
            changes.push((field, state));
        }
        Ok(Self { changes })
    }

    /// The state held during `field`: the latest change at or before it, or
    /// nothing pressed before the first change.
    pub fn state_at(&self, field: u64) -> ControllerState {
        let held = self.changes.partition_point(|(start, _)| *start <= field);
        held.checked_sub(1)
            .map_or_else(ControllerState::default, |index| self.changes[index].1)
    }
}

/// Builds a script from the states actually used, one line per change.
#[derive(Default)]
pub struct Recorder {
    text: String,
    last: Option<ControllerState>,
}

impl Recorder {
    pub fn record(&mut self, field: u64, state: ControllerState) {
        if self.last != Some(state) {
            let ControllerState { buttons, x, y } = state;
            let _ = writeln!(self.text, "{field} 0x{buttons:04X} {x} {y}");
            self.last = Some(state);
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(buttons: u16, x: i8, y: i8) -> ControllerState {
        ControllerState { buttons, x, y }
    }

    #[test]
    fn states_hold_from_their_field_until_the_next_change() {
        let script =
            Script::parse("# fixture inputs\n0 0x8800 32 -16\n\n1 0x4021 0 127 # sample 2\n")
                .unwrap();
        assert_eq!(script.state_at(0), state(0x8800, 32, -16));
        assert_eq!(script.state_at(1), state(0x4021, 0, 127));
        assert_eq!(script.state_at(500), state(0x4021, 0, 127));
        let late = Script::parse("3 0x1000 0 0").unwrap();
        assert_eq!(late.state_at(2), ControllerState::default());
    }

    #[test]
    fn malformed_or_unordered_lines_are_rejected() {
        for text in [
            "0 8800 0 0",
            "0 0x8800 0",
            "0 0x8800 128 0",
            "-1 0x0 0 0",
            "2 0x0 0 0\n2 0x1 0 0",
        ] {
            assert!(Script::parse(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn a_recording_replays_the_same_states() {
        let used = [
            state(0, 0, 0),
            state(0, 0, 0),
            state(0x8800, 32, -16),
            state(0x4021, -128, 127),
            state(0x4021, -128, 127),
        ];
        let mut recorder = Recorder::default();
        for (field, input) in used.iter().enumerate() {
            recorder.record(field as u64, *input);
        }
        assert_eq!(recorder.text().lines().count(), 3);
        let script = Script::parse(recorder.text()).unwrap();
        for (field, input) in used.iter().enumerate() {
            assert_eq!(script.state_at(field as u64), *input);
        }
    }
}
