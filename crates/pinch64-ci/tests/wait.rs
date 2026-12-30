// SPDX-License-Identifier: GPL-3.0-or-later

#[cfg(unix)]
mod program;

#[cfg(unix)]
use program::write_program;
#[cfg(unix)]
use serde_json::Value;
use std::{fs, process::Command};

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn wait() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pinch64-ci"));
    cmd.arg("wait");
    cmd
}

#[test]
fn invalid_requests_fail_before_network_and_preserve_destinations() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("message");
    fs::write(&path, b"old").unwrap();
    let path = path.to_str().unwrap();
    for args in [
        vec!["--pr", "0", HEAD],
        vec!["--main", "short"],
        vec!["--pr", "7", HEAD, HEAD],
        vec!["--main", HEAD, "--merge-message", "new"],
        vec!["--pr", "7", HEAD, "--merge-message", path],
        vec!["--main", HEAD, "--timeout", "0"],
        vec!["--main", HEAD, "--pr", "7"],
    ] {
        let result = wait().args(args).env("PATH", dir.path()).output().unwrap();
        assert_eq!(result.status.code(), Some(2));
    }
    assert_eq!(fs::read(path).unwrap(), b"old");
}

#[cfg(unix)]
fn fixture(dir: &std::path::Path) -> Command {
    fs::create_dir_all(dir.join(".github/workflows")).unwrap();
    fs::write(
        dir.join(".github/workflows/ci.yml"),
        "on:\n  pull_request:\njobs:\n  check:\n    timeout-minutes: 1\n",
    )
    .unwrap();
    let path = dir.join("gh");
    // This temporary stub implements the wire protocol, never reaches GitHub.
    write_program(
        &path,
        r#"#!/bin/sh
echo "$*" >>calls
case "$*" in
  'event listen --help') exit 0 ;;
  *'event-subscriptions -X POST'*) printf 'HTTP/2 %s OK\r\n\r\nsub-1\n' "$CODE"; exit 0 ;;
  *'event-subscriptions/sub-1 -X DELETE') exit 0 ;;
  'event listen --subscription sub-1 '*)
     echo 'Listening for events' >&2
     echo 'com.github.pull_request.check_suite.status.changed.v1'
     exit 0 ;;
esac
case "$MODE" in
  interrupt) kill -TERM "$PPID"; exit 0 ;;
  busy) printf 'HTTP/2.0 503 Service Unavailable\r\n\r\n'; exit 1 ;;
  later) printf 'HTTP/2 503\r\nrEtRy-AfTeR: 120\r\n\r\n'; exit 1 ;;
  limited) printf 'HTTP/2 503\r\nX-RateLimit-Remaining: 0\r\n\r\n'; exit 1 ;;
  denied) printf 'HTTP/2 403\r\n\r\n'; exit 1 ;;
esac
case "$*" in
  *'/pulls/7/files?'*) body='[{"status":"added","filename":"x"}]' ;;
  *'/pulls/7') body='{"number":7,"merged":false,"state":"open","changed_files":1,"draft":'"${DRAFT:-false}"',"title":"Work","body":null,"base":{"ref":"main","repo":{"full_name":"boburning/pinch64"}},"head":{"sha":"'"$HEAD"'"}}' ;;
  *'/ci.yml/runs?event=push&branch=main&per_page=20')
    test "$MODE" != stop || kill -TERM "$PPID"
    test "$MAIN" || exit 1
    body='{"total_count":9,"workflow_runs":[{"id":6,"run_attempt":1,"path":".github/workflows/ci.yml","head_sha":"'"$HEAD"'","head_branch":"main","event":"push",'"$MAIN"'}]}' ;;
  *'/actions/runs?event='*)
    if ! test -f one; then status='"status":"in_progress","conclusion":null'; >one
    elif ! test -f two; then
      test "$7" = 'If-None-Match: tag' || exit 1
      if test "$MODE" = once && ! test -f busy; then
        >busy
        printf 'HTTP/2.0 503 Service Unavailable\r\nETag: wrong\r\n\r\n'
        exit 1
      fi
      >two
      printf 'HTTP/2 304 Unchanged\r\n\r\n'; exit 1
    else status='"status":"completed","conclusion":"success"'
    fi
    body='{"total_count":1,"workflow_runs":[{"id":5,"run_attempt":1,"path":".github/workflows/ci.yml","head_sha":"'"$HEAD"'","event":"pull_request","pull_requests":[{"number":7,"base":{"ref":"main"},"head":{"sha":"'"$HEAD"'"}}],'"$status"'}]}' ;;
  *'/attempts/1/jobs?'*) body='{"total_count":0,"jobs":[]}' ;;
  *'/actions/runs/6/jobs?'*) body='{"total_count":1,"jobs":[{"id":34,"run_id":6,"run_attempt":1,"head_sha":"'"$HEAD"'","name":"Required","status":"completed","conclusion":"success","completed_at":"2026-12-16T12:00:00Z"}]}' ;;
  *'/runs/5/jobs?'*) body='{"total_count":1,"jobs":[{"id":33,"run_id":5,"run_attempt":1,"head_sha":"'"$HEAD"'","name":"Required","status":"completed","conclusion":"success","completed_at":"2026-12-16T12:00:00Z"}]}' ;;
  *) exit 1 ;;
esac
printf 'HTTP/2 200 OK\r\nETag: tag\r\n\r\n%s\n' "$body"
"#,
    );
    let mut cmd = wait();
    cmd.current_dir(dir)
        .env("PATH", dir)
        .env("HEAD", HEAD)
        .env("MODE", "normal")
        .args(["--pr", "7", HEAD, "--timeout", "10"]);
    cmd
}

#[test]
#[cfg(unix)]
fn events_reconcile_against_the_api_and_retire_only_new_subscriptions() {
    for code in ["200", "201"] {
        let dir = tempfile::tempdir().unwrap();
        let result = fixture(dir.path())
            .env("CODE", code)
            .args(["--merge-message", "merge.json"])
            .output()
            .unwrap();
        let log = String::from_utf8(result.stderr).unwrap();
        assert!(result.status.success(), "{log}");
        assert!(
            log.contains("1 unchanged") && log.contains("1 stream attachments"),
            "{log}"
        );
        let calls = fs::read_to_string(dir.path().join("calls")).unwrap();
        assert_eq!(
            calls.contains("event-subscriptions/sub-1 -X DELETE"),
            code == "201"
        );
        assert_eq!(calls.matches("attempts/1/jobs").count(), 2);
        let body: Value =
            serde_json::from_slice(&fs::read(dir.path().join("merge.json")).unwrap()).unwrap();
        assert_eq!(body["commit_title"], "Work (#7)");
    }
}

#[test]
#[cfg(unix)]
fn a_draft_stops_a_merge_message_at_the_start_and_is_waited_for_without_one() {
    let dir = tempfile::tempdir().unwrap();
    let result = fixture(dir.path())
        .env("DRAFT", "true")
        .args(["--merge-message", "message"])
        .output()
        .unwrap();
    let log = String::from_utf8(result.stderr).unwrap();
    assert_eq!(result.status.code(), Some(1), "{log}");
    assert!(
        log.contains("is a draft") && log.contains("Mark it ready for review, or wait without"),
        "{log}"
    );
    assert!(!dir.path().join("message").exists());
    // The PR and its files were read. No run was read or waited for.
    let calls = fs::read_to_string(dir.path().join("calls")).unwrap();
    assert!(
        calls.contains("/pulls/7") && !calls.contains("actions/"),
        "{calls}"
    );

    let dir = tempfile::tempdir().unwrap();
    let result = fixture(dir.path())
        .env("DRAFT", "true")
        .env("CODE", "200")
        .output()
        .unwrap();
    let out = String::from_utf8(result.stdout).unwrap();
    assert!(
        result.status.success() && out.contains("Required passed on"),
        "{out}"
    );
}

#[test]
#[cfg(unix)]
fn main_is_reported_once_and_never_holds_up_the_pr() {
    for (main, expected) in [
        (
            r#""status":"completed","conclusion":"success""#,
            "Newest finished main CI passed",
        ),
        (
            r#""status":"completed","conclusion":"failure""#,
            "MAIN CI FAILED",
        ),
        (
            r#""status":"in_progress","conclusion":null"#,
            "No recent main CI run has finished",
        ),
        ("", "Could not read main CI"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let result = fixture(dir.path())
            .env("CODE", "200")
            .env("MAIN", main)
            .args(["--merge-message", "merge.json"])
            .output()
            .unwrap();
        let out = String::from_utf8(result.stdout).unwrap();
        assert!(result.status.success() && out.contains(expected), "{out}");
        assert!(out.contains("Required passed on"), "{out}");
        assert!(dir.path().join("merge.json").is_file());
        let calls = fs::read_to_string(dir.path().join("calls")).unwrap();
        assert_eq!(calls.matches("branch=main").count(), 1);
    }
}

#[test]
#[cfg(unix)]
fn an_interruption_while_reading_main_is_not_success() {
    let dir = tempfile::tempdir().unwrap();
    let result = fixture(dir.path())
        .env("CODE", "200")
        .env("MODE", "stop")
        .output()
        .unwrap();
    let log = String::from_utf8(result.stderr).unwrap();
    assert_eq!(result.status.code(), Some(1), "{log}");
    assert!(log.contains("Interrupted"), "{log}");
}

#[test]
#[cfg(unix)]
fn transient_unavailability_keeps_the_validator_and_rechecks_the_result() {
    let dir = tempfile::tempdir().unwrap();
    let result = fixture(dir.path())
        .env("MODE", "once")
        .env("CODE", "201")
        .args(["--merge-message", "message"])
        .output()
        .unwrap();
    let log = String::from_utf8(result.stderr).unwrap();
    assert!(result.status.success(), "{log}");
    assert!(
        log.contains("1 unchanged") && dir.path().join("message").is_file(),
        "{log}"
    );
    let calls = fs::read_to_string(dir.path().join("calls")).unwrap();
    let busy = calls
        .lines()
        .find(|l| l.contains("runs?event=") && l.contains("If-None-Match"))
        .unwrap();
    assert!(dir.path().join("busy").is_file());
    assert!(calls.contains(&format!("{busy}\n{busy}\n")), "{calls}");
    assert_eq!(calls.matches("event-subscriptions -X POST").count(), 1);
    assert_eq!(
        calls.matches("event-subscriptions/sub-1 -X DELETE").count(),
        1
    );
}

#[test]
#[cfg(unix)]
fn an_unavailable_or_limited_read_cannot_confirm_a_merge_message() {
    // In the 10-second budget an unavailable read is tried at about 0, 1, 3
    // and 7 seconds. A refusal or a stated limit is read once.
    for (mode, repeated) in [
        ("busy", true),
        ("later", false),
        ("limited", false),
        ("denied", false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let result = fixture(dir.path())
            .env("MODE", mode)
            .args(["--merge-message", "message"])
            .output()
            .unwrap();
        let log = String::from_utf8(result.stderr).unwrap();
        assert_eq!(result.status.code(), Some(1), "{mode} {log}");
        assert!(
            log.contains("Unverified") && !dir.path().join("message").exists(),
            "{log}"
        );
        let calls = fs::read_to_string(dir.path().join("calls")).unwrap();
        let reads = calls.lines().count();
        assert_eq!(reads >= 3, repeated, "{mode} {log} {calls}");
        assert!(reads <= 4, "{mode} {log} {calls}");
        assert!(repeated || reads == 1, "{mode} {log} {calls}");
        assert!(log.contains(&format!("{reads} API reads")), "{log}");
    }
}

#[test]
#[cfg(unix)]
fn interrupted_export_names_the_exact_candidate_and_an_argument_vector() {
    let dir = tempfile::tempdir().unwrap();
    let path = "msg $() \"\n file";
    let result = fixture(dir.path())
        .env("MODE", "interrupt")
        .args(["--merge-message", path])
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert!(!dir.path().join(path).exists());
    let log = String::from_utf8(result.stderr).unwrap();
    assert!(log.contains("Interrupted") && log.contains(HEAD), "{log}");
    let data = log
        .split("argument vector (JSON) ")
        .nth(1)
        .unwrap()
        .lines()
        .next()
        .unwrap();
    let args: Vec<String> = serde_json::from_str(data).unwrap();
    assert_eq!(args.last().unwrap(), path);
}
