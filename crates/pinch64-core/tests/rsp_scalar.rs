// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    CartridgeImage, ExecutionExit, Machine, RspExit, RspRunReport, RunRequest, VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_b000_1000;
const BEFORE_READBACK: u64 = ENTRY + 0x44;
const DONE: u64 = ENTRY + 0x58;

fn load(microcode: &[u32]) -> Machine {
    // The CPU copies the independent microcode case through the SP interface,
    // writes SP_PC while halted, and releases halt. Readback is guest code.
    let loader = [
        0x3c08_b000,                          // lui t0, $b000
        0x3508_1100,                          // ori t0, t0, $1100
        0x3c09_a400,                          // lui t1, $a400
        0x3529_1000,                          // ori t1, t1, $1000
        0x240a_0000 | microcode.len() as u32, // addiu t2, zero, word count
        0x8d0b_0000,                          // lw t3, 0(t0)
        0xad2b_0000,                          // sw t3, 0(t1)
        0x2508_0004,                          // addiu t0, t0, 4
        0x2529_0004,                          // addiu t1, t1, 4
        0x254a_ffff,                          // addiu t2, t2, -1
        0x1540_fffa,                          // bne t2, zero, -6 words
        0,                                    // nop
        0x3c0c_a408,                          // lui t4, $a408
        0xad80_0000,                          // sw zero, 0(t4) (SP_PC)
        0x3c0d_a404,                          // lui t5, $a404
        0x240e_0001,                          // addiu t6, zero, 1
        0xadae_0010,                          // sw t6, $10(t5) (SP_STATUS: CLR_HALT)
        0x8da2_0010,                          // lw v0, $10(t5) (SP_STATUS)
        0x8d83_0000,                          // lw v1, 0(t4) (SP_PC)
        0x3c0f_a400,                          // lui t7, $a400
        0x8de4_0000,                          // lw a0, 0(t7) (DMEM result)
        0x8de5_0004,                          // lw a1, 4(t7)
        0,
    ];
    let mut rom = vec![0; 0x1100 + 4 * microcode.len()];
    rom[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    for (offset, words) in [(0x1000, loader.as_slice()), (0x1100, microcode)] {
        for (index, word) in words.iter().enumerate() {
            let start = offset + 4 * index;
            rom[start..start + 4].copy_from_slice(&word.to_be_bytes());
        }
    }
    Machine::load_cartridge_test_program(
        CartridgeImage::from_bytes(rom).unwrap(),
        VirtualAddress(ENTRY),
    )
    .unwrap()
}

fn run_cpu(machine: &mut Machine, pc: u64) {
    assert_eq!(
        machine
            .run(RunRequest {
                stop_at: Some(VirtualAddress(pc)),
                instruction_budget: 100,
                event_at: None,
            })
            .exit,
        ExecutionExit::ReachedPc
    );
}

#[test]
fn runs_uploaded_microcode_to_break_after_live_slot_restore() {
    // N64brew CPU Core rev. 5539 and RSP Interface rev. 5376.
    // Also run with the pinned paraLLEl-RSP runner during #73.
    let mut machine = load(&[
        0x2401_0005, // addiu r1, zero, 5
        0x1000_0002, // beq zero, zero, +2 words
        0x2421_0007, // addiu r1, r1, 7 (slot)
        0x2421_0063, // addiu r1, r1, 99 (skipped)
        0xac01_0000, // sw r1, 0(zero)
        0x0000_000d, // break
    ]);
    assert_eq!(
        machine.run_rsp(8),
        Some(RspRunReport {
            exit: RspExit::Halted,
            retired: 0
        })
    );
    run_cpu(&mut machine, BEFORE_READBACK);
    let cpu_time = machine.observe_cpu().time;
    assert_eq!(
        machine.run_rsp(2),
        Some(RspRunReport {
            exit: RspExit::BudgetExhausted,
            retired: 2
        })
    );
    let digest = machine.state_digest();
    let snapshot = machine.snapshot();

    for _ in 0..2 {
        assert_eq!(
            machine.run_rsp(10),
            Some(RspRunReport {
                exit: RspExit::Break,
                retired: 3
            })
        );
        assert_eq!(machine.observe_cpu().time, cpu_time);
        assert_eq!(
            machine.run_rsp(8),
            Some(RspRunReport {
                exit: RspExit::Halted,
                retired: 0
            })
        );
        run_cpu(&mut machine, DONE);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(2), Some(3)); // HALT and BROKE
        assert_eq!(cpu.register(3), Some(0x18)); // instruction after BREAK
        assert_eq!(cpu.register(4), Some(12));
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        assert_eq!(machine.state_digest(), digest);
    }
}

#[test]
fn unsupported_rsp_instruction_leaves_state_at_the_faulting_pc() {
    let word = 0x0000_000c; // SYSCALL is unavailable in the RSP's scalar unit
    let mut machine = load(&[word]);
    run_cpu(&mut machine, BEFORE_READBACK);
    let digest = machine.state_digest();
    assert_eq!(
        machine.run_rsp(1),
        Some(RspRunReport {
            exit: RspExit::UnsupportedInstruction { pc: 0, word },
            retired: 0,
        })
    );
    assert_eq!(machine.state_digest(), digest);
}

#[test]
fn rsp_unaligned_words_wrap_within_dmem() {
    let mut machine = load(&[
        0x2401_ffff, // addiu r1, zero, -1 (effective address $fff)
        0x2402_0123, // addiu r2, zero, $0123
        0xac22_0000, // sw r2, 0(r1): bytes 00 00 01 23 at $fff, $000–$002
        0x8c23_0000, // lw r3, 0(r1)
        0xac03_0004, // sw r3, 4(zero)
        0x0000_000d, // break
    ]);
    run_cpu(&mut machine, BEFORE_READBACK);
    assert_eq!(
        machine.run_rsp(20),
        Some(RspRunReport {
            exit: RspExit::Break,
            retired: 6
        })
    );
    run_cpu(&mut machine, DONE);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(4), Some(0x0001_2300));
    assert_eq!(cpu.register(5), Some(0x0000_0123));
}

#[test]
fn break_in_a_taken_delay_slot_leaves_pc_at_the_target() {
    // Cross-checked using the pinned Lightning and debug C JIT runner.
    let mut machine = load(&[
        0x1000_0002, // beq zero, zero, +2 words
        0x0000_000d, // break (slot)
        0,
        0x0000_000d, // target, remains unretired
    ]);
    run_cpu(&mut machine, BEFORE_READBACK);
    assert_eq!(
        machine.run_rsp(20),
        Some(RspRunReport {
            exit: RspExit::Break,
            retired: 2
        })
    );
    run_cpu(&mut machine, DONE);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(3));
    assert_eq!(cpu.register(3), Some(12));
}

#[test]
fn rsp_bne_executes_its_nop_slot_on_both_paths() {
    let mut machine = load(&[
        0x2401_0002, // addiu r1, zero, 2
        0x2421_ffff, // addiu r1, r1, -1
        0x1420_fffe, // bne r1, zero, back to the decrement
        0,           // nop (slot)
        0xac01_0000, // sw r1, 0(zero)
        0x0000_000d, // break
    ]);
    run_cpu(&mut machine, BEFORE_READBACK);
    assert_eq!(
        machine.run_rsp(8),
        Some(RspRunReport {
            exit: RspExit::BudgetExhausted,
            retired: 8
        })
    );
    assert_eq!(
        machine.run_rsp(1),
        Some(RspRunReport {
            exit: RspExit::Break,
            retired: 1
        })
    );
    run_cpu(&mut machine, DONE);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(3));
    assert_eq!(cpu.register(3), Some(0x18));
    assert_eq!(cpu.register(4), Some(0));
}
