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
        let mut bytes = [0; 4];
        if self.replay_read(physical, access, &mut bytes)? {
            return Ok(u32::from_be_bytes(bytes));
        }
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
        let mut bytes = [0; WIDTH];
        if self.replay_read(physical, Access::Load, &mut bytes)? {
            return Ok(bytes);
        }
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
        if self.replay_read(physical, Access::Load, bytes)? {
            return Ok(());
        }
        self.live_ram_bytes(address, mapped, bytes)?;
        self.bus_read(physical, bytes, Access::Load);
        Ok(())
    }

    fn read_part(
        &mut self,
        address: VirtualAddress,
        mapped: TranslatedAddress,
        bytes: &mut [u8],
    ) -> Result<(), ExecutionExit> {
        let physical = mapped.physical;
        if self.replay_read(physical, Access::Load, bytes)? {
            return Ok(());
        }
        self.live_part(address, mapped, bytes)?;
        self.bus_read(physical, bytes, Access::Load);
        Ok(())
    }

    // The presence of an operand can distinguish a remap from flat RAM
    // even for an address within the installed size.
    fn replay_read(
        &mut self,
        physical: PhysicalAddress,
        access: Access,
        bytes: &mut [u8],
    ) -> Result<bool, ExecutionExit> {
        if self.replay.is_none() {
            return Ok(false);
        }
        let external = self.outside_ram(physical, bytes.len());
        self.replay
            .as_mut()
            .unwrap()
            .read(self.cpu.pc.0, physical.0, access, bytes, external)
    }

    // MI Repeat drives the original source. Ordinary unaligned stores
    // first select their memory lanes, including on a remapped chip.
    fn bus_repeat(&self) -> bool {
        self.replay
            .as_ref()
            .map_or_else(|| self.mi_repeat_active(), |input| input.mi_repeat)
    }

    fn bus_scalar(
        &mut self,
        address: VirtualAddress,
        physical: PhysicalAddress,
        width: usize,
        value: u64,
    ) -> Result<bool, ExecutionExit> {
        if self.replay.is_some() || (self.bus_log.is_some() && self.fast.is_some()) {
            let repeat = self.bus_repeat() && !self.mi_upper_active() && !self.fast_cached(address);
            self.bus_store(
                physical,
                width,
                &value.to_be_bytes()[8 - width.max(4)..],
                repeat,
            )
        } else {
            Ok(false)
        }
    }

    fn bus_store(
        &mut self,
        physical: PhysicalAddress,
        width: usize,
        bytes: &[u8],
        repeat: bool,
    ) -> Result<bool, ExecutionExit> {
        if self.fast.is_none() || (self.bus_log.is_none() && self.replay.is_none()) {
            return Ok(false);
        }
        if !repeat
            && !self.outside_ram(physical, width)
            && !self
                .replay
                .as_ref()
                .is_some_and(|inputs| inputs.has_operand())
        {
            return Ok(false);
        }
        let event = BusEvent::Store {
            pc: self.cpu.pc.0,
            physical: physical.0,
            width: width as u8,
            bytes: bytes.to_vec(),
        };
        if let Some(inputs) = &mut self.replay {
            inputs.check(event)?;
            return Ok(true);
        }
        self.bus_log.as_mut().unwrap().stage(event);
        Ok(false)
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

    fn bus_move(&mut self, transfer: &Cop0Move, gpr: usize) -> Result<(), ExecutionExit> {
        if matches!(
            (transfer.write, transfer.register),
            (false, 1) | (_, 9 | 13) | (true, 11 | 12)
        ) && !(transfer.doubleword
            && self
                .cop0
                .as_ref()
                .is_some_and(Cop0::restrict_doubleword_operations))
        {
            self.bus_cop0(transfer.write.then(|| self.cpu.gpr[gpr]))?;
        }
        Ok(())
    }

    fn bus_cop0(&mut self, value: Option<u64>) -> Result<(), ExecutionExit> {
        if self.fast.is_none() || (self.bus_log.is_none() && self.replay.is_none()) {
            return Ok(());
        }
        let cop0 = self.cop0.as_ref().expect("cartridge COP0");
        let event = BusEvent::Cop0 {
            pc: self.cpu.pc.0,
            time: self.cpu.time.ticks(),
            lines: cop0.cause(self.rcp_interrupt_requested()) & crate::checkpoint::INPUT_LINES,
            random: cop0.tlb.read_word(1).expect("Random") as u8,
            value,
        };
        if let Some(inputs) = &mut self.replay {
            return inputs.check(event);
        }
        self.bus_log.as_mut().unwrap().stage(event);
        Ok(())
    }
}
