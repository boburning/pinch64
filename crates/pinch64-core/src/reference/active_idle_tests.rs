// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::{GuestTime, RdpOutput, rsp::Rsp};

const BRANCH_PHYSICAL: PhysicalAddress = PhysicalAddress(0x1000);
const BRANCH: VirtualAddress = VirtualAddress(0xffff_ffff_8000_1000);
const SLOT: VirtualAddress = VirtualAddress(BRANCH.0 + 4);

fn request(budget: u64) -> RunRequest {
    RunRequest {
        stop_at: None,
        instruction_budget: budget,
        event_at: None,
    }
}

fn run(machine: &mut Machine, budget: u64) -> RunReport {
    machine.run(request(budget))
}

fn run_unbatched(machine: &mut Machine, request: RunRequest) -> RunReport {
    // The mixed integer interpreter uses the ordinary per-instruction loop.
    machine.run_integer_ir(request).run
}

// j BRANCH: the same unconditional self-loop as IDLE_BRANCH.
const SELF_JUMP: u32 = 0x0800_0400;

fn setup(slot: u32, microcode: &[u32]) -> Machine {
    setup_loop(IDLE_BRANCH, slot, microcode)
}

fn setup_loop(branch: u32, slot: u32, microcode: &[u32]) -> Machine {
    let program: Vec<_> = [branch, slot]
        .into_iter()
        .flat_map(u32::to_be_bytes)
        .collect();
    let mut machine = Machine::load_kernel_test_program(BRANCH_PHYSICAL, BRANCH, &program).unwrap();
    machine.cop0.as_mut().unwrap().config |= 1; // Cached KSEG0.
    assert_eq!(run(&mut machine, 2).retired, 2);
    assert_eq!(machine.cpu.pc, BRANCH);
    load_rsp(&mut machine, microcode);
    machine
}

fn load_rsp(machine: &mut Machine, microcode: &[u32]) {
    let mut rsp = Rsp::default();
    rsp.enable_cpu_clock();
    for (index, word) in microcode.iter().copied().enumerate() {
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * index as u32), word));
    }
    machine.rsp = Some(rsp);
}

fn start_rsp(machine: &mut Machine, flags: u32) {
    assert!(
        machine
            .rsp
            .as_mut()
            .unwrap()
            .write_reg(PhysicalAddress(0x0404_0010), 1 | flags)
    );
}

fn variants(snapshot: &crate::Snapshot) -> [Machine; 2] {
    let mut control = Machine::new(BRANCH);
    control.restore(snapshot);
    let mut candidate = Machine::new(BRANCH);
    candidate.restore(snapshot);
    [control, candidate]
}

fn flag_wait(branch: u32, flag: u32, microcode: &[u32]) -> Machine {
    let program: Vec<_> = [
        branch,
        0x8c62_fffc, // lw v0, -4(v1)
        0x2404_0001, // addiu a0, zero, 1
    ]
    .into_iter()
    .flat_map(u32::to_be_bytes)
    .collect();
    let mut machine = Machine::load_kernel_test_program(BRANCH_PHYSICAL, BRANCH, &program).unwrap();
    machine.cop0.as_mut().unwrap().config |= 1;
    machine.cpu.gpr[2] = flag as i32 as i64 as u64;
    machine.cpu.gpr[3] = 0xffff_ffff_8000_2004;
    machine.ram[0x2000..0x2004].copy_from_slice(&flag.to_be_bytes());
    // Fill both caches before enabling timed execution.
    assert_eq!(run_unbatched(&mut machine, request(2)).retired, 2);
    assert_eq!(machine.cpu.pc, BRANCH);
    machine.cpu.time = GuestTime::from_ticks(30);
    machine.cpu_stall = Some(Default::default());
    if !microcode.is_empty() {
        load_rsp(&mut machine, microcode);
        start_rsp(&mut machine, 0);
    }
    machine
}

#[test]
fn busy_poll_during_a_cached_wait_must_execute_its_slot() {
    // With a one-beat transfer ending at 55, reads at 32, 41 and 50
    // see busy and 59 sees idle. All four slots execute before SW at 66.
    for (slot, value) in [(0, 0), (0x2484_0001, 4)] {
        let program = [
            0x4003_3000, // mfc0 r3, SP_DMA_BUSY
            0x1460_fffe, // bne r3, zero, -2
            slot,        // nop or addiu r4, r4, 1
            0xac04_0180, // sw r4, 0x180(zero)
            0x0000_000d, // break
        ];
        let mut m = flag_wait(0x5040_ffff, 0, &program);
        let rsp = m.rsp.as_mut().unwrap();
        let result = PhysicalAddress(0x0400_0180);
        assert!(rsp.write_local_word(result, u32::MAX));
        assert!(rsp.write_reg(PhysicalAddress(0x0404_0008), 7));
        let [mut control, _] = variants(&m.snapshot());
        for (tick, expected) in [(65, u32::MAX), (66, value)] {
            let req = RunRequest {
                event_at: Some(GuestTime::from_ticks(tick)),
                ..request(100)
            };
            assert_eq!(m.run(req), run_unbatched(&mut control, req));
            assert_eq!(m.cpu.time.ticks(), tick);
            assert_eq!(
                m.rsp.as_ref().unwrap().read_local_word(result),
                Some(expected)
            );
            assert_eq!(m.state_digest(), control.state_digest());
        }
    }
}

#[test]
fn cached_flag_wait_preserves_branch_load_and_interlock_at_event_and_resume() {
    let counter = [0x2421_0001, 0x0800_0000, 0];
    for code in [&[][..], &counter] {
        let machine = flag_wait(0x5040_ffff, 0, code); // beql v0, zero, .
        // Ten complete laps end at tick 60. The next LW retires at 62
        // but the following branch cannot issue until after tick 63.
        for (tick, retired, pc, pending) in
            [(61, 21, SLOT, 0), (62, 22, BRANCH, 1), (63, 22, BRANCH, 0)]
        {
            let [mut control, mut candidate] = variants(&machine.snapshot());
            let at = GuestTime::from_ticks(tick);
            let req = RunRequest {
                event_at: Some(at),
                ..request(100)
            };
            let expected = RunReport {
                exit: ExecutionExit::EventDue { at },
                retired,
            };
            assert_eq!(run_unbatched(&mut control, req), expected);
            assert_eq!(candidate.run(req), expected);
            assert_eq!(candidate.cpu.pc, pc);
            assert_eq!(candidate.cpu.delay_slot.is_some(), pc == SLOT);
            assert_eq!(candidate.cpu_stall.unwrap().pending, pending);
            assert_eq!(candidate.state_digest(), control.state_digest());
            assert!(candidate.stall_ticks_skipped() > 0);
            let [mut resumed, _] = variants(&candidate.snapshot());
            assert_eq!(
                run(&mut resumed, 11),
                run_unbatched(&mut control, request(11))
            );
            assert_eq!(resumed.state_digest(), control.state_digest());
        }
    }
}

#[test]
fn cached_flag_wait_reads_the_resident_signed_word_and_stops_before_stall() {
    let mut candidate = flag_wait(0x1402_ffff, 0x8000_0001, &[]); // bne zero, v0, .
    // A non-coherent writer has cleared backing memory.
    candidate.ram[0x2000..0x2004].fill(0);
    let [mut control, _] = variants(&candidate.snapshot());
    assert_eq!(
        run(&mut candidate, 24),
        run_unbatched(&mut control, request(24))
    );
    assert_eq!(candidate.cpu.time.ticks(), 65);
    assert_eq!(candidate.cpu.pc, BRANCH);
    assert_eq!(candidate.cpu.gpr[2], 0xffff_ffff_8000_0001);
    assert_eq!(candidate.cpu_stall.unwrap().pending, 1);
    assert_eq!(candidate.state_digest(), control.state_digest());
    assert!(candidate.idle_ticks_skipped() > 0);
}

#[test]
fn cached_flag_wait_leaves_a_changed_load_and_annulled_slot_for_the_cpu() {
    let mut machine = flag_wait(0x5040_ffff, 0, &[IDLE_BRANCH, 0]);
    machine.device_deadlines = machine.next_device_deadlines();
    let data = VirtualAddress(0xffff_ffff_8000_2000);
    // A handler wrote the flag through the cached alias.
    machine.write_word(data, 1).unwrap();
    assert_eq!(machine.retire_active_rsp_idle(&request(20), 0), (0, None));
    let [mut control, mut candidate] = variants(&machine.snapshot());
    // BEQL takes the branch, LW reads one, tick 33 interlocks.
    // The next BEQL annuls its slot at 35 without retiring it.
    assert_eq!(
        run(&mut candidate, 4),
        run_unbatched(&mut control, request(4))
    );
    assert_eq!(candidate.cpu.gpr[2], 1);
    assert_eq!(candidate.cpu.gpr[4], 1);
    assert_eq!(candidate.cpu.time.ticks(), 36); // a0 written after the annul
    assert_eq!(candidate.state_digest(), control.state_digest());
    // A watched load must still report its fault in the delay slot.
    machine.cop0.as_mut().unwrap().watch_lo = 0x2002;
    machine.write_word(data, 0).unwrap();
    assert_eq!(machine.retire_active_rsp_idle(&request(20), 0), (0, None));
    assert_eq!(
        run(&mut machine, 4),
        RunReport {
            retired: 1,
            exit: ExecutionExit::WatchpointDelivered {
                address: data,
                access: Access::Load
            },
        }
    );
    assert_eq!(machine.cop0.as_ref().unwrap().epc, BRANCH);
}

#[test]
fn cached_flag_wait_delivers_compare_after_the_owed_load_clock() {
    let mut machine = flag_wait(0x1040_ffff, 0, &[IDLE_BRANCH, 0]); // beq v0, zero, .
    let cop0 = machine.cop0.as_mut().unwrap();
    cop0.status = 0x8001;
    cop0.compare = 31; // tick 62, as the eleventh load retires
    let [mut control, mut candidate] = variants(&machine.snapshot());
    let interrupt = RunReport {
        exit: ExecutionExit::InterruptDelivered,
        retired: 22,
    };
    assert_eq!(run_unbatched(&mut control, request(100)), interrupt);
    assert_eq!(run(&mut candidate, 100), interrupt);
    assert_eq!(candidate.cpu.time.ticks(), 63);
    assert_eq!(candidate.cop0.as_ref().unwrap().epc, BRANCH);
    assert_eq!(candidate.cpu_stall.unwrap().pending, 0);
    assert_eq!(candidate.state_digest(), control.state_digest());
}

#[test]
fn cached_flag_wait_keeps_a_faulting_rsp_tick_on_a_cpu_stall() {
    let mut code = [0; 8];
    code[7] = 0xfc00_0000; // Eighth RSP issue, at tick 42.
    let machine = flag_wait(0x5440_ffff, 1, &code); // bnel v0, zero, .
    let [mut control, mut candidate] = variants(&machine.snapshot());
    for retired in [8, 0] {
        let fault = RunReport {
            exit: ExecutionExit::RspUnsupportedInstruction {
                pc: 28,
                word: code[7],
            },
            retired,
        };
        assert_eq!(run_unbatched(&mut control, request(40)), fault);
        assert_eq!(run(&mut candidate, 40), fault);
        assert_eq!(candidate.cpu.time.ticks(), 42);
        assert!(candidate.rsp.as_ref().unwrap().cpu_clock_tick_pending());
        assert_eq!(candidate.state_digest(), control.state_digest());
        let [resumed, _] = variants(&candidate.snapshot());
        candidate = resumed;
    }
}

#[test]
fn a_retire_record_reports_idle_laps_passed_beside_a_running_rsp() {
    let mut candidate = setup_loop(IDLE_BRANCH, 0, &[IDLE_BRANCH, 0]);
    start_rsp(&mut candidate, 0);
    let [mut control, _] = variants(&candidate.snapshot());
    candidate.enable_retire_record();
    let report = run(&mut candidate, 40);
    assert_eq!(report, run_unbatched(&mut control, request(40)));
    assert_eq!(report.retired, 40);
    assert_eq!(candidate.state_digest(), control.state_digest());
    let record = candidate.take_retire_record().unwrap();
    // Each of the forty retirements is counted or reported as passed,
    // and the window beside the RSP passed some of them.
    assert_eq!(record.retired + record.idle_skipped, 40);
    assert!(record.idle_skipped > 0, "{record:?}");
    // They are placed at addresses of the loop, which also retired stepped.
    assert_eq!(
        record.idle.iter().map(|entry| entry.1).sum::<u64>(),
        record.idle_skipped
    );
    for &(pc, _) in &record.idle {
        assert!(
            record.instructions.iter().any(|entry| entry.0 == pc),
            "{pc:#x} {record:?}"
        );
    }
    let counted: u64 = record.instructions.iter().map(|entry| entry.2).sum();
    assert_eq!(counted, record.retired);
    for entry in &record.instructions {
        let word = if entry.0 == BRANCH.0 as u32 {
            IDLE_BRANCH
        } else {
            0
        };
        assert!(entry.0 == BRANCH.0 as u32 || entry.0 == SLOT.0 as u32);
        assert_eq!(entry.1, word);
    }
}

#[test]
fn cached_idle_pair_is_admitted_up_to_the_next_count_match() {
    for branch in [IDLE_BRANCH, SELF_JUMP] {
        let mut candidate = setup_loop(branch, 0, &[IDLE_BRANCH, 0]);
        start_rsp(&mut candidate, 0);
        let start = candidate.cpu.time.ticks();
        let cop0 = candidate.cop0.as_mut().unwrap();
        cop0.status = 0x8001; // IE and IM7.
        cop0.compare = (start / 2 + 4) as u32;
        candidate.device_deadlines = candidate.next_device_deadlines();
        let [mut control, _] = variants(&candidate.snapshot());

        assert_eq!(candidate.retire_active_rsp_idle(&request(20), 0), (7, None));
        assert_eq!(candidate.cpu.pc, SLOT);
        assert!(candidate.cpu.delay_slot.is_some());
        assert_eq!(candidate.cpu.time.ticks(), start + 7);
        assert_eq!(run_unbatched(&mut control, request(7)).retired, 7);
        assert_eq!(candidate.state_digest(), control.state_digest());

        let expected = RunReport {
            exit: ExecutionExit::InterruptDelivered,
            retired: 1,
        };
        assert_eq!(run(&mut candidate, 20), expected);
        assert_eq!(run_unbatched(&mut control, request(20)), expected);
        assert_eq!(candidate.cpu.time.ticks(), start + 8);
        assert_eq!(candidate.cop0.as_ref().unwrap().epc, BRANCH);
        assert_eq!(candidate.state_digest(), control.state_digest());
    }
}

fn flag_wait_with_queued_patch(word: u32) -> Machine {
    let mut m = flag_wait(0x1440_ffff, 1, &[0; 32]); // bne v0, zero, .
    // Starting at tick 30, write zeros over the flag in RDRAM at 55.
    // The D-cache still supplies one. The queued read's first beat at
    // 74 replaces the 29th RSP instruction just as it issues at PC 0x70.
    m.ram[0x3000..0x3004].copy_from_slice(&word.to_be_bytes());
    let rsp = m.rsp.as_mut().unwrap();
    for (offset, value) in [
        (0, 0),
        (4, 0x2000),
        (12, 7),
        (0, 0x1070),
        (4, 0x3000),
        (8, 15),
    ] {
        assert!(rsp.write_reg(PhysicalAddress(0x0404_0000 + offset), value));
    }
    m
}

#[test]
fn idle_dma_fault_keeps_both_the_load_interlock_and_the_unissued_word() {
    let mut candidate = flag_wait_with_queued_patch(u32::MAX);
    let [mut control, _] = variants(&candidate.snapshot());
    for retired in [30, 0] {
        let expected = RunReport {
            exit: ExecutionExit::RspUnsupportedInstruction {
                pc: 0x70,
                word: u32::MAX,
            },
            retired,
        };
        assert_eq!(run_unbatched(&mut control, request(100)), expected);
        assert_eq!(run(&mut candidate, 100), expected);
        assert_eq!(candidate.cpu.time.ticks(), 74);
        assert_eq!(candidate.cpu.pc, BRANCH);
        assert_eq!(candidate.cpu_stall.unwrap().pending, 1);
        assert_eq!(candidate.cpu.gpr[2], 1);
        assert_eq!(candidate.observe_word(PhysicalAddress(0x2000)), Some(0));
        let rsp = candidate.rsp.as_ref().unwrap();
        assert!(rsp.cpu_clock_tick_pending() && rsp.dma_active());
        assert_eq!(candidate.state_digest(), control.state_digest());
        [candidate, _] = variants(&candidate.snapshot());
    }
    for m in [&mut candidate, &mut control] {
        let rsp = m.rsp.as_mut().unwrap();
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1070), 0));
    }
    // Retry at 74, clear the interlock at 75 and retire a branch at
    // 76 as the final beat arrives.
    assert_eq!(
        run(&mut candidate, 1),
        run_unbatched(&mut control, request(1))
    );
    assert_eq!(candidate.cpu.time.ticks(), 76);
    assert_eq!(candidate.cpu.pc, SLOT);
    assert!(!candidate.rsp.as_ref().unwrap().dma_active());
    assert_eq!(candidate.state_digest(), control.state_digest());
}

#[test]
fn idle_dma_break_waits_for_the_load_interlock_before_interrupt_entry() {
    let mut m = flag_wait_with_queued_patch(0x0000_000d); // break
    let mi = m.mi.get_or_insert_with(Default::default);
    assert!(mi.write_word(PhysicalAddress(0x0430_000c), 2)); // Unmask SP.
    m.cop0.as_mut().unwrap().status = 0x0401;
    start_rsp(&mut m, 0x100); // Set interrupt on BREAK.
    let [mut control, mut candidate] = variants(&m.snapshot());
    let expected = RunReport {
        exit: ExecutionExit::InterruptDelivered,
        retired: 30,
    };
    assert_eq!(run_unbatched(&mut control, request(100)), expected);
    assert_eq!(run(&mut candidate, 100), expected);
    assert_eq!(candidate.cpu.time.ticks(), 75);
    assert_eq!(candidate.cop0.as_ref().unwrap().epc, BRANCH);
    assert_eq!(candidate.cpu_stall.unwrap().pending, 0);
    let rsp = candidate.rsp.as_ref().unwrap();
    assert!(rsp.interrupt_pending() && rsp.dma_active());
    assert_eq!(candidate.state_digest(), control.state_digest());
}

#[test]
fn active_idle_resumes_odd_budget_and_live_dma_from_a_snapshot() {
    let mut machine = setup(0, &[IDLE_BRANCH, 0]);
    let rsp = machine.rsp.as_mut().unwrap();
    // DMA patches the RDRAM backing the idle loop. The already filled CPU
    // instruction cache keeps the old branch and NOP until invalidation.
    let patched = 0x2402_0037; // addiu v0, zero, 55
    assert!(rsp.write_local_word(PhysicalAddress(0x0400_0000), patched));
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0000), 0));
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0004), BRANCH_PHYSICAL.0));
    assert!(rsp.write_reg(PhysicalAddress(0x0404_000c), 0x0fff));
    start_rsp(&mut machine, 0);
    let start = machine.snapshot();
    let [mut control, mut candidate] = variants(&start);

    let expected = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: 33,
    };
    assert_eq!(run_unbatched(&mut control, request(33)), expected);
    assert_eq!(run(&mut candidate, 33), expected);
    for m in [&control, &candidate] {
        assert_eq!(m.cpu.pc, SLOT);
        assert_eq!(
            m.cpu.delay_slot,
            Some(DelaySlot {
                branch_pc: BRANCH,
                resume_pc: BRANCH,
            })
        );
        assert_eq!(m.observe_word(BRANCH_PHYSICAL), Some(patched));
        assert_eq!(m.cpu.register(2), Some(0));
        assert!(m.rsp.as_ref().unwrap().dma_active());
    }
    assert_eq!(candidate.state_digest(), control.state_digest());
    let [mut control, mut candidate] = variants(&candidate.snapshot());
    let at = GuestTime::from_ticks(candidate.cpu.time.ticks() + 7);
    let event = RunRequest {
        event_at: Some(at),
        ..request(32)
    };
    let expected = RunReport {
        exit: ExecutionExit::EventDue { at },
        retired: 7,
    };
    assert_eq!(run_unbatched(&mut control, event), expected);
    assert_eq!(candidate.run(event), expected);
    for m in [&control, &candidate] {
        assert_eq!(m.cpu.pc, BRANCH);
        assert!(m.cpu.delay_slot.is_none());
        assert!(m.rsp.as_ref().unwrap().dma_active());
    }
    assert_eq!(candidate.state_digest(), control.state_digest());
    assert_eq!(
        candidate.run(RunRequest {
            stop_at: Some(SLOT),
            instruction_budget: 200,
            event_at: None,
        }),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 1,
        }
    );
}

#[test]
fn active_idle_leaves_interrupt_entry_at_the_real_branch_phase() {
    let mut phases = [false; 2];
    for nops in 9..12 {
        let mut microcode = vec![0; nops];
        microcode.push(0x0000_000d); // break
        let mut machine = setup(0, &microcode);
        let mi = machine.mi.get_or_insert_with(Default::default);
        assert!(mi.write_word(PhysicalAddress(0x0430_000c), 2)); // Unmask SP.
        machine.cop0.as_mut().unwrap().status = 0x0401; // IE and IM2.
        start_rsp(&mut machine, 0x100); // Set interrupt on BREAK.
        let start_tick = machine.cpu.time.ticks();
        let break_tick = (start_tick + 1..)
            .filter(|tick| tick % 3 != 1)
            .nth(nops)
            .unwrap();
        let from_branch = break_tick - start_tick;
        phases[(from_branch & 1) as usize] = true;
        let [mut control, mut candidate] = variants(&machine.snapshot());
        let expected = RunReport {
            exit: ExecutionExit::InterruptDelivered,
            retired: from_branch,
        };
        assert_eq!(run_unbatched(&mut control, request(200)), expected);
        assert_eq!(run(&mut candidate, 200), expected);
        for m in [&control, &candidate] {
            let cop0 = m.cop0.as_ref().unwrap();
            assert_eq!(cop0.epc, BRANCH);
            assert_eq!(cop0.cause >> 31, (from_branch & 1) as u32);
            assert_eq!(m.cpu.time.ticks(), break_tick);
            assert!(m.rsp.as_ref().unwrap().interrupt_pending());
        }
        assert_eq!(candidate.state_digest(), control.state_digest());
    }
    assert_eq!(phases, [true, true]);
}

#[test]
fn active_idle_yields_at_rsp_draw_publication() {
    let mut microcode = vec![0; 10];
    microcode.extend([
        0x2401_0002,
        0x4081_5800, // DPC_STATUS SET_XBUS.
        0x4080_4000, // DPC_START zero.
        0x2401_0010,
        0x4081_4800, // DPC_END 16.
    ]);
    let mut machine = setup(0, &microcode);
    machine.cpu.time = GuestTime::from_ticks(30);
    machine.dp = Some(Default::default());
    assert!(machine.set_rdp_output(RdpOutput::Host));
    let rsp = machine.rsp.as_mut().unwrap();
    let commands = [[0x3605_0028, 0], [0x2900_0000, 0]]; // Draw, then SyncFull.
    for (index, word) in commands.into_iter().flatten().enumerate() {
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_0000 + 4 * index as u32), word));
    }
    start_rsp(&mut machine, 0);
    let [mut control, mut candidate] = variants(&machine.snapshot());
    let expected = run_unbatched(&mut control, request(200));
    assert_eq!(expected.exit, ExecutionExit::RdpOutputPending);
    assert_eq!(run(&mut candidate, 200), expected);
    // Ten NOPs, five issued operations and one store interlock before
    // DPC_END. The sixteenth RSP cycle after tick 30 is CPU tick 54.
    assert_eq!(candidate.cpu.time.ticks(), 54);
    assert_eq!(expected.retired, 24);
    assert_eq!(candidate.state_digest(), control.state_digest());
    // The draw and the SyncFull each take four ticks after DPC_END, and
    // the SyncFull's drain 116 more.
    let dp = candidate.dp.as_ref().unwrap();
    assert!(!dp.interrupt_pending());
    assert_eq!(dp.next_due(), Some(178));
    let capture = candidate.take_rdp_commands().unwrap();
    assert!(!capture.incomplete);
    assert_eq!(capture.commands, commands.map(Box::<[u32]>::from));
    assert_eq!(run(&mut candidate, 200).retired, 0);
}

#[test]
fn active_idle_counts_a_slot_increment_and_declines_other_effects() {
    for (slot, admitted) in [
        (0x2442_0001, true),  // addiu v0, v0, 1
        (0x2462_0001, false), // addiu v0, v1, 1
    ] {
        let mut machine = setup(slot, &[IDLE_BRANCH, 0]);
        start_rsp(&mut machine, 0);
        let [mut control, mut candidate] = variants(&machine.snapshot());
        candidate.device_deadlines = candidate.next_device_deadlines();
        let mut probe = Machine::new(BRANCH);
        probe.restore(&candidate.snapshot());
        probe.device_deadlines = candidate.device_deadlines;
        let (retired, exit) = probe.retire_active_rsp_idle(&request(20), 0);
        assert_eq!((retired > 0, exit), (admitted, None), "{slot:08x}");
        assert_eq!(
            run_unbatched(&mut control, request(20)),
            run(&mut candidate, 20)
        );
        assert_eq!(candidate.state_digest(), control.state_digest());
        // One slot ran during setup and ten more in the request.
        let expected = if admitted { 11 } else { 1 };
        assert_eq!(candidate.cpu.register(2), Some(expected));
    }
}

/// Run the same requests on a batching machine and a stepping control.
/// Each cut is an instruction budget and an optional event offset.
fn compare_cuts(machine: &Machine, cuts: &[(u64, Option<u64>)]) -> (Machine, Vec<RunReport>) {
    let [mut control, mut candidate] = variants(&machine.snapshot());
    let mut reports = Vec::new();
    for &(budget, event) in cuts {
        let request = RunRequest {
            event_at: event.map(|ticks| GuestTime::from_ticks(control.cpu.time.ticks() + ticks)),
            ..request(budget)
        };
        let report = candidate.run(request);
        assert_eq!(
            run_unbatched(&mut control, request),
            report,
            "{budget} {event:?}"
        );
        for m in [&control, &candidate] {
            assert_eq!(
                (m.cpu.register(2), m.cpu.pc, m.cpu.delay_slot, m.cpu.time),
                (
                    candidate.cpu.register(2),
                    candidate.cpu.pc,
                    candidate.cpu.delay_slot,
                    candidate.cpu.time
                ),
                "{budget} {event:?}"
            );
        }
        reports.push(report);
    }
    assert_eq!(candidate.state_digest(), control.state_digest());
    (candidate, reports)
}

#[test]
fn counting_slots_batch_exactly_at_every_cut() {
    const CUTS: [(u64, Option<u64>); 9] = [
        (1, None),
        (2, None),
        (7, None),
        (500, Some(33)),
        (64, None),
        (1000, Some(400)),
        (3, None),
        (5000, None),
        (2000, Some(1001)),
    ];
    let daddiu_down = 0x6442_fffd; // daddiu v0, v0, -3
    for (branch, slot, start) in [
        (IDLE_BRANCH, 0x2442_0001, 0),                     // addiu v0, v0, 1
        (SELF_JUMP, 0x2442_7fff, 0x7fff_0000),             // addiu wraps at 2^31
        (IDLE_BRANCH, 0x2442_8000, 0xffff_ffff_8000_1000), // addiu v0, v0, -32768
        (SELF_JUMP, 0x6442_0005, 0x7fff_ffff_ffff_fff0),   // daddiu wraps at 2^63
        (IDLE_BRANCH, daddiu_down, 0x0000_0001_0000_0004),
    ] {
        for rsp in [false, true] {
            let mut machine = setup_loop(branch, slot, &[IDLE_BRANCH, 0]);
            machine.cpu.gpr[2] = start;
            let begin = machine.cpu.time.ticks();
            let cop0 = machine.cop0.as_mut().unwrap();
            cop0.status = 0x8001; // IE and IM7.
            cop0.compare = (begin / 2 + 3000) as u32;
            if rsp {
                start_rsp(&mut machine, 0);
            }
            let (candidate, reports) = compare_cuts(&machine, &CUTS);
            let label = format!("{branch:08x} {slot:08x} {start:x} rsp={rsp}");
            assert!(
                reports
                    .iter()
                    .any(|report| report.exit == ExecutionExit::InterruptDelivered),
                "{label}"
            );
            if !rsp {
                assert!(candidate.idle_ticks_skipped() > 5000, "{label}");
            }
        }
    }
}

#[test]
fn counting_slots_follow_dma_and_local_rsp_prefixes() {
    // A long SP DMA from unrelated RDRAM, then local RSP NOPs and BREAK.
    let mut microcode = vec![0; 40];
    microcode.push(0x0000_000d);
    for slot in [0x2442_0003, 0x6442_ffff] {
        let mut machine = setup(slot, &microcode);
        machine.cpu.gpr[2] = 0xffff_ffff_ffff_fff0;
        let rsp = machine.rsp.as_mut().unwrap();
        assert!(rsp.write_reg(PhysicalAddress(0x0404_0000), 0));
        assert!(rsp.write_reg(PhysicalAddress(0x0404_0004), 0x0008_0000));
        assert!(rsp.write_reg(PhysicalAddress(0x0404_000c), 0x0fff));
        start_rsp(&mut machine, 0);
        let mut probe = Machine::new(BRANCH);
        probe.restore(&machine.snapshot());
        probe.device_deadlines = probe.next_device_deadlines();
        assert!(probe.rsp.as_ref().unwrap().dma_active());
        assert!(probe.retire_active_rsp_idle(&request(2000), 0).0 > 100);
        compare_cuts(
            &machine,
            &[
                (1, None),
                (301, Some(150)),
                (2, None),
                (2000, Some(1500)),
                (3000, None),
            ],
        );
    }
}

#[test]
fn local_rsp_prefix_preserves_all_clock_phases_and_interlock() {
    let microcode = [
        0x2401_0007, // addiu $1, $0, 7
        0xac01_0000, // sw $1, 0($0)
        0x8c02_0000, // lw $2, 0($0)
        0x0042_1821, // addu $3, $2, $2 (two late-load cycles)
        0xac03_0004, // sw $3, 4($0) on RSP cycle seven
        0x0000_000d, // break on RSP cycle eight
    ];
    for (phase, (store_at, break_at)) in [(11, 12), (10, 11), (10, 12)].into_iter().enumerate() {
        let mut machine = setup(0, &microcode);
        let start = 30 + phase as u64;
        machine.cpu.time = GuestTime::from_ticks(start);
        start_rsp(&mut machine, 0);

        for (ticks, expected_store) in [(store_at - 1, 0), (store_at, 14)] {
            let [mut control, mut candidate] = variants(&machine.snapshot());
            candidate.device_deadlines = candidate.next_device_deadlines();
            let idle = IdleLoop::nop(BRANCH);
            assert_eq!(
                candidate.project_idle_rsp_clocks(ticks, 0, idle),
                (ticks, None)
            );
            assert_eq!(run_unbatched(&mut control, request(ticks)).retired, ticks);
            assert_eq!(candidate.state_digest(), control.state_digest());
            assert_eq!(candidate.cpu.time.ticks(), start + ticks);
            let pending_slot = (ticks % 2 == 1).then_some(DelaySlot {
                branch_pc: BRANCH,
                resume_pc: BRANCH,
            });
            assert_eq!(candidate.cpu.delay_slot, pending_slot);
            assert_eq!(
                candidate.cpu.pc,
                if pending_slot.is_some() { SLOT } else { BRANCH }
            );
            let rsp = candidate.rsp.as_ref().unwrap();
            assert_eq!(rsp.read_local_word(PhysicalAddress(0x0400_0000)), Some(7));
            assert_eq!(
                rsp.read_local_word(PhysicalAddress(0x0400_0004)),
                Some(expected_store)
            );
            assert!(!rsp.cpu_clock_idle());
        }

        let [mut control, mut candidate] = variants(&machine.snapshot());
        candidate.device_deadlines = candidate.next_device_deadlines();
        assert_eq!(
            candidate.retire_active_rsp_idle(&request(break_at + 8), 0),
            (break_at, None)
        );
        assert_eq!(
            run_unbatched(&mut control, request(break_at)).retired,
            break_at
        );
        assert!(candidate.rsp.as_ref().unwrap().cpu_clock_idle());
        assert_eq!(candidate.cpu.time.ticks(), start + break_at);
        assert_eq!(candidate.state_digest(), control.state_digest());
    }
}

#[test]
fn local_rsp_prefix_stops_for_count_and_restores_the_pending_branch_slot() {
    let mut machine = setup(0, &[IDLE_BRANCH, 0]);
    machine.cpu.time = GuestTime::from_ticks(30);
    let cop0 = machine.cop0.as_mut().unwrap();
    cop0.status = 0x8001;
    cop0.compare = 19; // At CPU tick 38.
    start_rsp(&mut machine, 0);
    let [mut control, mut candidate] = variants(&machine.snapshot());
    candidate.device_deadlines = candidate.next_device_deadlines();
    assert_eq!(candidate.retire_active_rsp_idle(&request(50), 0), (7, None));
    assert_eq!(run_unbatched(&mut control, request(7)).retired, 7);
    assert_eq!(candidate.cpu.time.ticks(), 37);
    assert_eq!(candidate.cpu.pc, SLOT);
    assert_eq!(
        candidate.cpu.delay_slot,
        Some(DelaySlot {
            branch_pc: BRANCH,
            resume_pc: BRANCH
        })
    );
    assert_eq!(candidate.state_digest(), control.state_digest());

    let [mut resumed, _] = variants(&candidate.snapshot());
    let expected = RunReport {
        exit: ExecutionExit::InterruptDelivered,
        retired: 1,
    };
    assert_eq!(run(&mut resumed, 50), expected);
    assert_eq!(run_unbatched(&mut control, request(50)), expected);
    assert_eq!(resumed.cpu.time.ticks(), 38);
    assert_eq!(resumed.cop0.as_ref().unwrap().epc, BRANCH);
    assert_eq!(resumed.state_digest(), control.state_digest());
}

#[test]
fn local_rsp_prefix_leaves_the_dma_shuttle_on_its_own_tick() {
    let microcode = [
        0x2401_0007, // addiu $1, $0, 7
        0xac01_0004, // sw $1, 4($0)
        0,
        0,
        0x4081_1000, // mtc0 $1, SP_RD_LEN: one eight-byte beat
        0,
        0,
    ];
    let mut machine = setup(0, &microcode);
    machine.cpu.time = GuestTime::from_ticks(30);
    let rsp = machine.rsp.as_mut().unwrap();
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0000), 0x100));
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0004), 0x2000));
    let seed = [0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde, 0xf0];
    for (index, value) in seed.into_iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(0x2000 + index as u32), value)
            .unwrap();
    }
    start_rsp(&mut machine, 0);
    let [_, mut projected] = variants(&machine.snapshot());
    let idle = IdleLoop::nop(BRANCH);
    assert_eq!(projected.project_idle_rsp_clocks(10, 0, idle), (7, None));
    assert_eq!(projected.cpu.time.ticks(), 37);
    assert!(!projected.rsp.as_ref().unwrap().dma_active());
    for (pclocks, dma, word) in [
        (7, false, 0),
        (8, true, 0),
        (31, true, 0),
        (32, true, 0),
        (33, false, 0x1234_5678),
    ] {
        let [mut control, mut candidate] = variants(&machine.snapshot());
        let request = request(pclocks);
        candidate.device_deadlines = candidate.next_device_deadlines();
        assert_eq!(
            candidate.retire_active_rsp_idle(&request, 0),
            (pclocks, None)
        );
        assert_eq!(run_unbatched(&mut control, request).retired, pclocks);
        let rsp = candidate.rsp.as_ref().unwrap();
        assert_eq!(rsp.dma_active(), dma, "CPU offset {pclocks}");
        assert_eq!(
            rsp.read_local_word(PhysicalAddress(0x0400_0100)),
            Some(word)
        );
        assert_eq!(rsp.read_local_word(PhysicalAddress(0x0400_0004)), Some(7));
        assert_eq!(candidate.state_digest(), control.state_digest());
    }
}

#[test]
fn local_rsp_prefix_keeps_the_exact_vi_field_time() {
    let mut machine = setup(0, &[IDLE_BRANCH, 0]);
    let mut vi = crate::vi::Vi::cartridge(false);
    vi.write(0, 2);
    vi.write(3, 2);
    vi.write(6, 525);
    vi.write(8, 3093);
    vi.write(10, 0x0002_0008);
    machine.vi = Some(vi);
    let line = (2048u64 * 93_750_000).div_ceil(48_681_818);
    let start = line - 9;
    machine.cpu.time = GuestTime::from_ticks(start);
    start_rsp(&mut machine, 0);
    let [mut control, mut candidate] = variants(&machine.snapshot());

    let at = GuestTime::from_ticks(line + 1);
    let report = RunRequest {
        event_at: Some(at),
        ..request(50)
    };
    let expected = RunReport {
        exit: ExecutionExit::EventDue { at },
        retired: 10,
    };
    assert_eq!(candidate.run(report), expected);
    assert_eq!(run_unbatched(&mut control, report), expected);
    let vi = candidate.vi.as_ref().unwrap();
    assert_eq!(vi.read(4), 2);
    assert!(vi.interrupt_pending());
    assert!(vi.field_started_at(line));
    assert!(!vi.field_started_at(line - 1));
    assert!(!vi.field_started_at(line + 1));
    assert_eq!(candidate.state_digest(), control.state_digest());
}

#[test]
fn local_rsp_prefix_carries_a_faulting_tick_through_ordinary_retry() {
    const UNKNOWN: u32 = 0xfc00_0000; // Unassigned primary opcode, outside COP0.
    const THIRD_WORD: u32 = 0xface_beef;
    let microcode = [
        0x2401_000b, // addiu $1, $0, 11
        0xac01_0000, // sw $1, 0($0)
        0x2421_0001, // addiu $1, $1, 1
        0,
        0,
        UNKNOWN,     // Sixth due RSP clock: 32, 33, 35, 36, 38, 39.
        0xac01_0008, // sw $1, 8($0) must not issue at the retry.
    ];
    let mut machine = setup(0, &microcode);
    machine.cpu.time = GuestTime::from_ticks(30);
    assert!(
        machine
            .rsp
            .as_mut()
            .unwrap()
            .write_local_word(PhysicalAddress(0x0400_0008), THIRD_WORD)
    );
    start_rsp(&mut machine, 0);

    let [mut control, mut candidate] = variants(&machine.snapshot());
    candidate.device_deadlines = candidate.next_device_deadlines();
    let fault = ExecutionExit::RspUnsupportedInstruction {
        pc: 20,
        word: UNKNOWN,
    };
    let idle = IdleLoop::nop(BRANCH);
    assert_eq!(
        candidate.project_idle_rsp_clocks(40, 0, idle),
        (9, Some(fault))
    );
    assert_eq!(
        run_unbatched(&mut control, request(40)),
        RunReport {
            exit: fault,
            retired: 9
        }
    );
    let pending_slot = Some(DelaySlot {
        branch_pc: BRANCH,
        resume_pc: BRANCH,
    });
    assert_eq!(candidate.cpu.time.ticks(), 39);
    assert_eq!(candidate.cpu.pc, SLOT);
    assert_eq!(candidate.cpu.delay_slot, pending_slot);
    let assert_dmem = |machine: &Machine, recovered_word| {
        let rsp = machine.rsp.as_ref().unwrap();
        assert_eq!(rsp.read_local_word(PhysicalAddress(0x0400_0000)), Some(11));
        assert_eq!(
            rsp.read_local_word(PhysicalAddress(0x0400_0004)),
            Some(recovered_word)
        );
        assert_eq!(
            rsp.read_local_word(PhysicalAddress(0x0400_0008)),
            Some(THIRD_WORD)
        );
    };
    assert_dmem(&candidate, 0);
    assert!(candidate.rsp.as_ref().unwrap().cpu_clock_tick_pending());
    assert_eq!(candidate.state_digest(), control.state_digest());

    let [mut resumed, _] = variants(&candidate.snapshot());
    assert!(resumed.rsp.as_ref().unwrap().cpu_clock_tick_pending());
    assert_eq!(resumed.state_digest(), control.state_digest());
    for machine in [&mut resumed, &mut control] {
        // Ordinary retry reports the same fault before retiring the CPU slot.
        assert_eq!(
            run_unbatched(machine, request(40)),
            RunReport {
                exit: fault,
                retired: 0
            }
        );
        assert_eq!(machine.cpu.time.ticks(), 39);
        assert_eq!(machine.cpu.delay_slot, pending_slot);
        assert_dmem(machine, 0);
        assert!(machine.rsp.as_ref().unwrap().cpu_clock_tick_pending());
        // Replace the unsupported IMEM word with sw $1, 4($0).
        assert!(
            machine
                .rsp
                .as_mut()
                .unwrap()
                .write_local_word(PhysicalAddress(0x0400_1014), 0xac01_0004)
        );
    }
    assert_eq!(resumed.state_digest(), control.state_digest());
    for machine in [&mut resumed, &mut control] {
        assert_eq!(
            run_unbatched(machine, request(1)),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 1
            }
        );
        // The repaired RSP tick was owed at 39. CPU tick 40 itself is not due.
        assert_eq!(machine.cpu.time.ticks(), 40);
        assert_eq!(machine.cpu.pc, BRANCH);
        assert_eq!(machine.cpu.delay_slot, None);
        assert_dmem(machine, 12);
        assert!(!machine.rsp.as_ref().unwrap().cpu_clock_tick_pending());
    }
    assert_eq!(resumed.state_digest(), control.state_digest());
}

/// Owed stall ticks with a local RSP: the reference projects the RSP through
/// the stall window, and the integer IR engine steps each tick. The first
/// stall tick is stepped while the device deadline is unknown, so the windows
/// start at ticks 31 to 33, one of each RSP clock phase. They agree after a
/// fault, a BREAK stop and the retry, and a fault on an event's tick wins.
#[test]
fn stalled_cpu_carries_local_rsp_stops_and_faults_like_stepped_ticks() {
    const UNKNOWN: u32 = 0xfc00_0000; // Unassigned primary opcode, outside COP0.
    const BREAK: u32 = 0x0000_000d;
    let body = [
        0x2401_000b, // addiu $1, $0, 11
        0xac01_0000, // sw $1, 0($0)
        0x2421_0001, // addiu $1, $1, 1
        0xac01_0004, // sw $1, 4($0)
    ];
    let run_engine_reference = |machine: &mut Machine, request| machine.run(request);
    for stop in [UNKNOWN, BREAK] {
        for start in 30..33 {
            let microcode: Vec<u32> = body.into_iter().chain([stop, 0, 0]).collect();
            let mut machine = setup(0, &microcode);
            machine.cpu.time = GuestTime::from_ticks(start);
            start_rsp(&mut machine, 0);
            machine.cpu_stall = Some(crate::cpu_stall::CpuStall {
                pending: 40,
                ..Default::default()
            });
            let label = format!("stop {stop:#x}, start {start}");

            let snapshot = machine.snapshot();
            let [mut control, mut candidate] = variants(&snapshot);
            for budget in [1, 3] {
                let skipped = run(&mut candidate, budget);
                let stepped = run_unbatched(&mut control, request(budget));
                assert_eq!(skipped, stepped, "{label}, budget {budget}");
                if stop == UNKNOWN {
                    // The fault ends both requests, and the retry repeats it.
                    assert_eq!(
                        skipped.exit,
                        ExecutionExit::RspUnsupportedInstruction {
                            pc: 16,
                            word: UNKNOWN
                        },
                        "{label}"
                    );
                }
                assert_eq!(candidate.cpu.time, control.cpu.time, "{label}");
                assert_eq!(candidate.cpu_stall, control.cpu_stall, "{label}");
                assert_eq!(candidate.state_digest(), control.state_digest(), "{label}");
            }
            let rsp = candidate.rsp.as_ref().unwrap();
            assert_eq!(
                rsp.read_local_word(PhysicalAddress(0x0400_0004)),
                Some(12),
                "{label}"
            );
            if stop != UNKNOWN {
                continue;
            }
            // The owed faulting tick keeps the RSP from being local-ready, so
            // every skipped tick came from the local window.
            assert!(candidate.stall_ticks_skipped() >= 5, "{label}");
            // An event due at the faulting tick: the fault still ends the
            // request, because the window breaks with it before the boundary.
            let fault_at = control.cpu.time;
            let [mut control, mut candidate] = variants(&snapshot);
            let at_fault = RunRequest {
                event_at: Some(fault_at),
                ..request(u64::MAX)
            };
            let skipped = run_engine_reference(&mut candidate, at_fault);
            assert_eq!(skipped, run_unbatched(&mut control, at_fault), "{label}");
            assert!(
                matches!(
                    skipped.exit,
                    ExecutionExit::RspUnsupportedInstruction { .. }
                ),
                "{label}: {skipped:?}"
            );
            assert_eq!(candidate.state_digest(), control.state_digest(), "{label}");
        }
    }
}

#[test]
fn rsp_upload_shortens_an_already_admitted_idle_window() {
    // Like the draw case the 16th RSP clock, tick 54, writes DPC_END.
    // The busy RSP continues running local instructions while the guest
    // waits for DP. No publication boundary ends this idle window for us.
    let mut microcode = vec![0; 10];
    microcode.extend([
        0x2401_0002,
        0x4081_5800, // SET_XBUS
        0x4080_4000, // START 0
        0x2401_0020,
        0x4081_4800, // END 32
        IDLE_BRANCH,
        0,
    ]);
    let mut machine = setup(0, &microcode);
    machine.cpu.time = GuestTime::from_ticks(30);
    machine.dp = Some(Default::default());
    assert!(machine.set_rdp_output(RdpOutput::Host));
    let mi = machine.mi.get_or_insert_with(Default::default);
    assert!(mi.write_word(PhysicalAddress(0x0430_000c), 0x800)); // unmask DP
    machine.cop0.as_mut().unwrap().status = 0x0401;
    let commands = [
        [0x3d10_0000, 0x2000],
        [0x3510_0000, 0x0700_0000],
        [0x3300_0000, 0x0703_f400], // 128-byte RGBA16 LoadBlock
        [0x2900_0000, 0],
    ];
    for (i, word) in commands.into_iter().flatten().enumerate() {
        assert!(
            machine
                .rsp
                .as_mut()
                .unwrap()
                .write_local_word(PhysicalAddress(0x0400_0000 + 4 * i as u32), word)
        );
    }
    start_rsp(&mut machine, 0);
    check_upload_deadline(&machine);

    // Repeat during a transfer outside the XBUS commands and texture.
    // DPC_END must end the DMA window before its original limit, even
    // though the first beat is still one tick away.
    let rsp = machine.rsp.as_mut().unwrap();
    for (offset, value) in [(0, 0x800), (4, 0x4000), (12, 0x7ff)] {
        assert!(rsp.write_reg(PhysicalAddress(0x0404_0000 + offset), value));
    }
    check_upload_deadline(&machine);
}

fn check_upload_deadline(machine: &Machine) {
    let [mut control, mut candidate] = variants(&machine.snapshot());
    control.set_rdp_deferral(true);
    candidate.set_rdp_deferral(true);
    // 24 ticks through the RSP move, four commands at four ticks each,
    // 112 ticks of upload service, one of those 128 again for the RSP running
    // beside them and the SyncFull's 116-tick drain.
    let expected = RunReport {
        exit: ExecutionExit::InterruptDelivered,
        retired: 269,
    };
    assert_eq!(run_unbatched(&mut control, request(500)), expected);
    assert_eq!(run(&mut candidate, 500), expected);
    for m in [&mut control, &mut candidate] {
        assert_eq!(m.cpu.time.ticks(), 299);
        assert!(m.dp.as_ref().unwrap().interrupt_pending());
        assert!(m.publish_rdp_output());
        m.complete_rdp(&[]).unwrap();
    }
    assert_eq!(candidate.state_digest(), control.state_digest());
}

#[test]
fn self_jump_idles_with_the_timing_of_the_self_branch() {
    let mut outcomes = Vec::new();
    for branch in [IDLE_BRANCH, SELF_JUMP] {
        let mut machine = setup_loop(branch, 0, &[]);
        let start = machine.cpu.time.ticks();
        let cop0 = machine.cop0.as_mut().unwrap();
        cop0.status = 0x8001; // IE and IM7.
        cop0.compare = (start / 2 + 500) as u32;
        let [mut control, mut candidate] = variants(&machine.snapshot());
        let report = run(&mut candidate, 5000);
        assert_eq!(report.exit, ExecutionExit::InterruptDelivered);
        assert_eq!(run_unbatched(&mut control, request(5000)), report);
        assert!(candidate.idle_ticks_skipped() > 900, "{branch:08x}");
        assert_eq!(candidate.cop0.as_ref().unwrap().epc, BRANCH);
        assert_eq!(candidate.state_digest(), control.state_digest());
        let cop0 = candidate.cop0.as_ref().unwrap();
        outcomes.push((report.retired, candidate.cpu.time, cop0.cause));
    }
    // The two loops differ only in their first word. Count follows time.
    assert_eq!(outcomes[0], outcomes[1]);
}

#[test]
fn only_unconditional_self_loops_with_a_nop_or_counting_slot_are_idle() {
    for (branch, slot, admitted) in [
        (SELF_JUMP, 0, true),
        (SELF_JUMP + 1, 0, false),         // j to the slot
        (0x0c00_0400, 0, false),           // jal to itself
        (SELF_JUMP, 0x2442_0001, true),    // addiu v0, v0, 1
        (IDLE_BRANCH, 0x6442_ffff, true),  // daddiu v0, v0, -1
        (SELF_JUMP, 0x2462_0001, false),   // addiu v0, v1, 1
        (IDLE_BRANCH, 0x2400_0001, false), // addiu zero, zero, 1
        (IDLE_BRANCH, 0x2042_0001, false), // addi v0, v0, 1 can trap
        (0x1440_ffff, 0x2442_0001, false), // bnez v0, . can fall through
    ] {
        let program: Vec<_> = [branch, slot, 0, 0]
            .into_iter()
            .flat_map(u32::to_be_bytes)
            .collect();
        let mut machine =
            Machine::load_kernel_test_program(BRANCH_PHYSICAL, BRANCH, &program).unwrap();
        machine.cop0.as_mut().unwrap().config |= 1; // Cached KSEG0.
        // Fill the line holding both words.
        assert_eq!(run(&mut machine, 2).retired, 2);
        let cop0 = machine.cop0.as_ref().unwrap();
        assert_eq!(
            machine.cached_idle_loop(cop0, BRANCH).is_some(),
            admitted,
            "{branch:08x} {slot:08x}"
        );
    }
    // A jump in a region's last word targets the next region.
    let last = VirtualAddress(0xffff_ffff_8fff_fffc);
    assert!(!super::idle::is_self_jump(0x0bff_ffff, last));
    assert!(super::idle::is_self_jump(
        0x0bff_fffe,
        VirtualAddress(0xffff_ffff_8fff_fff8)
    ));
    assert!(super::idle::is_self_jump(SELF_JUMP, BRANCH));
}

#[test]
fn only_an_unconditional_self_loop_hints_a_counting_slot() {
    // A countdown loop stays in resident runs instead of probing per slot.
    for (branch, slot, hint) in [
        (IDLE_BRANCH, 0x2442_ffff, true),
        (SELF_JUMP, 0x6442_ffff, true),
        (0x0441_ffff, 0x2442_ffff, false), // bgez v0, . counts down
        (IDLE_BRANCH, 0x2400_0001, false), // addiu zero, zero, 1
    ] {
        let mut machine = setup_loop(branch, slot, &[]);
        machine.idle_hint = false;
        let delay = DelaySlot {
            branch_pc: BRANCH,
            resume_pc: BRANCH,
        };
        machine.completed_slot_hint(delay, slot);
        assert_eq!(machine.idle_hint, hint, "{branch:08x} {slot:08x}");
    }
}
