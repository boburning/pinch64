// SPDX-License-Identifier: GPL-3.0-or-later

//! Misses inside native CPU blocks fill their lines as stepping would.

use super::{LOOP_PC, NativeCpu, PhysicalAddress, boot_payload_at, budget, copy};

// Loads walk 16 KiB, twice the D-cache, from physical 1 MiB. Stores go
// 24 KiB higher, to the indices of loads 8 KiB ahead. So loads replace
// clean and dirty lines, and stores replace clean ones.
const LOADS: u32 = 0x0010_0000;
const SETUP: [u32; 8] = [
    0x3c10_8010, // lui s0, 0x8010
    0x0000_5025, // or t2, zero, zero
    0x0000_4825, // or t1, zero, zero
    0x3c11_8000, // lui s1, 0x8000
    0x3631_3000, // ori s1, s1, 0x3000
    0x0000_4025, // or t0, zero, zero
    0x3c1f_8000, // lui ra, 0x8000
    0x37ff_0420, // ori ra, ra, 0x420: the first body word
];

struct Layout {
    name: &'static str,
    body: &'static [u32],
    // Whether blocks must serve some misses.
    fills: bool,
    // The least native retirement over the whole comparison.
    native: u64,
}

const LAYOUTS: [Layout; 3] = [
    Layout {
        name: "load and store misses",
        body: &[
            0x020a_2021, // loop: addu a0, s0, t2
            0x8c88_0000, // lw t0, 0(a0)
            0x0128_4821, // addu t1, t1, t0
            0xac89_6000, // sw t1, 0x6000(a0)
            0x254a_0010, // addiu t2, t2, 16
            0x314a_3ff0, // andi t2, t2, 0x3ff0
            0x1000_fff9, // b loop
            0,
        ],
        fills: true,
        native: 100_000,
    },
    // Accu64 IRB1: stepping charges a refill before an independent SW
    // to another resident line, which a block cannot see beyond the LW.
    Layout {
        name: "load miss before a resident store",
        body: &[
            0x020a_2021, // loop: addu a0, s0, t2
            0x8c88_0000, // lw t0, 0(a0)
            0xae29_0000, // sw t1, 0(s1)
            0x0128_4821, // addu t1, t1, t0
            0x254a_0010, // addiu t2, t2, 16
            0x314a_3ff0, // andi t2, t2, 0x3ff0
            0x1000_fff9, // b loop
            0,
        ],
        fills: false,
        native: 100_000,
    },
    // A fill in the final slot is still owed when a run ends after it,
    // and the next pass's first word consumes the loaded byte.
    Layout {
        name: "byte miss in the slot",
        body: &[
            0x0128_4821, // loop: addu t1, t1, t0
            0x020a_2021, // addu a0, s0, t2
            0x254a_0010, // addiu t2, t2, 16
            0x314a_3ff0, // andi t2, t2, 0x3ff0
            0xac89_6000, // sw t1, 0x6000(a0)
            0x1000_fffa, // b loop
            0x9088_0000, // lbu t0, 0(a0)
            0,
        ],
        fills: true,
        native: 100_000,
    },
];

// Run `layout` natively and by reference, comparing after requests that
// end at each position of a pass. Return the native statistics.
fn compare(layout: &Layout, scanout: bool) -> crate::NativeCpuStats {
    let payload: Vec<u32> = SETUP.iter().chain(layout.body).copied().collect();
    let mut native = boot_payload_at(&payload, LOOP_PC);
    for offset in (0..0x4000).step_by(4) {
        let word = 0x0101_0101_u32.wrapping_mul(offset + 1);
        for (i, byte) in word.to_be_bytes().into_iter().enumerate() {
            native
                .record_test_write(PhysicalAddress(LOADS + offset + i as u32), byte)
                .unwrap();
        }
    }
    if scanout {
        // An active 16-bit picture: its reads change RDRAM rows between
        // line services.
        let mut vi = crate::vi::Vi::cartridge(false);
        for (register, value) in [
            (1, 0x0010_8000),
            (2, 320),
            (6, 525),
            (7, 3093),
            (8, 3093),
            (9, 0x006c_02ec),
            (10, 0x0002_01fe),
            (12, 0x200),
            (13, 0x400),
            (0, 2),
        ] {
            vi.write(register, value);
        }
        native.vi = Some(vi);
        native.device_deadlines = native.next_device_deadlines();
    }
    let mut reference = copy(&native);
    let mut engine = NativeCpu::default();
    // Warm the blocks, end requests at each position of a pass, then
    // compare after several more walks.
    for count in [40_000].into_iter().chain(1..=16).chain([120_000, 3]) {
        let ran = native.run_native(budget(count), &mut engine);
        assert_eq!(reference.run(budget(count)), ran, "{}", layout.name);
        assert_eq!(native.cpu.time, reference.cpu.time, "{}", layout.name);
        assert_eq!(native.cpu_stall, reference.cpu_stall, "{}", layout.name);
        assert_eq!(
            native.state_digest(),
            reference.state_digest(),
            "{}",
            layout.name
        );
    }
    let stats = engine.stats();
    assert!(stats.retired > layout.native, "{}: {stats:?}", layout.name);
    stats
}

#[test]
fn block_misses_fill_lines_with_the_stepping_clocks() {
    for layout in &LAYOUTS {
        let stats = compare(layout, false);
        if layout.fills {
            assert!(stats.data_fills > 1_000, "{}: {stats:?}", layout.name);
        }
    }
}

/// Runs apply VI scanout reads to the RDRAM row history only at their
/// end, so a fill must not issue after one falls due.
#[test]
fn block_fills_stop_before_a_video_read() {
    let walk = Layout {
        name: "load misses during scanout",
        body: &[
            0x020a_2021, // loop: addu a0, s0, t2
            0x8c88_0000, // lw t0, 0(a0)
            0x0128_4821, // addu t1, t1, t0
            0x254a_0010, // addiu t2, t2, 16
            0x314a_3ff0, // andi t2, t2, 0x3ff0
            0x1000_fffa, // b loop
            0,
            0,
        ],
        fills: true,
        native: 100_000,
    };
    let stats = compare(&walk, true);
    assert!(stats.data_fills > 1_000, "{stats:?}");
}

/// A miss on a guard's cold side fills inside the alternate span, timed
/// by that path's own retirements and clocks.
#[test]
fn block_fills_inside_an_alternate_span() {
    use crate::reference::native::ALTERNATE_EXITS;
    use std::cell::Cell;

    let cold = Layout {
        name: "load miss on the cold side of a guard",
        // Both sides return to the loop through ra, which the setup
        // points there. So the block at the loop does not repeat and
        // holds the cold side as an alternate that ends at its return.
        body: &[
            0x020a_2021, // loop: addu a0, s0, t2
            0x314b_0030, // andi t3, t2, 0x30
            0x254a_0010, // addiu t2, t2, 16
            0x314a_3ff0, // andi t2, t2, 0x3ff0
            0x1160_0003, // beq t3, zero, cold
            0,
            0x03e0_0008, // jr ra
            0x0128_4821, // addu t1, t1, t0
            0x8c88_0000, // cold: lw t0, 0(a0)
            0x03e0_0008, // jr ra
            0,
        ],
        fills: true,
        native: 80_000,
    };
    let before = ALTERNATE_EXITS.with(Cell::get);
    let stats = compare(&cold, false);
    assert!(
        ALTERNATE_EXITS.with(Cell::get) - before > 1_000,
        "{stats:?}"
    );
    assert!(stats.data_fills > 1_000, "{stats:?}");
}

/// One block holds a whole function: both sides of a decision merge,
/// and an inner loop branches back to a word inside the block. Every
/// request length matches stepping.
#[test]
fn a_block_merges_a_decision_and_loops_inside_a_function() {
    let function = Layout {
        name: "merge and inner loop",
        body: &[
            0x020a_2021, // function: addu a0, s0, t2
            0x314b_0010, // andi t3, t2, 0x10
            0x1160_0004, // beq t3, zero, other
            0,
            0x2529_0001, // addiu t1, t1, 1
            0x1000_0002, // b merge
            0,
            0x2529_0003, // other: addiu t1, t1, 3
            0x240c_0004, // merge: addiu t4, zero, 4
            0x258c_ffff, // inner: addiu t4, t4, -1
            0x1580_fffe, // bnez t4, inner
            0x012c_4821, // addu t1, t1, t4
            0x254a_0010, // addiu t2, t2, 16
            0x314a_3ff0, // andi t2, t2, 0x3ff0
            0x03e0_0008, // jr ra: back to the function
            0,
        ],
        fills: false,
        native: 100_000,
    };
    // After warming, one entry runs either side, all four inner passes
    // and the return. The loop region at the inner backedge runs only
    // before the block compiles.
    let stats = compare(&function, false);
    assert_eq!(stats.compiled_regions, 2, "{stats:?}");
    assert!(stats.side_exits < 10, "{stats:?}");
}

/// A repeating block's annulled slots adjust its counts on every pass.
/// Requests of any length match stepping. Events bound the passes here,
/// below the cap that keeps those adjustments within 16 bits.
#[test]
fn a_repeating_block_annuls_its_likely_slot_on_many_passes() {
    let payload: Vec<u32> = SETUP
        .iter()
        .chain(&[
            0x254a_0010, // loop: addiu t2, t2, 16
            0x5151_0002, // beql t2, s1, skip: never taken
            0x2529_0001, // addiu t1, t1, 1, annulled
            0x314a_3ff0, // skip: andi t2, t2, 0x3ff0
            0x1000_fffb, // b loop
            0,
        ])
        .copied()
        .collect();
    let mut native = boot_payload_at(&payload, LOOP_PC);
    let mut reference = copy(&native);
    let mut engine = NativeCpu::default();
    for count in [40_000, 400_000, 3] {
        let ran = native.run_native(budget(count), &mut engine);
        assert_eq!(ran.retired, count);
        assert_eq!(reference.run(budget(count)), ran);
        assert_eq!(native.cpu.time, reference.cpu.time);
        assert_eq!(native.cpu_stall, reference.cpu_stall);
        assert_eq!(native.state_digest(), reference.state_digest());
    }
    assert!(engine.stats().iterations > 50_000, "{:?}", engine.stats());
}

/// A likely loop whose slot loads stays in one block: the annulled exit
/// continues past the loop, and the taken side rejoins the loop head,
/// which does not wait for the loaded value.
#[test]
fn a_block_runs_a_likely_loop_with_a_load_in_its_slot() {
    let function = Layout {
        name: "likely loop with a slot load",
        body: &[
            0x240c_0003, // function: addiu t4, zero, 3
            0x020a_2021, // inner: addu a0, s0, t2
            0x258c_ffff, // addiu t4, t4, -1
            0x254a_0010, // addiu t2, t2, 16
            0x5580_fffc, // bnel t4, zero, inner
            0x8c88_0000, // lw t0, 0(a0)
            0x314a_3ff0, // andi t2, t2, 0x3ff0
            0x0128_4821, // addu t1, t1, t0
            0x03e0_0008, // jr ra: back to the function
            0,
        ],
        fills: false,
        native: 100_000,
    };
    // A slot load that the block cannot serve still leaves it there.
    let stats = compare(&function, false);
    assert!(
        stats.retired > 9 * (stats.entries - stats.side_exits),
        "{stats:?}"
    );
}

/// The taken side rejoins just before an uncached LW. Its branch
/// slot filled a line, but nothing has issued since the fill.
#[test]
fn rejoined_fill_waits_when_the_target_refuses() {
    check_rejoined_fill(0x1000_fffb, 6, 19, 41); // b load
}

/// Rejoin one word earlier. The ADDIU already paid the same wait.
#[test]
fn rejoined_fill_is_paid_by_the_first_target_word() {
    check_rejoined_fill(0x1000_fffa, 7, 27, 0); // b add
}

fn check_rejoined_fill(jump: u32, retired: u64, t3: u64, pending: u32) {
    use super::{ExecutionExit, GuestTime, Machine, RunReport, RunRequest, VirtualAddress};
    use crate::reference::native::COUNTED_REJOINS;
    use std::cell::Cell;

    let mut payload = SETUP.to_vec();
    payload.extend([
        0x240b_0001, // loop: addiu t3, zero, 1
        0x5540_0006, // bnel t2, zero, other
        0x256b_0002, // addiu t3, t3, 2
        0x256b_0004, // addiu t3, t3, 4
        0x256b_0008, // add: addiu t3, t3, 8
        0x8e29_0000, // load: lw t1, 0(s1)
        0x03e0_0008, // jr ra
        0,
        0x256b_0010, // other: addiu t3, t3, 16
        jump,
        0x9208_0000, // lbu t0, 0(s0)
    ]);
    let mut native = boot_payload_at(&payload, LOOP_PC);
    // Warm both instruction lines without touching LOADS. Then compile
    // the loop on its seven-word path with the likely slot annulled.
    let cold = native.cpu.gpr[16];
    native.cpu.gpr[16] = native.cpu.gpr[17];
    native.cpu.gpr[10] = 1;
    assert_eq!(native.run(budget(retired + 3)).retired, retired + 3);
    native.cpu.gpr[10] = 0;
    let mut engine = NativeCpu::default();
    let warm = 7 * 8192;
    assert_eq!(native.run_native(budget(warm), &mut engine).retired, warm);
    assert_eq!(native.cpu.pc, LOOP_PC);
    assert_eq!(native.cpu_stall.unwrap().pending, 0);

    // With no known row or active picture, the isolated LBU miss
    // owes 41 clocks. Write behind the warm line at s1 so only the
    // uncached retry sees the new word.
    native
        .store_for_host(PhysicalAddress(LOADS), &[0xa5], false)
        .unwrap();
    native
        .store_for_host(PhysicalAddress(0x3000), &[1, 2, 3, 4], false)
        .unwrap();
    native.ri.as_mut().unwrap().forget_read_rows();
    native.cpu.gpr[16] = cold;
    native.cpu.gpr[17] |= 0x2000_0000;
    native.cpu.gpr[10] = 1;
    native.cpu.gpr[9] = 99;

    let mut reference = copy(&native);
    let mut stepped = copy(&native);
    let mut compare = |machine: &Machine, request, expected| {
        assert_eq!(reference.run(request), expected);
        let ir = stepped.run_integer_ir(request);
        assert_eq!(ir.run, expected);
        let digest = reference.state_digest();
        assert_eq!(machine.state_digest(), digest);
        assert_eq!(stepped.state_digest(), digest);
        ir.ir_retired
    };

    let start = native.cpu.time.ticks();
    let before = engine.stats();
    let rejoins = COUNTED_REJOINS.with(Cell::get);
    assert_eq!(
        native.run_native_block(&budget(100), 0, &mut engine),
        Some((retired, None))
    );
    let after = engine.stats();
    assert_eq!(COUNTED_REJOINS.with(Cell::get), rejoins + 1);
    assert_eq!(after.retired - before.retired, retired);
    assert_eq!(after.data_fills - before.data_fills, 1);
    assert_eq!(after.byte_reads - before.byte_reads, 1);
    assert_eq!(after.reads, before.reads);
    assert_eq!(after.data_guard - before.data_guard, 1);
    assert_eq!(native.cpu.pc, VirtualAddress(LOOP_PC.0 + 20));
    assert_eq!(native.cpu.delay_slot, None);
    assert_eq!(&native.cpu.gpr[8..12], &[0xa5, 99, 1, t3]);
    assert_eq!(native.cpu_stall.unwrap().pending, pending);
    let ready = start + retired + 41;
    assert_eq!(native.cpu.time.ticks(), ready - u64::from(pending));
    let expected = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired,
    };
    assert!(compare(&native, budget(retired), expected) > 0);

    if pending != 0 {
        // Stop one tick into the wait, restore from bytes and stop again
        // exactly when LW can issue. Both controls continue uninterrupted.
        for remaining in [40, 0] {
            let at = GuestTime::from_ticks(ready - u64::from(remaining));
            let request = RunRequest {
                event_at: Some(at),
                ..budget(1)
            };
            let event = native.run_native(request, &mut engine);
            assert_eq!(
                event,
                RunReport {
                    exit: ExecutionExit::EventDue { at },
                    retired: 0
                }
            );
            assert_eq!(native.cpu.time, at);
            assert_eq!(native.cpu_stall.unwrap().pending, remaining);
            compare(&native, request, event);
            if remaining != 0 {
                let state = crate::Snapshot::from_bytes(&native.snapshot_bytes(), &native).unwrap();
                let mut restored = Machine::new(VirtualAddress(0));
                restored.restore_owned(state);
                assert_eq!(restored.state_digest(), native.state_digest());
                native = restored;
            }
        }
    }

    // The refused LW alone retires. Its idle uncached word read in
    // a different bank leaves another 31 clocks before the JR.
    let retry = native.run_native(budget(1), &mut engine);
    assert_eq!(
        retry,
        RunReport {
            retired: 1,
            ..expected
        }
    );
    assert_eq!(native.cpu.pc, VirtualAddress(LOOP_PC.0 + 24));
    assert_eq!(native.cpu.gpr[9], 0x0102_0304);
    assert_eq!(native.cpu.time.ticks(), ready + 1);
    assert_eq!(native.cpu_stall.unwrap().pending, 31);
    compare(&native, budget(1), retry);
}
