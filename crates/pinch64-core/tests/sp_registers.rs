// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, CartridgeImage, ExecutionExit, Machine, RunReport, RunRequest, VirtualAddress,
};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_b000_1000);

fn fixture(words: &[u32]) -> Machine {
    let mut image = vec![0; 0x1000];
    image[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    image.extend(words.iter().flat_map(|word| word.to_be_bytes()));
    Machine::load_cartridge_test_program(CartridgeImage::from_bytes(image).unwrap(), ENTRY).unwrap()
}

fn run(machine: &mut Machine, budget: usize) -> RunReport {
    machine.run(RunRequest {
        stop_at: None,
        instruction_budget: budget as u64,
        event_at: None,
    })
}

fn retire(machine: &mut Machine, budget: usize) {
    assert_eq!(
        run(machine, budget),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: budget as u64
        }
    );
}

#[test]
fn mirrored_narrow_reads_and_writes_share_semaphore_pc_and_interrupt_state() {
    // Memory map rev. 5763 and pinned ares divide the SP register group
    // and PC group into distinct apertures with a 32-byte stride.
    let words = [
        0x3c08_a407,
        0x3508_ffe0, // t0 = final SP DMA/status/semaphore mirror
        0x3c09_a40b,
        0x3529_ffe0, // t1 = final SP PC mirror
        0x3c0a_a404, // t2 = first semaphore mirror
        0x3c0b_a408, // t3 = first PC mirror
        0x3c0c_a430, // t4 = MI
        0x9102_001c, // high semaphore lane yields zero but acquires lock
        0x9103_001f, // low lane reads prior lock = 1
        0xa100_001e, // any word write clears semaphore, including shifted SB
        0x9544_001e, // halfword containing cleared semaphore, and acquires it
        0x8d05_001c, // full word reads prior lock = 1
        0x240d_1037,
        0xa52d_0002, // low halfword writes to the mirrored SP_PC
        0x8d66_0000, // PC stores align to 4 and use 12 bits
        0x9127_0003, // confirm byte read through register mirror
        0x240d_0010,
        0xa10d_0013, // write SET_INTR through low byte of mirrored SP_STATUS
        0x8d8e_0008,
        0x240d_0008,
        0xa54d_0012, // low halfword writes CLR_INTR through the first mirror
        0x8d8f_0008,
    ];
    let mut machine = fixture(&words);
    retire(&mut machine, 9);
    let snapshot = machine.snapshot();
    let mut terminal = None;
    for _ in 0..2 {
        retire(&mut machine, words.len() - 9);
        let cpu = machine.observe_cpu();
        for (reg, value) in [
            (2, 0),
            (3, 1),
            (4, 0),
            (5, 1),
            (6, 0x34),
            (7, 0x34),
            (14, 1),
            (15, 0),
        ] {
            assert_eq!(cpu.register(reg), Some(value), "r{reg}");
        }
        let digest = machine.state_digest();
        assert_eq!(*terminal.get_or_insert(digest), digest);
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
    }
}

#[test]
fn cpu_sp_status_ignores_unused_high_bits_and_keeps_signal_seven_command() {
    // The write command table ends at bit 24, the set command for SIG7.
    let words = [
        0x3c08_a404, // lui t0, $a404
        0x3c09_fe00, // lui t1, $fe00 (bits 31:25 only)
        0xad09_0010, // sw t1, SP_STATUS (no commands)
        0x8d02_0010, // lw v0, SP_STATUS (only HALT)
        0x3c09_ff00, // lui t1, $ff00 (also bit 24)
        0xad09_0010, // sw t1, SP_STATUS (set SIG7)
        0x8d03_0010, // lw v1, SP_STATUS
    ];
    let mut reference = fixture(&words);
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&reference.snapshot());
    let request = RunRequest {
        stop_at: None,
        instruction_budget: words.len() as u64,
        event_at: None,
    };
    let result = mixed.run_integer_ir(request);
    assert_eq!(result.run, reference.run(request));
    assert_eq!(result.run.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(result.ir_retired, words.len() as u64);
    assert_eq!(mixed.observe_cpu().register(2), Some(1));
    assert_eq!(mixed.observe_cpu().register(3), Some(0x4001));
    assert_eq!(mixed.state_digest(), reference.state_digest());
}

#[test]
fn doubleword_store_to_mirrored_sp_register_writes_only_the_first_bus_word() {
    let words = [
        0x3c08_a404,
        0x3508_0020, // t0 = next mirror of DMA registers
        0x3c09_a404, // t1 = first DMA register mirror
        0x240a_0200,
        0xad2a_0004, // set impending DRAM address to 0x200
        0x240a_1000,
        0x000a_503c, // dsll32 t2, t2, 0
        0x354a_0300, // t2 = 0x00001000_00000300
        0xfd0a_0000, // set SP address only, do not replace DRAM address
        0xad20_0008, // issue one 8-byte transfer
        0x8d0b_0000, // read final SP address through mirror
        0x8d0c_0004, // read final DRAM address through mirror
        0x8d0d_0018, // idle
    ];
    // The beat lands 25 one-tick retirements after the length write.
    let mut words = words.to_vec();
    words.splice(10..10, [0; 24]);
    let mut machine = fixture(&words);
    retire(&mut machine, words.len());
    let cpu = machine.observe_cpu();
    for (reg, value) in [(11, 0x1008), (12, 0x208), (13, 0)] {
        assert_eq!(cpu.register(reg), Some(value), "r{reg}");
    }
}

#[test]
fn unmodeled_pc_group_offsets_and_doubleword_reads_stay_precise() {
    for (lui, word, address) in [
        (0x3c08_a408, 0x8d02_0024, 0xffff_ffff_a408_0024), // SP BIST mirror
        (0x3c08_a404, 0xdd02_0020, 0xffff_ffff_a404_0020), // 64-bit DMA register read
        (0x3c08_a40c, 0x8d02_0000, 0xffff_ffff_a40c_0000), // beyond SP register windows
    ] {
        let mut machine = fixture(&[lui, word]);
        retire(&mut machine, 1);
        let start = machine.state_digest();
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(address),
                    access: Access::Load
                },
                retired: 0
            }
        );
        assert_eq!(machine.state_digest(), start);
    }
}

#[test]
fn mixed_word_load_to_zero_acquires_the_semaphore_before_restore() {
    let mut reference = fixture(&[
        0x3c08_a407,
        0x3508_ffe0, // t0 = mirrored SP register block
        0x8d00_001c, // lw zero, SP_SEMAPHORE (acquire and discard result)
        0x9d10_001c, // lwu s0, SP_SEMAPHORE
        0xad00_001c, // sw zero, SP_SEMAPHORE (release)
        0x8d11_001c, // lw s1, SP_SEMAPHORE
    ]);
    let mut ir = Machine::new(VirtualAddress(0));
    ir.restore(&reference.snapshot());
    let request = RunRequest {
        stop_at: None,
        instruction_budget: 3,
        event_at: None,
    };
    let acquired = ir.run_integer_ir(request);
    assert_eq!(acquired.run, run(&mut reference, 3));
    assert_eq!(acquired.run.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(ir.state_digest(), reference.state_digest());
    let mut restored = Machine::new(VirtualAddress(0));
    restored.restore(&ir.snapshot());
    let result = restored.run_integer_ir(request);
    assert_eq!(result.run, run(&mut reference, 3));
    assert_eq!(restored.observe_cpu().register(0), Some(0));
    assert_eq!(restored.observe_cpu().register(16), Some(1));
    assert_eq!(restored.observe_cpu().register(17), Some(0));
    assert_eq!(restored.state_digest(), reference.state_digest());
    assert_eq!(acquired.ir_retired, 3);
    assert_eq!(result.ir_retired, 3);
}
