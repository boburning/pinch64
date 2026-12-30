// SPDX-License-Identifier: GPL-3.0-or-later

//! Compare function starts to an independent decompilation key (A1).
//! A fixed-address match takes precedence over a relocatable module. When
//! one image offset occurs at several addresses, only the lowest placed
//! module start counts. A repeat still contributes its library name.

use crate::{
    CodeMap, Function, Relocation, Section, Verdict, big_endian,
    input::lower_hex,
    map::Match,
    parse_json,
    record::unsigned,
    share::{Percent, fraction},
};
use anyhow::{Result, anyhow, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

const WORDS: usize = 8;
const PLAIN: usize = 4;
const KINDS: [&str; 5] = [
    "call",
    "call_in_code",
    "call_elsewhere",
    "retired",
    "after_function",
];

struct Entry {
    at: u32,
    words: Vec<u32>,
    masks: Vec<u32>,
    name: Option<String>,
    library: bool,
}

struct Module {
    functions: Vec<Entry>,
    extent: u64,
    placeable: bool,
}

/// Keys contain authored evidence. No key is produced or certified here.
pub struct MapKey {
    functions: Vec<Entry>,
    modules: Vec<Module>,
}

fn entries(list: &[Value], module: bool) -> Result<Vec<Entry>> {
    let role = if module { "a module" } else { "the key" };
    let field = if module { "offset" } else { "vram" };
    let address = if module {
        "an offset of a module"
    } else {
        "an address of the key"
    };
    let mut result: Vec<Entry> = Vec::new();
    for entry in list {
        let malformed = || anyhow!("an entry of {role} is malformed");
        let object = entry.as_object().ok_or_else(malformed)?;
        ensure!(
            object.contains_key(field)
                && object.contains_key("words")
                && (!module || object.contains_key("fields")),
            malformed()
        );
        ensure!(
            object.keys().all(|k| k == field
                || matches!(k.as_str(), "words" | "library" | "name")
                || module && k == "fields"),
            "an entry of {role} has a member the format does not read"
        );
        let at: u32 = unsigned(&entry[field], address)?;
        ensure!(at.is_multiple_of(4), "{address} is not word aligned");
        let length = if module { "1 to 8" } else { "at most 8" };
        let words = entry["words"]
            .as_array()
            .filter(|w| w.len() <= WORDS && !(module && w.is_empty()))
            .ok_or_else(|| anyhow!("an entry of {role} has no list of {length} words"))?;
        let words: Vec<u32> = words
            .iter()
            .map(|v| {
                v.as_str()
                    .filter(|s| s.len() == 8 && lower_hex(s))
                    .and_then(|s| u32::from_str_radix(s, 16).ok())
                    .ok_or_else(|| {
                        anyhow!("a word of the key is not 8 lowercase hexadecimal digits")
                    })
            })
            .collect::<Result<_>>()?;
        let mut masks = Vec::new();
        if module {
            let fields = entry["fields"]
                .as_array()
                .filter(|f| f.len() == words.len())
                .ok_or_else(|| anyhow!("an entry of a module has no field for each word"))?;
            for (field, &word) in fields.iter().zip(&words) {
                let mask = if field == "" {
                    0
                } else {
                    let kind = field
                        .as_str()
                        .and_then(|s| Relocation::parse(s).ok())
                        .filter(|kind| *kind != Relocation::Data)
                        .ok_or_else(|| {
                            anyhow!("a field of a module is not a relocation of a code word")
                        })?;
                    // A listed field cannot relax a different instruction.
                    kind.mask(word).unwrap_or(0)
                };
                masks.push(mask);
            }
        }
        ensure!(
            u64::from(at) + 4 * words.len() as u64 <= 1 << 32,
            "the words of an entry of {role} pass the last address"
        );
        let name = object
            .get("name")
            .map(|v| {
                v.as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .ok_or_else(|| anyhow!("a name of the key is not a string with text"))
            })
            .transpose()?;
        let library = object
            .get("library")
            .map(|v| {
                v.as_bool()
                    .ok_or_else(|| anyhow!("a library mark of the key is not true or false"))
            })
            .transpose()?
            .unwrap_or(false);
        if let Some(prev) = result.last() {
            if module {
                ensure!(
                    prev.at < at,
                    "a module is not in ascending order of offset without repeats"
                );
            } else {
                ensure!(
                    (prev.at, &prev.words) < (at, &words),
                    "the key is not in ascending order without repeats"
                );
            }
        }
        result.push(Entry {
            at,
            words,
            masks,
            name,
            library,
        });
    }
    Ok(result)
}

impl Module {
    fn read(value: &Value) -> Result<Self> {
        let functions = value["functions"]
            .as_array()
            .ok_or_else(|| anyhow!("a module of the key has no list of functions"))?;
        ensure!(
            value.as_object().unwrap().len() == 1,
            "a module of the key has a member the format does not read"
        );
        let functions = entries(functions, true)?;
        let extent = functions
            .iter()
            .map(|f| u64::from(f.at) + 4 * f.words.len() as u64)
            .max()
            .ok_or_else(|| anyhow!("a module of the key lists no function"))?;
        let plain: HashSet<_> = functions
            .iter()
            .flat_map(|f| f.words.iter().zip(&f.masks))
            .filter_map(|(&word, &mask)| (word != 0 && mask == 0).then_some(word))
            .collect();
        Ok(Self {
            functions,
            extent,
            placeable: plain.len() >= PLAIN,
        })
    }

    fn placed(&self, image: &[u8], base: i64, delta: i64) -> bool {
        self.placeable
            && base >= 0
            && base + self.extent as i64 <= 1 << 32
            && self.functions.iter().all(|f| {
                let Ok(offset) = usize::try_from(base + i64::from(f.at) + delta) else {
                    return false;
                };
                let Some(data) = image.get(offset..).and_then(|d| d.get(..4 * f.words.len()))
                else {
                    return false;
                };
                data.as_chunks::<4>()
                    .0
                    .iter()
                    .zip(&f.words)
                    .zip(&f.masks)
                    .all(|((&bytes, &word), &mask)| (u32::from_be_bytes(bytes) ^ word) & !mask == 0)
            })
    }
}

impl MapKey {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let value = parse_json(bytes).map_err(|e| anyhow!("key: {e}"))?;
        let version = value["version"].as_u64();
        ensure!(
            value["format"] == "pinch64-map-key" && matches!(version, Some(1 | 2)),
            "not a version 1 or 2 map key"
        );
        let map = value.as_object().unwrap();
        ensure!(
            map.keys()
                .all(|k| matches!(k.as_str(), "format" | "version" | "functions")
                    || version == Some(2) && k == "modules")
                && (version == Some(2) || map.contains_key("functions")),
            "the key has a member the format does not read"
        );
        ensure!(
            map.contains_key("functions") || map.contains_key("modules"),
            "the key has neither functions nor modules"
        );
        let list = |name: &str| match map.get(name) {
            None => Ok(&[][..]),
            Some(v) => v
                .as_array()
                .map(Vec::as_slice)
                .ok_or_else(|| anyhow!("the key has no list of {name}")),
        };
        let fixed = list("functions")?;
        let modules = list("modules")?
            .iter()
            .map(Module::read)
            .collect::<Result<Vec<_>>>()?;
        let functions = entries(fixed, false)?;
        ensure!(
            !functions.is_empty() || !modules.is_empty(),
            "the key lists no function"
        );
        Ok(Self { functions, modules })
    }
}

type Fit = (usize, usize);

/// Index the unmasked prefix, including the mask in each edge. Thousands
/// of entries can have identical prologues. Branch depth is bounded by 8.
#[derive(Default)]
struct Prefix {
    next: HashMap<(u32, u32), Prefix>,
    ends: Vec<Fit>,
}

impl Prefix {
    fn index(modules: &[Module]) -> Self {
        let mut root = Self::default();
        for (m, module) in modules.iter().enumerate() {
            for (f, entry) in module.functions.iter().enumerate() {
                let mut node = &mut root;
                for (&word, &mask) in entry.words.iter().zip(&entry.masks) {
                    node = node.next.entry((word & !mask, mask)).or_default();
                }
                node.ends.push((m, f));
            }
        }
        root
    }

    fn fits(&self, bytes: &[u8], found: &mut Vec<Fit>) {
        found.extend_from_slice(&self.ends);
        let Some((word, rest)) = bytes.split_first_chunk::<4>() else {
            return;
        };
        let stored = u32::from_be_bytes(*word);
        if let Some(next) = self.next.get(&(stored, 0)) {
            next.fits(rest, found);
        }
        for kind in Relocation::FIELDS {
            if let Some(mask) = kind.mask(stored)
                && let Some(next) = self.next.get(&(stored & !mask, mask))
            {
                next.fits(rest, found);
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    AddressOnly,
    Masked,
    Exact,
}

fn matched(function: &Function, section: &Section, entry: &Entry, image: &[u8]) -> Option<Hit> {
    if entry.words.is_empty() {
        return Some(Hit::AddressOnly);
    }
    let mut hit = Hit::Exact;
    for (n, &word) in entry.words.iter().enumerate() {
        match section.holds(function.start + 4 * n as u32, word, image)? {
            Match::Exact => {}
            Match::Masked => hit = Hit::Masked,
            Match::Unverified => return None,
        }
    }
    Some(hit)
}

struct Start<'a> {
    function: &'a Function,
    section: &'a Section,
    hits: Vec<(usize, Hit)>,
    fits: bool,
    placed: Vec<Fit>,
}

fn starts(map: &CodeMap) -> Result<Vec<Start<'_>>> {
    let mut starts = Vec::new();
    let mut places = HashSet::new();
    for section in map.sections() {
        for function in &section.functions {
            ensure!(
                function
                    .basis
                    .as_deref()
                    .is_none_or(|kind| KINDS.contains(&kind)),
                "a function has a basis the builder does not write"
            );
            ensure!(
                places.insert((section.delta(), function.start)),
                "two functions of the map start at one place"
            );
            starts.push(Start {
                function,
                section,
                hits: vec![],
                fits: false,
                placed: vec![],
            });
        }
    }
    ensure!(!starts.is_empty(), "the map lists no function");
    Ok(starts)
}

fn placeholder(name: &str) -> bool {
    let Some((pc, offset)) = name.strip_prefix("func_").and_then(|s| s.split_once('_')) else {
        return false;
    };
    [pc, offset]
        .iter()
        .all(|s| s.len() == 8 && s.bytes().all(|c| matches!(c,b'0'..=b'9'|b'A'..=b'F')))
}

#[derive(Default, Serialize)]
struct LibraryNames {
    library: usize,
    named: usize,
    right: usize,
    wrong: usize,
    unknown: usize,
    not_reported: usize,
}

impl LibraryNames {
    fn record(&mut self, entry: &Entry, reported: Option<&Vec<&str>>) {
        if !entry.library {
            return;
        }
        self.library += 1;
        let Some(expected) = &entry.name else {
            return;
        };
        self.named += 1;
        let Some(names) = reported else {
            self.not_reported += 1;
            return;
        };
        let mut given = names
            .iter()
            .copied()
            .filter(|name| !placeholder(name))
            .peekable();
        if given.peek().is_none() {
            self.unknown += 1;
        } else if given.any(|name| name != expected) {
            self.wrong += 1;
        } else {
            self.right += 1;
        }
    }
}

#[derive(Default, Clone, Copy)]
struct Figure {
    reported: usize,
    counted: usize,
    absent: usize,
}

impl Figure {
    fn value(self) -> Value {
        let mut result =
            json!({"reported":self.reported,"counted":self.counted,"absent":self.absent});
        fraction(
            &mut result,
            "absent_share",
            self.absent as u128,
            self.counted as u128,
        );
        result
    }
}

fn recall(result: &mut Value, found: usize, functions: usize) {
    result["found"] = found.into();
    result["functions"] = functions.into();
    fraction(result, "recall", found as u128, functions as u128);
}

impl MapKey {
    /// An offset maps to a fixed-address match (None) or the lowest
    /// (guest address, start index) for which an entire module is placed.
    fn locate(
        &self,
        starts: &mut [Start<'_>],
        image: &[u8],
    ) -> HashMap<usize, Option<(u32, usize)>> {
        let mut by_address = HashMap::<_, Vec<_>>::new();
        for (i, entry) in self.functions.iter().enumerate() {
            by_address.entry(entry.at).or_default().push(i);
        }
        let prefix = Prefix::index(&self.modules);
        let mut winners = HashMap::new();
        let mut placements = HashMap::new();
        for (i, start) in starts.iter_mut().enumerate() {
            let pc = start.function.start;
            if let Some(entries) = by_address.get(&pc) {
                for &entry in entries {
                    if let Some(hit) =
                        matched(start.function, start.section, &self.functions[entry], image)
                    {
                        start.hits.push((entry, hit));
                    }
                }
            }
            let Some(offset) = start.section.offset(pc) else {
                continue;
            };
            if !start.hits.is_empty() {
                winners.insert(offset, None);
                continue;
            }
            if self.modules.is_empty() {
                continue;
            }
            let Some(data) = image.get(offset..) else {
                continue;
            };
            let mut fits = Vec::new();
            prefix.fits(data, &mut fits);
            start.fits = !fits.is_empty();
            let delta = start.section.delta().unwrap();
            for (m, f) in fits {
                let module = &self.modules[m];
                let base = i64::from(pc) - i64::from(module.functions[f].at);
                if *placements
                    .entry((m, base, delta))
                    .or_insert_with(|| module.placed(image, base, delta))
                {
                    start.placed.push((m, f));
                }
            }
            if !start.placed.is_empty() {
                // None sorts first: a fixed-address match always wins.
                let winner = winners.entry(offset).or_insert(Some((pc, i)));
                *winner = (*winner).min(Some((pc, i)));
            }
        }
        winners
    }

    /// Report accuracy and recall by place. A positive address-only count
    /// makes the verdict unscored, even if the diagnostic absent share is low.
    pub fn check(
        &self,
        map: &CodeMap,
        image: &[u8],
        threshold: &str,
        listed: usize,
    ) -> Result<(Verdict, Value)> {
        let limit = Percent::parse(threshold)?;
        big_endian(image)?;
        let mut starts = starts(map)?;
        let winners = self.locate(&mut starts, image);
        let mut kinds = BTreeMap::<&str, Figure>::new();
        let mut fixed = HashMap::<usize, Vec<&str>>::new();
        let mut placed = HashMap::<Fit, Vec<&str>>::new();
        let mut used = HashSet::new();
        let mut absent = Vec::new();
        let (mut address_only, mut masked) = (0, 0);
        let (mut in_modules, mut unsupported, mut ambiguous, mut repeated) = (0, 0, 0, 0);
        for (index, start) in starts.iter().enumerate() {
            let f = start.function;
            let kind = kinds
                .entry(f.basis.as_deref().unwrap_or("unstated"))
                .or_default();
            kind.reported += 1;
            let mut present = !start.hits.is_empty();
            if present {
                for &(entry, _) in &start.hits {
                    fixed.entry(entry).or_default().push(&f.name);
                }
                if start.hits.iter().all(|h| h.1 == Hit::AddressOnly) {
                    address_only += 1;
                } else if !start.hits.iter().any(|h| h.1 == Hit::Exact) {
                    masked += 1;
                }
            } else if start.fits {
                let offset = start.section.offset(f.start).unwrap();
                match winners.get(&offset).copied() {
                    Some(Some((_, winner))) => {
                        let candidates = &starts[winner].placed;
                        // A correct name for one ambiguous interpretation
                        // isn't evidence against the other interpretation.
                        let named = candidates.iter().any(|&(m, j)| {
                            self.modules[m].functions[j].name.as_ref() == Some(&f.name)
                        });
                        for &(m, j) in candidates {
                            let entry = &self.modules[m].functions[j];
                            let names = placed.entry((m, j)).or_default();
                            if !named || entry.name.as_ref() == Some(&f.name) {
                                names.push(&f.name);
                            }
                            if winner == index {
                                used.insert((
                                    m,
                                    f.start - entry.at,
                                    start.section.delta().unwrap(),
                                ));
                            }
                        }
                        if winner != index {
                            repeated += 1;
                            continue;
                        }
                        present = true;
                        in_modules += 1;
                        ambiguous += usize::from(candidates.len() > 1);
                    }
                    Some(None) => {
                        repeated += 1;
                        continue;
                    }
                    None => unsupported += 1,
                }
            }
            kind.counted += 1;
            if !present {
                kind.absent += 1;
                absent.push(f.start);
            }
        }
        let mut names = LibraryNames::default();
        for (i, entry) in self.functions.iter().enumerate() {
            names.record(entry, fixed.get(&i));
        }
        for (m, module) in self.modules.iter().enumerate() {
            for (i, entry) in module.functions.iter().enumerate() {
                names.record(entry, placed.get(&(m, i)));
            }
        }
        let reported = starts.len();
        let counted = reported - repeated;
        let passes =
            (absent.len() as u128) * 100_000_000 <= limit.0 * counted as u128 && names.wrong == 0;
        let verdict = Verdict::new(passes, address_only == 0);
        let mut result = Figure {
            reported,
            counted,
            absent: absent.len(),
        }
        .value();
        let mut key = json!({});
        recall(&mut key, fixed.len(), self.functions.len());
        let mut modules = Value::Null;
        if !self.modules.is_empty() {
            modules = json!({
                "modules":self.modules.len(),"unplaceable":self.modules.iter().filter(|m|!m.placeable).count(),
                "placements":used.len(),"placed":used.iter().map(|p|p.0).collect::<HashSet<_>>().len(),
                "starts":in_modules,"fit_unsupported":unsupported,"repeated":repeated,"ambiguous":ambiguous,
            });
            recall(
                &mut modules,
                placed.len(),
                self.modules.iter().map(|m| m.functions.len()).sum(),
            );
        }
        let stated = starts.iter().any(|s| s.function.basis.is_some());
        let elsewhere = kinds.get("call_elsewhere").copied().unwrap_or_default();
        let without = Figure {
            reported: reported - elsewhere.reported,
            counted: counted - elsewhere.counted,
            absent: absent.len() - elsewhere.absent,
        };
        let kinds = stated.then(|| {
            kinds
                .into_iter()
                .map(|(k, v)| (k, v.value()))
                .collect::<BTreeMap<_, _>>()
        });
        let facts = json!({"format":"pinch64-map-key-check","version":2,"verdict":verdict,
            "threshold_percent":threshold,"by_address_only":address_only,"through_relocation":masked,
            "kinds":kinds,"without_call_elsewhere":stated.then(||without.value()),
            "key":key,"library_names":names,"modules":modules});
        result
            .as_object_mut()
            .unwrap()
            .extend(facts.as_object().unwrap().clone());
        if listed > 0 {
            absent.sort_unstable();
            result["lowest_absent"] = json!(
                absent
                    .iter()
                    .take(listed)
                    .map(|pc| format!("0x{pc:08x}"))
                    .collect::<Vec<_>>()
            );
        }
        Ok((verdict, result))
    }
}
