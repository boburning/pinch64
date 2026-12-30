// SPDX-License-Identifier: GPL-3.0-or-later

use serde_json::{Value, json};
use std::{
    fs,
    process::{Command, Output},
};

fn run(text: &str, flags: &[&str]) -> Output {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("PRIVATE timings");
    fs::write(&path, text).unwrap();
    Command::new(env!("CARGO_BIN_EXE_pinch64-bench"))
        .arg("paired-ratio")
        .arg(path)
        .args(flags)
        .output()
        .unwrap()
}

fn rounds(ratios: &[f64]) -> String {
    let rows: Vec<_> = ratios
        .iter()
        .map(|r| json!({"baseline":r*100.0,"candidate":100}))
        .collect();
    json!({"rounds":rows}).to_string()
}

#[test]
fn the_reading_never_decides_the_exit_code() {
    let root = tempfile::tempdir().unwrap();
    let control = root.path().join("control");
    fs::write(&control, rounds(&[1.2, 1.21, 1.19, 1.2])).unwrap();
    for (ratio, expected) in [(1.25, "reached"), (0.5, "not_reached")] {
        let result = run(
            &rounds(&[ratio; 3]),
            &[
                "--threshold",
                "1.25",
                "--resolve",
                "1.01",
                "--control",
                control.to_str().unwrap(),
            ],
        );
        assert!(result.status.success());
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(report["schema"], 1);
        assert_eq!(report["comparison"]["low"], ratio);
        assert!(report["comparison"].get("log_sd").is_none());
        assert_eq!(report["threshold"]["reading"], expected);
        assert_eq!(report["control"]["contains_one"], false);
        assert_eq!(report["resolve"]["rounds_at_this_spread"], 3);
    }
}

#[test]
fn refuse_ambiguous_oversized_and_unrepresentable_measurements() {
    let valid = rounds(&[1.0; 3]);
    assert!(run(&rounds(&vec![1.0; 10_000]), &[]).status.success());
    let error = |text: &str, args: &[&str]| {
        let result = run(text, args);
        assert_eq!(result.status.code(), Some(2));
        assert!(result.stdout.is_empty());
        let message = String::from_utf8(result.stderr).unwrap();
        assert!(
            message.contains("paired_ratio:") && !message.contains("PRIVATE"),
            "{message}"
        );
    };
    for row in [
        r#"{"baseline":true,"candidate":1}"#,
        r#"{"candidate":0,"baseline":1}"#,
        r#"{"candidate":1,"baseline":-1}"#,
        r#"{"candidate":1,"baseline":1,"extra":2}"#,
        r#"{"baseline":1,"baseline":2,"candidate":1}"#,
        r#"{"baseline":1e300,"candidate":1e-300}"#,
        r#"{"candidate":1e300,"baseline":1e-300}"#,
        r#"{"candidate":1e400,"baseline":1}"#,
        "[1,2]",
    ] {
        error(&format!(r#"{{"rounds":[{row},{row},{row}]}}"#), &[]);
    }
    for text in [
        rounds(&[1.0; 2]),
        rounds(&vec![1.0; 10_001]),
        format!("{valid}{}", " ".repeat(4 * 1024 * 1024)),
        valid.replace("{\"rounds\":", "{\"rounds\":[],\"rounds\":"),
        "not JSON".to_owned(),
    ] {
        error(&text, &[]);
    }
    for flags in [
        ["--threshold", "0"],
        ["--resolve", "1"],
        ["--threshold", "NaN"],
    ] {
        error(&valid, &flags);
    }
}

#[test]
fn distinct_decimal_measurements_straddling_a_threshold_do_not_round_to_a_pass() {
    // Preserve these literals all the way to the tool's parser.
    let row = r#"{"baseline":1.0000000000000007,"candidate":1}"#;
    let result = run(
        &format!(r#"{{"rounds":[{row},{row},{row}]}}"#),
        &["--threshold", "1.0000000000000009"],
    );
    assert!(result.status.success(), "{result:?}");
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["threshold"]["reading"], "not_reached");
}
