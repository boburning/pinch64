// SPDX-License-Identifier: GPL-3.0-or-later

//! Carry a code map: where each function of one version is in another.
//!
//! Several things can say where a function starts: its own aligned words,
//! calls and pointers to it in aligned code, and its place between two
//! functions that are known. All that speak must agree. Its end must then
//! follow from equal words, or from its control flow and what comes next.

use super::{Flow, JR_RA, LUI, ORI, Versions, flow, linked_alike, written};
use crate::CodeMap;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write;
use std::ops::Range;

const J: u32 = 2;
const JAL: u32 = 3;
const SEGMENT: u32 = 0x8000_0000;
/// How far before a return a branch over it is looked for, in words.
const BRANCH_REACH: usize = 0x400;
/// How far before its other half the LUI of an address is looked for, in words.
const ADDRESS_REACH: usize = 64;

/// What says where a function starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Start {
    Aligned,
    Called,
    Pointed,
    Between,
}

impl Start {
    fn name(self) -> &'static str {
        match self {
            Self::Aligned => "aligned",
            Self::Called => "called",
            Self::Pointed => "pointed",
            Self::Between => "between",
        }
    }
}

#[derive(Clone, Debug)]
struct Carried {
    /// In words of the second version.
    start: usize,
    end: usize,
    /// Every word is the same but for the addresses in it.
    alike: bool,
    by: Vec<Start>,
}

const OUTSIDE: &str = "outside the memory file";
const SHARED: &str = "its place is shared with another function";
const EMPTY: &str = "nothing is there in the first version";
const UNKNOWN: &str = "nothing says where it starts";
const DISAGREE: &str = "the evidence for its start disagrees";
const CALLED_BEFORE: &str = "only the first version calls it there";
const NO_BOUNDARY: &str = "no function surely starts where it was found";
const REPLACED: &str = "another function may be where it was";
const NO_END: &str = "nothing says where it ends";
const TAKEN: &str = "another function was found in the same place";

/// A function of the first version, in words.
struct Function<'a> {
    name: &'a str,
    start: usize,
    end: usize,
}

/// The code map for the second version, and a report of every function.
pub fn carry_functions(versions: &Versions, map: &CodeMap) -> (String, Value) {
    let mut functions = Vec::new();
    for function in map.sections().iter().flat_map(|section| &section.functions) {
        // What is not in KSEG0 falls outside the memory file.
        let start = function.start.wrapping_sub(SEGMENT) as usize / 4;
        let size = function.size as usize / 4;
        let end = without_padding(&versions.from, start, start + size);
        functions.push(Function {
            name: &function.name,
            start,
            end,
        });
    }
    functions.sort_by_key(|function| (function.start, function.end));
    let found = find(versions, &functions);

    let mut listed = Vec::new();
    let (mut alike, mut changed) = (0, 0);
    let mut reasons = BTreeMap::new();
    let mut carried = Vec::new();
    for (function, found) in functions.iter().zip(found) {
        let from = address(function.start);
        match found {
            Ok(found) => {
                *(if found.alike {
                    &mut alike
                } else {
                    &mut changed
                }) += 1;
                let by: Vec<_> = found.by.iter().map(|by| by.name()).collect();
                listed.push(json!({
                    "name":function.name,"from":from,"to":address(found.start),
                    "size":4 * (found.end - found.start),"alike":found.alike,"start_by":by
                }));
                carried.push((found.start, found.end, function.name));
            }
            Err(reason) => {
                *reasons.entry(reason).or_insert(0) += 1;
                listed.push(json!({"name":function.name,"from":from,"left_out":reason}));
            }
        }
    }
    carried.sort_unstable();
    let report = json!({
        "format":"pinch64-carry-map","version":1,
        "functions":functions.len(),"alike":alike,"changed":changed,
        "left_out":reasons,"list":listed
    });
    (write(&carried), report)
}

fn address(word: usize) -> u32 {
    SEGMENT.wrapping_add(4 * word as u32)
}

fn write(carried: &[(usize, usize, &str)]) -> String {
    let mut text = String::from("# Carried from another version of the game.\n");
    let Some(first) = carried.first() else {
        return text + "section = []\n";
    };
    let end = carried.iter().map(|function| function.1).max().unwrap_or(0);
    let (low, size) = (address(first.0), 4 * (end - first.0));
    let _ = write!(
        text,
        "\n[[section]]\nname = \"carried\"\nvram = 0x{low:08X}\nsize = 0x{size:X}\nfunctions = [\n"
    );
    for &(start, end, name) in carried {
        // A JSON string is a TOML one, except that TOML has no bare DEL.
        let name = Value::from(name).to_string().replace('\u{7f}', "\\u007f");
        let (start, size) = (address(start), 4 * (end - start));
        let _ = writeln!(
            text,
            "  {{ name = {name}, vram = 0x{start:08X}, size = 0x{size:X} }},"
        );
    }
    text + "]\n"
}

fn find(versions: &Versions, functions: &[Function]) -> Vec<Result<Carried, &'static str>> {
    let finder = Finder::new(versions);
    let places = functions.iter().enumerate();
    let places = places.filter(|(_, function)| function.start < function.end);
    let shared = overlapping(places.map(|(index, at)| (at.start, at.end, index)));
    let mut found: Vec<_> = functions
        .iter()
        .enumerate()
        .map(|(index, function)| {
            if shared.contains(&index) {
                Err(SHARED)
            } else {
                finder.start(function)
            }
        })
        .collect();
    finder.reject(functions, &mut found);
    finder.ends(functions, &mut found);
    finder.between(functions, &mut found);
    take_apart(&mut found);
    found
}

/// Leave out what was found in one place with something else.
fn take_apart(found: &mut [Result<Carried, &'static str>]) {
    let places = found.iter().enumerate().filter_map(|(index, found)| {
        let found = found.as_ref().ok()?;
        Some((found.start, found.end, index))
    });
    for index in overlapping(places.collect::<Vec<_>>()) {
        found[index] = Err(TAKEN);
    }
}

/// The word of memory that a JAL calls.
fn target(word: u32) -> usize {
    (word & 0x03ff_ffff) as usize
}

/// Where the calls in aligned code say that their targets went, in words.
fn calls(versions: &Versions) -> HashMap<usize, Option<usize>> {
    let mut votes: HashMap<usize, HashMap<usize, usize>> = HashMap::new();
    for (word, aligned) in versions.aligned.iter().enumerate() {
        if let Some(aligned) = *aligned
            && let (from, to) = (versions.from[word], versions.to[aligned])
            && from >> 26 == JAL
            && to >> 26 == JAL
        {
            *votes
                .entry(target(from))
                .or_default()
                .entry(target(to))
                .or_default() += 1;
        }
    }
    let agreed = |votes: HashMap<usize, usize>| {
        let (&to, &most) = votes.iter().max_by_key(|&(_, &count)| count)?;
        // A call can be replaced by one of another function.
        votes
            .iter()
            .all(|(&other, &count)| other == to || most >= 3 * count)
            .then_some(to)
    };
    votes
        .into_iter()
        .map(|(from, votes)| (from, agreed(votes)))
        .collect()
}

struct Finder<'a> {
    versions: &'a Versions,
    calls: HashMap<usize, Option<usize>>,
    variables: HashMap<u32, u32>,
    /// What any JAL of each version calls.
    called: [HashSet<usize>; 2],
    /// The word of the first version that each word of the second aligns to.
    origins: HashMap<usize, usize>,
}

impl<'a> Finder<'a> {
    fn new(versions: &'a Versions) -> Self {
        let both = [&versions.from, &versions.to];
        let aligned = versions.aligned.iter().enumerate();
        Self {
            versions,
            calls: calls(versions),
            variables: versions.variables.iter().copied().collect(),
            called: both.map(|words| {
                let calls = words.iter().filter(|&&word| word >> 26 == JAL);
                calls.map(|&word| target(word)).collect()
            }),
            origins: aligned.filter_map(|(at, to)| Some(((*to)?, at))).collect(),
        }
    }

    /// Where a function starts. Its end is known if nothing in it changed.
    fn start(&self, function: &Function) -> Result<Carried, &'static str> {
        let (from, to) = (&self.versions.from, &self.versions.to);
        let (start, end) = (function.start, function.end);
        let body = from.get(start..end).ok_or(OUTSIDE)?;
        if body.iter().all(|&word| word == 0) {
            return Err(EMPTY);
        }
        let called = self.calls.get(&start).copied();
        let pointed = self.variables.get(&(4 * start as u32));
        let places = [
            (Start::Aligned, self.versions.aligned[start].map(Some)),
            (Start::Called, called),
            (
                Start::Pointed,
                pointed.map(|&to| to.is_multiple_of(4).then_some(to as usize / 4)),
            ),
        ];
        let mut by = Vec::new();
        let mut place = None;
        for (kind, said) in places {
            if let Some(said) = said {
                let said = said.ok_or(DISAGREE)?;
                if place.is_some_and(|place| place != said) {
                    return Err(DISAGREE);
                }
                place = Some(said);
                by.push(kind);
            }
        }
        let place = place.ok_or(UNKNOWN)?;
        if to.get(place).is_none_or(|&word| word == 0)
            || by == [Start::Aligned] && !after_return(to, place)
        {
            return Err(NO_BOUNDARY);
        }
        let alike = self.same(start..end, place);
        Ok(Carried {
            start: place,
            end: place + if alike { body.len() } else { 1 },
            alike,
            by,
        })
    }

    /// Whether these words are the same in the second version from `place`
    /// on, but for addresses. Those must not contradict what is known.
    fn same(&self, words: Range<usize>, place: usize) -> bool {
        words.zip(place..).all(|(word, at)| {
            let from = self.versions.from[word];
            let Some(&to) = self.versions.to.get(at) else {
                return false;
            };
            if linked_alike(from) != linked_alike(to) {
                return false;
            }
            match from >> 26 {
                J | JAL => match self.calls.get(&target(from)) {
                    Some(&known) => known == Some(target(to)),
                    None => true,
                },
                LUI => from == to || [from, to].iter().all(|lui| lui & 0xff00 == 0x8000),
                // Without the other half it is a constant or an offset.
                _ => match (
                    address_at(&self.versions.from, word),
                    address_at(&self.versions.to, at),
                ) {
                    (Some(before), Some(after)) => match self.variables.get(&before) {
                        Some(&known) => known == after,
                        None => !self.versions.contested.contains(&before),
                    },
                    _ => from == to,
                },
            }
        })
    }

    /// Leave out what only the first version calls: of several equal
    /// functions the second version may have kept another. What was found
    /// with it, by nothing but its words, goes with it.
    fn reject(&self, functions: &[Function], found: &mut [Result<Carried, &'static str>]) {
        let called = |side: usize, at: usize| self.called[side].contains(&at);
        let moved =
            |index: usize, place: &Carried| place.start.wrapping_sub(functions[index].start);
        let mut rejected = HashMap::new();
        for index in 0..found.len() {
            if let Ok(place) = &found[index]
                && called(0, functions[index].start)
                && !called(1, place.start)
            {
                rejected.insert(index, moved(index, place));
                found[index] = Err(CALLED_BEFORE);
            }
        }
        let forward = (1..found.len()).map(|index| (index - 1, index));
        let backward = (1..found.len()).rev().map(|index| (index, index - 1));
        for (beside, index) in forward.chain(backward) {
            if let Ok(place) = &found[index]
                && matches!(place.by[..], [Start::Aligned])
                && rejected.get(&beside) == Some(&moved(index, place))
            {
                rejected.insert(index, moved(index, place));
                found[index] = Err(CALLED_BEFORE);
            }
        }
    }

    /// Find where the functions end, or leave them out.
    fn ends(&self, functions: &[Function], found: &mut [Result<Carried, &'static str>]) {
        let starts = found.iter().flatten().map(|place| place.start);
        let starts: BTreeSet<usize> = starts.chain(self.called[1].iter().copied()).collect();
        for (function, found) in functions.iter().zip(found) {
            let Ok(place) = found else {
                continue;
            };
            let length = self.versions.to.len();
            let next = starts.range(place.start + 1..).next();
            let next = next.copied().unwrap_or(length).min(length);
            match self.end(function, place, next) {
                Ok(end) => place.end = end,
                Err(reason) => *found = Err(reason),
            }
        }
    }

    /// Where a function that starts at `place` ends, if something else starts
    /// at `next`.
    fn end(
        &self,
        function: &Function,
        place: &Carried,
        next: usize,
    ) -> Result<usize, &'static str> {
        let Versions {
            from, to, aligned, ..
        } = self.versions;
        let start = place.start;
        let nothing_until = |end: usize| {
            let rest = to.get(end..next);
            rest.is_some_and(|rest| rest.iter().all(|&word| word == 0))
        };
        // Control flow counts only if it gives the right end in the first
        // version. Otherwise the next function must follow at once.
        let closed = reach(from, function.start, function.end) == Some(function.end);
        if place.alike {
            return (closed || nothing_until(place.end))
                .then_some(place.end)
                .ok_or(NO_END);
        }
        let flow = closed.then(|| reach(to, start, next)).flatten();
        let last = aligned[function.end - 1].map(|last| last + 1);
        let end = flow.or(last.filter(|&last| nothing_until(last)));
        let end = end.ok_or(NO_END)?;
        if last.is_some_and(|last| last != end) {
            return Err(NO_END);
        }
        let body = function.start..function.end;
        // The words of a near copy align by their place. What speaks against
        // it, such as another offset, then decides.
        if place.by == [Start::Aligned] && alike_when_linked(&from[body.clone()], &to[start..]) {
            return Err(REPLACED);
        }
        // Most of both must be one function, and nothing in it another.
        // Returns, upper halves and stack accesses are in every function.
        let telling = |words: &[u32]| {
            let common = |word: u32| {
                matches!(word, 0 | JR_RA)
                    || word >> 26 == LUI
                    || word >> 26 > 7 && word >> 21 & 31 == 29
            };
            words.iter().filter(|&&word| !common(word)).count()
        };
        let most = telling(&from[body.clone()]).max(telling(&to[start..end]));
        let mut own = 0;
        for at in start..end {
            if let Some(&origin) = self.origins.get(&at) {
                if !body.contains(&origin) {
                    return Err(REPLACED);
                }
                own += usize::from(self.same(origin..origin + 1, at)) * telling(&to[at..=at]);
            }
        }
        if 2 * own <= most {
            return Err(REPLACED);
        }
        Ok(end)
    }

    /// Carry the functions between two known ones where the whole stretch is
    /// the same but for addresses.
    fn between(&self, functions: &[Function], found: &mut [Result<Carried, &'static str>]) {
        let known: Vec<usize> = (0..found.len()).filter(|&at| found[at].is_ok()).collect();
        for pair in known.windows(2) {
            let (Ok(before), Ok(after)) = (&found[pair[0]], &found[pair[1]]) else {
                continue;
            };
            let (from, to) = (functions[pair[0]].end, before.end);
            let stretch = from..functions[pair[1]].start;
            if after.start.checked_sub(to) != Some(stretch.len()) || !self.same(stretch, to) {
                continue;
            }
            for index in pair[0] + 1..pair[1] {
                if matches!(found[index], Err(UNKNOWN)) {
                    found[index] = Ok(Carried {
                        start: functions[index].start - from + to,
                        end: functions[index].end - from + to,
                        alike: true,
                        by: vec![Start::Between],
                    });
                }
            }
        }
    }
}

/// Whether the next word runs before this one takes effect.
fn delayed(word: u32) -> bool {
    match word >> 26 {
        0 => matches!(word & 63, 8 | 9),
        17 => (word >> 21) & 31 == 8,
        op => matches!(op, 1..=7 | 20..=23),
    }
}

/// The end of a function whose listed size may take in padding after it.
fn without_padding(words: &[u32], start: usize, end: usize) -> usize {
    let Some(body) = words.get(start..end) else {
        return end;
    };
    let zeros = body.iter().rev().take_while(|&&word| word == 0).count();
    let last = body.len() - zeros;
    let slot = zeros > 0 && last > 0 && delayed(body[last - 1]);
    if last == 0 {
        end
    } else {
        start + last + usize::from(slot)
    }
}

/// The physical address that an instruction's immediate completes, if its base
/// comes from a LUI shortly before, with or without an index added.
fn address_at(words: &[u32], at: usize) -> Option<u32> {
    let word = words[at];
    let mut bases = 1_u32 << ((word >> 21) & 31);
    for (back, &before) in words[..at].iter().rev().take(ADDRESS_REACH).enumerate() {
        let (base, target) = ((before >> 21) & 31, (before >> 16) & 31);
        // Of a return, this may be the delay slot.
        if before == JR_RA && back > 0 {
            return None;
        }
        if written(before).is_none_or(|register| bases & 1 << register == 0) {
            continue;
        }
        if before >> 26 == LUI {
            let half = match word >> 26 {
                ORI => word & 0xffff,
                _ => (word & 0xffff) as i16 as i32 as u32,
            };
            return (before & 0xff00 == 0x8000)
                .then(|| (before << 16).wrapping_add(half) & 0x1fff_ffff);
        }
        // ADDU.
        if before >> 26 != 0 || before & 63 != 33 {
            return None;
        }
        bases = 1 << base | 1 << target;
    }
    None
}

/// Whether `to` begins with these words but for fields that linking changes.
fn alike_when_linked(words: &[u32], to: &[u32]) -> bool {
    let mut pairs = words.iter().zip(to);
    words.len() <= to.len() && pairs.all(|(&from, &to)| linked_alike(from) == linked_alike(to))
}

/// Where a branch or jump leads, other than a call or by register.
fn leads(words: &[u32], at: usize) -> Option<usize> {
    let word = words[at];
    match word >> 26 {
        0 | JAL => None,
        J => Some(target(word)),
        _ if delayed(word) => (at + 1).checked_add_signed(isize::from(word as i16)),
        _ => None,
    }
}

/// Whether a return that no branch passes comes before this word, with no
/// more than padding between.
fn after_return(words: &[u32], at: usize) -> bool {
    let zeros = words[..at].iter().rev().take_while(|&&word| word == 0);
    let end = at - zeros.count();
    let Some(returns) = [1, 2].into_iter().find_map(|back| {
        let returns = end.checked_sub(back)?;
        (words[returns] == JR_RA && returns + 2 <= at).then_some(returns)
    }) else {
        return false;
    };
    (returns.saturating_sub(BRANCH_REACH)..returns)
        .filter_map(|before| leads(words, before))
        .all(|leads| leads <= returns || leads > at + BRANCH_REACH)
}

/// Where a function ends by its own control flow, up to `limit`: after the
/// first return or jump away that no branch before it passes. Nothing can be
/// said of a jump by a table.
fn reach(words: &[u32], start: usize, limit: usize) -> Option<usize> {
    let mut passed = start;
    for at in start..limit {
        let word = words[at];
        let away = matches!(flow(word), Flow::Away);
        if away && word >> 26 == 0 && word != JR_RA {
            return None;
        }
        passed = passed.max(leads(words, at).unwrap_or(0));
        if away && passed < at + 2 {
            return Some(at + 2).filter(|&end| end <= limit);
        }
    }
    None
}

/// The index of each place, given as start, end and index, that overlaps another.
fn overlapping(places: impl IntoIterator<Item = (usize, usize, usize)>) -> BTreeSet<usize> {
    let mut places: Vec<_> = places.into_iter().collect();
    places.sort_unstable();
    let mut overlapping = BTreeSet::new();
    let mut furthest = (0, 0);
    for (start, end, index) in places {
        if start < furthest.0 {
            overlapping.extend([furthest.1, index]);
        }
        furthest = furthest.max((end, index));
    }
    overlapping
}

#[cfg(test)]
mod tests;
