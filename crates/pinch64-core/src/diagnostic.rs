// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{CpuObservation, GuestTime, Machine, PhysicalAddress, VirtualAddress};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TestLoadError {
    InvalidProgram,
    OutsideRam,
    InvalidEntry,
}

/// An externally supplied test RAM byte, applied before the instruction at `at`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TestWrite {
    pub at: GuestTime,
    pub address: PhysicalAddress,
    pub value: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TestWriteError {
    WrongTime,
    OutsideRam,
}

/// In-memory subset snapshot, valid for this core build's test environment.
#[derive(Clone)]
pub struct Snapshot {
    cpu: CpuObservation,
    ram: Box<[u8]>,
    devices: Option<crate::m1::Devices>,
}

impl Machine {
    /// Load big-endian words into the zeroed direct-test environment.
    /// The aligned, sign-extended KSEG1 entry must point into those words.
    pub fn load_test_program(
        load_at: PhysicalAddress,
        entry: VirtualAddress,
        program: &[u8],
    ) -> Result<Self, TestLoadError> {
        Self::load_words(Self::M0_RAM_BYTES, load_at, entry, program)
    }

    /// Direct-load the portable diagnostic with the N64 base 4 MiB RDRAM window.
    pub fn load_m1_program(
        load_at: PhysicalAddress,
        entry: VirtualAddress,
        program: &[u8],
    ) -> Result<Self, TestLoadError> {
        Self::load_words(Self::M1_RAM_BYTES, load_at, entry, program)
    }

    fn load_words(
        ram_bytes: usize,
        load_at: PhysicalAddress,
        entry: VirtualAddress,
        program: &[u8],
    ) -> Result<Self, TestLoadError> {
        if program.is_empty() || !program.len().is_multiple_of(4) || !load_at.0.is_multiple_of(4) {
            return Err(TestLoadError::InvalidProgram);
        }
        let range =
            Self::ram_range(ram_bytes, load_at, program.len()).ok_or(TestLoadError::OutsideRam)?;
        let entry_address = entry.kseg1_physical().ok_or(TestLoadError::InvalidEntry)?;
        let entry_offset =
            usize::try_from(entry_address.0).map_err(|_| TestLoadError::InvalidEntry)?;
        if !entry_offset.is_multiple_of(4) || !range.contains(&entry_offset) {
            return Err(TestLoadError::InvalidEntry);
        }
        let mut machine = Self::with_ram(entry, ram_bytes);
        machine.ram[range].copy_from_slice(program);
        Ok(machine)
    }

    /// Apply and return a byte input record with the actual guest time.
    pub fn record_test_write(
        &mut self,
        address: PhysicalAddress,
        value: u8,
    ) -> Result<TestWrite, TestWriteError> {
        let record = TestWrite {
            at: self.cpu.time,
            address,
            value,
        };
        self.replay_test_write(record)?;
        Ok(record)
    }

    /// Reapply a caller-recorded input at its original guest boundary.
    /// The caller preserves observation order for records at the same time.
    pub fn replay_test_write(&mut self, record: TestWrite) -> Result<(), TestWriteError> {
        if record.at != self.cpu.time {
            return Err(TestWriteError::WrongTime);
        }
        let range =
            Self::ram_range(self.ram.len(), record.address, 1).ok_or(TestWriteError::OutsideRam)?;
        self.ram[range.start] = record.value;
        Ok(())
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            cpu: self.cpu,
            ram: self.ram.clone(),
            devices: self.devices.clone(),
        }
    }

    pub fn restore(&mut self, snapshot: &Snapshot) {
        self.cpu = snapshot.cpu;
        self.ram.clone_from(&snapshot.ram);
        self.devices.clone_from(&snapshot.devices);
    }

    /// SHA-256 of the declared diagnostic canonical encoding in the architecture guide.
    pub fn state_digest(&self) -> [u8; 32] {
        let mut hash = Sha256::new();
        let tag = if self.ram.len() == Self::M0_RAM_BYTES {
            b"pinch64/m0-state/v1\0"
        } else {
            b"pinch64/m1-state/v2\0"
        };
        hash.update(tag);
        hash.update(self.cpu.pc.0.to_be_bytes());
        hash.update(self.cpu.time.retired().to_be_bytes());
        for value in self.cpu.registers() {
            hash.update(value.to_be_bytes());
        }
        match self.cpu.delay_slot {
            Some(slot) => {
                hash.update([1]);
                hash.update(slot.branch_pc.0.to_be_bytes());
                hash.update(slot.resume_pc.0.to_be_bytes());
            }
            None => hash.update([0]),
        }
        hash.update(self.ram.as_ref());
        if let Some(devices) = self.devices.as_ref() {
            let mut bytes = Vec::new();
            devices.encode(&mut bytes);
            hash.update(bytes);
        }
        hash.finalize().into()
    }
}
