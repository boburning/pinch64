// SPDX-License-Identifier: GPL-3.0-or-later

/// A VR4300 virtual address in the CPU's 64-bit register representation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VirtualAddress(pub u64);

impl VirtualAddress {
    /// Translate a sign-extended 32-bit KSEG1 address in kernel mode.
    pub fn kseg1_physical(self) -> Option<PhysicalAddress> {
        const KSEG1_START: u64 = 0xffff_ffff_a000_0000;
        const KSEG1_END: u64 = 0xffff_ffff_bfff_ffff;
        if !(KSEG1_START..=KSEG1_END).contains(&self.0) {
            return None;
        }
        u32::try_from(self.0 - KSEG1_START)
            .ok()
            .map(PhysicalAddress)
    }
}

/// A guest bus address. Host indexing requires a checked range conversion.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhysicalAddress(pub u32);

/// The M0 guest-time coordinate, measured in retired instructions since reset.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub struct GuestTime(u64);

impl GuestTime {
    pub const fn from_retired(retired: u64) -> Self {
        Self(retired)
    }

    pub const fn retired(self) -> u64 {
        self.0
    }

    /// Returns `None` when the diagnostic counter cannot represent another retirement.
    pub fn checked_next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }
}

/// State retained between a branch and the retirement of its delay-slot instruction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DelaySlot {
    pub branch_pc: VirtualAddress,
    pub resume_pc: VirtualAddress,
}

/// Explicit CPU fields at an instruction boundary. `pc` is the next instruction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CpuObservation {
    pub pc: VirtualAddress,
    pub time: GuestTime,
    pub delay_slot: Option<DelaySlot>,
    pub(crate) gpr: [u64; 32],
}

impl CpuObservation {
    pub fn register(&self, index: u8) -> Option<u64> {
        self.gpr.get(usize::from(index)).copied()
    }

    /// Registers in architectural index order.
    pub fn registers(&self) -> &[u64; 32] {
        &self.gpr
    }
}

/// Instance-owned guest state for the M0 direct-load diagnostic environment.
pub struct Machine {
    pub(crate) cpu: CpuObservation,
    pub(crate) ram: [u8; Self::TEST_RAM_BYTES],
}

impl Machine {
    pub(crate) const TEST_RAM_BYTES: usize = 0x4000;

    /// Create the direct-test reset state at the supplied entry PC.
    pub fn new(entry: VirtualAddress) -> Self {
        Self {
            cpu: CpuObservation {
                pc: entry,
                time: GuestTime::default(),
                delay_slot: None,
                gpr: [0; 32],
            },
            ram: [0; Self::TEST_RAM_BYTES],
        }
    }

    pub fn observe_cpu(&self) -> CpuObservation {
        self.cpu
    }

    /// Inspect bytes in the implemented physical RAM window without a CPU access.
    pub fn observe_bytes(&self, address: PhysicalAddress, length: usize) -> Option<&[u8]> {
        self.ram.get(Self::ram_range(address, length)?)
    }

    /// Inspect an aligned big-endian physical word without advancing guest time.
    pub fn observe_word(&self, address: PhysicalAddress) -> Option<u32> {
        if !address.0.is_multiple_of(4) {
            return None;
        }
        let bytes = self.observe_bytes(address, 4)?;
        Some(u32::from_be_bytes(bytes.try_into().ok()?))
    }

    pub(crate) fn ram_range(
        address: PhysicalAddress,
        length: usize,
    ) -> Option<std::ops::Range<usize>> {
        let start = usize::try_from(address.0).ok()?;
        let end = start.checked_add(length)?;
        (end <= Self::TEST_RAM_BYTES).then_some(start..end)
    }
}
