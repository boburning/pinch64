// SPDX-License-Identifier: GPL-3.0-or-later

use serde_json::Value;
use std::process::Command;

fn cli() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pinch64-project"));
    // Never inherit live account, repository, workflow or tool configuration.
    cmd.env_clear().env("PATH", "");
    cmd
}

#[test]
fn previews_and_public_mode_refuse_implicit_mutations() {
    let result = cli().args(["finish", "--example"]).output().unwrap();
    assert!(result.status.success());
    let shape: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert!(shape.get("reopened_event_id").is_some());
    for args in [
        &["--public", "request-status", "1", "review"][..],
        &["--public", "snapshot"],
        &["--public", "publish-snapshot"],
        &[
            "--public",
            "finish",
            "1",
            "--receipt-file",
            "packet.json",
            "--apply",
        ],
        &["context", "1", "--comment", "2", "--recent-comments"],
        &[
            "checkpoint",
            "1",
            "--body-file",
            "body",
            "--session",
            "claim",
            "--comment-id",
            "5",
        ],
        &["request-status", "1", "review", "--wait", "301"],
    ] {
        let output = cli().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}");
    }
    for args in [
        &["publish-snapshot"][..],
        &["status", "event"],
        &["credential"],
    ] {
        assert!(!cli().args(args).output().unwrap().status.success());
    }
}

#[cfg(unix)]
mod transport {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    fn isolated(root: &Path, name: &str, body: &str) -> Command {
        let path = root.join(name);
        fs::write(&path, format!("#!/bin/sh\nset -eu\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let mut cmd = cli();
        cmd.current_dir(root)
            .env("TMPDIR", root)
            .env("PATH", root)
            .env("ISSUES_TOKEN", "issues")
            .env("PROJECT_TOKEN", "project")
            .env("GH_TOKEN", "other")
            .env("GITHUB_TOKEN", "unset");
        cmd
    }

    #[test]
    fn public_queue_uses_curl_without_credentials_or_configuration() {
        let root = tempfile::tempdir().unwrap();
        let mut cmd = isolated(
            root.path(),
            "curl",
            r#"
[ "$1" = "-q" ]
[ -z "${ISSUES_TOKEN-}${PROJECT_TOKEN-}${GH_TOKEN-}${GITHUB_TOKEN-}" ]
case "$*" in *"https://api.github.com/repos/boburning/pinch64/issues?state=open"*) ;; *) exit 3;; esac
printf 'HTTP/2 200 OK\r\n\r\n[]'
"#,
        );
        let output = cmd
            .args(["--public", "next", "--limit", "1"])
            .output()
            .unwrap();
        assert!(output.status.success());
        let result: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(result["operations"]["reads"], 1);
        assert_eq!(result["operations"]["writes"], 0);
        assert_eq!(result["complete"], true);
    }

    #[test]
    fn project_graphql_uses_project_token_and_private_temporary_input() {
        let root = tempfile::tempdir().unwrap();
        let mut cmd = isolated(
            root.path(),
            "gh",
            r#"
[ "$GH_TOKEN" = project ]
[ -z "${ISSUES_TOKEN-}${PROJECT_TOKEN-}${GITHUB_TOKEN-}" ]
[ "$6" = POST ] && [ "$7" = graphql ] && [ "$8" = --input ] && [ -s "$9" ]
printf '%s' "$9" > input
printf 'HTTP/2 200 OK\n\n%s' '{"data":{"user":{"projectV2":{"public":true,"field":{"__typename":"ProjectV2SingleSelectField"},"items":{"totalCount":1,"nodes":[{"isArchived":false,"content":{"number":7,"repository":{"isPrivate":false,"nameWithOwner":"boburning/pinch64"}},"status":{"name":"Review"},"priority":null,"size":null}],"pageInfo":{"hasNextPage":false}}}}}}'
"#,
        );
        let output = cmd.arg("snapshot").output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let data: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(data["issues"]["7"]["status"], "Review");
        let path = fs::read_to_string(root.path().join("input")).unwrap();
        assert!(!Path::new(&path).exists());
    }

    #[test]
    fn lost_checkpoint_response_never_replays_write_or_sensitive_contents() {
        let root = tempfile::tempdir().unwrap();
        let mut cmd = isolated(
            root.path(),
            "gh",
            r#"
[ "$GH_TOKEN" = issues ]
[ -z "${ISSUES_TOKEN-}${PROJECT_TOKEN-}${GITHUB_TOKEN-}" ]
case "$6 $7" in
  'GET repos/boburning/pinch64/issues/1') printf 'HTTP/2 200 OK\n\n{"number":1,"state":"open"}' ;;
  'GET repos/boburning/pinch64/issues/1/comments?per_page=100') printf 'HTTP/2 200 OK\n\n[]' ;;
  'POST repos/boburning/pinch64/issues/1/comments')
    [ "$8" = --input ] && [ -s "$9" ]
    printf '%s\n' "$9" >> attempts
    printf 'HTTP/2 502 Bad Gateway\n\nSensitive response body'
    exit 1 ;;
  *) exit 2 ;;
esac
"#,
        );
        fs::write(root.path().join("input with spaces.txt"), "Sensitive claim").unwrap();
        let output = cmd
            .args([
                "checkpoint",
                "1",
                "--session",
                "test",
                "--body-file",
                "input with spaces.txt",
            ])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        let error: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(error["reads"], 2);
        assert_eq!(error["writes"], 1);
        assert!(error["error"].as_str().unwrap().contains("502"));
        assert!(!error.to_string().contains("Sensitive"));
        let paths = fs::read_to_string(root.path().join("attempts")).unwrap();
        assert_eq!(paths.lines().count(), 1);
        assert!(!Path::new(paths.trim()).exists());
    }
}
