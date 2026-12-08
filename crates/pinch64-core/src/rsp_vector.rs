// SPDX-License-Identifier: GPL-3.0-or-later

use sha2::{Digest, Sha256};

#[derive(Clone, Default)]
pub(crate) struct VectorUnit {
    registers: [[u8; 16]; 32],
    // High, middle, then low accumulator slices, each in vector lane order.
    accumulator: [[u8; 16]; 3],
}

impl VectorUnit {
    pub(crate) fn read_scalar(&self, register: usize, byte: usize) -> u32 {
        let vector = &self.registers[register];
        i16::from_be_bytes([vector[byte], vector[(byte + 1) & 15]]) as i32 as u32
    }

    pub(crate) fn write_scalar(&mut self, register: usize, byte: usize, value: u32) {
        let vector = &mut self.registers[register];
        let [high, low] = (value as u16).to_be_bytes();
        vector[byte] = high;
        if byte < 15 {
            vector[byte + 1] = low;
        }
    }

    pub(crate) fn execute(&mut self, word: u32) -> bool {
        let function = word & 63;
        let element = ((word >> 21) & 15) as usize;
        let vd = ((word >> 6) & 31) as usize;
        let value = match function {
            0x1d => match element {
                8..=10 => self.accumulator[element - 8],
                _ => [0; 16],
            },
            0x28..=0x2d => {
                let vs = ((word >> 11) & 31) as usize;
                let vt = ((word >> 16) & 31) as usize;
                let left = &self.registers[vs];
                let right = &self.registers[vt];
                let result = std::array::from_fn(|byte| {
                    let lane = byte / 2;
                    let selected_lane = match element {
                        0 | 1 => lane,
                        2 | 3 => (lane & !1) | (element & 1),
                        4..=7 => (lane & !3) | (element & 3),
                        _ => element & 7,
                    };
                    let a = left[byte];
                    let b = right[2 * selected_lane + byte % 2];
                    match function {
                        0x28 => a & b,
                        0x29 => !(a & b),
                        0x2a => a | b,
                        0x2b => !(a | b),
                        0x2c => a ^ b,
                        0x2d => !(a ^ b),
                        _ => unreachable!("qualified vector boolean function"),
                    }
                });
                self.accumulator[2] = result;
                result
            }
            _ => return false,
        };
        self.registers[vd] = value;
        true
    }

    pub(crate) fn hash_state(&self, hash: &mut Sha256) {
        for vector in &self.registers {
            hash.update(vector);
        }
        for slice in &self.accumulator {
            hash.update(slice);
        }
    }
}
