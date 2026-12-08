// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, TlbFault,
    VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_a000_1000;
const REFILL: u64 = 0xffff_ffff_8000_0000;
const GENERAL: u64 = 0xffff_ffff_8000_0180;
const MISS_ADDRESS: u64 = 0x0020_1234;

// NEC U10504EJ7V0UM00 §6.3.1, §6.3.9, §6.4.8.
// nemu64-test 9a8b9f7d src/tests/tlb/exceptions.rs checks both vectors
// and the virtual address fields populated by translation exceptions.
const READ_COP0: [u32; 7] = [
    0x4028_4000, // dmfc0 t0, BadVAddr
    0x4009_6800, // mfc0 t1, Cause
    0x400a_7000, // mfc0 t2, EPC
    0x400b_6000, // mfc0 t3, Status
    0x402c_5000, // dmfc0 t4, EntryHi
    0x402d_2000, // dmfc0 t5, Context
    0x402e_a000, // dmfc0 t6, XContext
];

fn mtc0(words: &mut Vec<u32>, register: u32, value: u32) {
    words.extend([
        0x3c08_0000 | (value >> 16),    // lui t0, upper
        0x3508_0000 | (value & 0xffff), // ori t0, t0, lower
        0x4088_0000 | (register << 11), // mtc0 t0, register
    ]);
}

fn load(program: &[u32], refill: &[u32], general: &[u32]) -> Machine {
    let mut image = vec![0; 0x4000];
    for (offset, code) in [(0, refill), (0x180, general), (0x1000, program)] {
        for (dst, word) in image[offset..].as_chunks_mut::<4>().0.iter_mut().zip(code) {
            *dst = word.to_be_bytes();
        }
    }
    image[0x600..0x608].copy_from_slice(&0x1234_5678_abc0_1234u64.to_be_bytes());
    image[0x608..0x610].copy_from_slice(&0x2468_ace1_ffff_ffffu64.to_be_bytes());
    image[0x3234..0x3238].copy_from_slice(&0x8142_5364u32.to_be_bytes());
    Machine::load_kernel_test_program(PhysicalAddress(0), VirtualAddress(ENTRY), &image).unwrap()
}

fn run(machine: &mut Machine, pc: Option<u64>, budget: u64) -> RunReport {
    machine.run(RunRequest {
        stop_at: pc.map(VirtualAddress),
        instruction_budget: budget,
        event_at: None,
    })
}

fn observe_handler(machine: &mut Machine) -> [u64; 7] {
    assert_eq!(run(machine, None, READ_COP0.len() as u64).retired, 7);
    std::array::from_fn(|i| machine.observe_cpu().register(8 + i as u8).unwrap())
}

fn delivered(address: u64, access: Access, fault: TlbFault, retired: u64) -> RunReport {
    RunReport {
        exit: ExecutionExit::TlbFaultDelivered {
            address: VirtualAddress(address),
            access,
            fault,
        },
        retired,
    }
}

#[test]
fn first_fetch_miss_selects_an_executable_refill_vector() {
    let mut machine = load(
        &[
            0x3c04_0020, // lui a0, $0020
            0x3484_1234, // ori a0, a0, $1234
            0x0080_0008, // jr a0
            0x2402_002a, // addiu v0, zero, 42 (slot completes)
        ],
        &READ_COP0,
        &[],
    );
    assert_eq!(
        run(&mut machine, None, 10),
        delivered(MISS_ADDRESS, Access::Fetch, TlbFault::Miss, 4)
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.pc, VirtualAddress(REFILL));
    assert_eq!(cpu.delay_slot, None);
    assert_eq!(cpu.register(2), Some(42));
    assert_eq!(
        observe_handler(&mut machine),
        [
            MISS_ADDRESS,
            8,
            MISS_ADDRESS,
            2,
            0x0020_0000,
            0x1000,
            0x1000
        ]
    );
}

#[test]
fn refill_installs_the_page_pair_and_eret_retries_the_load_after_restore() {
    let mut program = vec![
        0x3c0f_a000, // lui t7, $a000 (PTE base fixture lives at physical $600)
        0xdde8_0600, // ld t0, $600(t7)
        0x40a8_2000, // dmtc0 t0, Context
        0xdde8_0608, // ld t0, $608(t7)
        0x40a8_a000, // dmtc0 t0, XContext
    ];
    mtc0(&mut program, 10, 0x0056_0009);
    program.extend([0x3c04_0020, 0x3484_1234]);
    let fault_pc = ENTRY + 4 * program.len() as u64;
    program.push(0x8c82_0000); // lw v0, 0(a0)

    let mut handler = READ_COP0.to_vec();
    mtc0(&mut handler, 2, 0x96);
    mtc0(&mut handler, 3, 0xd6);
    handler.extend([
        0,
        0,
        0x4200_0002, // tlbwi uses EntryHi filled by the exception
        0,
        0,
        0x4200_0018, // eret
    ]);
    let mut machine = load(&program, &handler, &[]);
    assert_eq!(
        run(&mut machine, Some(fault_pc), 32).exit,
        ExecutionExit::ReachedPc
    );
    assert_eq!(
        run(&mut machine, None, 10),
        delivered(MISS_ADDRESS, Access::Load, TlbFault::Miss, 0)
    );
    assert_eq!(machine.observe_cpu().pc, VirtualAddress(REFILL));
    assert_eq!(machine.observe_cpu().register(2), Some(0));
    let snapshot = machine.snapshot();
    let digest = machine.state_digest();
    for _ in 0..2 {
        assert_eq!(
            observe_handler(&mut machine),
            [
                MISS_ADDRESS,
                8,
                fault_pc,
                2,
                0x0020_0009,
                0x1234_5678_ab80_1000,
                0x2468_ace0_0000_1000,
            ]
        );
        assert_eq!(
            run(&mut machine, Some(fault_pc + 4), 32),
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired: (handler.len() - READ_COP0.len() + 1) as u64,
            }
        );
        assert_eq!(
            machine.observe_cpu().register(2),
            Some(0xffff_ffff_8142_5364)
        );
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        assert_eq!(machine.state_digest(), digest);
    }
}

#[test]
fn invalid_and_modified_slot_stores_use_general_vector_and_keep_nested_restart() {
    for (odd, exception_code, fault) in [
        (0xd4, 3, TlbFault::Invalid),
        (0xd2, 1, TlbFault::Modification),
    ] {
        let mut program = Vec::new();
        mtc0(&mut program, 10, 0x0020_0009);
        mtc0(&mut program, 2, 0x96);
        mtc0(&mut program, 3, odd);
        program.extend([0, 0, 0x4200_0002, 0, 0]);
        program.extend([0x3c04_0020, 0x3484_1234]);
        let branch_pc = ENTRY + 4 * program.len() as u64;
        program.extend([
            0x1000_0001, // beq zero, zero, +1
            0xac80_0000, // sw zero, 0(a0) (faulting slot)
        ]);
        let mut handler = READ_COP0.to_vec();
        handler.push(0x8c02_0004); // lw v0, 4(zero), nested TLB miss
        let mut machine = load(&program, &[], &handler);
        assert_eq!(
            run(&mut machine, Some(branch_pc + 4), 40).exit,
            ExecutionExit::ReachedPc
        );
        assert_eq!(
            run(&mut machine, None, 10),
            delivered(MISS_ADDRESS, Access::Store, fault, 0)
        );
        assert_eq!(machine.observe_cpu().pc, VirtualAddress(GENERAL));
        assert_eq!(machine.observe_cpu().delay_slot, None);
        assert_eq!(
            observe_handler(&mut machine),
            [
                MISS_ADDRESS,
                0xffff_ffff_8000_0000 | (exception_code << 2),
                branch_pc,
                2,
                0x0020_0009,
                0x1000,
                0x1000
            ]
        );
        assert_eq!(
            machine.observe_word(PhysicalAddress(0x3234)),
            Some(0x8142_5364)
        );
        assert_eq!(
            run(&mut machine, None, 10),
            delivered(4, Access::Load, TlbFault::Miss, 0)
        );
        assert_eq!(machine.observe_cpu().pc, VirtualAddress(GENERAL));
        assert_eq!(
            observe_handler(&mut machine),
            [4, 0xffff_ffff_8000_0008, branch_pc, 2, 9, 0, 0]
        );
    }
}
