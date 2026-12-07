// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{Access, ExecutionExit, Machine, PhysicalAddress, RunRequest, VirtualAddress};

const ENTRY: u64 = 0xffff_ffff_a000_1000;

fn load(words: &[u32]) -> Machine {
    let bytes: Vec<_> = words.iter().flat_map(|word| word.to_be_bytes()).collect();
    Machine::load_test_program(PhysicalAddress(0x1000), VirtualAddress(ENTRY), &bytes).unwrap()
}

fn run_to(machine: &mut Machine, offset: u64) -> ExecutionExit {
    machine
        .run(RunRequest {
            stop_at: Some(VirtualAddress(ENTRY + offset)),
            instruction_budget: 32,
            event_at: None,
        })
        .exit
}

#[test]
fn call_and_return_slots_preserve_packed_pixel_bytes() {
    // MIPS IV rev 3.2: JAL writes PC+8, both jumps execute their delay
    // slots, SH writes the low 16 bits, and LH/LHU extend differently.
    let mut machine = load(&[
        0x3c08_a000, // lui t0, $a000
        0x3508_2000, // ori t0, t0, $2000
        0x0c00_0408, // jal $a0001020
        0x3409_ffff, // ori t1, zero, $ffff (call delay slot)
        0x8502_0000, // lh v0, 0(t0)
        0x9503_0000, // lhu v1, 0(t0)
        0x0800_040c, // j $a0001030
        0x0000_0000, // nop
        0x3129_87c1, // andi t1, t1, $87c1
        0x03e0_0008, // jr ra
        0xa509_0000, // sh t1, 0(t0) (return delay slot)
        0xffff_ffff, // never fetched
        0x0000_0000, // declared stop
    ]);
    assert_eq!(run_to(&mut machine, 48), ExecutionExit::ReachedPc);
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.time.retired(), 11);
    assert_eq!(cpu.register(31), Some(ENTRY + 16));
    assert_eq!(cpu.register(2), Some(0xffff_ffff_ffff_87c1));
    assert_eq!(cpu.register(3), Some(0x87c1));
    assert_eq!(
        machine.observe_word(PhysicalAddress(0x2000)),
        Some(0x87c1_0000)
    );
}

#[test]
fn misaligned_return_target_faults_after_the_slot_retires() {
    let mut machine = load(&[
        0x3c08_a000, // lui t0, $a000
        0x3508_1003, // ori t0, t0, $1003
        0x0100_0008, // jr t0
        0x2402_002a, // addiu v0, zero, 42 (delay slot)
    ]);
    assert_eq!(
        run_to(&mut machine, 64),
        ExecutionExit::AddressError {
            address: VirtualAddress(ENTRY + 3),
            access: Access::Fetch,
        }
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.time.retired(), 4);
    assert_eq!(cpu.pc, VirtualAddress(ENTRY + 3));
    assert_eq!(cpu.register(2), Some(42));
    assert_eq!(cpu.delay_slot, None);
}

#[test]
fn virtual_alignment_precedes_address_translation() {
    let mut machine = load(&[
        0x3408_0003, // ori t0, zero, 3 (outside KSEG1)
        0x0100_0008, // jr t0
        0x2402_002a, // addiu v0, zero, 42 (delay slot)
    ]);
    assert_eq!(
        run_to(&mut machine, 64),
        ExecutionExit::AddressError {
            address: VirtualAddress(3),
            access: Access::Fetch,
        }
    );
    assert_eq!(machine.observe_cpu().time.retired(), 3);
    assert_eq!(machine.observe_cpu().register(2), Some(42));
}

#[test]
fn misaligned_halfword_store_keeps_delay_slot_and_memory() {
    let mut machine = load(&[
        0x3c08_a000, // lui t0, $a000
        0x3508_2001, // ori t0, t0, $2001
        0x3409_ffff, // ori t1, zero, $ffff
        0x1000_0001, // beq zero, zero, +1
        0xa509_0000, // sh t1, 0(t0) (faulting delay slot)
    ]);
    assert_eq!(
        run_to(&mut machine, 64),
        ExecutionExit::AddressError {
            address: VirtualAddress(0xffff_ffff_a000_2001),
            access: Access::Store,
        }
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.time.retired(), 4);
    assert_eq!(cpu.pc, VirtualAddress(ENTRY + 16));
    assert_eq!(
        cpu.delay_slot.unwrap().branch_pc,
        VirtualAddress(ENTRY + 12)
    );
    assert_eq!(machine.observe_word(PhysicalAddress(0x2000)), Some(0));
}

#[test]
fn m1_maps_base_rdram_and_restores_data_above_the_m0_window() {
    let words = [
        0x3c08_a03f_u32, // lui t0, $a03f
        0x3508_fffc,     // ori t0, t0, $fffc
        0x2409_007b,     // addiu t1, zero, 123
        0xad09_0000,     // sw t1, 0(t0), last word of base RDRAM
        0x8d02_0004,     // lw v0, 4(t0), first word outside base RDRAM
    ];
    let bytes: Vec<_> = words.iter().flat_map(|word| word.to_be_bytes()).collect();
    let mut machine =
        Machine::load_m1_program(PhysicalAddress(0x1000), VirtualAddress(ENTRY), &bytes).unwrap();
    let reset = machine.snapshot();
    let last = PhysicalAddress(0x003f_fffc);
    assert_eq!(run_to(&mut machine, 16), ExecutionExit::ReachedPc);
    assert_eq!(machine.observe_word(last), Some(123));
    let digest = machine.state_digest();
    assert_eq!(
        run_to(&mut machine, 20),
        ExecutionExit::UnsupportedAddress {
            address: VirtualAddress(0xffff_ffff_a040_0000),
            access: Access::Load,
        }
    );
    assert_eq!(machine.state_digest(), digest);
    machine.restore(&reset);
    assert_eq!(machine.observe_word(last), Some(0));
    assert_eq!(run_to(&mut machine, 16), ExecutionExit::ReachedPc);
    assert_eq!(machine.state_digest(), digest);
}
