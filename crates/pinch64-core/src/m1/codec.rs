// SPDX-License-Identifier: GPL-3.0-or-later

use super::Devices;
use crate::{CpuObservation, DelaySlot, GuestTime, Machine, VirtualAddress};

const TAG: &[u8] = b"pinch64/m1-state/v2\0";
const CPU_MAX_SIZE: usize = 8 + 8 + 32 * 8 + 1 + 16;

/// Why snapshot bytes were not restored. The machine is unchanged.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SnapshotError {
    /// The machine's profile or the snapshot's format tag does not match.
    Incompatible,
    /// The bytes carry this format's tag but do not decode to a valid state.
    InvalidState,
    /// Another version's fast engine took it, whose timing this one cannot
    /// continue.
    OtherTiming,
}

impl std::fmt::Display for SnapshotError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Incompatible => "the snapshot is not for this machine profile or format",
            Self::InvalidState => "the snapshot does not decode to a valid machine state",
            Self::OtherTiming => "the snapshot continues with another version's fast engine timing",
        })
    }
}

impl std::error::Error for SnapshotError {}

impl Machine {
    /// Upper bound for this fixed direct-load profile's versioned snapshot bytes.
    pub fn m1_snapshot_capacity(&self) -> Option<usize> {
        self.devices.as_ref()?;
        Some(TAG.len() + CPU_MAX_SIZE + Self::BASE_RDRAM_BYTES + Devices::MAX_ENCODED)
    }

    /// Capture only emulated state and diagnostic device observations.
    pub fn m1_snapshot_bytes(&self) -> Option<Vec<u8>> {
        let capacity = self.m1_snapshot_capacity()?;
        let devices = self.devices.as_ref()?;
        let mut bytes = Vec::with_capacity(capacity);
        bytes.extend_from_slice(TAG);
        encode_cpu(&self.cpu, &mut bytes);
        bytes.extend_from_slice(&self.ram);
        devices.encode(&mut bytes);
        devices.ai.encode_output(&mut bytes);
        Some(bytes)
    }

    /// Restore bytes for this direct-load profile. A failed decode preserves the machine.
    pub fn restore_m1_bytes(&mut self, snapshot: &[u8]) -> Result<(), SnapshotError> {
        let capacity = self
            .m1_snapshot_capacity()
            .ok_or(SnapshotError::Incompatible)?;
        let payload = snapshot
            .strip_prefix(TAG)
            .ok_or(SnapshotError::Incompatible)?;
        if snapshot.len() > capacity {
            return Err(SnapshotError::InvalidState);
        }
        let mut reader = Reader::new(payload);
        let cpu = decode_cpu(&mut reader).ok_or(SnapshotError::InvalidState)?;
        let ram = reader
            .take(Self::BASE_RDRAM_BYTES)
            .ok_or(SnapshotError::InvalidState)?;
        let devices = Devices::decode(&mut reader, cpu.time).ok_or(SnapshotError::InvalidState)?;
        if !reader.0.is_empty() {
            return Err(SnapshotError::InvalidState);
        }
        self.cpu = cpu;
        self.ram.copy_from_slice(ram);
        self.devices = Some(devices);
        Ok(())
    }
}

fn encode_cpu(cpu: &CpuObservation, bytes: &mut Vec<u8>) {
    bytes.extend(cpu.pc.0.to_be_bytes());
    bytes.extend(cpu.time.ticks().to_be_bytes());
    for register in cpu.registers() {
        bytes.extend(register.to_be_bytes());
    }
    bytes.push(u8::from(cpu.delay_slot.is_some()));
    if let Some(delay) = cpu.delay_slot {
        bytes.extend(delay.branch_pc.0.to_be_bytes());
        bytes.extend(delay.resume_pc.0.to_be_bytes());
    }
}

fn decode_cpu(reader: &mut Reader<'_>) -> Option<CpuObservation> {
    let pc = VirtualAddress(reader.u64()?);
    let time = GuestTime::from_ticks(reader.u64()?);
    let mut gpr = [0; 32];
    for register in &mut gpr {
        *register = reader.u64()?;
    }
    if gpr[0] != 0 {
        return None;
    }
    let delay_slot = if reader.flag()? {
        let branch_pc = VirtualAddress(reader.u64()?);
        let resume_pc = VirtualAddress(reader.u64()?);
        // M1 has no COP0, so it never runs a displaced nested slot.
        if branch_pc.0.wrapping_add(4) != pc.0 || time.ticks() == 0 {
            return None;
        }
        Some(DelaySlot {
            branch_pc,
            resume_pc,
        })
    } else {
        None
    };
    Some(CpuObservation {
        pc,
        time,
        delay_slot,
        gpr,
    })
}

pub(super) struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    pub(super) fn new(bytes: &'a [u8]) -> Self {
        Self(bytes)
    }

    pub(super) fn take(&mut self, size: usize) -> Option<&'a [u8]> {
        let (value, rest) = self.0.split_at_checked(size)?;
        self.0 = rest;
        Some(value)
    }

    pub(super) fn bytes<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    pub(super) fn byte(&mut self) -> Option<u8> {
        Some(self.bytes::<1>()?[0])
    }

    pub(super) fn flag(&mut self) -> Option<bool> {
        match self.byte()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    pub(super) fn u16(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.bytes()?))
    }

    pub(super) fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.bytes()?))
    }

    pub(super) fn u64(&mut self) -> Option<u64> {
        Some(u64::from_be_bytes(self.bytes()?))
    }
}
