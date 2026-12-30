// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

impl Clone {
    fn advice(&self, command: &str) -> String {
        let reply = self.fire(
            "PreToolUse",
            json!({"tool_name":"Bash","tool_input":{"command":command}}),
        );
        let message = reply["systemMessage"].as_str().unwrap_or_default();
        assert!(
            reply == json!({}) || reply == json!({"systemMessage":message}),
            "{reply}"
        );
        assert!(
            !message.contains(command) && !message.contains("unavailable"),
            "{message}"
        );
        message.to_owned()
    }

    fn advises(&self, expected: &str, commands: &[&str]) {
        for command in commands {
            let advice = self.advice(command);
            if expected.is_empty() {
                assert!(advice.is_empty(), "{command} -> {advice}");
            } else {
                assert!(advice.contains(expected), "{command} -> {advice}");
            }
        }
    }

    fn advisory(&self, name: &str, lines: &str) -> String {
        let result = invoke(
            &mut self.cmd(self.root.join(".git/hooks").join(name)),
            lines,
        );
        let message = String::from_utf8(result.stderr).unwrap();
        assert!(!message.contains("hook unavailable"), "{message}");
        message
    }
}

#[test]
fn staged_whitespace_formatter_and_template_use_index_only() {
    let repo = Clone::new();
    repo.manage(&["install", "--git"]);
    let formatter = repo.bin.join("rustfmt");
    command_file(
        &formatter,
        r#"test "$RUSTUP_AUTO_INSTALL" = 0 && test "$PWD" != "$HOME/test ' repo" && sed s/bad/good/"#,
    );
    let template = "tools/hooks/codex-hooks.template.json";
    repo.write(template, r#"{"Stop":"["}"#);
    repo.write("example.rs", "bad\n");
    repo.write("new file", "space \n");
    repo.git(&["add", "."]);
    repo.write(template, r#"{"Stop":null}"#);
    repo.write("example.rs", "good\n");
    repo.write("new file", "fixed\n");
    let warnings = repo.advisory("pre-commit", "");
    for warning in ["whitespace", "Rust formatting", "template"] {
        assert!(warnings.contains(warning), "{warnings}");
    }
    assert_eq!(repo.git(&["show", ":new file"]), "space \n");
    assert_eq!(
        fs::read_to_string(repo.root.join("new file")).unwrap(),
        "fixed\n"
    );
    repo.git(&["add", "."]);
    assert!(repo.advisory("pre-commit", "").is_empty());
    command_file(&formatter, "exit 1");
    assert!(repo.advisory("pre-commit", "").contains("failed to run"));
}

#[test]
fn git_hooks_warn_without_blocking_even_when_an_input_disappears_before_push() {
    let repo = Clone::new();
    repo.manage(&["install", "--git"]);
    let old = repo.git(&["rev-parse", "HEAD"]);
    let filename = "personal\nsave.EEP";
    repo.write(filename, "synthetic");
    repo.git(&["add", "."]);
    let check = |cmd: &mut Command| {
        let msg = String::from_utf8(invoke(cmd, "").stderr).unwrap();
        assert!(
            msg.contains("private inputs")
                && !msg.contains("unavailable")
                && !msg.contains("personal"),
            "{msg}"
        );
    };
    check(repo.cmd("git").args(["commit", "-qm", "add"]));
    repo.git(&["rm", filename]);
    repo.git(&["commit", "-qm", "remove"]);
    let head = repo.git(&["rev-parse", "HEAD"]);
    let zero = "0".repeat(40);
    let deletion = format!("(delete) {zero} refs/heads/old {old}");
    assert!(repo.advisory("pre-push", &deletion).is_empty());
    for base in [old.trim(), &zero, &"1".repeat(40)] {
        let message = repo.advisory(
            "pre-push",
            &format!("{deletion}HEAD {} refs/heads/test {base}\n", head.trim()),
        );
        assert!(
            message.contains("private inputs") && !message.contains("personal"),
            "{message}"
        );
    }
    let remote = repo.home.join("offline.git");
    invoke(
        repo.cmd("git").args(["init", "--bare", "-q"]).arg(&remote),
        "",
    );
    check(
        repo.cmd("git")
            .args(["push", "-q"])
            .arg(&remote)
            .arg("HEAD:refs/heads/check"),
    );
    assert_eq!(
        text(
            repo.cmd("git")
                .current_dir(remote)
                .args(["rev-parse", "refs/heads/check"]),
            ""
        ),
        head
    );
}

#[test]
fn each_checked_in_cartridge_requires_its_exact_path_mode_and_digest() {
    fn collect(dir: &Path, fixtures: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                collect(&path, fixtures);
            } else if path.extension() == Some("z64".as_ref()) {
                fixtures.push(path);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut fixtures = Vec::new();
    for member in fs::read_dir(root.join("crates")).unwrap() {
        let dir = member.unwrap().path().join("tests/fixtures");
        if dir.is_dir() {
            collect(&dir, &mut fixtures);
        }
    }
    assert!(!fixtures.is_empty());
    let repo = Clone::new();
    repo.manage(&["install", "--git", "--codex"]);
    for original in &fixtures {
        let path = original.strip_prefix(&root).unwrap();
        let cmd = format!("git add -- {}", path.display());
        let file = repo.root.join(path);
        write(&file, fs::read(original).unwrap());
        repo.advises("", &[&cmd, "git add -A"]);
        permissions(&file, 0o755);
        repo.advises("private inputs", &[&cmd]);
        permissions(&file, 0o644);
        write(&file, "modified");
        repo.advises("private inputs", &[&cmd, "git add ."]);
        fs::remove_file(&file).unwrap();
        symlink(original, &file).unwrap();
        repo.advises("private inputs", &[&cmd]);
        fs::remove_file(&file).unwrap();
        write(&file, fs::read(original).unwrap());
    }
    repo.git(&["add", "."]);
    assert!(repo.advisory("pre-commit", "").is_empty());
    write(
        repo.root.join(fixtures[0].strip_prefix(&root).unwrap()),
        "replacement",
    );
    repo.git(&["add", "."]);
    assert!(repo.advisory("pre-commit", "").contains("private inputs"));
}

#[test]
fn warnings_cover_writes_and_sources_and_treat_unknown_syntax_as_uncertain() {
    let repo = Clone::installed();
    symlink(&repo.home, repo.root.join("link")).unwrap();
    for command in [
        "git -C .. reset --hard",
        "git worktree remove -f other",
        "git clean -fdx",
        "git add 'personal save.EEP'",
        "rm link/file",
        "cd .. && git reset --hard",
        "echo abc > private.z64",
        "cp 'file name.SAV' ordinary.dat",
        "mv -- -input.eep safe.txt",
        "git mv private.mpk renamed",
        "git status && cp x.sav out",
        "cat safe > 'private file.z64'",
        "git status; git reset --hard",
    ] {
        assert!(!repo.advice(command).is_empty(), "{command}");
    }
    let patch = repo.fire(
        "PreToolUse",
        json!({"tool_name":"apply_patch","tool_input":{"command":"*** Move to: ../other"}}),
    );
    assert!(patch.get("systemMessage").is_some());
    repo.advises(
        "",
        &[
            "git status",
            "cargo build",
            "touch local",
            "git add src/lib.rs",
            "cp ../public.txt local",
            "git diff && git add README.md",
            "rg 'add' README.md",
            "git status --short",
            "git add 'a;b.md'",
        ],
    );
    repo.advises(
        "Uncertain",
        &[
            "git --literal-pathspecs add x.sav",
            "git add --al",
            "git add --dr -A",
            "git add --renormalize .",
            "git add $FILES",
            r#"cp "$SAVE" ordinary"#,
            "env git add x.sav",
        ],
    );
    repo.advises(
        "hard reset",
        &["git status && git -c color.ui=never reset --hard"],
    );
}

#[test]
fn staging_scope_distinguishes_ignored_tracked_deleted_and_overridden_files() {
    let repo = Clone::installed();
    repo.write(".gitignore", "*.eep\n");
    repo.write("sub/private.eep", "");
    repo.advises("", &["git add -A"]);
    repo.advises("private inputs", &["git add -f sub"]);
    repo.write("user file.sav", "");
    repo.advises(
        "private inputs",
        &[
            "git add .",
            "git add -A",
            "git add --all",
            "git -C sub add -A",
            "git status && git add .",
            "git add -- '*.sav'",
        ],
    );
    repo.advises(
        "",
        &[
            "git add -u",
            "git add sub",
            "git -C sub add .",
            "git status && git add README.md",
            "git add . ':!*.sav'",
        ],
    );
    repo.git(&["add", "user file.sav"]);
    repo.write("user file.sav", "synthetic");
    repo.advises("private inputs", &["git add -u"]);
    fs::remove_file(repo.root.join("user file.sav")).unwrap();
    repo.advises("", &["git add -A"]);
    let excludes = repo.home.join("excludes");
    write(&excludes, "*.sav\n");
    repo.git(&["config", "core.excludesFile", excludes.to_str().unwrap()]);
    repo.write("synthetic.sav", "");
    repo.advises("", &["git add -A"]);
    let args = ["-c", "core.excludesFile=/dev/null", "add", "-A"];
    repo.advises("Uncertain", &[&format!("git {}", args.join(" "))]);
    repo.git(&args);
    assert!(
        repo.git(&["diff", "--cached", "--name-only"])
            .contains("synthetic.sav")
    );
}

#[test]
fn shell_operators_and_dry_run_arguments_do_not_hide_real_writes() {
    let repo = Clone::installed();
    let commands = [
        "git add -A >|log",
        "git add -A 2>&1",
        "git status && git add -A 2>&1 | head",
        "git add --all >log",
        "git add -A >/dev/null 2>&1",
        "git add --all # stage changes",
        "git add -A #comment",
        "echo '#' && git add -A",
    ];
    repo.advises("", &commands);
    repo.write("2026/synthetic.sav", "");
    repo.advises("private inputs", &commands);
    repo.write("x.sav", "");
    repo.advises(
        "private inputs",
        &[
            "git add -- 2026 >log",
            "git add -A 2> file.sav",
            "echo '>' >|x.sav",
            "git add --dry-run -A >x.sav",
            "git add -- --dry-run x.sav",
            "echo ';' && cp 'x.sav' out",
        ],
    );
    repo.advises(
        "",
        &[
            "git add README.md 2>log",
            "echo '>' x.sav",
            "printf '%s' ';' cp x.sav out",
            r"echo \> x.sav",
            "git add --dry-run -A",
            "git add -An x.sav",
            "git add --no-dry-run -nA",
        ],
    );
    repo.write("-n", "x.sav\n");
    for args in [
        &["add", "-n", "--no-dry-run", "-A"][..],
        &["add", "--dry-run", "--no-dry-run", "x.sav"],
        &["add", "--pathspec-from-file", "-n"],
    ] {
        repo.advises("private inputs", &[&format!("git {}", args.join(" "))]);
        repo.git(args);
        assert!(
            repo.git(&["diff", "--cached", "--name-only"])
                .contains("x.sav")
        );
        repo.git(&["reset", "-q"]);
    }
}
