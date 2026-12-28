// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};

const KERNEL: VirtualAddress = VirtualAddress(0xffff_ffff_a000_1000);
const GENERAL: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0180);
const USER: u32 = 0x10;
const RESERVED_KSU: u32 = 0x18;
const SUPERVISOR: u32 = 8;
const RE: u32 = 1 << 25;

fn load(status: u32, target: u64, install: bool, program: &[u32]) -> Machine {
    load_with_coherency(status, target, install, 2, program)
}

fn load_with_coherency(
    status: u32,
    target: u64,
    install: bool,
    coherency: u32,
    program: &[u32],
) -> Machine {
    let status = status | 2; // Keep EXL set through the kernel ERET instruction.
    let setup = [
        0x3c08_a000,                    // lui t0, $a000, a protected address for guest probes
        0xdd0a_0200,                    // ld t2, $200(t0), return/translation address
        0x40aa_5000,                    // dmtc0 t2, EntryHi
        0x3409_0087 | (coherency << 3), // ori t1, zero, page PFN 2, C, D/V/G
        0x4089_1000,                    // mtc0 t1, EntryLo0
        0x3409_00c7 | (coherency << 3), // ori t1, zero, page PFN 3, C, D/V/G
        0x4089_1800,                    // mtc0 t1, EntryLo1
        if install { 0x4200_0002 } else { 0 }, // TLBWI or NOP
        0x40aa_7000,                    // dmtc0 t2, EPC
        0x3c0b_0000 | (status >> 16),   // lui t3, high Status
        0x356b_0000 | (status & 0xffff), // ori t3, t3, low Status
        0x408b_6000,                    // mtc0 t3, Status
        0x4200_0018,                    // eret
    ];
    let handler = [
        0x4003_6800, // mfc0 v1, Cause
        0x4024_7000, // dmfc0 a0, EPC
        0x4005_6000, // mfc0 a1, Status
        0x4026_4000, // dmfc0 a2, BadVAddr
    ];
    let mut image = vec![0; 0x2000 + program.len() * 4];
    image[0x200..0x208].copy_from_slice(&target.to_be_bytes());
    for (offset, words) in [(0x180, &handler[..]), (0x1000, &setup), (0x2000, program)] {
        for (bytes, word) in image[offset..].as_chunks_mut::<4>().0.iter_mut().zip(words) {
            *bytes = word.to_be_bytes();
        }
    }
    let mut machine =
        Machine::load_kernel_test_program(PhysicalAddress(0), KERNEL, &image).unwrap();
    assert_eq!(
        machine.run(RunRequest {
            instruction_budget: 13,
            stop_at: Some(VirtualAddress(target)),
            event_at: None,
        }),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 13,
        }
    );
    machine
}

fn run(machine: &mut Machine, instruction_budget: u64) -> RunReport {
    machine.run(RunRequest {
        instruction_budget,
        stop_at: None,
        event_at: None,
    })
}

#[test]
fn reserved_ksu_applies_user_reverse_endian_on_return() {
    // Effective user mode swaps the fetch lanes, then LW reads word 1.
    let mut machine = load(
        RESERVED_KSU | RE,
        0x4000,
        true,
        &[0x8c22_0000, 0x3401_5000], // lw v0, 0(at) and ori at, zero, $5000
    );
    machine
        .record_test_write(PhysicalAddress(0x3007), 42)
        .unwrap();
    assert_eq!(run(&mut machine, 2).retired, 2);
    assert_eq!(machine.observe_cpu().register(2), Some(42));
}

#[test]
fn user_reverse_endian_fetch_and_aligned_data_share_the_existing_memory_views() {
    const UX: u32 = 1 << 5;
    // The pinned RE guest probes swap the two words in each fetch doubleword.
    // Physical bytes and the significance of bytes within each value stay BE.
    let physical_program = [
        0x9022_0000,
        0x3401_5000, // lbu v0, 0(at); ori at, zero, $5000
        0x8c28_0000,
        0x9427_0000, // lw t0, 0(at); lhu a3, 0(at)
        0xdc2a_0000,
        0x9c29_0004, // ld t2, 0(at); lwu t1, 4(at)
        0xa427_0002,
        0xa022_0001, // sh a3, 2(at); sb v0, 1(at)
        0xfc2a_0008,
        0xac28_0004, // sd t2, 8(at); sw t0, 4(at)
        0x0000_000c,
        0xdc2b_0000, // syscall; ld t3, 0(at)
    ];
    let initial = [0x80, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x87];
    // The selected physical lanes are byte 6, halfword 4, and word 0.
    let published = [0x44, 0x55, 0x66, 0x87, 0x66, 0x87, 0x87, 0x87];
    for coherency in [2, 3] {
        let mut machine =
            load_with_coherency(USER | RE | UX, 0x4000, true, coherency, &physical_program);
        for (i, byte) in initial.into_iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(0x3000 + i as u32), byte)
                .unwrap();
        }
        assert_eq!(run(&mut machine, 6).retired, 6);
        let cpu = machine.observe_cpu();
        for (reg, value) in [
            (2, 0x87),
            (7, 0x6687),
            (8, 0x4455_6687),
            (9, 0x8011_2233),
            (10, 0x8011_2233_4455_6687),
        ] {
            assert_eq!(cpu.register(reg), Some(value), "r{reg}, C={coherency}");
        }
        let snapshot = machine.snapshot();
        let mut digest = None;
        for _ in 0..2 {
            assert_eq!(
                run(&mut machine, 6),
                RunReport {
                    exit: ExecutionExit::SoftwareExceptionDelivered {
                        exception: pinch64_core::SoftwareException::Syscall,
                    },
                    retired: 5,
                }
            );
            assert_eq!(machine.observe_cpu().pc, GENERAL);
            assert_eq!(
                machine.observe_cpu().register(11),
                Some(0x4455_6687_6687_8787)
            );
            let expected = if coherency == 2 { &published } else { &initial };
            assert_eq!(
                machine.observe_bytes(PhysicalAddress(0x3000), 8),
                Some(expected.as_slice())
            );
            let expected_second = if coherency == 2 { &initial } else { &[0; 8] };
            assert_eq!(
                machine.observe_bytes(PhysicalAddress(0x3008), 8),
                Some(expected_second.as_slice())
            );
            assert_eq!(run(&mut machine, 4).retired, 4); // kernel handler fetch is ordinary
            let cpu = machine.observe_cpu();
            assert_eq!(cpu.register(3), Some(0x20)); // SYSCALL
            assert_eq!(cpu.register(4), Some(0x402c)); // original virtual EPC
            assert_eq!(cpu.register(5), Some(u64::from(USER | RE | UX | 2)));
            let end = machine.state_digest();
            assert_eq!(*digest.get_or_insert(end), end);
            machine.restore(&snapshot);
        }
    }
}

#[test]
fn reverse_endian_cop1_keeps_raw_bits_and_mapped_cache_visibility() {
    const CU1: u32 = 1 << 29;
    // Effective user RE swaps physical word lanes, including instruction fetch.
    // Doubleword transfers keep the complete eight-byte block.
    let physical_words = [
        0xc421_0000,
        0x3401_5000, // lwc1 f1, 0(at); ori at, zero, $5000
        0xe421_0004,
        0xd423_0000, // swc1 f1, 4(at); ldc1 f3, 0(at)
        0xc421_0004,
        0xf423_0008, // lwc1 f1, 4(at); sdc1 f3, 8(at)
        0x4403_1000,
        0x4402_0800, // mfc1 v1, f2; mfc1 v0, f1
        0x0000_0000,
        0x4404_1800, // nop; mfc1 a0, f3
    ];
    let initial = [0x80, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x87];
    let written = [0x44, 0x55, 0x66, 0x87, 0x44, 0x55, 0x66, 0x87];
    for coherency in [2, 3] {
        let mut reference =
            load_with_coherency(USER | RE | CU1, 0x4000, true, coherency, &physical_words);
        for (offset, byte) in initial.into_iter().enumerate() {
            reference
                .record_test_write(PhysicalAddress(0x3000 + offset as u32), byte)
                .unwrap();
        }
        assert_eq!(run(&mut reference, 1).retired, 1);
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&reference.snapshot());
        let request = RunRequest {
            stop_at: Some(VirtualAddress(0x4028)),
            instruction_budget: 9,
            event_at: None,
        };
        let result = mixed.run_integer_ir(request);
        assert_eq!(result.run, reference.run(request));
        assert_eq!(
            result.run,
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired: 9
            }
        );
        assert_eq!(mixed.state_digest(), reference.state_digest());
        let cpu = mixed.observe_cpu();
        assert_eq!(cpu.register(2), Some(0x4455_6687));
        assert_eq!(cpu.register(3), Some(0x4455_6687));
        assert_eq!(cpu.register(4), Some(0xffff_ffff_8011_2233));
        let expected = if coherency == 2 { &written } else { &initial };
        assert_eq!(
            mixed.observe_bytes(PhysicalAddress(0x3000), 8),
            Some(expected.as_slice())
        );
        let expected = if coherency == 2 { &initial } else { &[0; 8] };
        assert_eq!(
            mixed.observe_bytes(PhysicalAddress(0x3008), 8),
            Some(expected.as_slice())
        );
        assert_eq!(result.ir_retired, 9);
    }
}

#[test]
fn user_reverse_endian_retains_the_unsteered_fault_address() {
    use pinch64_core::TlbFault;

    // RE LW at $6004 misses on the original address, not the selected lane.
    let mut machine = load(USER | RE, 0x4000, true, &[0x8c22_0004, 0x3401_6000]);
    for (i, byte) in 0x4026_4000u32.to_be_bytes().into_iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(i as u32), byte)
            .unwrap();
    }
    assert_eq!(
        run(&mut machine, 2),
        RunReport {
            exit: ExecutionExit::TlbFaultDelivered {
                address: VirtualAddress(0x6004),
                access: Access::Load,
                fault: TlbFault::Miss,
            },
            retired: 1,
        }
    );
    assert_eq!(
        machine.observe_cpu().pc,
        VirtualAddress(0xffff_ffff_8000_0000)
    );
    assert_eq!(run(&mut machine, 1).retired, 1); // dmfc0 a2, BadVAddr
    assert_eq!(machine.observe_cpu().register(6), Some(0x6004));

    let mut machine = load(USER | RE, 0x4000, true, &[0x9422_0001, 0x3401_5000]);
    assert_eq!(
        run(&mut machine, 2),
        RunReport {
            exit: ExecutionExit::AddressErrorDelivered {
                address: VirtualAddress(0x5001),
                access: Access::Load,
            },
            retired: 1,
        }
    );
    assert_eq!(run(&mut machine, 4).retired, 4);
    assert_eq!(machine.observe_cpu().register(6), Some(0x5001));
}

#[test]
fn user_reverse_endian_linked_accesses_use_the_same_lanes_as_plain_accesses() {
    let program = [
        0xe02c_0000,
        0x3401_5000, // sc t4, 0(at) with LLBit clear; ori at, zero, $5000
        0,
        0xc024_0000, // nop; ll a0, 0(at)
        0xe024_0010,
        0x2484_0001, // sc a0, 16(at); addiu a0, a0, 1
        0xd028_0008,
        0x8c27_0010, // lld t0, 8(at); lw a3, 16(at)
        0xf028_0020,
        0x6508_0001, // scd t0, 32(at); daddiu t0, t0, 1
        0,
        0xdc29_0020, // nop; ld t1, 32(at)
    ];
    // Pinned Nemu ReLinkedLoadStore uses separate load and store lines in
    // both cache modes. The endian lane changes a word's address, not its bits.
    for coherency in [2, 3] {
        let mut machine = load_with_coherency(USER | RE | 0x20, 0x4000, true, coherency, &program);
        for (i, byte) in [
            0xaa, 0xbb, 0xcc, 0xdd, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12,
        ]
        .into_iter()
        .enumerate()
        {
            machine
                .record_test_write(PhysicalAddress(0x3000 + i as u32), byte)
                .unwrap();
        }
        let linked = run(&mut machine, 4);
        assert_eq!(
            linked,
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 4
            }
        );
        assert_eq!(machine.observe_cpu().register(12), Some(0));
        assert_eq!(machine.observe_cpu().register(4), Some(0x0102_0304));
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&machine.snapshot());
        let expected = RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 8,
        };
        assert_eq!(run(&mut machine, 8), expected);
        let result = mixed.run_integer_ir(RunRequest {
            instruction_budget: 8,
            stop_at: None,
            event_at: None,
        });
        assert_eq!(result.run, expected);
        assert_eq!(result.ir_retired, 8);
        assert_eq!(mixed.state_digest(), machine.state_digest());
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(4), Some(1));
        assert_eq!(cpu.register(7), Some(0x0102_0305));
        assert_eq!(cpu.register(8), Some(1));
        assert_eq!(cpu.register(9), Some(0x0506_0708_090a_0b0d));
        assert_eq!(
            machine.observe_word(PhysicalAddress(0x3004)),
            Some(0x0102_0304)
        );
        assert_eq!(machine.observe_word(PhysicalAddress(0x3010)), Some(0));
        let written = if coherency == 2 {
            [0x0102_0305, 0x0506_0708, 0x090a_0b0d]
        } else {
            [0; 3]
        };
        assert_eq!(
            [0x3014, 0x3020, 0x3024]
                .map(|address| machine.observe_word(PhysicalAddress(address)).unwrap()),
            written,
        );
    }
}

#[test]
fn user_reverse_endian_partial_transfers_match_the_pinned_lane_results() {
    let mut program = [
        0x3401_5000, // ori at, zero, $5000
        0x3c02_00ef, // lui v0, $ef
        0x3442_0102, // ori v0, v0, $102
        0x3443_0000, // ori v1, v0, 0
        0xdc24_0008, // ld a0, 8(at)
        0x3485_0000, // ori a1, a0, 0
        0x8822_0001, // lwl v0, 1(at)
        0x9823_0002, // lwr v1, 2(at)
        0x6824_0003, // ldl a0, 3(at)
        0x6c25_0004, // ldr a1, 4(at)
        0x8c26_0014, // lw a2, $14(at), physical offset $10
        0xdc27_0018, // ld a3, $18(at)
        0xa826_0021, // swl a2, $21(at)
        0xb826_0029, // swr a2, $29(at)
        0xb027_0033, // sdl a3, $33(at)
        0xb427_003c, // sdr a3, $3c(at)
        0xdc28_0020, // ld t0, $20(at)
        0xdc29_0028, // ld t1, $28(at)
        0xdc2a_0030, // ld t2, $30(at)
        0xdc2b_0038, // ld t3, $38(at)
    ];
    for pair in program.as_chunks_mut::<2>().0 {
        pair.swap(0, 1);
    }
    let initial = [
        0x0807_0605_0403_0201u64,
        0x1122_3344_5566_7788,
        0x5060_7080_0000_0000,
        0x1020_3040_5060_7080,
        0xaaaa_aaaa_aaaa_aaaa,
        0xaaaa_aaaa_aaaa_aaaa,
        0xaaaa_aaaa_aaaa_aaaa,
        0xaaaa_aaaa_aaaa_aaaa,
    ];
    for coherency in [2, 3] {
        let mut machine = load_with_coherency(USER | RE | 0x20, 0x4000, true, coherency, &program);
        for (i, byte) in initial.into_iter().flat_map(u64::to_be_bytes).enumerate() {
            machine
                .record_test_write(PhysicalAddress(0x3000 + i as u32), byte)
                .unwrap();
        }
        assert_eq!(
            run(&mut machine, program.len() as u64),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: program.len() as u64,
            }
        );
        let cpu = machine.observe_cpu();
        // From the independent pinned hardware offset matrices.
        for (reg, expected) in [
            (2, 0x0201_0102),
            (3, 0x00ef_0403),
            (4, 0x0403_0201_5566_7788),
            (5, 0x1122_3344_0807_0605),
            (8, 0xaaaa_aaaa_aaaa_5060),
            (9, 0xaaaa_aaaa_6070_80aa),
            (10, 0xaaaa_aaaa_1020_3040),
            (11, 0x5060_7080_aaaa_aaaa),
        ] {
            assert_eq!(cpu.register(reg), Some(expected), "r{reg}, C={coherency}");
        }
        let published = if coherency == 2 {
            0xaaaa_5060
        } else {
            0xaaaa_aaaa
        };
        assert_eq!(
            machine.observe_word(PhysicalAddress(0x3024)),
            Some(published)
        );
    }
}

#[test]
fn user_and_supervisor_routes_use_their_selected_tlb_segments() {
    // NEC Tables 5-1 and 5-2. All accepted entries use the same even PFN.
    for (status, target) in [
        (USER, 0x4000),
        (SUPERVISOR, 0xffff_ffff_c000_4000),
        (USER | 0x20, 0x0000_0001_0000_4000),
        (SUPERVISOR | 0x40, 0x4000_0001_0000_4000),
    ] {
        let mut machine = load(status, target, true, &[0x2402_002a, 0xad02_0000]);
        assert_eq!(
            run(&mut machine, 2),
            RunReport {
                exit: ExecutionExit::AddressErrorDelivered {
                    address: VirtualAddress(0xffff_ffff_a000_0000),
                    access: Access::Store,
                },
                retired: 1,
            }
        );
        assert_eq!(machine.observe_cpu().pc, GENERAL);
        assert_eq!(machine.observe_word(PhysicalAddress(0)), Some(0));
        assert_eq!(run(&mut machine, 4).retired, 4);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(2), Some(42));
        assert_eq!(cpu.register(3), Some(0x14));
        assert_eq!(cpu.register(4), Some(target + 4));
        assert_eq!(cpu.register(5), Some(u64::from(status | 2)));
        assert_eq!(cpu.register(6), Some(0xffff_ffff_a000_0000));
    }
}

#[test]
fn protected_fetch_precedes_tlb_and_refill_uses_the_faulting_address_mode() {
    let blocked = 0xffff_ffff_c000_4000;
    for ksu in [USER, RESERVED_KSU] {
        let mut user = load(ksu, blocked, true, &[0]);
        assert_eq!(
            run(&mut user, 1).exit,
            ExecutionExit::AddressErrorDelivered {
                address: VirtualAddress(blocked),
                access: Access::Fetch,
            }
        );
        assert_eq!(user.observe_cpu().pc, GENERAL);
    }

    for (status, target, vector) in [
        (USER | 0x80, 0x4000, 0xffff_ffff_8000_0000), // KX does not select the user vector
        (USER | 0x20, 0x0000_0001_0000_4000, 0xffff_ffff_8000_0080),
        (
            SUPERVISOR | 0x40,
            0x4000_0001_0000_4000,
            0xffff_ffff_8000_0080,
        ),
    ] {
        let mut machine = load(status, target, false, &[0]);
        assert_eq!(
            run(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::TlbFaultDelivered {
                    address: VirtualAddress(target),
                    access: Access::Fetch,
                    fault: pinch64_core::TlbFault::Miss,
                },
                retired: 0,
            }
        );
        assert_eq!(machine.observe_cpu().pc, VirtualAddress(vector));
    }
}

#[test]
fn cp0_gate_checks_cu0_before_operands_and_wide_moves() {
    for word in [
        0x4002_6000, // mfc0 v0, Status
        0x4022_7000, // dmfc0 v0, EPC
        0x4042_6000, // cfc0 v0, Status
        0x40c2_6000, // ctc0 v0, Status
        0x4102_0002, // bc0fl +2
        0x43ff_ffff, // unallocated CO function
        0xbd00_0000, // cache Index_Invalidate_I, 0(t0), protected operand
    ] {
        let mut machine = load(USER, 0x4000, true, &[word]);
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&machine.snapshot());
        let expected = RunReport {
            exit: ExecutionExit::Cop0UnusableDelivered,
            retired: 0,
        };
        assert_eq!(run(&mut machine, 1), expected);
        let attempted = mixed.run_integer_ir(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        });
        assert_eq!(attempted.run, expected);
        assert_eq!(attempted.ir_retired, 0);
        assert_eq!(mixed.state_digest(), machine.state_digest());
        assert_eq!(machine.observe_cpu().pc, GENERAL);
        assert_eq!(run(&mut machine, 4).retired, 4);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(2), Some(0));
        assert_eq!(cpu.register(3), Some(0x2c)); // CpU, CE=0
        assert_eq!(cpu.register(4), Some(0x4000));
        assert_eq!(cpu.register(5), Some(0x12)); // EXL restores handler access to COP0
        assert_eq!(cpu.register(6), Some(0)); // no operand address fault
    }

    let mut enabled = load(
        SUPERVISOR | 0x1000_0000,
        0x4000,
        true,
        &[0x4002_6000, 0x4025_7000],
    );
    assert_eq!(
        run(&mut enabled, 2),
        RunReport {
            exit: ExecutionExit::ReservedInstructionDelivered { word: 0x4025_7000 },
            retired: 1,
        }
    );
    assert_eq!(enabled.observe_cpu().register(2), Some(0x1000_0008));
}

#[test]
fn eret_preserves_the_live_cop0_usability_check() {
    const CU0: u32 = 1 << 28;
    for word in [0x4200_0018, 0x43ff_ffd8] {
        let pc = 0x4000;
        let mut reference = load(USER, pc, true, &[word]);
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&reference.snapshot());
        let result = mixed.run_integer_ir(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        });
        assert_eq!(result.run, run(&mut reference, 1));
        assert_eq!(
            result.run,
            RunReport {
                exit: ExecutionExit::Cop0UnusableDelivered,
                retired: 0,
            }
        );
        assert_eq!(result.ir_retired, 0);
        assert_eq!(mixed.state_digest(), reference.state_digest());
        assert_eq!(mixed.observe_cpu().pc, GENERAL);
        assert_eq!(run(&mut mixed, 3).retired, 3);
        assert_eq!(mixed.observe_cpu().register(3), Some(0x2c));
        assert_eq!(mixed.observe_cpu().register(4), Some(pc));
        assert_eq!(mixed.observe_cpu().register(5), Some(u64::from(USER | 2)));

        // EPC was set to the user entry by setup. Explicitly usable COP0
        // redirects there in one retirement and never fetches its successor.
        let mut enabled = load(USER | CU0, pc, true, &[word, 0xffff_ffff]);
        let result = enabled.run_integer_ir(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        });
        assert_eq!(
            result.run,
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 1
            }
        );
        assert_eq!(result.ir_retired, 1);
        assert_eq!(enabled.observe_cpu().pc, VirtualAddress(pc));
        assert_eq!(enabled.observe_cpu().delay_slot, None);
    }
}

#[test]
fn exception_handler_can_update_epc_and_eret_restores_user_mode() {
    let mut machine = load(USER, 0x4000, true, &[0x0000_000c, 0x4002_6000]);
    for (offset, word) in [
        (0x190, 0x2484_0004_u32), // addiu a0, a0, 4
        (0x194, 0x40a4_7000),     // dmtc0 a0, EPC
        (0x198, 0x4200_0018),     // eret
    ] {
        for (index, byte) in word.to_be_bytes().into_iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(offset + index as u32), byte)
                .unwrap();
        }
    }
    assert_eq!(
        run(&mut machine, 1).exit,
        ExecutionExit::SoftwareExceptionDelivered {
            exception: pinch64_core::SoftwareException::Syscall,
        }
    );
    assert_eq!(machine.observe_cpu().pc, GENERAL);
    let handler = machine.snapshot();
    for _ in 0..2 {
        assert_eq!(run(&mut machine, 7).retired, 7);
        assert_eq!(machine.observe_cpu().pc, VirtualAddress(0x4004));
        assert_eq!(
            run(&mut machine, 1).exit,
            ExecutionExit::Cop0UnusableDelivered
        );
        assert_eq!(machine.observe_cpu().pc, GENERAL);
        machine.restore(&handler);
    }
}

#[test]
fn cop0_unusable_does_not_capture_the_rejected_transfer_source() {
    let mut machine = load(USER, 0x4000, true, &[0x4088_3800]); // mtc0 t0, COP0 7
    let read_latch = 0x4022_3800_u32; // dmfc0 v0, COP0 7
    for (offset, byte) in read_latch.to_be_bytes().into_iter().enumerate() {
        machine
            .record_test_write(PhysicalAddress(0x180 + offset as u32), byte)
            .unwrap();
    }
    assert_eq!(
        run(&mut machine, 1),
        RunReport {
            exit: ExecutionExit::Cop0UnusableDelivered,
            retired: 0,
        }
    );
    assert_eq!(run(&mut machine, 1).retired, 1);
    // The last accepted transfer wrote Status with user KSU and EXL.
    assert_eq!(machine.observe_cpu().register(2), Some(0x12));
}

#[test]
fn documented_doubleword_restrictions_depend_on_the_effective_address_mode() {
    for word in [
        0x6402_002a, // daddiu v0, zero, 42
        0x6002_002a, // daddi v0, zero, 42
        0x0000_102c, // dadd v0, zero, zero
        0x0000_102d, // daddu v0, zero, zero
        0x0000_102e, // dsub v0, zero, zero
        0x0000_102f, // dsubu v0, zero, zero
        0x9d02_0000, // lwu v0, 0(t0)
        0x6902_0001, // ldl v0, 1(t0)
        0x6d02_0001, // ldr v0, 1(t0)
        0xb102_0001, // sdl v0, 1(t0)
        0xb502_0001, // sdr v0, 1(t0)
        0xdd02_0000, // ld v0, 0(t0)
        0xd102_0002, // lld v0, 2(t0): RI before the address check
        0xf102_0002, // scd v0, 2(t0): RI before the address check
        0xfd02_0000, // sd v0, 0(t0)
        0x000a_103c, // dsll32 v0, t2, 0
        0x4422_0000, // dmfc1 v0, f0
        0x4822_2800, // dmfc2 v0, $5
        0x48aa_3800, // dmtc2 t2, $7
    ] {
        let mut machine = load(USER | 0x6000_0000, 0x4000, true, &[word]);
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&machine.snapshot());
        let expected = RunReport {
            exit: ExecutionExit::ReservedInstructionDelivered { word },
            retired: 0,
        };
        assert_eq!(run(&mut machine, 1), expected);
        let report = mixed.run_integer_ir(RunRequest {
            instruction_budget: 1,
            stop_at: None,
            event_at: None,
        });
        assert_eq!(report.run, expected);
        assert_eq!(report.ir_retired, 0);
        assert_eq!(mixed.state_digest(), machine.state_digest());
    }
    let mut wide = load(USER | 0x20, 0x0000_0001_0000_4000, true, &[0x6402_002a]);
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&wide.snapshot());
    let report = mixed.run_integer_ir(RunRequest {
        stop_at: None,
        instruction_budget: 1,
        event_at: None,
    });
    assert_eq!(report.run, run(&mut wide, 1));
    assert_eq!(report.ir_retired, 1);
    assert_eq!(mixed.observe_cpu().register(2), Some(42));
    assert_eq!(mixed.state_digest(), wide.state_digest());

    // LDC1 and SDC1 address a doubleword without moving it through a GPR.
    let program = [0xd540_0100, 0xf540_0108];
    let mut user = load(USER | 0x2000_0000, 0x4000, true, &program);
    let source = 0x1234_5678_9abc_def0_u64.to_be_bytes();
    for (offset, byte) in source.into_iter().enumerate() {
        user.record_test_write(PhysicalAddress(0x2100 + offset as u32), byte)
            .unwrap();
    }
    assert_eq!(run(&mut user, 2).retired, 2);
    assert_eq!(
        user.observe_word(PhysicalAddress(0x2108)),
        Some(0x1234_5678)
    );
    assert_eq!(
        user.observe_word(PhysicalAddress(0x210c)),
        Some(0x9abc_def0)
    );
}

#[test]
fn doubleword_shift_in_a_restored_slot_uses_the_live_address_width() {
    const DSLL32: u32 = 0x000a_103c; // dsll32 v0, t2, 0
    const BRANCH: u32 = 0x1000_0002; // beq zero, zero, +2
    let pc = 0x4000;
    for (status, allowed) in [
        (USER, false),
        (USER | (1 << 5), true),
        (SUPERVISOR, false),
        (SUPERVISOR | (1 << 6), true),
    ] {
        let mut reference = load(status, pc, true, &[BRANCH, DSLL32, 0xffff_ffff, 0]);
        assert_eq!(run(&mut reference, 1).retired, 1);
        let pending = reference.observe_cpu();
        assert_eq!(pending.pc, VirtualAddress(pc + 4));
        assert!(pending.delay_slot.is_some());
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&reference.snapshot());
        let result = mixed.run_integer_ir(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        });
        assert_eq!(result.run, run(&mut reference, 1));
        assert_eq!(mixed.state_digest(), reference.state_digest());
        assert_eq!(mixed.observe_cpu().delay_slot, None);
        if allowed {
            assert_eq!(
                result.run,
                RunReport {
                    exit: ExecutionExit::BudgetExhausted,
                    retired: 1
                }
            );
            assert_eq!(result.ir_retired, 1);
            assert_eq!(mixed.observe_cpu().pc, VirtualAddress(pc + 12));
            assert_eq!(mixed.observe_cpu().register(2), Some(0x0000_4000_0000_0000));
        } else {
            assert_eq!(
                result.run,
                RunReport {
                    exit: ExecutionExit::ReservedInstructionDelivered { word: DSLL32 },
                    retired: 0,
                }
            );
            assert_eq!(result.ir_retired, 0);
            assert_eq!(mixed.observe_cpu().pc, GENERAL);
            assert_eq!(mixed.observe_cpu().time, pending.time);
            assert_eq!(mixed.observe_cpu().register(2), Some(0));
            assert_eq!(run(&mut mixed, 3).retired, 3);
            assert_eq!(mixed.observe_cpu().register(3), Some(0xffff_ffff_8000_0028));
            assert_eq!(mixed.observe_cpu().register(4), Some(pc));
            assert_eq!(mixed.observe_cpu().register(5), Some(u64::from(status | 2)));
        }
    }
}

#[test]
fn mixed_lwu_observes_user_and_supervisor_doubleword_restrictions() {
    const LWU: u32 = 0x9c91_0000; // lwu s1, 0(a0)
    for (status, allowed) in [
        (USER, false),
        (USER | (1 << 5), true), // UX
        (SUPERVISOR, false),
        (SUPERVISOR | (1 << 6), true), // SX
    ] {
        let mut reference = load(
            status,
            0x4000,
            true,
            &[
                0x3404_400c, // ori a0, zero, $400c
                0x8c90_0000, // lw s0, 0(a0)
                LWU,
                0x8910_4567, // source word
            ],
        );
        let mut ir = Machine::new(VirtualAddress(0));
        ir.restore(&reference.snapshot());
        let request = RunRequest {
            stop_at: None,
            instruction_budget: 2,
            event_at: None,
        };
        let before = ir.run_integer_ir(request);
        assert_eq!(before.run, run(&mut reference, 2));
        assert_eq!(ir.observe_cpu().register(16), Some(0xffff_ffff_8910_4567));
        let result = ir.run_integer_ir(RunRequest {
            instruction_budget: 1,
            ..request
        });
        assert_eq!(result.run, run(&mut reference, 1));
        if allowed {
            assert_eq!(result.run.exit, ExecutionExit::BudgetExhausted);
            assert_eq!(ir.observe_cpu().register(17), Some(0x8910_4567));
        } else {
            assert_eq!(
                result.run,
                RunReport {
                    exit: ExecutionExit::ReservedInstructionDelivered { word: LWU },
                    retired: 0,
                }
            );
            assert_eq!(ir.observe_cpu().pc, GENERAL);
            assert_eq!(ir.observe_cpu().register(17), Some(0));
        }
        assert_eq!(ir.state_digest(), reference.state_digest());
        assert_eq!(before.ir_retired, 2);
        assert_eq!(result.ir_retired, u64::from(allowed));
    }
}

#[test]
fn mixed_cop0_reads_preserve_privilege_order_and_wide_status() {
    // NEC §§6.3.5, 6.4.12–13. The pinned VR4300 move tests distinguish
    // MFC0 sign extension from DMFC0 zero extension of the 32-bit Status.
    const MFC: u32 = 0x4002_6000;
    const DMFC: u32 = 0x4027_6000;
    const MALFORMED: u32 = 0x4002_6001; // MFC0 with a nonzero reserved bit.
    const WIDE_CONFIG: u32 = 0x4027_8000; // Unqualified DMFC0 Config.
    const CU0: u32 = 1 << 28;
    const CU3: u32 = 1 << 31;
    for (status, word, exit, result) in [
        (USER, MFC, ExecutionExit::Cop0UnusableDelivered, None),
        (
            RESERVED_KSU,
            MFC,
            ExecutionExit::Cop0UnusableDelivered,
            None,
        ),
        (
            RESERVED_KSU | CU0 | (1 << 6), // SX does not enable DMFC0.
            DMFC,
            ExecutionExit::ReservedInstructionDelivered { word: DMFC },
            None,
        ),
        (
            RESERVED_KSU | CU0 | (1 << 5),
            DMFC,
            ExecutionExit::BudgetExhausted,
            Some(0x1000_0038),
        ),
        (USER, DMFC, ExecutionExit::Cop0UnusableDelivered, None),
        (
            USER | CU0,
            DMFC,
            ExecutionExit::ReservedInstructionDelivered { word: DMFC },
            None,
        ),
        (
            USER | CU0 | CU3,
            MFC,
            ExecutionExit::BudgetExhausted,
            Some(0xffff_ffff_9000_0010),
        ),
        (
            USER | CU0 | CU3 | (1 << 5), // UX enables DMFC0.
            DMFC,
            ExecutionExit::BudgetExhausted,
            Some(0x9000_0030),
        ),
        (
            USER | CU0,
            0x4000_6000, // mfc0 zero, Status
            ExecutionExit::BudgetExhausted,
            Some(0),
        ),
        (
            USER | CU0,
            MALFORMED,
            ExecutionExit::UnsupportedInstruction { word: MALFORMED },
            None,
        ),
        (
            USER | CU0 | (1 << 5),
            WIDE_CONFIG,
            ExecutionExit::UnsupportedInstruction { word: WIDE_CONFIG },
            None,
        ),
    ] {
        let program = [
            0x1000_0002, // beq zero, zero, +2
            word,        // COP0 transfer in the live slot
            0x0000_000d, // skipped break
            0,
        ];
        let mut reference = load(status, 0x4000, true, &program);
        assert_eq!(run(&mut reference, 1).exit, ExecutionExit::BudgetExhausted);
        let before = reference.state_digest();
        let mut ir = Machine::new(VirtualAddress(0));
        ir.restore(&reference.snapshot());
        let outcome = ir.run_integer_ir(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        });
        assert_eq!(outcome.run, run(&mut reference, 1));
        assert_eq!(outcome.run.exit, exit);
        let register = ((word >> 16) & 31) as u8;
        assert_eq!(
            ir.observe_cpu().register(register),
            Some(result.unwrap_or(0))
        );
        match exit {
            ExecutionExit::BudgetExhausted => {
                assert_eq!(ir.observe_cpu().pc, VirtualAddress(0x400c));
                assert_eq!(ir.observe_cpu().delay_slot, None);
            }
            ExecutionExit::UnsupportedInstruction { .. } => assert_eq!(ir.state_digest(), before),
            _ => {
                assert_eq!(ir.observe_cpu().pc, GENERAL);
                assert_eq!(ir.observe_cpu().delay_slot, None);
                assert_eq!(run(&mut reference, 2).retired, 2);
                let handler = ir.run_integer_ir(RunRequest {
                    stop_at: None,
                    instruction_budget: 2,
                    event_at: None,
                });
                assert_eq!(handler.run.exit, ExecutionExit::BudgetExhausted);
                assert_eq!(handler.ir_retired, 2);
                let cpu = ir.observe_cpu();
                assert_eq!(cpu.register(4), Some(0x4000));
                let code = if exit == ExecutionExit::Cop0UnusableDelivered {
                    11
                } else {
                    10
                };
                assert_eq!(cpu.register(3), Some(0xffff_ffff_8000_0000 | (code << 2)));
            }
        }
        assert_eq!(ir.state_digest(), reference.state_digest());
        assert_eq!(outcome.ir_retired, u64::from(result.is_some()));
    }
}
