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
//!   No span starts above the scissor (`span_setup.comp`). The renderer
//!   loads those rows into its tiles, but uses each pixel only for itself
//!   and stores only pixels a span marked dirty. So guest accesses can share
//!   them, as when a game keeps variables in the unused top of its depth
//!   image. Include every other row, even outside a primitive. The page
//!   masks keep them all and one more row for host readback. Addresses wrap
//!   at the RDRAM size. Hidden RDRAM covers the same halfwords.
//! - Texture loads (Load Tile, Load Block, Load TLUT) read the texture image.
//!   The bound starts at the load's first texel and spans the texel count
//!   paraLLEl-RDP's own incoherent-memory path marks for reading
//!   (`Renderer::load_tile`: `offset_pixels` and `pixel_count`), with Load
//!   Block's `tl` taken both as a whole line and as a line count with two
//!   fractional bits. `tmem_update.comp` reads whole doublewords from each
//!   line's own start, which can be unaligned, so the bound ends where the
//!   last line's last doubleword does. An odd TLUT address reads further, so
//!   a TLUT's bound extends [`TLUT_TAIL_BYTES`] past the last entry.
//!   Data right behind a texture is therefore free to change.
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

/// Bytes past a TLUT's last entry that the renderer may still read.
const TLUT_TAIL_BYTES: u64 = 16;

/// The unit in which guest accesses are kept off draws and loads. It keeps
/// whole cache lines, native words with reordered byte lanes and pairs of
/// bytes sharing hidden bits together. A page holds 64, one per mask bit.
const BLOCK: usize = WRITTEN_PAGE_BYTES / 64;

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
                    let (first, end) = self.draw_rows([high, low]);
                    footprint.draw(address, width * bytes, first, end);
                    if !self.depth_disabled {
                        footprint.draw(self.depth, width * 2, first, end);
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

    /// The first row a drawing command can change, and the quarter line at
    /// which it ends inside the scissor. The renderer's pass is as tall as its
    /// lowest primitive, not its scissor.
    fn draw_rows(&self, [high, low]: [u32; 2]) -> (u32, u32) {
        let first = self.scissor_yl >> 2;
        if high >> 24 & 0x3f < 0x10 {
            // A triangle's YL is a signed 14-bit quarter line.
            let yl = ((high << 18) as i32) >> 18;
            return (first, (yl.max(0) as u32).min(self.scissor_yh));
        }
        // COPY and FILL set the low two bits of a rectangle's YL.
        let end = (high & 0xfff | 3).min(self.scissor_yh);
        // The host allows an inverted or fully clipped rectangle the whole
        // scissor in its readback.
        let top = (low & 0xfff).max(self.scissor_yl);
        if top >> 2 <= end >> 2 {
            (first, end)
        } else {
            (0, self.scissor_yh)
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
    // The first texels of the first and of the last line, and each line's count.
    let (first, last, count) = if high >> 24 & 0x3f == 0x33 {
        let count = shi.wrapping_sub(slo).wrapping_add(1) & 0xfff;
        if count == 0 {
            return None;
        }
        (slo + width * (tlo >> 2), slo + width * tlo, count)
    } else {
        let count = (shi >> 2).wrapping_sub(slo >> 2).wrapping_add(1) & 0xfff;
        if thi >> 2 < tlo >> 2 || count == 0 {
            return None;
        }
        let first = (slo >> 2) + width * (tlo >> 2);
        (first, first + ((thi >> 2) - (tlo >> 2)) * width, count)
    };
    let bits = 4u64 << size;
    let start = (first * bits / 8) & !7;
    // paraLLEl-RDP reads each line in doublewords from its own start, and an
    // odd-address TLUT up to 6 bytes further.
    let line = (count * bits).div_ceil(8).next_multiple_of(8);
    let tail = if high >> 24 & 0x3f == 0x30 {
        TLUT_TAIL_BYTES
    } else {
        0
    };
    let end = last * bits / 8 + line + tail;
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
    /// For each page in `read`, the [`BLOCK`]s that a load reads. Other pages
    /// hold zero.
    read_blocks: Vec<u64>,
    /// A tighter bound inside the write pages. Unused planes are empty.
    planes: [Range<usize>; 4],
}

impl RdpFootprint {
    pub(crate) fn new(ram_bytes: usize) -> Self {
        let words = ram_bytes.div_ceil(WRITTEN_PAGE_BYTES).div_ceil(64);
        Self {
            ram_bytes,
            read: vec![0; words],
            write: vec![0; words],
            read_blocks: vec![0; words * 64],
            planes: Default::default(),
        }
    }

    /// Begin a new submission, retaining the page maps for the same RAM size.
    pub(crate) fn clear_for(&mut self, ram_bytes: usize) {
        if self.ram_bytes == ram_bytes {
            for page in set_bits(&self.read) {
                self.read_blocks[page] = 0;
            }
            self.read.fill(0);
            self.write.fill(0);
            self.planes = Default::default();
        } else {
            *self = Self::new(ram_bytes);
        }
    }

    /// Leave this footprint empty and return what it wrote. Its reads are
    /// over once the host has taken the commands and the memory they load.
    pub(crate) fn take_writes(&mut self) -> Self {
        let mut taken = std::mem::replace(self, Self::new(self.ram_bytes));
        taken.read.fill(0);
        taken.read_blocks.fill(0);
        taken
    }

    pub(crate) fn ram_bytes(&self) -> usize {
        self.ram_bytes
    }

    fn load(&mut self, address: u64, bytes: u64) {
        for range in self.wrapped(address, bytes) {
            set_pages(&mut self.read, range.clone());
            for (page, blocks) in page_blocks(range) {
                self.read_blocks[page] |= blocks;
            }
        }
    }

    /// Add rows up to quarter line `end`. Keep the whole-page envelope from
    /// row zero for readback. For guest accesses start at row `first`, include
    /// even the last partial row and keep one row for an empty draw.
    fn draw(&mut self, address: u32, pitch: u32, first: u32, end: u32) {
        let bytes = |rows| u64::from(pitch) * u64::from(rows);
        for range in self.wrapped(u64::from(address), bytes((end >> 2) + 1)) {
            set_pages(&mut self.write, range);
        }
        let rows = end.div_ceil(4).max(1);
        let first = first.min(rows - 1);
        for range in self.wrapped(u64::from(address) + bytes(first), bytes(rows - first)) {
            self.add_plane(range);
        }
    }

    // Keep the common color and depth pair, including wrap at either end
    // of RDRAM. Further ranges, such as strips of one image under different
    // scissors, join the nearest and can only make the check coarser.
    fn add_plane(&mut self, range: Range<usize>) {
        if range.is_empty() {
            return;
        }
        let start = range.start / BLOCK * BLOCK;
        let end = range.end.next_multiple_of(BLOCK);
        if let Some(free) = self.planes.iter().position(|plane| plane.end == 0)
            && !self.planes[..free]
                .iter()
                .any(|plane| plane.start <= end && start <= plane.end)
        {
            self.planes[free] = start..end;
            return;
        }
        let gap = |plane: &Range<usize>| {
            start.saturating_sub(plane.end) + plane.start.saturating_sub(end)
        };
        let used = self.planes.iter_mut().filter(|plane| plane.end != 0);
        let nearest = used.min_by_key(|plane| gap(plane)).expect("none is free");
        nearest.start = nearest.start.min(start);
        nearest.end = nearest.end.max(end);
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
    /// wait for every texture load from the same block.
    pub(crate) fn blocks(&self, range: &Range<usize>, access: Access) -> bool {
        if range.is_empty() {
            return false;
        }
        let end = range.end.min(self.ram_bytes);
        if range.start >= end {
            return false;
        }
        page_blocks(range.start..end).any(|(page, blocks)| {
            let (word, bit) = (page / 64, 1u64 << (page % 64));
            access == Access::Write && self.read_blocks[page] & blocks != 0
                || self.write[word] & bit != 0
                    && self
                        .planes
                        .iter()
                        .any(|plane| plane.start < end && range.start < plane.end)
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
        for range in &other.planes {
            self.add_plane(range.clone());
        }
        for page in set_bits(&other.read) {
            self.read_blocks[page] |= other.read_blocks[page];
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

/// The pages that a range touches, each with a mask of its [`BLOCK`]s.
fn page_blocks(range: Range<usize>) -> impl Iterator<Item = (usize, u64)> {
    let pages = range.start / WRITTEN_PAGE_BYTES..range.end.div_ceil(WRITTEN_PAGE_BYTES);
    let pages = if range.is_empty() { 0..0 } else { pages };
    pages.map(move |page| {
        let base = page * WRITTEN_PAGE_BYTES;
        let first = range.start.saturating_sub(base) / BLOCK;
        let last = (range.end - 1 - base).min(WRITTEN_PAGE_BYTES - 1) / BLOCK;
        (page, u64::MAX >> (63 - (last - first)) << first)
    })
}

fn set_bits(words: &[u64]) -> impl Iterator<Item = usize> {
    words.iter().enumerate().flat_map(|(at, &word)| {
        std::iter::successors((word != 0).then_some(word), |&rest| {
            let rest = rest & (rest - 1);
            (rest != 0).then_some(rest)
        })
        .map(move |rest| at * 64 + rest.trailing_zeros() as usize)
    })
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
    fn more_ranges_than_planes_join_the_nearest_through_batch_merges() {
        let mut previous = RdpFootprint::new(4 * MIB);
        // Keep two pairs of small, disjoint planes on a single page.
        for offset in [0, 256, 512, 768] {
            previous.draw(offset, 64, 0, 4);
        }
        assert!(!previous.blocks(&(64..128), Access::Read));
        let mut incoming = RdpFootprint::new(4 * MIB);
        incoming.draw(1024, 64, 0, 4);
        incoming.extend(&previous);
        // Everything drawn stays guarded. Only the gap that closed joins it.
        for offset in [0, 256, 512, 768, 896, 1024] {
            assert!(incoming.blocks(&(offset..offset + 1), Access::Read));
        }
        for offset in [64, 320, 576, 1088] {
            assert!(!incoming.blocks(&(offset..offset + 1), Access::Write));
        }
        let mut next = RdpFootprint::new(4 * MIB);
        next.draw(PAGE as u32, 64, 0, 4);
        next.extend(&incoming);
        assert!(next.blocks(&(0..64), Access::Write));
        assert!(!next.blocks(&(64..128), Access::Write));
        assert!(next.blocks(&(PAGE..PAGE + 1), Access::Read));
        assert!(!next.blocks(&(2 * PAGE..3 * PAGE), Access::Read));
    }

    #[test]
    fn short_draws_retain_readback_and_texture_dependencies() {
        let mut draw = RdpFootprint::new(4 * MIB);
        draw.draw(0, 1024, 0, 16);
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
        assert!(draw.blocks(&(PAGE..PAGE + 1), Access::Write));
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

    /// Bytes on the page of a texture that no load reads stay free, through
    /// batch merges and reuse. A game can keep data right behind a texture.
    #[test]
    fn writes_next_to_a_loaded_texture_are_free() {
        let commands = [[0x3d10_0000, 0x0010_0740], [0x3300_0000, 0x0077_f000]];
        let mut load = RdpFootprint::new(4 * MIB);
        observe(&mut ImageRegisters::default(), &mut load, &commands);
        let mut merged = RdpFootprint::new(4 * MIB);
        merged.extend(&load);
        for footprint in [&load, &merged] {
            // 1920 texels of 16 bits.
            let texture = 0x10_0740..0x10_0740 + 3840;
            assert!(!footprint.blocks(&(0x10_0000..texture.start), Access::Write));
            assert!(footprint.blocks(&(texture.start..texture.start + 1), Access::Write));
            assert!(footprint.blocks(&(0x10_0000..0x10_2000), Access::Write));
            assert!(footprint.blocks(&(texture.end - 1..texture.end), Access::Write));
            assert!(!footprint.blocks(&(texture.end..0x10_2000), Access::Write));
        }
        load.clear_for(4 * MIB);
        assert_eq!(load, RdpFootprint::new(4 * MIB));

        // The 16 entries end at 0x10_0ffb, but an odd TLUT address reads on
        // through 0x10_1000.
        let mut tlut = RdpFootprint::new(4 * MIB);
        observe(
            &mut ImageRegisters::default(),
            &mut tlut,
            &[[0x3d10_0000, 0x0010_0fdb], [0x3000_0000, 0x0003_c000]],
        );
        assert!(tlut.blocks(&(0x10_1000..0x10_1001), Access::Write));
    }

    #[test]
    fn load_block_spans_its_texel_count() {
        let mut footprint = RdpFootprint::new(4 * MIB);
        let mut registers = ImageRegisters::default();
        // 16-bit, 1 texel wide, at 0x10_0000; 2048 texels end at the page.
        observe(
            &mut registers,
            &mut footprint,
            &[[0x3d10_0000, 0x0010_0000], [0x3300_0000, 0x007f_f000]],
        );
        assert!(footprint.blocks(&(0x10_0000..0x10_1000), Access::Write));
        assert!(!footprint.blocks(&(0x10_1000..0x10_2000), Access::Write));
        // Load Block counts TL in whole lines: 5 lines of 64 texels.
        let mut offset = RdpFootprint::new(4 * MIB);
        observe(
            &mut registers,
            &mut offset,
            &[[0x3d10_003f, 0x0010_0000], [0x3300_0005, 0x0000_3000]],
        );
        assert!(offset.blocks(&(0x10_0280..0x10_0288), Access::Write));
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

    /// Draws in a 32-pixel RGBA16 image under a scissor from line 4 to 240. A
    /// later one of the same pass can only make it taller.
    #[test]
    fn draws_reach_their_lowest_primitive_and_not_the_whole_scissor() {
        let reach = |commands: &[[u32; 2]]| {
            let mut footprint = RdpFootprint::new(4 * MIB);
            let mut registers = ImageRegisters::default();
            let images = [
                [0x3f10_001f, 0x0010_0000],
                [0x2f00_0000, 0],           // Z disabled
                [0x2d00_0011, 0x0008_03c0], // from inside line 4
            ];
            observe(&mut registers, &mut footprint, &images);
            observe(&mut registers, &mut footprint, commands);
            let row = |row| MIB + row * 64..MIB + (row + 1) * 64;
            let blocked = |y: &usize| footprint.blocks(&row(*y), Access::Read);
            let first = (0..240).find(blocked).unwrap();
            let rows = (first..240).take_while(blocked).last().unwrap() + 1;
            assert!(footprint.writes_cover(&(MIB..row(rows).end)));
            assert!((0..first).all(|y| !footprint.blocks(&row(y), Access::Write)));
            assert!((rows..512).all(|y| !footprint.blocks(&row(y), Access::Write)));
            (first, rows)
        };
        // Triangles end before YL, a signed quarter line.
        assert_eq!(reach(&[[0x0800_0020, 0]]), (4, 8));
        assert_eq!(reach(&[[0x0f00_0021, 0]]), (4, 9));
        // An empty one keeps a single row.
        assert_eq!(reach(&[[0x0800_3ffc, 0]]), (0, 1));
        assert_eq!(reach(&[[0x0800_1fff, 0]]), (4, 240));
        // COPY and FILL include all of the row of a rectangle's YL.
        assert_eq!(reach(&[[0x3600_001c, 0]]), (4, 8));
        assert_eq!(reach(&[[0x2400_0fff, 0]]), (4, 240));
        // Above the scissor, or with YH below YL.
        assert_eq!(reach(&[[0x3600_000c, 0]]), (0, 240));
        assert_eq!(reach(&[[0x3600_0020, 0x40]]), (0, 240));
        assert_eq!(reach(&[[0x3600_001c, 0], [0x0800_0050, 0]]), (4, 20));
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
