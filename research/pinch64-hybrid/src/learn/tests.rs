// SPDX-License-Identifier: GPL-3.0-or-later

use super::{Learner, REACH};
use crate::native::Function;

const BASE: u32 = 0x8000_1000;
const NOP: u32 = 0;
const JR_RA: u32 = 0x03e0_0008;
const ERET: u32 = 0x4200_0018;
const JAL: u32 = 0x0c00_0000;

fn add(immediate: u32) -> u32 {
    0x2442_0000 | immediate
}

fn memory(code: &[u32]) -> Vec<u8> {
    let mut rdram = vec![0; BASE as usize & 0x1fff_ffff];
    rdram.extend(code.iter().flat_map(|word| word.to_be_bytes()));
    rdram.resize(0x4000, 0xff);
    rdram
}

fn pc(at: usize) -> u32 {
    BASE + 4 * at as u32
}

fn line(at: usize, words: &[u32]) -> String {
    let words: Vec<_> = words.iter().map(|word| format!("{word:08x}")).collect();
    format!("{:08x} {}\n", pc(at), words.join(","))
}

fn ran(learner: &mut Learner, field: u64, code: &[u32], at: usize, count: u64) {
    learner.sample(field, [((pc(at), code[at]), count)]);
}

#[test]
fn one_hot_word_brings_the_rest_of_its_function() {
    let code = [
        add(9), // the function before
        JR_RA,
        NOP,
        add(1),      // 3: starts here
        0x1040_0005, // BEQ v0, zero, 10
        NOP,
        JAL | 0x1234, // not followed
        add(2),
        JR_RA,
        add(3),
        0x1000_fff9, // 10: B 4
        add(4),
        ERET, // 12: reached by nothing
        add(5),
    ];
    let mut learner = Learner::default();
    for field in [7, 8] {
        ran(&mut learner, field, &code, 3, 10);
    }
    let lessons = learner.choose(&memory(&code), 3, 100);
    assert_eq!(lessons.len(), 1);
    assert_eq!(lessons[0].plan, line(3, &code[3..12]));
    assert_eq!((lessons[0].functions, lessons[0].words), (1, 9));
}

#[test]
fn choose_once_until_the_code_in_memory_changes() {
    let mut code = [add(1), add(2), JR_RA, NOP];
    let mut learner = Learner::default();
    let mut choose = |fields: &[u64], code: &[u32], at: usize| {
        for &field in fields {
            ran(&mut learner, field, code, at, 100);
        }
        learner.choose(&memory(code), 1, 100).pop().map(|l| l.plan)
    };
    // Work that ran in one field only may never run again.
    assert_eq!(choose(&[1, 1], &code, 0), None);
    assert_eq!(choose(&[2], &code, 0), Some(line(0, &code)));
    // Its words are interpreted again, for instance to reach a device. From
    // the second word on, the function is a part of what is known.
    assert_eq!(choose(&[3, 4], &code, 0), None);
    assert_eq!(choose(&[3, 4], &code, 1), None);
    code[1] = add(7);
    assert_eq!(choose(&[5, 6], &code, 0), Some(line(0, &code)));
}

#[test]
fn a_sample_of_code_that_is_gone_chooses_nothing() {
    let code = [add(1), JR_RA, NOP];
    let mut learner = Learner::default();
    for field in [1, 2] {
        ran(&mut learner, field, &code, 0, 10);
    }
    assert!(
        learner
            .choose(&memory(&[add(2), JR_RA, NOP]), 1, 100)
            .is_empty()
    );
}

#[test]
fn the_hottest_goes_first_and_the_rest_waits_for_room() {
    let code: Vec<_> = (0..4).flat_map(|n| [add(n), JR_RA, NOP]).collect();
    let mut learner = Learner::default();
    for (function, count) in [10, 40, 30, 20].into_iter().enumerate() {
        for field in [1, 2] {
            ran(&mut learner, field, &code, 3 * function, count);
        }
    }
    let of = |function: usize| line(3 * function, &code[3 * function..][..3]);
    let rdram = memory(&code);
    let plans =
        |lessons: Vec<super::Lesson>| lessons.into_iter().map(|l| l.plan).collect::<Vec<_>>();
    // The most executed function is long, so a word of it saves less.
    let long: Vec<_> = (0..4)
        .map(add)
        .chain([add(9); 20])
        .chain([JR_RA, NOP, add(5), JR_RA, NOP])
        .collect();
    let mut other = Learner::default();
    for field in [1, 2] {
        ran(&mut other, field, &long, 0, 40);
        ran(&mut other, field, &long, 26, 20);
    }
    let first = other.choose(&memory(&long), 1, 3);
    assert_eq!(first[0].plan, line(26, &long[26..]));

    // Six words a lesson hold two functions. The smallest limit still takes
    // one, or a long function would never go.
    assert_eq!(plans(learner.choose(&rdram, 1, 6)), [of(1) + &of(2)]);
    assert_eq!(plans(learner.choose(&rdram, 5, 1)), [of(3), of(0)]);
    assert!(learner.choose(&rdram, 5, 1).is_empty());
}

#[test]
fn at_mapped_addresses_only_what_ran_is_known() {
    let mut learner = Learner::default();
    let words = [
        (0x10_0000, add(1)),
        (0x10_0004, add(2)),
        (0x10_000c, add(3)),
    ];
    for field in [1, 2] {
        // KSEG1 uses live RDRAM, unlike the sampled TLB pages.
        let uncached = (0xa000_1000, add(1));
        learner.sample(
            field,
            words.into_iter().chain([uncached]).map(|pair| (pair, 5)),
        );
    }
    let lessons = learner.choose(&memory(&[add(1), JR_RA, NOP]), 1, 100);
    assert_eq!(lessons.len(), 1);
    let plan: std::collections::BTreeSet<_> = lessons[0].plan.lines().collect();
    assert_eq!(
        plan,
        [
            "00100000 24420001,24420002",
            "0010000c 24420003",
            "a0001000 24420001,03e00008,00000000"
        ]
        .into()
    );
}

#[test]
fn an_earlier_scene_gives_way() {
    let code = [add(1), JR_RA, NOP, add(2), JR_RA, NOP];
    let mut learner = Learner::default();
    let rdram = memory(&code);
    for field in [1, 2] {
        ran(&mut learner, field, &code, 0, 8);
    }
    // Every choice halves the counts, also one without room.
    for _ in 0..3 {
        assert!(learner.choose(&rdram, 0, 100).is_empty());
    }
    for field in [3, 4] {
        ran(&mut learner, field, &code, 3, 3);
    }
    assert_eq!(learner.choose(&rdram, 1, 3)[0].plan, line(3, &code[3..]));
}

#[test]
fn memory_without_a_return_gives_a_region_of_bounded_length() {
    // Zeros are no-ops, so the flow never ends. Words that ran all along it
    // must not join into one region either.
    let rdram = vec![0; 0x4_0000];
    let mut learner = Learner::default();
    for field in [1, 2] {
        let pairs = (0x8000_0000..0x8004_0000).step_by(0x1000);
        learner.sample(field, pairs.map(|pc: u32| ((pc, 0), 10)));
    }
    let lessons = learner.choose(&rdram, 100, 1);
    assert!(lessons.len() > 1);
    for lesson in lessons {
        assert!(4 * lesson.words <= 2 * REACH as usize, "{}", lesson.words);
    }
}

#[test]
fn the_compiler_takes_every_line_at_the_edges_of_memory() {
    const BNE_BACK: u32 = 0x1440_fffc;
    let size = 0x40_0000;
    let mut rdram = vec![0; size];
    let edges = [
        0x8000_0000,
        0x8000_0000 + size as u32 - 4,
        0,
        0x7fff_effc,
        0x7fff_fffc,
        0xa000_0000,
        0xc000_0000,
        0xffff_effc,
        0xffff_fffc,
    ];
    // Code, and a transfer whose slot and target lie across the edge.
    for word in [add(1), BNE_BACK] {
        rdram[..4].copy_from_slice(&word.to_be_bytes());
        rdram[size - 4..].copy_from_slice(&word.to_be_bytes());
        let mut learner = Learner::default();
        for field in [1, 2] {
            learner.sample(field, edges.map(|pc| ((pc, word), 10)));
        }
        let plan: String = learner
            .choose(&rdram, 100, 1)
            .into_iter()
            .map(|lesson| lesson.plan)
            .collect();
        for line in plan.lines() {
            let function = Function::from_line(line).unwrap();
            assert!(function.fetch().is_ok(), "{line}");
        }
        assert_eq!(plan.lines().count(), 7, "{plan}");
    }
}

#[test]
fn code_with_changing_data_is_given_up() {
    let mut learner = Learner::default();
    let mut chosen = 0;
    for n in 0..200 {
        // A branch leads past a word that is new each time.
        let code = [0x1000_0002, NOP, n, JR_RA, NOP];
        for field in [2 * n, 2 * n + 1] {
            ran(&mut learner, field.into(), &code, 0, 10);
        }
        chosen += learner.choose(&memory(&code), 1, 100).len();
    }
    assert_eq!(chosen, super::VERSIONS);
}

#[test]
fn restored_regions_keep_exact_words_and_the_version_limit() {
    let code = [add(1), JR_RA, NOP];
    let plan = line(0, &code);
    let mut learner = Learner::from_plan(&plan).unwrap();
    for field in [1, 2] {
        ran(&mut learner, field, &code, 1, 20);
    }
    assert!(learner.choose(&memory(&code), 1, 100).is_empty());
    let changed = line(0, &[add(2), JR_RA, NOP]);
    let lessons = [plan.clone(), changed.clone(), changed.clone()];
    assert_eq!(learner.additions(&lessons), Some(changed));
    let versions: String = (0..super::VERSIONS)
        .map(|n| line(0, &[add(n as u32)]))
        .collect();
    let mut full = Learner::from_plan(&versions).unwrap();
    assert_eq!(full.additions(&lessons), Some(String::new()));
    assert!(Learner::from_plan(&(versions + &plan)).is_none());

    let uncached = "a0001000 24420001,03e00008,00000000\n".to_owned();
    let mut restored = Learner::from_plan(&uncached).unwrap();
    assert_eq!(restored.additions(&[uncached]), Some(String::new()));

    for bad in [
        "",
        "80001000 00000000x\n",
        "a4000040 00000000\n",
        "fffffffc 00000000\n",
        "80001000 00000000",
        "80001000 bad\n",
    ] {
        assert!(Learner::from_plan(bad).is_none(), "{bad}");
    }
}
