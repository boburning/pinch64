// SPDX-License-Identifier: GPL-3.0-or-later

// Reciprocal table formulas follow the ares N64 RSP implementation at
// acd2130a4d4c9e7208f61e0ff762895f7c9b8dc6. The square-root table uses an
// integer square root of the strict upper bound in place of an increment loop.
//
// Copyright (c) 2004-2021 ares team, Near et al
// Permission to use, copy, modify, and/or distribute this software for any
// purpose with or without fee is hereby granted, provided that the above
// copyright notice and this permission notice appear in all copies.
// THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES
// WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF
// MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR
// ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
// WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN
// ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF
// OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.

use sha2::{Digest, Sha256};

/// The high half of a double-precision input with bit 16 set, or zero, and the
/// high half of the last result. Plain words, so that compiled blocks can use
/// them in place.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Divider {
    latches: [u32; 2],
}

const PENDING: u32 = 1 << 16;

impl Divider {
    fn pending_high(&self) -> Option<u16> {
        let [pending, _] = self.latches;
        (pending != 0).then_some(pending as u16)
    }

    fn output_high(&self) -> u16 {
        self.latches[1] as u16
    }

    #[cfg(feature = "native-rsp")]
    pub(crate) fn latches(&mut self) -> &mut [u32; 2] {
        &mut self.latches
    }

    pub(crate) fn execute(&mut self, function: u32, operand: u16) -> u16 {
        match function {
            0x32 | 0x36 => {
                self.latches[0] = PENDING | u32::from(operand);
                self.output_high()
            }
            0x30 | 0x31 | 0x34 | 0x35 => {
                let pending_high = self.pending_high();
                let input = if function & 1 != 0
                    && let Some(high) = pending_high
                {
                    (i32::from(high) << 16) | i32::from(operand)
                } else {
                    i32::from(operand as i16)
                };
                let result = reciprocal(input, function & 4 != 0);
                self.latches = [0, result >> 16];
                result as u16
            }
            _ => unreachable!("qualified vector divider function"),
        }
    }

    pub(crate) fn hash_state(&self, hash: &mut Sha256) {
        hash.update(self.output_high().to_be_bytes());
        let pending_high = self.pending_high();
        hash.update([u8::from(pending_high.is_some())]);
        if let Some(high) = pending_high {
            hash.update(high.to_be_bytes());
        }
    }
}

fn reciprocal(input: i32, square_root: bool) -> u32 {
    match input {
        0 => return 0x7fff_ffff,
        -32768 => return 0xffff_0000,
        _ => {}
    }
    // Large negative operands use one's complement for normalization.
    let magnitude = if input > -32768 {
        input.unsigned_abs()
    } else {
        !(input as u32)
    };
    let leading = magnitude.leading_zeros();
    let bucket = (((magnitude << leading) >> 22) & 0x1ff) as usize;
    let (mantissa, scale) = if square_root {
        let index = (bucket & !1) | ((leading & 1) as usize);
        (RECIPROCAL_SQUARE_ROOT[index], (31 - leading) / 2)
    } else {
        (RECIPROCAL[bucket], 31 - leading)
    };
    let result = ((0x1_0000 | u32::from(mantissa)) << 14) >> scale;
    if input < 0 { !result } else { result }
}

/// The mantissas of reciprocals.
pub(crate) static RECIPROCAL: [u16; 512] = {
    let mut table = [0u16; 512];
    table[0] = u16::MAX;
    let mut index = 1;
    while index < table.len() {
        let divisor = 512 + index as u64;
        table[index] = ((((1u64 << 34) / divisor) + 1) >> 8) as u16;
        index += 1;
    }
    table
};

/// The same for reciprocal square roots.
pub(crate) static RECIPROCAL_SQUARE_ROOT: [u16; 512] = {
    let mut table = [0u16; 512];
    let mut index = 0;
    while index < table.len() {
        let divisor = (256 + (index / 2) as u64) << (1 - (index & 1));
        // Find the largest root whose square times divisor is strictly below 2^44.
        table[index] = ((((1u64 << 44) - 1) / divisor).isqrt() >> 1) as u16;
        index += 1;
    }
    table
};
