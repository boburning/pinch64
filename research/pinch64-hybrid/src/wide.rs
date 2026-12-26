// SPDX-License-Identifier: GPL-3.0-or-later

//! A wider view from a camera routine that many games share. Between fields,
//! look in RDRAM for routines whose words match a signature. When the guest
//! calls one, the engine scales its width-to-height ratio, or its left and
//! right edges, by 4/3 on entry. Nothing is written to guest memory, so a
//! game cannot erase the change while it starts, and loading other code there
//! ends it. Research for #4, off unless `PINCH64_WIDE` names a file of
//! signatures.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};

use crate::prepare::Installed;
use crate::region::Region;

/// Fields between two looks.
const EVERY: u64 = 2;

struct Signature {
    run: crate::RegionFn,
    /// Value and mask of each word.
    words: Vec<(u32, u32)>,
}

struct Wide {
    signatures: Vec<Signature>,
    from: u64,
    known: HashSet<(u32, Vec<u32>)>,
}

static WIDE: LazyLock<Option<Mutex<Wide>>> = LazyLock::new(|| {
    let path = std::env::var_os("PINCH64_WIDE")?;
    let text = std::fs::read_to_string(path).expect("a file of signatures");
    Some(Mutex::new(Wide {
        signatures: text.lines().map(Signature::parse).collect(),
        from: crate::setting("PINCH64_WIDE_FROM").unwrap_or(0),
        known: HashSet::new(),
    }))
});

static NEW: AtomicBool = AtomicBool::new(false);
static FOUND: Mutex<Vec<Installed>> = Mutex::new(Vec::new());

impl Signature {
    /// A line has the registers to scale, then VALUE/MASK for each word.
    fn parse(line: &str) -> Self {
        let hex = |text: &str| u32::from_str_radix(text, 16).expect("a hexadecimal word");
        let mut parts = line.split_whitespace();
        Self {
            run: match parts.next() {
                Some("7") => crate::hybrid_widen_ratio,
                Some("5,6") => crate::hybrid_widen_edges,
                other => panic!("registers 7 or 5,6, not {other:?}"),
            },
            words: parts
                .map(|pair| {
                    let (value, mask) = pair.split_once('/').expect("VALUE/MASK");
                    (hex(value), hex(mask))
                })
                .collect(),
        }
    }

    fn matches(&self, words: &[u32]) -> bool {
        words.len() == self.words.len()
            && self
                .words
                .iter()
                .zip(words)
                .all(|((value, mask), word)| word & mask == *value)
    }
}

/// Look for routines before `field`. `read` gives all of RDRAM. From field
/// `PINCH64_HIDE_RECTANGLES` on, leave out texture rectangles.
pub fn look(field: u64, read: impl FnOnce() -> Option<Vec<u8>>) {
    if crate::setting("PINCH64_HIDE_RECTANGLES").is_some_and(|from| field >= from) {
        pinch64_core::flat::HIDE_RECTANGLES.store(true, Ordering::Relaxed);
    }
    let Some(wide) = &*WIDE else {
        return;
    };
    crate::shape::start();
    let mut wide = wide.lock().expect("one machine");
    if field < wide.from || !(field - wide.from).is_multiple_of(EVERY) {
        return;
    }
    let Some(ram) = read() else {
        return;
    };
    let ram: Vec<u32> = ram
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| u32::from_be_bytes(*word))
        .collect();
    let Wide {
        signatures, known, ..
    } = &mut *wide;
    for (at, &first) in ram.iter().enumerate() {
        for signature in &*signatures {
            let (value, mask) = signature.words[0];
            if first & mask != value {
                continue;
            }
            let Some(words) = ram.get(at..at + signature.words.len()) else {
                continue;
            };
            let entry = 0x8000_0000 | (4 * at as u32);
            if !signature.matches(words) || !known.insert((entry, words.to_vec())) {
                continue;
            }
            eprintln!(
                "wide: field {field} routine at {entry:#x}, {} words",
                words.len()
            );
            FOUND.lock().expect("one engine").push(Installed {
                region: Region {
                    loose: Vec::new(),
                    entry,
                    leaders: vec![entry],
                    spans: vec![(entry, words.to_vec())],
                },
                run: signature.run,
            });
            NEW.store(true, Ordering::Release);
        }
    }
}

/// What [`look`] found since the last call.
pub(crate) fn found() -> Vec<Installed> {
    if !NEW.swap(false, Ordering::Acquire) {
        return Vec::new();
    }
    std::mem::take(&mut *FOUND.lock().expect("one engine"))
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
    fn a_signature_ignores_masked_bits_only() {
        let signature = Signature::parse("7 27bdffd0/ffffffff 3c010000/ffff0000");
        assert!(signature.matches(&[0x27bd_ffd0, 0x3c01_8012]));
        assert!(!signature.matches(&[0x27bd_ffd0, 0x3c02_8012]));
        assert!(!signature.matches(&[0x27bd_ffd8, 0x3c01_8012]));
        assert!(!signature.matches(&[0x27bd_ffd0]));
    }
}
