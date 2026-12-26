// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{Access, PhysicalAddress, TlbFault, VirtualAddress};
use sha2::{Digest, Sha256};

// NEC VR4300 §5.3–5.4 and nemu64-test's CP0 masking cases.
const ENTRY_HI_VPN: u64 = 0xc000_00ff_ffff_e000;
const ASID: u64 = 0xff;
const STAGED_ENTRY_LO: u32 = 0x3fff_ffff;
const INSTALLED_ENTRY_LO: u32 = 0x03ff_ffff;
const PAGE_MASK: u32 = 0x01ff_e000;
const PAGE_MASK_PAIR_HIGH: u32 = 0x0155_4000;
const INDEX: u32 = 0x8000_003f;
const GLOBAL: u32 = 1;
const VALID: u32 = 2;
const DIRTY: u32 = 4;

pub(crate) enum TlbOperation {
    ReadIndexed,
    WriteIndexed,
    WriteRandom,
    Probe,
}

impl TlbOperation {
    pub(crate) fn decode(operation: u32) -> Option<Self> {
        match operation {
            0x4200_0001 => Some(Self::ReadIndexed),
            0x4200_0002 => Some(Self::WriteIndexed),
            0x4200_0006 => Some(Self::WriteRandom),
            0x4200_0008 => Some(Self::Probe),
            _ => None,
        }
    }
}

pub(crate) struct TranslatedAddress {
    pub(crate) physical: PhysicalAddress,
    pub(crate) cached: bool,
}

pub(crate) enum Translation {
    Mapped(TranslatedAddress),
    Fault(TlbFault),
    MultipleMatches,
    UnsupportedPageMask,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
enum LookupError {
    MultipleMatches,
    NoncontiguousMask,
}

#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct Entry {
    hi: u64,
    lo: [u32; 2],
    page_mask: u32,
}

impl Entry {
    fn matches(self, hi: u64) -> bool {
        let vpn = ENTRY_HI_VPN & !u64::from(self.page_mask);
        (self.hi & vpn) == (hi & vpn)
            && (self.lo[0] & GLOBAL != 0 || (self.hi & ASID) == (hi & ASID))
    }

    fn has_contiguous_page_mask(self) -> bool {
        let mask = self.page_mask | 0x1fff;
        // Every intervening bit must be set for a single page offset field.
        mask & (mask + 1) == 0
    }

    fn hash(self, hash: &mut Sha256) {
        hash.update(self.hi.to_be_bytes());
        hash.update(self.lo[0].to_be_bytes());
        hash.update(self.lo[1].to_be_bytes());
        hash.update(self.page_mask.to_be_bytes());
    }
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
pub(crate) struct Tlb {
    index: u32,
    random: u8,
    wired: u8,
    pending_wired: Option<u8>,
    // A write during the current instruction becomes pending at retirement.
    current_wired_write: Option<u8>,
    staging: Entry,
    // Hardware reset entry contents are undefined. Track entries installed by
    // the guest in the direct profile without assigning artificial VPNs.
    entries: [Option<Entry>; 32],
    // Derived host state, never encoded or hashed: recent `lookup` results
    // by tag. A result depends only on the tag and `entries`, so every
    // entry write clears it. A decoded snapshot starts without it.
    #[serde(skip)]
    recent: [Option<(u64, Lookup)>; RECENT_LOOKUPS],
}

const RECENT_LOOKUPS: usize = 4;

type Lookup = Result<Option<u8>, LookupError>;

impl Default for Tlb {
    fn default() -> Self {
        Self {
            index: 0,
            random: 31,
            wired: 0,
            pending_wired: None,
            current_wired_write: None,
            staging: Entry::default(),
            entries: [None; 32],
            recent: [None; RECENT_LOOKUPS],
        }
    }
}

impl Tlb {
    pub(crate) fn advance(&mut self) {
        if let Some(wired) = self.pending_wired.take() {
            self.wired = wired;
            self.random = 31;
        } else if self.random == self.wired {
            self.random = 31;
        } else {
            self.random = self.random.wrapping_sub(1) & 63;
        }
        self.pending_wired = self.current_wired_write.take();
    }

    /// Equivalent to `ticks` calls of [`Self::advance`].
    pub(crate) fn advance_by(&mut self, mut ticks: u64) {
        // Settle a Wired write and any Random value outside its cycle one
        // tick at a time; both take at most a few dozen ticks.
        while ticks > 0
            && (self.pending_wired.is_some()
                || self.current_wired_write.is_some()
                || (31u8.wrapping_sub(self.random) & 63) > (31u8.wrapping_sub(self.wired) & 63))
        {
            self.advance();
            ticks -= 1;
        }
        if ticks == 0 {
            return;
        }
        // Random now counts down from 31 to Wired and wraps back to 31.
        let period = u64::from(31u8.wrapping_sub(self.wired) & 63) + 1;
        // The loop above leaves Random inside its cycle, so position < period.
        let position = u64::from(31u8.wrapping_sub(self.random) & 63);
        // Most calls cover a short native or resident run. Skip the
        // divisions unless the run spans a whole cycle.
        let step = if ticks < period {
            ticks
        } else {
            ticks % period
        };
        let position = position + step;
        let position = if position >= period {
            position - period
        } else {
            position
        };
        self.random = 31u8.wrapping_sub(position as u8) & 63;
    }

    #[cfg(feature = "flat-runtime")]
    pub(crate) fn random(&self) -> u8 {
        self.random
    }

    #[cfg(feature = "flat-runtime")]
    pub(crate) fn set_random(&mut self, random: u8) {
        self.random = random;
    }

    /// Each named value of guest state, for comparing a replay.
    #[cfg(feature = "flat-runtime")]
    pub(crate) fn replayed_values(&self, add: &mut impl FnMut(&str, u64)) {
        add("Index", self.index.into());
        add("Random", self.random.into());
        add("Wired", self.wired.into());
        add("Wired to come", self.pending_wired.map_or(!0, u64::from));
        add(
            "Wired written",
            self.current_wired_write.map_or(!0, u64::from),
        );
        let mut entry = |name: &str, entry: Entry| {
            add(&format!("{name} hi"), entry.hi);
            add(
                &format!("{name} lo"),
                u64::from(entry.lo[0]) << 32 | u64::from(entry.lo[1]),
            );
            add(&format!("{name} mask"), entry.page_mask.into());
        };
        entry("staged entry", self.staging);
        for (index, held) in self.entries.iter().enumerate() {
            // No guest entry has these bits, so they say that none was written.
            let none = Entry {
                hi: !0,
                lo: [!0; 2],
                page_mask: !0,
            };
            entry(&format!("entry {index}"), held.unwrap_or(none));
        }
    }

    pub(crate) fn entry_hi(&self) -> u64 {
        self.staging.hi
    }

    pub(crate) fn record_fault_address(&mut self, address: VirtualAddress) {
        self.staging.hi = (address.0 & ENTRY_HI_VPN) | (self.staging.hi & ASID);
    }

    pub(crate) fn read_word(&self, register: u32) -> Option<u32> {
        match register {
            0 => Some(self.index),
            1 => Some(u32::from(self.random)),
            2 => Some(self.staging.lo[0]),
            3 => Some(self.staging.lo[1]),
            5 => Some(self.staging.page_mask),
            6 => Some(u32::from(self.wired)),
            10 => Some(self.staging.hi as u32),
            _ => None,
        }
    }

    #[must_use = "false means the operation is unsupported and must stop before any effect"]
    pub(crate) fn write_word(&mut self, register: u32, source: u64) -> bool {
        let word = source as u32;
        match register {
            0 => self.index = word & INDEX,
            1 => {} // Random is read only.
            2 => self.staging.lo[0] = word & STAGED_ENTRY_LO,
            3 => self.staging.lo[1] = word & STAGED_ENTRY_LO,
            5 => self.staging.page_mask = word & PAGE_MASK,
            6 => self.current_wired_write = Some(word as u8 & 63),
            // EntryHi takes the register's region and VPN bits even on MTC0.
            10 => self.staging.hi = source & (ENTRY_HI_VPN | ASID),
            _ => return false,
        }
        true
    }

    #[must_use = "false means the operation is unsupported and must stop before any effect"]
    pub(crate) fn execute(&mut self, operation: TlbOperation) -> bool {
        let index = (self.index & 31) as usize;
        match operation {
            TlbOperation::ReadIndexed => {
                let Some(entry) = self.entries[index] else {
                    return false;
                };
                self.staging = entry;
            }
            TlbOperation::WriteIndexed | TlbOperation::WriteRandom => {
                let index = if matches!(operation, TlbOperation::WriteRandom) {
                    // Register behavior above 31 is documented separately
                    // from selection of an installed entry in that case.
                    let random = usize::from(self.random);
                    if random >= self.entries.len() {
                        return false;
                    }
                    random
                } else {
                    index
                };
                let mut entry = self.staging;
                // Installation duplicates the high bit of each pair. MTC0
                // readback keeps the raw staging bits until TLBR loads an entry.
                let high = entry.page_mask & PAGE_MASK_PAIR_HIGH;
                entry.page_mask = high | (high >> 1);
                entry.hi &= !u64::from(entry.page_mask);
                let global = entry.lo[0] & entry.lo[1] & GLOBAL;
                for lo in &mut entry.lo {
                    *lo = (*lo & INSTALLED_ENTRY_LO & !GLOBAL) | global;
                }
                self.entries[index] = Some(entry);
                self.recent = [None; RECENT_LOOKUPS];
            }
            TlbOperation::Probe => {
                let Ok(found) = self.lookup(self.staging.hi) else {
                    return false;
                };
                self.index = found.map_or(0x8000_0000, |(index, _)| index as u32);
            }
        }
        true
    }

    fn lookup(&self, hi: u64) -> Result<Option<(usize, &Entry)>, LookupError> {
        let mut matches = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                let entry = entry.as_ref()?;
                entry.matches(hi).then_some((index, entry))
            });
        let Some(first) = matches.next() else {
            return Ok(None);
        };
        if !first.1.has_contiguous_page_mask() {
            return Err(LookupError::NoncontiguousMask);
        }
        let Some((_, second)) = matches.next() else {
            return Ok(Some(first));
        };
        // A matching noncontiguous tag takes precedence over a modeled
        // shutdown, regardless of where the tag appears in the TLB.
        if !second.has_contiguous_page_mask()
            || matches.any(|(_, entry)| !entry.has_contiguous_page_mask())
        {
            return Err(LookupError::NoncontiguousMask);
        }
        Err(LookupError::MultipleMatches)
    }

    fn translation_tag(&self, address: VirtualAddress) -> u64 {
        (address.0 & ENTRY_HI_VPN) | (self.staging.hi & ASID)
    }

    /// The full search for `tag`, as an index into `entries`.
    fn fresh_lookup(&self, tag: u64) -> Lookup {
        self.lookup(tag)
            .map(|hit| hit.map(|(index, _)| index as u8))
    }

    fn recent_slot(tag: u64) -> usize {
        (tag >> 13) as usize % RECENT_LOOKUPS
    }

    /// [`Self::translate`], remembering the entry lookup for the next
    /// translation with the same tag.
    #[inline(always)]
    pub(crate) fn translate_cached(
        &mut self,
        address: VirtualAddress,
        access: Access,
    ) -> Translation {
        let tag = self.translation_tag(address);
        let slot = Self::recent_slot(tag);
        let found = match self.recent[slot] {
            Some((recent, found)) if recent == tag => found,
            _ => {
                let found = self.fresh_lookup(tag);
                self.recent[slot] = Some((tag, found));
                found
            }
        };
        debug_assert_eq!(
            found,
            self.fresh_lookup(tag),
            "a remembered TLB lookup went stale"
        );
        self.translation(address, access, found)
    }

    /// Translate without remembering. A lookup already remembered for the
    /// same tag answers without a search, so lookahead and other
    /// side-effect-free checks leave the remembered lookups unchanged.
    pub(crate) fn translate(&self, address: VirtualAddress, access: Access) -> Translation {
        let tag = self.translation_tag(address);
        let found = match self.recent[Self::recent_slot(tag)] {
            Some((recent, found)) if recent == tag => found,
            _ => self.fresh_lookup(tag),
        };
        debug_assert_eq!(
            found,
            self.fresh_lookup(tag),
            "a remembered TLB lookup went stale"
        );
        self.translation(address, access, found)
    }

    /// A translation from a full search, ignoring remembered lookups.
    #[cfg(test)]
    fn translate_fresh(&self, address: VirtualAddress, access: Access) -> Translation {
        self.translation(
            address,
            access,
            self.fresh_lookup(self.translation_tag(address)),
        )
    }

    fn translation(&self, address: VirtualAddress, access: Access, found: Lookup) -> Translation {
        let entry = match found {
            Ok(Some(index)) => self.entries[usize::from(index)]
                .as_ref()
                .expect("a lookup hit names an installed entry"),
            Ok(None) => return Translation::Fault(TlbFault::Miss),
            Err(LookupError::MultipleMatches) => return Translation::MultipleMatches,
            Err(LookupError::NoncontiguousMask) => return Translation::UnsupportedPageMask,
        };
        let page_size = (entry.page_mask | 0x1fff).div_ceil(2);
        let virtual_word = address.0 as u32;
        let odd = usize::from(virtual_word & page_size != 0);
        let lo = entry.lo[odd];
        if lo & VALID == 0 {
            return Translation::Fault(TlbFault::Invalid);
        }
        if access == Access::Store && lo & DIRTY == 0 {
            return Translation::Fault(TlbFault::Modification);
        }
        let offset_mask = page_size - 1;
        let physical_base = ((lo >> 6) << 12) & !offset_mask;
        Translation::Mapped(TranslatedAddress {
            physical: PhysicalAddress(physical_base | (virtual_word & offset_mask)),
            // NEC Table 5-6: C=2 bypasses the cache.
            cached: (lo >> 3) & 7 != 2,
        })
    }

    pub(crate) fn hash_state(&self, hash: &mut Sha256) {
        hash.update(self.index.to_be_bytes());
        // The current instruction's write has advanced into pending_wired at
        // every externally observable boundary. An absent pending write is ff.
        hash.update([self.random, self.wired, self.pending_wired.unwrap_or(0xff)]);
        self.staging.hash(hash);
        for entry in self.entries {
            match entry {
                Some(entry) => {
                    hash.update([1]);
                    entry.hash(hash);
                }
                None => hash.update([0]),
            }
        }
    }
}

#[cfg(test)]
mod advance_tests {
    use super::Tlb;

    #[test]
    fn advance_by_matches_repeated_advance() {
        for wired in 0..64u8 {
            for random in 0..64u8 {
                for (pending, current) in [
                    (None, None),
                    (None, Some(wired ^ 5)),
                    (Some(wired ^ 9), None),
                    (Some(wired ^ 9), Some(wired ^ 5)),
                ] {
                    let start = Tlb {
                        random,
                        wired,
                        pending_wired: pending,
                        current_wired_write: current,
                        ..Tlb::default()
                    };
                    // Every length up to two full cycles, plus longer runs.
                    for ticks in (0..=129).chain([200, 1_003]) {
                        let mut stepped = start;
                        for _ in 0..ticks {
                            stepped.advance();
                        }
                        let mut jumped = start;
                        jumped.advance_by(ticks);
                        assert_eq!(
                            (jumped.random, jumped.wired, jumped.pending_wired),
                            (stepped.random, stepped.wired, stepped.pending_wired),
                            "wired {wired} random {random} {pending:?} {current:?} ticks {ticks}"
                        );
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod recent_lookup_tests {
    use super::{Tlb, TlbOperation, Translation};
    use crate::{Access, VirtualAddress};

    fn summary(translation: Translation) -> (u8, u32, bool) {
        match translation {
            Translation::Mapped(mapped) => (0, mapped.physical.0, mapped.cached),
            Translation::Fault(fault) => (1, fault as u32, false),
            Translation::MultipleMatches => (2, 0, false),
            Translation::UnsupportedPageMask => (3, 0, false),
        }
    }

    #[test]
    fn remembered_lookups_match_fresh_lookups_across_tlb_writes() {
        // A small xorshift drives EntryHi (VPN and ASID), EntryLo (G, V, D,
        // C), PageMask (including a noncontiguous mask), Index and indexed
        // or random writes, so tags hit, miss, alias and match twice.
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut tlb = Tlb::default();
        // One address per remembered slot, so results outlive a step and
        // a stale one would be returned after the next write.
        let addresses = [0x0024, 0x5008, 0x6ffc, 0xffff_ffff_c000_2004_u64].map(VirtualAddress);
        let mut kinds = [0usize; 4];
        for step in 0..20_000 {
            let value = next();
            let ok = match value % 8 {
                0 => tlb.write_word(10, (value >> 8) & 0x7000 | (value >> 32) & 3),
                1 | 2 => tlb.write_word(2 + (value % 2) as u32, (value >> 8) & 0x3f),
                3 => tlb.write_word(
                    5,
                    [0, 0x6000, 0x1_e000, 0x6_6000][(value >> 8) as usize % 4],
                ),
                4 => tlb.write_word(0, (value >> 8) & 3),
                5 => tlb.execute(TlbOperation::WriteIndexed),
                6 => tlb.execute(TlbOperation::WriteRandom) || true,
                _ => {
                    tlb.advance();
                    true
                }
            };
            assert!(ok, "step {step}");
            for &address in &addresses {
                for access in [Access::Fetch, Access::Load, Access::Store] {
                    let fresh = summary(tlb.translate_fresh(address, access));
                    // Read-only translation, before and after this tag
                    // is remembered here, agrees with the full search.
                    let before = summary(tlb.translate(address, access));
                    let remembered = summary(tlb.translate_cached(address, access));
                    let after = summary(tlb.translate(address, access));
                    assert_eq!(remembered, fresh, "step {step} {address:?} {access:?}");
                    assert_eq!(before, fresh, "step {step} {address:?} {access:?}");
                    assert_eq!(after, fresh, "step {step} {address:?} {access:?}");
                    kinds[usize::from(fresh.0)] += 1;
                }
            }
        }
        assert!(kinds.iter().all(|&count| count > 0), "{kinds:?}");
    }
}
