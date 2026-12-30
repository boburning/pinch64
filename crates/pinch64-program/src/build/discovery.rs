// SPDX-License-Identifier: GPL-3.0-or-later

//! Extend from observed starts to a fixed point. A retired pair can suggest
//! a start, but cannot split a better-supported function. A switch can take
//! back such a start (or one added by sweeping) when its jump table emerges.

use super::{Address, Basis, END, LONGEST, PADDING, REACH, Region, Spans, control::FRAME};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound::{Excluded, Unbounded};

const TABLE: usize = 3;
/// How far a table's lowest case can lie past the end of the code reached so
/// far. The cases of a switch follow its jump, and tables farther on are those
/// of other code or are data. The room is deliberate: 64 bytes also lost real
/// functions that only the table of a neighbor reveals.
const CASES: Address = 0x2000;

fn next(ordered: &[Address], start: Address) -> Option<Address> {
    ordered
        .get(ordered.partition_point(|&v| v <= start))
        .copied()
}

pub(super) fn inside(spans: &Spans, target: Address) -> Option<Address> {
    let (&start, &end) = spans.range(..target).next_back()?;
    (target < end).then_some(start)
}

impl Region<'_> {
    fn bound(&self, start: Address, next: Option<Address>) -> Address {
        let mut limit = (start + LONGEST).min(END);
        if !self.strong {
            limit = limit.min(self.high + PADDING);
        }
        next.map_or(limit, |after| limit.min(after))
    }

    fn dynamic_bound(&self, start: Address) -> Address {
        self.bound(
            start,
            self.starts
                .range((Excluded(start), Unbounded))
                .next()
                .map(|(&at, _)| at),
        )
    }

    pub(super) fn ends(&self) -> Spans {
        let mut ends = BTreeMap::new();
        let (mut firm, mut ordered) = (None, None);
        for (&start, &basis) in self.starts.iter().rev() {
            let next = if basis == Basis::Retired {
                ordered
            } else {
                firm
            };
            if let Some(body) = self.functions.get(&start) {
                ends.insert(start, body.end.min(self.bound(start, next)));
            }
            if basis != Basis::Retired {
                firm = Some(start);
            }
            ordered = Some(start);
        }
        ends
    }

    pub(super) fn remove(&mut self, start: Address) {
        self.starts.remove(&start);
        self.functions.remove(&start);
        self.done.remove(&start);
    }

    /// Find runs of addresses that point inside the same function. An
    /// address of a frame-opening instruction is evidence of another start.
    fn tables(&mut self, start: Address, end: Address, bound: Address) -> BTreeSet<Address> {
        let words = &self.image.words;
        let named = self.named.get_or_insert_with(|| {
            let extra = REACH.max(2 * (self.high - self.low));
            let first = ((self.low - REACH + self.delta) / 4).max(0) as usize;
            let last = words
                .len()
                .min(((self.high + extra + self.delta) / 4) as usize);
            let near = (self.low - REACH)..(self.high + REACH);
            let mut found: Vec<_> = words[first..last]
                .iter()
                .enumerate()
                .filter_map(|(n, &word)| {
                    let address = Address::from(word);
                    (address & 3 == 0 && near.contains(&address)).then_some((address, n + first))
                })
                .collect();
            found.sort_unstable();
            found
        });
        let begin = named.partition_point(|&(word, _)| word <= start);
        let mut indices = Vec::new();
        if let Some(named) = &self.named {
            for &(pc, index) in &named[begin..] {
                if pc >= bound {
                    break;
                }
                if self.valid(pc) && self.code(pc).unwrap() >> 15 != FRAME {
                    indices.push(index);
                }
            }
        }
        indices.sort_unstable();
        indices
            .chunk_by(|a, b| *a + 1 == *b)
            .filter(|row| {
                let first = row.iter().map(|&i| Address::from(words[i])).min();
                row.len() >= TABLE && first.unwrap() <= end + CASES
            })
            .flat_map(|row| row.iter().map(|&i| Address::from(words[i])))
            .collect()
    }

    fn join_tables(&mut self, start: Address, end: Address, bound: Address) -> bool {
        let named = self.tables(start, end, bound);
        let Some(&last) = named.last() else {
            return false;
        };
        let swept: Vec<_> = self
            .starts
            .range((start + 1)..=last)
            .filter_map(|(&at, &basis)| {
                matches!(basis, Basis::Retired | Basis::Swept).then_some(at)
            })
            .collect();
        for &at in &swept {
            self.remove(at);
        }
        self.taken.extend(swept.iter().copied());
        let roots = self.roots.entry(start).or_default();
        let previous = roots.len();
        roots.extend(named);
        if swept.is_empty() && roots.len() == previous {
            return false;
        }
        self.done.remove(&start);
        true
    }

    /// A retired word not reached so far may be a switch case. Start a
    /// descent at the first word in each row: later words can be delay slots.
    /// Otherwise give uncovered code a tentative start of its own.
    fn adopt(&mut self) -> bool {
        let mut ends = self.ends();
        let firm: Spans = ends
            .iter()
            .filter_map(|(&start, &end)| {
                (self.starts[&start] != Basis::Retired).then_some((start, end))
            })
            .collect();
        let held: Vec<_> = self
            .starts
            .iter()
            .filter_map(|(&at, &basis)| {
                (basis == Basis::Retired && inside(&firm, at).is_some()).then_some(at)
            })
            .collect();
        if !held.is_empty() {
            for start in held {
                self.remove(start);
            }
            return true;
        }
        let mut changed = false;
        let mut n = 0;
        while n < self.retired.len() {
            let pc = self.retired[n];
            n += 1;
            if let Some((&start, _)) = self.starts.range(..=pc).next_back() {
                if pc == start || ends.get(&start).is_some_and(|&end| pc < end) {
                    continue;
                }
                let bound = self.dynamic_bound(start);
                if pc < bound && self.functions.get(&start).is_some_and(|body| body.indirect) {
                    let roots = self.roots.entry(start).or_default();
                    changed |= roots.insert(pc);
                    while n < self.retired.len() && self.retired[n] < bound {
                        if self.retired[n] != self.retired[n - 1] + 4 {
                            changed |= roots.insert(self.retired[n]);
                        }
                        n += 1;
                    }
                    continue;
                }
            }
            self.starts.insert(pc, Basis::Retired);
            self.done.remove(&pc);
            let bound = self.dynamic_bound(pc);
            if let Some(body) = self.descend(pc, bound, &[]) {
                ends.insert(pc, body.end.min(bound));
                self.functions.insert(pc, body);
            }
            changed = true;
        }
        changed
    }
}

/// Identify the section a call lands in. A JAL from an unlinked image can
/// name the link address instead of the load address. Prefer the caller's
/// own section; otherwise require an unambiguous destination.
fn route(regions: &[Region<'_>], from: usize, target: Address, sure: bool) -> Option<usize> {
    let source = &regions[from];
    if (source.low..source.high).contains(&target) {
        return Some(from);
    }
    if !sure && source.linked {
        return None;
    }
    let mut holding = regions
        .iter()
        .enumerate()
        .filter_map(|(id, r)| (r.low..r.high).contains(&target).then_some(id));
    if let Some(first) = holding.next() {
        return holding.next().is_none().then_some(first);
    }
    (source.strong && (source.low - REACH..source.high + REACH).contains(&target)).then_some(from)
}

pub(super) fn grow(regions: &mut [Region<'_>]) {
    loop {
        let mut changed = false;
        let spans: Vec<_> = regions.iter().map(Region::ends).collect();
        for id in 0..regions.len() {
            // Snapshot boundaries for the round. Recompute only the bodies
            // whose bounds or jump-table roots have changed.
            let starts = &regions[id].starts;
            let ordered: Vec<_> = starts.keys().copied().collect();
            let firm: Vec<_> = ordered
                .iter()
                .copied()
                .filter(|at| starts[at] != Basis::Retired)
                .collect();
            let called: Vec<_> = firm
                .iter()
                .copied()
                .filter(|at| starts[at].called())
                .collect();
            for &start in &ordered {
                let region = &mut regions[id];
                let Some(&basis) = region.starts.get(&start) else {
                    continue;
                };
                let stops = if basis == Basis::Retired {
                    &ordered
                } else {
                    &firm
                };
                let bound = region.bound(start, next(stops, start));
                let roots: Vec<_> = region
                    .roots
                    .get(&start)
                    .into_iter()
                    .flat_map(|set| set.range(..bound).copied())
                    .collect();
                if region
                    .done
                    .get(&start)
                    .is_some_and(|(b, r)| *b == bound && *r == roots)
                {
                    continue;
                }
                let body = region.descend(start, bound, &roots);
                region.done.insert(start, (bound, roots));
                let Some(mut body) = body else {
                    region.functions.remove(&start);
                    continue;
                };
                let calls = std::mem::take(&mut body.calls);
                if body.indirect {
                    let bound = region.bound(start, next(&called, start));
                    changed |= region.join_tables(start, body.end, bound);
                }
                region.functions.insert(start, body);
                let trusted = basis.trusted();
                for (target, sure) in calls {
                    let Some(to) = route(regions, id, target, sure) else {
                        continue;
                    };
                    let dest = &mut regions[to];
                    if target & 3 != 0
                        || dest.starts.contains_key(&target)
                        || !trusted && inside(&spans[to], target).is_some()
                    {
                        continue;
                    }
                    if dest
                        .descend(target, target + LONGEST, &[])
                        .is_some_and(|b| !b.ragged)
                    {
                        dest.starts.insert(target, Basis::Call { trusted });
                        changed = true;
                    }
                }
            }
        }
        for region in regions.iter_mut() {
            changed |= region.adopt();
        }
        if !changed {
            break;
        }
    }
}
