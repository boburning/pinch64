// SPDX-License-Identifier: GPL-3.0-or-later

//! Reuse synchronous pixels only for a stable progressive VI source.
//! Compare the two existing mirror views before the upload. Still synchronize
//! both planes and send every VI register before publishing either result.

use pinch64_rdp::{PendingScanout, Rdp, RdpError, Scanout, ViRegister};
use std::ops::Range;

#[derive(Default)]
pub(super) struct Readback {
    previous: Option<[u32; 14]>,
    submitted: bool,
    #[cfg(test)]
    repeats: u32,
}

impl Readback {
    // Keep every command-producing field on the normal publication path.
    pub(super) fn submitted(&mut self) {
        self.previous = None;
        self.submitted = true;
    }

    /// `factor` is the renderer's rendering scale.
    pub(super) fn matches(
        &self,
        mut settings: [u32; 14],
        factor: u32,
        before: &[u8],
        after: &[u8],
    ) -> bool {
        let Some(previous) = self.previous else {
            return false;
        };
        // At native scale the aligned origin only selects the source bytes,
        // and alternating buffers can hold the same picture. Above it each
        // address keeps its own scaled samples, which equal native bytes do
        // not prove equal, so the origin must stay the same.
        let current = settings;
        let origin = ViRegister::Origin as usize / 4;
        if factor == 1 {
            settings[origin] = previous[origin];
        }
        if settings != previous {
            return false;
        }
        let Some(old) = source_bytes(previous, factor).and_then(|range| before.get(range)) else {
            return false;
        };
        source_bytes(current, factor).and_then(|range| after.get(range)) == Some(old)
    }

    pub(super) fn scan(
        &mut self,
        rdp: &mut Rdp,
        settings: [u32; 14],
        repeat: bool,
    ) -> Result<Scanout, RdpError> {
        self.previous = None;
        let frame = if repeat {
            let frame = rdp.repeat_scanout()?;
            #[cfg(test)]
            {
                self.repeats += 1;
            }
            frame
        } else {
            rdp.scanout()?
        };
        self.published(settings, !frame.rgba.is_empty());
        Ok(frame)
    }

    /// As [`Self::scan`], without waiting for the pixels.
    pub(super) fn scan_pending(
        &mut self,
        rdp: &mut Rdp,
        settings: [u32; 14],
        repeat: bool,
    ) -> Result<Option<PendingScanout>, RdpError> {
        self.previous = None;
        let frame = if repeat {
            let frame = rdp.repeat_scanout_pending()?;
            #[cfg(test)]
            {
                self.repeats += 1;
            }
            Some(frame)
        } else {
            rdp.scanout_pending()?
        };
        self.published(settings, frame.is_some());
        Ok(frame)
    }

    fn published(&mut self, settings: [u32; 14], visible: bool) {
        if !std::mem::take(&mut self.submitted) && visible {
            self.previous = Some(settings);
        }
    }
}

// Without coverage AA, extract_vram.comp forces full coverage at every
// scale. With divot and dither filtering off, both vi_fetch.frag outputs
// then depend only on the center texel. Above native scale its samples
// come from the scaled copy, which changes only through draws (excluded
// by `submitted`) or through native bytes that differ (compared here). Hidden coverage and the extraction
// border cannot reach vi_scale.frag. Exclude its frame-dependent noise.
fn source_bytes(registers: [u32; 14], factor: u32) -> Option<Range<usize>> {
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
    // Above native scale, bound the footprint generously instead: as if the
    // start and every output position scaled with the factor, plus the
    // borders extract_vram.comp reads (six columns, five rows).
    let last = |window: u32, scale: u32, offset, divisor, border| {
        let begin = (window >> 16) & 1023;
        let count = (window & 1023).checked_sub(begin)? / divisor;
        if begin < offset || count == 0 {
            return None;
        }
        let base = (scale >> 16) & 4095;
        let step = scale & 4095;
        Some(if factor == 1 {
            ((base + (count - 1) * step) >> 10) as usize + 1
        } else {
            ((factor * (base + count * step)) >> 10) as usize + border
        })
    };
    let column = last(
        read(ViRegister::HVideo),
        read(ViRegister::XScale),
        left,
        1,
        6,
    )?;
    let row = last(
        read(ViRegister::VVideo),
        read(ViRegister::YScale),
        top,
        2,
        5,
    )?;
    // Bound the comparison even for unusual strides and scale factors.
    let bytes = (row * stride + column + 1) * pixel_bytes;
    (bytes <= 1024 * 1024).then_some(start..start + bytes)
}

#[cfg(test)]
mod tests;
