// SPDX-License-Identifier: GPL-3.0-or-later

//! Learning during a run changes the path of an instruction and nothing else.

use super::*;

const LESSONS: &str = "learned plan";
const FIELDS: &str = "300";

/// Count forever through one call.
const LOOP: [u32; 12] = [
    0x4080_6000, // MTC0 zero, Status
    0x3c12_8001, // LUI s2, F's high half
    0x3652_0020, // ORI s2, its low half
    0x2610_0001, // 3: s0 += 1
    0x0240_f809, // JALR s2
    0x0230_8826, // XOR s1, s1, s0
    0x1000_fffc, // B 3
    0,
    0x0211_1021, // F: ADDU v0, s0, s1
    0x0002_1880, // SLL v1, v0, 2
    0x03e0_0008, // JR ra
    0x0043_a021, // ADDU s4, v0, v1
];

#[test]
#[ignore = "requires Linux research binary and clang"]
fn code_learned_during_a_run_leaves_the_guest_as_it_was() {
    let w = Work::new();
    w.put(CART, production(&LOOP, ENTRY).0);
    let run = |extra: &[&str]| {
        let args = [&["run", "--fields", FIELDS, CART], extra].concat();
        w.invoke(&args)
    };
    let interpreted = run(&[]);
    let learned = run(&["--learn", LESSONS]);
    assert_eq!(learned["report"], interpreted["report"]);
    assert_eq!(interpreted["share"]["compiled"], 0);
    assert!(interpreted.get("learned").is_none());
    assert!(n(&learned["share"]["compiled"]) > 0);
    let lessons = array(&learned["learned"]["lessons"]);
    assert!(!lessons.is_empty());
    assert!(
        lessons
            .iter()
            .all(|lesson| n(&lesson["chosen_at"]) < n(&lesson["installed_at"]))
    );

    // The next session starts with it.
    private(&w.path(LESSONS));
    let again = run(&["--plan", LESSONS]);
    assert_eq!(again["report"], interpreted["report"]);
    assert!(n(&again["share"]["compiled"]) > n(&learned["share"]["compiled"]));

    // Never replace a plan.
    let before = w.bytes(LESSONS);
    w.refused(&["run", "--fields", "1", "--learn", LESSONS, CART], 1);
    assert_eq!(w.bytes(LESSONS), before);
    w.refused(
        &[
            "run", "--fields", "1", "--learn", "x", "--plan", LESSONS, CART,
        ],
        2,
    );
    assert!(!w.path("x").exists());
}
