// SPDX-License-Identifier: GPL-3.0-or-later

//! The memory file of a fallback run: RDRAM after the last request, then
//! code that ran earlier and is gone by then. A title screen or a menu often
//! gives its memory to the next scene. A page is copied when a word on it is
//! first seen, with both neighbors, because a function can cross into one.

use std::collections::{BTreeMap, BTreeSet};

const PAGE: usize = 4096;
/// Copies to keep. Four MiB, the size of RDRAM without the Expansion Pak.
const MAX_PAGES: usize = 1024;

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
            let held = self.layers.iter().position(|layer| {
                layer
                    .get(&page)
                    .is_some_and(|copy| word(copy, at % PAGE) == Some(code))
            });
            if let Some(layer) = held.or_else(|| self.copy(rdram, page)) {
                self.seen.push((layer, at, code));
            }
        }
    }

    fn copy(&mut self, rdram: &[u8], page: usize) -> Option<usize> {
        let near = page.saturating_sub(1)..=page + 1;
        let now: Vec<_> = near
            .filter_map(|n| Some((n, rdram.get(n * PAGE..(n + 1) * PAGE)?)))
            .collect();
        if self.pages + now.len() > MAX_PAGES {
            return None;
        }
        let fits = |layer: &BTreeMap<usize, Vec<u8>>| {
            now.iter()
                .all(|(n, bytes)| layer.get(n).is_none_or(|copy| copy == bytes))
        };
        let index = self.layers.iter().position(fits).unwrap_or_else(|| {
            self.layers.push(BTreeMap::new());
            self.layers.len() - 1
        });
        for (n, bytes) in now {
            self.layers[index].entry(n).or_insert_with(|| {
                self.pages += 1;
                bytes.to_vec()
            });
        }
        Some(index)
    }

    /// RDRAM, then each unbroken row of copied pages with a word that it lost.
    pub(super) fn finish(&self, rdram: &[u8]) -> Vec<u8> {
        let lost: BTreeSet<_> = self
            .seen
            .iter()
            .filter(|&&(_, at, code)| word(rdram, at) != Some(code))
            .map(|&(layer, at, _)| (layer, at / PAGE))
            .collect();
        let mut file = rdram.to_vec();
        for (index, layer) in self.layers.iter().enumerate() {
            let pages: Vec<_> = layer.iter().collect();
            for row in pages.chunk_by(|a, b| a.0 + 1 == *b.0) {
                if row.iter().any(|&(n, _)| lost.contains(&(index, *n))) {
                    row.iter().for_each(|(_, copy)| file.extend(*copy));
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
