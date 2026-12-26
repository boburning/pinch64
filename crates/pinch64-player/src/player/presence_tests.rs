// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{ControllerState, PhysicalAddress};
use pinch64_host::{CartridgeField, CartridgeSession};

use super::{InputSample, Presence};

use crate::guest;

pub(super) const REPLY: u32 = 0x840;
const FRAME: u32 = 0x800;

/// A game that reads all four controllers all the time, into `REPLY`.
pub(super) fn polling_rom() -> Vec<u8> {
    let poll = guest::pif_exchange(FRAME, REPLY);
    // The first field can end between SI sampling the pads and the last
    // reply beat reaching RDRAM. Complete one exchange before enabling VI.
    let mut code = poll.clone();
    code.extend(guest::vi_ntsc(0x2000));
    let repeat = -(poll.len() as i32) - 1;
    code.extend(poll);
    code.extend([0x1000_0000 | (repeat as u32 & 0xffff), 0]); // branch back to poll

    // Each port gets command 0x01 (read buttons) and a four-byte reply buffer.
    let mut frame = [0u8; 64];
    for packet in frame[..28].as_chunks_mut::<7>().0 {
        packet.copy_from_slice(&[1, 4, 1, 0xff, 0xff, 0xff, 0xff]);
    }
    frame[28] = 0xfe;
    frame[63] = 1;

    // The fixture loads the body at RDRAM 0x400.
    code.resize(((FRAME - 0x400) / 4) as usize, 0);
    code.extend(
        frame
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .map(u32::from_be_bytes),
    );
    guest::rom(code)
}

#[test]
fn guest_distinguishes_empty_ports_from_neutral_controllers() {
    use Presence::{Connected, Empty};

    let mut session = CartridgeSession::boot(polling_rom(), None).unwrap();
    let held = ControllerState {
        buttons: 0x8000,
        x: 127,
        y: 0,
    };
    let active = InputSample {
        keyboard: held,
        gamepads: [None, None, Some(held), None],
        ..InputSample::default()
    };
    // A missing controller sets No Device in the receive-length byte and
    // leaves the reply buffer alone. A neutral controller writes four zeros.
    let absent = [1u8, 0x84, 1, 0xff, 0xff, 0xff, 0xff];
    let neutral = [1, 4, 1, 0, 0, 0, 0];
    for (sample, presence, expected) in [
        (
            active,
            [Empty, Connected, Empty, Connected],
            [absent, neutral, absent, neutral],
        ),
        (
            InputSample::default(),
            [Connected, Empty, Connected, Empty],
            [neutral, absent, neutral, absent],
        ),
    ] {
        assert_eq!(
            session.run_field_with_ports(sample.gameplay(presence)),
            CartridgeField::Field
        );
        let expected = expected.as_flattened();
        let reply = session
            .machine()
            .observe_bytes(PhysicalAddress(REPLY), expected.len())
            .unwrap();
        assert_eq!(reply, expected);
    }
}
