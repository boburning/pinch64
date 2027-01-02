// SPDX-License-Identifier: GPL-3.0-or-later
//! Shadow data for the horizontal component of a widened projection.
//! Use the ordinary vector transfers on a bank of masks so partial loads,
//! wrapping, transposition and packed stores visit exactly the guest bytes.

use super::{SpLocalMemory, VectorUnit};
#[cfg(feature = "native-rsp")]
use pinch64_native::rsp::{Banks, MarkBanks};
use std::{collections::HashMap, sync::Arc};

/// Doublewords in a page of the index.
const PAGE: usize = 512;

/// What DMA wrote to one 4 KiB page of RDRAM: the values, to recognize later
/// changes, and their marks. Only the doublewords in `held` have an entry.
#[derive(Clone)]
struct Page {
    values: [[u8; 8]; PAGE],
    marks: [[u8; 8]; PAGE],
    held: [u64; PAGE / 64],
}

impl Default for Page {
    fn default() -> Self {
        Self {
            values: [[0; 8]; PAGE],
            marks: [[0; 8]; PAGE],
            held: [0; PAGE / 64],
        }
    }
}

impl Page {
    fn holds(&self, slot: usize) -> bool {
        self.held[slot / 64] >> (slot % 64) & 1 != 0
    }
}

#[derive(Default)]
pub(crate) struct Camera {
    local: SpLocalMemory,
    vector: VectorUnit,
    scalar: [u32; 32],
    accumulator: [[u16; 8]; 3],
    // The pending input and the last output of the divider.
    divider: [u32; 2],
    // A byte snapshot or late enable has no history for existing lists,
    // until `forget_unknown`.
    unknown_lists: bool,
    // A CPU or renderer write can replace a DMA result. Only reuse a mark
    // for intact bytes. Clones share untouched pages of the index.
    ram: Arc<HashMap<u32, Arc<Page>>>,
    // Live selects the compiled plan after the first projection.
    // Resting keeps that plan cached while no local inputs carry marks.
    pub(super) resting: bool,
    live: bool,
}

// Local run-ahead takes frequent checkpoints but cannot change RDRAM.
// Share the whole index until DMA actually writes it, and reuse the
// checkpoint's DMEM allocation as the guest bank does.
impl Clone for Camera {
    fn clone(&self) -> Self {
        let mut copy = Self::default();
        copy.clone_from(self);
        copy
    }

    fn clone_from(&mut self, source: &Self) {
        // Before the first projection both shadows are entirely empty.
        if !self.live && !source.live {
            return;
        }
        let Self {
            local,
            vector,
            scalar,
            accumulator,
            divider,
            unknown_lists,
            ram,
            resting,
            live,
        } = source;
        self.local.clone_from(local);
        self.vector.clone_from(vector);
        self.scalar = *scalar;
        self.accumulator = *accumulator;
        self.divider = *divider;
        self.unknown_lists = *unknown_lists;
        self.ram.clone_from(ram);
        self.resting = *resting;
        self.live = *live;
    }
}

impl Camera {
    // Only projection or restore can introduce the first mark.
    // None can happen during a local block.
    #[cfg(feature = "native-rsp")]
    pub(super) fn live(&self) -> bool {
        self.live
    }

    /// The masks as generated code sees them, laid out like the guest's banks.
    #[cfg(feature = "native-rsp")]
    pub(super) fn banks(&mut self) -> MarkBanks<'_> {
        MarkBanks {
            banks: Banks {
                accumulator: &mut self.accumulator,
                divider: &mut self.divider,
                ..self.vector.banks(self.local.dmem_mut())
            },
            scalars: &mut self.scalar,
        }
    }

    pub(crate) fn resume(&mut self) {
        self.unknown_lists = true;
        self.resting = false;
        self.live = true;
        self.scalar[1..].fill(u32::MAX);
        self.vector.registers.fill([u16::MAX; 8]);
        self.accumulator.fill([u16::MAX; 8]);
        self.divider = [u16::MAX.into(); 2];
        self.local.write_dmem(0, &[255; 4096]);
    }

    /// Everything from before [`resume`](Self::resume) is drawn. Data that the
    /// RSP hasn't stored since then is the CPU's, so it has no marks.
    pub(super) fn forget_unknown(&mut self) {
        self.unknown_lists = false;
    }

    // Test once on a restart. RAM marks can re-enter only by DMA,
    // and overlays do not imply that any register was cleared.
    pub(super) fn restart(&mut self) {
        if self.live && !self.resting {
            self.resting = self.scalar == [0; 32]
                && self.vector.registers == [[0; 8]; 32]
                && self.accumulator == [[0; 8]; 3]
                && self.divider == [0; 2]
                && (0..3).all(|i| self.vector.read_control(i) == 0)
                && self.local.bytes()[..4096].iter().all(|&x| x == 0);
        }
    }
    pub(crate) fn projection(&mut self, at: usize) {
        for i in 0..8 {
            self.local.write_dmem((at + i * 8) as u32, &[255; 2]);
        }
        self.resting = false;
        self.live = true;
    }
    pub(crate) fn overwritten(&mut self, offset: usize) {
        // An IMEM overlay changes instructions, not the contents of
        // scalar/vector registers or DMEM. Their dependencies remain live.
        if offset < 4096 {
            self.local.write_dmem(offset as u32, &[0; 4]);
        }
    }
    /// The marks of a doubleword that now holds `data`.
    fn lookup(&self, page: Option<&Page>, slot: usize, data: [u8; 8]) -> [u8; 8] {
        match page {
            Some(page) if page.holds(slot) => {
                let (old, marks) = (page.values[slot], page.marks[slot]);
                std::array::from_fn(|i| if data[i] == old[i] { marks[i] } else { 0 })
            }
            _ if self.unknown_lists => [255; 8],
            _ => [0; 8],
        }
    }
    pub(crate) fn marked(&self, address: u32, xbus: bool, data: [u32; 2]) -> bool {
        if xbus {
            return self.local.read_dmem::<8>(address) != [0; 8];
        }
        self.lookup(
            self.ram.get(&(address >> 12)).map(|page| &**page),
            address as usize / 8 % PAGE,
            (u64::from(data[0]) << 32 | u64::from(data[1])).to_be_bytes(),
        ) != [0; 8]
    }
    pub(crate) fn dma(&mut self, to_sp: bool, sp: u16, dram: u32, data: &[u8]) {
        if !self.live {
            return;
        }
        let imem = sp & 4096 != 0;
        if imem && to_sp {
            return;
        }
        // Look each page up once, however many doublewords the row has.
        let mut rest = data.as_chunks::<8>().0;
        let (mut sp, mut dram) = (u32::from(sp), dram);
        while !rest.is_empty() {
            let first = dram as usize / 8 % PAGE;
            let (row, later) = rest.split_at(rest.len().min(PAGE - first));
            if to_sp {
                self.load_page(sp, dram >> 12, first, row);
            } else {
                self.store_page((!imem).then_some(sp), dram >> 12, first, row);
            }
            let bytes = 8 * row.len() as u32;
            (sp, dram, rest) = (sp + bytes, dram + bytes, later);
        }
    }

    fn load_page(&mut self, sp: u32, key: u32, first: usize, row: &[[u8; 8]]) {
        let page = self.ram.get(&key).cloned();
        for (i, &value) in row.iter().enumerate() {
            let marks = self.lookup(page.as_deref(), first + i, value);
            self.resting &= marks == [0; 8];
            self.local.write_dmem(sp + 8 * i as u32, &marks);
        }
    }

    /// IMEM has no marks, so it has no address here.
    fn store_page(&mut self, sp: Option<u32>, key: u32, first: usize, row: &[[u8; 8]]) {
        let marks = |local: &SpLocalMemory, i: usize| {
            sp.map_or([0; 8], |sp| local.read_dmem(sp + 8 * i as u32))
        };
        let slots = first..first + row.len();
        let plain = !self.unknown_lists && (0..row.len()).all(|i| marks(&self.local, i) == [0; 8]);
        if plain
            && !self
                .ram
                .get(&key)
                .is_some_and(|page| slots.clone().any(|slot| page.holds(slot)))
        {
            return;
        }
        let pages = Arc::make_mut(&mut self.ram);
        let page = Arc::make_mut(pages.entry(key).or_default());
        for (i, slot) in slots.enumerate() {
            let marks = marks(&self.local, i);
            let bit = 1 << (slot % 64);
            // After a restore only an entry can say that there is no mark.
            if marks == [0; 8] && !self.unknown_lists {
                page.held[slot / 64] &= !bit;
            } else {
                page.held[slot / 64] |= bit;
                page.values[slot] = row[i];
                page.marks[slot] = marks;
            }
        }
        if page.held == [0; PAGE / 64] {
            pages.remove(&key);
        }
    }

    pub(super) fn step(&mut self, word: u32, base: u32) {
        if !self.live || self.resting {
            return;
        }
        let reg = |shift: u32| ((word >> shift) & 31) as usize;
        let (rs, rt, rd) = (reg(21), reg(16), reg(11));
        let op = word >> 26;
        let address = base.wrapping_add_signed(i32::from(word as i16));
        let g = &mut self.scalar;
        match op {
            0 if word & 63 == 9 => g[rd] = 0,
            0 if word & 63 < 8 || word & 63 >= 32 => g[rd] = g[rt] | g[rs],
            1 if matches!(rt, 16 | 17) => g[31] = 0,
            3 => g[31] = 0,
            8..=14 => g[rt] = g[rs],
            15 => g[rt] = 0,
            16 if rs == 0 => g[rt] = 0,
            0x20..=0x21 | 0x23..=0x25 | 0x27 => {
                let n = 1 << (op & 3).min(2);
                g[rt] = if self.local.read_dmem::<4>(address)[..n]
                    .iter()
                    .any(|&b| b != 0)
                {
                    u32::MAX
                } else {
                    0
                };
            }
            0x28 | 0x29 | 0x2b => self
                .local
                .write_dmem(address, &g[rt].to_be_bytes()[..1 << (op & 3).min(2)]),
            0x32 | 0x3a => {
                super::transfer_vector(&mut self.vector, &mut self.local, base, word);
            }
            0x12 if rs < 16 => {
                if let Some(Some(mask)) = super::move_vector(&mut self.vector, word, g[rt]) {
                    g[rt] = if mask == 0 { 0 } else { u32::MAX };
                }
            }
            0x12 => self.compute(rs & 15, rd, rt, reg(6), word & 63),
            _ => {}
        }
        self.scalar[0] = 0;
    }

    fn compute(&mut self, e: usize, vs: usize, vt: usize, vd: usize, f: u32) {
        let lanes = &mut self.vector.registers;
        let source = lanes[vt];
        // Decode the broadcast once per vector. All eight dependency
        // masks travel together, including partial-byte load results.
        let selected = || match e {
            0 | 1 => source,
            2 | 3 => std::array::from_fn(|i| source[(i & 6) | (e & 1)]),
            4..=7 => std::array::from_fn(|i| source[(i & 4) | (e & 3)]),
            _ => [source[e & 7]; 8],
        };
        let [high, middle, low] = &mut self.accumulator;
        match f {
            0x37 | 0x3f => {}
            0x1d => {
                lanes[vd] = match e {
                    8 => *high,
                    9 => *middle,
                    10 => *low,
                    _ => [0; 8],
                }
            }
            0x30..=0x36 => {
                *low = selected();
                let lane = vs & 7;
                let input = u32::from(source[e & 7]);
                let [pending, output] = &mut self.divider;
                lanes[vd][lane] = match f {
                    0x33 => low[lane],
                    0x32 | 0x36 => {
                        *pending = input;
                        *output as u16
                    }
                    _ => {
                        let high = std::mem::take(pending);
                        *output = input | if f & 1 == 1 { high } else { 0 };
                        *output as u16
                    }
                };
            }
            _ => {
                let right = selected();
                let mask = std::array::from_fn(|i| lanes[vs][i] | right[i]);
                if f <= 15 {
                    // Products replace the accumulator, multiply-adds
                    // depend on its earlier slices and carry between them.
                    let combined = match f {
                        0x0b => std::array::from_fn(|i| high[i] | middle[i] | low[i]),
                        2 | 8..=15 => {
                            std::array::from_fn(|i| mask[i] | high[i] | middle[i] | low[i])
                        }
                        _ => mask,
                    };
                    *high = if f == 4 { [0; 8] } else { combined };
                    *middle = *high;
                    match f {
                        3 | 7 => *low = [0; 8],
                        0x0b | 0x0f => {}
                        _ => *low = combined,
                    }
                    lanes[vd] = combined;
                } else {
                    *low = if f == 0x2c && vs == vt && e <= 1 {
                        [0; 8]
                    } else {
                        mask
                    };
                    lanes[vd] = match f {
                        0x12 | 0x16..=0x1c | 0x1e | 0x1f | 0x2e | 0x2f | 0x38..=0x3e => [0; 8],
                        _ => *low,
                    };
                }
            }
        }
    }
}

#[cfg(all(test, feature = "native-rsp"))]
impl Camera {
    /// Put sparse marks everywhere they can be.
    pub(super) fn scatter(&mut self, mut next: impl FnMut() -> u64) {
        self.live = true;
        self.resting = false;
        let mut mask = || {
            let (kind, bits) = (next() % 4, next() as u16);
            [0, 0, bits, u16::MAX][kind as usize]
        };
        for scalar in &mut self.scalar[1..] {
            *scalar = if mask() == 0 { 0 } else { u32::MAX };
        }
        self.vector.registers = std::array::from_fn(|_| std::array::from_fn(|_| mask()));
        // The two upper slices always depend on the same inputs.
        let [high, low] = std::array::from_fn(|_| std::array::from_fn(|_| mask()));
        self.accumulator = [high, high, low];
        self.divider = std::array::from_fn(|_| mask().into());
        for control in 0..3 {
            self.vector.write_control(control, mask().into());
        }
        for address in (0..4096).step_by(2) {
            self.local.write_dmem(address, &mask().to_be_bytes());
        }
    }

    pub(super) fn assert_matches(&self, other: &Self) {
        assert_eq!(self.local.bytes(), other.local.bytes());
        assert_eq!(self.scalar, other.scalar);
        assert_eq!(self.vector.registers, other.vector.registers);
        assert_eq!(self.accumulator, other.accumulator);
        assert_eq!(self.divider, other.divider);
        for control in 0..3 {
            assert_eq!(
                self.vector.read_control(control),
                other.vector.read_control(control)
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vector_masks_follow_each_lane_even_when_registers_alias() {
        let mut c = Camera::default();
        for e in 0..16 {
            for f in 0..64 {
                if matches!(f, 0x1d | 0x37 | 0x3f) {
                    continue;
                }
                for (vs, vt, vd) in [(1, 2, 3), (1, 2, 2), (1, 2, 1), (1, 1, 1), (31, 2, 2)] {
                    let regs = &mut c.vector.registers;
                    regs[1] = [1, 2, 4, 8, 16, 32, 64, 128];
                    regs[2] = [0xff00, 0x00ff, 0, 1, 2, 4, 8, 16];
                    regs[3] = [7; 8];
                    regs[31] = regs[1];
                    let (a, b, old) = (regs[vs], regs[vt], regs[vd]);
                    let prior = [0x100, 0x200, 0x400]
                        .map(|part| std::array::from_fn(|i| part | (i as u16) << 13));
                    c.accumulator = prior;
                    c.divider = [0x800, 0x1000];
                    c.compute(e, vs, vt, vd, f);
                    let input = b[e % 8];
                    let expected = match f {
                        0x32 | 0x36 => [input, 0x1000],
                        0x31 | 0x35 => [0, input | 0x800],
                        0x30 | 0x34 => [0, input],
                        _ => [0x800, 0x1000],
                    };
                    assert_eq!(c.divider, expected.map(u32::from));
                    for i in 0..8 {
                        let [high, middle, low] = prior.map(|part| part[i]);
                        let selected = b[match e {
                            0 | 1 => i,
                            2 | 3 => 2 * (i / 2) + e % 2,
                            4..=7 => 4 * (i / 4) + e % 4,
                            _ => e - 8,
                        }];
                        let mask = a[i] | selected;
                        let (result, h, m, l) = match f {
                            0x30..=0x36 => {
                                let value = match f {
                                    0x33 => selected,
                                    0x32 | 0x36 => 0x1000,
                                    0x31 | 0x35 => 0x800 | b[e % 8],
                                    _ => b[e % 8],
                                };
                                (
                                    if i == vs & 7 { value } else { old[i] },
                                    high,
                                    middle,
                                    selected,
                                )
                            }
                            0..=15 => {
                                let v = match f {
                                    0x0b => high | middle | low,
                                    2 | 8..=15 => high | middle | low | mask,
                                    _ => mask,
                                };
                                let hi = if f == 4 { 0 } else { v };
                                (
                                    v,
                                    hi,
                                    hi,
                                    match f {
                                        3 | 7 => 0,
                                        11 | 15 => low,
                                        _ => v,
                                    },
                                )
                            }
                            _ => {
                                let lo = if f == 0x2c && vs == vt && e < 2 {
                                    0
                                } else {
                                    mask
                                };
                                let zero =
                                    matches!(f,0x12|0x16..=0x1c|0x1e|0x1f|0x2e|0x2f|0x38..=0x3e);
                                (if zero { 0 } else { lo }, high, middle, lo)
                            }
                        };
                        assert_eq!(c.vector.registers[vd][i], result, "f={f} e={e} lane={i}");
                        assert_eq!(c.accumulator.map(|part| part[i]), [h, m, l]);
                    }
                }
            }
        }
    }

    #[test]
    fn empty_shadow_wakes_on_dma_projection_or_restore() {
        let mut c = Camera::default();
        c.projection(0);
        c.dma(false, 0, 128, &[1; 8]);
        c.dma(true, 0, 256, &[0; 64]);
        c.vector.write_control(1, 1);
        c.restart();
        assert!(!c.resting);
        c.vector.write_control(1, 0);
        c.restart();
        assert!(c.resting);
        {
            let mut other = c.clone();
            other.dma(true, 0, 128, &[1; 8]);
            assert!(!other.resting);
            other.step(0x8c010000, 0);
            assert_ne!(other.scalar[1], 0);
        }
        let mut other = c.clone();
        other.resume();
        assert!(!other.resting);
        c.projection(0);
        assert!(!c.resting);
    }

    #[test]
    fn checkpoints_share_the_index_until_the_first_changed_dma() {
        let mut c = Camera::default();
        c.projection(0);
        c.dma(false, 0, 128, &[1; 8]);
        let mut other = Camera::default();
        other.clone_from(&c);
        assert!(Arc::ptr_eq(&c.ram, &other.ram));
        other.dma(false, 128, 136, &[0; 8]);
        assert!(Arc::ptr_eq(&c.ram, &other.ram));
        other.dma(false, 128, 128, &[0; 8]);
        assert!(other.ram.is_empty());
        assert!(c.marked(128, false, [0x01010101; 2]));
        other.resume();
        other.clone_from(&Camera::default());
        assert!(!other.live);
        assert!(!other.marked(128, false, [0; 2]));
        assert!(!other.marked(0, true, [0; 2]));
    }

    #[test]
    fn camera_survives_a_split_dma_but_not_replaced_data() {
        let mut c = Camera::default();
        c.projection(0);
        c.step(0xc8012000, 0); // lqv v1[0], 0
        c.step(0xe8012001, 0); // sqv v1[0], 16
        c.dma(false, 16, 128, &[1; 16]);
        assert!(c.marked(128, false, [0x01010101; 2]));
        assert!(!c.marked(128, false, [0; 2]));
        assert!(c.marked(128, false, [0x01010101, 0]));
        let saved = c.clone();
        c.dma(true, 16, 128, &[0; 8]);
        assert!(!c.marked(16, true, [0; 2]));
        assert!(saved.marked(16, true, [0; 2]));
        c.step(0x8c010000, 0); // lw at, 0(zero)
        c.dma(true, 0x1000, 0, &[0; 8]);
        c.step(0xe8012001, 0);
        c.step(0xac010020, 0); // sw at, 32(zero)
        assert!(c.marked(16, true, [0; 2]));
        assert!(c.marked(32, true, [0; 2]));
        c.step(0xac000020, 0); // replacing the value clears its mark
        assert!(!c.marked(32, true, [0; 2]));
    }

    #[test]
    fn low_writes_leave_the_high_product_live() {
        let mut c = Camera::default();
        c.projection(0);
        c.step(0xc8012000, 0);
        c.compute(0, 1, 1, 2, 7);
        c.compute(0, 0, 0, 0, 0x2c);
        c.compute(8, 0, 0, 3, 0x1d);
        assert_ne!(c.vector.registers[3][0], 0);
        c.compute(10, 0, 0, 3, 0x1d);
        assert_eq!(c.vector.registers[3][0], 0);
        c.compute(0, 0, 1, 2, 0x33);
        c.compute(10, 0, 0, 3, 0x1d);
        assert_ne!(c.vector.registers[3][0], 0);
    }
    #[test]
    fn restored_list_is_unknown_until_replaced() {
        let mut c = Camera::default();
        c.resume();
        assert!(c.marked(128, false, [0; 2]));
        assert!(c.marked(0, true, [0; 2]));
        c.dma(true, 0, 256, &[0; 8]);
        assert!(c.marked(0, true, [0; 2]), "XBUS still sees unknown edges");
        c.dma(false, 0, 128, &[0; 8]);
        assert!(
            c.marked(128, false, [0; 2]),
            "copying a list cannot prove it flat"
        );
        {
            // Once the old lists are drawn, only what the RSP stored counts.
            let mut c = c.clone();
            c.forget_unknown();
            assert!(c.marked(128, false, [0; 2]));
            assert!(!c.marked(256, false, [0; 2]));
            c.dma(true, 0, 256, &[0; 8]);
            assert!(!c.marked(0, true, [0; 2]));
        }
        c.step(0xac000000, 0); // both halves replaced with known constants
        c.step(0xac000004, 0);
        c.dma(false, 0, 128, &[0; 8]);
        assert!(!c.marked(128, false, [0; 2]));
    }
}
