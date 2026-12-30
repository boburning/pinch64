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

// Hash the documented big-endian regions independently of guest execution,
// the renderer and the manifest. Check both colour changes.
#[test]
fn framebuffer_digests_follow_the_region_table() {
    use sha2::{Digest, Sha256};

    for (top_left, expected) in [
        (
            0x8801_u16,
            "9e326959ae9fa641ca16464729dab800717f12c58de7c4353a0207c2572a5df4",
        ),
        (
            0x4021,
            "e96a077b5e7b7dedf2d371a5466f1ddba1f01f7c7283761756c75e2b70af0acd",
        ),
    ] {
        let mut hash = Sha256::new();
        for [left, right] in [[top_left, 0xf801], [0x07c1, 0x003f]] {
            let mut row = left.to_be_bytes().repeat(160);
            row.extend(right.to_be_bytes().repeat(160));
            for _ in 0..120 {
                hash.update(&row);
            }
        }
        let actual: String = hash
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(actual, expected);
    }
}

#[test]
fn manifest_preserves_the_reviewed_expectations() {
    let manifest = manifest();

    // Independently derived values from the fixture README's "Expected
    // observations" and "Input sequence" sections. Keep their derivation and
    // source provenance there; Markdown layout and prose are not the contract.
    assert_eq!(
        manifest["expected"],
        json!({
            "registers": [
                {"gpr": 2, "value": "0x0000000001040140"},
                {"gpr": 3, "value": "0x0000000021007FFE"},
                {"gpr": 8, "value": "0x000000000000600D"},
                {"gpr": 9, "value": "0x0000000000000002"},
                {"gpr": 10, "value": "0xFFFFFFFFC0000000"},
                {"gpr": 11, "value": "0x0000000007C107C1"},
                {"gpr": 12, "value": "0x00000000003F003F"},
                {"gpr": 13, "value": "0x0000000007C107C1"},
                {"gpr": 14, "value": "0x00000000003F003F"},
                {"gpr": 15, "value": "0x0000000000000000"},
                {"gpr": 16, "value": "0x0000000000000002"},
                {"gpr": 17, "value": "0xFFFFFFFFA4400000"},
                {"gpr": 18, "value": "0xFFFFFFFFA4500000"},
                {"gpr": 19, "value": "0xFFFFFFFFA4800000"},
                {"gpr": 20, "value": "0x000000001FC007C0"},
                {"gpr": 21, "value": "0xFFFFFFFFA0002000"},
                {"gpr": 24, "value": "0x0000000040214021"}
            ],
            "memory": [
                {"physical": "0x00002000", "bytes": "01 04 01 88"},
                {"physical": "0x00002004", "bytes": "00 20 F0 FE"},
                {"physical": "0x00002008", "bytes": "01 04 01 40"},
                {"physical": "0x0000200C", "bytes": "21 00 7F FE"},
                {"physical": "0x00002010", "bytes": "00 00 88 01"},
                {"physical": "0x00002018", "bytes": "00 00 40 21"},
                {"physical": "0x00002020", "bytes": "00 00 60 0D"}
            ]
        })
    );

    assert_eq!(manifest["version"], 2);
    assert_eq!(
        manifest["initial_state"]["environment"],
        "m1-direct-test-load"
    );
    assert_eq!(manifest["initial_state"]["load_physical"], "0x00001000");
    assert_eq!(manifest["initial_state"]["entry_pc"], "0xFFFFFFFFA0001000");
    assert_eq!(manifest["completion"]["stop_at_pc"], "0xFFFFFFFFA0001288");
    assert_eq!(
        manifest["content"]["sha256"],
        "7666cb24626b25b80eff4ce7c6c172fe33a4c1d123d295f0fa9076ddb6f53040"
    );
    assert_eq!(
        manifest["m1"],
        json!({
            "controller_inputs": [
                {"retired": 0, "buttons": 0x8800, "x": 32, "y": -16},
                {"retired": 100_000, "buttons": 0x4021, "x": 0, "y": 127}
            ],
            "video": {
                "width": 320,
                "height": 240,
                "sha256": "e96a077b5e7b7dedf2d371a5466f1ddba1f01f7c7283761756c75e2b70af0acd"
            },
            "audio": {
                "clock_hz": 48_681_818,
                "clocks_per_sample": 1521,
                "frames": 1024,
                "sha256": "97382d587f8396eab61ddcb5929ba6bc4661f38960913d25d3c05f1c6356bf02"
            }
        })
    );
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
