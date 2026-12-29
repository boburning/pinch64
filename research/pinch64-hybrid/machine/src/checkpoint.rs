// SPDX-License-Identifier: GPL-3.0-or-later

//! Guest state checked at a CPU replay boundary. Follow draft B's bus
//! projection, but keep absent values distinct from every guest bit pattern.

use crate::{CpuObservation, Machine, Position, cop0::Cop0};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
mod tests;

const PAGE: usize = 4096;
pub(crate) const INPUT_LINES: u32 = 0xfc00; // Cause.IP2..7, sampled from outside the CPU

/// A CPU observation and a SHA-256 hash of each installed 4 KiB RDRAM page.
/// Excludes the clock, sampled interrupt lines, devices and hidden RDRAM.
/// This neither restores a machine nor authenticates a recording.
#[derive(Eq, PartialEq)]
pub struct ReplayCheckpoint {
    position: Position,
    registers: BTreeMap<String, u64>,
    pages: Vec<[u8; 32]>,
}

/// One register difference. A missing value means, for example, no delay
/// slot, no pending watch or an entry that has never been installed.
#[derive(Debug, Eq, PartialEq)]
pub struct RegisterDifference {
    pub name: String,
    pub expected: Option<u64>,
    pub observed: Option<u64>,
}

/// All differences at this boundary. Register values and offsets can
/// contain private guest data and should stay with the local recording.
#[derive(Debug, Eq, PartialEq)]
pub struct ReplayMismatch {
    pub expected_position: Position,
    pub observed_position: Position,
    pub registers: Vec<RegisterDifference>,
    /// Byte offsets of changed or missing page starts in installed RDRAM,
    /// in ascending order. A chip can move or stop answering on the guest
    /// bus while retaining its place in backing memory.
    pub rdram_page_offsets: Vec<u32>,
}

impl Machine {
    pub(crate) fn checkpoint_cop0(&self) -> Cop0 {
        let mut cop0 = self.cop0.expect("cartridge COP0");
        if self.dp.as_ref().is_some_and(crate::dp::Dpc::cpu_tick_owed) {
            // The store has retired. Only the live machine still has to
            // finish its tick after drawing. Advance a private copy.
            cop0.tlb.advance();
        }
        cop0
    }
}

impl ReplayCheckpoint {
    pub(crate) fn capture(machine: &Machine, position: Position) -> Self {
        let registers = Self::values(
            machine.cpu,
            machine.hi_lo,
            machine.cop1,
            machine.cop2_latch,
            machine.checkpoint_cop0(),
        );
        let pages = machine
            .ram
            .chunks(PAGE)
            .map(|page| Sha256::digest(page).into())
            .collect();
        Self {
            position,
            registers,
            pages,
        }
    }

    // Start with the recorded image. Advance the expected page hashes
    // only from the log, including when a page changes back.
    pub(crate) fn advance(
        &mut self,
        at: Position,
        state: &crate::bus::CpuState,
        pages: Vec<(u32, [u8; 32])>,
    ) {
        self.position = at;
        self.registers = Self::values(
            state.cpu,
            state.hi_lo,
            state.cop1,
            state.cop2_latch,
            state.cop0,
        );
        for (offset, hash) in pages {
            self.pages[offset as usize / PAGE] = hash;
        }
    }

    fn values(
        cpu: CpuObservation,
        hi_lo: crate::machine::HiLo,
        cop1: crate::cop1::Cop1,
        cop2_latch: u64,
        cop0: Cop0,
    ) -> BTreeMap<String, u64> {
        let mut registers = BTreeMap::new();
        let mut add = |name: &str, value: u64| {
            assert!(registers.insert(name.to_owned(), value).is_none());
        };
        let CpuObservation {
            pc,
            time: _,
            delay_slot,
            gpr,
        } = cpu;
        add("pc", pc.0);
        if let Some(slot) = delay_slot {
            add("branch pc", slot.branch_pc.0);
            add("resume pc", slot.resume_pc.0);
        }
        add("hi", hi_lo.hi);
        add("lo", hi_lo.lo);
        add("fcsr", cop1.fcsr().into());
        add("cop2 latch", cop2_latch);
        for (index, value) in gpr.into_iter().enumerate() {
            add(&format!("r{index}"), value);
        }
        for (index, &value) in cop1.registers().iter().enumerate() {
            add(&format!("f{index}"), value);
        }
        cop0_values(cop0, &mut add);
        registers
    }

    pub fn position(&self) -> Position {
        self.position
    }

    /// Compare an expected boundary to the observation at replay.
    pub fn compare(&self, observed: &Self) -> Result<(), ReplayMismatch> {
        if self == observed {
            return Ok(());
        }
        let names: BTreeSet<_> = self
            .registers
            .keys()
            .chain(observed.registers.keys())
            .collect();
        let registers: Vec<_> = names
            .into_iter()
            .filter_map(|name| {
                let expected = self.registers.get(name).copied();
                let observed = observed.registers.get(name).copied();
                (expected != observed).then(|| RegisterDifference {
                    name: name.clone(),
                    expected,
                    observed,
                })
            })
            .collect();
        let rdram_page_offsets = (0..self.pages.len().max(observed.pages.len()))
            .filter(|&i| self.pages.get(i) != observed.pages.get(i))
            .map(|i| (i * PAGE) as u32)
            .collect();
        Err(ReplayMismatch {
            expected_position: self.position,
            observed_position: observed.position,
            registers,
            rdram_page_offsets,
        })
    }
}

fn cop0_values(cop0: Cop0, add: &mut impl FnMut(&str, u64)) {
    let Cop0 {
        bad_vaddr,
        status,
        cause,
        epc,
        error_epc,
        count_offset,
        count_origin,
        compare,
        config,
        ll_addr,
        ll_bit,
        tag_lo,
        watch_lo,
        watch_hi,
        watch_pending,
        parity_error,
        write_latch,
        tlb,
        context,
        xcontext,
    } = cop0;
    for (name, value) in [
        ("BadVAddr", bad_vaddr.0),
        ("Status", status.into()),
        ("Cause", (cause & !INPUT_LINES).into()),
        ("EPC", epc.0),
        ("ErrorEPC", error_epc.0),
        ("Count offset", count_offset.into()),
        ("Count origin", count_origin),
        ("Compare", compare.into()),
        ("Config", config.into()),
        ("LLAddr", ll_addr.into()),
        ("LLbit", ll_bit.into()),
        ("TagLo", tag_lo.into()),
        ("WatchLo", watch_lo.into()),
        ("WatchHi", watch_hi.into()),
        ("PErr", parity_error.into()),
        ("write latch", write_latch),
        ("Context", context),
        ("XContext", xcontext),
    ] {
        add(name, value);
    }
    if let Some(watch) = watch_pending {
        add("watch address", watch.address.0);
        add("watch store", watch.store.into());
    }
    tlb.checkpoint_values(add);
}
