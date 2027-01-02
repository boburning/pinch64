// SPDX-License-Identifier: GPL-3.0-or-later

//! Per-field controller scripts for repeatable runs.
//!
//! The adapter samples input once per guest field, so a script is keyed by
//! field index: each line `FIELD BUTTONS X Y` holds that state from that field
//! on. `BUTTONS` is `0x`-prefixed hexadecimal; `X` and `Y` are signed stick
//! bytes. `#` starts a comment.
//!
//! Controller 1 starts connected with nothing pressed. `FIELD none` empties
//! it, and `FIELD BUTTONS X Y` connects it with that state. Controllers 2–4
//! start empty. `FIELD port P BUTTONS X Y` connects controller `P` (2 to 4)
//! with that state, and `FIELD port P none` empties it. Each controller's
//! fields increase strictly, and all change lines come in field order.
//! A run that replays a script takes all four controllers from it.
//!
//! Two optional lines, before the first change, say what the sequence applies
//! to, and a replay checks them: `program SHA256` names the loaded program, and
//! `start fresh`, `start state SHA256 FIELD` or
//! `start boot [expansion-pak] [buffered-eeprom] [console CHIP TV] [save SHA256] [clock HEX [ticks N]] [PAK] [port P PAK]...` the starting
//! point (a fresh direct load at field 0, a state file restored before field
//! `FIELD`, or a cartridge cold-booted at field 0). A boot with `expansion-pak`
//! uses 8 MiB of RDRAM. Omitting the marker means 4 MiB of RDRAM.
//! `buffered-eeprom` requires an explicitly selected buffered homebrew
//! board. Its absence in a boot declaration selects the timed model.
//! It starts with these save contents if named and with `PAK` in controller 1
//! if named. `clock HEX` gives a cartridge clock's three blocks at boot as 48
//! lowercase hexadecimal digits, in the layout of a
//! [cartridge clock file](crate::cartridge_clock): a recording of a cartridge
//! with a clock names it, and a replay boots with that state instead of
//! correcting the clock for the time now. A restart can carry part of a
//! second. Only then does `ticks N` follow the blocks, naming the guest
//! ticks already counted toward the next second.
//! The `port` parts name accessories for controllers 2–4 in
//! increasing port order. Each unnamed controller has no accessory.
//! `PAK` is `pak SHA256` for a Controller Pak with these contents,
//! `rumble` for a Rumble Pak, or `transfer SHA256 [gbsave SHA256]` for a
//! Transfer Pak holding the Game Boy ROM of the first SHA-256 and, if named,
//! the Game Boy save file of the second. A saved timer at restart adds
//! `gbclock N` (guest ticks into the second, use the latched footer too).
//! `volatile` marks retained unbacked RAM. An empty Pak is `transfer none`.
//! Direct-load and cartridge
//! starts never match, so neither mode replays the other's recordings.
//! An optional last line `end FIELD` says that the sequence covers only the
//! fields before `FIELD`; a replay stops there instead of holding the last
//! state into fields that were never recorded. Recording writes the identity
//! lines, one line per change, and the end.

use pinch64_core::{CartridgeClock, ConsoleChoices, ControllerState, EepromMode};
use std::fmt::Write as _;

/// Where a sequence starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Start {
    /// A fresh direct load, at field 0.
    Fresh,
    /// The state file with this SHA-256, restored before this field.
    State { sha256: String, field: u64 },
    /// A cartridge cold-booted at field 0, with the selected RDRAM size, the
    /// save file of this SHA-256 or without one, this accessory in controller 1
    /// or none, and these in controllers 2–4.
    Boot {
        expansion_pak: bool,
        eeprom_mode: EepromMode,
        console: ConsoleChoices,
        save: Option<String>,
        /// The complete cartridge clock at boot, including any partial second.
        clock: Option<Box<CartridgeClock>>,
        pak: Option<Pak>,
        ports: [Option<Pak>; 3],
    },
}

/// The accessory in a controller at a cartridge boot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pak {
    /// A Controller Pak with contents of this SHA-256.
    Controller(String),
    /// A Rumble Pak, which holds no data.
    Rumble,
    /// A Transfer Pak with the Game Boy ROM of SHA-256 `rom` and the save
    /// file of SHA-256 `save`, or a new save.
    Transfer {
        rom: String,
        save: Option<String>,
    },
    /// A reset retains either an MBC3 timer (including zero ticks and
    /// the footer's latched registers) or non-battery RAM.
    TransferRestart {
        rom: Box<str>,
        save: Box<str>,
        ticks: Option<u32>,
    },
    EmptyTransfer,
}

impl Start {
    /// Accessory at boot, indexed from zero.
    pub fn accessory(&self, port: usize) -> Option<&Pak> {
        let Self::Boot { pak, ports, .. } = self else {
            return None;
        };
        if port == 0 {
            pak.as_ref()
        } else {
            ports.get(port - 1)?.as_ref()
        }
    }

    /// The first field the sequence covers.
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
            Self::Boot {
                expansion_pak,
                eeprom_mode,
                console,
                save,
                clock,
                pak,
                ports,
            } => {
                write!(f, "start boot")?;
                if *expansion_pak {
                    write!(f, " expansion-pak")?;
                }
                if *eeprom_mode == EepromMode::Buffered {
                    write!(f, " buffered-eeprom")?;
                }
                if *console != ConsoleChoices::default() {
                    write!(
                        f,
                        " console {} {}",
                        console.save.as_str(),
                        console.tv.as_str()
                    )?;
                }
                if let Some(sha256) = save {
                    write!(f, " save {sha256}")?;
                }
                if let Some(clock) = clock {
                    write!(f, " clock ")?;
                    for byte in [clock.control, clock.block1, clock.time].as_flattened() {
                        write!(f, "{byte:02x}")?;
                    }
                    if clock.subsecond_ticks != 0 {
                        write!(f, " ticks {}", clock.subsecond_ticks)?;
                    }
                }
                let write_pak = |f: &mut std::fmt::Formatter<'_>, pak: &Pak| match pak {
                    Pak::Controller(sha256) => write!(f, " pak {sha256}"),
                    Pak::Rumble => write!(f, " rumble"),
                    Pak::EmptyTransfer => write!(f, " transfer none"),
                    Pak::TransferRestart { rom, save, ticks } => {
                        write!(f, " transfer {rom} gbsave {save}")?;
                        match ticks {
                            Some(ticks) => write!(f, " gbclock {ticks}"),
                            None => write!(f, " volatile"),
                        }
                    }
                    Pak::Transfer { rom, save } => {
                        write!(f, " transfer {rom}")?;
                        match save {
                            Some(save) => write!(f, " gbsave {save}"),
                            None => Ok(()),
                        }
                    }
                };
                if let Some(first) = pak {
                    write_pak(f, first)?;
                }
                for (index, other) in ports.iter().enumerate() {
                    if let Some(other) = other {
                        write!(f, " port {}", index + 2)?;
                        write_pak(f, other)?;
                    }
                }
                Ok(())
            }
        }
    }
}

/// A parsed controller script: optional identity lines, per-field changes for
/// controllers 1–4, and an optional end.
#[derive(Debug, PartialEq, Eq)]
pub struct Script {
    program: Option<String>,
    start: Option<Start>,
    /// Each controller's changes, to a connected state or to empty.
    ports: [Vec<(u64, Option<ControllerState>)>; 4],
    end: Option<u64>,
}

/// One script line's controller state: `0xBUTTONS X Y`.
fn controller(buttons: &str, x: &str, y: &str) -> Option<ControllerState> {
    Some(ControllerState {
        buttons: buttons
            .strip_prefix("0x")
            .and_then(|hex| u16::from_str_radix(hex, 16).ok())?,
        x: x.parse().ok()?,
        y: y.parse().ok()?,
    })
}

/// The entry of `changes` in force during `field`, if any.
fn held<T: Copy>(changes: &[(u64, T)], field: u64) -> Option<T> {
    let count = changes.partition_point(|(start, _)| *start <= field);
    count.checked_sub(1).map(|index| changes[index].1)
}

/// Lowercase hexadecimal of exactly `digits` digits.
fn hex(text: &str, digits: usize) -> Option<String> {
    (text.len() == digits
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    .then(|| text.to_owned())
}

fn sha256(text: &str) -> Option<String> {
    hex(text, 64)
}

/// Decode the three blocks. Older recordings always start on a whole second.
fn parse_clock(text: &str) -> Option<CartridgeClock> {
    let digits = hex(text, 48)?;
    let mut blocks = [[0; 8]; 3];
    for (byte, pair) in blocks
        .as_flattened_mut()
        .iter_mut()
        .zip(digits.as_bytes().chunks(2))
    {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    let [control, block1, time] = blocks;
    Some(CartridgeClock {
        control,
        block1,
        time,
        subsecond_ticks: 0,
    })
}

fn parse_ticks(count: &str, line: usize) -> Result<u64, String> {
    use pinch64_core::GUEST_TICKS_PER_SECOND;
    count.parse::<u64>().ok()
        .filter(|ticks| (1..GUEST_TICKS_PER_SECOND).contains(ticks) && ticks.to_string() == count)
        .ok_or_else(|| format!("line {line}: clock ticks must be a positive decimal integer below {GUEST_TICKS_PER_SECOND} without leading zeros"))
}

impl Start {
    /// Only the three whole-second blocks, as used by the original room
    /// handshake. A movie start must keep the complete clock instead.
    pub fn clock_blocks(clock: &CartridgeClock) -> Box<CartridgeClock> {
        Box::new(CartridgeClock {
            subsecond_ticks: 0,
            ..*clock
        })
    }

    /// For a boot with a clock, take the clock that `recorded` (a script's
    /// start) names instead, and return it for the session to boot with.
    /// A replay thereby starts from the recorded state rather than one
    /// corrected for the time now. Otherwise changes nothing.
    pub fn adopt_recorded_clock(&mut self, recorded: Option<&Start>) -> Option<CartridgeClock> {
        let Self::Boot {
            clock: Some(own), ..
        } = self
        else {
            return None;
        };
        let clock = recorded?.boot_clock()?;
        **own = clock;
        Some(clock)
    }

    /// The recorded clock, if this boot names one.
    pub fn boot_clock(&self) -> Option<CartridgeClock> {
        match self {
            Self::Boot { clock, .. } => clock.as_deref().copied(),
            _ => None,
        }
    }
}

impl Script {
    /// Parse a script, or return an error that names the offending line.
    pub fn parse(text: &str) -> Result<Self, String> {
        let (mut program, mut start) = (None, None);
        let mut ports: [Vec<(u64, Option<ControllerState>)>; 4] = Default::default();
        // The latest change line's field, on any controller.
        let mut latest: Option<u64> = None;
        let mut end = None;
        for (index, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if end.is_some() {
                return Err(format!("line {}: nothing may follow `end`", index + 1));
            }
            // Even a boot with four clocked Transfer Paks fits in 43
            // words. Keep one extra to reject any trailing tokens.
            let fields: Vec<&str> = line.split_whitespace().take(44).collect();
            if let ["end", field] = fields[..] {
                let field: u64 = field
                    .parse()
                    .map_err(|_| format!("line {}: malformed end line: {raw}", index + 1))?;
                if latest.is_some_and(|last| last >= field) {
                    return Err(format!("line {}: the end precedes a change", index + 1));
                }
                end = Some(field);
                continue;
            }
            if matches!(fields.first(), Some(&("program" | "start"))) {
                let bad = || format!("line {}: malformed identity line: {raw}", index + 1);
                if latest.is_some() {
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
                        let (expansion_pak, rest) = match rest {
                            ["expansion-pak", rest @ ..] => (true, rest),
                            _ => (false, rest),
                        };
                        let (eeprom_mode, rest) = match rest {
                            ["buffered-eeprom", rest @ ..] => (EepromMode::Buffered, rest),
                            _ => (EepromMode::Timed, rest),
                        };
                        let (console, rest) = match rest {
                            ["console", save, tv, rest @ ..] => (
                                ConsoleChoices {
                                    save: save.parse().map_err(|_| bad())?,
                                    tv: tv.parse().map_err(|_| bad())?,
                                },
                                rest,
                            ),
                            _ => (ConsoleChoices::default(), rest),
                        };
                        let (save, rest) = match rest {
                            ["save", id, rest @ ..] => (Some(sha256(id).ok_or_else(bad)?), rest),
                            _ => (None, rest),
                        };
                        let (clock, rest) = match rest {
                            ["clock", blocks, rest @ ..] => {
                                let mut clock = parse_clock(blocks).ok_or_else(bad)?;
                                let rest = if let ["ticks", count, tail @ ..] = rest {
                                    clock.subsecond_ticks = parse_ticks(count, index + 1)?;
                                    tail
                                } else {
                                    rest
                                };
                                (Some(Box::new(clock)), rest)
                            }
                            _ => (None, rest),
                        };
                        // A leading accessory, if any, and how many words it used.
                        let accessory = |rest: &[&str]| -> Result<(Option<Pak>, usize), String> {
                            Ok(match rest {
                                ["pak", id, ..] => {
                                    (Some(Pak::Controller(sha256(id).ok_or_else(bad)?)), 2)
                                }
                                ["rumble", ..] => (Some(Pak::Rumble), 1),
                                ["transfer", "none", ..] => (Some(Pak::EmptyTransfer), 2),
                                ["transfer", rom, "gbsave", save, "gbclock", count, ..] => (
                                    Some(Pak::TransferRestart {
                                        rom: sha256(rom).ok_or_else(bad)?.into(),
                                        save: sha256(save).ok_or_else(bad)?.into(),
                                        ticks: Some(if *count == "0" {
                                            0
                                        } else {
                                            parse_ticks(count, index + 1)?
                                                .try_into()
                                                .map_err(|_| bad())?
                                        }),
                                    }),
                                    6,
                                ),
                                ["transfer", rom, "gbsave", save, "volatile", ..] => (
                                    Some(Pak::TransferRestart {
                                        rom: sha256(rom).ok_or_else(bad)?.into(),
                                        save: sha256(save).ok_or_else(bad)?.into(),
                                        ticks: None,
                                    }),
                                    5,
                                ),
                                ["transfer", rom, "gbsave", save, ..] => (
                                    Some(Pak::Transfer {
                                        rom: sha256(rom).ok_or_else(bad)?,
                                        save: Some(sha256(save).ok_or_else(bad)?),
                                    }),
                                    4,
                                ),
                                ["transfer", rom, ..] => (
                                    Some(Pak::Transfer {
                                        rom: sha256(rom).ok_or_else(bad)?,
                                        save: None,
                                    }),
                                    2,
                                ),
                                _ => (None, 0),
                            })
                        };
                        let (pak, used) = accessory(rest)?;
                        let mut rest = &rest[used..];
                        let mut ports: [Option<Pak>; 3] = Default::default();
                        // The next port a `port` part may name.
                        let mut next = 2;
                        while let ["port", port, tail @ ..] = rest {
                            let port = match *port {
                                "2" => 2,
                                "3" => 3,
                                "4" => 4,
                                _ => return Err(bad()),
                            };
                            if port < next {
                                return Err(bad());
                            }
                            let (other, used) = accessory(tail)?;
                            ports[port - 2] = Some(other.ok_or_else(bad)?);
                            next = port + 1;
                            rest = &tail[used..];
                        }
                        if !rest.is_empty() {
                            return Err(bad());
                        }
                        start = Some(Start::Boot {
                            expansion_pak,
                            eeprom_mode,
                            console,
                            save,
                            clock,
                            pak,
                            ports,
                        });
                    }
                    _ => return Err(bad()),
                }
                continue;
            }
            let bad = || {
                format!(
                    "line {}: expected `FIELD 0xBUTTONS X Y`, `FIELD none`, `FIELD port P 0xBUTTONS X Y` or `FIELD port P none`: {raw}",
                    index + 1
                )
            };
            let Some(field) = fields.first().and_then(|field| field.parse::<u64>().ok()) else {
                return Err(bad());
            };
            if latest.is_some_and(|last| last > field) {
                return Err(format!(
                    "line {}: field {field} comes before an earlier line's field",
                    index + 1
                ));
            }
            let (port, input) = match &fields[1..] {
                ["port", port, rest @ ..] => {
                    let port = match *port {
                        "2" => 1,
                        "3" => 2,
                        "4" => 3,
                        _ => return Err(bad()),
                    };
                    (port, rest)
                }
                input => (0, input),
            };
            let state = match input {
                ["none"] => None,
                [buttons, x, y] => Some(controller(buttons, x, y).ok_or_else(bad)?),
                _ => return Err(bad()),
            };
            if ports[port].last().is_some_and(|(last, _)| *last >= field) {
                return Err(format!(
                    "line {}: field {field} does not increase",
                    index + 1
                ));
            }
            ports[port].push((field, state));
            latest = Some(field);
        }
        if let (Some(end), Some(start)) = (end, &start)
            && end < start.field()
        {
            return Err(format!("the end {end} precedes the start `{start}`"));
        }
        Ok(Self {
            program,
            start,
            ports,
            end,
        })
    }

    pub(crate) fn has_input_before(&self, first: u64) -> bool {
        self.ports
            .iter()
            .any(|port| port.first().is_some_and(|(at, _)| *at < first))
    }

    /// The program the script names, if it has a `program` line.
    pub fn program(&self) -> Option<&str> {
        self.program.as_deref()
    }

    /// The start the script declares, if it has a `start` line.
    pub fn start(&self) -> Option<&Start> {
        self.start.as_ref()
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

    /// Whether any line is for controllers 2–4.
    pub fn has_ports(&self) -> bool {
        self.ports[1..].iter().any(|changes| !changes.is_empty())
    }

    /// A script naming a port owns its input, including explicit disconnection.
    pub fn names_port(&self, port: usize) -> bool {
        !self.ports[port].is_empty()
    }

    /// Whether any line disconnects controller 1.
    pub fn disconnects_primary(&self) -> bool {
        self.ports[0].iter().any(|(_, state)| state.is_none())
    }

    /// Controllers 1–4 during `field`, holding the latest change for each.
    /// Before their first change, controller 1 is neutral and 2–4 are empty.
    pub fn ports_at(&self, field: u64) -> [Option<ControllerState>; 4] {
        std::array::from_fn(|port| {
            held(&self.ports[port], field)
                .unwrap_or_else(|| (port == 0).then(ControllerState::default))
        })
    }
}

/// Builds a script from the states actually used: the identity lines, then
/// one line per change.
pub struct Recorder {
    text: String,
    /// The last recorded state per port, including explicit absence.
    last: [Option<Option<ControllerState>>; 4],
}

impl Recorder {
    /// Start a recording with the identity lines for `program` and `start`.
    pub fn new(program: &str, start: &Start) -> Self {
        Self {
            text: format!("program {program}\n{start}\n"),
            // Always write controller 1 on the first field. Controllers 2–4
            // are already empty until explicitly connected.
            last: [None, Some(None), Some(None), Some(None)],
        }
    }

    /// Record the field's controllers in port order.
    pub fn record(&mut self, field: u64, ports: [Option<ControllerState>; 4]) {
        for (index, (last, now)) in self.last.iter_mut().zip(ports).enumerate() {
            if *last == Some(now) {
                continue;
            }
            let _ = write!(self.text, "{field}");
            if index != 0 {
                let _ = write!(self.text, " port {}", index + 1);
            }
            let _ = match now {
                Some(ControllerState { buttons, x, y }) => {
                    writeln!(self.text, " 0x{buttons:04X} {x} {y}")
                }
                None => writeln!(self.text, " none"),
            };
            *last = Some(now);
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
        assert_eq!(script.ports_at(0)[0], Some(state(0x8800, 32, -16)));
        assert_eq!(script.ports_at(1)[0], Some(state(0x4021, 0, 127)));
        assert_eq!(script.ports_at(500)[0], Some(state(0x4021, 0, 127)));
        let late = Script::parse("3 0x1000 0 0").unwrap();
        assert_eq!(late.ports_at(2)[0], Some(ControllerState::default()));
    }

    #[test]
    fn controller_1_can_disconnect_and_reconnect() {
        let script = Script::parse("2 none # unplugged\n5 0x0000 0 0\n").unwrap();
        let neutral = [Some(ControllerState::default()), None, None, None];
        assert_eq!(script.ports_at(1), neutral);
        assert_eq!(script.ports_at(2), [None; 4]);
        assert_eq!(script.ports_at(4), [None; 4]);
        assert_eq!(script.ports_at(5), neutral);
        assert!(script.disconnects_primary());
        assert!(!script.has_ports());
    }

    #[test]
    fn malformed_or_unordered_lines_are_rejected() {
        for text in [
            "0 8800 0 0",
            "0 0x8800 0",
            "0 0x8800 128 0",
            "-1 0x0 0 0",
            "2 0x0 0 0\n2 0x1 0 0",
            "0 none 0",
            "0 none 0 0",
            "0 NONE",
            "2 none\n2 none",
            "2 none\n2 0x0 0 0",
            "2 0x0 0 0\n2 none",
            "3 none\n2 port 4 none",
            "3 port 2 none\n2 none",
            "2 none\nend 2",
            "0 none\nstart boot",
            "0 port 1 0x0 0 0",
            "0 port 1 none",
            "0 port 5 0x0 0 0",
            "0 port 2",
            "0 port 2 none 0",
            "0 port 2 0x0 0",
            "0 port 2 0x0 128 0",
            "0 port two none",
            "2 port 2 none\n2 port 2 0x0 0 0",
            "3 port 2 none\n2 0x0 0 0",
            "3 0x0 0 0\n2 port 4 none",
            "2 port 3 none\nend 2",
            "0 port 2 none\nstart fresh",
        ] {
            assert!(Script::parse(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn controllers_2_to_4_start_empty_and_follow_their_own_lines() {
        let script = Script::parse(
            "0 0x8000 0 0\n2 port 3 0x0010 5 -5\n2 port 2 0x0001 0 0\n4 0x0 0 0\n6 port 3 none\n",
        )
        .unwrap();
        let primary = Some(state(0x8000, 0, 0));
        let neutral = Some(ControllerState::default());
        let second = Some(state(0x0001, 0, 0));
        let third = Some(state(0x0010, 5, -5));
        assert_eq!(script.ports_at(0), [primary, None, None, None]);
        assert_eq!(script.ports_at(1), [primary, None, None, None]);
        assert_eq!(script.ports_at(2), [primary, second, third, None]);
        assert_eq!(script.ports_at(5), [neutral, second, third, None]);
        assert_eq!(script.ports_at(6), [neutral, second, None, None]);
        assert!(script.has_ports());
        assert!(!script.disconnects_primary());
        let alone = Script::parse("").unwrap();
        assert_eq!(alone.ports_at(9), [neutral, None, None, None]);
        assert!(!alone.has_ports());
        assert!(!alone.disconnects_primary());
    }

    #[test]
    fn a_recording_of_four_controllers_replays_them() {
        let pad = |buttons| Some(state(buttons, 1, -1));
        let neutral = Some(ControllerState::default());
        let active = Some(state(0x0010, 3, 4));
        let used = [
            [neutral, None, None, None],
            [neutral, pad(0x8000), None, None],
            [active, pad(0x8000), None, pad(0x1000)],
            [active, None, pad(0x0001), pad(0x1000)],
            [active, None, pad(0x0001), pad(0x1000)],
        ];
        let program = "ab".repeat(32);
        let mut recorder = Recorder::new(&program, &Start::Fresh);
        for (field, ports) in used.into_iter().enumerate() {
            recorder.record(field as u64, ports);
        }
        let text = recorder.finish(used.len() as u64);
        let expected = format!(
            "program {program}\nstart fresh\n0 0x0000 0 0\n1 port 2 0x8000 1 -1\n\
             2 0x0010 3 4\n2 port 4 0x1000 1 -1\n3 port 2 none\n3 port 3 0x0001 1 -1\nend 5\n"
        );
        assert_eq!(text, expected);
        let script = Script::parse(&text).unwrap();
        for (field, ports) in used.into_iter().enumerate() {
            assert_eq!(script.ports_at(field as u64), ports);
        }
    }

    #[test]
    fn a_recording_preserves_a_missing_primary_and_neutral_reconnect() {
        let neutral = Some(ControllerState::default());
        let second = Some(state(0x8000, 1, -1));
        let fourth = Some(state(0x1000, 0, 0));
        let used = [
            [None, second, None, None],
            [None, second, None, None],
            [neutral, None, None, fourth],
            [None, None, None, fourth],
            [neutral, None, None, None],
        ];
        let program = "ab".repeat(32);
        let start = Start::Boot {
            expansion_pak: false,
            console: Default::default(),
            eeprom_mode: EepromMode::Timed,
            save: None,
            clock: None,
            pak: None,
            ports: Default::default(),
        };
        let mut recorder = Recorder::new(&program, &start);
        for (field, ports) in used.into_iter().enumerate() {
            recorder.record(field as u64, ports);
        }
        let text = recorder.finish(used.len() as u64);
        assert_eq!(
            text,
            format!(
                "program {program}\nstart boot\n0 none\n0 port 2 0x8000 1 -1\n\
                 2 0x0000 0 0\n2 port 2 none\n2 port 4 0x1000 0 0\n3 none\n\
                 4 0x0000 0 0\n4 port 4 none\nend 5\n"
            )
        );
        let script = Script::parse(&text).unwrap();
        for (field, ports) in used.into_iter().enumerate() {
            assert_eq!(script.ports_at(field as u64), ports);
        }
        assert!(script.disconnects_primary());
        assert!(script.has_ports());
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
            recorder.record(field as u64, [Some(*input), None, None, None]);
        }
        let text = recorder.finish(used.len() as u64);
        // Identity, three changes, and the end.
        assert_eq!(text.lines().count(), 2 + 3 + 1);
        let script = Script::parse(&text).unwrap();
        for (field, input) in used.iter().enumerate() {
            assert_eq!(script.ports_at(field as u64)[0], Some(*input));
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
            expansion_pak: false,
            console: Default::default(),
            eeprom_mode: EepromMode::Timed,
            save: Some(state.clone()),
            clock: None,
            pak: None,
            ports: Default::default(),
        };
        let blank = Start::Boot {
            expansion_pak: false,
            console: Default::default(),
            eeprom_mode: EepromMode::Timed,
            save: None,
            clock: None,
            pak: None,
            ports: Default::default(),
        };
        assert_eq!((save.field(), blank.field()), (0, 0));
        assert_eq!(saved.check(&program, &save), Ok(()));
        for other in [
            Start::Fresh,
            blank.clone(),
            Start::Boot {
                expansion_pak: false,
                console: Default::default(),
                eeprom_mode: EepromMode::Timed,
                save: Some("00".repeat(32)),
                clock: None,
                pak: None,
                ports: Default::default(),
            },
            Start::Boot {
                expansion_pak: false,
                console: Default::default(),
                eeprom_mode: EepromMode::Timed,
                save: Some(state.clone()),
                clock: None,
                pak: Some(Pak::Controller(state.clone())),
                ports: Default::default(),
            },
            Start::Boot {
                expansion_pak: false,
                console: Default::default(),
                eeprom_mode: EepromMode::Timed,
                save: Some(state.clone()),
                clock: None,
                pak: Some(Pak::Rumble),
                ports: Default::default(),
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
        let transfer = Pak::Transfer {
            rom: program.clone(),
            save: None,
        };
        let saved_transfer = Pak::Transfer {
            rom: program.clone(),
            save: Some(state.clone()),
        };
        for (save, pak) in [
            (None, Some(&controller)),
            (Some(&state), Some(&Pak::Controller(program.clone()))),
            (None, Some(&Pak::Rumble)),
            (Some(&state), Some(&Pak::Rumble)),
            (None, Some(&transfer)),
            (Some(&state), Some(&saved_transfer)),
        ] {
            let start = Start::Boot {
                expansion_pak: false,
                console: Default::default(),
                eeprom_mode: EepromMode::Timed,
                save: save.cloned(),
                clock: None,
                pak: pak.cloned(),
                ports: Default::default(),
            };
            let script = Script::parse(&format!("{start}\n")).unwrap();
            assert_eq!(script.check(&program, &start), Ok(()));
        }
        assert_eq!(
            Start::Boot {
                expansion_pak: false,
                console: Default::default(),
                eeprom_mode: EepromMode::Timed,
                save: Some(state.clone()),
                clock: None,
                pak: Some(Pak::Rumble),
                ports: Default::default(),
            }
            .to_string(),
            format!("start boot save {state} rumble")
        );
        // A Rumble Pak and a Controller Pak never stand for each other.
        let rumble = Script::parse("start boot rumble\n0 0x0 0 0\n").unwrap();
        assert!(rumble.check(&program, &blank).is_err());
        let with_pak = Start::Boot {
            expansion_pak: false,
            console: Default::default(),
            eeprom_mode: EepromMode::Timed,
            save: None,
            clock: None,
            pak: Some(controller.clone()),
            ports: Default::default(),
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

    #[test]
    fn a_boot_names_its_cartridge_clock_and_a_replay_reads_it_back() {
        let clock = pinch64_core::CartridgeClock {
            control: [0x03, 0x00, 1, 2, 3, 4, 5, 6],
            block1: [0xa0, 0xb1, 0xc2, 0xd3, 0xe4, 0xf5, 0x06, 0x17],
            time: [0x05, 0x04, 0x95, 0x13, 0x00, 0x12, 0x26, 0x01],
            subsecond_ticks: 0,
        };
        let part = concat!("0300010203040506", "a0b1c2d3e4f50617", "0504951300122601");
        let start = Start::Boot {
            expansion_pak: false,
            console: Default::default(),
            eeprom_mode: EepromMode::Timed,
            save: Some("ab".repeat(32)),
            clock: Some(Box::new(clock)),
            pak: Some(Pak::Rumble),
            ports: Default::default(),
        };
        let text = start.to_string();
        assert_eq!(
            text,
            format!("start boot save {} clock {part} rumble", "ab".repeat(32))
        );
        let script = Script::parse(&format!("{text}\n0 0x0000 0 0\n")).unwrap();
        assert_eq!(script.start(), Some(&start));
        assert_eq!(start.boot_clock(), Some(clock));
        assert_eq!(Start::Fresh.boot_clock(), None);
        // A run with a clock takes the recorded one; a run without keeps
        // its start, which then fails the check.
        let with_clock = |clock| Start::Boot {
            expansion_pak: false,
            console: Default::default(),
            eeprom_mode: EepromMode::Timed,
            save: Some("ab".repeat(32)),
            clock,
            pak: Some(Pak::Rumble),
            ports: Default::default(),
        };
        let mut run = with_clock(Some(Box::default()));
        assert_eq!(run.adopt_recorded_clock(Some(&start)), Some(clock));
        assert_eq!(run, start);
        let partial = pinch64_core::CartridgeClock {
            subsecond_ticks: 42,
            ..clock
        };
        assert_eq!(with_clock(Some(Start::clock_blocks(&partial))), start);
        assert_ne!(with_clock(Some(Box::new(partial))), start);
        let mut clockless = with_clock(None);
        assert_eq!(clockless.adopt_recorded_clock(Some(&start)), None);
        assert!(script.check(&"00".repeat(32), &clockless).is_err());
        assert_eq!(run.adopt_recorded_clock(None), None);
        // Other lengths and uppercase digits are refused.
        for bad in [&part[1..], &part.to_uppercase()] {
            assert!(Script::parse(&format!("start boot clock {bad}\n")).is_err());
        }
    }

    #[test]
    fn only_a_clock_can_name_a_partial_second() {
        let clock = format!("start boot clock {}", "00".repeat(24));
        let read = |part: &str| Script::parse(&format!("{clock} {part} rumble\n"));
        for count in ["0", "01", "+1", "-1", "93750000", "18446744073709551616"] {
            let error = read(&format!("ticks {count}")).unwrap_err();
            assert!(error.contains("clock ticks"), "{error}");
        }
        assert!(read("ticks 1 ticks 2").is_err());
        assert!(read("ticks").is_err());
        assert!(Script::parse("start boot ticks 1").is_err());
        let script = read("ticks 1").unwrap();
        let start = script.start().unwrap();
        assert_eq!(start.boot_clock().unwrap().subsecond_ticks, 1);
        assert_eq!(start.to_string(), format!("{clock} ticks 1 rumble"));
        assert_ne!(start, read("").unwrap().start().unwrap());
    }

    #[test]
    fn a_boot_recording_preserves_its_expansion_pak_setting() {
        let (program, save, controller, rom, gbsave) = (
            "ab".repeat(32),
            "cd".repeat(32),
            "ef".repeat(32),
            "12".repeat(32),
            "34".repeat(32),
        );
        let boot = |expansion_pak| Start::Boot {
            expansion_pak,
            console: Default::default(),
            eeprom_mode: EepromMode::Timed,
            save: Some(save.clone()),
            clock: None,
            pak: Some(Pak::Controller(controller.clone())),
            ports: [
                Some(Pak::Transfer {
                    rom: rom.clone(),
                    save: Some(gbsave.clone()),
                }),
                None,
                Some(Pak::Rumble),
            ],
        };
        for (expansion_pak, marker) in [(false, ""), (true, " expansion-pak")] {
            let start = boot(expansion_pak);
            let other = boot(!expansion_pak);
            let text = Recorder::new(&program, &start).finish(0);
            assert_eq!(
                text,
                format!(
                    "program {program}\nstart boot{marker} save {save} pak {controller} \
                     port 2 transfer {rom} gbsave {gbsave} port 4 rumble\nend 0\n"
                )
            );
            let script = Script::parse(&text).unwrap();
            assert_eq!(script.start(), Some(&start));
            assert_eq!(script.check(&program, &start), Ok(()));
            assert_eq!(
                script.check(&program, &other),
                Err(format!(
                    "the input script declares `{start}`, but this run is `{other}`"
                ))
            );
        }
        assert_eq!(
            Script::parse("start boot expansion-pak").unwrap().start(),
            Some(&Start::Boot {
                expansion_pak: true,
                console: Default::default(),
                eeprom_mode: EepromMode::Timed,
                save: None,
                clock: None,
                pak: None,
                ports: Default::default(),
            })
        );
    }

    #[test]
    fn script_binds_both_console_choices_and_preserves_old_boot_lines() {
        let text = "start boot expansion-pak console eeprom16k mpal rumble";
        let script = Script::parse(text).unwrap();
        let boot = script.start().unwrap();
        assert_eq!(boot.to_string(), text);
        for other in [
            "start boot expansion-pak rumble",
            "start boot expansion-pak console eeprom16k pal rumble",
            "start boot expansion-pak console eeprom4k mpal rumble",
        ] {
            let different = Script::parse(other).unwrap();
            assert!(different.check(&"00".repeat(32), boot).is_err());
        }
        for invalid in [
            "start boot console unknown pal",
            "start boot console auto",
            "start boot console auto xyz",
            "start boot console sram pal console sram ntsc",
        ] {
            assert!(Script::parse(invalid).is_err());
        }
    }

    #[test]
    fn a_buffered_recording_requires_the_same_eeprom_mode_and_seed() {
        let program = "a3".repeat(32);
        let seed = "41".repeat(32);
        let start = |eeprom_mode| Start::Boot {
            expansion_pak: true,
            eeprom_mode,
            console: Default::default(),
            save: Some(seed.clone()),
            clock: None,
            pak: None,
            ports: Default::default(),
        };
        let buffered = start(EepromMode::Buffered);
        let timed = start(EepromMode::Timed);
        let text = Recorder::new(&program, &buffered).finish(2);
        assert_eq!(
            text,
            format!(
                "program {program}\nstart boot expansion-pak buffered-eeprom save {seed}\nend 2\n"
            )
        );
        let script = Script::parse(&text).unwrap();
        assert_eq!(script.start(), Some(&buffered));
        assert!(script.check(&program, &timed).is_err());
        let other_save = Script::parse(&text.replace(&seed, &"e7".repeat(32))).unwrap();
        assert!(other_save.check(&program, &buffered).is_err());
        let original = Script::parse(&text.replace(" buffered-eeprom", "")).unwrap();
        assert!(original.check(&program, &buffered).is_err());
        assert!(Script::parse("start boot buffered-eeprom buffered-eeprom").is_err());
        assert!(Script::parse("start boot buffered-eeprom expansion-pak").is_err());
    }

    #[test]
    fn an_expansion_pak_marker_can_only_appear_once_immediately_after_boot() {
        let hash = "ab".repeat(32);
        for text in [
            "start boot expansion-pak expansion-pak",
            &format!("start boot save {hash} expansion-pak"),
            "start boot rumble expansion-pak",
            "start boot port 2 expansion-pak",
            "start boot port 2 rumble expansion-pak",
            "start fresh expansion-pak",
            &format!("start state {hash} 0 expansion-pak"),
        ] {
            assert!(Script::parse(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn transfer_restart_ticks_belong_to_one_saved_cartridge() {
        let hash = "ab".repeat(32);
        let boot = format!("start boot transfer none port 4 transfer {hash} gbsave {hash}");
        for suffix in ["volatile", "gbclock 0", "gbclock 93749999"] {
            let text = format!("{boot} {suffix}");
            assert_eq!(
                Script::parse(&text).unwrap().start().unwrap().to_string(),
                text
            );
        }
        for bad in [
            "gbclock 93750000",
            "gbclock 01",
            "gbclock -1",
            "gbclock 1 gbclock 2",
            "volatile gbclock 0",
        ] {
            assert!(Script::parse(&format!("{boot} {bad}")).is_err());
        }
        assert!(Script::parse("start boot transfer none gbclock 1").is_err());
        assert!(Script::parse(&format!("start boot transfer {hash} gbclock 1")).is_err());
    }

    #[test]
    fn a_boot_start_names_transfer_paks_by_rom_and_game_boy_save() {
        let (a, b) = ("ab".repeat(32), "cd".repeat(32));
        let start = Start::Boot {
            expansion_pak: false,
            console: Default::default(),
            eeprom_mode: EepromMode::Timed,
            save: None,
            clock: None,
            pak: Some(Pak::Transfer {
                rom: a.clone(),
                save: Some(b.clone()),
            }),
            ports: [
                None,
                Some(Pak::Transfer {
                    rom: b.clone(),
                    save: None,
                }),
                Some(Pak::Rumble),
            ],
        };
        let text = format!("start boot transfer {a} gbsave {b} port 3 transfer {b} port 4 rumble");
        assert_eq!(start.to_string(), text);
        let script = Script::parse(&format!("{text}\n0 0x0 0 0\n")).unwrap();
        assert_eq!(script.check(&a, &start), Ok(()));
        // Another ROM, another or no Game Boy save, or a Controller Pak with
        // the ROM's digest never stands for it.
        for pak in [
            Pak::Transfer {
                rom: b.clone(),
                save: Some(b.clone()),
            },
            Pak::Transfer {
                rom: a.clone(),
                save: None,
            },
            Pak::Transfer {
                rom: a.clone(),
                save: Some(a.clone()),
            },
            Pak::Controller(a.clone()),
        ] {
            let Start::Boot { save, ports, .. } = start.clone() else {
                unreachable!()
            };
            let other = Start::Boot {
                expansion_pak: false,
                console: Default::default(),
                eeprom_mode: EepromMode::Timed,
                save,
                clock: None,
                pak: Some(pak),
                ports,
            };
            assert!(script.check(&a, &other).is_err(), "{other}");
        }
        for text in [
            "start boot transfer".to_owned(),
            "start boot transfer x".to_owned(),
            format!("start boot transfer {a} gbsave"),
            format!("start boot transfer {a} gbsave x"),
            format!("start boot gbsave {a}"),
            format!("start boot transfer {a} save {b}"),
            format!("start boot port 2 transfer {a} gbsave {b} gbsave {b}"),
        ] {
            assert!(Script::parse(&text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn a_boot_start_names_the_paks_of_controllers_2_to_4() {
        let (a, b) = ("ab".repeat(32), "cd".repeat(32));
        let start = Start::Boot {
            expansion_pak: false,
            console: Default::default(),
            eeprom_mode: EepromMode::Timed,
            save: None,
            clock: None,
            pak: Some(Pak::Rumble),
            ports: [Some(Pak::Controller(a.clone())), None, Some(Pak::Rumble)],
        };
        let text = format!("start boot rumble port 2 pak {a} port 4 rumble");
        assert_eq!(start.to_string(), text);
        let script = Script::parse(&format!("{text}\n0 0x0 0 0\n")).unwrap();
        assert_eq!(script.check(&a, &start), Ok(()));
        // Each port's accessory must match: none, another kind, other
        // contents, or another port.
        for ports in [
            [None, None, None],
            [Some(Pak::Rumble), None, Some(Pak::Rumble)],
            [Some(Pak::Controller(b.clone())), None, Some(Pak::Rumble)],
            [None, Some(Pak::Controller(a.clone())), Some(Pak::Rumble)],
        ] {
            let other = Start::Boot {
                expansion_pak: false,
                console: Default::default(),
                eeprom_mode: EepromMode::Timed,
                save: None,
                clock: None,
                pak: Some(Pak::Rumble),
                ports,
            };
            assert!(script.check(&a, &other).is_err(), "{other}");
        }
        // Controller 1's part is optional before the ports.
        let only = Start::Boot {
            expansion_pak: false,
            console: Default::default(),
            eeprom_mode: EepromMode::Timed,
            save: Some(b.clone()),
            clock: None,
            pak: None,
            ports: [None, Some(Pak::Rumble), None],
        };
        assert_eq!(
            only.to_string(),
            format!("start boot save {b} port 3 rumble")
        );
        let script = Script::parse(&format!("{only}\n")).unwrap();
        assert_eq!(script.check(&a, &only), Ok(()));
        for text in [
            "start boot port 1 rumble",
            "start boot port 5 rumble",
            "start boot port 3 rumble port 2 rumble",
            "start boot port 2 rumble port 2 rumble",
            "start boot port 2",
            "start boot port x rumble",
            "start boot port +2 rumble",
            "start boot port 02 rumble",
            "start boot port 2 pak abc",
            &format!("start boot port 2 rumble pak {a}"),
            &format!("start boot port 2 rumble save {a}"),
            "start boot port 2 rumble 0",
        ] {
            assert!(Script::parse(text).is_err(), "{text:?}");
        }
    }
}
