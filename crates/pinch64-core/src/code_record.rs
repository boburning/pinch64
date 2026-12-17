// SPDX-License-Identifier: GPL-3.0-or-later

//! An optional record of the code a machine fetched and the cartridge
//! transfers that may have supplied it, as input for program analysis.
//!
//! The resident and native paths run instruction-cache hits and leave each
//! miss to the stepped fill, so recording the miss fill and `CACHE Fill I`
//! covers newly fetched cached code whichever engine runs. Not reported:
//! uncached (KSEG1) fetches, lines already valid when recording starts or
//! that a restore brings back, and data made valid by `CACHE Index Store
//! Tag I` without a fill. A fill is fetched code, not proof that each word
//! in the line retired. A fill that an unfinished access rolls back stays
//! reported: those bytes were fetched, and the retry repeats them.
//!
//! The record observes only. It is not machine state: it is excluded from
//! the state digest and snapshots, and it never changes timing or effects.
//!
//! Store tracking adds, for each word of a recorded line, the CPU store that
//! last wrote it. Each word below the RDRAM size, keyed by CPU physical
//! address, keeps the PC of the last reference store to any of its bytes,
//! the bytes stored and which of them were written. Higher addresses and a
//! store and fetch through different chip aliases are not attributed. A
//! fetched word names that PC only if the CPU wrote all four bytes and the
//! word as fetched still equals them, so a DMA, RSP or RDP write that changed
//! it removes the attribution without a hook in each writer. A later write
//! of identical bytes cannot be told apart and keeps it. Restoring a snapshot
//! keeps the record but discards the store history used for future fills.
//! MI Repeat stores are not attributed.
//! While tracking, the machine runs every instruction on the stepped path,
//! whose stores all pass one funnel. The engines are equivalent, so this
//! changes recording speed only.

use crate::icache::LINE_BYTES;
use crate::{GuestTime, Machine, PhysicalAddress};
use std::collections::HashSet;

/// Entries kept in each list per drain. Later ones are only counted.
const LIMIT: usize = 1 << 20;

/// An instruction-cache line as filled, once per distinct contents and
/// store attribution.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CodeLine {
    /// Guest time of the first fill with these bytes.
    pub at: GuestTime,
    /// The line's first physical byte, aligned to 32 bytes.
    pub physical: PhysicalAddress,
    /// The line as filled, in RDRAM (big-endian) order.
    pub bytes: [u8; LINE_BYTES],
    /// With store tracking, the low 32 bits of the PC of the CPU store that
    /// wrote each word as fetched (see the module notes). Otherwise `None`.
    pub stores: [Option<u32>; WORDS],
}

const WORDS: usize = LINE_BYTES / 4;

/// A PI DMA request from the cartridge bus into RDRAM, as the CPU wrote
/// the registers. The source may be ROM, a save chip, an SC64 buffer or
/// open bus. The PI may align or shorten the actual transfer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CartridgeLoad {
    /// Guest time of the accepted `PI_WR_LEN` write.
    pub at: GuestTime,
    /// `PI_CART_ADDR`, a physical cartridge bus address.
    pub cartridge: u32,
    /// `PI_DRAM_ADDR`.
    pub dram: u32,
    /// The requested length in bytes, `PI_WR_LEN + 1`.
    pub length: u32,
}

/// Fetched code and cartridge loads, in the order they happened.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CodeRecord {
    /// Distinct filled lines since the last drain.
    pub lines: Vec<CodeLine>,
    /// Transfers started since the last drain.
    pub loads: Vec<CartridgeLoad>,
    /// Events not kept because a list was full: each repeated fill of an
    /// unkept line counts again.
    pub dropped: u64,
}

#[derive(Default)]
pub(crate) struct CodeObserver {
    record: CodeRecord,
    seen: HashSet<(u32, [u8; LINE_BYTES], [Option<u32>; WORDS])>,
    stores: Option<StoreShadow>,
}

/// The last CPU store to each word, indexed by CPU physical word address.
struct StoreShadow {
    pcs: Vec<u32>,
    values: Vec<u32>,
    lanes: Vec<u8>,
}

impl StoreShadow {
    fn new(bytes: usize) -> Self {
        let words = bytes / 4;
        Self {
            pcs: vec![0; words],
            values: vec![0; words],
            lanes: vec![0; words],
        }
    }

    fn stored(&mut self, pc: u32, physical: PhysicalAddress, bytes: &[u8]) {
        for (address, &byte) in (physical.0 as usize..).zip(bytes) {
            let word = address / 4;
            let Some(value) = self.values.get_mut(word) else {
                return;
            };
            let shift = 8 * (3 - address % 4);
            *value = *value & !(0xff << shift) | u32::from(byte) << shift;
            self.lanes[word] |= 1 << (address % 4);
            self.pcs[word] = pc;
        }
    }

    fn writers(&self, line: PhysicalAddress, bytes: &[u8; LINE_BYTES]) -> [Option<u32>; WORDS] {
        let first = line.0 as usize / 4;
        std::array::from_fn(|index| {
            let word = first + index;
            let fetched = u32::from_be_bytes(bytes[4 * index..][..4].try_into().unwrap());
            (self.lanes.get(word) == Some(&0xf) && self.values[word] == fetched)
                .then(|| self.pcs[word])
        })
    }
}

impl CodeObserver {
    /// Stores from a discarded continuation cannot explain a new fill.
    /// The lane mask gates both the PC and value until all bytes are new.
    pub(crate) fn rebase(&mut self, bytes: usize) {
        if let Some(shadow) = &mut self.stores {
            if shadow.lanes.len() == bytes / 4 {
                shadow.lanes.fill(0);
            } else {
                *shadow = StoreShadow::new(bytes);
            }
        }
    }

    pub(crate) fn filled(
        &mut self,
        at: GuestTime,
        physical: PhysicalAddress,
        bytes: [u8; LINE_BYTES],
    ) {
        let line = PhysicalAddress(physical.0 & !(LINE_BYTES as u32 - 1));
        let stores = self
            .stores
            .as_ref()
            .map_or([None; WORDS], |shadow| shadow.writers(line, &bytes));
        // The same bytes written by different stores are a new entry.
        if self.seen.contains(&(line.0, bytes, stores)) {
            return;
        }
        if self.record.lines.len() == LIMIT {
            self.record.dropped += 1;
            return;
        }
        self.seen.insert((line.0, bytes, stores));
        self.record.lines.push(CodeLine {
            at,
            physical: line,
            bytes,
            stores,
        });
    }

    pub(crate) fn tracks_stores(&self) -> bool {
        self.stores.is_some()
    }

    /// A CPU store of `bytes` at `physical`, executed at `pc`.
    pub(crate) fn stored(&mut self, pc: u64, physical: PhysicalAddress, bytes: &[u8]) {
        if let Some(shadow) = &mut self.stores {
            shadow.stored(pc as u32, physical, bytes);
        }
    }

    pub(crate) fn loaded(&mut self, load: CartridgeLoad) {
        if self.record.loads.len() == LIMIT {
            self.record.dropped += 1;
        } else {
            self.record.loads.push(load);
        }
    }
}

impl Machine {
    /// Begin recording fetched code and cartridge loads. Earlier activity
    /// is not reconstructed. The record stays with this machine instance,
    /// across a restore too, so entry times can step back after one.
    pub fn enable_code_record(&mut self) {
        self.code_observer.get_or_insert_with(Box::default);
    }

    /// Begin recording as [`Self::enable_code_record`] does, and also track
    /// CPU stores to name the store that wrote each fetched word. All four
    /// bytes must have been written since tracking began or since the last
    /// restore, whichever came later. Draining the record keeps this history.
    /// Execution stays on the stepped path from now on (see the module notes).
    pub fn enable_code_store_record(&mut self) {
        let bytes = self.ram.len();
        let observer = self.code_observer.get_or_insert_with(Box::default);
        observer
            .stores
            .get_or_insert_with(|| StoreShadow::new(bytes));
    }

    /// Drain the record. Each drain starts afresh, so a line fetched again
    /// afterwards is reported again.
    pub fn take_code_record(&mut self) -> Option<CodeRecord> {
        let observer = self.code_observer.as_mut()?;
        observer.seen.clear();
        Some(std::mem::take(&mut observer.record))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::VirtualAddress;

    #[test]
    fn store_tracking_follows_restored_ram_size_and_survives_a_drain() {
        let entry = VirtualAddress(0);
        let mut machine = Machine::new(entry);
        let small = machine.snapshot();
        let large = Machine::with_ram(entry, Machine::BASE_RDRAM_BYTES).snapshot();
        let address = PhysicalAddress(Machine::M0_RAM_BYTES as u32);
        machine.enable_code_store_record();
        for (snapshot, writer) in [(&large, Some(44)), (&small, None)] {
            machine.restore(snapshot);
            let observer = machine.code_observer.as_mut().unwrap();
            observer.stored(44, address, &[7; 4]);
            assert!(machine.take_code_record().unwrap().lines.is_empty());
            let observer = machine.code_observer.as_mut().unwrap();
            observer.filled(GuestTime::default(), address, [7; LINE_BYTES]);
            assert_eq!(
                machine.take_code_record().unwrap().lines[0].stores[0],
                writer
            );
        }
    }
}
