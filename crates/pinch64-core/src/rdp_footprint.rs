// SPDX-License-Identifier: GPL-3.0-or-later

//! The RDRAM that unpublished RDP commands may read or write.
//!
//! A host renderer may defer a submission's RDRAM effects while the guest
//! keeps running ([`crate::Machine::set_rdp_deferral`]). The deferral is exact
//! only if nothing observes or changes what the deferred commands touch before
//! the host applies them. Bound the dependency in identity-mapped RDRAM:
//!
//! - Drawing commands (triangles, texture and fill rectangles) cover color
//!   and, unless both Z controls are explicitly disabled, depth. The pinned
//!   shader initializes both planes, but `depth_test.h` ignores the loaded
//!   depth and DZ without compare, and `memory_interfacing.h` only dirties
//!   depth on update. `Renderer::update_deduced_height` makes a pass as tall as
//!   its lowest primitive: the last active quarter-line is the lesser of the
//!   primitive's `yl - 1` and the scissor's `yh - 1`. Both `init_tile` and
//!   `finish_tile` bound memory access by this height and the image width.
//!   Include every row from zero, even outside a primitive. The page masks
//!   keep one more row for host readback. Guest accesses can use a tighter
//!   bound inside those pages. Addresses wrap at the RDRAM size. Hidden RDRAM
//!   covers the same halfwords.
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
    /// Keep both planes until Set Other Modes explicitly disables Z.
    depth_disabled: bool,
    /// Set Scissor's upper and lower bounds in quarter lines. Upstream
    /// starts both at 0.
    scissor_yl: u32,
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
            }
            0x3e => self.depth = low & 0xff_fffe,
            0x2f => self.depth_disabled = low & 0x30 == 0, // Z compare and Z update
            0x2d => (self.scissor_yl, self.scissor_yh) = (high & 0xfff, low & 0xfff),
            0x3d => self.texture = (low & 0xff_ffff, (high & 1023) + 1, high >> 19 & 3),
            0x08..=0x0f | 0x24 | 0x25 | 0x36 => {
                if let Some((address, width, bytes)) = self.color {
                    let end = self.draw_end([high, low]);
                    footprint.draw(address, width * bytes, end);
                    if !self.depth_disabled {
                        footprint.draw(self.depth, width * 2, end);
                    }
                }
            }
            0x30 | 0x33 | 0x34 => {
                if let Some((address, bytes)) = rdp_texture_load_span(self.texture, [high, low]) {
                    footprint.load(address, bytes);
                }
            }
            _ => {}
        }
    }

    /// The quarter line at which a drawing command ends inside the scissor.
    /// The renderer's pass is as tall as its lowest primitive, not its scissor.
    fn draw_end(&self, [high, low]: [u32; 2]) -> u32 {
        if high >> 24 & 0x3f < 0x10 {
            // A triangle's YL is a signed 14-bit quarter line.
            let yl = ((high << 18) as i32) >> 18;
            return (yl.max(0) as u32).min(self.scissor_yh);
        }
        // COPY and FILL set the low two bits of a rectangle's YL.
        let end = (high & 0xfff | 3).min(self.scissor_yh);
        // The host allows an inverted or fully clipped rectangle the whole
        // scissor in its readback.
        let top = (low & 0xfff).max(self.scissor_yl);
        if top >> 2 <= end >> 2 {
            end
        } else {
            self.scissor_yh
        }
    }
}

/// The RDRAM that a Load TLUT, Load Block or Load Tile command reads, as a
/// start address and byte count before wrapping at the RDRAM size, or `None`
/// for a load that reads nothing. `texture` holds Set Texture Image's
/// address, width in texels and size code (0 = 4-bit).
pub fn rdp_texture_load_span(
    (address, width, size): (u32, u32, u32),
    [high, low]: [u32; 2],
) -> Option<(u64, u64)> {
    let width = u64::from(width);
    let [slo, tlo] = [u64::from(high >> 12 & 0xfff), u64::from(high & 0xfff)];
    let [shi, thi] = [u64::from(low >> 12 & 0xfff), u64::from(low & 0xfff)];
    let (first, end) = if high >> 24 & 0x3f == 0x33 {
        let count = shi.wrapping_sub(slo).wrapping_add(1) & 0xfff;
        if count == 0 {
            return None;
        }
        (slo + width * (tlo >> 2), slo + width * tlo + count)
    } else {
        let count = (shi >> 2).wrapping_sub(slo >> 2).wrapping_add(1) & 0xfff;
        if thi >> 2 < tlo >> 2 || count == 0 {
            return None;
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
    // paraLLEl-RDP reads each line in doublewords from its own unaligned
    // start, and an odd-address TLUT up to 6 bytes further, so allow for
    // bytes past the last texel.
    let end = ((end * bits).div_ceil(8) + LOAD_TAIL_BYTES).next_multiple_of(8);
    Some((u64::from(address) + start, end - start))
}

/// How an access or a deferred command uses RDRAM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Access {
    Read,
    Write,
}

/// Pages that deferred RDP commands may read, and pages they may write (and
/// read), in RDRAM of a fixed size.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct RdpFootprint {
    ram_bytes: usize,
    read: Vec<u64>,
    write: Vec<u64>,
    /// A tighter bound inside the write pages, or only page information.
    planes: Option<[Range<usize>; 4]>,
}

impl RdpFootprint {
    pub(crate) fn new(ram_bytes: usize) -> Self {
        let words = ram_bytes.div_ceil(WRITTEN_PAGE_BYTES).div_ceil(64);
        Self {
            ram_bytes,
            read: vec![0; words],
            write: vec![0; words],
            planes: Some(Default::default()),
        }
    }

    /// Begin a new submission, retaining the page maps for the same RAM size.
    pub(crate) fn clear_for(&mut self, ram_bytes: usize) {
        if self.ram_bytes == ram_bytes {
            self.read.fill(0);
            self.write.fill(0);
            self.planes = Some(Default::default());
        } else {
            *self = Self::new(ram_bytes);
        }
    }

    /// Leave this footprint empty and return what it wrote. Its reads are
    /// over once the host has taken the commands and the memory they load.
    pub(crate) fn take_writes(&mut self) -> Self {
        let mut taken = std::mem::replace(self, Self::new(self.ram_bytes));
        taken.read.fill(0);
        taken
    }

    pub(crate) fn ram_bytes(&self) -> usize {
        self.ram_bytes
    }

    fn load(&mut self, address: u64, bytes: u64) {
        for range in self.wrapped(address, bytes) {
            set_pages(&mut self.read, range);
        }
    }

    /// Add rows from zero up to quarter line `end`. Keep the whole-page
    /// envelope for readback. For guest accesses include even the last partial
    /// row and keep one row for an empty draw.
    fn draw(&mut self, address: u32, pitch: u32, end: u32) {
        let bytes = |rows| u64::from(pitch) * u64::from(rows);
        for range in self.wrapped(u64::from(address), bytes((end >> 2) + 1)) {
            set_pages(&mut self.write, range);
        }
        for range in self.wrapped(u64::from(address), bytes(end.div_ceil(4).max(1))) {
            self.add_plane(range);
        }
    }

    // Keep the common color and depth pair, including wrap at either end
    // of RDRAM. More image changes can only make the check coarser.
    fn add_plane(&mut self, range: Range<usize>) {
        let Some(planes) = &mut self.planes else {
            return;
        };
        if range.is_empty() {
            return;
        }
        // Round outwards to keep whole cache lines, native words with
        // reordered byte lanes and pairs of bytes sharing hidden bits.
        const BLOCK: usize = 64;
        let start = range.start / BLOCK * BLOCK;
        let end = range.end.next_multiple_of(BLOCK);
        for plane in planes {
            if plane.end == 0 {
                *plane = start..end;
                return;
            }
            if plane.start <= end && start <= plane.end {
                plane.start = plane.start.min(start);
                plane.end = plane.end.max(end);
                return;
            }
        }
        self.planes = None;
    }

    /// The RDRAM ranges for `bytes` from `address`, wrapping at the RAM size.
    fn wrapped(&self, address: u64, bytes: u64) -> [Range<usize>; 2] {
        let ram = self.ram_bytes as u64;
        if bytes >= ram {
            return [0..self.ram_bytes, 0..0];
        }
        let start = address % ram;
        let end = start + bytes;
        [
            start as usize..end.min(ram) as usize,
            0..end.saturating_sub(ram) as usize,
        ]
    }

    /// A read or write of a draw plane must wait. Writes also have to
    /// wait for every texture load on the same page.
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
            access == Access::Write && self.read[word] & bit != 0
                || self.write[word] & bit != 0
                    && self.planes.as_ref().is_none_or(|planes| {
                        planes.iter().any(|p| p.start < end && range.start < p.end)
                    })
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

    /// Add the dependencies of all earlier commands in the batch.
    pub(crate) fn extend(&mut self, other: &Self) {
        if let Some(planes) = &other.planes {
            for range in planes {
                self.add_plane(range.clone());
            }
        } else {
            self.planes = None;
        }
        for (pages, more) in [
            (&mut self.read, &other.read),
            (&mut self.write, &other.write),
        ] {
            for (page, more) in pages.iter_mut().zip(more) {
                *page |= more;
            }
        }
    }

    /// Pages that a guest load must not touch directly, and pages that a store
    /// must not: a superset, by page, of what [`Self::blocks`] refuses.
    pub(crate) fn guarded_page_words(&self, word: usize) -> (u64, u64) {
        let write = self.write.get(word).copied().unwrap_or(0);
        (write, write | self.read.get(word).copied().unwrap_or(0))
    }

    /// Whether every byte of `range` lies in a page the commands may write.
    pub(crate) fn writes_cover(&self, range: &Range<usize>) -> bool {
        range.is_empty()
            || range.end <= self.ram_bytes
                && (range.start / WRITTEN_PAGE_BYTES..=(range.end - 1) / WRITTEN_PAGE_BYTES)
                    .all(|page| self.write[page / 64] & 1 << (page % 64) != 0)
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
        observe(&mut registers, &mut footprint, &[[0x3600_0fff, 0]]);
        let image = 320 * 240 * 2;
        for base in [MIB, 2 * MIB] {
            assert!(footprint.writes_cover(&(base..base + image)));
            assert!(footprint.blocks(&(base + image - 1..base + image), Access::Read));
            assert!(!footprint.blocks(&(base + image..base + image + 1), Access::Write));
            assert!(!footprint.blocks(&(base - 1..base), Access::Write));
        }
        let after = (MIB + image).next_multiple_of(PAGE);
        assert!(!footprint.blocks(&(after..after + PAGE), Access::Write));
    }

    #[test]
    fn the_page_guard_survives_range_exhaustion_and_batch_merges() {
        let mut previous = RdpFootprint::new(4 * MIB);
        // Keep two pairs of small, disjoint planes on a single page.
        for offset in [0, 256, 512, 768] {
            previous.draw(offset, 64, 4);
        }
        assert!(!previous.blocks(&(64..128), Access::Read));
        let mut incoming = RdpFootprint::new(4 * MIB);
        incoming.draw(1024, 64, 4);
        incoming.extend(&previous);
        for offset in [0, 64, 256, 512, 768, 1024] {
            assert!(incoming.blocks(&(offset..offset + 1), Access::Read));
        }
        let mut next = RdpFootprint::new(4 * MIB);
        next.draw(PAGE as u32, 64, 4);
        next.extend(&incoming);
        assert!(next.blocks(&(64..128), Access::Write));
        assert!(next.blocks(&(PAGE..PAGE + 1), Access::Read));
        assert!(!next.blocks(&(2 * PAGE..3 * PAGE), Access::Read));
    }

    #[test]
    fn short_draws_retain_readback_and_texture_dependencies() {
        let mut draw = RdpFootprint::new(4 * MIB);
        draw.draw(0, 1024, 16);
        // The first byte after four rows is on a different page. The
        // readback envelope keeps the whole extra row.
        let next = PAGE..PAGE + 1;
        assert!(draw.writes_cover(&next));
        assert!(!draw.blocks(&next, Access::Read));
        let mut load = RdpFootprint::new(4 * MIB);
        observe(
            &mut ImageRegisters::default(),
            &mut load,
            &[[0x3d10_0000, PAGE as u32], [0x3300_0000, 0]],
        );
        draw.extend(&load);
        assert!(draw.blocks(&(2 * PAGE - 1..2 * PAGE), Access::Write));
        assert!(!draw.blocks(&next, Access::Read));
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
                [0x2d00_0000, (4 << 2) + 1],            // into the fifth line
                [0x2400_0fff, 0],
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

    /// Two draws in a 32-pixel RGBA16 image under a 240-line scissor. A later
    /// one of the same pass can only make it taller.
    #[test]
    fn draws_reach_their_lowest_primitive_and_not_the_whole_scissor() {
        let reach = |commands: &[[u32; 2]]| {
            let mut footprint = RdpFootprint::new(4 * MIB);
            let mut registers = ImageRegisters::default();
            let images = [
                [0x3f10_001f, 0x0010_0000],
                [0x2f00_0000, 0], // Z disabled
                [0x2d00_0010, 0x0008_03c0],
            ];
            observe(&mut registers, &mut footprint, &images);
            observe(&mut registers, &mut footprint, commands);
            let row = |row| MIB + row * 64..MIB + (row + 1) * 64;
            let rows = (0..240).take_while(|&y| footprint.blocks(&row(y), Access::Read));
            let rows = rows.count();
            assert!(footprint.writes_cover(&(MIB..row(rows).end)));
            assert!((rows..512).all(|y| !footprint.blocks(&row(y), Access::Write)));
            rows
        };
        // Triangles end before YL, a signed quarter line.
        assert_eq!(reach(&[[0x0800_0020, 0]]), 8);
        assert_eq!(reach(&[[0x0f00_0021, 0]]), 9);
        assert_eq!(reach(&[[0x0800_3ffc, 0]]), 1);
        assert_eq!(reach(&[[0x0800_1fff, 0]]), 240);
        // COPY and FILL include all of the row of a rectangle's YL.
        assert_eq!(reach(&[[0x3600_001c, 0]]), 8);
        assert_eq!(reach(&[[0x2400_0fff, 0]]), 240);
        // Above the scissor, or with YH below YL.
        assert_eq!(reach(&[[0x3600_000c, 0]]), 240);
        assert_eq!(reach(&[[0x3600_0020, 0x40]]), 240);
        assert_eq!(reach(&[[0x3600_001c, 0], [0x0800_0050, 0]]), 20);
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
