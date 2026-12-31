// SPDX-License-Identifier: GPL-3.0-or-later

//! Public Fast v5 trial using production IPL3 and a local map. Both
//! variants must match machine state. Only one qualifies on coverage.

use super::*;
use sha2::{Digest, Sha256};

fn exercise(full: bool) {
    let w = Work::production(full);
    let dir = "private trial";
    let mut cmd = w.cmd(Path::new(PROGRAM), &["native-trial", "--binary"]);
    cmd.arg(sibling("pinch64-hybrid")).args([
        "--map", MAP, "--image", CART, "--work", dir, "--fields", "2", CART,
    ]);
    if full {
        cmd.arg("--keep-log");
    }
    cmd.env("PINCH64_HYBRID_CPU", "8")
        .env("PINCH64_BUS_LOG", w.path("other"));
    let (output, _) = w.output(&mut cmd, if full { 0 } else { 1 }, 180);
    let outcome: Value = serde_json::from_slice(&output).unwrap();
    assert!(!w.path("other").exists());
    assert_eq!(
        outcome["conditions"],
        json!({
            "runs_succeeded":true,"final_state_equal":true,"report_equal":true,"same_instructions":true,
            "every_checkpoint_matches":true,"replay_ran_compiled":full,"one_start":true,
            "parts_add_up":true,"share_reached":full
        })
    );
    assert_eq!(outcome["passed"], full);
    assert_eq!(outcome["plan"]["functions"], if full { 3 } else { 2 });
    assert_eq!(outcome["plan"]["outside_image"], 0);
    let read = |name: &str| w.read(&format!("{dir}/{name}.json"));
    let report = &read("interpreted")["report"];
    let built = read("compiled");
    assert_eq!(built["report"], *report);
    let retired = check_guest(report, &w.path(CART));
    check_share(&built, retired);
    let mut share = built["share"].clone();
    share
        .as_object_mut()
        .unwrap()
        .extend(report["fields"][1]["at"].as_object().unwrap().clone());
    assert_eq!(share, outcome["share"]);
    assert_eq!(100 * n(&share["compiled"]) >= 95 * retired, full);

    let receipt = read("recording/identity");
    check_receipt(&receipt, report);
    assert_eq!(receipt, outcome["recording"]);
    assert_eq!(receipt["contract"], outcome["contract"]);
    let log = w.path(dir).join("recording/bus.log");
    assert_eq!(log.exists(), full);
    if full {
        let bytes = fs::read(log).unwrap();
        assert_eq!(json!(Sha256::digest(&bytes).to_vec()), receipt["sha256"]);
        let control = read("control");
        assert_eq!(control["report"], *report);
        assert_eq!(control["share"]["compiled"], 0);
        assert_eq!(outcome["control"]["report_equal"], true);
    }
    let replay = read("replay");
    check_replay(&replay, &receipt, retired);
    assert_eq!(outcome["replay_ran"], replay);
    assert_eq!(n(&replay["compiled"]) > n(&replay["interpreted"]), full);
    println!(
        "{} of {retired} live retirements compiled, {} compiled and {} interpreted in replay, two checkpoints and four faults",
        share["compiled"], replay["compiled"], replay["interpreted"]
    );
}

#[test]
#[ignore = "requires Linux research binary and clang"]
fn all_nine_on_production_ipl3() {
    exercise(true);
}

#[test]
#[ignore = "requires Linux research binary and clang"]
fn equal_reports_can_miss_both_coverage_checks() {
    exercise(false);
}
