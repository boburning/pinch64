// SPDX-License-Identifier: GPL-3.0-or-later

//! Keyboard → controller port 1. The adapter samples the keyboard once per
//! guest field and holds the result; the core decides when the guest reads it.

use pinch64_core::ControllerState;
use sdl3::keyboard::Scancode;

/// Button bits of `ControllerState::buttons`, in the order the controller
/// reports them (cases/m1-input-video-audio/README.md, "PIF command block").
pub const BUTTONS: [(Scancode, u16, &str); 14] = [
    (Scancode::X, 0x8000, "A"),
    (Scancode::C, 0x4000, "B"),
    (Scancode::Z, 0x2000, "Z"),
    (Scancode::Return, 0x1000, "Start"),
    (Scancode::T, 0x0800, "D-Up"),
    (Scancode::G, 0x0400, "D-Down"),
    (Scancode::F, 0x0200, "D-Left"),
    (Scancode::H, 0x0100, "D-Right"),
    (Scancode::A, 0x0020, "L"),
    (Scancode::S, 0x0010, "R"),
    (Scancode::I, 0x0008, "C-Up"),
    (Scancode::K, 0x0004, "C-Down"),
    (Scancode::J, 0x0002, "C-Left"),
    (Scancode::L, 0x0001, "C-Right"),
];

/// Full keyboard deflection: the largest positive stick byte, which is also
/// what the libretro adapter makes of a full left-stick deflection.
pub const STICK: i8 = 127;

/// A keyboard direction tilted half way. A game reads about 40 of the 80
/// units that an original controller's stick reaches.
pub const HALF_STICK: i8 = 60;

fn axis(negative: bool, positive: bool) -> i8 {
    match (negative, positive) {
        (true, false) => -STICK,
        (false, true) => STICK,
        _ => 0,
    }
}

/// The controller state for the keys currently held. The arrow keys drive the
/// stick; up is positive Y, as the controller reports it.
pub fn controller(pressed: impl Fn(Scancode) -> bool) -> ControllerState {
    let buttons = BUTTONS
        .iter()
        .filter(|(key, _, _)| pressed(*key))
        .fold(0, |bits, (_, bit, _)| bits | bit);
    ControllerState {
        buttons,
        x: axis(pressed(Scancode::Left), pressed(Scancode::Right)),
        y: axis(pressed(Scancode::Down), pressed(Scancode::Up)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(keys: &[Scancode]) -> ControllerState {
        controller(|key| keys.contains(&key))
    }

    #[test]
    fn fixture_states_come_from_the_documented_keys() {
        // Sample 1 and sample 2 of cases/m1-input-video-audio (buttons only:
        // the keyboard stick is either centred or at full deflection).
        let a_up = held(&[Scancode::X, Scancode::T]);
        assert_eq!((a_up.buttons, a_up.x, a_up.y), (0x8800, 0, 0));
        let b_l_cr = held(&[Scancode::C, Scancode::A, Scancode::L, Scancode::Up]);
        assert_eq!((b_l_cr.buttons, b_l_cr.x, b_l_cr.y), (0x4021, 0, 127));
    }

    #[test]
    fn every_button_bit_has_exactly_one_key() {
        let all: Vec<_> = BUTTONS.iter().map(|(key, _, _)| *key).collect();
        // Every bit except the two the controller reserves (0x0080 reset, 0x0040).
        assert_eq!(held(&all).buttons, 0xFF3F);
        let mut bits: Vec<_> = BUTTONS.iter().map(|(_, bit, _)| *bit).collect();
        bits.sort_unstable();
        bits.dedup();
        assert_eq!(bits.len(), BUTTONS.len());
    }

    #[test]
    fn opposite_arrows_cancel() {
        let state = held(&[Scancode::Left, Scancode::Right, Scancode::Down]);
        assert_eq!((state.x, state.y), (0, -127));
    }
}
