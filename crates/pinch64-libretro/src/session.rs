// SPDX-License-Identifier: GPL-3.0-or-later

//! Safe adapter logic, kept apart from the C ABI so it can be tested directly.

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

/// Prefix of the adapter's fixed-size libretro state buffer.
const STATE_MAGIC: &[u8; 8] = b"P64LRv1\0";
const STATE_HEADER: usize = STATE_MAGIC.len() + 4;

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
    state_capacity: usize,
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
        let state_capacity = machine
            .m1_snapshot_capacity()
            .ok_or(LoadError::NoSnapshotProfile)?;
        Ok(Self {
            program: program.to_vec(),
            machine,
            halted: None,
            state_capacity,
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

    /// Fixed for the loaded content, as libretro requires.
    pub fn state_size(&self) -> usize {
        STATE_HEADER + self.state_capacity
    }

    /// Write the core snapshot into a buffer of exactly [`Self::state_size`] bytes:
    /// magic, little-endian payload length, payload, zero padding.
    pub fn save(&self, out: &mut [u8]) -> bool {
        if out.len() != self.state_size() {
            return false;
        }
        let Some(bytes) = self.machine.m1_snapshot_bytes() else {
            return false;
        };
        let Ok(length) = u32::try_from(bytes.len()) else {
            return false;
        };
        if bytes.len() > self.state_capacity {
            return false;
        }
        let (header, rest) = out.split_at_mut(STATE_HEADER);
        header[..STATE_MAGIC.len()].copy_from_slice(STATE_MAGIC);
        header[STATE_MAGIC.len()..].copy_from_slice(&length.to_le_bytes());
        let (payload, padding) = rest.split_at_mut(bytes.len());
        payload.copy_from_slice(&bytes);
        padding.fill(0);
        true
    }

    /// Restore a buffer written by [`Self::save`]. A rejected buffer leaves the
    /// session unchanged.
    pub fn restore(&mut self, data: &[u8]) -> bool {
        let Some(payload) = Self::payload(data, self.state_capacity) else {
            return false;
        };
        if self.machine.restore_m1_bytes(payload).is_err() {
            return false;
        }
        self.halted = None;
        true
    }

    fn payload(data: &[u8], capacity: usize) -> Option<&[u8]> {
        let rest = data.strip_prefix(STATE_MAGIC.as_slice())?;
        let (length, rest) = rest.split_first_chunk::<4>()?;
        let length = usize::try_from(u32::from_le_bytes(*length)).ok()?;
        if length > capacity || rest.len() < length {
            return None;
        }
        let (payload, padding) = rest.split_at(length);
        padding.iter().all(|&byte| byte == 0).then_some(payload)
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

/// RetroPad state read from the frontend for one field.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RetroPad {
    /// Bit `n` is `RETRO_DEVICE_ID_JOYPAD_n`.
    pub buttons: u16,
    pub left_x: i16,
    pub left_y: i16,
    pub right_x: i16,
    pub right_y: i16,
}

/// RetroPad button index and the N64 controller bit it drives. The N64 word is
/// `b0 << 8 | b1` from the joybus controller read (A B Z Start Up Down Left
/// Right, then Reset - L R C-Up C-Down C-Left C-Right).
pub const BUTTON_MAP: [(u32, u16, &str); 10] = [
    (crate::sys::RETRO_DEVICE_ID_JOYPAD_B, 0x8000, "A"),
    (crate::sys::RETRO_DEVICE_ID_JOYPAD_Y, 0x4000, "B"),
    (crate::sys::RETRO_DEVICE_ID_JOYPAD_L2, 0x2000, "Z"),
    (crate::sys::RETRO_DEVICE_ID_JOYPAD_START, 0x1000, "Start"),
    (crate::sys::RETRO_DEVICE_ID_JOYPAD_UP, 0x0800, "D-Up"),
    (crate::sys::RETRO_DEVICE_ID_JOYPAD_DOWN, 0x0400, "D-Down"),
    (crate::sys::RETRO_DEVICE_ID_JOYPAD_LEFT, 0x0200, "D-Left"),
    (crate::sys::RETRO_DEVICE_ID_JOYPAD_RIGHT, 0x0100, "D-Right"),
    (crate::sys::RETRO_DEVICE_ID_JOYPAD_L, 0x0020, "L"),
    (crate::sys::RETRO_DEVICE_ID_JOYPAD_R, 0x0010, "R"),
];

/// Right-stick deflection beyond which a C button is pressed.
const C_THRESHOLD: i16 = 0x4000;

/// Map a RetroPad to the N64 controller state.
///
/// The left stick maps linearly to the signed joybus byte: libretro's
/// -32768..=32767 becomes -128..=127, and the Y axis is inverted because
/// libretro reports down as positive while the N64 reports up as positive.
/// The right stick presses the C buttons past half deflection.
pub fn controller(pad: RetroPad) -> ControllerState {
    let mut buttons = BUTTON_MAP
        .iter()
        .filter(|(id, _, _)| pad.buttons & (1 << id) != 0)
        .fold(0, |bits, (_, bit, _)| bits | bit);
    let c = [
        (pad.right_y < -C_THRESHOLD, 0x0008),
        (pad.right_y > C_THRESHOLD, 0x0004),
        (pad.right_x < -C_THRESHOLD, 0x0002),
        (pad.right_x > C_THRESHOLD, 0x0001),
    ];
    for (pressed, bit) in c {
        if pressed {
            buttons |= bit;
        }
    }
    ControllerState {
        buttons,
        x: axis(pad.left_x),
        y: axis(pad.left_y.saturating_neg()),
    }
}

fn axis(value: i16) -> i8 {
    (value >> 8) as i8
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

    #[test]
    fn retropad_maps_to_the_documented_controller_bits() {
        // The fixture's two samples: A + D-Up with stick (+32, -16), then
        // B + L + C-Right with stick (0, +127).
        let first = RetroPad {
            buttons: (1 << crate::sys::RETRO_DEVICE_ID_JOYPAD_B)
                | (1 << crate::sys::RETRO_DEVICE_ID_JOYPAD_UP),
            left_x: 32 << 8,
            left_y: 16 << 8,
            ..RetroPad::default()
        };
        assert_eq!(
            controller(first),
            ControllerState {
                buttons: 0x8800,
                x: 32,
                y: -16
            }
        );
        let second = RetroPad {
            buttons: (1 << crate::sys::RETRO_DEVICE_ID_JOYPAD_Y)
                | (1 << crate::sys::RETRO_DEVICE_ID_JOYPAD_L),
            left_y: i16::MIN,
            right_x: i16::MAX,
            ..RetroPad::default()
        };
        assert_eq!(
            controller(second),
            ControllerState {
                buttons: 0x4021,
                x: 0,
                y: 127
            }
        );
    }

    #[test]
    fn state_buffers_round_trip_and_reject_damage() {
        let program = [0x1000_ffff_u32, 0]
            .iter()
            .flat_map(|w| w.to_be_bytes())
            .collect::<Vec<_>>();
        let mut session = Session::load(&program).unwrap();
        let mut state = vec![0xAA; session.state_size()];
        assert!(session.save(&mut state));
        assert!(!session.save(&mut state[1..]), "wrong buffer size");

        let mut damaged = state.clone();
        damaged[0] ^= 1;
        assert!(!session.restore(&damaged), "bad magic");
        let mut damaged = state.clone();
        *damaged.last_mut().unwrap() = 1;
        assert!(!session.restore(&damaged), "non-zero padding");
        let mut damaged = state.clone();
        damaged[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(!session.restore(&damaged), "length beyond capacity");
        assert!(session.restore(&state));
    }
}
