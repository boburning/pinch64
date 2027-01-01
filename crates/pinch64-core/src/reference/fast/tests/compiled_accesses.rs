// SPDX-License-Identifier: GPL-3.0-or-later

//! Loads and stores that compiled code completes without the host, against
//! the interpreter. Debug builds also check every hit before compiled code
//! runs.

use super::compiled_boundaries::{Pair, idle};
use super::snapshot::console_with;
use super::*;
use crate::CpuCompilation;

const LW: u32 = 0x23;
const SW: u32 = 0x2b;
/// DADDU r5, r5, r9
const ADD: u32 = 5 << 21 | 9 << 16 | 5 << 11 | 0x2d;

/// Loops of loads, stores and CACHE operations on few lines, so that most
/// accesses find their line in the data cache, and others take it away. Returns
/// the instructions that compiled code ran.
fn accesses(rng: &mut Rng) -> u64 {
    const LOADS: [u32; 11] = [
        0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x31, 0x35, 0x37,
    ];
    const STORES: [u32; 8] = [0x28, 0x29, 0x2a, 0x2b, 0x2e, 0x39, 0x3d, 0x3f];
    // Where its lines are in the cache may differ from KSEG0.
    let mapped = rng.pick(&[0x0040_0000, 0x0040_1000]);
    let mut pair = Pair::new();
    for bench in [&mut pair.plain, &mut pair.native] {
        bench.rsp_runs = rng.0.is_multiple_of(2);
        bench.cached = !rng.0.is_multiple_of(5);
        for page in [mapped, DATA | 0x2000_0000] {
            bench.map[page as usize >> 12] = DATA & 0x1fff_ffff;
        }
    }
    let mut first = blank(CODE);
    first.status = CU1 | rng.pick(&[0, FR]);
    first.gpr[1..=5].copy_from_slice(
        &[
            DATA,
            // Uncached, mapped, another line of the same place in the cache,
            // and the end of the line that holds the last of the code.
            DATA | 0x2000_0000,
            mapped,
            DATA + 0x2000,
            CODE + 0x58,
        ]
        .map(|base| base as i32 as u64),
    );
    for register in &mut first.gpr[16..24] {
        *register = rng.next();
    }
    first.fpr = std::array::from_fn(|_| rng.next());
    // Compiled code leaves that line to the interpreter, which takes the rest
    // of the lap.
    let last = if rng.below(4) == 0 { 5 } else { 1 };
    let mut words: Vec<u32> = (0..16)
        .map(|_| {
            let base = 1 + rng.pick(&[0, 0, 0, 1, 2, 3, last - 1]);
            let op = match rng.below(16) {
                0 => {
                    let operation = rng.pick(&[1, 9, 0x0d, 0x11, 0x15, 0x19]);
                    return i(0x2f, base, operation, 16 * rng.below(3));
                }
                1..8 => rng.pick(&STORES),
                _ => rng.pick(&LOADS),
            };
            let size = match op {
                0x21 | 0x25 | 0x29 => 2,
                0x23 | 0x27 | 0x2b | 0x31 | 0x39 => 4,
                0x35 | 0x37 | 0x3d | 0x3f => 8,
                _ => 1,
            };
            // Mostly in few registers, and sometimes in register 0.
            let register = match op {
                0x31 | 0x35 | 0x39 | 0x3d => rng.below(32),
                _ => rng.pick(&[0, 16, 17, 18, 19, 20, 21, 22]),
            };
            i(op, base, register, rng.below(40) & !(size - 1))
        })
        .collect();
    words.extend([i(ADDIU, 30, 30, 0xffff), i(5, 30, 0, 0xffee), 0]);
    words.extend([idle(CODE + 4 * words.len() as u32), 0]);
    write(&mut first.ram, CODE, &words);
    pair.native.compile(&[(CODE, &words)]);
    let mut ran = 0;
    for _ in 0..4 {
        (first.pc, first.slot, first.gpr[30]) = (CODE as i32 as u64, None, 6);
        let time = rng.pick(&[100, 300, 3000, 3000]);
        let (after, instructions) = pair.run(&first, time);
        ran += instructions;
        first = after;
        // The RSP starts, stops or catches up with the CPU, or is so far behind
        // that it has to wait for no more lines.
        let (runs, lines) = (rng.below(2) == 0, rng.below(4));
        for bench in [&mut pair.plain, &mut pair.native] {
            bench.rsp_runs = runs;
            match lines {
                0 => bench.posts = 0,
                1 => {
                    bench.posted.fill(physical(DATA) >> 4);
                    bench.posts = POSTED as u32;
                }
                _ => {}
            }
        }
        pair.native.keeps_hits = true;
    }
    ran
}

#[test]
fn generated_accesses() {
    let mut rng = Rng(0x2584);
    let ran: u64 = (0..400).map(|_| accesses(&mut rng)).sum();
    assert!(ran > 20_000, "{ran}");
}

#[test]
#[ignore = "larger fixed-seed sweep"]
fn more_generated_accesses() {
    let mut rng = Rng(0x2585);
    for _ in 0..20_000 {
        accesses(&mut rng);
    }
}

fn physical(address: u32) -> u32 {
    address & 0x1fff_ffff
}

/// Run words at CODE, compiled and not, with r1 = `base`.
fn run(pair: &mut Pair, base: u64, words: &[u32], registers: &[(usize, u64)]) -> Probe {
    let mut first = blank(CODE);
    first.gpr[1] = base;
    for &(register, value) in registers {
        first.gpr[register] = value;
    }
    let mut words = words.to_vec();
    words.extend([idle(CODE + 4 * words.len() as u32), 0]);
    write(&mut first.ram, CODE, &words);
    pair.native.compile(&[(CODE, &words)]);
    let (after, ran) = pair.run(&first, 20_000);
    assert!(ran > 0);
    after
}

#[test]
fn a_load_from_changed_code_allows_no_store_there() {
    let mut pair = Pair::new();
    for bench in [&mut pair.plain, &mut pair.native] {
        let line = physical(CODE) / DATA_LINE as u32;
        bench.data[line as usize % DATA_LINES] = (line + 1) | CHANGED | UNWRITTEN;
    }
    // The store replaces the word after it.
    let words = [i(LW, 1, 6, 0), i(SW, 1, 2, 8), i(ADDIU, 3, 3, 1)];
    let other = i(ADDIU, 3, 3, 7).into();
    let after = run(&mut pair, CODE as i32 as u64, &words, &[(2, other)]);
    assert_eq!(after.gpr[3], 7);
}

#[test]
fn code_that_came_into_use_allows_no_store_to_it() {
    const FUNCTION: u32 = CODE + 0x1000;
    let function = [i(ADDIU, 5, 5, 1), 0x03e0_0008, 0];
    let other = i(ADDIU, 5, 5, 7);
    let call = 3 << 26 | (FUNCTION & 0x0fff_ffff) >> 2;
    let mut pair = Pair::new();
    pair.native.compile(&[(FUNCTION, &function)]);
    // The first store is before anything looks for code there.
    let words = [
        i(SW, 1, 2, 0),
        i(SW, 1, 3, 4),
        call,
        0,
        i(SW, 1, 4, 0),
        call,
        0,
    ];
    let registers = [
        (2, function[0].into()),
        (3, function[1] as i32 as u64),
        (4, other.into()),
    ];
    let after = run(&mut pair, FUNCTION as i32 as u64, &words, &registers);
    assert_eq!(after.gpr[5], 1 + 7);
}

#[test]
fn an_interpreted_store_past_the_cache_takes_back_a_hit() {
    const INTERPRETED: u32 = CODE + 0x1000;
    let call = |to: u32| 3 << 26 | (to & 0x0fff_ffff) >> 2;
    let compiled = [i(SW, 1, 3, 0), i(ADDIU, 3, 3, 1), call(INTERPRETED), 0];
    let mut first = blank(CODE);
    first.gpr[1] = DATA as i32 as u64;
    first.gpr[2] = (DATA | 0x2000_0000) as i32 as u64;
    write(&mut first.ram, CODE, &compiled);
    write(
        &mut first.ram,
        INTERPRETED,
        &[i(SW, 2, 3, 4), call(CODE), 0],
    );
    let mut pair = Pair::new();
    for bench in [&mut pair.plain, &mut pair.native] {
        bench.map[(DATA | 0x2000_0000) as usize >> 12] = physical(DATA);
    }
    pair.native.compile(&[(CODE, &compiled)]);
    let (_, ran) = pair.run(&first, 2000);
    assert!(ran > 100, "{ran}");
}

#[test]
fn a_store_that_shows_two_lines_allows_no_other() {
    const MAPPED: u32 = 0x0040_0000;
    let mut pair = Pair::new();
    for bench in [&mut pair.plain, &mut pair.native] {
        bench.rsp_runs = true;
        bench.map[MAPPED as usize >> 12] = physical(DATA);
    }
    // The second store shows its line and, as it takes its place, the first's.
    let words = [i(SW, 2, 3, 0), i(SW, 1, 3, 0), i(SW, 1, 4, 4)];
    let other = (DATA + 0x2000) as i32 as u64;
    let registers = [(2, other), (3, 3), (4, 4)];
    run(&mut pair, MAPPED.into(), &words, &registers);
    let (shown, line) = (pair.native.caches().posted, physical(DATA) >> 4);
    let lines: Vec<_> = shown.iter().map(|&(line, _)| line).collect();
    assert_eq!(lines, [line, line + 0x200, line]);
}

#[test]
fn lines_that_no_longer_wait_for_the_rsp_allow_no_store() {
    const MAPPED: u32 = 0x0040_0000;
    let mut pair = Pair::new();
    for bench in [&mut pair.plain, &mut pair.native] {
        bench.rsp_runs = true;
        bench.posts = POSTED as u32 - 1;
        bench.map[MAPPED as usize >> 12] = physical(DATA);
    }
    // The load takes the place of a changed line, for which there is no room.
    let words = [
        i(SW, 2, 3, 0x40),
        i(SW, 1, 3, 0),
        i(LW, 2, 5, 0x2040),
        i(SW, 1, 4, 4),
    ];
    let registers = [(2, DATA as i32 as u64), (3, 3), (4, 4)];
    run(&mut pair, MAPPED.into(), &words, &registers);
    let shown = pair.native.caches().posted;
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].0, physical(DATA) >> 4);
}

#[test]
fn a_round_that_changes_only_memory_is_not_passed() {
    let words = [
        i(LW, 1, 5, 0),
        i(ADDIU, 5, 5, 1),
        i(SW, 1, 5, 0),
        i(ADDIU, 0, 5, 0),
        i(4, 0, 0, 0xfffb),
        0,
    ];
    let mut pair = Pair::new();
    let after = run(&mut pair, DATA as i32 as u64, &words, &[]);
    // Compiled code did this without the host.
    let hits: Vec<_> = pair.native.hits.iter().collect();
    assert_eq!(hits, [(DATA, physical(DATA), true)]);
    let at = physical(DATA) as usize;
    let count = u32::from_be_bytes(after.ram[at..at + 4].try_into().unwrap());
    // A lap is six instructions and a stall.
    assert!(count > 2000, "{count}");
}

#[test]
fn a_hit_refuses_what_the_host_would() {
    let base = DATA as i32 as u64;
    for (word, status) in [
        (i(LW, 1, 6, 1), CU1),
        (i(LW, 1, 6, 2), CU1),
        (i(0x21, 1, 6, 1), CU1),
        (i(0x3f, 1, 6, 4), CU1),
        // The same line, but not at a sign-extended address.
        (i(LW, 7, 6, 0), CU1),
        (i(SW, 7, 6, 0), CU1),
        (i(0x31, 1, 6, 0), 0),
        (i(0x3d, 1, 6, 0), 0),
    ] {
        let mut pair = Pair::new();
        let mut first = blank(CODE);
        (first.gpr[1], first.gpr[7]) = (base, base & 0xffff_ffff);
        first.status = status;
        let words = [
            i(SW, 1, 6, 0),
            i(LW, 1, 5, 0),
            word,
            i(ADDIU, 9, 9, 1),
            idle(CODE + 16),
            0,
        ];
        write(&mut first.ram, CODE, &words);
        pair.native.compile(&[(CODE, &words)]);
        let (after, ran) = pair.run(&first, 500);
        assert_eq!((ran, after.gpr[9]), (2, 0), "{word:08x}");
    }
}

/// What changes outside a burst, between two rows of the same accesses.
#[derive(Clone, Copy, Debug)]
enum Change {
    /// The page that an address maps to.
    Mapping,
    /// KSEG0 becomes uncached.
    Segment,
    /// A device writes to RDRAM.
    Device,
    /// The exact engine writes a line of the data cache back.
    WriteBack,
}

fn set(register: u32, value: u32) -> [u32; 2] {
    [
        i(15, 0, register, value >> 16),
        i(13, register, register, value),
    ]
}

/// Sets a COP0 register through r8.
fn control(register: u32, value: u32) -> [u32; 4] {
    let [high, low] = set(8, value);
    [high, low, 0x4088_0000 | register << 11, 0]
}

/// Maps the even page at 0x400000 to the cartridge, and the odd one to RDRAM.
fn map(physical: u32) -> Vec<u32> {
    let page = |physical: u32| (physical >> 12) << 6 | 0x1f;
    let mut words = [
        control(0, 0),
        control(5, 0),
        control(10, 0x0040_0000),
        control(2, page(0x1000_0000)),
        control(3, page(physical)),
    ]
    .concat();
    words.extend([0x4200_0002, 0, 0, 0]);
    words
}

#[test]
fn hits_follow_what_changes_outside_a_burst() {
    const FUNCTION: u32 = CODE + 0x1000;
    const MAPPED: u32 = 0x0040_1040;
    // Both lines again and again, and a sum of what is there.
    let function = [
        i(LW, 1, 9, 0),
        i(ADDIU, 9, 9, 3),
        i(SW, 1, 9, 0),
        ADD,
        i(LW, 2, 9, 0),
        ADD,
        0x03e0_0008,
        i(SW, 2, 5, 0),
    ];
    let calls = [
        i(ADDIU, 0, 16, 600),
        3 << 26 | (FUNCTION & 0x0fff_ffff) >> 2,
        i(ADDIU, 16, 16, 0xffff),
        i(5, 16, 0, 0xfffd),
        0,
    ];
    for change in [
        Change::Mapping,
        Change::Segment,
        Change::Device,
        Change::WriteBack,
    ] {
        let mut words = map(0x5000);
        words.extend(set(1, DATA + 0x20));
        words.extend(set(2, MAPPED));
        words.extend(calls);
        match change {
            Change::Mapping => words.extend(map(0x6000)),
            Change::Segment => words.extend(control(16, 0x7006_e462)),
            Change::Device => {
                for (at, value) in [
                    (0xa460_0000, physical(DATA)),
                    (0xa460_0004, 0x1000_0100),
                    (0xa460_000c, 0x7f),
                ] {
                    words.extend([set(8, at), set(9, value)].concat());
                    words.push(i(SW, 8, 9, 0));
                }
            }
            Change::WriteBack => {
                words.extend(set(8, 0x0040_0020));
                words.push(i(0x2f, 8, 1, 0));
            }
        }
        words.extend(calls);
        words.extend([i(4, 0, 0, 0xffff), 0]);
        let ends = [CpuCompilation::Off, CpuCompilation::Check].map(|mode| {
            let mut machine = console_with(Engine::Fast, vec![0x11; 4096]);
            write(&mut machine.ram, CODE, &words);
            write(&mut machine.ram, FUNCTION, &function);
            write(&mut machine.ram, 0x6040, &[1000]);
            machine.set_cpu_compilation(mode);
            for _ in 0..60 {
                machine.run(RunRequest {
                    instruction_budget: 401,
                    stop_at: None,
                    event_at: None,
                });
            }
            assert_eq!(machine.observe_cpu().register(16), Some(0), "{change:?}");
            let compiled = machine.cpu_compilation_stats().unwrap_or_default();
            assert!(mode == CpuCompilation::Off || compiled.instructions > 5000);
            machine.state_digest()
        });
        assert_eq!(ends[0], ends[1], "{change:?}");
    }
}
