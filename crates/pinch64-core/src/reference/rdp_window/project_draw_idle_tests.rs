// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::dp::{Dpc, Submitter};
use crate::reference::IDLE_BRANCH;
use crate::rsp::Rsp;
use crate::{
    DelaySlot, ExecutionExit, GuestTime, PhysicalAddress, RdpOutput, RdpWrite, RunReport,
    RunRequest, VirtualAddress,
};

const BRANCH: VirtualAddress = VirtualAddress(0xffff_ffff_8000_1000);
const FIRST_VI_LINE: u64 = 3944;
const FRAMEBUFFER: std::ops::Range<usize> = 0x3000..0x3080;
const SECOND_RECTANGLE: [u32; 2] = [0x3600_8004, 0x0000_4000];

fn setup(start: u64, slot: u32, microcode: &[u32]) -> Machine {
    setup_pair(start, [IDLE_BRANCH, slot], microcode)
}

fn setup_pair(start: u64, pair: [u32; 2], microcode: &[u32]) -> Machine {
    let program: Vec<_> = pair.into_iter().flat_map(u32::to_be_bytes).collect();
    let mut machine =
        Machine::load_kernel_test_program(PhysicalAddress(0x1000), BRANCH, &program).unwrap();
    machine.cop0.as_mut().unwrap().config |= 1;
    machine.cpu.gpr[3] = 0xffff_ffff_8000_3000;
    assert_eq!(
        machine
            .run(RunRequest {
                stop_at: None,
                instruction_budget: 2,
                event_at: None,
            })
            .retired,
        2
    );
    assert_eq!(machine.cpu.pc, BRANCH);

    machine.cpu.time = GuestTime::from_ticks(start);
    let mut vi = crate::vi::Vi::cartridge(crate::Television::Ntsc);
    vi.write(0, 2);
    vi.write(3, 2);
    vi.write(6, 525);
    vi.write(8, 3093);
    vi.write(10, 0x0002_0008);
    assert_eq!(vi.next_line_tick(), FIRST_VI_LINE);
    machine.vi = Some(vi);

    let mut rsp = Rsp::default();
    rsp.enable_cpu_clock();
    for (index, word) in microcode.iter().copied().enumerate() {
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * index as u32), word));
    }
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 1));
    machine.rsp = Some(rsp);

    for (index, byte) in SECOND_RECTANGLE
        .into_iter()
        .flat_map(u32::to_be_bytes)
        .enumerate()
    {
        machine
            .record_test_write(PhysicalAddress(40 + index as u32), byte)
            .unwrap();
    }
    machine.dp = Some(Dpc::default());
    assert!(machine.set_rdp_output(RdpOutput::Host));
    let dpc = machine.dp.as_mut().unwrap();
    let commands: [[u32; 2]; 5] = [
        [0x3f10_001f, 0x3000],      // RGBA16 32-pixel color image.
        [0x2d00_0000, 0x0007_c010], // Scissor extent.
        [0x2f30_0000, 0],           // Fill cycle.
        [0x3700_0000, 0xf801_f801], // Fill red.
        [0x3600_4004, 0],           // Fill through (1, 1).
    ];
    let fetch = |address: u32, _: bool| {
        let words = commands.get(address as usize / 8)?;
        Some(std::array::from_fn(|i| words[i / 4].to_be_bytes()[i % 4]))
    };
    assert!(dpc.write(0, 0, machine.cpu.time, fetch, Submitter::Rsp.into(), None));
    assert!(dpc.write(4, 40, machine.cpu.time, fetch, Submitter::Rsp.into(), None));
    assert!(machine.can_extend_pending_draw());
    machine
}

fn pair(machine: &Machine) -> [Machine; 2] {
    let snapshot = machine.snapshot();
    ["off", "on"].map(|_| {
        let mut fresh = Machine::new(BRANCH);
        fresh.restore(&snapshot);
        fresh
    })
}

fn compare_return(machines: &[Machine; 2]) {
    assert_eq!(machines[0].cpu.pc, machines[1].cpu.pc);
    assert_eq!(machines[0].cpu.delay_slot, machines[1].cpu.delay_slot);
    assert_eq!(machines[0].idle_hint, machines[1].idle_hint);
    assert_eq!(machines[0].stall_accrued, machines[1].stall_accrued);
    assert_eq!(machines[0].state_digest(), machines[1].state_digest());
    let restored = pair(&machines[1]);
    assert_eq!(restored[0].state_digest(), machines[0].state_digest());
}

fn advance(machine: Machine, budget: u64, expected_retired: u64) -> [Machine; 2] {
    let mut machines = pair(&machine);
    for (index, machine) in machines.iter_mut().enumerate() {
        let capture = machine.take_rdp_commands().unwrap();
        assert_eq!(capture.commands.len(), 5);
        let targets = std::slice::from_ref(&FRAMEBUFFER);
        let admit = |_, _: &Range<usize>| panic!("unexpected draw admission");
        let progress = if index == 0 {
            machine.advance_pending_draw_mode::<false>(budget, targets, admit)
        } else {
            machine.advance_pending_draw(budget, targets, admit)
        };
        assert_eq!(progress.retired, expected_retired);
        assert!(!progress.joined);
    }
    compare_return(&machines);
    machines
}

fn expect_slot(machine: &Machine) {
    assert_eq!(machine.cpu.pc, VirtualAddress(BRANCH.0 + 4));
    assert_eq!(
        machine.cpu.delay_slot,
        Some(DelaySlot {
            branch_pc: BRANCH,
            resume_pc: BRANCH,
        })
    );
}

fn cpu_request(budget: u64) -> RunRequest {
    RunRequest {
        stop_at: None,
        instruction_budget: budget,
        event_at: None,
    }
}

#[test]
fn projection_reserves_one_retirement_and_honors_the_original_clock_cap() {
    // Four VXOR v0, v0, v0 instructions, a branch back, and its delay slot.
    let vectors = [
        0x4a00_002c,
        0x4a00_002c,
        0x4a00_002c,
        0x4a00_002c,
        0x1000_fffb,
        0,
    ];
    let machine = setup(36, 0, &vectors);
    let [mut direct, _] = pair(&machine);
    assert_eq!(direct.project_draw_idle(7, FIRST_VI_LINE), (7, 7, false));
    expect_slot(&direct);
    for (budget, elapsed) in [(8, 7), (2000, 1024)] {
        let [copy, _] = pair(&machine);
        for end in advance(copy, budget, elapsed) {
            assert_eq!(end.cpu.time.ticks(), 36 + elapsed);
            assert!(end.idle_hint);
            if elapsed == 7 {
                expect_slot(&end);
            } else {
                assert_eq!(end.cpu.pc, BRANCH);
                assert!(end.cpu.delay_slot.is_none());
            }
        }
    }
}

#[test]
fn cached_flag_wait_stops_before_the_guarded_load_during_mi_upper() {
    let mut machine = setup_pair(36, [0x5040_ffff, 0x8c62_0000], &[IDLE_BRANCH, 0]);
    machine.cpu_stall = Some(Default::default());
    assert!(
        machine
            .mi
            .get_or_insert_with(Default::default)
            .write_word(PhysicalAddress(0x0430_0000), 0x2000)
    );
    // The pending-draw guard stops before the memory instruction even
    // though the cached load can complete after publication.
    for mut end in advance(machine, 17, 1) {
        expect_slot(&end);
        assert_eq!(end.cpu.time.ticks(), 37);
        end.complete_rdp(&[RdpWrite {
            address: 0x3000,
            bytes: &[0xf8, 1, 0xf8, 1],
        }])
        .unwrap();
        assert_eq!(end.run(cpu_request(1)).retired, 1);
        assert_eq!(end.cpu.pc, BRANCH);
        assert_eq!(end.cpu.gpr[2], 0); // still the resident data, not the draw
        assert_eq!(end.cpu_stall.unwrap().pending, 1);
    }
}

#[test]
fn cached_flag_wait_counts_only_retirements_with_a_pending_draw() {
    // Read a resident word whose backing store is an unpublished draw
    // target. The guard also permits this cache hit when stepping.
    let mut machine = setup_pair(36, [0x5040_ffff, 0x8c62_0000], &[IDLE_BRANCH, 0]);
    machine.cpu_stall = Some(Default::default());
    // 16 retirements consume 23 clocks and leave a stall. At the clock
    // cap 341 complete laps and a branch have retired.
    for (budget, retired, ticks, pending) in [(17, 16, 23, 1), (2000, 683, 1024, 0)] {
        let [copy, _] = pair(&machine);
        let [control, projected] = advance(copy, budget, retired);
        assert_eq!(projected.cpu.time.ticks(), 36 + ticks);
        assert_eq!(projected.cpu_stall.unwrap().pending, pending);
        assert_eq!(control.stall_ticks_skipped(), 0);
        assert!(projected.stall_ticks_skipped() > 0);
    }
}

#[test]
fn one_projected_branch_keeps_the_previous_idle_hint() {
    // From 39 the first due RSP clock is 41. The branch at 40 is the
    // only retirement that may project before that external word.
    let mut machine = setup(39, 0, &[0x4002_5800, 0]);
    machine.idle_hint = false;
    machine.stall_accrued = 27;
    assert_eq!(machine.project_draw_idle(7, FIRST_VI_LINE), (1, 1, false));
    expect_slot(&machine);
    assert!(!machine.idle_hint);
    assert_eq!(machine.stall_accrued, 0);
    assert_eq!(machine.cpu.time.ticks(), 40);
}

#[test]
fn the_count_match_uses_an_ordinary_tick_and_does_not_end_a_masked_window() {
    for (status, elapsed) in [(0, 7), (0x8001, 4)] {
        let mut machine = setup(36, 0, &[IDLE_BRANCH, 0]);
        let cop0 = machine.cop0.as_mut().unwrap();
        cop0.status = status;
        cop0.compare = 20; // Count = floor(PClock / 2), IRQ becomes pending at 40.
        for end in advance(machine, 8, elapsed) {
            assert_eq!(end.cpu.time.ticks(), 36 + elapsed);
            let cop0 = end.cop0.as_ref().unwrap();
            assert_ne!(cop0.read_word(13, end.cpu.time, false).unwrap() & 0x8000, 0);
            if elapsed == 7 {
                expect_slot(&end);
            } else {
                assert_eq!(end.cpu.pc, BRANCH);
                assert!(end.cpu.delay_slot.is_none());
            }
        }
    }
}

#[test]
fn vi_deadline_excludes_the_first_observing_tick() {
    let machine = setup(3940, 0, &[0x2401_0007, 0xac01_0000, 0xac01_0004]);
    for end in advance(machine, 20, 3) {
        assert_eq!(end.cpu.time.ticks(), 3943);
        expect_slot(&end);
        assert!(!end.vi.as_ref().unwrap().interrupt_pending());
        let rsp = end.rsp.as_ref().unwrap();
        assert_eq!(rsp.read_local_word(PhysicalAddress(0x0400_0000)), Some(7));
        assert_eq!(rsp.read_local_word(PhysicalAddress(0x0400_0004)), Some(0));
    }
}

#[test]
fn other_delay_slots_preserve_ordinary_retirements() {
    // A slot that counts in its own register is projected as an idle
    // loop. One that writes from another register is stepped.
    for (slot, start, value, projected) in [
        (0x2442_0001, None, 4, true), // addiu $2, $2, 1
        // A projection can start before any slot sign-extends the word.
        (0x2442_0001, Some(0x0000_0001_0000_0005), 8, true),
        (0x2462_0001, None, 0xffff_ffff_8000_3001, false), // addiu $2, $3, 1
    ] {
        let mut machine = setup(36, slot, &[0; 8]);
        if let Some(start) = start {
            machine.cpu.gpr[2] = start;
        }
        for end in advance(machine, 8, 7) {
            assert_eq!(end.cpu.time.ticks(), 43);
            expect_slot(&end);
            assert_eq!(end.cpu.register(2), Some(value));
            assert_eq!(end.idle_hint, projected);
        }
    }
}

#[test]
fn a_counting_slot_keeps_the_whole_register_until_it_retires() {
    // The first RSP word ends the projection after the branch clock.
    // ADDIU has not run, so the register still holds all 64 bits.
    for start in [37, 38] {
        for budget in [4, 5, 8] {
            let mut machine = setup(start, 0x2442_0001, &[0xfc00_0000]);
            machine.cpu.gpr[2] = 0x0000_0001_0000_0005;
            for end in advance(machine, budget, 1) {
                expect_slot(&end);
                assert_eq!(end.cpu.register(2), Some(0x0000_0001_0000_0005));
            }
        }
    }
}

#[test]
fn an_unsupported_local_word_is_owed_after_publication_and_snapshot() {
    const UNKNOWN: u32 = 0xfc00_0000;
    let machine = setup(36, 0, &[0x2401_0007, 0xac01_0000, UNKNOWN, 0xac01_0004]);
    let mut machines = advance(machine, 20, 5);
    for end in &mut machines {
        assert_eq!(end.cpu.time.ticks(), 41);
        expect_slot(end);
        let rsp = end.rsp.as_ref().unwrap();
        assert!(rsp.cpu_clock_tick_pending());
        assert_eq!(rsp.read_local_word(PhysicalAddress(0x0400_0000)), Some(7));
        assert_eq!(rsp.read_local_word(PhysicalAddress(0x0400_0004)), Some(0));
        let [mut resumed, _] = pair(end);
        assert_eq!(
            resumed.run(cpu_request(1)).exit,
            ExecutionExit::RdpOutputPending
        );
        assert_eq!(resumed.cpu.time.ticks(), 41);
        resumed
            .complete_rdp(&[RdpWrite {
                address: 0x3000,
                bytes: &[0xf8, 1, 0xf8, 1],
            }])
            .unwrap();
        assert_eq!(
            resumed.run(cpu_request(1)),
            RunReport {
                retired: 0,
                exit: ExecutionExit::RspUnsupportedInstruction {
                    pc: 8,
                    word: UNKNOWN
                },
            }
        );
        assert_eq!(resumed.cpu.time.ticks(), 41);
        expect_slot(&resumed);
        let rsp = resumed.rsp.as_ref().unwrap();
        assert_eq!(rsp.read_local_word(PhysicalAddress(0x0400_0004)), Some(0));
        assert!(rsp.cpu_clock_tick_pending());
        *end = resumed;
    }
    compare_return(&machines);
}

#[test]
fn the_first_cop0_and_break_ticks_use_the_guarded_path() {
    // The first two SP clocks at 38 and 39 establish local work. At 41,
    // DPC_CLOCK must refuse through DrawDpc and BREAK must halt on that tick.
    for (third, owed) in [(0x4002_6000, true), (0x0000_000d, false)] {
        let machine = setup(36, 0, &[0x2401_0007, 0xac01_0000, third, 0]);
        for end in advance(machine, 6, 5) {
            expect_slot(&end);
            assert_eq!(end.cpu.time.ticks(), 41);
            let rsp = end.rsp.as_ref().unwrap();
            assert_eq!(rsp.read_local_word(PhysicalAddress(0x0400_0000)), Some(7));
            assert_eq!(rsp.cpu_clock_tick_pending(), owed);
            assert_eq!(rsp.cpu_clock_idle(), !owed);
        }
    }
}

#[cfg(feature = "native-rsp")]
#[test]
fn a_draw_refused_rsp_issue_counts_once_after_publication() {
    // At ticks 39 and 41 the local prefix issues. DPC_CLOCK at 42 needs
    // publication. The next CPU tick (43) has no new RSP clock.
    check_refused_clock(&[0x2401_0007, 0xac01_0000, 0x4002_6000, 0], (2, 0), (3, 0));
    // SW and VXOR issue together at 41. The next VXOR shares the refused
    // clock with DPC_CLOCK. Neither word counts until that read succeeds.
    check_refused_clock(
        &[
            0x2401_0007,
            0xac01_0000,
            0x4a02_096c,
            0x4a04_19ac,
            0x4002_6000,
            0,
        ],
        (3, 1),
        (5, 2),
    );
}

#[cfg(feature = "native-rsp")]
fn check_refused_clock(words: &[u32], before: (u64, u64), after: (u64, u64)) {
    let mut guest = setup(38, 0, words);
    let counts = |m: &Machine| {
        let issues = m.rsp_issue_stats().unwrap();
        (issues.outside, issues.pairs)
    };
    guest.set_native_rsp(false);
    guest.enable_rsp_issue_stats();
    guest.take_rdp_commands().unwrap();
    let progress = guest.advance_pending_draw(5, &[FRAMEBUFFER], |_, _| unreachable!());
    assert_eq!(progress.retired, 4);
    assert_eq!(guest.cpu.time.ticks(), 42);
    assert_eq!(counts(&guest), before);
    assert!(guest.rsp.as_ref().unwrap().cpu_clock_tick_pending());
    guest
        .complete_rdp(&[RdpWrite {
            address: 0x3000,
            bytes: &[0xf8, 1, 0xf8, 1],
        }])
        .unwrap();
    assert_eq!(guest.run(cpu_request(0)).retired, 0);
    assert_eq!(guest.cpu.time.ticks(), 42);
    assert_eq!(counts(&guest), before);
    assert_eq!(guest.run(cpu_request(1)).retired, 1);
    assert_eq!(guest.cpu.time.ticks(), 43);
    assert!(!guest.rsp.as_ref().unwrap().cpu_clock_tick_pending());
    assert_eq!(counts(&guest), after);
}

#[test]
fn draw_admission_retains_dirty_pages_across_later_projection() {
    // WR_LEN at PClock 39 schedules the first beat 25 ticks later, at 64.
    // The last three NOPs (65-68) issue after the beat as a second isolated
    // local prefix, so the dirty page must survive that projection until
    // DPC_END at 69 fetches the next rectangle. A beat into the color image
    // stops the window at 63, before the beat.
    const DATA: [u8; 8] = [0xa1, 0xb2, 0xc3, 0xd4, 0x10, 0x20, 0x30, 0x40];
    for (dma_at, expected_retired) in [(0x2010, 33), (0x3000, 27)] {
        let mut microcode = vec![0x2401_0007, 0x4081_1800, 0x2402_0030];
        microcode.extend([0; 18]);
        microcode.push(0x4082_4800);
        let mut machine = setup(36, 0, &microcode);
        let rsp = machine.rsp.as_mut().unwrap();
        assert!(rsp.write_reg(PhysicalAddress(0x0404_0000), 0));
        assert!(rsp.write_reg(PhysicalAddress(0x0404_0004), dma_at));
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_0000), 0xa1b2_c3d4));
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_0004), 0x1020_3040));
        let mut machines = pair(&machine);
        for (index, end) in machines.iter_mut().enumerate() {
            let first = end.take_rdp_commands().unwrap();
            assert_eq!(first.commands.len(), 5);
            let mut admissions = 0;
            let targets = std::slice::from_ref(&FRAMEBUFFER);
            let admit = |registers: RdpDrawRegisters, dirty: &Range<usize>| {
                assert_eq!(registers.color_image, Some([0x3f10_001f, 0x3000]));
                assert_eq!(dirty, &(0x2000..0x3000));
                admissions += 1;
                true
            };
            let progress = if index == 0 {
                end.advance_pending_draw_mode::<false>(40, targets, admit)
            } else {
                end.advance_pending_draw(40, targets, admit)
            };
            assert_eq!(progress.retired, expected_retired);
            assert_eq!(end.cpu.time.ticks(), 36 + expected_retired);
            assert_eq!(progress.joined, dma_at == 0x2010);
            assert_eq!(admissions, usize::from(progress.joined));
            let next = end.take_rdp_commands().unwrap();
            if progress.joined {
                assert_eq!(next.commands.len(), 1);
                assert_eq!(&next.commands[0], &SECOND_RECTANGLE);
                assert_eq!(
                    end.observe_bytes(PhysicalAddress(dma_at), 8),
                    Some(DATA.as_slice())
                );
                expect_slot(end);
            } else {
                assert!(next.commands.is_empty());
                assert_eq!(
                    end.observe_bytes(PhysicalAddress(dma_at), 8),
                    Some([0; 8].as_slice())
                );
                assert!(end.rsp.as_ref().unwrap().dma_active());
            }
        }
        compare_return(&machines);
    }
}

#[test]
fn projected_branch_consumes_a_prior_fpr_dependency() {
    let mut machine = setup(36, 0, &[0; 8]);
    // A one-clock MOV.D to f2 has retired as the draw becomes pending.
    machine.cpu_stall = Some(crate::cpu_stall::CpuStall {
        cop1_result: Some(2),
        ..Default::default()
    });
    for end in advance(machine, 8, 7) {
        assert_eq!(end.cpu_stall.unwrap().cop1_result, None);
    }
}

#[test]
fn a_count_sample_waits_for_publication_before_an_instruction_refill() {
    let target = VirtualAddress(BRANCH.0 + 32);
    let mut machine = setup(1, 0, &[0; 8]);
    machine.cpu_stall = Some(Default::default());
    machine.cpu.pc = VirtualAddress(BRANCH.0 + 28);
    let mut bytes = [0_u8; 32];
    bytes[28..].copy_from_slice(&0x4009_4800_u32.to_be_bytes());
    machine
        .icache
        .as_mut()
        .unwrap()
        .fill(BRANCH, PhysicalAddress(0x1000), bytes);
    machine.cpu.gpr[9] = 0xaaaa;
    let hit = machine.snapshot();
    let mut warm = Machine::new(BRANCH);
    warm.restore(&hit);
    warm.icache
        .as_mut()
        .unwrap()
        .fill(target, PhysicalAddress(0x1020), [0; 32]);
    for cold in advance(machine, 2, 0) {
        assert_eq!(cold.cpu.time.ticks(), 1);
        assert_eq!(cold.cpu.gpr[9], 0xaaaa);
        assert_eq!(cold.cached_kernel_instruction(target), None);
    }
    for ready in advance(warm, 2, 1) {
        assert_eq!(ready.cpu.time.ticks(), 2);
        assert_eq!(ready.cpu.gpr[9], 0);
    }
}

fn pending_draw_setup(start: u64, pair: &[u32], microcode: &[u32]) -> Machine {
    let program: Vec<_> = pair.iter().copied().flat_map(u32::to_be_bytes).collect();
    let mut machine =
        Machine::load_kernel_test_program(PhysicalAddress(0x1000), BRANCH, &program).unwrap();
    machine.cop0.as_mut().unwrap().config |= 1;
    machine.cpu.gpr[3] = 0xffff_ffff_8000_3000;
    assert_eq!(
        machine
            .run(RunRequest {
                stop_at: None,
                instruction_budget: 2,
                event_at: None,
            })
            .retired,
        2
    );
    assert_eq!(machine.cpu.pc, BRANCH);

    machine.cpu.time = GuestTime::from_ticks(start);
    let mut vi = crate::vi::Vi::cartridge(crate::Television::Ntsc);
    vi.write(0, 2);
    vi.write(3, 2);
    vi.write(6, 525);
    vi.write(8, 3093);
    vi.write(10, 0x0002_0008);
    assert_eq!(vi.next_line_tick(), FIRST_VI_LINE);
    machine.vi = Some(vi);

    let mut rsp = Rsp::default();
    rsp.enable_cpu_clock();
    for (index, word) in microcode.iter().copied().enumerate() {
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * index as u32), word));
    }
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 1));
    machine.rsp = Some(rsp);

    for (index, byte) in SECOND_RECTANGLE
        .into_iter()
        .flat_map(u32::to_be_bytes)
        .enumerate()
    {
        machine
            .record_test_write(PhysicalAddress(40 + index as u32), byte)
            .unwrap();
    }
    machine.dp = Some(Dpc::default());
    assert!(machine.set_rdp_output(RdpOutput::Host));
    let dpc = machine.dp.as_mut().unwrap();
    let commands: [[u32; 2]; 5] = [
        [0x3f10_001f, 0x3000],      // RGBA16 32-pixel color image.
        [0x2d00_0000, 0x0007_c010], // Scissor extent.
        [0x2f30_0000, 0],           // Fill cycle.
        [0x3700_0000, 0xf801_f801], // Fill red.
        [0x3600_4004, 0],           // Fill through (1, 1).
    ];
    let fetch = |address: u32, _: bool| {
        let words = commands.get(address as usize / 8)?;
        Some(std::array::from_fn(|i| words[i / 4].to_be_bytes()[i % 4]))
    };
    assert!(dpc.write(0, 0, machine.cpu.time, fetch, Submitter::Rsp.into(), None));
    assert!(dpc.write(4, 40, machine.cpu.time, fetch, Submitter::Rsp.into(), None));
    assert!(machine.can_extend_pending_draw());
    machine
}

#[test]
fn a_postponed_watch_keeps_the_draw_window_closed() {
    let mut machine = pending_draw_setup(
        36,
        &[IDLE_BRANCH, 0, 0x4085_6000, 0x2413_0007, IDLE_BRANCH, 0],
        &[IDLE_BRANCH, 0],
    );
    // mtc0 a1, Status would clear EXL, and the next word is the Watch site.
    let status = machine.cop0.as_ref().unwrap().status;
    machine.cpu.gpr[5] = u64::from(status);
    machine.cop0.as_mut().unwrap().status = status | 2;
    machine.cop0.as_mut().unwrap().watch_pending = Some(crate::cop0::PendingWatch {
        address: VirtualAddress(0xffff_ffff_a000_2014),
        store: true,
    });
    machine.cpu.pc = VirtualAddress(BRANCH.0 + 8);
    assert!(!machine.can_extend_pending_draw());
    assert!(!machine.can_step_with_draw_pending());
    let capture = machine.take_rdp_commands().unwrap();
    assert_eq!(capture.commands.len(), 5);
    let targets = std::slice::from_ref(&FRAMEBUFFER);
    let progress = machine.advance_pending_draw(3, targets, |_, _: &Range<usize>| false);
    assert_eq!(progress.retired, 0);
    assert!(machine.cop0.as_ref().unwrap().watch_pending.is_some());
    assert!(
        machine.cpu.gpr[19] != 7,
        "draw window executed the Watch site without delivering the postponed Watch"
    );
}

#[test]
fn store_tracking_keeps_the_draw_window_closed() {
    let mut machine = pending_draw_setup(36, &[IDLE_BRANCH, 0], &[IDLE_BRANCH, 0]);
    machine.enable_code_store_record();
    assert!(!machine.can_extend_pending_draw());
}

#[test]
fn the_retire_record_keeps_the_draw_window_closed_until_it_is_taken() {
    let mut machine = pending_draw_setup(36, &[IDLE_BRANCH, 0], &[IDLE_BRANCH, 0]);
    assert!(machine.can_extend_pending_draw());
    machine.enable_retire_record();
    assert!(!machine.can_extend_pending_draw());
    // A pending-draw step would retire outside the record's one place.
    let targets = std::slice::from_ref(&FRAMEBUFFER);
    let progress = machine.advance_pending_draw(64, targets, |_, _: &Range<usize>| false);
    assert_eq!(progress.retired, 0);
    assert_eq!(machine.take_retire_record(), Some(Default::default()));
    assert!(machine.can_extend_pending_draw());
}
