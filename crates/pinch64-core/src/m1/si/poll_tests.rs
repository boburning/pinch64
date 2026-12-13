// SPDX-License-Identifier: GPL-3.0-or-later

use super::tests::{complete_reply, issue_reply};
use super::{ControllerState, GuestTime, RdramMap, Si};

const TIMED_UPLOAD_DONE: u64 = 6_098;
const PAD_SLOT: [u8; 8] = [0xff, 1, 4, 1, 0x31, 0x3a, 0x43, 0x4c];
const UNUSED_SLOT: [u8; 8] = [0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff];

fn neutral_pads(mask: u8) -> Si {
    let mut si = Si::cartridge(None);
    for port in 0..4 {
        let state = (mask & (1 << port) != 0).then_some(ControllerState::default());
        assert!(si.set_cartridge_controller(port, state));
    }
    si
}

fn padded_poll(ports: usize, connected: u8) -> ([u8; 33], [u8; 33]) {
    let mut request = [0; 33];
    for (port, slot) in request[..32].as_chunks_mut::<8>().0.iter_mut().enumerate() {
        slot.copy_from_slice(if port < ports {
            &PAD_SLOT
        } else {
            &UNUSED_SLOT
        });
    }
    request[32] = 0xfe;

    let mut reply = request;
    for (port, slot) in reply[..ports * 8]
        .as_chunks_mut::<8>()
        .0
        .iter_mut()
        .enumerate()
    {
        if connected & (1 << port) != 0 {
            slot[4..].fill(0);
        } else {
            slot[2] = 0x84;
        }
    }
    (request, reply)
}

#[test]
fn standard_poll_prefixes_complete_within_the_hardware_irq_brackets() {
    // Accu64 #553–556 staged fresh padded polls after WR64B ACK. The model
    // uses an 800-tick gap for this comparison. Hardware brackets are Count.
    let read_at = TIMED_UPLOAD_DONE + 800;
    for (index, (ticks, count_bounds)) in [
        (86_600, 42_979..=43_554),
        (111_000, 55_315..=55_728),
        (135_200, 67_218..=67_869),
        (159_600, 79_411..=80_023),
    ]
    .into_iter()
    .enumerate()
    {
        let mut si = neutral_pads(0xf);
        let (request, reply) = padded_poll(index + 1, 0xf);
        let mut ram = issue_reply(&mut si, &request, 0, read_at, true);
        let due = si.next_due().unwrap();
        assert!(count_bounds.contains(&((due - read_at) / 2)));
        complete_reply(&mut si, &mut ram, read_at + ticks, &reply);
        assert_eq!(si.next_due(), None);
    }
}

#[test]
fn near_immediate_polls_use_the_number_of_addressed_responders() {
    // Accu64 #520–529 and the READ timing cohorts distinguish the addressed
    // ports from the number of responders. For four ports, exercise every mask.
    let read_at = TIMED_UPLOAD_DONE + 2;
    let one_port = [(82_598, 40_900..=41_755), (87_398, 43_240..=44_166)];
    let four_ports = [
        (141_998, 70_732..=71_251),
        (146_398, 72_928..=73_552),
        (151_198, 75_508..=75_810),
        (155_598, 77_440..=78_199),
        (160_398, 80_066..=80_322),
    ];
    for (ports, timing) in [(1, &one_port[..]), (4, &four_ports[..])] {
        for connected in 0_u8..16 {
            let responders = (connected & ((1 << ports) - 1)).count_ones() as usize;
            let (ticks, count_bounds) = &timing[responders];
            let mut si = neutral_pads(connected);
            let (request, reply) = padded_poll(ports, connected);
            let mut ram = issue_reply(&mut si, &request, 0, read_at, true);
            let due = si.next_due().unwrap();
            assert!(
                count_bounds.contains(&((due - read_at) / 2)),
                "addressed ports {ports}, connected mask {connected:#06b}"
            );
            complete_reply(&mut si, &mut ram, read_at + ticks, &reply);
        }
    }
}

#[test]
fn settled_four_port_poll_uses_only_the_service_interval() {
    // Accu64 #1033 waits for VI after staging the four-port packet and
    // measures 55,958–56,086 Count from RD64B to raw MI.SI.
    let read_at = TIMED_UPLOAD_DONE + 60_000;
    let mut si = neutral_pads(0xf);
    let (request, reply) = padded_poll(4, 0xf);
    let mut ram = issue_reply(&mut si, &request, 0, read_at, true);
    let due = si.next_due().unwrap();
    assert!((55_958..=56_086).contains(&((due - read_at) / 2)));
    complete_reply(&mut si, &mut ram, read_at + 112_000, &reply);
    assert_eq!(si.next_due(), None);
}

#[test]
fn repeat_poll_samples_again_without_restarting_preparation() {
    let at = GuestTime::from_ticks;
    let request = [1, 4, 1, 0xff, 0xff, 0xff, 0xff, 0xfe];
    let input = ControllerState {
        buttons: 0x8040,
        x: -5,
        y: 6,
    };
    let later = ControllerState {
        buttons: 0x0020,
        x: 7,
        y: -8,
    };
    let mut si = neutral_pads(1);
    assert!(si.set_cartridge_controller(0, Some(input)));

    let read_at = TIMED_UPLOAD_DONE + 2;
    let first_due = read_at + 87_398;
    let mut ram = issue_reply(&mut si, &request, 0, read_at, true);
    assert_eq!(si.last_sample(), Some(at(read_at)));
    assert!(si.set_cartridge_controller(0, Some(later)));
    assert_eq!(&si.pif.unwrap()[..request.len()], &request);
    complete_reply(
        &mut si,
        &mut ram,
        first_due,
        &[1, 4, 1, 0x80, 0x40, 0xfb, 6, 0xfe],
    );
    assert_eq!(&si.pif.unwrap()[..], &ram[64..]);

    let layout = RdramMap::Linear(ram.len());
    assert!(si.write(0x18, 0, at(first_due + 1), &ram, layout, true));
    assert_eq!(si.read(0x18), Some(0));
    assert!(!si.interrupt_pending());
    ram[64..].fill(0xa5);
    let read_again_at = first_due + 2;
    assert!(si.write(0, 64, at(read_again_at), &ram, layout, true));
    assert!(si.write(4, 0x7c0, at(read_again_at), &ram, layout, true));
    assert_eq!(si.last_sample(), Some(at(read_again_at)));
    assert!(si.set_cartridge_controller(0, Some(input)));
    complete_reply(
        &mut si,
        &mut ram,
        read_again_at + 39_000,
        &[1, 4, 1, 0, 0x20, 7, 0xf8, 0xfe],
    );
    assert_eq!(si.next_due(), None);
}

#[test]
fn skipped_second_handshake_keeps_first_port_preparation() {
    let mut si = neutral_pads(3);
    let request = [
        1, 4, 1, 0xaa, 0xaa, 0xaa, 0xaa, 0x81, 4, 1, 1, 2, 3, 4, 0xfe,
    ];
    let mut ram = issue_reply(&mut si, &request, 0, 6100, true);
    let mut reply = request;
    reply[3..7].fill(0);
    complete_reply(&mut si, &mut ram, 93_498, &reply);
}

#[test]
fn polls_outside_the_timed_shapes_keep_the_two_tick_interval() {
    let read_at = TIMED_UPLOAD_DONE + 2;
    let cases: &[(&[u8], &[u8])] = &[
        // P2 alone, a short receive, and a READ mixed with INFO.
        (
            &[0, 1, 4, 1, 0xff, 0xff, 0xff, 0xff, 0xfe],
            &[0, 1, 4, 1, 0, 0, 0, 0, 0xfe],
        ),
        (
            &[1, 3, 1, 0xff, 0xff, 0xff, 0xfe],
            &[1, 3, 1, 0, 0, 0, 0xfe],
        ),
        (
            &[
                1, 4, 1, 0xff, 0xff, 0xff, 0xff, 1, 3, 0, 0xff, 0xff, 0xff, 0xfe,
            ],
            &[1, 4, 1, 0, 0, 0, 0, 1, 3, 0, 5, 0, 2, 0xfe],
        ),
    ];
    for &(request, reply) in cases {
        let mut si = neutral_pads(0xf);
        let mut ram = issue_reply(&mut si, request, 0, read_at, true);
        complete_reply(&mut si, &mut ram, read_at + 2, reply);
    }

    for ports in [2, 3] {
        let mut si = neutral_pads(1);
        let (request, reply) = padded_poll(ports, 1);
        let mut ram = issue_reply(&mut si, &request, 0, read_at, true);
        complete_reply(&mut si, &mut ram, read_at + 2, &reply);
    }

    let request = [1, 4, 1, 0xff, 0xff, 0xff, 0xff, 0xfe];
    let reply = [1, 4, 1, 0, 0, 0, 0, 0xfe];
    let mut cartridge = neutral_pads(1);
    let mut ram = issue_reply(&mut cartridge, &request, 0, 4, false);
    complete_reply(&mut cartridge, &mut ram, 6, &reply);

    let mut diagnostic = Si::default();
    let mut ram = issue_reply(&mut diagnostic, &request, 0, read_at, true);
    complete_reply(&mut diagnostic, &mut ram, read_at + 2, &reply);
}
