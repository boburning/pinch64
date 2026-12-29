// SPDX-License-Identifier: GPL-3.0-or-later

//! Compare real cartridge boundaries. Exercise both C and reference exits
//! and use the ordinary engine as an independent scheduler control.

use super::{
    CODE, CartridgeCpu, ExecutionExit, GUEST, GuestTime, PhysicalAddress, boot, budget, cartridge,
    exact, mapping_program, payload, position::at, stopped, until,
};
use pinch64_hybrid_machine::{RegisterDifference, ReplayCheckpoint};

fn point(c: &CartridgeCpu) -> ReplayCheckpoint {
    let point = c.replay_checkpoint().unwrap();
    assert_eq!(point.position(), c.position());
    point
}

fn change(name: &str, expected: Option<u64>, observed: u64) -> RegisterDifference {
    RegisterDifference {
        name: name.to_owned(),
        expected,
        observed: Some(observed),
    }
}

#[test]
fn takeover_and_a_restored_call_slot_bound_the_comparison() {
    let mut c = CartridgeCpu::request(boot(GUEST)).unwrap();
    assert!(c.replay_checkpoint().is_none());
    assert_eq!(c.run_to_field(1).exit, ExecutionExit::BudgetExhausted);
    assert!(c.replay_checkpoint().is_none());

    let mut writer = payload(GUEST);
    assert_eq!(writer.run(budget(5)).retired, 5);
    let before = point(&writer);
    let link = writer.observe_cpu().register(31);
    assert_eq!(writer.run(budget(1)).retired, 1);
    let slot = point(&writer);
    let diff = before.compare(&slot).unwrap_err();
    assert_eq!(diff.expected_position, at(5, 0));
    assert_eq!(diff.observed_position, at(6, 0));
    assert!(diff.rdram_page_offsets.is_empty());
    for expected in [
        change("branch pc", None, CODE + 20),
        change("resume pc", None, CODE + 32),
        change("pc", Some(CODE + 20), CODE + 24),
        change("r31", link, CODE + 28),
    ] {
        assert!(diff.registers.contains(&expected), "{diff:?}");
    }
    let bytes = writer.snapshot_bytes().unwrap();
    assert_eq!(writer.run(budget(100)), stopped(3));
    let end = point(&writer);
    assert_eq!(
        slot.compare(&end).unwrap_err().rdram_page_offsets,
        [0x20000]
    );
    c.restore(&bytes).unwrap();
    assert_eq!(c.stats().retired, 0);
    slot.compare(&point(&c)).unwrap();
    assert_eq!(c.run_to_field(100), stopped(3));
    end.compare(&point(&c)).unwrap();
    c.reset(boot(GUEST)).unwrap();
    assert!(c.replay_checkpoint().is_none());
}

#[test]
fn a_tlb_remap_and_a_slot_fault_have_separate_evidence() {
    let mut c = payload(&mapping_program());
    let log = super::bus::record(&mut c);
    assert_eq!(c.run(budget(17)).retired, 17);
    // EntryLo0 has changed, but the translation is still the old one.
    let staged = point(&c);
    assert!(c.checkpoint_bus_log());
    assert_eq!(c.run(budget(1)).retired, 1);
    let installed = point(&c);
    assert!(c.checkpoint_bus_log());
    let changes = staged.compare(&installed).unwrap_err();
    assert!(
        changes
            .registers
            .contains(&change("entry 0 lo0", Some(0x812), 0x896))
    );
    assert!(
        !changes
            .registers
            .iter()
            .any(|r| r.name.starts_with("staged "))
    );
    assert!(changes.rdram_page_offsets.is_empty());
    assert!(matches!(
        c.run(budget(100)).exit,
        ExecutionExit::TlbFaultDelivered { .. }
    ));
    let fault = point(&c);
    let (id, _, _) = super::bus::finish(&mut c, log);
    assert_eq!((id.checkpoints, id.at), (3, at(25, 1)));
    let changes = installed.compare(&fault).unwrap_err();
    assert_eq!(changes.expected_position, at(18, 0));
    assert_eq!(changes.observed_position, at(25, 1));
    assert_eq!(changes.rdram_page_offsets, [0x22000]);
    for (name, value) in [
        ("Cause", 0x8000_0004),
        ("EPC", CODE + 96),
        ("BadVAddr", 0x0020_0000),
        ("entry 0 lo0", 0x892),
        ("staged entry lo0", 0x892),
    ] {
        assert!(
            changes
                .registers
                .iter()
                .any(|r| r.name == name && r.observed == Some(value)),
            "{changes:?}"
        );
    }
}

#[test]
fn a_count_write_and_load_link_survive_a_pause() {
    let mut c = payload(&[
        0x3c08_8002,
        0x2409_0025,
        0x4089_4800, // MTC0 t1, Count
        0xc110_0130, // LL s0, 0x130(t0)
        0x2410_005a,
        0xe110_0130, // SC s0, 0x130(t0)
        super::STOP,
    ]);
    assert_eq!(c.run(budget(2)).retired, 2);
    let before = point(&c);
    let issue = c.observe_cpu().time.ticks();
    let log = super::bus::record(&mut c);
    assert_eq!(c.run(budget(2)).retired, 2);
    let linked = point(&c);
    assert!(c.checkpoint_bus_log());
    let diff = before.compare(&linked).unwrap_err();
    assert!(diff.rdram_page_offsets.is_empty());
    // First Count increment at issue + 4, two ticks after the new
    // divider origin. LLAddr holds bits 31:4 of physical 0x20130.
    for (name, value) in [
        ("Count offset", 37),
        ("Count origin", issue + 2),
        ("LLbit", 1),
        ("LLAddr", 0x2013),
    ] {
        assert!(
            diff.registers
                .iter()
                .any(|r| r.name == name && r.observed == Some(value)),
            "{diff:?}"
        );
    }
    let saved = c.snapshot_bytes().unwrap();
    for _ in 0..2 {
        linked.compare(&point(&c)).unwrap();
        assert_eq!(c.run(budget(8)), stopped(2));
        assert_eq!(c.observe_cpu().register(16), Some(1));
        assert_eq!(c.observe_word(PhysicalAddress(0x20130)), Some(0x5a));
        assert_eq!(
            linked.compare(&point(&c)).unwrap_err().rdram_page_offsets,
            [0x20000]
        );
        c.restore(&saved).unwrap();
    }
    let (id, _, _) = super::bus::finish(&mut c, log);
    assert_eq!((id.starts, id.checkpoints), (3, 4));
}

#[test]
fn chip_selection_changes_the_bus_address_but_keeps_the_backing_offset() {
    let words = [
        0x3c08_a020,
        0x3c09_1234,
        0xad09_0000, // Mark the start of chip 1.
        0x3c08_a3f0,
        0x3c09_1800,
        0xad09_0804, // DeviceId 2 -> 6, ahead of chip 3 if installed.
        0x3c08_a060,
        0xad09_0000, // Reach the same bytes through the new address.
        super::STOP,
    ];
    let old = PhysicalAddress(0x20_0000);
    let new = PhysicalAddress(0x60_0000);
    for expanded in [false, true] {
        let mut m = boot(&words);
        if expanded {
            m.install_expansion_pak().unwrap();
        }
        assert_eq!(m.run(until(CODE)).exit, ExecutionExit::ReachedPc);
        let mut c = CartridgeCpu::request(m).unwrap();
        assert_eq!(c.run(budget(3)).retired, 3);
        assert_eq!(c.observe_word(old), Some(0x1234_0000));
        assert_eq!(c.observe_word(new), expanded.then_some(0));
        let marked = point(&c);
        assert_eq!(c.run(budget(4)).retired, 4);
        assert_eq!(c.observe_word(old), None);
        assert_eq!(c.observe_word(new), Some(0x1234_0000));
        let moved = point(&c);
        assert!(
            marked
                .compare(&moved)
                .unwrap_err()
                .rdram_page_offsets
                .is_empty()
        );
        assert_eq!(c.run(budget(1)).retired, 1);
        assert_eq!(c.observe_word(new), Some(0x1800_0000));
        assert_eq!(
            moved.compare(&point(&c)).unwrap_err().rdram_page_offsets,
            [0x20_0000]
        );
    }
}

// Four 64-clock lines per progressive NTSC field. Start the active image
// on line two, then count completed laps in s0. No idle skipping.
const VIDEO: &[u32] = &[
    0x3c08_a440,
    0xad00_0000, // VI, blank
    0x2409_0007,
    0xad09_0018, // V_SYNC
    0x2409_003f,
    0xad09_001c, // H_SYNC
    0x2409_0040,
    0xad09_0020, // H_SYNC_LEAP, pattern zero
    0x3c09_0004,
    0x3529_0008,
    0xad09_0028, // V_VIDEO
    0x2409_0002,
    0xad09_0000, // enable
    0x2610_0001,
    0x1000_fffe,
    0,
];

#[test]
fn active_fields_match_across_request_sizes_and_rewind() {
    let mut full = payload(VIDEO);
    let mut m = boot(VIDEO);
    assert_eq!(m.run(until(CODE)).exit, ExecutionExit::ReachedPc);
    let mut split = CartridgeCpu::request_with_rsp(m).unwrap();
    let log = super::bus::record(&mut split);
    let mut ordinary = exact::Machine::start_cartridge_ipl3(
        exact::CartridgeImage::from_bytes(cartridge(VIDEO)).unwrap(),
    )
    .unwrap();
    assert_eq!(
        ordinary
            .run(exact::RunRequest {
                stop_at: Some(exact::VirtualAddress(CODE)),
                instruction_budget: 10_000_000,
                event_at: None,
            })
            .exit,
        exact::ExecutionExit::ReachedPc
    );
    ordinary.set_engine(exact::Engine::Fast);
    for c in [&mut full, &mut split] {
        assert_eq!(c.run_to_field(12).exit, ExecutionExit::BudgetExhausted);
        assert_eq!(c.observe_cpu().pc.0, CODE + 48);
    }
    assert_eq!(
        ordinary.run_to_field(12).unwrap().exit,
        exact::ExecutionExit::BudgetExhausted
    );
    let origin = full.observe_cpu().time.ticks() * 48_681_818 / 93_750_000;
    // A long request spanning VI enable can still be headed for the
    // previous blank deadline. Check that case against the ordinary core.
    let saved = full.snapshot_bytes().unwrap();
    let previous = ordinary.snapshot();
    let control = ordinary.run_to_field(1000).unwrap();
    let exact::ExecutionExit::EventDue { at: event } = control.exit else {
        panic!("{control:?}");
    };
    let crossing = full.run_to_field(1000);
    assert_eq!(
        crossing.exit,
        ExecutionExit::EventDue {
            at: GuestTime::from_ticks(event.ticks())
        }
    );
    assert_eq!(crossing.retired, control.retired);
    assert_eq!(full.state_digest(), ordinary.state_digest());
    full.restore(&saved).unwrap();
    ordinary.restore(&previous);

    // Start every request schedule with the same active VI, just after
    // the enabling store. Now predict each edge from the programmed lines.
    for c in [&mut full, &mut split] {
        assert_eq!(c.run_to_field(1).exit, ExecutionExit::BudgetExhausted);
    }
    assert_eq!(
        ordinary.run_to_field(1).unwrap().exit,
        exact::ExecutionExit::BudgetExhausted
    );
    let start = split.snapshot_bytes().unwrap();
    let mut retired = 13;
    for field in 0..3 {
        let tick = ((origin + (2 + 4 * field) * 64) * 93_750_000).div_ceil(48_681_818);
        let control = ordinary.run_to_field(1000).unwrap();
        assert_eq!(
            control.exit,
            exact::ExecutionExit::EventDue {
                at: exact::GuestTime::from_ticks(tick)
            }
        );
        let expected = full.run_to_field(1000);
        assert_eq!(
            expected.exit,
            ExecutionExit::EventDue {
                at: GuestTime::from_ticks(tick)
            }
        );
        assert_eq!(expected.retired, control.retired);
        retired += control.retired;
        let mut used = 0;
        loop {
            let part = split.run_to_field(19);
            used += part.retired;
            assert!(used <= expected.retired);
            if part.exit != ExecutionExit::BudgetExhausted {
                assert_eq!(part.exit, expected.exit);
                break;
            }
            assert!(part.retired >= 19);
        }
        assert_eq!(used, expected.retired);
        assert!(split.checkpoint_bus_log());
        let boundary = point(&full);
        assert_eq!(boundary.position(), at(retired, 0));
        boundary.compare(&point(&split)).unwrap();
        assert_eq!(full.state_digest(), ordinary.state_digest());
        assert_eq!(split.state_digest(), ordinary.state_digest());
    }
    split.restore(&start).unwrap();
    for _ in 0..3 {
        assert!(matches!(
            split.run_to_field(1000).exit,
            ExecutionExit::EventDue { .. }
        ));
        assert!(split.checkpoint_bus_log());
    }
    point(&full).compare(&point(&split)).unwrap();
    let (id, _, _) = super::bus::finish(&mut split, log);
    assert_eq!((id.starts, id.checkpoints, id.at), (2, 8, at(retired, 0)));
}
