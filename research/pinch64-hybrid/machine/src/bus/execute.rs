// SPDX-License-Identifier: GPL-3.0-or-later

// Included in the private fast::cartridge module. Use its actual page
// permissions, C interpreter, reference steps and exception delivery.
// Never run the scheduler. Only the recorded inputs advance devices' effects.
use crate::{ReplayCounts, ReplayFailure};

impl Machine {
    pub(crate) fn replay_start(
        at: Position,
        state: crate::bus::CpuState,
        ram: Vec<u8>,
        code: Option<Arc<CpuFunctions>>,
    ) -> Result<Self, ReplayFailure> {
        let mut stall = state.stall;
        if stall.invalidated_fetch
            || stall.dmem_read.is_some()
            || stall.count_writeback.is_some_and(|r| r >= 32)
        {
            return Err(ReplayFailure::Invalid("invalid fast CPU start"));
        }
        // No clocks to pay. Preserve the interlocks that can affect values.
        stall.pending = 0;
        let mut m = Self::with_ram(state.cpu.pc, 0);
        m.cpu = state.cpu;
        m.hi_lo = state.hi_lo;
        m.cop0 = Some(state.cop0);
        m.cop1 = state.cop1;
        m.cop2_latch = state.cop2_latch;
        m.cpu_stall = Some(stall);
        m.hidden_rdram = Some(crate::hidden_rdram::HiddenRdram::new(
            vec![0; ram.len() / 2].into_boxed_slice(),
        ));
        m.ram = ram.into_boxed_slice();
        m.engine = Engine::Fast;
        m.fast = Some(Box::new(super::FastState::new(GuestTime::default())));
        m.fast_state().position = at;
        m.replay = Some(Box::default());
        CartridgeCpu::attach(&mut m, false, code);
        Ok(m)
    }

    pub(crate) fn replay_sample(&mut self, interrupt: bool) -> Result<(), ReplayFailure> {
        match (interrupt, self.sample_fast_events()) {
            (true, Some(ExecutionExit::InterruptDelivered))
            | (false, Some(ExecutionExit::WatchpointDelivered { .. })) => Ok(()),
            _ => Err(ReplayFailure::Invalid(
                "CPU did not deliver the recorded exception",
            )),
        }
    }

    fn replay_ready(&self) -> Result<(), ReplayFailure> {
        if self.cop0.as_ref().unwrap().tlb_shut_down() {
            return Err(ReplayFailure::Stopped(ExecutionExit::TlbShutdown));
        }
        if self.cpu.time.checked_next().is_none() {
            return Err(ReplayFailure::Stopped(ExecutionExit::RetirementExhausted));
        }
        Ok(())
    }

    fn replay_compiled(&self) -> u64 {
        self.fast_map
            .as_ref()
            .and_then(|map| map.research.as_ref())
            .expect("replay CPU")
            .share
            .compiled
    }

    pub(crate) fn replay_toward(
        &mut self,
        remaining: u64,
        counts: &mut ReplayCounts,
    ) -> Result<(), ReplayFailure> {
        let inputs = self.replay.as_ref().unwrap();
        if remaining != 0 && !inputs.mi_repeat && !inputs.mi_upper {
            self.replay_ready()?;
            // A burst can also retire a delay slot. Leave one in reserve,
            // switching to the C single-instruction path at budget one.
            let budget = remaining.saturating_sub(1).clamp(1, 1 << 20);
            let before = self.fast_state().position;
            let compiled = self.replay_compiled();
            let end = self.cpu.time.ticks().saturating_add(budget);
            self.fast_state().slice_end = end;
            let request = RunRequest {
                instruction_budget: budget,
                stop_at: None,
                event_at: Some(GuestTime::from_ticks(end)),
            };
            // A write to Status that let an interrupt in is an event of its own,
            // so every other one runs here. Lines from an earlier event may
            // have fallen since and must not hold it back.
            self.cop0.as_mut().unwrap().cause &= !crate::checkpoint::INPUT_LINES;
            let progress = self.burst_fast(&request, 0);
            let retired = self.fast_state().position.retired - before.retired;
            if retired != 0 {
                // The log can start at a nonzero position or rewind. Sum
                // actual burst work, never the position of the last stop.
                let generated = self.replay_compiled() - compiled;
                counts.compiled += generated;
                counts.interpreted += retired - generated;
                return Ok(());
            }
            if matches!(progress, super::Progress::Used(_)) {
                return Err(ReplayFailure::Invalid("idle before recorded position"));
            }
        }
        self.replay_step(None, None, counts)
    }

    pub(crate) fn replay_step(
        &mut self,
        fetch: Option<crate::BusEvent>,
        operand: Option<crate::BusEvent>,
        counts: &mut ReplayCounts,
    ) -> Result<(), ReplayFailure> {
        use crate::BusEvent;
        self.replay_ready()?;
        let pc = self.cpu.pc.0;
        let before = self.fast_state().position;
        let inputs = self.replay.as_mut().unwrap();
        inputs.fetch = fetch;
        inputs.operand = operand;
        let result = step(self);
        let cop0 = self.cop0.as_mut().unwrap();
        let inputs = self.replay.as_mut().unwrap();
        // These two genuine COP0 transitions leave the operation unretired.
        // The watch hook stopped just before the uncommitted transfer.
        let stopped = match result {
            Err(ExecutionExit::TlbShutdown) if cop0.tlb_shut_down() => {
                Some(BusEvent::TlbShutdown { pc })
            }
            Err(ExecutionExit::RejectedAssumption) if inputs.latching() => {
                cop0.watch_pending.map(|w| BusEvent::WatchLatched {
                    pc,
                    address: w.address.0,
                    store: w.store,
                })
            }
            _ => None,
        };
        if let Some(event) = stopped {
            inputs.compare(event)?;
            return inputs.finish();
        }
        inputs.finish()?;
        if let Err(ExecutionExit::AddressError { address, access }) = result {
            // Normally delivered by the live scheduler after step returns.
            cop0.enter_address_error(&self.cpu, address, access);
            self.cpu.pc = cop0.general_vector();
            self.flush_cpu_pipeline();
        }
        // The store has already written RAM. Its timing queue assumes
        // the live scheduler pays each interlock before the next issue.
        // Drop that reservation along with the wait, keeping value
        // interlocks such as Count writeback and delayed interrupts.
        self.store_buffer = Default::default();
        self.cpu_stall.as_mut().unwrap().pending = 0;
        let after = self.fast_state().position;
        if after.faults != before.faults {
            counts.faults += 1;
        } else if after.retired != before.retired {
            counts.stepped += 1;
        } else {
            return Err(match result {
                Err(exit) => ReplayFailure::Stopped(exit),
                Ok(_) => ReplayFailure::Invalid("reference step made no progress"),
            });
        }
        Ok(())
    }
}
