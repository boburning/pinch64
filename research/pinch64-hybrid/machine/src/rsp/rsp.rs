// SPDX-License-Identifier: GPL-3.0-or-later

impl Rsp {
    pub(crate) fn cartridge_entry(&self) -> Option<u16> {
        (!self.halted && !self.single_step).then_some(self.pc)
    }

    /// Use the scheduler's whole-word allowance. Single stepping and
    /// anything with a device side effect need the regular step.
    pub(crate) fn run_cartridge(
        &mut self,
        words: u64,
        code: Option<&pinch64_hybrid::rsp::Prepared>,
    ) -> pinch64_hybrid::rsp::Report {
        use pinch64_hybrid::rsp::{Burst, Report, Slot};

        if self.halted || self.single_step || words == 0 {
            return Report {
                retired: 0,
                region_words: 0,
            };
        }
        // No device can run within a burst. Only the seven read-only
        // observations are stable. The semaphore at index 7 is excluded.
        let cop0: [Option<u32>; 7] = std::array::from_fn(|i| {
            self.read_reg(PhysicalAddress(Self::SP_REGISTER_BASE + 4 * i as u32))
        });
        let vco = self.vector.read_control(0) as u16;
        let vcc = self.vector.read_control(1) as u16;
        let vce = self.vector.read_control(2) as u8;
        let (vectors, accumulator, divider) = self.vector.interpreter_banks();
        let (pending, output) = divider.interpreter_latches();
        let mut burst = Burst {
            memory: self.memory.interpreter_memory(),
            registers: &mut self.registers,
            vectors,
            accumulator,
            pc: self.pc,
            slot: self.resume_pc.map(|resume| Slot {
                resume,
                taken: self.taken_slot,
            }),
            vco,
            vcc,
            vce,
            pending_high: pending,
            output_high: output,
            cop0,
        };
        let limit = u32::try_from(words).unwrap_or(u32::MAX);
        let ran = match code {
            Some(code) => burst.run_prepared(limit, code),
            None => burst.run(limit).map(|retired| Report {
                retired,
                region_words: 0,
            }),
        }
        .expect("supported host, aligned RSP and r0 zero");
        self.pc = burst.pc;
        self.resume_pc = burst.slot.map(|s| s.resume);
        self.taken_slot = burst.slot.is_some_and(|s| s.taken);
        divider.set_interpreter_latches(burst.pending_high, burst.output_high);
        let (vco, vcc, vce) = (burst.vco, burst.vcc, burst.vce);
        self.vector.write_control(0, vco.into());
        self.vector.write_control(1, vcc.into());
        self.vector.write_control(2, vce.into());
        self.empty_pipeline();
        ran
    }
}
