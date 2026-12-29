// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{PhysicalAddress, VirtualAddress};
use sha2::{Digest, Sha256};

pub(crate) const LINE_BYTES: usize = 32;
const LINE_COUNT: usize = 16 * 1024 / LINE_BYTES;

#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct InstructionLine {
    valid: bool,
    tag: u32,
    data: [u8; LINE_BYTES],
}

/// VR4300 instruction cache with virtual indices and physical tags.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct InstructionCache {
    #[serde(with = "crate::snapshot::array")]
    lines: [InstructionLine; LINE_COUNT],
}

impl Default for InstructionCache {
    fn default() -> Self {
        Self {
            lines: [InstructionLine::default(); LINE_COUNT],
        }
    }
}

impl InstructionCache {
    // All mutations, including rollback and tag-only changes, pass here.
    fn line_mut(&mut self, address: VirtualAddress) -> &mut InstructionLine {
        &mut self.lines[Self::index(address)]
    }

    #[inline(always)]
    fn index(virtual_address: VirtualAddress) -> usize {
        (virtual_address.0 as usize / LINE_BYTES) & (LINE_COUNT - 1)
    }

    #[inline(always)]
    fn tag(physical: PhysicalAddress) -> u32 {
        physical.0 >> 12
    }

    #[inline(always)]
    pub(crate) fn read(&self, address: VirtualAddress, physical: PhysicalAddress) -> Option<u32> {
        self.line_bytes(address, physical)
            .map(|data| Self::instruction(data, physical))
    }

    #[inline(always)]
    pub(crate) fn line_bytes(
        &self,
        address: VirtualAddress,
        physical: PhysicalAddress,
    ) -> Option<&[u8; LINE_BYTES]> {
        let line = &self.lines[Self::index(address)];
        (line.valid && line.tag == Self::tag(physical)).then_some(&line.data)
    }

    #[inline(always)]
    pub(crate) fn instruction(data: &[u8; LINE_BYTES], physical: PhysicalAddress) -> u32 {
        let offset = physical.0 as usize & (LINE_BYTES - 1);
        let word = data[offset..offset + 4]
            .try_into()
            .expect("aligned cache word");
        u32::from_be_bytes(word)
    }

    pub(crate) fn fill(
        &mut self,
        address: VirtualAddress,
        physical: PhysicalAddress,
        data: [u8; LINE_BYTES],
    ) -> InstructionLine {
        std::mem::replace(
            self.line_mut(address),
            InstructionLine {
                valid: true,
                tag: Self::tag(physical),
                data,
            },
        )
    }

    pub(crate) fn restore_line(&mut self, address: VirtualAddress, line: InstructionLine) {
        *self.line_mut(address) = line;
    }

    pub(crate) fn same_index(a: VirtualAddress, b: VirtualAddress) -> bool {
        Self::index(a) == Self::index(b)
    }

    /// Only the sequential word following an executing-line Index
    /// Invalidate I can be pending. Retagging keeps the data array.
    pub(crate) fn invalidated_word(&self, pc: VirtualAddress) -> Option<u32> {
        let offset = pc.0 as usize % LINE_BYTES;
        let line = &self.lines[Self::index(pc)];
        if line.valid || !pc.is_kseg0() || offset == 0 || !offset.is_multiple_of(4) {
            return None;
        }
        let previous = Self::instruction(&line.data, PhysicalAddress(offset as u32 - 4));
        (previous & 0xfc1f_0000 == 0xbc00_0000)
            .then(|| Self::instruction(&line.data, PhysicalAddress(offset as u32)))
    }

    /// Whether the line was held.
    pub(crate) fn hit_invalidate(
        &mut self,
        address: VirtualAddress,
        physical: PhysicalAddress,
    ) -> bool {
        let line = self.line_mut(address);
        let held = line.valid && line.tag == Self::tag(physical);
        if held {
            line.valid = false;
        }
        held
    }

    pub(crate) fn read_indexed_tag(&self, address: VirtualAddress) -> u32 {
        let line = &self.lines[Self::index(address)];
        (line.tag << 8) | (u32::from(line.valid) << 7)
    }

    pub(crate) fn write_indexed_tag(&mut self, address: VirtualAddress, tag: u32, valid: bool) {
        let line = self.line_mut(address);
        line.tag = tag;
        line.valid = valid;
    }

    pub(crate) fn hash_state(cache: Option<&Self>, hash: &mut Sha256) {
        if let Some(cache) = cache {
            for line in &cache.lines {
                hash.update([u8::from(line.valid)]);
                // Index Tag reads see invalid tags, and stores may expose
                // the retained bytes by making an invalid line valid again.
                hash.update(line.tag.to_be_bytes());
                hash.update(line.data);
            }
        } else {
            hash.update([0; LINE_COUNT * (1 + size_of::<u32>() + LINE_BYTES)]);
        }
    }
}
