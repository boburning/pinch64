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

/// Host identity shared only by exact copies of one instruction cache image.
#[cfg(feature = "native-cpu")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct InstructionView(std::num::NonZeroU64);

#[cfg(feature = "native-cpu")]
impl InstructionView {
    fn fresh() -> Option<Self> {
        use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        // Exhaustion just leaves word checks enabled. Never reuse an ID.
        let id = NEXT
            .try_update(Relaxed, Relaxed, |n| n.checked_add(1))
            .ok()?;
        std::num::NonZeroU64::new(id).map(Self)
    }
}

/// VR4300 instruction cache with virtual indices and physical tags.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct InstructionCache {
    #[serde(with = "crate::snapshot::array")]
    lines: [InstructionLine; LINE_COUNT],
    #[cfg(feature = "native-cpu")]
    #[serde(skip)]
    view: Option<InstructionView>,
}

impl Default for InstructionCache {
    fn default() -> Self {
        Self {
            lines: [InstructionLine::default(); LINE_COUNT],
            #[cfg(feature = "native-cpu")]
            view: None,
        }
    }
}

impl InstructionCache {
    /// Assign an identity only when a native site can reuse the word checks.
    #[cfg(feature = "native-cpu")]
    pub(crate) fn view(&mut self) -> Option<InstructionView> {
        if self.view.is_none() {
            self.view = InstructionView::fresh();
        }
        self.view
    }

    #[cfg(feature = "native-cpu")]
    pub(crate) fn matches_view(&self, checked: Option<InstructionView>) -> bool {
        checked.is_some() && self.view == checked
    }

    // All mutations, including rollback and tag-only changes, pass here.
    fn line_mut(&mut self, address: VirtualAddress) -> &mut InstructionLine {
        #[cfg(feature = "native-cpu")]
        {
            self.view = None;
        }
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

#[cfg(all(test, feature = "native-cpu"))]
#[test]
fn instruction_views_name_complete_images_and_stay_out_of_snapshots() {
    let mut cache = InstructionCache::default();
    let pc = VirtualAddress(0xffff_ffff_8000_0420);
    let physical = PhysicalAddress(0x420);
    let previous = cache.fill(pc, physical, [1; LINE_BYTES]);
    let bytes = postcard::to_allocvec(&cache).unwrap();
    assert!(!cache.matches_view(None));
    let first = cache.view().unwrap();
    assert_eq!(cache.view(), Some(first));
    assert_eq!(postcard::to_allocvec(&cache).unwrap(), bytes);
    let mut restored: InstructionCache = postcard::from_bytes(&bytes).unwrap();
    assert!(!restored.matches_view(Some(first)));
    assert_ne!(restored.view().unwrap(), first);

    // Equal copies can share a view. A single change to each copy
    // must give different identities even at the same local write count.
    let mut other = cache.clone();
    assert!(other.matches_view(Some(first)));
    cache.fill(pc, physical, [2; LINE_BYTES]);
    other.fill(pc, physical, [3; LINE_BYTES]);
    assert!(!cache.matches_view(Some(first)));
    assert_ne!(cache.view().unwrap(), other.view().unwrap());
    let filled = cache.view();
    cache.hit_invalidate(pc, physical);
    assert!(!cache.matches_view(filled));
    let invalid = cache.view();
    cache.write_indexed_tag(pc, 0, true);
    assert!(!cache.matches_view(invalid));
    assert_eq!(cache.read(pc, physical), Some(0x0202_0202));
    let retagged = cache.view();
    cache.restore_line(pc, previous);
    assert!(!cache.matches_view(retagged));
    assert_eq!(cache.read(pc, physical), None);
}
