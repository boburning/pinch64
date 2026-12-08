// SPDX-License-Identifier: GPL-3.0-or-later

//! libretro-specific translation: RetroPad input and the fixed-size state buffer.

use pinch64_core::ControllerState;
use pinch64_host::Session;

/// Fixed for the loaded content, as libretro requires.
pub fn state_size(session: &Session) -> usize {
    session.state_capacity()
}

/// Write the session's saved-state envelope into a buffer of at least
/// [`state_size`] bytes, zero-padded; libretro refuses only a smaller one. The
/// envelope is `pinch64-host`'s, so the desktop adapter's state files hold the
/// same bytes without the padding.
pub fn save_state(session: &Session, out: &mut [u8]) -> bool {
    if out.len() < state_size(session) {
        return false;
    }
    let state = session.save_state();
    let (used, padding) = out.split_at_mut(state.len());
    used.copy_from_slice(&state);
    padding.fill(0);
    true
}

/// Restore a buffer written by [`save_state`] or a desktop state file for the
/// same program. A rejected buffer leaves the session unchanged.
pub fn restore_state(session: &mut Session, data: &[u8]) -> bool {
    session.restore_state(data).is_ok()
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
    fn state_buffers_are_padded_envelopes_for_the_loaded_program() {
        let program = [0x1000_ffff_u32, 0]
            .iter()
            .flat_map(|w| w.to_be_bytes())
            .collect::<Vec<_>>();
        let mut session = Session::load(&program).unwrap();
        let mut state = vec![0xAA; state_size(&session)];
        assert!(save_state(&session, &mut state));
        assert!(!save_state(&session, &mut state[1..]), "smaller buffer");
        // libretro.h: serialize fails only if the buffer is smaller.
        let mut larger = vec![0xAA; state_size(&session) + 16];
        assert!(save_state(&session, &mut larger), "larger buffer");
        assert!(larger[state.len()..].iter().all(|&byte| byte == 0));
        assert!(restore_state(&mut session, &larger));
        let envelope = session.save_state();
        assert_eq!(&state[..envelope.len()], envelope.as_slice());
        assert!(state[envelope.len()..].iter().all(|&byte| byte == 0));
        assert!(restore_state(&mut session, &state));
        assert!(
            restore_state(&mut session, &envelope),
            "unpadded desktop file"
        );

        let mut damaged = state.clone();
        *damaged.last_mut().unwrap() = 1;
        assert!(!restore_state(&mut session, &damaged), "non-zero padding");
        let other = [program.as_slice(), &[0; 4]].concat();
        assert!(!restore_state(&mut Session::load(&other).unwrap(), &state));
    }
}
