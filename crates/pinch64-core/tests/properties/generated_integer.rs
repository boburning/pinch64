// SPDX-License-Identifier: GPL-3.0-or-later

//! Fixed-seed generated checks of the non-trapping integer families.
//!
//! Each expectation is computed from the operation definitions in NEC
//! U10504EJ7V0UM00 (chapter 16 and the individual instructions) with host
//! integers wide enough that host overflow cannot decide a guest result.
//! Word operations only receive sign-extended operands, where NEC defines
//! their result, and division avoids the zero and overflowing divisors
//! that it leaves undefined. Directed and hardware-recorded cases for those
//! inputs live in `reference_hi_lo.rs`.

use pinch64_core::{
    ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngAlgorithm, RngSeed, TestCaseError, TestRunner};

const ENTRY: u64 = 0xffff_ffff_a000_1000;
const SET_UP: [u32; 3] = [
    0x3c08_a000, // lui t0, $a000
    0xdd09_0200, // ld t1, $200(t0)
    0xdd0a_0208, // ld t2, $208(t0)
];
const READ_HI_LO: [u32; 2] = [
    0x0000_1810, // mfhi v1
    0x0000_2012, // mflo a0
];
const CASES: u32 = 96;

fn sext32(value: u64) -> u64 {
    value as u32 as i32 as u64
}

fn image(program: &[u32], left: u64, right: u64) -> Vec<u8> {
    let mut image = vec![0; 0x1000 + program.len() * 4];
    for (bytes, word) in image[0x1000..]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(program)
    {
        *bytes = word.to_be_bytes();
    }
    image[0x200..0x208].copy_from_slice(&left.to_be_bytes());
    image[0x208..0x210].copy_from_slice(&right.to_be_bytes());
    image
}

/// Run `word` with t1 = `left` and t2 = `right` in both engines and return
/// v0, HI and LO after checking that the engines agree exactly.
fn execute(word: u32, left: u64, right: u64) -> Result<[u64; 3], TestCaseError> {
    let program = [SET_UP.as_slice(), &[word], &READ_HI_LO].concat();
    let image = image(&program, left, right);
    let mut reference =
        Machine::load_kernel_test_program(PhysicalAddress(0), VirtualAddress(ENTRY), &image)
            .unwrap();
    let request = |instruction_budget| RunRequest {
        instruction_budget,
        stop_at: None,
        event_at: None,
    };
    prop_assert_eq!(reference.run(request(3)).retired, 3);
    let mut ir = Machine::new(VirtualAddress(0));
    ir.restore(&reference.snapshot());
    let budget = program.len() as u64 - 3;
    let expected = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: budget,
    };
    let result = ir.run_integer_ir(request(budget));
    prop_assert_eq!(reference.run(request(budget)), expected);
    prop_assert_eq!(result.run, expected, "word {:08x}", word);
    prop_assert_eq!(result.ir_retired, budget, "word {:08x}", word);
    prop_assert_eq!(ir.state_digest(), reference.state_digest());
    let cpu = ir.observe_cpu();
    // Sources must survive unless the word writes them.
    prop_assert_eq!(cpu.register(9), Some(left));
    prop_assert_eq!(cpu.register(10), Some(right));
    Ok([2, 3, 4].map(|i| cpu.register(i).unwrap()))
}

fn run(seed: u64, check: impl Fn(u64, u64, u16) -> Result<(), TestCaseError>) {
    fn operand() -> impl Strategy<Value = u64> {
        prop_oneof![
            3 => any::<u64>(),
            2 => any::<i32>().prop_map(|v| v as u64),
            1 => prop::sample::select(vec![
                0,
                1,
                u64::MAX,
                0x7fff_ffff,
                0xffff_ffff_8000_0000,
                0x8000_0000_0000_0000,
                0x7fff_ffff_ffff_ffff,
            ]),
        ]
    }
    fn immediate_value() -> impl Strategy<Value = u16> {
        prop_oneof![
            3 => any::<u16>(),
            1 => prop::sample::select(vec![0, 1, 0x7fff, 0x8000, 0xffff]),
        ]
    }
    let mut runner = TestRunner::new(Config {
        cases: CASES,
        failure_persistence: None,
        rng_algorithm: RngAlgorithm::ChaCha,
        rng_seed: RngSeed::Fixed(seed),
        ..Config::default()
    });
    runner
        .run(&(operand(), operand(), immediate_value()), |(l, r, i)| {
            check(l, r, i)
        })
        .unwrap();
}

/// rd = v0, rs = t1, rt = t2.
fn special(function: u32) -> u32 {
    0x012a_1000 | function
}

/// rt = v0, rs = t1.
fn immediate(opcode: u32, value: u16) -> u32 {
    opcode << 26 | 0x0122_0000 | u32::from(value)
}

/// rd = v0, rt = t2, shift amount `sa`.
fn shift(function: u32, sa: u32) -> u32 {
    0x000a_1000 | sa << 6 | function
}

/// rd = v0, rt = t2, rs = t1 supplies the variable amount.
fn variable(function: u32) -> u32 {
    0x012a_1000 | function
}

#[test]
fn generated_logic_and_comparisons_match_their_definitions() {
    run(0x0000_0024, |left, right, imm| {
        let simm = imm as i16 as i64 as u64;
        let zimm = u64::from(imm);
        let cases = [
            (special(0x24), left & right),
            (special(0x25), left | right),
            (special(0x26), left ^ right),
            (special(0x27), !(left | right)),
            (special(0x2a), u64::from((left as i64) < (right as i64))),
            (special(0x2b), u64::from(left < right)),
            (immediate(0x0c, imm), left & zimm),
            (immediate(0x0d, imm), left | zimm),
            (immediate(0x0e, imm), left ^ zimm),
            (
                immediate(0x0a, imm),
                u64::from((left as i64) < (simm as i64)),
            ),
            // SLTIU sign-extends, then compares unsigned.
            (immediate(0x0b, imm), u64::from(left < simm)),
            (0x3c02_0000 | u32::from(imm), sext32(zimm << 16)), // lui v0 (rs = 0)
            (special(0x2d), left.wrapping_add(right)),          // daddu
            (special(0x2f), left.wrapping_sub(right)),          // dsubu
            (immediate(0x19, imm), left.wrapping_add(simm)),    // daddiu
        ];
        for (word, expected) in cases {
            let [v0, ..] = execute(word, left, right)?;
            prop_assert_eq!(v0, expected, "word {:08x} {:x} {:x}", word, left, right);
        }
        Ok(())
    });
}

#[test]
fn generated_word_arithmetic_and_shifts_sign_extend_their_results() {
    run(0x0000_0021, |left, right, imm| {
        let (left, right) = (sext32(left), sext32(right));
        let simm = imm as i16 as i64 as u64;
        let sa = u32::from(imm) & 31;
        let amount = (left & 31) as u32;
        let word = right as u32;
        let cases = [
            (special(0x21), sext32(left.wrapping_add(right))), // addu
            (special(0x23), sext32(left.wrapping_sub(right))), // subu
            (immediate(0x09, imm), sext32(left.wrapping_add(simm))), // addiu
            (shift(0x00, sa), sext32(u64::from(word << sa))),  // sll
            (shift(0x02, sa), sext32(u64::from(word >> sa))),  // srl
            (shift(0x03, sa), sext32(((word as i32) >> sa) as u32 as u64)), // sra
            (variable(0x04), sext32(u64::from(word << amount))), // sllv
            (variable(0x06), sext32(u64::from(word >> amount))), // srlv
            (
                variable(0x07),
                sext32(((word as i32) >> amount) as u32 as u64),
            ), // srav
        ];
        for (encoding, expected) in cases {
            let [v0, ..] = execute(encoding, left, right)?;
            prop_assert_eq!(v0, expected, "word {:08x} {:x} {:x}", encoding, left, right);
        }
        Ok(())
    });
}

#[test]
fn generated_doubleword_shifts_use_six_bit_amounts() {
    run(0x0000_0038, |left, right, imm| {
        let sa = u32::from(imm) & 31;
        let amount = (left & 63) as u32;
        let cases = [
            (shift(0x38, sa), right << sa),                          // dsll
            (shift(0x3a, sa), right >> sa),                          // dsrl
            (shift(0x3b, sa), ((right as i64) >> sa) as u64),        // dsra
            (shift(0x3c, sa), right << (sa + 32)),                   // dsll32
            (shift(0x3e, sa), right >> (sa + 32)),                   // dsrl32
            (shift(0x3f, sa), ((right as i64) >> (sa + 32)) as u64), // dsra32
            (variable(0x14), right << amount),                       // dsllv
            (variable(0x16), right >> amount),                       // dsrlv
            (variable(0x17), ((right as i64) >> amount) as u64),     // dsrav
        ];
        for (word, expected) in cases {
            let [v0, ..] = execute(word, left, right)?;
            prop_assert_eq!(v0, expected, "word {:08x} {:x} {:x}", word, left, right);
        }
        Ok(())
    });
}

#[test]
fn generated_multiplication_fills_hi_and_lo() {
    run(0x0000_0018, |left, right, _| {
        // Word forms: the 64-bit product of the low words, each half
        // sign-extended.
        let (l32, r32) = (sext32(left), sext32(right));
        let signed = i64::from(l32 as i32) * i64::from(r32 as i32);
        let unsigned = u64::from(l32 as u32) * u64::from(r32 as u32);
        let signed128 = i128::from(left as i64) * i128::from(right as i64);
        let unsigned128 = u128::from(left) * u128::from(right);
        let cases = [
            (0x0018, l32, r32, signed as u64), // mult
            (0x0019, l32, r32, unsigned),      // multu
        ];
        for (function, l, r, product) in cases {
            let [_, hi, lo] = execute(special(function) & !0xf800, l, r)?;
            prop_assert_eq!(lo, sext32(product), "{:x} {:x} {:x}", function, l, r);
            prop_assert_eq!(hi, sext32(product >> 32), "{:x} {:x} {:x}", function, l, r);
        }
        let cases = [
            (0x001c, signed128 as u128), // dmult
            (0x001d, unsigned128),       // dmultu
        ];
        for (function, product) in cases {
            let [_, hi, lo] = execute(special(function) & !0xf800, left, right)?;
            prop_assert_eq!(lo, product as u64, "{:x} {:x} {:x}", function, left, right);
            prop_assert_eq!(
                hi,
                (product >> 64) as u64,
                "{:x} {:x} {:x}",
                function,
                left,
                right
            );
        }
        Ok(())
    });
}

#[test]
fn generated_division_truncates_toward_zero() {
    run(0x0000_001a, |left, right, _| {
        let (l32, r32) = (sext32(left), sext32(right));
        let (ls, rs) = (l32 as i32, r32 as i32);
        if rs != 0 && !(ls == i32::MIN && rs == -1) {
            let [_, hi, lo] = execute(special(0x1a) & !0xf800, l32, r32)?; // div
            prop_assert_eq!(lo, (ls / rs) as i64 as u64, "div {:x} {:x}", l32, r32);
            prop_assert_eq!(hi, (ls % rs) as i64 as u64, "div {:x} {:x}", l32, r32);
        }
        let (lu, ru) = (l32 as u32, r32 as u32);
        if let (Some(quotient), Some(remainder)) = (lu.checked_div(ru), lu.checked_rem(ru)) {
            let [_, hi, lo] = execute(special(0x1b) & !0xf800, l32, r32)?; // divu
            prop_assert_eq!(lo, sext32(u64::from(quotient)), "divu {:x} {:x}", l32, r32);
            prop_assert_eq!(hi, sext32(u64::from(remainder)), "divu {:x} {:x}", l32, r32);
        }
        let (ld, rd) = (left as i64, right as i64);
        if rd != 0 && !(ld == i64::MIN && rd == -1) {
            let [_, hi, lo] = execute(special(0x1e) & !0xf800, left, right)?; // ddiv
            prop_assert_eq!(lo, (ld / rd) as u64, "ddiv {:x} {:x}", left, right);
            prop_assert_eq!(hi, (ld % rd) as u64, "ddiv {:x} {:x}", left, right);
        }
        if let (Some(quotient), Some(remainder)) =
            (left.checked_div(right), left.checked_rem(right))
        {
            let [_, hi, lo] = execute(special(0x1f) & !0xf800, left, right)?; // ddivu
            prop_assert_eq!(lo, quotient, "ddivu {:x} {:x}", left, right);
            prop_assert_eq!(hi, remainder, "ddivu {:x} {:x}", left, right);
        }
        Ok(())
    });
}
