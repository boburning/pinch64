// SPDX-License-Identifier: GPL-3.0-or-later

//! A GitHub event can prompt a fresh API inspection. It cannot itself
//! qualify a revision. Older versions of gh use the same timer as public CI.

use super::JOB_REFRESH;
use anyhow::{Context, Result, ensure};
use pinch64_ci::{WEB, capture};
use std::{
    io::{self, BufRead, BufReader},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    time::{Duration, Instant},
};

const HINT: Duration = Duration::from_secs(15);
const EVENTS: [&str; 4] = [
    "check_suite.status.changed",
    "head.changed",
    "state.changed",
    "merge_conflict",
];

#[derive(Default)]
pub struct Counts {
    pub writes: usize,
    pub attachments: usize,
    pub events: usize,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Notice {
    Attach,
    Check,
    Change,
}

fn notice(line: &[u8]) -> Option<Notice> {
    if line.starts_with(b"Listening for events") {
        return Some(Notice::Attach);
    }
    let kind = line.strip_prefix(b"com.github.pull_request.")?;
    Some(if kind.starts_with(b"check_suite.") {
        Notice::Check
    } else {
        Notice::Change
    })
}

fn gh(path: &Path) -> Command {
    let mut command = Command::new(path);
    command
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_HOST", "github.com")
        .env("GH_NO_UPDATE_NOTIFIER", "1");
    command
}

fn subscription(response: &str) -> Option<(&str, bool)> {
    let (head, id) = response.split_once("\n\n")?;
    let id = id.trim();
    if id.is_empty()
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        return None;
    }
    let mut parts = head.lines().next()?.split_whitespace();
    parts.next()?.strip_prefix("HTTP/")?;
    match parts.next()? {
        "201" => Some((id, true)),
        "200" => Some((id, false)),
        _ => None,
    }
}

struct Stream<'a> {
    cli: &'a Path,
    owned: Option<String>,
    child: Option<Child>,
    messages: Receiver<Notice>,
    delay: Duration,
}

impl Drop for Stream<'_> {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(id) = self.owned.take() {
            let mut command = gh(self.cli);
            command.args([
                "api",
                "--hostname",
                "github.com",
                &format!("event-subscriptions/{id}"),
                "-X",
                "DELETE",
            ]);
            if !matches!(
                capture(&mut command, None, Duration::from_secs(20)),
                Ok((true, _))
            ) {
                eprintln!("Check subscription cleanup in gh event subscription list.");
            }
        }
    }
}

impl<'a> Stream<'a> {
    fn start(
        cli: &'a Path,
        number: u64,
        end: Instant,
        counts: &mut Counts,
    ) -> Result<Option<Self>> {
        let supported = capture(
            gh(cli).args(["event", "listen", "--help"]),
            Some(end),
            Duration::from_secs(10),
        )?
        .0;
        if !supported {
            return Ok(None);
        }
        let mut create = gh(cli);
        create.args([
            "api",
            "--hostname",
            "github.com",
            "--include",
            "event-subscriptions",
            "-X",
            "POST",
            "-f",
            &format!("resource_url={WEB}/pull/{number}"),
        ]);
        for event in EVENTS {
            create
                .arg("-f")
                .arg(format!("event_types[]=com.github.pull_request.{event}.v1"));
        }
        counts.writes += 1;
        let (ok, response) = capture(
            create.args(["--jq", ".id"]),
            Some(end),
            Duration::from_secs(20),
        )?;
        let response = response.replace("\r\n", "\n");
        let (id, owned) = subscription(&response)
            .filter(|_| ok)
            .context("Cannot confirm event subscription")?;
        let (send, messages) = mpsc::channel();
        // From this point, any setup error must also close our subscription.
        let mut stream = Self {
            cli,
            owned: owned.then(|| id.to_owned()),
            child: None,
            messages,
            delay: HINT,
        };
        if owned {
            counts.writes += 1;
        }
        let (reader, writer) = io::pipe()?;
        let seconds = end
            .checked_duration_since(Instant::now())
            .context("Deadline reached")?
            .as_secs()
            .max(1);
        let listener = gh(cli)
            .args([
                "event",
                "listen",
                "--subscription",
                id,
                "--follow",
                "--timeout",
                &format!("{seconds}s"),
                "--jq",
                ".type",
            ])
            .stdin(Stdio::null())
            .stderr(writer.try_clone()?)
            .stdout(writer)
            .spawn()?;
        stream.child = Some(listener);
        std::thread::Builder::new().spawn(move || {
            for line in BufReader::new(reader).split(b'\n').map_while(Result::ok) {
                if let Some(event) = notice(&line)
                    && send.send(event).is_err()
                {
                    break;
                }
            }
        })?;
        Ok(Some(stream))
    }
}

pub struct Wakeups<'a> {
    end: Instant,
    stop: &'a AtomicBool,
    stream: Option<Stream<'a>>,
}

impl<'a> Wakeups<'a> {
    pub fn new(
        source: Option<(&'a Path, u64)>,
        end: Instant,
        stop: &'a AtomicBool,
        counts: &mut Counts,
    ) -> Self {
        let stream = source.and_then(|(cli, n)| match Stream::start(cli, n, end, counts) {
            Ok(stream) => stream,
            Err(err) => {
                eprintln!("Event stream unavailable ({err}). Check subscription cleanup.");
                None
            }
        });
        Self { end, stop, stream }
    }

    /// Whether this wake also needs an immediate PR metadata refresh.
    pub fn next(&mut self, counts: &mut Counts) -> Result<bool> {
        let mut until = Instant::now() + self.stream.as_ref().map_or(JOB_REFRESH, |s| s.delay);
        loop {
            ensure!(!self.stop.load(Ordering::Relaxed), "Interrupted");
            let remaining = until
                .min(self.end)
                .saturating_duration_since(Instant::now());
            let slice = remaining.min(Duration::from_millis(200));
            if let Some(stream) = &mut self.stream {
                match stream.messages.recv_timeout(slice) {
                    Ok(msg) => {
                        if msg == Notice::Attach {
                            counts.attachments += 1;
                        } else {
                            counts.events += 1;
                        }
                        stream.delay = if msg == Notice::Check {
                            HINT
                        } else {
                            JOB_REFRESH
                        };
                        return Ok(msg != Notice::Check);
                    }
                    Err(RecvTimeoutError::Timeout) if !remaining.is_zero() => continue,
                    Err(RecvTimeoutError::Timeout) if counts.attachments > 0 => {
                        stream.delay = JOB_REFRESH;
                        return Ok(false);
                    }
                    _ => {
                        self.stream.take();
                        if counts.attachments > 0 {
                            return Ok(true);
                        }
                        until = Instant::now() + JOB_REFRESH;
                    }
                }
            } else if remaining.is_zero() {
                return Ok(false);
            } else {
                std::thread::sleep(slice);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delete_only_our_subscription() {
        assert_eq!(
            subscription("HTTP/2 200 OK\n\nabc-12"),
            Some(("abc-12", false))
        );
        assert_eq!(
            subscription("HTTP/2 201 Created\n\nsub\n"),
            Some(("sub", true))
        );
        for bad in ["HTTP/2 201\n\n../other", "HTTP/2 204\n\nid", "201\n\nid"] {
            assert!(subscription(bad).is_none());
        }
        assert_eq!(notice(b"Listening for events..."), Some(Notice::Attach));
        assert_eq!(
            notice(b"com.github.pull_request.check_suite.status.changed.v1"),
            Some(Notice::Check)
        );
        assert_eq!(
            notice(b"com.github.pull_request.head.changed.v1"),
            Some(Notice::Change)
        );
        assert_eq!(notice(b"noise"), None);
    }
}
