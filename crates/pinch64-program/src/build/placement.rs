// SPDX-License-Identifier: GPL-3.0-or-later

//! Place (PC, retired word) pairs, preserving multiple versions at one PC.
//! A delta is the signed difference image offset − guest address.

use super::{Address, Counts};
use crate::{Relocation, record::Pair};
use std::collections::{BTreeMap, HashMap, HashSet};

// Three different rare anchors among eight exact matches, at least nine
// in ten retired addresses between the anchors. A clean short run (three
// exact, one rare) is useful but too weak to justify sweeping nearby code.
const RARE: usize = 8;
// A joined memory file repeats resident code beside each earlier scene. An
// aligned block that occurred before adds places for its words, but doesn't
// make them common. The second limit bounds the search.
const BLOCK: usize = 256;
const PLACES: usize = 64;
const MISSES: usize = 8;
const RUN_GAP: Address = 0x10000;
const NEAR: Address = 0x20;
const PAIR: usize = 8;

pub(super) struct Image {
    pub words: Vec<u32>,
    offsets: HashMap<u32, Places>,
}

#[derive(Default)]
struct Places {
    offsets: Vec<Address>,
    /// How many of them lie in blocks that didn't occur before.
    distinct: usize,
}

impl Places {
    fn rare(&self) -> bool {
        self.distinct <= RARE && self.offsets.len() <= PLACES
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Hit {
    Exact,
    Relocated(Relocation),
}

impl Image {
    pub fn new(data: &[u8], counts: &Counts) -> Self {
        let mut words = Vec::with_capacity(data.len() / 4);
        // Keep up to one beyond the cutoff, so absent and common are distinct.
        let mut offsets: HashMap<_, _> = counts
            .keys()
            .map(|&(_, w)| (w, Places::default()))
            .collect();
        let mut blocks = HashSet::new();
        for block in data.chunks(BLOCK) {
            let first = blocks.insert(block);
            for bytes in block.as_chunks::<4>().0 {
                let word = u32::from_be_bytes(*bytes);
                if let Some(found) = offsets.get_mut(&word)
                    && found.rare()
                {
                    found.offsets.push((4 * words.len()) as Address);
                    found.distinct += usize::from(first);
                }
                words.push(word);
            }
        }
        Self { words, offsets }
    }

    pub fn at(&self, offset: Address) -> Option<u32> {
        let index = usize::try_from(offset).ok()?;
        if index & 3 != 0 {
            return None;
        }
        self.words.get(index / 4).copied()
    }

    pub fn absent(&self, word: u32) -> bool {
        self.offsets[&word].offsets.is_empty()
    }

    fn rare(&self, word: u32) -> bool {
        self.offsets[&word].rare()
    }

    pub fn holds(&self, offset: Address, word: u32) -> Option<Hit> {
        let stored = self.at(offset)?;
        if stored == word {
            return Some(Hit::Exact);
        }
        let kind = Relocation::FIELDS.into_iter().find(|&kind| {
            kind.mask(stored)
                .is_some_and(|mask| (stored ^ word) & !mask == 0)
        })?;
        // A different frame offset or literal isn't a relocation. Require
        // a preceding LUI that set the base register.
        if kind == Relocation::Lo16
            && !(1..=PAIR).any(|n| {
                self.at(offset - 4 * n as Address).is_some_and(|other| {
                    other >> 26 == 0x0f && other >> 16 & 31 == stored >> 21 & 31
                })
            })
        {
            return None;
        }
        Some(Hit::Relocated(kind))
    }
}

#[derive(Default)]
pub(super) struct Placement {
    pub placed: HashMap<Pair, Address>,
    pub weak: usize,
    pub strong: HashSet<Address>,
}

#[derive(Clone, Copy, Ord, PartialOrd, Eq, PartialEq)]
enum Rank {
    Reject,
    Weak,
    Strong,
}

struct Run {
    rank: Rank,
    exact: usize,
    delta: Address,
    pairs: Vec<Pair>,
}

struct Search<'a> {
    image: &'a Image,
    pcs: Vec<u32>,
    versions: BTreeMap<u32, Vec<u32>>,
    placement: Placement,
}

impl Search<'_> {
    fn run(&self, seed: usize, delta: Address) -> Option<Run> {
        let mut hits = Vec::new();
        let mut missed = Vec::new();
        let mut clean = true;
        // Search both directions from a rare word. At each address exact
        // matches displace tentative matches through relocation fields.
        for step in [1isize, -1] {
            let mut last = self.pcs[seed];
            let mut misses = 0;
            let mut index = if step == 1 {
                seed
            } else {
                seed.wrapping_sub(1)
            };
            while let Some(&pc) = self.pcs.get(index) {
                if Address::from(pc.abs_diff(last)) > RUN_GAP {
                    break;
                }
                index = index.wrapping_add_signed(step);
                let mut free = false;
                let before = hits.len();
                for &word in &self.versions[&pc] {
                    if self.placement.placed.contains_key(&(pc, word)) {
                        continue;
                    }
                    free = true;
                    match self.image.holds(Address::from(pc) + delta, word) {
                        Some(Hit::Exact) => {
                            hits.truncate(before);
                            hits.push((pc, word, true));
                            break;
                        }
                        Some(_) => hits.push((pc, word, false)),
                        None => {}
                    }
                }
                if hits.len() > before {
                    misses = 0;
                    last = pc;
                } else if free {
                    missed.push(pc);
                    clean &= pc.abs_diff(last) > 4;
                    misses += 1;
                    if misses > MISSES {
                        break;
                    }
                }
            }
        }
        hits.sort_unstable();
        let exact = hits.iter().filter(|h| h.2).count();
        let mut anchors = hits
            .iter()
            .enumerate()
            .filter_map(|(n, &(_, word, exact))| (exact && self.image.rare(word)).then_some(n));
        let mut first = anchors.next()?;
        let mut last = first;
        let mut distinct = HashSet::from([hits[first].1]);
        for n in anchors {
            last = n;
            distinct.insert(hits[n].1);
        }
        // Also keep contiguous common words outside the anchors, but only
        // where they are unambiguous across overlays.
        let joins = |n: usize, other: usize| {
            let (pc, _, exact) = hits[n];
            exact && self.versions[&pc].len() == 1 && pc.abs_diff(hits[other].0) == 4
        };
        while first > 0 && joins(first - 1, first) {
            first -= 1;
        }
        while last + 1 < hits.len() && joins(last + 1, last) {
            last += 1;
        }
        let between = missed
            .iter()
            .filter(|&&pc| hits[first].0 < pc && pc < hits[last].0)
            .count();
        let hits = &hits[first..=last];
        let addresses = hits.chunk_by(|a, b| a.0 == b.0).count();
        let rank = if between * 9 <= addresses && distinct.len() >= 3 && exact >= 8 {
            Rank::Strong
        } else if exact >= 3 && clean {
            Rank::Weak
        } else {
            Rank::Reject
        };
        Some(Run {
            rank,
            exact,
            delta,
            pairs: hits.iter().map(|&(pc, word, _)| (pc, word)).collect(),
        })
    }

    fn anchor(&mut self) {
        let mut sizes = HashMap::<_, usize>::new();
        for needed in [Rank::Strong, Rank::Weak] {
            for (seed, &pc) in self.pcs.iter().enumerate() {
                for &word in &self.versions[&pc] {
                    if self.placement.placed.contains_key(&(pc, word)) || !self.image.rare(word) {
                        continue;
                    }
                    // When runs tie, prefer the offset that holds more code so
                    // far, so that two copies of a program rarely share its
                    // parts. Then prefer the earliest.
                    let best = self.image.offsets[&word]
                        .offsets
                        .iter()
                        .filter_map(|offset| self.run(seed, offset - Address::from(pc)))
                        .max_by_key(|r| (r.rank, r.exact, sizes.get(&r.delta), -r.delta));
                    if let Some(run) = best
                        && run.rank >= needed
                    {
                        if run.rank == Rank::Strong {
                            self.placement.strong.insert(run.delta);
                        } else {
                            self.placement.weak += 1;
                        }
                        *sizes.entry(run.delta).or_default() += run.pairs.len();
                        self.placement
                            .placed
                            .extend(run.pairs.into_iter().map(|p| (p, run.delta)));
                    }
                }
            }
        }
    }

    fn fill(&mut self) {
        let placed = &mut self.placement.placed;
        let mut spans = HashMap::new();
        for (&(pc, _), &delta) in placed.iter() {
            let (low, high) = spans.entry(delta).or_insert((pc, pc));
            *low = (*low).min(pc);
            *high = (*high).max(pc);
        }
        let mut order: Vec<_> = spans
            .into_iter()
            .map(|(delta, (lo, hi))| (lo, hi, delta))
            .collect();
        order.sort_unstable();
        // A single version at a PC inside a placed span joins that section
        // if the image holds the exact word there.
        for &pc in &self.pcs {
            let &[word] = self.versions[&pc].as_slice() else {
                continue;
            };
            if placed.contains_key(&(pc, word)) {
                continue;
            }
            for &(lo, hi, delta) in &order {
                if lo > pc {
                    break;
                }
                if hi >= pc && self.image.at(Address::from(pc) + delta) == Some(word) {
                    placed.insert((pc, word), delta);
                    break;
                }
            }
        }
        // Finally let an adjacent relocated word join its placed neighbor.
        for (n, &pc) in self.pcs.iter().enumerate() {
            let &[word] = self.versions[&pc].as_slice() else {
                continue;
            };
            if placed.contains_key(&(pc, word)) {
                continue;
            }
            for &near in &self.pcs[n.saturating_sub(1)..(n + 2).min(self.pcs.len())] {
                if Address::from(near.abs_diff(pc)) <= NEAR
                    && let Some(&delta) = self.versions[&near]
                        .iter()
                        .find_map(|&w| placed.get(&(near, w)))
                    && self.image.holds(Address::from(pc) + delta, word).is_some()
                {
                    placed.insert((pc, word), delta);
                    break;
                }
            }
        }
    }
}

pub(super) fn place(image: &Image, counts: &Counts) -> Placement {
    let mut versions = BTreeMap::<_, Vec<_>>::new();
    for &(pc, word) in counts.keys() {
        versions.entry(pc).or_default().push(word);
    }
    let pcs = versions.keys().copied().collect();
    let mut search = Search {
        image,
        versions,
        pcs,
        placement: Placement::default(),
    };
    search.anchor();
    search.fill();
    search.placement
}
