// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

const READ: u32 = 0x4009_4800; // mfc0 t1, Count

fn crossing(jump: Option<usize>, gap: usize, store: bool, cold: bool, phase: u64) -> Machine {
    let target = jump.unwrap_or(8);
    let mut code = [0; 32];
    if jump.is_some() {
        code[6] = 0x0800_0400 | target as u32; // j target
    }
    code[7] = READ;
    code[target + gap] = if store {
        0xad09_0000 // sw t1, 0(t0)
    } else {
        0x0120_5025 // or t2, t1, zero
    };
    code[target + gap + 1] = 0x400c_4800; // mfc0 t4, Count
    code[target + gap + 2] = 0x0120_5825; // or t3, t1, zero
    let mut m = warm(&code);
    m.cpu.gpr[9] = 0x5555;
    m.cpu.time = GuestTime::from_ticks(phase);
    m.advance_tick(m.cpu.time, false);
    if cold {
        let at = VirtualAddress(ENTRY.0 + 4 * target as u64);
        m.icache
            .as_mut()
            .unwrap()
            .hit_invalidate(at, at.direct_physical(true).unwrap());
        assert_eq!(m.cached_kernel_instruction(at), None);
    }
    m
}

#[test]
fn hot_store_consumes_the_first_count_and_preserves_the_later_one() {
    // Accu64 CTR1, warm sequential HOT_STORE. Deltas from the last
    // pre-stamp in each Count half, independent of our stall constants.
    let code = [
        0x400a_4800, // mfc0 t2, Count
        0,
        READ,
        0xad09_0000, // sw t1, 0(t0)
        0x400c_4800, // mfc0 t4, Count
        0,
        0,
        0x0120_5825, // or t3, t1, zero
    ];
    for (phase, retained, closing) in [(0, 1, 2), (1, 2, 3)] {
        let mut m = warm(&code);
        m.cpu.time = GuestTime::from_ticks(phase);
        m.advance_tick(m.cpu.time, false);
        let mut ir = copy(&m);
        let request = budget(code.len() as u64);
        let report = m.run(request);
        assert_eq!(report.retired, request.instruction_budget);
        let line = m.dcache.as_ref().unwrap().hit(DATA, WORD).unwrap();
        let stored = u64::from(u32::from_be_bytes(line.read(WORD)));
        let before = m.cpu.gpr[10];
        assert_eq!(stored, before + 1);
        assert_eq!(m.cpu.gpr[11], before + retained);
        assert_eq!(m.cpu.gpr[12], before + closing);
        assert_eq!(ir.run_integer_ir(request).run, report);
        assert_eq!(ir.state_digest(), m.state_digest());
    }
}

#[test]
fn store_lookahead_requires_a_hot_independent_address_and_count_data() {
    for (read, store, watch) in [
        (0x4009_6000, 0xad09_0000, 0), // Status
        (0x4029_4800, 0xad09_0000, 0), // DMFC0 Count
        (0x4000_4800, 0xad00_0000, 0), // zero
        (READ, 0xad0a_0000, 0),        // unrelated SW
        (READ, 0xad2a_0000, 0),        // Count as base
        (READ, 0xad29_0000, 0),        // Count as base and data
        (READ, 0xfd09_0000, 0),        // SD
        (READ, 0xad09_0010, 0),        // nonresident line
        (READ, 0xad09_0002, 0),        // unaligned
        (READ, 0xad09_0000, 0x2001),   // watched
    ] {
        let mut m = warm(&[read, store]);
        // Even a base computed from Count would point to the hot line.
        let cop0 = m.cop0.as_mut().unwrap();
        cop0.count_offset = DATA.0 as u32;
        cop0.watch_lo = watch;
        m.cpu.time = GuestTime::from_ticks(1);
        m.advance_tick(m.cpu.time, false);
        assert_eq!(m.run(budget(1)).retired, 1);
        let stall = m.cpu_stall.unwrap();
        assert_eq!(stall.pending, 0, "{read:x} {store:x} {watch:x}");
        assert_eq!(stall.count_writeback, None);
        assert!(m.dcache.as_ref().unwrap().hit(DATA, WORD).is_some());
    }
}

#[test]
fn a_load_after_sw_uses_the_retained_count_for_the_data_port_wait() {
    for (initial, base, wait) in [(0x8000_1fff, DATA.0, 1), (0x8000_2000, DATA.0 + 1, 0)] {
        let mut m = warm(&[
            READ,
            0xad09_0000, // sw t1, 0(t0)
            0x8d2a_0000, // lw t2, 0(t1)
        ]);
        m.cpu.time = GuestTime::from_ticks(1);
        m.cop0.as_mut().unwrap().count_offset = initial;
        m.advance_tick(m.cpu.time, false);
        let mut ir = copy(&m);
        assert_eq!(m.run(budget(2)).retired, 2);
        let line = m.dcache.as_ref().unwrap().hit(DATA, WORD).unwrap();
        assert_eq!(u32::from_be_bytes(line.read(WORD)), initial);
        assert_eq!(m.cpu.gpr[9], base);
        // The first case now targets DATA, the second is unaligned.
        assert_eq!(m.cpu_stall.unwrap().pending, wait);
        assert_eq!(ir.run_integer_ir(budget(2)).run.retired, 2);
        assert_eq!(ir.state_digest(), m.state_digest());
    }
}

#[test]
fn mi_repeat_keeps_the_rejected_store_out_of_count_lookahead() {
    let mut m = warm(&[READ, 0xad09_0000]);
    m.mi = Some(Default::default());
    assert!(
        m.mi.as_mut()
            .unwrap()
            .write_word(PhysicalAddress(0x0430_0000), 0x100)
    );
    m.cpu.time = GuestTime::from_ticks(1);
    m.advance_tick(m.cpu.time, false);
    assert_eq!(m.run(budget(1)).retired, 1);
    let stall = m.cpu_stall.unwrap();
    assert_eq!(stall.pending, 0);
    assert_eq!(stall.count_writeback, None);
    assert_eq!(
        m.run(budget(1)).exit,
        ExecutionExit::UnsupportedAddress {
            address: DATA,
            access: Access::Store
        }
    );
    assert_eq!(m.cpu.time.ticks(), 2);
}

#[test]
fn a_hot_store_waits_across_events_and_serialized_restore() {
    for cut in [2, 3] {
        let mut m = warm(&[READ, 0xad09_0000, 0]); // sw t1, 0(t0)
        m.cpu.time = GuestTime::from_ticks(1);
        m.cop0.as_mut().unwrap().count_offset = u32::MAX;
        m.advance_tick(m.cpu.time, false);
        let mut ir = copy(&m);
        assert_eq!(ir.run_integer_ir(budget(2)).run.retired, 2);
        let at = GuestTime::from_ticks(cut);
        let part = m.run(RunRequest {
            event_at: Some(at),
            ..budget(2)
        });
        assert_eq!(part.exit, ExecutionExit::EventDue { at });
        assert_eq!(part.retired, 1);
        assert_eq!(m.cpu.gpr[9], u64::MAX);
        let stall = m.cpu_stall.unwrap();
        assert_eq!(u64::from(stall.pending), 3 - cut);
        assert_eq!(stall.count_writeback, Some(9));
        let saved = crate::Snapshot::from_bytes(&m.snapshot_bytes(), &m).unwrap();
        let mut restored = Machine::new(ENTRY);
        restored.restore(&saved);
        assert_eq!(restored.run(budget(1)).retired, 1);
        let line = restored.dcache.as_ref().unwrap().hit(DATA, WORD).unwrap();
        assert_eq!(line.read::<4>(WORD), [0xff; 4]);
        assert_eq!(restored.cpu.gpr[9], 0);
        assert_eq!(restored.cpu.time.ticks(), 4);
        assert_eq!(restored.state_digest(), ir.state_digest());
    }
}

#[test]
fn cold_successor_delays_both_count_samples() {
    // Accu64 UCP1 and CTR1. The enclosing penalty is already in
    // the first consumer, including a jump to the middle of a line.
    // Keep the existing 44-clock model separate from the placement.
    for jump in [None, Some(16), Some(20)] {
        for phase in [0, 1] {
            for (gap, store) in [(0, false), (1, false), (3, false), (0, true), (1, true)] {
                for cold in [false, true] {
                    let mut m = crossing(jump, gap, store, cold, phase);
                    let mut ir = copy(&m);
                    let request = budget(11 + gap as u64);
                    let report = m.run(request);
                    assert_eq!(report.retired, request.instruction_budget);
                    let early = if store {
                        let line = m.dcache.as_ref().unwrap().hit(DATA, WORD).unwrap();
                        u64::from(u32::from_be_bytes(line.read(WORD)))
                    } else {
                        m.cpu.gpr[10]
                    };
                    let sample = phase + 7 + if cold { 44 } else { 0 };
                    let interlock = u64::from(gap == 0);
                    let closing = sample + 2 + gap as u64 + interlock;
                    assert_eq!(early, sample / 2, "{jump:?} {gap} {store} {cold} {phase}");
                    assert_eq!(m.cpu.gpr[11], (sample + interlock) / 2);
                    assert_eq!(m.cpu.gpr[12], closing / 2);
                    assert_eq!(m.cpu.time.ticks(), closing + 2);
                    assert_eq!(ir.run_integer_ir(request).run, report);
                    assert_eq!(ir.state_digest(), m.state_digest());
                }
            }
        }
    }
}

#[test]
fn a_miss_on_the_read_itself_precedes_the_sample() {
    // NEC §§4.6.3 and 4.6.9 put the RF interlock before the CP0 read in DC.
    for phase in [0, 1] {
        let mut m = warm(&[READ, 0]);
        m.icache
            .as_mut()
            .unwrap()
            .hit_invalidate(ENTRY, PhysicalAddress(0x1000));
        m.cpu.time = GuestTime::from_ticks(phase);
        m.advance_tick(m.cpu.time, false);
        assert_eq!(m.run(budget(1)).retired, 1);
        assert_eq!(m.cpu.gpr[9], 22);
        assert_eq!(m.cpu.time.ticks(), 45 + phase);
        assert_eq!(m.cpu_stall.unwrap().pending, 0);
    }
}

#[test]
fn consecutive_misses_preserve_the_unissued_read_and_each_filled_line() {
    let mut m = crossing(None, 0, false, true, 0);
    m.cpu.pc = VirtualAddress(ENTRY.0 + 28);
    m.icache
        .as_mut()
        .unwrap()
        .hit_invalidate(ENTRY, PhysicalAddress(0x1000));
    let next = VirtualAddress(ENTRY.0 + 32);
    let random = m.cop0.as_ref().unwrap().tlb.read_word(1).unwrap();
    for tick in [1, 44, 45, 88] {
        let report = m.run(RunRequest {
            event_at: Some(GuestTime::from_ticks(tick)),
            ..budget(1)
        });
        assert_eq!(report.retired, 0);
        assert_eq!(m.cpu.time.ticks(), tick);
        assert_eq!(m.cpu.gpr[9], 0x5555);
        assert_eq!(m.cop0.as_ref().unwrap().tlb.read_word(1).unwrap(), random);
        assert_eq!(m.cached_kernel_instruction(m.cpu.pc), Some(READ));
        assert_eq!(m.cached_kernel_instruction(next).is_some(), tick > 44);
        // Writing backing RAM after either fill cannot change those instructions.
        m.ram[0x101c..0x1020].fill(0);
        if tick > 44 {
            m.ram[0x1020..0x1024].fill(0);
        }
        m = copy(&m);
    }
    assert_eq!(m.run_integer_ir(budget(2)).run.retired, 2);
    assert_eq!(m.cpu.gpr[10], 44);
    assert_eq!(m.cpu.time.ticks(), 91);
}

#[test]
fn a_cut_in_target_service_retains_the_unissued_slot() {
    for cut in [8, 23, 50, 51] {
        let mut m = crossing(Some(20), 0, false, true, 0);
        let mut control = copy(&m);
        let event_at = Some(GuestTime::from_ticks(cut));
        let report = m.run(RunRequest {
            event_at,
            ..budget(11)
        });
        assert_eq!(report.retired, 7);
        assert_eq!(m.cpu.time.ticks(), cut);
        assert_eq!(m.cpu.pc.0, ENTRY.0 + 28);
        assert_eq!(m.cpu.delay_slot.unwrap().resume_pc.0, ENTRY.0 + 80);
        assert_eq!(m.cpu_stall.unwrap().pending as u64, 51 - cut);
        assert_eq!(m.cpu.gpr[9], 0x5555);
        let bytes = m.snapshot_bytes();
        let saved = crate::Snapshot::from_bytes(&bytes, &m).unwrap();
        let mut resumed = Machine::new(ENTRY);
        resumed.restore(&saved);
        assert_eq!(resumed.run_integer_ir(budget(4)).run.retired, 4);
        assert_eq!(control.run(budget(11)).retired, 11);
        assert_eq!(resumed.state_digest(), control.state_digest());
        assert_eq!(resumed.cpu.gpr[10], 25);
        assert_eq!(resumed.cpu.gpr[11], 26);
    }
}

#[test]
fn timer_during_refill_preserves_the_count_destination() {
    // Model boundary, not a measured hardware EPC. Service completes,
    // then the interrupt gate is checked before issuing the slot.
    for compare in [4, 17, 25] {
        let mut m = crossing(Some(16), 0, false, true, 0);
        let c = m.cop0.as_mut().unwrap();
        c.status = 0x8001;
        c.compare = compare;
        let mut control = copy(&m);
        let report = m.run(budget(11));
        assert_eq!(report.exit, ExecutionExit::InterruptDelivered);
        assert_eq!(report.retired, 7);
        assert_eq!(m.cpu.time.ticks(), 51);
        assert_eq!(m.cpu.gpr[9], 0x5555);
        let c = m.cop0.as_ref().unwrap();
        assert_eq!(c.epc.0, ENTRY.0 + 24);
        assert_eq!(c.cause(false) & 0x8000_8000, 0x8000_8000);
        assert_eq!(report, control.run_integer_ir(budget(11)).run);
        assert_eq!(m.state_digest(), control.state_digest());
    }
}

#[test]
fn target_service_requires_a_supported_distinct_line() {
    // A fetch fault belongs to the target. Don't evict the slot or
    // perform a speculative uncached read to produce a Count value.
    for target in [
        ENTRY.0 + 0x4000,
        ENTRY.0 + 65,
        ENTRY.0 + 0x3000,
        0xffff_ffff_a000_1040,
        0x0040_1000,
    ] {
        let mut m = crossing(Some(16), 0, false, true, 0);
        assert_eq!(m.run(budget(7)).retired, 7);
        if target == ENTRY.0 + 0x4000 {
            let mut ram = vec![0; Machine::BASE_RDRAM_BYTES];
            ram[..m.ram.len()].copy_from_slice(&m.ram);
            m.ram = ram.into_boxed_slice();
        }
        m.cpu.delay_slot.as_mut().unwrap().resume_pc = VirtualAddress(target);
        let mut ir = copy(&m);
        assert_eq!(m.run(budget(1)), ir.run_integer_ir(budget(1)).run);
        assert_eq!(m.cpu.pc.0, target);
        assert_eq!(m.cpu.gpr[9], 3);
        assert_eq!(m.cpu.time.ticks(), 8);
        assert_eq!(m.cpu_stall.unwrap().pending, 0);
        assert_eq!(m.state_digest(), ir.state_digest());
    }
}

#[test]
fn a_stopped_read_cannot_consume_a_refill_or_sample_from_the_future() {
    let mut m = crossing(None, 0, false, true, 0);
    m.cpu.pc = VirtualAddress(ENTRY.0 + 28);
    let old = m.state_digest();
    let stop = RunRequest {
        stop_at: Some(m.cpu.pc),
        ..budget(1)
    };
    assert_eq!(m.run(stop).exit, ExecutionExit::ReachedPc);
    assert_eq!(m.state_digest(), old);

    m.cpu.time = GuestTime::from_ticks(u64::MAX - 9);
    m.advance_tick(m.cpu.time, false);
    let mut ir = copy(&m);
    let report = m.run(budget(1));
    assert_eq!(report.exit, ExecutionExit::RetirementExhausted);
    assert_eq!(report.retired, 0);
    assert_eq!(m.cpu.time.ticks(), u64::MAX);
    assert_eq!(m.cpu.gpr[9], 0x5555);
    assert_eq!(m.cpu_stall.unwrap().pending, 35);
    assert_eq!(ir.run_integer_ir(budget(1)).run, report);
    assert_eq!(m.state_digest(), ir.state_digest());
}

#[cfg(feature = "native-cpu")]
#[test]
fn a_native_entry_can_resume_a_paid_refill_across_a_count_wrap() {
    use crate::reference::native::NativeCpu;

    for phase in [0, 1] {
        let mut m = crossing(None, 0, false, true, phase);
        m.cop0.as_mut().unwrap().count_offset = u32::MAX - 24;
        let mut ir = copy(&m);
        let mut jit = NativeCpu::default();
        let cut = RunRequest {
            event_at: Some(GuestTime::from_ticks(phase + 18)),
            ..budget(11)
        };
        let report = m.run_native(cut, &mut jit);
        assert_eq!(report, ir.run_integer_ir(cut).run);
        assert_eq!(report.retired, 7);
        assert_eq!(m.cpu_stall.unwrap().pending, 33);
        assert_eq!(m.state_digest(), ir.state_digest());
        let mut resumed = copy(&m);
        for n in [1, 3] {
            let expected = ir.run_integer_ir(budget(n)).run;
            assert_eq!(m.run_native(budget(n), &mut jit), expected);
            assert_eq!(
                resumed.run_native(budget(n), &mut NativeCpu::default()),
                expected
            );
            assert_eq!(m.state_digest(), ir.state_digest());
            assert_eq!(resumed.state_digest(), ir.state_digest());
        }
        assert_eq!(m.cpu.gpr[10], phase);
        assert_eq!(m.cpu.gpr[11], 1);
    }
}

#[test]
fn a_stored_stamp_before_eret_trails_the_resumed_read_as_on_hardware() {
    // Accu64 SED1 handler tail: the stored pre-ERET Count and the first
    // read after ERET differ by 2-3 Count across issue phases.
    let code = [
        READ,
        0xad09_0000, // sw t1, 0(t0)
        0x4200_0018, // eret
        0,
        0x400a_4800, // mfc0 t2, Count
    ];
    let mut seen = Vec::new();
    for phase in 0..2 {
        let mut m = warm(&code);
        let cop0 = m.cop0.as_mut().unwrap();
        cop0.status = 0x2; // EXL
        cop0.epc = VirtualAddress(ENTRY.0 + 16);
        m.cpu.time = GuestTime::from_ticks(phase);
        m.advance_tick(m.cpu.time, false);
        let mut ir = copy(&m);
        let request = budget(4);
        let report = m.run(request);
        assert_eq!(report.retired, 4);
        let line = m.dcache.as_ref().unwrap().hit(DATA, WORD).unwrap();
        let stored = u64::from(u32::from_be_bytes(line.read(WORD)));
        seen.push(m.cpu.gpr[10] - stored);
        assert_eq!(ir.run_integer_ir(request).run, report);
        assert_eq!(ir.state_digest(), m.state_digest());
    }
    seen.sort_unstable();
    assert_eq!(seen, [2, 3]);
}
