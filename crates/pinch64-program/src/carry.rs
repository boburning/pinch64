// SPDX-License-Identifier: GPL-3.0-or-later

//! Where an address of one version of a game is in another version.
//!
//! The inputs are main memory of both versions, taken while each runs. Code
//! that both hold is aligned first. Instruction pairs that form the same
//! variable's address in aligned code then say where that variable went. An
//! address without such evidence is left out with the reason, not guessed.
//! Nothing here knows a game, and no symbols are read.

mod cheats;
mod functions;

pub use cheats::carry_cheats;
pub use functions::carry_functions;

use anyhow::{Result, ensure};
use std::collections::{HashMap, HashSet};

/// Words that must agree, once in each version, to align code.
const WINDOW: usize = 12;
/// Fewer changes of value, or nonzero words, in a window say too little.
const VARIETY: usize = 8;
/// How far after a LUI its other half is looked for, in words.
const PAIR_REACH: usize = 24;
/// A function returns this soon after any part of it that aligns, in words.
const RETURN_REACH: usize = 64;
/// The widest stretch between two known variables that is carried with them.
/// Wider ones hold large tables and heaps, where nothing vouches for a part.
const GAP: u32 = 0x4000;
/// The longest repeat that is looked for where aligned code ends, in words.
const SHIFT: isize = 24;
const MAX_MEMORY: usize = 8 << 20;
const JR_RA: u32 = 0x03e0_0008;
const ORI: u32 = 13;
const LUI: u32 = 15;

/// What an address was carried by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Evidence {
    /// It is in or next to code that both versions hold.
    Code,
    /// Code that both versions hold forms this very address.
    Reference,
    /// The nearest known variables on both sides moved by the same distance.
    Neighbors,
    /// Equal contents surround it, and a nearest known variable moved alike.
    Contents,
}

impl Evidence {
    pub fn name(self) -> &'static str {
        match self {
            Self::Code => "code",
            Self::Reference => "reference",
            Self::Neighbors => "neighbors",
            Self::Contents => "contents",
        }
    }
}

/// Why an address was not carried.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LeftOut {
    OutsideMemory,
    /// No known variable on one of its sides.
    Edge,
    /// The nearest known variables moved by different distances.
    NeighborsDisagree,
    /// They agree, but are too far apart.
    NeighborsFar,
    /// Equal contents contradict what the known variables say.
    ContentsDisagree,
}

impl LeftOut {
    pub fn name(self) -> &'static str {
        match self {
            Self::OutsideMemory => "outside the memory file",
            Self::Edge => "no known variable on one side",
            Self::NeighborsDisagree => "nearest known variables moved by different distances",
            Self::NeighborsFar => "nearest known variables are too far away",
            Self::ContentsDisagree => "equal contents moved unlike the nearest known variables",
        }
    }
}

/// Correspondence of two versions' main memory.
pub struct Versions {
    from: Vec<u32>,
    to: Vec<u32>,
    /// The word of the second version that each word of the first aligns to.
    aligned: Vec<Option<usize>>,
    /// The words of the second version that one of the first aligns to.
    taken: Vec<bool>,
    /// Whether each word is in or next to aligned code.
    code: Vec<bool>,
    /// The words of the first version that hold the low half of an address.
    low_halves: HashSet<usize>,
    /// Physical addresses of known variables in both versions, in order.
    variables: Vec<(u32, u32)>,
    /// Those that aligned code puts at several places of the second version.
    contested: HashSet<u32>,
}

impl Versions {
    /// Compare big-endian memory from physical address zero.
    pub fn compare(from: &[u8], to: &[u8]) -> Result<Self> {
        let words = |memory: &[u8]| -> Result<Vec<u32>> {
            ensure!(
                !memory.is_empty() && memory.len().is_multiple_of(4) && memory.len() <= MAX_MEMORY,
                "expected a memory file of whole words, up to 8 MiB"
            );
            let (words, _) = memory.as_chunks::<4>();
            Ok(words.iter().map(|word| u32::from_be_bytes(*word)).collect())
        };
        let (from, to) = (words(from)?, words(to)?);
        let aligned = align(&from, &to);
        let mut taken = vec![false; to.len()];
        for &at in aligned.iter().flatten() {
            taken[at] = true;
        }
        let mut low_halves = HashSet::new();
        address_pairs(&from, |(_, low), _| _ = low_halves.insert(low));
        let (variables, contested) = variables(&from, &to, &aligned);
        Ok(Self {
            code: code(&aligned, &from),
            variables,
            contested,
            from,
            to,
            aligned,
            taken,
            low_halves,
        })
    }

    /// How many variables are known in both versions.
    pub fn variables(&self) -> usize {
        self.variables.len()
    }

    /// How many words align.
    pub fn aligned_words(&self) -> usize {
        self.aligned.iter().flatten().count()
    }

    /// Carry one physical byte address.
    pub fn carry(&self, address: u32) -> Result<(u32, Evidence), LeftOut> {
        let (to, evidence) = self.find(address)?;
        let word = (to >> 2) as usize;
        match self.taken.get(word) {
            None => Err(LeftOut::OutsideMemory),
            // What is there is known to be something else.
            Some(true) if evidence == Evidence::Neighbors => Err(LeftOut::ContentsDisagree),
            Some(_) => Ok((to, evidence)),
        }
    }

    /// A word of the first version that may be an instruction.
    fn instruction(&self, word: usize) -> Option<u32> {
        (*self.aligned.get(word)?).map(|_| self.from[word])
    }

    fn find(&self, address: u32) -> Result<(u32, Evidence), LeftOut> {
        let word = (address >> 2) as usize;
        let aligned = *self.aligned.get(word).ok_or(LeftOut::OutsideMemory)?;
        let aligned = aligned.map(|to| 4 * to as u32 + (address & 3));
        if let Some(to) = aligned
            && self.code[word]
        {
            return Ok((to, Evidence::Code));
        }
        let above = self.variables.partition_point(|&(from, _)| from <= address);
        let below = above.checked_sub(1).map(|index| self.variables[index]);
        if let Some((from, to)) = below
            && from == address
        {
            return Ok((to, Evidence::Reference));
        }
        let above = self.variables.get(above).copied();
        let distance = |(from, to): (u32, u32)| to.wrapping_sub(from);
        if let Some(to) = aligned {
            let moved = Some(to.wrapping_sub(address));
            return if moved == below.map(distance) || moved == above.map(distance) {
                Ok((to, Evidence::Contents))
            } else {
                Err(LeftOut::ContentsDisagree)
            };
        }
        let (Some(below), Some(above)) = (below, above) else {
            return Err(LeftOut::Edge);
        };
        if distance(below) != distance(above) {
            Err(LeftOut::NeighborsDisagree)
        } else if above.0 - below.0 > GAP {
            Err(LeftOut::NeighborsFar)
        } else {
            Ok((address.wrapping_add(distance(below)), Evidence::Neighbors))
        }
    }
}

/// A word without the fields that differ when the same code is linked to
/// other addresses: jump targets, and immediates that can be half an address.
fn linked_alike(word: u32) -> u32 {
    let base = (word >> 21) & 31;
    match word >> 26 {
        2 | 3 => word & 0xfc00_0000,
        LUI => word & 0xffff_0000,
        // Offsets from $sp are a frame's layout, and from $zero a constant.
        // 47 is CACHE.
        8 | 9 | 13 | 24 | 25 | 32..=46 | 48..=63 if base != 29 && base != 0 => word & 0xffff_0000,
        _ => word,
    }
}

/// Windows that occur once, with where.
fn unique_windows(words: &[u32]) -> HashMap<&[u32], Option<usize>> {
    let mut found = HashMap::new();
    let mut varied = 0;
    let mut nonzero = 0;
    let changes = |at: usize| usize::from(at == 0 || words[at] != words[at - 1]);
    for end in 0..words.len() {
        varied += changes(end);
        nonzero += usize::from(words[end] != 0);
        if let Some(gone) = end.checked_sub(WINDOW) {
            varied -= changes(gone);
            nonzero -= usize::from(words[gone] != 0);
        }
        if end + 1 >= WINDOW && varied >= VARIETY && nonzero >= VARIETY {
            let start = end + 1 - WINDOW;
            found
                .entry(&words[start..=end])
                .and_modify(|at| *at = None)
                .or_insert(Some(start));
        }
    }
    found
}

/// Words of the first version that match as many of the second.
struct Stretch {
    start: usize,
    end: usize,
    /// Where `start` is in the second version.
    at: usize,
}

fn align(from: &[u32], to: &[u32]) -> Vec<Option<usize>> {
    let from: Vec<u32> = from.iter().map(|&word| linked_alike(word)).collect();
    let to: Vec<u32> = to.iter().map(|&word| linked_alike(word)).collect();
    let stretches = stretches(&from, &to);
    // Code that repeats itself can match at more than one distance. A word is
    // aligned only if nothing else claims it or what it aligns to.
    let mut claims = vec![Claim::None; from.len()];
    let mut targets = vec![Claim::None; to.len()];
    for stretch in &stretches {
        for (word, at) in (stretch.start..stretch.end).zip(stretch.at..) {
            claims[word].add(at);
            targets[at].add(word);
        }
    }
    for stretch in &stretches {
        other_ends(&from, &to, stretch, |word, at| {
            claims[word].add(at);
            targets[at].add(word);
        });
    }
    let aligned = claims.iter().enumerate().map(|(word, claim)| match claim {
        Claim::One(at) if targets[*at] == Claim::One(word) => Some(*at),
        _ => None,
    });
    aligned.collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Claim {
    None,
    One(usize),
    Many,
}

impl Claim {
    fn add(&mut self, other: usize) {
        *self = match *self {
            Self::None => Self::One(other),
            Self::One(one) if one == other => Self::One(one),
            _ => Self::Many,
        };
    }
}

/// Windows that both versions hold once, joined where they overlap, and
/// drawn out on both sides for as long as the words agree.
fn stretches(from: &[u32], to: &[u32]) -> Vec<Stretch> {
    let there = unique_windows(to);
    let mut matches: Vec<(usize, usize)> = unique_windows(from)
        .into_iter()
        .filter_map(|(window, at)| Some((at?, (*there.get(window)?)?)))
        .collect();
    matches.sort_unstable();
    let mut stretches: Vec<Stretch> = Vec::new();
    for (start, at) in matches {
        match stretches.last_mut() {
            Some(last)
                if start <= last.end && at.checked_sub(last.at) == Some(start - last.start) =>
            {
                last.end = start + WINDOW;
            }
            _ => stretches.push(Stretch {
                start,
                end: start + WINDOW,
                at,
            }),
        }
    }
    // How far each distance is drawn out, since one stretch can take in others.
    let mut reached = HashMap::new();
    stretches.retain_mut(|stretch| {
        let reached = reached
            .entry(stretch.at.wrapping_sub(stretch.start))
            .or_insert(0);
        if stretch.end <= *reached {
            return false;
        }
        // One zero word is a NOP, more may be unused memory.
        let same = |word: Option<usize>, at: Option<usize>| {
            let (word, at) = (from.get(word?)?, to.get(at?)?);
            (word == at).then_some(*word)
        };
        loop {
            let (word, at) = (stretch.end, stretch.at + stretch.end - stretch.start);
            stretch.end += match same(Some(word), Some(at)) {
                Some(0) if same(Some(word + 1), Some(at + 1)).is_some_and(|word| word != 0) => 2,
                Some(1..) => 1,
                _ => break,
            };
        }
        loop {
            let back = |words| {
                (
                    stretch.start.checked_sub(words),
                    stretch.at.checked_sub(words),
                )
            };
            let (one, two) = (back(1), back(2));
            let words = match same(one.0, one.1) {
                Some(0) if same(two.0, two.1).is_some_and(|word| word != 0) => 2,
                Some(1..) => 1,
                _ => break,
            };
            stretch.start -= words;
            stretch.at -= words;
        }
        *reached = stretch.end;
        true
    });
    stretches
}

/// Where a stretch ends, one version may only have one repeat more than the
/// other. Call `claim` with the words that a little shift explains as well,
/// if it also explains what comes after the end.
fn other_ends(from: &[u32], to: &[u32], stretch: &Stretch, mut claim: impl FnMut(usize, usize)) {
    let length = stretch.end - stretch.start;
    let (last, last_at) = (stretch.end as isize - 1, (stretch.at + length) as isize - 1);
    let (first, first_at) = (stretch.start as isize, stretch.at as isize);
    let same = |word: isize, at: isize| {
        let (word, at) = (usize::try_from(word).ok()?, usize::try_from(at).ok()?);
        (from.get(word)? == to.get(at)?).then_some((word, at))
    };
    for (edge, edge_at, onward) in [(last, last_at, 1), (first, first_at, -1)] {
        for shift in (-SHIFT..=SHIFT).filter(|&shift| shift != 0) {
            let at = edge_at + shift;
            if same(edge + onward, at + onward).is_some() {
                (0..length as isize)
                    .map_while(|step| same(edge - step * onward, at - step * onward))
                    .for_each(|(word, at)| claim(word, at));
            }
        }
    }
}

/// Whether each word is aligned and a function returns after it, in the same
/// stretch with one distance or soon after that.
fn code(aligned: &[Option<usize>], from: &[u32]) -> Vec<bool> {
    let mut code = vec![false; aligned.len()];
    let mut end = aligned.len();
    let mut next_return = usize::MAX;
    for word in (0..aligned.len()).rev() {
        let distance = |word: usize| aligned[word].map(|to| to.wrapping_sub(word));
        if word + 1 < end && distance(word) != distance(word + 1) {
            end = word + 1;
        }
        // The instruction after the return still belongs to it.
        if word > 0 && from[word - 1] == JR_RA {
            next_return = word;
        }
        code[word] = aligned[word].is_some() && next_return < end.saturating_add(RETURN_REACH);
    }
    code
}

/// The general register that an instruction writes, other than a link.
fn written(word: u32) -> Option<u32> {
    let (selector, target, other) = ((word >> 21) & 31, (word >> 16) & 31, (word >> 11) & 31);
    match word >> 26 {
        0 => Some(other),
        // MFC0, DMFC0, MFC1, DMFC1 and CFC1.
        16 | 17 if selector <= 2 => Some(target),
        // Immediates, loads, and LL, LLD, LD, SC and SCD.
        8..=15 | 24..=27 | 32..=39 | 48 | 52 | 55 | 56 | 60 => Some(target),
        _ => None,
    }
}

/// What control flow after an instruction's delay slot leaves of a register.
enum Flow {
    Next,
    /// A call, which keeps only the registers that its callee saves.
    Call,
    Away,
}

fn flow(word: u32) -> Flow {
    let (base, target) = ((word >> 21) & 31, (word >> 16) & 31);
    match (word >> 26, word & 63) {
        (0, 8) | (2, _) => Flow::Away,
        (4 | 20, _) if base == target => Flow::Away,
        (0, 9) | (3, _) => Flow::Call,
        (1, _) if target & 16 != 0 => Flow::Call,
        _ => Flow::Next,
    }
}

/// Whether a branch skips its delay slot when it is not taken.
fn likely(word: u32) -> bool {
    match word >> 26 {
        1 => (word >> 16) & 2 != 0,
        17 => (word >> 21) & 31 == 8 && (word >> 16) & 2 != 0,
        op => matches!(op, 20..=23),
    }
}

/// Call `found` with the two instructions that form each KSEG0 address, and
/// its physical form.
fn address_pairs(words: &[u32], mut found: impl FnMut((usize, usize), u32)) {
    for (high, &lui) in words.iter().enumerate() {
        if lui >> 26 != LUI || !(0x8000..=0x8080).contains(&(lui & 0xffff)) {
            continue;
        }
        let register = (lui >> 16) & 31;
        let saved = matches!(register, 16..=23 | 28..=30);
        let ends = |word| match flow(word) {
            Flow::Next => false,
            Flow::Call => !saved,
            Flow::Away => true,
        };
        // A LUI in a delay slot is followed by what is at the target. After a
        // likely branch that is not taken it did not run.
        if high > 0 && (ends(words[high - 1]) || likely(words[high - 1])) {
            continue;
        }
        for (low, &word) in (high + 1..).zip(&words[high + 1..]).take(PAIR_REACH - 1) {
            if (word >> 21) & 31 == register
                && matches!(word >> 26, 8 | 9 | ORI | 32..=46 | 48..=63)
            {
                let half = if word >> 26 == ORI {
                    word & 0xffff
                } else {
                    (word & 0xffff) as i16 as i32 as u32
                };
                found((high, low), (lui << 16).wrapping_add(half) & 0x1fff_ffff);
            }
            if written(word) == Some(register) || low > high + 1 && ends(words[low - 1]) {
                break;
            }
        }
    }
}

/// The known variables, and those on which aligned code disagrees.
fn variables(
    from: &[u32],
    to: &[u32],
    aligned: &[Option<usize>],
) -> (Vec<(u32, u32)>, HashSet<u32>) {
    let mut there = HashMap::new();
    address_pairs(to, |pair, address| _ = there.insert(pair, address));
    let mut votes: HashMap<u32, HashMap<u32, usize>> = HashMap::new();
    address_pairs(from, |(high, low), address| {
        // An ORI makes a constant, such as a color, more often than an address.
        if from[low] >> 26 == ORI {
            return;
        }
        if let (Some(other_high), Some(other_low)) = (aligned[high], aligned[low])
            && let Some(&other) = there.get(&(other_high, other_low))
            && other_low.wrapping_sub(other_high) == low - high
        {
            *votes.entry(address).or_default().entry(other).or_default() += 1;
        }
    });
    let mut variables = Vec::new();
    let mut contested = HashSet::new();
    for (address, votes) in votes {
        let Some((&other, &most)) = votes.iter().max_by_key(|&(_, &count)| count) else {
            continue;
        };
        // One variable of this version can be two in the other.
        if votes
            .iter()
            .all(|(&address, &count)| address == other || most >= 3 * count)
        {
            variables.push((address, other));
        } else {
            contested.insert(address);
        }
    }
    variables.sort_unstable();
    (variables, contested)
}

#[cfg(test)]
mod tests;
