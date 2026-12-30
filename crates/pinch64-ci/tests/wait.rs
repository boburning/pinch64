// SPDX-License-Identifier: GPL-3.0-or-later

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
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir_all(dir.join(".github/workflows")).unwrap();
    fs::write(
        dir.join(".github/workflows/ci.yml"),
        "on:\n  pull_request:\njobs:\n  check:\n    timeout-minutes: 1\n",
    )
    .unwrap();
    let path = dir.join("gh");
    // This temporary stub implements the wire protocol, never reaches GitHub.
    fs::write(&path,r#"#!/bin/sh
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
if test "$MODE" = interrupt; then kill -TERM "$PPID"; exit 0; fi
case "$*" in
  *'/pulls/7/files?'*) body='[{"status":"added","filename":"x"}]' ;;
  *'/pulls/7') body='{"number":7,"merged":false,"state":"open","changed_files":1,"draft":false,"title":"Work","body":null,"base":{"ref":"main","repo":{"full_name":"boburning/pinch64"}},"head":{"sha":"'"$HEAD"'"}}' ;;
  *'/actions/runs?event='*)
    if ! test -f one; then status='"status":"in_progress","conclusion":null'; >one
    elif ! test -f two; then
      test "$7" = 'If-None-Match: tag' || exit 1
      >two
      printf 'HTTP/2 304 Unchanged\r\n\r\n'; exit 1
    else status='"status":"completed","conclusion":"success"'
    fi
    body='{"total_count":1,"workflow_runs":[{"id":5,"run_attempt":1,"path":".github/workflows/ci.yml","head_sha":"'"$HEAD"'","event":"pull_request","pull_requests":[{"number":7,"base":{"ref":"main"},"head":{"sha":"'"$HEAD"'"}}],'"$status"'}]}' ;;
  *'/attempts/1/jobs?'*) body='{"total_count":0,"jobs":[]}' ;;
  *'/runs/5/jobs?'*) body='{"total_count":1,"jobs":[{"id":33,"run_id":5,"run_attempt":1,"head_sha":"'"$HEAD"'","name":"Required","status":"completed","conclusion":"success","completed_at":"2026-12-16T12:00:00Z"}]}' ;;
  *) exit 1 ;;
esac
printf 'HTTP/2 200 OK\r\nETag: tag\r\n\r\n%s\n' "$body"
"#).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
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
