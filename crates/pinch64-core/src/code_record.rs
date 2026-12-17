// SPDX-License-Identifier: GPL-3.0-or-later

//! An optional record of the code a machine fetched and the cartridge
//! transfers that may have supplied it, as input for program analysis.
//!
//! Every engine executes cached code only from filled instruction lines:
//! the resident and native paths run hits and leave each miss to the
//! stepped fill. Recording fills therefore covers fetched cached code
//! whichever engine runs. Uncached (KSEG1) fetches are not recorded. A
//! fill is fetched code, not proof that each word in the line retired.
//!
//! The record observes only. It is not machine state: it is excluded from
//! the state digest and snapshots, and it never changes timing or effects.

use crate::{GuestTime, Machine, PhysicalAddress};
use std::collections::HashSet;

const LINE_BYTES: usize = 32;
/// Entries kept in each list before further ones are only counted.
const LIMIT: usize = 1 << 20;

/// An instruction-cache line as filled, once per distinct contents.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CodeLine {
    /// Guest time of the first fill with these bytes.
    pub at: GuestTime,
    pub physical: PhysicalAddress,
    pub bytes: [u8; LINE_BYTES],
}

/// A PI DMA request from the cartridge bus into RDRAM, as the CPU wrote
/// the registers. The PI may align or shorten the actual transfer.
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
    pub lines: Vec<CodeLine>,
    pub loads: Vec<CartridgeLoad>,
    /// Entries not kept because a list reached its limit.
    pub dropped: u64,
}

#[derive(Default)]
pub(crate) struct CodeObserver {
    record: CodeRecord,
    seen: HashSet<(u32, [u8; LINE_BYTES])>,
}

impl CodeObserver {
    pub(crate) fn filled(
        &mut self,
        at: GuestTime,
        physical: PhysicalAddress,
        bytes: [u8; LINE_BYTES],
    ) {
        let line = PhysicalAddress(physical.0 & !(LINE_BYTES as u32 - 1));
        if self.seen.contains(&(line.0, bytes)) {
            return;
        }
        if self.record.lines.len() == LIMIT {
            self.record.dropped += 1;
            return;
        }
        self.seen.insert((line.0, bytes));
        self.record.lines.push(CodeLine {
            at,
            physical: line,
            bytes,
        });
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

    /// Drain the record. Lines already reported are not reported again.
    pub fn take_code_record(&mut self) -> Option<CodeRecord> {
        Some(std::mem::take(&mut self.code_observer.as_mut()?.record))
    }
}
