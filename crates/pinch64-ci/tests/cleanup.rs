// SPDX-License-Identifier: GPL-3.0-or-later

use std::{
    env, fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn isolated(exe: &str, root: &Path) -> Command {
    let mut cmd = Command::new(exe);
    for (key, _) in env::vars_os() {
        if key.to_string_lossy().to_uppercase().starts_with("GIT_") {
            cmd.env_remove(key);
        }
    }
    cmd.current_dir(root)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_TEMPLATE_DIR", "");
    cmd
}

fn git(root: &Path, args: &[&str]) {
    let status = isolated("git", root).args(args).status().unwrap();
    assert!(status.success(), "{args:?}");
}

fn cli(root: &Path, args: &[&str], input: &str, code: i32) -> String {
    let mut child = isolated(env!("CARGO_BIN_EXE_pinch64-ci"), root)
        .arg("cleanup")
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(code),
        "{:?}: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(if code == 0 { out.stdout } else { out.stderr }).unwrap()
}

struct Repo(tempfile::TempDir);
impl Repo {
    fn new() -> Self {
        let temp = tempfile::Builder::new()
            .prefix("cleanup tests ")
            .tempdir()
            .unwrap();
        let root = temp.path();
        git(root, &["init", "-q"]);
        git(
            root,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgSign=false",
                "commit",
                "--allow-empty",
                "-qm",
                "base",
            ],
        );
        for path in ["task space", "comparison"] {
            git(root, &["worktree", "add", "-q", "--detach", path]);
        }
        Self(temp)
    }
}

#[test]
fn receipts_only_observe_owned_trees_in_the_same_repository() {
    let repo = Repo::new();
    let root = repo.0.path();
    let both = cli(root, &["capture", "task space", "comparison"], "", 0);
    let result = root.join("comparison/target/variant/release/evidence");
    fs::create_dir_all(result.parent().unwrap()).unwrap();
    fs::write(&result, b"keep").unwrap();
    git(root, &["worktree", "remove", "task space"]);
    assert!(cli(root, &["verify"], &both, 1).contains("still registered"));
    assert_eq!(fs::read(&result).unwrap(), b"keep");
    fs::rename(&result, root.join("preserved")).unwrap();
    git(root, &["worktree", "remove", "comparison"]);
    assert!(cli(root, &["verify"], &both, 0).contains("2 recorded"));
    let foreign = Repo::new();
    cli(foreign.0.path(), &["verify"], &both, 2);
    for bad in ["", "null", "{}", "bad", r#"{"common":"wrong","trees":{}}"#] {
        cli(root, &["verify"], bad, 2);
    }
}

#[test]
fn refuse_aliases_bad_scope_moved_and_recreated_names() {
    let repo = Repo::new();
    let root = repo.0.path();
    for paths in [
        vec!["capture"],
        vec!["capture", "."],
        vec!["capture", "nonexistent"],
        vec!["capture", "task space", "task space"],
        vec!["capture", "comparison/.git"],
    ] {
        cli(root, &paths, "", 2);
    }
    cli(&root.join("comparison"), &["capture", "."], "", 2);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("comparison"), root.join("alias")).unwrap();
        cli(root, &["capture", "alias"], "", 2);
    }
    let record = cli(root, &["capture", "task space"], "", 0);
    git(root, &["worktree", "move", "task space", "moved"]);
    assert!(cli(root, &["verify"], &record, 1).contains("metadata remains"));
    git(root, &["worktree", "remove", "moved"]);
    cli(root, &["verify"], &record, 0);
    fs::create_dir(root.join("task space")).unwrap();
    assert!(cli(root, &["verify"], &record, 1).contains("directory entry"));
    #[cfg(unix)]
    {
        fs::remove_dir(root.join("task space")).unwrap();
        std::os::unix::fs::symlink(root.join("missing"), root.join("task space")).unwrap();
        assert!(cli(root, &["verify"], &record, 1).contains("redirected path"));
    }
    let other = cli(root, &["capture", "comparison"], "", 0);
    fs::rename(root.join("comparison"), root.join("stale")).unwrap();
    assert!(cli(root, &["verify"], &other, 1).contains("still registered"));
}
