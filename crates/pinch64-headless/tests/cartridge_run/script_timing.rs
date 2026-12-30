// SPDX-License-Identifier: GPL-3.0-or-later

//! Reuse a resolved route script without guessing which engine recorded it.

use super::state::refused;
use super::*;
use serde_json::json;

fn recording(image: &[u8]) -> (String, Value) {
    let script = format!(
        "program {}\nstart boot\n0 0x1000 0 0\n1 none\nend 3\n",
        sha256_hex(image)
    );
    let record = json!({
        "script_out": {"requests": 3, "written": true, "sha256": sha256_hex(script.as_bytes())},
        "timing": exact_timing(),
    });
    (script, record)
}

#[test]
fn the_same_script_can_run_on_another_engine_without_claiming_a_match() {
    let scratch = Scratch::new("script-timing");
    let image = green_image();
    let rom = scratch.file("green.z64", &image);
    let (script, record) = recording(&image);
    let input = scratch.file("play.script", script.as_bytes());
    let timing = scratch.file("play.json", record.to_string().as_bytes());
    let run = [
        "--fields",
        "2",
        "--input",
        input.to_str().unwrap(),
        "--input-digest",
    ];
    let recorded = ["--input-timing", timing.to_str().unwrap()];
    let mut delivered = None;
    for (engine, same) in [(&[][..], true), (&["--fast"][..], false)] {
        let args = [&run[..], engine].concat();
        let (output, mut bare) = run_json(&rom, &args);
        assert!(output.status.success(), "{bare}");
        assert_eq!(
            bare.as_object_mut().unwrap().remove("script_timing"),
            Some(Value::Null)
        );
        let (output, mut report) = run_json(&rom, &[&args[..], &recorded].concat());
        assert!(output.status.success(), "{report}");
        assert_eq!(
            report.as_object_mut().unwrap().remove("script_timing"),
            Some(json!({
                "recorded": exact_timing(), "requested_match": same, "effective_match": same
            }))
        );
        assert_eq!(report, bare);
        assert_eq!(
            report["input"]["script_sha256"],
            record["script_out"]["sha256"]
        );
        let digest = report["input_sha256"].as_str().unwrap();
        assert_eq!(delivered.get_or_insert_with(|| digest.to_owned()), digest);
    }
    let output = pinch64(
        &[
            &["cartridge", "run", "--fast"][..],
            &run,
            &recorded,
            &[rom.to_str().unwrap()],
        ]
        .concat(),
    );
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("Script requested timing differs"), "{text}");
    assert!(text.contains("Script effective timing differs"), "{text}");
}

#[test]
fn a_script_record_must_describe_these_bytes_and_a_known_timing_history() {
    let scratch = Scratch::new("script-record");
    let image = green_image();
    let rom = scratch.file("green.z64", &image);
    let (script, mut record) = recording(&image);
    let input = scratch.file("play.script", script.as_bytes());
    let check = |text: &str, reason: &str| {
        let timing = scratch.file("play.json", text.as_bytes());
        let args = [
            "--fields",
            "2",
            "--input",
            input.to_str().unwrap(),
            "--input-timing",
            timing.to_str().unwrap(),
        ];
        refused(&rom, &args, "input", reason);
    };
    let original = record.to_string();
    // A comment leaves the delivered ports unchanged, but the script now has a different identity.
    std::fs::write(&input, format!("# changed\n{script}")).unwrap();
    check(&original, "script SHA-256");
    std::fs::write(&input, script).unwrap();
    check(
        &original.replace("\"written\":true", "\"written\":false"),
        "script",
    );
    check(
        &original.replace("\"requests\":3", "\"requests\":4"),
        "script",
    );
    check(
        &original.replace("\"schema\":1", "\"schema\":1,\"schema\":1"),
        "malformed",
    );
    check(
        &json!([record["timing"], record["script_out"]]).to_string(),
        "malformed",
    );
    check(&" ".repeat(16 * 1024 + 1), "read limit");
    record["timing"]["requested"] = fast_profile();
    record["timing"]["requested"]["costs"]["line_fill_ticks"] = json!(45);
    check(&record.to_string(), "timing profile");
}

#[test]
fn a_script_record_compares_the_actual_interval_even_after_a_restore() {
    let scratch = Scratch::new("script-restore");
    let image = green_image();
    let rom = scratch.file("green.z64", &image);
    let (script, mut record) = recording(&image);
    let input = scratch.file("play.script", script.as_bytes());
    let state = scratch.0.join("saved.state");
    let out = format!("1={}", state.display());
    let run = ["--fields", "3", "--input", input.to_str().unwrap()];
    let (output, baseline) = run_json(&rom, &[&run[..], &["--fast", "--state-out", &out]].concat());
    assert!(output.status.success(), "{baseline}");
    assert_eq!(baseline["timing"]["effective"][1]["request"], 0);
    record["timing"] = baseline["timing"].clone();
    let timing = scratch.file("play.json", record.to_string().as_bytes());
    let replay = [&run[..], &["--input-timing", timing.to_str().unwrap()]].concat();
    let resume = ["--state", state.to_str().unwrap()];
    for (engine, same) in [(&["--fast"][..], true), (&[][..], false)] {
        let (output, report) = run_json(&rom, &[&replay[..], &resume, engine].concat());
        assert!(output.status.success(), "{report}");
        assert_eq!(report["timing"]["effective"][0]["profile"], fast_profile());
        assert_eq!(report["script_timing"]["effective_match"], same);
        assert_eq!(report["script_timing"]["requested_match"], same);
    }
    // Same engine and ports, but the recorded switch is a tick late.
    let tick = &mut record["timing"]["effective"][1]["ticks"];
    *tick = json!(tick.as_u64().unwrap() + 1);
    std::fs::write(&timing, record.to_string()).unwrap();
    let (output, report) = run_json(&rom, &[&replay[..], &["--fast"]].concat());
    assert!(output.status.success(), "{report}");
    assert_eq!(report["state_digest"], baseline["state_digest"]);
    assert_eq!(report["script_timing"]["requested_match"], true);
    assert_eq!(report["script_timing"]["effective_match"], false);
}

/// A later switch should not count for a replay that ends just before
/// that request. The two requested profiles still differ in both cases.
#[test]
fn a_script_prefix_compares_only_the_switches_it_reaches() {
    let scratch = Scratch::new("script-prefix");
    let image = green_image();
    let rom = scratch.file("green.z64", &image);
    let (script, mut record) = recording(&image);
    record["timing"]["requested"] = fast_profile();
    record["timing"]["effective"].as_array_mut().unwrap().push(
        json!({"event": "switch", "request": 2, "ticks": 7_000_000, "profile": fast_profile()}),
    );
    let input = scratch.file("play.script", script.as_bytes());
    let timing = scratch.file("play.json", record.to_string().as_bytes());
    let options = [
        "--input",
        input.to_str().unwrap(),
        "--input-timing",
        timing.to_str().unwrap(),
    ];
    for (fields, same) in [("2", true), ("3", false)] {
        let (output, report) = run_json(&rom, &[&options[..], &["--fields", fields]].concat());
        assert!(output.status.success(), "{report}");
        assert_eq!(report["script_timing"]["requested_match"], false);
        assert_eq!(report["script_timing"]["effective_match"], same);
    }
    refused(
        &rom,
        &[
            &options[..],
            &["--fields", "3", "--save-out", timing.to_str().unwrap()],
        ]
        .concat(),
        "output_paths",
        "--input-timing and --save-out both name",
    );
    assert_eq!(
        std::fs::read_to_string(&timing).unwrap(),
        record.to_string()
    );
}
