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

/// RAM with its hidden RDRAM, when the profile has it, for writers that pass
/// both through several calls.
pub(crate) struct Rdram<'a> {
    pub(crate) data: &'a mut [u8],
    pub(crate) hidden: Option<&'a mut [u8]>,
}

/// Updates `hidden` after a single masked transfer wrote `ram[range]`.
pub(crate) fn transfer(hidden: Option<&mut [u8]>, ram: &[u8], range: Range<usize>) {
    let Some(hidden) = hidden else {
        return;
    };
    let mut index = range.start;
    while index < range.end {
        let half = index / 2;
        let odd_lsb = ram[half * 2 + 1] & 1;
        if index.is_multiple_of(2) && index + 1 < range.end {
            hidden[half] = odd_lsb * 0b11;
            index += 2;
        } else {
            byte(hidden, ram, index);
            index += 1;
        }
    }
}

/// Updates `hidden` after `ram[range]` was written one byte transfer at a time,
/// as ares models PI DMA (`n64/pi/dma.cpp`, `write<Byte>`).
pub(crate) fn bytewise(hidden: Option<&mut [u8]>, ram: &[u8], range: Range<usize>) {
    let Some(hidden) = hidden else {
        return;
    };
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

    #[test]
    fn transfers_follow_the_halfword_and_byte_rules() {
        let ram = [0x00, 0x01, 0x00, 0x00, 0xff, 0xff, 0x00, 0x03];
        let mut hidden = [0b10, 0b01, 0b10, 0b11];
        // Bytes 1..7: odd byte 1 alone, halfwords 1 and 2, even byte 6 alone.
        transfer(Some(&mut hidden), &ram, 1..7);
        assert_eq!(hidden, [0b11, 0b00, 0b11, 0b01]);
        let mut hidden = [0b11; 4];
        bytewise(Some(&mut hidden), &ram, 0..8);
        assert_eq!(hidden, [0b01, 0b00, 0b01, 0b01]);
    }
}
