// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{PhysicalAddress, VirtualAddress, hidden_rdram::Rdram, ri::RdramMap};
use sha2::{Digest, Sha256};

pub(crate) const LINE_BYTES: usize = 16;
const LINE_COUNT: usize = 8 * 1024 / LINE_BYTES;

fn backing_address(index: usize, tag: u32) -> PhysicalAddress {
    // Direct and TLB mappings preserve the low 12 address bits.
    let page_offset = (index * LINE_BYTES) as u32 & 0xfff;
    PhysicalAddress((tag << 12) | page_offset)
}

#[derive(Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct DataLine {
    valid: bool,
    dirty: bool,
    tag: u32,
    data: [u8; LINE_BYTES],
}

impl DataLine {
    pub(crate) fn invalidate(&mut self) {
        self.valid = false;
    }

    fn matches(&self, physical: PhysicalAddress) -> bool {
        self.valid && self.tag == physical.0 >> 12
    }

    /// Write a dirty line to its backing chip. A successful result reports
    /// whether a chip-bus write went unanswered. A tag outside the modeled
    /// RDRAM address range cannot complete a writeback.
    fn write_back(&self, index: usize, ram: &mut Rdram<'_>, layout: RdramMap) -> Option<bool> {
        if !self.valid || !self.dirty {
            return Some(false);
        }
        let backing = backing_address(index, self.tag);
        if let Some(mi) = ram.repeat.as_mut().filter(|mi| mi.repeating()) {
            // The last doubleword is the one that repeats.
            let pattern = self.data[8..].try_into().expect("half of a line");
            return mi
                .write_repeat(
                    backing,
                    pattern,
                    ram.data,
                    ram.hidden.as_deref_mut(),
                    layout,
                )
                .then_some(false);
        }
        if let Some(range) = layout.range(backing, LINE_BYTES) {
            ram.data[range.clone()].copy_from_slice(&self.data);
            crate::hidden_rdram::transfer(ram.hidden.as_deref_mut(), ram.data, range);
            return Some(false);
        }
        layout.unanswered(backing, LINE_BYTES).then_some(true)
    }

    #[cfg(feature = "native-cpu")]
    pub(crate) fn native_bytes(&mut self, written: bool) -> &mut [u8; LINE_BYTES] {
        self.dirty |= written;
        &mut self.data
    }

    pub(crate) fn read<const WIDTH: usize>(&self, physical: PhysicalAddress) -> [u8; WIDTH] {
        self.read_bytes(physical, WIDTH)
            .try_into()
            .expect("aligned data fits within the line")
    }

    pub(crate) fn read_bytes(&self, physical: PhysicalAddress, len: usize) -> &[u8] {
        let offset = physical.0 as usize & (LINE_BYTES - 1);
        &self.data[offset..offset + len]
    }

    pub(crate) fn write(&mut self, physical: PhysicalAddress, bytes: &[u8]) {
        let offset = physical.0 as usize & (LINE_BYTES - 1);
        self.data[offset..offset + bytes.len()].copy_from_slice(bytes);
        self.dirty = true;
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct DataCache {
    #[serde(with = "crate::snapshot::array")]
    lines: [DataLine; LINE_COUNT],
}

/// Effects of the resolved access, before the CPU consumes or updates the line.
pub(crate) struct LineAccess<'a> {
    pub line: &'a mut DataLine,
    pub unanswered: bool,
    pub service: LineService,
}

pub(crate) enum LineService {
    Hit,
    RdramFill { start: usize, replacing: bool },
    DirtyRdramFill { victim: PhysicalAddress },
    RegisterOrUnansweredFill,
    WriteBackAndFill,
}

impl Default for DataCache {
    fn default() -> Self {
        Self {
            lines: [DataLine::default(); LINE_COUNT],
        }
    }
}

impl DataCache {
    // Keep the temporary cache array out of the stack frame of every load and store.
    #[cold]
    #[inline(never)]
    pub(crate) fn allocate() -> Box<Self> {
        Box::default()
    }

    fn index(address: VirtualAddress) -> usize {
        (address.0 as usize / LINE_BYTES) & (LINE_COUNT - 1)
    }

    pub(crate) fn same_index(a: VirtualAddress, b: VirtualAddress) -> bool {
        Self::index(a) == Self::index(b)
    }

    pub(crate) fn hit(
        &self,
        address: VirtualAddress,
        physical: PhysicalAddress,
    ) -> Option<&DataLine> {
        let line = &self.lines[Self::index(address)];
        line.matches(physical).then_some(line)
    }

    /// The line that holds `physical`, checking the index a KSEG0 address
    /// selects before its alias.
    pub(crate) fn held(&self, physical: PhysicalAddress) -> Option<&DataLine> {
        let index = Self::index(VirtualAddress(u64::from(physical.0)));
        [index, index ^ (LINE_COUNT / 2)]
            .into_iter()
            .map(|index| &self.lines[index])
            .find(|line| line.matches(physical))
    }

    /// Put every valid line's bytes over `output`, which holds RDRAM from
    /// physical address 0, as [`Self::held`] would choose between a line
    /// and its alias: lines at an alias index first, then lines at the
    /// index their own physical address selects. Use `copy` only for
    /// addresses the memory map answers. This excludes lines filled
    /// outside installed RDRAM. Clean lines count too, even when a
    /// DMA has since written RDRAM behind them, as for a cached load.
    pub(crate) fn overlay_for_host(
        &self,
        output: &mut [u8],
        map: RdramMap,
        copy: impl Fn(&mut [u8], &[u8]),
    ) {
        for own in [false, true] {
            for (index, line) in self.lines.iter().enumerate() {
                if !line.valid {
                    continue;
                }
                let physical = backing_address(index, line.tag);
                if (Self::index(VirtualAddress(u64::from(physical.0))) == index) != own
                    || map.range(physical, LINE_BYTES).is_none()
                {
                    continue;
                }
                // A short buffer can end inside a line.
                let start = physical.0 as usize;
                let end = output.len().min(start + LINE_BYTES);
                if let Some(bytes) = output.get_mut(start..end) {
                    let len = bytes.len();
                    copy(bytes, &line.data[..len]);
                }
            }
        }
    }

    #[cfg(feature = "flat-runtime")]
    pub(crate) fn dirty_lines(
        &self,
    ) -> impl Iterator<Item = (PhysicalAddress, [u8; LINE_BYTES])> + '_ {
        self.lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.valid && line.dirty)
            .map(|(index, line)| (backing_address(index, line.tag), line.data))
    }

    /// The valid lines that hold `physical`. The cache is indexed by
    /// virtual address bits 4 to 12 and a mapped page keeps only bits 0 to
    /// 11, so a physical address can sit at two indices, through different
    /// virtual aliases.
    pub(crate) fn holding(
        &mut self,
        physical: PhysicalAddress,
    ) -> impl Iterator<Item = &mut DataLine> {
        let index = Self::index(VirtualAddress(u64::from(physical.0)));
        let alias = index ^ (LINE_COUNT / 2);
        let [first, second] = self
            .lines
            .get_disjoint_mut([index, alias])
            .expect("two distinct indices in range");
        [first, second]
            .into_iter()
            .filter(move |line| line.matches(physical))
    }

    pub(crate) fn hit_mut(
        &mut self,
        address: VirtualAddress,
        physical: PhysicalAddress,
    ) -> Option<&mut DataLine> {
        let line = &mut self.lines[Self::index(address)];
        line.matches(physical).then_some(line)
    }

    /// Where a fill or Create Dirty Exclusive at `physical` writes back the
    /// line it replaces, if that line is dirty.
    pub(crate) fn victim(
        &self,
        address: VirtualAddress,
        physical: PhysicalAddress,
    ) -> Option<PhysicalAddress> {
        let line = &self.lines[Self::index(address)];
        (!line.matches(physical)).then(|| self.dirty_at_index(address))?
    }

    /// Where an index writeback at `address` writes its line, if dirty.
    pub(crate) fn dirty_at_index(&self, address: VirtualAddress) -> Option<PhysicalAddress> {
        let index = Self::index(address);
        let line = &self.lines[index];
        (line.valid && line.dirty).then(|| backing_address(index, line.tag))
    }

    /// Where a hit writeback at `physical` writes its line, if held and dirty.
    pub(crate) fn dirty_hit(
        &self,
        address: VirtualAddress,
        physical: PhysicalAddress,
    ) -> Option<PhysicalAddress> {
        let line = &self.lines[Self::index(address)];
        line.matches(physical)
            .then(|| self.dirty_at_index(address))?
    }

    /// `register_fill` supplies a miss's bytes outside RDRAM memory space,
    /// such as the RDRAM chip registers.
    pub(crate) fn line(
        &mut self,
        address: VirtualAddress,
        physical: PhysicalAddress,
        ram: &mut Rdram<'_>,
        layout: RdramMap,
        register_fill: Option<[u8; LINE_BYTES]>,
    ) -> Option<LineAccess<'_>> {
        let index = Self::index(address);
        let line = &mut self.lines[index];
        let mut unanswered = false;
        let mut service = LineService::Hit;
        if !line.matches(physical) {
            let physical_line = PhysicalAddress(physical.0 & !(LINE_BYTES as u32 - 1));
            let fill_range = layout.range(physical_line, LINE_BYTES);
            // A line that no chip answers fills with zeros, like an uncached read.
            let answered = fill_range.is_some() || register_fill.is_some();
            if !answered && !layout.unanswered(physical_line, LINE_BYTES) {
                return None;
            }
            unanswered = line.write_back(index, ram, layout)? | !answered;
            service = if line.valid && line.dirty {
                if !unanswered && fill_range.is_some() && layout.is_identity(ram.data.len()) {
                    LineService::DirtyRdramFill {
                        victim: backing_address(index, line.tag),
                    }
                } else {
                    LineService::WriteBackAndFill
                }
            } else if let Some(range) = &fill_range {
                LineService::RdramFill {
                    start: range.start,
                    replacing: line.valid,
                }
            } else {
                LineService::RegisterOrUnansweredFill
            };
            let mut data = register_fill.unwrap_or([0; LINE_BYTES]);
            if let Some(fill_range) = fill_range {
                layout.copy_read(ram.data, fill_range, &mut data);
            }
            *line = DataLine {
                valid: true,
                dirty: false,
                tag: physical.0 >> 12,
                data,
            };
        }
        Some(LineAccess {
            line,
            unanswered,
            service,
        })
    }

    /// Return stall clocks and whether a write went unanswered. The clocks
    /// for another line's victim are inferred.
    pub(crate) fn create_dirty_exclusive(
        &mut self,
        address: VirtualAddress,
        physical: PhysicalAddress,
        ram: &mut Rdram<'_>,
        layout: RdramMap,
    ) -> Option<(u32, bool)> {
        let index = Self::index(address);
        let line = &mut self.lines[index];
        if line.matches(physical) {
            let stall = if line.dirty {
                crate::cpu_stall::DATA_LINE_KEPT_DIRTY
            } else {
                crate::cpu_stall::DATA_LINE_PRESENT
            };
            return Some((stall, false));
        }
        let stall = crate::cpu_stall::data_write_back_invalidate(line.valid && line.dirty);
        let unanswered = line.write_back(index, ram, layout)?;
        line.valid = true;
        line.dirty = false;
        line.tag = physical.0 >> 12;
        Some((stall, unanswered))
    }

    /// Return stall clocks and whether a write went unanswered.
    pub(crate) fn index_write_back_invalidate(
        &mut self,
        address: VirtualAddress,
        physical: PhysicalAddress,
        ram: &mut Rdram<'_>,
        layout: RdramMap,
    ) -> Option<(u32, bool)> {
        let index = Self::index(address);
        let line = &mut self.lines[index];
        if !line.valid {
            return Some((crate::cpu_stall::DATA_LINE_ABSENT, false));
        }
        let stall = crate::cpu_stall::data_write_back_invalidate(line.dirty);
        let unanswered = line.write_back(index, ram, layout)?;
        line.invalidate();
        line.tag = physical.0 >> 12;
        Some((stall, unanswered))
    }

    /// Return stall clocks and whether a write went unanswered. A miss
    /// leaves the line alone.
    pub(crate) fn hit_operation(
        &mut self,
        address: VirtualAddress,
        physical: PhysicalAddress,
        write_back: bool,
        invalidate: bool,
        ram: &mut Rdram<'_>,
        layout: RdramMap,
    ) -> Option<(u32, bool)> {
        let index = Self::index(address);
        let line = &mut self.lines[index];
        if !line.matches(physical) {
            return Some((crate::cpu_stall::DATA_LINE_ABSENT, false));
        }
        let unanswered = write_back && line.write_back(index, ram, layout)?;
        let stall = if write_back && invalidate {
            crate::cpu_stall::data_write_back_invalidate(line.dirty)
        } else if write_back {
            crate::cpu_stall::data_write_back(line.dirty)
        } else {
            crate::cpu_stall::DATA_LINE_PRESENT
        };
        if invalidate {
            line.invalidate();
        } else if write_back {
            line.dirty = false;
        }
        Some((stall, unanswered))
    }

    pub(crate) fn read_indexed_tag(&self, address: VirtualAddress) -> u32 {
        let line = &self.lines[Self::index(address)];
        (line.tag << 8) | if line.valid { 0xc0 } else { 0 }
    }

    pub(crate) fn write_indexed_tag(&mut self, address: VirtualAddress, tag: u32, valid: bool) {
        let line = &mut self.lines[Self::index(address)];
        line.tag = tag;
        line.valid = valid;
    }

    pub(crate) fn hash_state(cache: Option<&Self>, hash: &mut Sha256) {
        if let Some(cache) = cache {
            for line in &cache.lines {
                hash.update([u8::from(line.valid)]);
                hash.update(line.tag.to_be_bytes());
                hash.update([u8::from(line.dirty)]);
                hash.update(line.data);
            }
        } else {
            hash.update([0; LINE_COUNT * (2 + size_of::<u32>() + LINE_BYTES)]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DataCache, LINE_BYTES, LineService};
    use crate::{GuestTime, PhysicalAddress, VirtualAddress, hidden_rdram::Rdram, ri::RdramMap};

    #[test]
    fn a_remapped_victim_uses_the_mapped_bytes_and_fallback_timing() {
        let address = VirtualAddress(0xffff_ffff_8000_0000);
        let mut cache = DataCache::default();
        let mut data = vec![0; 4 * 1024 * 1024];
        data[0x20_2000] = 0x75;
        let mut ram = Rdram {
            data: &mut data,
            hidden: None,
            repeat: None,
        };
        let layout = RdramMap::Chips {
            selected: [Some(1), Some(0), None, None],
            bus_active: true,
            current: [31; 4],
            time: GuestTime::from_ticks(0),
        };
        let old = PhysicalAddress(0);
        let new = PhysicalAddress(0x2000);
        let line = cache
            .line(address, old, &mut ram, layout, None)
            .unwrap()
            .line;
        line.write(old, &[0x52]);
        let result = cache
            .line(
                VirtualAddress(address.0 + 0x2000),
                new,
                &mut ram,
                layout,
                None,
            )
            .unwrap();
        assert!(matches!(result.service, LineService::WriteBackAndFill));
        assert!(!result.unanswered);
        assert_eq!(result.line.read::<1>(new), [0x75]);
        assert_eq!(data[0x20_0000], 0x52);
        assert_eq!(data[0], 0);
    }

    #[test]
    fn dirty_writeback_requires_active_rdram_bus_for_an_unanswered_transfer() {
        let address = VirtualAddress(0xffff_ffff_8000_0000);
        let physical = PhysicalAddress(0);
        let mut cache = DataCache::default();
        let mut data = [0; LINE_BYTES];
        let mut ram = Rdram {
            data: &mut data,
            hidden: None,
            repeat: None,
        };
        let result = cache
            .line(
                address,
                physical,
                &mut ram,
                RdramMap::Linear(LINE_BYTES),
                None,
            )
            .unwrap();
        result.line.write(physical, &[0x12, 0x34]);

        let layout = |bus_active| RdramMap::Chips {
            selected: [None; 4],
            bus_active,
            current: [0; 4],
            time: GuestTime::from_ticks(0),
        };
        assert_eq!(
            cache.index_write_back_invalidate(address, physical, &mut ram, layout(false)),
            None
        );
        assert_eq!(cache.read_indexed_tag(address), 0xc0);
        assert_eq!(
            cache.index_write_back_invalidate(address, physical, &mut ram, layout(true)),
            Some((10, true))
        );
        assert_eq!(cache.read_indexed_tag(address), 0);
        assert_eq!(data, [0; LINE_BYTES]);
    }
}
