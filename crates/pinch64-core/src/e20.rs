//! E20 research hooks (#4): a parked-CPU RCP host experiment.
//!
//! Research branch only. Nothing here is part of the player, the snapshot
//! format or any ordinary machine contract.

use std::ops::Range;
use std::sync::Mutex;

use crate::{Machine, PhysicalAddress, VirtualAddress};

/// RDRAM byte ranges written by SP DMA and by published RDP output since the
/// last [`Machine::e20_take_written`]: the machine-to-runtime sync copies
/// exactly these (one research machine per process).
static WRITTEN: Mutex<Vec<Range<usize>>> = Mutex::new(Vec::new());

pub(crate) fn record_write(range: Range<usize>) {
    let mut written = WRITTEN.lock().unwrap();
    match written.last_mut() {
        Some(last) if last.end == range.start => last.end = range.end,
        _ => written.push(range),
    }
}

impl Machine {
    /// SP_STATUS as the CPU would read it, or `None` without an RSP.
    pub fn e20_sp_status(&self) -> Option<u16> {
        self.rsp.as_ref().map(crate::rsp::Rsp::e20_status)
    }

    /// A word of SP DMEM or IMEM at SP physical address `address`
    /// (0x0400_0000-0x0400_1FFF).
    pub fn e20_sp_word(&self, address: PhysicalAddress) -> Option<u32> {
        self.rsp.as_ref()?.e20_local_word(address)
    }

    /// Move the CPU to `pc` outside any delay slot with interrupts disabled
    /// (Status.IE clear), so a parked stub polls MI_INTR instead of taking
    /// exceptions.
    pub fn e20_park(&mut self, pc: VirtualAddress) {
        self.cpu.pc = pc;
        self.cpu.delay_slot = None;
        if let Some(cop0) = self.cop0.as_mut() {
            cop0.status &= !1;
        }
    }

    /// Store aligned words straight to RDRAM (uncached), as a DMA would.
    pub fn e20_store_words(&mut self, address: PhysicalAddress, words: &[u32]) -> bool {
        words.iter().enumerate().all(|(index, word)| {
            self.store_for_host(
                PhysicalAddress(address.0 + 4 * index as u32),
                &word.to_be_bytes(),
                false,
            )
            .is_ok()
        })
    }

    /// Installed RDRAM bytes as devices see them (no dirty cache lines).
    pub fn e20_rdram(&self) -> &[u8] {
        &self.ram
    }

    /// Write `bytes` to RDRAM at `offset` as a DMA from outside would, and
    /// record them for the renderer and hidden RDRAM (runtime-to-machine
    /// memory sync).
    pub fn e20_write_ram(&mut self, offset: usize, bytes: &[u8]) {
        let range = offset..offset + bytes.len();
        self.ram[range.clone()].copy_from_slice(bytes);
        crate::hidden_rdram::transfer(self.hidden_rdram.as_mut(), &self.ram, range);
    }

    /// Whether the cartridge AI has no buffer playing.
    pub fn e20_ai_idle(&self) -> bool {
        self.cartridge_ai
            .as_ref()
            .is_none_or(crate::m1::Ai::e20_idle)
    }

    /// MI_INTR as the CPU would read it now.
    pub fn e20_mi_intr(&self) -> u8 {
        self.e20_mi_sources()
    }

    /// Run the parked machine until tick `until` or the next VI field
    /// start, whichever comes first, the way the field runner observes
    /// field starts. Returns the report and whether a field started at its
    /// end (the host then presents that field). `stop_at` ends the run when
    /// the parked CPU reaches that PC.
    pub fn e20_run_until(
        &mut self,
        until: u64,
        stop_at: Option<VirtualAddress>,
    ) -> (crate::RunReport, bool) {
        let now = self.cpu.time.ticks();
        let at = match self.vi.as_ref() {
            Some(vi) if vi.interrupted_field_at(now) => now,
            Some(vi) => vi.next_line_tick().min(until),
            None => until,
        }
        .max(now);
        let report = self.run(crate::RunRequest {
            stop_at,
            instruction_budget: u64::MAX / 4,
            event_at: Some(crate::GuestTime::from_ticks(at)),
        });
        let field = self
            .vi
            .as_mut()
            .is_some_and(|vi| vi.e20_field_started(at, &report.exit));
        (report, field)
    }

    /// Take the RDRAM ranges written by SP DMA and published RDP output
    /// since the last call, in write order (ranges may overlap).
    pub fn e20_take_written(&mut self) -> Vec<Range<usize>> {
        std::mem::take(&mut *WRITTEN.lock().unwrap())
    }
}
