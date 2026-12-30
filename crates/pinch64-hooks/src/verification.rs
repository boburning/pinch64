// SPDX-License-Identifier: GPL-3.0-or-later

//! Tool events hint at outcomes. Only the explicit runner records an exit,
//! and it can only finish the invocation it started.

use super::checkpoint::{HISTORY_LIMIT, Kind, Run, Session, Status, thread_id};
use super::repo::{Repo, digest, git, random_id, resolve};
use super::selection::classify;
use anyhow::{Context, Result};
use clap::Args;
use rustix::process::{Pid, Signal, kill_process};
use serde_json::Value;
use signal_hook::consts::{SIGINT, SIGTERM};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Command, ExitCode, ExitStatus};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn category(args: &[&str]) -> Option<Kind> {
    let [program, command, rest @ ..] = args else {
        return None;
    };
    if args.iter().any(|arg| {
        matches!(
            *arg,
            "--help" | "-h" | "--version" | "--list" | "--no-run" | "--dry-run"
        )
    }) {
        return None;
    }
    let exe = Path::new(program).file_name()?.to_str()?;
    if args.windows(2).any(|words| words == ["case", "run"])
        && (matches!(exe, "pinch64" | "pinch64-headless")
            || (exe == "cargo" && *command == "run" && rest.contains(&"pinch64-headless")))
    {
        return Some(
            if args
                .iter()
                .any(|arg| Path::new(arg).ends_with("mismatch-control.json"))
            {
                Kind::Negative
            } else {
                Kind::Diagnostic
            },
        );
    }
    match (exe, *command, rest) {
        ("cargo", "fmt", _) if rest.contains(&"--check") => Some(Kind::Rustfmt),
        ("cargo", "test", _) => Some(Kind::Test),
        ("cargo", "clippy", _) => Some(Kind::Clippy),
        ("cargo", "xtask", ["skills"]) => Some(Kind::Skills),
        ("cargo", "xtask", ["ci", "wait", ..]) => Some(Kind::Wait),
        ("cargo", "xtask", ["ci", "verify", _]) => Some(Kind::Test),
        ("python" | "python3", _, _) => {
            let mut args = &args[1..];
            while let ["-I" | "-B" | "-IB" | "-BI", tail @ ..] = args {
                args = tail;
            }
            match args {
                ["-m", "unittest", ..] => Some(Kind::Unittest),
                _ => None,
            }
        }
        _ => None,
    }
}

fn hints(event: &str, payload: &Value) -> BTreeSet<&'static str> {
    if payload["tool_name"] == "apply_patch" {
        return if event == "PostToolUse" {
            BTreeSet::from(["edit"])
        } else {
            BTreeSet::new()
        };
    }
    let command = payload["tool_input"]["command"]
        .as_str()
        .unwrap_or_default();
    if command.contains(r#""$hooks" run "#)
        || command.contains("pinch64-hooks") && command.contains(" run ")
        || command.contains("cargo xtask hooks run ")
    {
        return BTreeSet::from(["runner"]);
    }
    if command.contains([';', '&', '|', '<', '>', '\n', '\x60', '$']) {
        return BTreeSet::new();
    }
    let args = shlex::split(command).unwrap_or_default();
    match category(&args.iter().map(String::as_str).collect::<Vec<_>>()) {
        None => return BTreeSet::new(),
        Some(Kind::Negative) => return BTreeSet::from(["negative control"]),
        _ => {}
    }
    let mut flags = BTreeSet::from(["direct"]);
    let response = &payload["tool_response"];
    if event == "PostToolUse" {
        for source in [response, &response["metadata"]] {
            if [
                "interrupted",
                "timed_out",
                "timedOut",
                "cancelled",
                "timeout",
            ]
            .iter()
            .any(|key| source[*key] == true)
            {
                flags.insert("interruption");
            }
            if ["exit_code", "exitCode"]
                .iter()
                .any(|key| source[*key].as_i64().is_some_and(|code| code != 0))
            {
                flags.insert("failure");
            }
        }
    }
    flags
}

fn from_event(repo: &Repo, payload: &Value) -> Result<(Session, String)> {
    let id = payload["session_id"].as_str().context("Missing session")?;
    let turn = digest(payload["turn_id"].as_str().context("Missing turn")?);
    Ok((Session::open(repo, id)?, turn))
}

pub fn observe(repo: &Repo, event: &str, payload: &Value) -> Result<()> {
    let flags = hints(event, payload);
    if flags.is_empty() {
        return Ok(());
    }
    let cwd = payload["tool_input"]["cwd"]
        .as_str()
        .or_else(|| payload["cwd"].as_str())
        .unwrap_or(".");
    if !resolve(&repo.root.join(cwd))?.starts_with(&repo.root) {
        return Ok(());
    }
    let (session, turn) = from_event(repo, payload)?;
    let mut state = session.load()?;
    let mut observed: BTreeSet<_> = flags.into_iter().map(str::to_owned).collect();
    if let Some(i) = state.activity.iter().position(|row| row[0] == turn) {
        observed.extend(state.activity.remove(i).into_iter().skip(1));
    }
    state
        .activity
        .push(std::iter::once(turn).chain(observed).collect());
    if state.activity.len() > HISTORY_LIMIT {
        state.activity.remove(0);
        state.retired = true;
    }
    if !state.runs.is_empty() {
        state.refresh(repo)?;
    }
    session.save(&state)
}

fn suggest(repo: &Repo) -> Result<String> {
    let raw = git(
        &repo.root,
        &[
            "diff",
            "--raw",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--ignore-submodules=none",
            "HEAD",
            "--",
        ],
    )?;
    let untracked = git(
        &repo.root,
        &["ls-files", "--others", "--exclude-standard", "-z"],
    )?;
    let paths: Vec<_> = raw
        .split(|&b| b == 0)
        .skip(1)
        .step_by(2)
        .chain(untracked.split(|&b| b == 0))
        .map(String::from_utf8_lossy)
        .collect();
    // CI also omits its emulator checks for the Android app, which is no prose.
    if untracked.is_empty()
        && matches!(classify(&raw, true), Some((true, _)))
        && !paths.iter().any(|path| path.starts_with("android/"))
    {
        return Ok("Check documentation links and whitespace.".into());
    }
    let mut advice = vec!["Check formatting and affected tests."];
    let suggestions: &[(&[&str], &str)] = &[
        (&["skills/"], "Run skill maintenance."),
        (
            &[
                "tools/",
                "crates/pinch64-hooks/",
                "crates/pinch64-xtask/",
                "crates/pinch64-ci/",
                "crates/pinch64-repo/",
                "crates/pinch64-package/",
            ],
            "Run affected tool tests.",
        ),
        (
            &["android/"],
            "Run cargo xtask android check, because CI does not build the app.",
        ),
        (
            &["cpu", "rsp", "core/"],
            "Check regressions and conformance.",
        ),
        (&["rdp", "graphics", "render"], "Check renderer fixtures."),
        (
            &["crates/pinch64-slint/"],
            "Check Slint controls and the native player.",
        ),
        (
            &["crates/pinch64-player/"],
            "Run the standalone player service tests.",
        ),
        (
            &[".github/", "AGENTS.md"],
            "Verify workflow and policy review.",
        ),
    ];
    for (keys, message) in suggestions {
        if paths
            .iter()
            .any(|path| keys.iter().any(|key| path.contains(key)))
        {
            advice.push(message);
        }
    }
    Ok(advice.join(" "))
}

pub fn completion(repo: &Repo, payload: &Value) -> Result<Option<String>> {
    if payload["permission_mode"] == "plan" || payload["stop_hook_active"] == true {
        return Ok(None);
    }
    let (session, turn) = from_event(repo, payload)?;
    let mut state = session.load()?;
    let Some(flags) = state.activity.iter().find(|row| row[0] == turn) else {
        return Ok(None);
    };
    let mut notes = Vec::new();
    for (key, note) in [
        (
            "direct",
            r#"Direct check outcome unknown. Inspect the exit or use "$(git rev-parse --path-format=absolute --git-common-dir)/pinch64-hooks" run -- COMMAND."#,
        ),
        ("failure", "Possible failure reported."),
        ("interruption", "Possible interruption reported."),
        (
            "negative control",
            "Negative control — inspect expected mismatch.",
        ),
        ("runner", "Verify this invocation's exit directly."),
    ] {
        if flags.iter().any(|f| f == key) {
            notes.push(note.to_owned());
        }
    }
    let edit = flags.iter().any(|flag| flag == "edit");
    if !state.runs.is_empty() {
        state.refresh(repo)?;
        session.save(&state)?;
    }
    drop(session);
    let history = state.history();
    if !history.is_empty() {
        notes.push(history);
    }
    if state.notes.get("findings").is_some_and(|s| !s.is_empty()) {
        notes.push("Review findings recorded.".to_owned());
    }
    if edit {
        notes.push(suggest(repo)?);
    }
    Ok((!notes.is_empty()).then(|| notes.join(" ")))
}

#[derive(Args)]
pub struct Options {
    #[arg(long)]
    session: Option<String>,
    #[arg(long, hide = true)]
    continue_once: bool,
    #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
    command: Vec<OsString>,
}

fn now() -> Result<f64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs_f64())
}

fn execute(command: &[OsString], signal: &AtomicUsize) -> Result<ExitStatus> {
    let mut child = Command::new(&command[0]).args(&command[1..]).spawn()?;
    let mut forwarded = false;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        let pending = signal.load(Ordering::Relaxed);
        if pending != 0 && !forwarded {
            // Terminal signals normally reach the whole process group. A
            // request delivered to the launcher alone must reach its child.
            let signal = if pending == SIGINT as usize {
                Signal::INT
            } else {
                Signal::TERM
            };
            let _ = kill_process(Pid::from_child(&child), signal);
            forwarded = true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub fn run(repo: &Repo, options: Options) -> Result<ExitCode> {
    let id = thread_id(options.session)?;
    let args: Vec<_> = options
        .command
        .iter()
        .map(|s| s.to_str().unwrap_or_default())
        .collect();
    let kind = category(&args).context("Supply a recognized check and a Codex session ID")?;
    if options.continue_once {
        eprintln!("Automatic continuation retired. Running once with advisory feedback.");
    }
    let interrupted = Arc::new(AtomicUsize::new(0));
    for signal in [SIGINT, SIGTERM] {
        signal_hook::flag::register_usize(signal, Arc::clone(&interrupted), signal as usize)?;
    }
    let identity = random_id::<16>()?;
    {
        let session = Session::open(repo, &id)?;
        let mut state = session.load()?;
        let input = state.refresh(repo)?;
        let signal = interrupted.load(Ordering::Relaxed);
        if signal != 0 {
            return Ok(ExitCode::from((128 + signal) as u8));
        }
        let run = Run {
            kind,
            input,
            started: now()?,
            status: Status::Running,
            after_cancel: state.cancelled,
            exit_code: None,
            ended: None,
        };
        state.runs.insert(identity.clone(), run);
        session.save(&state)?;
    }
    let result = execute(&options.command, &interrupted);
    let signal = interrupted.load(Ordering::Relaxed);
    if finish(repo, &id, &identity, signal, &result).is_err() {
        // The supplied check already ran. Never replace its exit status
        // with a checkpoint error or claim that evidence was persisted.
        eprintln!("Pinch64 checkpoint unavailable. Verify this execution directly.");
    }
    let status = result?;
    let code = if signal != 0 {
        128 + signal as i32
    } else {
        status
            .code()
            .unwrap_or_else(|| 128 + status.signal().unwrap_or_default())
    };
    Ok(ExitCode::from(code as u8))
}

fn finish(
    repo: &Repo,
    id: &str,
    identity: &str,
    signal: usize,
    result: &Result<ExitStatus>,
) -> Result<()> {
    let session = Session::open(repo, id)?;
    let mut state = session.load()?;
    if state.runs.contains_key(identity) {
        state.refresh(repo)?;
        let run = state.runs.get_mut(identity).unwrap();
        run.ended = Some(now()?.max(run.started));
        run.exit_code = result
            .as_ref()
            .ok()
            .and_then(|s| s.code().or_else(|| s.signal().map(|sig| -sig)));
        if signal != 0 || run.exit_code.is_none_or(|code| code < 0) {
            run.status = Status::Interrupted;
        } else if run.status == Status::Running {
            run.status = Status::Finished;
        }
        // Never evict an invocation that might yet publish its exit.
        let mut done: Vec<_> = state
            .runs
            .iter()
            .filter_map(|(id, r)| Some((r.ended?, id.clone())))
            .collect();
        done.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        for (_, id) in done.iter().take(done.len().saturating_sub(HISTORY_LIMIT)) {
            state.runs.remove(id);
            state.retired = true;
        }
        session.save(&state)?;
    }
    Ok(())
}
