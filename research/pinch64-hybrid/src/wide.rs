// SPDX-License-Identifier: GPL-3.0-or-later

//! A wider view from a camera routine that many games share. Between fields,
//! look in RDRAM for routines whose words match a signature, and lead each
//! one through a few added words that scale its width-to-height ratio, or its
//! left and right edges, by 4/3. Research for #4, off unless `PINCH64_WIDE`
//! names a file of signatures.

use std::sync::{LazyLock, Mutex};

/// Where the added words go: a part of the exception vectors' page that the
/// system library leaves alone. Used only while it holds zeros. The factor
/// comes first.
const SPACE: std::ops::Range<u32> = 0x320..0x3f0;
/// Fields between two looks.
const EVERY: u64 = 10;
/// Words of a routine's start that move into the added words.
const MOVED: usize = 4;

struct Signature {
    /// The registers to scale, which hold floats by the o32 rules.
    scaled: Vec<u32>,
    /// Value and mask of each word.
    words: Vec<(u32, u32)>,
}

struct Wide {
    signatures: Vec<Signature>,
    from: u64,
    next: u32,
    /// The added words so far: where, the registers and the moved words.
    made: Vec<(u32, Vec<u32>, [u32; MOVED])>,
}

static WIDE: LazyLock<Option<Mutex<Wide>>> = LazyLock::new(|| {
    let path = std::env::var_os("PINCH64_WIDE")?;
    let text = std::fs::read_to_string(path).expect("a file of signatures");
    let hex = |text: &str| u32::from_str_radix(text, 16).expect("a hexadecimal word");
    let signatures = text.lines().map(|line| {
        let mut parts = line.split_whitespace();
        let scaled = parts.next().expect("registers");
        Signature {
            scaled: scaled
                .split(',')
                .map(|r| r.parse().expect("a register"))
                .collect(),
            words: parts
                .map(|pair| {
                    let (value, mask) = pair.split_once('/').expect("VALUE/MASK");
                    (hex(value), hex(mask))
                })
                .collect(),
        }
    });
    Some(Mutex::new(Wide {
        signatures: signatures.collect(),
        from: crate::setting("PINCH64_WIDE_FROM").unwrap_or(0),
        next: SPACE.start + 4,
        made: Vec::new(),
    }))
});

/// The words to store before `field`, with their physical addresses. `read`
/// gives all of RDRAM.
pub fn widen(field: u64, read: impl FnOnce() -> Option<Vec<u8>>) -> Vec<(u32, u32)> {
    let mut stores = Vec::new();
    let Some(wide) = &*WIDE else {
        return stores;
    };
    let mut wide = wide.lock().expect("one machine");
    if field < wide.from || !(field - wide.from).is_multiple_of(EVERY) {
        return stores;
    }
    let Some(ram) = read() else {
        return stores;
    };
    let ram: Vec<u32> = ram
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| u32::from_be_bytes(*word))
        .collect();
    let Wide {
        signatures,
        next: free_from,
        made,
        ..
    } = &mut *wide;
    let mut next = *free_from;
    if ram[SPACE.start as usize / 4] == 0 {
        stores.push((SPACE.start, (4.0f32 / 3.0).to_bits()));
    }
    for (at, window) in ram.iter().enumerate() {
        for signature in &*signatures {
            let (value, mask) = signature.words[0];
            if window & mask != value || at + signature.words.len() > ram.len() {
                continue;
            }
            let here = &ram[at..at + signature.words.len()];
            if !signature
                .words
                .iter()
                .zip(here)
                .all(|((value, mask), word)| word & mask == *value)
            {
                continue;
            }
            let moved = here[..MOVED].try_into().expect("four");
            if here[..MOVED].iter().any(|&word| jumps(word)) {
                eprintln!("wide: field {field} cannot move the start of {:#x}", 4 * at);
                continue;
            }
            // A game that loads the routine again gets the same added words.
            let old = made.iter().find(|(start, scaled, of)| {
                *scaled == signature.scaled
                    && *of == moved
                    && added(*start, scaled, moved)
                        .iter()
                        .eq(ram[*start as usize / 4..].iter().take(added_len(scaled)))
            });
            if let Some(&(start, ..)) = old {
                stores.extend((4 * at as u32..).step_by(4).zip(lead(start)));
                break;
            }
            let added = added(next, &signature.scaled, moved);
            let end = next + 4 * added.len() as u32;
            let free = ram[next as usize / 4..end as usize / 4]
                .iter()
                .all(|&word| word == 0);
            if end > SPACE.end || !free {
                eprintln!("wide: field {field} no space for {:#x}", 4 * at);
                continue;
            }
            eprintln!(
                "wide: field {field} routine at {:#x}, {} words, added at {next:#x}",
                4 * at,
                here.len()
            );
            stores.extend((next..).step_by(4).zip(added));
            stores.extend((4 * at as u32..).step_by(4).zip(lead(next)));
            made.push((next, signature.scaled.clone(), moved));
            next = end;
            break;
        }
    }
    *free_from = next;
    stores
}

/// Call the added words. The caller's return address stays, and at and t9 are
/// free at a routine's start.
fn lead(added: u32) -> [u32; MOVED] {
    [
        0x3c01_8000,         // lui at, 0x8000
        0x3421_0000 | added, // ori at, at, added
        0x0020_c809,         // jalr t9, at
        0,
    ]
}

/// Whether a word jumps or branches, so it only works where it is.
fn jumps(word: u32) -> bool {
    match word >> 26 {
        0 => matches!(word & 63, 8 | 9),
        17 => word >> 21 & 31 == 8,
        op => matches!(op, 1..=7 | 20..=23),
    }
}

/// How many words [`added`] gives.
fn added_len(scaled: &[u32]) -> usize {
    1 + 4 * scaled.len() + MOVED + 1
}

/// The words for `next`, where at points.
fn added(next: u32, scaled: &[u32], moved: [u32; MOVED]) -> Vec<u32> {
    let mut words = vec![0xc424_0000 | (SPACE.start.wrapping_sub(next) & 0xffff)]; // lwc1 f4
    for register in scaled {
        words.extend([
            0x4480_3000 | register << 16, // mtc1 register, f6
            0,
            0x4604_3182,                  // mul.s f6, f6, f4
            0x4400_3000 | register << 16, // mfc1 register, f6
        ]);
    }
    words.extend(&moved[..MOVED - 1]);
    words.extend([0x0320_0008, moved[MOVED - 1]]); // jr t9
    words
}

/// With `PINCH64_WIDE_DUMP=PREFIX:FIELD,FIELD`, where to write all of RDRAM
/// before this field.
pub fn dump_path(field: u64) -> Option<String> {
    let wanted = std::env::var("PINCH64_WIDE_DUMP").ok()?;
    let (prefix, fields) = wanted.split_once(':').expect("PREFIX:FIELDS");
    fields
        .split(',')
        .any(|one| one.parse() == Ok(field))
        .then(|| format!("{prefix}{field}.ram"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn added_words_scale_run_the_moved_start_and_go_back() {
        let moved = [0x27bd_ffd0, 0x4486_7000, 0xafbf_0014, 0xafa7_003c];
        let words = added(0x324, &[7], moved);
        assert_eq!(words.len(), added_len(&[7]));
        assert_eq!(words[0], 0xc424_fffc); // lwc1 f4, -4(at)
        assert_eq!(words[1], 0x4487_3000); // mtc1 a3, f6
        assert_eq!(words[4], 0x4407_3000); // mfc1 a3, f6
        // The last moved word sits in the delay slot of the way back.
        assert_eq!(
            words[5..],
            [moved[0], moved[1], moved[2], 0x0320_0008, moved[3]]
        );
        assert_eq!(lead(0x324)[1], 0x3421_0324);
    }

    #[test]
    fn a_start_that_jumps_is_known() {
        for word in [
            0x0c00_0000,
            0x03e0_0008,
            0x1000_0001,
            0x4501_0001,
            0x0411_0000,
        ] {
            assert!(jumps(word), "{word:#x}");
        }
        for word in [0, 0x27bd_ffd0, 0x4487_3000, 0x4600_7121, 0xafbf_0014] {
            assert!(!jumps(word), "{word:#x}");
        }
    }
}
