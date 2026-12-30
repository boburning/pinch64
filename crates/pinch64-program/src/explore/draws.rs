// SPDX-License-Identifier: GPL-3.0-or-later

//! The v1 explorer's generator is part of every published recipe. Preserve
//! the integer-key MT19937 stream, rejection sampling, 53-bit draws and
//! batch selection order of Random.choice/choices. See the pinned traces.

use super::script::Line;
use rand_mt::Mt;

const STYLES: [&str; 7] = ["mash", "mash", "play", "play", "play", "walk", "idle"];
const STICK: [(i8, i8); 9] = [
    (0, 0),
    (0, 80),
    (0, -80),
    (80, 0),
    (-80, 0),
    (57, 57),
    (-57, 57),
    (57, -57),
    (-57, -57),
];
// A, B, Z, START, D-pad, L, R, C-buttons.
const BUTTONS: [(u16, f64); 14] = [
    (0x8000, 0.30),
    (0x4000, 0.20),
    (0x2000, 0.15),
    (0x1000, 0.02),
    (0x0800, 0.06),
    (0x0400, 0.06),
    (0x0200, 0.06),
    (0x0100, 0.06),
    (0x0020, 0.03),
    (0x0010, 0.10),
    (0x0008, 0.06),
    (0x0004, 0.06),
    (0x0002, 0.06),
    (0x0001, 0.06),
];
const WALK: u16 = 0xe01f;

pub(super) struct Draws(Mt);

impl Draws {
    pub fn new(seed: u32) -> Self {
        Self(Mt::new_with_key([seed]))
    }

    fn choice<T: Copy>(&mut self, items: &[T]) -> T {
        let bits = items.len().ilog2() + 1;
        loop {
            let index = (self.0.next_u32() >> (32 - bits)) as usize;
            if let Some(&value) = items.get(index) {
                return value;
            }
        }
    }

    fn random(&mut self) -> f64 {
        let hi = u64::from(self.0.next_u32() >> 5);
        let lo = u64::from(self.0.next_u32() >> 6);
        ((hi << 26) | lo) as f64 / (1u64 << 53) as f64
    }

    /// Draw a whole round from the current pool before any visit changes
    /// its weight. Favor snapshots that discovered more, were tried less
    /// and came later.
    pub fn parents(
        &mut self,
        pool: impl ExactSizeIterator<Item = (usize, u32)>,
        tries: u32,
    ) -> Vec<usize> {
        let count = pool.len();
        let mut total = 0.0;
        let cumulative: Vec<_> = pool
            .enumerate()
            .map(|(place, (new, visits))| {
                let weight = ((1 + new) as f64).sqrt() / f64::from(1 + visits)
                    * (1.0 + place as f64 / count as f64);
                total += weight;
                total
            })
            .collect();
        (0..tries)
            .map(|_| {
                let draw = self.random() * total;
                cumulative[..count - 1].partition_point(|&ceiling| ceiling <= draw)
            })
            .collect()
    }

    /// Append one segment to an absolute-field script. Work in u64 so the
    /// last release or pause can lie past u32::MAX and be discarded.
    pub fn segment(&mut self, lines: &mut Vec<Line>, start: u32, end: u32) -> &'static str {
        let style = self.choice(&STYLES);
        let mut at = u64::from(start);
        let end = u64::from(end);
        let mut change = |field: u64, buttons, x, y| {
            if field < end {
                lines.push(Line {
                    field: field as u32,
                    buttons,
                    x,
                    y,
                });
            }
        };
        while at < end {
            match style {
                "idle" => {
                    change(at, 0, 0, 0);
                    break;
                }
                "mash" => {
                    change(at, self.choice(&[0x1000, 0x8000, 0x9000, 0x4000]), 0, 0);
                    change(at + 3, 0, 0, 0);
                    at += self.choice(&[8u64, 12, 20, 30]);
                }
                _ => {
                    let dwell = self.choice(&[4u64, 8, 15, 30, 60, 90]);
                    let mut buttons = 0;
                    for (bit, chance) in BUTTONS {
                        if self.random() < chance {
                            buttons |= bit;
                        }
                    }
                    if style == "walk" {
                        buttons &= WALK;
                    }
                    let (x, y) = if self.random() < 0.8 {
                        self.choice(&STICK)
                    } else {
                        (0, 0)
                    };
                    change(at, buttons, x, y);
                    if self.random() < 0.3 {
                        change(at + dwell / 2, 0, x, y);
                    }
                    at += dwell;
                }
            }
        }
        style
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{digest, explore::script::text};
    use std::collections::BTreeSet;

    #[test]
    fn pinned_v1_scripts_and_parent_choices() {
        // Captured before the migration. Changing one digest changes
        // previously published recipes and requires a format decision.
        for (seed, expected) in ["1c27032aee4e6777", "c3de0fce5730d903", "753843b460598303"]
            .into_iter()
            .enumerate()
        {
            let mut draws = Draws::new(seed as u32);
            let mut script = vec![];
            for n in 0..40 {
                draws.segment(&mut script, n * 600, n * 600 + 600);
            }
            let picks = draws.parents((0..7).map(|n| (50 * n, (n % 3) as u32)), 40);
            let trace = format!("{}{:?}", text(&script), picks);
            assert_eq!(&digest(trace.as_bytes())[..16], expected);
        }
    }

    #[test]
    fn all_styles_use_ascending_absolute_fields_and_allowed_controls() {
        let mut styles = BTreeSet::new();
        for seed in 0..300 {
            let start = u32::MAX - 600;
            let mut script = vec![];
            let style = Draws::new(seed).segment(&mut script, start, u32::MAX);
            styles.insert(style);
            assert_eq!(script[0].field, start);
            assert!(script.windows(2).all(|rows| rows[0].field < rows[1].field));
            for line in &script {
                assert!(line.field < u32::MAX);
                assert!(STICK.contains(&(line.x, line.y)));
                if style == "walk" {
                    assert_eq!(line.buttons & !WALK, 0);
                }
            }
            if style == "idle" {
                assert_eq!(text(&script), format!("{start} 0x0000 0 0\n"));
            }
        }
        assert_eq!(styles, BTreeSet::from(["mash", "play", "walk", "idle"]));
    }
}
