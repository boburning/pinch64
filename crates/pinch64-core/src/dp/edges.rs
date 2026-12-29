// SPDX-License-Identifier: GPL-3.0-or-later

//! A queue of scheduled edges that can move later together.
//!
//! Other RDRAM traffic delays the RDP's work, and each DPC write moves every
//! edge still ahead. A long list keeps thousands of them, and its microcode
//! writes to the DPC as often. So the queue holds one sum for all edges that
//! have moved, and adds it where they are read.

use std::collections::VecDeque;

/// A scheduled change at one or more ticks.
pub(super) trait Edge: Copy {
    /// The same `ticks` later, modulo 2^64.
    fn later(self, ticks: u64) -> Self;
}

/// Edges in guest order. Reading and comparing them shows their real ticks.
/// So does storing a clone, the only thing that a snapshot stores.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub(super) struct Edges<T> {
    held: VecDeque<T>,
    /// How many leading edges are held at their real ticks. The others are held
    /// `moved` ticks early.
    #[serde(skip)]
    settled: usize,
    #[serde(skip)]
    moved: u64,
}

impl<T: Edge> Clone for Edges<T> {
    fn clone(&self) -> Self {
        self.iter().collect()
    }
}

impl<T> Default for Edges<T> {
    fn default() -> Self {
        Self::from_iter([])
    }
}

impl<T> FromIterator<T> for Edges<T> {
    fn from_iter<I: IntoIterator<Item = T>>(edges: I) -> Self {
        Self {
            held: edges.into_iter().collect(),
            settled: 0,
            moved: 0,
        }
    }
}

impl<T: Edge> Edges<T> {
    pub(super) fn len(&self) -> usize {
        self.held.len()
    }

    fn real(&self, at: usize, held: T) -> T {
        if at < self.settled {
            held
        } else {
            held.later(self.moved)
        }
    }

    #[inline]
    pub(super) fn get(&self, at: usize) -> Option<T> {
        self.held.get(at).map(|&held| self.real(at, held))
    }

    pub(super) fn front(&self) -> Option<T> {
        self.get(0)
    }

    pub(super) fn back(&self) -> Option<T> {
        self.get(self.len().checked_sub(1)?)
    }

    pub(super) fn iter(&self) -> impl ExactSizeIterator<Item = T> + '_ {
        let held = self.held.iter().enumerate();
        held.map(|(at, &held)| self.real(at, held))
    }

    /// The first position at which `before` does not hold. It must hold for all
    /// edges before that and for none after.
    pub(super) fn partition_point(&self, before: impl Fn(T) -> bool) -> usize {
        let (mut low, mut high) = (0, self.len());
        while low < high {
            let middle = low.midpoint(high);
            if self.get(middle).is_some_and(&before) {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        low
    }

    pub(super) fn push_back(&mut self, edge: T) {
        self.held.push_back(edge.later(self.moved.wrapping_neg()));
    }

    pub(super) fn extend(&mut self, edges: impl IntoIterator<Item = T>) {
        let early = self.moved.wrapping_neg();
        self.held
            .extend(edges.into_iter().map(|edge| edge.later(early)));
    }

    /// Replaces the edge at `at`, which must exist.
    pub(super) fn set(&mut self, at: usize, edge: T) {
        self.held[at] = if at < self.settled {
            edge
        } else {
            edge.later(self.moved.wrapping_neg())
        };
    }

    /// Forgets the first `count` edges.
    pub(super) fn drop_front(&mut self, count: usize) {
        self.held.drain(..count);
        self.settled = self.settled.saturating_sub(count);
    }

    pub(super) fn clear(&mut self) {
        *self = Self {
            held: std::mem::take(&mut self.held),
            settled: 0,
            moved: 0,
        };
        self.held.clear();
    }

    /// Moves all but the first `kept` edges `ticks` later. An edge that guest
    /// time has reached stays, so each settles once.
    pub(super) fn delay(&mut self, kept: usize, ticks: u64) {
        if kept < self.settled {
            self.edit();
        }
        for held in self.held.range_mut(self.settled..kept) {
            *held = held.later(self.moved);
        }
        self.settled = kept;
        self.moved = self.moved.wrapping_add(ticks);
    }

    /// The edges at their real ticks, for changes that are not made often.
    pub(super) fn edit(&mut self) -> &mut VecDeque<T> {
        for held in self.held.range_mut(self.settled..) {
            *held = held.later(self.moved);
        }
        (self.settled, self.moved) = (0, 0);
        &mut self.held
    }
}

impl<T: Edge + PartialEq> PartialEq for Edges<T> {
    fn eq(&self, other: &Self) -> bool {
        self.iter().eq(other.iter())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq)]
    struct Tick(u64);

    impl Edge for Tick {
        fn later(self, ticks: u64) -> Self {
            Self(self.0.wrapping_add(ticks))
        }
    }

    /// Any order of changes leaves what the same changes leave in a plain list.
    #[test]
    fn edges_are_what_moving_each_would_make_them() {
        let mut seed = 0x9e37_79b9_u64;
        let mut below = |bound: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) as usize % bound
        };
        let mut edges = Edges::default();
        let mut plain = Vec::<Tick>::new();
        let mut next = 0;
        for step in 0..20_000 {
            match below(16) {
                0..=3 => {
                    next += 1 + below(9) as u64;
                    let added = [Tick(next), Tick(next + 1)];
                    edges.extend(added);
                    plain.extend(added);
                }
                4..=6 => {
                    next += 1 + below(9) as u64;
                    edges.push_back(Tick(next));
                    plain.push(Tick(next));
                }
                7..=11 => {
                    let (kept, ticks) = (below(plain.len() + 1), below(50) as u64);
                    edges.delay(kept, ticks);
                    for tick in &mut plain[kept..] {
                        tick.0 += ticks;
                    }
                    next = next.max(plain.last().map_or(0, |tick| tick.0));
                }
                12 | 13 => {
                    let count = below(plain.len() + 1).min(5);
                    edges.drop_front(count);
                    plain.drain(..count);
                }
                14 if !plain.is_empty() => {
                    let at = below(plain.len());
                    edges.set(at, Tick(plain[at].0));
                }
                _ => match below(20) {
                    0 => {
                        edges.clear();
                        plain.clear();
                    }
                    1 => edges = edges.clone(),
                    2 => assert!(edges.edit().iter().eq(&plain)),
                    _ => {}
                },
            }
            assert!(edges.iter().eq(plain.iter().copied()), "{step}");
            assert_eq!(edges.len(), plain.len());
            assert_eq!(edges.front(), plain.first().copied());
            assert_eq!(edges.back(), plain.last().copied());
            let bound = below(next as usize + 1) as u64;
            assert_eq!(
                edges.partition_point(|tick| tick.0 < bound),
                plain.partition_point(|tick| tick.0 < bound)
            );
        }
        assert!(next > 1000 && !plain.is_empty());
    }
}
