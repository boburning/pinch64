// SPDX-License-Identifier: GPL-3.0-or-later

//! Reuse synchronous pixels only for a stable progressive VI source.
//! The host already synchronized both planes and sent every VI register.

use pinch64_rdp::{Rdp, RdpError, Scanout, ViRegister};
use std::ops::Range;

#[derive(Default)]
pub(super) struct Readback {
    previous: Option<[u32; 14]>,
    source: Vec<u8>,
    submitted: bool,
    #[cfg(test)]
    repeats: u32,
}

impl Readback {
    // Keep every command-producing field on the normal publication path.
    // Avoid saving a new source on every such field.
    pub(super) fn submitted(&mut self) {
        self.previous = None;
        self.submitted = true;
    }

    pub(super) fn scan(
        &mut self,
        rdp: &mut Rdp,
        mut settings: [u32; 14],
        rdram: &[u8],
    ) -> Result<Scanout, RdpError> {
        let previous = self.previous.take();
        if std::mem::take(&mut self.submitted) {
            return rdp.scanout();
        }
        let Some(source) = source_bytes(settings).and_then(|range| rdram.get(range)) else {
            return rdp.scanout();
        };
        // The aligned origin only selects the source bytes. Alternating
        // buffers can hold the same picture. Compare every byte directly.
        settings[ViRegister::Origin as usize / 4] = 0;
        if previous == Some(settings) && self.source == source {
            let frame = rdp.repeat_scanout()?;
            #[cfg(test)]
            {
                self.repeats += 1;
            }
            self.previous = previous;
            return Ok(frame);
        }

        let frame = rdp.scanout()?;
        if !frame.rgba.is_empty() {
            self.source.clear();
            self.source.reserve_exact(source.len());
            self.source.extend_from_slice(source);
            self.previous = Some(settings);
        }
        Ok(frame)
    }
}

// At native scale, extract_vram.comp forces full coverage without AA.
// With divot and dither filtering off, both vi_fetch.frag outputs then
// depend only on the center texel. Hidden coverage and the extraction
// border cannot reach vi_scale.frag. Exclude its frame-dependent noise.
fn source_bytes(registers: [u32; 14]) -> Option<Range<usize>> {
    let read = |reg: ViRegister| registers[reg as usize / 4];
    let control = read(ViRegister::Control);
    const GAMMA_DITHER: u32 = 1 << 2;
    const DIVOT: u32 = 1 << 4;
    const SERRATE: u32 = 1 << 6;
    const DITHER_FILTER: u32 = 1 << 16;
    if control & (GAMMA_DITHER | DIVOT | SERRATE | DITHER_FILTER) != 0 || (control >> 8) & 3 < 2 {
        return None;
    }
    let pixel_bytes = match control & 3 {
        2 => 2,
        3 => 4,
        _ => return None,
    };
    let start = (read(ViRegister::Origin) & 0xff_ffff) as usize;
    let stride = (read(ViRegister::Width) & 0xfff) as usize;
    if start == 0 || !start.is_multiple_of(pixel_bytes) || stride == 0 {
        return None;
    }

    // VideoInterface::decode_vi_registers adjusts source coordinates for
    // negative starts. Decline those. Right/bottom clipping can only shrink
    // the window. Include the next column and row for bilinear interpolation.
    let (left, top) = if read(ViRegister::VTotal) & 1023 > 550 {
        (128, 44)
    } else {
        (108, 34)
    };
    let last = |window: u32, scale: u32, offset, divisor| {
        let begin = (window >> 16) & 1023;
        let count = (window & 1023).checked_sub(begin)? / divisor;
        if begin < offset || count == 0 {
            return None;
        }
        let base = (scale >> 16) & 4095;
        let step = scale & 4095;
        Some(((base + (count - 1) * step) >> 10) as usize + 1)
    };
    let column = last(read(ViRegister::HVideo), read(ViRegister::XScale), left, 1)?;
    let row = last(read(ViRegister::VVideo), read(ViRegister::YScale), top, 2)?;
    // Bound the retained input even for unusual strides and scale factors.
    let bytes = (row * stride + column + 1) * pixel_bytes;
    (bytes <= 1024 * 1024).then_some(start..start + bytes)
}

#[cfg(test)]
mod tests;
