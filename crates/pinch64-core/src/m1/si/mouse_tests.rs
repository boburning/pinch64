// SPDX-License-Identifier: GPL-3.0-or-later

//! The N64 Mouse driven by libultra-style PIF frames. Expected bytes follow
//! libdragon's `joybus.h` (identity `0x0200`, read like a controller with
//! relative stick bytes) and ares `n64/controller/mouse` (Info status 2,
//! left button A, right button B), not the model.

use super::tests::{complete_reply, issue_reply};
use super::{ControllerState, MouseInput, Si};

const A: u16 = 0x8000;
const B: u16 = 0x4000;
const START: u16 = 0x1000;

/// Run one frame: upload it and read the PIF RAM back without timing.
fn transfer(si: &mut Si, frame: &[u8]) -> [u8; 64] {
    let mut ram = issue_reply(si, frame, 0, 10, false);
    let mut reply = [0; 64];
    reply.copy_from_slice(&si.pending.as_ref().expect("a read").bytes);
    complete_reply(si, &mut ram, 12, &reply);
    reply
}

/// One packet per port from port 1, then the end marker.
fn frame(packets: &[&[u8]]) -> Vec<u8> {
    let mut frame = packets.concat();
    frame.push(0xfe);
    frame
}

const READ: [u8; 7] = [1, 4, 1, 0xff, 0xff, 0xff, 0xff];
const INFO: [u8; 6] = [1, 3, 0, 0xff, 0xff, 0xff];
const RESET: [u8; 6] = [1, 3, 0xff, 0xff, 0xff, 0xff];

/// The four reply bytes of a read on port 1.
fn read(si: &mut Si) -> [u8; 4] {
    let reply = transfer(si, &frame(&[&READ]));
    assert_eq!(reply[1], 4, "no error flags");
    reply[3..7].try_into().unwrap()
}

/// A mouse in port 1, with the controller there unplugged.
fn mouse() -> Si {
    let mut si = Si::cartridge(None);
    assert!(si.set_cartridge_controller(0, None));
    assert!(si.attach_mouse(0));
    si
}

fn input(buttons: u16, x: i32, y: i32) -> MouseInput {
    MouseInput { buttons, x, y }
}

#[test]
fn the_mouse_identifies_itself() {
    let mut si = mouse();
    for packet in [INFO, RESET] {
        let reply = transfer(&mut si, &frame(&[&packet]));
        assert_eq!(reply[1], 3, "no error flags");
        assert_eq!(&reply[3..6], &[0x02, 0x00, 0x02]);
    }
}

#[test]
fn a_read_returns_the_motion_since_the_last_read() {
    let mut si = mouse();
    assert_eq!(read(&mut si), [0, 0, 0, 0]);
    assert!(si.move_mouse(input(A, 5, -3)));
    assert!(si.move_mouse(input(A | B, 2, 7)));
    // The buttons held now, and the motion summed since the last read.
    assert_eq!(read(&mut si), [0xc0, 0x00, 7, 4]);
    // The motion is spent; the buttons stay held.
    assert_eq!(read(&mut si), [0xc0, 0x00, 0, 0]);
    // Other controller buttons are not on a mouse.
    assert!(si.move_mouse(input(!A, -1, 1)));
    assert_eq!(read(&mut si), [0x40, 0x00, 0xff, 1]);
    assert!(si.move_mouse(input(START, 0, 0)));
    assert_eq!(read(&mut si), [0, 0, 0, 0]);
}

#[test]
fn unread_motion_saturates_at_a_signed_byte() {
    let mut si = mouse();
    assert!(si.move_mouse(input(0, 100, -100)));
    assert!(si.move_mouse(input(0, 100, -100)));
    assert_eq!(read(&mut si), [0, 0, 127, 0x80]);
    // Saturation keeps no hidden remainder; motion back counts from the limit.
    assert!(si.move_mouse(input(0, i32::MAX, i32::MIN)));
    assert!(si.move_mouse(input(0, -27, 28)));
    assert_eq!(read(&mut si), [0, 0, 100, (-100i8) as u8]);
}

#[test]
fn reset_clears_unread_motion_and_info_keeps_it() {
    let mut si = mouse();
    assert!(si.move_mouse(input(B, 9, 9)));
    let _ = transfer(&mut si, &frame(&[&INFO]));
    assert_eq!(read(&mut si), [0x40, 0, 9, 9]);
    assert!(si.move_mouse(input(B, 9, 9)));
    let _ = transfer(&mut si, &frame(&[&RESET]));
    assert_eq!(read(&mut si), [0x40, 0, 0, 0]);
}

#[test]
fn pak_commands_get_no_answer() {
    let mut si = mouse();
    let mut pak_read = vec![3, 33, 2, 0x00, 0x35];
    pak_read.extend([0xff; 33]);
    let reply = transfer(&mut si, &frame(&[&pak_read]));
    assert_eq!(reply[1] & 0xc0, 0x80, "no response");
}

#[test]
fn the_mouse_answers_beside_controllers_in_one_poll() {
    let mut si = Si::cartridge(None);
    assert!(si.set_cartridge_controller(0, Some(ControllerState::default())));
    let state = ControllerState {
        buttons: START,
        x: 10,
        y: -10,
    };
    assert!(si.set_cartridge_controller(2, Some(state)));
    assert!(si.attach_mouse(1));
    assert!(si.move_mouse(input(A, -4, 6)));
    let reply = transfer(&mut si, &frame(&[&READ, &READ, &READ, &READ]));
    let bytes = |port: usize| &reply[7 * port + 3..7 * port + 7];
    assert_eq!(bytes(0), &[0, 0, 0, 0]);
    assert_eq!(bytes(1), &[0x80, 0, 0xfc, 6]);
    assert_eq!(bytes(2), &[0x10, 0, 10, (-10i8) as u8]);
    assert_eq!(reply[7 * 3 + 1] & 0xc0, 0x80, "port 4 is empty");
}

#[test]
fn the_mouse_takes_a_free_port_without_a_pak() {
    let fingerprint = |si: &Si| {
        let mut bytes = Vec::new();
        si.encode_cartridge(&mut bytes);
        bytes
    };
    let mut si = Si::cartridge(None);
    let time = super::GuestTime::from_ticks(0);
    // Port 1's controller is plugged in, with a Pak: a refusal leaves both.
    assert!(si.set_cartridge_controller(0, Some(ControllerState::default())));
    assert!(si.change_pak(0, super::PakChange::InsertRumble).is_ok());
    let before = fingerprint(&si);
    assert!(!si.attach_mouse(0), "a Pak in port 1");
    assert_eq!(fingerprint(&si), before);
    assert!(si.change_pak(0, super::PakChange::Remove).is_ok());
    assert!(!si.attach_mouse(4));
    assert!(si.set_extra_pak(2, Some(super::Accessory::RumblePak), time));
    assert!(!si.attach_mouse(2), "a Pak in the slot");
    assert!(si.attach_voice(3));
    assert!(!si.attach_mouse(3), "the voice unit's port");
    assert!(!si.move_mouse(input(A, 1, 1)), "no mouse yet");
    // The mouse unplugs the controller it replaces.
    assert!(si.attach_mouse(0));
    assert!(!si.attach_mouse(1), "one mouse");
    assert_eq!(si.mouse_port(), Some(0));
    assert!(!si.set_cartridge_controller(0, Some(ControllerState::default())));
    assert!(!si.set_controller(ControllerState::default()));
    assert!(si.set_cartridge_controller(0, None));
    assert_eq!(
        si.change_pak(0, super::PakChange::InsertRumble),
        Err(super::PakChangeError::InvalidPort)
    );
    assert!(si.move_mouse(input(A, 1, 1)));
}

#[test]
fn the_mouse_follows_snapshots_and_fingerprints() {
    let fingerprint = |si: &Si| {
        let mut bytes = Vec::new();
        si.encode_cartridge(&mut bytes);
        bytes
    };
    let mut plain = Si::cartridge(None);
    assert!(plain.set_cartridge_controller(0, None));
    let mut elsewhere = Si::cartridge(None);
    assert!(elsewhere.set_cartridge_controller(0, None));
    assert!(elsewhere.attach_mouse(2));
    let mut si = mouse();
    assert!(!si.same_cartridge_paks(&elsewhere), "another port");
    assert!(!si.same_cartridge_paks(&plain));
    let still = fingerprint(&si);
    assert_ne!(still, fingerprint(&plain));
    assert!(si.move_mouse(input(A, 3, -2)));
    let moved = fingerprint(&si);
    assert_ne!(moved, still);

    let bytes = postcard::to_allocvec(&si).unwrap();
    let mut restored: Si = postcard::from_bytes(&bytes).unwrap();
    assert_eq!(fingerprint(&restored), moved);
    assert!(restored.same_cartridge_paks(&si));
    assert_eq!(read(&mut restored), [0x80, 0, 3, (-2i8) as u8]);
}

#[test]
fn the_voice_unit_cannot_take_the_mouse_port() {
    let mut si = Si::cartridge(None);
    assert!(si.attach_mouse(2));
    assert!(!si.attach_voice(2));
    assert!(si.attach_voice(3));
}

#[test]
fn a_timed_poll_counts_the_mouse_as_a_responding_port() {
    // Port 2 holds a mouse, an empty port or a controller; port 1 a pad.
    let due = |setup: &dyn Fn(&mut Si)| {
        let mut si = Si::cartridge(None);
        assert!(si.set_cartridge_controller(0, Some(ControllerState::default())));
        setup(&mut si);
        let _ = issue_reply(&mut si, &frame(&[&READ, &READ, &READ, &READ]), 0, 10, true);
        si.next_due().expect("a timed read")
    };
    let mouse = due(&|si| assert!(si.attach_mouse(1)));
    let empty = due(&|_| {});
    let controller =
        due(&|si| assert!(si.set_cartridge_controller(1, Some(ControllerState::default()))));
    assert_eq!(mouse, controller);
    assert!(mouse > empty);
}

#[test]
fn pak_commands_to_the_mouse_take_an_empty_ports_time() {
    let mut pak_read = vec![0x00, 3, 33, 2, 0x00, 0x00];
    pak_read.extend([0xff; 33]);
    let due = |setup: &dyn Fn(&mut Si)| {
        let mut si = Si::cartridge(None);
        assert!(si.set_cartridge_controller(0, None));
        setup(&mut si);
        let _ = issue_reply(&mut si, &frame(&[&pak_read]), 0, 10, true);
        si.next_due().expect("a timed read")
    };
    let mouse = due(&|si| assert!(si.attach_mouse(1)));
    let empty = due(&|_| {});
    let controller =
        due(&|si| assert!(si.set_cartridge_controller(1, Some(ControllerState::default()))));
    assert_eq!(mouse, empty);
    assert!(controller > empty);
}

#[test]
fn attaching_the_mouse_unplugs_the_controller_there() {
    let fingerprint = |si: &Si| {
        let mut bytes = Vec::new();
        si.encode_cartridge(&mut bytes);
        bytes
    };
    let mut plugged = Si::cartridge(None);
    assert!(plugged.set_cartridge_controller(2, Some(ControllerState::default())));
    assert!(plugged.attach_mouse(2));
    let mut unplugged = Si::cartridge(None);
    assert!(unplugged.attach_mouse(2));
    assert_eq!(fingerprint(&plugged), fingerprint(&unplugged));
}
