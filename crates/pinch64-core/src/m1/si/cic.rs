// SPDX-License-Identifier: GPL-3.0-or-later

//! The CIC-NUS-6105/7105 challenge that the PIF relays after boot.

/// PIF RAM bytes that carry the challenge out and the response back.
pub(super) const CHALLENGE: std::ops::Range<usize> = 0x30..0x3f;

/// Replace the 30 challenge nibbles, high nibble first, with the X105
/// response.
///
/// This follows the algorithm X-Scale derived from recorded hardware
/// challenge/response pairs, as the pinned ares `CIC::challenge` and
/// mupen64plus `n64_cic_nus_6105` implement it.
pub(super) fn x105_respond(bytes: &mut [u8; 15]) {
    const LUT: [[u8; 16]; 2] = [
        [
            0x4, 0x7, 0xa, 0x7, 0xe, 0x5, 0xe, 0x1, 0xc, 0xf, 0x8, 0xf, 0x6, 0x3, 0x6, 0x9,
        ],
        [
            0x4, 0x1, 0xa, 0x7, 0xe, 0x5, 0xe, 0x1, 0xc, 0x9, 0x8, 0x5, 0x6, 0x3, 0xc, 0x9,
        ],
    ];
    let mut key = 0xb_u8;
    let mut table = 0;
    for byte in bytes.iter_mut() {
        let mut nibbles = [*byte >> 4, *byte & 0xf];
        for nibble in &mut nibbles {
            let data = key.wrapping_add(nibble.wrapping_mul(5)) & 0xf;
            *nibble = data;
            key = LUT[table][usize::from(data)];
            let negative = data & 8 != 0;
            let magnitude = if negative { !data & 7 } else { data & 7 };
            let mut next = if magnitude % 3 == 1 {
                negative
            } else {
                !negative
            };
            if table == 1 {
                if data == 0x1 || data == 0x9 {
                    next = true;
                }
                if data == 0xb || data == 0xe {
                    next = false;
                }
            }
            table = usize::from(next);
        }
        *byte = nibbles[0] << 4 | nibbles[1];
    }
}

#[cfg(test)]
mod tests {
    use super::x105_respond;

    #[test]
    fn x105_responses_match_the_transcribed_reference() {
        // Generated with a separate transcription of mupen64plus
        // n64_cic_nus_6105.c at eb40331, nibble arrays high nibble first.
        for (challenge, response) in [
            (
                [0x00; 15],
                [
                    0xbf, 0x9f, 0x9f, 0x9f, 0x9f, 0x9f, 0x9f, 0x9f, 0x9f, 0x9f, 0x9f, 0x9f, 0x9f,
                    0x9f, 0x9f,
                ],
            ),
            (
                [
                    0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c,
                    0x1d, 0x1e,
                ],
                [
                    0x04, 0x3c, 0xb9, 0xeb, 0x42, 0xf2, 0xf7, 0x61, 0x66, 0x34, 0x39, 0xe3, 0xc2,
                    0xfa, 0xd9,
                ],
            ),
            (
                [0xff; 15],
                [
                    0x69, 0x49, 0xa3, 0x25, 0x0f, 0x49, 0xa3, 0x25, 0x0f, 0x49, 0xa3, 0x25, 0x0f,
                    0x49, 0xa3,
                ],
            ),
        ] {
            let mut bytes = challenge;
            x105_respond(&mut bytes);
            assert_eq!(bytes, response, "{challenge:02x?}");
        }
    }
}
