// SPDX-License-Identifier: GPL-3.0-or-later

//! Compiled blocks against the interpreter on generated microcode: the full
//! hashed RSP state and each window's result must match.

use super::{Blocks, Job, MAX_ENTRIES, RspIssueStats, RspPrepared, Stage, interpreted};
use crate::rsp::{NoLocalDpc, Rsp};
use crate::{GuestTime, PhysicalAddress};
use sha2::{Digest, Sha256};

const VMUDH: u32 = 0x4a02_08c7; // vmudh v3, v1, v2
const MTC0_SEMAPHORE: u32 = 0x4080_3800;
const BREAK: u32 = 0x0000_000d;
const UNKNOWN: u32 = 0xfc00_0000;
const PROGRAM_WORDS: u32 = 48;
const VECTOR_ARITHMETIC: bool = cfg!(any(
    target_arch = "x86_64",
    all(target_arch = "aarch64", target_endian = "little")
));

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        // SplitMix64.
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }

    fn pick<T: Copy>(&mut self, values: &[T]) -> T {
        values[self.below(values.len() as u64) as usize]
    }

    /// Mostly a few registers, so results feed loads, stores and branches.
    fn register(&mut self) -> u32 {
        if self.below(8) == 0 {
            self.below(32) as u32
        } else {
            self.pick(&[0, 1, 2, 3, 4, 5, 31])
        }
    }
}

fn r_type(rs: u32, rt: u32, rd: u32, shift: u32, function: u32) -> u32 {
    rs << 21 | rt << 16 | rd << 11 | shift << 6 | function
}

fn i_type(opcode: u32, rs: u32, rt: u32, immediate: u32) -> u32 {
    opcode << 26 | rs << 21 | rt << 16 | (immediate & 0xffff)
}

fn word(random: &mut Random, index: u32) -> u32 {
    let (rs, rt, rd) = (random.register(), random.register(), random.register());
    let small_offset = (random.below(17) as i32 - 8) as u32;
    match random.below(53) {
        0..=9 => {
            let function = random.pick(&[
                0x00, 0x02, 0x03, 0x04, 0x06, 0x07, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27,
                0x2a, 0x2b,
            ]);
            let shifts_by_immediate = matches!(function, 0x00 | 0x02 | 0x03);
            // Rarely set a field the interpreter refuses.
            let invalid = random.below(30) == 0;
            let shift = if shifts_by_immediate || invalid {
                random.below(32) as u32
            } else {
                0
            };
            let rs = if shifts_by_immediate && !invalid {
                0
            } else {
                rs
            };
            r_type(rs, rt, rd, shift, function)
        }
        10..=17 => {
            let opcode = random.pick(&[8, 9, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f]);
            let rs = if opcode == 0x0f && random.below(10) != 0 {
                0
            } else {
                rs
            };
            i_type(opcode, rs, rt, random.next() as u32)
        }
        18..=26 => {
            let opcode = random.pick(&[0x20, 0x21, 0x23, 0x24, 0x25, 0x27, 0x28, 0x29, 0x2b, 0x22]);
            let offset = if random.below(2) == 0 {
                random.next() as u32
            } else {
                random.below(16) as u32
            };
            i_type(opcode, random.pick(&[0, 1, 2, 6, 7]), rt, offset)
        }
        27..=31 => {
            let (opcode, rt) = random.pick(&[
                (1, 0),
                (1, 1),
                (1, 16),
                (1, 17),
                (4, rt),
                (5, rt),
                (6, 0),
                (7, 0),
                (6, 3),
                (1, 5),
            ]);
            i_type(opcode, rs, rt, small_offset)
        }
        32 | 33 => {
            let target = (index as i64 + random.below(17) as i64 - 8).rem_euclid(1024) as u32;
            (2 + random.below(2) as u32) << 26 | target
        }
        34 => {
            // JR, JALR, or one with nonzero reserved bits.
            let function = 8 + random.below(2) as u32;
            let rd = if function == 9 { rd } else { 0 };
            let reserved = if random.below(10) == 0 { 1 << 6 } else { 0 };
            r_type(random.pick(&[6, 7, 31]), 0, rd, 0, function) | reserved
        }
        35 | 36 => VMUDH,
        37 => {
            // Moves that only the RSP can notice, rarely one that others can.
            let (move_to, register) = random.pick(&[
                (0, 0),
                (0, 1),
                (0, 2),
                (0, 3),
                (0, 5),
                (0, 6),
                (0, 7),
                (0, 7),
                (4, 0),
                (4, 1),
                (4, 7),
                (4, 4),
            ]);
            0x4000_0000 | move_to << 21 | rt << 16 | register << 11
        }
        38 => {
            if random.below(4) == 0 {
                BREAK
            } else {
                UNKNOWN
            }
        }
        39 => 0x4000_2000 | rt << 16, // MFC0 rt, SP_STATUS
        40..=51 => vector_word(random),
        _ => 0, // NOP
    }
}

/// COP2 compute and moves, LWC2 and SWC2, with some refused encodings.
fn vector_word(random: &mut Random) -> u32 {
    let field = |random: &mut Random| random.below(32) as u32;
    let (vt, vs, vd) = (field(random), field(random), field(random));
    match random.below(10) {
        0..=4 => {
            let element = random.below(16) as u32;
            0x4a00_0000 | element << 21 | vt << 16 | vs << 11 | vd << 6 | random.below(64) as u32
        }
        5 | 6 => {
            // MFC2, CFC2, MTC2, CTC2; rarely a refused move.
            let rs = random.pick(&[0, 2, 4, 6, 0, 2, 4, 6, 1, 5]);
            let low = if random.below(20) == 0 { 1 } else { 0 };
            0x4800_0000
                | rs << 21
                | random.register() << 16
                | vs << 11
                | (random.below(16) as u32) << 7
                | low
        }
        _ => {
            let opcode = random.pick(&[0x32, 0x3a]);
            let subtype = random.below(13) as u32;
            let base = random.pick(&[0, 1, 2, 6, 7]);
            opcode << 26
                | base << 21
                | vt << 16
                | subtype << 11
                | (random.below(16) as u32) << 7
                | random.below(128) as u32
        }
    }
}

fn digest(rsp: &Rsp) -> [u8; 32] {
    let mut hash = Sha256::new();
    rsp.hash_state(&mut hash);
    hash.finalize().into()
}

fn program(random: &mut Random) -> Rsp {
    program_at(random, 0)
}

/// The same program as [`program`] for the same random state, loaded and
/// started `shift` words further into IMEM.
fn program_at(random: &mut Random, shift: u32) -> Rsp {
    let mut rsp = Rsp::default();
    for index in 0..PROGRAM_WORDS {
        let address = PhysicalAddress(0x0400_1000 + 4 * (index + shift));
        assert!(rsp.write_local_word(address, word(random, index)));
    }
    for index in 0..1024 {
        if random.below(4) == 0 {
            let address = PhysicalAddress(0x0400_0000 + 4 * index);
            assert!(rsp.write_local_word(address, random.next() as u32));
        }
    }
    for register in &mut rsp.registers[1..] {
        *register = random.next() as u32;
    }
    // Jump registers point into the program; bases sit near the DMEM wrap.
    rsp.registers[6] = 4 * (random.below(u64::from(PROGRAM_WORDS)) as u32 + shift);
    rsp.registers[7] = 0xff8 + random.below(16) as u32;
    rsp.registers[31] = 4 * (random.below(u64::from(PROGRAM_WORDS)) as u32 + shift);
    for vector in 0..32 {
        for byte in (0..16).step_by(2) {
            rsp.vector.write_scalar(vector, byte, random.next() as u32);
        }
    }
    rsp.pc = (4 * shift) as u16;
    rsp.enable_cpu_clock();
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 1));
    rsp
}

/// Run one program through local windows of random phase and length on
/// both paths, stepping the ordinary tick at each stop.
fn compare(seed: u64, blocks: &mut Blocks) {
    compare_at(seed, blocks, 0);
}

/// [`compare`] with the program `shift` words further into IMEM.
fn compare_at(seed: u64, blocks: &mut Blocks, shift: u32) {
    let mut random = Random(seed);
    let mut raw = program_at(&mut random, shift);
    let mut candidate = raw.clone();
    let mut now = random.below(3) + 30;
    let mut saved = raw.clone();
    let mut single = Blocks::interpreter();
    single.enable_issue_stats();
    let total = |s: RspIssueStats| s.generated + s.helpers + s.jumps + s.outside;
    let start = blocks.issue_stats().unwrap();
    for window in 0..40 {
        match random.below(12) {
            // Restore an earlier state, as a lead does, with its own IMEM.
            0 => {
                raw.clone_from(&saved);
                candidate.clone_from(&saved);
            }
            1 => saved.clone_from(&raw),
            _ => {}
        }
        if random.below(12) == 0 {
            // A CPU or DMA write replaces a word between windows.
            let index = random.below(u64::from(PROGRAM_WORDS)) as u32;
            let replacement = word(&mut random, index);
            for rsp in [&mut raw, &mut candidate] {
                let address = PhysicalAddress(0x0400_1000 + 4 * (index + shift));
                assert!(rsp.write_local_word(address, replacement));
            }
        }
        if !raw.local_clock_ready() {
            break;
        }
        // Mostly short windows that cut blocks; sometimes long ones that
        // fit the longest blocks.
        let limit = if random.below(8) == 0 {
            random.below(240)
        } else {
            random.below(60)
        };
        let time = GuestTime::from_ticks(now);
        let expected = raw.run_local_clocks_mode::<false>(time, limit, &mut single);
        let result = candidate.run_local_clocks(time, limit, blocks);
        assert_eq!(result, expected, "seed {seed}, window {window}");
        assert_eq!(
            total(blocks.issue_stats().unwrap()) - total(start),
            single.issue_stats().unwrap().outside,
            "local issues at seed {seed}, window {window}"
        );
        assert_eq!(
            blocks.issue_stats().unwrap().pairs - start.pairs,
            single.issue_stats().unwrap().pairs,
            "local pairs at seed {seed}, window {window}"
        );
        assert_eq!(
            digest(&candidate),
            digest(&raw),
            "seed {seed}, window {window}"
        );
        now += expected.0;
        if expected.0 < limit || expected.1.is_some() {
            // The ordinary tick issues the stop word, retries a refusal, or
            // runs the CPU-clocked interlock path.
            let expected = raw.cpu_clock_tick(&mut NoLocalDpc);
            assert_eq!(candidate.cpu_clock_tick(&mut NoLocalDpc), expected);
            assert_eq!(digest(&candidate), digest(&raw), "seed {seed}");
            now += 1;
        }
    }
}

fn compare_cold_and_hot(seed: u64, blocks: &mut Blocks) {
    compare(seed, blocks);
    // Short random windows rarely reach the promotion threshold. Replay the
    // same program and its restore points with eligible code one run away.
    for code in &mut blocks.code {
        code.until_promotion = code.until_promotion.min(1);
    }
    compare(seed, blocks);
}

fn enabled() -> Blocks {
    let mut blocks = Blocks::default();
    blocks.set_enabled(true);
    blocks.enable_issue_stats();
    blocks
}

#[test]
fn compiled_blocks_match_the_interpreter_on_generated_microcode() {
    // One cache for every program, so blocks at the same PC and pipeline
    // must also be told apart by their IMEM words.
    let mut blocks = enabled();
    for seed in 0..300 {
        compare_cold_and_hot(seed, &mut blocks);
    }
    let stats = blocks.stats();
    assert!(stats.compiled > 100, "{stats:?}");
    assert!(stats.transfer_words > 0, "{stats:?}");
    assert!(stats.runs > 1000, "{stats:?}");
    assert!(stats.interpreted > 1000, "{stats:?}");
}

/// Have the fast engine ask for every block it has met at its next start.
fn end_cold_starts(blocks: &mut Blocks) {
    for code in &mut blocks.code {
        if let Stage::Cold(starts) = &mut code.stage {
            *starts = 0;
        }
    }
}

/// Compile every block the fast engine has met, and wait for the plans.
fn compile_all(blocks: &mut Blocks) {
    for index in 0..blocks.code_at.len() {
        for position in blocks.code_at[index].clone() {
            if let Stage::Cold(_) = blocks.code[position].stage {
                blocks.compile(4 * index as u16, position);
            }
        }
    }
    blocks.take_made(true);
}

/// Give every block of the fast engine that can have one its larger plan.
fn promote_all(blocks: &mut Blocks) {
    for index in 0..blocks.code_at.len() {
        for &position in &blocks.code_at[index] {
            let code = &mut blocks.code[position];
            if code.until_promotion != 0 {
                code.until_promotion = 0;
                blocks.compilation.ask(Job {
                    camera: false,
                    position,
                    pc: 4 * index as u16,
                    words: code.words.clone(),
                    promote: true,
                });
            }
        }
    }
    blocks.take_made(true);
}

/// Run one program without a pipeline, through windows of random length, and
/// compare each window's state and words done with those of single steps.
/// Overlays and earlier states return, some programs run over the end of IMEM,
/// and some change where nothing runs.
fn compare_untimed(seed: u64, blocks: &mut Blocks) {
    compare_marks(seed, blocks, false);
}

fn compare_marks(seed: u64, blocks: &mut Blocks, marked: bool) {
    let mut random = Random(seed);
    let mut stepped = program(&mut random);
    let shift = random.pick(&[0, 0, 500, 1000]);
    let at = |index: u32| PhysicalAddress(0x0400_1000 + 4 * ((index + shift) & 0x3ff));
    let pc = |random: &mut Random| {
        ((random.below(u64::from(PROGRAM_WORDS)) as u32 + shift) as u16 * 4) & Rsp::PC_MASK
    };
    let mut overlays = [[0; PROGRAM_WORDS as usize]; 3];
    for index in 0..PROGRAM_WORDS {
        let original = word(&mut random, index);
        for overlay in &mut overlays {
            overlay[index as usize] = if random.below(20) == 0 {
                word(&mut random, index)
            } else {
                original
            };
        }
    }
    stepped.pc = pc(&mut random);
    stepped.track_camera(marked, false);
    if let Some(c) = &mut stepped.memory.camera {
        for address in (0..4096).step_by(64) {
            c.projection(address);
        }
    }
    let mut candidate = stepped.clone();
    let mut saved = stepped.clone();
    for window in 0..60 {
        match random.below(12) {
            0 => {
                let index = random.below(u64::from(PROGRAM_WORDS)) as u32;
                let replacement = word(&mut random, index);
                for rsp in [&mut stepped, &mut candidate] {
                    assert!(rsp.write_local_word(at(index), replacement));
                }
            }
            1 => {
                let overlay = random.pick(&overlays);
                let unused = random.next() as u32;
                for rsp in [&mut stepped, &mut candidate] {
                    for (index, word) in (0..).zip(overlay) {
                        assert!(rsp.write_local_word(at(index), word));
                    }
                    assert!(rsp.write_local_word(at(PROGRAM_WORDS + 9), unused));
                }
            }
            2 => saved.clone_from(&candidate),
            3 => {
                stepped.clone_from(&saved);
                candidate.clone_from(&saved);
            }
            _ => {}
        }
        let words = random.below(80);
        let mut expected = 0;
        while expected < words
            && Rsp::local_word(stepped.memory.instruction(stepped.pc))
            && stepped.step_untimed(&mut NoLocalDpc).is_ok()
        {
            expected += 1;
        }
        let total = |s: RspIssueStats| s.generated + s.helpers + s.jumps + s.outside;
        let before = blocks.issue_stats().unwrap();
        let ran = candidate.run_untimed(words, blocks);
        assert_eq!(ran, expected, "seed {seed}, window {window}");
        assert_eq!(total(blocks.issue_stats().unwrap()) - total(before), ran);
        assert_eq!(
            digest(&candidate),
            digest(&stepped),
            "seed {seed}, window {window}"
        );
        if let Some(c) = &candidate.memory.camera {
            c.assert_matches(stepped.memory.camera.as_deref().unwrap());
        }
        if ran < words {
            // Go on elsewhere after a word that is not local.
            let pc = pc(&mut random);
            for rsp in [&mut stepped, &mut candidate] {
                (rsp.pc, rsp.resume_pc, rsp.taken_slot) = (pc, None, false);
            }
        }
    }
}

/// The fast engine runs the same blocks without a pipeline. Changing engines
/// must leave no block of the other one behind.
#[test]
fn untimed_blocks_match_single_steps_on_generated_microcode() {
    let mut blocks = enabled();
    for seed in 0..300 {
        compare_untimed(seed, &mut blocks);
        // Plans arrive meanwhile, and then all are there.
        end_cold_starts(&mut blocks);
        compare_untimed(seed, &mut blocks);
        compile_all(&mut blocks);
        for code in &mut blocks.code {
            code.until_promotion = code.until_promotion.min(1);
        }
        compare_untimed(seed, &mut blocks);
        promote_all(&mut blocks);
        compare_untimed(seed, &mut blocks);
        if seed % 50 == 49 {
            compare(seed, &mut blocks);
        }
    }
    let stats = blocks.stats();
    assert!(stats.compiled > 100, "{stats:?}");
    assert!(stats.runs > 1000, "{stats:?}");
    assert!(!VECTOR_ARITHMETIC || stats.promotions > 10, "{stats:?}");
}

/// A slice can resume in the middle of a loop, including on its delay
/// slot. Reuse the same cache across cuts, IMEM edits and restores.
#[test]
fn slices_resume_inside_a_hot_loop() {
    let start = loaded(
        &[
            i_type(9, 1, 1, 1), // addiu r1, r1, 1
            i_type(9, 2, 2, 3),
            0x4a01_18d0, // vadd v3, v3, v1
            0x0800_0000, // j 0
            i_type(9, 3, 3, 5),
        ],
        0,
    );
    let mut changed = start.clone();
    assert!(changed.write_local_word(PhysicalAddress(0x0400_1010), i_type(9, 3, 3, 7)));
    let mut blocks = enabled();
    for image in [&start, &changed, &start] {
        for cut in 1..=5 {
            let mut saved = image.clone();
            for _ in 0..cut {
                saved.step_untimed(&mut NoLocalDpc).unwrap();
            }
            for words in 0..=10 {
                let mut expected = saved.clone();
                for _ in 0..words {
                    expected.step_untimed(&mut NoLocalDpc).unwrap();
                }
                let mut actual = saved.clone();
                assert_eq!(actual.run_untimed(words, &mut blocks), words);
                assert_eq!(digest(&actual), digest(&expected), "{cut}, {words}");
                compile_all(&mut blocks);
            }
        }
    }
    // A slice can run in blocks without reaching the loop entry, and a
    // long one from its first word.
    for words in [4, 54] {
        let mut resumed = start.clone();
        resumed.step_untimed(&mut NoLocalDpc).unwrap();
        let before = blocks.stats().block_words;
        assert_eq!(resumed.run_untimed(words, &mut blocks), words);
        assert_eq!(blocks.stats().block_words - before, words);
    }
}

/// A halted RSP and one in single-step run nothing here.
#[test]
fn a_stopped_rsp_runs_no_untimed_word() {
    let mut rsp = program(&mut Random(1));
    let mut blocks = enabled();
    rsp.single_step = true;
    assert_eq!(rsp.run_untimed(9, &mut blocks), 0);
    (rsp.single_step, rsp.halted) = (false, true);
    assert_eq!(rsp.run_untimed(9, &mut blocks), 0);
    rsp.halted = false;
    assert_ne!(rsp.run_untimed(9, &mut blocks), 0);
}

/// A longer run, e.g. `PINCH64_RSP_BLOCK_SEEDS=100000`.
#[test]
#[ignore = "long differential run"]
fn compiled_blocks_match_the_interpreter_on_many_seeds() {
    let seeds = std::env::var("PINCH64_RSP_BLOCK_SEEDS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(20_000);
    let (mut blocks, mut untimed) = (enabled(), enabled());
    for seed in 0..seeds {
        compare_cold_and_hot(seed, &mut blocks);
        compare_untimed(seed, &mut untimed);
        compile_all(&mut untimed);
        compare_untimed(seed, &mut untimed);
        promote_all(&mut untimed);
        compare_untimed(seed, &mut untimed);
    }
    let (blocks, untimed) = (blocks.stats(), untimed.stats());
    eprintln!("{blocks:?}\n{untimed:?}");
    // Interpreted blocks would agree with the interpreter without a test.
    assert!(blocks.compiled > seeds && untimed.compiled > seeds);
    assert!(!VECTOR_ARITHMETIC || untimed.promotions > seeds);
}

#[test]
fn status_in_a_branch_slot_samples_each_window_after_the_branch_decision() {
    let mut rsp = Rsp::default();
    for (index, word) in [
        0x0022_0824, // AND r1, r1, r2
        0x1420_fffe, // BNE r1, r0, 0
        0x4001_2000, // MFC0 r1, SP_STATUS
        BREAK,
    ]
    .into_iter()
    .enumerate()
    {
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * index as u32), word));
    }
    rsp.registers[1] = 0x80;
    rsp.registers[2] = 0x80;
    rsp.enable_cpu_clock();
    assert!(rsp.write_reg(Rsp::SP_STATUS, 1));
    let start = rsp.clone();
    let mut blocks = enabled();

    // First branch taken, status zero. The taken-slot idle clock and
    // the remaining MFC0 interlock delay the next AND by two clocks.
    // On reentry the branch falls through before its slot reads SIG0.
    for (command, clocks, pc, status) in [(0, 3, 0, 0), (1 << 10, 5, 12, 0x80)] {
        assert!(rsp.write_reg(Rsp::SP_STATUS, command));
        let mut reference = rsp.clone();
        assert_eq!(rsp.try_block(&mut blocks, clocks - 1), None);
        assert_eq!(digest(&rsp), digest(&reference));
        for _ in 0..clocks {
            reference.cpu_clock_tick(&mut NoLocalDpc).unwrap();
        }
        assert_eq!(rsp.try_block(&mut blocks, clocks), Some(clocks));
        assert_eq!((rsp.pc, rsp.registers[1]), (pc, status));
        assert_eq!(digest(&rsp), digest(&reference));
    }
    assert_eq!((blocks.stats().compiled, blocks.stats().runs), (1, 2));

    // Replacing only the slot must invalidate the cached plan. A status
    // write, a DMA start, a DPC read and a malformed move all stay out.
    for slot in [0x4081_2000, 0x4081_1000, 0x4001_4000, 0x4001_2001] {
        let mut different = start.clone();
        assert!(different.write_local_word(PhysicalAddress(0x0400_1008), slot));
        let before = digest(&different);
        assert_eq!(different.try_block(&mut blocks, 100), None);
        assert_eq!(digest(&different), before);
    }
}

#[test]
fn moves_that_only_the_rsp_can_notice_run_inside_a_block() {
    let mut rsp = Rsp::default();
    for (index, word) in [
        0x4001_3800, // mfc0 r1, SP_SEMAPHORE
        0x4002_3800, // mfc0 r2, SP_SEMAPHORE
        MTC0_SEMAPHORE,
        0x4083_0000, // mtc0 r3, SP_MEM_ADDR
        0x4004_2800, // mfc0 r4, SP_DMA_FULL
        0x4005_3000, // mfc0 r5, SP_DMA_BUSY
        0x4006_2000, // mfc0 r6, SP_STATUS
        BREAK,
    ]
    .into_iter()
    .enumerate()
    {
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * index as u32), word));
    }
    rsp.enable_cpu_clock();
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 1));
    rsp.registers[3] = 0x0123;
    rsp.registers[4..6].fill(9);
    rsp.signals = 0x81;
    let mut raw = rsp.clone();
    let mut blocks = enabled();
    let now = GuestTime::from_ticks(0);
    let expected = raw.run_local_clocks(now, 60, &mut Blocks::interpreter());
    assert_eq!(rsp.run_local_clocks(now, 60, &mut blocks), expected);
    assert_eq!(digest(&rsp), digest(&raw));
    assert_eq!(rsp.pc, 28);
    assert!(!rsp.semaphore);
    assert_eq!(rsp.registers[1..7], [0, 1, 0x0123, 0, 0, 0x81 << 7]);
    assert_eq!((blocks.stats().runs, blocks.stats().block_words), (1, 7));

    // The length starts the transfer from the address that the block set.
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0008), 7));
    assert_eq!(rsp.dma.read(0), Some(0x0120));
    // With a transfer under way the registers change by themselves.
    rsp.pc = 0;
    assert_eq!(rsp.try_untimed_block(&mut blocks, 60), None);
}

/// One block of the fast engine goes on past branches that are not taken and
/// past fixed jumps, and stops at every place where its room can end.
#[test]
fn an_untimed_block_goes_on_until_a_branch_is_taken_or_its_room_ends() {
    let mut start = Rsp::default();
    for (pc, word) in [
        (0, 0x2442_0001),     // addiu r2, r2, 1
        (4, 0x1420_003e),     // bne r1, r0, 0x100
        (8, 0x2463_0001),     // addiu r3, r3, 1
        (12, 0x4a01_18d0),    // vadd v3, v3, v1
        (16, 0x0c00_0010),    // jal 0x40
        (20, 0x2484_0001),    // addiu r4, r4, 1
        (0x40, 0x1443_0004),  // bne r2, r3, 0x54
        (0x44, 0x4a01_18d0),  // vadd v3, v3, v1
        (0x48, 0x0800_0000),  // j 0
        (0x4c, 0x24a5_0001),  // addiu r5, r5, 1
        (0x100, 0x0800_0040), // j 0x100
        (0x104, 0),
    ] {
        assert!(start.write_local_word(PhysicalAddress(0x0400_1000 + pc), word));
    }
    start.vector.write_scalar(1, 0, 3);
    start.enable_cpu_clock();
    assert!(start.write_reg(PhysicalAddress(0x0404_0010), 1));
    for hot in [false, true] {
        let mut blocks = enabled();
        for (first, second) in [(0, 0), (1, 0), (0, 1)] {
            let mut rsp = start.clone();
            (rsp.registers[1], rsp.registers[2]) = (first, second);
            assert_eq!(rsp.run_untimed(20, &mut blocks), 20);
        }
        assert_eq!(blocks.stats().runs, 0);
        compile_all(&mut blocks);
        if hot {
            promote_all(&mut blocks);
        }
        // Not taken, taken at the first branch, and at the second.
        for (first, second) in [(0, 0), (1, 0), (0, 1)] {
            for words in 0..=20 {
                let mut stepped = start.clone();
                (stepped.registers[1], stepped.registers[2]) = (first, second);
                let mut candidate = stepped.clone();
                for _ in 0..words {
                    stepped.step_untimed(&mut NoLocalDpc).unwrap();
                }
                assert_eq!(candidate.run_untimed(words, &mut blocks), words);
                assert_eq!(
                    digest(&candidate),
                    digest(&stepped),
                    "{first} {second}, {words} words"
                );
            }
        }
        // Once hot, the ten words around the loop are one run. Before that
        // each of the four segments is.
        let before = blocks.stats();
        assert_eq!(start.clone().run_untimed(20, &mut blocks), 20);
        let after = blocks.stats();
        assert_eq!(after.runs - before.runs, if hot { 2 } else { 8 });
        assert_eq!(after.block_words - before.block_words, 20);
        let helpers = if hot && VECTOR_ARITHMETIC { 0 } else { 4 };
        assert_eq!(after.interpreted - before.interpreted, helpers);
    }
}

/// Overlays take turns in IMEM. Each one's blocks are read once, also when
/// words that no block runs change with every load.
#[test]
fn returning_programs_keep_their_untimed_blocks() {
    let mut start = Rsp::default();
    start.enable_cpu_clock();
    assert!(start.write_reg(PhysicalAddress(0x0404_0010), 1));
    let mut blocks = enabled();
    let programs = super::MAX_PROGRAMS as u32 + 2;
    let mut load = 0;
    for round in 0..3 {
        for program in 1..=programs {
            load += 1;
            let mut rsp = start.clone();
            for (pc, word) in [
                (0, i_type(9, 0, 1, program)), // addiu r1, r0, program
                (4, 0x0800_0008),              // j 0x20
                (8, i_type(9, 2, 2, 1)),       // addiu r2, r2, 1
                (0x20, i_type(9, 1, 3, 1)),    // addiu r3, r1, 1
                (0x24, 0x0800_0000),           // j 0
                (0x28, i_type(9, 4, 4, 1)),    // addiu r4, r4, 1
                (0x800, load),
            ] {
                assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + pc), word));
            }
            assert_eq!(rsp.run_untimed(12, &mut blocks), 12);
            assert_eq!(rsp.registers[1..5], [program, 2, program + 1, 2]);
        }
        if round == 0 {
            assert_eq!(blocks.stats().compiled, 0);
            compile_all(&mut blocks);
        }
        // A block goes on past its jump, so both hold the program's number.
        assert_eq!(blocks.stats().builds, 2 * u64::from(programs), "{round}");
        assert!(blocks.programs.len() <= super::MAX_PROGRAMS);
    }
    let stats = blocks.stats();
    assert_eq!(stats.compiled, 2 * u64::from(programs));
    assert_eq!(stats.block_words, 2 * 12 * u64::from(programs));
}

/// Positions in the code don't outlive it, nor do refusals of the host's
/// compiler leave a word undone.
#[test]
fn a_flush_leaves_no_untimed_start_behind() {
    let mut start = Rsp::default();
    for (pc, word) in [(4, 0x0800_0000), (8, i_type(9, 1, 2, 1))] {
        assert!(start.write_local_word(PhysicalAddress(0x0400_1000 + pc), word));
    }
    start.enable_cpu_clock();
    assert!(start.write_reg(PhysicalAddress(0x0404_0010), 1));
    let run = |blocks: &mut Blocks, number: u32| {
        let mut rsp = start.clone();
        let word = i_type(9, 0, 1, number); // addiu r1, r0, number
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000), word));
        assert_eq!(rsp.run_untimed(6, blocks), 6);
        assert_eq!(rsp.registers[1..3], [number, number + 1]);
    };
    let mut blocks = enabled();
    let mut number = 8;
    while blocks.stats().flushes < 2 {
        number += 1;
        run(&mut blocks, number);
        // Compiling everything would only take longer.
        if !(40..MAX_ENTRIES - 40).contains(&blocks.code.len()) {
            compile_all(&mut blocks);
            run(&mut blocks, number - 7);
            run(&mut blocks, number);
        }
    }
    assert!(blocks.stats().runs > 300);
    // The same programs again, now with other positions.
    for numbers in [[1, 2, 3, 4], [4, 3, 2, 1]] {
        blocks.set_enabled(false);
        blocks.set_enabled(true);
        for number in numbers {
            run(&mut blocks, number);
            compile_all(&mut blocks);
            run(&mut blocks, number);
        }
    }

    blocks
        .compilation
        .attempt(|| Err(pinch64_native::CompileError::Publication("denied".into())));
    let compiled = blocks.stats().compiled;
    for _ in 0..2 {
        run(&mut blocks, 1);
        compile_all(&mut blocks);
    }
    assert_eq!(blocks.stats().compiled, compiled);
}

#[test]
fn the_fast_engine_goes_on_while_a_block_with_enough_starts_compiles() {
    let mut start = Rsp::default();
    for (index, word) in [i_type(9, 2, 2, 1), i_type(9, 3, 3, 1), 0x0800_0000, 0]
        .into_iter()
        .enumerate()
    {
        let address = PhysicalAddress(0x0400_1000 + 4 * index as u32);
        assert!(start.write_local_word(address, word));
    }
    start.enable_cpu_clock();
    assert!(start.write_reg(PhysicalAddress(0x0404_0010), 1));
    let mut blocks = enabled();
    let mut rsp = start.clone();
    let laps = u64::from(super::COLD_STARTS);
    assert_eq!(rsp.run_untimed(4 * laps, &mut blocks), 4 * laps);
    let stats = blocks.stats();
    assert_eq!((stats.builds, stats.compiled, stats.runs), (1, 0, 0));
    assert!(blocks.compilation.compiler.is_none());
    // The next start asks, and this thread takes the plan only at a start.
    assert_eq!(rsp.run_untimed(4, &mut blocks), 4);
    let stats = blocks.stats();
    assert_eq!((stats.builds, stats.compiled, stats.runs), (1, 0, 0));
    assert!(matches!(blocks.code[0].stage, Stage::Asked));
    blocks.take_made(true);
    assert_eq!(rsp.run_untimed(4, &mut blocks), 4);
    let stats = blocks.stats();
    assert_eq!((stats.builds, stats.compiled, stats.runs), (1, 1, 1));
    assert_eq!(rsp.registers[2], u32::from(super::COLD_STARTS) + 2);

    // Without waiting it comes too, sooner or later.
    let mut blocks = enabled();
    let limit = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while blocks.stats().runs == 0 {
        assert_eq!(rsp.run_untimed(4, &mut blocks), 4);
        assert!(std::time::Instant::now() < limit);
    }

    // The pipeline model compiles a block at its first start.
    let mut blocks = enabled();
    let clocks = 8;
    assert!(start.clone().try_block(&mut blocks, clocks).is_some());
    assert_eq!(blocks.stats().compiled, 1);
}

/// The first plan runs on until the larger one is there. A cache dropped
/// meanwhile gets neither.
#[test]
fn a_block_keeps_its_plan_while_the_larger_one_compiles() {
    let mut start = Rsp::default();
    for (index, word) in [0x4a01_18d0, 0x4a01_18d0, 0x0800_0000, 0]
        .into_iter()
        .enumerate()
    {
        let address = PhysicalAddress(0x0400_1000 + 4 * index as u32);
        assert!(start.write_local_word(address, word)); // vadd v3, v3, v1
    }
    start.enable_cpu_clock();
    assert!(start.write_reg(PhysicalAddress(0x0404_0010), 1));
    let mut blocks = enabled();
    let run = |blocks: &mut Blocks| assert_eq!(start.clone().run_untimed(4, blocks), 4);
    run(&mut blocks);
    compile_all(&mut blocks);
    if !VECTOR_ARITHMETIC {
        return;
    }
    blocks.code[0].until_promotion = 1;
    run(&mut blocks);
    let stats = blocks.stats();
    assert_eq!((stats.runs, stats.promotions), (1, 0));
    blocks.take_made(true);
    run(&mut blocks);
    let stats = blocks.stats();
    assert_eq!((stats.runs, stats.promotions, stats.sum_words), (2, 1, 2));

    // The pipeline model starts anew, and so does the fast engine after it.
    let mut blocks = enabled();
    run(&mut blocks);
    end_cold_starts(&mut blocks);
    run(&mut blocks);
    assert!(blocks.compilation.owed());
    start.clone().try_block(&mut blocks, 100).unwrap();
    assert!(blocks.compilation.compiler.is_none());
    run(&mut blocks);
    blocks.take_made(true);
    let stats = blocks.stats();
    assert_eq!((stats.builds, stats.compiled, stats.runs), (3, 1, 1));
}

/// The thread may be compiled code that a frontend unloads after the machine,
/// so it ends first, whatever is still queued. One that panics leaves its
/// blocks to the interpreter, and later ones compile at once.
#[test]
fn the_compiling_thread_ends_with_its_owner_and_can_fail() {
    let job = |words: &[u32]| Job {
        camera: false,
        position: 0,
        pc: 0,
        words: words.into(),
        promote: false,
    };
    let mut compiler = super::Compiler::start().unwrap();
    let running = compiler.running.clone();
    for _ in 0..200 {
        assert!(compiler.ask(job(&[ADDIU_4; 40])));
    }
    drop(compiler);
    assert_eq!(running.strong_count(), 0);

    let start = loaded(&[ADDIU_4, ADDIU_4, ADDIU_4, BREAK], 0);
    let mut blocks = enabled();
    assert_eq!(start.clone().run_untimed(3, &mut blocks), 3);
    // Words that no block covers.
    assert!(blocks.compilation.ask(job(&[BREAK])));
    blocks.take_made(true);
    assert!(!blocks.compilation.owed());
    end_cold_starts(&mut blocks);
    let mut rsp = start.clone();
    assert_eq!(rsp.run_untimed(3, &mut blocks), 3);
    assert_eq!((rsp.registers[4], blocks.stats().runs), (3, 1));
}

/// A run that trains a compiler profile must not depend on a second thread.
#[test]
fn blocks_can_compile_without_the_thread() {
    let start = loaded(&[ADDIU_4, ADDIU_4, ADDIU_4, BREAK], 0);
    let mut blocks = enabled();
    blocks.compile_in_place();
    let run = |blocks: &mut Blocks| assert_eq!(start.clone().run_untimed(3, blocks), 3);
    run(&mut blocks);
    end_cold_starts(&mut blocks);
    run(&mut blocks);
    let stats = blocks.stats();
    assert_eq!((stats.compiled, stats.runs), (1, 1));
    assert!(blocks.compilation.compiler.is_none());
}

#[test]
fn a_changed_word_late_in_a_trace_is_run_as_it_stands() {
    let mut start = Rsp::default();
    for index in 0..0x400 {
        let word = match index {
            2 => 0x1420_0080, // bne r1, r0, never taken
            _ => i_type(9, 2, 2, 1),
        };
        assert!(start.write_local_word(PhysicalAddress(0x0400_1000 + 4 * index), word));
    }
    start.enable_cpu_clock();
    assert!(start.write_reg(PhysicalAddress(0x0404_0010), 1));
    let mut blocks = enabled();
    let words = super::MAX_UNTIMED_WORDS as u64;
    assert_eq!(start.clone().run_untimed(words, &mut blocks), words);
    compile_all(&mut blocks);
    promote_all(&mut blocks);
    let run = |start: &Rsp, blocks: &mut Blocks| {
        let runs = blocks.stats().runs;
        let mut rsp = start.clone();
        assert_eq!(rsp.run_untimed(words, blocks), words);
        (rsp.registers[2], blocks.stats().runs - runs)
    };
    run(&start, &mut blocks);
    let whole = words as u32 - 1;
    assert_eq!(
        run(&start, &mut blocks),
        (whole, 1),
        "one trace holds them all"
    );
    for index in 3..words as u32 {
        let mut changed = start.clone();
        let address = PhysicalAddress(0x0400_1000 + 4 * index);
        assert!(changed.write_local_word(address, i_type(9, 2, 2, 0x100)));
        assert_eq!(run(&changed, &mut blocks).0, whole + 0xff, "word {index}");
    }
}

#[test]
fn a_block_takes_the_interpreters_clocks_and_exit_pipeline() {
    let words = [
        0x8c01_0000, // lw r1, 0(r0)
        0x0021_1021, // addu r2, r1, r1: two clocks wait for the load
        0x1042_0003, // beq r2, r2, to the target
        0x2403_0005, // addiu r3, r0, 5 (taken slot, then an idle clock)
        0x2404_0006, // skipped
        0x2404_0007, // skipped
        0x2405_0008, // target
        BREAK,
    ];
    let mut raw = Rsp::default();
    for (index, word) in words.into_iter().enumerate() {
        let address = PhysicalAddress(0x0400_1000 + 4 * index as u32);
        assert!(raw.write_local_word(address, word));
    }
    assert!(raw.write_local_word(PhysicalAddress(0x0400_0000), 0x0102_0304));
    raw.enable_cpu_clock();
    assert!(raw.write_reg(PhysicalAddress(0x0404_0010), 1));
    let mut candidate = raw.clone();
    let mut blocks = enabled();
    let time = GuestTime::from_ticks(30);
    // The block takes six clocks (four issues, two interlock clocks), due at
    // ticks 32, 33, 35, 36, 38 and 39. A window through 38 is too short.
    for limit in [8, 9] {
        let mut raw = raw.clone();
        let mut candidate = candidate.clone();
        let expected = raw.run_local_clocks_mode::<false>(time, limit, &mut Blocks::interpreter());
        assert_eq!(
            candidate.run_local_clocks(time, limit, &mut blocks),
            expected
        );
        assert_eq!(digest(&candidate), digest(&raw));
    }
    assert_eq!(blocks.stats().runs, 1);
    let expected = raw.run_local_clocks_mode::<false>(time, 20, &mut Blocks::interpreter());
    assert_eq!(candidate.run_local_clocks(time, 20, &mut blocks), expected);
    assert_eq!(digest(&candidate), digest(&raw));
    assert_eq!(candidate.pc, 28);
    assert_eq!(
        candidate.registers[1..6],
        [0x0102_0304, 0x0204_0608, 5, 0, 8]
    );
    assert_eq!(blocks.stats().runs, 2);
    assert_eq!(blocks.stats().clocks, 12);
    // Three ordinary issues in the short window and one at the target.
    // Neither load waits nor the idle tick after the slot issue a word.
    assert_eq!(
        blocks.issue_stats().unwrap(),
        RspIssueStats {
            generated: 8,
            outside: 4,
            ..Default::default()
        }
    );
}

#[test]
fn jump_targets_and_taken_slot_waits_survive_a_slot_overwrite() {
    let mut blocks = enabled();
    for (word, r1, target, wait) in [
        (0x0800_0009, 0, 36, true),      // J 36
        (0x0020_0008, 0x1027, 36, true), // JR r1
        (0x0020_0008, 0x2b, 40, true),
        (0x1420_0008, 1, 36, true), // BNE r1, zero
        (0x1420_0008, 0, 8, false),
    ] {
        let mut rsp = Rsp::default();
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000), word));
        // The delay slot overwrites the branch input or jump register.
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1004), 0x2401_000c));
        rsp.registers[1] = r1;
        rsp.enable_cpu_clock();
        assert!(rsp.write_reg(Rsp::SP_STATUS, 1));
        let mut single = rsp.clone();
        assert_eq!(rsp.try_block(&mut blocks, 2), Some(2));
        single.cpu_clock_tick(&mut NoLocalDpc).unwrap();
        single.cpu_clock_tick(&mut NoLocalDpc).unwrap();
        assert_eq!(digest(&rsp), digest(&single));
        assert_eq!((rsp.pc, rsp.registers[1]), (target, 12));
        rsp.cpu_clock_tick(&mut NoLocalDpc).unwrap();
        assert_eq!(rsp.pc, if wait { target } else { target + 4 });
    }
    assert_eq!((blocks.stats().compiled, blocks.stats().runs), (3, 5));
}

#[test]
fn issues_count_words_even_when_a_jump_emits_zero_or_two_operations() {
    let mut rsp = Rsp::default();
    let mut blocks = enabled();
    for (index, word) in [
        0x0800_0002, // j 8, resolved by the block exit
        VMUDH,       // interpreted slot
        0x2401_0018, // addiu r1, r0, 24
        0x0020_f809, // jalr r31, r1 (read target and write link)
        0x27e2_0000, // addiu r2, r31, 0
        BREAK,
        BREAK,
    ]
    .into_iter()
    .enumerate()
    {
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * index as u32), word));
    }
    rsp.enable_cpu_clock();
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 1));
    rsp.try_block(&mut blocks, 20).unwrap();
    assert_eq!(rsp.pc, 8);
    assert_eq!(blocks.stats().segment_calls, 0);
    rsp.try_block(&mut blocks, 20).unwrap();
    assert_eq!((rsp.pc, rsp.registers[2]), (24, 20));
    assert_eq!(blocks.stats().segment_calls, 1);
    assert_eq!(
        blocks.issue_stats().unwrap(),
        RspIssueStats {
            generated: 3,
            helpers: 1,
            jumps: 1,
            outside: 0,
            pairs: 0,
        }
    );
}

#[cfg(any(
    target_arch = "x86_64",
    all(target_arch = "aarch64", target_endian = "little")
))]
#[test]
fn promote_only_matching_runs_and_replay_discarded_products() {
    let mut rsp = Rsp::default();
    assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000), 0x0800_0000)); // J 0
    let slot = PhysicalAddress(0x0400_1004);
    assert!(rsp.write_local_word(slot, 0x4a02_080f)); // VMADH v0, v1, v2
    rsp.vector.write_scalar(1, 0, 1);
    rsp.vector.write_scalar(2, 0, 1);
    rsp.enable_cpu_clock();
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 1));
    let initial = rsp.clone();
    let mut blocks = enabled();

    // Count both entry pipelines, including the one with a taken-slot wait.
    // Allow one jump and slot, plus at most the initial idle clock.
    for _ in 1..2048 {
        rsp.try_block(&mut blocks, 3).unwrap();
    }
    assert_eq!(rsp.vector.read_scalar(0, 0), 2047);
    assert_eq!(blocks.stats().compiled, 1);
    assert!(blocks.stats().builds >= 2);
    assert_eq!(rsp.try_block(&mut blocks, 2), None);

    // A different slot at the same PC has its own cold plan.
    let mut different = rsp.clone();
    assert!(different.write_local_word(slot, 0x4a02_0807)); // VMUDH
    different.try_block(&mut blocks, 3).unwrap();
    assert_eq!(different.vector.read_scalar(0, 0), 1);
    assert_eq!(blocks.stats().compiled, 2);
    assert_eq!(blocks.issue_stats().unwrap().helpers, 2048);
    let cold = blocks.stats();
    assert_eq!(
        (cold.runs, cold.interpreted, cold.product_words),
        (2048, 2048, 0)
    );

    let before = rsp.clone();
    blocks.save_lead_issues();
    rsp.try_block(&mut blocks, 3).unwrap();
    assert_eq!(rsp.vector.read_scalar(0, 0), 2048);
    assert_eq!(blocks.stats().compiled, 3);
    assert_eq!(blocks.issue_stats().unwrap().generated, 1);
    blocks.discard_lead_issues();
    assert_eq!(blocks.issue_stats().unwrap().generated, 0);
    let discarded = blocks.stats();
    assert_eq!(
        (
            discarded.runs,
            discarded.interpreted,
            discarded.product_words
        ),
        (2049, 2048, 1)
    );

    let mut replay = before;
    replay.try_block(&mut blocks, 3).unwrap();
    assert_eq!(digest(&replay), digest(&rsp));
    let mut first = initial;
    first.try_block(&mut blocks, 3).unwrap();
    assert_eq!(first.vector.read_scalar(0, 0), 1);
    let stats = blocks.stats();
    assert_eq!(
        (stats.compiled, stats.runs, stats.interpreted),
        (3, 2051, 2048)
    );
    // Three host products include the discarded one. Only two committed.
    assert_eq!((stats.promotions, stats.product_words), (1, 3));
    let compiler = blocks.compilation_stats();
    assert_eq!(compiler.compiled, 3);
    assert_eq!(compiler.compilation_ns, stats.compilation_ns);
    assert_eq!(stats.block_words, 2051 * 2); // jump and slot, including the discarded run
    assert_eq!(stats.segment_calls, 0);
    assert_eq!(
        blocks.issue_stats(),
        Some(RspIssueStats {
            generated: 2,
            helpers: 2048,
            jumps: 2050,
            outside: 0,
            pairs: 0,
        })
    );
    blocks.set_enabled(false);
    assert_eq!(blocks.compilation_stats(), compiler);
    blocks.set_enabled(true);
    assert_eq!(blocks.stats(), stats);
    first.try_block(&mut blocks, 3).unwrap();
    assert_eq!(blocks.stats().interpreted, 2049);
}

#[test]
fn carry_producers_publish_both_flag_halves_to_a_read_and_a_taken_slot() {
    let mut rsp = Rsp::default();
    let words = [
        0x4a02_08d5, // VSUBC v3, v1, v2
        0x4844_0000, // CFC2 r4, VCO
        0x0800_0000, // J 0
        0x4a02_0894, // VADDC v2, v1, v2
    ];
    for (i, word) in words.into_iter().enumerate() {
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * i as u32), word));
    }
    rsp.enable_cpu_clock();
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 1));
    let mut blocks = enabled();
    for _ in 1..2048 {
        rsp.try_block(&mut blocks, 7).unwrap();
    }
    // Extend the rsp_reference carry case to require both top flag bits.
    let left = [0xffff, 0, 0x7fff, 0x8000, 0x8000, 0x7fff, 1, 0x1234];
    let right = [1, 1, 1, 1, 0x8000, 0x7fff, 0xffff, 0xffff];
    for lane in 0..8 {
        rsp.vector.write_scalar(1, lane * 2, left[lane]);
        rsp.vector.write_scalar(2, lane * 2, right[lane]);
    }
    rsp.vector.write_control(0, 0xffff);
    rsp.vector.write_control(1, 0x5aa5);
    rsp.vector.write_control(2, 0x65);
    let mut replay = rsp.clone();
    let mut ordinary = rsp.clone();
    let before = blocks.issue_stats().unwrap();
    blocks.save_lead_issues();
    let clocks = rsp.try_block(&mut blocks, 7).unwrap();
    blocks.discard_lead_issues();
    assert_eq!(blocks.issue_stats(), Some(before));
    assert_eq!(replay.try_block(&mut blocks, clocks), Some(clocks));
    for _ in 0..clocks {
        ordinary.cpu_clock_tick(&mut NoLocalDpc).unwrap();
    }
    assert_eq!(digest(&rsp), digest(&ordinary));
    assert_eq!(digest(&replay), digest(&ordinary));

    // Lanes 1, 6 and 7 borrow. Only 4 and 5 compare equal.
    assert_eq!(rsp.registers[4], 0xffff_cfc2);
    assert_eq!(rsp.vector.read_control(0), 0x00d1); // carry in 0, 4, 6, 7
    assert_eq!(rsp.vector.read_control(1), 0x5aa5);
    assert_eq!(rsp.vector.read_control(2), 0x65);
    let difference = [0xfffe, 0xffff, 0x7ffe, 0x7fff, 0, 0, 2, 0x1235];
    let sum = [0, 1, 0x8000, 0x8001, 0, 0xfffe, 0, 0x1233];
    assert!(rsp.vector.execute(0x4b40_001d)); // VSAR v0, ACC_LO
    for lane in 0..8 {
        assert_eq!(rsp.vector.read_scalar(3, lane * 2) as u16, difference[lane]);
        assert_eq!(rsp.vector.read_scalar(2, lane * 2) as u16, sum[lane]);
        assert_eq!(rsp.vector.read_scalar(0, lane * 2) as u16, sum[lane]);
    }
    let generated = 2 * u64::from(VECTOR_ARITHMETIC);
    assert_eq!(blocks.stats().sum_words, generated * 2); // includes discarded lead
    let committed = blocks.issue_stats().unwrap();
    let read = u64::from(super::VectorByte::SUPPORTED);
    assert_eq!(blocks.stats().move_words, 2 * read);
    assert_eq!(committed.generated - before.generated, generated + read);
    assert_eq!(committed.helpers - before.helpers, 3 - generated - read);
}

#[test]
fn compare_forwards_ties_to_merge_and_publishes_vcc_in_the_slot() {
    // As in rsp_reference::vector_comparisons_use_vco_and_merge_replays_live_vcc,
    // the first four lanes tie with neither, low, high and both VCO bits set.
    let left = [5, 5, 5, 5, 0x8000, 0x7fff, 0xffff, 0];
    let right = [5, 5, 5, 5, 0x7fff, 0x8000, 0, 0xffff];
    for (function, flags, tail) in [
        (0x20, 0x58, [0x8000, 0x8000, 0xffff, 0xffff]), // VLT
        (0x21, 0x03, [0x7fff, 0x8000, 0, 0xffff]),      // VEQ
        (0x22, 0xfc, [0x8000, 0x7fff, 0xffff, 0]),      // VNE
        (0x23, 0xa7, [0x7fff, 0x7fff, 0, 0]),           // VGE
    ] {
        let mut rsp = Rsp::default();
        let words = [
            0x4a02_08c0 | function, // compare v3, v1, v2
            0x4b02_20a7,            // VMRG v2, v4, v2[0]
            0x0800_0000,            // J 0
            0x4844_0800,            // CFC2 r4, VCC
        ];
        for (i, word) in words.into_iter().enumerate() {
            assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * i as u32), word));
        }
        rsp.enable_cpu_clock();
        assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 1));
        let mut blocks = enabled();
        for _ in 1..2048 {
            rsp.try_block(&mut blocks, 7).unwrap();
        }
        for lane in 0..8 {
            rsp.vector.write_scalar(1, lane * 2, left[lane]);
            rsp.vector.write_scalar(2, lane * 2, right[lane]);
            rsp.vector.write_scalar(4, lane * 2, 0x1234);
        }
        rsp.vector.write_control(0, 0xfcfa);
        rsp.vector.write_control(1, 0x81a5);
        rsp.vector.write_control(2, 0x65);
        let mut ordinary = rsp.clone();
        let before = blocks.issue_stats().unwrap();
        blocks.save_lead_issues();
        let clocks = rsp.clone().try_block(&mut blocks, 7).unwrap();
        blocks.discard_lead_issues();
        assert_eq!(blocks.issue_stats(), Some(before));
        assert_eq!(rsp.try_block(&mut blocks, clocks), Some(clocks));
        for _ in 0..clocks {
            ordinary.cpu_clock_tick(&mut NoLocalDpc).unwrap();
        }
        assert_eq!(digest(&rsp), digest(&ordinary));
        assert_eq!(rsp.registers[4], flags);
        assert_eq!(rsp.vector.read_control(0), 0);
        assert_eq!(rsp.vector.read_control(1), flags);
        assert_eq!(rsp.vector.read_control(2), 0x65);
        assert!(rsp.vector.execute(0x4b40_001d)); // VSAR v0, ACC_LO
        for (lane, value) in [5; 4].into_iter().chain(tail).enumerate() {
            let selected = if flags & (1 << lane) != 0 { 0x1234 } else { 5 };
            assert_eq!(rsp.vector.read_scalar(3, lane * 2) as u16, value);
            assert_eq!(rsp.vector.read_scalar(2, lane * 2), selected);
            assert_eq!(rsp.vector.read_scalar(0, lane * 2), selected);
        }
        let generated = 2 * u64::from(VECTOR_ARITHMETIC);
        assert_eq!(blocks.stats().select_words, generated * 2); // includes discarded lead
        let after = blocks.issue_stats().unwrap();
        let read = u64::from(super::VectorByte::SUPPORTED);
        assert_eq!(blocks.stats().move_words, 2 * read);
        assert_eq!(after.generated - before.generated, generated + read);
        assert_eq!(after.helpers - before.helpers, 3 - generated - read);
    }
}

#[test]
fn logic_and_a_move_publish_different_lanes_through_a_discarded_lead() {
    let mut rsp = Rsp::default();
    let words = [
        0x4b82_08ac, // VXOR v2, v1, v2[4] overwrites the broadcast source
        0x4b40_00dd, // VSAR v3, ACC_LO
        0x4a42_e8b3, // VMOV v2[5], v2[4] with lane field 29
        0x0800_0000, // J 0
        0x4b40_011d, // VSAR v4, ACC_LO in the slot
    ];
    for (i, word) in words.into_iter().enumerate() {
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * i as u32), word));
    }
    rsp.enable_cpu_clock();
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 1));
    let mut blocks = enabled();
    for _ in 1..2048 {
        rsp.try_block(&mut blocks, 9).unwrap();
    }
    assert_eq!(blocks.stats().promotions, 0);
    rsp.vector.write_scalar(1, 8, 0x1111);
    rsp.vector.write_scalar(1, 10, 0x2222);
    rsp.vector.write_scalar(1, 12, 0xcc33);
    rsp.vector.write_scalar(2, 8, 0x0405);
    rsp.vector.write_control(0, 0x81a5);
    rsp.vector.write_control(1, 0x8103);
    rsp.vector.write_control(2, 0x65);
    let before = blocks.issue_stats().unwrap();
    blocks.save_lead_issues();
    let clocks = rsp.clone().try_block(&mut blocks, 9).unwrap();
    blocks.discard_lead_issues();
    assert_eq!(blocks.issue_stats(), Some(before));
    let mut ordinary = rsp.clone();
    assert_eq!(rsp.try_block(&mut blocks, clocks), Some(clocks));
    for _ in 0..clocks {
        ordinary.cpu_clock_tick(&mut NoLocalDpc).unwrap();
    }
    assert_eq!(digest(&rsp), digest(&ordinary));
    // VMOV duplicates even lanes in ACC_LO but only replaces lane 5 in v2.
    assert_eq!(rsp.vector.read_scalar(3, 10), 0x2627);
    assert_eq!(rsp.vector.read_scalar(2, 10), 0x1514);
    assert_eq!(rsp.vector.read_scalar(2, 14), 0x0405);
    assert_eq!(rsp.vector.read_scalar(4, 10), 0x1514);
    assert_eq!(rsp.vector.read_scalar(4, 14) as u16, 0xc836);
    assert_eq!(rsp.vector.read_control(0) as u16, 0x81a5);
    assert_eq!(rsp.vector.read_control(1) as u16, 0x8103);
    assert_eq!(rsp.vector.read_control(2), 0x65);
    let promoted = u64::from(VECTOR_ARITHMETIC);
    let after = blocks.issue_stats().unwrap();
    assert_eq!(after.generated - before.generated, 4 * promoted);
    assert_eq!(after.helpers - before.helpers, 4 * (1 - promoted));
    assert_eq!(blocks.stats().logic_words, 2 * promoted);
    assert_eq!(blocks.stats().move_words, 6 * promoted);
    assert_eq!(after.jumps - before.jumps, 1);
    assert_eq!(blocks.stats().segment_calls, 0);
}

#[test]
fn a_sum_alone_in_a_jump_slot_consumes_vco_without_counting_a_scalar_call() {
    let mut rsp = Rsp::default();
    assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000), 0x0800_0000)); // J 0
    assert!(rsp.write_local_word(PhysicalAddress(0x0400_1004), 0x4be2_0891)); // VSUB v2, v1, v2[7]
    rsp.enable_cpu_clock();
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 1));
    let mut blocks = enabled();
    // From the second lap, VSUB waits one clock for its own v2.
    for _ in 1..2048 {
        rsp.try_block(&mut blocks, 4).unwrap();
    }
    assert_eq!(blocks.stats().promotions, 0);
    rsp.vector.write_scalar(1, 0, 0x8000);
    rsp.vector.write_scalar(2, 14, 0x7fff);
    rsp.vector.write_control(0, 0xff01);
    rsp.vector.write_control(1, 0x5aa5);
    rsp.vector.write_control(2, 0x65);
    let mut ordinary = rsp.clone();
    let time = GuestTime::from_ticks(0);
    let mut single = Blocks::interpreter();
    // At phase zero the next four RSP clocks fall at ticks 2, 3, 5 and 6.
    let expected = ordinary.run_local_clocks_mode::<false>(time, 6, &mut single);
    assert_eq!(rsp.run_local_clocks(time, 6, &mut blocks), expected);
    assert_eq!(digest(&rsp), digest(&ordinary));

    // Lane 0 computes -65536, the rest -32767. The high VCO bits
    // cannot supply a borrow. Destination aliases the broadcast source.
    assert_eq!(rsp.vector.read_scalar(2, 0) as u16, 0x8000);
    assert_eq!(rsp.vector.read_scalar(2, 2) as u16, 0x8001);
    assert_eq!(rsp.vector.read_control(0), 0);
    assert_eq!(rsp.vector.read_control(1), 0x5aa5);
    assert_eq!(rsp.vector.read_control(2), 0x65);
    assert!(rsp.vector.execute(0x4b40_001d)); // VSAR v0, ACC_LO
    assert_eq!(rsp.vector.read_scalar(0, 0), 0);
    assert_eq!(rsp.vector.read_scalar(0, 14) as u16, 0x8001);
    let generated = u64::from(VECTOR_ARITHMETIC);
    assert_eq!(blocks.stats().segment_calls, 0);
    assert_eq!(blocks.stats().promotions, generated);
    assert_eq!(blocks.stats().sum_words, generated);
    assert_eq!(
        blocks.issue_stats().unwrap(),
        RspIssueStats {
            generated,
            helpers: 2048 - generated,
            jumps: 2048,
            outside: 0,
            pairs: 0,
        }
    );
}

#[test]
fn fractional_accumulation_in_a_jump_slot_wraps_before_saturation() {
    // As in fractional_accumulate_wraps_at_48_bits_before_saturating.
    // VMULF produces +2^31 + 0x8000. The last of 65,535 VMACFs crosses
    // the 48-bit sign boundary. No clipping of the accumulator itself.
    let mut rsp = Rsp::default();
    assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000), 0x0800_0000)); // J 0
    assert!(rsp.write_local_word(PhysicalAddress(0x0400_1004), 0x4a01_0888)); // VMACF v2, v1, v1
    rsp.vector.write_scalar(1, 0, 0x8000);
    rsp.vector.write_control(0, 0xff01);
    rsp.vector.write_control(1, 0x5aa5);
    rsp.vector.write_control(2, 0x65);
    assert!(rsp.vector.execute(0x4a01_0880)); // VMULF v2, v1, v1
    rsp.enable_cpu_clock();
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 1));
    let mut blocks = enabled();
    for _ in 1..65_535 {
        rsp.try_block(&mut blocks, 3).unwrap();
    }
    assert_eq!(rsp.vector.read_scalar(2, 0), 0x7fff);
    rsp.try_block(&mut blocks, 3).unwrap();
    assert_eq!(rsp.vector.read_scalar(2, 0) as u16, 0x8000);
    for (row, expected) in [(8, 0x8000), (9, 0), (10, 0x8000)] {
        assert!(rsp.vector.execute(0x4a00_00dd | row << 21)); // VSAR v3
        assert_eq!(rsp.vector.read_scalar(3, 0) as u16, expected);
    }
    assert_eq!(rsp.vector.read_control(0) as u16, 0xff01);
    assert_eq!(rsp.vector.read_control(1), 0x5aa5);
    assert_eq!(rsp.vector.read_control(2), 0x65);
    let generated = u64::from(VECTOR_ARITHMETIC) * (65_535 - 2_047);
    assert_eq!(blocks.stats().product_words, generated);
    assert_eq!(blocks.issue_stats().unwrap().generated, generated);
}

#[test]
fn unsigned_fractional_products_promote_alone_and_overwrite_a_source() {
    // J needs no generated body. Only the product in its slot can earn promotion.
    for function in [1, 9] {
        let mut ordinary = loaded(&[0x0800_0000, 0x4a02_0840 | function], 0); // VD = VS = v1
        // VMUDH seeds 0x7fff_0000 in lanes 0 and 1. VMACU lands just
        // below the overflow boundary in one lane and exactly on it in the other.
        let left = [0x3fff, 0x4000, 0x8000, 0x8000, 0xffff, 0, 1, 0x7fff];
        let right = [2, 2, 0x8000, 0x7fff, 1, 0, 0x4000, 0x7fff];
        for lane in 0..8 {
            ordinary.vector.write_scalar(1, lane * 2, left[lane]);
            ordinary.vector.write_scalar(2, lane * 2, right[lane]);
        }
        for byte in [0, 2] {
            ordinary.vector.write_scalar(3, byte, 1);
            ordinary.vector.write_scalar(4, byte, 0x7fff);
        }
        assert!(ordinary.vector.execute(0x4a04_1807)); // VMUDH v0, v3, v4
        let mut blocks = enabled();
        let clocks = ordinary.clone().try_block(&mut blocks, 16).unwrap();
        let code = blocks.code.last_mut().unwrap();
        assert_eq!(code.until_promotion != 0, VECTOR_ARITHMETIC);
        code.until_promotion = code.until_promotion.min(1);
        let mut hot = ordinary.clone();
        assert_eq!(hot.try_block(&mut blocks, clocks), Some(clocks));
        for _ in 0..clocks {
            ordinary.cpu_clock_tick(&mut NoLocalDpc).unwrap();
        }
        assert_eq!(blocks.stats().product_words, u64::from(VECTOR_ARITHMETIC));
        assert_eq!(digest(&hot), digest(&ordinary));
        for row in 8..=10 {
            let vsar = 0x4a00_015d | row << 21; // VSAR v5
            assert!(ordinary.vector.execute(vsar));
            assert!(hot.vector.execute(vsar));
            for byte in (0..16).step_by(2) {
                assert_eq!(
                    hot.vector.read_scalar(5, byte),
                    ordinary.vector.read_scalar(5, byte)
                );
            }
        }
    }
}

#[test]
fn control_reads_alone_promote_and_preserve_aliases_and_interlocks() {
    let mut random = Random(0x4840_00ff);
    let mut blocks = enabled();
    let supported = super::VectorByte::SUPPORTED;
    for index in 0..32 {
        let mut ordinary = program(&mut random);
        ordinary.vector.write_control(0, 0x8103);
        ordinary.vector.write_control(1, 0x7efa);
        ordinary.vector.write_control(2, 0x85);
        let control = index << 11 | (index & 15) << 7;
        let words = [
            0x4843_0000 | control, // CFC2 r3
            0x2464_0001,           // ADDIU r4, r3, 1
            0x4840_0000 | control, // CFC2 r0
            0x0800_0000,           // J 0
            0x4845_0000 | control, // CFC2 r5 in the slot
        ];
        for (i, word) in words.into_iter().enumerate() {
            assert!(ordinary.write_local_word(PhysicalAddress(0x0400_1000 + 4 * i as u32), word));
        }
        let clocks = ordinary.clone().try_block(&mut blocks, 32).unwrap();
        let code = blocks.code.last_mut().unwrap();
        assert_eq!(code.until_promotion != 0, supported);
        code.until_promotion = code.until_promotion.min(1);
        let mut hot = ordinary.clone();
        let before = blocks.stats();
        assert_eq!(hot.try_block(&mut blocks, clocks - 1), None);
        assert_eq!(blocks.stats(), before);
        assert_eq!(hot.try_block(&mut blocks, clocks), Some(clocks));
        for _ in 0..clocks {
            ordinary.cpu_clock_tick(&mut NoLocalDpc).unwrap();
        }
        assert_eq!(digest(&hot), digest(&ordinary), "control {index}");
        let flags = [0xffff_8103, 0x7efa, 0x85, 0x85][index as usize % 4];
        assert_eq!(hot.registers[0], 0);
        assert_eq!(hot.registers[3..6], [flags, flags + 1, flags]);
        let after = blocks.stats();
        let generated = if supported { 3 } else { 0 };
        assert_eq!(after.move_words - before.move_words, generated);
        assert_eq!(after.interpreted - before.interpreted, 3 - generated);
    }
}

#[cfg(any(
    target_arch = "x86_64",
    all(target_arch = "aarch64", target_endian = "little")
))]
#[test]
fn clipping_forwards_both_flag_halves_and_preserves_the_taken_slot() {
    let mut random = Random(0x2425_2627);
    let mut blocks = enabled();
    for element in 0u32..16 {
        let op = |function: u32, vd: u32, vs: u32, vt: u32| {
            0x4a00_0000 | element << 21 | vt << 16 | vs << 11 | vd << 6 | function
        };
        let words = [
            op(0x07, 15, 1, 2), // VMUDH leaves the upper slices pending
            op(0x24, 3, 3, 4),  // VCL consumes three independent initial flags
            0x4841_0800,        // CFC2 r1, VCC
            op(0x25, 2, 1, 2),  // VCH aliases routed VT
            0x4842_0000,        // CFC2 r2, VCO
            0x4843_0800,        // CFC2 r3, VCC
            0x4844_f880,        // CFC2 r4, VCE alias
            op(0x24, 5, 6, 7),  // VCL still consumes the VCH flags
            0x4845_0000,
            0x4846_0800,
            0x4847_1000,
            op(0x27, 8, 9, 10), // VMRG consumes low VCC
            op(0x26, 11, 1, 4), // VCR
            0x4b40_031d,        // VSAR v12, ACC_LO
            0x4848_0800,
            op(0x24, 13, 1, 4), // VCL with cleared VCO and VCE
            0x48c8_1000,        // CTC2 writes VCE in the core
            0x4849_1880,        // CFC2 r9, VCE alias
            0x0800_0000,
            op(0x25, 14, 4, 4), // VCH publishes new flags in the jump slot
        ];
        for _ in 0..8 {
            let mut ordinary = program(&mut random);
            for flag in 0..3 {
                ordinary.vector.write_control(flag, random.next() as u32);
            }
            for (i, word) in words.into_iter().enumerate() {
                assert!(
                    ordinary.write_local_word(PhysicalAddress(0x0400_1000 + 4 * i as u32), word)
                );
            }
            let clocks = ordinary.clone().try_block(&mut blocks, 64).unwrap();
            let code = blocks.code.last_mut().unwrap();
            code.until_promotion = code.until_promotion.min(1);
            let before = blocks.stats();
            let mut hot = ordinary.clone();
            assert_eq!(hot.try_block(&mut blocks, clocks), Some(clocks));
            for _ in 0..clocks {
                ordinary.cpu_clock_tick(&mut NoLocalDpc).unwrap();
            }
            assert_eq!(digest(&hot), digest(&ordinary), "selector {element}");
            let after = blocks.stats();
            assert_eq!(after.select_words - before.select_words, 7);
            assert_eq!(after.move_words - before.move_words, 10);
            assert_eq!(after.interpreted - before.interpreted, 1);
        }
    }
}

#[cfg(any(
    target_arch = "x86_64",
    all(target_arch = "aarch64", target_endian = "little")
))]
#[test]
fn hot_logic_move_and_accumulator_selectors_match_single_issues() {
    let mut random = Random(0xa1f0_181d);
    let mut blocks = enabled();
    for element in 0u32..16 {
        let mut ordinary = program(&mut random);
        let op = |function: u32, vd: u32, vs: u32, vt: u32| {
            0x4a00_0000 | element << 21 | vt << 16 | vs << 11 | vd << 6 | function
        };
        let mut words = vec![
            op(0x07, 3, 1, 2),  // VMUDH leaves high and middle pending
            op(0x14, 4, 1, 2),  // VADDC replaces low and sets VCO
            op(0x1d, 19, 7, 9), // VSAR, including selectors that must return zero
        ];
        for i in 0..6 {
            words.push(op(0x28 + i, 5 + i, 1, 2));
            words.push(0x4b40_001d | (13 + i) << 6); // Keep each low slice
        }
        words.extend([
            op(0x32, 11, 0, 1),           // VRCPH starts a double-precision input
            op(0x33, 2, 16 + element, 2), // VMOV aliases VT and leaves the divider alone
            0x4b40_051d,                  // VSAR v20, ACC_LO
            op(0x31, 12, 1, 1),           // VRCPL consumes the pending input
            0x0800_0000,                  // J 0
            op(0x1d, 21, 1, 2),           // VSAR after the divider
        ]);
        for (i, word) in words.into_iter().enumerate() {
            assert!(ordinary.write_local_word(PhysicalAddress(0x0400_1000 + 4 * i as u32), word));
        }
        let clocks = ordinary.clone().try_block(&mut blocks, 64).unwrap();
        blocks.code.last_mut().unwrap().until_promotion = 1;
        let mut hot = ordinary.clone();
        assert_eq!(hot.try_block(&mut blocks, clocks - 1), None);
        let before = blocks.stats();
        assert_eq!(hot.try_block(&mut blocks, clocks), Some(clocks));
        for _ in 0..clocks {
            ordinary.cpu_clock_tick(&mut NoLocalDpc).unwrap();
        }
        assert_eq!(digest(&hot), digest(&ordinary), "selector {element}");
        let after = blocks.stats();
        assert_eq!(after.logic_words - before.logic_words, 6);
        assert_eq!(after.move_words - before.move_words, 11);
        assert_eq!(after.product_words - before.product_words, 2);
        assert_eq!(after.interpreted, before.interpreted);
    }
}

/// Every 16-bit input, and 32-bit ones close to zero, around each power of two
/// and at random. VRCPL and VRSQL also run without a pending input, and VRCP
/// and VRSQ with one that they must drop.
#[cfg(any(
    target_arch = "x86_64",
    all(target_arch = "aarch64", target_endian = "little")
))]
#[test]
fn hot_reciprocals_match_single_issues() {
    let mut random = Random(0x7261_6469);
    let mut doubles: Vec<i32> = (0..32)
        .flat_map(|bit| [-2, -1, 0, 1, 2].map(|near| (1i32 << bit).wrapping_add(near)))
        .flat_map(|input| [input, input.wrapping_neg(), !input])
        .chain((-0x2_0000..0x2_0000).step_by(7))
        .collect();
    for _ in 0..0x4000 {
        let bits = random.next() as i32;
        doubles.push(bits >> (random.next() % 32));
    }
    let singles: Vec<i32> = (0..0x1_0000).collect();
    for (function, pending, inputs) in [
        (0x30, false, &singles),
        (0x34, false, &singles),
        (0x31, true, &doubles),
        (0x35, true, &doubles),
        (0x31, false, &singles),
        (0x35, false, &singles),
    ] {
        let mut blocks = enabled();
        let mut start = program(&mut random);
        for lane in 0..8u32 {
            // The operand comes from `lane`, the result goes to another one.
            // Elements below 8 do not repeat the operand in every routed lane.
            let op = |function: u32, vd: u32, vt: u32| {
                let to = (lane + 3) & 7;
                let element = if function & 3 == 2 { lane } else { 8 | lane };
                0x4a00_0000 | element << 21 | vt << 16 | to << 11 | vd << 6 | function
            };
            let high = op(function & 4 | 0x32, 3, 1);
            let low = op(function, 4, 2);
            // A second low word finds no pending input, or the first one
            // drops what the high word leaves.
            let words = if pending { [high, low] } else { [low, high] };
            let again = op(function, 5, 2);
            for (i, word) in (0..).zip([words[0], words[1], again]) {
                let address = 0x0400_1000 + 4 * (3 * lane + i);
                assert!(start.write_local_word(PhysicalAddress(address), word));
            }
        }
        assert!(start.write_local_word(PhysicalAddress(0x0400_1060), 0x0800_0000)); // J 0
        assert!(start.write_local_word(PhysicalAddress(0x0400_1064), 0));
        let clocks = start.clone().try_block(&mut blocks, 64).unwrap();
        let code = blocks.code.last_mut().unwrap();
        assert_ne!(code.until_promotion, 0);
        code.until_promotion = 1;
        let before = blocks.stats();
        for inputs in inputs.as_chunks::<8>().0 {
            let mut hot = start.clone();
            let banks = hot.vector.banks(hot.memory.dmem_mut());
            for (lane, &input) in inputs.iter().enumerate() {
                banks.vectors[1][lane] = (input >> 16) as u16;
                banks.vectors[2][lane] = input as u16;
            }
            let mut ordinary = hot.clone();
            assert_eq!(hot.try_block(&mut blocks, clocks), Some(clocks));
            for _ in 0..clocks {
                ordinary.cpu_clock_tick(&mut NoLocalDpc).unwrap();
            }
            let [hot, ordinary] = [&mut hot, &mut ordinary].map(|rsp| {
                let banks = rsp.vector.banks(rsp.memory.dmem_mut());
                (*banks.vectors, *banks.accumulator, *banks.divider)
            });
            assert_eq!(hot, ordinary, "{function:x} {inputs:x?}");
        }
        assert_eq!(blocks.stats().interpreted, before.interpreted);
    }
}

#[cfg(any(
    target_arch = "x86_64",
    all(target_arch = "aarch64", target_endian = "little")
))]
#[test]
fn compare_hot_products_across_calls_and_dmem_wrap() {
    // VMADL must reload the accumulator written by the VABS handler.
    compare_hot_arithmetic(false);
}

#[cfg(any(
    target_arch = "x86_64",
    all(target_arch = "aarch64", target_endian = "little")
))]
#[test]
fn compare_hot_sums_across_calls_and_products() {
    // This time VMADL consumes the wrapping low slice of a generated sum.
    compare_hot_arithmetic(true);
}

#[cfg(any(
    target_arch = "x86_64",
    all(target_arch = "aarch64", target_endian = "little")
))]
fn compare_hot_arithmetic(with_sums: bool) {
    let mut random = Random(0xcc03_bb41);
    let mut blocks = enabled();
    for selector in 0u32..16 {
        let mut rsp = program(&mut random);
        // Overlapping destinations, flag changes, moves in both directions
        // and a wrapped scalar access between products. End in a taken slot.
        let vector = |f: u32, d: u32, s: u32, t: u32| {
            0x4a00_0000 | selector << 21 | t << 16 | s << 11 | d << 6 | f
        };
        let mut words = vec![
            0x2405_0007, // ADDIU r5, r0, 7 makes the loop a block start
            vector(4, 0, 1, 2),
            vector(13, 1, 1, 0),
            0xe801_187f, // SDV v1[0], -8(r0) reads the product
            0xc801_0a7f, // LSV v1[4], -2(r0) replaces one lane for the next product
            0xac01_0ffe, // SW r1, 4094(r0)
            vector(14, 2, 0, 2),
            vector(15, 31, 2, 1),
            0x4803_f800, // MFC2 r3, v31[0]
            0x4883_1800, // MTC2 r3, v3[0]
            vector(7, 3, 3, 1),
        ];
        if with_sums {
            words.push(vector(0x14, 5, 2, 1)); // VADDC writes low and flags
            words.push(vector(0x10, 5, 1, 5)); // VADD consumes carry
        } else {
            words.push(vector(0x13, 5, 2, 1)); // VABS replaces low in the core
        }
        words.push(vector(12, 1, 3, 5)); // VMADL
        if with_sums {
            words.extend([
                vector(0x15, 7, 2, 5), // VSUBC sets borrow and nonzero
                vector(0x11, 6, 7, 1),
                0x4b40_021d,           // VSAR v8, ACC_LO observes the raw difference
                vector(8, 9, 1, 6),    // VMACF consumes that low slice
                vector(0, 10, 31, 10), // VMULF overwrites the shuffled source
                vector(8, 11, 10, 31),
                vector(9, 12, 10, 1),  // VMACU reads the generated accumulator
                vector(8, 12, 2, 12),  // VMACF uses the saturated result
                vector(1, 13, 12, 31), // VMULU replaces the accumulator
            ]);
        }
        words.extend([
            0x8c04_0ffe, // LW r4, 4094(r0)
            vector(6, 4, 1, 2),
            0x0800_0000, // J 0
            vector(5, 4, 4, 4),
        ]);
        for (i, &word) in words.iter().enumerate() {
            assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * i as u32), word));
        }
        let mut raw = rsp.clone();
        let mut single = Blocks::interpreter();
        let time = GuestTime::from_ticks(30);
        // First get the handler plan, then exercise its replacement through
        // several passes with the real local clock and pipeline checks.
        assert!(super::may_start(words[0]));
        rsp.try_block(&mut blocks, 100).unwrap();
        let code = blocks.code.last_mut().unwrap();
        assert_eq!(code.until_promotion, super::PROMOTION_RUNS - 1);
        code.until_promotion = 1;
        rsp.clone_from(&raw);
        let generated = blocks.issue_stats().unwrap().generated;
        let before = blocks.stats();
        for limit in [27, 124, 21, 200] {
            let result = raw.run_local_clocks_mode::<false>(time, limit, &mut single);
            assert_eq!(rsp.run_local_clocks(time, limit, &mut blocks), result);
            assert_eq!(digest(&rsp), digest(&raw), "selector {selector}");
        }
        assert!(blocks.issue_stats().unwrap().generated > generated + 8);
        assert!(blocks.stats().transfer_words >= before.transfer_words + 2);
        assert!(blocks.stats().product_words >= before.product_words + 8);
        let position = *blocks.code_at[0].last().unwrap();
        let Stage::Ready(plan) = &blocks.code[position].stage else {
            panic!("it ran");
        };
        let calls = plan.calls.len();
        assert!(blocks.stats().move_words >= before.move_words + 2);
        if with_sums {
            assert!(blocks.stats().sum_words >= before.sum_words + 4);
            assert_eq!(calls, 0);
        } else {
            assert_eq!(blocks.stats().sum_words, before.sum_words);
            assert_eq!(calls, 1); // VABS
        }
    }
}

#[test]
fn only_publication_failure_stops_compilation_and_survives_cache_clear() {
    use pinch64_native::CompileError;

    let start = loaded(&[ADDIU_4, ADDIU_4, ADDIU_4, BREAK], 0);
    let mut blocks = enabled();
    // The first window builds a timing entry but is too short to compile it.
    assert_eq!(start.clone().try_block(&mut blocks, 2), None);
    assert_eq!(blocks.stats().builds, 1);
    blocks
        .compilation
        .attempt(|| Err(CompileError::Code("plan".into())));
    assert_eq!(blocks.publication_failure(), None);
    blocks
        .compilation
        .attempt(|| Err(CompileError::Publication("denied".into())));
    blocks.compilation.attempt(|| panic!("retried publication"));
    assert_eq!(blocks.publication_failure(), Some("denied"));
    let failed = blocks.compilation_stats();
    assert_eq!(failed.compiled, 0);
    assert_eq!(failed.compilation_ns, blocks.stats().compilation_ns);
    let after = same_window(&start, &mut blocks, 0, 12);
    assert_eq!(after.registers[4], 3);
    assert_eq!(blocks.stats().compiled, 0);
    blocks.set_enabled(false);
    blocks.set_enabled(true);
    same_window(&start, &mut blocks, 0, 12);
    assert_eq!(blocks.publication_failure(), Some("denied"));
    assert_eq!(blocks.compilation_stats(), failed);
    assert_eq!((blocks.stats().builds, blocks.stats().runs), (1, 0));
    let mut fresh = enabled();
    same_window(&start, &mut fresh, 0, 12);
    assert_eq!(fresh.stats().compiled, 1);
}

#[test]
fn stopped_compilation_keeps_guarded_code_without_promoting_it() {
    let store = i_type(0x3a, 1, 3, 0x7f); // SBV v3[0], -1(r1)
    let mut start = loaded(&[0x2421_0001, 0x0800_0000, store], 0);
    start.vector.write_scalar(3, 0, 0x5ac0);
    let mut blocks = enabled();
    start.clone().try_block(&mut blocks, 4).unwrap();
    let code = &mut blocks.code[0];
    assert!(code.until_promotion > 0);
    code.until_promotion = 1;
    blocks
        .compilation
        .attempt(|| Err(pinch64_native::CompileError::Publication("denied".into())));

    // Replaced IMEM must still miss, even at the same PC.
    let mut changed = start.clone();
    assert!(changed.write_local_word(PhysicalAddress(0x0400_1000), ADDIU_4));
    assert_eq!(changed.try_block(&mut blocks, 4), None);
    assert_eq!(blocks.stats().builds, 1);
    let mut reference = start.clone();
    let clocks = start.try_block(&mut blocks, 4).unwrap();
    for _ in 0..clocks {
        reference.cpu_clock_tick(&mut NoLocalDpc).unwrap();
    }
    assert_eq!(digest(&start), digest(&reference));
    assert_eq!(start.memory.read_dmem::<1>(0), [0x5a]);
    let stats = blocks.stats();
    assert_eq!((stats.compiled, stats.runs, stats.promotions), (1, 2, 0));
    assert_eq!(stats.interpreted, 2);
}

#[test]
fn the_cache_discards_every_block_at_its_bound() {
    let mut blocks = enabled();
    let mut random = Random(7);
    let mut rsp = program(&mut random);
    for index in 0..PROGRAM_WORDS {
        let address = PhysicalAddress(0x0400_1000 + 4 * index);
        assert!(rsp.write_local_word(address, 0)); // NOP
    }
    let mut builds = 0;
    while blocks.stats().flushes == 0 {
        // A different stop word at PC 4 each time makes a new entry at PC 0.
        builds += 1;
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1004), UNKNOWN | builds));
        rsp.pc = 0;
        assert_eq!(rsp.try_block(&mut blocks, 2), None);
    }
    assert_eq!(builds as usize, MAX_ENTRIES + 1);
    assert_eq!(blocks.count, 1);
}

#[test]
fn a_flush_recompiles_code_a_block_ran_before() {
    let mut rsp = Rsp::default();
    for (index, word) in [0x2403_0005, 0x2404_0006, 0x0064_1021, BREAK]
        .into_iter()
        .enumerate()
    {
        let address = PhysicalAddress(0x0400_1000 + 4 * index as u32);
        assert!(rsp.write_local_word(address, word));
    }
    rsp.enable_cpu_clock();
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 1));
    let mut blocks = enabled();
    let mut again = rsp.clone();
    let clocks = rsp.try_block(&mut blocks, 100).expect("fits");
    assert_eq!((rsp.pc, rsp.registers[2]), (12, 11));
    let first = blocks.stats();
    assert_eq!(
        (first.runs, first.segment_calls, first.clocks),
        (1, 1, clocks)
    );
    blocks.clear();
    assert_eq!(blocks.stats(), first);
    assert_eq!(again.try_block(&mut blocks, 100), Some(clocks));
    assert_eq!(digest(&again), digest(&rsp));
    let stats = blocks.stats();
    assert_eq!((stats.builds, stats.compiled, stats.runs), (2, 2, 2));
}

#[test]
fn entry_pipelines_share_code_compiled_on_first_fit() {
    let mut rsp = Rsp::default();
    for (index, word) in [0x0021_1021, 0x2403_0005, 0x2404_0006, BREAK]
        .into_iter()
        .enumerate()
    {
        let address = PhysicalAddress(0x0400_1004 + 4 * index as u32);
        assert!(rsp.write_local_word(address, word));
    }
    rsp.enable_cpu_clock();
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 1));
    // After the load at PC 0, the addu at PC 4 waits two clocks for r1.
    assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000), 0x8c01_0000));
    let mut idle = rsp.clone();
    idle.pc = 4;
    let mut waiting = rsp.clone();
    assert_eq!(waiting.cpu_clock_tick(&mut NoLocalDpc), Ok(1));
    assert_eq!(waiting.pc, 4);
    assert_ne!(waiting.pipeline, idle.pipeline);

    let mut blocks = enabled();
    // Too short a window builds the entry without compiling it.
    assert_eq!(idle.try_block(&mut blocks, 2), None);
    assert_eq!(blocks.stats().compiled, 0);
    assert_eq!(blocks.stats().segment_calls, 0);
    let idle_clocks = idle.try_block(&mut blocks, 100).expect("fits");
    let waiting_clocks = waiting.try_block(&mut blocks, 100).expect("fits");
    assert_eq!((idle_clocks, waiting_clocks), (3, 5));
    let stats = blocks.stats();
    assert_eq!((stats.builds, stats.compiled, stats.runs), (2, 1, 2));
    assert!(stats.enabled);
    assert_eq!(stats.segment_calls, 2);
    blocks.set_enabled(false);
    assert!(!blocks.stats().enabled);
    assert_eq!(blocks.stats().segment_calls, 2);
}

#[test]
fn returning_blocks_check_the_entry_pipeline_and_stopping_word() {
    let mut idle = Rsp::default();
    for (index, word) in [
        0x8c01_0000, // lw r1, 0(r0)
        0x0021_1021, // addu r2, r1, r1
        0x2443_0001, // addiu r3, r2, 1
        0x2464_ffff, // addiu r4, r3, -1
        BREAK,
        BREAK,
    ]
    .into_iter()
    .enumerate()
    {
        let address = PhysicalAddress(0x0400_1000 + 4 * index as u32);
        assert!(idle.write_local_word(address, word));
    }
    assert!(idle.write_local_word(PhysicalAddress(0x0400_0000), 7));
    idle.enable_cpu_clock();
    assert!(idle.write_reg(PhysicalAddress(0x0404_0010), 1));
    let mut waiting = idle.clone();
    assert_eq!(waiting.cpu_clock_tick(&mut NoLocalDpc), Ok(1));
    idle.pc = 4;
    idle.registers[1] = 7;

    // Same PC and prefix. The load adds two interlock clocks. Replacing
    // just the stopping BREAK adds one issue instead (addiu r5, r4, 9).
    let mut longer = idle.clone();
    assert!(longer.write_local_word(PhysicalAddress(0x0400_1010), 0x2485_0009));
    let mut blocks = enabled();
    for (start, clocks, r5) in [
        (&idle, 3, 0),
        (&waiting, 5, 0),
        (&longer, 4, 23),
        (&waiting, 5, 0),
        (&idle, 3, 0),
        (&longer, 4, 23),
    ] {
        let mut candidate = start.clone();
        assert_eq!(candidate.try_block(&mut blocks, clocks - 1), None);
        assert_eq!(digest(&candidate), digest(start));
        let mut reference = start.clone();
        for _ in 0..clocks {
            reference.cpu_clock_tick(&mut NoLocalDpc).unwrap();
        }
        assert_eq!(candidate.try_block(&mut blocks, clocks), Some(clocks));
        assert_eq!(candidate.registers[2..6], [14, 15, 14, r5]);
        assert_eq!(digest(&candidate), digest(&reference));
    }
    assert_eq!(blocks.stats().builds, 3);
    assert_eq!(blocks.stats().compiled, 2);
}

#[test]
fn ready_successors_require_the_same_imem_and_a_complete_clock_window() {
    let mut rsp = Rsp::default();
    for (index, word) in [
        0x2421_0001, // ADDIU r1, r1, 1
        0x0800_0004, // J 16
        0x2442_0001, // ADDIU r2, r2, 1
        BREAK,
        0x2463_0001, // ADDIU r3, r3, 1
        0x0800_0000, // J 0
        0x2484_0001, // ADDIU r4, r4, 1
    ]
    .into_iter()
    .enumerate()
    {
        let address = PhysicalAddress(0x0400_1000 + 4 * index as u32);
        assert!(rsp.write_local_word(address, word));
    }
    rsp.enable_cpu_clock();
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 1));
    let mut blocks = enabled();
    // A direct start at 16 pays no idle clock. Reaching it from the
    // jump at 4 must miss that cached timing even with time for both.
    let mut direct = rsp.clone();
    direct.pc = 16;
    assert_eq!(direct.try_block(&mut blocks, 3), Some(3));
    assert_eq!(rsp.try_block(&mut blocks, 7), Some(3));
    assert_eq!((rsp.pc, rsp.registers[3]), (16, 0));
    // Each subsequent block inherits one idle clock from a taken slot.
    for _ in 0..3 {
        assert_eq!(rsp.try_block(&mut blocks, 4), Some(4));
    }
    assert_eq!(rsp.pc, 0);
    for (budget, used) in [(4, 4), (7, 4), (8, 8), (11, 8), (12, 12)] {
        let mut candidate = rsp.clone();
        let mut reference = rsp.clone();
        let before = blocks.stats();
        assert_eq!(candidate.try_block(&mut blocks, budget), Some(used));
        for _ in 0..used {
            reference.cpu_clock_tick(&mut NoLocalDpc).unwrap();
        }
        assert_eq!(digest(&candidate), digest(&reference));
        assert_eq!(blocks.stats().runs - before.runs, used / 4);
        assert_eq!(blocks.stats().clocks - before.clocks, used);
    }

    // Only the second jump's slot changes. Rechecking the first jump
    // cannot authorize the old slot. Its replacement must run next.
    assert!(rsp.write_local_word(PhysicalAddress(0x0400_1018), 0x2484_0007));
    assert_eq!(rsp.try_block(&mut blocks, 8), Some(4));
    assert_eq!((rsp.pc, rsp.registers[4]), (16, 2));
    assert_eq!(rsp.try_block(&mut blocks, 4), Some(4));
    assert_eq!((rsp.pc, rsp.registers[4]), (0, 9));
}

#[test]
fn vector_targets_follow_blocks_only_in_the_same_local_window() {
    let mut rsp = Rsp::default();
    for (pc, word) in [
        (0xff4, 0x0800_03ff), // J 0xffc
        (0xff8, 0x2401_0007), // ADDIU r1, r0, 7
        (0xffc, VMUDH),       // v3 = v1 * v2
        (0, 0x4a01_18d0),     // VADD v3, v3, v1
        (4, 0x4a01_18d0),     // VADD v3, v3, v1
        (8, 0x4a00_0037),     // VNOP, which pairs with BREAK
        (12, BREAK),
    ] {
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + pc), word));
    }
    rsp.pc = 0xff4;
    rsp.vector.write_scalar(1, 0, 3);
    rsp.vector.write_scalar(2, 0, 4);
    rsp.enable_cpu_clock();
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 1));

    let mut blocks = enabled();
    let mut check = |start: &Rsp, windows: &[u64], pc, value, helpers| {
        let mut raw = start.clone();
        let mut candidate = start.clone();
        let before = blocks.issue_stats().unwrap();
        let mut ticks = 0;
        for &limit in windows {
            let now = GuestTime::from_ticks(ticks);
            let expected =
                raw.run_local_clocks_mode::<false>(now, limit, &mut Blocks::interpreter());
            assert_eq!(
                candidate.run_local_clocks(now, limit, &mut blocks),
                expected
            );
            assert_eq!(digest(&candidate), digest(&raw));
            ticks += limit;
        }
        assert_eq!((candidate.pc, candidate.registers[1]), (pc, 7));
        assert_eq!(candidate.vector.read_scalar(3, 0), value);
        assert_eq!(
            blocks.issue_stats().unwrap().helpers - before.helpers,
            helpers
        );
    };

    // Jump, slot, idle, then three products/sums at ticks 6, 12 and 18:
    // each sum waits three clocks for v3. The new window after the slot
    // still owes the idle clock, but its vector run stays outside blocks
    // even with the target already cached.
    check(&rsp, &[18], 8, 18, 3);
    check(&rsp, &[3, 15], 8, 18, 0);
    check(&rsp, &[17], 4, 15, 0);
    check(&rsp, &[18], 8, 18, 3);

    // An SP move at the target continues the chain, and the two sums after
    // it are in its block. The move at the odd-word jump target issues alone
    // at tick 6. The first sum follows at 8, and the second waits for v3
    // until 14, so a shorter window leaves the block out.
    let mut after_move = rsp.clone();
    assert!(after_move.write_local_word(PhysicalAddress(0x0400_1ffc), MTC0_SEMAPHORE));
    after_move.semaphore = true;
    check(&after_move, &[13], 4, 3, 0);
    check(&after_move, &[14], 8, 6, 3);

    // Only the last word after the wrap changes to VSUB v3, v3, v1.
    assert!(rsp.write_local_word(PhysicalAddress(0x0400_1004), 0x4a01_18d1));
    check(&rsp, &[18], 8, 12, 3);
}

#[test]
fn a_promoted_successor_survives_a_discarded_lead() {
    let mut rsp = Rsp::default();
    // Advance the byte pointer, jump back, store in the slot.
    let store = i_type(0x3a, 1, 3, 0x7f); // SBV v3[0], -1(r1)
    for (index, word) in [0x2421_0001, 0x0800_0000, store].into_iter().enumerate() {
        let address = PhysicalAddress(0x0400_1000 + 4 * index as u32);
        assert!(rsp.write_local_word(address, word));
    }
    rsp.vector.write_scalar(3, 0, 0x5ac0);
    rsp.enable_cpu_clock();
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 1));
    let mut blocks = enabled();
    for _ in 0..2046 {
        rsp.try_block(&mut blocks, 4).unwrap();
    }
    // The second of three iterations promotes the store. All start
    // with one idle clock from the preceding taken slot.
    let before = rsp.clone();
    let issued = blocks.issue_stats().unwrap();
    blocks.save_lead_issues();
    assert_eq!(rsp.try_block(&mut blocks, 12), Some(12));
    assert_eq!(rsp.memory.read_dmem::<4>(2046), [0x5a, 0x5a, 0x5a, 0]);
    assert_eq!(blocks.stats().transfer_words, 2);
    let lead = blocks.issue_stats().unwrap();
    assert_eq!(lead.generated - issued.generated, 5);
    assert_eq!(lead.helpers - issued.helpers, 1);

    blocks.discard_lead_issues();
    assert_eq!(blocks.issue_stats(), Some(issued));
    let mut replay = before.clone();
    assert_eq!(replay.try_block(&mut blocks, 12), Some(12));
    let mut reference = before;
    for _ in 0..12 {
        reference.cpu_clock_tick(&mut NoLocalDpc).unwrap();
    }
    assert_eq!(digest(&rsp), digest(&reference));
    assert_eq!(digest(&replay), digest(&reference));
    assert_eq!(blocks.stats().transfer_words, 5);
    let committed = blocks.issue_stats().unwrap();
    assert_eq!(committed.generated - issued.generated, 6);
    assert_eq!(committed.helpers, issued.helpers);
    assert_eq!(committed.jumps - issued.jumps, 3);
}

#[test]
fn interpreted_words_are_exactly_those_the_interpreter_accepts() {
    let mut words = Vec::new();
    for rs in 0..32 {
        for low in 0..128 {
            // Vary the remaining fields so they cannot hide a refusal.
            words.push(0x4800_0000 | rs << 21 | 0x0015_5500 | low);
            words.push(0x4800_0000 | rs << 21 | 0x001f_ff80 | low);
        }
    }
    for opcode in [0x32, 0x3a] {
        for subtype in 0..32 {
            words.push(opcode << 26 | 0x0045_0000 | subtype << 11 | 0x5a5);
            words.push(opcode << 26 | 0x03ff_0000 | subtype << 11 | 0x7ff);
        }
    }
    let rsp = Rsp::default();
    for word in words {
        let accepted = rsp.clone().step(word, &mut NoLocalDpc).is_ok();
        assert_eq!(interpreted(word), accepted, "{word:#010x}");
    }
}

#[test]
fn vector_words_inside_a_block_feed_native_segments_and_fill_a_slot() {
    let words = [
        0x2401_0010, // addiu r1, r0, 16
        0xc822_2000, // lqv v2[0], 0(r1)
        0x4a02_08c7, // vmudh v3, v1, v2
        0x4802_1000, // mfc2 r2, v2[0]
        0x1c40_0002, // bgtz r2, to the target (index 7)
        0xe822_2001, // sqv v2[0], 16(r1) in the taken slot
        BREAK,       // skipped
        0x0002_1821, // target: addu r3, r0, r2
        BREAK,
    ];
    let mut raw = Rsp::default();
    for (index, word) in words.into_iter().enumerate() {
        let address = PhysicalAddress(0x0400_1000 + 4 * index as u32);
        assert!(raw.write_local_word(address, word));
    }
    for index in 0..4 {
        let address = PhysicalAddress(0x0400_0010 + 4 * index);
        assert!(raw.write_local_word(address, 0x1234_0000 + index));
    }
    raw.enable_cpu_clock();
    assert!(raw.write_reg(PhysicalAddress(0x0404_0010), 1));
    let mut candidate = raw.clone();
    let mut blocks = enabled();
    let time = GuestTime::from_ticks(30);
    let expected = raw.run_local_clocks_mode::<false>(time, 40, &mut Blocks::interpreter());
    assert_eq!(candidate.run_local_clocks(time, 40, &mut blocks), expected);
    assert_eq!(digest(&candidate), digest(&raw));
    assert_eq!(candidate.pc, 32);
    assert_eq!(candidate.registers[2..4], [0x1234, 0x1234]);
    assert_eq!(
        candidate.memory.read_dmem::<16>(32),
        raw.memory.read_dmem::<16>(16)
    );
    let stats = blocks.stats();
    // LQV, VMUDH, MFC2 and SQV ran inside the one block, from PC 0.
    assert_eq!((stats.runs, stats.interpreted), (1, 4), "{stats:?}");
    assert_eq!(stats.segment_calls, 1); // One generated function runs all six words.
}

#[test]
fn a_plan_with_only_vector_transfers_counts_no_segment_call() {
    let mut rsp = Rsp::default();
    // LDV v2[12], -8(r1) stops at byte 15. SDV v2[12], 8(r1)
    // wraps in the register, so its last four bytes come from v2[0..4].
    let transfer = 3 << 11 | 12 << 7;
    let load = i_type(0x32, 1, 2, transfer | 0x7f);
    let store = i_type(0x3a, 1, 2, transfer | 1);
    for (index, word) in [load, store, BREAK].into_iter().enumerate() {
        assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + 4 * index as u32), word));
    }
    rsp.enable_cpu_clock();
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 1));
    let mut blocks = enabled();
    // Reuse the same plan with a different live base and source bytes.
    for (base, byte) in [(6u32, 0xab), (32, 0xcd)] {
        let mut machine = rsp.clone();
        machine.registers[1] = base;
        machine
            .memory
            .write_dmem(base.wrapping_sub(8), &[1, 2, 3, byte, 5, 6, 7, 8]);
        assert!(machine.try_block(&mut blocks, 100).is_some());
        assert_eq!(
            machine.memory.read_dmem::<8>(base + 8),
            [1, 2, 3, byte, 0, 0, 0, 0]
        );
        assert_eq!(machine.pc, 8);
    }
    let stats = blocks.stats();
    assert_eq!((stats.compiled, stats.runs, stats.interpreted), (1, 2, 4));
    assert_eq!(stats.segment_calls, 0);
}

#[test]
fn promoted_transfers_match_the_interpreter_at_every_element() {
    let mut random = Random(0x44ab_7209);
    let mut blocks = enabled();
    for element in 0..16 {
        let mut original = program(&mut random);
        let mut words = Vec::new();
        for kind in 0..4 {
            let transfer = kind << 11 | element << 7;
            // The load uses displacement -1. The store starts at r2, so
            // successive operations at different widths can see prior writes.
            words.push(i_type(0x32, 1, kind, transfer | 0x7f));
            words.push(i_type(0x3a, 2, kind, transfer));
        }
        words.push(BREAK);
        for (i, word) in words.into_iter().enumerate() {
            assert!(original.write_local_word(PhysicalAddress(0x0400_1000 + 4 * i as u32), word));
        }
        let mut first = original.clone();
        let clocks = first.try_block(&mut blocks, 100).unwrap();
        blocks.code.last_mut().unwrap().until_promotion = 1;
        for (load, store) in [(1, u32::MAX), (0x103, 0x80), (0xffe, 0xff9)] {
            let mut rsp = original.clone();
            rsp.registers[1] = load;
            rsp.registers[2] = store;
            rsp.memory
                .write_dmem(load.wrapping_sub(8), &[1, 2, 3, 4, 5, 6, 7, 8]);
            let mut reference = rsp.clone();
            let before = blocks.stats();
            assert_eq!(rsp.try_block(&mut blocks, clocks - 1), None);
            assert_eq!(blocks.stats(), before);
            assert_eq!(digest(&rsp), digest(&reference));
            for _ in 0..clocks {
                reference.cpu_clock_tick(&mut NoLocalDpc).unwrap();
            }
            assert_eq!(rsp.try_block(&mut blocks, clocks), Some(clocks));
            assert_eq!(
                digest(&rsp),
                digest(&reference),
                "element {element}, base {load}"
            );
            assert_eq!(blocks.stats().transfer_words - before.transfer_words, 8);
            assert_eq!(blocks.stats().interpreted, before.interpreted);
        }
    }
    assert_eq!(blocks.stats().segment_calls, 0);
    assert_eq!(blocks.stats().promotions, 16);
    assert_eq!(blocks.issue_stats().unwrap().generated, 16 * 3 * 8);
}

#[test]
fn scalar_moves_alone_promote_and_keep_the_load_interlock_and_slot() {
    let mut random = Random(0x0415_a1be);
    let mut blocks = enabled();
    let supported = super::VectorByte::SUPPORTED;
    for element in 0..16 {
        let mut ordinary = program(&mut random);
        let at = element << 7;
        let words = [
            0x4803_f800 | at, // MFC2 r3, v31
            0x4883_1000 | at, // MTC2 r3, v2 uses the load
            0x4880_1800 | at, // MTC2 r0, v3
            0x4800_f800 | at, // MFC2 r0, v31
            0x0800_0000,      // J 0
            0x4804_1000 | at, // MFC2 r4, v2 in the slot
        ];
        for (i, word) in words.into_iter().enumerate() {
            assert!(ordinary.write_local_word(PhysicalAddress(0x0400_1000 + 4 * i as u32), word));
        }
        let clocks = ordinary.clone().try_block(&mut blocks, 64).unwrap();
        let code = blocks.code.last_mut().unwrap();
        assert_eq!(code.until_promotion != 0, supported);
        if supported {
            code.until_promotion = 1;
        }
        let mut hot = ordinary.clone();
        let before = blocks.stats();
        assert_eq!(hot.try_block(&mut blocks, clocks - 1), None);
        assert_eq!(blocks.stats(), before);
        assert_eq!(hot.try_block(&mut blocks, clocks), Some(clocks));
        for _ in 0..clocks {
            ordinary.cpu_clock_tick(&mut NoLocalDpc).unwrap();
        }
        assert_eq!(digest(&hot), digest(&ordinary), "element {element}");
        let after = blocks.stats();
        assert_eq!(
            after.move_words - before.move_words,
            if supported { 5 } else { 0 }
        );
        assert_eq!(
            after.interpreted - before.interpreted,
            if supported { 0 } else { 5 }
        );
        assert_eq!(after.segment_calls, 0);
    }
}

#[test]
fn shuffled_transfers_use_the_live_address_and_preserve_the_rest_of_the_banks() {
    // Use negative and positive displacements. Keep both load results
    // in the digest by using distinct destinations.
    check_shuffled_transfers(0xc83f_207f, 0xe85f_2001); // LQV v31,-16(r1) and SQV v31,16(r2)
    check_shuffled_transfers(0xc83f_287f, 0xc85e_2801); // LRV v31,-16(r1) and LRV v30,16(r2)
    check_shuffled_transfers(0xc83f_307f, 0xc85e_3801); // LPV v31,-8(r1) and LUV v30,8(r2)
}

fn check_shuffled_transfers(load: u32, slot: u32) {
    let mut random = Random(0xe010_aafe);
    let mut blocks = enabled();
    let supported = super::TransferKind::Load(16).supported();
    for element in 0..16 {
        let mut original = program(&mut random);
        let words = [
            load | element << 7,
            0x0800_0004,
            slot | element << 7,
            UNKNOWN,
            BREAK,
        ];
        for (i, word) in words.into_iter().enumerate() {
            assert!(original.write_local_word(PhysicalAddress(0x0400_1000 + 4 * i as u32), word));
        }
        original.memory.write_dmem(0xff0, b"0123456789ABCDEF");
        original.memory.write_dmem(0, b"abcdefghijklmnop");
        let before = blocks.issue_stats().unwrap();
        let clocks = original.clone().try_block(&mut blocks, 100).unwrap();
        let cold = blocks.issue_stats().unwrap();
        assert_eq!(cold.helpers - before.helpers, 2);
        // Use the same promoted code with every byte offset, including
        // both kinds of wrap in the scalar address calculation.
        let code = blocks.code.last_mut().unwrap();
        assert_eq!(code.until_promotion != 0, supported);
        if supported {
            code.until_promotion = 1;
        }
        for offset in 0..16 {
            let mut rsp = original.clone();
            rsp.registers[1] = offset;
            rsp.registers[2] = u32::MAX - offset;
            let mut reference = rsp.clone();
            let before = blocks.stats();
            assert_eq!(rsp.try_block(&mut blocks, clocks - 1), None);
            assert_eq!(blocks.stats(), before);
            assert_eq!(digest(&rsp), digest(&reference));
            for _ in 0..clocks {
                reference.cpu_clock_tick(&mut NoLocalDpc).unwrap();
            }
            assert_eq!(rsp.try_block(&mut blocks, clocks), Some(clocks));
            assert_eq!(
                digest(&rsp),
                digest(&reference),
                "load {load:08x}, element {element}, offset {offset}"
            );
        }
        let hot = blocks.issue_stats().unwrap();
        assert_eq!(hot.jumps - cold.jumps, 16);
        assert_eq!(
            hot.generated - cold.generated,
            if supported { 32 } else { 0 }
        );
        assert_eq!(hot.helpers - cold.helpers, if supported { 0 } else { 32 });
    }
    assert_eq!(blocks.stats().segment_calls, 0);
}

#[test]
fn a_restored_imem_runs_its_own_block() {
    let mut rsp = Rsp::default();
    for (index, word) in [0x2401_0001, 0x2402_0002, BREAK].into_iter().enumerate() {
        let address = PhysicalAddress(0x0400_1000 + 4 * index as u32);
        assert!(rsp.write_local_word(address, word)); // addiu r1, 1; addiu r2, 2
    }
    rsp.enable_cpu_clock();
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 1));
    let saved = rsp.clone();
    // Run the block of a replaced word, then restore the saved IMEM.
    assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000), 0x2401_0007));
    let mut blocks = enabled();
    assert_eq!(rsp.try_block(&mut blocks, 100), Some(2));
    assert_eq!(rsp.registers[1], 7);
    rsp.clone_from(&saved);
    assert_eq!(rsp.try_block(&mut blocks, 100), Some(2));
    assert_eq!(rsp.registers[1..3], [1, 2]);
    assert_eq!(blocks.stats().builds, 2);
}

/// Load `words` from IMEM 0 and start at `pc` on the CPU clock.
fn loaded(words: &[u32], pc: u16) -> Rsp {
    let mut rsp = Rsp::default();
    for (index, &word) in words.iter().enumerate() {
        let address = PhysicalAddress(0x0400_1000 + 4 * index as u32);
        assert!(rsp.write_local_word(address, word));
    }
    rsp.pc = pc;
    rsp.enable_cpu_clock();
    assert!(rsp.write_reg(PhysicalAddress(0x0404_0010), 1));
    rsp
}

/// Run one local window from `start` with `blocks` and without, and
/// require the same result and state.
fn same_window(start: &Rsp, blocks: &mut Blocks, ticks: u64, limit: u64) -> Rsp {
    let mut raw = start.clone();
    let mut candidate = start.clone();
    let time = GuestTime::from_ticks(ticks);
    let expected = raw.run_local_clocks_mode::<false>(time, limit, &mut Blocks::interpreter());
    assert_eq!(candidate.run_local_clocks(time, limit, blocks), expected);
    assert_eq!(
        digest(&candidate),
        digest(&raw),
        "phase {ticks}, limit {limit}"
    );
    candidate
}

const ADDIU_4: u32 = 0x2484_0001; // addiu r4, r4, 1

#[test]
fn discarded_pairs_keep_host_words_but_no_guest_issues() {
    // Both words issue at once. BREAK stays outside this block.
    let start = loaded(&[ADDIU_4, 0x4a02_096c, BREAK], 0); // vxor v5, v1, v2
    let mut blocks = enabled();
    blocks.save_lead_issues();
    assert_eq!(start.clone().try_block(&mut blocks, 2), Some(1));
    assert_eq!(blocks.issue_stats().unwrap().pairs, 1);
    blocks.discard_lead_issues();
    assert_eq!(blocks.issue_stats(), Some(RspIssueStats::default()));
    let replay = same_window(&start, &mut blocks, 0, 3);
    assert_eq!((replay.pc, replay.registers[4]), (8, 1));
    let host = blocks.stats();
    assert_eq!((host.runs, host.clocks, host.block_words), (2, 2, 4));
    let guest = blocks.issue_stats().unwrap();
    assert_eq!((guest.generated, guest.helpers, guest.pairs), (1, 1, 1));
}

#[test]
fn a_full_block_leaves_out_a_last_word_that_pairs_after_it() {
    // Words 45 and 46 pair inside the block. Word 47, the last a block
    // can hold, pairs with word 48 outside it.
    let mut words = vec![ADDIU_4; 46];
    words.extend([0x4a02_096c, 0x4a04_19ac, ADDIU_4, BREAK]); // vxor v5; vxor v6
    let start = loaded(&words, 0);
    let mut blocks = enabled();
    // Tick 71 gives exactly 47 clocks. The first block covers 47 words in
    // 46 clocks, leaving just one clock for the second pair outside blocks.
    let end = same_window(&start, &mut blocks, 0, 71);
    assert_eq!(end.pc, 49 * 4);
    let host = blocks.stats();
    assert_eq!((host.clocks, host.block_words), (46, 47));
    let issued = blocks.issue_stats().unwrap();
    assert_eq!((issued.pairs, issued.outside), (2, 2));
    for ticks in 0..3 {
        for limit in 66..=72 {
            same_window(&start, &mut blocks, ticks, limit);
        }
        let before = blocks.issue_stats().unwrap();
        let rsp = same_window(&start, &mut blocks, ticks, 200);
        let after = blocks.issue_stats().unwrap();
        assert_eq!(after.pairs - before.pairs, 2);
        // With room for a successor the second pair can also run in a block.
        assert_eq!(after.outside - before.outside, 0);
        assert_eq!(rsp.registers[4], 47);
        assert_eq!(rsp.pc, 49 * 4);
    }
    assert!(blocks.stats().runs > 0);
}

#[test]
fn two_paths_to_the_same_pc_keep_distinct_exit_pipelines() {
    let words = [
        BREAK,
        0x1440_0001, // 4: bne r2, r0, 12 (the fall-through PC too)
        0x4881_f800, // 8: mtc2 r1, v31[0]
        0x4a00_f96c, // 12: vxor v5, v31, v0
        ADDIU_4,
        BREAK,
    ];
    let mut start = loaded(&words, 4);
    start.registers[1] = 0x1234;
    let mut blocks = enabled();
    // Fall-through waits three clocks for v31, then issues the pair.
    // Taken uses one of those clocks as the slot's idle, but the odd-word
    // target must issue alone, so ADDIU takes a fifth clock.
    for (r2, clocks) in [(0, 4), (1, 5), (0, 4)] {
        start.registers[2] = r2;
        let mut split = start.clone();
        // No successor yet, or the other path's timing is first.
        assert_eq!(split.try_block(&mut blocks, 7), Some(2));
        assert_eq!(split.pc, 12);
        let mut reference = start.clone();
        for _ in 0..2 {
            assert_eq!(reference.cpu_clock_tick(&mut NoLocalDpc), Ok(1));
        }
        assert_eq!(digest(&split), digest(&reference));
        assert_eq!(split.try_block(&mut blocks, clocks), Some(clocks));

        let mut short = start.clone();
        assert_eq!(short.try_block(&mut blocks, 2 + clocks - 1), Some(2));
        assert_eq!(digest(&short), digest(&reference));
        let mut chained = start.clone();
        assert_eq!(chained.try_block(&mut blocks, 2 + clocks), Some(2 + clocks));
        for _ in 0..clocks {
            reference.cpu_clock_tick(&mut NoLocalDpc).unwrap();
        }
        assert_eq!((chained.pc, chained.registers[4]), (20, 1));
        assert_eq!(digest(&chained), digest(&reference));
        assert_eq!(digest(&split), digest(&reference));
    }
}

#[test]
fn a_block_entry_tells_apart_pending_vector_writes() {
    let words = [
        VMUDH,       // 0: v3, paired with the next word
        ADDIU_4,     // 4
        ADDIU_4,     // 8: a block starts here
        0x4a01_19d0, // 12: vadd v7, v3, v1, waits for v3 after VMUDH
        ADDIU_4,     // 16
        BREAK,       // 20
    ];
    let mut blocks = enabled();
    // Build and run the block at 8 from an empty pipeline first.
    let direct = same_window(&loaded(&words, 8), &mut blocks, 0, 40);
    assert_eq!(direct.pc, 20);
    let runs = blocks.stats().runs;
    assert!(runs > 0);
    // Reaching 8 after VMUDH must not reuse that entry's timing.
    let after_vmudh = same_window(&loaded(&words, 0), &mut blocks, 0, 40);
    assert_eq!(after_vmudh.pc, 20);
    assert!(blocks.stats().runs > runs);
}

#[test]
fn a_block_entry_tells_apart_the_issue_after_a_break() {
    // An ADDIU and VXOR pair from an empty pipeline. The NOPs clear the
    // history, so after BREAK only the single issue tells the entries
    // apart: the same entry would issue the ADDIU alone.
    let words = [ADDIU_4, 0x4a02_096c, ADDIU_4, 0, 0, BREAK]; // vxor v5, v1, v2
    let mut blocks = enabled();
    let first = same_window(&loaded(&words, 0), &mut blocks, 0, 40);
    assert_eq!(first.pc, 20);
    let runs = blocks.stats().runs;
    assert!(runs > 0);
    let mut restarted = first;
    while !restarted.halted {
        restarted.cpu_clock_tick(&mut NoLocalDpc).unwrap();
    }
    assert!(restarted.write_reg(PhysicalAddress(0x0408_0000), 0));
    assert!(restarted.write_reg(PhysicalAddress(0x0404_0010), 1));
    let second = same_window(&restarted, &mut blocks, 0, 40);
    assert_eq!(second.pc, 20);
    assert_eq!(second.registers[4], 4);
}

#[test]
fn prepared_plans_from_one_address_match_the_interpreter_at_another() {
    let seeds = 0..48;
    let mut trained = enabled();
    trained.record_spans();
    for seed in seeds.clone() {
        compare(seed, &mut trained);
    }
    let spans = trained.recorded_spans().to_vec();
    assert!(!spans.is_empty());
    assert!(spans.iter().flatten().all(|&word| !super::links(word)));

    // The same programs 100 words further into IMEM, with every recorded
    // plan prepared: guest state must still match the interpreter.
    let mut prepared = enabled();
    prepared.prepare(spans.iter().cloned());
    let offered = prepared.prepared();
    assert_eq!(offered.spans, spans.len() as u64);
    assert_eq!(offered.compiled + offered.refused, offered.spans);
    assert_eq!(offered.used, 0);
    let compiler = prepared.compilation_stats();
    assert_eq!(compiler.compiled, 0);
    assert_eq!(compiler.compilation_ns, offered.compilation_ns);
    let mut demand = enabled();
    for seed in seeds {
        compare_at(seed, &mut prepared, 100);
        compare_at(seed, &mut demand, 100);
    }
    let used = prepared.prepared().used;
    assert!(used > 0);
    // Each use replaced exactly one demand compilation.
    assert_eq!(prepared.stats().compiled + used, demand.stats().compiled);
}

#[test]
fn preparation_refuses_linking_short_long_and_uncovered_sequences() {
    const JAL: u32 = 0x0c00_0010;
    const JALR: u32 = 0x0060_f809; // jalr r31, r3
    const BGEZAL: u32 = 0x0411_0002;
    const ADDIU: u32 = 0x2401_0001;
    let mut blocks = enabled();
    blocks.prepare([
        Box::from([ADDIU, JAL, ADDIU]),
        Box::from([ADDIU, JALR, ADDIU]),
        Box::from([ADDIU, BGEZAL, ADDIU]),
        Box::from([ADDIU]),
        vec![ADDIU; super::MAX_WORDS + 2].into_boxed_slice(),
        Box::from([ADDIU, UNKNOWN]),
        Box::from([0x1000_0002, ADDIU, ADDIU]), // a branch before the last two
        Box::from([ADDIU, ADDIU]),
        Box::from([ADDIU, ADDIU]),
        // A full block that ends with a branch and its slot.
        [vec![ADDIU; super::MAX_WORDS - 1], vec![0x1000_0002, ADDIU]]
            .concat()
            .into_boxed_slice(),
    ]);
    assert_eq!(
        blocks.prepared(),
        RspPrepared {
            spans: 9,
            compiled: 2,
            refused: 7,
            used: 0,
            compilation_ns: blocks.prepared().compilation_ns,
        }
    );
    blocks.set_enabled(false);
    assert!(blocks.prepared.is_empty());
}

#[test]
fn a_prepared_branch_block_takes_its_targets_from_where_it_runs() {
    // addiu r1, r1, 1; bne r1, r2, +2; addiu r3, r3, 1 (slot). Prepared as
    // if at PC 0, run at 0x100: taken reaches addiu r5 at 0x110, otherwise
    // BREAK at 0x10c stops first.
    let words = [0x2421_0001, 0x1422_0002, 0x2463_0001];
    let pc = 0x100;
    let mut program = vec![0; pc / 4];
    program.extend(words);
    program.extend([BREAK, 0x24a5_0001, BREAK]);
    for (r2, r5) in [(5, 1), (1, 0)] {
        let mut start = loaded(&program, pc as u16);
        start.registers[2] = r2;
        let mut blocks = enabled();
        blocks.prepare([Box::from(words)]);
        assert_eq!(blocks.prepared().compiled, 1);
        let after = same_window(&start, &mut blocks, 0, 12);
        assert_eq!(blocks.prepared().used, 1, "r2 {r2}");
        assert_eq!(blocks.stats().compiled, 0);
        assert_eq!(after.registers[1..6], [1, r2, 1, 0, r5], "r2 {r2}");
    }
}

#[test]
fn local_windows_stop_before_device_words_at_entry_and_after_a_block() {
    for stop in [
        BREAK,
        0x4003_5000, // mfc0 r3, DPC_CURRENT
        0x4082_1000, // mtc0 r2, SP_RD_LEN
        0x4082_2000, // mtc0 r2, SP_STATUS
    ] {
        let start = loaded(&[i_type(9, 0, 1, 5), i_type(9, 1, 2, 2), stop], 0);
        let mut blocks = enabled();
        for _ in 0..2 {
            let mut rsp = start.clone();
            assert_eq!(rsp.run_untimed(0, &mut blocks), 0);
            assert_eq!(digest(&rsp), digest(&start));
            assert_eq!(rsp.run_untimed(8, &mut blocks), 2);
            assert_eq!(rsp.pc, 8);
            assert_eq!(rsp.registers[1..=2], [5, 7]);
            assert!(!rsp.dma_active() && !rsp.halted);
            let before = digest(&rsp);
            assert_eq!(rsp.run_untimed(8, &mut blocks), 0);
            assert_eq!(digest(&rsp), before);
            compile_all(&mut blocks);
        }
        assert_eq!(blocks.stats().block_words, 2);
    }
}

#[test]
fn compiled_camera_marks_match_steps_across_overlays_and_restores() {
    let mut blocks = enabled();
    blocks.compile_in_place();
    let mut marked_words = 0;
    for seed in 0..12 {
        compare_marks(seed, &mut blocks, true);
        compile_all(&mut blocks);
        let before = blocks.stats().block_words;
        for code in &mut blocks.code {
            code.until_promotion = code.until_promotion.min(1);
        }
        compare_marks(seed, &mut blocks, true);
        marked_words += blocks.stats().block_words - before;
        compare_untimed(seed, &mut blocks);
    }
    assert!(marked_words > 0);
    assert!(blocks.stats().segment_calls > 0);
}

/// Promoted plans update marks without a call. Every word of the sets below
/// runs there from marks of its own, next to words that read what it left.
#[test]
fn promoted_marks_match_steps_for_every_word() {
    let mut random = Random(1);
    let mut words = Vec::new();
    // Few registers, so that words alias their own operands and others' results.
    let register = |random: &mut Random| random.below(5) as u32;
    for function in 0..64 {
        for element in 0..16 {
            let [vt, vs, vd] = [0; 3].map(|_| register(&mut random));
            // Half of them with one register twice, which VXOR turns into zero.
            let vt = if random.below(2) == 0 { vs } else { vt };
            words.push(0x4a00_0000 | element << 21 | vt << 16 | vs << 11 | vd << 6 | function);
        }
    }
    words.extend([0x4a01_096c, 0x4a22_112c, 0x4a42_112c]); // vxor of v1 or v2 with itself
    for element in 0..16 {
        for kind in 0..12 {
            for opcode in [0x32, 0x3a] {
                let [base, vt] = [0; 2].map(|_| register(&mut random));
                let offset = random.below(128) as u32;
                words.push(i_type(opcode, base, vt, kind << 11 | element << 7 | offset));
            }
        }
        for direction in [0, 2, 4, 6] {
            let [rt, register] = [0; 2].map(|_| register(&mut random));
            words.push(0x4800_0000 | r_type(direction, rt, register, 0, 0) | element << 7);
        }
    }
    for _ in 0..8 {
        for function in (0..8).chain(0x20..0x2c).filter(|f| ![1, 5].contains(f)) {
            let [rs, rt, rd] = [0; 3].map(|_| register(&mut random));
            let (rs, shift) = match function {
                0..4 => (0, rt),
                _ => (rs, 0),
            };
            if !(0x28..0x2a).contains(&function) {
                words.push(r_type(rs, rt, rd, shift, function));
            }
        }
        for opcode in (8..16).chain([0x20, 0x21, 0x23, 0x24, 0x25, 0x27, 0x28, 0x29, 0x2b]) {
            let rs = if opcode == 15 {
                0
            } else {
                register(&mut random)
            };
            let immediate = random.next() as u32;
            words.push(i_type(opcode, rs, register(&mut random), immediate));
        }
        words.push(0x4000_0000 | r_type(0, register(&mut random), 1, 0, 0)); // mfc0
    }
    for index in (1..words.len()).rev() {
        words.swap(index, random.below(index as u64 + 1) as usize);
    }

    let mut blocks = enabled();
    blocks.compile_in_place();
    for words in words.chunks(16) {
        let mut program = words.to_vec();
        program.push(BREAK);
        let mut start = loaded(&program, 0);
        start.track_camera(true, false);
        let length = words.len() as u64;
        for round in 0..8 {
            start.registers[1..].fill_with(|| random.next() as u32);
            let camera = start.memory.camera.as_mut().unwrap();
            camera.scatter(|| random.next());
            let mut stepped = start.clone();
            for _ in 0..length {
                assert!(stepped.step_untimed(&mut NoLocalDpc).is_ok());
            }
            let mut candidate = start.clone();
            assert_eq!(candidate.run_untimed(length, &mut blocks), length);
            assert_eq!(digest(&candidate), digest(&stepped), "{words:08x?}");
            let [candidate, stepped] =
                [&candidate, &stepped].map(|rsp| rsp.memory.camera.as_ref().unwrap());
            candidate.assert_matches(stepped);
            match round {
                0 => end_cold_starts(&mut blocks),
                1 => {
                    for code in &mut blocks.code {
                        code.until_promotion = code.until_promotion.min(1);
                    }
                }
                _ => {}
            }
        }
    }
    let stats = blocks.stats();
    assert!(!VECTOR_ARITHMETIC || stats.promotions as usize >= words.len() / 16);
}

/// A link clears the mark of its register before the slot uses it, and a
/// taken branch leaves without the marks of the next segment.
#[test]
fn promoted_marks_follow_links_slots_and_exits() {
    let load = i_type(0x23, 31, 1, 0);
    let store = i_type(0x2b, 31, 31, 0x40);
    let mut random = Random(7);
    for link in [
        3 << 26 | 4,            // jal
        r_type(2, 0, 31, 0, 9), // jalr
        i_type(1, 3, 16, 3),    // bltzal
        i_type(1, 3, 17, 3),    // bgezal
        i_type(4, 3, 0, 3),     // beq, which has no link
    ] {
        let program = [VMUDH, link, load, store, VMUDH, store, load, BREAK];
        let mut start = loaded(&program, 0);
        start.track_camera(true, false);
        let mut blocks = enabled();
        blocks.compile_in_place();
        for round in 0..24 {
            start.registers[3] = [0, 1, u32::MAX][round % 3];
            start.registers[2] = 16;
            let camera = start.memory.camera.as_mut().unwrap();
            camera.scatter(|| random.next());
            let limit = if round < 12 { 5 } else { 3 + round as u64 % 3 };
            let mut stepped = start.clone();
            for _ in 0..limit {
                assert!(stepped.step_untimed(&mut NoLocalDpc).is_ok());
            }
            let mut candidate = start.clone();
            assert_eq!(candidate.run_untimed(limit, &mut blocks), limit);
            assert_eq!(digest(&candidate), digest(&stepped), "{link:#x} {round}");
            let [candidate, stepped] =
                [&candidate, &stepped].map(|rsp| rsp.memory.camera.as_ref().unwrap());
            candidate.assert_matches(stepped);
            end_cold_starts(&mut blocks);
            if round > 2 {
                for code in &mut blocks.code {
                    code.until_promotion = code.until_promotion.min(1);
                }
            }
        }
        assert!(!VECTOR_ARITHMETIC || blocks.stats().promotions > 0);
    }
}

#[test]
fn camera_groups_pair_addresses_but_stop_at_exits() {
    use super::{Call, Plan, Vector};
    // A taken branch executes its delay slot but not the next segment.
    let words = [
        0x8c010000, 0x000109c0, 0x24220010, 0xac410000, 0x10000002, 0, 0x24220020, 0xac410000, 0,
    ];
    for promote in [false, true] {
        let groups = |camera| {
            let plan = Plan::lower(0, &words, promote, camera).unwrap();
            plan.calls
                .into_iter()
                .filter_map(|c| match c {
                    Call::Camera(group) => Some(group.into_vec()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert!(groups(false).is_empty());
        // A promoted plan updates marks in place.
        if promote && Vector::SUPPORTED {
            assert!(groups(true).is_empty());
        } else {
            assert_eq!(groups(true), [words[..4].to_vec(), words[6..8].to_vec()]);
        }
    }
}

#[test]
fn camera_groups_elide_only_unobservable_changes() {
    use super::{Call, Plan, camera_words};
    for promote in [true, false] {
        let plan = Plan::lower(0, &[0x24210010, 0x10000001, 0], promote, true).unwrap();
        assert!(!plan.calls.iter().any(|c| matches!(c, Call::Camera(_))));
    }
    // Products overwrite the full accumulator. A following add leaves
    // its upper slices live, and a multiply-add uses all three.
    let product = 0x4a0208c4;
    let next = 0x4a0408c5;
    for consumer in [0x4a0408d0, 0x4a0408cc, 0x4a0418c5] {
        assert_eq!(&*camera_words(&[product, consumer]), &[product, consumer]);
    }
    assert_eq!(&*camera_words(&[product, next]), &[next]);
}

#[test]
fn first_projection_replaces_an_unmarked_plan_at_the_same_pc() {
    let mut rsp = Rsp::default();
    // Copy the first word of a projection to a separate DMEM slot.
    let words = [0x8c010000, 0x24220080, 0xac410000, 0, 0, 0, 0, 0, BREAK];
    for (index, word) in words.into_iter().enumerate() {
        assert!(rsp.write_local_word(PhysicalAddress(0x04001000 + 4 * index as u32), word));
    }
    rsp.enable_cpu_clock();
    rsp.track_camera(true, false);
    assert!(rsp.write_reg(PhysicalAddress(0x04040010), 1));
    let mut blocks = enabled();
    blocks.compile_in_place();
    for active in [false, true] {
        if active {
            rsp.memory.camera.as_mut().unwrap().projection(0);
        }
        rsp.pc = 0;
        assert_eq!(rsp.run_untimed(8, &mut blocks), 8);
        end_cold_starts(&mut blocks);
        assert!(rsp.write_local_word(PhysicalAddress(0x04000080), 0));
        let before = blocks.stats().block_words;
        rsp.pc = 0;
        assert_eq!(rsp.run_untimed(8, &mut blocks), 8);
        assert_eq!(blocks.stats().block_words - before, 8);
        assert_eq!(blocks.camera, active);
        assert_eq!(
            rsp.memory
                .camera
                .as_ref()
                .unwrap()
                .marked(128, true, [0; 2]),
            active
        );
    }
}
