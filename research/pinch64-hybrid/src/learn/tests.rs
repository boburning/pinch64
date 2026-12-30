// SPDX-License-Identifier: GPL-3.0-or-later

use super::Learner;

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
        // KSEG1 stays interpreted. RDRAM holds the word there too.
        let uncached = (0xa000_1000, add(1));
        learner.sample(
            field,
            words.into_iter().chain([uncached]).map(|pair| (pair, 5)),
        );
    }
    let lessons = learner.choose(&memory(&[add(1)]), 1, 100);
    assert_eq!(lessons.len(), 1);
    let plan: std::collections::BTreeSet<_> = lessons[0].plan.lines().collect();
    assert_eq!(
        plan,
        ["00100000 24420001,24420002", "0010000c 24420003"].into()
    );
}
