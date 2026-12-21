// SPDX-License-Identifier: GPL-3.0-or-later

//! Case execution, comparison and result format `pinch64-result` version 1.
//! See `cases/README.md` for the field contract.

use crate::case::{self, Case, ControllerInput, Environment, ExpectedBytes};
use pinch64_core::{ExecutionExit, Machine, PhysicalAddress, RunRequest, VirtualAddress};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::path::Path;

pub const RESULT_FORMAT: &str = "pinch64-result";
pub const RESULT_VERSION: u64 = 1;

/// The execution backend this build can run.
pub const BACKEND_REFERENCE: &str = "reference";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Pass,
    Fail,
    Skip,
    Unsupported,
    TimedOut,
    Error,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Skip => "skip",
            Self::Unsupported => "unsupported",
            Self::TimedOut => "timed_out",
            Self::Error => "error",
        }
    }
}

/// Host-side limits for one run. They never alter guest semantics.
#[derive(Clone, Copy, Debug, Default)]
pub struct Budgets {
    /// Overrides the manifest's instruction budget when set.
    pub instructions: Option<u64>,
    /// Maximum trace entries to record; zero disables tracing.
    pub trace_entries: usize,
    pub trace_from_retired: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub format: &'static str,
    pub version: u64,
    pub pinch64_version: &'static str,
    pub host: Host,
    pub cases: Vec<CaseResult>,
    pub summary: Summary,
}

#[derive(Debug, Serialize)]
pub struct Host {
    pub os: &'static str,
    pub arch: &'static str,
}

#[derive(Debug, Default, Serialize)]
pub struct Summary {
    /// Coverage denominator: every selected case, including skips and non-passes.
    pub selected: usize,
    pub pass: usize,
    pub fail: usize,
    pub skip: usize,
    pub unsupported: usize,
    pub timed_out: usize,
    pub error: usize,
}

#[derive(Debug, Serialize)]
pub struct CaseResult {
    pub manifest: String,
    /// Null when the manifest could not be read far enough to identify the case.
    pub case: Option<String>,
    pub outcome: Outcome,
    /// Why the outcome is not `pass`; null on a pass.
    pub reason: Option<String>,
    pub expectation_basis: Option<&'static str>,
    pub initial_state: Option<InitialState>,
    pub backend: Backend,
    pub missing_capabilities: Vec<String>,
    pub completion: Completion,
    pub budgets: BudgetReport,
    pub comparisons: Comparisons,
    pub trace: Option<Vec<TraceEntry>>,
    pub reproduce: String,
}

#[derive(Debug, Serialize)]
pub struct InitialState {
    pub environment: &'static str,
    pub program_sha256: String,
    pub load_physical: String,
    pub entry_pc: String,
    /// Core `pinch64/m0-state/v1` digest after loading. Identity only, not a comparison.
    pub state_digest: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Backend {
    pub requested: Option<String>,
    /// Null when no guest instruction ran or was attempted.
    pub executed: Option<&'static str>,
    pub fallback: bool,
}

#[derive(Debug, Default, Serialize)]
pub struct Completion {
    pub declared_stop_pc: Option<String>,
    pub reached: bool,
    /// Actual stop reason; null when execution never started.
    pub stop_reason: Option<&'static str>,
    pub stop_detail: Option<String>,
    pub pc: Option<String>,
    pub retired: Option<u64>,
}

#[derive(Debug, Default, Serialize)]
pub struct BudgetReport {
    pub instructions: Option<InstructionBudget>,
    pub trace: TraceBudget,
}

#[derive(Debug, Serialize)]
pub struct InstructionBudget {
    pub limit: u64,
    pub used: u64,
    pub exhausted: bool,
}

#[derive(Debug, Default, Serialize)]
pub struct TraceBudget {
    pub limit: usize,
    pub recorded: usize,
    pub dropped: u64,
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_retired: Option<u64>,
}

#[derive(Debug, Default, Serialize)]
pub struct Comparisons {
    pub expected: usize,
    pub performed: usize,
    pub passed: usize,
    pub failed: usize,
    pub unavailable: Vec<String>,
    pub first_mismatch: Option<Mismatch>,
    pub mismatches: Vec<Mismatch>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Mismatch {
    pub field: String,
    pub expected: String,
    pub actual: String,
    /// Guest boundary at which the observation was taken.
    pub pc: String,
    pub retired: u64,
}

#[derive(Debug, Serialize)]
pub struct TraceEntry {
    /// Instructions retired before this one.
    pub retired: u64,
    pub pc: String,
}

pub fn hex64(value: u64) -> String {
    format!("0x{value:016X}")
}

pub fn hex32(value: u32) -> String {
    format!("0x{value:08X}")
}

fn hex_bytes(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn lower_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Map a run's stop to its outcome when the declared stop PC was not reached.
/// The M0 cases declare no guest exceptions, so an exception exit is a failure
/// of the declared completion. Missing implementation coverage is unsupported.
pub fn classify_exit(exit: ExecutionExit) -> Outcome {
    match exit {
        ExecutionExit::ReachedPc => Outcome::Pass,
        ExecutionExit::BudgetExhausted => Outcome::TimedOut,
        ExecutionExit::AddressError { .. }
        | ExecutionExit::AddressErrorDelivered { .. }
        | ExecutionExit::WatchpointDelivered { .. }
        | ExecutionExit::TlbFaultDelivered { .. }
        | ExecutionExit::TlbShutdown
        | ExecutionExit::SoftwareExceptionDelivered { .. }
        | ExecutionExit::ReservedInstructionDelivered { .. }
        | ExecutionExit::InterruptDelivered
        | ExecutionExit::Cop0UnusableDelivered
        | ExecutionExit::Cop1UnusableDelivered
        | ExecutionExit::Cop2UnusableDelivered
        | ExecutionExit::FloatingPointExceptionDelivered
        | ExecutionExit::ArithmeticOverflowDelivered => Outcome::Fail,
        ExecutionExit::UnsupportedInstruction { .. }
        | ExecutionExit::RspUnsupportedInstruction { .. }
        | ExecutionExit::UnsupportedAddress { .. }
        | ExecutionExit::UnknownTarget
        | ExecutionExit::RejectedAssumption => Outcome::Unsupported,
        // The runner schedules no events, and counter exhaustion is a resource failure.
        // The runner attaches no RDP renderer, so it never completes a submission.
        ExecutionExit::EventDue { .. }
        | ExecutionExit::RetirementExhausted
        | ExecutionExit::RdpOutputPending => Outcome::Error,
    }
}

/// Whether COP0 took an exception at this stop, so EPC names its cause.
pub(crate) fn delivered_exception(exit: ExecutionExit) -> bool {
    matches!(
        exit,
        ExecutionExit::AddressErrorDelivered { .. }
            | ExecutionExit::WatchpointDelivered { .. }
            | ExecutionExit::ArithmeticOverflowDelivered
            | ExecutionExit::InterruptDelivered
            | ExecutionExit::Cop0UnusableDelivered
            | ExecutionExit::Cop1UnusableDelivered
            | ExecutionExit::Cop2UnusableDelivered
            | ExecutionExit::FloatingPointExceptionDelivered
            | ExecutionExit::TlbFaultDelivered { .. }
            | ExecutionExit::SoftwareExceptionDelivered { .. }
            | ExecutionExit::ReservedInstructionDelivered { .. }
    )
}

/// The stop's kind and detail. Kinds appear in reports and in movie `halt`
/// lines, so renaming one makes movies that name it fail.
pub(crate) fn stop_reason(exit: ExecutionExit) -> (&'static str, Option<String>) {
    match exit {
        ExecutionExit::EventDue { at } => ("event_due", Some(format!("at retired {}", at.ticks()))),
        ExecutionExit::ReachedPc => ("reached_pc", None),
        ExecutionExit::BudgetExhausted => ("budget_exhausted", None),
        ExecutionExit::RetirementExhausted => ("retirement_exhausted", None),
        ExecutionExit::UnsupportedInstruction { word } => (
            "unsupported_instruction",
            Some(format!("word {}", hex32(word))),
        ),
        ExecutionExit::RspUnsupportedInstruction { pc, word } => (
            "rsp_unsupported_instruction",
            Some(format!("RSP PC 0x{pc:03X}, word {}", hex32(word))),
        ),
        ExecutionExit::UnsupportedAddress { address, access } => (
            "unsupported_address",
            Some(format!("{access:?} at {}", hex64(address.0))),
        ),
        ExecutionExit::AddressError { address, access } => (
            "address_error",
            Some(format!("{access:?} at {}", hex64(address.0))),
        ),
        ExecutionExit::AddressErrorDelivered { address, access } => (
            "address_error_delivered",
            Some(format!("{access:?} at {}", hex64(address.0))),
        ),
        ExecutionExit::WatchpointDelivered { address, access } => (
            "watchpoint_delivered",
            Some(format!("{access:?} at {}", hex64(address.0))),
        ),
        ExecutionExit::ArithmeticOverflowDelivered => ("arithmetic_overflow_delivered", None),
        ExecutionExit::InterruptDelivered => ("interrupt_delivered", None),
        ExecutionExit::Cop0UnusableDelivered => ("cop0_unusable_delivered", None),
        ExecutionExit::Cop1UnusableDelivered => ("cop1_unusable_delivered", None),
        ExecutionExit::Cop2UnusableDelivered => ("cop2_unusable_delivered", None),
        ExecutionExit::FloatingPointExceptionDelivered => {
            ("floating_point_exception_delivered", None)
        }
        ExecutionExit::SoftwareExceptionDelivered { exception } => (
            "software_exception_delivered",
            Some(format!("{exception:?}")),
        ),
        ExecutionExit::ReservedInstructionDelivered { word } => (
            "reserved_instruction_delivered",
            Some(format!("word {}", hex32(word))),
        ),
        ExecutionExit::TlbFaultDelivered {
            address,
            access,
            fault,
        } => (
            "tlb_fault_delivered",
            Some(format!("{fault:?}, {access:?} at {}", hex64(address.0))),
        ),
        ExecutionExit::TlbShutdown => ("tlb_shutdown", None),
        ExecutionExit::UnknownTarget => ("unknown_target", None),
        ExecutionExit::RejectedAssumption => ("rejected_assumption", None),
        ExecutionExit::RdpOutputPending => ("rdp_output_pending", None),
    }
}

/// Quote one argument for a POSIX shell when it contains anything but plainly
/// safe characters. Paths that are not valid UTF-8 are shown lossily.
fn shell_word(word: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "_-./:=@%+,".contains(c);
    if !word.is_empty() && word.chars().all(safe) {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

/// The command that reproduces one case with the effective selection and overrides.
/// Option values are joined to their flag and `--` precedes the manifest, so values
/// and paths that begin with `-` are not read as options.
fn reproduce(manifest: &Path, budgets: Budgets, skipped_id: Option<&str>) -> String {
    let mut command = String::from("pinch64 case run");
    if let Some(limit) = budgets.instructions {
        let _ = write!(command, " --instruction-budget={limit}");
    }
    if budgets.trace_entries > 0 {
        let _ = write!(command, " --trace-budget={}", budgets.trace_entries);
    }
    if let Some(start) = budgets.trace_from_retired {
        let _ = write!(command, " --trace-from-retired={start}");
    }
    if let Some(id) = skipped_id {
        let _ = write!(command, " {}", shell_word(&format!("--skip={id}")));
    }
    let _ = write!(command, " -- {}", shell_word(&manifest.to_string_lossy()));
    command
}

fn blank(manifest: &Path, outcome: Outcome, reason: String, budgets: Budgets) -> CaseResult {
    CaseResult {
        manifest: manifest.display().to_string(),
        case: None,
        outcome,
        reason: Some(reason),
        expectation_basis: None,
        initial_state: None,
        backend: Backend {
            requested: None,
            executed: None,
            fallback: false,
        },
        missing_capabilities: Vec::new(),
        completion: Completion::default(),
        budgets: BudgetReport {
            instructions: None,
            trace: TraceBudget {
                limit: budgets.trace_entries,
                from_retired: budgets.trace_from_retired,
                ..TraceBudget::default()
            },
        },
        comparisons: Comparisons::default(),
        trace: None,
        reproduce: reproduce(manifest, budgets, None),
    }
}

/// A result carrying the manifest's declarations before anything runs.
fn declared(manifest: &Path, case: &Case, budgets: Budgets) -> CaseResult {
    let mut result = blank(manifest, Outcome::Error, String::new(), budgets);
    result.case = Some(case.id.clone());
    result.expectation_basis = Some(case.expectation_basis.as_str());
    result.backend.requested = Some(case.backend.clone());
    result.completion.declared_stop_pc = Some(hex64(case.stop_at_pc));
    result.comparisons.expected = case.expected.count();
    result.budgets.instructions = Some(InstructionBudget {
        limit: budgets.instructions.unwrap_or(case.instruction_budget),
        used: 0,
        exhausted: false,
    });
    result
}

/// Load, check, execute and compare one case, or report it skipped when its id
/// is selected out. A manifest that cannot be identified is an error, never a skip.
pub fn run_case(manifest: &Path, budgets: Budgets, skip: &[String]) -> CaseResult {
    let case = match case::load(manifest) {
        Ok(case) => case,
        Err(error) => return blank(manifest, Outcome::Error, error.0, budgets),
    };
    let mut result = declared(manifest, &case, budgets);
    if skip.contains(&case.id) {
        result.outcome = Outcome::Skip;
        result.reason =
            Some("skipped by explicit --skip selection; establishes no behavior".into());
        result.reproduce = reproduce(manifest, budgets, Some(&case.id));
        return result;
    }

    let program = match case::read_bounded(&case.program_path, case::PROGRAM_READ_LIMIT, "program")
    {
        Ok(program) => program,
        Err(error) => {
            result.reason = Some(error.0);
            return result;
        }
    };
    let actual_sha256 = lower_hex(&Sha256::digest(&program));
    result.initial_state = Some(InitialState {
        environment: case.environment.as_str(),
        program_sha256: actual_sha256.clone(),
        load_physical: hex32(case.load_physical),
        entry_pc: hex64(case.entry_pc),
        state_digest: None,
    });
    if actual_sha256 != case.program_sha256 {
        result.reason = Some(format!(
            "program content identity mismatch: manifest {}, file {actual_sha256}",
            case.program_sha256
        ));
        return result;
    }

    // Capability and backend checks happen before any guest work.
    result.missing_capabilities = case
        .capabilities
        .iter()
        .filter(|capability| {
            capability.as_str() != "cpu.reference-interpreter"
                && capability.strip_prefix("environment.") != Some(case.environment.as_str())
                && !(case.environment == Environment::M1DirectTestLoad
                    && matches!(
                        capability.as_str(),
                        "m1.si-controller" | "m1.vi-rgba5551" | "m1.ai-pcm"
                    ))
        })
        .cloned()
        .collect();
    if case.backend != BACKEND_REFERENCE {
        result.outcome = Outcome::Unsupported;
        result.reason = Some(format!(
            "requested backend {:?} is unavailable; this build executes only {BACKEND_REFERENCE:?} and does not substitute it",
            case.backend
        ));
        return result;
    }
    if !result.missing_capabilities.is_empty() {
        result.outcome = Outcome::Unsupported;
        result.reason = Some(format!(
            "missing required capabilities: {}",
            result.missing_capabilities.join(", ")
        ));
        return result;
    }

    let mut machine = match load(&case, &program) {
        Ok(machine) => machine,
        Err(reason) => {
            result.reason = Some(reason);
            return result;
        }
    };
    if let Some(initial) = result.initial_state.as_mut() {
        initial.state_digest = Some(lower_hex(&machine.state_digest()));
    }
    let execution = execute(
        &mut machine,
        case.stop_at_pc,
        case.instruction_budget,
        budgets,
        &case.controller_inputs,
    );
    conclude(&case, &machine, execution, &mut result);
    result
}

fn load(case: &Case, program: &[u8]) -> Result<Machine, String> {
    let load = match case.environment {
        Environment::M0DirectTestLoad => Machine::load_test_program,
        Environment::M1DirectTestLoad => Machine::load_m1_program,
    };
    load(
        PhysicalAddress(case.load_physical),
        VirtualAddress(case.entry_pc),
        program,
    )
    .map_err(|error| format!("test loader rejected the case: {error:?}"))
}

/// What one bounded execution actually did.
struct Execution {
    exit: ExecutionExit,
    /// Instructions retired by this execution.
    used: u64,
    trace: Option<Vec<TraceEntry>>,
    dropped: u64,
    remaining_inputs: usize,
}

impl Execution {
    /// Whether the backend executed or attempted at least one guest instruction.
    /// A first instruction that faults or lacks coverage was attempted; stopping
    /// at a boundary before it was not.
    fn attempted_work(&self) -> bool {
        self.used > 0
            || matches!(
                self.exit,
                ExecutionExit::AddressError { .. }
                    | ExecutionExit::AddressErrorDelivered { .. }
                    | ExecutionExit::WatchpointDelivered { .. }
                    | ExecutionExit::ArithmeticOverflowDelivered
                    | ExecutionExit::Cop0UnusableDelivered
                    | ExecutionExit::Cop1UnusableDelivered
                    | ExecutionExit::Cop2UnusableDelivered
                    | ExecutionExit::FloatingPointExceptionDelivered
                    | ExecutionExit::TlbFaultDelivered { .. }
                    | ExecutionExit::TlbShutdown
                    | ExecutionExit::SoftwareExceptionDelivered { .. }
                    | ExecutionExit::ReservedInstructionDelivered { .. }
                    | ExecutionExit::UnsupportedInstruction { .. }
                    | ExecutionExit::RspUnsupportedInstruction { .. }
                    | ExecutionExit::UnsupportedAddress { .. }
                    | ExecutionExit::UnknownTarget
                    | ExecutionExit::RejectedAssumption
            )
    }
}

fn execute(
    machine: &mut Machine,
    stop_at_pc: u64,
    manifest_limit: u64,
    budgets: Budgets,
    inputs: &[ControllerInput],
) -> Execution {
    let limit = budgets.instructions.unwrap_or(manifest_limit);
    let mut inputs = inputs.iter().peekable();
    let mut trace = (budgets.trace_entries > 0).then(Vec::new);
    let untraced_prefix = budgets.trace_from_retired.map_or(0, |start| {
        start.saturating_sub(machine.observe_cpu().time.ticks())
    });
    let mut used = 0;
    let exit = loop {
        let remaining = limit - used;
        let until_trace = untraced_prefix.saturating_sub(used);
        let record = until_trace == 0
            && trace
                .as_ref()
                .is_some_and(|entries| entries.len() < budgets.trace_entries);
        let before = record.then(|| machine.observe_cpu());
        // Only single-step while recording. The bulk prefix still honors event
        // and completion boundaries, and shares the same instruction budget.
        let step = if until_trace > 0 {
            remaining.min(until_trace)
        } else if record {
            remaining.min(1)
        } else {
            remaining
        };
        let report = machine.run(RunRequest {
            stop_at: Some(VirtualAddress(stop_at_pc)),
            instruction_budget: step,
            event_at: inputs.peek().map(|input| input.time),
        });
        if let (Some(entries), Some(before)) = (trace.as_mut(), before)
            && report.retired == 1
        {
            entries.push(TraceEntry {
                retired: before.time.ticks(),
                pc: hex64(before.pc.0),
            });
        }
        used += report.retired;
        match report.exit {
            ExecutionExit::EventDue { .. } => {
                let input = inputs.next().expect("scheduled controller input");
                // Manifest validation restricts controller events to the M1 profile.
                machine.set_controller(input.state);
            }
            ExecutionExit::BudgetExhausted if used < limit => (),
            exit => break exit,
        }
    };
    let dropped = trace.as_ref().map_or(0, |items| {
        used.saturating_sub(untraced_prefix) - items.len() as u64
    });
    Execution {
        exit,
        used,
        trace,
        dropped,
        remaining_inputs: inputs.count(),
    }
}

/// Record what ran and decide the outcome. Only the declared stop, reached after
/// actual guest work, with a complete and equal comparison set, is a pass.
fn conclude(case: &Case, machine: &Machine, execution: Execution, result: &mut CaseResult) {
    let exit = execution.exit;
    let cpu = machine.observe_cpu();
    let (reason, detail) = stop_reason(exit);
    let attempted = execution.attempted_work();
    result.backend.executed = attempted.then_some(BACKEND_REFERENCE);
    result.completion.stop_reason = Some(reason);
    result.completion.stop_detail = detail;
    result.completion.pc = Some(hex64(cpu.pc.0));
    result.completion.retired = Some(cpu.time.ticks());
    result.completion.reached = exit == ExecutionExit::ReachedPc;
    if let Some(budget) = result.budgets.instructions.as_mut() {
        budget.used = execution.used;
        budget.exhausted = exit == ExecutionExit::BudgetExhausted;
    }
    result.budgets.trace.recorded = execution.trace.as_ref().map_or(0, Vec::len);
    result.budgets.trace.dropped = execution.dropped;
    result.budgets.trace.truncated = execution.dropped > 0;
    result.trace = execution.trace;

    if !result.completion.reached {
        result.outcome = classify_exit(exit);
        result.reason = Some(format!(
            "declared completion not reached: stopped with {reason} at {} after {} retired; no comparisons performed",
            hex64(cpu.pc.0),
            cpu.time.ticks()
        ));
        return;
    }
    if execution.remaining_inputs != 0 {
        result.outcome = Outcome::Error;
        result.reason = Some(format!(
            "declared completion reached before {} required controller input events",
            execution.remaining_inputs
        ));
        return;
    }
    if !attempted {
        result.outcome = Outcome::Error;
        result.reason = Some(format!(
            "the declared stop {} was reached before any guest instruction was attempted; no guest work was performed and no comparisons were made",
            hex64(cpu.pc.0)
        ));
        return;
    }

    compare(case, machine, &mut result.comparisons);
    let c = &result.comparisons;
    (result.outcome, result.reason) = if !c.unavailable.is_empty() {
        (
            Outcome::Unsupported,
            Some(format!(
                "required observations unavailable: {}",
                c.unavailable.join(", ")
            )),
        )
    } else if c.failed > 0 {
        let first = c
            .first_mismatch
            .as_ref()
            .expect("a failed comparison is recorded");
        (
            Outcome::Fail,
            Some(format!(
                "{} of {} comparisons failed; first: {} expected {} actual {}",
                c.failed, c.expected, first.field, first.expected, first.actual
            )),
        )
    } else if c.performed == 0 || c.performed != c.expected {
        (
            Outcome::Error,
            Some("comparison set incomplete; cannot establish a pass".into()),
        )
    } else {
        (Outcome::Pass, None)
    };
}

/// Compare declared observations in manifest order at the completion boundary.
fn compare(case: &Case, machine: &Machine, out: &mut Comparisons) {
    let cpu = machine.observe_cpu();
    let pc = hex64(cpu.pc.0);
    let retired = cpu.time.ticks();
    let mut check = |field: String, expected: String, actual: Option<String>| match actual {
        None => out.unavailable.push(field),
        Some(actual) => {
            out.performed += 1;
            if actual == expected {
                out.passed += 1;
            } else {
                out.failed += 1;
                out.mismatches.push(Mismatch {
                    field,
                    expected,
                    actual,
                    pc: pc.clone(),
                    retired,
                });
            }
        }
    };
    if let Some(expected) = case.expected.retired {
        check(
            "retired".into(),
            expected.to_string(),
            Some(retired.to_string()),
        );
    }
    for &(gpr, expected) in &case.expected.registers {
        check(
            format!("gpr.r{gpr}"),
            hex64(expected),
            cpu.register(gpr).map(hex64),
        );
    }
    for (address, expected) in &case.expected.memory {
        check(
            format!("memory.{}", hex32(*address)),
            hex_bytes(expected),
            machine
                .observe_bytes(PhysicalAddress(*address), expected.len())
                .map(hex_bytes),
        );
    }
    if let Some(expected) = case.expected.video.as_ref() {
        let actual = machine.video_frame().ok().flatten();
        check(
            "video.width".into(),
            expected.width.to_string(),
            actual.map(|frame| frame.width.to_string()),
        );
        check(
            "video.height".into(),
            expected.height.to_string(),
            actual.map(|frame| frame.height.to_string()),
        );
        compare_bytes(
            "video.rgba5551_be",
            &expected.pixels,
            actual.map(|frame| frame.rgba5551_be.as_slice()),
            &mut check,
        );
    }
    if let Some(expected) = case.expected.audio.as_ref() {
        let actual = machine.audio_samples();
        check(
            "audio.capture".into(),
            "complete".into(),
            actual.map(|batch| {
                if batch.incomplete {
                    "incomplete".into()
                } else {
                    "complete".into()
                }
            }),
        );
        check(
            "audio.clock_hz".into(),
            expected.clock_hz.to_string(),
            actual.map(|batch| batch.clock_hz.to_string()),
        );
        check(
            "audio.clocks_per_sample".into(),
            expected.clocks_per_sample.to_string(),
            actual.map(|batch| batch.clocks_per_sample.to_string()),
        );
        check(
            "audio.frames".into(),
            expected.frames.to_string(),
            actual.map(|batch| batch.samples.len().to_string()),
        );
        let bytes: Option<Vec<_>> = actual.map(|batch| {
            batch
                .samples
                .iter()
                .flatten()
                .flat_map(|sample| sample.to_be_bytes())
                .collect()
        });
        compare_bytes(
            "audio.samples_be",
            &expected.pcm,
            bytes.as_deref(),
            &mut check,
        );
    }
    if let Some(expected) = case.expected.last_controller_sample {
        check(
            "input.last_controller_sample".into(),
            expected.to_string(),
            machine
                .last_controller_sample()
                .map(|time| time.ticks().to_string()),
        );
    }
    out.first_mismatch = out.mismatches.first().cloned();
}

fn compare_bytes(
    field: &str,
    expected: &ExpectedBytes,
    actual: Option<&[u8]>,
    check: &mut impl FnMut(String, String, Option<String>),
) {
    match expected {
        ExpectedBytes::Exact(expected) => {
            check(field.into(), hex_bytes(expected), actual.map(hex_bytes))
        }
        ExpectedBytes::Sha256(expected) => check(
            format!("{field}.sha256"),
            expected.clone(),
            actual.map(|bytes| lower_hex(&Sha256::digest(bytes))),
        ),
    }
}

pub fn report(cases: Vec<CaseResult>) -> Report {
    let mut summary = Summary {
        selected: cases.len(),
        ..Summary::default()
    };
    for case in &cases {
        *match case.outcome {
            Outcome::Pass => &mut summary.pass,
            Outcome::Fail => &mut summary.fail,
            Outcome::Skip => &mut summary.skip,
            Outcome::Unsupported => &mut summary.unsupported,
            Outcome::TimedOut => &mut summary.timed_out,
            Outcome::Error => &mut summary.error,
        } += 1;
    }
    Report {
        format: RESULT_FORMAT,
        version: RESULT_VERSION,
        pinch64_version: pinch64_core::VERSION,
        host: Host {
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
        },
        cases,
        summary,
    }
}

impl Report {
    /// Success requires at least one pass and no non-pass other than explicit skips.
    pub fn succeeded(&self) -> bool {
        let s = &self.summary;
        s.pass > 0 && s.pass + s.skip == s.selected
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("result types serialize")
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for case in &self.cases {
            let name = case.case.as_deref().unwrap_or("<unidentified>");
            let _ = writeln!(
                out,
                "case {name} ({}): {}",
                case.manifest,
                case.outcome.as_str()
            );
            if let Some(reason) = &case.reason {
                let _ = writeln!(out, "  reason: {reason}");
            }
            if let Some(requested) = &case.backend.requested {
                let executed = case.backend.executed.unwrap_or("none");
                let _ = writeln!(out, "  backend: requested {requested}, executed {executed}");
            }
            if let (Some(stop), Some(pc), Some(retired)) = (
                case.completion.stop_reason,
                &case.completion.pc,
                case.completion.retired,
            ) {
                let detail = case
                    .completion
                    .stop_detail
                    .as_deref()
                    .map(|d| format!(" ({d})"))
                    .unwrap_or_default();
                let budget = case
                    .budgets
                    .instructions
                    .as_ref()
                    .map(|b| format!(", instruction budget {}/{}", b.used, b.limit))
                    .unwrap_or_default();
                let _ = writeln!(
                    out,
                    "  stop: {stop}{detail} at {pc} after {retired} retired{budget}"
                );
            }
            let c = &case.comparisons;
            let _ = writeln!(
                out,
                "  comparisons: {} expected, {} performed, {} passed, {} failed, {} unavailable",
                c.expected,
                c.performed,
                c.passed,
                c.failed,
                c.unavailable.len()
            );
            if let Some(m) = &c.first_mismatch {
                let _ = writeln!(
                    out,
                    "  first mismatch: {} expected {} actual {} at pc {} retired {}",
                    m.field, m.expected, m.actual, m.pc, m.retired
                );
            }
            let t = &case.budgets.trace;
            if t.limit > 0 {
                if let Some(start) = t.from_retired {
                    let _ = writeln!(out, "  trace start: after {start} retired");
                }
                let _ = writeln!(
                    out,
                    "  trace: {} recorded, limit {}, {} dropped{}",
                    t.recorded,
                    t.limit,
                    t.dropped,
                    if t.truncated { ", truncated" } else { "" }
                );
            }
            if case.outcome != Outcome::Pass {
                let _ = writeln!(out, "  reproduce: {}", case.reproduce);
            }
        }
        let s = &self.summary;
        let _ = writeln!(
            out,
            "summary: {} selected; pass {}, fail {}, skip {}, unsupported {}, timed_out {}, error {}",
            s.selected, s.pass, s.fail, s.skip, s.unsupported, s.timed_out, s.error
        );
        out
    }
}

#[cfg(feature = "native-cpu")]
pub(crate) fn native_execution(stats: pinch64_core::NativeCpuStats) -> serde_json::Value {
    serde_json::json!({
        "engine": "native",
        "entries": stats.entries,
        "zero_retirement_entries": stats.zero_retirement_entries,
        "iterations": stats.iterations,
        "side_exits": stats.side_exits,
        "native_retired": stats.retired,
        "reference_retired": stats.reference_retired,
        "byte_reads": stats.byte_reads,
        "byte_writes": stats.byte_writes,
        "word_reads": stats.reads,
        "halfword_reads": stats.halfword_reads,
        "halfword_writes": stats.halfword_writes,
        "word_writes": stats.writes,
        "doubleword_reads": stats.doubleword_reads,
        "doubleword_writes": stats.doubleword_writes,
        "data_fills": stats.data_fills,
        "compiled_regions": stats.compiled_regions,
        "compiled_bytes": stats.compiled_bytes,
        "compilation_ns": stats.compilation_ns as u64,
        "changed_code": stats.changed_code,
        "fallback": {
            "unsupported_region": stats.unsupported_region,
            "instruction_view": stats.instruction_view,
            "data_guard": stats.data_guard,
            "observation_boundary": stats.observation_boundary,
            "compile_failure": stats.compile_failure,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pinch64_core::{Access, GuestTime};

    #[cfg(feature = "native-cpu")]
    #[test]
    fn native_entries_include_guards_that_exit_without_guest_work() {
        let report = native_execution(pinch64_core::NativeCpuStats {
            entries: 7,
            zero_retirement_entries: 2,
            side_exits: 5,
            ..Default::default()
        });
        assert_eq!(report["entries"], 7);
        assert_eq!(report["zero_retirement_entries"], 2);
        assert_eq!(report["side_exits"], 5);
    }

    #[cfg(feature = "native-cpu")]
    #[test]
    fn native_transfer_counts_keep_access_widths_separate() {
        let report = native_execution(pinch64_core::NativeCpuStats {
            byte_reads: 5,
            byte_writes: 5,
            halfword_reads: 9,
            halfword_writes: 11,
            writes: 3,
            doubleword_reads: 13,
            doubleword_writes: 7,
            data_fills: 17,
            ..Default::default()
        });
        assert_eq!(report["byte_reads"], 5);
        assert_eq!(report["byte_writes"], 5);
        assert_eq!(report["halfword_reads"], 9);
        assert_eq!(report["halfword_writes"], 11);
        assert_eq!(report["word_writes"], 3);
        assert_eq!(report["doubleword_reads"], 13);
        assert_eq!(report["doubleword_writes"], 7);
        assert_eq!(report["data_fills"], 17);
    }

    #[test]
    fn rsp_unsupported_exit_has_its_own_pc_and_opcode() {
        let exit = ExecutionExit::RspUnsupportedInstruction {
            pc: 0x14,
            word: 0xffff_ffff,
        };
        assert_eq!(classify_exit(exit), Outcome::Unsupported);
        assert_eq!(
            stop_reason(exit),
            (
                "rsp_unsupported_instruction",
                Some("RSP PC 0x014, word 0xFFFFFFFF".into()),
            )
        );
    }

    #[test]
    fn only_the_declared_stop_classifies_as_pass() {
        let address = VirtualAddress(0xffff_ffff_a000_2001);
        let cases = [
            (ExecutionExit::ReachedPc, Outcome::Pass),
            (ExecutionExit::BudgetExhausted, Outcome::TimedOut),
            (
                ExecutionExit::AddressError {
                    address,
                    access: Access::Load,
                },
                Outcome::Fail,
            ),
            (
                ExecutionExit::UnsupportedInstruction { word: 0x0000_0018 },
                Outcome::Unsupported,
            ),
            (
                ExecutionExit::UnsupportedAddress {
                    address,
                    access: Access::Fetch,
                },
                Outcome::Unsupported,
            ),
            (ExecutionExit::UnknownTarget, Outcome::Unsupported),
            (ExecutionExit::RejectedAssumption, Outcome::Unsupported),
            (
                ExecutionExit::EventDue {
                    at: GuestTime::from_ticks(1),
                },
                Outcome::Error,
            ),
            (ExecutionExit::RetirementExhausted, Outcome::Error),
            (ExecutionExit::RdpOutputPending, Outcome::Error),
        ];
        for (exit, outcome) in cases {
            assert_eq!(classify_exit(exit), outcome, "{exit:?}");
        }
    }

    fn result(outcome: Outcome) -> CaseResult {
        blank(
            Path::new("x.json"),
            outcome,
            String::new(),
            Budgets::default(),
        )
    }

    /// Snapshot restoration through the same execution, comparison and result
    /// encoding path that `pinch64 case run` uses.
    #[test]
    fn restored_continuation_reaches_the_same_result() {
        let manifest =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../cases/m0-integer-seed/case.json");
        let case = case::load(&manifest).unwrap();
        let program = std::fs::read(&case.program_path).unwrap();
        let budgets = Budgets::default();
        let finish = |machine: &mut Machine| {
            let execution = execute(
                machine,
                case.stop_at_pc,
                case.instruction_budget,
                budgets,
                &[],
            );
            let mut result = declared(&manifest, &case, budgets);
            conclude(&case, machine, execution, &mut result);
            (
                result.outcome,
                serde_json::to_value(&result.completion).unwrap(),
                serde_json::to_value(&result.comparisons).unwrap(),
                machine.state_digest(),
            )
        };

        let mut straight = load(&case, &program).unwrap();
        let expected = finish(&mut straight);
        assert_eq!(expected.0, Outcome::Pass);

        // Stop inside the first loop iteration, snapshot, finish, then restore
        // the completed machine to that boundary and finish again.
        let mut machine = load(&case, &program).unwrap();
        let prefix = execute(&mut machine, case.stop_at_pc, 8, budgets, &[]);
        assert_eq!(prefix.exit, ExecutionExit::BudgetExhausted);
        assert_eq!(prefix.used, 8);
        let snapshot = machine.snapshot();
        let continued = finish(&mut machine);
        machine.restore(&snapshot);
        assert_eq!(machine.observe_cpu().time.ticks(), 8);
        let restored = finish(&mut machine);

        assert_eq!(continued, expected);
        assert_eq!(restored, expected);
    }

    #[test]
    fn aggregate_exposes_every_outcome_and_requires_a_pass() {
        let all = report(
            [
                Outcome::Pass,
                Outcome::Fail,
                Outcome::Skip,
                Outcome::Unsupported,
                Outcome::TimedOut,
                Outcome::Error,
            ]
            .map(result)
            .into(),
        );
        let s = &all.summary;
        assert_eq!(
            (
                s.selected,
                s.pass,
                s.fail,
                s.skip,
                s.unsupported,
                s.timed_out,
                s.error
            ),
            (6, 1, 1, 1, 1, 1, 1)
        );
        assert!(!all.succeeded());
        assert!(report(vec![result(Outcome::Pass), result(Outcome::Skip)]).succeeded());
        assert!(!report(vec![result(Outcome::Skip)]).succeeded());
        assert!(!report(Vec::new()).succeeded());
    }
}
