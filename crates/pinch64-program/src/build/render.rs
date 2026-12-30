// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    Address, Basis, Region, Spans,
    control::{FRAME, JR_RA, absolute},
};
use crate::Relocation;
use anyhow::Result;
use std::fmt::Write;

const ENTERED: usize = 20;
const ENTERED_SHARE: usize = 4;
const FRAME_WORDS: Address = 8;

impl Region<'_> {
    /// Recover a full target when the complementary high/low half of the
    /// address is nearby. ORI zero-extends, other low halves sign-extend.
    fn target(&self, pc: Address, word: u32, kind: Relocation) -> u32 {
        let low = |w: u32| {
            if w >> 26 == 0x0d {
                w & 0xffff
            } else {
                w as i16 as u32
            }
        };
        match kind {
            Relocation::Jump => absolute(pc, word),
            Relocation::Hi16 => {
                for i in 1..=8 {
                    let Some(other) = self.code(pc + 4 * i) else {
                        break;
                    };
                    if Relocation::Lo16.mask(other).is_some() && other >> 21 & 31 == word >> 16 & 31
                    {
                        return (word << 16).wrapping_add(low(other));
                    }
                }
                word << 16
            }
            Relocation::Lo16 => {
                for i in 1..=8 {
                    let Some(other) = self.code(pc - 4 * i) else {
                        break;
                    };
                    if other >> 26 == 0x0f && other >> 16 & 31 == word >> 21 & 31 {
                        return (other << 16).wrapping_add(low(word));
                    }
                }
                low(word)
            }
            Relocation::Data => unreachable!("placement never masks an entire instruction"),
        }
    }

    fn takes_frame(&self, start: Address) -> bool {
        for i in 0..FRAME_WORDS {
            match self.code(start + i * 4) {
                None | Some(JR_RA) => break,
                Some(word) if word >> 15 == FRAME => return true,
                _ => {}
            }
        }
        false
    }

    fn checked(&self, spans: &mut Spans) {
        let called = spans.keys().filter(|at| self.starts[at].called()).count();
        let trusted = called >= ENTERED && called * ENTERED_SHARE >= spans.len();
        spans.retain(|start, _| {
            self.starts[start] != Basis::Swept || trusted && self.takes_frame(*start)
        });
    }
}

#[derive(Default)]
pub(super) struct Listed {
    pub calls: usize,
    pub inferred: usize,
    pub retired: usize,
    pub swept: usize,
    pub bytes: Address,
    pub relocated_sections: usize,
}

pub(super) fn render(regions: &[Region<'_>], check: bool) -> Result<(String, Listed)> {
    // Historical symbol-file bytes, including this first line, are covered
    // by the map digest in a trusted run's fallback receipt.
    let mut text = String::from("# A code map built by tools/bench/map_build.py.\n");
    let mut listed = Listed::default();
    for region in regions {
        let mut spans = region.ends();
        if check {
            region.checked(&mut spans);
        }
        let Some((&low, _)) = spans.first_key_value() else {
            continue;
        };
        let high = *spans.values().max().unwrap();
        let rom = low + region.delta;
        writeln!(
            text,
            "\n[[section]]\nname = \"section_{rom:08X}_{low:08X}\"\nrom = 0x{rom:08X}\nvram = 0x{low:08X}\nsize = 0x{:X}",
            high - low
        )?;
        listed.relocated_sections += usize::from(!region.relocated.is_empty());
        let mut relocs = region.relocated.range(low..high).peekable();
        if relocs.peek().is_some() {
            text.push_str("\nrelocs = [\n");
            for (&pc, &(word, kind)) in relocs {
                let target = region.target(pc, word, kind);
                writeln!(
                    text,
                    "    {{ type = \"{}\", vram = 0x{pc:08X}, target_vram = 0x{target:08X} }},",
                    kind.name()
                )?;
            }
            text.push_str("]\n");
        }
        text.push_str("\nfunctions = [\n");
        for (start, end) in spans {
            let basis = region.starts[&start];
            let provenance = if basis == Basis::Observed {
                "observed"
            } else {
                "inferred"
            };
            let offset = start + region.delta;
            let size = end - start;
            writeln!(
                text,
                "    {{ name = \"func_{start:08X}_{offset:08X}\", vram = 0x{start:08X}, size = 0x{size:X}, provenance = \"{provenance}\", basis = \"{}\" }},",
                basis.name()
            )?;
            listed.bytes += size;
            match basis {
                Basis::Observed => listed.calls += 1,
                Basis::Call { .. } => listed.inferred += 1,
                Basis::Retired => listed.retired += 1,
                Basis::Swept => listed.swept += 1,
            }
        }
        text.push_str("]\n");
    }
    Ok((text, listed))
}
