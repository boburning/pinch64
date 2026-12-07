// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::{
    ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};

const ENTRY: u64 = 0xffff_ffff_a000_1000;
const MFHI_R3: u32 = 0x0000_1810;
const MFLO_R4: u32 = 0x0000_2012;

fn program(operations: &[u32], operands: [u64; 2]) -> Vec<u8> {
    let mut image = vec![0; 0x50];
    let setup = [
        0x3c08_a000, // lui r8, $a000
        0xdd01_1040, // ld r1, $1040(r8)
        0xdd02_1048, // ld r2, $1048(r8)
    ];
    for (dst, word) in image
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(setup.iter().chain(operations))
    {
        *dst = word.to_be_bytes();
    }
    image[0x40..0x48].copy_from_slice(&operands[0].to_be_bytes());
    image[0x48..0x50].copy_from_slice(&operands[1].to_be_bytes());
    image
}

fn load(operations: &[u32], operands: [u64; 2]) -> Machine {
    Machine::load_kernel_test_program(
        PhysicalAddress(0x1000),
        VirtualAddress(ENTRY),
        &program(operations, operands),
    )
    .unwrap()
}

fn stop(machine: &mut Machine, offset: u64, budget: u64) -> RunReport {
    machine.run(RunRequest {
        stop_at: Some(VirtualAddress(ENTRY + offset)),
        instruction_budget: budget,
        event_at: None,
    })
}

#[test]
fn multiplication_preserves_both_product_halves_across_restore() {
    // MIPS IV rev. 3.2 Appendix A. Word products split at 32 bits and
    // sign-extend each half, including for MULTU. Doubleword products
    // split at 64 bits without a subsequent width conversion.
    for (instruction, left, right, hi, lo) in [
        (0x0022_0018, 0xffff_ffff_8000_0000, 2, u64::MAX, 0),
        (0x0022_0018, 0x7fff_ffff, 2, 0, 0xffff_ffff_ffff_fffe),
        (0x0022_0019, u64::MAX, u64::MAX, 0xffff_ffff_ffff_fffe, 1),
        (0x0022_001c, 0x8000_0000_0000_0000, 2, u64::MAX, 0),
        (0x0022_001d, u64::MAX, u64::MAX, u64::MAX - 1, 1),
    ] {
        let mut machine = load(&[instruction, MFHI_R3, MFLO_R4], [left, right]);
        assert_eq!(
            stop(&mut machine, 16, 4),
            RunReport {
                exit: ExecutionExit::ReachedPc,
                retired: 4
            }
        );
        let snapshot = machine.snapshot();
        for _ in 0..2 {
            assert_eq!(
                stop(&mut machine, 24, 2),
                RunReport {
                    exit: ExecutionExit::ReachedPc,
                    retired: 2
                }
            );
            let cpu = machine.observe_cpu();
            assert_eq!(cpu.register(3), Some(hi));
            assert_eq!(cpu.register(4), Some(lo));
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&snapshot);
        }
    }
}

#[test]
fn hi_lo_transfers_preserve_full_width_and_suppress_zero_writes() {
    let hi = 0x0123_4567_89ab_cdef;
    let lo = 0xfedc_ba98_7654_3210;
    let mut machine = load(
        &[
            0x0020_0011, // mthi r1
            0x0040_0013, // mtlo r2
            0x0000_0010, // mfhi zero
            MFHI_R3,
            MFLO_R4,
        ],
        [hi, lo],
    );
    assert_eq!(
        stop(&mut machine, 32, 8),
        RunReport {
            exit: ExecutionExit::ReachedPc,
            retired: 8
        }
    );
    let cpu = machine.observe_cpu();
    assert_eq!(cpu.register(0), Some(0));
    assert_eq!(cpu.register(3), Some(hi));
    assert_eq!(cpu.register(4), Some(lo));
}

#[test]
fn uncovered_word_inputs_and_legacy_profile_exit_before_multiplication() {
    for (word, inputs) in [
        (0x0022_0018, [0x0000_0001_8000_0000, 2]), // nonword MULT operand
        (0x0022_0819, [2, 2]),                     // reserved MULTU rd
    ] {
        let mut machine = load(&[word], inputs);
        assert_eq!(stop(&mut machine, 12, 3).exit, ExecutionExit::ReachedPc);
        let before = machine.state_digest();
        assert_eq!(
            stop(&mut machine, 16, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedInstruction { word },
                retired: 0
            }
        );
        assert_eq!(machine.state_digest(), before);
    }

    let base = program(&[0x0022_0018], [2, 3]);
    let mut legacy =
        Machine::load_test_program(PhysicalAddress(0x1000), VirtualAddress(ENTRY), &base).unwrap();
    assert_eq!(
        stop(&mut legacy, 16, 4),
        RunReport {
            exit: ExecutionExit::UnsupportedInstruction { word: 0x0022_0018 },
            retired: 3,
        }
    );
}
