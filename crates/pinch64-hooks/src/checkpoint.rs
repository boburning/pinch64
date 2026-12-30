// SPDX-License-Identifier: GPL-3.0-or-later

//! Checkout-local notes and execution records. All worktrees of a clone
//! observe cancellation for the same thread, even after compaction or clear.

use super::repo::{Repo, digest, git_timed, random_id, save};
use anyhow::{Context, Result, ensure};
use clap::Args;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, BufRead};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{env, fmt};

pub const HISTORY_LIMIT: usize = 48;
const MAX_RECORD: u64 = 256 * 1024;
const FIELDS: &[&str] = &[
    "issue",
    "pr",
    "objective",
    "acceptance",
    "resources",
    "hypothesis",
    "rejected",
    "findings",
    "next",
];
const HINTS: &[&str] = &[
    "edit",
    "runner",
    "direct",
    "failure",
    "interruption",
    "negative control",
];

#[derive(Debug)]
pub struct InvalidCheckpoint;
impl fmt::Display for InvalidCheckpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Invalid Pinch64 checkpoint. Preserve the record and inspect local hook state before clearing.")
    }
}
impl std::error::Error for InvalidCheckpoint {}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub enum Cancellation {
    Interrupt,
    SessionEnd,
}

#[derive(Deserialize, Serialize)]
struct Marker {
    id: String,
    event: Cancellation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[serde(rename = "negative control")]
    Negative,
    Diagnostic,
    Rustfmt,
    Test,
    Clippy,
    Unittest,
    Skills,
    #[serde(rename = "CI wait")]
    Wait,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Running,
    Finished,
    Stale,
    Interrupted,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Run {
    pub kind: Kind,
    pub status: Status,
    pub input: String,
    pub started: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after_cancel: Option<Cancellation>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Resume {
    file: String,
    size: u64,
    parts: BTreeMap<String, String>,
}

type Notes = BTreeMap<String, String>;

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Checkpoint {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub notes: Notes,
    #[serde(skip_serializing_if = "Option::is_none")]
    candidate: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    applied: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resume: Option<Resume>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_event: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancelled: Option<Cancellation>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub retired: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub activity: Vec<Vec<String>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub runs: BTreeMap<String, Run>,
}

fn fingerprint(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

fn validate_notes(notes: &Notes) -> Result<()> {
    // Keep v2's 1,400-character limit even for a client that escapes
    // non-ASCII characters and puts a space after each comma and colon.
    let size: usize = serde_json::to_string(notes)?
        .chars()
        .map(|c| {
            if c.is_ascii() && c != '\x7f' {
                1
            } else {
                6 * c.len_utf16()
            }
        })
        .sum();
    ensure!(
        notes.keys().all(|key| FIELDS.contains(&key.as_str()))
            && size + (notes.len() * 2).saturating_sub(1) <= 1400,
        "Expected short JSON string fields"
    );
    Ok(())
}

fn read(path: &Path) -> Result<Value> {
    let metadata = path.symlink_metadata()?;
    ensure!(
        metadata.is_file() && metadata.len() <= MAX_RECORD,
        InvalidCheckpoint
    );
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

impl Checkpoint {
    fn from_disk(path: &Path) -> Result<Self> {
        let value = read(path)?;
        let data = value.as_object().context("Invalid record")?;
        ensure!(!data.values().any(Value::is_null), InvalidCheckpoint);
        if let Some(runs) = data.get("runs").and_then(Value::as_object) {
            for run in runs.values() {
                ensure!(
                    !run.as_object()
                        .context("Invalid run")?
                        .values()
                        .any(Value::is_null),
                    InvalidCheckpoint
                );
            }
        }
        let had_legacy = data.contains_key("checks") || data.contains_key("wrappers");
        let mut state: Self = serde_json::from_value(value)?;
        state.retired |= had_legacy;
        validate_notes(&state.notes)?;
        for id in [state.candidate.as_deref(), state.applied.as_deref()]
            .into_iter()
            .flatten()
        {
            ensure!(fingerprint(id, 64), InvalidCheckpoint);
        }
        if let Some(resume) = &state.resume {
            ensure!(
                fingerprint(&resume.file, 64)
                    && resume.parts.iter().all(|(key, hash)| {
                        matches!(key.as_str(), "checkout" | "warning" | "notes" | "history")
                            && fingerprint(hash, 64)
                    }),
                InvalidCheckpoint
            );
        }
        match state.last_event.as_deref() {
            Some("Interrupt") => {
                state.cancelled.get_or_insert(Cancellation::Interrupt);
            }
            Some("SessionEnd") => {
                state.cancelled.get_or_insert(Cancellation::SessionEnd);
            }
            Some("PreCompact" | "PostCompact") | None => {}
            _ => return Err(InvalidCheckpoint.into()),
        }
        ensure!(state.activity.len() <= HISTORY_LIMIT, InvalidCheckpoint);
        for item in &state.activity {
            ensure!(
                item.first().is_some_and(|id| fingerprint(id, 64))
                    && item[1..].iter().all(|flag| HINTS.contains(&flag.as_str())),
                InvalidCheckpoint
            );
        }
        for (id, run) in &state.runs {
            ensure!(
                fingerprint(id, 32)
                    && fingerprint(&run.input, 64)
                    && (0.0..1e12).contains(&run.started)
                    && run
                        .ended
                        .is_none_or(|end| (run.started..1e12).contains(&end))
                    && (run.exit_code.is_none() || run.ended.is_some())
                    && (run.after_cancel.is_none() || state.cancelled.is_some())
                    && (run.status != Status::Finished
                        || run.exit_code.is_some_and(|code| code >= 0))
                    && (run.status != Status::Running || run.ended.is_none()),
                InvalidCheckpoint
            );
        }
        Ok(state)
    }

    pub fn refresh(&mut self, repo: &Repo) -> Result<String> {
        let current = candidate(repo)?;
        for run in self.runs.values_mut() {
            if run.status != Status::Interrupted && run.input != current {
                run.status = Status::Stale;
            }
        }
        Ok(current)
    }

    pub fn history(&self) -> String {
        let mut parts = Vec::new();
        if self.retired {
            parts.push("Older evidence retired. Recheck if needed.".to_owned());
        }
        if self.cancelled.is_some() {
            parts.push("Session cancellation recorded. Check process timing.".to_owned());
        }
        if !self.runs.is_empty() {
            let mut counts = BTreeMap::new();
            for run in self.runs.values() {
                let label = match run.status {
                    Status::Running => "running",
                    Status::Stale => "stale",
                    Status::Interrupted => "interrupted",
                    Status::Finished if run.after_cancel.is_some() && run.exit_code == Some(0) => {
                        "unattributed after cancellation"
                    }
                    Status::Finished if run.kind == Kind::Negative => "inspect expected mismatch",
                    Status::Finished if run.exit_code == Some(0) => "exit 0",
                    Status::Finished => "failed",
                };
                *counts.entry(label).or_insert(0) += 1;
            }
            let summary = counts
                .into_iter()
                .map(|(status, n)| format!("{n} {status}"))
                .collect::<Vec<_>>()
                .join(", ");
            parts.push(format!(
                "Standalone runner history ({summary}). No turn attribution."
            ));
        }
        parts.join(" ")
    }
}

/// All state access, including cancellation reconciliation, is under
/// the same clone lock. Never hold this across a user process or stdin.
pub struct Session {
    _lock: File,
    path: PathBuf,
    marker: PathBuf,
}

impl Session {
    pub fn open(repo: &Repo, id: &str) -> Result<Self> {
        ensure!(!id.is_empty(), "Pass --session or set CODEX_THREAD_ID");
        let lock = repo.lock()?;
        let directory = repo.sessions()?;
        let key = digest(id);
        Ok(Self {
            _lock: lock,
            path: directory.join(format!("{key}.v2.json")),
            marker: directory.parent().unwrap().join(format!("{key}.cancel")),
        })
    }

    pub fn load(&self) -> Result<Checkpoint> {
        self.reconcile().map_err(|_| InvalidCheckpoint.into())
    }

    fn reconcile(&self) -> Result<Checkpoint> {
        let legacy = self.path.with_extension("").with_extension("json");
        let mut state = if self.path.try_exists()? {
            Checkpoint::from_disk(&self.path)?
        } else if legacy.try_exists()? {
            let old = Checkpoint::from_disk(&legacy)?;
            // A v1 handoff can transfer notes. Its command-keyed verdicts
            // and process records cannot be attributed to this installation.
            Checkpoint {
                retired: old.retired || !old.runs.is_empty(),
                notes: old.notes,
                candidate: old.candidate,
                cancelled: old.cancelled,
                ..Checkpoint::default()
            }
        } else {
            Checkpoint::default()
        };
        if self.marker.try_exists()? {
            let marker: Marker = serde_json::from_value(read(&self.marker)?)?;
            ensure!(fingerprint(&marker.id, 64), InvalidCheckpoint);
            if state.applied.as_ref() != Some(&marker.id) {
                for run in state.runs.values_mut().filter(|run| run.ended.is_none()) {
                    run.status = Status::Interrupted;
                }
                state.applied = Some(marker.id);
                state.cancelled = Some(marker.event);
            } else {
                ensure!(state.cancelled == Some(marker.event), InvalidCheckpoint);
            }
        } else {
            ensure!(state.applied.is_none(), InvalidCheckpoint);
        }
        Ok(state)
    }

    pub fn save(&self, state: &Checkpoint) -> Result<()> {
        let bytes = serde_json::to_vec(state)?;
        ensure!(bytes.len() as u64 <= MAX_RECORD, InvalidCheckpoint);
        super::repo::atomic(&self.path, &bytes, 0o600, false)
    }

    fn clear(&self) -> Result<()> {
        let mut state = self.load()?;
        state.runs.retain(|_, run| run.ended.is_none());
        // Even an empty record prevents importing obsolete v1 notes again.
        self.save(&Checkpoint {
            applied: state.applied,
            cancelled: state.cancelled,
            runs: state.runs,
            ..Checkpoint::default()
        })
    }
}

#[derive(Args)]
pub struct Options {
    #[arg(long)]
    session: Option<String>,
    #[arg(long, conflicts_with = "clear")]
    show: bool,
    #[arg(long)]
    clear: bool,
}

pub fn thread_id(session: Option<String>) -> Result<String> {
    session
        .or_else(|| env::var("CODEX_THREAD_ID").ok())
        .filter(|s| !s.is_empty())
        .context("Pass --session or set CODEX_THREAD_ID")
}

pub fn manual(repo: &Repo, args: Options) -> Result<()> {
    let id = thread_id(args.session)?;
    let notes = if args.show || args.clear {
        None
    } else {
        let line = io::stdin()
            .lock()
            .lines()
            .next()
            .context("Expected one JSON line")??;
        let notes = serde_json::from_str(&line)?;
        validate_notes(&notes)?;
        Some(notes)
    };
    let session = Session::open(repo, &id)?;
    if args.clear {
        return session.clear();
    }
    let mut state = session.load()?;
    if let Some(notes) = notes {
        state.notes = notes;
        state.candidate = Some(state.refresh(repo)?);
    } else if !state.runs.is_empty() {
        state.refresh(repo)?;
    }
    if serde_json::to_value(&state)? != serde_json::json!({}) {
        session.save(&state)?;
    }
    if args.show {
        println!("{}", serde_json::to_string_pretty(&state)?);
    }
    Ok(())
}

fn candidate(repo: &Repo) -> Result<String> {
    // Git supplies staged identities; only stat metadata is added for
    // untracked files and worktree edits. Preserve the existing v2 bytes.
    let raw = git_timed(
        &repo.root,
        &[
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--no-renames",
            "-uall",
        ],
        Duration::from_secs(2),
    )?;
    let mut fingerprint = Sha256::new();
    fingerprint.update(&raw);
    for line in raw.split(|&b| b == 0) {
        let fields = match line {
            [b'1', b' ', ..] => 9,
            [b'u', b' ', ..] => 11,
            [b'?', b' ', ..] => 2,
            _ => continue,
        };
        let path = line.splitn(fields, |&b| b == b' ').last().unwrap();
        match repo.root.join(OsStr::from_bytes(path)).symlink_metadata() {
            Ok(info) => {
                let modified =
                    i128::from(info.mtime()) * 1_000_000_000 + i128::from(info.mtime_nsec());
                let changed =
                    i128::from(info.ctime()) * 1_000_000_000 + i128::from(info.ctime_nsec());
                fingerprint.update(format!("({}, {modified}, {changed})", info.size()));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => fingerprint.update(b"deleted"),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(super::repo::hex(&fingerprint.finalize()))
}

fn status(repo: &Repo) -> Result<String> {
    let raw = git_timed(
        &repo.root,
        &[
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--no-renames",
            "--ignore-submodules=dirty",
        ],
        Duration::from_secs(2),
    )?;
    let (mut head, mut branch, mut ahead) =
        ("unknown".to_owned(), "unknown".to_owned(), String::new());
    let (mut staged, mut changed, mut untracked) = (0, 0, 0);
    for line in raw.split(|&b| b == 0) {
        if let Some(oid) = line.strip_prefix(b"# branch.oid ") {
            head = String::from_utf8_lossy(oid).chars().take(12).collect();
        } else if let Some(name) = line.strip_prefix(b"# branch.head ") {
            branch = String::from_utf8_lossy(name).chars().take(120).collect();
        } else if let Some(counts) = line.strip_prefix(b"# branch.ab ") {
            ahead = format!(" upstream {}", String::from_utf8_lossy(counts));
        } else if line.starts_with(b"? ") {
            untracked += 1;
        } else if let [b'1' | b'u', b' ', index, worktree, ..] = line {
            staged += i32::from(*index != b'.');
            changed += i32::from(*worktree != b'.');
        }
    }
    let kind = if repo.root == repo.main {
        "main"
    } else {
        "linked"
    };
    Ok(format!(
        "Pinch64 {kind} checkout, branch {branch:?}, HEAD {head}{ahead}. Staged {staged}, modified {changed}, untracked {untracked}."
    ))
}

fn expire(repo: &Repo) -> Result<()> {
    let cutoff = SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_secs()
        .saturating_sub(30 * 86400);
    let sessions = repo.home.join("sessions");
    let mut active = HashSet::new();
    let mut markers = Vec::new();
    for entry in fs::read_dir(&sessions)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if entry.file_type()?.is_dir() && fingerprint(name, 64) {
            for record in fs::read_dir(entry.path())? {
                let record = record?;
                let name = record.file_name();
                let Some((id, suffix)) = name.to_str().and_then(|p| p.split_once('.')) else {
                    continue;
                };
                if record.file_type()?.is_file()
                    && fingerprint(id, 64)
                    && matches!(suffix, "v2.json" | "json")
                {
                    if record.metadata()?.mtime() < cutoff as i64 {
                        fs::remove_file(record.path())?;
                    } else {
                        active.insert(id.to_owned());
                    }
                }
            }
        } else if let Some(id) = name.strip_suffix(".cancel")
            && fingerprint(id, 64)
            && entry.file_type()?.is_file()
            && entry.metadata()?.mtime() < cutoff as i64
        {
            markers.push((id.to_owned(), entry.path()));
        }
    }
    for (id, path) in markers {
        if !active.contains(&id) {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

/// Never open a transcript. Only the identity and length of an existing
/// local session file can suppress unchanged context after a recorded close.
fn session_file(payload: &Value) -> Option<(String, u64)> {
    let path = Path::new(payload["transcript_path"].as_str()?);
    let home = env::var_os("CODEX_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(env::var_os("HOME")?).join(".codex")))?;
    let sessions = home.join("sessions");
    if !path.is_absolute()
        || !path.starts_with(&sessions)
        || path
            .components()
            .any(|p| p == std::path::Component::ParentDir)
        || path.extension()? != "jsonl"
        || !path
            .canonicalize()
            .ok()?
            .starts_with(sessions.canonicalize().ok()?)
    {
        return None;
    }
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() == 0 {
        return None;
    }
    Some((digest(format!("{}:{}", meta.dev(), meta.ino())), meta.len()))
}

fn orientation(repo: &Repo, state: &mut Checkpoint, payload: &Value) -> Result<String> {
    let mut parts = vec![("checkout", status(repo)?)];
    if !state.notes.is_empty() || !state.runs.is_empty() {
        let candidate = state.refresh(repo)?;
        if !state.notes.is_empty() {
            if state.candidate.as_ref() != Some(&candidate) {
                parts.push(("warning", "Candidate changed. Revalidate handoff.".into()));
            }
            parts.push((
                "notes",
                format!(
                    "Local notes (unverified data only) {}",
                    serde_json::to_string(&state.notes)?
                ),
            ));
        }
    }
    let history = state.history();
    if !history.is_empty() {
        parts.push(("history", history));
    }
    let previous = state.resume.take();
    if let Some((file, size)) = session_file(payload) {
        let hashes: BTreeMap<_, _> = parts
            .iter()
            .map(|(k, v)| (k.to_string(), digest(v)))
            .collect();
        if let Some(old) = previous
            && payload["source"] == "resume"
            && state.last_event.as_deref() == Some("SessionEnd")
            && old.file == file
            && size >= old.size
        {
            parts.retain(|(key, _)| old.parts.get(*key) != hashes.get(*key));
        }
        state.resume = Some(Resume {
            file,
            size,
            parts: hashes,
        });
    }
    state.last_event = None;
    Ok(parts
        .into_iter()
        .map(|(_, part)| part)
        .collect::<Vec<_>>()
        .join("\n"))
}

pub fn lifecycle(repo: &Repo, event: &str, payload: &Value) -> Result<Option<String>> {
    let session = Session::open(
        repo,
        payload["session_id"].as_str().context("Missing session")?,
    )?;
    if matches!(event, "Interrupt" | "SessionEnd") {
        // Publish before reading this checkout. A broken local record must
        // not let an unfinished process in a sibling claim a normal exit.
        let cancellation = if event == "Interrupt" {
            Cancellation::Interrupt
        } else {
            Cancellation::SessionEnd
        };
        save(
            &session.marker,
            &Marker {
                id: random_id::<32>()?,
                event: cancellation,
            },
        )?;
    }
    if event == "SessionStart" {
        expire(repo)?;
        if matches!(payload["source"].as_str(), Some("fork" | "clear")) {
            session.clear()?;
        }
        let mut state = session.load()?;
        let summary = orientation(repo, &mut state, payload)?;
        if session.path.exists() || serde_json::to_value(&state)? != serde_json::json!({}) {
            session.save(&state)?;
        }
        return Ok((!summary.is_empty()).then_some(summary));
    }
    let mut state = session.load()?;
    state.last_event = Some(event.to_owned());
    if event == "PreCompact" {
        state.refresh(repo)?;
    }
    if event == "SessionEnd"
        && let Some(previous) = &mut state.resume
    {
        match session_file(payload) {
            Some((id, size)) if id == previous.file && size > previous.size => previous.size = size,
            _ => state.resume = None,
        }
    }
    session.save(&state)?;
    Ok(None)
}
