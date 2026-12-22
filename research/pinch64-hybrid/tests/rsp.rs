// SPDX-License-Identifier: GPL-3.0-or-later

//! The C RSP semantics against the core's own RSP words.

use pinch64_core::flat::{FlatEngine, RspProbe};
use pinch64_hybrid::{Compiler, Hybrid, Options};

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn word(&mut self) -> u32 {
        (self.next() >> 32) as u32
    }

    /// Values near the edges where saturation and carries change.
    fn lane(&mut self) -> u16 {
        const EDGES: [u16; 8] = [0, 1, 0x7fff, 0x8000, 0x8001, 0xffff, 0xfffe, 2];
        let word = self.word();
        if word & 3 == 0 {
            EDGES[(word >> 8) as usize & 7]
        } else {
            (word >> 16) as u16
        }
    }
}

/// A word of one of the kinds that the engine claims, with random fields.
fn word(random: &mut Random) -> u32 {
    let fields = random.word();
    match random.word() % 17 {
        16 => 0x4000_0000 | fields & 0x001f_0000 | (random.word() % 8) << 11,
        0..=6 => 0x4a00_0000 | (fields & 0x01ff_ffff),
        7 | 8 => 0xc800_0000 | (fields & 0x03ff_ffff & !0x4000) | (random.word() & 0x1800),
        9 | 10 => 0xe800_0000 | (fields & 0x03ff_ffff & !0x4000) | (random.word() & 0x1800),
        11 => 0x4800_0000 | (fields & 0x00df_ff80),
        12 if matches!(fields & 0x3f, 8 | 9 | 13) => fields & 0x03ff_f800 | 0x21,
        12 => fields & 0x03ff_f83f,
        13 => (0x20 + (fields >> 29)) << 26 | (fields & 0x03ff_ffff),
        14 => (0x28 + (fields >> 30)) << 26 | (fields & 0x03ff_ffff),
        _ => (8 + (fields >> 29)) << 26 | (fields & 0x03ff_ffff),
    }
}

fn seeded(random: &mut Random, memory: &[u8; 0x2000]) -> RspProbe {
    let mut probe = RspProbe::new(memory);
    let view = probe.view(0);
    for register in &mut view.registers[1..] {
        *register = random.word();
    }
    for lane in view
        .vectors
        .iter_mut()
        .chain(view.accumulator.iter_mut())
        .flatten()
    {
        *lane = random.lane();
    }
    *view.vco = random.word() as u16;
    *view.vcc = random.word() as u16;
    *view.vce = random.word() as u8;
    let pending = random.word();
    view.divider.set_halves(
        (pending & 1 != 0).then_some((pending >> 16) as u16),
        random.lane(),
    );
    probe
}

/// Run both to the end of `words`, the core taking each word that the engine
/// refuses. Compare after every engine run. Returns how many refused words
/// the core accepted.
fn compare(engine: &mut Hybrid, start: &RspProbe, words: u64, context: &str) -> u64 {
    let (mut left, mut right) = (start.clone(), start.clone());
    let mut done = 0;
    let mut refused = 0;
    while done < words {
        let mut view = left.view(words - done);
        engine.rsp(&mut view);
        let (pc, resume, taken) = (view.pc, view.resume, view.taken);
        let ran = words - done - view.left;
        left.set_position(pc, resume, taken);
        for _ in 0..ran {
            assert!(right.step(), "{context}: the core refuses a word");
        }
        done += ran;
        assert!(left.digest() == right.digest(), "{context}: after {done}");
        if done < words {
            let (a, b) = (left.step(), right.step());
            assert_eq!(a, b);
            if !a {
                break;
            }
            refused += 1;
            done += 1;
        }
    }
    refused
}

fn interpreter() -> Hybrid {
    Hybrid::new(Options::default())
}

#[test]
fn single_words_match_the_core() {
    let mut random = Random(0x1234_5678_9abc_def1);
    let mut engine = interpreter();
    const CASES: u64 = 200_000;
    for case in 0..CASES {
        let mut memory = [0; 0x2000];
        for bytes in memory[..0x1000].as_chunks_mut::<8>().0 {
            *bytes = random.next().to_be_bytes();
        }
        let tested = word(&mut random);
        memory[0x1000..0x1004].copy_from_slice(&tested.to_be_bytes());
        let probe = seeded(&mut random, &memory);
        let accepted = compare(&mut engine, &probe, 1, &format!("case {case} {tested:08x}"));
        // Only BREAK and the semaphore are left to the core.
        assert!(
            accepted == 0 || tested & 0xfc00_003f == 0x0d || tested & 0xffe0_ffff == 0x4000_3800,
            "{tested:08x} is refused"
        );
    }
}

/// A word that the core runs too, so that a program goes on past it.
fn accepted_word(random: &mut Random) -> u32 {
    loop {
        let word = word(random);
        let mut memory = [0; 0x2000];
        memory[0x1000..0x1004].copy_from_slice(&word.to_be_bytes());
        if word & 0xfc00_003f != 0x0d && RspProbe::new(&memory).step() {
            return word;
        }
    }
}

/// Straight words mixed with short branches, jumps and links over the first
/// `words` words of IMEM.
fn program(random: &mut Random, memory: &mut [u8; 0x2000], words: u32) {
    let mut control = false;
    for index in 0..words {
        let roll = random.word() % 8;
        let instruction = if roll == 0 && !control {
            control = true;
            let registers = random.word() & 0x03ff_0000;
            let distance = random.word() % 24 + 1;
            match random.word() % 6 {
                0 => 0x1000_0000 | registers | distance,
                1 => 0x1400_0000 | registers | distance,
                2 => 0x1800_0000 | (registers & 0x03e0_0000) | distance,
                3 => 0x0400_0000 | (registers & 0x03f1_0000 & !0x000e_0000) | distance,
                4 => 0x0c00_0000 | ((index + distance) & 0x3ff),
                _ => 0x03e0_0009 | (random.word() & 0xf800),
            }
        } else {
            control = false;
            accepted_word(random)
        };
        let at = 0x1000 + 4 * index as usize;
        memory[at..at + 4].copy_from_slice(&instruction.to_be_bytes());
    }
}

#[test]
fn programs_match_the_core_for_every_word_budget() {
    let mut random = Random(0xfeed_beef_0bad_f00d);
    let mut engine = interpreter();
    for case in 0..400 {
        let mut memory = [0; 0x2000];
        for bytes in memory[..0x1000].as_chunks_mut::<8>().0 {
            *bytes = random.next().to_be_bytes();
        }
        program(&mut random, &mut memory, 1024);
        let probe = seeded(&mut random, &memory);
        let words = u64::from(random.word() % 3000 + 1);
        compare(&mut engine, &probe, words, &format!("program {case}"));
    }
}

#[test]
fn programs_prepared_by_clang_match_the_core_for_every_word_budget() {
    prepared_programs_match(Compiler::Clang, 8);
}

#[test]
fn programs_prepared_here_match_the_core_for_every_word_budget() {
    prepared_programs_match(Compiler::Cranelift, 150);
}

fn prepared_programs_match(compiler: Compiler, programs: u64) {
    let mut random = Random(0x0123_4567_89ab_cdef);
    let mut engine = Hybrid::new(Options {
        prepare: true,
        compiler,
        ..Options::default()
    });
    const WORDS: u32 = 160;
    let mut native = 0;
    for case in 0..programs {
        let mut memory = [0; 0x2000];
        program(&mut random, &mut memory, WORDS);
        // Every program loops, with a random word in the slot.
        let end = 0x1000 + 4 * WORDS as usize;
        memory[end..end + 4].copy_from_slice(&0x0800_0000u32.to_be_bytes());
        memory[end + 4..end + 8].copy_from_slice(&accepted_word(&mut random).to_be_bytes());
        for round in 0..60 {
            if round % 20 == 19 {
                engine.finish();
            }
            for bytes in memory[..0x1000].as_chunks_mut::<8>().0 {
                *bytes = random.next().to_be_bytes();
            }
            let probe = seeded(&mut random, &memory);
            let words = u64::from(random.word() % 3000 + 1);
            let context = format!("program {case} round {round}");
            compare(&mut engine, &probe, words, &context);
        }
        let ran = engine.counters().rsp_native;
        assert!(ran > native, "program {case} never ran prepared code");
        native = ran;
    }
    let counters = engine.counters();
    assert_eq!(counters.compile_failures, 0);
    // Enough to say that each program ran mostly prepared code.
    assert!(native > 15_000 * programs, "{counters:?}");
}

#[test]
fn prepared_code_stops_once_its_words_change() {
    for compiler in [Compiler::Clang, Compiler::Cranelift] {
        code_stops_once_its_words_change(compiler);
    }
}

fn code_stops_once_its_words_change(compiler: Compiler) {
    let mut random = Random(0x5555_aaaa_1234_4321);
    let mut engine = Hybrid::new(Options {
        prepare: true,
        compiler,
        ..Options::default()
    });
    let mut memory = [0; 0x2000];
    // ADDIU r1, r1, n; J 0; ADDIU r2, r2, 1.
    let mut load = |memory: &mut [u8; 0x2000], step: u32| {
        for (index, word) in [0x2421_0000 | step, 0x0800_0000, 0x2442_0001]
            .into_iter()
            .enumerate()
        {
            memory[0x1000 + 4 * index..][..4].copy_from_slice(&word.to_be_bytes());
        }
        seeded(&mut random, memory)
    };
    let first = load(&mut memory, 1);
    for _ in 0..40 {
        compare(&mut engine, &first, 3000, "first");
    }
    engine.finish();
    compare(&mut engine, &first, 3000, "first, prepared");
    let native = engine.counters().rsp_native;
    assert!(native > 0);
    let second = load(&mut memory, 2);
    compare(&mut engine, &second, 3000, "second");
    assert_eq!(engine.counters().rsp_native, native);
}

#[test]
fn a_damaged_cache_file_is_not_used() {
    let cache = std::env::temp_dir().join(format!("hybrid-damaged-{}", std::process::id()));
    let options = || Options {
        prepare: true,
        cache: Some(cache.clone()),
        ..Options::default()
    };
    // Adds `step` to $3 in an endless loop.
    let memory = |step: u32| {
        let mut memory = [0; 0x2000];
        let words = [0x2421_0001, 0x2442_0001, 0x2463_0000 | step, 0x0800_0000, 0];
        for (index, word) in words.iter().enumerate() {
            memory[0x1000 + 4 * index..][..4].copy_from_slice(&u32::to_be_bytes(*word));
        }
        memory
    };
    let run = |engine: &mut Hybrid, step| {
        let mut probe = RspProbe::new(&memory(step));
        let mut view = probe.view(3000);
        engine.rsp(&mut view);
        view.registers[3]
    };
    let mut engine = Hybrid::new(options());
    for _ in 0..40 {
        run(&mut engine, 1);
    }
    engine.finish();
    run(&mut engine, 1);
    assert!(engine.counters().rsp_native > 0);
    drop(engine);
    let reused = Hybrid::new(options()).counters().rsp_from_cache;
    assert!(reused > 0);

    let files = |extension: &str| -> Vec<std::path::PathBuf> {
        std::fs::read_dir(&cache)
            .unwrap()
            .flat_map(|directory| std::fs::read_dir(directory.unwrap().path()).unwrap())
            .map(|file| file.unwrap().path())
            .filter(|path| path.extension().is_some_and(|kind| kind == extension))
            .collect()
    };
    for library in files("so") {
        let bytes = std::fs::read(&library).unwrap();
        // A loaded library must keep its own file.
        std::fs::remove_file(&library).unwrap();
        std::fs::write(&library, [&bytes[..], &[0]].concat()).unwrap();
    }
    assert_eq!(Hybrid::new(options()).counters().rsp_from_cache, 0);
    for library in files("so") {
        let bytes = std::fs::read(&library).unwrap();
        std::fs::remove_file(&library).unwrap();
        std::fs::write(&library, &bytes[..bytes.len() - 1]).unwrap();
    }
    assert_eq!(Hybrid::new(options()).counters().rsp_from_cache, reused);
    // Without the word that differs, the manifest would match either program.
    for manifest in files("rsp") {
        let text = std::fs::read_to_string(&manifest).unwrap();
        let cut: String = text
            .lines()
            .filter(|line| !line.starts_with("8 "))
            .flat_map(|line| [line, "\n"])
            .collect();
        assert_ne!(text, cut);
        std::fs::write(&manifest, cut).unwrap();
    }
    let mut engine = Hybrid::new(options());
    assert_eq!(engine.counters().rsp_from_cache, 0);
    assert_eq!(run(&mut engine, 2), 1200);
    drop(engine);
    std::fs::remove_dir_all(&cache).unwrap();
}

#[test]
fn remembered_words_are_compiled_again_only_if_whole() {
    let cache = std::env::temp_dir().join(format!("hybrid-words-{}", std::process::id()));
    let options = |fixed| Options {
        prepare: true,
        compiler: Compiler::Cranelift,
        fixed,
        cache: Some(cache.clone()),
        ..Options::default()
    };
    let mut memory = [0; 0x2000];
    let words = [0x2421_0001u32, 0x2442_0001, 0x0800_0000, 0x2463_0001];
    for (index, word) in words.iter().enumerate() {
        memory[0x1000 + 4 * index..][..4].copy_from_slice(&word.to_be_bytes());
    }
    let run = |engine: &mut Hybrid| {
        let mut probe = RspProbe::new(&memory);
        let mut view = probe.view(4000);
        engine.rsp(&mut view);
        assert_eq!((view.left, view.registers[3]), (0, 1000));
    };
    let mut engine = Hybrid::new(options(false));
    for _ in 0..40 {
        run(&mut engine);
    }
    engine.finish();
    drop(engine);

    let mut again = Hybrid::new(options(true));
    assert!(again.counters().rsp_from_cache > 0);
    run(&mut again);
    assert!(again.counters().rsp_native >= 3900);
    drop(again);

    for file in std::fs::read_dir(cache.join("rsp-words")).unwrap() {
        let path = file.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text.replacen("24630001", "24630002", 1)).unwrap();
    }
    let mut damaged = Hybrid::new(options(true));
    assert_eq!(damaged.counters().rsp_from_cache, 0);
    run(&mut damaged);
    drop(damaged);
    std::fs::remove_dir_all(&cache).unwrap();
}

#[test]
fn a_program_that_stays_gets_its_code_without_waiting() {
    let mut engine = Hybrid::new(Options {
        prepare: true,
        compiler: Compiler::Cranelift,
        ..Options::default()
    });
    let mut memory = [0; 0x2000];
    // ADDIU r1, r1, 1; J 0; NOP.
    for (index, word) in [0x2421_0001u32, 0x0800_0000, 0].iter().enumerate() {
        memory[0x1000 + 4 * index..][..4].copy_from_slice(&word.to_be_bytes());
    }
    let mut probe = RspProbe::new(&memory);
    let begin = std::time::Instant::now();
    while engine.counters().rsp_native == 0 {
        assert!(begin.elapsed().as_secs() < 60, "no code arrives");
        engine.rsp(&mut probe.view(3000));
    }
}

#[test]
fn remembered_words_at_impossible_addresses_are_ignored() {
    use sha2::{Digest, Sha256};
    let cache = std::env::temp_dir().join(format!("hybrid-addresses-{}", std::process::id()));
    std::fs::create_dir_all(cache.join("rsp-words")).unwrap();
    for text in ["1ffc\n", "ffe\n", "2\n2 0000000d\n", "0\n10000 0000000d\n"] {
        let hash = Sha256::digest(text.as_bytes());
        let name = u64::from_be_bytes(hash[..8].try_into().unwrap());
        std::fs::write(cache.join(format!("rsp-words/{name:016x}.rsp")), text).unwrap();
    }
    let engine = Hybrid::new(Options {
        prepare: true,
        compiler: Compiler::Cranelift,
        fixed: true,
        cache: Some(cache.clone()),
        ..Options::default()
    });
    assert_eq!(engine.counters().rsp_from_cache, 0);
    drop(engine);
    std::fs::remove_dir_all(&cache).unwrap();
}

/// Any transfer of control, refused ones included.
fn transfer(random: &mut Random) -> u32 {
    let fields = random.word();
    let registers = fields & 0x03ff_0000;
    let distance = (random.word() % 40).wrapping_sub(20) & 0xffff;
    match random.word() % 11 {
        0 => 0x1000_0000 | registers | distance,
        1 => 0x1400_0000 | registers | distance,
        2 => 0x1800_0000 | registers & 0x03e0_0000 | distance,
        3 => 0x1c00_0000 | registers & 0x03e0_0000 | distance,
        4 | 5 => 0x0400_0000 | registers & 0x03f1_0000 | distance,
        6 => 0x1800_0000 | registers | distance,
        7 => 0x0800_0000 | fields & 0x07ff_ffff,
        8 => 0x0000_0008 | fields & 0x03e0_0000,
        9 => 0x0000_0009 | fields & 0x03e0_f800,
        _ => 0x03e0_0008,
    }
}

/// Dense and backward transfers, transfers in delay slots, refused words,
/// starts anywhere, and code that arrives whenever it does.
#[test]
fn tangled_programs_match_the_core_while_code_arrives() {
    let mut random = Random(0x0bad_cafe_1357_2468);
    let mut engine = Hybrid::new(Options {
        prepare: true,
        compiler: Compiler::Cranelift,
        ..Options::default()
    });
    for case in 0..60 {
        let mut memory = [0; 0x2000];
        let every = random.word() % 20 + 3;
        for word_bytes in memory[0x1000..].as_chunks_mut::<4>().0 {
            let next = match random.word() % (every * 8) {
                0..8 => transfer(&mut random),
                8 => word(&mut random),
                _ => accepted_word(&mut random),
            };
            *word_bytes = next.to_be_bytes();
        }
        for round in 0..60 {
            if random.word().is_multiple_of(16) {
                engine.finish();
            }
            for bytes in memory[..0x1000].as_chunks_mut::<8>().0 {
                *bytes = random.next().to_be_bytes();
            }
            let mut probe = seeded(&mut random, &memory);
            let mut pc = || (random.word() % 64 * 4) as u16;
            match round % 5 {
                0 => {}
                1 => {
                    let (at, resume) = (pc(), pc());
                    probe.set_position(at, Some(resume), round % 2 != 0);
                }
                _ => probe.set_position(pc(), None, false),
            }
            let words = u64::from(random.word() % 2000 + 1);
            compare(&mut engine, &probe, words, &format!("{case} {round}"));
        }
    }
    let counters = engine.counters();
    assert_eq!(counters.compile_failures, 0);
    assert!(counters.rsp_native > 500_000, "{counters:?}");
}

/// A word that the compiler leaves to the core.
fn device_word(random: &mut Random) -> u32 {
    let target = random.word() & 0x001f_0000;
    // MTC0 to SP_MEM_ADDR, SP_DRAM_ADDR and the semaphore, and MFC0 from it.
    target | [0x4080_0000, 0x4080_0800, 0x4080_3800, 0x4000_3800][random.word() as usize % 4]
}

/// Every kind of transfer from word `from` to word `to`, some of which read
/// the register they link.
fn any_transfer(random: &mut Random, from: usize, to: usize) -> u32 {
    let fields = random.word();
    let relative = (to as u32).wrapping_sub(from as u32 + 1) & 0xffff;
    let (rs, rt) = (fields & 0x03e0_0000, fields & 0x001f_0000);
    match random.word() % 12 {
        0 => 0x1000_0000 | rs | rt | relative,
        1 => 0x1400_0000 | rs | rt | relative,
        2 => 0x1800_0000 | rs | relative,
        3 => 0x1c00_0000 | rs | relative,
        4 => 0x0400_0000 | rs | relative,
        5 => 0x0401_0000 | rs | relative,
        6 => 0x0410_0000 | rs | relative,
        7 => 0x07f1_0000 | relative,
        8 => 0x0800_0000 | to as u32,
        9 => 0x0c00_0000 | to as u32,
        10 => 0x0000_0008 | rs,
        _ if fields & 1 != 0 => 0x0000_0009 | rs | rs >> 10,
        _ => 0x0000_0009 | rs | fields & 0xf800,
    }
}

#[test]
fn transfers_whose_slot_the_core_runs_match_it() {
    let mut random = Random(0x9999_1234_5678_1111);
    let mut engine = Hybrid::new(Options {
        prepare: true,
        compiler: Compiler::Cranelift,
        ..Options::default()
    });
    for case in 0..120 {
        let mut memory = [0; 0x2000];
        let mut put = |index: usize, word: u32| {
            memory[0x1000 + 4 * index..][..4].copy_from_slice(&word.to_be_bytes());
        };
        // Half of the programs continue from the end of IMEM at its start.
        let words = random.word() as usize % 40 + 8;
        let base = if case % 2 == 0 {
            1024 - random.word() as usize % words
        } else {
            random.word() as usize % 900
        };
        let at = |index: usize| (base + index) % 1024;
        let mut index = 0;
        while index < words {
            if random.word().is_multiple_of(5) {
                let to = at(random.word() as usize % words);
                put(at(index), any_transfer(&mut random, at(index), to));
                index += 1;
                let slot = if random.word().is_multiple_of(4) {
                    // Code is only learned where a run gets past a transfer.
                    accepted_word(&mut random)
                } else {
                    device_word(&mut random)
                };
                put(at(index), slot);
            } else if random.word().is_multiple_of(8) {
                put(at(index), device_word(&mut random));
            } else {
                put(at(index), accepted_word(&mut random));
            }
            index += 1;
        }
        put(at(index), 0x0800_0000 | at(0) as u32);
        put(at(index + 1), device_word(&mut random));
        for round in 0..90 {
            if round == 20 || round == 40 {
                engine.finish();
            }
            let mut probe = seeded(&mut random, &memory);
            for register in &mut probe.view(0).registers[1..] {
                match random.word() % 4 {
                    0 => *register = 0,
                    1 => {}
                    _ => *register = 4 * at(random.word() as usize % words) as u32,
                }
            }
            let start = if round % 3 == 0 {
                at(random.word() as usize % words)
            } else {
                at(0)
            };
            probe.set_position(4 * start as u16, None, false);
            let budget = if round < 40 {
                u64::from(random.word() % 1500 + 1)
            } else {
                round - 39
            };
            let context = format!("case {case}, round {round}");
            compare(&mut engine, &probe, budget, &context);
        }
    }
    let counters = engine.counters();
    assert_eq!(counters.compile_failures, 0);
    assert!(counters.rsp_native > 200_000, "{counters:?}");
}

#[test]
fn a_loop_with_device_words_mostly_runs_prepared() {
    // Two words that lead back to an ordinary transfer, which is where code
    // Code is only learned where a run gets past a transfer, so start with
    // one. The core runs two of the 18 words of the loop, one in a slot.
    let mut program = [0x2421_0001_u32; 20];
    program[0] = 0x0800_0003;
    program[12] = 0x4081_0000;
    program[18] = 0x1000_ffed;
    program[19] = 0x4081_0800;
    let mut memory = [0; 0x2000];
    for (bytes, word) in memory[0x1000..]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(program)
    {
        *bytes = word.to_be_bytes();
    }
    let mut engine = Hybrid::new(Options {
        prepare: true,
        compiler: Compiler::Cranelift,
        ..Options::default()
    });
    let probe = RspProbe::new(&memory);
    compare(&mut engine, &probe, 2000, "learning");
    engine.finish();
    let before = engine.counters().rsp_native;
    compare(&mut engine, &probe, 1800, "prepared");
    let native = engine.counters().rsp_native - before;
    assert!(native >= 1550, "{native}");
}
