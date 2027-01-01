// SPDX-License-Identifier: GPL-3.0-or-later
//! Shadow data for the horizontal component of a widened projection.
//! Use the ordinary vector transfers on a bank of masks so partial loads,
//! wrapping, transposition and packed stores visit exactly the guest bytes.

use super::{SpLocalMemory, VectorUnit};
use std::collections::HashMap;

type Page = std::sync::Arc<HashMap<u32, ([u8; 8], [u8; 8])>>;

#[derive(Clone, Default)]
pub(crate) struct Camera {
    local: SpLocalMemory,
    vector: VectorUnit,
    scalar: [u32; 32],
    accumulator: [u16; 8],
    divider: u16,
    // A CPU or renderer write can replace a DMA result. Only reuse a mark
    // for an intact doubleword. Clones share untouched pages of the index.
    ram: HashMap<u32, Page>,
    live: bool,
}

impl Camera {
    pub(crate) fn projection(&mut self, at: usize) {
        for i in 0..8 {
            self.local.write_dmem((at + i * 8) as u32, &[255; 2]);
        }
        self.live = true;
    }
    pub(crate) fn overwritten(&mut self, offset: usize) {
        if offset >= 4096 {
            // A new microcode can still consume vertices and matrices in
            // DMEM. Drop register history, retain memory dependencies.
            self.scalar.fill(0);
            self.vector = VectorUnit::default();
            self.accumulator.fill(0);
            self.divider = 0;
        } else {
            self.local.write_dmem(offset as u32, &[0; 4]);
        }
    }
    fn lookup(&self, address: u32, data: [u8; 8]) -> [u8; 8] {
        self.ram
            .get(&(address >> 12))
            .and_then(|page| page.get(&address))
            .filter(|(old, _)| *old == data)
            .map_or([0; 8], |(_, mask)| *mask)
    }
    pub(crate) fn marked(&self, address: u32, xbus: bool, data: [u32; 2]) -> bool {
        if xbus {
            return self.local.read_dmem::<8>(address) != [0; 8];
        }
        self.lookup(
            address,
            (u64::from(data[0]) << 32 | u64::from(data[1])).to_be_bytes(),
        ) != [0; 8]
    }
    pub(crate) fn dma(&mut self, to_sp: bool, sp: u16, dram: u32, data: &[u8]) {
        let imem = sp & 4096 != 0;
        if imem && to_sp {
            self.overwritten(4096);
            return;
        }
        for (i, beat) in data.chunks_exact(8).enumerate() {
            let a = dram + 8 * i as u32;
            let d = u32::from(sp) + 8 * i as u32;
            let value = beat.try_into().expect("one DMA beat");
            if to_sp {
                let marks = self.lookup(a, value);
                self.live |= marks != [0; 8];
                self.local.write_dmem(d, &marks);
            } else {
                let marks = if imem {
                    [0; 8]
                } else {
                    self.local.read_dmem(d)
                };
                if marks == [0; 8] {
                    if let Some(page) = self.ram.get_mut(&(a >> 12)) {
                        std::sync::Arc::make_mut(page).remove(&a);
                    }
                } else {
                    std::sync::Arc::make_mut(self.ram.entry(a >> 12).or_default())
                        .insert(a, (value, marks));
                }
            }
        }
    }

    pub(super) fn step(&mut self, word: u32, base: u32) {
        if !self.live {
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
        let selected = |i: usize| {
            source[match e {
                0 | 1 => i,
                2 | 3 => (i & 6) | (e & 1),
                4..=7 => (i & 4) | (e & 3),
                _ => e & 7,
            }]
        };
        if f >= 0x30 {
            let lane = vs & 7;
            let input = source[e & 7];
            lanes[vd][lane] = match f {
                0x33 => selected(lane),
                0x32 | 0x36 => std::mem::replace(&mut self.divider, input),
                0x30 | 0x34 => {
                    self.divider = input;
                    input
                }
                0x31 | 0x35 => {
                    self.divider |= input;
                    self.divider
                }
                _ => return,
            };
        } else {
            for (i, acc) in self.accumulator.iter_mut().enumerate() {
                let mask = lanes[vs][i] | selected(i);
                *acc = match f {
                    0x1d => *acc,
                    0x08..=0x0f => *acc | mask,
                    0x11 | 0x2c if vs == vt && e <= 1 => 0,
                    _ => mask,
                };
            }
            lanes[vd] = self.accumulator;
        }
    }
}

#[cfg(all(test, feature = "native-rsp"))]
impl Camera {
    pub(super) fn assert_matches(&self, other: &Self) {
        assert_eq!(self.local.bytes(), other.local.bytes());
        assert_eq!(self.scalar, other.scalar);
        assert_eq!(self.vector.registers, other.vector.registers);
        assert_eq!(self.accumulator, other.accumulator);
        assert_eq!(self.divider, other.divider);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn camera_survives_a_split_dma_but_not_replaced_data() {
        let mut c = Camera::default();
        c.projection(0);
        c.step(0xc8012000, 0); // lqv v1[0], 0
        c.step(0xe8012001, 0); // sqv v1[0], 16
        c.dma(false, 16, 128, &[1; 16]);
        assert!(c.marked(128, false, [0x01010101; 2]));
        assert!(!c.marked(128, false, [0; 2]));
        let saved = c.clone();
        c.dma(true, 16, 128, &[0; 8]);
        assert!(!c.marked(16, true, [0; 2]));
        assert!(saved.marked(16, true, [0; 2]));
        c.dma(true, 0x1000, 0, &[0; 8]);
        c.step(0xe8012001, 0);
        assert!(!c.marked(16, true, [0; 2]));
    }
}
