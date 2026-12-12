// SPDX-License-Identifier: GPL-3.0-or-later

use crate::rsp::{NoLocalDpc, Rsp};
use crate::{
    ExecutionExit, GuestTime, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};
use sha2::{Digest, Sha256};

const VNOP: u32 = 0x4a00_0037;
const VMUDH: u32 = 0x4a02_08c7; // vmudh v3, v1, v2
const VMADH: u32 = 0x4a02_18cf; // vmadh v3, v3, v2 (destination aliases source)
const VSAW_MID: u32 = 0x4b20_011d; // vsaw v4, ACC_MID
const VSAW_HIGH: u32 = 0x4b00_015d; // vsaw v5, ACC_HI
const VSAW_LOW: u32 = 0x4b40_019d; // vsaw v6, ACC_LO
const MTC0: u32 = 0x4080_3800; // mtc0 r0, SP_SEMAPHORE
const BREAK: u32 = 0x0000_000d;
const UNKNOWN: u32 = 0xfc00_0000;

fn load(words: &[u32]) -> Rsp {
    let mut rsp = Rsp::default();
    for (index, word) in words.iter().copied().enumerate() {
        let address = PhysicalAddress(0x0400_1000 + 4 * index as u32);
        assert!(rsp.write_local_word(address, word));
    }
    rsp.enable_cpu_clock();
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 1));
    rsp
}

fn operands(rsp: &mut Rsp) {
    rsp.vector.write_scalar(1, 0, 7);
    rsp.vector.write_scalar(1, 2, (-4_i32) as u32);
    rsp.vector.write_scalar(2, 0, (-3_i32) as u32);
    rsp.vector.write_scalar(2, 2, 5);
}

fn lanes(rsp: &Rsp, register: usize) -> [u32; 2] {
    [
        rsp.vector.read_scalar(register, 0),
        rsp.vector.read_scalar(register, 2),
    ]
}

fn digest(rsp: &Rsp) -> [u8; 32] {
    let mut hash = Sha256::new();
    rsp.hash_state(&mut hash);
    hash.finalize().into()
}

fn compare(
    raw: &mut Rsp,
    candidate: &mut Rsp,
    start: u64,
    limit: u64,
    expected: (u64, Option<ExecutionExit>),
) {
    let now = GuestTime::from_ticks(start);
    assert_eq!(raw.run_local_clocks_mode::<false>(now, limit), expected);
    assert_eq!(candidate.run_local_clocks(now, limit), expected);
    assert_eq!(
        digest(raw),
        digest(candidate),
        "start {start}, limit {limit}"
    );
}

#[test]
fn local_vector_run_admits_three_live_words() {
    let mut candidate = load(&[VMUDH, VMADH, VSAW_MID, MTC0]);
    operands(&mut candidate);
    let mut raw = candidate.clone();
    let mut next = 2;
    let mut step = 1;
    assert_eq!(
        candidate.try_local_vector_run(VMUDH, &mut next, &mut step, 5),
        None
    );
    assert_eq!((next, step, candidate.pc), (6, 2, 12));
    assert_eq!(lanes(&candidate, 4), [42, 0xffff_ff88]);
    assert_eq!(
        raw.run_local_clocks_mode::<false>(GuestTime::from_ticks(30), 5),
        (5, None)
    );
    assert_eq!(digest(&raw), digest(&candidate));

    let mut short = load(&[VMUDH, VMADH, MTC0]);
    operands(&mut short);
    let before = digest(&short);
    let mut next = 2;
    let mut step = 1;
    assert_eq!(
        short.try_local_vector_run(VMUDH, &mut next, &mut step, 5),
        Some(VMUDH)
    );
    assert_eq!((next, step), (2, 1));
    assert_eq!(digest(&short), before);
}

#[test]
fn local_vector_run_preserves_all_clock_phases_and_accumulator_cuts() {
    let mut template = load(&[VMUDH, VMADH, VSAW_MID, VSAW_HIGH, VSAW_LOW, MTC0]);
    operands(&mut template);
    for (start, due, cop0) in [
        (30, [2, 3, 5, 6, 8], 9),
        (31, [1, 2, 4, 5, 7], 8),
        (32, [1, 3, 4, 6, 7], 9),
    ] {
        for limit in 0..=11 {
            let mut raw = template.clone();
            let mut candidate = template.clone();
            compare(
                &mut raw,
                &mut candidate,
                start,
                limit,
                (limit.min(cop0 - 1), None),
            );
            let mut expected_pc = 0;
            for clock in due {
                if clock <= limit {
                    expected_pc += 4;
                }
            }
            assert_eq!(candidate.pc, expected_pc);
            if limit >= due[0] && limit < due[1] {
                // 7 * -3 and -4 * 5 are the first instruction's middle slices.
                assert_eq!(lanes(&candidate, 3), [0xffff_ffeb, 0xffff_ffec]);
            }
            if limit >= due[2] {
                // The aliased second instruction reads -21 and -20 before
                // writing v3. Add (-21 * -3) and (-20 * 5) to those products.
                assert_eq!(lanes(&candidate, 3), [42, 0xffff_ff88]);
                assert_eq!(lanes(&candidate, 4), [42, 0xffff_ff88]);
            }
            if limit >= due[3] {
                assert_eq!(lanes(&candidate, 5), [0, u32::MAX]);
            }
            if limit >= due[4] {
                assert_eq!(lanes(&candidate, 6), [0, 0]);
            }
        }
    }
}

#[test]
fn local_vector_run_leaves_branch_slot_idle_clock_and_break_on_the_raw_path() {
    let mut candidate = load(&[
        0x1000_0002, // beq r0, r0, 12
        VMUDH,       // taken branch slot
        0x2404_0063, // skipped addiu
        VNOP,
        VNOP,
        VNOP,
        BREAK,
    ]);
    operands(&mut candidate);
    let mut raw = candidate.clone();
    compare(&mut raw, &mut candidate, 30, 2, (2, None));
    assert_eq!((candidate.pc, candidate.resume_pc), (4, Some(12)));
    assert!(candidate.taken_slot);

    compare(&mut raw, &mut candidate, 32, 1, (1, None));
    assert_eq!((candidate.pc, candidate.resume_pc), (12, None));
    assert_eq!(lanes(&candidate, 3), [0xffff_ffeb, 0xffff_ffec]);
    compare(&mut raw, &mut candidate, 33, 2, (2, None));
    assert_eq!(candidate.pc, 12); // The taken-slot bubble consumes tick 35.

    compare(&mut raw, &mut candidate, 35, 5, (5, None));
    assert_eq!(candidate.pc, 24); // The local run issues at 36, 38 and 39.
    assert_eq!(candidate.registers[4], 0);
    compare(&mut raw, &mut candidate, 40, 3, (0, None));
    assert!(!candidate.halted);
    assert!(!candidate.broke);
    for rsp in [&mut raw, &mut candidate] {
        assert_eq!(rsp.cpu_clock_tick(&mut NoLocalDpc), Ok(()));
        assert!(rsp.halted);
        assert!(rsp.broke);
    }
    assert_eq!(digest(&raw), digest(&candidate));
}

#[test]
fn local_vector_run_observes_imem_replacement_and_an_owed_retry() {
    let mut candidate = load(&[
        0x8c01_0000, // 32: lw r1, 0(r0)
        0x0021_1021, // 33: first of two clocks waiting for the late result
        VMUDH,       // 38
        VMADH,       // 39
        UNKNOWN,     // 41: raw refusal with the faulting clock still owed
        BREAK,
    ]);
    operands(&mut candidate);
    let mut raw = candidate.clone();
    compare(&mut raw, &mut candidate, 30, 3, (3, None));
    assert_eq!(candidate.pc, 4);
    assert!(!candidate.pipeline.empty_issues_ready());

    // An intervening CPU mirror write changes the word without canceling the
    // second idle clock at 35. At 36 the vector issues with the paid bit set.
    for rsp in [&mut raw, &mut candidate] {
        assert!(rsp.write_local_word(PhysicalAddress(0x0402_1004), VNOP));
    }
    let exit = ExecutionExit::RspUnsupportedInstruction {
        pc: 16,
        word: UNKNOWN,
    };
    compare(&mut raw, &mut candidate, 33, 20, (8, Some(exit)));
    assert_eq!(candidate.pc, 16);
    assert_eq!(lanes(&candidate, 3), [42, 0xffff_ff88]);
    assert!(candidate.cpu_clock_tick_pending());
    assert!(!candidate.local_clock_ready());

    let mut restored = candidate.clone();
    for rsp in [&mut raw, &mut restored] {
        assert_eq!(rsp.cpu_clock_tick(&mut NoLocalDpc), Err(exit));
        assert_eq!(rsp.pc, 16);
        assert!(rsp.cpu_clock_tick_pending());
        assert!(rsp.write_local_word(PhysicalAddress(0x0402_1010), VSAW_MID));
        assert_eq!(rsp.cpu_clock_tick(&mut NoLocalDpc), Ok(()));
        assert_eq!(rsp.pc, 20);
        assert!(!rsp.cpu_clock_tick_pending());
        assert_eq!(lanes(rsp, 4), [42, 0xffff_ff88]);
    }
    assert_eq!(digest(&raw), digest(&restored));
}

#[test]
fn local_vector_run_reads_live_words_across_imem_wrap() {
    let mut candidate = load(&[VMADH, VSAW_MID, BREAK]);
    operands(&mut candidate);
    assert!(candidate.write_local_word(PhysicalAddress(0x0400_1ffc), VMUDH));
    candidate.pc = 0xffc;
    let mut raw = candidate.clone();
    compare(&mut raw, &mut candidate, 30, 12, (5, None));
    assert_eq!(candidate.pc, 8);
    assert_eq!(lanes(&candidate, 4), [42, 0xffff_ff88]);
}

#[test]
fn local_vector_run_commits_partial_pipeline_history_after_a_paid_wait() {
    use crate::rsp_pipeline::{Operands, Pipeline};

    let mut entry = Pipeline::default();
    entry.issue(Operands::decode(0x8c01_0000), false); // lw r1, 0(r0)
    assert!(!entry.wait(Operands::decode(VNOP))); // Marks the interlock paid.
    assert!(!entry.is_idle());
    for issued in 0..=4 {
        let mut raw = entry.clone();
        let mut candidate = entry.clone();
        for _ in 0..issued {
            assert!(!raw.wait(Operands::decode(VNOP)));
            raw.issue(Operands::decode(VNOP), false);
        }
        candidate.commit_empty_issues(issued);
        assert_eq!(candidate, raw);
        assert_eq!(candidate.is_idle(), issued >= 3);
    }
}

const CPU_ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_a000_0000);
// VMUDH v3 takes 7 * -3 and -4 * 5 from the first two lanes.
const VMUDH_LANES: [u32; 2] = [0xffff_ffeb, 0xffff_ffec];

fn direct_cpu_clock_machine(rsp_words: &[u32]) -> Machine {
    // Eight consecutive ADDIU r8, r8, 1 instructions from uncached RDRAM.
    // Each observed clock retires one CPU instruction without an idle window.
    let program = 0x2508_0001_u32.to_be_bytes().repeat(8);
    let mut machine =
        Machine::load_kernel_test_program(PhysicalAddress(0), CPU_ENTRY, &program).unwrap();
    machine.cpu.time = GuestTime::from_ticks(30);
    let mut rsp = load(rsp_words);
    operands(&mut rsp);
    machine.rsp = Some(rsp);
    machine
}

fn run_direct_cpu(machine: &mut Machine, budget: u64) -> RunReport {
    machine.run(RunRequest {
        stop_at: None,
        instruction_budget: budget,
        event_at: None,
    })
}

fn assert_direct_cpu(machine: &Machine, tick: u64, pc_offset: u64) {
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.time.ticks(), tick);
    assert_eq!(cpu.pc, VirtualAddress(CPU_ENTRY.0 + pc_offset));
    assert_eq!(cpu.register(8), Some(pc_offset / 4));
}

#[test]
fn direct_cpu_clock_uses_imem_dma_before_vector_issue() {
    const SOURCE: u32 = 0x2000;
    const IMEM: PhysicalAddress = PhysicalAddress(0x0400_1000);
    const NEXT_IMEM: PhysicalAddress = PhysicalAddress(0x0400_1004);
    let mut machine = direct_cpu_clock_machine(&[VNOP, BREAK]);
    for (index, byte) in [VMUDH, VSAW_MID]
        .into_iter()
        .flat_map(u32::to_be_bytes)
        .enumerate()
    {
        machine
            .record_test_write(PhysicalAddress(SOURCE + index as u32), byte)
            .unwrap();
    }
    let rsp = machine.rsp.as_mut().unwrap();
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0000), 0x1000));
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0004), SOURCE));
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0008), 7));
    assert!(rsp.dma_active());

    let one_retirement = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: 1,
    };
    assert_eq!(run_direct_cpu(&mut machine, 1), one_retirement);
    assert_direct_cpu(&machine, 31, 4);
    let rsp = machine.rsp.as_ref().unwrap();
    assert!(rsp.dma_active());
    assert_eq!(rsp.read_local_word(IMEM), Some(VNOP));
    assert_eq!(rsp.read_local_word(NEXT_IMEM), Some(BREAK));
    assert_eq!(rsp.pc, 0);
    assert_eq!(lanes(rsp, 3), [0, 0]);

    // The first DMA beat and the first RSP issue are both due at CPU tick 32.
    assert_eq!(run_direct_cpu(&mut machine, 1), one_retirement);
    assert_direct_cpu(&machine, 32, 8);
    let rsp = machine.rsp.as_ref().unwrap();
    assert!(!rsp.dma_active());
    assert_eq!(rsp.read_local_word(IMEM), Some(VMUDH));
    assert_eq!(rsp.read_local_word(NEXT_IMEM), Some(VSAW_MID));
    assert_eq!(rsp.pc, 4);
    assert_eq!(lanes(rsp, 3), VMUDH_LANES);
    assert_eq!(lanes(rsp, 4), [0, 0]);
}

#[test]
fn direct_cpu_clock_preserves_vector_slot_and_owed_retry() {
    let mut machine = direct_cpu_clock_machine(&[
        0x1000_0002, // beq r0, r0, 12
        VMUDH,       // taken branch slot
        0x2404_0063, // skipped addiu
        UNKNOWN,
        BREAK,
    ]);
    let two_retirements = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: 2,
    };
    let one_retirement = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: 1,
    };
    assert_eq!(run_direct_cpu(&mut machine, 2), two_retirements);
    assert_direct_cpu(&machine, 32, 8);
    let rsp = machine.rsp.as_ref().unwrap();
    assert_eq!((rsp.pc, rsp.resume_pc), (4, Some(12)));
    assert!(rsp.taken_slot);
    assert_eq!(lanes(rsp, 3), [0, 0]);

    assert_eq!(run_direct_cpu(&mut machine, 1), one_retirement);
    assert_direct_cpu(&machine, 33, 12);
    let rsp = machine.rsp.as_ref().unwrap();
    assert_eq!((rsp.pc, rsp.resume_pc), (12, None));
    assert!(!rsp.taken_slot);
    assert_eq!(lanes(rsp, 3), VMUDH_LANES);

    assert_eq!(run_direct_cpu(&mut machine, 2), two_retirements);
    assert_direct_cpu(&machine, 35, 20);
    let rsp = machine.rsp.as_ref().unwrap();
    assert_eq!(rsp.pc, 12); // The taken-slot bubble consumes the RSP clock.
    assert_eq!(rsp.registers[4], 0);
    assert!(!rsp.cpu_clock_tick_pending());

    let fault = ExecutionExit::RspUnsupportedInstruction {
        pc: 12,
        word: UNKNOWN,
    };
    assert_eq!(
        run_direct_cpu(&mut machine, 1),
        RunReport {
            exit: fault,
            retired: 1,
        }
    );
    assert_direct_cpu(&machine, 36, 24);
    let rsp = machine.rsp.as_ref().unwrap();
    assert_eq!(rsp.pc, 12);
    assert!(rsp.cpu_clock_tick_pending());
    assert_eq!(lanes(rsp, 4), [0, 0]);

    let mut restored = Machine::new(CPU_ENTRY);
    restored.restore(&machine.snapshot());
    let fault_state = machine.state_digest();
    for candidate in [&mut machine, &mut restored] {
        assert_eq!(candidate.state_digest(), fault_state);
        assert_eq!(
            run_direct_cpu(candidate, 1),
            RunReport {
                exit: fault,
                retired: 0,
            }
        );
        assert_direct_cpu(candidate, 36, 24);
        assert_eq!(candidate.state_digest(), fault_state);
        let rsp = candidate.rsp.as_mut().unwrap();
        assert_eq!(rsp.pc, 12);
        assert!(rsp.cpu_clock_tick_pending());
        assert!(rsp.write_local_word(PhysicalAddress(0x0402_100c), VSAW_MID));

        assert_eq!(run_direct_cpu(candidate, 1), one_retirement);
        assert_direct_cpu(candidate, 37, 28);
        let rsp = candidate.rsp.as_ref().unwrap();
        // The repaired instruction issues at the owed clock. Tick 37 is not
        // due for the RSP, so the following BREAK has yet to issue.
        assert_eq!((rsp.pc, rsp.resume_pc), (16, None));
        assert!(!rsp.cpu_clock_tick_pending());
        assert!(!rsp.halted);
        assert_eq!(lanes(rsp, 3), VMUDH_LANES);
        assert_eq!(lanes(rsp, 4), VMUDH_LANES);
    }
    assert_eq!(restored.state_digest(), machine.state_digest());
}
