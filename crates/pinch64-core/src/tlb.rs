// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{Access, PhysicalAddress, TlbFault, VirtualAddress};
use sha2::{Digest, Sha256};

// NEC VR4300 §5.3–5.4 and nemu64-test's CP0 masking cases.
const ENTRY_HI_VPN: u64 = 0xc000_00ff_ffff_e000;
const ASID: u64 = 0xff;
const STAGED_ENTRY_LO: u32 = 0x3fff_ffff;
const INSTALLED_ENTRY_LO: u32 = 0x03ff_ffff;
const PAGE_MASK: u32 = 0x01ff_e000;
const INDEX: u32 = 0x8000_003f;
const GLOBAL: u32 = 1;
const VALID: u32 = 2;
const DIRTY: u32 = 4;

pub(crate) enum Translation {
    Mapped(PhysicalAddress),
    Fault(TlbFault),
    Uncovered,
}

#[derive(Clone, Copy, Default)]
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

    fn hash(self, hash: &mut Sha256) {
        hash.update(self.hi.to_be_bytes());
        hash.update(self.lo[0].to_be_bytes());
        hash.update(self.lo[1].to_be_bytes());
        hash.update(self.page_mask.to_be_bytes());
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Tlb {
    index: u32,
    staging: Entry,
    // Hardware reset entry contents are undefined. Track entries installed by
    // the guest in the direct profile without assigning artificial VPNs.
    entries: [Option<Entry>; 32],
}

impl Tlb {
    pub(crate) fn entry_hi(&self) -> u64 {
        self.staging.hi
    }

    pub(crate) fn record_fault_address(&mut self, address: VirtualAddress) {
        self.staging.hi = (address.0 & ENTRY_HI_VPN) | (self.staging.hi & ASID);
    }

    pub(crate) fn read_word(&self, register: u32) -> Option<u32> {
        match register {
            0 => Some(self.index),
            2 => Some(self.staging.lo[0]),
            3 => Some(self.staging.lo[1]),
            5 => Some(self.staging.page_mask),
            10 => Some(self.staging.hi as u32),
            _ => None,
        }
    }

    pub(crate) fn write_word(&mut self, register: u32, source: u64) -> bool {
        let word = source as u32;
        match register {
            0 => self.index = word & INDEX,
            2 => self.staging.lo[0] = word & STAGED_ENTRY_LO,
            3 => self.staging.lo[1] = word & STAGED_ENTRY_LO,
            5 => self.staging.page_mask = word & PAGE_MASK,
            // EntryHi takes the register's region and VPN bits even on MTC0.
            10 => self.staging.hi = source & (ENTRY_HI_VPN | ASID),
            _ => return false,
        }
        true
    }

    pub(crate) fn execute(&mut self, instruction: u32) -> bool {
        let index = (self.index & 31) as usize;
        match instruction {
            0x4200_0001 => {
                let Some(entry) = self.entries[index] else {
                    return false;
                };
                self.staging = entry;
            }
            0x4200_0002 => {
                let mut entry = self.staging;
                if !matches!(
                    entry.page_mask,
                    0 | 0x6000 | 0x1_e000 | 0x7_e000 | 0x1f_e000 | 0x7f_e000 | 0x1ff_e000
                ) {
                    return false;
                }
                entry.hi &= !u64::from(entry.page_mask);
                let global = entry.lo[0] & entry.lo[1] & GLOBAL;
                for lo in &mut entry.lo {
                    *lo = (*lo & INSTALLED_ENTRY_LO & !GLOBAL) | global;
                }
                self.entries[index] = Some(entry);
            }
            0x4200_0008 => {
                let Ok(found) = self.lookup(self.staging.hi) else {
                    return false;
                };
                self.index = found.map_or(0x8000_0000, |(index, _)| index as u32);
            }
            _ => return false,
        }
        true
    }

    fn lookup(&self, hi: u64) -> Result<Option<(usize, &Entry)>, ()> {
        let mut matches = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                let entry = entry.as_ref()?;
                entry.matches(hi).then_some((index, entry))
            });
        let first = matches.next();
        if matches.next().is_some() {
            return Err(()); // Multiple-match shutdown is outside the direct profile.
        }
        Ok(first)
    }

    pub(crate) fn translate(&self, address: VirtualAddress, access: Access) -> Translation {
        if address.0 != address.0 as i32 as i64 as u64 {
            return Translation::Uncovered;
        }
        let tag = (address.0 & ENTRY_HI_VPN) | (self.staging.hi & ASID);
        let entry = match self.lookup(tag) {
            Ok(Some((_, entry))) => entry,
            Ok(None) => return Translation::Fault(TlbFault::Miss),
            Err(()) => return Translation::Uncovered,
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
        if (lo >> 3) & 7 != 2 {
            return Translation::Uncovered;
        }
        let offset_mask = page_size - 1;
        let physical_base = ((lo >> 6) << 12) & !offset_mask;
        Translation::Mapped(PhysicalAddress(
            physical_base | (virtual_word & offset_mask),
        ))
    }

    pub(crate) fn hash_state(&self, hash: &mut Sha256) {
        hash.update(self.index.to_be_bytes());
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
