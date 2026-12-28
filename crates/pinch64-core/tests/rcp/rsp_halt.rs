// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    CartridgeImage, ExecutionExit, Machine, RspExit, RspRunReport, RunReport, RunRequest,
    VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);

fn fixture(rsp: &[u32], continuation: &[u32]) -> (Machine, usize) {
    let mut cpu = vec![
        0x3c08_a400, // t0 = SP memory
        0x3c09_a404, // t1 = SP status
        0x3c0a_a408, // t2 = SP PC
        0x240b_0055,
        0xad0b_0000, // seed DMEM sentinel while halted
    ];
    for (i, &word) in rsp.iter().enumerate() {
        cpu.extend([
            0x3c0b_0000 | (word >> 16),
            0x356b_0000 | (word & 0xffff),
            0xad0b_1000 | (i as u32 * 4),
        ]);
    }
    cpu.extend([0x240b_0001, 0xad2b_0010]); // release HALT, preserve BROKE
    let initial = cpu.len();
    cpu.extend_from_slice(continuation);
    let mut image = vec![0; 0x1000];
    image[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    image.extend(cpu.iter().flat_map(|word| word.to_be_bytes()));
    (
        Machine::load_cartridge_test_program(CartridgeImage::from_bytes(image).unwrap(), ENTRY)
            .unwrap(),
        initial,
    )
}

fn run_cpu(machine: &mut Machine, budget: usize) {
    assert_eq!(
        machine.run(RunRequest {
            stop_at: None,
            instruction_budget: budget as u64,
            event_at: None
        }),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: budget as u64
        }
    );
}

fn run_rsp(machine: &mut Machine, budget: u64, exit: RspExit, retired: u64) {
    let now = machine.observe_cpu().time;
    assert_eq!(
        machine.run_rsp(budget),
        Some(RspRunReport { exit, retired })
    );
    assert_eq!(machine.observe_cpu().time, now);
}

#[test]
fn running_pc_reads_sample_the_model_without_consuming_the_branch_slot() {
    let words = [
        0x1000_0002, // beq zero, zero, target
        0x2401_0042, // addiu r1, zero, 0x42 in the slot
        0x2401_0011, // skipped
        0xac01_0000, // target: store r1 to DMEM
        0x0000_000d, // break
    ];
    let cpu = [
        0x8d4c_0000, // lw t4, SP_PC
        0x954d_0022, // lhu t5, low half of mirrored SP_PC
        0x8d2e_0010, // lw t6, SP_STATUS
        0x8d4f_0000, // lw t7, SP_PC at branch target
        0x8d50_0000, // lw s0, SP_PC after break
        0x8d11_0000, // lw s1, DMEM
    ];
    let (mut machine, initial) = fixture(&words, &cpu);
    run_cpu(&mut machine, initial);
    run_rsp(&mut machine, 1, RspExit::BudgetExhausted, 1);
    let before = machine.snapshot();
    let mut expected = None;
    for ir in [false, true] {
        machine.restore(&before);
        let read = |m: &mut Machine, n| {
            if ir {
                let report = m.run_integer_ir(RunRequest {
                    stop_at: None,
                    instruction_budget: n,
                    event_at: None,
                });
                assert_eq!(report.run.exit, ExecutionExit::BudgetExhausted);
                assert_eq!(report.ir_retired, n);
            } else {
                run_cpu(m, n as usize);
            }
        };
        read(&mut machine, 3);
        run_rsp(&mut machine, 1, RspExit::BudgetExhausted, 1);
        read(&mut machine, 1);
        run_rsp(&mut machine, 2, RspExit::Break, 2);
        read(&mut machine, 2);
        let cpu = machine.observe_cpu();
        // Active samples are the deterministic model choice. Only the
        // halted PC is a reliable hardware resume address.
        for (reg, value) in [(12, 4), (13, 4), (14, 0), (15, 12), (16, 20), (17, 0x42)] {
            assert_eq!(cpu.register(reg), Some(value), "r{reg}");
        }
        let digest = machine.state_digest();
        assert_eq!(*expected.get_or_insert(digest), digest);
    }
}

#[test]
fn self_halt_retires_once_at_the_budget_edge_and_resumes_at_the_saved_pc() {
    let words = [
        0x2401_0002, // addiu r1, zero, SET_HALT
        0x4081_2000, // mtc0 r1, SP_STATUS
        0x2402_0033, // unexecuted until release
        0xac02_0000,
        0x0000_000d, // break
    ];
    let cpu = [
        0x8d4c_0000, // SP_PC
        0x8d2d_0010, // SP_STATUS
        0x8d0e_0000, // DMEM sentinel still present
        0x240b_0001,
        0xad2b_0010, // CLR_HALT, resume
        0x8d4f_0000,
        0x8d30_0010,
        0x8d11_0000,
    ];
    let (mut machine, initial) = fixture(&words, &cpu);
    run_cpu(&mut machine, initial);
    run_rsp(&mut machine, 1, RspExit::BudgetExhausted, 1);
    run_rsp(&mut machine, 1, RspExit::Halted, 1);
    run_rsp(&mut machine, 10, RspExit::Halted, 0);
    run_cpu(&mut machine, 3);
    let observed = machine.observe_cpu();
    assert_eq!(observed.register(12), Some(8));
    assert_eq!(observed.register(13), Some(1));
    assert_eq!(observed.register(14), Some(0x55));
    let saved = machine.snapshot();
    let mut finished = None;
    for _ in 0..2 {
        run_cpu(&mut machine, 2);
        run_rsp(&mut machine, 10, RspExit::Break, 3);
        run_cpu(&mut machine, 3);
        let cpu = machine.observe_cpu();
        for (reg, value) in [(15, 20), (16, 3), (17, 0x33)] {
            assert_eq!(cpu.register(reg), Some(value), "r{reg}");
        }
        let end = machine.state_digest();
        assert_eq!(*finished.get_or_insert(end), end);
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&saved);
    }
}

#[test]
fn paired_halt_commands_leave_execution_running_and_a_slot_halt_latches_the_target() {
    let words = [
        0x0000_000d, // break first, sets BROKE and HALT
        0x2401_0003, // CLR_HALT | SET_HALT together
        0x4081_2000, // paired command leaves cleared HALT unchanged
        0x2401_0006, // CLR_BROKE | SET_HALT
        0x1000_0002, // beq zero, zero, target
        0x4081_2000, // mtc0 r1, SP_STATUS in the taken slot
        0x2402_0077, // branch skips this word
        0x2402_0044, // target executes after a CPU release
        0xac02_0000,
        0x0000_000d,
    ];
    let cpu = [
        0x240b_0001,
        0xad2b_0010, // CLR_HALT while leaving BROKE set
        0x8d4c_0000,
        0x8d2d_0010,
        0x8d0e_0000,
        0xad2b_0010, // CLR_HALT after the MTC0 in the slot
        0x8d0f_0000,
    ];
    let (mut machine, initial) = fixture(&words, &cpu);
    run_cpu(&mut machine, initial);
    run_rsp(&mut machine, 10, RspExit::Break, 1);
    run_cpu(&mut machine, 2);
    run_rsp(&mut machine, 10, RspExit::Halted, 5);
    run_cpu(&mut machine, 3);
    let before_resume = machine.observe_cpu();
    for (reg, value) in [(12, 28), (13, 1), (14, 0x55)] {
        assert_eq!(before_resume.register(reg), Some(value), "r{reg}");
    }
    run_cpu(&mut machine, 1);
    run_rsp(&mut machine, 10, RspExit::Break, 3);
    run_cpu(&mut machine, 1);
    assert_eq!(machine.observe_cpu().register(15), Some(0x44));
}

#[test]
fn single_step_halts_after_each_instruction_and_exposes_the_documented_cop0_results() {
    let words = [
        0x2401_0400, // addiu r1, zero, SET_SIG0
        0x4081_2000, // stepped mtc0 r1, SP_STATUS loses the write
        0x4002_2000, // stepped mfc0 r2, SP_STATUS returns (PC + 4) / 4
        0xac02_0000, // record the result in DMEM
        0x0000_000d, // a stepped BREAK still sets BROKE
        0x2403_0077,
        0xac03_0000,
        0x0000_000d,
    ];
    let cpu = [
        0x240b_0040, // SET_SSTEP
        0xad2b_0010,
        0x8d4c_0000, // SP_PC after the first step
        0x8d2d_0010, // SP_STATUS
        0x240b_0061, // CLR_SSTEP | SET_SSTEP | CLR_HALT
        0xad2b_0010,
        0x8d2e_0010, // SSTEP and HALT, but no signal from stepped MTC0
        0x240b_0001,
        0xad2b_0010, // release for MFC0
        0xad2b_0010, // release for SW
        0x8d0f_0000, // DMEM readback
        0xad2b_0010, // release for BREAK
        0x8d30_0010, // SP_STATUS after the stepped BREAK
        0x240b_0021, // CLR_SSTEP | CLR_HALT
        0xad2b_0010,
        0x8d31_0010,
        0x8d12_0000,
    ];
    let (mut machine, initial) = fixture(&words, &cpu);
    run_cpu(&mut machine, initial + 2);
    run_rsp(&mut machine, 5, RspExit::Halted, 1);
    run_rsp(&mut machine, 5, RspExit::Halted, 0);
    let snapshot = machine.snapshot();
    let mut digest = None;
    for _ in 0..2 {
        machine.restore(&snapshot);
        run_cpu(&mut machine, 4);
        run_rsp(&mut machine, 5, RspExit::Halted, 1);
        run_cpu(&mut machine, 3);
        run_rsp(&mut machine, 5, RspExit::Halted, 1);
        run_cpu(&mut machine, 1);
        run_rsp(&mut machine, 5, RspExit::Halted, 1);
        run_cpu(&mut machine, 2);
        run_rsp(&mut machine, 5, RspExit::Break, 1);
        run_cpu(&mut machine, 3);
        run_rsp(&mut machine, 5, RspExit::Break, 3);
        run_cpu(&mut machine, 2);
        let observed = machine.observe_cpu();
        for (register, expected) in [
            (12, 4),
            (13, 0x21),
            (14, 0x21),
            (15, 3),
            (16, 0x23),
            (17, 3),
            (18, 0x77),
        ] {
            assert_eq!(observed.register(register), Some(expected), "r{register}");
        }
        let current = machine.state_digest();
        assert_eq!(*digest.get_or_insert(current), current);
    }
}

#[test]
fn unqualified_single_step_conditional_keeps_its_pc_and_allows_retry_after_clear() {
    let words = [0x1000_0001, 0, 0x0000_000d]; // branch, slot, target
    let cpu = [
        0x240b_0040, // SET_SSTEP
        0xad2b_0010,
        0x240b_0020, // CLR_SSTEP
        0xad2b_0010,
    ];
    let (mut machine, initial) = fixture(&words, &cpu);
    run_cpu(&mut machine, initial + 2);
    let pending = machine.state_digest();
    run_rsp(
        &mut machine,
        5,
        RspExit::UnsupportedInstruction {
            pc: 0,
            word: words[0],
        },
        0,
    );
    assert_eq!(machine.state_digest(), pending);
    run_cpu(&mut machine, 2);
    run_rsp(&mut machine, 5, RspExit::Break, 3);
}

#[test]
fn stepped_mfc0_at_the_imem_wrap_preserves_the_read_and_pc_until_retry() {
    let words = [0xac02_0000, 0x0000_000d]; // store the resulting semaphore value, BREAK
    let read_semaphore = 0x4002_3800;
    let cpu = [
        0x240b_0002,
        0xad2b_0010, // halt to install the instruction and set the PC
        0x3c0b_4002,
        0x356b_3800,
        0xad0b_1ffc, // mfc0 r2, semaphore at the last IMEM word
        0x8d30_001c, // prime the semaphore through the CPU view
        0x240b_0ffc,
        0xad4b_0000,
        0x240b_0041, // SET_SSTEP | CLR_HALT
        0xad2b_0010,
        0x240b_0020, // CLR_SSTEP allows retry of the normal MFC0
        0xad2b_0010,
        0x8d11_0000, // DMEM result
    ];
    let (mut machine, initial) = fixture(&words, &cpu);
    run_cpu(&mut machine, initial + 10);
    assert_eq!(machine.observe_cpu().register(16), Some(0));
    let before = machine.state_digest();
    run_rsp(
        &mut machine,
        3,
        RspExit::UnsupportedInstruction {
            pc: 0xffc,
            word: read_semaphore,
        },
        0,
    );
    assert_eq!(machine.state_digest(), before);
    run_cpu(&mut machine, 2);
    run_rsp(&mut machine, 3, RspExit::Break, 3);
    run_cpu(&mut machine, 1);
    assert_eq!(machine.observe_cpu().register(17), Some(1));
}

#[test]
fn halted_pc_write_replaces_the_slot_but_keeps_a_taken_redirect() {
    // Like the v78 console probe, replace IMEM and restart at zero.
    // Also make the first replacement instruction visible at the old target.
    for (branch, steps, redirected) in [
        (0x1420_ffff, 2, false), // stopped before bnez
        (0x1020_ffff, 3, false), // untaken beq has no redirect
        (0x1420_ffff, 3, true),  // stopped at the taken bnez slot
    ] {
        let words = [0x2401_0001, 0, branch, 0x0000_000d];
        let cpu = [
            0x240b_0002,
            0xad2b_0010, // SET_HALT
            0x8d4c_0000, // old SP_PC
            0x3c0b_2401,
            0x356b_0042,
            0xad0b_1000, // 0: addiu r1, zero, 0x42
            0x240b_000d,
            0xad0b_1004, // 4: break on a clean restart
            0x3c0b_ac01,
            0xad0b_1008, // 8: sw r1, 0(zero) before the break at 12
            0xad40_0000, // SP_PC = 0
            0x8d4d_0000, // rewritten SP_PC
            0x240b_0001,
            0xad2b_0010, // CLR_HALT
            0x8d4e_0000, // SP_PC after break
            0x8d0f_0000, // DMEM marker
        ];
        let (mut machine, initial) = fixture(&words, &cpu);
        run_cpu(&mut machine, initial);
        run_rsp(&mut machine, steps, RspExit::BudgetExhausted, steps);
        run_cpu(&mut machine, 12);
        run_rsp(&mut machine, 1, RspExit::Halted, 0);
        let halted = machine.snapshot();
        let mut digest = None;
        for _ in 0..2 {
            run_cpu(&mut machine, 2);
            run_rsp(
                &mut machine,
                4,
                RspExit::Break,
                if redirected { 3 } else { 2 },
            );
            run_cpu(&mut machine, 2);
            let observed = machine.observe_cpu();
            assert_eq!(observed.register(12), Some(4 * steps));
            assert_eq!(observed.register(13), Some(0));
            assert_eq!(observed.register(14), Some(if redirected { 16 } else { 8 }));
            assert_eq!(
                observed.register(15),
                Some(if redirected { 0x42 } else { 0x55 })
            );
            let after = machine.state_digest();
            assert_eq!(*digest.get_or_insert(after), after);
            machine.restore(&halted);
        }
    }
}
