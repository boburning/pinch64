// SPDX-License-Identifier: MIT
//
// Adapted from jago85/PifChecksum at 9cceba3b390191a3ffb2251f16aecbe456215409.
//
// Copyright (c) 2019 jago85
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.

const MAGIC: u32 = 0x6c07_8965;

pub(crate) fn checksum(ipl3: &[u8; 0x0fc0], seed: u8) -> [u8; 6] {
    let mut words = ipl3
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(u32::from_be_bytes)
        .peekable();
    let first = *words.peek().expect("fixed IPL3 length");
    let initial = MAGIC.wrapping_mul(u32::from(seed)).wrapping_add(1) ^ first;
    let mut state = [initial; 16];
    let mut previous = first;
    for position in 1..=1008 {
        let word = words.next().expect("fixed IPL3 length");
        state[0] = state[0].wrapping_add(multiply_fold(
            1007_u32.wrapping_sub(position),
            word,
            position,
        ));
        state[1] = multiply_fold(state[1], word, position);
        state[2] ^= word;
        state[3] = state[3].wrapping_add(multiply_fold(word.wrapping_add(5), MAGIC, position));
        state[9] = if previous < word {
            multiply_fold(state[9], word, position)
        } else {
            state[9].wrapping_add(word)
        };

        let rotated_right = word.rotate_right(previous & 31);
        let rotated_left = word.rotate_left(previous >> 27);
        state[4] = state[4].wrapping_add(rotated_right);
        state[5] = state[5].wrapping_add(rotated_left);
        state[6] = if word < state[6] {
            state[3].wrapping_add(state[6]) ^ word.wrapping_add(position)
        } else {
            state[4].wrapping_add(word) ^ state[6]
        };
        state[7] = multiply_fold(state[7], word.rotate_left(previous & 31), position);
        state[8] = multiply_fold(state[8], word.rotate_right(previous >> 27), position);

        // The final word has no lookahead. IPL2 skips the remaining updates.
        let Some(&next) = words.peek() else {
            break;
        };
        state[15] = multiply_fold(
            multiply_fold(state[15], rotated_left, position),
            next.rotate_left(word >> 27),
            position,
        );
        state[14] = multiply_fold(
            multiply_fold(state[14], rotated_right, position),
            next.rotate_right(word & 31),
            position,
        );
        state[13] = state[13]
            .wrapping_add(word.rotate_right(word & 31))
            .wrapping_add(next.rotate_right(next & 31));
        state[10] = multiply_fold(state[10].wrapping_add(word), next, position);
        state[11] = multiply_fold(state[11] ^ word, next, position);
        state[12] = state[12].wrapping_add(state[8] ^ word);
        previous = word;
    }
    finalize(state)
}

fn multiply_fold(left: u32, right: u32, fallback: u32) -> u32 {
    let multiplier = if right == 0 { fallback } else { right };
    let product = u64::from(left) * u64::from(multiplier);
    let difference = ((product >> 32) as u32).wrapping_sub(product as u32);
    if difference == 0 { left } else { difference }
}

fn finalize(state: [u32; 16]) -> [u8; 6] {
    let [mut first, mut second, mut third, mut fourth] = [state[0]; 4];
    for (index, word) in state.into_iter().enumerate() {
        let index = index as u32;
        first = first.wrapping_add(word.rotate_right(word & 31));
        second = if word < first {
            second.wrapping_add(word)
        } else {
            multiply_fold(second, word, index)
        };
        third = if (word >> 1) & 1 == word & 1 {
            third.wrapping_add(word)
        } else {
            multiply_fold(third, word, index)
        };
        fourth = if word & 1 == 1 {
            fourth ^ word
        } else {
            multiply_fold(fourth, word, index)
        };
    }
    let high = (multiply_fold(first, second, 16) as u16).to_be_bytes();
    let low = (fourth ^ third).to_be_bytes();
    [high[0], high[1], low[0], low[1], low[2], low[3]]
}

#[cfg(test)]
mod tests {
    use super::checksum;

    #[test]
    fn patterned_bootcode_matches_the_defined_c_comparator_for_distinct_seeds() {
        let mut ipl3 = [0; 0x0fc0];
        for (index, byte) in ipl3.iter_mut().enumerate() {
            let rom_offset = index + 0x40;
            *byte = ((rom_offset * 0x53) ^ (rom_offset >> 4)) as u8;
        }
        for (seed, expected) in [
            (0x3f, [0x36, 0x7c, 0x38, 0xa3, 0x96, 0xe3]),
            (0x78, [0x3b, 0x10, 0x8e, 0x66, 0x1f, 0xea]),
            (0x91, [0x6e, 0x94, 0x29, 0x20, 0xe6, 0xeb]),
        ] {
            assert_eq!(checksum(&ipl3, seed), expected, "seed {seed:#04x}");
        }
    }
}
