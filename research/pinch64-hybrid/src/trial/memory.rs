// SPDX-License-Identifier: GPL-3.0-or-later

//! The memory file of a fallback run: RDRAM after the last request, then
//! code that ran earlier and is gone by then. A title screen or a menu often
//! gives its memory to the next scene. A page is copied when a word on it is
//! first seen, with both neighbors, because a function can cross into one.

use std::collections::{BTreeMap, BTreeSet, HashSet};

const PAGE: usize = 4096;
/// Copies to keep. Four MiB, the size of RDRAM without the Expansion Pak.
const MAX_PAGES: usize = 1024;
/// Repeated content is left out by blocks of this size, because code that stays
/// often shares a page with data that changes or with code that is replaced.
const BLOCK: usize = 256;

#[derive(Default)]
pub(super) struct EarlierCode {
    /// Each layer holds one copy of a page at most, so that code loaded
    /// together also lies together in the file.
    layers: Vec<BTreeMap<usize, Vec<u8>>>,
    /// Observed words by their layer and RDRAM offset.
    seen: Vec<(usize, usize, u32)>,
    pages: usize,
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*bytes.get(at..)?.first_chunk()?))
}

impl EarlierCode {
    /// Copy what surrounds newly seen pairs of PC and word. A pair at a mapped
    /// address, or one that RDRAM doesn't hold, has no place to copy from.
    pub(super) fn observe(&mut self, rdram: &[u8], pairs: &[(u32, u32)]) {
        for &(pc, code) in pairs {
            let at = (pc & 0x1fff_ffff) as usize;
            if pc >> 30 != 2 || word(rdram, at) != Some(code) {
                continue;
            }
            let page = at / PAGE;
            let near: Vec<_> = (page.saturating_sub(1)..=page + 1)
                .filter_map(|n| Some((n, rdram.get(n * PAGE..(n + 1) * PAGE)?)))
                .collect();
            let holds = |layer: &BTreeMap<usize, Vec<u8>>| {
                let copy = layer.get(&page);
                copy.is_some_and(|copy| word(copy, at % PAGE) == Some(code))
            };
            let whole = self
                .layers
                .iter()
                .position(|layer| holds(layer) && near.iter().all(|(n, _)| layer.contains_key(n)));
            let layer = whole
                .or_else(|| self.copy(&near))
                .or_else(|| self.layers.iter().position(holds));
            if let Some(layer) = layer {
                self.seen.push((layer, at, code));
            }
        }
    }

    fn copy(&mut self, now: &[(usize, &[u8])]) -> Option<usize> {
        let fits = |layer: &BTreeMap<usize, Vec<u8>>| {
            now.iter()
                .all(|&(n, bytes)| layer.get(&n).is_none_or(|copy| copy == bytes))
        };
        let index = self.layers.iter().position(fits).unwrap_or_else(|| {
            self.layers.push(BTreeMap::new());
            self.layers.len() - 1
        });
        let layer = &mut self.layers[index];
        let new = now.iter().filter(|(n, _)| !layer.contains_key(n)).count();
        if self.pages + new > MAX_PAGES {
            return None;
        }
        self.pages += new;
        for &(n, bytes) in now {
            layer.entry(n).or_insert_with(|| bytes.to_vec());
        }
        Some(index)
    }

    /// RDRAM, then each unbroken row of copied pages with a word that it lost.
    /// A block without such a word is added once and is zero after that:
    /// `map-build` can't place code by words that occur more than eight times
    /// in the cartridge and all memory files together.
    pub(super) fn finish(&self, rdram: &[u8]) -> Vec<u8> {
        let lost: BTreeSet<_> = self
            .seen
            .iter()
            .filter(|&&(_, at, code)| word(rdram, at) != Some(code))
            .map(|&(layer, at, _)| (layer, at / BLOCK))
            .collect();
        let mut file = rdram.to_vec();
        let mut added = HashSet::new();
        for (index, layer) in self.layers.iter().enumerate() {
            let pages: Vec<_> = layer.iter().collect();
            for row in pages.chunk_by(|a, b| a.0 + 1 == *b.0) {
                let gone = |blocks: std::ops::Range<usize>| {
                    let mut found = lost.range((index, blocks.start)..(index, blocks.end));
                    found.next().is_some()
                };
                let blocks = |n: usize| n * PAGE / BLOCK..(n + 1) * PAGE / BLOCK;
                if !row.iter().any(|&(&n, _)| gone(blocks(n))) {
                    continue;
                }
                for &(&n, copy) in row {
                    for (at, block) in blocks(n).zip(copy.chunks(BLOCK)) {
                        if added.insert(block) || gone(at..at + 1) {
                            file.extend(block);
                        } else {
                            file.resize(file.len() + BLOCK, 0);
                        }
                    }
                }
            }
        }
        file
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(rdram: &mut [u8], at: usize, code: u32) {
        rdram[at..at + 4].copy_from_slice(&code.to_be_bytes());
    }

    #[test]
    fn code_that_gave_way_to_other_code_stays_whole() {
        let mut rdram = vec![0; 16 * PAGE];
        let mut earlier = EarlierCode::default();
        // One function crosses from page 5 into page 6, which has no new pair.
        let at = 6 * PAGE - 4;
        put(&mut rdram, at, 1);
        put(&mut rdram, at + 4, 2);
        put(&mut rdram, 12 * PAGE, 3); // stays to the end
        earlier.observe(
            &rdram,
            &[
                (0x8000_0000 + at as u32, 1),
                (0xa000_0000 + 12 * PAGE as u32, 3),
            ],
        );
        let first = rdram[4 * PAGE..7 * PAGE].to_vec();
        put(&mut rdram, at, 4);
        put(&mut rdram, at + 4, 5);
        earlier.observe(&rdram, &[(0x8000_0000 + at as u32, 4)]);
        let second = rdram[4 * PAGE..7 * PAGE].to_vec();
        // Each version comes back, and nothing is added for page 12.
        assert_eq!(earlier.finish(&rdram), [&rdram[..], &first].concat());
        rdram[..8 * PAGE].fill(0);
        assert_eq!(
            earlier.finish(&rdram),
            [&rdram[..], &first, &second].concat()
        );
    }

    #[test]
    fn a_page_first_copied_as_a_neighbor_gets_its_own_neighbors() {
        let mut rdram = vec![0; 16 * PAGE];
        let mut earlier = EarlierCode::default();
        for (at, code) in [(5 * PAGE, 1), (7 * PAGE - 4, 2), (7 * PAGE, 3)] {
            put(&mut rdram, at, code);
        }
        for (at, code) in [(5 * PAGE, 1), (7 * PAGE - 4, 2)] {
            earlier.observe(&rdram, &[(0x8000_0000 + at as u32, code)]);
        }
        let row = rdram[4 * PAGE..8 * PAGE].to_vec();
        rdram.fill(0);
        assert_eq!(earlier.finish(&rdram), [&rdram[..], &row].concat());
    }

    #[test]
    fn code_that_stays_beside_many_scenes_is_added_once() {
        let mut rdram = vec![0; 16 * PAGE];
        let mut earlier = EarlierCode::default();
        // Before the scenes, on the first page of theirs, and beside a counter.
        let stay = [4 * PAGE, 5 * PAGE, 6 * PAGE];
        for (at, code) in stay.into_iter().zip(100..) {
            put(&mut rdram, at, code);
        }
        let scene_at = 5 * PAGE + BLOCK;
        for scene in 1..=10 {
            put(&mut rdram, scene_at, scene);
            put(&mut rdram, 6 * PAGE + BLOCK, 1000 + scene);
            earlier.observe(&rdram, &[(0x8000_0000 + scene_at as u32, scene)]);
        }
        put(&mut rdram, scene_at, 0);
        let file = earlier.finish(&rdram);
        let count = |code| {
            let words = file.as_chunks::<4>().0;
            words
                .iter()
                .filter(|w| **w == u32::to_be_bytes(code))
                .count()
        };
        assert_eq!([100, 101, 102].map(count), [2; 3]);
        assert!((1..=10).all(|scene| count(scene) == 1));
    }

    #[test]
    fn only_words_in_rdram_at_direct_addresses_are_copied_up_to_the_bound() {
        let mut rdram = vec![0; (3 * MAX_PAGES + 3) * PAGE];
        let mut earlier = EarlierCode::default();
        put(&mut rdram, PAGE, 7);
        for pair in [
            (0x0000_1000, 7),
            (0x7000_1000, 7),
            (0xc000_1000, 7),
            (0x8000_1000, 8),
            (0x9fff_fffc, 7),
        ] {
            earlier.observe(&rdram, &[pair]);
        }
        assert_eq!(earlier.pages, 0);
        for page in (1..3 * MAX_PAGES).step_by(3) {
            put(&mut rdram, page * PAGE, 7);
            earlier.observe(&rdram, &[(0x8000_0000 + (page * PAGE) as u32, 7)]);
        }
        assert_eq!(earlier.pages, MAX_PAGES / 3 * 3);
    }
}
