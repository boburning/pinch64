// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use sha2::{Digest, Sha256};

#[test]
fn reviewed_version_is_installed_per_clone_and_reversible() {
    let repo = Clone::new();
    assert_eq!(repo.manage(&["status"]).trim(), r#"{"installed":false}"#);
    repo.refuse(&["install"]);
    repo.manage(&["install", "--codex"]);
    assert!(repo.git(&["status", "--porcelain"]).is_empty());
    let path = single(&repo.state(), ".bin");
    assert_eq!(fs::read(&path).unwrap(), fs::read(BINARY).unwrap());
    for (file, expected) in [
        (repo.state(), 0o700),
        (path, 0o700),
        (repo.root.join(".codex/hooks.json"), 0o600),
        (repo.root.join(".git/pinch64-hooks"), 0o700),
    ] {
        assert_eq!(
            file.metadata().unwrap().permissions().mode() & 0o777,
            expected
        );
    }
    let hook = repo.root.join(".git/hooks/pre-commit");
    repo.manage(&["install", "--git"]);
    repo.manage(&["update"]); // same version must preserve the previous distinct setup
    repo.manage(&["rollback"]);
    assert!(!hook.exists());
    assert!(repo.manage(&["doctor"]).contains("git version"));
    repo.manage(&["rollback"]);
    assert!(hook.exists());
    repo.manage(&["uninstall"]);
    for name in [
        ".git/hooks/pre-commit",
        ".git/hooks/pre-push",
        ".git/pinch64-hooks",
        ".codex/hooks.json",
    ] {
        assert!(!repo.root.join(name).exists());
    }
    assert!(single(&repo.state(), ".bin").exists());
}

#[test]
fn arbitrary_or_edited_entrypoints_and_custom_hooks_path_survive() {
    let repo = Clone::new();
    let hook = repo.root.join(".git/hooks/pre-push");
    write(&hook, "existing");
    repo.refuse(&["install", "--git", "--codex"]);
    assert_eq!(fs::read_to_string(&hook).unwrap(), "existing");
    assert!(!repo.root.join(".codex/hooks.json").exists());
    fs::remove_file(&hook).unwrap();
    let launcher = repo.root.join(".git/pinch64-hooks");
    write(&launcher, "existing");
    repo.refuse(&["install", "--codex"]);
    assert_eq!(fs::read_to_string(&launcher).unwrap(), "existing");
    fs::remove_file(&launcher).unwrap();
    repo.git(&["config", "core.hooksPath", "other"]);
    repo.refuse(&["install", "--git"]);
    repo.manage(&["install", "--codex"]);
    repo.git(&["config", "--unset", "core.hooksPath"]);
    repo.manage(&["install", "--git"]);
    repo.git(&["config", "core.hooksPath", "other"]);
    for action in ["update", "doctor", "status"] {
        repo.refuse(&[action]);
    }
    assert_eq!(repo.git(&["config", "core.hooksPath"]).trim(), "other");
    repo.git(&["config", "--unset", "core.hooksPath"]);
    repo.manage(&["doctor"]);
    let config = repo.root.join(".codex/hooks.json");
    write(&config, "edited");
    for action in ["uninstall", "update", "rollback", "doctor"] {
        repo.refuse(&[action]);
    }
    assert_eq!(fs::read_to_string(config).unwrap(), "edited");
    assert!(hook.exists());
}

#[test]
fn state_must_be_private_and_outside_any_worktree() {
    let repo = Clone::new();
    let linked = repo.linked();
    let alias = repo.home.join("alias");
    symlink(&repo.root, &alias).unwrap();
    for location in [&alias, &linked, &repo.root, Path::new("relative")] {
        failed(
            repo.cmd(BINARY)
                .args(["install", "--codex"])
                .env("XDG_STATE_HOME", location),
        );
    }
    assert!(!repo.root.join("pinch64-hooks").exists());
    repo.manage(&["status"]);
    permissions(&repo.state(), 0o755);
    repo.refuse(&["install", "--codex"]);
}

#[test]
fn versioned_config_and_symlinks_are_not_replaced() {
    let repo = Clone::new();
    repo.write(".codex/hooks.json", "local");
    repo.git(&["add", "--force", ".codex/hooks.json"]);
    repo.refuse(&["install", "--codex"]);
    assert_eq!(
        fs::read_to_string(repo.root.join(".codex/hooks.json")).unwrap(),
        "local"
    );
    repo.git(&["rm", "--cached", ".codex/hooks.json"]);
    fs::remove_file(repo.root.join(".codex/hooks.json")).unwrap();
    symlink("missing", repo.root.join(".codex/hooks.json")).unwrap();
    repo.refuse(&["install", "--codex"]);
    assert!(repo.root.join(".codex/hooks.json").is_symlink());
    symlink("missing", repo.root.join(".git/hooks/pre-push")).unwrap();
    repo.refuse(&["install", "--git"]);
    assert!(!repo.root.join(".git/hooks/pre-commit").exists());
}

#[test]
fn missing_or_changed_binary_never_blocks_git_but_fails_health() {
    let repo = Clone::new();
    repo.manage(&["install", "--codex", "--git"]);
    for name in [
        ".git/hooks/pre-push",
        ".git/hooks/pre-commit",
        ".git/pinch64-hooks",
    ] {
        let file = repo.root.join(name);
        permissions(&file, 0o600);
        repo.refuse(&["doctor"]);
        repo.refuse(&["status"]);
        permissions(&file, 0o700);
    }
    let path = single(&repo.state(), ".bin");
    permissions(&path, 0o600);
    repo.refuse(&["doctor"]);
    write(&path, "different");
    permissions(&path, 0o700);
    repo.refuse(&["update"]);
    repo.refuse(&["status"]);
    fs::remove_file(&path).unwrap();
    for hook in ["pre-push", "pre-commit"] {
        let result = invoke(&mut repo.cmd(repo.root.join(".git/hooks").join(hook)), "");
        assert!(
            String::from_utf8(result.stderr)
                .unwrap()
                .contains("unavailable")
        );
    }
    repo.refuse(&["doctor"]);
    repo.manage(&["uninstall"]);
}

#[test]
fn linked_checkout_uses_the_installed_version_without_cargo_or_python() {
    let repo = Clone::installed();
    let other = repo.linked();
    assert!(other.join(".codex").is_dir());
    assert!(!other.join(".codex/hooks.json").exists());
    invoke(
        repo.cmd("git")
            .current_dir(&other)
            .args(["check-ignore", ".codex/hooks.json"]),
        "",
    );
    // Ensure changes to source, hooks or local toolchains cannot affect runtime dispatch.
    for name in [
        "Cargo.toml",
        "crates/pinch64-hooks/src/main.rs",
        "tools/hooks/codex-hooks.template.json",
    ] {
        write(other.join(name), "broken");
    }
    for program in ["cargo", "rustc", "python", "python3"] {
        command_file(&repo.bin.join(program), "touch \"$HOME/unwanted\"; exit 1");
    }
    let summary = repo.fire_at(&other, "SessionStart", json!({}));
    assert!(summary.to_string().contains("linked checkout"));
    repo.put(&other, "one", &json!({"next":"old"}));
    assert_eq!(repo.show(&other, "one")["notes"]["next"], "old");
    assert_eq!(repo.checkpoint(), json!({}));
    assert!(!repo.home.join("unwanted").exists());
    let different = Clone::new();
    failed(
        repo.launcher()
            .current_dir(&different.root)
            .args(["checkpoint", "--show"]),
    );
}

#[test]
fn legacy_snapshots_upgrade_and_rollback_without_importing_python() {
    let repo = Clone::new();
    repo.manage(&["status"]);
    let home = repo.state();
    let bytes = b"synthetic zipapp";
    let version: String = Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    write(home.join(format!("{version}.pyz")), bytes);
    let mut files = json!({});
    for name in ["pre-commit", "pre-push"] {
        let path = repo.root.join(".git/hooks").join(name);
        let wrapper = "#!/bin/sh\necho 'synthetic legacy launcher'\n";
        files[path.to_str().unwrap()] = json!(wrapper);
        write(&path, wrapper);
        permissions(&path, 0o700);
    }
    let info = json!({"current":{"version":version,"git":true,"codex":false,"python":"/bin/false","files":files},"previous":{}});
    write(home.join("installation.json"), info.to_string());
    repo.manage(&["update"]);
    let path = repo.root.join(".git/hooks/pre-commit");
    assert!(fs::read_to_string(&path).unwrap().contains(".bin"));
    repo.manage(&["rollback"]);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        files[path.to_str().unwrap()]
    );
    repo.manage(&["rollback"]);
    repo.manage(&["uninstall"]);
}

#[test]
fn observers_skip_relative_and_checkout_local_tools() {
    let repo = Clone::new();
    repo.manage(&["install", "--git", "--codex"]);
    for name in ["git", "rustfmt"] {
        command_file(&repo.root.join(name), r#"touch "$HOME/untrusted"; exit 1"#);
    }
    command_file(&repo.bin.join("rustfmt"), "cat");
    let alias = repo.home.join("unsafe");
    symlink(&repo.root, &alias).unwrap();
    let path = format!(
        ".:{}:{}:{}:{}",
        alias.display(),
        repo.root.display(),
        repo.bin.display(),
        std::env::var("PATH").unwrap()
    );
    repo.write("example.rs", "fn f() {}\n");
    repo.git(&["add", "example.rs"]);
    let start = text(
        repo.event("SessionStart").env("PATH", &path),
        r#"{"hook_event_name":"SessionStart","session_id":"one"}"#,
    );
    assert!(start.contains("main checkout"));
    let result = invoke(
        repo.cmd(repo.root.join(".git/hooks/pre-commit"))
            .env("PATH", path),
        "",
    );
    assert!(result.stderr.is_empty(), "{result:?}");
    assert!(!repo.home.join("untrusted").exists());
}
