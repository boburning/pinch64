// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

#[test]
fn orientation_reports_counts_and_checkout_but_never_paths() {
    let repo = Clone::installed();
    let nested = repo.linked().join("nested");
    let file = nested.join("sensitive");
    write(&file, "first");
    invoke(repo.cmd("git").current_dir(&nested).args(["add", "."]), "");
    write(&file, "second");
    let reply = repo.fire_at(&nested, "SessionStart", json!({})).to_string();
    for expected in ["linked checkout", "(detached)", "Staged 1, modified 1"] {
        assert!(reply.contains(expected), "{reply}");
    }
    assert!(!reply.contains("sensitive"));
    assert!(
        repo.fire("SessionStart", json!({}))
            .to_string()
            .contains("main checkout")
    );
}

#[test]
fn checkpoint_survives_compaction_and_isolated_from_other_sessions_and_forks() {
    let repo = Clone::installed();
    repo.put(&repo.root, "one", &json!({"next":"reproduce failure"}));
    for event in ["PreCompact", "PostCompact", "Interrupt", "SessionEnd"] {
        assert_eq!(repo.fire(event, json!({})), json!({}));
    }
    for source in ["compact", "resume", "resume"] {
        let response = repo
            .fire("SessionStart", json!({"source":source}))
            .to_string();
        assert!(response.contains("reproduce failure") && response.contains("main checkout"));
    }
    assert!(
        !repo
            .fire("SessionStart", json!({"session_id":"two"}))
            .to_string()
            .contains("reproduce failure")
    );
    repo.write("edit", "");
    let message = repo
        .fire("SessionStart", json!({"source":"resume"}))
        .to_string();
    assert!(message.contains("Candidate changed") && message.contains("reproduce failure"));
    assert!(
        !repo
            .fire("SessionStart", json!({"source":"fork"}))
            .to_string()
            .contains("reproduce failure")
    );
    assert_eq!(repo.checkpoint()["cancelled"], "SessionEnd");
    repo.manage(&["purge"]);
    assert_eq!(repo.checkpoint(), json!({}));
}

#[test]
fn only_growth_at_close_and_intact_session_metadata_suppress_unchanged_parts_on_resume() {
    let repo = Clone::installed();
    let history = repo.home.join(".codex/sessions/synthetic.jsonl");
    write(&history, "private report");
    repo.put(&repo.root, "one", &json!({"next":"NOTE"}));
    let start = |source| {
        repo.fire(
            "SessionStart",
            json!({"source":source,"transcript_path":history}),
        )
        .to_string()
    };
    let close = || {
        fs::OpenOptions::new()
            .append(true)
            .open(&history)
            .unwrap()
            .write_all(b"opaque")
            .unwrap();
        repo.fire("SessionEnd", json!({"transcript_path":history}));
    };
    assert!(start("compact").contains("NOTE"));
    for _ in 0..3 {
        close();
        let resumed = start("resume");
        assert!(!resumed.contains("NOTE") && !resumed.contains("main checkout"));
    }
    close();
    write(&history, "short");
    assert!(start("resume").contains("NOTE"));
    close();
    repo.put(&repo.root, "one", &json!({"next":"updated"}));
    assert!(start("resume").contains("updated"));
    close();
    assert!(start("compact").contains("updated"));
    repo.fire("SessionEnd", json!({"transcript_path":history}));
    assert!(start("resume").contains("updated"));
    assert!(!repo.checkpoint().to_string().contains("synthetic.jsonl"));
}

#[test]
fn invalid_events_are_redacted_and_routine_reads_skip_git_and_state() {
    let repo = Clone::installed();
    let result = text(&mut repo.event("SessionStart"), "{invalid private prompt");
    assert!(!result.contains("private prompt") && result.contains("systemMessage"));
    assert!(
        text(
            &mut repo.event("SessionStart"),
            r#"{"hook_event_name":"Other"}"#
        )
        .is_empty()
    );
    command_file(&repo.bin.join("git"), "touch \"$HOME/unwanted\"; exit 1");
    for event in ["PreToolUse", "PostToolUse"] {
        assert_eq!(
            repo.fire(
                event,
                json!({"tool_name":"Bash","tool_input":{"command":"git status --short"}})
            ),
            json!({})
        );
    }
    assert!(!repo.home.join("unwanted").exists());
    assert!(!repo.state().join("sessions").exists());
}

#[test]
fn delegation_hints_are_conditional_and_do_not_persist_reports() {
    let repo = Clone::installed();
    for (role, expected) in [
        ("reviewer", "Stay non-writing"),
        ("code-reviewer", "Stay non-writing"),
        ("independent_reviewer", "Stay non-writing"),
        ("Review", "Stay non-writing"),
        ("worker", "assigned paths"),
        ("other", "If assigned to review, stay non-writing"),
    ] {
        let hint = repo
            .fire("SubagentStart", json!({"agent_type":role}))
            .to_string();
        assert!(hint.contains(expected) && !hint.contains("checkout"));
    }
    let report = |body| repo.fire("SubagentStop", json!({"last_assistant_message":body}));
    let reply = report("Findings\nprivate report").to_string();
    assert!(reply.contains("systemMessage") && !reply.contains("private report"));
    assert_eq!(report("## Checks\nNone\n**Blockers**\nNone"), json!({}));
    assert!(!repo.state().join("sessions").exists());
}

#[test]
fn unvalidated_input_and_corrupt_records_are_never_used_as_context() {
    let repo = Clone::installed();
    let mut child = repo
        .launcher()
        .arg("checkpoint")
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(br#"{"transcript_path":"UNVALIDATED"}"#)
        .unwrap();
    assert!(!child.wait().unwrap().success());
    repo.put(&repo.root, "one", &json!({"next":"task"}));
    let path = repo.record();
    for record in [
        json!({"notes":{"other":"UNVALIDATED"}}),
        json!({"notes":{"next":["UNVALIDATED"]}}),
        json!({"notes":{"next":"UNVALIDATED".repeat(160)}}),
        json!({"runs":{"a".repeat(32):{"kind":"UNVALIDATED","status":"finished"}}}),
        json!({"activity":[["UNVALIDATED"]]}),
    ] {
        write(&path, record.to_string());
        let result = repo
            .fire("SessionStart", json!({"source":"resume"}))
            .to_string();
        assert!(result.contains("unavailable") && !result.contains("UNVALIDATED"));
        repo.refuse(&["checkpoint", "--show"]);
        assert_eq!(read_json(&path), record);
    }
}

#[test]
fn legacy_records_only_restore_notes_once_and_cannot_claim_success() {
    let repo = Clone::installed();
    repo.put(&repo.root, "one", &json!({"next":"original"}));
    let path = repo.record();
    let legacy = path.with_extension("").with_extension("json");
    fs::rename(&path, &legacy).unwrap();
    let mut old = read_json(&legacy);
    old["runs"] = json!({"a".repeat(32):{"status":"finished","kind":"test","started":1,"ended":2,"input":"0".repeat(64),"exit_code":0}});
    old["checks"] = json!({"old":"obsolete"});
    write(&legacy, old.to_string());
    let first = repo.fire("SessionStart", json!({})).to_string();
    assert!(first.contains("original") && first.contains("retired") && !first.contains("exit 0"));
    write(&legacy, r#"{"notes":{"next":"obsolete"}}"#);
    assert!(
        repo.fire("SessionStart", json!({}))
            .to_string()
            .contains("original")
    );
    repo.manage(&["checkpoint", "--clear"]);
    assert!(
        !repo
            .fire("SessionStart", json!({}))
            .to_string()
            .contains("obsolete")
    );
}

#[test]
fn expiration_keeps_cancellation_while_any_live_record_depends_on_it() {
    let repo = Clone::installed();
    repo.fire("Interrupt", json!({}));
    repo.manage(&["checkpoint", "--clear"]);
    let marker = single(&repo.state().join("sessions"), ".cancel");
    let age = |path: &Path| {
        fs::File::open(path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH)
            .unwrap()
    };
    age(&marker);
    repo.fire("SessionStart", json!({"session_id":"other"}));
    assert!(marker.exists());
    assert_eq!(repo.checkpoint()["cancelled"], "Interrupt");
    let path = repo.record();
    age(&path);
    repo.fire("SessionStart", json!({"session_id":"other"}));
    assert!(!path.exists() && !marker.exists());
    repo.fire("SessionEnd", json!({}));
    repo.manage(&["purge"]);
    assert!(!marker.exists());
}

#[test]
fn resume_preexisting_linked_session_and_cancel_across_a_python_upgrade() {
    let repo = Clone::installed();
    let linked = repo.linked();
    repo.put(&linked, "one", &json!({"next":"verify linked input"}));
    repo.fire_at(&linked, "Interrupt", json!({}));
    let sessions = repo.state().join("sessions");
    let path = repo.record();
    let marker = single(&sessions, ".cancel");
    let expected = fs::read(&marker).unwrap();
    // pathlib created this intermediate under the clone's private home
    // with the process umask (typically 022), unlike the leaf.
    permissions(&sessions, 0o755);
    let reply = repo
        .fire_at(&linked, "SessionStart", json!({"source":"resume"}))
        .to_string();
    assert!(reply.contains("verify linked input"), "{reply}");
    assert_eq!(repo.show(&linked, "one")["cancelled"], "Interrupt");
    assert_eq!(fs::read(marker).unwrap(), expected);
    for dir in [&sessions, path.parent().unwrap()] {
        assert_eq!(
            fs::metadata(dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
    assert!(
        !repo
            .checkpoint()
            .to_string()
            .contains("verify linked input")
    );
}

#[test]
fn never_adjust_a_redirected_sessions_directory_or_unprotected_leaf() {
    let repo = Clone::installed();
    let outside = repo.home.join("foreign");
    fs::create_dir(&outside).unwrap();
    permissions(&outside, 0o755);
    let sessions = repo.state().join("sessions");
    symlink(&outside, &sessions).unwrap();
    failed(repo.launcher().args(["checkpoint", "--show"]));
    assert_eq!(
        fs::metadata(&outside).unwrap().permissions().mode() & 0o777,
        0o755
    );
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    fs::remove_file(sessions).unwrap();
    repo.put(&repo.root, "one", &json!({"next":"old note"}));
    let path = repo.record();
    permissions(path.parent().unwrap(), 0o755);
    failed(repo.launcher().args(["checkpoint", "--show"]));
}
