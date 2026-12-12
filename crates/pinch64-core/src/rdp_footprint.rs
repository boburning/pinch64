// SPDX-License-Identifier: GPL-3.0-or-later

//! The RDRAM pages that unpublished RDP commands may read or write.
//!
//! A host renderer may defer a submission's RDRAM effects while the guest
//! keeps running ([`crate::Machine::set_rdp_deferral`]). The deferral is exact
//! only if nothing observes or changes what the deferred commands touch before
//! the host applies them. This module bounds that conservatively, in whole
//! [`WRITTEN_PAGE_BYTES`] pages of identity-mapped RDRAM:
//!
//! - Drawing commands (triangles, texture and fill rectangles) read and write
//!   the color and depth images. paraLLEl-RDP reads and writes both planes
//!   from their start addresses, `width` pixels per line, for up to the
//!   scissor's lower bound in whole lines (`Renderer::update_deduced_height`
//!   and the tile initialization in `rdp_renderer.cpp`). The bound used here,
//!   `(yh >> 2) + 1` lines from line 0, contains the host's write targets and
//!   every line the pinned renderer initializes. Addresses wrap at the RDRAM
//!   size, as upstream masks them. Hidden RDRAM covers the same halfwords.
//! - Texture loads (Load Tile, Load Block, Load TLUT) read the texture image.
//!   The bound starts at the load's first texel and spans the texel count
//!   paraLLEl-RDP's own incoherent-memory path marks for reading
//!   (`Renderer::load_tile`: `offset_pixels` and `pixel_count`), widened to
//!   eight-byte words, with Load Block's `tl` taken both as a whole line and
//!   as a line count with two fractional bits. That count misses the
//!   doublewords `tmem_update.comp` reads from each line's unaligned start
//!   (and the odd-address TLUT offset), so the bound extends
//!   [`LOAD_TAIL_BYTES`] past the last texel.
//!
//! The command stream itself is fetched at submission, so it needs no bound.

use crate::hidden_rdram::WRITTEN_PAGE_BYTES;
use std::ops::Range;

/// The image registers a footprint depends on, taken from the latest framed
/// state commands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ImageRegisters {
    /// Set Color Image: address rounded down to a whole pixel, width in
    /// pixels and bytes per pixel. Without one, drawing writes nothing.
    pub(crate) color: Option<(u32, u32, u32)>,
    /// Set Z Image address. Upstream starts it at 0.
    pub(crate) depth: u32,
    /// The raw 24-bit color and depth image addresses, which upstream
    /// compares to decide whether the images share storage.
    pub(crate) raw_bases: (u32, u32),
    /// Set Scissor's lower bound in quarter lines. Upstream starts it at 0.
    pub(crate) scissor_yh: u32,
    /// Set Texture Image: address, width in texels and size code (0 = 4-bit).
    pub(crate) texture: (u32, u32, u32),
}

/// Bytes past a load's last texel that the renderer may still read.
const LOAD_TAIL_BYTES: u64 = 16;

impl ImageRegisters {
    /// Apply a framed command's first doubleword, adding what it touches to
    /// `footprint`.
    pub(crate) fn observe(&mut self, [high, low]: [u32; 2], footprint: &mut RdpFootprint) {
        let opcode = high >> 24 & 0x3f;
        match opcode {
            0x3f => {
                // Upstream stores sizes 0 and 1 as a byte per pixel.
                let bytes = [1, 1, 2, 4][(high >> 19 & 3) as usize];
                let address = (low & 0xff_ffff) & !(bytes - 1);
                self.color = Some((address, (high & 1023) + 1, bytes));
                self.raw_bases.0 = low & 0xff_ffff;
            }
            0x3e => {
                self.depth = low & 0xff_fffe;
                self.raw_bases.1 = low & 0xff_ffff;
            }
            0x2d => self.scissor_yh = low & 0xfff,
            0x3d => self.texture = (low & 0xff_ffff, (high & 1023) + 1, high >> 19 & 3),
            0x08..=0x0f | 0x24 | 0x25 | 0x36 => {
                if let Some((address, width, bytes)) = self.color {
                    let pixels = u64::from(width) * (u64::from(self.scissor_yh >> 2) + 1);
                    let color = (u64::from(address), pixels * u64::from(bytes));
                    let depth = (u64::from(self.depth), pixels * 2);
                    footprint.add(Access::Write, color.0, color.1);
                    footprint.add(Access::Write, depth.0, depth.1);
                    footprint.draws = true;
                    // Upstream shares one copy of the two images only for
                    // equal raw bases and 16-bit color; otherwise a pass
                    // keeps separate copies of overlapping images.
                    let shared = self.raw_bases.0 == self.raw_bases.1 && bytes == 2;
                    footprint.aliased |= !shared && footprint.overlap(color, depth);
                }
            }
            0x30 | 0x33 | 0x34 => {
                let (address, width, size) = self.texture;
                let width = u64::from(width);
                let [slo, tlo] = [u64::from(high >> 12 & 0xfff), u64::from(high & 0xfff)];
                let [shi, thi] = [u64::from(low >> 12 & 0xfff), u64::from(low & 0xfff)];
                let (first, end) = if opcode == 0x33 {
                    let count = shi.wrapping_sub(slo).wrapping_add(1) & 0xfff;
                    if count == 0 {
                        return;
                    }
                    (slo + width * (tlo >> 2), slo + width * tlo + count)
                } else {
                    let count = (shi >> 2).wrapping_sub(slo >> 2).wrapping_add(1) & 0xfff;
                    if thi >> 2 < tlo >> 2 || count == 0 {
                        return;
                    }
                    let columns = (shi >> 2).wrapping_sub(slo >> 2) & 0xfff;
                    let first = (slo >> 2) + width * (tlo >> 2);
                    (
                        first,
                        first + ((thi >> 2) - (tlo >> 2)) * width + columns + 1,
                    )
                };
                let bits = 4u64 << size;
                let start = (first * bits / 8) & !7;
                // paraLLEl-RDP reads each line in doublewords from its own
                // unaligned start, and an odd-address TLUT up to 6 bytes
                // further, so allow for bytes past the last texel.
                let end = ((end * bits).div_ceil(8) + LOAD_TAIL_BYTES).next_multiple_of(8);
                footprint.add(Access::Read, u64::from(address) + start, end - start);
            }
            _ => {}
        }
    }
}

/// How an access or a deferred command uses RDRAM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Access {
    Read,
    Write,
}

/// Pages that deferred RDP commands may read, and pages they may write (and
/// read), in RDRAM of a fixed size.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct RdpFootprint {
    ram_bytes: usize,
    read: Vec<u64>,
    write: Vec<u64>,
    /// Some draw writes an image.
    draws: bool,
    /// Some draw's color and depth images overlap but are not shared
    /// storage, so a render pass keeps separate copies of them.
    aliased: bool,
}

impl RdpFootprint {
    pub(crate) fn new(ram_bytes: usize) -> Self {
        let words = ram_bytes.div_ceil(WRITTEN_PAGE_BYTES).div_ceil(64);
        Self {
            ram_bytes,
            read: vec![0; words],
            write: vec![0; words],
            draws: false,
            aliased: false,
        }
    }

    pub(crate) fn ram_bytes(&self) -> usize {
        self.ram_bytes
    }

    /// Add `bytes` from `address`, wrapping at the RDRAM size.
    fn add(&mut self, access: Access, address: u64, bytes: u64) {
        let pages = match access {
            Access::Read => &mut self.read,
            Access::Write => &mut self.write,
        };
        mark(pages, self.ram_bytes, address, bytes);
    }

    /// Whether two byte ranges, each an address and length, share a byte
    /// once wrapped at the RDRAM size.
    fn overlap(&self, (a, a_bytes): (u64, u64), (b, b_bytes): (u64, u64)) -> bool {
        let ram = self.ram_bytes as u64;
        if ram == 0 || a_bytes == 0 || b_bytes == 0 {
            return false;
        }
        let (a, b) = (a % ram, b % ram);
        (b + ram - a) % ram < a_bytes || (a + ram - b) % ram < b_bytes
    }

    /// Whether a guest `access` to the RAM bytes `range` would observe or
    /// change something the deferred commands touch: a read of a page they
    /// write, or a write to a page they read or write.
    pub(crate) fn blocks(&self, range: &Range<usize>, access: Access) -> bool {
        if range.is_empty() {
            return false;
        }
        let end = range.end.min(self.ram_bytes);
        if range.start >= end {
            return false;
        }
        let first = range.start / WRITTEN_PAGE_BYTES;
        let last = (end - 1) / WRITTEN_PAGE_BYTES;
        (first..=last).any(|page| {
            let (word, bit) = (page / 64, 1u64 << (page % 64));
            self.write[word] & bit != 0 || access == Access::Write && self.read[word] & bit != 0
        })
    }

    /// [`Self::blocks`] for a device transfer of `bytes` from physical
    /// `start`, whose address wraps at 16 MiB. Addresses past the RDRAM size
    /// are not RDRAM here: deferral requires identity decoding.
    pub(crate) fn blocks_span(&self, start: u32, bytes: u64, access: Access) -> bool {
        const SPACE: u64 = 1 << 24;
        let start = u64::from(start) % SPACE;
        let bytes = bytes.min(SPACE);
        let end = start + bytes;
        let to_usize = |value: u64| usize::try_from(value).unwrap_or(usize::MAX);
        self.blocks(&(to_usize(start)..to_usize(end.min(SPACE))), access)
            || end > SPACE && self.blocks(&(0..to_usize(end - SPACE)), access)
    }

    /// Whether `later` commands, in a separate submission, depend on these
    /// in a way the renderer orders only across publications. They read
    /// pages these write: it checks texture feedback only against declared
    /// bases. Or either side draws with overlapping color and depth images
    /// that are not shared storage and the other side draws too: without an
    /// image change, which flushes, both share a pass whose separate copies
    /// of the images were loaded before either side's writes. The image
    /// registers are fixed within a pass and both images grow with the
    /// scissor, so any overlap between one side's color and the other's
    /// depth makes the taller side overlap itself. Writes to pages these
    /// read are split too, as a margin.
    pub(crate) fn feeds(&self, later: &Self) -> bool {
        let meets = |a: &[u64], b: &[u64]| a.iter().zip(b).any(|(a, b)| a & b != 0);
        meets(&self.write, &later.read)
            || meets(&self.read, &later.write)
            || self.aliased && later.draws
            || later.aliased && self.draws
    }

    /// Add the pages `other` touches.
    pub(crate) fn extend(&mut self, other: &Self) {
        for (pages, more) in [
            (&mut self.read, &other.read),
            (&mut self.write, &other.write),
        ] {
            for (page, more) in pages.iter_mut().zip(more) {
                *page |= more;
            }
        }
        self.draws |= other.draws;
        self.aliased |= other.aliased;
    }

    /// Whether every byte of `range` lies in a page the commands may write.
    pub(crate) fn writes_cover(&self, range: &Range<usize>) -> bool {
        range.is_empty()
            || range.end <= self.ram_bytes
                && (range.start / WRITTEN_PAGE_BYTES..=(range.end - 1) / WRITTEN_PAGE_BYTES)
                    .all(|page| self.write[page / 64] & 1 << (page % 64) != 0)
    }
}

/// Mark the pages of `bytes` from `address`, wrapping at `ram_bytes`.
fn mark(pages: &mut [u64], ram_bytes: usize, address: u64, bytes: u64) {
    if bytes == 0 || ram_bytes == 0 {
        return;
    }
    let ram = ram_bytes as u64;
    if bytes >= ram {
        set_pages(pages, 0..ram_bytes);
        return;
    }
    let start = address % ram;
    let end = start + bytes;
    if end > ram {
        set_pages(pages, start as usize..ram_bytes);
        set_pages(pages, 0..(end - ram) as usize);
    } else {
        set_pages(pages, start as usize..end as usize);
    }
}

fn set_pages(pages: &mut [u64], range: Range<usize>) {
    if range.is_empty() {
        return;
    }
    for page in range.start / WRITTEN_PAGE_BYTES..=(range.end - 1) / WRITTEN_PAGE_BYTES {
        pages[page / 64] |= 1 << (page % 64);
    }
}

#[cfg(test)]
mod tests {
    use super::{Access, ImageRegisters, RdpFootprint};

    const MIB: usize = 1 << 20;
    const PAGE: usize = 4096;

    fn observe(
        registers: &mut ImageRegisters,
        footprint: &mut RdpFootprint,
        commands: &[[u32; 2]],
    ) {
        for &command in commands {
            registers.observe(command, footprint);
        }
    }

    #[test]
    fn draws_cover_both_images_through_the_scissor_bound() {
        let mut footprint = RdpFootprint::new(4 * MIB);
        let mut registers = ImageRegisters::default();
        observe(
            &mut registers,
            &mut footprint,
            &[
                [0x3f10_013f, 0x0010_0000], // 16-bit color, 320 wide, at 1 MiB
                [0x3e00_0000, 0x0020_0000], // Z at 2 MiB
                [0x2d00_0000, 0x0000_03c0], // scissor yh = 240 lines
            ],
        );
        assert_eq!(
            footprint,
            RdpFootprint::new(4 * MIB),
            "state alone touches nothing"
        );
        observe(&mut registers, &mut footprint, &[[0x3600_0000, 0]]);
        let image = 320 * 241 * 2;
        for base in [MIB, 2 * MIB] {
            assert!(footprint.writes_cover(&(base..base + image)));
            assert!(footprint.blocks(&(base + image - 1..base + image), Access::Read));
            assert!(!footprint.blocks(&(base - 1..base), Access::Write));
        }
        let after = (MIB + image).next_multiple_of(PAGE);
        assert!(!footprint.blocks(&(after..after + PAGE), Access::Write));
    }

    #[test]
    fn draws_without_a_color_image_touch_nothing() {
        let mut footprint = RdpFootprint::new(4 * MIB);
        let mut registers = ImageRegisters::default();
        observe(
            &mut registers,
            &mut footprint,
            &[[0x0800_0000, 0], [0x3600_0000, 0]],
        );
        assert_eq!(footprint, RdpFootprint::new(4 * MIB));
    }

    #[test]
    fn images_wrap_at_the_rdram_size() {
        let mut footprint = RdpFootprint::new(4 * MIB);
        let mut registers = ImageRegisters::default();
        observe(
            &mut registers,
            &mut footprint,
            &[
                [0x3f18_00ff, (4 * MIB - PAGE) as u32], // 32-bit, 256 wide
                [0x3e00_0000, (5 * MIB) as u32],        // aliases 1 MiB
                [0x2d00_0000, 4 << 2],                  // five lines
                [0x2400_0000, 0],
            ],
        );
        assert!(footprint.blocks(&(0..1), Access::Read));
        assert!(footprint.blocks(&(MIB..MIB + 1), Access::Read));
        assert!(!footprint.blocks(&(2 * MIB..2 * MIB + 1), Access::Write));
    }

    #[test]
    fn loads_read_their_texels_and_writes_conflict_with_them() {
        let mut footprint = RdpFootprint::new(4 * MIB);
        let mut registers = ImageRegisters::default();
        // 16-bit texture, 64 texels wide, at 0x30_0000. Load Tile of
        // lines 8..=9, columns 0..=63: 128 texels from texel 512.
        observe(
            &mut registers,
            &mut footprint,
            &[[0x3d10_003f, 0x0030_0000], [0x3400_0020, 0x000f_c024]],
        );
        let first = 0x30_0000 + 512 * 2;
        assert!(footprint.blocks(&(first..first + 1), Access::Write));
        assert!(
            !footprint.blocks(&(first..first + 1), Access::Read),
            "reads only"
        );
        assert!(footprint.blocks(&(first + 255..first + 256), Access::Write));
        assert!(!footprint.blocks(&(0x30_0000 - 1..0x30_0000), Access::Write));
    }

    #[test]
    fn load_block_spans_its_texel_count() {
        let mut footprint = RdpFootprint::new(4 * MIB);
        let mut registers = ImageRegisters::default();
        // 16-bit, 1 texel wide, at 0x10_0000; 2040 texels and the
        // 16-byte tail end at the page.
        observe(
            &mut registers,
            &mut footprint,
            &[[0x3d10_0000, 0x0010_0000], [0x3300_0000, 0x007f_7000]],
        );
        assert!(footprint.blocks(&(0x10_0000..0x10_1000), Access::Write));
        assert!(!footprint.blocks(&(0x10_1000..0x10_2000), Access::Write));
        // An empty block reads nothing.
        let mut empty = RdpFootprint::new(4 * MIB);
        registers.observe([0x3300_1000, 0x0000_0000], &mut empty);
        assert_eq!(empty, RdpFootprint::new(4 * MIB));
    }

    /// paraLLEl-RDP reads whole doublewords from a line's unaligned start, so
    /// a load ending just before a page can read into it.
    #[test]
    fn loads_cover_doublewords_read_past_their_last_texel() {
        let page = 0x2000..0x2001;
        // 16-bit, 320 wide, at 0x1ff8: Load Tile of columns 1..=3 reads
        // from 0x1ffa through 0x2001.
        let mut footprint = RdpFootprint::new(4 * MIB);
        let mut registers = ImageRegisters::default();
        observe(
            &mut registers,
            &mut footprint,
            &[[0x3d10_013f, 0x1ff8], [0x3400_4000, 0x0000_c000]],
        );
        assert!(footprint.blocks(&page, Access::Write));
        // 16-bit, 1 wide, at 0x1ff8: Load Block of texel 1, and Load Tile of
        // lines 0..=1, whose second line starts at 0x1ffa.
        for load in [[0x3300_1000, 0x0000_1000], [0x3400_0000, 0x0000_0004]] {
            let mut footprint = RdpFootprint::new(4 * MIB);
            let mut registers = ImageRegisters::default();
            observe(
                &mut registers,
                &mut footprint,
                &[[0x3d10_0000, 0x1ff8], load],
            );
            assert!(footprint.blocks(&page, Access::Write), "{load:x?}");
        }
    }

    #[test]
    fn a_later_load_of_drawn_pages_is_feedback() {
        let mut draw = RdpFootprint::new(4 * MIB);
        let mut registers = ImageRegisters::default();
        observe(
            &mut registers,
            &mut draw,
            &[
                [0x3f10_001f, 0x0010_2000], // 16-bit, 32 wide
                [0x2d00_0000, 0x0000_0020], // through line 8
                [0x3601_c01c, 0],
            ],
        );
        // Texels 1..=7 from 0x10_1ffa, declared at an earlier base.
        let mut load = RdpFootprint::new(4 * MIB);
        observe(
            &mut registers,
            &mut load,
            &[[0x3d10_001f, 0x0010_1ff8], [0x3400_4000, 0x0001_c000]],
        );
        assert!(draw.feeds(&load));
        let mut elsewhere = RdpFootprint::new(4 * MIB);
        observe(
            &mut registers,
            &mut elsewhere,
            &[[0x3d10_001f, 0x0030_0000], [0x3400_0000, 0x0000_c000]],
        );
        assert!(!draw.feeds(&elsewhere));
        assert!(!draw.feeds(&draw.clone()), "draws after draws are ordered");
        draw.extend(&elsewhere);
        assert!(draw.blocks(&(0x30_0000..0x30_0001), Access::Write));
    }

    /// A batch and a later submission sharing a pass need a publication
    /// between them when either side's color and depth images overlap
    /// without being shared storage. A Z clear through the color image
    /// followed by draws using it as depth does not: the image change
    /// flushes.
    #[test]
    fn overlapping_color_and_depth_draws_split_from_other_draws() {
        // 320-pixel images; `lines` is the scissor height.
        let submit = |registers: &mut ImageRegisters, commands: &[[u32; 2]]| {
            let mut footprint = RdpFootprint::new(4 * MIB);
            observe(registers, &mut footprint, commands);
            footprint
        };
        let images = |size: u32, color: u32, depth: u32| {
            [[0x3f00_013f | size << 19, color], [0x3e00_0000, depth]]
        };
        let scissor = |lines: u32| [0x2d00_0000, (lines - 1) << 2];
        let fill = [0x3600_0000, 0];

        // Depth at 5 MiB + 4 KiB wraps 4 KiB into the 4 MiB RDRAM's color
        // image: one line does not reach it, 240 do, with no image change
        // between the submissions.
        let mut registers = ImageRegisters::default();
        let short = submit(
            &mut registers,
            &[
                images(2, 0x10_0000, 0x50_1000)[0],
                images(2, 0x10_0000, 0x50_1000)[1],
                scissor(1),
                fill,
            ],
        );
        let tall = submit(&mut registers, &[scissor(240), fill]);
        assert!(short.feeds(&tall) && tall.feeds(&short));
        assert!(
            !tall.feeds(&submit(&mut registers, &[scissor(1)])),
            "state only"
        );

        // Equal raw bases share storage only for 16-bit color.
        for (size, shared) in [(2, true), (3, false), (1, false)] {
            let mut registers = ImageRegisters::default();
            let [color, depth] = images(size, 0x20_0000, 0x20_0000);
            let first = submit(&mut registers, &[color, depth, scissor(240), fill]);
            let second = submit(&mut registers, &[fill]);
            assert_eq!(first.feeds(&second), !shared, "size {size}");
        }
        // Raw bases one byte apart are not shared, though both round to the
        // same pixel.
        let mut registers = ImageRegisters::default();
        let [color, depth] = images(2, 0x20_0000, 0x20_0001);
        let first = submit(&mut registers, &[color, depth, scissor(240), fill]);
        assert!(first.feeds(&submit(&mut registers, &[fill])));

        // A Z clear, then draws using that image as depth.
        let mut registers = ImageRegisters::default();
        let [z_color, z_depth] = images(2, 0x20_0000, 0x20_0000);
        let clear = submit(&mut registers, &[z_color, z_depth, scissor(240), fill]);
        let [color, _] = images(2, 0x10_0000, 0x20_0000);
        let draw = submit(&mut registers, &[color, fill]);
        assert!(!clear.feeds(&draw) && !draw.feeds(&clear));
    }

    #[test]
    fn tile_loads_ending_one_column_before_they_start_read_nothing() {
        let mut footprint = RdpFootprint::new(4 * MIB);
        let mut registers = ImageRegisters::default();
        registers.observe([0x3d10_003f, 0x0030_0000], &mut footprint);
        // sl = 1, sh = 0: upstream's 12-bit texel count is zero.
        registers.observe([0x3400_4000, 0x0000_0000], &mut footprint);
        assert_eq!(footprint, RdpFootprint::new(4 * MIB));
    }

    #[test]
    fn tile_loads_with_reversed_lines_read_nothing() {
        let mut footprint = RdpFootprint::new(4 * MIB);
        let mut registers = ImageRegisters::default();
        registers.observe([0x3d10_003f, 0x0030_0000], &mut footprint);
        registers.observe([0x3400_0024, 0x000f_c020], &mut footprint);
        assert_eq!(footprint, RdpFootprint::new(4 * MIB));
    }
}
