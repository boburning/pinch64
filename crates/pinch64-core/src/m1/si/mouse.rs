// SPDX-License-Identifier: GPL-3.0-or-later

//! The N64 Mouse (NUS-017).
//!
//! libdragon's `joybus.h` and `joypad.c` identify it by Info identity
//! `02 00` and read it with the controller read command: "the analog stick
//! reports the relative value since it was last read", with only A and B
//! buttons. ares (`n64/controller/mouse`) answers Info and reset with
//! `02 00 02` and the read with the left button as A and the right as B.
//! No capture shows how the mouse sums motion between reads, so this model
//! adds motion at request boundaries, saturating at a signed byte, and a
//! read or reset clears it.

use super::Poll;
use super::joybus;
use crate::GuestTime;

/// The buttons a mouse has: A (left) and B (right), in controller bits.
pub const MOUSE_BUTTONS: u16 = 0xc000;

/// Mouse input the host gives between requests: the buttons held, in
/// controller bits, and the motion since the previous input, positive to
/// the right and upward as on a controller stick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MouseInput {
    pub buttons: u16,
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct Mouse {
    buttons: u16,
    /// Motion not yet read, X then Y.
    motion: [i8; 2],
}

impl Mouse {
    /// Hold `input`'s buttons and add its motion to the motion not yet read.
    pub(super) fn apply(&mut self, input: MouseInput) {
        self.buttons = input.buttons & MOUSE_BUTTONS;
        for (motion, delta) in self.motion.iter_mut().zip([input.x, input.y]) {
            *motion = (i32::from(*motion).saturating_add(delta)).clamp(-128, 127) as i8;
        }
    }

    /// What a read returns now: the buttons and the motion not yet read.
    pub(super) fn reply(&self) -> [u8; 4] {
        let [high, low] = self.buttons.to_be_bytes();
        [high, low, self.motion[0] as u8, self.motion[1] as u8]
    }

    /// Run a parsed packet. A read returns a sample, as a controller's does.
    pub(super) fn exchange(&mut self, packet: &mut [u8], time: GuestTime) -> Option<Poll> {
        match packet[2] {
            1 => {
                let reply = self.reply();
                let received = joybus::receive(packet, &reply);
                self.motion = [0; 2];
                Some(Poll {
                    time,
                    reply,
                    received,
                })
            }
            command @ (0 | joybus::RESET_INFO) => {
                if command == joybus::RESET_INFO {
                    self.motion = [0; 2];
                }
                // Identity 02 00, then status 2: no accessory, as ares
                // answers and as a controller without a Pak answers.
                joybus::receive(packet, &[0x02, 0x00, 0x02]);
                None
            }
            // There is no Pak slot. ares gives Pak commands no answer.
            _ => {
                packet[1] |= 0x80;
                None
            }
        }
    }

    pub(super) fn encode(&self, output: &mut Vec<u8>) {
        output.extend(self.buttons.to_be_bytes());
        output.extend(self.motion.map(|motion| motion as u8));
    }
}
