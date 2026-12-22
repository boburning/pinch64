// SPDX-License-Identifier: GPL-3.0-or-later

//! Player cheats: a documented subset of GameShark (Action Replay) codes for
//! the Nintendo 64, applied between field requests.
//!
//! A cheat file holds one code per line, `XXXXXXXX YYYY` in hexadecimal
//! (either case), and `#` starts a comment. Codes apply in file order each
//! time [`Cheats::apply`] runs, except boot-time `F0`/`F1` stores, which
//! [`Cheats::apply_boot`] makes once per boot before the others. Players call it through
//! `CartridgeSession::apply_cheats` before every request, which applies
//! codes only while the game has the VI enabled. That rule is a deterministic
//! host choice that reads guest state alone; the device runs its list from
//! the game's interrupt handling once the game is running. Supported types,
//! with `AAAAAA` a physical RDRAM address:
//!
//! | Code | Effect |
//! | --- | --- |
//! | `80AAAAAA 00VV` | Store byte `VV` cached: to a data-cache line that holds the address, otherwise RDRAM |
//! | `81AAAAAA VVVV` | Store halfword `VVVV` at an even address, cached |
//! | `A0AAAAAA 00VV` | Store byte `VV` uncached: RDRAM only |
//! | `A1AAAAAA VVVV` | Store halfword `VVVV` uncached |
//! | `D0AAAAAA 00VV` | Apply the next code only if the byte equals `VV` |
//! | `D1AAAAAA VVVV` | ... only if the halfword equals `VVVV` |
//! | `D2AAAAAA 00VV` | ... only if the byte differs from `VV` |
//! | `D3AAAAAA VVVV` | ... only if the halfword differs from `VVVV` |
//! | `5000NNSS IIII` | Apply the next store `NN` times, adding `SS` to its address and `IIII` to its value each time |
//! | `88AAAAAA 00VV` | Store byte `VV` cached while the GameShark button is held |
//! | `89AAAAAA VVVV` | Store halfword `VVVV` cached while the button is held |
//! | `A8AAAAAA 00VV` | Store byte `VV` uncached while the button is held |
//! | `A9AAAAAA VVVV` | Store halfword `VVVV` uncached while the button is held |
//! | `F0AAAAAA 00VV` | Store byte `VV` cached, once per boot ([`Cheats::apply_boot`]) |
//! | `F1AAAAAA VVVV` | Store halfword `VVVV` cached, once per boot |
//!
//! A conditional or repeater must be followed by a store that is not a
//! boot-time code. Comparisons read what the program would load (see
//! [`Machine::load_for_host`]). Other code types, such as boot-time
//! `2A`/`2C`, `D8`–`DB` and
//! `DE`/`EE`/`FF` device settings, are refused with a reason, as is any
//! address outside installed RDRAM, so a file applies whole or not at all.
//! Disabling a code does not undo earlier stores.
//!
//! Codes are written for one game revision: the same address holds other
//! data in another. Before its codes, a file can name the cartridges it is
//! for, one per line, by header game code and version byte (`cartridge NSME
//! 00`) or by the SHA-256 of the whole image (`cartridge sha256 HEX`). With
//! any such line, [`Cheats::check_cartridge`] accepts only a cartridge that
//! one of them names. These lines are not part of [`Cheats::lines`] or
//! [`Cheats::sha256`]: snapshots and movies bind the cartridge themselves.
//!
//! The device's code formats are documented by its manuals and community
//! code lists. mupen64plus-core's `cheat.c` (GPL-2.0-or-later) and ares
//! (ISC) were read as references; this interpreter is written separately.

use pinch64_core::{CartridgeImage, HostAccessError, Machine, PhysicalAddress};
use sha2::{Digest, Sha256};

/// One store a code makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Store {
    address: u32,
    value: u16,
    halfword: bool,
    cached: bool,
    /// Made only while the GameShark button is held (`88`/`89`/`A8`/`A9`).
    button: bool,
}

impl Store {
    fn bytes(&self, value: u16) -> ([u8; 2], usize) {
        if self.halfword {
            (value.to_be_bytes(), 2)
        } else {
            ([value as u8, 0], 1)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Code {
    Store(Store),
    /// A store made once per boot ([`Cheats::apply_boot`]).
    Boot(Store),
    If {
        address: u32,
        value: u16,
        halfword: bool,
        equal: bool,
        then: Store,
    },
    Repeat {
        count: u8,
        step: u8,
        increment: u16,
        store: Store,
    },
}

/// A checked cheat file, ready to apply to a machine with at least the
/// RDRAM it was checked against.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cheats {
    codes: Vec<Code>,
    /// Each checked line as `XXXXXXXX YYYY` in uppercase, in order.
    lines: Vec<String>,
    /// The cartridges the file's `cartridge` lines name; empty for any.
    cartridges: Vec<Revision>,
}

/// A cartridge that a `cartridge` line names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Revision {
    /// The header's game code (`0x3B..0x3F`) and version byte (`0x3F`).
    Header { game_code: [u8; 4], version: u8 },
    /// The SHA-256 of the whole image in canonical byte order.
    Image([u8; 32]),
}

impl Revision {
    fn parse(text: &str) -> Option<Self> {
        let words: Vec<&str> = text.split_whitespace().collect();
        let hex = |word: &str| {
            word.bytes()
                .all(|b| b.is_ascii_hexdigit())
                .then(|| u8::from_str_radix(word, 16).ok())
                .flatten()
        };
        match words[..] {
            ["sha256", digest] if digest.len() == 64 => {
                let mut bytes = [0; 32];
                for (byte, pair) in bytes.iter_mut().zip(digest.as_bytes().chunks(2)) {
                    *byte = hex(std::str::from_utf8(pair).ok()?)?;
                }
                Some(Self::Image(bytes))
            }
            [game_code, version] if version.len() == 2 => Some(Self::Header {
                game_code: game_code
                    .as_bytes()
                    .try_into()
                    .ok()
                    .filter(|code: &[u8; 4]| code.iter().all(u8::is_ascii_alphanumeric))?,
                version: hex(version)?,
            }),
            _ => None,
        }
    }

    fn of(image: &CartridgeImage) -> [Self; 2] {
        let header = image.header();
        [
            Self::Header {
                game_code: header.game_code,
                version: header.version,
            },
            Self::Image(image.sha256()),
        ]
    }
}

impl std::fmt::Display for Revision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Header { game_code, version } => {
                write!(f, "{} {version:02X}", String::from_utf8_lossy(game_code))
            }
            Self::Image(digest) => {
                f.write_str("sha256 ")?;
                digest.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
            }
        }
    }
}

/// Lines and the code each holds, before checking how codes combine.
enum Line {
    Store(Store),
    Boot(Store),
    If {
        address: u32,
        value: u16,
        halfword: bool,
        equal: bool,
    },
    Repeat {
        count: u8,
        step: u8,
        increment: u16,
    },
}

fn parse_line(code: &str, rdram_bytes: usize) -> Result<Line, String> {
    let words: Vec<&str> = code.split_whitespace().collect();
    let [first, second] = words[..] else {
        return Err("expected `XXXXXXXX YYYY`".to_owned());
    };
    let hex = |word: &str, digits: usize| {
        (word.len() == digits && word.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| u32::from_str_radix(word, 16).expect("checked digits"))
            .ok_or_else(|| "expected `XXXXXXXX YYYY` in hexadecimal".to_owned())
    };
    let first = hex(first, 8)?;
    let value = hex(second, 4)? as u16;
    let kind = first >> 24;
    let address = first & 0x00ff_ffff;
    let halfword = kind & 1 != 0;
    let checked = |address: u32| -> Result<u32, String> {
        if halfword && !address.is_multiple_of(2) {
            return Err(format!("halfword address {address:06X} is odd"));
        }
        if address as usize + 1 + usize::from(halfword) > rdram_bytes {
            return Err(format!(
                "address {address:06X} is outside the {} MiB of installed RDRAM",
                rdram_bytes >> 20
            ));
        }
        Ok(address)
    };
    let byte_value = || {
        if !halfword && value > 0xff {
            Err(format!("a byte code's value {value:04X} is over 00FF"))
        } else {
            Ok(value)
        }
    };
    match kind {
        0x80 | 0x81 | 0xa0 | 0xa1 | 0x88 | 0x89 | 0xa8 | 0xa9 => Ok(Line::Store(Store {
            address: checked(address)?,
            value: byte_value()?,
            halfword,
            cached: kind < 0xa0,
            button: kind & 0x08 != 0,
        })),
        0xd0..=0xd3 => Ok(Line::If {
            address: checked(address)?,
            value: byte_value()?,
            halfword,
            equal: kind < 0xd2,
        }),
        0x50 if address >> 16 == 0 && (address >> 8) as u8 != 0 => Ok(Line::Repeat {
            count: (address >> 8) as u8,
            step: address as u8,
            increment: value,
        }),
        0x50 => Err("a repeater is `5000NNSS IIII` with a count NN of at least 1".to_owned()),
        0xf0 | 0xf1 => Ok(Line::Boot(Store {
            address: checked(address)?,
            value: byte_value()?,
            halfword,
            cached: true,
            button: false,
        })),
        0x2a | 0x2c => Err("boot-time codes other than F0/F1 are not supported".to_owned()),
        0xde | 0xee | 0xff => Err("device settings codes are not supported".to_owned()),
        _ => Err(format!("code type {kind:02X} is not supported")),
    }
}

/// The first line of a cheat file that can't be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineError {
    /// Counted from 1.
    pub line: usize,
    reason: String,
}

impl std::fmt::Display for LineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}: {}", self.line, self.reason)
    }
}

impl std::error::Error for LineError {}

impl Cheats {
    /// Parse and check a cheat file for a machine with `rdram_bytes` of
    /// installed RDRAM, or say which line is wrong.
    pub fn parse(text: &str, rdram_bytes: usize) -> Result<Self, LineError> {
        let refuse = |line, reason| LineError { line, reason };
        let mut cartridges = Vec::new();
        let mut codes = Vec::new();
        for (index, raw) in text.lines().enumerate() {
            let number = index + 1;
            let line = raw.split('#').next().unwrap_or_default().trim();
            let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            if word.eq_ignore_ascii_case("cartridge") {
                let revision = rest;
                if !codes.is_empty() {
                    return Err(refuse(
                        number,
                        "`cartridge` lines come before the codes".to_owned(),
                    ));
                }
                cartridges.push(Revision::parse(revision.trim()).ok_or_else(|| {
                    refuse(number, "expected `cartridge GAME VV` (a game code of four ASCII letters or digits and a hexadecimal version) or `cartridge sha256 HEX`".to_owned())
                })?);
            } else if !line.is_empty() {
                codes.push((number, line.to_owned()));
            }
        }
        let mut cheats = Self::check(codes.into_iter(), rdram_bytes)
            .map_err(|(number, reason)| refuse(number, reason))?;
        cheats.cartridges = cartridges;
        Ok(cheats)
    }

    /// Accept `image`, or the 64DD alone for `None`, if the file named no
    /// cartridge or named this one; otherwise say which it is for.
    pub fn check_cartridge(&self, image: Option<&CartridgeImage>) -> Result<(), String> {
        let Some((first, rest)) = self.cartridges.split_first() else {
            return Ok(());
        };
        let found = image.map(Revision::of);
        if found
            .iter()
            .flatten()
            .any(|revision| self.cartridges.contains(revision))
        {
            return Ok(());
        }
        let wanted = rest.iter().fold(first.to_string(), |list, revision| {
            format!("{list}, {revision}")
        });
        // A game code that a `cartridge` line cannot spell shows as the
        // digest alone.
        let actual =
            found.map_or(
                "no cartridge is inserted".to_owned(),
                |[header, image]| match header {
                    Revision::Header { game_code, .. }
                        if game_code.iter().all(u8::is_ascii_alphanumeric) =>
                    {
                        format!("this cartridge is {header} ({image})")
                    }
                    _ => format!("this cartridge is {image}"),
                },
            );
        Err(format!(
            "the codes are for cartridge {wanted}, but {actual}"
        ))
    }

    /// Parse one frontend cheat entry, such as a libretro code string: its
    /// runs of hexadecimal digits pair up as `XXXXXXXX YYYY` codes in order,
    /// whatever separates them (`+`, spaces, `:` or new lines). An error
    /// counts codes from 1.
    pub fn parse_entry(text: &str, rdram_bytes: usize) -> Result<Self, String> {
        let words: Vec<&str> = text
            .split(|c: char| !c.is_ascii_hexdigit())
            .filter(|word| !word.is_empty())
            .collect();
        if !words.len().is_multiple_of(2) {
            return Err(format!(
                "code {}: expected `XXXXXXXX YYYY`",
                words.len().div_ceil(2)
            ));
        }
        let codes = words
            .as_chunks::<2>()
            .0
            .iter()
            .enumerate()
            .map(|(index, [address, value])| (index + 1, format!("{address} {value}")));
        Self::check(codes, rdram_bytes)
            .map_err(|(number, reason)| format!("code {number}: {reason}"))
    }

    /// Check numbered codes, or give the number and what is wrong with it.
    fn check(
        lines: impl Iterator<Item = (usize, String)>,
        rdram_bytes: usize,
    ) -> Result<Self, (usize, String)> {
        let mut codes = Vec::new();
        let mut canonical = Vec::new();
        let mut pending: Option<(usize, Line)> = None;
        for (number, code) in lines {
            let line = parse_line(&code, rdram_bytes).map_err(|reason| (number, reason))?;
            // `parse_line` accepted two hexadecimal words, so spell their values.
            let mut words = code
                .split_whitespace()
                .map(|word| u32::from_str_radix(word, 16).expect("checked digits"));
            let (first, value) = (words.next().unwrap(), words.next().unwrap());
            canonical.push(format!("{first:08X} {value:04X}"));
            let store = match (pending.take(), line) {
                (None, Line::Store(store)) => Code::Store(store),
                (None, Line::Boot(store)) => Code::Boot(store),
                (Some(_), Line::Boot(_)) => {
                    return Err((number, "a conditional or repeater must be followed by an 80, 81, 88, 89, A0, A1, A8 or A9 store, not a boot-time code".to_owned()));
                }
                (None, line) => {
                    pending = Some((number, line));
                    continue;
                }
                (Some(_), Line::If { .. } | Line::Repeat { .. }) => {
                    return Err((
                        number,
                        "a conditional or repeater must be followed by a store".to_owned(),
                    ));
                }
                (
                    Some((
                        _,
                        Line::If {
                            address,
                            value,
                            halfword,
                            equal,
                        },
                    )),
                    Line::Store(then),
                ) => Code::If {
                    address,
                    value,
                    halfword,
                    equal,
                    then,
                },
                (
                    Some((
                        _,
                        Line::Repeat {
                            count,
                            step,
                            increment,
                        },
                    )),
                    Line::Store(store),
                ) => {
                    let last = store.address + u32::from(count - 1) * u32::from(step);
                    let width = 1 + u32::from(store.halfword);
                    if store.halfword && step % 2 != 0 {
                        return Err((
                            number,
                            format!("a halfword repeat needs an even step, not {step:02X}"),
                        ));
                    }
                    if (last + width) as usize > rdram_bytes {
                        return Err((
                            number,
                            format!(
                                "the repeat ends at {last:06X}, outside the {} MiB of installed RDRAM",
                                rdram_bytes >> 20
                            ),
                        ));
                    }
                    Code::Repeat {
                        count,
                        step,
                        increment,
                        store,
                    }
                }
                (Some((_, Line::Store(_) | Line::Boot(_))), _) => {
                    unreachable!("a store is never pending")
                }
            };
            codes.push(store);
        }
        if let Some((number, _)) = pending {
            return Err((
                number,
                "a conditional or repeater must be followed by a store".to_owned(),
            ));
        }
        Ok(Self {
            codes,
            lines: canonical,
            cartridges: Vec::new(),
        })
    }

    /// The checked lines in order, each as `XXXXXXXX YYYY` in uppercase.
    /// [`Cheats::parse`] of these lines, one per line, gives these cheats.
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// SHA-256 of [`Self::lines`], each followed by a new line: the
    /// identity of these cheats in save states and of a movie's codes. A
    /// cheat file's own SHA-256 also covers its comments and spelling.
    pub fn sha256(&self) -> [u8; 32] {
        let mut hasher = Sha256::new();
        for line in &self.lines {
            hasher.update(line.as_bytes());
            hasher.update(b"\n");
        }
        hasher.finalize().into()
    }

    /// These cheats followed by `other`'s, as when a frontend applies its
    /// enabled entries in order. Only the codes are appended: frontend
    /// entries name no cartridges.
    pub fn append(&mut self, other: &Self) {
        debug_assert!(other.cartridges.is_empty(), "entries name no cartridges");
        self.codes.extend_from_slice(&other.codes);
        self.lines.extend_from_slice(&other.lines);
    }

    /// The number of codes, counting a conditional or repeater with its
    /// store as one.
    pub fn len(&self) -> usize {
        self.codes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.codes.is_empty()
    }

    /// Apply every code but the boot-time stores in order between field
    /// requests. Button stores (`88`/`89`/`A8`/`A9`) are made only when
    /// `button` says the GameShark button is held; their conditionals are
    /// still read.
    ///
    /// A store or comparison at an address that no RDRAM backs at this
    /// moment, as before the boot code configures the RDRAM interface, is
    /// skipped and counted; a skipped comparison skips its store.
    pub fn apply(&self, machine: &mut Machine, button: bool) -> Applied {
        self.run(machine, false, button)
    }

    /// Make the boot-time `F0`/`F1` stores once, in order, as a boot
    /// starts; [`Self::apply`] skips them. Unmapped RDRAM skips a store as
    /// it does there.
    pub fn apply_boot(&self, machine: &mut Machine) -> Applied {
        self.run(machine, true, false)
    }

    fn run(&self, machine: &mut Machine, boot: bool, button: bool) -> Applied {
        let mut applied = Applied::default();
        let store = |machine: &mut Machine,
                     applied: &mut Applied,
                     store: &Store,
                     address: u32,
                     value: u16| {
            if store.button && !button {
                return;
            }
            let (bytes, len) = store.bytes(value);
            match machine.store_for_host(PhysicalAddress(address), &bytes[..len], store.cached) {
                Ok(()) => applied.stores += 1,
                Err(HostAccessError::OutsideRdram) => applied.skipped += 1,
                Err(HostAccessError::Unaligned) => unreachable!("checked alignment"),
            }
        };
        for code in &self.codes {
            if matches!(code, Code::Boot(_)) != boot {
                continue;
            }
            match code {
                Code::Store(s) | Code::Boot(s) => {
                    store(machine, &mut applied, s, s.address, s.value)
                }
                Code::If {
                    address,
                    value,
                    halfword,
                    equal,
                    then,
                } => {
                    let mut bytes = [0; 2];
                    let len = 1 + usize::from(*halfword);
                    match machine.load_for_host(PhysicalAddress(*address), &mut bytes[..len]) {
                        Ok(()) => {}
                        Err(HostAccessError::OutsideRdram) => {
                            applied.skipped += 1;
                            continue;
                        }
                        Err(HostAccessError::Unaligned) => unreachable!("checked alignment"),
                    }
                    let current = if *halfword {
                        u16::from_be_bytes(bytes)
                    } else {
                        u16::from(bytes[0])
                    };
                    if (current == *value) == *equal {
                        store(machine, &mut applied, then, then.address, then.value);
                    }
                }
                Code::Repeat {
                    count,
                    step,
                    increment,
                    store: s,
                } => {
                    for index in 0..u32::from(*count) {
                        let value = s.value.wrapping_add(increment.wrapping_mul(index as u16));
                        let value = if s.halfword { value } else { value & 0xff };
                        store(
                            machine,
                            &mut applied,
                            s,
                            s.address + index * u32::from(*step),
                            value,
                        );
                    }
                }
            }
        }
        applied
    }
}

/// What one application of a cheat file did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Applied {
    /// Stores made.
    pub stores: u64,
    /// Stores and comparisons skipped because no RDRAM backed the address.
    pub skipped: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB4: usize = 4 << 20;

    #[test]
    fn cartridge_lines_name_the_revisions_the_codes_are_for() {
        let image = |version: u8| {
            let mut bytes = vec![0; pinch64_core::CARTRIDGE_ROM_MIN_BYTES];
            bytes[..4].copy_from_slice(&CartridgeImage::Z64_SIGNATURE);
            bytes[0x3b..0x3f].copy_from_slice(b"NTSE");
            bytes[0x3f] = version;
            CartridgeImage::from_bytes(bytes).unwrap()
        };
        let (first, second) = (image(0), image(1));
        let digest: String = second.sha256().iter().map(|b| format!("{b:02x}")).collect();
        // Without `cartridge` lines, codes fit any cartridge and the 64DD.
        let any = Cheats::parse("80001000 0001", MIB4).unwrap();
        assert_eq!(any.check_cartridge(Some(&first)), Ok(()));
        assert_eq!(any.check_cartridge(None), Ok(()));
        // A header line matches the game code and version; a digest line
        // the whole image. The lines are not part of the codes' identity.
        let named = Cheats::parse(
            &format!(
                "# for v0\ncartridge NTSE 00\ncartridge sha256 {}\n80001000 0001",
                digest.to_uppercase()
            ),
            MIB4,
        )
        .unwrap();
        assert_eq!(named.lines(), any.lines());
        assert_eq!(named.sha256(), any.sha256());
        assert_eq!(named.check_cartridge(Some(&first)), Ok(()));
        assert_eq!(named.check_cartridge(Some(&second)), Ok(()));
        let header = Cheats::parse("cartridge NTSE 00\n80001000 0001", MIB4).unwrap();
        let error = header.check_cartridge(Some(&second)).unwrap_err();
        assert_eq!(
            error,
            format!(
                "the codes are for cartridge NTSE 00, but this cartridge is NTSE 01 (sha256 {digest})"
            )
        );
        assert_eq!(
            header.check_cartridge(None).unwrap_err(),
            "the codes are for cartridge NTSE 00, but no cartridge is inserted"
        );
        // A byte-swapped dump matches by its canonical digest; a lowercase
        // version, another keyword case and a trailing comment are fine.
        let swapped = {
            let mut bytes = vec![0; pinch64_core::CARTRIDGE_ROM_MIN_BYTES];
            bytes[..4].copy_from_slice(&CartridgeImage::Z64_SIGNATURE);
            bytes[0x3b..0x3f].copy_from_slice(b"NTSE");
            bytes[0x3f] = 1;
            for pair in bytes.as_chunks_mut::<2>().0 {
                pair.swap(0, 1);
            }
            CartridgeImage::from_bytes(bytes).unwrap()
        };
        let digest_only = Cheats::parse(&format!("cartridge sha256 {digest}"), MIB4).unwrap();
        assert_eq!(digest_only.check_cartridge(Some(&swapped)), Ok(()));
        let spelled = Cheats::parse("Cartridge  NTSE 01 # v1\n80001000 0001", MIB4).unwrap();
        assert_eq!(spelled.check_cartridge(Some(&second)), Ok(()));
        let lower = Cheats::parse("cartridge NTSE 0a", MIB4).unwrap();
        assert!(
            lower
                .check_cartridge(Some(&second))
                .unwrap_err()
                .contains("NTSE 0A")
        );
        // A game code a line cannot spell shows as the digest alone.
        let odd = {
            let mut bytes = vec![0; pinch64_core::CARTRIDGE_ROM_MIN_BYTES];
            bytes[..4].copy_from_slice(&CartridgeImage::Z64_SIGNATURE);
            CartridgeImage::from_bytes(bytes).unwrap()
        };
        let odd_digest: String = odd.sha256().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            header.check_cartridge(Some(&odd)).unwrap_err(),
            format!(
                "the codes are for cartridge NTSE 00, but this cartridge is sha256 {odd_digest}"
            )
        );
        // A file that names cartridges but has no codes still checks them.
        let empty = Cheats::parse("cartridge NTSE 01", MIB4).unwrap();
        assert!(empty.is_empty());
        assert!(empty.check_cartridge(Some(&first)).is_err());
        for (text, reason) in [
            (
                "80001000 0001\ncartridge NTSE 00",
                "line 2: `cartridge` lines come before the codes",
            ),
            ("cartridge NTSE 0", "line 1: expected `cartridge GAME VV`"),
            ("cartridge NTS 00", "line 1: expected `cartridge GAME VV`"),
            ("cartridge NTSE 0G", "line 1: expected `cartridge GAME VV`"),
            (
                "cartridge sha256 00",
                "line 1: expected `cartridge GAME VV`",
            ),
            (
                "cartridge NTSE 00 01",
                "line 1: expected `cartridge GAME VV`",
            ),
            ("cartridge N\"SE 00", "line 1: expected `cartridge GAME VV`"),
            ("cartridge", "line 1: expected `cartridge GAME VV`"),
            ("cartridge\tNTSE", "line 1: expected `cartridge GAME VV`"),
        ] {
            let error = Cheats::parse(text, MIB4).unwrap_err().to_string();
            assert!(error.starts_with(reason), "{text}: {error}");
        }
    }

    fn machine() -> Machine {
        let program = [0u8; 4];
        Machine::load_kernel_test_program(
            PhysicalAddress(0x400),
            pinch64_core::VirtualAddress(0xffff_ffff_8000_0400),
            &program,
        )
        .unwrap()
    }

    fn bytes(machine: &mut Machine, address: u32, len: usize) -> Vec<u8> {
        machine
            .observe_bytes(PhysicalAddress(address), len)
            .unwrap()
            .to_vec()
    }

    #[test]
    fn stores_conditionals_and_repeats_apply_in_order() {
        let text = "\
# lives
80001000 0009
81001002 BEEF   # halfword
D0001000 0009
81001004 1234
D2001000 0009
81001006 5678
D1001002 beef
A0001008 0042
50000302 0010
81001010 0100
";
        let cheats = Cheats::parse(text, MIB4).unwrap();
        assert_eq!(cheats.len(), 6);
        let mut machine = machine();
        assert_eq!(
            cheats.apply(&mut machine, false),
            Applied {
                stores: 7,
                skipped: 0
            }
        );
        assert_eq!(
            bytes(&mut machine, 0x1000, 0x16),
            [
                0x09, 0, 0xbe, 0xef, 0x12, 0x34, 0, 0, 0x42, 0, 0, 0, 0, 0, 0, 0, // 0x1000
                0x01, 0x00, 0x01, 0x10, 0x01, 0x20, // repeat: 0100, 0110, 0120
            ]
        );
        // A byte repeat keeps the low byte of each value.
        let wrap = Cheats::parse("50000201 00F0\n80002000 0020\n", MIB4).unwrap();
        assert_eq!(wrap.apply(&mut machine, false).stores, 2);
        assert_eq!(bytes(&mut machine, 0x2000, 2), [0x20, 0x10]);
    }

    #[test]
    fn addresses_without_rdram_now_are_skipped() {
        // Checked for 8 MiB, applied where only 4 MiB answers.
        let cheats = Cheats::parse(
            "807FFFF0 0001\nD07FFFF0 0000\n80001000 0001\n80001001 0002\n",
            8 << 20,
        )
        .unwrap();
        let mut machine = machine();
        assert_eq!(
            cheats.apply(&mut machine, false),
            Applied {
                stores: 1,
                skipped: 2
            }
        );
        assert_eq!(bytes(&mut machine, 0x1000, 2), [0, 2]);
    }

    #[test]
    fn boot_time_codes_store_once_and_apart_from_the_others() {
        let cheats = Cheats::parse(
            "F1001000 1234\n80001003 0011\nF0001002 0056\nD1001000 1234\n80001004 0077\n",
            MIB4,
        )
        .unwrap();
        // Boot codes count as codes and keep their lines.
        assert_eq!(cheats.len(), 4);
        assert_eq!(cheats.lines()[0], "F1001000 1234");
        let mut machine = machine();
        // The others skip them.
        assert_eq!(cheats.apply(&mut machine, false).stores, 1);
        assert_eq!(bytes(&mut machine, 0x1000, 5), [0, 0, 0, 0x11, 0]);
        // The boot pass makes only them, in order.
        assert_eq!(cheats.apply_boot(&mut machine).stores, 2);
        assert_eq!(bytes(&mut machine, 0x1000, 5), [0x12, 0x34, 0x56, 0x11, 0]);
        // Then a conditional sees what they stored.
        assert_eq!(cheats.apply(&mut machine, false).stores, 2);
        assert_eq!(
            bytes(&mut machine, 0x1000, 5),
            [0x12, 0x34, 0x56, 0x11, 0x77]
        );
    }

    #[test]
    fn button_codes_store_only_while_the_button_is_held() {
        let cheats = Cheats::parse(
            "88001000 0011\nA9001002 2233\nD0001000 0011\n89001004 4455\n80001006 0066",
            MIB4,
        )
        .unwrap();
        assert_eq!(cheats.len(), 4);
        let mut machine = machine();
        // Released: only the plain store; the conditional is still read.
        assert_eq!(cheats.apply(&mut machine, false).stores, 1);
        assert_eq!(bytes(&mut machine, 0x1000, 7), [0, 0, 0, 0, 0, 0, 0x66]);
        // Held: every store, and the conditional sees the first one.
        assert_eq!(cheats.apply(&mut machine, true).stores, 4);
        assert_eq!(
            bytes(&mut machine, 0x1000, 7),
            [0x11, 0, 0x22, 0x33, 0x44, 0x55, 0x66]
        );
        // Their lines keep their own code types.
        assert_eq!(cheats.lines()[1], "A9001002 2233");

        // A repeater of a button store, and an uncached byte store, wait
        // for the button too.
        let cheats = Cheats::parse("50000202 0001\n89001010 1000\nA8001020 0077", MIB4).unwrap();
        let mut fresh = super::tests::machine();
        assert_eq!(cheats.apply(&mut fresh, false).stores, 0);
        assert_eq!(bytes(&mut fresh, 0x1010, 4), [0; 4]);
        assert_eq!(cheats.apply(&mut fresh, true).stores, 3);
        assert_eq!(bytes(&mut fresh, 0x1010, 4), [0x10, 0x00, 0x10, 0x01]);
        assert_eq!(bytes(&mut fresh, 0x1020, 1), [0x77]);
    }

    #[test]
    fn a_file_with_any_bad_code_is_refused_whole() {
        for (text, reason) in [
            ("80001000", "line 1: expected `XXXXXXXX YYYY`"),
            ("8000100 0001", "hexadecimal"),
            ("80001000 0G01", "hexadecimal"),
            ("80001000 0100", "over 00FF"),
            ("81001001 0001", "is odd"),
            ("80400000 0001", "outside the 4 MiB"),
            ("813FFFFF 0001", "is odd"),
            ("2A001000 0001", "boot-time codes other than F0/F1"),
            ("F1001001 0001", "is odd"),
            ("F0001000 0100", "over 00FF"),
            ("F1400000 0001", "outside the 4 MiB"),
            (
                "D0001000 0001\nF1001000 0001",
                "line 2: a conditional or repeater must be followed by an 80, 81, 88, 89, A0, A1, A8 or A9 store",
            ),
            (
                "50000201 0001\nF0001000 0001",
                "line 2: a conditional or repeater must be followed by an 80",
            ),
            ("D8001000 0001", "code type D8 is not supported"),
            ("89001001 0001", "is odd"),
            ("EE000000 0000", "device settings"),
            ("12001000 0001", "code type 12"),
            (
                "D0001000 0001",
                "line 1: a conditional or repeater must be followed",
            ),
            (
                "D0001000 0001\nD0001000 0001\n80001000 0001",
                "line 2: a conditional",
            ),
            ("50000002 0001\n80001000 0001", "count NN of at least 1"),
            ("50010101 0001\n80001000 0001", "`5000NNSS IIII`"),
            (
                "50000301 0001\n81001000 0001",
                "line 2: a halfword repeat needs an even step",
            ),
            (
                "5000FF10 0000\n803FF100 0001",
                "line 2: the repeat ends at 4000E0",
            ),
            ("80001000 0001\n80001000 0001 0001", "line 2: expected"),
        ] {
            let error = Cheats::parse(text, MIB4).unwrap_err().to_string();
            assert!(error.contains(reason), "{error} for {text:?}");
        }
        // The Expansion Pak's RDRAM admits higher addresses.
        assert!(Cheats::parse("807FFFFF 0001", 8 << 20).is_ok());
        assert!(Cheats::parse("# none\n\n", MIB4).unwrap().is_empty());
    }

    #[test]
    fn a_frontend_entry_pairs_its_hex_runs_into_codes() {
        // Frontend databases join codes with `+`; any other separator works.
        for text in [
            "D0001000 0000+80001001 0063",
            "D0001000:0000 80001001:0063",
            "d0001000 0000\n80001001 0063\n",
        ] {
            let cheats = Cheats::parse_entry(text, MIB4).unwrap();
            assert_eq!(cheats.len(), 1, "{text:?}");
            let mut machine = machine();
            assert_eq!(cheats.apply(&mut machine, false).stores, 1);
            assert_eq!(bytes(&mut machine, 0x1000, 2), [0, 0x63]);
        }
        assert!(Cheats::parse_entry("", MIB4).unwrap().is_empty());
        for (text, reason) in [
            ("80001000 0001+80001000", "code 2: expected"),
            ("80001000 0001+2C001000 0001", "code 2: boot-time"),
            ("8001000 0001", "code 1: expected"),
            ("80001000 0001+D0001000 0001", "code 2: a conditional"),
        ] {
            let error = Cheats::parse_entry(text, MIB4).unwrap_err();
            assert!(error.contains(reason), "{error} for {text:?}");
        }
    }
}
