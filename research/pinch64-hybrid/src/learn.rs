// SPDX-License-Identifier: GPL-3.0-or-later

//! Choose what to compile while the guest runs. The input is a sample of the
//! words that were interpreted and the memory of that moment. No map, symbol
//! or address of any game is known.
//!
//! A region is what the control flow reaches from sampled words without
//! following a call, as one run of addresses. It only has to be likely code:
//! every entry still compares the whole region with live memory, and any
//! guess gives the same guest as the interpreter.

use crate::native::Function;
use crate::region::{Kind, branch_target, kind};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;
use std::ops::Range;

#[cfg(test)]
mod tests;

/// Bytes that the flow can go from a sampled word, to either side. Data that
/// looks like code can go on without a return, and one compiler gets a whole
/// region: the 4,096 words that this allows take it about 16 seconds. A longer
/// function is chosen in parts.
const REACH: u32 = 4 * 2048;

/// Versions of the code at one start. A region with data that keeps changing
/// would otherwise be compiled for as long as the guest runs, and every one
/// is compared on entry. One of thirteen commercial games loaded 14 different
/// pieces of code at one address in two minutes, so leave ample room.
const VERSIONS: usize = 128;

/// How often sampled words ran, and in which of the guest's fields.
struct Heat {
    count: u64,
    first: u64,
    last: u64,
}

#[derive(Clone)]
struct Region {
    start: u32,
    words: Vec<u32>,
}

impl Region {
    fn from_line(line: &str) -> Option<Self> {
        // Eight hex digits per word plus separator, and the initial PC.
        if line.len() > 9 + 9 * (2 * REACH / 4) as usize {
            return None;
        }
        let function = Function::from_line(line)?;
        if !(function.in_kseg0() || function.mapped()) || function.to_line() != line {
            return None;
        }
        let (start, words) = function.into_exact()?;
        // Leave room for the exclusive end in the learner's address space.
        start.checked_add(4 * words.len() as u32)?;
        Some(Self { start, words })
    }

    fn end(&self) -> u32 {
        self.start + 4 * self.words.len() as u32
    }

    fn holds(&self, other: &Self) -> bool {
        self.start <= other.start && other.end() <= self.end() && {
            let from = (other.start - self.start) as usize / 4;
            self.words[from..from + other.words.len()] == other.words
        }
    }
}

/// A plan for the compiler, hottest code first.
#[derive(Default)]
pub struct Lesson {
    pub plan: String,
    pub functions: usize,
    pub words: usize,
}

#[derive(Default)]
pub struct Learner {
    heat: HashMap<(u32, u32), Heat>,
    /// Everything ever chosen, by its start, and the most words in one.
    known: BTreeMap<u32, Vec<Region>>,
    longest: usize,
}

impl Learner {
    fn full(&self, start: u32) -> bool {
        self.known.get(&start).is_some_and(|v| v.len() >= VERSIONS)
    }

    fn remember(&mut self, region: Region) {
        self.longest = self.longest.max(region.words.len());
        self.known.entry(region.start).or_default().push(region);
    }

    /// Restore choice history only. Heat belongs to the new session.
    pub fn from_plan(plan: &str) -> Option<Self> {
        let mut learner = Self::default();
        for line in plan.strip_suffix('\n')?.split('\n') {
            let region = Region::from_line(line)?;
            if learner.full(region.start) {
                return None;
            }
            learner.remember(region);
        }
        Some(learner)
    }

    /// Merge against the latest published history. A concurrent learner may
    /// already have chosen some of these words or filled the version limit.
    pub fn additions(&mut self, lessons: &[String]) -> Option<String> {
        let mut added = String::new();
        for line in lessons.iter().rev().flat_map(|plan| plan.lines()) {
            let region = Region::from_line(line)?;
            if self.full(region.start) || self.knows(&region) {
                continue;
            }
            self.remember(region);
            writeln!(added, "{line}").unwrap();
        }
        Some(added)
    }

    /// Add interpreted (PC, word) pairs with their counts from one field.
    pub fn sample(&mut self, field: u64, words: impl IntoIterator<Item = ((u32, u32), u64)>) {
        for (pair, count) in words {
            let heat = self.heat.entry(pair).or_insert(Heat {
                count: 0,
                first: field,
                last: field,
            });
            heat.count += count;
            heat.last = field;
        }
    }

    /// Choose up to `lessons` parts of about `limit` words of code each, the
    /// most used for its length first. It must have run in two fields or more,
    /// so that a game's single start-up work does not go first. Counts halve
    /// each time, so that code of an earlier scene gives way.
    pub fn choose(&mut self, rdram: &[u8], lessons: usize, limit: usize) -> Vec<Lesson> {
        let heat = &self.heat;
        // The last word seen at an address that goes through the TLB. Only
        // the sample knows what is there. The last page of each segment is
        // left out: the compiler takes no function that ends there.
        let mut mapped: HashMap<u32, (u64, u32)> = HashMap::new();
        for (&(pc, word), heat) in heat {
            if matches!(pc, 0..0x7fff_f000 | 0xc000_0000..0xffff_f000) {
                let last = mapped.entry(pc).or_default();
                *last = (*last).max((heat.last, word));
            }
        }
        let live = |pc: u32| match pc >> 29 {
            4 => {
                let at = (pc & 0x1fff_ffff) as usize;
                Some(u32::from_be_bytes(*rdram.get(at..)?.first_chunk()?))
            }
            // The compiler leaves KSEG1 to the interpreter.
            5 => None,
            _ => mapped.get(&pc).map(|&(_, word)| word),
        };
        let seeds: BTreeMap<_, _> = heat
            .iter()
            .filter(|((pc, word), _)| live(*pc) == Some(*word))
            .map(|((pc, _), heat)| (*pc, heat))
            .collect();
        let mut chosen: Vec<_> = regions(seeds.keys().copied(), live)
            .into_iter()
            .filter_map(|region| {
                if self.full(region.start) || self.knows(&region) {
                    return None;
                }
                let ran = seeds.range(region.start..region.end());
                let (mut count, mut first, mut last) = (0, u64::MAX, 0);
                for (_, heat) in ran {
                    count += heat.count;
                    first = first.min(heat.first);
                    last = last.max(heat.last);
                }
                (first < last).then_some((count, region))
            })
            .collect();
        // The compiler's time follows the length, so what counts is how much a
        // word saves.
        chosen.sort_by(|(a, x), (b, y)| {
            let worth = |count: u64, other: &Region| u128::from(count) * other.words.len() as u128;
            worth(*b, x).cmp(&worth(*a, y)).then(x.start.cmp(&y.start))
        });
        self.heat.retain(|_, heat| {
            heat.count /= 2;
            heat.count != 0
        });
        let mut plans: Vec<Lesson> = Vec::new();
        for (_, region) in chosen {
            // A long region goes alone, or it would never go.
            let room = plans
                .iter_mut()
                .position(|lesson| lesson.words + region.words.len() <= limit);
            let lesson = match room {
                Some(at) => &mut plans[at],
                None if plans.len() < lessons => {
                    plans.push(Lesson::default());
                    plans.last_mut().expect("just added")
                }
                None => continue,
            };
            lesson.functions += 1;
            lesson.words += region.words.len();
            write!(lesson.plan, "{:08x} ", region.start).unwrap();
            for (at, word) in region.words.iter().enumerate() {
                let comma = if at == 0 { "" } else { "," };
                write!(lesson.plan, "{comma}{word:08x}").unwrap();
            }
            lesson.plan.push('\n');
            self.remember(region);
        }
        plans
    }

    /// Whether the same words at the same addresses were chosen before, alone
    /// or within a longer region. More interpretation of them is no reason to
    /// compile them again: a word can always need the reference machine.
    fn knows(&self, region: &Region) -> bool {
        let first = region.start.saturating_sub(4 * self.longest as u32);
        self.known
            .range(first..=region.start)
            .flat_map(|(_, regions)| regions)
            .any(|known| known.holds(region))
    }
}

/// Runs of addresses that the flow reaches from the seeds. Those that overlap
/// become one, unless that is longer than one walk can be.
fn regions(seeds: impl Iterator<Item = u32>, live: impl Fn(u32) -> Option<u32>) -> Vec<Region> {
    let mut reached = BTreeSet::new();
    let mut spans: Vec<Range<u32>> = Vec::new();
    for seed in seeds {
        if !reached.contains(&seed) {
            spans.push(walk(seed, &live, &mut reached));
        }
    }
    spans.sort_unstable_by_key(|span| span.start);
    let mut merged: Vec<Range<u32>> = Vec::new();
    for span in spans {
        match merged.last_mut() {
            Some(last)
                if span.start < last.end && span.end.max(last.end) - last.start <= 2 * REACH =>
            {
                last.end = last.end.max(span.end);
            }
            _ => merged.push(span),
        }
    }
    let mut regions = Vec::new();
    for span in merged {
        // A hole is a word that memory or the sample does not have.
        let mut region: Option<Region> = None;
        for pc in span.step_by(4) {
            match (live(pc), &mut region) {
                (Some(word), Some(region)) => region.words.push(word),
                (Some(word), none) => {
                    *none = Some(Region {
                        start: pc,
                        words: vec![word],
                    });
                }
                (None, region) => regions.extend(region.take()),
            }
        }
        regions.extend(region);
    }
    regions
}

/// Everything within one function that `seed` can go to, as one span. Joins
/// what an earlier seed reached.
fn walk(seed: u32, live: &impl Fn(u32) -> Option<u32>, reached: &mut BTreeSet<u32>) -> Range<u32> {
    const RETURN_FROM_EXCEPTION: u32 = 0x4200_0018;
    let mut span = seed..seed + 4;
    let mut open = vec![seed];
    while let Some(pc) = open.pop() {
        // A function does not cross into another segment.
        let near = pc >> 29 == seed >> 29 && pc.abs_diff(seed) < REACH;
        let Some(word) = live(pc).filter(|_| near) else {
            continue;
        };
        span = span.start.min(pc)..span.end.max(pc + 4);
        if !reached.insert(pc) {
            continue;
        }
        let next = pc.wrapping_add(4);
        match kind(word) {
            Kind::Plain => open.push(next),
            Kind::Refused => {
                if word != RETURN_FROM_EXCEPTION && !reserved(word) {
                    open.push(next);
                }
            }
            transfer => {
                // The slot belongs to the function even where a transfer
                // leaves it for good. Its own flow is the transfer's.
                if live(next).is_some() {
                    span.end = span.end.max(next + 4);
                    reached.insert(next);
                }
                if transfer == Kind::Branch {
                    open.push(branch_target(pc, word));
                }
                if returns(word) {
                    open.push(next.wrapping_add(4));
                }
            }
        }
    }
    span
}

/// Opcodes that this CPU does not have. Code never goes on through one.
fn reserved(word: u32) -> bool {
    matches!(word >> 26, 0x13 | 0x1c..=0x1f | 0x33 | 0x3b)
}

/// Whether the flow can go on after the slot of a transfer.
fn returns(word: u32) -> bool {
    match word >> 26 {
        0 => word & 63 == 9,
        2 => false,
        // BEQ of a register with itself.
        4 => word >> 21 & 31 != word >> 16 & 31,
        _ => true,
    }
}
