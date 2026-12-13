// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, TlbFault,
    VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_a000_0000;
const EVEN: u64 = 0x0040_2000;
const ODD: u64 = 0x0040_3000;
const INDEX: u32 = 0;
const RANDOM: u32 = 1;
const ENTRY_LO0: u32 = 2;
const ENTRY_LO1: u32 = 3;
const PAGE_MASK: u32 = 5;
const WIRED: u32 = 6;
const ENTRY_HI: u32 = 10;
const TLBR: u32 = 0x4200_0001;
const TLBWI: u32 = 0x4200_0002;
const TLBWR: u32 = 0x4200_0006;
const TLBP: u32 = 0x4200_0008;

fn mtc0(program: &mut Vec<u32>, register: u32, value: u32) {
    program.extend([
        0x3c08_0000 | (value >> 16),    // lui t0, upper
        0x3508_0000 | (value & 0xffff), // ori t0, t0, lower
        0x4088_0000 | (register << 11), // mtc0 t0, register
    ]);
}

fn mfc0(target: u32, register: u32) -> u32 {
    0x4000_0000 | (target << 16) | (register << 11)
}

// NEC U10504EJ7V0UM00 §5.3–5.4 and TLB instructions. Tests from
// nemu64-test 9a8b9f7d src/tests/tlb/mod.rs resolve masks and probe behavior.
fn write_pair(program: &mut Vec<u32>, index: u32, mask: u32, hi: u32, lo0: u32, lo1: u32) {
    for (register, value) in [
        (INDEX, index),
        (PAGE_MASK, mask),
        (ENTRY_HI, hi),
        (ENTRY_LO0, lo0),
        (ENTRY_LO1, lo1),
    ] {
        mtc0(program, register, value);
    }
    program.extend([0, 0, TLBWI, 0, 0]);
}

fn load(program: &[u32], mapped_code: &[u32]) -> Machine {
    let mut image = vec![0; 0x4000];
    for (address, words) in [(0, program), (0x2000, mapped_code)] {
        for (dst, word) in image[address..]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(words)
        {
            *dst = word.to_be_bytes();
        }
    }
    image[0x3000..0x3004].copy_from_slice(&0x8142_5364u32.to_be_bytes());
    Machine::load_kernel_test_program(PhysicalAddress(0), VirtualAddress(ENTRY), &image).unwrap()
}

fn run(machine: &mut Machine, pc: Option<u64>, budget: u64) -> RunReport {
    machine.run(RunRequest {
        stop_at: pc.map(VirtualAddress),
        instruction_budget: budget,
        event_at: None,
    })
}

#[test]
fn indexed_page_pair_translates_fetch_and_data_through_the_same_bus() {
    let mut program = Vec::new();
    // ASID 0x31, even PFN 2, odd PFN 3, C=2, D=1, V=1. The
    // upper four staged PFN bits do not survive TLBWI.
    write_pair(&mut program, 0x3f, 0, 0x0040_2031, 0x3c00_0096, 0x3c00_00d6);
    let setup = program.len() as u64;
    program.extend([
        0x3c04_0040, // lui a0, $0040
        0x3484_2000, // ori a0, a0, $2000
        0x0080_0008, // jr a0
        0,           // nop
    ]);

    let mut machine = load(
        &program,
        &[
            0x3c05_0040, // lui a1, $0040
            0x34a5_3000, // ori a1, a1, $3000
            0x8ca2_0000, // lw v0, 0(a1)
            0xaca2_0004, // sw v0, 4(a1)
            0x8ca3_0004, // lw v1, 4(a1)
        ],
    );
    assert_eq!(
        run(&mut machine, Some(ENTRY + 4 * setup), setup),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: setup,
        }
    );
    let snapshot = machine.snapshot();
    let digest = machine.state_digest();
    for _ in 0..2 {
        assert_eq!(
            run(&mut machine, Some(EVEN + 20), 9),
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired: 9,
            }
        );
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(2), Some(0xffff_ffff_8142_5364));
        assert_eq!(cpu.register(3), Some(0xffff_ffff_8142_5364));
        assert_eq!(
            machine.observe_word(PhysicalAddress(0x3004)),
            Some(0x8142_5364)
        );
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        assert_eq!(machine.state_digest(), digest);
        assert_eq!(machine.observe_word(PhysicalAddress(0x3004)), Some(0));
    }
}

#[test]
fn indexed_read_and_probe_use_the_saved_page_mask_and_combined_global_bit() {
    for (lo1, expected) in [(0xd7, 31), (0xd6, 0xffff_ffff_8000_0000)] {
        let mut program = Vec::new();
        write_pair(
            &mut program,
            0x8000_003f,
            0x6000,
            0x0040_602a,
            0xfc00_0097,
            0x1800_0000 | lo1,
        );
        // The CO function ignores bits 24:6 for these operations.
        let ignored = 0x01ff_ffc0;
        let install = program.len() - 3;
        program[install] |= ignored;
        program.extend([mfc0(6, INDEX), mfc0(9, ENTRY_LO0), mfc0(10, ENTRY_LO1)]);
        // Overwrite the staging registers. Probe uses ASID 0x51 and a VPN
        // within the saved 16 KiB page pair, even if PageMask is now zero.
        mtc0(&mut program, PAGE_MASK, 0);
        mtc0(&mut program, ENTRY_LO0, 0);
        mtc0(&mut program, ENTRY_HI, 0x0040_4051);
        program.extend([0, 0, TLBP | ignored, 0, 0, mfc0(7, INDEX)]);
        mtc0(&mut program, INDEX, 31);
        program.extend([
            0,
            0,
            TLBR | ignored,
            0,
            0,
            mfc0(2, ENTRY_LO0),
            mfc0(3, ENTRY_LO1),
            mfc0(4, ENTRY_HI),
            mfc0(5, PAGE_MASK),
        ]);
        let mut machine = load(&program, &[]);
        let count = program.len() as u64;
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&machine.snapshot());
        let result = mixed.run_integer_ir(RunRequest {
            instruction_budget: count,
            stop_at: None,
            event_at: None,
        });
        assert_eq!(result.run, run(&mut machine, None, count));
        assert_eq!(
            result.run,
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: count,
            }
        );
        assert_eq!(mixed.state_digest(), machine.state_digest());
        let cpu = mixed.observe_cpu();
        assert_eq!(cpu.register(6), Some(0xffff_ffff_8000_003f));
        assert_eq!(cpu.register(7), Some(expected));
        assert_eq!(cpu.register(9), Some(0x3c00_0097));
        assert_eq!(cpu.register(10), Some(u64::from(0x1800_0000 | lo1)));
        assert_eq!(cpu.register(2), Some(if lo1 == 0xd7 { 0x97 } else { 0x96 }));
        assert_eq!(cpu.register(3), Some(lo1 as u64));
        assert_eq!(cpu.register(4), Some(0x0040_002a));
        assert_eq!(cpu.register(5), Some(0x6000));
        assert_eq!(result.ir_retired, count);
    }
}

#[test]
fn translation_checks_asid_and_page_permissions_before_bus_access() {
    for (lo1, asid, word, access, fault) in [
        (0xd6, 0x52, 0x8ca2_0000, Access::Load, Some(TlbFault::Miss)),
        (
            0xd4,
            0x31,
            0x8ca2_0000,
            Access::Load,
            Some(TlbFault::Invalid),
        ),
        (
            0xd2,
            0x31,
            0xaca0_0000,
            Access::Store,
            Some(TlbFault::Modification),
        ),
        (
            0xdc,
            0x31,
            0xbcb5_0000,
            Access::Load,
            Some(TlbFault::Invalid),
        ), // CACHE on an invalid page
        (
            0xda,
            0x31,
            0xaca0_0000,
            Access::Store,
            Some(TlbFault::Modification),
        ), // cached read-only
        (0x11e, 0x31, 0x8ca2_0000, Access::Load, None), // Cached PFN 4 beyond RAM
    ] {
        let mut program = Vec::new();
        write_pair(&mut program, 31, 0, 0x0040_2031, 0x96, lo1);
        mtc0(&mut program, ENTRY_HI, 0x0040_2000 | asid);
        program.extend([0x3c05_0040, 0x34a5_3000]); // a1 = odd virtual address
        let setup = program.len() as u64;
        program.push(word);
        let mut machine = load(&program, &[]);
        assert_eq!(
            run(&mut machine, Some(ENTRY + setup * 4), setup).retired,
            setup
        );
        let digest = machine.state_digest();
        let cpu = machine.observe_cpu();
        let address = VirtualAddress(ODD);
        let exit = match fault {
            Some(fault) => ExecutionExit::TlbFaultDelivered {
                address,
                access,
                fault,
            },
            None => ExecutionExit::UnsupportedAddress { address, access },
        };
        assert_eq!(run(&mut machine, None, 1), RunReport { exit, retired: 0 });
        assert_eq!(machine.observe_cpu().registers(), cpu.registers());
        assert_eq!(
            machine.observe_word(PhysicalAddress(0x3000)),
            Some(0x8142_5364)
        );
        if fault.is_none() {
            assert_eq!(machine.state_digest(), digest);
        }
    }
}

#[test]
fn global_large_page_selects_the_odd_pfn_and_ignores_its_offset_bits() {
    let mut program = Vec::new();
    // The even half is invalid but sets G. The odd half has C=2, V=1, G=1.
    // For 16 KiB pages PFN 3 contributes no base bits, so the virtual
    // address's page offset 0x3000 reaches physical 0x3000.
    write_pair(&mut program, 5, 0x6000, 0x0040_6031, 0x51, 0xd3);
    mtc0(&mut program, ENTRY_HI, 0x99);
    program.extend([
        0x3c05_0040, // lui a1, $0040
        0x34a5_7000, // ori a1, a1, $7000
        0x8ca2_0000, // lw v0, 0(a1)
    ]);
    let count = program.len() as u64;
    let mut machine = load(&program, &[]);
    assert_eq!(
        run(&mut machine, None, count),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: count
        }
    );
    assert_eq!(
        machine.observe_cpu().register(2),
        Some(0xffff_ffff_8142_5364)
    );
}

#[test]
fn tlb_install_takes_the_high_bit_of_each_mask_pair_and_retains_raw_staging() {
    // Pinned nemu64-test TLBWriteReadPageMask and TLBWriteReadBackEntry.
    for (raw, installed, vpn) in [
        (0x0000_2000, 0x0000_0000, 0x01ff_e031),
        (0x0000_4000, 0x0000_6000, 0x01ff_8031),
        (0x0000_e000, 0x0000_6000, 0x01ff_8031),
        (0x0001_c000, 0x0001_e000, 0x01fe_0031),
        (0x017f_c000, 0x01ff_e000, 0x0000_0031),
    ] {
        let mut program = Vec::new();
        write_pair(&mut program, 6, raw, 0x01ff_e031, 0x96, 0xd6);
        program.extend([
            mfc0(2, PAGE_MASK),
            TLBR,
            0,
            0,
            mfc0(3, PAGE_MASK),
            mfc0(4, ENTRY_HI),
        ]);
        let mut machine = load(&program, &[]);
        let retired = program.len() as u64;
        assert_eq!(
            run(&mut machine, Some(ENTRY + 4 * retired), retired),
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired,
            }
        );
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(2), Some(u64::from(raw)));
        assert_eq!(cpu.register(3), Some(installed), "raw PageMask {raw:#x}");
        assert_eq!(cpu.register(4), Some(vpn), "raw PageMask {raw:#x}");
    }
}

#[test]
fn noncontiguous_mask_round_trips_but_a_matching_load_stops_before_effects() {
    // Pinned nemu64-test TLBWriteReadPageMask and TLBWriteReadBackEntry.
    for (operation, raw, installed, hi) in [
        (TLBWI, 0x0001_0000, 0x0001_8000, 0x01fe_6031),
        (TLBWR, 0x007f_2000, 0x007f_8000, 0x0180_6031),
    ] {
        let mut program = Vec::new();
        mtc0(&mut program, WIRED, 31); // only slot 31 is eligible for TLBWR
        write_pair(&mut program, 31, raw, 0x01ff_e031, 0x3fff_ffff, 0x3fff_ffff);
        let install = program.len() - 3;
        program[install] = operation;
        program.extend([
            mfc0(2, PAGE_MASK),
            TLBR,
            0,
            0,
            mfc0(3, PAGE_MASK),
            mfc0(4, ENTRY_HI),
            mfc0(5, ENTRY_LO0),
            mfc0(6, ENTRY_LO1),
            0x3c07_01ff, // lui a3, $01ff
            0x34e7_e000, // ori a3, a3, $e000
            0x8ce9_0000, // lw t1, 0(a3), matches the noncontiguous entry
        ]);
        let mut reference = load(&program, &[]);
        let before = install as u64;
        assert_eq!(
            run(&mut reference, Some(ENTRY + 4 * before), before),
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired: before
            },
        );
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&reference.snapshot());
        let remaining = program.len() as u64 - 1 - before;
        let fault_pc = ENTRY + (program.len() as u64 - 1) * 4;
        let reached = RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: remaining,
        };
        assert_eq!(run(&mut reference, Some(fault_pc), remaining), reached);
        let outcome = mixed.run_integer_ir(RunRequest {
            instruction_budget: remaining,
            stop_at: Some(VirtualAddress(fault_pc)),
            event_at: None,
        });
        assert_eq!(outcome.run, reached);
        assert_eq!(outcome.ir_retired, remaining);
        let cpu = mixed.observe_cpu();
        assert_eq!(
            [2, 3, 4, 5, 6].map(|r| cpu.register(r).unwrap()),
            [u64::from(raw), installed, hi, 0x03ff_ffff, 0x03ff_ffff],
        );
        let digest = reference.state_digest();
        assert_eq!(mixed.state_digest(), digest);
        let stop = RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(0x01ff_e000),
                access: Access::Load,
            },
            retired: 0,
        };
        assert_eq!(run(&mut reference, None, 1), stop);
        assert_eq!(
            mixed
                .run_integer_ir(RunRequest {
                    instruction_budget: 1,
                    stop_at: None,
                    event_at: None,
                })
                .run,
            stop
        );
        assert_eq!(reference.state_digest(), digest);
        assert_eq!(mixed.state_digest(), digest);
    }
}

#[test]
fn matching_noncontiguous_mask_stops_in_any_slot_even_with_two_canonical_matches() {
    let address = VirtualAddress(EVEN);
    let load_word = 0x8c82_0000; // lw v0, 0(a0)
    for noncontiguous in [0, 1, 2] {
        let mut program = Vec::new();
        for index in 0..3 {
            let mask = if index == noncontiguous { 0x10000 } else { 0 };
            write_pair(&mut program, index, mask, 0x0040_2031, 0x96, 0xd6);
        }
        program.extend([0x3c04_0040, 0x3484_2000, load_word]);
        let mut machine = load(&program, &[]);
        let setup = program.len() as u64 - 1;
        assert_eq!(
            run(&mut machine, Some(ENTRY + 4 * setup), setup).retired,
            setup
        );
        let digest = machine.state_digest();
        assert_eq!(
            run(&mut machine, None, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address,
                    access: Access::Load
                },
                retired: 0,
            },
            "noncontiguous entry at index {noncontiguous}",
        );
        assert_eq!(machine.state_digest(), digest);
    }
}

#[test]
fn paired_mask_normalization_applies_to_indexed_and_random_translation() {
    for operation in [TLBWI, TLBWR] {
        let mut program = Vec::new();
        mtc0(&mut program, WIRED, 31); // only slot 31 is eligible for TLBWR
        let index = if operation == TLBWI { 9 } else { 31 };
        // Both PFNs normalize to physical zero. Only the odd entry is writable.
        write_pair(&mut program, 9, 0x4000, 0x0040_6031, 0x52, 0xd6);
        let install = program.len() - 3;
        program[install] = operation;
        program.extend([
            TLBP,
            0,
            0,
            mfc0(6, INDEX),
            0x3c04_0040,
            0x3484_2000,
            0x0080_0008, // jump through the normalized even 16 KiB page
            0,
        ]);
        let mut machine = load(
            &program,
            &[
                0x3c05_0040,
                0x34a5_5020, // odd page with physical offset 0x1020
                0x8ca2_0000,
                0xaca2_0004,
                0xac82_0004, // store through the read-only even entry
            ],
        );
        for (offset, byte) in [0x42, 0x1a, 0x75, 0xb6].into_iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(0x1020 + offset as u32), byte)
                .unwrap();
        }
        let before = install as u64;
        assert_eq!(
            run(&mut machine, Some(ENTRY + 4 * before), before),
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired: before
            }
        );
        let boundary = machine.snapshot();
        let remaining = program.len() as u64 - before + 4;
        let mut final_digest = None;
        for _ in 0..2 {
            machine.restore(&boundary);
            assert_eq!(
                run(&mut machine, Some(EVEN + 16), remaining),
                RunReport {
                    exit: ExecutionExit::ReachedPc,
                    retired: remaining
                }
            );
            assert_eq!(machine.observe_cpu().register(6), Some(index));
            assert_eq!(machine.observe_cpu().register(2), Some(0x421a_75b6));
            assert_eq!(
                machine.observe_word(PhysicalAddress(0x1024)),
                Some(0x421a_75b6)
            );
            assert_eq!(
                run(&mut machine, None, 1),
                RunReport {
                    exit: ExecutionExit::TlbFaultDelivered {
                        address: VirtualAddress(EVEN + 4),
                        access: Access::Store,
                        fault: TlbFault::Modification,
                    },
                    retired: 0,
                }
            );
            assert_eq!(
                machine.observe_word(PhysicalAddress(0x2004)),
                Some(0x34a5_5020)
            );
            let digest = machine.state_digest();
            assert_eq!(*final_digest.get_or_insert(digest), digest);
        }
    }
}

#[test]
fn uncovered_indexed_operations_preserve_staged_and_installed_state() {
    let mut noncontiguous = Vec::new();
    write_pair(&mut noncontiguous, 0, 0x10000, 0x0040_2031, 0x96, 0xd6);
    noncontiguous.push(TLBP);
    let mut duplicates = Vec::new();
    for index in [0, 1] {
        write_pair(&mut duplicates, index, 0, 0x0040_2031, 0x96, 0xd6);
    }
    duplicates.push(TLBP);
    for (program, setup, word) in [
        (vec![TLBR], 0, TLBR), // no test entry installed at reset
        (noncontiguous, 20, TLBP),
        (duplicates, 40, TLBP),
    ] {
        let mut machine = load(&program, &[]);
        assert_eq!(
            run(&mut machine, Some(ENTRY + setup * 4), setup).retired,
            setup
        );
        let before = machine.state_digest();
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&machine.snapshot());
        let result = mixed.run_integer_ir(RunRequest {
            instruction_budget: 1,
            stop_at: None,
            event_at: None,
        });
        assert_eq!(result.run, run(&mut machine, None, 1));
        assert_eq!(
            result.run,
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word },
                retired: 0,
            }
        );
        assert_eq!(result.ir_retired, 0);
        assert_eq!(machine.state_digest(), before);
        assert_eq!(mixed.state_digest(), before);
    }
}

#[test]
fn wired_write_restarts_random_after_the_next_retirement_and_restores() {
    // NEC §5.4.2/4 and pinned nemu64-test RandomReadEarly.
    let mut program = vec![mfc0(2, RANDOM), mfc0(3, WIRED)];
    mtc0(&mut program, WIRED, 29);
    let pending = program.len() as u64;
    program.extend([
        mfc0(4, RANDOM), // old countdown from 31 after five retirements
        mfc0(5, RANDOM), // Wired reset takes effect after the preceding slot
        mfc0(6, RANDOM),
        mfc0(7, RANDOM), // Wired is an inclusive lower bound
        mfc0(9, RANDOM), // wraps when the previous value equals Wired
        mfc0(10, WIRED),
    ]);
    let mut machine = load(&program, &[]);
    assert_eq!(
        run(&mut machine, Some(ENTRY + 4 * pending), pending),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: pending
        }
    );
    let snapshot = machine.snapshot();
    let pending_digest = machine.state_digest();
    for _ in 0..2 {
        assert_eq!(
            run(&mut machine, Some(ENTRY + 4 * program.len() as u64), 6),
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired: 6
            }
        );
        let cpu = machine.observe_cpu();
        for (register, value) in [
            (2, 31),
            (3, 0),
            (4, 26),
            (5, 31),
            (6, 30),
            (7, 29),
            (9, 31),
            (10, 29),
        ] {
            assert_eq!(cpu.register(register), Some(value), "GPR {register}");
        }
        machine = Machine::new(VirtualAddress(0));
        machine.restore(&snapshot);
        assert_eq!(machine.state_digest(), pending_digest);
    }
}

#[test]
fn out_of_range_wired_uses_the_six_bit_counter_and_random_is_read_only() {
    // Pinned nemu64-test RandomDecrement and RandomMasking.
    let mut program = Vec::new();
    mtc0(&mut program, WIRED, u32::MAX);
    program.extend([0, 0, mfc0(2, RANDOM), mfc0(3, WIRED)]);
    // Random is 28 here. A write to Random consumes one normal slot.
    program.extend([0x4080_0800, mfc0(4, RANDOM)]);
    // After the read at 27, another 26 slots place Random at zero.
    program.extend([0; 26]);
    program.extend([mfc0(5, RANDOM), mfc0(6, RANDOM), mfc0(7, RANDOM)]);
    let mut machine = load(&program, &[]);
    let retired = program.len() as u64;
    assert_eq!(
        run(&mut machine, Some(ENTRY + 4 * retired), retired),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired
        }
    );
    let cpu = machine.observe_cpu();
    for (register, value) in [(2, 30), (3, 63), (4, 27), (5, 0), (6, 63), (7, 31)] {
        assert_eq!(cpu.register(register), Some(value), "GPR {register}");
    }

    // The Direct profile covers Random register values above 31 but has
    // no qualified TLBWR target when Random[5] is set.
    let before_tlbwr = retired - 2;
    program[before_tlbwr as usize] = TLBWR;
    let mut machine = load(&program, &[]);
    assert_eq!(
        run(&mut machine, Some(ENTRY + 4 * before_tlbwr), before_tlbwr),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: before_tlbwr
        }
    );
    let digest = machine.state_digest();
    assert_eq!(
        run(&mut machine, None, 1),
        RunReport {
            exit: ExecutionExit::UnsupportedInstruction { word: TLBWR },
            retired: 0
        }
    );
    assert_eq!(machine.state_digest(), digest);
}

#[test]
fn doubleword_random_and_wired_reads_preserve_the_countdown_and_write_latch() {
    // Use the same countdown and read-only Random as the word probes
    // above. The wide source to Random must still reach the COP0 latch.
    let program = [
        0x3408_003f, // ori t0, zero, 63
        0x4088_3000, // mtc0 t0, Wired
        0x4029_0800, // dmfc0 t1, Random (before the reset)
        0x402a_3000, // dmfc0 t2, Wired
        0x0008_583c, // dsll32 t3, t0, 0
        0x40ab_0800, // dmtc0 t3, Random
        0x402c_0800, // dmfc0 t4, Random
        0x402d_3800, // dmfc0 t5, $7
    ];
    let mut machine = load(&program, &[]);
    let count = program.len() as u64;
    assert_eq!(
        run(&mut machine, None, count),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: count,
        }
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.time.ticks(), count);
    assert_eq!(cpu.register(9), Some(29));
    assert_eq!(cpu.register(10), Some(63));
    assert_eq!(cpu.register(12), Some(28));
    assert_eq!(cpu.register(13), Some(63 << 32));
}

#[test]
fn random_write_uses_the_slot_above_wired_entries_and_the_indexed_install_masks() {
    // The pre-instruction Random position for TLBWR is 30 on the nominal
    // reference clock. The pre-existing slot 0 is wired and stays mapped.
    let mut program = Vec::new();
    write_pair(&mut program, 0, 0, 0x0060_0031, 0x96, 0xd6);
    mtc0(&mut program, ENTRY_HI, (EVEN as u32) | 0x31);
    mtc0(&mut program, ENTRY_LO0, 0x3c00_0096);
    mtc0(&mut program, ENTRY_LO1, 0x3c00_00d6);
    mtc0(&mut program, WIRED, 30);
    let before_write = program.len() as u64 + 2;
    program.extend([
        0,
        mfc0(2, RANDOM),
        TLBWR | 0x01ff_ffc0,
        0,
        0,
        mfc0(3, INDEX), // TLBWR leaves Index alone.
        TLBP,
        0,
        0,
        mfc0(4, INDEX),
        TLBR,
        0,
        0,
        mfc0(5, ENTRY_LO1),
        0x3c06_0040, // lui a2, $0040
        0x34c6_3000, // ori a2, a2, $3000
        0x8cc7_0000, // lw a3, 0(a2)
    ]);
    mtc0(&mut program, ENTRY_HI, 0x0060_0031);
    program.extend([0, 0, TLBP, 0, 0, mfc0(9, INDEX)]);
    let mut machine = load(&program, &[]);
    let retired = program.len() as u64;
    assert_eq!(
        run(&mut machine, Some(ENTRY + 4 * before_write), before_write).retired,
        before_write
    );
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&machine.snapshot());
    let remaining = retired - before_write;
    let end = ENTRY + 4 * retired;
    let result = mixed.run_integer_ir(RunRequest {
        instruction_budget: remaining,
        stop_at: Some(VirtualAddress(end)),
        event_at: None,
    });
    assert_eq!(result.run, run(&mut machine, Some(end), remaining));
    assert_eq!(
        result.run,
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: remaining
        }
    );
    assert_eq!(mixed.state_digest(), machine.state_digest());
    let cpu = mixed.observe_cpu();
    for (register, value) in [
        (2, 31),
        (3, 0),
        (4, 30),
        (5, 0xd6),
        (7, 0xffff_ffff_8142_5364),
        (9, 0),
    ] {
        assert_eq!(cpu.register(register), Some(value), "GPR {register}");
    }
    assert_eq!(result.ir_retired, remaining);
}

#[test]
fn mapped_aliases_keep_separate_dirty_lines_and_write_back_to_the_shared_physical_page() {
    // Pinned nemu64-test CacheLineIndexPtagConflict maps two 4 KiB
    // pages to one physical page. VA bit 12 selects distinct D-cache lines.
    for (lo0, lo1) in [(0xde, 0xde), (0xc6, 0xfe)] {
        let mut program = Vec::new();
        write_pair(&mut program, 0, 0, 0x0040_2031, lo0, lo1);
        program.extend([
            0x3c05_0040, // lui a1, $0040
            0x34a5_2000, // ori a1, a1, $2000 (first alias)
            0x3c09_a000, // lui t1, $a000
            0x3529_3000, // ori t1, t1, $3000 (backing physical page)
            0x8ca2_0000, // lw v0, 0(a1)
            0x8ca3_1000, // lw v1, $1000(a1)
            0x3406_1234, // ori a2, zero, $1234
            0xaca6_0000, // sw a2, 0(a1)
            0x3407_5678, // ori a3, zero, $5678
            0xaca7_1000, // sw a3, $1000(a1)
        ]);
        let first = program.len();
        program.extend([
            0xbcb5_0000, // cache Hit_Write_Back_Invalidate_D, 0(a1)
            0x8d26_0000, // lw a2, 0(t1)
            0xbcb5_1000, // cache Hit_Write_Back_Invalidate_D, $1000(a1)
            0x8d27_0000, // lw a3, 0(t1)
        ]);
        let mut machine = load(&program, &[]);
        assert_eq!(
            run(&mut machine, None, first as u64).exit,
            ExecutionExit::BudgetExhausted
        );
        assert_eq!(
            machine.observe_cpu().register(2),
            Some(0xffff_ffff_8142_5364)
        );
        assert_eq!(
            machine.observe_cpu().register(3),
            Some(0xffff_ffff_8142_5364)
        );
        assert_eq!(
            machine.observe_word(PhysicalAddress(0x3000)),
            Some(0x8142_5364)
        );
        let snapshot = machine.snapshot();
        let saved = machine.state_digest();
        for _ in 0..2 {
            assert_eq!(
                run(&mut machine, None, 4).exit,
                ExecutionExit::BudgetExhausted
            );
            assert_eq!(machine.observe_cpu().register(6), Some(0x1234));
            assert_eq!(machine.observe_cpu().register(7), Some(0x5678));
            assert_eq!(machine.observe_word(PhysicalAddress(0x3000)), Some(0x5678));
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&snapshot);
            assert_eq!(machine.state_digest(), saved);
        }
    }
}

#[test]
fn mapped_instruction_cache_keeps_an_uncached_patch_invisible_until_hit_invalidate() {
    let mut program = Vec::new();
    write_pair(&mut program, 0, 0, 0x0040_2031, 0x9e, 0xd6);
    program.extend([
        0x3c05_0040, // lui a1, $0040
        0x34a5_2000, // ori a1, a1, $2000 (mapped stub)
        0x3c09_a000, // lui t1, $a000
        0x3529_2000, // ori t1, t1, $2000 (uncached alias)
        0x00a0_f809, // jalr a1
        0,
        0x0040_1825, // or v1, v0, zero
        0x3c0a_3402, // lui t2, $3402
        0x354a_2222, // ori t2, t2, $2222
        0xad2a_0000, // sw t2, 0(t1)
        0x00a0_f809, // jalr a1
        0,
        0x0040_3025, // or a2, v0, zero
        0xbcb0_0000, // cache Hit_Invalidate_I, 0(a1)
        0x00a0_f809, // jalr a1
        0,
    ]);
    let mut machine = load(&program, &[0x3402_1111, 0x03e0_0008, 0]);
    let budget = (program.len() + 9) as u64;
    assert_eq!(
        run(&mut machine, None, budget),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: budget
        }
    );
    assert_eq!(machine.observe_cpu().register(3), Some(0x1111));
    assert_eq!(machine.observe_cpu().register(6), Some(0x1111));
    assert_eq!(machine.observe_cpu().register(2), Some(0x2222));
    assert_eq!(
        machine.observe_word(PhysicalAddress(0x2000)),
        Some(0x3402_2222)
    );
}

#[test]
fn uncached_mapped_index_operations_use_the_virtual_index_and_the_old_dirty_tag() {
    // The pinned split-page Nemu guest uses both index operations on C=2 TLB
    // mappings. Use aliases that share an index and name different RAM pages.
    let mut program = Vec::new();
    write_pair(&mut program, 0, 0, 0x0040_2031, 0x9f, 0);
    write_pair(&mut program, 1, 0, 0x0050_2031, 0xd3, 0); // read-only uncached alias
    program.extend([
        0x3c05_0040, // lui a1, $0040
        0x34a5_2000, // ori a1, a1, $2000 (cached code)
        0x3c07_0050, // lui a3, $0050
        0x34e7_2000, // ori a3, a3, $2000 (uncached index operand)
        0x00a0_f809, // jalr a1
        0,
        0x0040_1825, // or v1, v0, zero
        0x3c0a_3402, // lui t2, $3402
        0x354a_2222, // ori t2, t2, $2222
        0xacaa_0000, // sw t2, 0(a1), patch stays dirty in D-cache
    ]);
    let before = (program.len() + 3) as u64; // mapped stub retired three words
    program.extend([
        0xbce1_0000, // cache Index_Write_Back_Invalidate_D, 0(a3)
        0x00a0_f809, // jalr a1, I-cache still contains the original stub
        0,
        0x0040_3025, // or a2, v0, zero
        0xbce0_0000, // cache Index_Invalidate_I, 0(a3)
        0x00a0_f809, // jalr a1, reload the patched stub
        0,
    ]);
    let mut reference = load(&program, &[0x3402_1111, 0x03e0_0008, 0]);
    assert_eq!(
        run(&mut reference, None, before),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: before
        },
    );
    assert_eq!(
        reference.observe_word(PhysicalAddress(0x2000)),
        Some(0x3402_1111)
    );
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&reference.snapshot());
    let after = program.len() as u64 + 9 - before;
    let expected = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: after,
    };
    assert_eq!(run(&mut reference, None, after), expected);
    let outcome = mixed.run_integer_ir(RunRequest {
        stop_at: None,
        instruction_budget: after,
        event_at: None,
    });
    assert_eq!(outcome.run, expected);
    assert_eq!(outcome.ir_retired, after);
    assert_eq!(mixed.state_digest(), reference.state_digest());
    let cpu = mixed.observe_cpu();
    assert_eq!(
        [3, 6, 2].map(|r| cpu.register(r).unwrap()),
        [0x1111, 0x1111, 0x2222]
    );
    assert_eq!(
        mixed.observe_word(PhysicalAddress(0x2000)),
        Some(0x3402_2222)
    );
    assert_eq!(
        mixed.observe_word(PhysicalAddress(0x3000)),
        Some(0x8142_5364)
    );
}

#[test]
fn linked_mapped_store_uses_the_target_line_and_sync_does_not_publish_it() {
    // Pinned nemu64-test SCIgnoresLLAddr uses two cached TLB aliases of
    // one physical page. SC targets a different line from the LL.
    let mut program = Vec::new();
    write_pair(&mut program, 0, 0, 0x0040_2031, 0xde, 0xde);
    program.extend([
        0x3c05_0040, // lui a1, $0040
        0x34a5_2000, // ori a1, a1, $2000
        0x3c09_a000, // lui t1, $a000
        0x3529_3040, // ori t1, t1, $3040 (uncached SC destination)
        0x8ca0_1040, // lw zero, $1040(a1) (prime the conditional line)
        0xc0a2_0000, // ll v0, 0(a1)
        0x3403_5678, // ori v1, zero, $5678
        0xe0a3_1040, // sc v1, $1040(a1)
        0x0000_000f, // sync (must not write back the line)
        0x8d24_0000, // lw a0, 0(t1) (old RAM)
        0x8ca6_1040, // lw a2, $1040(a1) (cached result)
        0x4027_8800, // dmfc0 a3, LLAddr
        0xbcb9_1040, // cache Hit_Write_Back_D, $1040(a1)
        0x8d2a_0000, // lw t2, 0(t1) (new RAM)
    ]);
    let mut machine = load(&program, &[]);
    let budget = program.len() as u64;
    assert_eq!(
        run(&mut machine, None, budget),
        RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: budget
        }
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(0xffff_ffff_8142_5364));
    assert_eq!(cpu.register(3), Some(1));
    assert_eq!(cpu.register(4), Some(0));
    assert_eq!(cpu.register(6), Some(0x5678));
    assert_eq!(cpu.register(7), Some(0x300));
    assert_eq!(cpu.register(10), Some(0x5678));
    assert_eq!(
        machine.observe_word(PhysicalAddress(0x3000)),
        Some(0x8142_5364)
    );
}

#[test]
fn mapped_conditional_faults_take_priority_with_a_clear_link_bit() {
    for (lo1, word, fault) in [
        (0xda, 0xe0a2_0000, TlbFault::Modification), // cached read-only SC
        (0xd8, 0xf0a2_0000, TlbFault::Invalid),      // cached invalid SCD
    ] {
        let mut program = Vec::new();
        write_pair(&mut program, 0, 0, 0x0040_2031, 0xde, lo1);
        program.extend([
            0x3c05_0040, // lui a1, $0040
            0x34a5_3000, // ori a1, a1, $3000
            0x3402_1234, // ori v0, zero, $1234
            word,
        ]);
        let mut machine = load(&program, &[]);
        assert_eq!(
            run(&mut machine, None, (program.len() - 1) as u64).exit,
            ExecutionExit::BudgetExhausted
        );
        let checkpoint = machine.snapshot();
        let reference = run(&mut machine, None, 1);
        assert_eq!(
            reference,
            RunReport {
                exit: ExecutionExit::TlbFaultDelivered {
                    address: VirtualAddress(ODD),
                    access: Access::Store,
                    fault
                },
                retired: 0
            }
        );
        assert_eq!(machine.observe_cpu().register(2), Some(0x1234));
        assert_eq!(
            machine.observe_word(PhysicalAddress(0x3000)),
            Some(0x8142_5364)
        );
        let mut mixed = Machine::new(VirtualAddress(0));
        mixed.restore(&checkpoint);
        let report = mixed.run_integer_ir(RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        });
        assert_eq!(report.run, reference);
        assert_eq!(mixed.state_digest(), machine.state_digest());
    }
}

#[test]
fn icache_index_tag_operations_translate_without_requiring_write_permission() {
    let mut program = Vec::new();
    // The mapped page is cacheable and valid, with D clear. Index_Store_Tag
    // operates on cache metadata, not as a store to the mapped RAM page.
    write_pair(&mut program, 0, 0, 0x0040_2000, 0x0000_00da, 0);
    mtc0(&mut program, 28, 0x280);
    program.extend([
        0x3c05_0040, // lui a1, $0040
        0x34a5_2000, // ori a1, a1, $2000
        0xbca8_0000, // cache Index_Store_Tag_I, 0(a1)
        0xbca4_0000, // cache Index_Load_Tag_I, 0(a1)
        0,
        mfc0(2, 28),
        0x3c05_0060, // lui a1, $0060, no TLB mapping
        0xbca4_0000, // cache Index_Load_Tag_I, 0(a1)
    ]);
    let mut machine = load(&program, &[]);
    assert_eq!(
        run(&mut machine, None, program.len() as u64),
        RunReport {
            exit: ExecutionExit::TlbFaultDelivered {
                address: VirtualAddress(0x0060_0000),
                access: Access::Load,
                fault: TlbFault::Miss,
            },
            retired: program.len() as u64 - 1,
        }
    );
    assert_eq!(machine.observe_cpu().register(2), Some(0x280));
    assert_eq!(
        machine.observe_cpu().pc,
        VirtualAddress(0xffff_ffff_8000_0000)
    );
}

// nemu64-test 9a8b9f7d src/tests/tlb/mod.rs `EntryLo0 (masking 64bit)` and
// `EntryLo1 (masking 64bit)` write with DMTC0 and expect DMFC0 to return
// only bits 29:0, zero-extended, including for all-ones and high-word inputs.
#[test]
fn doubleword_entry_lo_moves_keep_the_low_thirty_bits_zero_extended() {
    let mut program = Vec::new();
    for (register, source, target) in [(ENTRY_LO0, 8, 10), (ENTRY_LO1, 9, 11)] {
        program.extend([
            0x2400_ffff | (source << 16), // addiu source, zero, -1
            0x40a0_0000 | (source << 16) | (register << 11), // dmtc0 source, register
            0x4020_0000 | (target << 16) | (register << 11), // dmfc0 target, register
        ]);
    }
    program.extend([
        0x3c0c_1234, // lui t4, $1234
        0x358c_5678, // ori t4, t4, $5678
        0x000c_603c, // dsll32 t4, t4, 0
        0x658c_0002, // daddiu t4, t4, 2: 0x12345678_00000002
        0x40ac_1000, // dmtc0 t4, EntryLo0
        0x402d_1000, // dmfc0 t5, EntryLo0
        mfc0(14, ENTRY_LO1),
        0x40ac_1800, // dmtc0 t4, EntryLo1
        0x402f_1800, // dmfc0 t7, EntryLo1
    ]);
    let count = program.len() as u64;
    let mut machine = load(&program, &[]);
    assert_eq!(
        run(&mut machine, None, count).exit,
        ExecutionExit::BudgetExhausted
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(10), Some(0x3fff_ffff));
    assert_eq!(cpu.register(11), Some(0x3fff_ffff));
    assert_eq!(cpu.register(12), Some(0x1234_5678_0000_0002));
    assert_eq!(cpu.register(13), Some(2));
    assert_eq!(cpu.register(15), Some(2));
    // MFC0 sign-extends the same 30-bit value, which has bit 31 clear.
    assert_eq!(cpu.register(14), Some(0x3fff_ffff));
}
