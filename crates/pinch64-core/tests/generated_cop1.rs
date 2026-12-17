// SPDX-License-Identifier: GPL-3.0-or-later

//! Fixed-seed generated checks of COP1 ADD, SUB, MUL, DIV and SQRT.
//!
//! IEEE 754 defines these operations as the correctly rounded result,
//! and NEC U10504EJ7V0UM00 (chapter 17 and the instruction definitions)
//! follows it for normal operands and results. Expectations come from
//! the host's IEEE arithmetic in round-to-nearest. Inexact comes from
//! error-free transformations: TwoSum for ADD and SUB, and correctly
//! rounded fused multiply-add residuals for MUL, DIV and SQRT. Neither
//! uses the emulator's own floating-point helpers.
//!
//! Operand exponents stay well inside the normal range, so every result
//! and residual is normal or exactly zero. Subnormal, infinite and NaN
//! cases raise Unimplemented Operation or Invalid on the VR4300; their
//! directed cases live in `reference_cop1_computation.rs`.

use pinch64_core::{
    ExecutionExit, Machine, PhysicalAddress, RunReport, RunRequest, VirtualAddress,
};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngAlgorithm, RngSeed, TestCaseError, TestRunner};

const ENTRY: u64 = 0xffff_ffff_a000_1000;
const PREPARE: [u32; 9] = [
    0x3c08_a000, // lui t0, $a000
    0xdd01_2000, // ld at, $2000(t0)
    0xdd02_2008, // ld v0, $2008(t0)
    0x3c04_2400, // lui a0, $2400 (CU1 and FR)
    0x4084_6000, // mtc0 a0, Status
    0x44a1_0000, // dmtc1 at, f0
    0x44a2_1000, // dmtc1 v0, f2
    0x44c0_f800, // ctc1 zero, FCSR (round to nearest, nothing enabled)
    0,
];
const READ: [u32; 2] = [
    0x4445_f800, // cfc1 a1, FCSR
    0x4429_1000, // dmfc1 t1, f2
];
const INEXACT: u64 = 0x1004; // cause and flag
const SINGLE: u32 = 0x4600_0000;
const DOUBLE: u32 = 0x4620_0000;
const CASES: u32 = 128;

fn load(word: u32, operands: [u64; 2]) -> Machine {
    let program = [PREPARE.as_slice(), &[word], &READ].concat();
    let mut image = vec![0; 0x2010];
    for (target, word) in image[0x1000..]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(&program)
    {
        *target = word.to_be_bytes();
    }
    for (bytes, operand) in image[0x2000..]
        .as_chunks_mut::<8>()
        .0
        .iter_mut()
        .zip(operands)
    {
        *bytes = operand.to_be_bytes();
    }
    Machine::load_kernel_test_program(PhysicalAddress(0), VirtualAddress(ENTRY), &image).unwrap()
}

/// Run `word` (fd = f2, fs = f0, ft = f2) in both engines and return the
/// FCSR and the raw f2 doubleword.
fn execute(word: u32, operands: [u64; 2]) -> Result<(u64, u64), TestCaseError> {
    let request = |instruction_budget| RunRequest {
        instruction_budget,
        stop_at: None,
        event_at: None,
    };
    let mut reference = load(word, operands);
    let before = PREPARE.len() as u64;
    prop_assert_eq!(reference.run(request(before)).retired, before);
    let mut ir = Machine::new(VirtualAddress(0));
    ir.restore(&reference.snapshot());
    let expected = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: 3,
    };
    let result = ir.run_integer_ir(request(3));
    prop_assert_eq!(reference.run(request(3)), expected, "word {:08x}", word);
    prop_assert_eq!(result.run, expected, "word {:08x}", word);
    prop_assert_eq!(result.ir_retired, 3, "word {:08x}", word);
    prop_assert_eq!(ir.state_digest(), reference.state_digest());
    let cpu = ir.observe_cpu();
    Ok((cpu.register(5).unwrap(), cpu.register(9).unwrap()))
}

fn runner(seed: u64) -> TestRunner {
    TestRunner::new(Config {
        cases: CASES,
        failure_persistence: None,
        rng_algorithm: RngAlgorithm::ChaCha,
        rng_seed: RngSeed::Fixed(seed),
        ..Config::default()
    })
}

macro_rules! format_checks {
    ($name:ident, $float:ty, $bits:ty, $fmt:expr, $exponent:expr, $mantissa:expr, $seed:expr) => {
        #[test]
        fn $name() {
            fn value() -> impl Strategy<Value = $float> {
                // Biased exponents near 1.0 keep every result and residual normal.
                // A third of the operands keep only eight fraction bits and a
                // ninth are powers of two, so exact products, quotients and
                // roots occur too.
                let fraction = prop_oneof![
                    6 => Just(!0),
                    2 => Just(!0 << ($mantissa.count_ones() - 8)),
                    1 => Just(0),
                ];
                (any::<bool>(), $exponent, any::<$bits>(), fraction).prop_map(
                    |(negative, exponent, bits, keep): (bool, $bits, $bits, $bits)| {
                    let sign = if negative {
                        1 << (<$bits>::BITS - 1)
                    } else {
                        0
                    };
                    let mantissa = bits & keep & $mantissa;
                    <$float>::from_bits(sign | exponent << $mantissa.count_ones() | mantissa)
                    },
                )
            }
            fn raw(value: $float) -> u64 {
                u64::from(value.to_bits())
            }
            fn inexact(error: $float) -> u64 {
                if error == 0.0 { 0 } else { INEXACT }
            }
            fn two_sum(x: $float, y: $float) -> ($float, $float) {
                let sum = x + y;
                let y_part = sum - x;
                let x_part = sum - y_part;
                (sum, (x - x_part) + (y - y_part))
            }
            runner($seed)
                .run(&(value(), value()), |(a, b)| {
                    let (sum, sum_error) = two_sum(a, b);
                    let (difference, difference_error) = two_sum(a, -b);
                    let product = a * b;
                    let product_error = a.mul_add(b, -product);
                    let quotient = a / b;
                    let quotient_error = (-quotient).mul_add(b, a);
                    let root = a.abs().sqrt();
                    let root_error = (-root).mul_add(root, a.abs());
                    // The square of a short operand is exact, and so is its root.
                    let square = a * a;
                    let square_root = square.sqrt();
                    let square_error = (-square_root).mul_add(square_root, square);
                    let cases = [
                        // op.fmt f2, f0, f2
                        ($fmt | 0x0002_0080, [a, b], sum, sum_error),
                        ($fmt | 0x0002_0081, [a, b], difference, difference_error),
                        ($fmt | 0x0002_0082, [a, b], product, product_error),
                        ($fmt | 0x0002_0083, [a, b], quotient, quotient_error),
                        // sqrt.fmt f2, f0
                        ($fmt | 0x0000_0084, [a.abs(), b], root, root_error),
                        ($fmt | 0x0000_0084, [square, b], square_root, square_error),
                    ];
                    for (word, [left, right], value, error) in cases {
                        let (fcsr, result) = execute(word, [raw(left), raw(right)])?;
                        let mask = <$bits>::MAX as u64;
                        prop_assert_eq!(
                            result & mask,
                            raw(value),
                            "word {:08x} {:?} {:?}",
                            word,
                            left,
                            right
                        );
                        prop_assert_eq!(
                            fcsr,
                            inexact(error),
                            "word {:08x} {:?} {:?}",
                            word,
                            left,
                            right
                        );
                    }
                    Ok(())
                })
                .unwrap();
        }
    };
}

format_checks!(
    generated_single_arithmetic_rounds_to_nearest,
    f32,
    u32,
    SINGLE,
    (127 - 40..=127 + 40u32),
    0x007f_ffffu32,
    SINGLE as u64
);
format_checks!(
    generated_double_arithmetic_rounds_to_nearest,
    f64,
    u64,
    DOUBLE,
    (1023 - 300..=1023 + 300u64),
    0x000f_ffff_ffff_ffffu64,
    DOUBLE as u64
);
