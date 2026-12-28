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
//! and residual is normal or exactly zero. Subnormal and NaN operands,
//! the other rounding modes and FS are checked against the console in
//! `console_cop1_hashes.rs`, with every enable clear. Its random bits
//! never form a zero or an infinity, so a test here covers those
//! operands. The last test relates trapping runs, with enables set, to
//! the masked outcome.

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

/// Zero and infinity operands, which the console hashes never draw, in
/// every rounding mode with and without FS. These expectations are
/// inferred from IEEE 754-2019 (§§6.1, 6.3, 7.2 and 7.3). Paired with a
/// zero, an infinity or a normal value, every result is exact, so the
/// host's arithmetic gives it in any rounding mode. The one exception is
/// an exact zero sum of opposite signs, x + (-x) included, which is -0
/// only when rounding toward negative. An invalid operation produces the
/// default NaN and a finite nonzero dividend over zero raises Divide by
/// Zero.
///
/// Console anchors: nemu64-test `9a8b9f7` (`src/tests/cop1/mod.rs`)
/// checks the default NaN (`COP1_RESULT_NAN_32/64`), 0/0, ±2/±0 with
/// Divide by Zero, inf/inf, inf ± inf and 0 × inf on the console. No
/// console case covers the opposite-sign zero sum when rounding toward
/// negative, or FS with these operands.
macro_rules! zero_infinity_checks {
    ($name:ident, $float:ty, $bits:ty, $fmt:expr, $nan:expr, $seed:expr) => {
        #[test]
        fn $name() {
            const INVALID: u32 = 0x10;
            const DIVIDE_BY_ZERO: u32 = 0x8;
            let sign = 1 << (<$bits>::BITS - 1);
            let exponent_shift = <$float>::MANTISSA_DIGITS - 1;
            let max_exponent: $bits = (<$float>::MAX_EXP * 2 - 1) as $bits;
            let special = (any::<bool>(), any::<bool>()).prop_map(move |(negative, infinite)| {
                let magnitude = if infinite {
                    max_exponent << exponent_shift
                } else {
                    0
                };
                if negative {
                    magnitude | sign
                } else {
                    magnitude
                }
            });
            let normal = (any::<bool>(), 1..max_exponent, any::<$bits>()).prop_map(
                move |(negative, exponent, bits)| {
                    let mantissa = bits & ((1 << exponent_shift) - 1);
                    (if negative { sign } else { 0 }) | exponent << exponent_shift | mantissa
                },
            );
            let other = prop_oneof![special.clone(), normal];
            runner($seed)
                .run(
                    &(special, other, any::<bool>(), 0..8u32),
                    |(special, other, swap, mode)| {
                        let (left, right) = if swap {
                            (other, special)
                        } else {
                            (special, other)
                        };
                        let control = (mode & 4) << 22 | mode & 3;
                        let (a, b) = (<$float>::from_bits(left), <$float>::from_bits(right));
                        let zero_sum = |result: $float, b: $float| {
                            if result == 0.0 && a.is_sign_negative() != b.is_sign_negative() {
                                if mode & 3 == 3 { -0.0 } else { 0.0 }
                            } else {
                                result
                            }
                        };
                        let divide_by_zero = b == 0.0 && a != 0.0 && a.is_finite();
                        // x + (-x) for the other operand, which can be normal.
                        let x = <$float>::from_bits(other);
                        let cancelled = if x.is_infinite() {
                            <$float>::NAN
                        } else if mode & 3 == 3 {
                            -0.0
                        } else {
                            0.0
                        };
                        let cases = [
                            ($fmt | 0x0002_0080, [other, other ^ sign], cancelled, false),
                            ($fmt | 0x0002_0080, [left, right], zero_sum(a + b, b), false),
                            (
                                $fmt | 0x0002_0081,
                                [left, right],
                                zero_sum(a - b, -b),
                                false,
                            ),
                            ($fmt | 0x0002_0082, [left, right], a * b, false),
                            ($fmt | 0x0002_0083, [left, right], a / b, divide_by_zero),
                            (
                                $fmt | 0x0000_0084,
                                [special, right],
                                <$float>::from_bits(special).sqrt(),
                                false,
                            ),
                        ];
                        for (word, operands, value, zero_divisor) in cases {
                            let outcome =
                                execute_with_fcsr(word, operands.map(u64::from), control)?;
                            let (expected, flags) = if value.is_nan() {
                                ($nan, INVALID)
                            } else if zero_divisor {
                                (value.to_bits(), DIVIDE_BY_ZERO)
                            } else {
                                (value.to_bits(), 0)
                            };
                            let context = format!(
                                "word {word:08x} operands {:x} {:x} FCSR {control:08x}",
                                operands[0], operands[1]
                            );
                            prop_assert_eq!(outcome.cause, 0, "{}", context);
                            prop_assert_eq!(outcome.f2 as $bits, expected, "{}", context);
                            prop_assert_eq!(
                                outcome.fcsr,
                                u64::from(control | flags << 12 | flags << 2),
                                "{}",
                                context
                            );
                        }
                        Ok(())
                    },
                )
                .unwrap();
        }
    };
}

zero_infinity_checks!(
    generated_single_zero_and_infinity_operands,
    f32,
    u32,
    SINGLE,
    0x7fbf_ffffu32,
    0x5e10
);
zero_infinity_checks!(
    generated_double_zero_and_infinity_operands,
    f64,
    u64,
    DOUBLE,
    0x7ff7_ffff_ffff_ffffu64,
    0xd0e1
);

/// Underflow and Inexact in an enable, cause or flag field, and the
/// unmaskable Unimplemented Operation cause.
const UNDERFLOW_INEXACT: u32 = 0x3;
const UNIMPLEMENTED: u32 = 1 << 17;
const FPE: u64 = 15 << 2;
const TRAP_PROGRAM_HANDLER: [u32; 6] = [
    0x4006_6800, // mfc0 a2, Cause
    0x403a_7000, // dmfc0 k0, EPC
    0x675a_0004, // daddiu k0, k0, 4 (resume after the operation)
    0x40ba_7000, // dmtc0 k0, EPC
    0,           // nop
    0x4200_0018, // eret
];

#[derive(Debug, PartialEq)]
struct Outcome {
    fcsr: u64,
    f2: u64,
    /// Cause, or zero without a trap.
    cause: u64,
}

/// Run `word` (fd = f2, fs = f0, ft = f2) after writing `fcsr`, in both
/// engines.
fn execute_with_fcsr(word: u32, operands: [u64; 2], fcsr: u32) -> Result<Outcome, TestCaseError> {
    let program = [
        &PREPARE[..7],
        &[
            0x8d07_2010, // lw a3, $2010(t0)
            0x44c7_f800, // ctc1 a3, FCSR
            0,
            word,
            0,
        ],
        &READ,
        &[0],
    ]
    .concat();
    let end = VirtualAddress(ENTRY + 4 * (program.len() as u64 - 1));
    let mut image = vec![0; 0x2018];
    for (address, code) in [(0x180, TRAP_PROGRAM_HANDLER.as_slice()), (0x1000, &program)] {
        for (target, word) in image[address..].as_chunks_mut::<4>().0.iter_mut().zip(code) {
            *target = word.to_be_bytes();
        }
    }
    image[0x2000..0x2008].copy_from_slice(&operands[0].to_be_bytes());
    image[0x2008..0x2010].copy_from_slice(&operands[1].to_be_bytes());
    image[0x2010..0x2014].copy_from_slice(&fcsr.to_be_bytes());
    let mut outcomes = Vec::new();
    for integer_ir in [false, true] {
        let mut machine =
            Machine::load_kernel_test_program(PhysicalAddress(0), VirtualAddress(ENTRY), &image)
                .unwrap();
        for _ in 0..2 {
            let request = RunRequest {
                instruction_budget: 64,
                stop_at: Some(end),
                event_at: None,
            };
            let exit = if integer_ir {
                let report = machine.run_integer_ir(request);
                prop_assert_eq!(report.ir_retired, report.run.retired, "word {:08x}", word);
                report.run.exit
            } else {
                machine.run(request).exit
            };
            match exit {
                ExecutionExit::ReachedPc => break,
                ExecutionExit::FloatingPointExceptionDelivered => {}
                exit => prop_assert!(false, "word {:08x}: {:?}", word, exit),
            }
        }
        prop_assert_eq!(machine.observe_cpu().pc, end);
        let cpu = machine.observe_cpu();
        outcomes.push((
            Outcome {
                fcsr: cpu.register(5).unwrap(),
                f2: cpu.register(9).unwrap(),
                cause: cpu.register(6).unwrap(),
            },
            machine.state_digest(),
        ));
    }
    let (ir, reference) = (outcomes.pop().unwrap(), outcomes.pop().unwrap());
    prop_assert_eq!(&ir, &reference, "word {:08x}", word);
    Ok(reference.0)
}

/// Raw operands with the classes that decide COP1 exceptions: signed
/// zeros and infinities, NaNs with either leading fraction bit,
/// subnormals, the ends of the normal range, values near 1 and normals
/// with any exponent.
fn special(double: bool) -> impl Strategy<Value = u64> {
    let (fraction, exponent_bits, bias) = if double {
        (52, 11, 1023u64)
    } else {
        (23, 8, 127)
    };
    let max_exponent = (1u64 << exponent_bits) - 1;
    let fraction_mask = (1u64 << fraction) - 1;
    let pack = move |negative: bool, exponent: u64, mantissa: u64| {
        u64::from(negative) << (fraction + exponent_bits) | exponent << fraction | mantissa
    };
    let near = |center: u64| center.saturating_sub(2)..=(center + 2);
    // A zero exponent gives zeros and subnormals, and the maximum gives
    // infinities and NaNs with either leading fraction bit.
    let exponent = prop_oneof![
        3 => Just(0),
        2 => Just(max_exponent),
        2 => near(1),
        2 => near(max_exponent - 2),
        2 => near(bias),
        4 => 1..max_exponent,
    ];
    let mantissa = prop_oneof![
        Just(0),
        Just(1),
        Just(fraction_mask),
        any::<u64>().prop_map(move |bits| bits & fraction_mask),
    ];
    (any::<bool>(), exponent, mantissa)
        .prop_map(move |(negative, exponent, mantissa)| pack(negative, exponent, mantissa))
}

/// NEC U10504EJ7V0UM00 §17 and the console cases of nemu64-test
/// `9a8b9f7` (`test_floating_point` in `src/tests/cop1/mod.rs`) relate
/// a trapping run to the same operation with every enable clear:
///
/// - Unimplemented Operation is unmaskable, so it traps alike.
/// - A tiny result flushed under FS (Underflow and Inexact) traps as
///   Unimplemented Operation once Underflow or Inexact is enabled.
/// - Otherwise an enabled cause traps with the masked run's causes, no
///   flags, and the destination unwritten.
/// - With no enabled cause the result and flags match the masked run.
///
/// The console cases enable either every cause or exactly the raised
/// ones. When only some of the raised causes are enabled, this test
/// checks the trap, the enabled causes and the destination. It does not
/// check whether the other raised causes reach the cause or flag bits,
/// which no console case decides.
#[test]
fn generated_enabled_traps_follow_the_masked_outcome() {
    const SINGLE_FMT: u32 = SINGLE;
    const DOUBLE_FMT: u32 = DOUBLE;
    // (word, the source operand is double)
    let operations: Vec<(u32, bool)> = [false, true]
        .into_iter()
        .flat_map(|double| {
            let fmt = if double { DOUBLE_FMT } else { SINGLE_FMT };
            [
                (fmt | 0x0002_0080, double),                      // add.fmt f2, f0, f2
                (fmt | 0x0002_0081, double),                      // sub.fmt
                (fmt | 0x0002_0082, double),                      // mul.fmt
                (fmt | 0x0002_0083, double),                      // div.fmt
                (fmt | 0x0000_0084, double),                      // sqrt.fmt f2, f0
                (fmt | 0x0000_00a0 | u32::from(!double), double), // cvt.s.d / cvt.d.s
                (fmt | 0x0000_00a4, double),                      // cvt.w.fmt
                (fmt | 0x0000_00a5, double),                      // cvt.l.fmt
            ]
        })
        .collect();
    for (index, &(word, double)) in operations.iter().enumerate() {
        runner(0xe0ab1e + index as u64)
            .run(
                &(special(double), special(double), 0..8u32, 0..32u32),
                |(left, right, mode, enables)| {
                    let control = (mode & 4) << 22 | mode & 3;
                    let masked = execute_with_fcsr(word, [left, right], control)?;
                    let trapped = execute_with_fcsr(word, [left, right], control | enables << 7)?;
                    let causes = (masked.fcsr as u32 >> 12) & 0x3f;
                    // Without a trap, only a result flushed under FS raises Underflow.
                    let flushed = masked.cause == 0 && causes & 0x2 != 0;
                    prop_assert!(!flushed || control & 1 << 24 != 0);
                    let context = format!(
                        "word {word:08x} operands {left:x} {right:x} FCSR {control:08x} enables {enables:02x}"
                    );
                    if masked.cause != 0 {
                        // Only Unimplemented Operation traps with every enable clear.
                        prop_assert_eq!(masked.cause, FPE, "{}", context);
                        prop_assert_eq!(masked.fcsr as u32, control | UNIMPLEMENTED, "{}", context);
                        prop_assert_eq!(masked.f2, right, "{}", context);
                        let expected = Outcome {
                            fcsr: u64::from(control | enables << 7 | UNIMPLEMENTED),
                            ..masked
                        };
                        prop_assert_eq!(trapped, expected, "{}", context);
                    } else if flushed && enables & UNDERFLOW_INEXACT != 0 {
                        let expected = Outcome {
                            fcsr: u64::from(control | enables << 7 | UNIMPLEMENTED),
                            f2: right,
                            cause: FPE,
                        };
                        prop_assert_eq!(trapped, expected, "{}", context);
                    } else if causes & enables != 0 {
                        prop_assert_eq!(trapped.cause, FPE, "{}", context);
                        prop_assert_eq!(trapped.f2, right, "{}", context);
                        let fcsr = trapped.fcsr as u32;
                        let raised = (fcsr >> 12) & 0x3f;
                        prop_assert_eq!(fcsr & !0x3_f07c, control | enables << 7, "{}", context);
                        if causes & !enables == 0 {
                            prop_assert_eq!(raised, causes, "{}", context);
                            prop_assert_eq!(fcsr & 0x7c, 0, "{}", context);
                        } else {
                            // No console case decides the masked causes or the
                            // flags here: only that the enabled causes trap.
                            prop_assert_eq!(raised & enables, causes & enables, "{}", context);
                            prop_assert_eq!(raised & !causes, 0, "{}", context);
                        }
                    } else {
                        let expected = Outcome {
                            fcsr: masked.fcsr | u64::from(enables << 7),
                            ..masked
                        };
                        prop_assert_eq!(trapped, expected, "{}", context);
                    }
                    Ok(())
                },
            )
            .unwrap();
    }
}
