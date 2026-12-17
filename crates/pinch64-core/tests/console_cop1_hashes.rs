// SPDX-License-Identifier: GPL-3.0-or-later

//! The console-measured COP1 hash checks from nemu64-test.
//!
//! nemu64-test `9a8b9f7` (`src/tests/cop1/randomized.rs`) runs each
//! instruction below on operands with uniformly random bits, so NaNs and
//! subnormals occur among normal values. Each
//! iteration selects one of the four rounding modes and toggles FS. Every
//! exception enable stays clear, so only Unimplemented Operation traps.
//! The ROM folds each raw result and FCSR into a hash and compares it with
//! a value recorded on the console. Its handler resumes after a trapping
//! instruction, so a trapped iteration contributes the unwritten f4 and
//! the FCSR with the trap's cause.
//!
//! These tests reproduce the ROM's operand stream (oorandom 11.1.5, seed
//! 0) and its hash, and expect the ROM's values, which its author checks
//! on the console. The ROM records no per-iteration values. Each fold step
//! is a bijection, so a single wrong result or FCSR always changes the
//! hash.
//!
//! Zero and infinity each have two bit patterns, so these streams never
//! contain them and never raise Divide by Zero; `generated_cop1.rs` covers
//! those operands. A double operand is NaN, or subnormal, about once per
//! 2,048. The quick double streams hold one or two NaN operands and no
//! subnormal one, so only the stress hashes check double subnormal
//! operands on the console. The quick hashes run in both engines. The stress hashes run millions of iterations, so they are
//! ignored by default:
//!
//! ```sh
//! cargo test --release -p pinch64-core --test console_cop1_hashes -- --ignored
//! ```

use pinch64_core::{ExecutionExit, Machine, PhysicalAddress, RunRequest, VirtualAddress};

const ENTRY: u64 = 0xffff_ffff_a000_1000;
const INPUTS: usize = 0x2000;
const OUTPUTS: usize = 0x3000;
const INPUT_BYTES: usize = 24;
const OUTPUT_BYTES: usize = 16;
/// Iterations per machine: the kernel test RAM is 16 KiB.
const CHUNK: usize = 128;

/// Loop over `CHUNK` input records { fs, ft, FCSR } at kseg1 0x2000 and
/// write { f4, FCSR } records at 0x3000. The operation at `INSTRUCTION`
/// writes f4 from f0 and f2. A trap leaves f4 unwritten, so each chunk
/// starts with the f4 that the previous one left.
const COUNT: usize = 7;
const INSTRUCTION: usize = 12;
const END: usize = 23;
const PROGRAM: [u32; END + 1] = [
    0x3c04_2400, // lui a0, $2400 (CU1 and FR)
    0x4084_6000, // mtc0 a0, Status
    0x3c10_a000, // lui s0, $a000
    0x3610_2000, // ori s0, s0, INPUTS
    0xd604_fff8, // ldc1 f4, -8(s0) (f4 from the previous chunk)
    0x3c11_a000, // lui s1, $a000
    0x3631_3000, // ori s1, s1, OUTPUTS
    0x2412_0000, // li s2, count
    // loop:
    0x8e08_0010, // lw t0, 16(s0)
    0x44c8_f800, // ctc1 t0, FCSR
    0xd600_0000, // ldc1 f0, 0(s0)
    0xd602_0008, // ldc1 f2, 8(s0)
    0,           // the operation
    0,           // nop
    0x4449_f800, // cfc1 t1, FCSR
    0xf624_0000, // sdc1 f4, 0(s1)
    0xae29_0008, // sw t1, 8(s1)
    0x2610_0018, // addiu s0, s0, 24
    0x2631_0010, // addiu s1, s1, 16
    0x2652_ffff, // addiu s2, s2, -1
    0x1640_fff3, // bnez s2, loop
    0,           // nop
    0,
    0, // end
];
/// The ROM's handler resumes after the trapping instruction, so the loop
/// then records the unwritten f4 and the FCSR with the trap's cause.
const HANDLER: [u32; 5] = [
    0x403a_7000, // dmfc0 k0, EPC
    0x675a_0004, // daddiu k0, k0, 4
    0x40ba_7000, // dmtc0 k0, EPC
    0,           // nop
    0x4200_0018, // eret
];

/// oorandom 11.1.5 `Rand32` (PCG-XSH-RR 64/32).
struct Rand32 {
    state: u64,
    increment: u64,
}

impl Rand32 {
    fn new(seed: u64) -> Self {
        let mut random = Self {
            state: 0,
            increment: (1_442_695_040_888_963_407u64 << 1) | 1,
        };
        random.next();
        random.state = random.state.wrapping_add(seed);
        random.next();
        random
    }

    fn next(&mut self) -> u32 {
        let old = self.state;
        self.state = old
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(self.increment);
        ((((old >> 18) ^ old) >> 27) as u32).rotate_right((old >> 59) as u32)
    }
}

/// oorandom 11.1.5 `Rand64` (PCG-XSL-RR 128/64 with its own output shifts).
struct Rand64 {
    state: u128,
    increment: u128,
}

impl Rand64 {
    fn new(seed: u128) -> Self {
        let mut random = Self {
            state: 0,
            increment: (0x2fe0_e169_ffbd_06e3_5bc3_07bd_4d2f_814f_u128 << 1) | 1,
        };
        random.next();
        random.state = random.state.wrapping_add(seed);
        random.next();
        random
    }

    fn next(&mut self) -> u64 {
        let old = self.state;
        self.state = old
            .wrapping_mul(47_026_247_687_942_121_848_144_207_491_837_523_525)
            .wrapping_add(self.increment);
        ((((old >> 29) ^ old) >> 58) as u64).rotate_right((old >> 122) as u32)
    }
}

#[derive(Clone, Copy)]
enum Engine {
    Reference,
    IntegerIr,
}

/// The FCSR that the ROM writes before iteration `i`: FS toggles every
/// iteration and the rounding mode is bits 1 and 2 of `i`.
fn fcsr(i: u32) -> u32 {
    (i & 1) << 24 | (i >> 1) & 3
}

fn run_chunk(
    word: u32,
    f4: u64,
    operands: &[(u64, u64)],
    first: u32,
    engine: Engine,
) -> Vec<(u64, u32)> {
    let mut image = vec![0; OUTPUTS + CHUNK * OUTPUT_BYTES];
    let mut program = PROGRAM;
    program[INSTRUCTION] = word;
    program[COUNT] |= operands.len() as u32;
    for (address, code) in [(0x180, HANDLER.as_slice()), (0x1000, &program)] {
        for (target, word) in image[address..].as_chunks_mut::<4>().0.iter_mut().zip(code) {
            *target = word.to_be_bytes();
        }
    }
    image[INPUTS - 8..INPUTS].copy_from_slice(&f4.to_be_bytes());
    for (index, (record, &(fs, ft))) in image[INPUTS..OUTPUTS]
        .as_chunks_mut::<INPUT_BYTES>()
        .0
        .iter_mut()
        .zip(operands)
        .enumerate()
    {
        record[..8].copy_from_slice(&fs.to_be_bytes());
        record[8..16].copy_from_slice(&ft.to_be_bytes());
        record[16..20].copy_from_slice(&fcsr(first + index as u32).to_be_bytes());
    }
    let mut machine =
        Machine::load_kernel_test_program(PhysicalAddress(0), VirtualAddress(ENTRY), &image)
            .unwrap();
    let end = VirtualAddress(ENTRY + 4 * END as u64);
    // A run returns at each delivered exception; continue to the end.
    let mut budget = 64 * CHUNK as u64;
    loop {
        let request = RunRequest {
            instruction_budget: budget,
            stop_at: Some(end),
            event_at: None,
        };
        let report = match engine {
            Engine::Reference => machine.run(request),
            Engine::IntegerIr => {
                let report = machine.run_integer_ir(request);
                // Every instruction here, the handler included, has IR.
                assert_eq!(report.ir_retired, report.run.retired, "word {word:08x}");
                report.run
            }
        };
        budget -= report.retired;
        match report.exit {
            ExecutionExit::ReachedPc => break,
            ExecutionExit::FloatingPointExceptionDelivered => {}
            exit => panic!("word {word:08x}: {exit:?}"),
        }
    }
    let output = machine
        .observe_bytes(
            PhysicalAddress(OUTPUTS as u32),
            operands.len() * OUTPUT_BYTES,
        )
        .unwrap();
    output
        .as_chunks::<OUTPUT_BYTES>()
        .0
        .iter()
        .map(|record| {
            (
                u64::from_be_bytes(record[..8].try_into().unwrap()),
                u32::from_be_bytes(record[8..12].try_into().unwrap()),
            )
        })
        .collect()
}

/// Fold the iterations like the ROM. `width` masks a single-width result
/// to the 32 bits that the ROM reads from f4.
fn hash(
    word: u32,
    iterations: u32,
    width: u64,
    mut operands: impl FnMut() -> (u64, u64),
    engine: Engine,
) -> u64 {
    let mut hash = 0u64;
    let mut f4 = 0;
    let mut first = 0;
    while first < iterations {
        let count = (iterations - first).min(CHUNK as u32);
        let inputs: Vec<_> = (0..count).map(|_| operands()).collect();
        for (result, fcsr) in run_chunk(word, f4, &inputs, first, engine) {
            f4 = result;
            hash = hash.wrapping_mul(397) ^ (result & width);
            hash = hash.wrapping_mul(397) ^ u64::from(fcsr);
        }
        first += count;
    }
    hash
}

fn hash32(word: u32, iterations: u32, engine: Engine) -> u64 {
    let mut random = Rand32::new(0);
    hash(
        word,
        iterations,
        u64::from(u32::MAX),
        || (u64::from(random.next()), u64::from(random.next())),
        engine,
    )
}

fn hash64(word: u32, iterations: u32, engine: Engine) -> u64 {
    let mut random = Rand64::new(0);
    hash(
        word,
        iterations,
        u64::MAX,
        || (random.next(), random.next()),
        engine,
    )
}

// op.fmt f4, f0, f2 and unary op.fmt f4, f0.
const ADD_S: u32 = 0x4602_0100;
const ADD_D: u32 = 0x4622_0100;
const SUB_S: u32 = 0x4602_0101;
const SUB_D: u32 = 0x4622_0101;
const MUL_S: u32 = 0x4602_0102;
const MUL_D: u32 = 0x4622_0102;
const DIV_S: u32 = 0x4602_0103;
const DIV_D: u32 = 0x4622_0103;
const SQRT_S: u32 = 0x4600_0104;
const SQRT_D: u32 = 0x4620_0104;
const CVT_S_W: u32 = 0x4680_0120;
const CVT_W_S: u32 = 0x4600_0124;

/// (instruction, double width, iterations, console hash) from the ROM's
/// quick tests.
const QUICK: [(u32, bool, u32, u64); 12] = [
    (ADD_S, false, 3000, 0x341a_a5e3_310b_4ab0),
    (ADD_D, true, 3000, 0xe888_e60d_c53b_5a03),
    (SUB_S, false, 3000, 0xa56d_beaf_17cd_7173),
    (SUB_D, true, 3000, 0x79d3_b74f_1bc3_ff24),
    (MUL_S, false, 2000, 0x1707_88e9_b03e_2c0a),
    (MUL_D, true, 2000, 0x15e6_d768_53f4_df59),
    (DIV_S, false, 2000, 0x55c6_8396_00fd_0fa2),
    (DIV_D, true, 2000, 0xa2ae_9ba9_a3fe_c554),
    (SQRT_S, false, 2000, 0x0276_c42a_0e3a_11a1),
    (SQRT_D, true, 2000, 0x6cb8_9862_81ef_ca80),
    (CVT_S_W, false, 2000, 0x8ac0_9585_da53_7355),
    (CVT_W_S, false, 2000, 0x41ca_0130_57f7_2659),
];

/// The ROM's stress tests, with the same operand streams.
const STRESS: [(u32, bool, u32, u64); 12] = [
    (ADD_S, false, 3_000_000, 0x464c_fdae_544a_9be0),
    (ADD_D, true, 3_000_000, 0x25d2_61c1_4617_031e),
    (SUB_S, false, 3_000_000, 0x5906_d66d_6ed3_5481),
    (SUB_D, true, 3_000_000, 0xe6de_e76e_5196_222f),
    (MUL_S, false, 2_000_000, 0xd6fc_bec0_926c_c113),
    (MUL_D, true, 2_000_000, 0xe2c0_5aae_c9cc_1dc4),
    (DIV_S, false, 2_000_000, 0x76ef_e398_daa1_0453),
    (DIV_D, true, 2_000_000, 0xf64e_b203_f41f_e776),
    (SQRT_S, false, 2_000_000, 0x4fde_4820_2eec_2625),
    (SQRT_D, true, 2_000_000, 0x88ed_c4c0_aec1_2da4),
    (CVT_S_W, false, 2_000_000, 0x1adc_1603_2524_5c23),
    (CVT_W_S, false, 2_000_000, 0x1e1b_3c37_5a34_d773),
];

fn check(cases: &[(u32, bool, u32, u64)], engines: &[Engine]) {
    let mut mismatches = Vec::new();
    for &(word, double, iterations, expected) in cases {
        for &engine in engines {
            let actual = if double {
                hash64(word, iterations, engine)
            } else {
                hash32(word, iterations, engine)
            };
            if actual != expected {
                mismatches.push(format!(
                    "word {word:08x} {:?}: {actual:016x}, console {expected:016x}",
                    matches!(engine, Engine::IntegerIr).then_some("IR")
                ));
            }
        }
    }
    assert!(mismatches.is_empty(), "{mismatches:#?}");
}

#[test]
fn operand_streams_match_oorandom() {
    // First outputs of oorandom 11.1.5 Rand32::new(0) and Rand64::new(0).
    let mut random = Rand32::new(0);
    let first32: Vec<_> = (0..3).map(|_| random.next()).collect();
    let mut random = Rand64::new(0);
    let first64: Vec<_> = (0..3).map(|_| random.next()).collect();
    assert_eq!(first32, OORANDOM32);
    assert_eq!(first64, OORANDOM64);
}

const OORANDOM32: [u32; 3] = [0x348a_463f, 0x4f20_5a1b, 0x2946_c488];
const OORANDOM64: [u64; 3] = [
    0x56b0_90d8_7381_1c9b,
    0x0029_c090_46e3_6dc1,
    0x0589_bf6c_9b36_2f8f,
];

#[test]
fn quick_hashes_match_the_console() {
    check(&QUICK, &[Engine::Reference, Engine::IntegerIr]);
}

#[test]
#[ignore = "millions of iterations; run in release"]
fn stress_hashes_match_the_console() {
    check(&STRESS, &[Engine::Reference, Engine::IntegerIr]);
}
