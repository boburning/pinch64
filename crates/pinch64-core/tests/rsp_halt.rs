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
