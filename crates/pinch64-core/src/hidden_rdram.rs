// SPDX-License-Identifier: GPL-3.0-or-later

//! How RDRAM writes outside the RDP set hidden RDRAM (the ninth bits).
//!
//! Each value holds the two ninth bits of one RAM halfword: bit 1 for the even
//! byte, bit 0 for the odd byte. The rule follows ares `n64/rdram/hidden.hpp`
//! (`HiddenRAM::update` and `updateBurst`) at
//! <https://github.com/ares-emulator/ares/blob/master/ares/n64/rdram/hidden.hpp>:
//! a halfword, word, doubleword or burst write sets both bits of each halfword
//! to the LSB of its odd byte; a byte write to an odd address sets bit 0 to the
//! byte's LSB, and one to an even address clears bit 1. HailToDodongo's
//! repeater64 "RDRAM 9th Bit" demo relies on the halfword and odd-byte cases on
//! hardware
//! (<https://github.com/HailToDodongo/repeater64/blob/main/src/demos/HiddenBits.cpp>,
//! MIT). The rest is comparator evidence, not hardware evidence.
//!
//! One write here is one bus transfer whose byte mask covers `range`. A halfword
//! with both bytes in the mask follows the halfword rule, and an edge halfword
//! with one byte in it follows that byte's rule.

use std::ops::Range;

/// RAM bytes a written-page bit stands for.
pub(crate) const WRITTEN_PAGE_BYTES: usize = 4096;

/// Hidden RDRAM, and which RAM pages were written since an RDP host last
/// collected them.
///
/// Every RAM write outside an RDP completion also updates hidden RDRAM through
/// [`transfer`] or [`bytewise`], so those record the written pages too. The
/// record is host bookkeeping, not guest state: snapshots and digests leave it
/// out, and creation or restore marks every page.
#[derive(Clone)]
pub(crate) struct HiddenRdram {
    values: Box<[u8]>,
    written: Vec<u64>,
    /// The pages written since compiled CPU code last cleared their bits,
    /// other than by bursts, and with what RDP completions wrote.
    #[cfg(feature = "compiled-cpu")]
    moved: Vec<u64>,
    /// Every page counts as written: no host has collected the record since
    /// the contents were replaced.
    all_written: bool,
    /// The RDP saw RAM unchanged (identity decoding at full current) when the
    /// record was last collected.
    identity_view: bool,
}

impl HiddenRdram {
    pub(crate) fn new(values: Box<[u8]>) -> Self {
        let pages = (2 * values.len()).div_ceil(WRITTEN_PAGE_BYTES);
        Self {
            values,
            written: vec![0; pages.div_ceil(64)],
            #[cfg(feature = "compiled-cpu")]
            moved: vec![u64::MAX; pages.div_ceil(64)],
            all_written: true,
            identity_view: false,
        }
    }

    /// Values and the written-page record, for stores that keep both as
    /// [`transfer`] does.
    pub(crate) fn values_and_pages(&mut self) -> (&mut [u8], &mut [u64]) {
        (&mut self.values, &mut self.written)
    }

    pub(crate) fn values(&self) -> &[u8] {
        &self.values
    }

    /// Hidden values to change without recording a write, for the RDP host's
    /// own completions, whose effects that host already knows.
    pub(crate) fn values_unrecorded(&mut self) -> &mut [u8] {
        &mut self.values
    }

    /// Record that RAM `range` (indices into `ram`) was written.
    pub(crate) fn record(&mut self, range: Range<usize>) {
        if range.is_empty() {
            return;
        }
        for page in range.start / WRITTEN_PAGE_BYTES..=(range.end - 1) / WRITTEN_PAGE_BYTES {
            self.written[page / 64] |= 1 << (page % 64);
        }
        self.drawn(range);
    }

    /// An RDP completion wrote RAM `range`, whose effects that host knows.
    pub(crate) fn drawn(&mut self, range: Range<usize>) {
        #[cfg(not(feature = "compiled-cpu"))]
        let _ = range;
        #[cfg(feature = "compiled-cpu")]
        if !range.is_empty() {
            for page in range.start / WRITTEN_PAGE_BYTES..=(range.end - 1) / WRITTEN_PAGE_BYTES {
                self.moved[page / 64] |= 1 << (page % 64);
            }
        }
    }

    /// The pages written since the caller last cleared these bits.
    #[cfg(feature = "compiled-cpu")]
    pub(crate) fn moved(&mut self) -> &mut [u64] {
        &mut self.moved
    }

    /// The pages written since [`Self::take_written`], or `None` when every
    /// page counts.
    #[cfg(feature = "graphics-tasks")]
    pub(crate) fn pending_pages(&self) -> Option<&[u64]> {
        (!self.all_written).then_some(&self.written)
    }

    /// The RAM ranges written since the previous call, in page units and in
    /// order, or `None` when every page counts. Clears the record.
    ///
    /// `identity_view` says whether the RDP now sees RAM unchanged. While it
    /// does not, and at the first call after, every page counts: what the
    /// RDP sees then depends on more than the bytes written.
    pub(crate) fn take_written(&mut self, identity_view: bool) -> Option<Vec<Range<usize>>> {
        let all = std::mem::take(&mut self.all_written)
            | !std::mem::replace(&mut self.identity_view, identity_view)
            | !identity_view;
        let mut ranges: Vec<Range<usize>> = Vec::new();
        for (word_index, word) in self.written.iter_mut().enumerate() {
            let mut bits = std::mem::take(word);
            while bits != 0 {
                let page = word_index * 64 + bits.trailing_zeros() as usize;
                bits &= bits - 1;
                let start = page * WRITTEN_PAGE_BYTES;
                match ranges.last_mut() {
                    Some(last) if last.end == start => last.end += WRITTEN_PAGE_BYTES,
                    _ => ranges.push(start..start + WRITTEN_PAGE_BYTES),
                }
            }
        }
        (!all).then_some(ranges)
    }
}

/// RAM with its hidden RDRAM, when the profile has it, for writers that pass
/// both through several calls.
pub(crate) struct Rdram<'a> {
    pub(crate) data: &'a mut [u8],
    pub(crate) hidden: Option<&'a mut HiddenRdram>,
    /// The MI, where a data-cache writeback may use up an armed Repeat.
    pub(crate) repeat: Option<&'a mut crate::mi::MipsInterface>,
}

/// Updates `hidden` after a single masked transfer wrote `ram[range]`.
pub(crate) fn transfer(hidden: Option<&mut HiddenRdram>, ram: &[u8], range: Range<usize>) {
    let Some(hidden) = hidden else {
        return;
    };
    if range.is_empty() {
        return;
    }
    hidden.record(range.clone());
    let hidden = &mut hidden.values[..];
    // Halfwords with both bytes in the range, and up to one byte around them.
    let halves = range.start.div_ceil(2)..range.end / 2;
    if !range.start.is_multiple_of(2) {
        byte(hidden, ram, range.start);
    }
    let bytes = ram[2 * halves.start..2 * halves.end].as_chunks::<2>().0;
    for (value, [_, odd]) in hidden[halves].iter_mut().zip(bytes) {
        *value = (odd & 1) * 0b11;
    }
    if !range.end.is_multiple_of(2) {
        byte(hidden, ram, range.end - 1);
    }
}

/// Updates `hidden` after `ram[range]` was written one byte transfer at a time,
/// as ares models PI DMA (`n64/pi/dma.cpp`, `write<Byte>`).
pub(crate) fn bytewise(hidden: Option<&mut HiddenRdram>, ram: &[u8], range: Range<usize>) {
    let Some(hidden) = hidden else {
        return;
    };
    hidden.record(range.clone());
    let hidden = &mut hidden.values[..];
    for index in range {
        byte(hidden, ram, index);
    }
}

fn byte(hidden: &mut [u8], ram: &[u8], index: usize) {
    let value = &mut hidden[index / 2];
    if index.is_multiple_of(2) {
        *value &= 0b01;
    } else {
        *value = (*value & 0b10) | (ram[index] & 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hidden(values: &[u8]) -> HiddenRdram {
        HiddenRdram::new(values.into())
    }

    #[test]
    fn transfers_follow_the_halfword_and_byte_rules() {
        let ram = [0x00, 0x01, 0x00, 0x00, 0xff, 0xff, 0x00, 0x03];
        let mut stored = hidden(&[0b10, 0b01, 0b10, 0b11]);
        // Bytes 1..7: odd byte 1 alone, halfwords 1 and 2, even byte 6 alone.
        transfer(Some(&mut stored), &ram, 1..7);
        assert_eq!(stored.values(), [0b11, 0b00, 0b11, 0b01]);
        let mut stored = hidden(&[0b11; 4]);
        bytewise(Some(&mut stored), &ram, 0..8);
        assert_eq!(stored.values(), [0b01, 0b00, 0b01, 0b01]);
    }

    #[test]
    fn every_edge_of_a_transfer_follows_the_rules() {
        let ram: Vec<u8> = (0..48u32).map(|i| ((i * i * 37) >> 3) as u8).collect();
        let before: Vec<u8> = (0..24).map(|i| (i * 7 % 4) as u8).collect();
        for start in 0..ram.len() {
            for end in start..=ram.len() {
                let mut stored = hidden(&before);
                transfer(Some(&mut stored), &ram, start..end);
                for (half, &value) in stored.values().iter().enumerate() {
                    let written = |byte| (start..end).contains(&byte);
                    let odd = ram[2 * half + 1] & 1;
                    let expected = match (written(2 * half), written(2 * half + 1)) {
                        (true, true) => odd * 0b11,
                        (true, false) => before[half] & 0b01,
                        (false, true) => (before[half] & 0b10) | odd,
                        (false, false) => before[half],
                    };
                    assert_eq!(value, expected, "{start}..{end}, halfword {half}");
                }
            }
        }
    }

    #[test]
    fn writes_are_recorded_by_page_until_collected() {
        const PAGE: usize = WRITTEN_PAGE_BYTES;
        let ram = vec![0; 300 * PAGE];
        let mut stored = hidden(&vec![0b11; ram.len() / 2]);
        // New contents: every page, then nothing until written.
        assert_eq!(stored.take_written(true), None);
        assert_eq!(stored.take_written(true), Some(vec![]));
        transfer(Some(&mut stored), &ram, PAGE - 1..PAGE + 1);
        bytewise(Some(&mut stored), &ram, 70 * PAGE..70 * PAGE + 1);
        stored.record(130 * PAGE - 1..130 * PAGE);
        stored.record(5..5);
        assert_eq!(
            stored.take_written(true),
            Some(vec![
                0..2 * PAGE,
                70 * PAGE..71 * PAGE,
                129 * PAGE..130 * PAGE
            ])
        );
        assert_eq!(stored.take_written(true), Some(vec![]));
        // Another view: every page, and once more when the view returns.
        stored.record(0..1);
        assert_eq!(stored.take_written(false), None);
        assert_eq!(stored.take_written(true), None);
        assert_eq!(stored.take_written(true), Some(vec![]));
        // Changing values for a completion records nothing.
        stored.values_unrecorded()[3] = 0;
        assert_eq!(stored.take_written(true), Some(vec![]));
    }
}
