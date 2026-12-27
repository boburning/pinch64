// SPDX-License-Identifier: GPL-3.0-or-later

//! 32-bit addressing with an upper half that doesn't extend bit 31.
//!
//! nemu64-test 2084333b measures loads in every mode, kernel stores, a
//! kernel fetch and the user fault registers: `AddressErrorVsTlbMiss32`,
//! `AddressUpperBitsWithTlbEntry32`, `Privilege32UpperBitsTlbMatch`,
//! `Privilege32UserFaultFields` and `ExecuteTLBMappedNonCanonical32`.
//! Stores in the other modes and the fault registers outside KSU=2 are
//! inferred from those. The ERL stop marks an unmeasured case.

use pinch64_core::{
    Access, ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, TlbFault,
    VirtualAddress,
};

const KERNEL: u32 = 0;
const SUPERVISOR: u32 = 0x08;
const USER: u32 = 0x10;
const RESERVED_KSU: u32 = 0x18;
const LW: u32 = 0x8c82_0000; // lw v0, 0(a0)
const SW: u32 = 0xac83_0000; // sw v1, 0(a0)

const SETUP: u64 = 0xffff_ffff_a000_1000;
const CODE: u64 = 0x0010_0000;
const REFILL: u64 = 0xffff_ffff_8000_0000;
const GENERAL: u64 = 0xffff_ffff_8000_0180;

/// Map `CODE` to physical 0x2000 and `entry` to physical 0x3000, then enter
/// `program` at `pc` in the mode that `status` selects, with a0 = `address`.
fn enter(status: u32, pc: u64, entry: u64, address: u64, program: &[u32]) -> Machine {
    let setup = [
        0x3c08_a000,                   // lui t0, $a000
        0xdd09_0200,                   // ld t1, $200(t0)
        0x40a9_5000,                   // dmtc0 t1, EntryHi
        0x3409_0097,                   // ori t1, zero, PFN 2, uncached, D/V/G
        0x4089_1000,                   // mtc0 t1, EntryLo0
        0x4089_1800,                   // mtc0 t1, EntryLo1
        0x4200_0002,                   // tlbwi
        0x3409_0001,                   // ori t1, zero, 1
        0x4089_0000,                   // mtc0 t1, Index
        0xdd09_0208,                   // ld t1, $208(t0)
        0x40a9_5000,                   // dmtc0 t1, EntryHi
        0x3409_00d7,                   // ori t1, zero, PFN 3, uncached, D/V/G
        0x4089_1000,                   // mtc0 t1, EntryLo0
        0x4089_1800,                   // mtc0 t1, EntryLo1
        0x4200_0002,                   // tlbwi
        0xdd04_0210,                   // ld a0, $210(t0)
        0xdd09_0218,                   // ld t1, $218(t0)
        0x40a9_7000,                   // dmtc0 t1, EPC
        0x3403_5a5a,                   // ori v1, zero, $5a5a
        0x3409_0000 | (status | 0x02), // ori t1, zero, Status with EXL
        0x4089_6000,                   // mtc0 t1, Status
        0x4200_0018,                   // eret
    ];
    let handler = [
        0x4028_4000, // dmfc0 t0, BadVAddr
        0x4029_5000, // dmfc0 t1, EntryHi
        0x402a_2000, // dmfc0 t2, Context
        0x402b_a000, // dmfc0 t3, XContext
    ];
    let mut image = vec![0; 0x3010];
    for (offset, words) in [
        (0, &handler[..]),
        (0x180, &handler),
        (0x1000, &setup),
        (0x2000, program),
        (0x3000, &[0x1234_5678; 4]),
    ] {
        for (bytes, word) in image[offset..].as_chunks_mut::<4>().0.iter_mut().zip(words) {
            *bytes = word.to_be_bytes();
        }
    }
    for (offset, value) in [(0x200, CODE), (0x208, entry), (0x210, address), (0x218, pc)] {
        image[offset..offset + 8].copy_from_slice(&value.to_be_bytes());
    }
    let mut machine =
        Machine::load_kernel_test_program(PhysicalAddress(0), VirtualAddress(SETUP), &image)
            .unwrap();
    let retired = setup.len() as u64;
    assert_eq!(
        machine.run(RunRequest {
            instruction_budget: retired,
            stop_at: Some(VirtualAddress(pc)),
            event_at: None,
        }),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired,
        }
    );
    machine
}

fn step(count: u64) -> RunRequest {
    RunRequest {
        instruction_budget: count,
        stop_at: None,
        event_at: None,
    }
}

/// Run one instruction on the reference path and through integer IR.
fn step_both(machine: &mut Machine) -> RunReport {
    let mut mixed = Machine::new(VirtualAddress(0));
    mixed.restore(&machine.snapshot());
    let report = machine.run(step(1));
    assert_eq!(mixed.run_integer_ir(step(1)).run, report);
    assert_eq!(mixed.state_digest(), machine.state_digest());
    report
}

#[test]
fn a_clear_bit_31_reaches_the_tlb_with_any_upper_half() {
    for (status, entry, address) in [
        // The kernel and supervisor compare bits 63:62 and 39:13.
        (KERNEL, 0x0000_0001_0040_2000, 0x0000_0001_0040_2004),
        (KERNEL, 0xc000_00ff_0040_2000, 0xffff_ffff_0040_2004),
        (KERNEL, 0x0000_0078_0040_2000, 0x1234_5678_0040_2004),
        (KERNEL, 0x0000_0000_0040_2000, 0x2000_0100_0040_2004),
        (SUPERVISOR, 0x0000_0001_0040_2000, 0x0000_0001_0040_2004),
        (SUPERVISOR, 0xc000_00ff_0040_2000, 0xffff_ffff_0040_2004),
        (SUPERVISOR, 0x0000_0000_0040_2000, 0x2000_0100_0040_2004),
        // User mode compares the low word alone.
        (USER, 0x0040_2000, 0x0000_0001_0040_2004),
        (USER, 0x0040_2000, 0xffff_ffff_0040_2004),
        (USER, 0x0040_2000, 0x1234_5678_0040_2004),
        (RESERVED_KSU, 0x0040_2000, 0xffff_ffff_0040_2004),
    ] {
        let case = format!("status {status:#x}, address {address:#018x}");
        let mut machine = enter(status, CODE, entry, address, &[SW, LW]);
        for _ in 0..2 {
            assert_eq!(step_both(&mut machine).retired, 1, "{case}");
        }
        assert_eq!(machine.observe_cpu().pc, VirtualAddress(CODE + 8), "{case}");
        assert_eq!(machine.observe_cpu().register(2), Some(0x5a5a), "{case}");
        assert_eq!(
            [0x3000, 0x3004].map(|at| machine.observe_word(PhysicalAddress(at))),
            [Some(0x1234_5678), Some(0x5a5a)],
            "{case}"
        );
    }
}

#[test]
fn faults_describe_the_address_that_the_mode_uses() {
    const MISS: Option<TlbFault> = Some(TlbFault::Miss);
    // BadVAddr, EntryHi, Context and XContext after each fault.
    for (status, entry, address, fault, registers) in [
        (
            KERNEL,
            0x0040_2000,
            0xffff_ffff_0040_2004,
            MISS,
            [
                0xffff_ffff_0040_2004,
                0xc000_00ff_0040_2000,
                0x2010,
                0x1_ff80_2010,
            ],
        ),
        (
            SUPERVISOR,
            0x0040_2000,
            0x0000_0001_0040_2004,
            MISS,
            [
                0x0000_0001_0040_2004,
                0x0000_0001_0040_2000,
                0x2010,
                0x80_2010,
            ],
        ),
        (
            USER,
            0xc000_00ff_0040_2000,
            0xffff_ffff_0040_2004,
            MISS,
            [0x3fff_ff00_0040_2004, 0x0040_2000, 0x2010, 0x2010],
        ),
        (
            RESERVED_KSU,
            0x0000_0078_0040_2000,
            0x1234_5678_0040_2004,
            MISS,
            [0x1234_5600_0040_2004, 0x0040_2000, 0x2010, 0x2010],
        ),
        // Alignment comes before translation, even with a matching entry.
        (
            USER,
            0x0040_2000,
            0xffff_ffff_0040_2001,
            None,
            [0x3fff_ff00_0040_2001, 0x0040_2000, 0x2010, 0x2010],
        ),
        // A set bit 31 still needs its sign extension.
        (
            USER,
            0x8040_2000,
            0x0000_0000_8040_2000,
            None,
            [0x8040_2000, 0x8040_2000, 0x40_2010, 0x40_2010],
        ),
        (
            KERNEL,
            0x0000_0001_c040_2000,
            0x0000_0001_c040_2000,
            None,
            [
                0x0000_0001_c040_2000,
                0x0000_0001_c040_2000,
                0x60_2010,
                0xe0_2010,
            ],
        ),
        (
            SUPERVISOR,
            0xc040_2000,
            0x0000_0000_c040_2000,
            None,
            [0xc040_2000, 0xc040_2000, 0x60_2010, 0x60_2010],
        ),
    ] {
        for (word, access) in [(LW, Access::Load), (SW, Access::Store)] {
            let case = format!("status {status:#x}, address {address:#018x}, {access:?}");
            let mut machine = enter(status, CODE, entry, address, &[word]);
            let original = VirtualAddress(address);
            let (exit, vector) = match fault {
                Some(fault) => (
                    ExecutionExit::TlbFaultDelivered {
                        address: original,
                        access,
                        fault,
                    },
                    REFILL,
                ),
                None => (
                    ExecutionExit::AddressErrorDelivered {
                        address: original,
                        access,
                    },
                    GENERAL,
                ),
            };
            assert_eq!(
                step_both(&mut machine),
                RunReport { exit, retired: 0 },
                "{case}"
            );
            assert_eq!(machine.observe_cpu().pc, VirtualAddress(vector), "{case}");
            assert_eq!(machine.run(step(4)).retired, 4, "{case}");
            let cpu = machine.observe_cpu();
            assert_eq!(
                [8, 9, 10, 11].map(|register| cpu.register(register).unwrap()),
                registers,
                "{case}"
            );
        }
    }
}

#[test]
fn exception_level_selects_the_kernel_address() {
    // A user load misses, then the refill handler repeats it with EXL set.
    let address = 0xffff_ffff_0040_2004;
    for (entry, matches) in [
        (0xc000_00ff_0040_2000, true),
        (0x0000_0001_0040_2000, false),
    ] {
        let mut machine = enter(USER, CODE, entry, address, &[LW]);
        for (index, byte) in LW.to_be_bytes().into_iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(index as u32), byte)
                .unwrap();
        }
        assert_eq!(step_both(&mut machine).retired, 0);
        assert_eq!(machine.observe_cpu().pc, VirtualAddress(REFILL));
        assert_eq!(step_both(&mut machine).retired, u64::from(matches));
        if matches {
            assert_eq!(machine.observe_cpu().register(2), Some(0x1234_5678));
        } else {
            assert_eq!(machine.observe_cpu().pc, VirtualAddress(GENERAL));
            assert_eq!(machine.run(step(4)).retired, 4);
            let cpu = machine.observe_cpu();
            assert_eq!(cpu.register(8), Some(address));
            assert_eq!(cpu.register(9), Some(0xc000_00ff_0040_2000));
        }
    }
}

#[test]
fn kernel_code_runs_at_a_mapped_address_with_upper_bits() {
    let target = 0x0000_0001_0040_2000;
    let mut machine = enter(KERNEL, target, target, 0, &[]);
    for (offset, word) in [(0, 0x2402_0123_u32), (4, 0x0000_0000)] {
        for (index, byte) in word.to_be_bytes().into_iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(0x3000 + offset + index as u32), byte)
                .unwrap();
        }
    }
    for _ in 0..2 {
        assert_eq!(step_both(&mut machine).retired, 1);
    }
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(2), Some(0x123));
    assert_eq!(cpu.pc, VirtualAddress(target + 8));
}

#[test]
fn upper_bits_in_the_error_level_segment_stop_before_any_effect() {
    let address = 0x0000_0001_0000_3000;
    let mut machine = enter(
        KERNEL,
        0xffff_ffff_a000_2000,
        address,
        address,
        &[
            0x3409_0004, // ori t1, zero, ERL
            0x4089_6000, // mtc0 t1, Status
            LW,
        ],
    );
    assert_eq!(machine.run(step(2)).retired, 2);
    let before = machine.state_digest();
    assert_eq!(
        step_both(&mut machine),
        RunReport {
            exit: ExecutionExit::UnsupportedAddress {
                address: VirtualAddress(address),
                access: Access::Load,
            },
            retired: 0,
        }
    );
    assert_eq!(machine.state_digest(), before);
}
