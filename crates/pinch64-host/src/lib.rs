// SPDX-License-Identifier: GPL-3.0-or-later

//! Host-side support shared by the Pinch64 adapters.
//!
//! The guest machine, its time and its state belong to `pinch64-core`. This crate
//! holds the small amount of adapter logic that the desktop and libretro adapters
//! would otherwise duplicate: the M1 direct-load session (load, reset, one guest
//! field per request, halting) and the RGBA5551 → XRGB8888 host conversion. It
//! has no host-platform dependencies. Pacing, presentation, audio buffering,
//! input devices and persistence stay with each adapter.

#![forbid(unsafe_code)]

use pinch64_core::{
    AudioBatch, ControllerState, ExecutionExit, Machine, PhysicalAddress, RunReport, TestLoadError,
    VideoError, VideoFrame, VirtualAddress,
};

/// The M1 direct-test-load convention used by `cases/m1-input-video-audio`: the
/// program is copied to this RDRAM address and entered through KSEG1. This is a
/// diagnostic loader, not cartridge boot.
pub const LOAD_AT: PhysicalAddress = PhysicalAddress(0x0000_1000);
/// Entry PC for [`LOAD_AT`].
pub const ENTRY: VirtualAddress = VirtualAddress(0xFFFF_FFFF_A000_1000);

/// Retirement limit for one `retro_run`. The core stops at the next field
/// boundary well before this; the limit only bounds a request whose boundary
/// never arrives, which is then reported instead of looping forever.
pub const FIELD_BUDGET: u64 = 8_000_000;

/// Nominal field rate reported to the frontend as `fps`.
///
/// PENDING CORE API: this restates the candidate core's NTSC field period
/// (48,681,818 Hz / (3,094 × 263) video clocks). It must come from the core
/// before merge so the adapter holds no second copy of guest timing.
pub const FIELD_RATE: f64 = 48_681_818.0 / (3_094.0 * 263.0);

/// How the most recent field request ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FieldOutcome {
    /// The guest reached the next field boundary.
    Field,
    /// The guest stopped for another reason; the session stays halted until reset or restore.
    Halted(ExecutionExit),
}

/// One loaded diagnostic program and its instance-owned machine.
pub struct Session {
    program: Vec<u8>,
    machine: Machine,
    halted: Option<ExecutionExit>,
    snapshot_capacity: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LoadError {
    Load(TestLoadError),
    /// The loaded profile does not offer M1 snapshots.
    NoSnapshotProfile,
}

impl Session {
    pub fn load(program: &[u8]) -> Result<Self, LoadError> {
        let machine = Machine::load_m1_program(LOAD_AT, ENTRY, program).map_err(LoadError::Load)?;
        let snapshot_capacity = machine
            .m1_snapshot_capacity()
            .ok_or(LoadError::NoSnapshotProfile)?;
        Ok(Self {
            program: program.to_vec(),
            machine,
            halted: None,
            snapshot_capacity,
        })
    }

    /// Direct-load the same program into a fresh machine. The diagnostic has no
    /// cartridge boot, so this is its reset.
    pub fn reset(&mut self) {
        // The program loaded once, so loading it again into a fresh machine cannot fail.
        self.machine = Machine::load_m1_program(LOAD_AT, ENTRY, &self.program)
            .expect("a program that loaded once loads again");
        self.halted = None;
    }

    /// Hold `input` on controller port 1 and run to the next guest field boundary.
    pub fn run_field(&mut self, input: ControllerState) -> FieldOutcome {
        if let Some(exit) = self.halted {
            return FieldOutcome::Halted(exit);
        }
        self.machine.set_controller(input);
        let report = self
            .machine
            .run_to_field(FIELD_BUDGET)
            .expect("an M1 session always has diagnostic devices");
        self.outcome(report)
    }

    fn outcome(&mut self, report: RunReport) -> FieldOutcome {
        match report.exit {
            ExecutionExit::EventDue { .. } => FieldOutcome::Field,
            exit => {
                self.halted = Some(exit);
                FieldOutcome::Halted(exit)
            }
        }
    }

    pub fn video(&self) -> Result<Option<&VideoFrame>, VideoError> {
        self.machine.video_frame()
    }

    pub fn take_audio(&mut self) -> Option<AudioBatch> {
        self.machine.take_audio()
    }

    pub fn machine(&self) -> &Machine {
        &self.machine
    }

    /// Upper bound of [`Self::snapshot`]'s length, fixed for the loaded profile.
    pub fn snapshot_capacity(&self) -> usize {
        self.snapshot_capacity
    }

    /// The core's versioned snapshot bytes for the current state.
    pub fn snapshot(&self) -> Vec<u8> {
        self.machine
            .m1_snapshot_bytes()
            .expect("an M1 session always has diagnostic devices")
    }

    /// Restore core snapshot bytes. A rejected snapshot leaves the session unchanged;
    /// an accepted one clears a halt.
    pub fn restore(&mut self, snapshot: &[u8]) -> Result<(), pinch64_core::SnapshotError> {
        self.machine.restore_m1_bytes(snapshot)?;
        self.halted = None;
        Ok(())
    }
}

/// Expand big-endian RGBA5551 pixels to XRGB8888 by bit replication. Alpha is
/// dropped: libretro's XRGB8888 has no alpha channel.
pub fn to_xrgb8888(frame: &VideoFrame, out: &mut Vec<u32>) {
    out.clear();
    out.extend(frame.rgba5551_be.as_chunks::<2>().0.iter().map(|pixel| {
        let value = u16::from_be_bytes(*pixel);
        let expand = |shift: u16| {
            let channel = u32::from((value >> shift) & 0x1f);
            (channel << 3) | (channel >> 2)
        };
        (expand(11) << 16) | (expand(6) << 8) | expand(1)
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(pixels: &[u16]) -> VideoFrame {
        VideoFrame {
            width: pixels.len() as u16,
            height: 1,
            rgba5551_be: pixels.iter().flat_map(|p| p.to_be_bytes()).collect(),
        }
    }

    #[test]
    fn pixels_expand_by_bit_replication() {
        // Expected values from cases/m1-input-video-audio/README.md.
        let mut out = Vec::new();
        to_xrgb8888(
            &frame(&[0x8801, 0x4021, 0xF801, 0x07C1, 0x003F, 0x0000, 0xFFFF]),
            &mut out,
        );
        assert_eq!(
            out,
            [
                0x8C_00_00, 0x42_00_84, 0xFF_00_00, 0x00_FF_00, 0x00_00_FF, 0, 0xFF_FF_FF
            ]
        );
    }
}
