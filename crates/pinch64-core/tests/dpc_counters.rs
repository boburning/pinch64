// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    CartridgeImage, ExecutionExit, Machine, RdpOutput, RspExit, RspRunReport, RunReport,
    RunRequest, VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);

fn load(program: &[u32]) -> Machine {
    let mut rom = vec![0; 0x1000];
    rom[..4].copy_from_slice(&0x8037_1240u32.to_be_bytes());
    rom.extend(program.iter().copied().flat_map(u32::to_be_bytes));
    let image = CartridgeImage::from_bytes(rom).unwrap();
    Machine::load_cartridge_test_program(image, ENTRY).unwrap()
}

fn request(instruction_budget: u64) -> RunRequest {
    RunRequest {
        instruction_budget,
        stop_at: None,
        event_at: None,
    }
}

#[test]
fn dpc_clock_advances_while_frozen_and_clears_at_the_store_boundary() {
    // N64brew RDP interface rev. 5765: 62.5 MHz, 24 bits, CLR_CLOCK at
    // STATUS bit 9. CPU access samples before its nominal retirement.
    let program = [
        0x3c08_a410, // t0 = DPC registers
        0x8d02_0010, // v0 at t1, RCP tick 0
        0x3c09_a41f, // t1 = a register mirror
        0x3529_ff80,
        0x8d23_0030, // v1 at t4, RCP tick 2
        0x340a_0008,
        0xad0a_000c, // SET_FREEZE
        0,
        0x8d04_0010, // a0 at t8, RCP tick 5
        0x340a_0200,
        0xad0a_000c, // CLR_CLOCK at t10, RCP tick 6
        0x8d05_0010, // a1 at t11, RCP tick 7
        0x8d06_0010, // a2 at t12, RCP tick 8
        0x8d07_0014, // a3 = idle command counter
        0x8d0b_0018, // t3 = idle pipeline counter
        0x8d0c_001c, // t4 = idle TMEM counter
    ];
    let mut reference = load(&program);
    assert_eq!(
        reference.run(request(11)).exit,
        ExecutionExit::BudgetExhausted
    );
    let snapshot = reference.snapshot();
    let suffix = request(5);
    let expected = reference.run(suffix);
    assert_eq!(
        expected,
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 5
        }
    );
    for (register, expected) in [
        (2, 0),
        (3, 2),
        (4, 5),
        (5, 1),
        (6, 2),
        (7, 0),
        (11, 0),
        (12, 0),
    ] {
        assert_eq!(reference.observe_cpu().register(register), Some(expected));
    }
    let mut restored = Machine::new(VirtualAddress(0));
    restored.restore(&snapshot);
    assert_eq!(restored.run_integer_ir(suffix).run, expected);
    assert_eq!(restored.state_digest(), reference.state_digest());
}

#[test]
fn cpu_clock_stores_retire_without_replacing_or_clearing_the_counter() {
    // nemu64-test 9a8b9f7d, ClockFoolishlyAttemptToWrite. Use an
    // explicit nonzero origin and check the nominal 2:3 clock exactly.
    let mut reference = load(&[
        0x3c08_a410, // t0 = DPC registers
        0x3409_0208, // SET_FREEZE | CLR_CLOCK
        0xad09_000c, // t2, origin = RCP tick 1
        0x2409_ffff, // t1 = -1
        0x8d02_0010, // t4, RCP tick 2
        0xad09_0010, // ignored
        0x8d03_0010, // t6, RCP tick 4
        0xad00_0030, // ignored via mirror
        0x8d04_0010, // t8, RCP tick 5
        0x8d05_000c, // FREEZE unchanged
    ]);
    assert_eq!(reference.run(request(5)).retired, 5);
    let mut restored = Machine::new(VirtualAddress(0));
    restored.restore(&reference.snapshot());
    let report = reference.run(request(5));
    assert_eq!(report.retired, 5);
    let cpu = reference.observe_cpu();
    assert_eq!(&cpu.registers()[2..5], &[1, 3, 4]);
    assert_eq!(cpu.registers()[5] & 2, 2);
    let mixed = restored.run_integer_ir(request(5));
    assert_eq!(mixed.run, report);
    assert_eq!(mixed.ir_retired, 5);
    assert_eq!(restored.state_digest(), reference.state_digest());
}

#[test]
fn pipe_counter_counts_the_modeled_interval_and_clears_without_ending_it() {
    // N64brew rev. 5765: PIPE_BUSY counts the gross interval through
    // SYNC_FULL, including time between commands with no work in the FIFO.
    let mut program = vec![
        0x3c08_a410, // t0 = DPC registers
        0x3c09_a000, // t1 = uncached RDRAM
        0x340a_0100,
        0xad20_0100, // NOP command
        0xad20_0104,
        0x3c0b_2900,
        0xad2b_0108, // SYNC_FULL after NOP
        0xad20_010c,
        0xad0a_0000, // START = $100
        0x340a_0108,
        0xad0a_0004, // END at t10 (RCP tick 6), starts the pipe interval
        0x8d02_0018, // v0 at t11, RCP tick 7
        0,
        0x8d03_0018, // v1 at t13, RCP tick 8
        0x340a_0080,
        0xad0a_000c, // CLR_PIPE_BUSY at t15, RCP tick 10
        0x8d04_0018, // a0 at t16, still RCP tick 10
        0x340a_0110,
        0xad0a_0004, // advance END and frame SYNC_FULL at t18
    ];
    // SYNC_FULL takes 4 ticks and drains for 116 more: it completes at
    // t138 (RCP tick 92).
    program.extend([0; 120]);
    program.extend([
        0x8d05_0018, // a1 at t139, after SYNC_FULL
        0,
        0x8d06_0018, // a2 at t141, counter remains stopped
        0x8d07_000c, // a3 = DPC_STATUS
    ]);
    let mut reference = load(&program);
    assert_eq!(
        reference.run(request(16)).exit,
        ExecutionExit::BudgetExhausted
    );
    let snapshot = reference.snapshot();
    let suffix = request(127);
    let expected = reference.run(suffix);
    assert_eq!(
        expected,
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 127
        }
    );
    // Cleared at RCP tick 10, stopped by SYNC_FULL at RCP tick 92.
    for (register, expected) in [(2, 1), (3, 2), (4, 0), (5, 82), (6, 82)] {
        assert_eq!(reference.observe_cpu().register(register), Some(expected));
    }
    assert_eq!(reference.observe_cpu().register(7).unwrap() & 0x20, 0);
    let mut restored = Machine::new(VirtualAddress(0));
    restored.restore(&snapshot);
    assert_eq!(restored.run_integer_ir(suffix).run, expected);
    assert_eq!(restored.state_digest(), reference.state_digest());
}

#[test]
fn rsp_clock_reads_and_clear_use_the_same_guest_time_as_cpu() {
    let microcode: [u32; 7] = [
        0x4002_6000, // mfc0 v0, DPC_CLOCK (c12)
        0xac02_0000, // publish the clock to DMEM
        0x3403_0200, // CLR_CLOCK
        0x4083_5800, // mtc0 v1, DPC_STATUS (c11)
        0x4004_6000, // mfc0 a0, DPC_CLOCK at the same CPU retirement
        0xac04_0004,
        0x0000_000d, // break
    ];
    let mut program = vec![0x3c08_a400, 0x3508_1000]; // t0 = IMEM
    for (index, word) in microcode.into_iter().enumerate() {
        program.extend([
            0x3c09_0000 | (word >> 16),
            0x3529_0000 | (word & 0xffff),
            0xad09_0000 | (index as u32 * 4),
        ]);
    }
    program.extend([
        0x3c0a_a408,
        0xad40_0000, // SP_PC = 0
        0x3c0a_a404,
        0x340b_0001,
        0xad4b_0010, // SP_STATUS CLR_HALT
        0x8d10_f000, // s0 = DMEM first RSP observation
        0x8d11_f004, // s1 = DMEM second RSP observation
        0x3c0a_a410,
        0x8d52_0010, // s2 = DPC_CLOCK after the CPU advances three more ticks
    ]);
    let mut machine = load(&program);
    assert_eq!(
        machine.run(request(28)).exit,
        ExecutionExit::BudgetExhausted
    );
    assert_eq!(
        machine.run_rsp(7),
        Some(RspRunReport {
            exit: RspExit::Break,
            retired: 7
        })
    );
    assert_eq!(machine.observe_cpu().time.ticks(), 28);
    assert_eq!(machine.run(request(4)).exit, ExecutionExit::BudgetExhausted);
    assert_eq!(machine.observe_cpu().register(16), Some(18)); // floor(2 × 28 / 3)
    assert_eq!(machine.observe_cpu().register(17), Some(0));
    assert_eq!(machine.observe_cpu().register(18), Some(2)); // floor(2 × 31 / 3) - 18
}

#[test]
fn completing_host_output_does_not_add_cycles_to_the_submission_tick() {
    let program = [
        0x3c08_a410, // t0 = DPC registers
        0x3c09_a000, // t1 = uncached RDRAM
        0x3c0a_3600,
        0xad2a_0100, // FILL_RECTANGLE requires host output
        0xad20_0104,
        0x340a_0100,
        0xad0a_0000, // START
        0x340a_0108,
        0xad0a_0004, // END at t8 (RCP tick 5), then hold at t9
        0x8d02_0010, // v0 at t9 (RCP tick 6)
        0x8d03_0018, // v1 at t10 (RCP tick 6), one tick with PIPE_BUSY set
    ];
    let mut held = load(&program);
    assert!(held.set_rdp_output(RdpOutput::Host));
    assert_eq!(
        held.run(request(11)),
        RunReport {
            exit: ExecutionExit::RdpOutputPending,
            retired: 9
        }
    );
    let snapshot = held.snapshot();
    let before = held.state_digest();
    assert_eq!(
        held.run(request(128)),
        RunReport {
            exit: ExecutionExit::RdpOutputPending,
            retired: 0
        }
    );
    assert_eq!(held.state_digest(), before);
    let mut restored = Machine::new(VirtualAddress(0));
    restored.restore(&snapshot);
    for machine in [&mut held, &mut restored] {
        machine.complete_rdp(&[]).unwrap();
        assert_eq!(
            machine.run_integer_ir(request(2)).run,
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 2
            }
        );
        assert_eq!(machine.observe_cpu().register(2), Some(6));
        assert_eq!(machine.observe_cpu().register(3), Some(1));
    }
    assert_eq!(restored.state_digest(), held.state_digest());
}
