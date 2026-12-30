// SPDX-License-Identifier: GPL-3.0-or-later

//! Exact cuts in the inferred DMEM arbitration model. See
//! sp_dma_timing for the separate console-derived contrasts.

use super::*;
use crate::GuestTime;

const LW: u32 = 0x8d09_0000; // lw t1,0(t0)
const DMEM: u32 = 0x0400_0000;
const STATUS: u32 = 0x0404_0010;

fn read(m: &Machine, offset: u32) -> u32 {
    m.rsp
        .as_ref()
        .unwrap()
        .read_local_word(PhysicalAddress(DMEM + offset))
        .unwrap()
}

fn busy_full(m: &mut Machine) -> u32 {
    m.rsp
        .as_mut()
        .unwrap()
        .read_reg(PhysicalAddress(STATUS))
        .unwrap()
        & 12
}

fn transfer(m: &mut Machine, from: u32, local: u32, length: u32, port: u32) {
    let sp = m.rsp.as_mut().unwrap();
    for (offset, value) in [(0, local), (4, from), (port, length)] {
        assert!(sp.write_reg(PhysicalAddress(0x0404_0000 + offset), value));
    }
}

fn queued(load: u32) -> Machine {
    started(load, true)
}

fn ready(load: u32) -> Machine {
    let mut m = stall_probe(CACHED_CODE, &[0, 0, load, 0x252a_0001]); // addiu t2,t1,1
    m.cpu.gpr[8] = 0xffff_ffff_a400_043c;
    m.cpu.gpr[9] = 17;
    assert_eq!(run_probe(&mut m, 2).retired, 2); // warm the CPU line
    m.ram[0x203c..0x2040].copy_from_slice(&0x89ab_cdef_u32.to_be_bytes());
    m.ram[0x303c..0x3040].copy_from_slice(&0x4365_87a9_u32.to_be_bytes());
    assert!(
        m.rsp
            .as_mut()
            .unwrap()
            .write_local_word(PhysicalAddress(DMEM + 0x43c), 0x1111_2222)
    );
    m
}

fn started(load: u32, queue: bool) -> Machine {
    let mut m = ready(load);
    transfer(&mut m, 0x2000, 0x400, 63, 8);
    if queue {
        transfer(&mut m, 0x3000, 0x400, 63, 8);
    }
    // Make the load the first instruction after beat one at +25.
    m.cpu_stall.as_mut().unwrap().pending = 25;
    m
}

#[test]
fn a_retire_record_counts_a_held_load_once_when_it_retires() {
    let mut m = queued(LW);
    m.enable_retire_record();
    let start = m.cpu.time.ticks();
    // The request ends on the load, which waited for the DMA's last beat.
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    assert_eq!(m.cpu.time.ticks(), start + 39);
    assert_eq!(m.cpu.gpr[9], 0xffff_ffff_89ab_cdef);
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    let record = m.take_retire_record().unwrap();
    let load = CACHED_CODE as u32 + 8;
    assert_eq!(
        record.instructions,
        [(load, LW, 1), (load + 4, 0x252a_0001, 1)]
    );
    assert_eq!((record.retired, record.idle_skipped), (2, 0));
    assert_eq!(record.call_targets, []);
}

#[test]
fn a_code_capture_counts_a_held_load_when_it_retires() {
    let mut m = queued(LW);
    let code = CACHED_CODE as u32;
    m.enable_code_capture(code..code + 0x10);
    let start = m.cpu.time.ticks();
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    // The load waited for the DMA's last beat, as in the control below.
    assert_eq!(m.cpu.time.ticks(), start + 39);
    assert_eq!(m.cpu.gpr[9], 0xffff_ffff_89ab_cdef);
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    let capture = m
        .code_observer
        .as_ref()
        .unwrap()
        .capture
        .as_deref()
        .unwrap();
    assert_eq!(capture.steps(), [2]);
}

#[test]
fn replay_uses_the_retained_instruction_before_the_next_fill() {
    let mut m = stall_probe(
        CACHED_CODE,
        &[
            0xc149_0000, // ll t1, 0(t2)
            0xbd00_0000, // cache Index Invalidate I, 0(t0)
            0xe149_0000, // sc t1, 0(t2)
            0x0220_0008, // jr s1
            0,
        ],
    );
    m.cpu.gpr[8] = CACHED_CODE;
    m.cpu.gpr[10] = UNCACHED_CODE + 0x3000;
    m.cpu.gpr[17] = CACHED_CODE + 0x3000;
    let code = CACHED_CODE as u32;
    m.enable_code_capture(code + 8..code + 20);
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    m.ram[8..12].copy_from_slice(&0xad40_0000u32.to_be_bytes()); // sw zero, 0(t2)
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    assert!(m.cpu_stall.unwrap().invalidated_fetch);
    let saved = m.snapshot();
    m.restore(&saved);
    assert_eq!(run_probe(&mut m, 4).retired, 4);
    assert_eq!(m.cpu.gpr[9], 1);
    let r = m.replay_code_capture().unwrap();
    assert_eq!((r.captured_steps, r.replayed_steps), (3, 3));
    assert_eq!(r.exit_mismatches, 0);
    // SC was already fetched. Replay must miss LL and leave this
    // word uncredited even though JR later filled the line with SW.
    assert_eq!((r.words_checked, r.words_matched), (1, 0));
}

#[test]
fn a_restored_held_load_counts_once_on_its_new_path() {
    let mut reference = queued(LW);
    let mut tracked = queued(LW);
    let code = CACHED_CODE as u32;
    tracked.enable_code_capture(code..code + 0x10);
    let at = GuestTime::from_ticks(tracked.cpu.time.ticks() + 34);
    let cut = RunRequest {
        stop_at: None,
        instruction_budget: 2,
        event_at: Some(at),
    };
    let expected = reference.run(cut);
    assert_eq!(expected.retired, 0);
    assert_eq!(tracked.run(cut), expected);
    assert!(tracked.cpu_stall.unwrap().dmem_read.is_some());
    let saved = tracked.snapshot();
    tracked.restore_owned(saved);
    assert_eq!(tracked.state_digest(), reference.state_digest());
    assert_eq!(run_probe(&mut tracked, 2), run_probe(&mut reference, 2));
    assert_eq!(tracked.state_digest(), reference.state_digest());
    assert_eq!(tracked.cpu.gpr[10], 0xffff_ffff_89ab_cdf0);
    // Both instructions were cached before recording began.
    let replay = tracked.replay_code_capture().unwrap();
    assert_eq!((replay.replayed_steps, replay.exit_mismatches), (2, 0));
    assert_eq!(
        (replay.segments, replay.captured_steps, replay.sp_words),
        (2, 2, 1)
    );
}

#[test]
fn read_the_last_word_when_the_first_owner_finishes() {
    // Inferred schedule for the CPU-issued control. The eight beats
    // land at +25,27,29,31,33,34,36,38. The queued row starts at +44
    // and overwrites the last word at +57. Waiting for the entire queue
    // or sampling at +25 would each return a different result.
    let mut m = queued(LW);
    let start = m.cpu.time.ticks();
    let initial = m.snapshot();
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    assert_eq!(m.cpu.gpr[9], 0xffff_ffff_89ab_cdef);
    assert_eq!(m.cpu.time.ticks(), start + 39);
    assert_eq!(busy_full(&mut m), 4);
    // 27 port, the rest of the final beat's 30-tick turnaround, one use.
    assert_eq!(pending_stall(&m), 27 + 30 + 1);
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    assert_eq!(m.cpu.gpr[10], 0xffff_ffff_89ab_cdf0);
    assert_eq!(m.cpu.time.ticks(), start + 98);
    assert_eq!(read(&m, 0x43c), 0x4365_87a9);
    assert_eq!(busy_full(&mut m), 0);
    let end = m.state_digest();

    for cut in [24, 25, 26, 34, 37, 38, 39, 44, 57, 67] {
        m.restore(&initial);
        let at = GuestTime::from_ticks(start + cut);
        let mut request = RunRequest {
            stop_at: None,
            instruction_budget: 2,
            event_at: Some(at),
        };
        let retired = u64::from(cut > 38);
        assert_eq!(
            m.run(request),
            RunReport {
                exit: ExecutionExit::EventDue { at },
                retired,
            }
        );
        assert_eq!(m.cpu.time, at);
        assert_eq!(m.cpu.pc, VirtualAddress(CACHED_CODE + 8 + 4 * retired));
        let (bits, word) = match cut {
            ..38 => (12, 0x1111_2222),
            38..57 => (4, 0x89ab_cdef),
            _ => (0, 0x4365_87a9),
        };
        assert_eq!(busy_full(&mut m), bits);
        assert_eq!(read(&m, 0x43c), word);
        let loaded = if retired == 0 {
            17
        } else {
            0xffff_ffff_89ab_cdef
        };
        assert_eq!(m.cpu.gpr[9], loaded);
        let saved = crate::Snapshot::from_bytes(&m.snapshot_bytes(), &m).unwrap();
        request.event_at = None;
        request.instruction_budget -= retired;
        m.restore(&saved);
        let ir = m.run_integer_ir(request);
        assert_eq!(ir.ir_retired, 2 - retired);
        assert_eq!(m.state_digest(), end, "IR cut {cut}");
    }
}

#[test]
fn the_response_uses_the_grant_phase() {
    // Seven beats put the last at +36. Request the word at +25
    // (tick 71, short phase). Sample at tick 82 (long phase), with
    // a dependent ADDIU next.
    let mut m = ready(LW);
    let start = m.cpu.time.ticks();
    assert_eq!(start, 46);
    m.cpu.gpr[8] -= 8;
    m.ram[0x2034..0x2038].copy_from_slice(&0x4c31_62a0_u32.to_be_bytes());
    transfer(&mut m, 0x2000, 0x400, 55, 8);
    m.cpu_stall.as_mut().unwrap().pending = 25;
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    assert_eq!(m.cpu.gpr[9], 0x4c31_62a0);
    assert_eq!(m.cpu.time.ticks(), start + 37);
    assert_eq!(pending_stall(&m), 28 + 30 + 1);
}

#[test]
fn before_ownership_and_in_a_row_gap() {
    // Issue one clock before ownership, despite BUSY and FULL.
    let mut m = queued(LW);
    let start = m.cpu.time.ticks();
    m.cpu_stall.as_mut().unwrap().pending = 24;
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    assert_eq!(m.cpu.time.ticks(), start + 25);
    assert_eq!(m.cpu.gpr[9], 0x1111_2222);
    assert_eq!(busy_full(&mut m), 12);

    // The same request still owns the port between two eight-byte
    // rows, even though the second row has yet to write its first word.
    let mut m = ready(LW);
    m.cpu.gpr[8] -= 0x34; // 0x408
    m.ram[0x2008..0x200c].copy_from_slice(&0x5678_9abc_u32.to_be_bytes());
    transfer(&mut m, 0x2000, 0x400, 0x1007, 8);
    let start = m.cpu.time.ticks();
    m.cpu_stall.as_mut().unwrap().pending = 30;
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    assert_eq!(m.cpu.time.ticks(), start + 45); // beats at +25 and +44
    assert_eq!(m.cpu.gpr[9], 0x5678_9abc);
}

#[test]
fn neither_imem_nor_an_outbound_transfer_holds_a_load() {
    for (port, bank, offset) in [
        (8, 0x400, 0x143c),
        (8, 0x1400, 0x43c),
        (8, 0x1400, 0x143c),
        (12, 0x400, 0x43c),
    ] {
        let mut m = ready(LW);
        m.cpu.gpr[8] = 0xffff_ffff_a400_0000 + u64::from(offset);
        let sp = m.rsp.as_mut().unwrap();
        assert!(sp.write_local_word(PhysicalAddress(DMEM + offset), 0x6372));
        transfer(&mut m, 0x2000, bank, 63, port);
        let start = m.cpu.time.ticks();
        m.cpu_stall.as_mut().unwrap().pending = 25;
        assert_eq!(run_probe(&mut m, 1).retired, 1);
        assert_eq!(m.cpu.time.ticks(), start + 26);
        assert_eq!(m.cpu.gpr[9], 0x6372);
        assert_eq!(busy_full(&mut m), 4);
    }
}

#[test]
fn the_fetched_load_can_itself_be_replaced_during_the_wait() {
    // Fetch the LW from the word it reads. The last beat replaces
    // that instruction before the CPU receives its data.
    let mut m = queued(LW);
    m.cpu.pc = VirtualAddress(m.cpu.gpr[8]);
    assert!(
        m.rsp
            .as_mut()
            .unwrap()
            .write_local_word(PhysicalAddress(DMEM + 0x43c), LW)
    );
    let start = m.cpu.time.ticks();
    let at = GuestTime::from_ticks(start + 38);
    let stopped = m.run(RunRequest {
        instruction_budget: 1,
        stop_at: None,
        event_at: Some(at),
    });
    assert_eq!(
        stopped,
        RunReport {
            exit: ExecutionExit::EventDue { at },
            retired: 0
        }
    );
    assert_eq!(read(&m, 0x43c), 0x89ab_cdef);
    let bytes = m.snapshot_bytes();
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    assert_eq!(m.cpu.gpr[9], 0xffff_ffff_89ab_cdef);
    assert_eq!(m.cpu.pc, VirtualAddress(0xffff_ffff_a400_0440));
    assert_eq!(m.cpu.time.ticks(), start + 39);
    // One active fetch, one data read and the final beat's turnaround.
    assert_eq!(pending_stall(&m), 38 + 27 + 30);
    let end = m.state_digest();
    m.restore(&crate::Snapshot::from_bytes(&bytes, &m).unwrap());
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    assert_eq!(m.state_digest(), end);
}

#[test]
fn rsp_stores_to_a_guard_are_visible_at_the_grant() {
    let mut m = queued(LW);
    m.cpu.gpr[8] = 0xffff_ffff_a400_0600;
    let sp = m.rsp.as_mut().unwrap();
    assert!(sp.write_local_word(PhysicalAddress(DMEM + 0x600), 0));
    // Nineteen NOPs put the store after the first beat and before
    // the final one at every CPU phase. This word is outside both rows.
    for (i, word) in std::iter::repeat_n(0, 19)
        .chain([0x3401_7591, 0xac01_0600, 0x0000_000d])
        .enumerate()
    {
        assert!(sp.write_local_word(PhysicalAddress(DMEM + 0x1000 + i as u32 * 4), word));
    }
    assert!(sp.write_reg(PhysicalAddress(STATUS), 1));
    let start = m.cpu.time.ticks();
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    assert_eq!(m.cpu.time.ticks(), start + 39);
    assert_eq!(m.cpu.gpr[9], 0x7591);
    assert_eq!(read(&m, 0x600), 0x7591);
}

#[test]
fn a_timer_interrupt_during_a_slot_waits_for_its_load() {
    let mut m = queued(LW);
    let start = m.cpu.time.ticks();
    let resume_pc = VirtualAddress(CACHED_CODE + 16);
    m.cpu.delay_slot = Some(crate::DelaySlot {
        branch_pc: VirtualAddress(CACHED_CODE + 4),
        resume_pc,
    });
    let cop0 = m.cop0.as_mut().unwrap();
    cop0.compare = ((start + 32) / 2) as u32 + cop0.count_offset;
    cop0.status |= 0x8001; // IM7 and IE
    let at = GuestTime::from_ticks(start + 35);
    assert_eq!(
        m.run(RunRequest {
            instruction_budget: 2,
            stop_at: None,
            event_at: Some(at)
        }),
        RunReport {
            exit: ExecutionExit::EventDue { at },
            retired: 0
        }
    );
    assert_eq!(m.cpu.gpr[9], 17);
    assert_eq!(m.cpu.delay_slot.unwrap().resume_pc, resume_pc);
    assert_ne!(m.cop0.as_ref().unwrap().cause & 0x8000, 0);
    let saved = crate::Snapshot::from_bytes(&m.snapshot_bytes(), &m).unwrap();
    m.restore(&saved);
    assert_eq!(
        run_probe(&mut m, 2),
        RunReport {
            exit: ExecutionExit::InterruptDelivered,
            retired: 1
        }
    );
    assert_eq!(m.cpu.time.ticks(), start + 39 + 27 + 30);
    assert_eq!(m.cop0.as_ref().unwrap().epc, resume_pc);
    assert!(m.cpu.delay_slot.is_none());
    assert_eq!(m.cpu.gpr[9], 0xffff_ffff_89ab_cdef);
}

#[test]
fn the_successor_of_a_cause_write_waits_for_its_dmem_grant() {
    let mut m = stall_probe(CACHED_CODE, &[0, 0, 0x408b_6800, LW, 0]); // mtc0 t3, Cause
    assert_eq!(run_probe(&mut m, 2).retired, 2);
    m.cpu.gpr[8] = 0xffff_ffff_a400_043c;
    m.cpu.gpr[9] = 17;
    m.cpu.gpr[11] = 0x100;
    m.cop0.as_mut().unwrap().status = 0x101;
    m.ram[0x203c..0x2040].copy_from_slice(&0x89ab_cdef_u32.to_be_bytes());
    transfer(&mut m, 0x2000, 0x400, 63, 8);
    // The write at +23 places the load at the first beat (+25).
    m.cpu_stall.as_mut().unwrap().pending = 23;
    let start = m.cpu.time.ticks();
    let at = GuestTime::from_ticks(start + 35);
    let part = m.run(RunRequest {
        instruction_budget: 3,
        stop_at: None,
        event_at: Some(at),
    });
    assert_eq!(
        part,
        RunReport {
            exit: ExecutionExit::EventDue { at },
            retired: 1
        }
    );
    assert_eq!(m.cpu.gpr[9], 17);
    assert!(m.cpu_stall.unwrap().dmem_read.is_some());
    let saved = crate::Snapshot::from_bytes(&m.snapshot_bytes(), &m).unwrap();
    m.restore(&saved);
    assert_eq!(
        run_probe(&mut m, 2),
        RunReport {
            exit: ExecutionExit::InterruptDelivered,
            retired: 1
        }
    );
    assert_eq!(m.cpu.time.ticks(), start + 39 + 27 + 30);
    assert_eq!(m.cpu.gpr[9], 0xffff_ffff_89ab_cdef);
    assert_eq!(m.cop0.as_ref().unwrap().epc.0, CACHED_CODE + 16);
}

#[test]
fn a_held_load_at_a_backedge_target_is_not_reissued_when_sp_withdraws_the_interrupt() {
    // The first load *makes* t0 a cached address.
    // Replaying it after the grant would follow the pointer twice.
    let mut words = [0; 40];
    words[0] = 0x8d08_0000; // lw t0,0(t0)
    words[1..8].fill(0x254a_0001); // addiu t2,t2,1
    words[8] = LW;
    words[9] = 0x240f_0000; // li t7,0
    words[38] = 0x15e0_ffd9; // bnez t7,loop
    words[39] = 0x408b_6000; // mtc0 t3,Status
    let mut m = stall_probe(CACHED_CODE, &words);
    m.ram[0x2400..0x2404].copy_from_slice(&0x8000_2404_u32.to_be_bytes());
    m.ram[0x240c..0x2410].copy_from_slice(&0x8000_2400_u32.to_be_bytes());
    m.cpu.gpr[8] = CACHED_CODE + 0x240c;
    assert_eq!(run_probe(&mut m, 38).retired, 38); // prime both caches
    m.cpu.gpr[8] = 0xffff_ffff_a400_043c;
    m.cpu.gpr[10] = 0;
    m.cpu.gpr[11] = 0x401;
    m.cpu.gpr[15] = 1;
    m.cop0.as_mut().unwrap().status = 0x400;
    assert!(
        m.mi.as_mut()
            .unwrap()
            .write_word(PhysicalAddress(0x0430_000c), 2)
    );
    m.ram[0x203c..0x2040].copy_from_slice(&0x8000_2400_u32.to_be_bytes());
    transfer(&mut m, 0x2000, 0x400, 63, 8);
    let sp = m.rsp.as_mut().unwrap();
    let mut code = [0; 22];
    code[0] = 0x2401_000a; // clear interrupt and halt
    code[21] = 0x4081_2000; // mtc0 at,SP_STATUS
    for (i, word) in code.iter().enumerate() {
        assert!(sp.write_local_word(PhysicalAddress(DMEM + 0x1000 + i as u32 * 4), *word));
    }
    assert!(sp.write_reg(PhysicalAddress(STATUS), 0x11)); // run and assert
    assert!(m.rcp_interrupt_requested());
    m.cpu_stall.as_mut().unwrap().pending = 22;
    let initial = m.snapshot();
    let request = RunRequest {
        stop_at: Some(VirtualAddress(CACHED_CODE + 160)),
        instruction_budget: 100,
        event_at: None,
    };
    // The branch slot admits LW at +25. The RSP must clear the
    // interrupt during the wait, before the last beat at +38.
    let start = m.cpu.time.ticks();
    for (tick, asserted, retired) in [(29, true, 2), (36, false, 0)] {
        let at = GuestTime::from_ticks(start + tick);
        let cut = m.run(RunRequest {
            event_at: Some(at),
            ..request
        });
        assert_eq!(cut.exit, ExecutionExit::EventDue { at });
        assert_eq!(cut.retired, retired);
        assert!(m.cpu_stall.unwrap().dmem_read.is_some());
        assert_eq!(m.rcp_interrupt_requested(), asserted);
    }
    // Keep each run uninterrupted so the backedge is still observable.
    m.restore(&initial);
    let expected = RunReport {
        exit: ExecutionExit::ReachedPc,
        retired: 42,
    };
    assert_eq!(m.run_integer_ir(request).run, expected);
    assert!(!m.rcp_interrupt_requested());
    assert_eq!(m.cpu.gpr[8], CACHED_CODE + 0x2400);
    assert_eq!(m.cpu.gpr[9], CACHED_CODE + 0x2404);
    assert_eq!(m.cpu.gpr[10], 7);
    let end = m.state_digest();
    m.restore(&initial);
    assert_eq!(m.run(request), expected);
    assert_eq!(m.state_digest(), end);
}

#[test]
fn narrow_and_cop1_loads_use_the_same_dmem_word_grant() {
    for (word, expected) in [
        (0x8109_0000, 0xffff_ffff_ffff_ff89), // LB
        (0x9109_0001, 0xab),                  // LBU
        (0x8509_0002, 0xffff_ffff_ffff_cdef), // LH
        (0x9509_0000, 0x89ab),                // LHU
        (0x9d09_0000, 0x89ab_cdef),           // LWU
        (0x8909_0000, 0xffff_ffff_89ab_cdef), // LWL
        (0x8909_0001, 0xffff_ffff_abcd_ef11),
        (0x9909_0002, 0x0089_abcd), // LWR
        (0x9909_0003, 0xffff_ffff_89ab_cdef),
        (0xc50a_0000, 0x89ab_cdef), // LWC1 f10
    ] {
        let mut m = queued(word);
        m.cpu.gpr[8] += 0x3_e000; // mirrored DMEM
        m.cop0.as_mut().unwrap().status |= 1 << 29;
        let start = m.cpu.time.ticks();
        let at = GuestTime::from_ticks(start + 30);
        let held = m.run(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: Some(at),
        });
        assert_eq!(
            (held.exit, held.retired),
            (ExecutionExit::EventDue { at }, 0)
        );
        let saved = crate::Snapshot::from_bytes(&m.snapshot_bytes(), &m).unwrap();
        m.restore(&saved);
        assert_eq!(run_probe(&mut m, 1).retired, 1);
        assert_eq!(m.cpu.time.ticks(), start + 39, "{word:08x}");
        if word >> 26 == 0x31 {
            assert_eq!(u64::from(m.cop1.read_word(10, true)), expected);
        } else {
            assert_eq!(m.cpu.gpr[9], expected);
            // The next instruction uses the result, as after the LW above.
            assert_eq!(pending_stall(&m), 27 + 30 + 1, "{word:08x}");
        }
    }
}

#[test]
fn a_watched_read_traps_before_requesting_the_port() {
    let mut m = queued(LW);
    m.cop0.as_mut().unwrap().watch_lo = DMEM + 0x438 + 2;
    let start = m.cpu.time.ticks();
    assert_eq!(
        run_probe(&mut m, 1),
        RunReport {
            exit: ExecutionExit::WatchpointDelivered {
                address: VirtualAddress(0xffff_ffff_a400_043c),
                access: Access::Load
            },
            retired: 0,
        }
    );
    assert_eq!(m.cpu.time.ticks(), start + 25);
    assert!(m.cpu_stall.unwrap().dmem_read.is_none());
    assert_eq!(m.cpu.gpr[9], 17);
    assert_eq!(busy_full(&mut m), 12);
}

#[test]
fn a_refused_rsp_tick_is_retried_before_the_load() {
    // Refuse an issue partway through the wait and on the last beat.
    for (pc, tick) in [(19 * 4, 29), (25 * 4, 38)] {
        let mut m = started(LW, false);
        let start = m.cpu.time.ticks();
        let sp = m.rsp.as_mut().unwrap();
        for offset in (0..pc).step_by(4) {
            assert!(sp.write_local_word(PhysicalAddress(DMEM + 0x1000 + offset), 0));
        }
        let fault = PhysicalAddress(DMEM + 0x1000 + pc);
        assert!(sp.write_local_word(fault, u32::MAX));
        assert!(sp.write_reg(PhysicalAddress(STATUS), 1));
        let refused = RunReport {
            exit: ExecutionExit::RspUnsupportedInstruction {
                pc: pc as u16,
                word: u32::MAX,
            },
            retired: 0,
        };
        assert_eq!(run_probe(&mut m, 1), refused);
        assert_eq!(m.cpu.time.ticks(), start + tick);
        assert_eq!(m.cpu.gpr[9], 17);
        let stopped = m.state_digest();
        m.restore(&crate::Snapshot::from_bytes(&m.snapshot_bytes(), &m).unwrap());
        assert_eq!(run_probe(&mut m, 1), refused);
        assert_eq!(m.state_digest(), stopped);
        assert!(m.rsp.as_mut().unwrap().write_local_word(fault, 13)); // BREAK
        assert_eq!(run_probe(&mut m, 1).retired, 1);
        assert_eq!(m.cpu.gpr[9], 0xffff_ffff_89ab_cdef);
        assert_eq!(m.cpu.time.ticks(), start + 39);
    }
}

// A draw on the final DMA clock can leave the bus free while the
// CPU still holds the fetched load. Publishing the draw comes first.
#[cfg(feature = "rdp-output-window")]
#[test]
fn a_draw_on_the_grant_tick_cannot_bypass_the_read() {
    let mut m = started(LW, false);
    let start = m.cpu.time.ticks();
    assert!(m.set_rdp_output(crate::RdpOutput::Host));
    let sp = m.rsp.as_mut().unwrap();
    // The final beat is RSP cycle 26 from this clock phase. End a
    // two-command XBUS list on it (one interlock between COP0 moves).
    let words = std::iter::repeat_n(0, 20).chain([
        0x2401_0002,
        0x4081_5800,
        0x4080_4000,
        0x2401_0010,
        0x4081_4800,
    ]);
    for (i, word) in words.enumerate() {
        assert!(sp.write_local_word(PhysicalAddress(DMEM + 0x1000 + i as u32 * 4), word));
    }
    for (i, word) in [0x3605_0028, 0, 0x2900_0000, 0].into_iter().enumerate() {
        assert!(sp.write_local_word(PhysicalAddress(DMEM + i as u32 * 4), word));
    }
    assert!(sp.write_reg(PhysicalAddress(STATUS), 1));
    assert_eq!(
        run_probe(&mut m, 1),
        RunReport {
            retired: 0,
            exit: ExecutionExit::RdpOutputPending
        }
    );
    assert_eq!(m.cpu.time.ticks(), start + 38);
    assert_eq!(busy_full(&mut m), 0);
    assert_eq!(m.cpu.gpr[9], 17);
    assert!(!m.can_extend_pending_draw());
    assert_eq!(m.take_rdp_commands().unwrap().commands.len(), 2);
    m.complete_rdp(&[]).unwrap();
    assert_eq!(run_probe(&mut m, 1).retired, 1);
    assert_eq!(m.cpu.gpr[9], 0xffff_ffff_89ab_cdef);
    assert_eq!(m.cpu.time.ticks(), start + 39);
}
