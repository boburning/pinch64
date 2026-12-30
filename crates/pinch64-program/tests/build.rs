// SPDX-License-Identifier: GPL-3.0-or-later

//! Small authored images and expected boundaries. These expectations follow
//! the listings, independently of the observer and native compiler.

use pinch64_fixtures::{bne, lui, lw};
use pinch64_program::{
    BuildOptions, CodeMap, RetireRecord, Section, Sweep, build, digest, measure,
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, process::Command};

const ROM: usize = 0x1000;
const BASE: u32 = 0x8000_1000;
const RET: u32 = 0x03e0_0008;
const OPEN: u32 = 0x27bd_ffe8;
const CLOSE: u32 = 0x27bd_0018;
const SAVE: u32 = 0xafbf_0014;
const LOAD: u32 = 0x8fbf_0014;
const CALL: &str = "call";
const INFERRED: &str = "call_in_code";
const SWEPT: &str = "after_function";
const RAN: &str = "retired";

const fn at(n: usize) -> u32 {
    BASE + 4 * n as u32
}
const fn jal(target: u32) -> u32 {
    0x0c00_0000 | (target >> 2 & 0x03ff_ffff)
}
const fn add(n: u32) -> u32 {
    0x2482_0000 + n
}

// Main calls f. On the untaken path in f, JAL names g. No call names h.
const PROGRAM: [u32; 23] = [
    OPEN,
    SAVE,
    jal(at(10)),
    0x2404_0001,
    0x1040_0002,
    0,
    0x2442_0005,
    LOAD,
    RET,
    CLOSE,
    add(3),
    bne(4, 0, 3),
    0,
    jal(at(17)),
    0,
    RET,
    0,
    0x2402_0007,
    RET,
    0,
    0x2402_0009,
    RET,
    0x2442_0001,
];
const RAN_PROGRAM: [usize; 15] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 15, 16];
type Pair = (u32, u32);

fn image(parts: &[(usize, &[u32])]) -> Vec<u8> {
    let mut data = vec![
        0;
        parts
            .iter()
            .map(|(rom, words)| rom + words.len() * 4)
            .max()
            .unwrap()
            + 0x200
    ];
    data[..4].copy_from_slice(&0x8037_1240u32.to_be_bytes());
    for &(rom, words) in parts {
        for (chunk, word) in data[rom..].as_chunks_mut::<4>().0.iter_mut().zip(words) {
            chunk.copy_from_slice(&word.to_be_bytes());
        }
    }
    data
}

fn ran(words: &[u32], base: u32, indices: impl IntoIterator<Item = usize>) -> Vec<Pair> {
    indices
        .into_iter()
        .map(|i| (base + 4 * i as u32, words[i]))
        .collect()
}

fn record(data: &[u8], words: Vec<Pair>, mut targets: Vec<Pair>) -> Value {
    let words: BTreeSet<_> = words.into_iter().collect();
    targets.sort_unstable();
    json!({"format":"pinch64-retire-record","version":1,"cartridge_sha256":digest(data),
        "from_request":0,"requests":1,"retired":words.len(),"idle_skipped":0,
        "instructions":words.into_iter().map(|(pc,w)| (pc,w,1)).collect::<Vec<_>>(),
        "call_targets":targets})
}

fn parse(value: &Value) -> RetireRecord {
    RetireRecord::parse(&serde_json::to_vec(value).unwrap()).unwrap()
}

fn discover(data: &[u8], values: &[Value], sweep: Sweep) -> (CodeMap, Value) {
    let records: Vec<_> = values.iter().map(parse).collect();
    let (text, summary) = build(
        &records,
        data,
        BuildOptions {
            derived_image: false,
            sweep,
        },
    )
    .unwrap();
    assert_eq!(summary["settled"], true);
    assert_eq!(
        text.matches("provenance = \"observed\"").count() as u64,
        summary["functions"]["call"].as_u64().unwrap()
    );
    assert!(!text.contains("validated"));
    (CodeMap::parse(text.as_bytes()).unwrap(), summary)
}

fn spans(section: &Section) -> Vec<(usize, usize, &str)> {
    section
        .functions
        .iter()
        .map(|f| {
            let first = ((f.start - section.vram) / 4) as usize;
            (
                first,
                first + (f.size / 4) as usize,
                f.basis.as_deref().unwrap(),
            )
        })
        .collect()
}

fn single(
    words: &[u32],
    retired: impl IntoIterator<Item = usize>,
    targets: impl IntoIterator<Item = usize>,
) -> (CodeMap, Value) {
    let data = image(&[(ROM, words)]);
    discover(
        &data,
        &[record(
            &data,
            ran(words, BASE, retired),
            ran(words, BASE, targets),
        )],
        Sweep::On,
    )
}

#[test]
fn starts_from_retirement_recorded_calls_static_calls_and_sweep() {
    let data = image(&[(ROM, &PROGRAM)]);
    let mut taken = record(
        &data,
        ran(&PROGRAM, BASE, RAN_PROGRAM),
        ran(&PROGRAM, BASE, [10]),
    );
    taken["idle_skipped"] = json!(5);
    let (map, s) = discover(&data, std::slice::from_ref(&taken), Sweep::On);
    let section = &map.sections()[0];
    assert_eq!((section.rom, section.vram), (Some(ROM as u32), BASE));
    assert_eq!(
        spans(section),
        [
            (0, 10, RAN),
            (10, 17, CALL),
            (17, 20, INFERRED),
            (20, 23, SWEPT)
        ]
    );
    assert!(section.relocations.is_empty());
    assert_eq!(
        s["functions"],
        json!({"mapped":4,"call":1,"call_in_code":1,"retired":1,
        "after_function":1,"bytes":92,"smallest_bytes":12,"median_bytes":12})
    );
    assert_eq!(
        s["pairs"],
        json!({"retired":15,"anchored":15,"relocated":0})
    );
    assert_eq!(s["absent_from_image"], json!({"pairs":0,"retired":0}));
    assert_eq!(s["sections"], json!({"mapped":1,"relocated":0}));
    assert_eq!(s["call_targets"], json!({"recorded":1,"unplaced":0}));
    assert_eq!(s["retired"], 15);
    assert_eq!(s["idle_skipped"], 5);
    assert_eq!(s["records"], 1);
    assert_eq!(s["image"], "cartridge");
    assert_eq!(s["own_records"]["share"], "1/1");
    assert_eq!(s["own_records"]["share_exact"], "1/1");
    assert_eq!(s["own_records"]["inside_unplaced"], 0);
    let other = record(
        &data,
        ran(&PROGRAM, BASE, 0..23),
        ran(&PROGRAM, BASE, [10, 17, 20]),
    );
    for input in [taken, other] {
        let (_, result) = measure(&parse(&input), &map, &data, "95", 0, false).unwrap();
        assert_eq!(result["share"], "1/1");
        assert_eq!(result["functions"]["excluded"], 0);
    }
}

#[test]
fn multiple_records_turn_an_inferred_target_into_an_observed_one() {
    let data = image(&[(ROM, &PROGRAM)]);
    let first = record(&data, ran(&PROGRAM, BASE, 0..10), vec![]);
    let second = record(
        &data,
        ran(&PROGRAM, BASE, [10, 11, 12, 15, 16]),
        ran(&PROGRAM, BASE, [10]),
    );
    let (map, _) = discover(&data, std::slice::from_ref(&first), Sweep::On);
    assert_eq!(
        spans(&map.sections()[0])[..2],
        [(0, 10, RAN), (10, 17, INFERRED)]
    );
    let (map, s) = discover(&data, &[first, second], Sweep::On);
    assert_eq!(spans(&map.sections()[0])[1], (10, 17, CALL));
    assert_eq!(s["records"], 2);
    assert_eq!(s["retired"], 15);
}

#[test]
fn paired_relocations_preserve_the_target_and_distinguish_masked_credit() {
    let mut linked = [
        OPEN,
        lui(8, 0x8040),
        0x2508_1234,
        jal(0x8040_2000),
        SAVE,
        lui(1, 0x8041),
        lw(2, -8, 1),
        LOAD,
        0x2444_0002,
        add(3),
        0x2442_0004,
        0x2442_0005,
        0x2442_0006,
        0x2442_0007,
        RET,
        CLOSE,
    ];
    let mut stored = linked;
    stored[1..4].copy_from_slice(&[lui(8, 0), 0x2508_0000, jal(0)]);
    stored[5..7].copy_from_slice(&[lui(1, 0), lw(2, 0, 1)]);
    let data = image(&[(ROM, &stored)]);
    let input = |code: &[u32]| parse(&record(&data, ran(code, BASE, 0..16), ran(code, BASE, [0])));
    let (text, s) = build(&[input(&linked)], &data, BuildOptions::default()).unwrap();
    let map = CodeMap::parse(text.as_bytes()).unwrap();
    assert_eq!(spans(&map.sections()[0]), [(0, 16, CALL)]);
    let raw: toml::Table = toml::from_str(&text).unwrap();
    let relocs = raw["section"][0]["relocs"].as_array().unwrap();
    assert_eq!(relocs.len(), 5);
    for (reloc, (pc, kind, target)) in relocs.iter().zip([
        (1, "R_MIPS_HI16", 0x8040_1234i64),
        (2, "R_MIPS_LO16", 0x8040_1234),
        (3, "R_MIPS_26", 0x8040_2000),
        (5, "R_MIPS_HI16", 0x8040_fff8),
        (6, "R_MIPS_LO16", 0x8040_fff8),
    ]) {
        assert_eq!(reloc["type"].as_str(), Some(kind));
        assert_eq!(reloc["vram"].as_integer(), Some(at(pc).into()));
        assert_eq!(reloc["target_vram"].as_integer(), Some(target));
    }
    let (_, share) = measure(&input(&linked), &map, &data, "95", 0, false).unwrap();
    assert_eq!(
        s["pairs"],
        json!({"retired":16,"anchored":16,"relocated":5})
    );
    assert_eq!(s["sections"], json!({"mapped":1,"relocated":1}));
    let own = &s["own_records"];
    assert_eq!(own["inside_masked"], 5);
    assert_eq!(own["share"], "1/1");
    assert_eq!(own["share_exact"], "11/16");
    assert_eq!(own["share_exact"], share["share_exact"]);
    assert_eq!(own["share_exact_percent"], "68.7500");
    // A different register cannot be explained by relocation.
    linked[8] = 0x2448_0002;
    let (_, s) = build(&[input(&linked)], &data, BuildOptions::default()).unwrap();
    assert_eq!(s["own_records"]["outside"]["other_bytes"], 1);
    assert_eq!(s["absent_from_image"], json!({"pairs":1,"retired":1}));
}

#[test]
fn overlapping_sections_preserve_variants_and_exclude_only_ambiguous_interior_calls() {
    let base = 0x8010_0000;
    let mut second: Vec<_> = (0..8).map(|n| add(0x200 + n)).collect();
    second.extend([RET, 0, add(0x300), 0x2442_0301, RET, 0]);
    for (partial, same_registers, share, excluded) in [
        (true, true, "1/1", 0),
        (false, false, "1/1", 0),
        (false, true, "7/13", 1),
    ] {
        let mut first: Vec<_> = (0..12)
            .map(|n| {
                if same_registers {
                    add(0x100 + n)
                } else {
                    0x2444_0100 + n
                }
            })
            .collect();
        first.extend([RET, 0]);
        let data = image(&[(0x2000, &first), (0x3000, &second)]);
        let mut rows = ran(&first, base, 0..14);
        rows.extend(ran(&second, base, 0..if partial { 10 } else { 14 }));
        let mut targets = ran(&first, base, [0]);
        targets.extend(ran(
            &second,
            base,
            if partial { vec![0] } else { vec![0, 10] },
        ));
        let record = record(&data, rows, targets);
        let (map, s) = discover(&data, std::slice::from_ref(&record), Sweep::On);
        let [a, b] = map.sections() else { panic!() };
        assert_eq!((a.rom, b.rom), (Some(0x2000), Some(0x3000)));
        assert_eq!(spans(a), [(0, 14, CALL)]);
        assert_eq!(
            spans(b),
            [(0, 10, CALL), (10, 14, if partial { SWEPT } else { CALL })]
        );
        let (_, result) = measure(&parse(&record), &map, &data, "95", 0, false).unwrap();
        assert_eq!(result["share"], share);
        assert_eq!(result["functions"]["excluded"], excluded);
        assert_eq!(result["outside"], s["own_records"]["outside"]);
    }
}

#[test]
fn duplicate_return_thresholds_and_a_late_call_retract_an_earlier_sweep() {
    for (called, dead, reached, doubled) in [
        (20, 2, false, true),
        (20, 0, false, false),
        (20, 1, false, true),
        (19, 19, false, false),
        (40, 2, false, true),
        (41, 2, false, false),
        (20, 2, true, false),
    ] {
        let mut code = Vec::new();
        let mut starts = Vec::new();
        let mut retired = Vec::new();
        for n in 0..called {
            let at = code.len();
            starts.push(at);
            retired.extend(at..at + 3);
            code.extend([add(0x400 + n), RET, 0]);
            if n < dead {
                code.extend([RET, 0]);
                if reached {
                    retired.extend(at + 3..at + 5);
                }
            }
        }
        let after = code.len();
        code.extend([add(0x500), RET, 0, RET, 0, add(0x501), RET, 0]);
        let (map, _) = single(&code, retired, starts.iter().copied());
        let found = spans(&map.sections()[0]);
        let mut expected = Vec::new();
        for (n, start) in starts.into_iter().enumerate() {
            expected.push((start, start + 3, CALL));
            if n < dead as usize && !doubled {
                expected.push((start + 3, start + 5, if reached { RAN } else { SWEPT }));
            }
        }
        expected.push((after, after + 3, SWEPT));
        if !doubled {
            expected.push((after + 3, after + 5, SWEPT));
        }
        expected.push((after + 5, after + 8, SWEPT));
        assert_eq!(found, expected);
    }
    // Only a swept caller reveals a twentieth function beyond the padding.
    let mut code: Vec<_> = (0..19)
        .flat_map(|i| [add(0x400 + i), RET, 0, RET, 0])
        .collect();
    code.extend([OPEN, jal(at(120)), 0, RET, CLOSE]);
    code.extend([0; 20]);
    code.extend([add(0x500), RET, 0, RET, 0]);
    let (map, _) = single(&code, (0..95).filter(|i| i % 5 < 3), (0..95).step_by(5));
    let inferred: Vec<_> = spans(&map.sections()[0])
        .into_iter()
        .filter(|s| s.2 != CALL)
        .collect();
    assert_eq!(inferred, [(95, 100, SWEPT), (120, 123, INFERRED)]);
}

#[test]
fn a_jump_into_a_function_joins_only_an_adjacent_block() {
    let j = |i| jal(at(i)) ^ (1 << 26);
    let code = [
        OPEN,
        SAVE,
        0x2402_0001,
        0x2442_0002,
        0x2442_0003,
        0x2442_0004,
        LOAD,
        RET,
        CLOSE,
        0x2442_0007,
        j(3),
        0,
        0x2402_0009,
        RET,
        0,
        0x2442_0008,
        j(3),
        0,
        0x2402_0005,
        RET,
        0,
    ];
    let (map, _) = single(&code, 0..9, [0]);
    assert_eq!(
        spans(&map.sections()[0]),
        [(0, 12, CALL), (12, 15, SWEPT), (18, 21, SWEPT)]
    );
    for (target, joins) in [(0x1002_fff8, true), (j(0), false), (jal(at(3)), false)] {
        let mut changed = code.to_vec();
        changed[10] = target;
        if target >> 26 != 2 {
            changed.splice(11..12, [0, RET, 0]);
        }
        let (map, _) = single(&changed, 0..9, [0]);
        let found = spans(&map.sections()[0]);
        assert_eq!(found[0].1, if joins { 14 } else { 9 });
        assert_eq!(found.iter().any(|s| s.0 == 9), !joins);
    }
    // Before the first known function such a block breaks the chain.
    let mut code = vec![
        RET,
        0,
        add(1),
        RET,
        0,
        add(2),
        RET,
        0,
        add(7),
        j(17),
        0,
        add(3),
        RET,
        0,
    ];
    code.extend((0..8).map(|n| add(n + 0x700)));
    code.extend([RET, 0]);
    let (map, _) = single(&code, 14..24, [14]);
    assert_eq!(map.sections()[0].vram, at(11));
    assert_eq!(spans(&map.sections()[0]), [(0, 3, SWEPT), (3, 13, CALL)]);
}

#[test]
fn jump_table_recovers_unretired_cases_but_needs_three_addresses_of_code() {
    let code = [
        0x2c81_0003,
        0x1020_0006,
        0x0004_4080,
        lui(1, 0x8000),
        0x0028_0821,
        lw(8, 0x1100, 1),
        0x0100_0008,
        0,
        0x2402_0000,
        RET,
        0,
        0x2402_000a,
        RET,
        0,
        0x2402_000b,
        RET,
        0,
        0x2402_000c,
        RET,
        0,
    ];
    for rows in [2, 3] {
        let mut table = [at(11), at(14), at(17)][..rows].to_vec();
        table.push(u32::MAX);
        let data = image(&[(ROM, &code), (ROM + 0x100, &table)]);
        let input = record(
            &data,
            ran(&code, BASE, (0..8).chain(14..17)),
            ran(&code, BASE, [0]),
        );
        let (map, _) = discover(&data, &[input], Sweep::On);
        assert_eq!(
            spans(&map.sections()[0]),
            if rows == 3 {
                vec![(0, 20, CALL)]
            } else {
                vec![(0, 17, CALL), (17, 20, SWEPT)]
            }
        );
    }
    let mut code = PROGRAM[..10].to_vec();
    code.extend([0x2402_0001, 0x0100_0008, 0, 0x2402_0002, RET, 0]);
    code.extend([0; 24]);
    code.extend([0x4142_4344, 0x4546_4748, 0x494a_4b4c]);
    let data = image(&[(ROM, &code), (ROM + 0x400, &[at(40), at(41), at(42)])]);
    let input = record(&data, ran(&code, BASE, 0..13), ran(&code, BASE, [10]));
    let (map, _) = discover(&data, &[input], Sweep::On);
    assert_eq!(
        spans(&map.sections()[0]),
        [(0, 10, RAN), (10, 13, CALL), (13, 16, SWEPT)]
    );
}

#[test]
fn a_table_of_far_addresses_belongs_to_other_code() {
    // The code before the cases ends at 12. The first may lie 0x2000 bytes on.
    // From there the next table may reach as far again.
    for (case, end) in [(0x80c, 0x1015), (0x80d, 12)] {
        let mut code: Vec<_> = (10..20).map(add).chain([0x0100_0008, 0]).collect();
        code.resize(case, 0);
        code.extend([add(1), add(2), add(3), 0x0100_0008, 0]);
        let last = case + 5 + 0x800;
        code.resize(last, 0);
        code.extend([add(4), add(5), RET, 0]);
        let near = [case + 1, case, case + 2].map(at);
        let far = [last, last + 1, last].map(at);
        let data = image(&[(ROM, &code), (ROM + 0x5000, &near), (ROM + 0x5100, &far)]);
        let input = record(&data, ran(&code, BASE, 0..12), ran(&code, BASE, [0]));
        let (map, _) = discover(&data, &[input], Sweep::Off);
        assert_eq!(spans(&map.sections()[0]), [(0, end, CALL)], "{case:#x}");
    }
}

#[test]
fn nonreturning_call_and_retired_reserved_encodings_or_padding() {
    let code = [
        OPEN,
        SAVE,
        0x2404_0001,
        0x2484_0002,
        0x2484_0003,
        0x2484_0004,
        jal(at(14)),
        0x2484_0005,
        0x27bd_ffe0,
        0x2402_0006,
        RET,
        0x27bd_0020,
        0,
        0,
        0x1000_ffff,
        0,
    ];
    let (map, _) = single(&code, (0..8).chain(14..16), [0, 14]);
    assert_eq!(
        spans(&map.sections()[0]),
        [(0, 8, CALL), (8, 12, SWEPT), (14, 16, CALL)]
    );
    let mut code = PROGRAM[..10].to_vec();
    code.extend([
        0x2402_0001,
        0x0100_0008,
        0,
        0x4800_0000,
        0x2442_0002,
        RET,
        0,
    ]);
    let (map, s) = single(&code, 0..17, [10]);
    assert_eq!(spans(&map.sections()[0]), [(0, 10, RAN), (10, 17, CALL)]);
    assert_eq!(s["own_records"]["share"], "1/1");
    let mut code = vec![];
    for n in [0, 1] {
        code.extend((0..8).map(|i| add(0x700 + 8 * n + i)));
        code.extend([0; 20]);
        code.extend([RET, 0]);
    }
    let (map, s) = single(&code, 0..30, [0]);
    assert_eq!(spans(&map.sections()[0]), [(0, 30, CALL)]);
    assert_eq!(s["own_records"]["share"], "1/1");
}

#[test]
fn code_repeated_beside_many_scenes_keeps_its_place() {
    // Each scene ends in the block where the resident code begins, and that
    // code goes on into the next block.
    let start = 64 - 10;
    let at_start = BASE + 4 * start as u32;
    let mut resident = vec![0; 128];
    let mut words = ran(&PROGRAM, at_start, RAN_PROGRAM);
    words.extend((40..64).map(|i| (BASE + 4 * i as u32 + 256, add(100 + i as u32))));
    resident[start..start + PROGRAM.len()].copy_from_slice(&PROGRAM);
    for i in 40..64 {
        resident[64 + i] = add(100 + i as u32);
    }
    let versions: Vec<_> = (1..=12)
        .map(|scene| {
            let mut copy = resident.clone();
            for (i, word) in copy[..12].iter_mut().enumerate() {
                *word = add(0x1000 * scene + i as u32);
            }
            words.extend(ran(&copy, BASE, 0..12));
            copy
        })
        .collect();
    let mut parts = vec![(ROM, &resident[..])];
    parts.extend(
        (1..)
            .zip(&versions)
            .map(|(n, copy)| (ROM + n * 0x1000, &copy[..])),
    );
    let data = image(&parts);
    let (map, summary) = discover(&data, &[record(&data, words, vec![])], Sweep::Off);
    assert_eq!(summary["pairs"]["anchored"], summary["pairs"]["retired"]);
    // One section holds the whole resident code.
    let holds = |s: &&Section, pc: u32| {
        let mut functions = s.functions.iter();
        functions.any(|f| f.start <= pc && pc < f.start + f.size)
    };
    let entries: Vec<_> = map
        .sections()
        .iter()
        .filter(|s| holds(s, at_start))
        .collect();
    assert_eq!(entries.len(), 1, "{summary}");
    assert!(holds(&entries[0], BASE + 4 * 127));
}

#[test]
fn a_program_in_the_cartridge_and_in_memory_stays_in_one_section() {
    // The memory copy also holds a handler below the program, so the first
    // run reaches both. The rest of the program is out of that run's reach.
    let part = |from: u32, n: u32| {
        let mut words: Vec<_> = (0..n).map(|i| add(from + i)).collect();
        words.extend([RET, 0]);
        words
    };
    let (handler, first, rest) = (part(1, 10), part(100, 20), part(200, 40));
    let (low, far) = (BASE - 0x400, BASE + 0x2_0000);
    let mut words = ran(&handler, low, 0..handler.len());
    words.extend(ran(&first, BASE, 0..first.len()));
    words.extend(ran(&rest, far, 0..rest.len()));
    let copy = 0x4_0000;
    let data = image(&[
        (ROM, &first),
        (ROM + 0x2_0000, &rest),
        (copy - 0x400, &handler),
        (copy, &first),
        (copy + 0x2_0000, &rest),
    ]);
    let (map, summary) = discover(&data, &[record(&data, words, vec![])], Sweep::Off);
    assert_eq!(summary["pairs"]["anchored"], summary["pairs"]["retired"]);
    let sections: Vec<_> = map.sections().iter().map(|s| (s.vram, s.rom)).collect();
    assert_eq!(sections, [(low, Some(copy as u32 - 0x400))]);
}

#[test]
fn unplaced_words_and_weak_runs_cannot_invent_nearby_code() {
    let data = image(&[(ROM, &PROGRAM)]);
    let other: Vec<_> = PROGRAM
        .iter()
        .map(|&w| if matches!(w, 0 | RET) { w } else { w ^ 0x40 })
        .collect();
    let mut retired = ran(&PROGRAM, BASE, RAN_PROGRAM);
    let mut targets = ran(&PROGRAM, BASE, [10]);
    let more = ran(&other, 0x8020_0000, 0..23);
    assert!(
        build(
            &[parse(&record(&data, more.clone(), vec![]))],
            &data,
            BuildOptions::default()
        )
        .is_err()
    );
    targets.push(more[0]);
    retired.extend(more);
    let (map, s) = discover(&data, &[record(&data, retired, targets)], Sweep::On);
    assert_eq!(map.sections().len(), 1);
    assert_eq!(
        s["pairs"],
        json!({"retired":38,"anchored":15,"relocated":0})
    );
    assert_eq!(s["absent_from_image"], json!({"pairs":14,"retired":14}));
    assert_eq!(s["call_targets"], json!({"recorded":2,"unplaced":1}));
    assert_eq!(s["own_records"]["outside"]["uncovered"], 23);
    assert_eq!(s["own_records"]["share"], "15/38");

    let mut retired = ran(&PROGRAM, BASE, RAN_PROGRAM);
    retired.extend(ran(&PROGRAM[17..20], 0x8000_0180, 0..3));
    let (map, s) = discover(
        &data,
        &[record(&data, retired, ran(&PROGRAM, BASE, [10]))],
        Sweep::On,
    );
    assert_eq!(spans(&map.sections()[0]), [(0, 3, RAN)]);
    assert_eq!(map.sections()[0].rom, Some(ROM as u32 + 4 * 17));
    assert_eq!(s["weak_placements"], 1);
    assert_eq!(map.sections()[1].functions.len(), 4);
    assert_eq!(s["own_records"]["inside_unplaced"], 0);
}

#[test]
fn common_openings_attach_to_rare_code_but_a_frame_offset_is_not_a_relocation() {
    let mut code = vec![OPEN, SAVE];
    code.extend((0..8).map(|n| add(0x600 + n)));
    code.extend([LOAD, RET, CLOSE]);
    let data = image(&[
        (ROM, &code),
        (0x2000, &[OPEN, SAVE].repeat(12)),
        (0x3000, &[add(0), RET, 0].repeat(12)),
    ]);
    let mut retired = ran(&code, BASE, 0..13);
    retired.extend(ran(&[add(0x7777), RET, 0], 0x8020_0000, 0..3));
    let (map, s) = discover(
        &data,
        &[record(&data, retired, ran(&code, BASE, [0]))],
        Sweep::On,
    );
    assert_eq!(spans(&map.sections()[0]), [(0, 13, CALL)]);
    assert_eq!(s["pairs"]["anchored"], 13);
    let data = image(&[(ROM, &code)]);
    code[..2].copy_from_slice(&[0x27bd_ffd8, 0xafbf_0024]);
    code[10..].copy_from_slice(&[0x8fbf_0024, RET, 0x27bd_0028]);
    let (map, s) = discover(
        &data,
        &[record(
            &data,
            ran(&code, BASE, 0..13),
            ran(&code, BASE, [0]),
        )],
        Sweep::On,
    );
    assert!(map.sections()[0].relocations.is_empty());
    assert_eq!(s["call_targets"]["unplaced"], 1);
    assert_eq!(s["own_records"]["inside"], 9);
}

#[test]
fn a_single_delta_covers_distant_code() {
    let mut code = Vec::new();
    for n in 0..60 {
        code.extend((0..6).map(|i| add(0x1000 + 8 * n + i)));
        code.extend([RET, 0]);
    }
    let (map, _) = single(&code, (0..8).chain(472..480), [0, 472]);
    let [section] = map.sections() else { panic!() };
    assert_eq!(
        spans(section),
        (0..60)
            .map(|n| (
                8 * n,
                8 * n + 8,
                if n == 0 || n == 59 { CALL } else { SWEPT }
            ))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        section
            .functions
            .iter()
            .map(|f| &f.name)
            .collect::<BTreeSet<_>>()
            .len(),
        60
    );
}

fn leaves(called: usize, extra: &[Vec<u32>], base: u32) -> (Vec<u32>, usize, Vec<usize>) {
    let mut code = vec![OPEN, SAVE];
    let first = 6 + 2 * called;
    for n in 0..called {
        code.extend([jal(base + 4 * (first + 3 * n) as u32), 0]);
    }
    code.extend([LOAD, RET, CLOSE, 0]);
    code.extend([0x2402_0001, RET, 0].repeat(called));
    let mut places = Vec::new();
    for row in extra {
        places.push(code.len());
        code.extend(row);
    }
    (code, first, places)
}

#[test]
fn checked_sweep_requires_twenty_calls_one_quarter_coverage_and_a_frame_in_eight_words() {
    let fill = 0x2442_0001;
    let framed = vec![OPEN, RET, CLOSE];
    let checked = |called: usize, extra: &[Vec<u32>]| {
        let (words, first, places) = leaves(called, extra, BASE);
        let data = image(&[(ROM, &words)]);
        let half = first..first + 3 * (called / 2);
        let values = [record(
            &data,
            ran(&words, BASE, (0..first - 1).chain(half.clone())),
            ran(&words, BASE, half.step_by(3)),
        )];
        let (_, s) = discover(&data, &values, Sweep::On);
        assert_eq!(s["functions"]["after_function"], places.len());
        assert_eq!(s["functions"]["call"], called / 2);
        assert_eq!(s["functions"]["call_in_code"], called - called / 2);
        let (kept, s) = discover(&data, &values, Sweep::Checked);
        assert_eq!(s["own_records"]["share"], "1/1");
        spans(&kept.sections()[0])
            .iter()
            .filter(|s| s.2 == SWEPT)
            .map(|s| places.iter().position(|n| *n == s.0).unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        checked(
            20,
            &[
                vec![OPEN, 0, RET, CLOSE],
                vec![0x2402_0001, RET, 0],
                [vec![fill; 7], framed.clone()].concat(),
                [vec![fill; 8], framed.clone()].concat(),
                vec![CLOSE, RET, 0],
                vec![fill, RET, OPEN],
                vec![0x27a2_fff0, RET, 0],
            ]
        ),
        [0, 2]
    );
    assert!(checked(19, std::slice::from_ref(&framed)).is_empty());
    assert_eq!(
        checked(20, &vec![framed.clone(); 59]),
        (0..59).collect::<Vec<_>>()
    );
    assert!(checked(20, &vec![framed.clone(); 60]).is_empty());

    let far = 0x8010_0000;
    let (a, first, places) = leaves(20, std::slice::from_ref(&framed), BASE);
    let (b, second, _) = leaves(19, &[framed], far);
    let data = image(&[(ROM, &a), (0x3000, &b)]);
    let mut rows = ran(&a, BASE, 0..first - 1);
    rows.extend(ran(&b, far, 0..second - 1));
    let (map, _) = discover(&data, &[record(&data, rows, vec![])], Sweep::Checked);
    assert_eq!(spans(&map.sections()[0]).last().unwrap().0, places[0]);
    assert!(!spans(&map.sections()[1]).iter().any(|s| s.2 == SWEPT));
}

#[test]
fn derived_images_require_opt_in_and_records_keep_their_own_identity_and_totals() {
    let mut data = image(&[(ROM, &PROGRAM)]);
    let good = record(
        &data,
        ran(&PROGRAM, BASE, RAN_PROGRAM),
        ran(&PROGRAM, BASE, [10]),
    );
    let mut idle = good.clone();
    idle["version"] = json!(2);
    idle["idle"] = json!([]);
    let options = BuildOptions::default();
    assert_eq!(
        build(&[parse(&good)], &data, options).unwrap(),
        build(&[parse(&idle)], &data, options).unwrap()
    );
    // A zero-count place is invalid under the observer's v2 contract.
    idle["idle"] = json!([[at(4), 0]]);
    assert!(RetireRecord::parse(idle.to_string().as_bytes()).is_err());
    let mut other = good.clone();
    other["cartridge_sha256"] = json!("0".repeat(64));
    assert!(build(&[parse(&good), parse(&other)], &data, options).is_err());
    let empty = record(&data, vec![], vec![]);
    assert!(build(&[parse(&empty)], &data, options).is_err());
    data.extend([0; 4]);
    assert!(build(&[parse(&good)], &data, options).is_err());
    let derived = BuildOptions {
        derived_image: true,
        ..options
    };
    let (_, s) = build(&[parse(&good)], &data, derived).unwrap();
    assert_eq!(s["image"], "derived, unverified");
    assert_eq!(s["image_sha256"], digest(&data));
    data[..4].copy_from_slice(&[0x37, 0x80, 0x40, 0x12]);
    assert!(build(&[parse(&good)], &data, derived).is_err());
}

#[test]
fn writes_a_new_map_and_prints_counts_only() {
    let folder = tempfile::tempdir().unwrap();
    let data = image(&[(ROM, &PROGRAM)]);
    let record = record(
        &data,
        ran(&PROGRAM, BASE, RAN_PROGRAM),
        ran(&PROGRAM, BASE, [10]),
    );
    fs::write(folder.path().join("private-game.z64"), data).unwrap();
    fs::write(folder.path().join("private.json"), record.to_string()).unwrap();
    let run = |args: &[&str], out: &str, record: &str| {
        Command::new(env!("CARGO_BIN_EXE_pinch64-program"))
            .current_dir(folder.path())
            .arg("map-build")
            .args(args)
            .args(["--out", out, "private-game.z64", record])
            .output()
            .unwrap()
    };
    for (options, file, n) in [
        (vec![], "private.toml", 4),
        (vec!["--no-sweep"], "bare.toml", 3),
        (vec!["--check-sweep"], "checked.toml", 3),
    ] {
        let output = run(&options, file, "private.json");
        assert!(output.status.success() && output.stderr.is_empty());
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(!stdout.contains("private") && !stdout.contains("func_"));
        let summary: Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(summary["format"], "pinch64-map-build");
        assert_eq!(summary["version"], 2);
        assert_eq!(summary["functions"]["mapped"], n);
        assert_eq!(summary["own_records"]["share"], "1/1");
        assert_eq!(summary["swept"], file != "bare.toml");
        assert_eq!(summary["sweep_checked"], file == "checked.toml");
        let built = CodeMap::parse(&fs::read(folder.path().join(file)).unwrap()).unwrap();
        assert_eq!(built.sections()[0].functions.len(), n);
    }
    assert_eq!(
        fs::read(folder.path().join("bare.toml")).unwrap(),
        fs::read(folder.path().join("checked.toml")).unwrap()
    );
    for output in [
        run(
            &["--check-sweep", "--no-sweep"],
            "other.toml",
            "private.json",
        ),
        run(&[], "private.toml", "private.json"),
        run(&[], "other.toml", "private-absent.json"),
    ] {
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(
            !String::from_utf8(output.stderr)
                .unwrap()
                .contains("private")
        );
    }
    assert!(!folder.path().join("other.toml").exists());
}
