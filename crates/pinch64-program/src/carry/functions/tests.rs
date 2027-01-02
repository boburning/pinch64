use super::*;

const WORDS: usize = 0x4000;
const NOP: u32 = 0;

/// A word of an authored function.
#[derive(Clone, Copy)]
enum Op {
    Word(u32),
    Call(&'static str),
}
use Op::{Call, Word};

/// Where a version has each function, in words, and what is in it.
type Layout = Vec<(&'static str, usize, Vec<Op>)>;
type Functions = Vec<(&'static str, Vec<Op>)>;

/// Words that no other `number` has, `andi $a1, $a0, N`.
fn distinct(number: u32, count: u32) -> Vec<Op> {
    (0..count)
        .map(|word| Word(0x3085_0000 | (64 * number + word)))
        .collect()
}

fn returning(mut body: Vec<Op>) -> Vec<Op> {
    body.extend([Word(JR_RA), Word(NOP)]);
    body
}

/// A function of its own that calls others.
fn caller(number: u32, calls: &[&'static str]) -> Vec<Op> {
    let mut body = distinct(number, 16);
    for (at, &call) in calls.iter().enumerate() {
        body.extend([Call(call), Word(NOP)]);
        body.extend(distinct(number, 64).drain(16 + 2 * at..18 + 2 * at));
    }
    body.extend(distinct(number, 64).drain(48..60));
    returning(body)
}

/// Functions one after another, each `gap` words after the last.
fn layout(first: usize, gap: usize, functions: &[(&'static str, Vec<Op>)]) -> Layout {
    let mut at = first;
    let place = |(name, body): &(&'static str, Vec<Op>)| {
        let start = at;
        at += body.len() + gap;
        (*name, start, body.clone())
    };
    functions.iter().map(place).collect()
}

fn memory(layout: &Layout) -> Vec<u8> {
    let mut words = vec![0; WORDS];
    for (_, start, body) in layout {
        for (at, op) in (*start..).zip(body) {
            words[at] = match *op {
                Word(word) => word,
                Call(name) => {
                    let called = layout.iter().find(|function| function.0 == name);
                    JAL << 26 | called.unwrap().1 as u32
                }
            };
        }
    }
    words.iter().flat_map(|word| word.to_be_bytes()).collect()
}

fn map(rows: impl IntoIterator<Item = (String, u32, u32)>) -> CodeMap {
    let rows: String = rows
        .into_iter()
        .map(|(name, start, size)| {
            format!("[[section]]\nname='s'\nvram={start}\nsize={size}\nfunctions=[{{name={name:?},vram={start},size={size}}}]\n")
        })
        .collect();
    CodeMap::parse(rows.as_bytes()).unwrap()
}

fn listed(layout: &Layout) -> CodeMap {
    map(layout.iter().map(|(name, start, body)| {
        let size = 4 * body.len() as u32;
        ((*name).to_owned(), address(*start), size)
    }))
}

/// Name, start and size of each function in a carried map.
fn rows(text: &str) -> Vec<(String, u32, u32)> {
    let map = CodeMap::parse(text.as_bytes()).unwrap();
    let functions = map.sections().iter().flat_map(|section| &section.functions);
    functions
        .map(|function| (function.name.clone(), function.start, function.size))
        .collect()
}

fn carry(from: &Layout, to: &Layout) -> (Vec<(String, u32, u32)>, Value) {
    let versions = Versions::compare(&memory(from), &memory(to)).unwrap();
    let (text, report) = carry_functions(&versions, &listed(from));
    (rows(&text), report)
}

/// What the second version's own layout says about these functions.
fn placed(layout: &Layout, names: &[&str]) -> Vec<(String, u32, u32)> {
    layout
        .iter()
        .filter(|function| names.contains(&function.0))
        .map(|(name, start, body)| ((*name).to_owned(), address(*start), 4 * body.len() as u32))
        .collect()
}

fn row<'a>(report: &'a Value, name: &str) -> &'a Value {
    let rows = report["list"].as_array().unwrap();
    rows.iter().find(|row| row["name"] == name).unwrap()
}

/// `addiu $v0, $zero, 1` and a return, too short to align.
fn short() -> Vec<Op> {
    returning(vec![Word(0x2402_0001)])
}

fn game() -> Functions {
    vec![
        ("first", caller(1, &["last", "called"])),
        ("twin", short()),
        ("other twin", short()),
        ("middle", caller(2, &["first"])),
        ("called", short()),
        ("last", caller(3, &[])),
    ]
}

#[test]
fn every_function_of_a_moved_game_is_found_with_its_name_and_end() {
    let from = layout(0x100, 2, &game());
    let to = layout(0x900, 2, &game());
    let (carried, report) = carry(&from, &to);
    let names = ["first", "twin", "other twin", "middle", "called", "last"];
    assert_eq!(carried, placed(&to, &names));
    assert_eq!(report["functions"], 6);
    assert_eq!(report["alike"], 6);
    assert_eq!(report["changed"], 0);
    assert_eq!(report["left_out"], json!({}));
    for (name, by) in [
        ("first", "aligned"),
        ("first", "called"),
        ("called", "called"),
    ] {
        let evidence = row(&report, name)["start_by"].as_array().unwrap();
        assert!(evidence.contains(&json!(by)), "{name}");
    }
    assert_eq!(row(&report, "twin")["start_by"], json!(["between"]));
}

#[test]
fn equal_short_functions_are_left_out_where_one_was_added_or_removed() {
    let from = layout(0x100, 2, &game());
    for change in [0, 1] {
        let mut changed = game();
        if change == 0 {
            changed.remove(1);
        } else {
            changed.insert(1, ("new", short()));
        }
        let to = layout(0x900, 2, &changed);
        let (carried, report) = carry(&from, &to);
        assert_eq!(carried, placed(&to, &["first", "middle", "called", "last"]));
        assert_eq!(report["left_out"], json!({UNKNOWN: 2}));
    }
}

#[test]
fn a_changed_function_ends_where_its_branches_and_return_say() {
    let from = layout(0x100, 2, &game());
    let mut changed = game();
    // Early in it, a branch to right after a new return, and more there.
    let mut more = vec![Word(0x1080_0003), Word(NOP), Word(JR_RA), Word(NOP)];
    more.extend(distinct(9, 3));
    changed[3].1.splice(4..4, more);
    changed.insert(4, ("new", caller(7, &[])));
    let to = layout(0x900, 2, &changed);
    let (carried, report) = carry(&from, &to);
    // The start of the changed function has nothing but its first words.
    assert_eq!(row(&report, "middle")["left_out"], UNKNOWN);
    assert_eq!(carried, placed(&to, &["first", "called", "last"]));

    // With a call, its place and its end are known.
    let call = |functions: &mut Functions| {
        functions[0].1 = caller(1, &["last", "called", "middle"]);
    };
    let mut before = game();
    call(&mut before);
    call(&mut changed);
    let (from, to) = (layout(0x100, 2, &before), layout(0x900, 2, &changed));
    let (carried, report) = carry(&from, &to);
    assert_eq!(row(&report, "middle")["alike"], false);
    assert!(carried.contains(&placed(&to, &["middle"])[0]));
}

#[test]
fn a_changed_function_without_a_known_end_is_left_out() {
    let call = |last: Vec<Op>| {
        let mut functions = game();
        functions[5].1 = last;
        functions
    };
    // A jump by table to what is behind the return can't be seen.
    let behind = |number| {
        let mut body = caller(3, &[]);
        body.extend(distinct(number, 3));
        returning(body)
    };
    let (from, to) = (call(behind(10)), call(behind(11)));
    let mut to = layout(0x900, 2, &to);
    to.last_mut().unwrap().2[2] = Word(0x3085_7fff);
    let (_, report) = carry(&layout(0x100, 2, &from), &to);
    assert_eq!(row(&report, "last")["left_out"], NO_END);
}

#[test]
fn a_function_that_only_the_first_version_calls_is_left_out() {
    let from = layout(0x100, 2, &game());
    let mut changed = game();
    // The same function is there, but another one is called.
    changed[0].1 = caller(1, &["new", "called"]);
    changed.push(("new", caller(8, &[])));
    let (carried, report) = carry(&from, &layout(0x900, 2, &changed));
    assert_eq!(row(&report, "last")["left_out"], DISAGREE);
    assert!(carried.iter().all(|row| row.0 != "last"));

    // No call that aligns speaks for or against it.
    let mut before = game();
    before[0].1 = caller(1, &["called"]);
    before.push(("lone", vec![Call("last"), Word(NOP)]));
    let mut after = before.clone();
    after.pop();
    let (_, report) = carry(&layout(0x100, 2, &before), &layout(0x900, 2, &after));
    assert_eq!(row(&report, "last")["left_out"], CALLED_BEFORE);
}

#[test]
fn a_listed_function_that_cannot_be_one_is_left_out() {
    let from = layout(0x100, 2, &game());
    let versions = Versions::compare(&memory(&from), &memory(&from)).unwrap();
    let row = |name: &str, word: usize, size| (name.to_owned(), address(word), size);
    let end = address(WORDS);
    let listed = map([
        row("whole", 0x100, 64),
        row("part", 0x104, 8),
        row("empty", 0x80, 16),
        row("nothing", 0x90, 0),
        ("across".to_owned(), end - 8, 16),
        ("mapped".to_owned(), 0x7f00_0000, 16),
        ("uncached".to_owned(), 0xa000_0400, 16),
    ]);
    let (text, report) = carry_functions(&versions, &listed);
    assert_eq!(rows(&text), []);
    assert_eq!(report["left_out"], json!({SHARED: 2, EMPTY: 2, OUTSIDE: 3}));
    let starts: Vec<_> = report["list"].as_array().unwrap().iter().collect();
    assert!(starts.iter().any(|row| row["from"] == 0x7f00_0000_u32));
}

#[test]
fn padding_in_a_listed_size_is_not_carried() {
    let from = layout(0x100, 2, &game());
    let to = layout(0x900, 2, &game());
    let versions = Versions::compare(&memory(&from), &memory(&to)).unwrap();
    let padded = map(from.iter().map(|(name, start, body)| {
        let size = 4 * body.len() as u32 + 8;
        ((*name).to_owned(), address(*start), size)
    }));
    let names = ["first", "twin", "other twin", "middle", "called", "last"];
    let (text, _) = carry_functions(&versions, &padded);
    assert_eq!(rows(&text), placed(&to, &names));
}

#[test]
fn any_name_survives() {
    let from = layout(0x100, 2, &game());
    let versions = Versions::compare(&memory(&from), &memory(&from)).unwrap();
    let name = "a \"b\" \\ \u{7f} \u{1} \n é";
    let section = crate::Section {
        name: String::new(),
        vram: address(0x100),
        rom: None,
        size: 0x400,
        functions: vec![crate::Function {
            name: name.to_owned(),
            start: address(from[0].1),
            size: 4 * from[0].2.len() as u32,
            basis: None,
        }],
        relocations: BTreeMap::new(),
    };
    let text = carry_functions(&versions, &CodeMap::of(vec![section])).0;
    assert_eq!(rows(&text)[0].0, name);
}

/// Carry `before` to `after` and say what became of one function.
fn outcome(before: &Functions, after: &Functions, name: &str) -> Value {
    let (_, report) = carry(&layout(0x100, 2, before), &layout(0x900, 2, after));
    row(&report, name).clone()
}

#[test]
fn a_new_first_instruction_is_not_passed_over() {
    let mut after = game();
    after[3].1.insert(0, Word(0x3085_7001));
    let middle = outcome(&game(), &after, "middle");
    assert_eq!(middle["left_out"], NO_BOUNDARY);
}

#[test]
fn one_call_to_something_else_needs_three_that_agree() {
    let calls = |names: &[&'static str]| {
        let mut functions = game();
        functions[0].1 = caller(1, names);
        functions.push(("other", caller(12, &[])));
        functions
    };
    for (agree, found) in [(2, false), (3, true)] {
        let before = vec!["called"; agree + 1];
        let mut after = before.clone();
        after[1] = "other";
        let called = outcome(&calls(&before), &calls(&after), "called");
        assert_eq!(called["left_out"] == DISAGREE, !found);
        assert_eq!(called["alike"] == true, found);
    }
}

#[test]
fn two_functions_that_became_one_are_left_out() {
    let calls = |names: &[&'static str]| {
        let mut functions = game();
        functions[0].1 = caller(1, names);
        functions
    };
    let before = calls(&["twin", "other twin"]);
    let mut after = calls(&["twin", "twin"]);
    after.remove(2);
    for name in ["twin", "other twin"] {
        assert_eq!(outcome(&before, &after, name)["left_out"], TAKEN);
    }
}

#[test]
fn a_changed_function_does_not_run_into_the_next() {
    let calls = ["middle", "last", "called"];
    let mut before = game();
    before[0].1 = caller(1, &calls);
    let mut after = before.clone();
    let end = after[3].1.len() - 2;
    // An endless loop where the return was is an end as well.
    after[3].1[end] = Word(0x1000_ffff);
    let middle = outcome(&before, &after, "middle");
    assert_eq!(middle["size"], 4 * after[3].1.len());
    // This only goes on, as before a call that never returns.
    after[3].1[end] = Word(0x3085_7001);
    assert_eq!(outcome(&before, &after, "middle")["left_out"], NO_END);
    // The next one may be new, and called by something new.
    before[0].1 = caller(1, &calls[..2]);
    after[0].1 = caller(1, &["middle", "last", "new"]);
    after.insert(4, ("new", short()));
    assert_eq!(outcome(&before, &after, "middle")["left_out"], NO_END);
}

#[test]
fn an_earlier_return_contradicts_the_aligned_last_word() {
    let mut before = game();
    before[0].1 = caller(1, &["middle", "last"]);
    let mut after = before.clone();
    after[3].1.splice(6..6, [Word(JR_RA), Word(NOP)]);
    assert_eq!(outcome(&before, &after, "middle")["left_out"], NO_END);
}

#[test]
fn a_called_function_that_is_not_in_memory_is_left_out() {
    let mut before = game();
    before[0].1 = caller(1, &["middle", "last"]);
    let mut after = before.clone();
    after[3].1.fill(Word(0));
    assert_eq!(outcome(&before, &after, "middle")["left_out"], NO_BOUNDARY);
}

/// An accessor, `lw $v0, OFFSET($a0)`, of three words.
fn accessor(offset: u32) -> Vec<Op> {
    returning(vec![Word(0x8c82_0000 | offset)])
}

#[test]
fn functions_that_changed_places_keep_their_names() {
    let mut before = game();
    before[0].1 = caller(1, &["last", "twin", "other twin"]);
    before[1].1 = accessor(0x10);
    before[2].1 = accessor(0x14);
    let mut after = before.clone();
    after.swap(1, 2);
    let (from, to) = (layout(0x100, 2, &before), layout(0x900, 2, &after));
    let (carried, _) = carry(&from, &to);
    let names = ["first", "twin", "other twin", "middle", "called", "last"];
    assert_eq!(carried, placed(&to, &names));
}

#[test]
fn long_near_copies_that_changed_places_are_left_out() {
    // Without padding, the words of one align with those of the other.
    let copy = |offset: u32| {
        let mut body = distinct(20, 10);
        body.push(Word(0x8c82_0000 | offset)); // lw $v0, OFFSET($a0)
        body.extend(distinct(21, 11));
        body.extend([Word(JR_RA), Word(0x0000_1021)]); // move $v0, $zero
        body
    };
    let with = |pair: [u32; 2]| {
        let full = |number| {
            let mut body = caller(number, &[]);
            *body.last_mut().unwrap() = Word(0x0000_1021);
            body
        };
        vec![
            ("first", full(1)),
            ("before", full(2)),
            ("copy", copy(pair[0])),
            ("other copy", copy(pair[1])),
            ("after", full(3)),
        ]
    };
    let from = layout(0x100, 0, &with([0x10, 0x14]));
    let (carried, _) = carry(&from, &layout(0x900, 0, &with([0x10, 0x14])));
    assert!(carried.iter().any(|row| row.0 == "copy"));
    let to = layout(0x900, 0, &with([0x14, 0x10]));
    let (carried, report) = carry(&from, &to);
    assert_eq!(carried, placed(&to, &["before", "after"]));
    for name in ["copy", "other copy"] {
        assert_eq!(row(&report, name)["left_out"], REPLACED);
    }
}

#[test]
fn another_offset_is_another_function() {
    let before = {
        let mut functions = game();
        functions[1].1 = accessor(0x10);
        functions[2].1 = accessor(0x14);
        functions
    };
    let mut after = before.clone();
    after[1].1 = accessor(0x14);
    after[2].1 = accessor(0x18);
    for name in ["twin", "other twin"] {
        assert_eq!(outcome(&before, &after, name)["left_out"], UNKNOWN);
    }
}

#[test]
fn an_accessor_of_a_variable_is_known_by_that_variable() {
    // `lui $v0; jr $ra; lw $v0, ($v0)`, with the variable at 0x80019000.
    let get = |low: u32| vec![Word(0x3c02_8002), Word(JR_RA), Word(0x8c42_0000 | low)];
    // Long functions say where two variables went, in the same way.
    let with = |lows: [u32; 2], getters: [u32; 2]| {
        let mut functions = game();
        for (function, low) in [(0, lows[0]), (3, lows[1])] {
            let pair = [Word(0x3c02_8002), Word(0x8c42_0000 | low)];
            functions[function].1.splice(6..6, pair);
        }
        functions[1].1 = get(getters[0]);
        functions[2].1 = get(getters[1]);
        functions
    };
    let before = with([0x9000, 0x9004], [0x9000, 0x9004]);
    let moved = with([0x9100, 0x9104], [0x9100, 0x9104]);
    let swapped = with([0x9100, 0x9104], [0x9104, 0x9100]);
    for name in ["twin", "other twin"] {
        assert_eq!(outcome(&before, &moved, name)["alike"], true);
        assert!(outcome(&before, &swapped, name).get("left_out").is_some());
    }
}

#[test]
fn a_new_way_out_in_front_is_part_of_the_function() {
    // BNE, BNEL, BGEZ, BGEZL, BC1T and BC1TL to right after a return.
    for branch in [
        0x1480_0003,
        0x5480_0003,
        0x0481_0003,
        0x0483_0003,
        0x4501_0003,
        0x4503_0003,
    ] {
        let mut after = game();
        let guard = [Word(branch), Word(NOP), Word(JR_RA), Word(NOP)];
        after[3].1.splice(0..0, guard);
        let middle = outcome(&game(), &after, "middle");
        assert_eq!(middle["left_out"], NO_BOUNDARY, "{branch:08x}");
    }
}

#[test]
fn nothing_shows_a_start_behind_a_function_that_never_returns() {
    let mut before = game();
    let end = before[2].1.len() - 2;
    before[2].1[end] = Word(0x1000_ffff);
    let mut after = before.clone();
    after[3].1.insert(0, Word(0x3085_7001));
    assert_eq!(outcome(&before, &after, "middle")["left_out"], NO_BOUNDARY);
}

#[test]
fn a_call_or_pointer_to_something_else_is_not_followed() {
    for pointer in [false, true] {
        let with = |name, number| {
            let mut functions = game();
            functions[3] = (name, caller(number, &[]));
            let calls = ["last", name];
            functions[0].1 = caller(1, &calls[..2 - usize::from(pointer)]);
            functions
        };
        let mut from = layout(0x100, 2, &with("old", 20));
        let mut to = layout(0x900, 2, &with("new", 21));
        if pointer {
            for layout in [&mut from, &mut to] {
                let address = address(layout[3].1);
                layout[0].2[4] = Word(0x3c02_0000 | address >> 16); // lui $v0
                layout[0].2[5] = Word(0x2442_0000 | address & 0xffff); // addiu $v0, $v0
            }
        }
        let (_, report) = carry(&from, &to);
        assert_eq!(row(&report, "old")["left_out"], REPLACED);
    }
}

#[test]
fn a_pointer_finds_a_function_if_it_is_to_a_word() {
    for (off, by) in [(0, json!(["pointed"])), (2, Value::Null)] {
        let mut from = layout(0x100, 2, &game());
        // Its own first words changed, so nothing else finds it.
        let mut changed = game();
        changed[3].1[0] = Word(0x3085_7001);
        let mut to = layout(0x900, 2, &changed);
        for (layout, off) in [(&mut from, 0), (&mut to, off)] {
            let address = address(layout[3].1) + off;
            layout[0].2[4] = Word(0x3c02_0000 | address >> 16);
            layout[0].2[5] = Word(0x2442_0000 | address & 0xffff);
        }
        let (_, report) = carry(&from, &to);
        assert_eq!(row(&report, "middle")["start_by"], by);
    }
}

#[test]
fn a_shared_beginning_is_not_enough() {
    // $sp, $ra and arguments, as most functions begin.
    let prologue = |number| {
        let mut body = vec![Word(0x27bd_ffe8), Word(0xafbf_0014), Word(0xafa4_0018)];
        body.extend(caller(number, &[]));
        body
    };
    let mut before = game();
    before.insert(3, ("gone", prologue(20)));
    before.insert(4, ("next", prologue(21)));
    let mut after = before.clone();
    after.remove(3);
    after[3].1[5] = Word(0x3085_7001);
    let gone = outcome(&before, &after, "gone");
    assert!(gone.get("left_out").is_some(), "{gone}");
}

#[test]
fn a_case_behind_the_last_return_is_not_cut_off() {
    // `jr $t6`, which leads to the cases through a table.
    let switch = |cases: &[u32]| {
        let mut body = distinct(20, 20);
        body.extend([Word(0x01c0_0008), Word(NOP)]);
        for &case in cases {
            body.extend(distinct(case, 2));
            body.extend([Word(JR_RA), Word(NOP)]);
        }
        body
    };
    let with = |body| {
        let mut functions = game();
        functions[3].1 = body;
        functions[0].1 = caller(1, &["middle", "called", "last"]);
        functions
    };
    let before = with(switch(&[30, 31]));
    let mut after = with(switch(&[30, 31, 32]));
    // Without this, the words before the next function would align its end.
    after.insert(4, ("new", caller(22, &[])));
    assert_eq!(outcome(&before, &after, "middle")["left_out"], NO_END);
    // A change inside leaves the end where its last word is.
    let mut after = before.clone();
    after[3].1[2] = Word(0x3085_7001);
    let middle = outcome(&before, &after, "middle");
    assert_eq!(middle["alike"], false);
    assert_eq!(middle["size"], 4 * after[3].1.len());
}

#[test]
fn a_loop_without_end_does_not_take_in_a_function_that_was_left_out() {
    let mut before = game();
    before[0].1 = caller(1, &["middle", "last"]);
    let mut after = before.clone();
    let end = after[3].1.len() - 2;
    after[3].1[end] = Word(0x1000_ffff);
    after[4].1[0] = Word(0x2402_0002);
    let (from, to) = (layout(0x100, 2, &before), layout(0x900, 2, &after));
    let (carried, report) = carry(&from, &to);
    assert!(row(&report, "called").get("left_out").is_some());
    assert!(carried.contains(&placed(&to, &["middle"])[0]));
}

#[test]
fn what_was_found_with_a_rejected_function_goes_with_it() {
    // Only `calls`, which is gone in the second version, calls `caller`.
    let with = |target| {
        let mut functions = game();
        functions[0].1 = caller(1, &[]);
        functions.push(("calls", vec![Call(target), Word(NOP)]));
        functions
    };
    let left_out = |target, space, pointer| {
        let mut from = layout(0x100, 2, &with(target));
        let mut after = with(target);
        after.pop();
        if space {
            after.insert(4, ("new", caller(9, &[])));
        }
        let mut to = layout(0x900, 2, &after);
        if pointer {
            for layout in [&mut from, &mut to] {
                let middle = layout.iter().position(|function| function.0 == "middle");
                point(layout, middle.unwrap());
            }
        }
        let (_, report) = carry(&from, &to);
        ["middle", "called", "last"].map(|name| row(&report, name)["left_out"] == CALLED_BEFORE)
    };
    assert_eq!(left_out("middle", false, false), [true, true, true]);
    assert_eq!(left_out("last", false, false), [true, true, true]);
    // Not if it moved by another distance, or if something else shows it.
    assert_eq!(left_out("last", true, false), [false, true, true]);
    assert_eq!(left_out("last", false, true), [false, true, true]);
}

/// Let the first function form the address of another.
fn point(layout: &mut Layout, other: usize) {
    let address = address(layout[other].1);
    layout[0].2[4] = Word(0x3c02_0000 | address >> 16); // lui $v0
    layout[0].2[5] = Word(0x2442_0000 | address & 0xffff); // addiu $v0, $v0
}

/// The game with two functions in place of the twins, and with code in the
/// first function that says three times where two variables are.
fn with_pair(pair: [Vec<Op>; 2], lows: [u32; 2]) -> Functions {
    let mut functions = game();
    functions[0].1 = caller(1, &["last", "called", "last", "called", "last", "called"]);
    for (at, low) in [(4, lows[0]), (8, lows[1])] {
        let load = [Word(0x3c02_8002), Word(0x8c42_0000 | low)];
        functions[0].1.splice(at..at, [load; 3].concat());
    }
    let [one, other] = pair;
    functions[1].1 = one;
    functions[2].1 = other;
    functions
}

#[test]
fn what_is_known_of_a_variable_or_callee_tells_functions_apart() {
    // A load from an array, and a function that only calls another.
    let load = |low: u32| {
        vec![
            Word(0x3c02_8002), // lui $v0
            Word(0x0044_1021), // addu $v0, $v0, $a0
            Word(JR_RA),
            Word(0x8c42_0000 | low), // lw $v0, ($v0)
        ]
    };
    let call = |name| {
        let mut body = vec![Word(0x27bd_ffe8), Word(0xafbf_0014), Call(name), Word(NOP)];
        body.extend([Word(0x8fbf_0014), Word(JR_RA), Word(0x27bd_0018)]);
        body
    };
    let (before, after) = ([0x9000, 0x9004], [0x9100, 0x9104]);
    for (from, to, other) in [
        (
            before.map(load),
            after.map(load),
            [load(after[1]), load(after[0])],
        ),
        (
            ["last", "called"].map(call),
            ["last", "called"].map(call),
            ["called", "last"].map(call),
        ),
    ] {
        let from = with_pair(from, before);
        for name in ["twin", "other twin"] {
            let same = outcome(&from, &with_pair(to.clone(), after), name);
            assert_eq!(same["alike"], true);
            let swapped = outcome(&from, &with_pair(other.clone(), after), name);
            assert!(swapped.get("left_out").is_some(), "{swapped}");
        }
    }
}

/// The game with `middle` called, which is this, and what comes after it.
fn with_middle(middle: Vec<Op>, next: (&'static str, Vec<Op>)) -> Functions {
    let mut functions = game();
    functions[0].1 = caller(1, &["middle", "last"]);
    functions[3].1 = middle;
    functions.insert(4, next);
    functions
}

#[test]
fn a_changed_function_with_a_table_needs_its_end_shown() {
    let plain = [distinct(20, 20), returning(distinct(21, 2))].concat();
    let table = [Word(0x01c0_0008), Word(NOP)];
    let mut switch = plain.clone();
    switch.splice(20..20, table);
    // The end doesn't align, as what follows differs on both sides of it.
    let end = switch.len() - 2;
    switch.splice(end..end, distinct(23, 1));
    let before = with_middle(plain, ("next", caller(7, &[])));
    let after = with_middle(switch.clone(), ("new", caller(8, &[])));
    assert_eq!(outcome(&before, &after, "middle")["left_out"], NO_END);

    // A change, and a new case behind the last return, whose delay slot aligns.
    *switch.last_mut().unwrap() = distinct(25, 1)[0];
    let before = with_middle(switch.clone(), ("next", caller(7, &[])));
    switch[2] = Word(0x3085_7001);
    switch.extend(returning(distinct(24, 2)));
    let after = with_middle(switch, ("new", caller(8, &[])));
    assert_eq!(outcome(&before, &after, "middle")["left_out"], NO_END);
}

#[test]
fn a_changed_function_holds_nothing_of_another() {
    let mut middle = caller(2, &[]);
    let mut next = caller(7, &[]);
    let before = with_middle(middle.clone(), ("next", next.clone()));
    // `middle` goes on where it returned, into what `next` was.
    let end = middle.len() - 2;
    middle[end] = Word(0x3085_7001);
    let after = with_middle(middle.clone(), ("next", next.clone()));
    // A pointer shows that `next` still starts there, so `middle` ends before it.
    let mut layouts = [layout(0x100, 2, &before), layout(0x900, 2, &after)];
    for layout in &mut layouts {
        let address = address(layout[4].1);
        layout[0].2[4] = Word(0x3c02_0000 | address >> 16); // lui $v0
        layout[0].2[5] = Word(0x2442_0000 | address & 0xffff); // addiu $v0, $v0
    }
    let (_, report) = carry(&layouts[0], &layouts[1]);
    assert_eq!(row(&report, "middle")["size"], 4 * middle.len());
    next[0] = Word(0x3085_7002);
    let after = with_middle(middle, ("next", next));
    assert_eq!(outcome(&before, &after, "middle")["left_out"], REPLACED);
}

#[test]
fn most_of_a_changed_function_must_be_in_both_versions() {
    let small = [distinct(20, 20), returning(vec![])].concat();
    for (added, left_out) in [(19, Value::Null), (20, json!(REPLACED))] {
        let large = [distinct(20, 20), distinct(30, added), returning(vec![])].concat();
        let next = || ("new", caller(8, &[]));
        let small = with_middle(small.clone(), next());
        let large = with_middle(large, next());
        for (before, after) in [(&small, &large), (&large, &small)] {
            assert_eq!(outcome(before, after, "middle")["left_out"], left_out);
        }
    }
}

#[test]
fn a_changed_upper_half_must_be_of_an_address() {
    // `lui $at; ori $at, $at, LOW`, and then only the LUI.
    let with = |high: u32| {
        let mut functions = game();
        functions[3].1[5] = Word(0x3c01_0000 | high);
        functions
    };
    for (high, alike) in [(0x8004, true), (0x3f80, false)] {
        let middle = outcome(&with(0x8003), &with(high), "middle");
        assert_eq!(middle["alike"] == true, alike, "{high:x}");
    }
}

#[test]
fn an_ori_or_an_earlier_lui_is_no_part_of_an_address() {
    // Both words have another function's return between them, so the load is
    // from an offset.
    let words = [Word(0x3c02_8002), Word(JR_RA), Word(NOP), Word(0x8c42_9000)];
    let words: Vec<u32> = words
        .iter()
        .map(|op| if let Word(word) = op { *word } else { 0 })
        .collect();
    assert_eq!(address_at(&words, 3), None);
    assert_eq!(address_at(&[0x3c02_8002, 0x8c42_9000], 1), Some(0x1_9000));
    assert_eq!(address_at(&[0x3c02_8002, 0x3442_9000], 1), Some(0x2_9000));
}

#[test]
fn a_return_before_a_start_is_not_passed_by_a_jump() {
    let jump = |to: u32| J << 26 | to;
    // The word at 8 starts a function, unless a jump leads there or beyond.
    for (word, starts) in [
        (NOP, true),
        (jump(6), true),
        (jump(8), false),
        (jump(0x4000), true),
    ] {
        let words = [1, 1, word, 0, 1, 1, JR_RA, 0, 1, 1];
        assert_eq!(after_return(&words, 8), starts, "{word:x}");
    }
    // Its delay slot is part of the return.
    assert!(!after_return(&[1, 1, JR_RA, 1, 1], 3));
    assert!(after_return(&[1, 1, JR_RA, 1, 1], 4));
}

#[test]
fn a_label_without_a_size_takes_nothing_from_its_function() {
    let from = layout(0x100, 2, &game());
    let to = layout(0x900, 2, &game());
    let versions = Versions::compare(&memory(&from), &memory(&to)).unwrap();
    let (_, start, body) = &from[3];
    let size = 4 * body.len() as u32;
    let listed = map([
        ("middle".to_owned(), address(*start), size),
        ("label".to_owned(), address(start + 4), 0),
    ]);
    let (text, report) = carry_functions(&versions, &listed);
    assert_eq!(rows(&text), placed(&to, &["middle"]));
    assert_eq!(row(&report, "label")["left_out"], EMPTY);
}

#[test]
fn words_that_say_little_do_not_make_two_functions_one() {
    // `sw $REGISTER, ($sp)`, `lui $REGISTER`, and `lw $REGISTER, ($a0)` with
    // other offsets in the second version.
    let kinds: [fn(u32, u32) -> u32; 3] = [
        |number, _| 0xafa0_0000 | (number + 2) << 16 | (4 * number),
        |number, _| 0x3c00_3f00 | (number + 2) << 16 | number,
        |number, offset| 0x8c80_0000 | (number + 2) << 16 | (4 * number + offset),
    ];
    for kind in kinds {
        let with = |offset, number| {
            let mut body: Vec<_> = (0..16).map(|word| Word(kind(word, offset))).collect();
            body.extend(distinct(number, 6));
            with_middle(returning(body), ("next", caller(7, &[])))
        };
        let middle = outcome(&with(0, 20), &with(0x80, 21), "middle");
        assert_eq!(middle["left_out"], REPLACED);
    }
}

#[test]
fn a_called_function_keeps_its_name_when_an_offset_changes() {
    let with = |offset: u32| {
        let mut body = distinct(20, 20);
        body[10] = Word(0x8c82_0000 | offset); // lw $v0, offset($a0)
        with_middle(returning(body), ("next", caller(7, &[])))
    };
    let middle = outcome(&with(0x10), &with(0x14), "middle");
    assert_eq!(middle["start_by"], json!(["aligned", "called"]));
    assert_eq!(middle["alike"], false);
}
