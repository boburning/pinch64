// SPDX-License-Identifier: GPL-3.0-or-later

use super::tests::{complete_reply, end_upload_hold, issue_reply};
use super::{ControllerState, GuestTime, RdramMap, Si};

const TIMED_UPLOAD_DONE: u64 = super::UPLOAD_IRQ_TICKS;
const BURST_TICKS: u64 = 384;
const FIRST_BURST_TO_IRQ: u64 = 7 * BURST_TICKS;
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

fn padded_status(commands: &[u8], connected: u8) -> ([u8; 33], [u8; 33]) {
    let mut request = [0; 33];
    let slots = request[..32].as_chunks_mut::<8>().0;
    slots.fill(UNUSED_SLOT);
    for (port, (slot, &command)) in slots.iter_mut().zip(commands).enumerate() {
        let guard = 0x31 + 0x17 * port as u8;
        *slot = [0xff, 1, 3, command, guard, guard + 9, guard + 18, 0xff];
    }
    request[32] = 0xfe;

    let mut reply = request;
    for (port, slot) in reply[..commands.len() * 8]
        .as_chunks_mut::<8>()
        .0
        .iter_mut()
        .enumerate()
    {
        if connected & (1 << port) == 0 {
            slot[2] = 0x83;
        } else {
            slot[4..7].copy_from_slice(&[5, 0, 2]);
        }
    }
    (request, reply)
}

fn complete_poll(si: &mut Si, ram: &mut [u8; 128], irq: u64, reply: &[u8]) -> u64 {
    let at = GuestTime::from_ticks;
    let layout = RdramMap::Linear(ram.len());
    let first = si.next_due().unwrap();
    assert_eq!(first, irq - FIRST_BURST_TO_IRQ);
    let original_pif = si.pif;
    let mut frame = [0; 64];
    frame[..reply.len()].copy_from_slice(reply);
    let mut expected_ram = *ram;
    let mut cursor = 64;

    for (index, bytes) in frame.as_chunks::<8>().0.iter().enumerate() {
        let tick = first + index as u64 * BURST_TICKS;
        let mut fingerprint = Vec::new();
        si.encode_cartridge(&mut fingerprint);
        assert!(fingerprint.ends_with(&[b'J', b'P', b'B', b'T', 0, index as u8]));
        assert_eq!(si.next_due(), Some(tick));
        assert!(!si.due(at(tick - 1)));
        si.advance(at(tick - 1), ram, None, layout);
        assert_eq!(si.read(0), Some(cursor));
        assert_eq!(si.read(0x18), Some(1));
        assert!(!si.interrupt_pending());
        assert_eq!(*ram, expected_ram);
        assert_eq!(si.pif, original_pif);

        let offset = 64 + 8 * index;
        let finished = tick == irq;
        assert!(si.due(at(tick)));
        si.advance(at(tick), ram, None, layout);
        expected_ram[offset..offset + 8].copy_from_slice(bytes);
        cursor = (offset + 8).min(120) as u32;
        assert_eq!(si.read(0), Some(cursor));
        assert_eq!(si.read(0x18), Some(if finished { 0x1000 } else { 1 }));
        assert_eq!(si.interrupt_pending(), finished);
        assert_eq!(*ram, expected_ram);
        assert_eq!(si.pif, if finished { Some(frame) } else { original_pif });
    }

    assert_eq!(si.next_due(), None);
    first
}

#[test]
fn standard_poll_prefixes_publish_within_the_hardware_brackets() {
    // Accu64 #553–556 staged fresh padded polls after WR64B ACK. The model
    // uses an 800-tick gap for this comparison. Hardware brackets are Count.
    let read_at = TIMED_UPLOAD_DONE + 800;
    for (index, (ticks, first_bounds, irq_bounds, first_to_irq_bounds)) in [
        (86_600, 41_817..=42_148, 42_979..=43_554, 1_052..=1_623),
        (111_000, 53_957..=54_262, 55_315..=55_728, 1_079..=1_659),
        (135_200, 66_061..=66_417, 67_218..=67_869, 1_044..=1_627),
        (159_600, 78_251..=78_575, 79_411..=80_023, 1_069..=1_636),
    ]
    .into_iter()
    .enumerate()
    {
        let mut si = neutral_pads(0xf);
        let (request, reply) = padded_poll(index + 1, 0xf);
        let mut ram = issue_reply(&mut si, &request, 0, read_at, true);
        let first = complete_poll(&mut si, &mut ram, read_at + ticks, &reply);
        let irq = first + FIRST_BURST_TO_IRQ;
        assert!(first_bounds.contains(&((first - read_at) / 2)));
        assert!(irq_bounds.contains(&((irq - read_at) / 2)));
        assert!(first_to_irq_bounds.contains(&((irq - first) / 2)));
        if index == 0 {
            // The original #553 endpoint run also brackets first data to MI.SI.
            assert!((1_063..=1_628).contains(&((irq - first) / 2)));
        }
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
            let first = complete_poll(&mut si, &mut ram, read_at + ticks, &reply);
            let irq = first + FIRST_BURST_TO_IRQ;
            assert!(
                count_bounds.contains(&((irq - read_at) / 2)),
                "addressed ports {ports}, connected mask {connected:#06b}"
            );
        }
    }
}

#[test]
fn two_and_three_port_reads_with_absent_pads_use_the_fitted_service() {
    // No cohort covers these shapes. Every other READ service row fits
    // 7,200 Count plus 9,900 per absent and 12,200 per responding addressed
    // port within 100 Count. A two-tick read here starved a retail game's
    // lower-priority thread. Totals add the 48,398 ticks of the 48,400-tick
    // preparation left after the two-tick issue gap.
    let read_at = TIMED_UPLOAD_DONE + 2;
    for (ports, timing) in [
        (2, &[102_398, 106_998][..]),
        (3, &[122_198, 126_798, 131_398][..]),
    ] {
        for connected in 0_u8..16 {
            let responders = (connected & ((1 << ports) - 1)).count_ones() as usize;
            let Some(&ticks) = timing.get(responders) else {
                continue;
            };
            let mut si = neutral_pads(connected);
            let (request, reply) = padded_poll(ports, connected);
            let mut ram = issue_reply(&mut si, &request, 0, read_at, true);
            complete_poll(&mut si, &mut ram, read_at + ticks, &reply);
        }
        // Each stays below the measured all-responding read for its ports.
        let all_responding = [0, 0, 111_798, 135_998][ports];
        assert!(timing.iter().all(|&ticks| ticks < all_responding));
    }
}

#[test]
fn identify_and_reset_use_the_number_of_addressed_responders() {
    // Accu64 #535–544 bracket RD64B to MI.SI by the number of responding
    // pads. Fresh nominal targets are measured from upload completion.
    let read_at = TIMED_UPLOAD_DONE + 2;
    for (command, one_port, four_ports) in [
        (
            0x00,
            [(42_300, 41_812..=42_720), (43_200, 42_748..=43_521)],
            [
                (74_600, 74_494..=74_755),
                (75_300, 75_021..=75_487),
                (76_000, 75_789..=76_279),
                (76_900, 76_559..=77_258),
                (77_600, 77_330..=77_826),
            ],
        ),
        (
            0xff,
            [(42_100, 41_560..=42_693), (42_900, 42_436..=43_201)],
            [
                (74_600, 74_498..=74_754),
                (75_100, 75_021..=75_247),
                (75_700, 75_256..=76_095),
                (76_100, 75_928..=76_384),
                (76_700, 76_610..=76_821),
            ],
        ),
    ] {
        for (ports, timing) in [(1, &one_port[..]), (4, &four_ports[..])] {
            for connected in 0_u8..16 {
                let responders = (connected & ((1 << ports) - 1)).count_ones() as usize;
                let (fresh_count, count_bounds) = &timing[responders];
                let irq = TIMED_UPLOAD_DONE + 2 * fresh_count;
                let mut si = neutral_pads(connected);
                let commands = [command; 4];
                let (mut request, reply) = padded_status(&commands[..ports], connected);
                for slot in request[..ports * 8].as_chunks_mut::<8>().0 {
                    // Both stale RX flags are cleared before the exchange.
                    slot[2] |= 0xc0;
                }
                let mut ram = issue_reply(&mut si, &request, 0, read_at, true);
                let first = complete_poll(&mut si, &mut ram, irq, &reply);
                assert_eq!(si.last_sample(), None);
                assert!(
                    count_bounds.contains(&((first + FIRST_BURST_TO_IRQ - read_at) / 2)),
                    "command {command:#04x}, addressed ports {ports}, connected mask {connected:#06b}"
                );
            }
        }
    }
}

#[test]
fn padded_resets_publish_within_the_hardware_brackets() {
    // Accu64 #557–558 stage a fresh padded Reset after WR64B ACK. The
    // model uses an 800-tick gap for this comparison. Brackets are Count.
    let read_at = TIMED_UPLOAD_DONE + 800;
    for (ports, fresh_count, first_bounds, irq_bounds, first_to_irq_bounds) in [
        (1, 42_900, 40_940..=41_301, 42_101..=42_645, 1_046..=1_459),
        (4, 76_700, 74_778..=75_094, 76_130..=76_596, 1_055..=1_645),
    ] {
        let mut si = neutral_pads(0xf);
        let (request, reply) = padded_status(&[0xff; 4][..ports], 0xf);
        let mut ram = issue_reply(&mut si, &request, 0, read_at, true);
        let irq = TIMED_UPLOAD_DONE + 2 * fresh_count;
        let first = complete_poll(&mut si, &mut ram, irq, &reply);
        assert!(first_bounds.contains(&((first - read_at) / 2)));
        assert!(irq_bounds.contains(&((irq - read_at) / 2)));
        assert!(first_to_irq_bounds.contains(&((irq - first) / 2)));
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
    let first = complete_poll(&mut si, &mut ram, read_at + 112_000, &reply);
    let irq = first + FIRST_BURST_TO_IRQ;
    assert!((55_958..=56_086).contains(&((irq - read_at) / 2)));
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
    complete_poll(
        &mut si,
        &mut ram,
        first_due,
        &[1, 4, 1, 0x80, 0x40, 0xfb, 6, 0xfe],
    );
    let layout = RdramMap::Linear(ram.len());
    assert!(si.write(0x18, 0, at(first_due + 1), &ram, layout, true));
    assert_eq!(si.read(0x18), Some(0));
    assert!(!si.interrupt_pending());
    assert_eq!(si.read(0), Some(120));
    ram[64..].fill(0xa5);
    let read_again_at = first_due + 2;
    assert!(si.write(0, 64, at(read_again_at), &ram, layout, true));
    assert!(si.write(4, 0x7c0, at(read_again_at), &ram, layout, true));
    assert_eq!(si.last_sample(), Some(at(read_again_at)));
    assert!(si.set_cartridge_controller(0, Some(input)));
    complete_poll(
        &mut si,
        &mut ram,
        read_again_at + 39_000,
        &[1, 4, 1, 0, 0x20, 7, 0xf8, 0xfe],
    );
}

#[test]
fn skipped_second_handshake_keeps_first_port_preparation() {
    let mut si = neutral_pads(3);
    let request = [
        1, 4, 1, 0xaa, 0xaa, 0xaa, 0xaa, 0x81, 4, 1, 1, 2, 3, 4, 0xfe,
    ];
    let mut ram = issue_reply(&mut si, &request, 0, TIMED_UPLOAD_DONE + 2, true);
    let mut reply = request;
    reply[3..7].fill(0);
    complete_poll(&mut si, &mut ram, TIMED_UPLOAD_DONE + 87_400, &reply);
}

#[test]
fn cloned_poll_catches_up_without_replaying_published_bursts() {
    let at = GuestTime::from_ticks;
    let read_at = TIMED_UPLOAD_DONE + 800;
    let irq = read_at + 159_600;
    let first = irq - FIRST_BURST_TO_IRQ;
    let mut si = neutral_pads(0xf);
    let (request, reply) = padded_poll(4, 0xf);
    let mut ram = issue_reply(&mut si, &request, 0, read_at, true);
    let layout = RdramMap::Linear(ram.len());
    let original_pif = si.pif;
    let mut frame = [0; 64];
    frame[..reply.len()].copy_from_slice(&reply);

    si.advance(at(first), &mut ram, None, layout);
    si.advance(at(first + BURST_TICKS), &mut ram, None, layout);
    assert_eq!(&ram[64..80], &frame[..16]);
    assert_eq!(&ram[80..], &[0xa5; 48]);
    assert_eq!(si.read(0), Some(80));
    assert_eq!(si.next_due(), Some(first + 2 * BURST_TICKS));

    // CPU stores to both published bursts must survive continuation.
    ram[64..72].fill(0x6c);
    ram[79] = 0xd0;
    let mut expected_ram = ram;
    expected_ram[80..].copy_from_slice(&frame[16..]);
    let mut jumped = si.clone();
    let mut jumped_ram = ram;

    for index in 2..8 {
        let tick = first + index * BURST_TICKS;
        let mut fingerprint = Vec::new();
        si.encode_cartridge(&mut fingerprint);
        assert!(fingerprint.ends_with(&[b'J', b'P', b'B', b'T', 0, index as u8]));
        assert_eq!(si.next_due(), Some(tick));
        si.advance(at(tick), &mut ram, None, layout);
    }

    jumped.advance(at(first + 4 * BURST_TICKS), &mut jumped_ram, None, layout);
    assert_eq!(&jumped_ram[..104], &expected_ram[..104]);
    assert_eq!(&jumped_ram[104..], &[0xa5; 24]);
    assert_eq!(jumped.read(0), Some(104));
    assert_eq!(jumped.read(0x18), Some(1));
    assert!(!jumped.interrupt_pending());
    assert_eq!(jumped.pif, original_pif);
    assert_eq!(jumped.next_due(), Some(first + 5 * BURST_TICKS));
    jumped.advance(at(irq + 1), &mut jumped_ram, None, layout);

    for (finished, bytes) in [(&mut si, ram), (&mut jumped, jumped_ram)] {
        assert_eq!(bytes, expected_ram);
        assert_eq!(finished.pif, Some(frame));
        assert_eq!(finished.read(0), Some(120));
        assert_eq!(finished.read(0x18), Some(0x1000));
        assert!(finished.interrupt_pending());
        assert_eq!(finished.next_due(), None);
        assert!(finished.write(0x18, 0, at(irq + 2), &bytes, layout, true));
        assert_eq!(finished.read(0), Some(120));
        assert_eq!(finished.read(0x18), Some(0));
        assert!(!finished.interrupt_pending());
    }
}

#[test]
fn no_wire_bursts_match_fresh_hardware_brackets_and_the_settled_budget() {
    let mut padded = [0; 33];
    for slot in padded[..32].as_chunks_mut::<8>().0 {
        *slot = UNUSED_SLOT;
    }
    padded[32] = 0xfe;

    for request in [&[0xfe][..], &padded[..]] {
        for gap in [800, 60_000] {
            let read_at = TIMED_UPLOAD_DONE + gap;
            let irq = read_at.max(TIMED_UPLOAD_DONE + 48_400) + 14_600;
            let mut si = neutral_pads(0xf);
            let mut ram = issue_reply(&mut si, request, 0, read_at, true);
            let first = complete_poll(&mut si, &mut ram, irq, request);
            if gap == 800 {
                let first_data = (first - read_at) / 2;
                let raw_irq = (irq - read_at) / 2;
                let first_to_irq = (irq - first) / 2;
                // Accu64 #552 multi-port and original endpoint runs.
                assert!((29_657..=29_977).contains(&first_data));
                assert!((30_859..=31_365).contains(&raw_irq));
                assert!((1_070..=1_648).contains(&first_to_irq));
                assert!((1_068..=1_682).contains(&first_to_irq));
                // The independent #545 destination-visibility capture.
                assert!((29_644..=29_820).contains(&first_data));
                assert!((31_023..=31_160).contains(&raw_irq));
                assert!((1_256..=1_439).contains(&first_to_irq));
            }
        }
    }
}

fn finish_guarded_read(
    si: &mut Si,
    ram: &mut [u8],
    expected: &mut [u8],
    destination: u32,
    irq: u64,
    error: u32,
    frame: &[u8; 64],
) -> u64 {
    let at = GuestTime::from_ticks;
    let layout = RdramMap::Linear(ram.len());
    let start = destination as usize;
    si.advance(at(irq - 1), ram, None, layout);
    assert_eq!(si.next_due(), Some(irq));
    assert_eq!(si.read(0), Some(destination + 56));
    assert_eq!(si.read(0x18), Some(1 | error));
    assert!(!si.interrupt_pending());
    expected[start..start + 56].copy_from_slice(&frame[..56]);
    assert_eq!(ram, expected);

    si.advance(at(irq), ram, None, layout);
    assert_eq!(si.read(0x18), Some(0x1000 | error));
    assert!(si.interrupt_pending());
    assert_eq!(si.read(0), Some(destination + 56));
    assert_eq!(si.pif, Some(*frame));
    expected[start + 56..start + 64].copy_from_slice(&frame[56..]);
    assert_eq!(ram, expected);
    assert!(si.write(0x18, 0, at(irq + 1), ram, layout, true));

    // Observe a full additional transfer window after ACK.
    let quiet = irq + 100_000;
    assert_eq!(si.next_due(), None);
    si.advance(at(quiet), ram, None, layout);
    assert_eq!(si.read(0x18), Some(error));
    assert_eq!(si.read(0), Some(destination + 56));
    assert!(!si.interrupt_pending());
    assert_eq!(ram, expected);
    quiet + 1
}

#[test]
fn busy_reads_preserve_destinations_and_the_implicit_cursor() {
    const A: u32 = 80;
    const B: u32 = 240;
    let at = GuestTime::from_ticks;
    let read_at = TIMED_UPLOAD_DONE + 800;
    let irq = TIMED_UPLOAD_DONE + 48_400 + 14_600;
    let first = irq - FIRST_BURST_TO_IRQ;
    // Different words make an overlap at the last burst observable.
    let mut frame: [u8; 64] = std::array::from_fn(|index| (index as u8).wrapping_mul(5));
    frame[..4].copy_from_slice(&[0xfe, 0, 0, 0]);
    frame[60..].fill(0);

    for case in 500..=507 {
        let retarget = matches!(case, 501 | 503 | 506);
        let retrigger = matches!(case, 502 | 503);
        let separated = matches!(case, 504 | 507);
        let implicit = matches!(case, 505..=507);
        let error = if retarget || retrigger { 8 } else { 0 };
        for published in [0_u32, 16] {
            let mut ram: [u8; 384] = std::array::from_fn(|index| (index as u8).wrapping_mul(3));
            ram[..64].copy_from_slice(&frame);
            ram[63] = 1;
            let mut expected = ram;
            let layout = RdramMap::Linear(ram.len());
            let mut si = Si::cartridge(None);
            assert!(si.write(0x10, 0x7c0, at(0), &ram, layout, true));
            si.advance(at(TIMED_UPLOAD_DONE), &mut ram, None, layout);
            assert!(si.write(0x18, 0, at(TIMED_UPLOAD_DONE + 1), &ram, layout, true));
            assert!(si.write(0, A, at(read_at), &ram, layout, true));
            assert!(si.requested_span(4, 0x7c0, true).is_some());
            assert!(si.write(4, 0x7c0, at(read_at), &ram, layout, true));
            end_upload_hold(&mut si, &mut ram);
            assert_eq!(si.next_due(), Some(first));

            let attempt = if published == 0 {
                read_at + 1_024
            } else {
                first + BURST_TICKS
            };
            si.advance(at(attempt), &mut ram, None, layout);
            assert_eq!(si.read(0), Some(A + published));
            assert_eq!(si.read(0x18), Some(1));
            assert_eq!(si.requested_span(4, 0x7c0, true), None);
            let next = si.next_due();
            let before = ram;
            if retarget {
                assert!(si.write(0, B, at(attempt), &ram, layout, true));
                assert_eq!(si.read(0), Some(A + published));
            }
            if retrigger {
                assert!(si.write(4, 0x7c0, at(attempt), &ram, layout, true));
            }
            assert_eq!(si.read(0x18), Some(1 | error), "Accu64 #{case}");
            assert!(!si.interrupt_pending());
            assert_eq!(si.next_due(), next);
            assert_eq!(ram, before);

            if case == 503 && published != 0 {
                let mut restored = si.clone();
                let mut restored_ram = ram;
                let mut restored_expected = expected;
                finish_guarded_read(
                    &mut restored,
                    &mut restored_ram,
                    &mut restored_expected,
                    A,
                    irq,
                    error,
                    &frame,
                );
            }

            let mut next_read =
                finish_guarded_read(&mut si, &mut ram, &mut expected, A, irq, error, &frame);
            if separated {
                assert!(si.write(0, B, at(next_read), &ram, layout, true));
                assert!(si.write(4, 0x7c0, at(next_read), &ram, layout, true));
                assert_eq!(si.next_due(), Some(next_read + 14_600 - FIRST_BURST_TO_IRQ));
                next_read = finish_guarded_read(
                    &mut si,
                    &mut ram,
                    &mut expected,
                    B,
                    next_read + 14_600,
                    error,
                    &frame,
                );
            }
            if implicit {
                let destination = if separated { B + 56 } else { A + 56 };
                assert!(si.write(4, 0x7c0, at(next_read), &ram, layout, true));
                assert_eq!(si.next_due(), Some(next_read + 14_600 - FIRST_BURST_TO_IRQ));
                finish_guarded_read(
                    &mut si,
                    &mut ram,
                    &mut expected,
                    destination,
                    next_read + 14_600,
                    error,
                    &frame,
                );
            }
        }
    }
}

#[test]
fn polls_outside_the_timed_shapes_keep_the_two_tick_interval() {
    let read_at = TIMED_UPLOAD_DONE + 2;
    let cases: &[(&[u8], &[u8])] = &[
        // Padding, a discarded packet, and a skipped TX are not explicit empty lists.
        (&[0; 5], &[0; 5]),
        (&[1, 0xfe], &[1, 0xfe]),
        (&[0x81, 1, 1, 0, 0xfe], &[0x81, 1, 1, 0, 0xfe]),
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

    let request = [1, 4, 1, 0xff, 0xff, 0xff, 0xff, 0xfe];
    let reply = [1, 4, 1, 0, 0, 0, 0, 0xfe];
    let mut cartridge = neutral_pads(1);
    let mut ram = issue_reply(&mut cartridge, &request, 0, 4, false);
    complete_reply(&mut cartridge, &mut ram, 6, &reply);

    let mut diagnostic = Si::default();
    let mut ram = issue_reply(&mut diagnostic, &request, 0, read_at, true);
    complete_reply(&mut diagnostic, &mut ram, read_at + 2, &reply);
}

#[test]
fn identify_and_reset_on_two_or_three_ports_use_the_fitted_service() {
    // libultra's osContSetCh can select two or three ports, which no cohort
    // covers, so these are model values without hardware brackets. The one-
    // and four-port rows fit 7,400 Count plus 10,750 per absent and 11,500
    // per responding port for INFO, and 7,200 plus 10,800 and 11,350 for
    // reset. Fresh totals add the 24,200-Count preparation, as in the
    // measured test above.
    let read_at = TIMED_UPLOAD_DONE + 2;
    for (command, two_ports, three_ports, one_port, four_ports) in [
        (
            0x00,
            &[53_100, 53_850, 54_600][..],
            &[63_850, 64_600, 65_350, 66_100][..],
            [42_300, 43_200],
            [74_600, 75_300, 76_000, 76_900],
        ),
        (
            0xff,
            &[53_000, 53_550, 54_100][..],
            &[63_800, 64_350, 64_900, 65_450][..],
            [42_100, 42_900],
            [74_600, 75_100, 75_700, 76_100],
        ),
    ] {
        // Each lies between the measured one- and four-port fresh totals
        // for the same number of responders.
        for (n, three) in three_ports.iter().enumerate() {
            assert!(*three < four_ports[n]);
            if let Some(two) = two_ports.get(n) {
                assert!(two < three);
                if let Some(one) = one_port.get(n) {
                    assert!(one < two);
                }
            }
        }
        for (ports, timing) in [(2, two_ports), (3, three_ports)] {
            for connected in 0_u8..16 {
                let responders = (connected & ((1 << ports) - 1)).count_ones() as usize;
                let fresh_count = timing[responders];
                let mut si = neutral_pads(connected);
                let commands = [command; 4];
                let (request, reply) = padded_status(&commands[..ports], connected);
                let mut ram = issue_reply(&mut si, &request, 0, read_at, true);
                complete_poll(
                    &mut si,
                    &mut ram,
                    TIMED_UPLOAD_DONE + 2 * fresh_count,
                    &reply,
                );
                assert_eq!(si.last_sample(), None);
            }
        }
    }
}

#[test]
fn identify_and_reset_outside_the_timed_shapes_keep_the_two_tick_interval() {
    let read_at = TIMED_UPLOAD_DONE + 2;
    for commands in [&[0, 0, 0, 0xff][..], &[0xff, 0], &[0, 0xff, 0]] {
        let mut si = neutral_pads(0x5);
        let (request, reply) = padded_status(commands, 0x5);
        let mut ram = issue_reply(&mut si, &request, 0, read_at, true);
        complete_reply(&mut si, &mut ram, read_at + 2, &reply);
        assert_eq!(si.last_sample(), None);
    }
}

#[test]
fn blocked_controller_read_only_adds_the_sticky_error_to_the_fingerprint() {
    let mut si = neutral_pads(1);
    let (request, _) = padded_poll(1, 1);
    let ram = issue_reply(&mut si, &request, 0, 6100, true);
    let encode = |si: &Si| {
        let mut bytes = Vec::new();
        si.encode_cartridge(&mut bytes);
        bytes
    };
    let mut expected = encode(&si);
    let beat = expected.split_off(expected.len() - 6);
    expected.extend(b"SDME\0");
    expected.extend(beat);
    assert!(si.write(
        4,
        0x7c0,
        GuestTime::from_ticks(7100),
        &ram,
        RdramMap::Linear(ram.len()),
        true
    ));
    assert_eq!(encode(&si), expected);
    assert_eq!(si.read(0x18), Some(9));
}
