// SPDX-License-Identifier: GPL-3.0-or-later

//! Find functions next to known code in strongly placed regions, never
//! crossing the cartridge boot boundary to bridge two unrelated programs.

use super::{
    Address, Basis, END, PADDING, REACH, Region, Spans,
    control::{Flow, JR_RA, classify},
    discovery::inside,
};
use std::collections::BTreeSet;

const BOOT_END: Address = 0x1000;
const DOUBLED: usize = 20;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Gap {
    Lead(Address),
    Between(Address, Address),
    Trail(Address, Address),
}

impl Region<'_> {
    fn bare(&self, pc: Address) -> bool {
        self.code(pc) == Some(JR_RA) && self.code(pc + 4) == Some(0)
    }

    // Some compilers leave a second return. Require at least twenty called
    // functions doing more than returning, and a duplicate after one in twenty.
    fn doubled(&self, ends: &Spans) -> bool {
        let (mut own, mut twice) = (0, 0);
        for (&start, &end) in ends {
            if self.starts[&start].called() && end - start > 8 && self.bare(end - 8) {
                own += 1;
                if self.bare(end)
                    && !self.ran_at.contains(&end)
                    && !self.starts.get(&end).is_some_and(|basis| basis.called())
                {
                    twice += 1;
                }
            }
        }
        own >= DOUBLED && twice * DOUBLED >= own
    }

    /// Branches into the middle of existing functions. A branch to a start
    /// can just be a tail call, so it doesn't count.
    fn enters(
        &self,
        start: Address,
        end: Address,
        before: Option<Address>,
        spans: &Spans,
    ) -> BTreeSet<Address> {
        let mut entered = BTreeSet::new();
        for pc in (start..end).step_by(4) {
            let (Flow::Branch(target) | Flow::Jump(target)) =
                classify(pc, self.code(pc).unwrap_or(0))
            else {
                continue;
            };
            if (start..end).contains(&target) {
                continue;
            }
            if let Some(other) = before
                .filter(|&b| b < target && target < start)
                .or_else(|| inside(spans, target))
            {
                entered.insert(other);
            }
        }
        entered
    }

    fn gap(&mut self, gap: Gap, mut before: Option<Address>, spans: &mut Spans) -> bool {
        if self.swept.contains(&gap) {
            return false;
        }
        let (mut at, end) = match gap {
            Gap::Lead(first) => {
                let floor = if first + self.delta >= BOOT_END {
                    BOOT_END - self.delta
                } else {
                    0
                };
                let mut back = first;
                while back > (first - REACH).max(floor).max(0) && self.valid(back - 4) {
                    back -= 4;
                }
                (back, first)
            }
            Gap::Between(at, end) | Gap::Trail(at, end) => (at, end),
        };
        let lead = matches!(gap, Gap::Lead(_));
        let trail = matches!(gap, Gap::Trail(..));
        let mut seek_return = lead;
        let mut chain = Vec::new();
        let mut dead = None;
        let mut padding = 0;
        let mut added = false;
        while at < end {
            let Some(word) = self.code(at) else {
                chain.clear();
                break;
            };
            if seek_return {
                seek_return = word != JR_RA;
                at += if seek_return { 4 } else { 8 };
                continue;
            }
            if self.twice && dead != Some(at - 8) && self.bare(at) && self.bare(at - 8) {
                before = None;
                padding = 0;
                dead = Some(at);
                at += 8;
                continue;
            }
            if word == 0 {
                padding += 4;
                if padding > PADDING {
                    if trail {
                        break;
                    }
                    if lead {
                        chain.clear();
                    }
                }
                at += 4;
                continue;
            }
            padding = 0;
            let tried = self.starts.contains_key(&at) || self.taken.contains(&at);
            let found = if tried {
                None
            } else {
                self.descend(at, end, &[])
            };
            let Some(body) = found.filter(|body| !body.ragged && body.ended) else {
                if trail {
                    break;
                }
                // Before the first known function require an unbroken row.
                seek_return = true;
                chain.clear();
                before = None;
                continue;
            };
            let entered = self.enters(at, body.end, before, spans);
            if !entered.is_empty() {
                if lead {
                    chain.clear();
                } else if let Some(previous) =
                    before.filter(|b| entered.len() == 1 && entered.contains(b))
                {
                    // A block of the preceding function after its return.
                    added |= self.roots.entry(previous).or_default().insert(at);
                } else {
                    before = None;
                }
            } else {
                // A later block in this gap can branch back into this one.
                spans.insert(at, body.end);
                before = Some(at);
                if lead {
                    chain.push(at);
                } else {
                    self.starts.insert(at, Basis::Swept);
                    added = true;
                }
            }
            at = body.end;
        }
        for start in chain {
            self.starts.insert(start, Basis::Swept);
            added = true;
        }
        if !added {
            self.swept.insert(gap);
        }
        added
    }

    fn sweep(&mut self) -> bool {
        if !self.strong {
            return false;
        }
        let ends = self.ends();
        let Some((&first, _)) = ends.first_key_value() else {
            return false;
        };
        if !self.twice && self.doubled(&ends) {
            // More calls can reveal a second return after an earlier sweep.
            // Retract that sweep and calls inferred from it, then try again.
            self.twice = true;
            let untrusted: Vec<_> = self
                .starts
                .iter()
                .filter_map(|(&start, basis)| (!basis.trusted()).then_some(start))
                .collect();
            for start in untrusted {
                self.remove(start);
                self.roots.remove(&start);
            }
            self.swept.clear();
            return true;
        }
        let mut spans = ends.clone();
        let mut added = self.gap(Gap::Lead(first), None, &mut spans);
        let mut previous = None;
        for (&start, &end) in &ends {
            if let Some((prev, at)) = previous {
                added |= self.gap(Gap::Between(at, start), Some(prev), &mut spans);
            }
            previous = Some((start, end));
        }
        let (before, at) = previous.unwrap();
        let mut last = (at + REACH).min(END);
        if at + self.delta <= BOOT_END {
            last = last.min(BOOT_END - self.delta);
        }
        added | self.gap(Gap::Trail(at, last), Some(before), &mut spans)
    }
}

pub(super) fn sweep(regions: &mut [Region<'_>]) -> bool {
    let mut changed = false;
    for region in regions {
        changed |= region.sweep();
    }
    changed
}
