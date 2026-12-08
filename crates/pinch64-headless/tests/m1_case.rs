// SPDX-License-Identifier: GPL-3.0-or-later

//! The M1 input, video and audio diagnostic against the real reference core.
//! Expected values come from cases/m1-input-video-audio/README.md, not from
//! runs. This file checks that the manifest carries exactly those values and
//! that the case passes every declared comparison.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;

fn case_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../cases/m1-input-video-audio")
}

fn manifest() -> Value {
    serde_json::from_str(&std::fs::read_to_string(case_dir().join("case.json")).unwrap()).unwrap()
}

fn readme() -> String {
    std::fs::read_to_string(case_dir().join("README.md")).unwrap()
}

fn cells(line: &str) -> Vec<&str> {
    line.split('|').map(str::trim).collect()
}

fn code(cell: &str) -> &str {
    cell.trim_matches('`')
}

/// The four response bytes the PIF returns for a controller state, as the
/// README's command-block section lays them out: `01 04 01 b0`, `b1 x y FE`.
fn response_words(input: &Value) -> (String, String) {
    let buttons = u16::try_from(input["buttons"].as_u64().unwrap()).unwrap();
    let x = i8::try_from(input["x"].as_i64().unwrap()).unwrap();
    let y = i8::try_from(input["y"].as_i64().unwrap()).unwrap();
    let [b0, b1] = buttons.to_be_bytes();
    (
        format!("0x010401{b0:02X}"),
        format!("0x{b1:02X}{:02X}{:02X}FE", x as u8, y as u8),
    )
}

#[test]
fn manifest_carries_exactly_the_reviewed_readme_expectations() {
    let readme = readme();
    let manifest = manifest();

    let mut registers = Vec::new();
    let mut memory = Vec::new();
    let mut samples = Vec::new();
    for line in readme.lines() {
        let cells = cells(line);
        if cells.len() < 5 {
            continue;
        }
        let gpr = cells[1]
            .split_once(' ')
            .and_then(|(name, _)| name.strip_prefix('r'))
            .and_then(|n| n.parse::<u64>().ok());
        if let Some(gpr) = gpr {
            registers.push(json!({"gpr": gpr, "value": code(cells[2])}));
        } else if cells[1].starts_with("`0x20")
            && cells[2].starts_with('`')
            && cells[2] != "`not written`"
        {
            let address = u32::from_str_radix(&code(cells[1])[2..], 16).unwrap();
            memory.push(json!({
                "physical": format!("0x{address:08X}"),
                "bytes": code(cells[2]),
            }));
        } else if cells.len() == 10 && (cells[1] == "1" || cells[1] == "2 and later") {
            samples.push((code(cells[7]).to_owned(), code(cells[8]).to_owned()));
        }
    }
    assert_eq!(registers.len(), 17);
    assert_eq!(memory.len(), 7);
    assert_eq!(manifest["expected"]["registers"], Value::Array(registers));
    assert_eq!(manifest["expected"]["memory"], Value::Array(memory));
    assert_eq!(manifest["expected"].get("retired"), None);

    assert_eq!(manifest["version"], 2);
    assert_eq!(
        manifest["initial_state"]["environment"],
        "m1-direct-test-load"
    );
    assert_eq!(manifest["initial_state"]["load_physical"], "0x00001000");
    assert_eq!(manifest["initial_state"]["entry_pc"], "0xFFFFFFFFA0001000");
    assert!(readme.contains("`0xFFFFFFFF_A0001288`. This happens exactly once"));
    assert_eq!(manifest["completion"]["stop_at_pc"], "0xFFFFFFFFA0001288");
    let program = manifest["content"]["sha256"].as_str().unwrap();
    assert!(readme.contains(&format!("`{program}`")));

    // Inputs: sample-1 state from retirement 0 and sample-2 state from the
    // README's change point, encoding the README's response words.
    let inputs = manifest["m1"]["controller_inputs"].as_array().unwrap();
    assert_eq!(inputs.len(), 2);
    assert_eq!(inputs[0]["retired"], 0);
    assert_eq!(inputs[1]["retired"], 100_000);
    assert!(readme.contains("sample-2 state at retirement **100,000**"));
    let encoded: Vec<_> = inputs.iter().map(response_words).collect();
    assert_eq!(encoded, samples);

    let video = &manifest["m1"]["video"];
    assert_eq!(
        (&video["width"], &video["height"]),
        (&json!(320), &json!(240))
    );
    assert!(readme.contains(&format!("`{}`", video["sha256"].as_str().unwrap())));
    assert!(readme.contains("(sample 2 colour) has SHA-256"));

    let audio = &manifest["m1"]["audio"];
    assert_eq!(audio["clocks_per_sample"], 1521);
    assert!(readme.contains("**1,521 VI clocks\nper sample**"));
    assert_eq!(audio["clock_hz"], 48_681_818);
    assert!(readme.contains("`clock_hz = 48681818`"));
    assert_eq!(audio["frames"], 1024);
    assert!(readme.contains("1,024 stereo frames, 4,096 bytes, SHA-256"));
    assert!(readme.contains(&format!("`{}`", audio["sha256"].as_str().unwrap())));
}

#[test]
fn case_passes_every_declared_device_comparison() {
    let output = Command::new(env!("CARGO_BIN_EXE_pinch64"))
        .args([
            "case",
            "run",
            "--format",
            "json",
            "--trace-from-retired",
            "100000",
            "--trace-budget",
            "1",
        ])
        .arg(case_dir().join("case.json"))
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let case = &report["cases"][0];
    assert_eq!(case["outcome"], "pass", "{case:#}");
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(case["completion"]["stop_reason"], "reached_pc");
    assert_eq!(case["completion"]["pc"], "0xFFFFFFFFA0001288");
    // The second controller input is due at the same boundary as trace start.
    assert_eq!(case["trace"][0]["retired"], 100_000);
    // 17 registers, 7 result words, video width/height/pixels and audio
    // capture/clock/rate/frames/samples.
    let comparisons = &case["comparisons"];
    assert_eq!(comparisons["expected"], 32);
    assert_eq!(comparisons["performed"], 32);
    assert_eq!(comparisons["passed"], 32);
    assert_eq!(comparisons["unavailable"], json!([]));
}
