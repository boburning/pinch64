// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    Access, ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, TlbFault,
    VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_a000_0000;
const EVEN: u64 = 0x0040_2000;
const ODD: u64 = 0x0040_3000;
const INDEX: u32 = 0;
const ENTRY_LO0: u32 = 2;
const ENTRY_LO1: u32 = 3;
const PAGE_MASK: u32 = 5;
const ENTRY_HI: u32 = 10;
const TLBR: u32 = 0x4200_0001;
const TLBWI: u32 = 0x4200_0002;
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
        program.extend([mfc0(6, INDEX), mfc0(9, ENTRY_LO0), mfc0(10, ENTRY_LO1)]);
        // Overwrite the staging registers. Probe uses ASID 0x51 and a VPN
        // within the saved 16 KiB page pair, even if PageMask is now zero.
        mtc0(&mut program, PAGE_MASK, 0);
        mtc0(&mut program, ENTRY_LO0, 0);
        mtc0(&mut program, ENTRY_HI, 0x0040_4051);
        program.extend([0, 0, TLBP, 0, 0, mfc0(7, INDEX)]);
        mtc0(&mut program, INDEX, 31);
        program.extend([
            0,
            0,
            TLBR,
            0,
            0,
            mfc0(2, ENTRY_LO0),
            mfc0(3, ENTRY_LO1),
            mfc0(4, ENTRY_HI),
            mfc0(5, PAGE_MASK),
        ]);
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
        assert_eq!(cpu.register(6), Some(0xffff_ffff_8000_003f));
        assert_eq!(cpu.register(7), Some(expected));
        assert_eq!(cpu.register(9), Some(0x3c00_0097));
        assert_eq!(cpu.register(10), Some(u64::from(0x1800_0000 | lo1)));
        assert_eq!(cpu.register(2), Some(if lo1 == 0xd7 { 0x97 } else { 0x96 }));
        assert_eq!(cpu.register(3), Some(lo1 as u64));
        assert_eq!(cpu.register(4), Some(0x0040_002a));
        assert_eq!(cpu.register(5), Some(0x6000));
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
        (0xde, 0x31, 0x8ca2_0000, Access::Load, None), // C=3 cached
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
fn uncovered_indexed_operations_preserve_staged_and_installed_state() {
    let mut invalid_mask = Vec::new();
    write_pair(&mut invalid_mask, 0, 0x2000, 0x0040_2031, 0x96, 0xd6);
    let mut duplicates = Vec::new();
    for index in [0, 1] {
        write_pair(&mut duplicates, index, 0, 0x0040_2031, 0x96, 0xd6);
    }
    duplicates.push(TLBP);
    for (program, setup, word) in [
        (vec![TLBR], 0, TLBR), // no test entry installed at reset
        (invalid_mask, 17, TLBWI),
        (duplicates, 40, TLBP),
    ] {
        let mut machine = load(&program, &[]);
        assert_eq!(
            run(&mut machine, Some(ENTRY + setup * 4), setup).retired,
            setup
        );
        let before = machine.state_digest();
        assert_eq!(
            run(&mut machine, None, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word },
                retired: 0,
            }
        );
        assert_eq!(machine.state_digest(), before);
    }
}
