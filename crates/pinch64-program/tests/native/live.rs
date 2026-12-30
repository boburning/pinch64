// SPDX-License-Identifier: GPL-3.0-or-later

//! Learning during a run changes the path of an instruction and nothing else.

use super::*;
use pinch64_fixtures::{lui, program_vi};

const LESSONS: &str = "learned plan";
/// Ten seconds of play. Compiling one lesson takes under one.
const FIELDS: &str = "600";
/// The first word of the called function takes turns, about every 1.5 seconds.
const VARIANTS: [&str; 2] = ["02111021", "02111023"];

/// Count forever in memory and through one call, which the loop rewrites.
fn guest() -> Vec<u32> {
    let vi = program_vi(None);
    let function = ENTRY + 4 * (7 + vi.len() as u32 + 17);
    let low = function & 0xffff;
    let mut code = vec![
        0x4080_6000,                      // MTC0 zero, Status
        lui(18, (function >> 16) as i32), // s2 = F
        0x3652_0000 | low,
        lui(19, 0xa001), // s3 = F, uncached
        0x3673_0000 | low,
        lui(21, 0x8020), // s5 = data
        0,
    ];
    code.extend(vi);
    code.extend([
        0x2610_0001, // 0: s0 += 1
        0xaeb0_0000, // SW s0, 0(s5)
        0x0240_f809, // JALR s2
        0x0230_8826, // XOR s1, s1, s0
        lui(11, 0x7f),
        0x356b_ffff,
        0x0170_5824, // t3 = s0 & 0x7fffff
        0x1560_fff8, // BNE t3, zero, 0
        0,
        0x8e6c_0000, // LW t4, 0(s3)
        0x398c_0002, // ADDU becomes SUBU and back
        0xae6c_0000, // SW t4, 0(s3)
        0xbe50_0000, // CACHE Hit_Invalidate_I, 0(s2)
        0x1000_fff2, // B 0
        0,
        0,
        0,
        0x0211_1021, // F: ADDU v0, s0, s1
        0x0002_1880, // SLL v1, v0, 2
        0x03e0_0008, // JR ra
        0x0043_a021, // ADDU s4, v0, v1
    ]);
    assert_eq!(code.len() as u32, (function - ENTRY) / 4 + 4);
    code
}

fn fixture() -> Work {
    let w = Work::new();
    w.put(CART, production(&guest(), ENTRY).0);
    w
}

#[test]
#[ignore = "requires Linux research binary and clang"]
fn code_learned_during_a_run_leaves_the_guest_as_it_was() {
    let w = fixture();
    let run = |extra: &[&str]| {
        let args = [
            &["run", "--fields", FIELDS, "--share-by-request", CART],
            extra,
        ]
        .concat();
        w.invoke(&args)
    };
    let interpreted = run(&[]);
    let learned = run(&["--learn", LESSONS]);
    assert_eq!(learned["report"], interpreted["report"]);
    // Real fields, and more than one change of the function.
    let fields = array(&interpreted["report"]["fields"]);
    assert!(fields.iter().all(|field| field["event_tick"].is_u64()));
    assert!(n(&interpreted["report"]["cpu"]["gpr"][16]) > 2 << 23);
    assert_eq!(interpreted["share"]["compiled"], 0);
    assert!(interpreted.get("learned").is_none());

    // Both variants were learned at one address, in lessons of their own.
    assert!(learned["learned"]["stopped"].is_null());
    let lessons = array(&learned["learned"]["lessons"]);
    assert!(lessons.len() > 1);
    assert!(
        lessons
            .iter()
            .all(|lesson| n(&lesson["chosen_at"]) < n(&lesson["installed_at"]))
    );
    private(&w.path(LESSONS));
    let plan = w.text(LESSONS);
    for word in VARIANTS {
        assert!(plan.contains(word), "{plan}");
    }
    let last = &array(&learned["share_by_request"]).last().unwrap()["share"];
    assert!(n(&last["compiled"]) > n(&last["interpreted"]), "{last}");

    // The next session starts with both.
    let again = run(&["--plan", LESSONS]);
    assert_eq!(again["report"], interpreted["report"]);
    assert!(n(&again["share"]["compiled"]) > n(&learned["share"]["compiled"]));

    // Never replace a plan.
    w.refused(&["run", "--fields", "1", "--learn", LESSONS, CART], 1);
    assert_eq!(w.text(LESSONS), plan);
    w.refused(
        &[
            "run", "--fields", "1", "--learn", "x", "--plan", LESSONS, CART,
        ],
        2,
    );
    assert!(!w.path("x").exists());
}

#[test]
#[ignore = "requires Linux research binary"]
fn a_failing_compiler_ends_the_learning_and_not_the_run() {
    let w = fixture();
    let args = ["run", "--fields", "120", CART];
    let interpreted = w.invoke(&args);
    w.mock_compiler();
    let temporary = w.path("temporary");
    fs::create_dir(&temporary).unwrap();
    let mut cmd = w.hybrid(&args);
    cmd.args(["--learn", LESSONS])
        .env("PATH", w.root())
        .env("TMPDIR", &temporary)
        .env_remove("COMPILER");
    let learned = w.check(&mut cmd, 0);
    assert_eq!(learned["report"], interpreted["report"]);
    assert_eq!(learned["share"], interpreted["share"]);
    let reason = learned["learned"]["stopped"].as_str().unwrap();
    assert!(reason.contains("17"), "{reason}");
    // Nothing of the guest's code stays behind.
    assert_eq!(fs::read_dir(temporary).unwrap().count(), 0);
}

#[path = "live/store.rs"]
mod store;
