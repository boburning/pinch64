// SPDX-License-Identifier: GPL-3.0-or-later

//! A cheat file as a list of cheats to choose from. There are two forms:
//!
//! - Codes with one per line, as [`super`] describes. A line `[NAME]` names
//!   the codes after it as one cheat, which starts turned on. Codes before
//!   the first name are always on.
//! - A RetroArch `.cht` file: `cheats = N`, then `cheat0_desc`,
//!   `cheat0_code` and `cheat0_enable` and so on to `N - 1`. Of a key given
//!   twice the first counts, as in RetroArch. Its own memory cheats
//!   (`cheat0_handler = 1`) are not GameShark codes and can't be used.
//!
//! A cheat that can't be used stays in the list, and only turning it on is
//! an error. RetroArch's `cheat_manager.c` (GPL-3.0-or-later) was read as
//! the reference for the second form; this reader is written separately.

use super::{Cheats, LineError, Revision};
use std::collections::{BTreeMap, HashMap, HashSet};

/// One cheat that a file names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cheat {
    /// Unique in the file: a repeated name gets a number.
    pub name: String,
    /// Whether the file turns it on.
    pub on: bool,
    codes: Result<Cheats, LineError>,
}

impl Cheat {
    /// The first line of it that can't be used.
    pub fn error(&self) -> Option<&LineError> {
        self.codes.as_ref().err()
    }

    /// Whether some of its codes store only as a game boots.
    pub fn has_boot_codes(&self) -> bool {
        self.codes.as_ref().is_ok_and(Cheats::has_boot_codes)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheatFile {
    cartridges: Vec<Revision>,
    always: Cheats,
    cheats: Vec<Cheat>,
}

impl CheatFile {
    /// Read a file for a machine with `rdram_bytes` of installed RDRAM. An
    /// error is one that no choice of cheats avoids.
    pub fn parse(text: &str, rdram_bytes: usize) -> Result<Self, LineError> {
        let text = text.trim_start_matches('\u{feff}');
        let mut file = match retroarch(text, rdram_bytes) {
            Some(cheats) => Self {
                cartridges: Vec::new(),
                always: Cheats::default(),
                cheats,
            },
            None => Self::parse_lines(text, rdram_bytes)?,
        };
        let mut names = HashSet::new();
        // Where to go on counting, so that many equal names stay cheap.
        let mut counts = HashMap::new();
        for cheat in &mut file.cheats {
            if !names.insert(cheat.name.clone()) {
                let count = counts.entry(cheat.name.clone()).or_insert(1);
                cheat.name = loop {
                    *count += 1;
                    let name = format!("{} ({count})", cheat.name);
                    if names.insert(name.clone()) {
                        break name;
                    }
                };
            }
        }
        Ok(file)
    }

    fn parse_lines(text: &str, rdram_bytes: usize) -> Result<Self, LineError> {
        let refuse = |line, reason: &str| LineError {
            line,
            reason: reason.to_owned(),
        };
        let mut cartridges = Vec::new();
        let mut always = Vec::new();
        let mut named: Vec<(String, Vec<(usize, String)>)> = Vec::new();
        for (index, raw) in text.lines().enumerate() {
            let number = index + 1;
            // A name can hold a `#`, so look for one before a comment.
            if let Some(name) = raw.trim().strip_prefix('[') {
                let name = name
                    .match_indices(']')
                    .map(|(end, _)| (name[..end].trim(), name[end + 1..].trim()))
                    .find(|(_, rest)| rest.is_empty() || rest.starts_with('#'))
                    .map(|(name, _)| name)
                    .filter(|name| !name.is_empty())
                    .ok_or_else(|| refuse(number, "expected a cheat's name as `[NAME]`"))?;
                named.push((name.to_owned(), Vec::new()));
                continue;
            }
            let line = raw.split('#').next().unwrap_or_default().trim();
            let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            if word.eq_ignore_ascii_case("cartridge") {
                if !always.is_empty() || !named.is_empty() {
                    return Err(refuse(number, "`cartridge` lines come before the codes"));
                }
                cartridges.push(Revision::parse(rest.trim()).ok_or_else(|| {
                    refuse(number, "expected `cartridge GAME VV` (a game code of four ASCII letters or digits and a hexadecimal version) or `cartridge sha256 HEX`")
                })?);
            } else if !line.is_empty() {
                let codes = named.last_mut().map_or(&mut always, |(_, codes)| codes);
                codes.push((number, line.to_owned()));
            }
        }
        let check = |codes: Vec<_>| {
            Cheats::check(codes.into_iter(), rdram_bytes)
                .map_err(|(line, reason)| LineError { line, reason })
        };
        Ok(Self {
            cartridges,
            always: check(always)?,
            cheats: named
                .into_iter()
                // A name without codes is a heading.
                .filter(|(_, codes)| !codes.is_empty())
                .map(|(name, codes)| Cheat {
                    name,
                    on: true,
                    codes: check(codes),
                })
                .collect(),
        })
    }

    /// The cheats it names, in order.
    pub fn cheats(&self) -> &[Cheat] {
        &self.cheats
    }

    /// Whether it has codes without a name, which are always on.
    pub fn has_unnamed(&self) -> bool {
        !self.always.is_empty()
    }

    /// The codes with the cheats of these names turned on, or as the file
    /// has them. A name that the file does not have is left out.
    pub fn chosen(&self, on: Option<&[String]>) -> Result<Cheats, LineError> {
        let on: Option<HashSet<&str>> = on.map(|on| on.iter().map(String::as_str).collect());
        let mut chosen = self.always.clone();
        for cheat in &self.cheats {
            if on
                .as_ref()
                .map_or(cheat.on, |on| on.contains(cheat.name.as_str()))
            {
                chosen.append(cheat.codes.as_ref().map_err(Clone::clone)?);
            }
        }
        chosen.cartridges.clone_from(&self.cartridges);
        Ok(chosen)
    }
}

/// `key = "value"`, or a value without quotes up to a space.
fn setting(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once('=')?;
    let value = value.trim_start();
    let value = match value.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next(),
        None => value.split([' ', '\t', '#']).next(),
    };
    Some((key.trim(), value.unwrap_or_default().trim()))
}

/// The cheats of a RetroArch file, or `None` for another kind of file.
fn retroarch(text: &str, rdram_bytes: usize) -> Option<Vec<Cheat>> {
    let settings = || {
        text.lines()
            .enumerate()
            .filter(|(_, line)| !line.trim_start().starts_with(['#', '[']))
            .filter_map(|(index, line)| Some((index + 1, setting(line)?)))
    };
    let count: u32 = settings()
        .find(|(_, (key, _))| *key == "cheats")
        .map(|(_, (_, value))| value.parse().unwrap_or(0))?;
    #[derive(Default)]
    struct Entry<'a> {
        name: Option<&'a str>,
        code: Option<(usize, &'a str)>,
        on: Option<bool>,
        /// Where it is made RetroArch's own kind, or not.
        memory: Option<(usize, bool)>,
    }
    let mut entries: BTreeMap<u32, Entry> = BTreeMap::new();
    for (line, (key, value)) in settings() {
        let Some((index, field)) = key
            .strip_prefix("cheat")
            .and_then(|key| key.split_once('_'))
            .and_then(|(index, field)| Some((index.parse().ok()?, field)))
            .filter(|(index, _)| *index < count)
        else {
            continue;
        };
        let entry = entries.entry(index).or_default();
        match field {
            "desc" => _ = entry.name.get_or_insert(value),
            "code" => _ = entry.code.get_or_insert((line, value)),
            "enable" => _ = entry.on.get_or_insert(matches!(value, "true" | "1")),
            "handler" => _ = entry.memory.get_or_insert((line, value != "0")),
            _ => {}
        }
    }
    let cheat = |entry: Entry| {
        let (line, code) = entry.code.unwrap_or_default();
        let codes = match entry.memory {
            Some((line, true)) => Err(LineError {
                line,
                reason: "RetroArch's own memory cheats are not GameShark codes".to_owned(),
            }),
            // A name without codes is a heading.
            _ if code.is_empty() => return None,
            _ => {
                Cheats::parse_entry(code, rdram_bytes).map_err(|reason| LineError { line, reason })
            }
        };
        Some(Cheat {
            name: entry
                .name
                .filter(|name| !name.is_empty())
                .unwrap_or(code)
                .to_owned(),
            on: entry.on.unwrap_or(false),
            codes,
        })
    };
    Some(entries.into_values().filter_map(cheat).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB4: usize = 4 << 20;

    fn names(file: &CheatFile) -> Vec<(&str, bool, Option<usize>)> {
        file.cheats()
            .iter()
            .map(|cheat| {
                let line = cheat.error().map(|error| error.line);
                (cheat.name.as_str(), cheat.on, line)
            })
            .collect()
    }

    fn chosen(file: &CheatFile, on: &[&str]) -> Result<Vec<String>, usize> {
        let on: Vec<String> = on.iter().map(|&name| name.to_owned()).collect();
        file.chosen(Some(&on))
            .map(|cheats| cheats.lines().to_vec())
            .map_err(|error| error.line)
    }

    #[test]
    fn named_cheats_are_chosen_apart_and_unnamed_codes_stay_on() {
        let text = "80001000 0001 # always\n\
                    \n\
                    [Player #1: lives] # see [1] ] x\n\
                    D0001000 0001\n\
                    80001001 0063\n\
                    [Notes [2]]\n\
                    # nothing here\n\
                    [Broken]\n\
                    D8001000 0001\n\
                    [Player #1: lives]\n\
                    80001002 0063\n";
        let file = CheatFile::parse(text, MIB4).unwrap();
        assert!(file.has_unnamed());
        assert_eq!(
            names(&file),
            [
                ("Player #1: lives", true, None),
                ("Broken", true, Some(9)),
                ("Player #1: lives (2)", true, None),
            ]
        );
        // As the file has them, the broken one is on.
        assert_eq!(file.chosen(None).unwrap_err().line, 9);
        assert_eq!(Cheats::parse(text, MIB4).unwrap_err().line, 9);
        assert_eq!(chosen(&file, &["Broken"]), Err(9));
        let always = "80001000 0001".to_owned();
        assert_eq!(chosen(&file, &["Gone"]), Ok(vec![always.clone()]));
        assert_eq!(
            chosen(&file, &["Player #1: lives (2)", "Player #1: lives"]),
            Ok(vec![
                always,
                "D0001000 0001".to_owned(),
                "80001001 0063".to_owned(),
                "80001002 0063".to_owned(),
            ])
        );
        // A conditional can't reach into the next cheat.
        let split = "[A]\nD0001000 0001\n[B]\n80001000 0001";
        let file = CheatFile::parse(split, MIB4).unwrap();
        assert_eq!(names(&file), [("A", true, Some(2)), ("B", true, None)]);
    }

    #[test]
    fn lines_that_no_choice_avoids_refuse_the_file() {
        for (text, line) in [
            ("[]\n80001000 0001", 1),
            ("[ ]", 1),
            ("\n[Lives", 2),
            ("[Lives] 80001000 0001", 1),
            ("80001000 0100\n[Lives]\n80001000 0001", 1),
            ("[Lives]\ncartridge NTSE 00", 2),
        ] {
            assert_eq!(CheatFile::parse(text, MIB4).unwrap_err().line, line);
        }
        let text = "\u{feff}cartridge NTSE 00\n[Lives]\n80001000 0001";
        let file = CheatFile::parse(text, MIB4).unwrap();
        for on in [None, Some(&[][..])] {
            assert!(file.chosen(on).unwrap().check_cartridge(None).is_err());
        }
    }

    #[test]
    fn a_retroarch_file_lists_its_cheats_as_it_has_them() {
        let text = r#"cheats = 8

cheat0_desc = "Infinite lives"
cheat0_code = "D0001000 0000+80001001 0063"
cheat0_enable = false
cheat0_desc = "Given twice"

cheat1_desc = "-- Items --"
cheat1_code = ""
cheat1_enable = false

cheat3_enable = "true"
cheat3_code = "80001002 0001;80001003 0001"

cheat2_desc = "Pick a value"
cheat2_code = "80001004 00??"

cheat4_desc = "Infinite lives"
cheat4_code = 80001005:0001
cheat4_enable = 1

cheat5_desc = "Search result"
cheat5_handler = "1"
cheat5_address = "4096"

cheat7_desc = "Handled by the core"
cheat7_code = "80001006 0001"
cheat7_handler = "0"
cheat8_desc = "Past the end"
cheat8_code = "80001007 0001"
"#;
        let file = CheatFile::parse(text, MIB4).unwrap();
        assert!(!file.has_unnamed());
        assert_eq!(
            names(&file),
            [
                ("Infinite lives", false, None),
                ("Pick a value", false, Some(16)),
                ("80001002 0001;80001003 0001", true, None),
                ("Infinite lives (2)", true, None),
                ("Search result", false, Some(23)),
                ("Handled by the core", false, None),
            ]
        );
        let lines = file.chosen(None).unwrap().lines().to_vec();
        assert_eq!(lines, ["80001002 0001", "80001003 0001", "80001005 0001"]);
        assert_eq!(
            chosen(&file, &["Infinite lives"]),
            Ok(vec!["D0001000 0000".to_owned(), "80001001 0063".to_owned()])
        );
        // RetroArch reads no cheats without a count.
        let none = CheatFile::parse("cheats = 0\ncheat0_code = \"80001000 0001\"", MIB4);
        assert!(none.unwrap().cheats().is_empty());
    }

    #[test]
    fn seeded_reader_incomplete_store_is_never_selected() {
        for sample in crate::reader_cases::samples() {
            let code = format!("81000000 {:04X}", sample as u16);
            let good = CheatFile::parse(&code, MIB4).unwrap();
            assert_eq!(
                good.chosen(None).unwrap().lines(),
                std::slice::from_ref(&code)
            );
            let short = &code[..1 + sample % (code.len() - 1)];
            assert!(CheatFile::parse(short, MIB4).is_err());
        }
    }
}
