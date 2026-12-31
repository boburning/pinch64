// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::{GuestTime, RdpOutput, rsp::Rsp};

const START: u64 = 31;
const DEBT: u32 = 70;
const PC: VirtualAddress = VirtualAddress(0xffff_ffff_8000_1000);

fn stalled(words: &[u32]) -> Machine {
    let mut machine =
        Machine::load_kernel_test_program(PhysicalAddress(0x1000), PC, &[0; 32]).unwrap();
    machine.cpu.time = GuestTime::from_ticks(START);
    machine.cop0.as_mut().unwrap().compare = 28; // Timer at tick 56.
    machine.cpu_stall = Some(Default::default());
    machine.cpu_stall.as_mut().unwrap().pending = DEBT;
    let mut rsp = Rsp::default();
    rsp.enable_cpu_clock();
    for (index, word) in words.iter().copied().enumerate() {
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + index as u32 * 4), word));
    }
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 1));
    machine.rsp = Some(rsp);
    machine
}

fn transfer(m: &mut Machine, sp: u32, dram: u32, length_reg: u32, value: u32) {
    let rsp = m.rsp.as_mut().unwrap();
    for (offset, v) in [(0, sp), (4, dram), (length_reg, value)] {
        assert!(rsp.write_reg(PhysicalAddress(0x0404_0000 + offset), v));
    }
}

fn restore(snapshot: &crate::Snapshot) -> Machine {
    let mut m = Machine::new(PC);
    m.restore(snapshot);
    m
}

fn through(tick: u64) -> RunRequest {
    RunRequest {
        instruction_budget: 1,
        stop_at: None,
        event_at: Some(GuestTime::from_ticks(tick)),
    }
}

fn check_boundary(m: &Machine, tick: u64, timer: u64) {
    assert_eq!(m.cpu.time.ticks(), tick);
    assert_eq!(m.cpu.pc, PC);
    assert_eq!(m.cpu_stall.unwrap().pending, DEBT - (tick - START) as u32);
    assert_eq!(m.cop0.as_ref().unwrap().cause & 0x8000 != 0, tick >= timer);
}

const BUSY_LOOP: [u32; 6] = [
    0x4003_3000, // mfc0 r3, SP_DMA_BUSY
    0x1460_fffe, // bne r3, zero, -2
    0,
    0x2405_1234, // addiu r5, zero, 0x1234
    0xac05_0100, // sw r5, 0x100(zero)
    0x0000_000d, // break
];

#[test]
fn busy_poll_samples_the_last_queued_beat_in_both_issue_phases() {
    // Starting at 31 gives reads at 32, 41, 50, 59, 68 and 77. The transfers
    // land at 56/58 and 75/77. The final read sees idle, so branch,
    // slot, ADDIU and SW issue at 81, 83, 84 and 86. Starting at 32
    // moves the last read to 78 and those issues to 83, 84, 86 and 87.
    // Starting at 33 puts the first read at 35. The transfers end
    // at 60 and 79. The sixth read at 80 sees idle one tick
    // after the last beat, and SW follows at 89.
    check_queued_poll(&BUSY_LOOP, [(31, 77, 86), (32, 78, 87), (33, 79, 89)]);
}

const SLOT_POLL: [u32; 6] = [
    0x2403_1234, // addiu r3, zero, 0x1234
    0x1460_ffff, // bne r3, zero, -1
    0x4003_3000, // mfc0 r3, SP_DMA_BUSY
    0x2405_1234, // addiu r5, zero, 0x1234
    0xac05_0100, // sw r5, 0x100(zero)
    0x0000_000d, // break
];

#[test]
fn slot_poll_samples_the_last_beat_then_executes_the_fallthrough_slot() {
    // Starting at 31, the first taken slot is at 35. Idle at 36 and
    // a wait at 38 put the next BNE at 39 and its slot at 41. Reads
    // every six ticks see busy through 71, then idle at 77. The BNE
    // at 81 falls through, so another MFC0 issues at 83. After ADDIU
    // at 84 this two-back move delays SW from 86 to 87. The other
    // phases see idle at 78 and 80, with final slots at 84 and 86.
    check_queued_poll(&SLOT_POLL, [(31, 77, 87), (32, 78, 89), (33, 79, 90)]);
}

fn check_queued_poll(words: &[u32], cases: [(u64, u64, u64); 3]) {
    for (start, last, store) in cases {
        let mut m = stalled(words);
        m.cpu.time = GuestTime::from_ticks(start);
        m.ram[0x2000..0x2010].fill(0x5a);
        transfer(&mut m, 0x180, 0x2000, 8, 15);
        transfer(&mut m, 0x180, 0x3000, 12, 15);
        let initial = m.snapshot();
        for at in start + 1..=store {
            let mut candidate = restore(&initial);
            let mut oracle = restore(&initial);
            assert_eq!(
                candidate.run(through(at)),
                oracle.run_integer_ir(through(at)).run
            );
            assert_eq!(candidate.cpu.time.ticks(), at);
            assert_eq!(candidate.state_digest(), oracle.state_digest(), "at {at}");
            let rsp = candidate.rsp.as_ref().unwrap();
            assert_eq!(rsp.dma_active(), at < last);
            assert_eq!(candidate.ram[0x300f], if at < last { 0 } else { 0x5a });
            assert_eq!(
                rsp.read_local_word(PhysicalAddress(0x0400_0100)),
                Some(if at < store { 0 } else { 0x1234 })
            );
            let mut resumed = restore(&candidate.snapshot());
            let next = through(store + 3);
            assert_eq!(resumed.run(next), oracle.run_integer_ir(next).run);
            assert_eq!(
                resumed.state_digest(),
                oracle.state_digest(),
                "resumed from {at}"
            );
        }
    }
}

#[test]
fn slot_poll_uses_only_whole_laps_in_the_remaining_window() {
    let mut m = stalled(&SLOT_POLL);
    transfer(&mut m, 0x180, 0x2000, 8, 7);
    m.run_integer_ir(through(34));
    let initial = m.snapshot();
    // The slot is due at 35. Five ticks only admit the read. Six
    // return to the slot with the same spacing, twelve do so twice.
    for (limit, words, next_tick, spacing, pc) in
        [(5, 1, 2, 2, 4), (6, 2, 7, 1, 8), (12, 4, 13, 1, 8)]
    {
        let mut guest = restore(&initial);
        let (mut next, mut step) = Rsp::clock_offsets(guest.cpu.time);
        let rsp = guest.rsp.as_mut().unwrap();
        rsp.advance_dma(
            guest.cpu.time.ticks(),
            &mut guest.ram,
            None,
            || unreachable!("first beat at 56"),
            None,
        );
        assert_eq!(
            rsp.issue_local(&mut next, &mut step, limit)
                .map(|issue| issue.map(|issue| issue.words)),
            Some(Ok(words))
        );
        assert_eq!((next, step), (next_tick, spacing));
        assert_eq!(rsp.status_or_pc(PhysicalAddress(0x0408_0000)), Some(pc));
    }
}

#[cfg(feature = "native-rsp")]
#[test]
fn a_two_word_poll_lap_is_not_a_dual_issue() {
    let mut poll = stalled(&SLOT_POLL);
    transfer(&mut poll, 0x180, 0x2000, 8, 7);
    poll.run_integer_ir(through(34));
    poll.enable_rsp_issue_stats();
    poll.run(through(40)); // MFC0 at 35, BNE at 39
    let issued = poll.rsp_issue_stats().unwrap();
    assert_eq!((issued.outside, issued.pairs), (2, 0));

    let mut pair = stalled(&[0x2484_0001, 0x4a02_096c]); // ADDIU + VXOR at 32
    transfer(&mut pair, 0x180, 0x2000, 8, 7);
    pair.enable_rsp_issue_stats();
    pair.run(through(32));
    let issued = pair.rsp_issue_stats().unwrap();
    assert_eq!((issued.outside, issued.pairs), (2, 1));
}

#[test]
fn slot_poll_needs_both_the_taken_target_and_the_live_branch() {
    // Stop immediately after the branch at 33. Changing IMEM cannot
    // change its decision, but does change the next fetch at PC 4.
    for (setup, first, live, store) in [
        (0, SLOT_POLL[1], SLOT_POLL[1], 39),           // not taken
        (SLOT_POLL[0], 0x0800_0004, SLOT_POLL[1], 39), // J 0x10
        (SLOT_POLL[0], SLOT_POLL[1], 0x1400_ffff, 44), // now BNE zero, zero
    ] {
        let mut m = stalled(&[
            setup,
            first,
            SLOT_POLL[2],
            0,
            SLOT_POLL[3],
            SLOT_POLL[4],
            SLOT_POLL[5],
        ]);
        transfer(&mut m, 0x180, 0x2000, 8, 7);
        m.run_integer_ir(through(33));
        assert!(
            m.rsp
                .as_mut()
                .unwrap()
                .write_local_word(PhysicalAddress(0x0400_1004), live)
        );
        let initial = m.snapshot();
        for (tick, expected) in [(store - 1, 0), (store, 0x1234), (50, 0x1234)] {
            let mut m = restore(&initial);
            let mut oracle = restore(&initial);
            let req = through(tick);
            assert_eq!(m.run(req), oracle.run_integer_ir(req).run);
            let rsp = m.rsp.as_ref().unwrap();
            assert_eq!(
                rsp.read_local_word(PhysicalAddress(0x0400_0100)),
                Some(expected)
            );
            assert_eq!(m.state_digest(), oracle.state_digest());
        }
    }
}

#[test]
fn busy_poll_preserves_the_beat_phase_and_dmem_ownership_at_a_cut() {
    // The first beat lands at 56. Subsequent gaps are 2, 2, 2, 2, 1.
    // Whole polls can end at 40, 49, 58, 67 and 76. Also cut halfway
    // through a gap, at consecutive beats and at the end of the row.
    let mut m = stalled(&BUSY_LOOP);
    m.cop0.as_mut().unwrap().compare = 90;
    let (beats, _) = m.ram[0x2000..0x2080].as_chunks_mut::<8>();
    for (i, beat) in beats.iter_mut().enumerate() {
        beat.fill(i as u8 + 1);
    }
    transfer(&mut m, 0x180, 0x2000, 8, 127);
    let initial = m.snapshot();
    for (at, beats) in [
        (49, 0),
        (55, 0),
        (56, 1),
        (57, 1),
        (58, 2),
        (64, 5),
        (65, 6),
        (67, 7),
        (76, 12),
        (82, 15),
        (83, 16),
    ] {
        let mut candidate = restore(&initial);
        let mut oracle = restore(&initial);
        assert_eq!(
            candidate.run(through(at)),
            oracle.run_integer_ir(through(at)).run
        );
        check_boundary(&candidate, at, 180);
        assert_eq!(candidate.state_digest(), oracle.state_digest(), "at {at}");
        let rsp = candidate.rsp.as_mut().unwrap();
        assert_eq!(rsp.dma_holds_dmem(), (56..83).contains(&at));
        assert_eq!(
            rsp.read_reg(PhysicalAddress(0x0404_0000)),
            Some(0x180 + 8 * beats)
        );
        for i in 0..16 {
            let expected = if i < beats { (i + 1) * 0x0101_0101 } else { 0 };
            assert_eq!(
                rsp.read_local_word(PhysicalAddress(0x0400_0180 + 8 * i)),
                Some(expected),
                "beat {i} at {at}"
            );
        }
        let mut resumed = restore(&candidate.snapshot());
        assert_eq!(
            resumed.run(through(98)),
            oracle.run_integer_ir(through(98)).run
        );
        assert_eq!(
            resumed.state_digest(),
            oracle.state_digest(),
            "resumed from {at}"
        );
    }
}

#[test]
fn busy_poll_keeps_both_sides_of_a_bank_wrap_or_a_partial_mapping() {
    // Tick 58 completes a poll with exactly two beats. The second
    // either wraps into DMEM or reads zero past the installed RAM.
    for (sp, dram, second) in [
        (0xff8, 0x2000, 0x3333_3333),
        (0x180, Machine::M0_RAM_BYTES - 8, 0),
    ] {
        let mut m = stalled(&BUSY_LOOP);
        m.cop0.as_mut().unwrap().compare = 90;
        m.ram[0x2008..0x2010].fill(0x33);
        m.ram[dram..dram + 8].fill(0x22);
        let dest = PhysicalAddress(0x0400_0000 + ((sp + 8) & 0xfff));
        assert!(m.rsp.as_mut().unwrap().write_local_word(dest, u32::MAX));
        transfer(&mut m, sp, dram as u32, 8, 127);
        let mut oracle = restore(&m.snapshot());
        assert_eq!(m.run(through(58)), oracle.run_integer_ir(through(58)).run);
        assert_eq!(m.state_digest(), oracle.state_digest());
        let rsp = m.rsp.as_ref().unwrap();
        assert_eq!(
            rsp.read_local_word(PhysicalAddress(0x0400_0000 + sp)),
            Some(0x2222_2222)
        );
        assert_eq!(rsp.read_local_word(dest), Some(second));
    }
}

#[test]
fn busy_poll_records_every_written_halfword_and_audio_frame() {
    let mut m = stalled(&BUSY_LOOP);
    m.cop0.as_mut().unwrap().compare = 90;
    m.hidden_rdram = Some(crate::hidden_rdram::HiddenRdram::new(
        vec![1; m.ram.len() / 2].into(),
    ));
    m.cartridge_ai = Some(Ai::cartridge(crate::Television::Ntsc));
    m.enable_ai_activity();
    m.ram[0x2000..0x2080].fill(0xaa);
    // Each beat carries one silent stereo frame and one nonzero frame
    // with both halfwords odd. Only twelve beats have landed at tick 76.
    for i in 0..16 {
        assert!(
            m.rsp
                .as_mut()
                .unwrap()
                .write_local_word(PhysicalAddress(0x0400_0184 + i * 8), 0x0001_0001)
        );
    }
    transfer(&mut m, 0x180, 0x2000, 12, 127);
    m.run(through(76));
    check_boundary(&m, 76, 180);
    assert_eq!(&m.ram[0x2000..0x2060], [0, 0, 0, 0, 0, 1, 0, 1].repeat(12));
    assert_eq!(&m.ram[0x2060..0x2080], &[0xaa; 32]);
    let hidden = m.hidden_rdram.as_ref().unwrap().values();
    assert_eq!(&hidden[0x1000..0x1030], [0, 0, 3, 3].repeat(12));
    assert_eq!(&hidden[0x1030..0x1040], &[1; 16]);

    let layout = m.rdram_map();
    let ai = m.cartridge_ai.as_mut().unwrap();
    assert!(ai.write(0, 0x2000, 76, layout));
    assert!(ai.write(4, 128, 76, layout));
    m.ai_observer
        .as_mut()
        .unwrap()
        .submitted(ai, layout, &m.ram);
    let counts = m.take_ai_activity().unwrap();
    assert_eq!(counts.submitted_frames, 32);
    assert_eq!(counts.sp_silent_to_silent, 12);
    assert_eq!(counts.sp_nonzero_to_nonzero, 12);
}

#[test]
fn nop_slot_poll_needs_a_live_result_and_an_unbranched_read() {
    // The MFC0 at 33 either discards its result, so BNE falls through,
    // or runs in a jump slot, so BNE never executes. Both paths reach
    // SW at 38 while DMA is still busy.
    for (first, read, branch, expected) in [
        (0, 0x4000_3000, 0x1400_fffe, 0), // nop, mfc0 zero, bne zero, zero
        (0x0800_0004, BUSY_LOOP[0], BUSY_LOOP[1], 1), // j 0x10, mfc0 r3, bne r3, zero
    ] {
        let mut m = stalled(&[first, read, branch, 0, 0xac03_0100, 0x0000_000d]);
        let result = PhysicalAddress(0x0400_0100);
        assert!(m.rsp.as_mut().unwrap().write_local_word(result, u32::MAX));
        transfer(&mut m, 0x180, 0x2000, 8, 7);
        let initial = m.snapshot();
        // Only the last request also has room for a complete lap.
        for (tick, value) in [(37, u32::MAX), (38, expected), (50, expected)] {
            let mut m = restore(&initial);
            let mut oracle = restore(&initial);
            assert_eq!(
                m.run(through(tick)),
                oracle.run_integer_ir(through(tick)).run
            );
            assert_eq!(m.rsp.as_ref().unwrap().read_local_word(result), Some(value));
            assert_eq!(m.state_digest(), oracle.state_digest());
        }
    }
}

#[test]
fn single_step_stops_at_the_first_busy_read() {
    let mut m = stalled(&BUSY_LOOP);
    // Tick 34 establishes the deadline. The first RSP clock is 35.
    m.cpu.time = GuestTime::from_ticks(33);
    assert!(
        m.rsp
            .as_mut()
            .unwrap()
            .write_reg(PhysicalAddress(0x0404_0010), 0x40)
    );
    transfer(&mut m, 0x180, 0x2000, 8, 7);
    let mut oracle = restore(&m.snapshot());
    // Stop after exactly one apparent lap. A later read at PC zero
    // could halt with the same value and hide a missed single step.
    assert_eq!(m.run(through(43)), oracle.run_integer_ir(through(43)).run);
    assert_eq!(m.state_digest(), oracle.state_digest());
    let rsp = m.rsp.as_ref().unwrap();
    assert!(rsp.dma_active() && rsp.cpu_clock_idle());
    assert_eq!(rsp.status_or_pc(PhysicalAddress(0x0408_0000)), Some(4));
}

#[test]
fn imem_dma_can_replace_a_busy_poll_slot_or_its_branch() {
    // The read at 50 takes the branch at 54. Its slot is the first beat.
    check_replaced_poll(&BUSY_LOOP, 8, u32::MAX, 56);
    // Read in the slot at 53, then idle at 54. At 56 the replacement
    // no longer reads r3, so it faults without the old branch's wait.
    check_replaced_poll(&SLOT_POLL, 4, u32::MAX, 56);
    // Malformed BGTZ with rs = r3 still has the wait before issue.
    check_replaced_poll(&SLOT_POLL, 4, 0x1c63_ffff, 57);
}

fn check_replaced_poll(words: &[u32], pc: u16, word: u32, tick: u64) {
    let mut m = stalled(words);
    m.cop0.as_mut().unwrap().compare = 40;
    let at = 0x2000 + usize::from(pc & 4);
    m.ram[at..at + 4].copy_from_slice(&word.to_be_bytes());
    transfer(&mut m, 0x1000 + (u32::from(pc) & !7), 0x2000, 8, 63);
    let mut oracle = restore(&m.snapshot());
    let fault = RunReport {
        retired: 0,
        exit: ExecutionExit::RspUnsupportedInstruction { pc, word },
    };
    assert_eq!(m.run(through(70)), fault);
    assert_eq!(oracle.run_integer_ir(through(70)).run, fault);
    check_boundary(&m, tick, 80);
    assert!(m.rsp.as_ref().unwrap().cpu_clock_tick_pending());
    assert_eq!(m.state_digest(), oracle.state_digest());
}

#[test]
fn imem_arrives_before_issue_and_queued_readback_follows_the_stores() {
    let mut m = stalled(&[0; 32]);
    // The 17th RSP clock at tick 56 fetches PC 0x40. The first
    // eight bytes arrive that tick and the second eight at tick 58.
    let patch = [
        0x2401_2211_u32,
        0xac01_0180, // addiu, sw
        0x2401_4433,
        0xac01_0184,
    ];
    for (i, word) in patch.iter().enumerate() {
        let start = 0x2000 + i * 4;
        m.ram[start..start + 4].copy_from_slice(&word.to_be_bytes());
    }
    transfer(&mut m, 0x1040, 0x2000, 8, 15);
    transfer(&mut m, 0x180, 0x3000, 12, 7);
    // Compare can coincide with the first beat or fall after the new code executes.
    for (compare, timer) in [(28, 56), (36, 72)] {
        m.cop0.as_mut().unwrap().compare = compare;
        let start = m.snapshot();
        for at in START + 1..=START + u64::from(DEBT) {
            let mut candidate = restore(&start);
            let mut oracle = restore(&start);
            let req = through(at);
            let expected = RunReport {
                retired: 0,
                exit: ExecutionExit::EventDue {
                    at: GuestTime::from_ticks(at),
                },
            };
            assert_eq!(oracle.run_integer_ir(req).run, expected);
            assert_eq!(candidate.run(req), expected);
            check_boundary(&candidate, at, timer);
            assert_eq!(candidate.state_digest(), oracle.state_digest(), "at {at}");
            let rsp = candidate.rsp.as_ref().unwrap();
            // Stores are the 18th and 20th clocks. The queued beat
            // follows the first row's first beat by 19 CPU ticks.
            for (address, tick, value) in [
                (0x1040, 56, patch[0]),
                (0x1048, 58, patch[2]),
                (0x180, 57, 0x2211),
                (0x184, 60, 0x4433),
            ] {
                assert_eq!(
                    rsp.read_local_word(PhysicalAddress(0x0400_0000 + address)),
                    Some(if at >= tick { value } else { 0 }),
                    "at {at}"
                );
            }
            assert_eq!(rsp.dma_active(), at < 75);
            assert_eq!(
                &candidate.ram[0x3000..0x3008],
                if at >= 75 {
                    &[0, 0, 0x22, 0x11, 0, 0, 0x44, 0x33]
                } else {
                    &[0; 8]
                }
            );
            let mut resumed = restore(&candidate.snapshot());
            let next = through(START + u64::from(DEBT) + 1);
            assert_eq!(resumed.run(next), oracle.run_integer_ir(next).run);
            assert_eq!(
                resumed.state_digest(),
                oracle.state_digest(),
                "resumed from {at}"
            );
        }
    }
}

#[cfg(feature = "native-rsp")]
#[test]
fn imem_dma_replaces_overlapping_blocks_across_restore() {
    const SP_PC: PhysicalAddress = PhysicalAddress(0x0408_0000);
    const PROGRAM: [u32; 12] = [
        0x2401_0010, // addiu r1, zero, 0x10
        0x2402_0100, // addiu r2, zero, 0x100 (second entry)
        0x2442_0001, // addiu r2, r2, 1
        0x1000_0002, // beq zero, zero, 0x18
        0x2463_0001, // addiu r3, r3, 1 (slot, first untouched word)
        0x0000_000d, // BREAK if the redirect is lost
        0x8c04_0000, // lw r4, 0(zero)
        0x0082_2021, // addu r4, r4, r2
        0x0081_2021, // addu r4, r4, r1
        0xac04_0000, // sw r4, 0(zero)
        0xac03_0004, // sw r3, 4(zero)
        0x0000_000d, // BREAK
    ];

    fn advance(m: &mut Machine, tick: u64, check: impl FnOnce(&mut Rsp)) {
        let mut control = restore(&m.snapshot());
        control.set_native_rsp(false);
        let expected = RunReport {
            retired: 0,
            exit: ExecutionExit::EventDue {
                at: GuestTime::from_ticks(tick),
            },
        };
        assert_eq!(control.run_integer_ir(through(tick)).run, expected);
        assert_eq!(m.run(through(tick)), expected);
        check(m.rsp.as_mut().unwrap());
        assert_eq!(m.state_digest(), control.state_digest(), "at {tick}");
    }

    fn enter(m: &mut Machine, pc: u32, sum: u32, slots: u32) {
        let before = m.rsp_issue_stats().unwrap();
        let start = m.cpu.time.ticks();
        let rsp = m.rsp.as_mut().unwrap();
        assert!(rsp.write_reg(SP_PC, pc));
        assert!(rsp.write_reg(Rsp::SP_STATUS, 5)); // clear HALT and BROKE

        // At phase zero, ten issues plus one taken-slot idle clock and
        // two LW interlocks put the second store on clock 13 (tick 20).
        // Entering at 4 removes one issue: clock 12 (tick 18).
        let (ticks, words) = if pc == 0 { (20, 10) } else { (18, 9) };
        advance(m, start + ticks, |rsp| {
            assert_eq!(rsp.read_reg(SP_PC), Some(0x2c));
            assert_eq!(rsp.read_reg(Rsp::SP_STATUS), Some(0));
            let results =
                [0x0400_0000, 0x0400_0004].map(|a| rsp.read_local_word(PhysicalAddress(a)));
            assert_eq!(
                results,
                [Some(sum), Some(slots)],
                "PC {pc} at tick {}",
                start + ticks
            );
        });
        assert_eq!(
            m.rsp_issue_stats().unwrap().generated - before.generated,
            words
        );

        advance(m, start + 21, |rsp| {
            assert_eq!(rsp.read_reg(Rsp::SP_STATUS), Some(3)); // HALT and BROKE
        });
    }

    fn replace(m: &mut Machine, old: [u32; 4], new: [u32; 4]) {
        let start = m.cpu.time.ticks();
        m.ram[0x2000..0x2010].copy_from_slice(new.map(u32::to_be_bytes).as_flattened());
        transfer(m, 0x1000, 0x2000, 8, 15);
        // Two eight-byte beats while halted. Check both edges of each
        // beat, including the untouched delay slot immediately beyond.
        for (tick, copied) in [(24, 0), (25, 8), (26, 8), (27, 16)] {
            advance(m, start + tick, |rsp| {
                assert_eq!(rsp.dma_active(), copied < 16);
                assert_eq!(
                    rsp.read_reg(PhysicalAddress(0x0404_0000)),
                    Some(0x1000 + copied)
                );
                assert_eq!(
                    rsp.read_reg(PhysicalAddress(0x0404_0004)),
                    Some(0x2000 + copied)
                );
                let mut expected = old;
                let words = (copied / 4) as usize;
                expected[..words].copy_from_slice(&new[..words]);
                for (i, word) in expected.into_iter().chain([PROGRAM[4]]).enumerate() {
                    let addr = PhysicalAddress(0x0400_1000 + 4 * i as u32);
                    assert_eq!(
                        rsp.read_local_word(addr),
                        Some(word),
                        "beat +{tick}, word {i}"
                    );
                }
            });
        }
    }

    let mut m = stalled(&PROGRAM);
    // Keep the CPU stalled and its timer out of the RSP windows.
    m.cpu.time = GuestTime::from_ticks(0);
    m.cop0.as_mut().unwrap().compare = 0;
    m.cpu_stall.as_mut().unwrap().pending = 300;
    assert!(m.rsp.as_mut().unwrap().write_reg(Rsp::SP_STATUS, 2));
    m.enable_rsp_issue_stats();

    // Each traversal adds r1 + r2 to DMEM. The overlapping entry keeps
    // the previous r1, even on its first execution after DMA.
    enter(&mut m, 0, 0x111, 1);
    enter(&mut m, 4, 0x222, 2);
    let second = [0x2401_0020, PROGRAM[1], 0x2442_0002, PROGRAM[3]];
    replace(&mut m, PROGRAM[..4].try_into().unwrap(), second);
    enter(&mut m, 4, 0x334, 3);
    enter(&mut m, 0, 0x456, 4);
    let saved = m.snapshot();
    let saved_digest = m.state_digest();

    // Both entry instructions now stay identical. Only the second beat
    // changes the contribution, from 0x122 to 0x124.
    let mut third = second;
    third[2] = 0x2442_0004;
    replace(&mut m, second, third);
    enter(&mut m, 0, 0x57a, 5);
    enter(&mut m, 4, 0x69e, 6);
    m.restore(&saved);
    assert_eq!(m.state_digest(), saved_digest);
    enter(&mut m, 0, 0x578, 5);
    enter(&mut m, 4, 0x69a, 6);
}

#[test]
fn retrying_an_unsupported_word_does_not_repeat_the_dma_beat() {
    let mut m = stalled(&[0; 32]);
    m.cop0.as_mut().unwrap().compare = 36;
    m.ram[0x2000..0x2004].copy_from_slice(&u32::MAX.to_be_bytes());
    transfer(&mut m, 0x1040, 0x2000, 8, 15);
    let mut oracle = restore(&m.snapshot());
    let unsupported = RunReport {
        retired: 0,
        exit: ExecutionExit::RspUnsupportedInstruction {
            pc: 0x40,
            word: u32::MAX,
        },
    };
    for at in [56, 65] {
        assert_eq!(m.run(through(at)), unsupported);
        assert_eq!(oracle.run_integer_ir(through(at)).run, unsupported);
        check_boundary(&m, 56, 72);
        assert_eq!(m.state_digest(), oracle.state_digest());
        m = restore(&m.snapshot());
    }
    for machine in [&mut m, &mut oracle] {
        let rsp = machine.rsp.as_mut().unwrap();
        assert!(rsp.cpu_clock_tick_pending());
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1040), 0));
    }
    assert_eq!(m.run(through(59)), oracle.run_integer_ir(through(59)).run);
    check_boundary(&m, 59, 72);
    assert!(!m.rsp.as_ref().unwrap().dma_active());
    assert_eq!(m.state_digest(), oracle.state_digest());
}

#[test]
fn a_pending_draw_publishes_before_the_next_dma_read() {
    let mut words = vec![0; 10];
    words.extend([
        0x2401_0002,
        0x4081_5800,
        0x4080_4000,
        0x2401_0010,
        0x4081_4800,
    ]);
    let mut m = stalled(&words);
    m.dp = Some(Default::default());
    assert!(m.set_rdp_output(RdpOutput::Host));
    let commands = [[0x3605_0028, 0], [0x2900_0000, 0]];
    for (i, word) in commands.into_iter().flatten().enumerate() {
        assert!(
            m.rsp
                .as_mut()
                .unwrap()
                .write_local_word(PhysicalAddress(0x0400_0000 + 4 * i as u32), word)
        );
    }
    transfer(&mut m, 0x100, 0x2000, 8, 31);
    let mut oracle = restore(&m.snapshot());
    // XBUS draw and SyncFull at cycle 16, including a COP0 interlock.
    for _ in 0..2 {
        let expected = RunReport {
            retired: 0,
            exit: ExecutionExit::RdpOutputPending,
        };
        assert_eq!(m.run(through(95)), expected);
        assert_eq!(oracle.run_integer_ir(through(95)).run, expected);
        check_boundary(&m, 54, 56);
        assert!(m.rsp.as_ref().unwrap().dma_active());
        assert_eq!(m.state_digest(), oracle.state_digest());
    }
    for machine in [&mut m, &mut oracle] {
        let capture = machine.take_rdp_commands().unwrap();
        assert!(!capture.incomplete);
        assert_eq!(capture.commands, commands.iter().collect());

        machine
            .complete_rdp(&[crate::RdpWrite {
                address: 0x2000,
                bytes: &[1, 2, 3, 4],
            }])
            .unwrap();
    }
    // The first beat at tick 56 must see the renderer's new word.
    let next = through(68);
    assert_eq!(m.run(next), oracle.run_integer_ir(next).run);
    check_boundary(&m, 68, 56);
    assert_eq!(
        m.rsp
            .as_ref()
            .unwrap()
            .read_local_word(PhysicalAddress(0x0400_0100)),
        Some(0x0102_0304)
    );
    assert_eq!(m.state_digest(), oracle.state_digest());
}

#[test]
fn stepping_halts_the_rsp_without_interrupting_the_transfer() {
    // The first tick (34) establishes the device deadline. The first
    // RSP clock (35) clears one word of DMEM before SSTEP halts.
    let mut m = stalled(&[0xac00_0200, 0xac00_0204]);
    m.cpu.time = GuestTime::from_ticks(33);
    m.ram[0x2400..0x2408].fill(0x89);
    let rsp = m.rsp.as_mut().unwrap();
    for x in [0, 4] {
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_0200 + x), 0x5566_7788));
    }
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 0x40));
    transfer(&mut m, 0x300, 0x2400, 8, 7);
    for at in [34, 35, 36, 55, 56, 57, 58, 59, 70] {
        let mut control = restore(&m.snapshot());
        let mut guest = restore(&m.snapshot());
        let end = through(at);
        assert_eq!(guest.run(end), control.run_integer_ir(end).run);
        assert_eq!(guest.state_digest(), control.state_digest());
        assert_eq!(guest.cpu.time.ticks(), at);
        assert_eq!(guest.cpu_stall.unwrap().pending, DEBT - (at - 33) as u32);
        let rsp = guest.rsp.as_ref().unwrap();
        let word = |n| rsp.read_local_word(PhysicalAddress(n)).unwrap();
        assert_eq!(word(0x0400_0200), if at >= 35 { 0 } else { 0x5566_7788 });
        assert_eq!(word(0x0400_0204), 0x5566_7788);
        assert_eq!(word(0x0400_0304), if at >= 58 { 0x8989_8989 } else { 0 });
        assert_eq!(rsp.dma_active(), at < 58);
        assert_eq!(rsp.cpu_clock_idle(), at >= 35);
    }
}

#[test]
fn halted_and_running_transfer_stalls_are_admitted() {
    for halted in [false, true] {
        let mut guest = stalled(&[0; 32]);
        guest.cop0.as_mut().unwrap().compare = 36;
        if halted {
            assert!(
                guest
                    .rsp
                    .as_mut()
                    .unwrap()
                    .write_reg(PhysicalAddress(0x0404_0010), 2)
            );
        }
        guest.ram[0x2000..0x2008].fill(0xee);
        transfer(&mut guest, 0x800, 0x2000, 8, 15);
        guest.device_deadlines = guest.next_device_deadlines();
        let mut control = restore(&guest.snapshot());
        let req = through(56);
        assert_eq!(control.run_integer_ir(req).run.retired, 0);
        // A matching state alone could also come from ordinary stepping.
        assert_eq!(guest.skip_stall_ticks(&req, DEBT), Ok(true));
        check_boundary(&guest, 56, 72);
        assert_eq!(guest.stall_ticks_skipped(), 0);
        assert_eq!(
            guest
                .rsp
                .as_ref()
                .unwrap()
                .read_local_word(PhysicalAddress(0x0400_0800)),
            Some(0xeeee_eeee)
        );
        assert_eq!(guest.state_digest(), control.state_digest());
    }
}

#[test]
fn countdown_forgets_open_rows_and_beats_use_their_own_time() {
    check_read_times(&[0; 32], 23);
    // A long row lets the busy poll cover both the 56 and 58 beats.
    check_read_times(&BUSY_LOOP, 127);
}

fn check_read_times(words: &[u32], length: u32) {
    let mut guest = stalled(words);
    guest.cop0.as_mut().unwrap().compare = 36;
    let ri = guest.ri.insert(Default::default());
    ri.enable_chip_routing();
    for (offset, value) in [(4, 0x40), (8, 0), (12, 0x14), (0, 0x0e)] {
        assert!(ri.write_word(PhysicalAddress(0x0470_0000 + offset), value));
    }
    assert!(ri.write_broadcast_delay(PhysicalAddress(0x03f8_0008), 0x1808_2838, Some(16)));
    // Enable the first device at current 11 (inverted pin value 0x34).
    assert!(ri.write_chip_word(PhysicalAddress(0x03f0_000c), 0x02c0_8000));
    assert_eq!(ri.read_fill(PhysicalAddress(0x4000), 0x4000), None);
    assert_eq!(
        ri.read_fill(PhysicalAddress(0x4000), 0x4000),
        Some(crate::ri::RowAccess::Hit)
    );
    guest.ram[0x2000..0x2018].fill(0xff);
    transfer(&mut guest, 0x800, 0x2000, 8, length);
    guest.device_deadlines = guest.next_device_deadlines();
    let mut oracle = restore(&guest.snapshot());

    // No beat until tick 56. Even the shortest grouped countdown invalidates RI.
    assert_eq!(guest.skip_stall_ticks(&through(33), DEBT), Ok(true));
    check_boundary(&guest, 33, 72);
    assert!(guest.ri.as_mut().unwrap().forget_read_row(0x4000).is_none());

    let end = through(60);
    assert_eq!(guest.run(end), oracle.run_integer_ir(end).run);
    check_boundary(&guest, 60, 72);
    assert_eq!(guest.state_digest(), oracle.state_digest());
    let rsp = guest.rsp.as_ref().unwrap();
    // For each all-ones byte the model keeps bit i when digest byte i
    // is below 128. Calculated separately with SHA-256 over
    // b"pinch64/rdram-current/v1\0" + tick (BE64) + byte address (BE32).
    for (offset, expected) in [
        (0, 0x7cd1_95fb),
        (4, 0x3608_de43), // tick 56
        (8, 0x97d1_60b9),
        (12, 0xf413_bcbb), // tick 58
        (16, 0xe519_dc81),
        (20, 0xbd5e_55a8), // tick 60
    ] {
        assert_eq!(
            rsp.read_local_word(PhysicalAddress(0x0400_0800 + offset)),
            Some(expected)
        );
    }
}
