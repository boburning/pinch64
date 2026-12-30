// SPDX-License-Identifier: GPL-3.0-or-later

use super::{Results, cargo, observe, passed, run, test};
use anyhow::{Result, ensure};
use std::{io::Write, process::Command};

const CONTEXT: &str = include_str!("context.txt");
const HYBRID: &str = include_str!("hybrid.txt");
const WORDS: &str = include_str!("fast-words.txt");
const CONTROL: &str = "negative control: loaded SRL retired, rejected in place of SRA";
const RESEARCH: &str = "research/pinch64-hybrid/Cargo.toml";

pub fn interpreter() -> Result<()> {
    passed(test(&["-p", "pinch64-core", "--lib"]), &[])?;
    // The same filter matches a rollback case without native RSP support.
    passed(
        test(&[
            "-p",
            "pinch64-headless",
            "--features",
            "native-rsp",
            "--test",
            "cartridge_run",
            "rsp_",
        ]),
        &["rsp_block_stats_are_opt_in_and_report_generated_execution"],
    )
}

pub fn hybrid() -> Result<()> {
    run(&mut cargo(
        "run",
        &[
            "-p",
            "pinch64-headless",
            "--",
            "case",
            "run",
            "cases/m0-integer-seed/case.json",
        ],
    ))?;
    passed(
        test(&["--manifest-path", RESEARCH, "--lib"]),
        &CONTEXT.lines().collect::<Vec<_>>(),
    )?;
    let cmd = test(&[
        "-p",
        "pinch64-headless",
        "--features",
        "hybrid",
        "--bin",
        "pinch64-hybrid",
        "--",
        "--show-output",
    ]);
    let mut results = Results::default();
    let mut control = false;
    observe(cmd, false, |line| {
        results.line(line);
        control |= line == CONTROL;
    })?;
    results.require(&HYBRID.lines().collect::<Vec<_>>())?;
    ensure!(control, "Missing negative control output: {CONTROL}");

    passed(
        test(&[
            "--manifest-path",
            RESEARCH,
            "-p",
            "pinch64-hybrid-machine",
            "--lib",
            "--",
            "word_tests::",
            "checkpoint::tests::",
            "bus::stream::tests::",
            "fallback::tests::",
            "--show-output",
        ]),
        &WORDS.lines().collect::<Vec<_>>(),
    )
}

const RETIREMENT: &str = "native::tests::whole_functions_match_the_interpreter_at_retirement";

/// The research RSP depends on x86. Compile only the emitter and its tests.
pub fn functions() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let binary = dir.path().join("functions");
    let (reader, mut input) = std::io::pipe()?;
    input.write_all(b"mod native;\nmod region;\n")?;
    drop(input);
    run(Command::new("rustc")
        .current_dir("research/pinch64-hybrid/src")
        .stdin(reader)
        .args(["--edition", "2024", "--test", "-", "-o"])
        .arg(&binary))?;
    let mut cmd = Command::new(binary);
    cmd.args(["--exact", RETIREMENT]);
    passed(cmd, &[RETIREMENT])
}

pub fn sweeps() -> Result<()> {
    let names = [
        "rsp::blocks::tests::compiled_blocks_match_the_interpreter_on_many_seeds",
        "reference::resident::tests::generated::every_family_matches_stepped_execution_on_many_cases",
    ];
    let mut cmd = test(&[
        "-p",
        "pinch64-core",
        "--features",
        "native-rsp",
        "--lib",
        "--",
        "--ignored",
        "--exact",
        "--nocapture",
    ]);
    cmd.args(names);
    let mut results = Results::default();
    observe(cmd, true, |line| results.line(line))?;
    // With --nocapture the tests can interleave progress with their names.
    ensure!(
        results.passed() == names.len(),
        "Expected both long comparisons to pass"
    );
    Ok(())
}

#[cfg(test)]
#[test]
fn expectation_sets_are_nonempty_and_unambiguous() {
    for names in [CONTEXT, HYBRID, WORDS] {
        let mut seen = std::collections::HashSet::new();
        for name in names.lines() {
            assert!(
                !name.is_empty() && name.trim() == name && seen.insert(name),
                "{name}"
            );
        }
        assert!(!seen.is_empty());
    }
    assert!(CONTEXT.lines().any(|name| name == RETIREMENT));
}
