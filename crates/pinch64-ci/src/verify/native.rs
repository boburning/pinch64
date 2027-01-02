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
    passed(
        test(&[
            "-p",
            "pinch64-core",
            "--features",
            "compiled-cpu",
            "--lib",
            "reference::fast",
        ]),
        &["reference::fast::tests::compiled_words_match_the_exact_step_at_edge_operands"],
    )?;
    passed(
        test(&[
            "-p",
            "pinch64-core",
            "--features",
            "graphics-tasks,native-rsp",
            "--lib",
            "--test",
            "fast_engine",
            "graphics_tasks",
        ]),
        &["graphics_tasks::a_task_gives_its_commands_again_once_its_late_list_is_known"],
    )?;
    // The same filter matches a rollback case without native RSP support.
    passed(
        test(&[
            "-p",
            "pinch64-headless",
            "--features",
            "native-rsp,compiled-cpu",
            "--test",
            "cartridge_run",
            "--",
            "rsp_",
            "compile_cpu",
        ]),
        &[
            "rsp_block_stats_are_opt_in_and_report_generated_execution",
            "compile_cpu_changes_nothing_but_its_report",
        ],
    )
}

/// Generated CPU code in a whole run, compiled on another thread as in play.
pub fn compiled() -> Result<()> {
    let case = "compile_cpu_changes_nothing_but_its_report";
    passed(
        test(&[
            "-p",
            "pinch64-headless",
            "--features",
            "native-rsp,compiled-cpu",
            "--test",
            "cartridge_run",
            "--",
            "--exact",
            case,
        ]),
        &[case],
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
    )?;
    // The controls find the planner and the normal headless executable
    // next to their own binary. Keep Cargo's selected target directory.
    run(&mut cargo(
        "build",
        &[
            "--profile",
            "test",
            "-p",
            "pinch64-headless",
            "--features",
            "hybrid",
            "--bin",
            "pinch64-hybrid",
        ],
    ))?;
    passed(
        test(&[
            "-p",
            "pinch64-program",
            "--test",
            "native",
            "--",
            "--ignored",
            "--test-threads",
            "1",
            "--show-output",
        ]),
        &[
            "build::a_failure_starts_no_further_compiler",
            "build::compile_the_planners_output_and_keep_both_variants",
            "build::failed_compile_cannot_publish_an_index",
            "build::compile_whole_cached_or_mapped_functions",
            "build::refuse_an_existing_output_or_link",
            "build::refuse_bad_input_before_building",
            "build::shared_parts_of_long_variants_are_compiled_once",
            "cartridge::a_drawing_guest_needs_discarded_draws",
            "cartridge::draws_submitted_by_the_rsp_are_discarded",
            "cartridge::the_run_holds_the_input_and_boots_with_the_save_and_memory",
            "cartridge::kernel_fields_recording_and_replay",
            "cartridge::refuse_a_receipt_with_other_recording_timing_before_compiling",
            "cartridge::wrong_receipt_and_truncated_log",
            "cartridge::refuse_bad_requests_and_preserve_existing_files",
            "cartridge::an_idle_wait_and_a_stalled_exception_are_distinct",
            "cartridge::stop_during_live_execution_gives_no_receipt",
            "fallback::actual_words_preserve_dispatch_state_and_bus_bytes",
            "fallback::cap_and_normalized_cartridge_with_a_separate_map_image",
            "fallback::refuse_a_new_destination_arriving_during_compilation",
            "fallback::refuse_incomplete_requests_and_inputs_without_naming_them",
            "fallback::stop_and_output_collisions_leave_no_new_record",
            "fallback::store_replacement_and_idle_budget_are_distinct",
            "live::a_failing_compiler_ends_the_learning_and_not_the_run",
            "live::code_learned_during_a_run_leaves_the_guest_as_it_was",
            "live::store::sessions_reuse_and_extend_the_cartridges_plan",
            "live::store::damaged_or_stale_plans_start_cold",
            "live::store::concurrent_sessions_keep_both_lessons",
            "learn::one_command_equals_the_separate_steps",
            "learn::coverage_after_the_countdown_in_each_learning_round",
            "learn::another_script_checks_only_the_final_plan",
            "learn::a_different_report_fails",
            "learn::a_run_of_a_replaced_file_is_not_kept",
            "learn::a_run_that_outlives_the_command_keeps_the_directory",
            "rebuild::a_mapped_callee_runs_through_its_uncached_address",
            "rebuild::observed_function_rebuilt_and_executed",
            "rebuild::unpacked_function_rebuilt_from_the_memory_of_the_run",
            "trial::all_nine_on_production_ipl3",
            "trial::equal_reports_can_miss_both_coverage_checks",
        ],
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
