// SPDX-License-Identifier: GPL-3.0-or-later

//! Per-field controller scripts for repeatable runs.
//!
//! The adapter samples input once per guest field, so a script is keyed by
//! field index: each line `FIELD BUTTONS X Y` holds that state from that field
//! on. `BUTTONS` is `0x`-prefixed hexadecimal; `X` and `Y` are signed stick
//! bytes. `#` starts a comment. Field indices must increase strictly.
//!
//! Two optional lines, before the first change, say what the sequence applies
//! to, and a replay checks them: `program SHA256` names the loaded program, and
//! `start fresh`, `start state SHA256 FIELD` or
//! `start boot [save SHA256] [pak SHA256 | rumble]` the starting point (a fresh
//! direct load at field 0, a state file restored before field `FIELD`, or a
//! cartridge cold-booted at field 0 with these save contents, if named, and in
//! controller 1 a Controller Pak with these contents, a Rumble Pak, or no
//! accessory). Direct-load and cartridge
//! starts never match, so neither mode replays the other's recordings.
//! An optional last line `end FIELD` says that the sequence covers only the
//! fields before `FIELD`; a replay stops there instead of holding the last
//! state into fields that were never recorded. Recording writes the identity
//! lines, one line per change, and the end.

use pinch64_core::ControllerState;
use std::fmt::Write as _;

/// Where a sequence starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Start {
    /// A fresh direct load, at field 0.
    Fresh,
    /// The state file with this SHA-256, restored before this field.
    State { sha256: String, field: u64 },
    /// A cartridge cold-booted at field 0, with the save file of this SHA-256
    /// or without one, and this accessory in controller 1 or none.
    Boot {
        save: Option<String>,
        pak: Option<Pak>,
    },
}

/// The accessory in controller 1 at a cartridge boot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pak {
    /// A Controller Pak with contents of this SHA-256.
    Controller(String),
    /// A Rumble Pak, which holds no data.
    Rumble,
}

impl Start {
    pub fn field(&self) -> u64 {
        match self {
            Self::Fresh | Self::Boot { .. } => 0,
            Self::State { field, .. } => *field,
        }
    }
}

impl std::fmt::Display for Start {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Fresh => write!(f, "start fresh"),
            Self::State { sha256, field } => write!(f, "start state {sha256} {field}"),
            Self::Boot { save, pak } => {
                write!(f, "start boot")?;
                if let Some(sha256) = save {
                    write!(f, " save {sha256}")?;
                }
                match pak {
                    Some(Pak::Controller(sha256)) => write!(f, " pak {sha256}"),
                    Some(Pak::Rumble) => write!(f, " rumble"),
                    None => Ok(()),
                }
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Script {
    program: Option<String>,
    start: Option<Start>,
    changes: Vec<(u64, ControllerState)>,
    end: Option<u64>,
}

fn sha256(text: &str) -> Option<String> {
    (text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    .then(|| text.to_owned())
}

impl Script {
    pub fn parse(text: &str) -> Result<Self, String> {
        let (mut program, mut start) = (None, None);
        let mut changes: Vec<(u64, ControllerState)> = Vec::new();
        let mut end = None;
        for (index, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if end.is_some() {
                return Err(format!("line {}: nothing may follow `end`", index + 1));
            }
            let fields: Vec<&str> = line.split_whitespace().collect();
            if let ["end", field] = fields[..] {
                let field: u64 = field
                    .parse()
                    .map_err(|_| format!("line {}: malformed end line: {raw}", index + 1))?;
                if changes.last().is_some_and(|(last, _)| *last >= field) {
                    return Err(format!("line {}: the end precedes a change", index + 1));
                }
                end = Some(field);
                continue;
            }
            if matches!(fields.first(), Some(&("program" | "start"))) {
                let bad = || format!("line {}: malformed identity line: {raw}", index + 1);
                if !changes.is_empty() {
                    return Err(format!("line {}: identity lines come first", index + 1));
                }
                match fields[..] {
                    ["program", id] if program.is_none() => {
                        program = Some(sha256(id).ok_or_else(bad)?);
                    }
                    ["start", "fresh"] if start.is_none() => start = Some(Start::Fresh),
                    ["start", "state", id, field] if start.is_none() => {
                        start = Some(Start::State {
                            sha256: sha256(id).ok_or_else(bad)?,
                            field: field.parse().map_err(|_| bad())?,
                        });
                    }
                    ["start", "boot", ref rest @ ..] if start.is_none() => {
                        let (save, rest) = match rest {
                            ["save", id, rest @ ..] => (Some(sha256(id).ok_or_else(bad)?), rest),
                            _ => (None, rest),
                        };
                        let pak = match rest {
                            [] => None,
                            ["pak", id] => Some(Pak::Controller(sha256(id).ok_or_else(bad)?)),
                            ["rumble"] => Some(Pak::Rumble),
                            _ => return Err(bad()),
                        };
                        start = Some(Start::Boot { save, pak });
                    }
                    _ => return Err(bad()),
                }
                continue;
            }
            let bad = || format!("line {}: expected `FIELD 0xBUTTONS X Y`: {raw}", index + 1);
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
        if let (Some(end), Some(start)) = (end, &start)
            && end < start.field()
        {
            return Err(format!("the end {end} precedes the start `{start}`"));
        }
        Ok(Self {
            program,
            start,
            changes,
            end,
        })
    }

    /// The first field the sequence does not cover, if it says.
    pub fn end(&self) -> Option<u64> {
        self.end
    }

    /// Refuse to replay a sequence declared for another program or start.
    pub fn check(&self, program: &str, start: &Start) -> Result<(), String> {
        if let Some(id) = self.program.as_deref()
            && id != program
        {
            return Err(format!(
                "the input script is for program {id}, not the loaded {program}"
            ));
        }
        match &self.start {
            Some(declared) if declared != start => Err(format!(
                "the input script declares `{declared}`, but this run is `{start}`"
            )),
            _ => Ok(()),
        }
    }

    /// The state held during `field`: the latest change at or before it, or
    /// nothing pressed before the first change.
    pub fn state_at(&self, field: u64) -> ControllerState {
        let held = self.changes.partition_point(|(start, _)| *start <= field);
        held.checked_sub(1)
            .map_or_else(ControllerState::default, |index| self.changes[index].1)
    }
}

/// Builds a script from the states actually used: the identity lines, then
/// one line per change.
pub struct Recorder {
    text: String,
    last: Option<ControllerState>,
}

impl Recorder {
    pub fn new(program: &str, start: &Start) -> Self {
        Self {
            text: format!("program {program}\n{start}\n"),
            last: None,
        }
    }

    pub fn record(&mut self, field: u64, state: ControllerState) {
        if self.last != Some(state) {
            let ControllerState { buttons, x, y } = state;
            let _ = writeln!(self.text, "{field} 0x{buttons:04X} {x} {y}");
            self.last = Some(state);
        }
    }

    /// The script, covering the fields before `end`.
    pub fn finish(mut self, end: u64) -> String {
        let _ = writeln!(self.text, "end {end}");
        self.text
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
        let program = "ab".repeat(32);
        let mut recorder = Recorder::new(&program, &Start::Fresh);
        for (field, input) in used.iter().enumerate() {
            recorder.record(field as u64, *input);
        }
        let text = recorder.finish(used.len() as u64);
        // Identity, three changes, and the end.
        assert_eq!(text.lines().count(), 2 + 3 + 1);
        let script = Script::parse(&text).unwrap();
        for (field, input) in used.iter().enumerate() {
            assert_eq!(script.state_at(field as u64), *input);
        }
        assert_eq!(script.end(), Some(5));
        assert_eq!(script.check(&program, &Start::Fresh), Ok(()));
    }

    #[test]
    fn a_sequence_replays_only_for_its_program_and_start() {
        let (program, state) = ("ab".repeat(32), "cd".repeat(32));
        let start = Start::State {
            sha256: state.clone(),
            field: 3,
        };
        let script = Script::parse(&format!(
            "program {program}\nstart state {state} 3\n3 0x0 0 0\n"
        ))
        .unwrap();
        assert_eq!(script.check(&program, &start), Ok(()));
        assert!(script.check(&"00".repeat(32), &start).is_err());
        assert!(script.check(&program, &Start::Fresh).is_err());
        let later = Start::State {
            sha256: state.clone(),
            field: 4,
        };
        assert!(script.check(&program, &later).is_err());
        let saved = Script::parse(&format!("start boot save {state}\n0 0x0 0 0\n")).unwrap();
        let save = Start::Boot {
            save: Some(state.clone()),
            pak: None,
        };
        let blank = Start::Boot {
            save: None,
            pak: None,
        };
        assert_eq!((save.field(), blank.field()), (0, 0));
        assert_eq!(saved.check(&program, &save), Ok(()));
        for other in [
            Start::Fresh,
            blank.clone(),
            Start::Boot {
                save: Some("00".repeat(32)),
                pak: None,
            },
            Start::Boot {
                save: Some(state.clone()),
                pak: Some(Pak::Controller(state.clone())),
            },
            Start::Boot {
                save: Some(state.clone()),
                pak: Some(Pak::Rumble),
            },
        ] {
            assert!(saved.check(&program, &other).is_err(), "{other}");
        }
        // A cartridge boot and a direct load never stand for each other.
        let booted = Script::parse("start boot\n0 0x0 0 0\n").unwrap();
        assert_eq!(booted.check(&program, &blank), Ok(()));
        assert!(booted.check(&program, &Start::Fresh).is_err());
        let fresh = Script::parse("start fresh\n0 0x0 0 0\n").unwrap();
        assert!(fresh.check(&program, &blank).is_err());
        // Each named part round-trips, in its fixed order.
        let controller = Pak::Controller(state.clone());
        for (save, pak) in [
            (None, Some(&controller)),
            (Some(&state), Some(&Pak::Controller(program.clone()))),
            (None, Some(&Pak::Rumble)),
            (Some(&state), Some(&Pak::Rumble)),
        ] {
            let start = Start::Boot {
                save: save.cloned(),
                pak: pak.cloned(),
            };
            let script = Script::parse(&format!("{start}\n")).unwrap();
            assert_eq!(script.check(&program, &start), Ok(()));
        }
        assert_eq!(
            Start::Boot {
                save: Some(state.clone()),
                pak: Some(Pak::Rumble),
            }
            .to_string(),
            format!("start boot save {state} rumble")
        );
        // A Rumble Pak and a Controller Pak never stand for each other.
        let rumble = Script::parse("start boot rumble\n0 0x0 0 0\n").unwrap();
        assert!(rumble.check(&program, &blank).is_err());
        let with_pak = Start::Boot {
            save: None,
            pak: Some(controller.clone()),
        };
        assert!(rumble.check(&program, &with_pak).is_err());
        // A recording stopped before its first field covers nothing.
        let empty = Script::parse(&format!("start state {} 3\nend 3", "cd".repeat(32))).unwrap();
        assert_eq!(empty.end(), Some(3));
        // Without identity lines, a hand-written sequence is not checked.
        assert_eq!(
            Script::parse("0 0x0 0 0")
                .unwrap()
                .check(&program, &Start::Fresh),
            Ok(())
        );
        for text in [
            "program abc",
            "start later",
            "start boot abc",
            "start boot save abc",
            "start boot pak abc",
            &format!("start boot pak {program} save {program}"),
            &format!("start boot save {program} save {program}"),
            &format!("start boot pak {program} pak {program}"),
            &format!("start boot pak {program} 0"),
            "start boot rumble rumble",
            &format!("start boot rumble pak {program}"),
            &format!("start boot pak {program} rumble"),
            &format!("start boot rumble save {program}"),
            "start boot rumble 0",
            &format!("start save {program}"),
            &format!("start boot save {program} 0"),
            "start fresh\nstart fresh",
            "0 0x0 0 0\nstart fresh",
            &format!("start state {program} x"),
            "end x",
            "end 2\n3 0x0 0 0",
            "end 2\nend 3",
            "2 0x0 0 0\nend 2",
            &format!("start state {state} 3\nend 2", state = "cd".repeat(32)),
        ] {
            assert!(Script::parse(text).is_err(), "{text:?}");
        }
    }
}
