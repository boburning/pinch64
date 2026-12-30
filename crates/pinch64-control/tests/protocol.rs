// SPDX-License-Identifier: GPL-3.0-or-later

//! An independent loopback peer. Exercise the CLI, not an in-memory mock.

#[cfg(unix)]
#[path = "protocol/four_ports.rs"]
mod four_ports;

use anyhow::{Context, Result};
use pinch64_control::{Refused, Session};
use serde_json::{Value, json};
#[path = "support/mod.rs"]
mod peer;
use peer::{TIMEOUT, serve};
use std::{
    fs,
    io::{self, Write},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const CLI: &str = env!("CARGO_BIN_EXE_pinch64-control");

#[test]
fn endpoint_reads_require_a_regular_file_and_bound_the_document() -> Result<()> {
    use pinch64_control::{Deadline, open_regular, read_control_file};
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("session");
    assert_eq!(
        open_regular(dir.path()).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
    let mut bytes = b"{}".to_vec();
    bytes.resize(64 * 1024, b' ');
    fs::write(&path, &bytes)?;
    assert_eq!(
        read_control_file(&path, Deadline::after(TIMEOUT)?)?,
        json!({})
    );
    #[cfg(target_os = "linux")]
    {
        // Check the actual open flags. A pre-open stat alone leaves a
        // race if the child replaces a regular file with a FIFO.
        use rustix::fs::{OFlags, fcntl_getfl};
        assert!(fcntl_getfl(open_regular(&path)?)?.contains(OFlags::NONBLOCK));
    }
    bytes.push(b' ');
    fs::write(&path, bytes)?;
    let error = read_control_file(&path, Deadline::after(TIMEOUT)?).unwrap_err();
    assert!(error.to_string().contains("oversized"));
    Ok(())
}

#[test]
fn wait_accepts_partial_creation_and_run_replaces_ids_and_stops_at_quit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("control");
    fs::write(&path, "{")?;
    let wait = Command::new(CLI)
        .arg("control")
        .arg(&path)
        .arg("wait")
        .stdout(Stdio::piped())
        .spawn()?;
    let server = serve(&path, |peer| {
        peer.reply(json!({"protocol":1}))?;
        peer.expect(json!({"op":"step","fields":2}))?;
        peer.reply(json!({"ran":2}))?;
        peer.expect(json!({"op":"quit"}))?;
        peer.reply(json!({"files":[]}))?;
        peer.expect_closed()
    })?;
    let output = wait.wait_with_output()?;
    assert!(output.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout)?["token"],
        "synthetic"
    );
    let scenario = dir.path().join("scenario");
    fs::write(
        &scenario,
        " # hello\n\n{\"op\":\"step\",\"fields\":2,\"id\":50}\n{\"op\":\"quit\"}\nnot a request\n",
    )?;
    let output = Command::new(CLI)
        .arg("control")
        .arg(&path)
        .arg("run")
        .arg(scenario)
        .output()?;
    assert!(output.status.success(), "{output:?}");
    let replies = serde_json::Deserializer::from_slice(&output.stdout)
        .into_iter::<Value>()
        .collect::<serde_json::Result<Vec<_>>>()?;
    assert_eq!(
        replies,
        [
            json!({"id":1,"ok":true,"protocol":1}),
            json!({"id":2,"ok":true,"ran":2}),
            json!({"id":3,"ok":true,"files":[]}),
        ]
    );
    server.join().unwrap()
}

#[test]
fn failed_quit_preserves_final_files_and_fails_the_scenario() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("control");
    let server = serve(&path, |peer| {
        peer.reply(json!({"protocol":1}))?;
        peer.expect(json!({"op":"quit"}))?;
        peer.reply(json!({"ok":false,"files":[{"error":"blocked"}],"error":"write failed"}))?;
        peer.expect_closed()
    })?;
    let mut run = Command::new(CLI)
        .arg("control")
        .arg(path)
        .args(["run", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    run.stdin
        .take()
        .unwrap()
        .write_all(b"\n{\"op\":\"quit\"}\n")?;
    let output = run.wait_with_output()?;
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8(output.stderr)?.contains("line 2 (quit): write failed"));
    let last = String::from_utf8(output.stdout)?;
    let reply: Value = serde_json::from_str(last.lines().nth(1).context("missing quit")?)?;
    assert_eq!(reply["files"][0]["error"], "blocked");
    server.join().unwrap()
}

#[test]
fn only_matching_failures_allow_a_later_request() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("control");
    for reply in [
        json!({"ok":false,"error":"busy"}),
        json!({"id":99,"ok":true}),
        json!({"id":3}),
    ] {
        let server = serve(&path, move |peer| {
            peer.reply(json!({}))?;
            peer.expect(json!({"op":"unknown"}))?;
            peer.reply(json!({"ok":false,"error":"bad request"}))?;
            peer.expect(json!({"op":"step","fields":1}))?;
            writeln!(peer.connection.get_mut(), "{reply}")?;
            peer.expect_closed()
        })?;
        let mut s = Session::connect(&path, TIMEOUT)?;
        let refused = s.send(json!({"op":"unknown"})).unwrap_err();
        assert_eq!(refused.downcast_ref::<Refused>().unwrap().reply["id"], 2);
        assert!(!s.pending());
        let uncertain = s.send(json!({"op":"step","fields":1})).unwrap_err();
        assert!(uncertain.downcast_ref::<Refused>().is_none());
        assert!(s.pending());
        assert!(s.send(json!({"op":"quit"})).is_err());
        drop(s);
        server.join().unwrap()?;
    }
    Ok(())
}

#[test]
fn cancellation_between_replies_allows_quit_but_an_interrupted_step_does_not() -> Result<()> {
    use pinch64_control::Deadline;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("control");
    for interrupted in [false, true] {
        let stop = Arc::new(AtomicBool::new(!interrupted));
        let cancel = Arc::clone(&stop);
        let server = serve(&path, move |peer| {
            peer.reply(json!({}))?;
            if interrupted {
                peer.expect(json!({"op":"step","fields":1}))?;
                cancel.store(true, Ordering::Relaxed);
            } else {
                peer.expect(json!({"op":"quit"}))?;
                peer.reply(json!({"files":[]}))?;
            }
            peer.expect_closed()
        })?;
        let mut session = Session::connect(&path, TIMEOUT)?;
        let limit = Deadline::after(TIMEOUT)?;
        let err = session
            .send_until(json!({"op":"step","fields":1}), limit.cancellable(&stop))
            .unwrap_err();
        assert_eq!(
            err.downcast_ref::<io::Error>().unwrap().kind(),
            io::ErrorKind::Interrupted
        );
        assert_eq!(session.pending(), interrupted);
        assert_eq!(
            session.send_until(json!({"op":"quit"}), limit).is_err(),
            interrupted
        );
        drop(session);
        server.join().unwrap()?;
    }
    Ok(())
}

#[test]
fn expiry_covers_the_whole_reply_and_prevents_reuse() -> Result<()> {
    use pinch64_control::Deadline;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("control");
    let server = serve(&path, |peer| {
        peer.reply(json!({}))?;
        peer.expect(json!({"op":"observe"}))?;
        for _ in 0..100 {
            if peer.connection.get_mut().write_all(b" ").is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    })?;
    let mut s = Session::connect(&path, TIMEOUT)?;
    let start = Instant::now();
    let e = s
        .send_until(
            json!({"op":"observe"}),
            Deadline::after(Duration::from_millis(200))?,
        )
        .unwrap_err();
    assert_eq!(
        e.downcast_ref::<io::Error>().unwrap().kind(),
        io::ErrorKind::TimedOut
    );
    assert!(start.elapsed() < Duration::from_secs(2));
    assert!(s.pending());
    drop(s);
    server.join().unwrap()
}

#[test]
fn invalid_deadlines_and_nonlocal_endpoints_are_rejected() -> Result<()> {
    for value in ["0", "inf", "NaN", "1e200"] {
        let output = Command::new(CLI)
            .args(["four-ports", "--timeout", value])
            .output()?;
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
    }
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("control");
    fs::write(&path, r#"{"address":"192.0.2.1:7","token":"never sent"}"#)?;
    let err = Session::connect(&path, TIMEOUT)
        .err()
        .context("unexpected connection")?;
    assert!(err.to_string().contains("loopback"));
    Ok(())
}
