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

#[derive(Clone, Copy, Default)]
pub(crate) struct DataLine {
    valid: bool,
    dirty: bool,
    tag: u32,
    data: [u8; LINE_BYTES],
}

impl DataLine {
    fn matches(&self, physical: PhysicalAddress) -> bool {
        self.valid && self.tag == physical.0 >> 12
    }

    /// Write a dirty line to its backing chip. Returns whether the writeback
    /// reached the chip bus where no device answers it, so it was discarded.
    fn write_back(&self, index: usize, ram: &mut Rdram<'_>, layout: RdramMap) -> bool {
        if !self.valid || !self.dirty {
            return false;
        }
        let backing = backing_address(index, self.tag);
        if let Some(range) = layout.range(backing, LINE_BYTES) {
            ram.data[range.clone()].copy_from_slice(&self.data);
            crate::hidden_rdram::transfer(ram.hidden.as_deref_mut(), ram.data, range);
            return false;
        }
        layout.unanswered(backing, LINE_BYTES)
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

#[derive(Clone)]
pub(crate) struct DataCache {
    lines: [DataLine; LINE_COUNT],
}

impl Default for DataCache {
    fn default() -> Self {
        Self {
            lines: [DataLine::default(); LINE_COUNT],
        }
    }
}

impl DataCache {
    fn index(address: VirtualAddress) -> usize {
        (address.0 as usize / LINE_BYTES) & (LINE_COUNT - 1)
    }

    pub(crate) fn indexed_backing_address(address: VirtualAddress, tag: u32) -> PhysicalAddress {
        backing_address(Self::index(address), tag)
    }

    pub(crate) fn line(
        &mut self,
        address: VirtualAddress,
        physical: PhysicalAddress,
        ram: &mut Rdram<'_>,
        layout: RdramMap,
    ) -> Option<(&mut DataLine, bool)> {
        let index = Self::index(address);
        let line = &mut self.lines[index];
        let mut unanswered = false;
        if !line.matches(physical) {
            let physical_line = PhysicalAddress(physical.0 & !(LINE_BYTES as u32 - 1));
            let fill_range = layout.range(physical_line, LINE_BYTES);
            // A line that no chip answers fills with zeros, like an uncached read.
            if fill_range.is_none() && !layout.unanswered(physical_line, LINE_BYTES) {
                return None;
            }
            unanswered = line.write_back(index, ram, layout) | fill_range.is_none();
            let mut data = [0; LINE_BYTES];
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
        Some((line, unanswered))
    }

    pub(crate) fn create_dirty_exclusive(
        &mut self,
        address: VirtualAddress,
        physical: PhysicalAddress,
        ram: &mut Rdram<'_>,
        layout: RdramMap,
    ) -> bool {
        let index = Self::index(address);
        let line = &mut self.lines[index];
        let mut unanswered = false;
        if !line.matches(physical) {
            unanswered = line.write_back(index, ram, layout);
            line.valid = true;
            line.dirty = false;
            line.tag = physical.0 >> 12;
        }
        unanswered
    }

    pub(crate) fn index_write_back_invalidate(
        &mut self,
        address: VirtualAddress,
        physical: PhysicalAddress,
        ram: &mut Rdram<'_>,
        layout: RdramMap,
    ) -> bool {
        let index = Self::index(address);
        let line = &mut self.lines[index];
        let mut unanswered = false;
        if line.valid {
            unanswered = line.write_back(index, ram, layout);
            line.valid = false;
            line.tag = physical.0 >> 12;
        }
        unanswered
    }

    pub(crate) fn hit_operation(
        &mut self,
        address: VirtualAddress,
        physical: PhysicalAddress,
        write_back: bool,
        invalidate: bool,
        ram: &mut Rdram<'_>,
        layout: RdramMap,
    ) -> bool {
        let index = Self::index(address);
        let line = &mut self.lines[index];
        let mut unanswered = false;
        if line.matches(physical) {
            if write_back {
                unanswered = line.write_back(index, ram, layout);
            }
            if invalidate {
                line.valid = false;
            } else if write_back {
                line.dirty = false;
            }
        }
        unanswered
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
