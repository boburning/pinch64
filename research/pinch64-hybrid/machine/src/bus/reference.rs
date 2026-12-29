// SPDX-License-Identifier: GPL-3.0-or-later

// Included inside the research copy of reference.rs. Use the value the
// CPU actually received. A second read can change the guest (semaphore).
use crate::BusEvent;

impl Machine {
    fn outside_ram(&self, physical: PhysicalAddress, width: usize) -> bool {
        // A byte-array replay cannot infer chip selection or current.
        // Keep even fetches explicit while decoding is non-identity.
        !self.rdram_map().is_identity(self.ram.len()) || self.rdram_range(physical, width).is_none()
    }

    fn bus_read(&mut self, physical: PhysicalAddress, bytes: &[u8], access: Access) {
        if self.bus_log.is_none() || self.fast.is_none() || !self.outside_ram(physical, bytes.len())
        {
            return;
        }
        let pc = self.cpu.pc.0;
        let physical = physical.0;
        let event = if access == Access::Fetch {
            BusEvent::Fetch {
                pc,
                physical,
                word: u32::from_be_bytes(bytes.try_into().expect("instruction")),
            }
        } else {
            BusEvent::Load {
                pc,
                physical,
                bytes: bytes.to_vec(),
            }
        };
        self.bus_log.as_mut().unwrap().stage(event);
    }

    fn read_uncached_word(
        &mut self,
        address: VirtualAddress,
        physical: PhysicalAddress,
        access: Access,
    ) -> Result<u32, ExecutionExit> {
        let word = self.live_uncached_word(address, physical, access)?;
        self.bus_read(physical, &word.to_be_bytes(), access);
        Ok(word)
    }

    fn read_data<const WIDTH: usize>(
        &mut self,
        address: VirtualAddress,
        mapped: TranslatedAddress,
    ) -> Result<[u8; WIDTH], ExecutionExit> {
        let physical = mapped.physical;
        let bytes = self.live_data(address, mapped)?;
        self.bus_read(physical, &bytes, Access::Load);
        Ok(bytes)
    }

    fn read_ram_bytes(
        &mut self,
        address: VirtualAddress,
        mapped: TranslatedAddress,
        bytes: &mut [u8],
    ) -> Result<(), ExecutionExit> {
        let physical = mapped.physical;
        self.live_ram_bytes(address, mapped, bytes)?;
        self.bus_read(physical, bytes, Access::Load);
        Ok(())
    }

    fn bus_scalar(
        &mut self,
        address: VirtualAddress,
        physical: PhysicalAddress,
        width: usize,
        value: u64,
    ) {
        if self.bus_log.is_some() && self.fast.is_some() {
            let repeat =
                self.mi_repeat_active() && !self.mi_upper_active() && !self.fast_cached(address);
            self.bus_store(
                physical,
                width,
                &value.to_be_bytes()[8 - width.max(4)..],
                repeat,
            );
        }
    }

    fn bus_store(&mut self, physical: PhysicalAddress, width: usize, bytes: &[u8], repeat: bool) {
        if self.bus_log.is_none() || self.fast.is_none() {
            return;
        }
        if repeat || self.outside_ram(physical, width) {
            self.bus_log.as_mut().unwrap().stage(BusEvent::Store {
                pc: self.cpu.pc.0,
                physical: physical.0,
                width: width as u8,
                bytes: bytes.to_vec(),
            });
        }
    }

    // An ordinary CPU store at identity mapping is reproducible. Skip
    // just its hidden-bit notification. Keep earlier DMA writes queued
    // and keep all backing writes when the chip mapping is non-identity.
    fn bus_finish_store(&mut self, range: Range<usize>) {
        if self.bus_log.is_none()
            || self.fast.is_none()
            || !self.rdram_map().is_identity(self.ram.len())
        {
            return self.finish_uncached_store(range);
        }
        let pending = self
            .hidden_rdram
            .as_mut()
            .expect("cartridge")
            .bus_writes
            .take();
        self.finish_uncached_store(range);
        self.hidden_rdram.as_mut().unwrap().bus_writes = pending;
    }

    fn bus_move(&mut self, transfer: &Cop0Move, gpr: usize) {
        if matches!(
            (transfer.write, transfer.register),
            (false, 1) | (_, 9 | 13) | (true, 11 | 12)
        ) && !(transfer.doubleword
            && self
                .cop0
                .as_ref()
                .is_some_and(Cop0::restrict_doubleword_operations))
        {
            self.bus_cop0(transfer.write.then(|| self.cpu.gpr[gpr]));
        }
    }

    fn bus_cop0(&mut self, value: Option<u64>) {
        if self.bus_log.is_none() || self.fast.is_none() {
            return;
        }
        let cop0 = self.cop0.as_ref().expect("cartridge COP0");
        let event = BusEvent::Cop0 {
            pc: self.cpu.pc.0,
            time: self.cpu.time.ticks(),
            lines: cop0.cause(self.rcp_interrupt_requested()) & crate::checkpoint::INPUT_LINES,
            random: cop0.tlb.read_word(1).expect("Random") as u8,
            value,
        };
        self.bus_log.as_mut().unwrap().stage(event);
    }
}
