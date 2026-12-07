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
    assert!(
        case["reproduce"]
            .as_str()
            .unwrap()
            .ends_with("--instruction-budget 68")
    );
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
fn aggregate_reports_skips_and_every_non_pass_in_the_denominator() {
    let output = run(&["--skip", SEED], &[&seed_manifest(), &control_manifest()]);
    assert_eq!(output.status.code(), Some(1));
    let report = json_report(&output);
    assert_eq!(report["cases"][0]["outcome"], "skip");
    assert_eq!(report["cases"][0]["case"], SEED);
    assert_eq!(report["cases"][0]["completion"]["stop_reason"], Value::Null);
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
            Box::new(|m| m["version"] = json!(2)),
            "unsupported pinch64-case version 2",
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

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The manifest must carry exactly the README's reviewed expectations.
#[test]
fn seed_manifest_matches_the_reviewed_readme_tables() {
    let readme = std::fs::read_to_string(repo().join("cases/m0-integer-seed/README.md")).unwrap();
    let manifest: Value =
        serde_json::from_str(&std::fs::read_to_string(seed_manifest()).unwrap()).unwrap();

    let mut registers = Vec::new();
    let mut memory = Vec::new();
    for line in readme.lines() {
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        if cells.len() < 5 {
            continue;
        }
        if let Some(index) = cells[1]
            .strip_prefix('r')
            .and_then(|n| n.parse::<u64>().ok())
        {
            registers.push(json!({"gpr": index, "value": cells[3].trim_matches('`')}));
        } else if cells[1].starts_with("`0x") && cells[2].starts_with('`') {
            memory.push(json!({
                "physical": cells[1].trim_matches('`'),
                "bytes": cells[2].trim_matches('`'),
            }));
        }
    }
    assert_eq!(registers.len(), 21);
    assert_eq!(memory.len(), 4);
    assert_eq!(manifest["expected"]["registers"], Value::Array(registers));
    assert_eq!(manifest["expected"]["memory"], Value::Array(memory));
    assert_eq!(manifest["expected"]["retired"], 69);
    assert!(readme.contains("Exactly **69** instructions have retired"));
    assert!(readme.contains("PC `0xFFFFFFFF_A0001084`"));
    assert_eq!(manifest["completion"]["stop_at_pc"], "0xFFFFFFFFA0001084");
    assert_eq!(manifest["initial_state"]["entry_pc"], "0xFFFFFFFFA0001000");
    assert!(readme.contains(&format!(
        "`{}`",
        manifest["content"]["sha256"].as_str().unwrap()
    )));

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
