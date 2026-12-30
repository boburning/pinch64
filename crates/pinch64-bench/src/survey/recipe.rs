// SPDX-License-Identifier: GPL-3.0-or-later

//! Public header fields, two generic cold boots and a fixed scratch card.
//! None of these identifies the edition or establishes successful gameplay.

use anyhow::{Result, ensure};
use encoding_rs::SHIFT_JIS;
use pinch64_artifacts::{cartridge::Cartridge, digest, hash_hex};
use std::fmt::Write;

pub(super) struct Image {
    pub title: String,
    pub region: String,
    pub revision: String,
    pub sha256: String,
}

impl Image {
    pub fn from_header(cartridge: &Cartridge) -> Self {
        let data = &cartridge.bytes;
        let (name, malformed) = SHIFT_JIS.decode_without_bom_handling(&data[0x20..0x34]);
        let cleaned: String = name
            .chars()
            .map(|ch| {
                if crate::printable(ch.encode_utf8(&mut [0; 4])) {
                    ch
                } else {
                    ' '
                }
            })
            .collect();
        let code = &data[0x3b..0x3f];
        let title = if malformed || !cleaned.chars().any(char::is_alphanumeric) {
            let suffix = if code.iter().all(u8::is_ascii_graphic) {
                String::from_utf8(code.to_vec()).unwrap()
            } else {
                hash_hex(code.iter().copied())
            };
            format!("Untitled image {suffix}")
        } else {
            cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
        };
        let region = match code[3] {
            b'E' => "NTSC-U".into(),
            b'J' => "NTSC-J".into(),
            b'P' => "PAL".into(),
            0 => "Unspecified (00), NTSC default".into(),
            b'B' => "PAL-M (B)".into(),
            country if b"ACGKN".contains(&country) => format!("NTSC ({})", country as char),
            country if b"DFHILSUWXYZ".contains(&country) => format!("PAL ({})", country as char),
            country => format!("Country code {country:02X}"),
        };
        Self {
            title,
            region,
            revision: data[0x3f].to_string(),
            sha256: cartridge.digest.clone(),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Route {
    Start,
    Varied,
}

impl Route {
    pub fn name(self) -> &'static str {
        match self {
            Self::Start => "start-a",
            Self::Varied => "varied-pak",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Start => {
                "Port 1 rests, then presses Start every 90 requests and A 45 requests after each Start. No Pak."
            }
            Self::Varied => concat!(
                "Port 1 holds an empty formatted Controller Pak and alternates Start, D-pad, stick, ",
                "Z, R, L and B presses with A every 30 requests."
            ),
        }
    }

    pub fn script(self, fields: u32) -> Result<String> {
        const START: (u16, i8, i8) = (0x1000, 0, 0);
        const A: (u16, i8, i8) = (0x8000, 0, 0);
        const VARIED: &[(u16, i8, i8)] = &[
            START,
            (0x0400, 0, 0),
            (0x0100, 0, 0),
            (0x0200, 0, 0),
            (0x0800, 0, 0),
            (0, 0, -80),
            (0, 80, 0),
            (0, -80, 0),
            (0x2000, 0, 0),
            (0x0010, 0, 0),
            (0x0020, 0, 0),
            (0x4000, 0, 0),
        ];
        let (moves, step) = match self {
            Self::Start => (&[START][..], 90),
            Self::Varied => (VARIED, 60),
        };
        let mut script = String::from("0 0x0000 0 0\n");
        let begin = u64::from(window(fields));
        let end = u64::from(fields);
        for (n, field) in (begin..end).step_by(step).enumerate() {
            for (when, (buttons, x, y)) in [
                (field, moves[n % moves.len()]),
                (field + step as u64 / 2, A),
            ] {
                if when + 6 < end {
                    writeln!(
                        script,
                        "{when} 0x{buttons:04x} {x} {y}\n{} 0x0000 0 0",
                        when + 6
                    )
                    .unwrap();
                    // Match pinch64-headless/src/run.rs INPUT_READ_LIMIT.
                    ensure!(
                        script.len() <= 16 * 1024 * 1024,
                        "survey script exceeds the headless input limit"
                    );
                }
            }
        }
        Ok(script)
    }
}

/// First input and size of the final picture window in requests.
pub(super) fn window(fields: u32) -> u32 {
    600.min(fields / 6)
}

pub(super) const CARD_SHA: &str =
    "aa8fd4aba426dd6bef902fa6e081a4c6df6a266418288fd54f882b66b8b817e6";

/// Authored survey fixture. Pin the one ID used by this route to the
/// new_controller_pak(0x70696e63683634) image at a7274a8. Avoid linking
/// a copy of the emulator under observation merely to generate a card.
pub(super) fn card() -> Vec<u8> {
    let mut card = vec![0; 32768];
    const ID: [u8; 32] = [
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0x70, 0x69, 0x6e, 0x63, 0x68, 0x36, 0x34, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 1, 1, 0, 0x04, 0x7b, 0xfb, 0x77,
    ];
    for offset in [0x20, 0x60, 0x80, 0xc0] {
        card[offset..offset + 32].copy_from_slice(&ID);
    }
    card[0x101] = 113;
    for page in 5..128 {
        card[0x101 + 2 * page] = 3;
    }
    card.copy_within(0x100..0x200, 0x200);
    debug_assert_eq!(digest(&card), CARD_SHA);
    card
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_public_header_is_bounded_and_never_assumes_a_file_name() {
        let mut cart = Cartridge {
            bytes: vec![0; 4096],
            raw: String::new(),
            digest: String::new(),
        };
        for (input, code, title, region) in [
            (
                &b"  TWO\0\x01 WORDS\x1b "[..],
                *b"NXXD",
                "TWO WORDS",
                "PAL (D)",
            ),
            (
                b"TWENTY CHARACTERS OK",
                *b"NXXB",
                "TWENTY CHARACTERS OK",
                "PAL-M (B)",
            ),
            (b"\xce\xdf\xb9\xd3\xdd", *b"NXXJ", "ﾎﾟｹﾓﾝ", "NTSC-J"),
            (
                b"\xff\xfe",
                [0; 4],
                "Untitled image 00000000",
                "Unspecified (00), NTSC default",
            ),
            (b"\0", *b"NXXE", "Untitled image NXXE", "NTSC-U"),
            (b"TEST", *b"NXX\x7f", "TEST", "Country code 7F"),
        ] {
            cart.bytes[0x20..0x34].fill(0);
            cart.bytes[0x20..0x20 + input.len()].copy_from_slice(input);
            cart.bytes[0x34..0x3b].copy_from_slice(b"OUTSIDE");
            cart.bytes[0x3b..0x3f].copy_from_slice(&code);
            let image = Image::from_header(&cart);
            assert_eq!(image.title, title);
            assert_eq!(image.region, region);
        }
    }

    #[test]
    fn established_scripts_and_card_are_byte_stable() {
        assert_eq!(digest(&card()), CARD_SHA);
        // Independent script pins from the b2228052 runner.
        for (n, a, b) in [
            (
                60,
                "ae7ffcbc0043fb881aa00fb7e66b73f9a35aff7645e9df829212d6cd892a5f7d",
                "be3f3f47ea8d9bc1c0ff850a90025a90c12076c7c755edee3f092442ebdf395b",
            ),
            (
                120,
                "a25b6fcc9e49ac153124a88cd788105ba7714c8b0f83609df37ba575f55e3535",
                "858f51613872bf257e9fdc729d5f5e142bcd410ee8f0552da77350fa2879c46b",
            ),
            (
                3600,
                "af9b8c2c1d9898880a1aeba9a2f8c5295e983b8dfe5455a15eb02de1293838cc",
                "808741376c8125ab63f3b82d5ae5c76bbf875f383f552cbb01d5fcdf425d78ff",
            ),
        ] {
            assert_eq!(digest(Route::Start.script(n).unwrap().as_bytes()), a);
            assert_eq!(digest(Route::Varied.script(n).unwrap().as_bytes()), b);
        }
    }
}
