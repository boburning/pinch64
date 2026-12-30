// SPDX-License-Identifier: GPL-3.0-or-later

use crate::REPO;
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::collections::HashMap;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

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
        self.read(path, false)?.context("Unexpected empty response")
    }

    pub fn get_conditional(&mut self, path: &str) -> Result<Option<Value>> {
        self.read(path, true)
    }

    fn read(&mut self, path: &str, conditional: bool) -> Result<Option<Value>> {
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
        self.reads += 1;
        let (success, output) = capture_until(
            &mut command,
            self.deadline,
            Duration::from_secs(20),
            self.interrupted.as_deref(),
        )?;
        let (value, etag) = response(success, &output, tag.is_some())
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

fn response(
    success: bool,
    output: &str,
    conditional: bool,
) -> Result<(Option<Value>, Option<String>)> {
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

pub fn capture_until(
    command: &mut Command,
    deadline: Option<Instant>,
    limit: Duration,
    interrupted: Option<&AtomicBool>,
) -> Result<(bool, String)> {
    let stopped = || interrupted.is_some_and(|flag| flag.load(Ordering::Relaxed));
    ensure!(!stopped(), "Interrupted");
    let mut end = Instant::now() + limit;
    if let Some(deadline) = deadline {
        end = end.min(deadline);
    }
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
                    .context("Command timed out")?;
                let output = receive
                    .recv_timeout(remaining)
                    .context("Command output timed out")??;
                ensure!(!stopped(), "Interrupted");
                return Ok((status.success(), output));
            }
            Ok(None) if Instant::now() < end && !stopped() => {
                std::thread::sleep(Duration::from_millis(10))
            }
            result => {
                let _ = child.kill();
                let _ = child.wait();
                result?;
                ensure!(!stopped(), "Interrupted");
                bail!("Command timed out");
            }
        }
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
