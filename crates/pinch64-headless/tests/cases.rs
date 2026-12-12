// SPDX-License-Identifier: GPL-3.0-or-later

//! End-to-end checks of `pinch64 case run` against the real reference core.
//! Expected values come from cases/m0-integer-seed/README.md, not from runs.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const SEED: &str = "m0-integer-seed";

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn seed_manifest() -> PathBuf {
    repo().join("cases/m0-integer-seed/case.json")
}

fn control_manifest() -> PathBuf {
    repo().join("cases/m0-integer-seed/mismatch-control.json")
}

fn run(args: &[&str], manifests: &[&Path]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pinch64"))
        .args(["case", "run", "--format", "json"])
        .args(args)
        .args(manifests)
        .output()
        .unwrap()
}

fn json_report(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).expect("stdout is one JSON result document")
}

fn only_case(report: &Value) -> &Value {
    let cases = report["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 1);
    &cases[0]
}

/// A scratch directory holding a modified copy of the seed manifest.
fn variant(name: &str, edit: impl FnOnce(&mut Value)) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(
        repo().join("cases/m0-integer-seed/program.bin"),
        dir.join("program.bin"),
    )
    .unwrap();
    let mut manifest: Value =
        serde_json::from_str(&std::fs::read_to_string(seed_manifest()).unwrap()).unwrap();
    edit(&mut manifest);
    let path = dir.join("case.json");
    std::fs::write(&path, serde_json::to_string_pretty(&manifest).unwrap()).unwrap();
    path
}

#[test]
fn seed_case_passes_with_every_declared_comparison() {
    let output = run(&[], &[&seed_manifest()]);
    assert_eq!(output.status.code(), Some(0));
    let report = json_report(&output);
    assert_eq!(report["format"], "pinch64-result");
    assert_eq!(report["version"], 1);
    let case = only_case(&report);
    assert_eq!(case["case"], SEED);
    assert_eq!(case["outcome"], "pass");
    assert_eq!(case["reason"], Value::Null);
    assert_eq!(case["expectation_basis"], "documentation-derived");
    assert_eq!(
        case["backend"],
        json!({"requested": "reference", "executed": "reference", "fallback": false})
    );
    assert_eq!(case["completion"]["stop_reason"], "reached_pc");
    assert_eq!(case["completion"]["pc"], "0xFFFFFFFFA0001084");
    assert_eq!(case["completion"]["retired"], 69);
    // 69 retired, 21 GPRs (r0, r2-r20, r23) and four result words.
    let comparisons = &case["comparisons"];
    assert_eq!(comparisons["expected"], 26);
    assert_eq!(comparisons["performed"], 26);
    assert_eq!(comparisons["passed"], 26);
    assert_eq!(comparisons["failed"], 0);
    assert_eq!(comparisons["unavailable"], json!([]));
    assert_eq!(
        report["summary"],
        json!({"selected": 1, "pass": 1, "fail": 0, "skip": 0,
               "unsupported": 0, "timed_out": 0, "error": 0})
    );
}

#[test]
fn deliberate_mismatch_fails_precisely_with_a_reproducible_command() {
    let output = run(&[], &[&control_manifest()]);
    assert_eq!(output.status.code(), Some(1));
    let case = only_case(&json_report(&output)).clone();
    assert_eq!(case["outcome"], "fail");
    assert_eq!(case["completion"]["stop_reason"], "reached_pc");
    assert_eq!(case["comparisons"]["performed"], 26);
    assert_eq!(case["comparisons"]["failed"], 1);
    assert_eq!(
        case["comparisons"]["first_mismatch"],
        json!({"field": "gpr.r10", "expected": "0x0000000000000038",
               "actual": "0x0000000000000037", "pc": "0xFFFFFFFFA0001084", "retired": 69})
    );
    let reproduce = case["reproduce"].as_str().unwrap();
    assert!(reproduce.starts_with("pinch64 case run "));
    assert!(reproduce.ends_with("mismatch-control.json"));

    let text = Command::new(env!("CARGO_BIN_EXE_pinch64"))
        .args(["case", "run"])
        .arg(control_manifest())
        .output()
        .unwrap();
    assert_eq!(text.status.code(), Some(1));
    let text = String::from_utf8(text.stdout).unwrap();
    assert!(text.contains(
        "first mismatch: gpr.r10 expected 0x0000000000000038 actual 0x0000000000000037 \
         at pc 0xFFFFFFFFA0001084 retired 69"
    ));
    assert!(text.contains("reproduce: pinch64 case run "));
}

#[test]
fn instruction_budget_boundary_separates_pass_from_timed_out() {
    let exact = run(&["--instruction-budget", "69"], &[&seed_manifest()]);
    assert_eq!(exact.status.code(), Some(0));
    let case = only_case(&json_report(&exact)).clone();
    assert_eq!(case["outcome"], "pass");
    assert_eq!(
        case["budgets"]["instructions"],
        json!({"limit": 69, "used": 69, "exhausted": false})
    );

    let short = run(&["--instruction-budget", "68"], &[&seed_manifest()]);
    assert_eq!(short.status.code(), Some(1));
    let case = only_case(&json_report(&short)).clone();
    assert_eq!(case["outcome"], "timed_out");
    assert_eq!(case["completion"]["reached"], false);
    assert_eq!(case["completion"]["stop_reason"], "budget_exhausted");
    assert_eq!(case["completion"]["pc"], "0xFFFFFFFFA0001080");
    assert_eq!(case["completion"]["retired"], 68);
    assert_eq!(
        case["budgets"]["instructions"],
        json!({"limit": 68, "used": 68, "exhausted": true})
    );
    assert_eq!(case["comparisons"]["expected"], 26);
    assert_eq!(case["comparisons"]["performed"], 0);
    let reproduce = case["reproduce"].as_str().unwrap();
    assert!(reproduce.starts_with("pinch64 case run --instruction-budget=68 -- "));
    assert!(reproduce.ends_with("case.json"));
}

#[test]
fn trace_truncation_is_reported_without_negating_a_pass() {
    let truncated = run(&["--trace-budget", "10"], &[&seed_manifest()]);
    assert_eq!(truncated.status.code(), Some(0));
    let case = only_case(&json_report(&truncated)).clone();
    assert_eq!(case["outcome"], "pass");
    assert_eq!(
        case["budgets"]["trace"],
        json!({"limit": 10, "recorded": 10, "dropped": 59, "truncated": true})
    );
    // Program layout: five set-up instructions, then the loop body at 0x1014.
    // Entry 8 is the BNE delay slot; entry 9 is the taken branch's target.
    let pcs: Vec<&str> = case["trace"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["pc"].as_str().unwrap())
        .collect();
    assert_eq!(
        pcs,
        [
            "0xFFFFFFFFA0001000",
            "0xFFFFFFFFA0001004",
            "0xFFFFFFFFA0001008",
            "0xFFFFFFFFA000100C",
            "0xFFFFFFFFA0001010",
            "0xFFFFFFFFA0001014",
            "0xFFFFFFFFA0001018",
            "0xFFFFFFFFA000101C",
            "0xFFFFFFFFA0001020",
            "0xFFFFFFFFA0001014",
        ]
    );
    assert_eq!(case["trace"][9]["retired"], 9);

    let complete = run(&["--trace-budget", "69"], &[&seed_manifest()]);
    let case = only_case(&json_report(&complete)).clone();
    assert_eq!(case["outcome"], "pass");
    assert_eq!(case["budgets"]["trace"]["truncated"], false);
    assert_eq!(case["trace"][68]["pc"], "0xFFFFFFFFA0001080");

    // Tracing drives execution in single-instruction requests; the outcome
    // must not depend on it at a budget boundary either.
    let short = run(
        &["--trace-budget", "3", "--instruction-budget", "68"],
        &[&seed_manifest()],
    );
    let case = only_case(&json_report(&short)).clone();
    assert_eq!(case["outcome"], "timed_out");
    assert_eq!(case["completion"]["retired"], 68);
}

#[test]
fn late_trace_preserves_comparison_and_completion() {
    let output = run(
        &["--trace-budget", "1", "--trace-from-retired", "67"],
        &[&control_manifest()],
    );
    assert_eq!(output.status.code(), Some(1));
    let report = json_report(&output);
    let case = only_case(&report);
    assert_eq!(case["outcome"], "fail");
    assert_eq!(case["comparisons"]["first_mismatch"]["field"], "gpr.r10");
    assert_eq!(case["completion"]["retired"], 69);
    assert_eq!(
        case["budgets"]["trace"],
        json!({"limit": 1, "from_retired": 67, "recorded": 1, "dropped": 1, "truncated": true})
    );
    assert_eq!(
        case["trace"],
        json!([{"retired": 67, "pc": "0xFFFFFFFFA000107C"}])
    );
    assert!(
        case["reproduce"]
            .as_str()
            .unwrap()
            .contains("--trace-budget=1 --trace-from-retired=67 -- ")
    );

    let output = run(
        &["--trace-budget", "3", "--trace-from-retired", "69"],
        &[&seed_manifest()],
    );
    assert_eq!(output.status.code(), Some(0));
    let report = json_report(&output);
    let case = only_case(&report);
    assert_eq!(case["trace"], json!([]));
    assert_eq!(
        case["budgets"]["trace"],
        json!({"limit": 3, "from_retired": 69, "recorded": 0, "dropped": 0, "truncated": false})
    );

    for options in [
        &["--trace-from-retired", "1"][..],
        &["--trace-from-retired", "1", "--trace-budget", "0"][..],
    ] {
        assert_eq!(run(options, &[&seed_manifest()]).status.code(), Some(2));
    }
}

#[test]
fn aggregate_reports_skips_and_every_non_pass_in_the_denominator() {
    let output = run(&["--skip", SEED], &[&seed_manifest(), &control_manifest()]);
    assert_eq!(output.status.code(), Some(1));
    let report = json_report(&output);
    let skipped = &report["cases"][0];
    assert_eq!(skipped["outcome"], "skip");
    assert_eq!(skipped["case"], SEED);
    // A skip keeps the declarations it did not exercise, and runs nothing.
    assert_eq!(skipped["backend"]["requested"], "reference");
    assert_eq!(skipped["backend"]["executed"], Value::Null);
    assert_eq!(
        skipped["completion"]["declared_stop_pc"],
        "0xFFFFFFFFA0001084"
    );
    assert_eq!(skipped["completion"]["stop_reason"], Value::Null);
    assert_eq!(skipped["comparisons"]["expected"], 26);
    assert_eq!(skipped["comparisons"]["performed"], 0);
    assert_eq!(skipped["budgets"]["instructions"]["limit"], 1000);
    assert_eq!(skipped["budgets"]["instructions"]["used"], 0);
    assert!(
        skipped["reproduce"]
            .as_str()
            .unwrap()
            .starts_with("pinch64 case run --skip=m0-integer-seed -- ")
    );
    assert_eq!(report["cases"][1]["outcome"], "fail");
    assert_eq!(
        report["summary"],
        json!({"selected": 2, "pass": 0, "fail": 1, "skip": 1,
               "unsupported": 0, "timed_out": 0, "error": 0})
    );

    let skip_only = run(&["--skip", SEED], &[&seed_manifest()]);
    assert_eq!(
        skip_only.status.code(),
        Some(1),
        "a skip alone establishes nothing"
    );
}

#[test]
fn missing_backend_or_capability_is_unsupported_without_execution() {
    let jit = variant("requires-jit", |m| {
        m["requires"]["backend"] = json!("cranelift-jit")
    });
    let output = run(&[], &[&jit]);
    assert_eq!(output.status.code(), Some(1));
    let case = only_case(&json_report(&output)).clone();
    assert_eq!(case["outcome"], "unsupported");
    assert_eq!(case["backend"]["requested"], "cranelift-jit");
    assert_eq!(case["backend"]["executed"], Value::Null);
    assert_eq!(case["comparisons"]["performed"], 0);

    let rdp = variant("requires-rdp", |m| {
        m["requires"]["capabilities"]
            .as_array_mut()
            .unwrap()
            .push(json!("renderer.parallel-rdp"))
    });
    let case = only_case(&json_report(&run(&[], &[&rdp]))).clone();
    assert_eq!(case["outcome"], "unsupported");
    assert_eq!(
        case["missing_capabilities"],
        json!(["renderer.parallel-rdp"])
    );
    assert_eq!(case["backend"]["executed"], Value::Null);
}

#[test]
fn portable_case_uses_its_selected_rdram_window_and_capability() {
    let portable = variant("portable-ram", |m| {
        m["initial_state"]["environment"] = json!("m1-direct-test-load");
        m["requires"]["capabilities"] = json!(["environment.m1-direct-test-load"]);
        m["expected"]["memory"]
            .as_array_mut()
            .unwrap()
            .push(json!({"physical": "0x003ffffc", "bytes": "00000000"}));
    });
    let output = run(&[], &[&portable]);
    let result = json_report(&output);
    assert!(output.status.success());
    assert_eq!(only_case(&result)["comparisons"]["passed"], 27);

    let mismatched = variant("wrong-ram-capability", |m| {
        m["requires"]["capabilities"] = json!(["environment.m1-direct-test-load"]);
    });
    let output = run(&[], &[&mismatched]);
    assert_eq!(output.status.code(), Some(1));
    let result = json_report(&output);
    assert_eq!(only_case(&result)["outcome"], "unsupported");
    assert_eq!(only_case(&result)["backend"]["executed"], Value::Null);
}

#[test]
fn device_cases_reject_unreached_input_and_unavailable_media() {
    let later_input = variant("portable-unreached-input", |m| {
        m["version"] = json!(2);
        m["initial_state"]["environment"] = json!("m1-direct-test-load");
        m["requires"]["capabilities"] = json!(["m1.si-controller"]);
        m["m1"] = json!({"controller_inputs":[{"retired": 70, "buttons": 0, "x": 0, "y": 0}]});
    });
    let output = run(&[], &[&later_input]);
    assert_eq!(output.status.code(), Some(1));
    let result = json_report(&output);
    let case = only_case(&result);
    assert_eq!(case["outcome"], "error");
    assert_eq!(case["comparisons"]["performed"], 0);
    assert!(
        case["reason"]
            .as_str()
            .unwrap()
            .contains("required controller input")
    );

    let no_video = variant("portable-no-scanout", |m| {
        m["version"] = json!(2);
        m["initial_state"]["environment"] = json!("m1-direct-test-load");
        m["requires"]["capabilities"] = json!(["m1.vi-rgba5551"]);
        m["m1"] = json!({
            "controller_inputs":[{"retired": 0, "buttons": 0, "x": 0, "y": 0}],
            "video":{"width":1,"height":1,"rgba5551_be":"0001"}
        });
    });
    let output = run(&[], &[&no_video]);
    assert_eq!(output.status.code(), Some(1));
    let result = json_report(&output);
    let case = only_case(&result);
    assert_eq!(case["outcome"], "unsupported");
    assert_eq!(
        case["comparisons"]["unavailable"],
        json!(["video.width", "video.height", "video.rgba5551_be"])
    );
}

#[test]
fn incomplete_audio_is_a_counted_comparison_failure() {
    let mut words: Vec<u32> = vec![
        0x3c10_a450, // lui s0, AI base
        0x3408_0001, // ori t0, zero, 1
        0xae08_0008, // sw t0, AI_CONTROL
        0x3409_0008, // ori t1, zero, 8
        0xae09_0004, // sw t1, AI_LENGTH
    ];
    words.extend([0; 8]); // Allow the two stereo frames to complete.
    words.extend([
        0xae08_0010, // sw t0, AI_DACRATE (change rate)
        0xae09_0004, // sw t1, AI_LENGTH
    ]);
    words.extend([0; 10]);
    let program: Vec<_> = words.iter().flat_map(|word| word.to_be_bytes()).collect();
    let path = variant("incomplete-audio", |m| {
        m["version"] = json!(2);
        m["initial_state"]["environment"] = json!("m1-direct-test-load");
        m["requires"]["capabilities"] = json!(["m1.ai-pcm"]);
        m["content"]["sha256"] = json!(sha256_hex(&program));
        m["completion"]["stop_at_pc"] = json!("0xFFFFFFFFA0001064");
        m["expected"] = json!({"registers": [], "memory": []});
        m["m1"] = json!({
            "audio": {"clock_hz": 48_681_818, "clocks_per_sample": 1, "samples": [[0,0],[0,0]]}
        });
    });
    std::fs::write(path.with_file_name("program.bin"), program).unwrap();
    let output = run(&[], &[&path]);
    assert_eq!(output.status.code(), Some(1));
    let result = json_report(&output);
    let case = only_case(&result);
    assert_eq!(case["outcome"], "fail");
    assert_eq!(case["comparisons"]["expected"], 5);
    assert_eq!(case["comparisons"]["performed"], 5);
    assert_eq!(case["comparisons"]["passed"], 4);
    assert_eq!(case["comparisons"]["failed"], 1);
    assert_eq!(
        case["comparisons"]["first_mismatch"]["field"],
        "audio.capture"
    );
}

#[test]
fn unavailable_observation_is_unsupported_not_pass() {
    // Physical 0x4000 lies outside the implemented 16 KiB RAM window.
    let outside = variant("outside-ram", |m| {
        m["expected"]["memory"]
            .as_array_mut()
            .unwrap()
            .push(json!({"physical": "0x00004000", "bytes": "00"}))
    });
    let case = only_case(&json_report(&run(&[], &[&outside]))).clone();
    assert_eq!(case["outcome"], "unsupported");
    assert_eq!(case["comparisons"]["expected"], 27);
    assert_eq!(case["comparisons"]["performed"], 26);
    assert_eq!(
        case["comparisons"]["unavailable"],
        json!(["memory.0x00004000"])
    );
}

#[test]
fn malformed_incompatible_or_empty_cases_are_errors() {
    type Edit = Box<dyn FnOnce(&mut Value)>;
    let cases: [(&str, Edit, &str); 6] = [
        (
            "future-version",
            Box::new(|m| m["version"] = json!(3)),
            "unsupported pinch64-case version 3",
        ),
        (
            "other-format",
            Box::new(|m| m["format"] = json!("other-case")),
            "unknown case format",
        ),
        (
            "unknown-field",
            Box::new(|m| m["tolerance"] = json!(1)),
            "unknown field `tolerance`",
        ),
        (
            "empty-expectations",
            Box::new(|m| m["expected"] = json!({})),
            "empty comparison set",
        ),
        (
            "content-mismatch",
            Box::new(|m| m["content"]["sha256"] = json!("00".repeat(32))),
            "content identity mismatch",
        ),
        (
            "escaping-path",
            Box::new(|m| m["content"]["program"] = json!("../case-escape.bin")),
            "relative path inside the manifest directory",
        ),
    ];
    for (name, edit, message) in cases {
        let path = variant(name, edit);
        let output = run(&[], &[&path]);
        assert_eq!(output.status.code(), Some(1), "{name}");
        let case = only_case(&json_report(&output)).clone();
        assert_eq!(case["outcome"], "error", "{name}");
        assert!(
            case["reason"].as_str().unwrap().contains(message),
            "{name}: {}",
            case["reason"]
        );
        assert_eq!(case["backend"]["executed"], Value::Null, "{name}");
    }

    let missing = run(&[], &[Path::new("no-such-case.json")]);
    assert_eq!(only_case(&json_report(&missing))["outcome"], "error");
}

#[test]
fn guest_exception_before_completion_fails_and_missing_coverage_is_unsupported() {
    // LUI/ORI form KSEG1 0xA0002001; the LW faults on the unaligned word access.
    // A SYSCALL word stands in for an instruction outside the reference subset.
    for (name, words, outcome, stop) in [
        (
            "address-error",
            [0x3c08_a000u32, 0x3508_2001, 0x8d09_0000],
            "fail",
            "address_error",
        ),
        (
            "unsupported-instruction",
            [0x3c08_a000, 0x3508_2000, 0x0000_000c],
            "unsupported",
            "unsupported_instruction",
        ),
    ] {
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_be_bytes()).collect();
        let path = variant(name, |m| {
            m["expected"] = json!({"registers": [{"gpr": 8, "value": "0xFFFFFFFFA0002000"}]});
            m["completion"]["stop_at_pc"] = json!("0xFFFFFFFFA000100C");
        });
        std::fs::write(path.with_file_name("program.bin"), &bytes).unwrap();
        let digest = sha256_hex(&bytes);
        let mut manifest: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        manifest["content"]["sha256"] = json!(digest);
        std::fs::write(&path, manifest.to_string()).unwrap();

        let case = only_case(&json_report(&run(&[], &[&path]))).clone();
        assert_eq!(case["outcome"], outcome, "{name}");
        assert_eq!(case["completion"]["stop_reason"], stop, "{name}");
        assert_eq!(case["completion"]["pc"], "0xFFFFFFFFA0001008", "{name}");
        assert_eq!(case["completion"]["retired"], 2, "{name}");
        assert_eq!(case["comparisons"]["performed"], 0, "{name}");
    }
}

/// A scratch case directory with the seed program and a manifest given as text.
fn raw_variant(name: &str, text: &str) -> PathBuf {
    let path = variant(name, |_| {});
    std::fs::write(&path, text).unwrap();
    path
}

fn seed_text() -> String {
    let manifest: Value =
        serde_json::from_str(&std::fs::read_to_string(seed_manifest()).unwrap()).unwrap();
    serde_json::to_string_pretty(&manifest).unwrap()
}

fn expect_error(path: &Path, message: &str) {
    let output = run(&[], &[path]);
    assert_eq!(output.status.code(), Some(1), "{}", path.display());
    let case = only_case(&json_report(&output)).clone();
    assert_eq!(case["outcome"], "error", "{}", path.display());
    let reason = case["reason"].as_str().unwrap();
    assert!(reason.contains(message), "{}: {reason}", path.display());
    assert_eq!(case["backend"]["executed"], Value::Null);
}

#[test]
fn duplicate_members_and_positional_structures_are_rejected() {
    let seed = seed_text();
    for (name, from, to) in [
        // The last duplicate would otherwise win and hide the first declaration.
        (
            "duplicate-retired",
            r#""retired": 69"#,
            r#""retired": 68, "retired": 69"#,
        ),
        (
            "duplicate-version",
            r#""version": 1"#,
            r#""version": 2, "version": 1"#,
        ),
        (
            "duplicate-nested",
            r#""gpr": 10,"#,
            r#""gpr": 11, "gpr": 10,"#,
        ),
    ] {
        assert_eq!(seed.matches(from).count(), 1, "{name}");
        expect_error(
            &raw_variant(name, &seed.replacen(from, to, 1)),
            "duplicate member",
        );
    }

    type Edit = Box<dyn FnOnce(&mut Value)>;
    let cases: [(&str, Edit, &str); 11] = [
        (
            "comparison-name",
            Box::new(|m| m["comparison"] = json!("Exact")),
            "unknown comparison policy \"Exact\"",
        ),
        (
            "comparison-object",
            Box::new(|m| m["comparison"] = json!({"exact": null})),
            "invalid type: map, expected a string",
        ),
        (
            "basis-object",
            Box::new(|m| m["origin"]["expectation_basis"] = json!({"documentation-derived": null})),
            "invalid type: map, expected a string",
        ),
        (
            "environment-object",
            Box::new(|m| m["initial_state"]["environment"] = json!({"m0-direct-test-load": null})),
            "invalid type: map, expected a string",
        ),
        (
            // Absent means no retired check; null must not silently mean absent.
            "null-retired",
            Box::new(|m| m["expected"]["retired"] = json!(null)),
            "invalid type: null",
        ),
        (
            "edge-separator",
            Box::new(|m| m["expected"]["registers"][9]["value"] = json!("0x_37_")),
            "expected 0x-prefixed 64-bit hex",
        ),
        (
            "positional-expected",
            Box::new(|m| m["expected"] = json!([69])),
            "expected must be a JSON object",
        ),
        (
            "positional-register",
            Box::new(|m| m["expected"]["registers"][9] = json!([10, "0x0000000000000037"])),
            "expected.registers[9] must be a JSON object",
        ),
        (
            "positional-completion",
            Box::new(|m| m["completion"] = json!(["0xFFFFFFFFA0001084", 1000])),
            "completion must be a JSON object",
        ),
        (
            "signed-hex",
            Box::new(|m| m["expected"]["registers"][9]["value"] = json!("0x+37")),
            "expected 0x-prefixed 64-bit hex",
        ),
        (
            "signed-bytes",
            Box::new(|m| m["expected"]["memory"][0]["bytes"] = json!("+0 00 00 37")),
            "must be hex byte pairs",
        ),
    ];
    for (name, edit, message) in cases {
        expect_error(&variant(name, edit), message);
    }
}

#[test]
fn reaching_the_stop_without_guest_work_is_not_coverage() {
    // Completion declared at the entry point needs no instruction at all.
    let at_entry = variant("stop-at-entry", |m| {
        m["completion"]["stop_at_pc"] = json!("0xFFFFFFFFA0001000");
        m["expected"] = json!({"retired": 0});
    });
    for budget in [None, Some("0")] {
        let args: Vec<&str> = budget
            .map(|b| vec!["--instruction-budget", b])
            .unwrap_or_default();
        let output = run(&args, &[&at_entry]);
        assert_eq!(output.status.code(), Some(1), "{budget:?}");
        let case = only_case(&json_report(&output)).clone();
        assert_eq!(case["outcome"], "error", "{budget:?}");
        assert!(
            case["reason"]
                .as_str()
                .unwrap()
                .contains("before any guest instruction was attempted")
        );
        assert_eq!(case["backend"]["executed"], Value::Null);
        assert_eq!(case["completion"]["reached"], true);
        assert_eq!(case["completion"]["retired"], 0);
        assert_eq!(case["comparisons"]["performed"], 0);
    }

    // A zero budget on an ordinary case stops before the first instruction.
    let case = only_case(&json_report(&run(
        &["--instruction-budget", "0"],
        &[&seed_manifest()],
    )))
    .clone();
    assert_eq!(case["outcome"], "timed_out");
    assert_eq!(case["backend"]["executed"], Value::Null);
    assert_eq!(case["completion"]["retired"], 0);

    // A first instruction that the backend attempted and could not cover is work.
    let bytes = 0x0000_000cu32.to_be_bytes();
    let path = variant("first-instruction-unsupported", |m| {
        m["content"]["sha256"] = json!(sha256_hex(&bytes));
        m["completion"]["stop_at_pc"] = json!("0xFFFFFFFFA0001004");
    });
    std::fs::write(path.with_file_name("program.bin"), bytes).unwrap();
    let case = only_case(&json_report(&run(&[], &[&path]))).clone();
    assert_eq!(case["outcome"], "unsupported");
    assert_eq!(case["backend"]["executed"], "reference");
    assert_eq!(case["completion"]["stop_reason"], "unsupported_instruction");
    assert_eq!(case["completion"]["retired"], 0);
}

#[test]
fn inputs_are_read_within_bounds_and_one_byte_over_is_an_error() {
    const LIMIT: usize = 1 << 20;
    // Trailing JSON whitespace pads the seed manifest to exactly the limit.
    let mut text = seed_text();
    text.push_str(&" ".repeat(LIMIT - text.len()));
    let at_limit = raw_variant("manifest-at-limit", &text);
    let output = run(&[], &[&at_limit]);
    assert_eq!(only_case(&json_report(&output))["outcome"], "pass");
    text.push(' ');
    expect_error(
        &raw_variant("manifest-over-limit", &text),
        "exceeds this command's 1048576-byte read limit",
    );

    // A program at the read limit is admitted and then rejected by the loader,
    // which owns the guest environment's capacity.
    for (name, size, message) in [
        ("program-at-limit", LIMIT, "test loader rejected the case"),
        (
            "program-over-limit",
            LIMIT + 1,
            "exceeds this command's 1048576-byte read limit",
        ),
    ] {
        let bytes = vec![0u8; size];
        let path = variant(name, |m| m["content"]["sha256"] = json!(sha256_hex(&bytes)));
        std::fs::write(path.with_file_name("program.bin"), &bytes).unwrap();
        expect_error(&path, message);
    }
}

#[test]
fn reproduce_commands_rerun_quoted_paths_and_option_like_values() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("case dir with 'quote'");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(
        repo().join("cases/m0-integer-seed/program.bin"),
        dir.join("program.bin"),
    )
    .unwrap();
    let failing = dir.join("control with spaces.json");
    std::fs::copy(control_manifest(), &failing).unwrap();
    // A case id and a manifest name that begin with `-`.
    let mut seed: Value =
        serde_json::from_str(&std::fs::read_to_string(seed_manifest()).unwrap()).unwrap();
    seed["id"] = json!("-seed");
    std::fs::write(dir.join("-seed.json"), seed.to_string()).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_pinch64"))
        .current_dir(&dir)
        .args([
            "case",
            "run",
            "--format",
            "json",
            "--instruction-budget",
            "500",
            "--skip=-seed",
            "--",
            "control with spaces.json",
            "-seed.json",
        ])
        .output()
        .unwrap();
    let report = json_report(&output);
    let binary = env!("CARGO_BIN_EXE_pinch64");
    assert!(!binary.contains('\''));
    for (index, outcome) in [(0, "fail"), (1, "skip")] {
        let command = report["cases"][index]["reproduce"].as_str().unwrap();
        let rerun = command.replacen("pinch64 ", &format!("'{binary}' --format=json "), 1);
        // `--format` belongs to `case run`; move it after the subcommand.
        let rerun = rerun.replacen(" --format=json case run", " case run --format=json", 1);
        let output = Command::new("sh")
            .current_dir(&dir)
            .args(["-c", &rerun])
            .output()
            .unwrap();
        let again = json_report(&output);
        assert_eq!(again["cases"].as_array().unwrap().len(), 1, "{command}");
        assert_eq!(again["cases"][0]["outcome"], outcome, "{command}");
        assert_eq!(
            again["cases"][0]["budgets"]["instructions"]["limit"], 500,
            "{command}"
        );
    }
    assert_eq!(
        report["cases"][1]["reproduce"],
        "pinch64 case run --instruction-budget=500 --skip=-seed -- -seed.json"
    );
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Preserve the independently reviewed fixture values. Their derivation and
/// provenance live in cases/m0-integer-seed/README.md; its layout is incidental.
#[test]
fn seed_manifest_preserves_the_reviewed_expectations() {
    let manifest: Value =
        serde_json::from_str(&std::fs::read_to_string(seed_manifest()).unwrap()).unwrap();

    assert_eq!(
        manifest["expected"],
        json!({
            "retired": 69,
            "registers": [
                {"gpr": 0, "value": "0x0000000000000000"},
                {"gpr": 2, "value": "0x00000000000000AA"},
                {"gpr": 3, "value": "0x0000000000000044"},
                {"gpr": 4, "value": "0x0000000011223344"},
                {"gpr": 5, "value": "0xFFFFFFFFFFFFFFAA"},
                {"gpr": 6, "value": "0x0000000011AA3344"},
                {"gpr": 7, "value": "0xFFFFFFFFFFFFFFAA"},
                {"gpr": 8, "value": "0xFFFFFFFFA0002000"},
                {"gpr": 9, "value": "0x0000000000000000"},
                {"gpr": 10, "value": "0x0000000000000037"},
                {"gpr": 11, "value": "0x000000000000000A"},
                {"gpr": 12, "value": "0x000000007FFFFFFF"},
                {"gpr": 13, "value": "0xFFFFFFFF80000000"},
                {"gpr": 14, "value": "0xFFFFFFFFFFFFFFFF"},
                {"gpr": 15, "value": "0xFFFFFFFFFFFFFFFE"},
                {"gpr": 16, "value": "0x0000000008000000"},
                {"gpr": 17, "value": "0xFFFFFFFFF8000000"},
                {"gpr": 18, "value": "0x0000000000000001"},
                {"gpr": 19, "value": "0x0000000000000000"},
                {"gpr": 20, "value": "0x0000000000000001"},
                {"gpr": 23, "value": "0x000000000000600D"}
            ],
            "memory": [
                {"physical": "0x00002000", "bytes": "00 00 00 37"},
                {"physical": "0x00002004", "bytes": "80 00 00 00"},
                {"physical": "0x00002008", "bytes": "11 AA 33 44"},
                {"physical": "0x0000200C", "bytes": "00 00 60 0D"}
            ]
        })
    );
    assert_eq!(manifest["completion"]["stop_at_pc"], "0xFFFFFFFFA0001084");
    assert_eq!(manifest["initial_state"]["entry_pc"], "0xFFFFFFFFA0001000");
    assert_eq!(
        manifest["content"]["sha256"],
        "bced230f971319f35d2e1ba2a22b1481363cf31a76c929c65eb8942f67c3c06c"
    );

    // The control differs from the seed case in exactly one expectation.
    let control: Value =
        serde_json::from_str(&std::fs::read_to_string(control_manifest()).unwrap()).unwrap();
    let mut adjusted = control.clone();
    adjusted["id"] = manifest["id"].clone();
    adjusted["description"] = manifest["description"].clone();
    adjusted["expected"]["registers"][9]["value"] =
        manifest["expected"]["registers"][9]["value"].clone();
    assert_eq!(control["expected"]["registers"][9]["gpr"], 10);
    assert_eq!(adjusted, manifest);
}
