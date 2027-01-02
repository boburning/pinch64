// SPDX-License-Identifier: GPL-3.0-or-later

//! Carry a cheat file. The forms and code types are those that the player
//! takes, see `pinch64-host`'s cheats. A cheat is carried whole or left out.

use super::{Evidence, LeftOut, Versions};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

#[derive(Default)]
struct Cheat {
    name: Option<String>,
    enable: Option<String>,
    codes: Vec<(u32, u32)>,
    /// What can't be read in it.
    unread: Option<&'static str>,
}

struct File {
    retroarch: bool,
    cartridge_lines: usize,
    cheats: Vec<Cheat>,
}

/// The file for the second version, and a report of every cheat.
pub fn carry_cheats(versions: &Versions, text: &str) -> Result<(String, Value)> {
    let file = parse(text.trim_start_matches('\u{feff}'))?;
    let mut carried = Vec::new();
    let mut listed = Vec::new();
    let mut addresses = BTreeMap::new();
    for cheat in &file.cheats {
        let name = cheat.name.as_deref().unwrap_or_default();
        match carry_codes(versions, cheat) {
            Ok((codes, evidence)) => {
                for kind in &evidence {
                    *addresses.entry(kind.name()).or_insert(0) += 1;
                }
                let mut evidence: Vec<_> = evidence.into_iter().map(Evidence::name).collect();
                evidence.sort_unstable();
                evidence.dedup();
                listed.push(json!({"name":name,"carried":true,"evidence":evidence}));
                carried.push((cheat, codes));
            }
            Err((code, reason)) => listed.push(json!({
                "name":name,"carried":false,"code":code + 1,"reason":reason
            })),
        }
    }
    let report = json!({
        "format":"pinch64-carry","version":1,
        "aligned_words":versions.aligned_words(),"variables":versions.variables(),
        "cartridge_lines_left_out":file.cartridge_lines,
        "cheats_carried":carried.len(),"cheats_left_out":listed.len() - carried.len(),
        "addresses_carried":addresses,"cheats":listed
    });
    Ok((write(file.retroarch, &carried), report))
}

type Codes = Vec<(u32, u32)>;

const APART: &str = "its parts moved apart";
const HOLDS_ADDRESS: &str = "a value that looks like an address";

const NO_STORE: &str = "a repeater without a store";

/// The carried codes, or the index of the first that is not and why.
fn carry_codes(
    versions: &Versions,
    cheat: &Cheat,
) -> Result<(Codes, Vec<Evidence>), (usize, &'static str)> {
    if let Some(reason) = cheat.unread {
        return Err((cheat.codes.len(), reason));
    }
    let mut evidence = Vec::new();
    let mut codes = Vec::with_capacity(cheat.codes.len());
    let mut stored = Written::default();
    let mut compared = Written::default();
    let mut repeat = None;
    for (index, &(first, value)) in cheat.codes.iter().enumerate() {
        let refuse = |reason| (index, reason);
        let (kind, address) = (first >> 24, first & 0x00ff_ffff);
        let condition = matches!(kind, 0xd0..=0xd3);
        let store = matches!(kind, 0x80 | 0x81 | 0x88 | 0x89 | 0xa0 | 0xa1 | 0xa8 | 0xa9);
        if repeat.is_some() && !store {
            return Err(refuse(NO_STORE));
        }
        if kind == 0x50 && address >> 16 == 0 && address >> 8 != 0 {
            repeat = Some((address >> 8, address & 0xff, value));
            codes.push((first, value));
            continue;
        }
        if !condition && !store && !matches!(kind, 0xf0 | 0xf1) {
            return Err(refuse("a code type that is not carried"));
        }
        let width = 1 + (kind & 1);
        if width == 1 && value > 0xff {
            return Err(refuse("a byte code with a larger value"));
        }
        let (count, step, increment) = repeat.take().unwrap_or((1, 0, 0));
        let left_out = |reason: LeftOut| refuse(reason.name());
        let (to, how) = versions.carry(address).map_err(left_out)?;
        for place in 0..count {
            let offset = place * step;
            if width == 2 && ((address | to) + offset) % 2 != 0 {
                return Err(refuse("a halfword at an odd address"));
            }
            for byte in offset..offset + width {
                let (part, _) = versions.carry(address + byte).map_err(left_out)?;
                if part != to + byte {
                    return Err(refuse(APART));
                }
            }
            let value = value.wrapping_add(place * increment);
            let written = if condition {
                &mut compared
            } else {
                &mut stored
            };
            if written.holds_address(versions, address + offset, width, value) {
                return Err(refuse(HOLDS_ADDRESS));
            }
        }
        evidence.push(how);
        codes.push((kind << 24 | to, value));
    }
    if repeat.is_some() {
        return Err((cheat.codes.len() - 1, NO_STORE));
    }
    Ok((codes, evidence))
}

/// Words of the first version as a cheat's codes write or expect them.
#[derive(Default)]
struct Written(HashMap<u32, [Option<u8>; 4]>);

impl Written {
    /// Add a value, and say whether the word then holds an address of the
    /// first version: a pointer, a jump, or either half of an address.
    fn holds_address(&mut self, versions: &Versions, address: u32, width: u32, value: u32) -> bool {
        let at = address >> 2;
        let bytes = self.0.entry(at).or_default();
        // Both bytes are in one word, since a halfword's address is even.
        let value = (value as u16).to_be_bytes();
        for (byte, &value) in (address & 3..).zip(&value[2 - width as usize..]) {
            bytes[byte as usize] = Some(value);
        }
        let segment = |half: u32| matches!(half, 0x8000..=0x8080 | 0xa000..=0xa080);
        if let [Some(a), Some(b), Some(_), Some(_)] = *bytes
            && segment(u32::from(u16::from_be_bytes([a, b])))
        {
            return true;
        }
        let Some(original) = versions.instruction(at as usize) else {
            return false;
        };
        let mut word = original.to_be_bytes();
        for (word, byte) in word.iter_mut().zip(*bytes) {
            *word = byte.unwrap_or(*word);
        }
        let word = u32::from_be_bytes(word);
        let low_half = bytes[2].is_some() || bytes[3].is_some();
        match word >> 26 {
            2 | 3 => true,
            15 => low_half && segment(word & 0xffff),
            // The same register still holds the address's high half.
            _ => {
                low_half
                    && versions.low_halves.contains(&(at as usize))
                    && (word ^ original) >> 21 & 31 == 0
            }
        }
    }
}

fn hex(word: &str, digits: usize) -> Option<u32> {
    (word.len() == digits && word.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(word, 16).ok())
        .flatten()
}

const UNREAD: &str = "not `XXXXXXXX YYYY` in hexadecimal";

fn parse(text: &str) -> Result<File> {
    let file = match retroarch(text) {
        Some(cheats) => File {
            retroarch: true,
            cartridge_lines: 0,
            cheats,
        },
        None => lines(text)?,
    };
    ensure!(!file.cheats.is_empty(), "the cheat file names no codes");
    Ok(file)
}

fn lines(text: &str) -> Result<File> {
    let mut cartridge_lines = 0;
    let mut cheats = vec![Cheat::default()];
    for raw in text.lines() {
        let raw = raw.trim();
        if let Some(name) = raw.strip_prefix('[') {
            let name = name
                .match_indices(']')
                .map(|(end, _)| (name[..end].trim(), name[end + 1..].trim()))
                .find(|(_, rest)| rest.is_empty() || rest.starts_with('#'));
            let Some((name, _)) = name.filter(|(name, _)| !name.is_empty()) else {
                bail!("expected a cheat's name as `[NAME]`");
            };
            cheats.push(Cheat {
                name: Some(name.to_owned()),
                ..Cheat::default()
            });
            continue;
        }
        let words: Vec<_> = raw
            .split('#')
            .next()
            .unwrap_or_default()
            .split_whitespace()
            .collect();
        let cheat = cheats.last_mut().expect("begins with one");
        match words[..] {
            [] => {}
            [word, ..] if word.eq_ignore_ascii_case("cartridge") => cartridge_lines += 1,
            [first, value] if let (Some(first), Some(value)) = (hex(first, 8), hex(value, 4)) => {
                if cheat.unread.is_none() {
                    cheat.codes.push((first, value));
                }
            }
            _ => cheat.unread = Some(UNREAD),
        }
    }
    cheats.retain(|cheat| !cheat.codes.is_empty() || cheat.unread.is_some());
    Ok(File {
        retroarch: false,
        cartridge_lines,
        cheats,
    })
}

/// The cheats of a RetroArch file, or `None` for the other form.
fn retroarch(text: &str) -> Option<Vec<Cheat>> {
    let settings = || {
        text.lines()
            .map(str::trim)
            .filter(|line| !line.starts_with(['#', '[']))
            .filter_map(|line| line.split_once('='))
            .map(|(key, value)| {
                let value = value.trim_start();
                let value = match value.strip_prefix('"') {
                    Some(quoted) => quoted.split('"').next(),
                    None => value.split([' ', '\t', '#']).next(),
                };
                (key.trim(), value.unwrap_or_default().trim())
            })
    };
    let (_, count) = settings().find(|(key, _)| *key == "cheats")?;
    let count: u32 = count.parse().unwrap_or(0);
    let mut entries: BTreeMap<u32, BTreeMap<&str, &str>> = BTreeMap::new();
    for (key, value) in settings() {
        if let Some((index, field)) = key
            .strip_prefix("cheat")
            .and_then(|key| key.split_once('_'))
            && let Ok(index) = index.parse()
            && index < count
        {
            let entry = entries.entry(index).or_default();
            entry.entry(field).or_insert(value);
        }
    }
    let cheats = entries.into_values().filter_map(|entry| {
        let field = |name| entry.get(name).copied();
        let mut cheat = Cheat {
            name: field("desc").map(str::to_owned),
            enable: field("enable").map(str::to_owned),
            ..Cheat::default()
        };
        if field("handler").is_some_and(|handler| handler != "0") {
            cheat.unread = Some("RetroArch's own kind of cheat, not GameShark codes");
            return Some(cheat);
        }
        let code = field("code").filter(|code| !code.is_empty())?;
        let words: Vec<_> = code
            .split(|c: char| !c.is_ascii_hexdigit())
            .filter(|word| !word.is_empty())
            .collect();
        let (pairs, rest) = words.as_chunks::<2>();
        for [first, value] in pairs {
            match (hex(first, 8), hex(value, 4)) {
                (Some(first), Some(value)) => cheat.codes.push((first, value)),
                _ => {
                    cheat.unread = Some(UNREAD);
                    break;
                }
            }
        }
        if words.is_empty() || !rest.is_empty() {
            cheat.unread = Some(UNREAD);
        }
        Some(cheat)
    });
    Some(cheats.collect())
}

fn write(retroarch: bool, cheats: &[(&Cheat, Codes)]) -> String {
    let mut out = String::new();
    if retroarch {
        _ = writeln!(out, "cheats = {}", cheats.len());
    }
    for (index, (cheat, codes)) in cheats.iter().enumerate() {
        let codes = codes
            .iter()
            .map(|(first, value)| format!("{first:08X} {value:04X}"));
        if retroarch {
            out.push('\n');
            if let Some(name) = &cheat.name {
                _ = writeln!(out, "cheat{index}_desc = \"{name}\"");
            }
            let codes = codes.collect::<Vec<_>>().join("+");
            _ = writeln!(out, "cheat{index}_code = \"{codes}\"");
            let enable = cheat.enable.as_deref().unwrap_or("false");
            _ = writeln!(out, "cheat{index}_enable = \"{enable}\"");
        } else {
            if let Some(name) = &cheat.name {
                _ = writeln!(out, "[{name}]");
            }
            for code in codes {
                _ = writeln!(out, "{code}");
            }
        }
    }
    out
}
