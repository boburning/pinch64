// SPDX-License-Identifier: GPL-3.0-or-later

//! The pinned libdragon failure (`tests/fixtures/libdragon-crash`): a store
//! through a null pointer. libdragon's own exception handler, given a normal
//! run, names the faulting PC from the symbol table that libdragon builds
//! into the ROM. That is the independent expectation for `cartridge boot
//! --symbols`, which stops when the fault is delivered and names the same
//! PC from the local ELF after checking its bytes in guest RDRAM.
//! `cartridge run --symbols` lets the handler run and names the first
//! exception the guest took. A bounded `cartridge boot` trace ends at the
//! call site that libdragon's backtrace names as the caller.

use super::*;

const FIXTURE: &str = "tests/fixtures/libdragon-crash";

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(FIXTURE)
        .join(name)
}

fn boot(symbols: Option<&Path>) -> (Output, Value) {
    let rom = fixture("crash.z64");
    let mut arguments = vec![
        "cartridge",
        "boot",
        "--instruction-budget",
        "4000000",
        "--format",
        "json",
        rom.to_str().unwrap(),
    ];
    if let Some(symbols) = symbols {
        arguments.extend(["--symbols", symbols.to_str().unwrap()]);
    }
    let output = pinch64(&arguments);
    let report = serde_json::from_slice(&output.stdout).unwrap();
    (output, report)
}

#[test]
fn guest_and_host_name_the_same_faulting_function() {
    // The guest's handler reports the PC and its own symbolized backtrace.
    let (output, run) = run_json(&fixture("crash.z64"), &["--fields", "10", "--is-viewer"]);
    assert!(output.status.success(), "{run}");
    let text = run["is_viewer"]["output"].as_str().unwrap();
    assert!(
        text.contains("NULL pointer dereference (write) exception at PC:8000E9C0"),
        "{text}"
    );
    assert!(
        text.contains("store_result+0x0 (src/crash.c:10) [0x8000e9c0]"),
        "{text}"
    );

    let (output, report) = boot(Some(&fixture("crash.elf")));
    assert_eq!(output.status.code(), Some(1), "{report}");
    assert_eq!(report["stop_reason"], "tlb_fault_delivered");
    assert_eq!(report["stop_detail"], "Miss, Store at 0x0000000000000000");
    assert_eq!(
        report["symbols"]["epc"],
        serde_json::json!({
            "address": "0xFFFFFFFF8000E9C0",
            "status": "verified",
            "symbol": "store_result",
            "offset": 0,
        })
    );
    // The general exception vector has no symbol in this program.
    assert_eq!(report["symbols"]["pc"]["status"], "no_symbol");
    // Every function in RDRAM is the one the ELF loads.
    let code = &report["symbols"]["code"];
    assert!(code["functions"].as_u64().unwrap() > 100, "{code}");
    assert_eq!(code["verified"], code["functions"]);
    assert_eq!(code["first_differs"], serde_json::Value::Null);
    assert_eq!(
        report["symbols"]["sha256"],
        sha256_hex(&std::fs::read(fixture("crash.elf")).unwrap())
    );
}

#[test]
fn rejected_or_mismatched_symbols_leave_the_run_unchanged() {
    let (plain_output, plain) = boot(None);
    assert!(plain.get("symbols").is_none());
    let same_run = |output: &Output, report: &Value| {
        assert_eq!(output.status.code(), plain_output.status.code());
        for key in [
            "pc",
            "retired",
            "stop_reason",
            "stop_detail",
            "state_digest",
        ] {
            assert_eq!(report[key], plain[key], "{key}");
        }
    };

    // The ROM is not an ELF.
    let (output, report) = boot(Some(&fixture("crash.z64")));
    same_run(&output, &report);
    assert!(
        report["symbols"]["rejected"]
            .as_str()
            .unwrap()
            .ends_with("not an ELF file"),
        "{report}"
    );

    // An ELF whose code differs from what the guest loaded names the
    // function but does not verify it. store_result is at 0x8000E9C0 in
    // the segment loaded from file offset 0x1400 to 0x80000400.
    let scratch = Scratch::new("crash-symbols");
    let mut elf = std::fs::read(fixture("crash.elf")).unwrap();
    elf[0x1400 + 0xe9c0 - 0x400] ^= 0xff;
    let edited = scratch.file("edited.elf", &elf);
    let (output, report) = boot(Some(&edited));
    same_run(&output, &report);
    assert_eq!(report["symbols"]["epc"]["symbol"], "store_result");
    assert_eq!(report["symbols"]["epc"]["status"], "memory_differs");
    // The code check finds the same function without an exception there.
    let code = &report["symbols"]["code"];
    assert_eq!(code["memory_differs"], 1, "{code}");
    assert_eq!(
        code["verified"].as_u64().unwrap() + 1,
        code["functions"].as_u64().unwrap()
    );
    assert_eq!(
        code["first_differs"],
        serde_json::json!({"address": "0xFFFFFFFF8000E9C0", "symbol": "store_result"})
    );

    // A missing file is reported the same way.
    let (output, report) = boot(Some(&scratch.0.join("missing.elf")));
    same_run(&output, &report);
    assert!(report["symbols"]["rejected"].is_string(), "{report}");
}

#[test]
fn a_run_names_its_first_exception_and_runs_unchanged() {
    let rom = fixture("crash.z64");
    let plain_args = ["--fields", "10", "--is-viewer"];
    let (_, plain) = run_json(&rom, &plain_args);
    assert!(plain.get("symbols").is_none());
    let elf = fixture("crash.elf");
    let (output, run) = run_json(
        &rom,
        &[&plain_args[..], &["--symbols", elf.to_str().unwrap()]].concat(),
    );
    assert!(output.status.success(), "{run}");
    // Watching for exceptions to name them changes nothing the guest sees.
    for key in ["fields", "state_digest", "is_viewer", "halt"] {
        assert_eq!(run[key], plain[key], "{key}");
    }
    assert_eq!(
        run["symbols"]["first_exception"],
        serde_json::json!({
            "request": 0,
            "epc": {
                "address": "0xFFFFFFFF8000E9C0",
                "status": "verified",
                "symbol": "store_result",
                "offset": 0,
            },
        })
    );
    // libdragon's handler then waits in its inspector.
    assert_eq!(run["symbols"]["pc"]["status"], "verified", "{run}");
    // After the handler ran, the code is still the code the ELF loads.
    let code = &run["symbols"]["code"];
    assert_eq!(code["verified"], code["functions"], "{code}");

    let scratch = Scratch::new("crash-run-symbols");
    let missing = scratch.0.join("missing.elf");
    let (output, run) = run_json(
        &rom,
        &[&plain_args[..], &["--symbols", missing.to_str().unwrap()]].concat(),
    );
    assert!(output.status.success(), "{run}");
    assert!(run["symbols"]["rejected"].is_string(), "{run}");
    assert_eq!(run["state_digest"], plain["state_digest"]);

    // An output never replaces the ELF.
    let copy = scratch.file("crash.elf", &std::fs::read(&elf).unwrap());
    let output = pinch64(&[
        "cartridge",
        "run",
        "--fields",
        "1",
        "--symbols",
        copy.to_str().unwrap(),
        "--save-out",
        copy.to_str().unwrap(),
        rom.to_str().unwrap(),
    ]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("--symbols and --save-out both name"),
        "{output:?}"
    );
    assert_eq!(std::fs::read(&copy).unwrap(), std::fs::read(&elf).unwrap());
}

#[test]
fn a_bounded_trace_names_the_call_into_the_fault_and_runs_unchanged() {
    let rom = fixture("crash.z64");
    let elf = fixture("crash.elf");
    let (_, plain) = boot(None);
    let retired = plain["retired"].as_u64().unwrap();
    // Rerun from six instructions before the stop with room for eight.
    let from = (retired - 6).to_string();
    let output = pinch64(&[
        "cartridge",
        "boot",
        "--instruction-budget",
        "4000000",
        "--format",
        "json",
        "--symbols",
        elf.to_str().unwrap(),
        "--trace-budget",
        "8",
        "--trace-from-retired",
        &from,
        rom.to_str().unwrap(),
    ]);
    let traced: Value = serde_json::from_slice(&output.stdout).unwrap();
    // Stepping one instruction at a time changes nothing the guest sees.
    for key in [
        "pc",
        "retired",
        "stop_reason",
        "stop_detail",
        "state_digest",
    ] {
        assert_eq!(traced[key], plain[key], "{key}");
    }
    let trace = traced["trace"].as_array().unwrap();
    let retired_before: Vec<_> = trace
        .iter()
        .map(|entry| entry["retired"].as_u64().unwrap())
        .collect();
    assert_eq!(retired_before, (retired - 6..retired).collect::<Vec<_>>());
    // libdragon's backtrace names the caller frame `main+0x2c [0x8000ea0c]`:
    // the call and its delay slot are the last instructions to retire
    // before the store in store_result faults.
    let named: Vec<_> = trace[4..]
        .iter()
        .map(|entry| {
            let symbol = &entry["symbol"];
            assert_eq!(symbol["status"], "verified", "{entry}");
            (
                entry["pc"].as_str().unwrap(),
                symbol["symbol"].as_str().unwrap(),
                symbol["offset"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        named,
        [
            ("0xFFFFFFFF8000EA0C", "main", 0x2c),
            ("0xFFFFFFFF8000EA10", "main", 0x30)
        ]
    );

    // With --until-output, output is still checked only where the untraced
    // run checks it. The marker is printed before the trace starts, and
    // both runs find it at the fault.
    let until = |trace: &[&str]| -> Value {
        let arguments = [
            &[
                "cartridge",
                "boot",
                "--instruction-budget",
                "4000000",
                "--format",
                "json",
                "--is-viewer",
                "--until-output",
                "P64-CRASH start",
            ][..],
            trace,
            &[rom.to_str().unwrap()][..],
        ]
        .concat();
        serde_json::from_slice(&pinch64(&arguments).stdout).unwrap()
    };
    let plain = until(&[]);
    assert_eq!(plain["is_viewer"]["output_found"], true, "{plain}");
    let from = (plain["retired"].as_u64().unwrap() - 6).to_string();
    let traced = until(&["--trace-budget", "8", "--trace-from-retired", &from]);
    for key in ["pc", "retired", "stop_reason", "state_digest", "is_viewer"] {
        assert_eq!(traced[key], plain[key], "{key}");
    }
    assert_eq!(traced["trace"].as_array().unwrap().len(), 6, "{traced}");

    // Tracing needs a positive budget and the reference engine.
    for arguments in [
        &["--trace-from-retired", "5"][..],
        &["--trace-budget", "4", "--engine", "integer-ir"][..],
    ] {
        let output = pinch64(
            &[
                &["cartridge", "boot", "--instruction-budget", "10"][..],
                arguments,
                &[rom.to_str().unwrap()][..],
            ]
            .concat(),
        );
        assert_eq!(output.status.code(), Some(2), "{output:?}");
    }
}
