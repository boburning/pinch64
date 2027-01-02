use super::*;
use serde_json::json;

const SIZE: usize = 0x40000;
const LIVES: u32 = 0x1_0010;
const SCORE: u32 = 0x1_0100;
const LEVEL: u32 = 0x1_1000;
/// Its low half is negative, so its high half is one more.
const FAR: u32 = 0x2_9000;

/// A version of an authored game. `code` is where its functions start, and
/// `moved` says where a variable of the first version is in this one.
fn version(code: usize, moved: impl Fn(u32) -> u32) -> Vec<u8> {
    let mut words = vec![0_u32; SIZE / 4];
    let mut at = code / 4;
    for (number, variable) in [LIVES, SCORE, LEVEL, FAR].into_iter().enumerate() {
        let address = 0x8000_0000 | moved(variable);
        let high = (address.wrapping_add(0x8000)) >> 16;
        let number = number as u32;
        for word in [
            0x27bd_ffe0 - 8 * number,                  // addiu $sp, $sp, -32 - 8n
            0xafbf_0014,                               // sw $ra, 20($sp)
            0x3c02_0000 | high,                        // lui $v0
            0x2403_0001 + number,                      // addiu $v1, $zero, 1 + n
            0x0083_2021,                               // addu $a0, $a0, $v1
            0xac44_0000 | address & 0xffff,            // sw $a0, ($v0)
            0x0c00_0000 + (code as u32 >> 2) + number, // jal
            0x3085_00ff - number,                      // andi $a1, $a0, 255 - n
            0x00a3_3021 + number,                      // addu $a2 and others
            0x8fbf_0014,                               // lw $ra, 20($sp)
            JR_RA,
            0x27bd_0020 + 8 * number, // addiu $sp, $sp, 32 + 8n
            0,
        ] {
            words[at] = word;
            at += 1;
        }
    }
    words.iter().flat_map(|word| word.to_be_bytes()).collect()
}

const LUI_V0: u32 = 0x3c02_8001; // lui $v0, 0x8001
const NOP: u32 = 0;

/// Different words that don't depend on addresses, `andi $a1, $a0, N`.
fn distinct(first: u32, count: u32) -> impl Iterator<Item = u32> {
    (first..first + count).map(|number| 0x3085_0000 | number)
}

/// A function whose middle differs, from address zero of each version.
fn around(before: &[u32], after: &[u32]) -> Versions {
    let [before, after] = [before, after].map(|middle| {
        distinct(1, 12)
            .chain(middle.iter().copied())
            .chain(distinct(101, 12))
            .chain([JR_RA, NOP])
            .chain([NOP; 0x4000])
            .flat_map(u32::to_be_bytes)
            .collect::<Vec<u8>>()
    });
    Versions::compare(&before, &after).unwrap()
}

/// `lui $at, 0x8001`, then `sw $zero, LOW($at)`.
fn clear(variables: &[u32]) -> Vec<u32> {
    let clear = |variable: &u32| [0x3c01_8001, 0xac20_0000 | variable & 0xffff];
    variables.iter().flat_map(clear).collect()
}

/// A table with different words, `at` bytes into memory.
fn put_table(memory: &mut [u8], at: u32) {
    for (number, word) in memory[at as usize..][..0x80].chunks_mut(4).enumerate() {
        word.copy_from_slice(&(0x0123_4567 * (number as u32 + 1)).to_be_bytes());
    }
}

/// Code moves by 0x40, variables by 0x30, and the last one by 0x100.
fn moved(variable: u32) -> u32 {
    variable + if variable == FAR { 0x100 } else { 0x30 }
}

fn versions() -> Versions {
    Versions::compare(&version(0x1000, |at| at), &version(0x1040, moved)).unwrap()
}

#[test]
fn an_address_is_carried_by_what_the_games_own_code_shows() {
    let versions = versions();
    assert_eq!(versions.variables(), 4);
    assert_eq!(versions.carry(0x1004), Ok((0x1044, Evidence::Code)));
    for variable in [LIVES, SCORE, LEVEL] {
        assert_eq!(
            versions.carry(variable),
            Ok((variable + 0x30, Evidence::Reference))
        );
    }
    assert_eq!(versions.carry(FAR), Ok((FAR + 0x100, Evidence::Reference)));
    assert_eq!(
        versions.carry(LIVES + 3),
        Ok((LIVES + 0x33, Evidence::Neighbors))
    );
}

#[test]
fn an_address_without_evidence_is_left_out() {
    let versions = versions();
    for (address, reason) in [
        (LEVEL + 4, LeftOut::NeighborsDisagree),
        (LIVES - 4, LeftOut::Edge),
        (FAR + 4, LeftOut::Edge),
        (SIZE as u32, LeftOut::OutsideMemory),
    ] {
        assert_eq!(versions.carry(address), Err(reason), "{address:#x}");
    }
    // All variables move alike, but nothing is known between the last two.
    let other = version(0x1000, |at| at + 0x30);
    let versions = Versions::compare(&version(0x1000, |at| at), &other).unwrap();
    assert_eq!(versions.carry(LEVEL + 4), Err(LeftOut::NeighborsFar));
    // A variable that leaves the memory of the second version.
    let other = version(0x1000, |at| at + SIZE as u32);
    let versions = Versions::compare(&version(0x1000, |at| at), &other).unwrap();
    assert_eq!(versions.carry(LIVES), Err(LeftOut::OutsideMemory));
}

#[test]
fn equal_contents_count_only_where_a_known_variable_moved_alike() {
    for (to, expected) in [
        (SCORE + 0x130, Ok((SCORE + 0x134, Evidence::Contents))),
        (SCORE + 0x150, Err(LeftOut::ContentsDisagree)),
    ] {
        let mut first = version(0x1000, |at| at);
        put_table(&mut first, SCORE + 0x100);
        let mut second = version(0x1040, moved);
        put_table(&mut second, to);
        let versions = Versions::compare(&first, &second).unwrap();
        assert_eq!(versions.carry(SCORE + 0x104), expected);
    }
}

#[test]
fn code_that_repeats_itself_is_not_matched_to_its_neighbor() {
    // The second version clears or calls one more, first in the row.
    let row = [0x1_0010, 0x1_0020, 0x1_0030];
    let versions = around(
        &clear(&row),
        &clear(&[0x1_0100, 0x1_0010, 0x1_0020, 0x1_0030]),
    );
    assert_eq!(versions.variables(), 0);
    for variable in row {
        assert!(versions.carry(variable).is_err(), "{variable:#x}");
    }
    let calls = [0x0c00_1000, NOP, 0x0c00_1100, NOP, 0x0c00_1200, NOP];
    let mut more = vec![0x0c00_1300, NOP];
    more.extend(calls);
    let versions = around(&calls, &more);
    for call in [0x30, 0x38, 0x40] {
        assert!(versions.carry(call).is_err(), "{call:#x}");
    }
    // What is on both sides of the row still aligns.
    assert_eq!(versions.carry(0x2c), Ok((0x2c, Evidence::Code)));
    assert_eq!(versions.carry(0x48), Ok((0x50, Evidence::Code)));
}

#[test]
fn a_row_with_one_more_or_less_is_left_out_whatever_its_length() {
    for length in 2..40 {
        let row: Vec<u32> = (1..=length)
            .map(|number| 0x1_0000 + 0x10 * number)
            .collect();
        let more = [&[0x1_1000][..], &row].concat();
        for (from, to) in [(&row, &more), (&more, &row)] {
            let versions = around(&clear(from), &clear(to));
            for &variable in from {
                assert!(versions.carry(variable).is_err(), "{length} {variable:#x}");
            }
        }
        // The same row in both is no riddle.
        let versions = around(&clear(&row), &clear(&row));
        assert_eq!(versions.variables(), row.len());
    }
}

#[test]
fn a_row_is_left_out_with_evidence_on_one_side_only() {
    // Functions start at whole lines, so padding takes up the difference and
    // the row is next to different words on that side.
    let memory = |mut words: Vec<u32>| {
        words.resize(0x8000, NOP);
        let bytes = words.iter().flat_map(|word| word.to_be_bytes());
        bytes.collect::<Vec<u8>>()
    };
    let other: Vec<u32> = distinct(101, 20).chain([JR_RA, NOP]).collect();
    let row_at_end = |variables: &[u32]| {
        let mut words: Vec<u32> = distinct(1, 12).chain(clear(variables)).collect();
        words.extend([0x8fbf_0014, JR_RA, 0x27bd_0020]);
        words.resize(words.len().next_multiple_of(4), NOP);
        words.extend(&other);
        memory(words)
    };
    let row_at_start = |variables: &[u32]| {
        let mut words = other.clone();
        words.resize(40 - 2 * variables.len(), NOP);
        words.extend(clear(variables).into_iter().chain(distinct(1, 12)));
        words.extend([JR_RA, NOP]);
        memory(words)
    };
    let row = [0x1_0010, 0x1_0020, 0x1_0030];
    for more in [
        [0x1_0100, 0x1_0010, 0x1_0020, 0x1_0030],
        [0x1_0010, 0x1_0020, 0x1_0030, 0x1_0100],
    ] {
        for (from, to) in [(&row[..], &more[..]), (&more, &row)] {
            for memory in [&row_at_end as &dyn Fn(&[u32]) -> Vec<u8>, &row_at_start] {
                let versions = Versions::compare(&memory(from), &memory(to)).unwrap();
                for &variable in &row {
                    let carried = versions.carry(variable);
                    assert!(
                        carried.is_err() || carried == Ok((variable, Evidence::Reference)),
                        "{variable:#x} to {carried:x?}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_constant_is_not_a_variable() {
    let color = [0x3c01_8001, 0x3421_0010];
    let versions = around(&color, &color);
    assert_eq!(versions.variables(), 0);
    let (_, report) = carry_cheats(&versions, "81000036 0044").unwrap();
    assert_eq!(
        report["cheats"][0]["reason"],
        "a value that looks like an address"
    );
}

#[test]
fn contents_need_one_known_variable_on_either_side() {
    for table in [LIVES - 0x200, FAR + 0x200] {
        let mut first = version(0x1000, |at| at);
        let mut second = version(0x1040, |at| at + 0x30);
        put_table(&mut first, table);
        put_table(&mut second, table + 0x30);
        let versions = Versions::compare(&first, &second).unwrap();
        assert_eq!(
            versions.carry(table + 8),
            Ok((table + 0x38, Evidence::Contents))
        );
    }
}

#[test]
fn a_function_that_is_there_twice_is_not_matched() {
    let function: Vec<u32> = distinct(1, 20).chain([JR_RA, NOP]).collect();
    let bytes = |words: &[u32]| {
        words
            .iter()
            .flat_map(|word| word.to_be_bytes())
            .collect::<Vec<_>>()
    };
    let twice = [&function[..], &function[..]].concat();
    for (from, to) in [(&function, &twice), (&twice, &function)] {
        let versions = Versions::compare(&bytes(from), &bytes(to)).unwrap();
        assert_eq!(versions.aligned_words(), 0);
    }
}

#[test]
fn words_with_little_variety_are_not_matched() {
    let pattern: Vec<u32> = [7, 7, 7, 9].repeat(3);
    let versions = Versions::compare(
        &pattern
            .iter()
            .flat_map(|word| word.to_be_bytes())
            .collect::<Vec<_>>(),
        &pattern
            .iter()
            .flat_map(|word| word.to_be_bytes())
            .collect::<Vec<_>>(),
    );
    assert_eq!(versions.unwrap().aligned_words(), 0);
}

#[test]
fn a_match_goes_on_until_the_words_differ() {
    // Too few words for a window of their own, on both sides of a change.
    let before: Vec<u32> = distinct(13, 4)
        .chain([0x3000_0001])
        .chain(distinct(23, 4))
        .collect();
    let after: Vec<u32> = distinct(13, 4)
        .chain([0x3000_0002, 0x3000_0003])
        .chain(distinct(23, 4))
        .collect();
    let versions = around(&before, &after);
    assert_eq!(versions.carry(4 * 15), Ok((4 * 15, Evidence::Code)));
    assert_eq!(versions.carry(4 * 16), Err(LeftOut::Edge));
    assert_eq!(versions.carry(4 * 17), Ok((4 * 18, Evidence::Code)));
}

#[test]
fn a_pair_ends_where_its_register_may_hold_something_else() {
    let load = 0x8c48_0010; // lw $t0, 0x10($v0)
    let found = |words: &[u32]| {
        let mut found = Vec::new();
        address_pairs(words, |(high, low), address| {
            found.push((high, low, address))
        });
        found
    };
    let pair = |low| vec![(0, low, 0x1_0010)];
    assert_eq!(found(&[LUI_V0, load]), pair(1));
    assert_eq!(found(&[LUI_V0, 0x8c48_fff0]), [(0, 1, 0xfff0)]);
    assert_eq!(found(&[LUI_V0, NOP, NOP, load]), pair(3));
    // The delay slot of a call, a return or a jump still has it.
    for away in [
        0x0c00_1000,
        0x0100_f809,
        0x0411_0010,
        JR_RA,
        0x0800_1000,
        0x1000_0010,
    ] {
        assert_eq!(found(&[LUI_V0, away, load, load]), pair(2), "{away:#x}");
        assert_eq!(found(&[away, LUI_V0, load]), [], "{away:#x}");
    }
    // A conditional branch goes on, and a saved register outlives a call.
    assert_eq!(found(&[LUI_V0, 0x1480_0010, NOP, load]), pair(3));
    assert_eq!(
        found(&[0x3c10_8001, 0x0c00_1000, NOP, 0x8e08_0010]),
        pair(3)
    );
    assert_eq!(found(&[0x3c10_8001, JR_RA, NOP, 0x8e08_0010]), []);
    for write in [
        0x0083_1021, // addu $v0, $a0, $v1
        0x2402_0001, // addiu $v0, $zero, 1
        0x8c82_0000, // lw $v0, ($a0)
        0x4402_3000, // mfc1 $v0, $f6
        0x4002_6000, // mfc0 $v0, $12
        0xc082_0000, // ll $v0, ($a0)
        0xe082_0000, // sc $v0, ($a0)
    ] {
        assert_eq!(found(&[LUI_V0, write, load]), [], "{write:#x}");
    }
    // A likely branch that is not taken skips its delay slot.
    for likely in [0x5080_0010, 0x0482_0010, 0x4502_0010] {
        assert_eq!(found(&[likely, LUI_V0, load]), [], "{likely:#x}");
    }
    // An ORI is not signed, and 0x8081 is past main memory.
    assert_eq!(found(&[LUI_V0, 0x3442_fff0]), [(0, 1, 0x1_fff0)]);
    assert_eq!(found(&[0x3c02_8081, load]), []);
    let far = |gap| [&[LUI_V0][..], &vec![NOP; gap], &[load]].concat();
    assert_eq!(found(&far(PAIR_REACH - 2)), pair(PAIR_REACH - 1));
    assert_eq!(found(&far(PAIR_REACH - 1)), []);
}

#[test]
fn only_fields_that_hold_addresses_may_differ() {
    for (one, other, alike) in [
        (0x0c00_1000, 0x0c00_2000, true),  // jal
        (0x3c02_8001, 0x3c02_8002, true),  // lui
        (0x8c48_0010, 0x8c48_0020, true),  // lw ($v0)
        (0x8c48_0010, 0x8c49_0010, false), // another target
        (0x8fa8_0010, 0x8fa8_0020, false), // lw ($sp)
        (0x2402_0001, 0x2402_0002, false), // addiu from $zero
        (0x3042_0001, 0x3042_0002, false), // andi
    ] {
        assert_eq!(linked_alike(one) == linked_alike(other), alike, "{one:#x}");
    }
}

#[test]
fn a_table_behind_the_last_return_is_not_code() {
    let mut first = version(0x1000, |at| at);
    let mut second = version(0x1000, moved);
    // Right behind the code, and elsewhere than a known variable says.
    put_table(&mut first, 0x1100);
    put_table(&mut second, 0x1140);
    let versions = Versions::compare(&first, &second).unwrap();
    assert_eq!(versions.carry(0x1008), Ok((0x1008, Evidence::Code)));
    assert_eq!(versions.carry(0x1120), Err(LeftOut::ContentsDisagree));
}

#[test]
fn neighbors_do_not_carry_onto_something_else() {
    // Only the start of the table is where the variables say.
    let mut first = version(0x1000, |at| at);
    let mut second = version(0x1040, moved);
    put_table(&mut first, SCORE + 0x200);
    put_table(&mut second, SCORE + 0x300);
    let versions = Versions::compare(&first, &second).unwrap();
    assert_eq!(
        versions.carry(SCORE + 0x2d4),
        Err(LeftOut::ContentsDisagree)
    );
    assert_eq!(
        versions.carry(SCORE + 0x1d4),
        Ok((SCORE + 0x204, Evidence::Neighbors))
    );
}

#[test]
fn neighbors_reach_sixteen_kibibytes() {
    for (last, expected) in [
        (0x1_4010, Ok((0x1_0044, Evidence::Neighbors))),
        (0x1_4014, Err(LeftOut::NeighborsFar)),
    ] {
        let versions = around(&clear(&[0x1_0010, last]), &clear(&[0x1_0040, last + 0x30]));
        assert_eq!(versions.variables(), 2);
        assert_eq!(versions.carry(0x1_0014), expected);
    }
}

#[test]
fn code_that_disagrees_on_a_variable_says_nothing() {
    // The first two functions use one variable, which became two.
    let first = version(0x1000, |at| if at == SCORE { LIVES } else { at });
    let versions = Versions::compare(&first, &version(0x1040, moved)).unwrap();
    assert_eq!(versions.variables(), 2);
    assert_eq!(versions.carry(LIVES), Err(LeftOut::Edge));
}

#[test]
fn a_memory_file_is_whole_words_up_to_eight_mebibytes() {
    for bytes in [0, 6, MAX_MEMORY + 4] {
        assert!(Versions::compare(&vec![0; bytes], &[0; 4]).is_err());
        assert!(Versions::compare(&[0; 4], &vec![0; bytes]).is_err());
    }
    let empty = Versions::compare(&[0; 4], &[0; 8]).unwrap();
    assert_eq!((empty.aligned_words(), empty.variables()), (0, 0));
}

#[test]
fn a_cheat_file_keeps_its_form_and_loses_cheats_that_are_not_certain() {
    let text = "\u{feff}Cartridge NTSE 00\n\
                80010010 0063 # always on\n\
                [Lives #1] # a name\n\
                d0010100 0001\n\
                81010010 0063\n\
                [Row]\n\
                50000410 0001\n\
                80010010 0005\n\
                [Edge]\n\
                80010010 0063\n\
                80000200 0001\n\
                [Torn]\n\
                [Typo]\n\
                8001001 0063\n";
    let (out, report) = carry_cheats(&versions(), text).unwrap();
    assert_eq!(
        out,
        "80010040 0063\n\
         [Lives #1]\n\
         D0010130 0001\n\
         81010040 0063\n\
         [Row]\n\
         50000410 0001\n\
         80010040 0005\n"
    );
    assert_eq!(report["cartridge_lines_left_out"], 1);
    assert_eq!(report["cheats_carried"], 3);
    assert_eq!(report["cheats_left_out"], 2);
    assert_eq!(report["addresses_carried"], json!({"reference": 4}));
    assert_eq!(
        report["cheats"][3],
        json!({"name":"Edge","carried":false,"code":2,"reason":"no known variable on one side"})
    );
    assert_eq!(report["cheats"][4]["name"], "Typo");
}

#[test]
fn every_code_type_of_the_player_is_carried() {
    let versions = versions();
    for kind in [
        "80", "81", "88", "89", "A0", "A1", "A8", "A9", "D0", "D1", "D2", "D3", "F0", "F1",
    ] {
        let (out, _) = carry_cheats(&versions, &format!("{kind}010010 0001")).unwrap();
        assert_eq!(out, format!("{kind}010040 0001\n"));
    }
}

#[test]
fn a_retroarch_file_is_numbered_again() {
    let text = "cheats = 4\n\
                \n\
                cheat0_desc = \"Edge\"\n\
                cheat0_code = \"80000200 0001\"\n\
                cheat1_desc = \"Lives\"\n\
                cheat1_code = \"D0010100+0001+80010010+0063\"\n\
                cheat1_enable = true\n\
                cheat1_enable = false\n\
                cheat2_desc = \"Own kind\"\n\
                cheat2_handler = \"1\"\n\
                cheat2_code = \"80010010 0063\"\n\
                cheat3_desc = \"Heading\"\n\
                cheat3_code = \"\"\n\
                cheat4_desc = \"Past the count\"\n\
                cheat4_code = \"80010010 0063\"\n";
    let (out, report) = carry_cheats(&versions(), text).unwrap();
    assert_eq!(
        out,
        "cheats = 1\n\
         \n\
         cheat0_desc = \"Lives\"\n\
         cheat0_code = \"D0010130 0001+80010040 0063\"\n\
         cheat0_enable = \"true\"\n"
    );
    assert_eq!(report["cheats_left_out"], 2);
    // Without a word on it, a cheat starts turned off. An odd word stays.
    for (enable, expected) in [
        ("", "false"),
        ("cheat0_enable = \"true # no\"", "true # no"),
    ] {
        let text = format!("cheats = 1\ncheat0_code = \"80010010 0001\"\n{enable}");
        let (out, _) = carry_cheats(&versions(), &text).unwrap();
        assert!(out.ends_with(&format!("\ncheat0_enable = \"{expected}\"\n")));
    }
    let (_, report) = carry_cheats(&versions(), "cheats = 1\ncheat0_code = \"?\"").unwrap();
    assert_eq!(report["cheats_left_out"], 1);
}

#[test]
fn codes_that_would_mean_something_else_are_left_out() {
    let odd = version(0x1040, |at| at + 0x31);
    let odd = Versions::compare(&version(0x1000, |at| at), &odd).unwrap();
    let apart = version(0x1040, |at| at + if at == SCORE { 0x40 } else { 0x30 });
    let apart = Versions::compare(&version(0x1000, |at| at), &apart).unwrap();
    // A byte variable and the next one, which are not next to each other there.
    let split = around(&clear(&[0x1_0010, 0x1_0011]), &clear(&[0x1_0040, 0x1_0051]));
    let plain = versions();
    for (versions, codes, reason) in [
        (&odd, "81010010 0001", "odd address"),
        (&apart, "500002F0 0000\n80010010 0001", "moved apart"),
        (
            &plain,
            "50000308 0000\n80010FF8 0001",
            "different distances",
        ),
        (&plain, "50000210 0000", "without a store"),
        (&plain, "DE000400 0000", "code type"),
        (
            &plain,
            "50000210 0000\nD0010010 0001\n80010010 0001",
            "without a store",
        ),
        (&plain, "50000210 0000\nF0010010 0001", "without a store"),
        (&plain, "81010011 0001", "odd address"),
        (&plain, "80010010 0100", "larger value"),
        (&split, "81010010 0101", "moved apart"),
        // Pointers, in whatever way they are stored or compared.
        (
            &plain,
            "81010010 8001\n81010012 0100",
            "looks like an address",
        ),
        (
            &plain,
            "A1010010 8001\nF1010012 0100",
            "looks like an address",
        ),
        (
            &plain,
            "81010012 0100\n89010010 A001",
            "looks like an address",
        ),
        (
            &plain,
            "D1010010 8001\nD3010012 0100",
            "looks like an address",
        ),
        (
            &plain,
            "80010010 0080\n80010011 0001\n81010012 0100",
            "looks like an address",
        ),
        (
            &plain,
            "50000202 80FF\n81010010 8001",
            "looks like an address",
        ),
        // A jump, both halves of an address, and a jump's low half.
        (
            &plain,
            "81001018 0C00\n8100101A 0400",
            "looks like an address",
        ),
        (&plain, "F100101A 0400", "looks like an address"),
        (
            &plain,
            "81001008 3C02\n8100100A 8080",
            "looks like an address",
        ),
        (&plain, "8100100A 8002", "looks like an address"),
        (&plain, "81001016 1234", "looks like an address"),
    ] {
        let (out, report) = carry_cheats(versions, codes).unwrap();
        assert_eq!(out, "", "{codes}");
        let given = report["cheats"][0]["reason"].as_str().unwrap();
        assert!(given.contains(reason), "{codes}: {given}");
    }
    // The same halves alone or as data, a halfword apart, and instructions
    // without an address are carried.
    for codes in [
        "81010010 8001",
        "81010010 0C00\n81010012 0400",
        "81010012 8001\n81010014 0100",
        "D1010010 8001\n81010012 0100",
        "81001014 2400",
        "81001014 2402\n81001016 0063",
        "81001018 0000\n8100101A 0000",
        "8100100C 2403\n8100100E 0063",
    ] {
        let (_, report) = carry_cheats(&plain, codes).unwrap();
        assert_eq!(report["cheats_carried"], 1, "{codes}");
    }
    for refused in ["", "# none\n", "[]\n80010010 0001", "cheats = 0"] {
        assert!(carry_cheats(&plain, refused).is_err(), "{refused}");
    }
}
