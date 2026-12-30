// SPDX-License-Identifier: GPL-3.0-or-later

use crate::REPO;
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::collections::HashMap;
use std::io::Read;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

/// Pauses before each repeat of a failed watch GET. Together they cover an
/// interruption of about 15 seconds. A longer outage still ends the wait, so
/// its owner hears of it within about two minutes and not when the watch
/// budget runs out.
const WATCH_PAUSES: [Duration; 4] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
];
const READ_LIMIT: Duration = Duration::from_secs(20);
const TIMED_OUT: &str = "Command timed out";

/// Use the runner's own GitHub CLI credentials. HTTP validators belong to a
/// particular endpoint, so jobs can change while their workflow is unchanged.
#[derive(Default)]
pub struct GitHub {
    pub reads: usize,
    pub writes: usize,
    pub unchanged: usize,
    pub deadline: Option<Instant>,
    tags: HashMap<String, String>,
    public: bool,
    gh: Option<std::path::PathBuf>,
    pub interrupted: Option<Arc<AtomicBool>>,
}

impl GitHub {
    pub fn with_cli(path: std::path::PathBuf) -> Self {
        Self {
            gh: Some(path),
            ..Self::default()
        }
    }

    fn cli(&self) -> Command {
        Command::new(
            self.gh
                .as_deref()
                .unwrap_or_else(|| std::path::Path::new("gh")),
        )
    }

    pub fn public() -> Self {
        Self {
            public: true,
            ..Self::default()
        }
    }

    pub fn clear_cache(&mut self) {
        self.tags.clear();
    }

    pub fn get(&mut self, path: &str) -> Result<Value> {
        self.read(path, false, &[])?
            .context("Unexpected empty response")
    }

    pub fn get_conditional(&mut self, path: &str) -> Result<Option<Value>> {
        self.read(path, true, &[])
    }

    /// A long-running CI watch may repeat a GET that failed for a temporary
    /// reason. Keep this opt-in so release decisions and mutations stay
    /// single-shot.
    pub fn watch_read(&mut self, path: &str, conditional: bool) -> Result<Option<Value>> {
        self.read(path, conditional, &WATCH_PAUSES)
    }

    fn read(
        &mut self,
        path: &str,
        conditional: bool,
        pauses: &[Duration],
    ) -> Result<Option<Value>> {
        let endpoint = format!("repos/{REPO}/{path}");
        let mut command = if self.public {
            let mut curl = Command::new("curl");
            curl.args([
                "-q",
                "--silent",
                "--show-error",
                "--include",
                "--suppress-connect-headers",
            ])
            .arg(format!("https://api.github.com/{endpoint}"));
            curl
        } else {
            let mut gh = self.cli();
            gh.args(["api", "--hostname", "github.com", "--include", &endpoint])
                .env("GH_PROMPT_DISABLED", "1")
                .env("GH_NO_UPDATE_NOTIFIER", "1");
            gh
        };
        let tag = conditional.then(|| self.tags.get(path)).flatten();
        if let Some(tag) = tag {
            command.arg("-H").arg(format!("If-None-Match: {tag}"));
        }
        let interrupted = self.interrupted.as_deref();
        let mut pauses = pauses.iter();
        let (status, output) = loop {
            // Count every attempt. Each one has the read limit to itself and
            // all of them end at the watch deadline.
            self.reads += 1;
            let attempt = run_until(&mut command, self.deadline, READ_LIMIT, interrupted);
            let (Some(reason), Some(&pause)) = (transient(&attempt), pauses.next()) else {
                break attempt?;
            };
            let resume = Instant::now() + pause;
            if self.deadline.is_some_and(|end| resume >= end) {
                break attempt?;
            }
            eprintln!(
                "GitHub read failed ({reason}). Repeating it in {}s.",
                pause.as_secs()
            );
            while let Some(left) = resume.checked_duration_since(Instant::now()) {
                ensure!(
                    !interrupted.is_some_and(|f| f.load(Ordering::Relaxed)),
                    "Interrupted"
                );
                std::thread::sleep(left.min(Duration::from_millis(50)));
            }
        };
        let (value, etag) = response(status.success(), &output, tag.is_some())
            .with_context(|| format!("GitHub read failed for {path}"))?;
        if value.is_none() {
            self.unchanged += 1;
        } else if conditional {
            self.tags.remove(path);
            if let Some(tag) = etag {
                self.tags.insert(path.into(), tag);
            }
        }
        Ok(value)
    }
}

fn headers(output: &str) -> Result<(&str, &str, &str)> {
    let (head, body) = output
        .split_once("\r\n\r\n")
        .or_else(|| output.split_once("\n\n"))
        .context("Missing HTTP headers. Check CLI access")?;
    let mut status = head.lines().next().unwrap_or_default().split_whitespace();
    ensure!(
        status.next().is_some_and(|s| s.starts_with("HTTP/")),
        "Missing HTTP status"
    );
    let code = status.next().context("Missing HTTP status code")?;
    Ok((code, head, body))
}

/// Name the temporary reason a GET failed for, or `None` when the failure must
/// stand: an interruption, a missing program, or any reply that waiting a few
/// seconds cannot change, such as a refusal or a client error.
fn transient(attempt: &Result<(ExitStatus, String)>) -> Option<&'static str> {
    let (status, output) = match attempt {
        Ok(reply) => reply,
        Err(error) => return (error.to_string() == TIMED_OUT).then_some("no reply in time"),
    };
    let Ok((code, head, _)) = headers(output) else {
        // The CLI reports missing authentication with exit status 4 and no reply.
        return (!status.success() && status.code() != Some(4)).then_some("no HTTP response");
    };
    // Leave explicit backoff and exhausted API budgets to the operator.
    let free = head.lines().skip(1).all(|line| {
        let Some((name, value)) = line.split_once(':') else {
            return false;
        };
        let name = name.trim();
        !name.eq_ignore_ascii_case("retry-after")
            && (!name.eq_ignore_ascii_case("x-ratelimit-remaining")
                || value.trim().parse::<u64>().is_ok_and(|n| n > 0))
    });
    (code.len() == 3 && code.starts_with('5') && free).then_some("server error")
}

fn response(
    success: bool,
    output: &str,
    conditional: bool,
) -> Result<(Option<Value>, Option<String>)> {
    let (code, head, body) = headers(output)?;
    // gh also exits nonzero on HTTP 304.
    if conditional && code == "304" {
        return Ok((None, None));
    }
    ensure!(success && code == "200", "Unexpected HTTP {code}");
    let tag = head
        .lines()
        .filter_map(|s| s.split_once(':'))
        .find(|(k, _)| k.eq_ignore_ascii_case("etag"))
        .map(|(_, v)| v.trim().to_owned())
        .filter(|v| !v.is_empty());
    Ok((Some(serde_json::from_str(body)?), tag))
}

/// Bound every read, including the last check before reporting success. Drain
/// the pipe while waiting so a page larger than the pipe buffer cannot block.
pub fn capture(
    command: &mut Command,
    deadline: Option<Instant>,
    limit: Duration,
) -> Result<(bool, String)> {
    capture_until(command, deadline, limit, None)
}

fn read_deadline(deadline: Option<Instant>, limit: Duration) -> Instant {
    let end = Instant::now() + limit;
    deadline.map_or(end, |d| d.min(end))
}

pub fn capture_until(
    command: &mut Command,
    deadline: Option<Instant>,
    limit: Duration,
    interrupted: Option<&AtomicBool>,
) -> Result<(bool, String)> {
    let (status, output) = run_until(command, deadline, limit, interrupted)?;
    Ok((status.success(), output))
}

fn run_until(
    command: &mut Command,
    deadline: Option<Instant>,
    limit: Duration,
    interrupted: Option<&AtomicBool>,
) -> Result<(ExitStatus, String)> {
    let stopped = || interrupted.is_some_and(|flag| flag.load(Ordering::Relaxed));
    ensure!(!stopped(), "Interrupted");
    let end = read_deadline(deadline, limit);
    ensure!(Instant::now() < end, "CI watch deadline reached");
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("Could not start {:?}", command.get_program()))?;
    let mut pipe = child.stdout.take().expect("piped");
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        let _ = send.send(pipe.read_to_string(&mut text).map(|_| text));
    });
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let remaining = end
                    .checked_duration_since(Instant::now())
                    .context(TIMED_OUT)?;
                let output = receive
                    .recv_timeout(remaining)
                    .context("Command output timed out")??;
                ensure!(!stopped(), "Interrupted");
                return Ok((status, output));
            }
            Ok(None) if Instant::now() < end && !stopped() => {
                std::thread::sleep(Duration::from_millis(10))
            }
            result => {
                let _ = child.kill();
                let _ = child.wait();
                result?;
                ensure!(!stopped(), "Interrupted");
                bail!(TIMED_OUT);
            }
        }
    }
}

#[cfg(all(test, unix))]
#[path = "../tests/program/mod.rs"]
mod program;

#[cfg(unix)]
#[test]
fn short_budgets_and_ordinary_clients_never_repeat_a_request() {
    let dir = tempfile::tempdir().unwrap();
    let cli = dir.path().join("gh");
    program::write_program(
        &cli,
        r#"#!/bin/sh
echo "$*" >> "$0.calls"
printf 'HTTP/2 503\r\n\r\n'
exit 1
"#,
    );
    let mut client = GitHub::with_cli(cli);
    assert!(client.get("fresh").is_err());
    assert!(client.get_conditional("status").is_err());
    assert!(client.write("POST", "create", &Value::Null).is_err());
    client.deadline = Some(Instant::now() + Duration::from_secs(1));
    assert!(client.watch_read("jobs", true).is_err());
    assert_eq!((client.reads, client.writes), (3, 1));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("gh.calls"))
            .unwrap()
            .lines()
            .count(),
        4
    );
}

#[cfg(unix)]
#[test]
fn a_watch_read_repeats_temporary_failures_and_counts_every_attempt() {
    let dir = tempfile::tempdir().unwrap();
    let cli = dir.path().join("gh");
    // No reply, then two server errors, then the answer.
    program::write_program(
        &cli,
        r#"#!/bin/sh
echo "$*" >> "$0.calls"
case "$(wc -l < "$0.calls" | tr -d ' ')" in
  1) exit 1 ;;
  2) printf 'HTTP/2 502\r\n\r\n'; exit 1 ;;
  3) printf 'HTTP/2 503\r\nX-RateLimit-Remaining: 9\r\n\r\n'; exit 1 ;;
  *) printf 'HTTP/2 200\r\n\r\ntrue' ;;
esac
"#,
    );
    let calls = || {
        let text = std::fs::read_to_string(dir.path().join("gh.calls")).unwrap();
        text.lines().count()
    };
    let short = [Duration::from_millis(1); 4];
    let mut client = GitHub::with_cli(cli);
    assert_eq!(
        client.read("jobs", false, &short).unwrap(),
        Some(Value::Bool(true))
    );
    assert_eq!((client.reads, calls()), (4, 4));
    // Fewer pauses than failures leave the last failure standing.
    std::fs::remove_file(dir.path().join("gh.calls")).unwrap();
    assert!(client.read("jobs", false, &short[..2]).is_err());
    assert_eq!((client.reads, calls()), (7, 3));
}

#[cfg(unix)]
#[test]
fn only_a_temporary_failure_of_a_read_is_named_for_repeating() {
    use std::os::unix::process::ExitStatusExt;
    let reply = |code: i32, text: &str| Ok((ExitStatus::from_raw(code << 8), text.to_owned()));
    for (attempt, expected) in [
        (reply(1, ""), Some("no HTTP response")),
        (reply(1, "HTTP/2 500\r\n\r\n"), Some("server error")),
        (reply(1, "HTTP/2 502\n\n"), Some("server error")),
        (reply(0, "HTTP/2 504\r\n\r\n"), Some("server error")),
        (Err(anyhow::anyhow!(TIMED_OUT)), Some("no reply in time")),
        // A refusal, a limit, a client error or a stop must stand.
        (reply(4, ""), None),
        (reply(0, ""), None),
        (reply(1, "HTTP/2 401\r\n\r\n"), None),
        (reply(1, "HTTP/2 403\r\n\r\n"), None),
        (reply(1, "HTTP/2 404\r\n\r\n"), None),
        (reply(1, "HTTP/2 429\r\nRetry-After: 60\r\n\r\n"), None),
        (reply(1, "HTTP/2 503\r\nrEtRy-AfTeR: 120\r\n\r\n"), None),
        (
            reply(1, "HTTP/2 503\r\nX-RateLimit-Remaining: 0\r\n\r\n"),
            None,
        ),
        (reply(0, "HTTP/2 200\r\n\r\ntrue"), None),
        (reply(1, "HTTP/2 304\r\n\r\n"), None),
        (Err(anyhow::anyhow!("Interrupted")), None),
        (Err(anyhow::anyhow!("CI watch deadline reached")), None),
        (Err(anyhow::anyhow!("Could not start \"gh\"")), None),
    ] {
        assert_eq!(transient(&attempt), expected, "{attempt:?}");
    }
}

#[test]
fn conditional_response_requires_a_validator() {
    for newline in ["\n", "\r\n"] {
        let ok = format!("HTTP/2.0 200 OK{newline}ETag: xyz{newline}{newline}true");
        assert_eq!(
            response(true, &ok, false).unwrap(),
            (Some(Value::Bool(true)), Some("xyz".into()))
        );
        let same = format!("HTTP/2.0 304 Not Modified{newline}{newline}");
        assert_eq!(response(false, &same, true).unwrap(), (None, None));
        assert!(response(false, &same, false).is_err());
        assert!(response(false, &ok, true).is_err());
        assert!(response(true, "HTTP/2.0 500\n\n{}", true).is_err());
    }
}

#[test]
fn expired_deadline_does_not_launch() {
    let err = capture(
        Command::new("not-a-command").arg("never"),
        Some(Instant::now()),
        Duration::from_secs(20),
    )
    .unwrap_err();
    assert!(err.to_string().contains("deadline"));
}

#[cfg(unix)]
#[test]
fn stop_and_reap_a_slow_read() {
    let err = capture(
        Command::new("sleep").arg("20"),
        None,
        Duration::from_millis(30),
    )
    .unwrap_err();
    assert!(err.to_string().contains("timed out"));
}

impl GitHub {
    /// Submit one JSON request using the runner's CLI. An uncertain response
    /// must be reconciled by the caller. Never replay a mutation here.
    pub fn write(&mut self, method: &str, path: &str, body: &Value) -> Result<Value> {
        ensure!(!self.public, "Public-read mode cannot change GitHub");
        ensure!(
            matches!(method, "POST" | "PATCH" | "PUT" | "DELETE"),
            "Unexpected GitHub method"
        );
        ensure!(
            !path.is_empty() && !path.starts_with('/') && !path.contains("://"),
            "Expected a repository path"
        );
        let mut request = tempfile::NamedTempFile::new()?;
        serde_json::to_writer(&mut request, body)?;
        let mut cmd = self.cli();
        cmd.args(["api", "--hostname", "github.com", "-X", method])
            .arg(format!("repos/{REPO}/{path}"))
            .arg("--input")
            .arg(request.path())
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1");
        self.writes += 1;
        let (ok, output) = capture_until(
            &mut cmd,
            self.deadline,
            Duration::from_secs(90),
            self.interrupted.as_deref(),
        )
        .with_context(|| format!("Unconfirmed {method} for {path}. Read back before retrying."))?;
        ensure!(
            ok,
            "Unconfirmed {method} for {path}. Read back before retrying."
        );
        if output.trim().is_empty() {
            Ok(Value::Null)
        } else {
            Ok(serde_json::from_str(&output)?)
        }
    }
}
