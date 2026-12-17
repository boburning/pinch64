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

use crate::icache::LINE_BYTES;
use crate::{GuestTime, Machine, PhysicalAddress};
use std::collections::HashSet;

/// Entries kept in each list per drain. Later ones are only counted.
const LIMIT: usize = 1 << 20;

/// An instruction-cache line as filled, once per distinct contents.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CodeLine {
    /// Guest time of the first fill with these bytes.
    pub at: GuestTime,
    /// The line's first physical byte, aligned to 32 bytes.
    pub physical: PhysicalAddress,
    /// The line as filled, in RDRAM (big-endian) order.
    pub bytes: [u8; LINE_BYTES],
}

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

    /// Drain the record. Each drain starts afresh, so a line fetched again
    /// afterwards is reported again.
    pub fn take_code_record(&mut self) -> Option<CodeRecord> {
        let observer = self.code_observer.as_mut()?;
        observer.seen.clear();
        Some(std::mem::take(&mut observer.record))
    }
}
