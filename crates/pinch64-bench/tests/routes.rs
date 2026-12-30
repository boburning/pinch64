// SPDX-License-Identifier: GPL-3.0-or-later

//! Run the real command on authored v2 evidence in a directory containing
//! spaces. Output and exit behavior are checked independently of the library.

#[path = "../../pinch64-route/tests/support/mod.rs"]
mod support;

use serde_json::{Value, json};
use std::{fs, process::Command};
use support::{END, LOG, RESUME, START, report, saves};

fn route(args: &[&str], inputs: &[&[u8]], expected: i32) -> String {
    let root = tempfile::tempdir().unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pinch64-bench"));
    cmd.current_dir(root.path()).arg("route").args(args);
    for (i, input) in inputs.iter().enumerate() {
        let path = format!("private input {i}");
        fs::write(root.path().join(&path), input).unwrap();
        cmd.arg(path);
    }
    let output = cmd.output().unwrap();
    let out = String::from_utf8(output.stdout).unwrap();
    let err = String::from_utf8(output.stderr).unwrap();
    assert_eq!(
        output.status.code(),
        Some(expected),
        "{args:?}: {out} {err}"
    );
    if expected == 2 {
        assert!(out.is_empty() && !err.is_empty(), "{out} {err}");
        assert_private(&err);
        err
    } else {
        assert!(err.is_empty(), "{err}");
        assert!(out.ends_with('\n'));
        out
    }
}

fn assert_private(text: &str) {
    for token in ["private", &"1".repeat(64), &"2".repeat(64), &"e".repeat(64)] {
        assert!(!text.contains(token), "{text}");
    }
}

#[test]
fn comparison_has_separate_private_detail_and_shareable_text_and_json() {
    let bytes = serde_json::to_vec(&report()).unwrap();
    let paths = [&bytes[..], &bytes];
    let table = route(&["compare"], &paths, 0);
    assert!(
        table.contains("Alignment private-start (earliest matched in both) offset +0 ticks +0")
    );
    assert!(table.contains(&"1".repeat(64)));
    let line = route(&["compare", "--counts-only"], &paths, 0);
    assert_eq!(
        line,
        "Route comparison pass: reference completed, candidate completed, \
        judged 1, within 1, outside 0, not reached 0, reference missing 0, not judged 0, \
        largest difference 0, matched at arming 0, order inversions 0, setup differences 0, \
        window 30, timing unknown\n"
    );
    assert!(table.ends_with(&line));
    assert_private(&line);
    let text = route(
        &["compare", "--json", "--counts-only", "--earlier"],
        &paths,
        0,
    );
    assert_private(&text);
    let compact: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(compact["counts"]["earlier"], 0);
    assert_eq!(compact["earlier_allowed"], true);
    assert!(compact.get("actions").is_none());
    let fail = route(&["compare", "--json", "--align", END], &paths, 1);
    let full: Value = serde_json::from_str(&fail).unwrap();
    assert_eq!(full["actions"][0]["name"], END);
    assert_eq!(full["failures"], json!(["nothing_judged"]));
}

#[test]
fn signed_tick_difference_is_exact_even_below_i64_min() {
    let mut a = report();
    a["route"]["actions"][0]["ticks"] = json!(u64::MAX);
    a["route"]["actions"][1]["ticks"] = json!(0);
    let mut b = a.clone();
    b["route"]["actions"][0]["ticks"] = json!(0);
    let out = route(
        &["compare", "--json"],
        &[
            &serde_json::to_vec(&a).unwrap(),
            &serde_json::to_vec(&b).unwrap(),
        ],
        0,
    );
    assert!(
        out.contains(r#""tick_difference": -18446744073709551615"#),
        "{out}"
    );
}

#[test]
fn frame_cpu_and_audio_commands_report_the_same_onset_and_no_private_identifiers() {
    let bytes = serde_json::to_vec(&report()).unwrap();
    type Case<'a> = (Vec<&'a str>, Vec<&'a [u8]>, &'a str, u64);
    let cases: &[Case<'_>] = &[
        (
            vec!["frames", "--start", START, "--end", END],
            vec![&bytes],
            "frames",
            2,
        ),
        (
            vec!["audio", "--align", START, "--fields", "2"],
            vec![&bytes, &bytes],
            "candidate_frames",
            1000,
        ),
        (
            vec!["thread", "--align", START, "--fields", "2"],
            vec![&bytes, LOG],
            "thread_cpu_ns",
            31,
        ),
    ];
    for (args, inputs, field, expected) in cases {
        let out = route(args, inputs, 0);
        assert_private(&out);
        let result: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(result[*field], *expected);
        assert_eq!(result["format"], format!("pinch64-route-{}", args[0]));
        assert_eq!(result["version"], 1);
    }
    let mut short = report();
    short["fields"][2]["audio"] = Value::Null;
    short["audio"]["frames"] = json!(750);
    let fail = route(
        &["audio", "--align", START, "--fields", "2"],
        &[&bytes, &serde_json::to_vec(&short).unwrap()],
        1,
    );
    assert_private(&fail);
    assert_eq!(
        serde_json::from_str::<Value>(&fail).unwrap()["difference"],
        -400
    );
}

#[test]
fn five_roles_are_ordered_with_distinct_failed_and_refused_outcomes() {
    let args = ["save", "--start", START, "--end", END, "--resume", RESUME];
    let call = |reports: [Value; 5], expected| {
        let bytes = reports.map(|v| serde_json::to_vec(&v).unwrap());
        let text = route(&args, &bytes.each_ref().map(Vec::as_slice), expected);
        assert_private(&text);
        text
    };
    let pass = call(saves(), 0);
    assert_eq!(
        serde_json::from_str::<Value>(&pass).unwrap(),
        json!({"format":"pinch64-route-save",
        "version":1,"verdict":"pass","failures":[],"timing":"unknown"})
    );
    let mut wrong = saves();
    wrong.swap(1, 2);
    assert!(call(wrong, 2).contains("replay"));
    let mut failed = saves();
    failed[4]["route"] = failed[3]["route"].clone();
    assert!(call(failed, 1).contains("reload_missed"));
}

#[test]
fn malformed_flags_files_and_diagnostics_never_echo_arguments() {
    let good = serde_json::to_vec(&report()).unwrap();
    for invalid in ["+1", "-1", "01", " 1", "1e0", "4294967296", "private"] {
        route(&["compare", "--window", invalid], &[&good, &good], 2);
        route(
            &["thread", "--align", START, "--fields", invalid],
            &[&good, LOG],
            2,
        );
    }
    for invalid in ["--same", "--same-actions=1", "--private"] {
        route(&["compare", invalid], &[&good, &good], 2);
    }
    route(&["compare", "private-absent"], &[&good], 2);
    let conflict = route(&["compare"], &[&good, br#"{"private":0,"private":1}"#], 2);
    assert!(conflict.contains("candidate report: a member is given twice"));
    for malformed in [
        b"\xff".as_slice(),
        b"{} {}",
        b"[".repeat(10000).as_slice(),
        b"{\"private\":NaN}",
    ] {
        route(&["compare"], &[malformed, &good], 2);
    }
    route(
        &["thread", "--align", START, "--fields", "2"],
        &[&good, b"fieldcpu private\n"],
        2,
    );
    route(
        &["audio", "--align", START, "--fields", "2"],
        &[&good, b"{}"],
        2,
    );
    route(
        &["frames", "--start", "private-absent", "--end", END],
        &[&good],
        2,
    );
}

#[test]
fn replay_never_credits_a_pair_of_distinct_unrepresentable_field_counts() {
    let args = ["save", "--start", START, "--end", END, "--resume", RESUME];
    let mut reports = saves();
    for report in &mut reports[..3] {
        report["fields"][0]["audio"]["frames"] = json!("counter");
    }
    let mut bytes = reports.map(|report| report.to_string());
    for (i, text) in bytes[..3].iter_mut().enumerate() {
        let count = if i == 1 {
            "18446744073709551617"
        } else {
            "18446744073709551616"
        };
        *text = text.replace(r#""counter""#, count);
    }
    assert_private(&route(&args, &bytes.each_ref().map(String::as_bytes), 2));
}
