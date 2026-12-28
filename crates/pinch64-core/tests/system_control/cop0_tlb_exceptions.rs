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

fn overlapping_entries(program: &mut Vec<u32>, second_asid: u32) {
    mtc0(program, 10, 0x0020_0009);
    mtc0(program, 2, 0x96); // physical page 2, uncached, valid, dirty
    mtc0(program, 3, 0xd6); // physical page 3, uncached, valid, dirty
    program.extend([0, 0, 0x4200_0002, 0, 0]); // TLBWI at Index 0
    mtc0(program, 0, 1);
    mtc0(program, 10, 0x0020_0000 | second_asid);
    mtc0(program, 3, 0x114); // physical page 4, uncached, invalid, dirty
    program.extend([0, 0, 0x4200_0002, 0, 0]); // TLBWI at Index 1
    mtc0(program, 10, 0x0020_0009);
    program.extend([
        0x3c04_0020, // lui a0, $0020
        0x3484_1234, // ori a0, a0, $1234, in the odd half
        0x2402_002a, // addiu v0, zero, 42, load destination
    ]);
}

#[test]
fn probe_after_a_misaligned_fetch_uses_the_fault_page_and_current_asid() {
    // Exercise the inferred fetch tag with TLBP, including an invalid odd half.
    for (asid, index) in [(9, 0), (10, 1)] {
        let mut program = Vec::new();
        overlapping_entries(&mut program, 10);
        mtc0(&mut program, 0, 12);
        mtc0(&mut program, 10, 0xe060_0000 | asid);
        program.extend([
            0x2484_0002, // addiu a0, a0, 2
            0x0080_0008, // jr a0
            0,
        ]);
        let retired = program.len() as u64;
        let handler = [0x4200_0008, 0, 0, 0, 0x4002_0000]; // tlbp, then mfc0 v0, Index
        let mut machine = load(&program, &[], &handler);
        assert_eq!(
            run(&mut machine, None, retired + 1),
            RunReport {
                exit: ExecutionExit::AddressErrorDelivered {
                    address: VirtualAddress(0x0020_1236),
                    access: Access::Fetch,
                },
                retired,
            }
        );
        assert_eq!(machine.observe_cpu().pc, VirtualAddress(GENERAL));
        assert_eq!(run(&mut machine, None, 5).retired, 5);
        assert_eq!(machine.observe_cpu().register(2), Some(index));
    }
}

fn expect_shutdown(machine: &mut Machine, fault_pc: u64, budget: u64) {
    assert_eq!(
        run(machine, None, budget),
        RunReport {
            exit: ExecutionExit::TlbShutdown,
            retired: 0,
        }
    );
    assert_eq!(machine.observe_cpu().pc, VirtualAddress(fault_pc));
    assert_eq!(machine.observe_cpu().register(2), Some(42));
}

#[test]
fn multiple_translation_matches_include_invalid_halves_and_respect_asid() {
    // NEC U10504EJ7V0UM00 §5.1, §6.3.5 Figure 6-6. An invalid half
    // still contributes to a duplicate match, but a different ASID does not.
    for second_asid in [9, 10] {
        let mut program = Vec::new();
        overlapping_entries(&mut program, second_asid);
        let fault_pc = ENTRY + program.len() as u64 * 4;
        program.push(0x8c82_0000); // lw v0, 0(a0)
        let mut machine = load(&program, &[], &READ_COP0);
        assert_eq!(
            run(&mut machine, Some(fault_pc), 64).exit,
            ExecutionExit::ReachedPc
        );
        if second_asid == 10 {
            assert_eq!(run(&mut machine, Some(fault_pc + 4), 1).retired, 1);
            assert_eq!(
                machine.observe_cpu().register(2),
                Some(0xffff_ffff_8142_5364)
            );
            continue;
        }
        let before = machine.snapshot();
        let before_digest = machine.state_digest();
        expect_shutdown(&mut machine, fault_pc, 1);
        let halted_digest = machine.state_digest();
        assert_ne!(halted_digest, before_digest); // Status.TS is now latched.
        let halted = machine.snapshot();
        for snapshot in [&before, &halted] {
            let mut replay = Machine::new(VirtualAddress(0));
            replay.restore(snapshot);
            expect_shutdown(&mut replay, fault_pc, 32);
            assert_eq!(replay.state_digest(), halted_digest);
        }
    }
}

#[test]
fn bootstrap_nmi_recovers_from_a_shutdown_and_retries_the_translation() {
    const RESET: u64 = 0xffff_ffff_bfc0_0000;
    let mut main = vec![
        0x4008_6000, // mfc0 t0, Status
        0x3c09_0010, // lui t1, $10 (SR)
        0x0109_5024, // and t2, t0, t1
        0x1540_003c, // bnez t2, reset handler at ROM offset $100
        0,           // nop
    ];
    mtc0(&mut main, 12, 0x0040_0000); // BEV set, ERL clear
    overlapping_entries(&mut main, 9);
    let fault_pc = RESET + main.len() as u64 * 4;
    main.push(0x8c82_0000); // lw v0, 0(a0)

    let mut recovery = vec![
        0x4029_f000, // dmfc0 t1, ErrorEPC
        0x400a_6000, // mfc0 t2, Status
    ];
    mtc0(&mut recovery, 10, 0x0040_0009); // move duplicate away
    recovery.extend([0, 0, 0x4200_0002, 0, 0, 0x4200_0018]); // TLBWI, then ERET
    let mut rom = vec![0; 0x7c0];
    for (offset, setup) in [(0, main), (0x100, recovery)] {
        let region = &mut rom[offset..offset + setup.len() * 4];
        for (word, bytes) in setup.iter().zip(region.as_chunks_mut::<4>().0) {
            *bytes = word.to_be_bytes();
        }
    }
    let mut machine = Machine::load_bootstrap_test_program(&rom).unwrap();
    for (i, byte) in [0x81, 0x42, 0x53, 0x64].into_iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(0x3234 + i as u32), byte)
            .unwrap();
    }
    assert_eq!(
        run(&mut machine, Some(fault_pc), 64).exit,
        ExecutionExit::ReachedPc
    );
    let before = machine.state_digest();
    expect_shutdown(&mut machine, fault_pc, 1);
    assert_ne!(machine.state_digest(), before);
    let at_shutdown = machine.snapshot();
    for _ in 0..2 {
        let time = machine.observe_cpu().time;
        assert!(machine.deliver_bootstrap_nmi());
        assert_eq!(machine.observe_cpu().time, time);
        assert_eq!(machine.observe_cpu().pc, VirtualAddress(RESET));
        assert_eq!(
            run(&mut machine, Some(fault_pc + 4), 24).exit,
            ExecutionExit::ReachedPc
        );
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(2), Some(0xffff_ffff_8142_5364));
        assert_eq!(cpu.register(9), Some(fault_pc));
        assert_eq!(cpu.register(10), Some(0x0050_0004)); // BEV, SR and ERL; TS is clear
        machine.restore(&at_shutdown);
    }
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
fn translation_exception_replaces_a_previous_coprocessor_number_at_its_vector() {
    // Pinned nemu64-test TLB handlers read CE=0. The pinned ares
    // dispatcher also clears it when the previous exception left CE=2.
    for (fault, access, nested, cause, vector) in [
        (TlbFault::Miss, Access::Load, false, 0x108, REFILL),
        (TlbFault::Invalid, Access::Load, false, 0x108, GENERAL),
        (
            TlbFault::Modification,
            Access::Store,
            false,
            0xffff_ffff_8000_0104,
            GENERAL,
        ),
        (
            TlbFault::Miss,
            Access::Load,
            true,
            0xffff_ffff_8000_0108,
            GENERAL,
        ),
    ] {
        let mut program = Vec::new();
        mtc0(&mut program, 13, 0x100); // software IP0, masked
        if fault != TlbFault::Miss {
            mtc0(&mut program, 10, 0x0020_0000);
            // Uncached odd page maps physical $3000, with V clear or D clear.
            let entry_lo = if fault == TlbFault::Invalid {
                0xd4
            } else {
                0xd2
            };
            mtc0(&mut program, 3, entry_lo);
            program.extend([0, 0, 0x4200_0002, 0, 0]); // TLBWI
        }
        program.extend([0x3c04_0020, 0x3484_1234, 0x2402_002a]); // a0, then v0=42
        let seed = ENTRY + program.len() as u64 * 4;
        program.extend([0x1000_0001, 0x4802_0000]); // BEQ with MFC2 in the slot
        let next = seed + 8;
        let mut general = READ_COP0.to_vec();
        let branch = access == Access::Store;
        if nested {
            general.push(0x8c82_0000); // fault inside the first exception handler
        } else {
            general.extend([0x654a_0008, 0x40aa_7000, 0x4200_0018]); // EPC+8, ERET
            if branch {
                program.push(0x1000_0001); // put the modification in a delay slot
            }
            program.push(if branch { 0xac82_0000 } else { 0x8c82_0000 });
        }
        let mut machine = load(&program, &READ_COP0, &general);
        assert_eq!(
            run(&mut machine, Some(seed), 32).exit,
            ExecutionExit::ReachedPc
        );
        assert_eq!(
            run(&mut machine, None, 2),
            RunReport {
                exit: ExecutionExit::Cop2UnusableDelivered,
                retired: 1,
            }
        );
        let old = observe_handler(&mut machine);
        assert_eq!((old[1], old[2]), (0xffff_ffff_a000_012c, seed));
        if !nested {
            assert_eq!(
                run(&mut machine, Some(next), 3).exit,
                ExecutionExit::ReachedPc
            );
        }
        let before = machine.snapshot();
        let mut digest = None;
        for _ in 0..2 {
            assert_eq!(
                run(&mut machine, None, 2),
                delivered(MISS_ADDRESS, access, fault, u64::from(branch))
            );
            assert_eq!(machine.observe_cpu().pc, VirtualAddress(vector));
            assert_eq!(machine.observe_cpu().register(2), Some(42));
            assert_eq!(
                machine.observe_word(PhysicalAddress(0x3234)),
                Some(0x8142_5364)
            );
            let actual = observe_handler(&mut machine);
            let epc = if nested { seed } else { next };
            assert_eq!(
                &actual[..4],
                &[MISS_ADDRESS, cause, epc, 2],
                "{fault:?}, nested={nested}"
            );
            let end = machine.state_digest();
            assert_eq!(*digest.get_or_insert(end), end);
            machine.restore(&before);
        }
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
fn split_page_delay_slot_fetch_retries_the_branch_after_an_invalid_half_is_repaired() {
    // The pinned nemu64-test TLB cross_page_exec.rs BEQ probes use
    // noncontiguous uncached pages and expect contributions from both
    // the first instruction after the virtual boundary and the target.
    // NEC U10504EJ7V0UM00 §§6.3.7 and 6.4.8 define invalid fetch
    // entry and Chapter 16 defines the ERET restart.
    for (base, status) in [(0x0040_2000u64, 0), (0xc000_00ab_c0ea_0000, 0x80)] {
        for (odd, invalid) in [(0xd6, false), (0xd4, true)] {
            let branch = base + 0xffc;
            let slot = base + 0x1000;
            let mut program = Vec::new();
            mtc0(&mut program, 12, status);
            mtc0(&mut program, 2, 0x56); // even PFN 1, uncached, dirty, valid
            mtc0(&mut program, 3, odd); // odd PFN 3 with V set or clear
            program.extend([
                0x3c0f_a000, // lui t7, $a000
                0xdde8_10f0, // ld t0, $10f0(t7), the virtual pair base
                0x40a8_5000, // dmtc0 t0, EntryHi
                0,
                0,
                0x4200_0002, // tlbwi
                0x6504_0ffc, // daddiu a0, t0, $ffc
                0x0080_0008, // jr a0
                0,
            ]);
            program.resize(0xf0 / 4, 0);
            program.extend([(base >> 32) as u32, base as u32]);
            program.resize(0xffc / 4, 0);
            program.extend([
                0x1000_0001, // physical $1ffc, beq zero, zero, +1
                0x0000_000d, // physical $2000 decoy, break
            ]);
            program.resize(0x2000 / 4, 0);
            program.extend([
                0x2442_0100, // physical $3000, addiu v0, v0, $100
                0x2442_0200, // physical $3004, addiu v0, v0, $200
            ]);
            let mut general = READ_COP0.to_vec();
            general[2] = 0x402a_7000; // dmfc0 t2, full EPC
            // EntryLo is undefined on TLB Invalid. Stage both halves.
            mtc0(&mut general, 2, 0x56);
            mtc0(&mut general, 3, 0xd6);
            general.extend([0, 0, 0x4200_0002, 0, 0, 0x4200_0018]); // tlbwi, eret
            let mut machine = load(&program, &[], &general);
            assert_eq!(
                run(&mut machine, Some(slot), 32),
                RunReport {
                    exit: ExecutionExit::ReachedPc,
                    retired: 19,
                }
            );
            let pending = machine.observe_cpu().delay_slot.unwrap();
            assert_eq!(pending.branch_pc, VirtualAddress(branch));
            assert_eq!(pending.resume_pc, VirtualAddress(slot + 4));
            let snapshot = machine.snapshot();
            let mut replay = Machine::new(VirtualAddress(0));
            replay.restore(&snapshot);
            for candidate in [&mut machine, &mut replay] {
                let to_target = if invalid {
                    assert_eq!(
                        run(candidate, None, 1),
                        delivered(slot, Access::Fetch, TlbFault::Invalid, 0)
                    );
                    assert_eq!(candidate.observe_cpu().pc, VirtualAddress(GENERAL));
                    assert_eq!(candidate.observe_cpu().delay_slot, None);
                    assert_eq!(candidate.observe_cpu().register(2), Some(0));
                    assert_eq!(
                        &observe_handler(candidate)[..5],
                        &[
                            slot,
                            0xffff_ffff_8000_0008,
                            branch,
                            u64::from(status | 2),
                            base
                        ]
                    );
                    15 // repair and ERET, then the branch, slot and target
                } else {
                    2 // slot and target
                };
                assert_eq!(
                    run(candidate, Some(slot + 8), to_target),
                    RunReport {
                        exit: ExecutionExit::ReachedPc,
                        retired: to_target,
                    }
                );
                assert_eq!(candidate.observe_cpu().register(2), Some(0x300));
                assert_eq!(candidate.observe_cpu().delay_slot, None);
            }
            assert_eq!(machine.state_digest(), replay.state_digest());
        }
    }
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

#[test]
fn extended_kernel_miss_executes_xtlb_refill_and_retries_the_delay_slot() {
    // NEC Table 6-3 and §6.4.8. The 64-bit supervisor segment address is
    // available from kernel mode. KX selects the XTLB vector on a first miss.
    const XTLB: u64 = 0xffff_ffff_8000_0080;
    const ADDRESS: u64 = 0x4000_0001_2340_1234;
    let mut program = vec![
        0x3408_0080, // ori t0, zero, $80, Status.KX
        0x4088_6000, // mtc0 t0, Status
        0,
        0x3c0f_a000, // lui t7, $a000
        0xdde4_1080, // ld a0, $1080(t7), extended address literal
        0x1000_0001, // beq zero, zero, +1
        0x8c82_0000, // lw v0, 0(a0) in the delay slot
    ];
    program.resize(0x80 / 4, 0);
    program.extend([(ADDRESS >> 32) as u32, ADDRESS as u32]);
    let mut xtlb = vec![0; 0x80 / 4];
    xtlb.extend(READ_COP0);
    mtc0(&mut xtlb, 2, 0x96); // PFN 2, uncached, dirty, valid
    mtc0(&mut xtlb, 3, 0xd6); // PFN 3, uncached, dirty, valid
    xtlb.extend([0, 0, 0x4200_0002, 0, 0x4200_0018]); // tlbwi, eret
    let mut machine = load(&program, &xtlb, &[]);

    assert_eq!(
        run(&mut machine, None, 10),
        delivered(ADDRESS, Access::Load, TlbFault::Miss, 6)
    );
    assert_eq!(machine.observe_cpu().pc, VirtualAddress(XTLB));
    assert_eq!(machine.observe_cpu().delay_slot, None);
    assert_eq!(machine.observe_cpu().register(2), Some(0));
    let snapshot = machine.snapshot();
    let saved = machine.state_digest();
    for _ in 0..2 {
        assert_eq!(
            observe_handler(&mut machine),
            [
                ADDRESS,
                0xffff_ffff_8000_0008, // BD | TLBL
                ENTRY + 0x14,          // restart at the branch
                0x82,                  // KX | EXL
                0x4000_0001_2340_0000,
                0x0011_a000,
                0x8091_a000,
            ]
        );
        assert_eq!(
            run(&mut machine, Some(ENTRY + 0x1c), 20),
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired: 13,
            }
        );
        assert_eq!(
            machine.observe_cpu().register(2),
            Some(0xffff_ffff_8142_5364)
        );
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        assert_eq!(machine.state_digest(), saved);
    }
}

#[test]
fn xkphys_cache_attributes_use_the_existing_rdram_views() {
    // NEC Table 5-5 identifies C=2 as uncached and C=3 as cached.
    let mut program = vec![
        0x3408_0080, // ori t0, zero, $80
        0x4088_6000, // mtc0 t0, Status
        0,
        0x3c0f_a000, // lui t7, $a000
        0xdde4_1080, // ld a0, $1080(t7), cached XKPHYS
        0xdde5_1088, // ld a1, $1088(t7), uncached XKPHYS
        0x8c82_0000, // lw v0, 0(a0), original word
        0x3408_9876, // ori t0, zero, $9876
        0xac88_0000, // sw t0, 0(a0), dirty cached value
        0x8ca3_0000, // lw v1, 0(a1), still original RAM
        0xbc99_0000, // cache Hit_Write_Back_D, 0(a0)
        0x8ca6_0000, // lw a2, 0(a1), physical writeback
        0x3408_4321, // ori t0, zero, $4321
        0xac88_0000, // sw t0, 0(a0), dirty the line again
        0xbca1_0000, // cache Index_Write_Back_Invalidate_D, 0(a1), direct uncached XKPHYS
        0x8ca7_0000, // lw a3, 0(a1)
    ];
    let retired = program.len() as u64;
    program.resize(0x80 / 4, 0);
    program.extend([0x9800_0000, 0x3234, 0x9000_0000, 0x3234]);
    let mut machine = load(&program, &[], &[]);
    assert_eq!(
        run(&mut machine, None, retired).exit,
        ExecutionExit::BudgetExhausted
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(0xffff_ffff_8142_5364));
    assert_eq!(cpu.register(3), Some(0xffff_ffff_8142_5364));
    assert_eq!(cpu.register(6), Some(0x9876));
    assert_eq!(cpu.register(7), Some(0x4321));
    assert_eq!(machine.observe_word(PhysicalAddress(0x3234)), Some(0x4321));
}

#[test]
fn extended_kernel_address_holes_raise_address_errors_without_tlb_refill() {
    // NEC Tables 5-4 and 5-5. These aligned addresses lie just outside
    // each 64-bit segment or have XKPHYS physical address bits above 31.
    for address in [
        0x0000_0100_0000_0000u64,
        0x4000_0100_0000_0000,
        0x9800_0001_0000_3234,
        0xc000_00ff_8000_0000,
    ] {
        let mut program = vec![
            0x3408_0080, // ori t0, zero, $80
            0x4088_6000, // mtc0 t0, Status
            0,
            0x3c0f_a000, // lui t7, $a000
            0xdde4_1080, // ld a0, $1080(t7)
            0x8c82_0000, // lw v0, 0(a0), address error
        ];
        program.resize(0x80 / 4, 0);
        program.extend([(address >> 32) as u32, address as u32]);
        let mut machine = load(&program, &[], &READ_COP0);
        assert_eq!(
            run(&mut machine, None, 10),
            RunReport {
                exit: ExecutionExit::AddressErrorDelivered {
                    address: VirtualAddress(address),
                    access: Access::Load,
                },
                retired: 5,
            }
        );
        assert_eq!(machine.observe_cpu().pc, VirtualAddress(GENERAL));
        assert_eq!(machine.observe_cpu().register(2), Some(0));
        let [bad, cause, epc, status, ..] = observe_handler(&mut machine);
        assert_eq!([bad, cause, epc, status], [address, 16, ENTRY + 20, 0x82]);
    }
}

#[test]
fn exception_handler_reads_and_updates_full_width_epc_in_extended_code() {
    const TARGET: u64 = 0x0000_0001_2340_0200;
    let mut program = Vec::new();
    mtc0(&mut program, 12, 0x80);
    mtc0(&mut program, 2, 0xd6); // PFN 3, uncached, dirty, valid
    mtc0(&mut program, 3, 0);
    program.extend([
        0x3c0f_a000, // lui t7, $a000
        0xdde8_1080, // ld t0, $1080(t7), EntryHi and target
        0x40a8_5000, // dmtc0 t0, EntryHi, mask non-tag bits
        0,
        0,
        0x4200_0002, // tlbwi
        0x0100_0008, // jr t0, mapped high address
        0,
    ]);
    let prefix = program.len() as u64;
    program.resize(0x80 / 4, 0);
    program.extend([(TARGET >> 32) as u32, TARGET as u32]);
    let handler = [
        0x4028_7000, // dmfc0 t0, EPC
        0x6509_0004, // daddiu t1, t0, 4
        0x40a9_7000, // dmtc0 t1, EPC
        0,
        0x4200_0018, // eret
    ];
    let mut machine = load(&program, &[], &handler);
    for (i, byte) in [0x0000_000cu32, 0x3402_2222]
        .into_iter()
        .flat_map(u32::to_be_bytes)
        .enumerate()
    {
        machine
            .record_test_write(PhysicalAddress(0x3200 + i as u32), byte)
            .unwrap();
    }
    assert_eq!(
        run(&mut machine, None, prefix + 2),
        RunReport {
            exit: ExecutionExit::SoftwareExceptionDelivered {
                exception: pinch64_core::SoftwareException::Syscall,
            },
            retired: prefix,
        }
    );
    assert_eq!(
        run(&mut machine, Some(TARGET + 8), 8).exit,
        ExecutionExit::ReachedPc
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(8), Some(TARGET));
    assert_eq!(cpu.register(2), Some(0x2222));
}

#[test]
fn extended_refill_selection_uses_the_mode_and_respects_exl() {
    for (status, vector) in [(0x80, 0xffff_ffff_8000_0080), (0x82, GENERAL)] {
        let mut program = Vec::new();
        mtc0(&mut program, 12, status);
        program.extend([
            0x3c04_0020, // lui a0, $0020
            0x3484_1234, // ori a0, a0, $1234, fits the 32-bit map
            0x8c82_0000, // lw v0, 0(a0)
        ]);
        let mut machine = load(&program, &[], &[]);
        assert_eq!(
            run(&mut machine, None, 12),
            delivered(MISS_ADDRESS, Access::Load, TlbFault::Miss, 5)
        );
        assert_eq!(machine.observe_cpu().pc, VirtualAddress(vector));
    }
}
