// SPDX-License-Identifier: GPL-3.0-or-later

//! Assert the allowlist against raw Git data and exercise the exact
//! bootstrap and Required scripts in a synthetic checkout, without Actions.

#[cfg(target_os = "linux")]
mod program;
#[path = "../../../tools/ci/select_checks.rs"]
mod selector;

const WORKFLOW: &str = include_str!("../../../.github/workflows/ci.yml");
const MONITOR: &str = include_str!("../../../.github/workflows/advisories.yml");

fn record(header: &str, path: &str) -> Vec<u8> {
    format!("{header}\0{path}\0").into_bytes()
}

const ADD: &str = ":000000 100644 0000000 abc1234 A";
const EDIT: &str = ":100644 100644 abc1234 def5678 M";
const DELETE: &str = ":100644 000000 abc1234 0000000 D";

#[test]
fn allow_only_regular_prose_or_one_edited_inventory() {
    let mut prose = vec![];
    for name in [
        "README.md",
        "CONTRIBUTING.md",
        "SECURITY.md",
        "docs/TESTING.md",
        "docs/Cargo.lock.md",
        "docs/audits/name with spaces\nand newline.md",
    ] {
        prose.extend(record(ADD, name));
        assert_eq!(selector::classify(&prose, true), Some((true, false)));
        assert_eq!(selector::classify(&prose, false), Some((true, false)));
    }
    let changes = selector::changes(&prose).unwrap();
    assert_eq!(changes[0].oid, b"abc1234");
    let inventory = record(EDIT, "docs/compatibility.json");
    assert_eq!(selector::classify(&inventory, true), Some((true, false)));
    assert_eq!(selector::classify(&inventory, false), Some((false, false)));
    for mixed in [&prose, &record(EDIT, "crates/core.rs")] {
        assert_eq!(
            selector::classify(&[&inventory[..], mixed].concat(), true),
            Some((false, false))
        );
    }
    for header in [
        ADD,
        DELETE,
        ":100644 100755 abc1234 def5678 M",
        ":120000 120000 abc1234 def5678 M",
    ] {
        assert_eq!(
            selector::classify(&record(header, "docs/compatibility.json"), true),
            Some((false, false))
        );
    }
    for header in [
        DELETE,
        ":100644 120000 abc1234 def5678 T",
        ":160000 160000 abc1234 def5678 M",
        ":100644 100755 abc1234 def5678 M",
        ":120000 120000 abc1234 def5678 M",
    ] {
        assert_eq!(
            selector::classify(&record(header, "README.md"), true),
            Some((false, false))
        );
    }
}

#[test]
fn only_a_pr_omits_emulator_checks_for_android_app_files() {
    let app = record(EDIT, "android/app/src/main/kotlin/Storage.kt");
    let new = record(ADD, "android/app/src/main/res/new file.xml");
    let guide = record(EDIT, "docs/TESTING.md");
    let mixed = [&app[..], &new, &guide].concat();
    for diff in [&app, &new, &mixed] {
        assert_eq!(selector::classify(diff, true), Some((true, false)));
        assert_eq!(selector::classify(diff, false), Some((false, false)));
    }
    for path in [
        "crates/pinch64-android/src/jni.rs",
        "crates/pinch64-android/README.md",
        "crates/pinch64-android-tools/src/main.rs",
        "androids/app.kt",
        "android",
        "docs/compatibility.json",
        "Cargo.lock",
        ".github/workflows/ci.yml",
    ] {
        let diff = [&app[..], &record(EDIT, path)].concat();
        assert!(!selector::classify(&diff, true).unwrap().0, "{path}");
    }
    assert_eq!(
        selector::classify(&record(ADD, "android/Cargo.toml"), true),
        Some((false, true))
    );
    for header in [
        DELETE,
        ":100644 120000 abc1234 def5678 T",
        ":100644 100755 abc1234 def5678 M",
        ":160000 160000 abc1234 def5678 M",
    ] {
        let diff = record(header, "android/gradle.properties");
        assert_eq!(selector::classify(&diff, true), Some((false, false)));
    }
}

/// The app's files may skip the emulator jobs only while those jobs do not
/// depend on them. The repository checks always test the tools listed here.
/// This finds paths written out in any tracked file, not ones put together
/// from smaller pieces.
#[test]
fn only_always_tested_tools_name_android_app_files() {
    const NAMES: &str = r#"(^|[^[:alnum:]_.-])android([/"'`]|$)"#;
    let tools = [
        "crates/pinch64-repo/",
        "crates/pinch64-android-tools/",
        "crates/pinch64-ci/",
        "crates/pinch64-hooks/",
        "tools/ci/select_checks.rs",
    ];
    // The target system, a command name, a web address and a comment.
    let others = [
        ("", "target_os"),
        ("crates/pinch64-rdp/build.rs", "\"android\" => {"),
        ("crates/pinch64-xtask/src/main.rs", "Some(\"android\") =>"),
        ("crates/pinch64-package/src/notices/player.rs", "https://"),
        ("crates/pinch64-android/src/jni.rs", "//!"),
        ("tools/package/licenses/NOTICES.txt", "i-slint-core"),
        (".gitignore", "/android/"),
        (".gitattributes", "android/gradlew.bat"),
    ];
    let found = std::process::Command::new("git")
        .args(["grep", "-nIE", NAMES, "--", ".", ":!android/", ":!*.md"])
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .output()
        .unwrap();
    assert!(found.status.success(), "{found:?}");
    let found = String::from_utf8(found.stdout).unwrap();
    assert!(found.contains("crates/pinch64-repo/src/lib.rs"), "{found}");
    for line in found.lines() {
        let known = tools.iter().any(|tool| line.starts_with(tool))
            || others
                .iter()
                .any(|(file, text)| line.starts_with(file) && line.contains(text));
        assert!(
            known,
            "If a check reads the Android app here, its PRs must run it: {line}"
        );
    }
}

#[test]
fn unrelated_or_mixed_changes_stay_full_without_a_date_dependent_lookup() {
    for path in [
        "crates/pinch64-ci/src/metrics/contract.rs",
        "crates/pinch64-ci/tests/selection.rs",
        "crates/pinch64-repo/src/skills/mod.rs",
        "crates/core.rs",
        "crates/pinch64-rdp/build.rs",
        "tools/bench/README.md",
        "crates/pinch64-catalog/src/lib.rs",
        "crates/pinch64-site/src/main.rs",
        "site/catalog/manifest.json",
        "site/index.html",
        "rust-toolchain.toml",
        ".gitmodules",
        ".github/workflows/ci.yml",
        "AGENTS.md",
        "CLAUDE.md",
        "new.md",
        "tools/package/PLAYER.md",
        ".agents/skills/S/SKILL.md",
        "docs/other/compatibility.json",
        "docs/generated.bin",
        "tools/deny.toml",
        "crates/deny.toml.rs",
    ] {
        for header in [ADD, EDIT, DELETE] {
            let mut diff = record(header, path);
            assert_eq!(
                selector::classify(&diff, true),
                Some((false, false)),
                "{path}"
            );
            diff.extend(record(EDIT, "docs/a.md"));
            assert_eq!(
                selector::classify(&diff, true),
                Some((false, false)),
                "{path}"
            );
        }
    }
}

#[test]
fn unreadable_ambiguous_and_renamed_paths_never_justify_omissions() {
    for raw in [
        &b""[..],
        b"README.md\0",
        b":100644 100644 bad-id def5678 M\0docs/a.md\0",
        b":100644 100644 abc1234 def5678 M\0docs/a.md",
        b":100644 100644 abc1234 def5678 M\0\0",
        b":100644 100644 abc1234 def5678 R100\0README.md\0docs/renamed.md\0",
        b":100644 100644 abc1234 def5678 Q\0docs/a.md\0",
        &record(EDIT, "README.md").repeat(2),
        &record(ADD, "docs/../README.md"),
        &record(EDIT, "docs//README.md"),
        &record(":000000 100644 abc1234 def5678 A", "README.md"),
        &record(":100644 000000 abc1234 def5678 D", "README.md"),
    ] {
        assert_eq!(selector::classify(raw, true), None);
    }
    let rename = [record(DELETE, "Cargo.lock"), record(ADD, "docs/old.md")].concat();
    assert_eq!(selector::classify(&rename, true), Some((false, true)));
}

#[test]
fn every_monitor_input_is_guarded_in_required_and_vice_versa() {
    let trigger = MONITOR
        .split_once("\non:\n")
        .unwrap()
        .1
        .split_once("\npermissions:")
        .unwrap()
        .0;
    assert!(!trigger.contains("pull_request"));
    assert!(trigger.contains("cron: \"") && trigger.contains(" * * *\""));
    assert!(!MONITOR.contains("continue-on-error"));
    let patterns: Vec<_> = trigger
        .lines()
        .filter_map(|line| line.strip_prefix("      - \"")?.strip_suffix('"'))
        .collect();
    for pattern in &patterns {
        for path in [
            pattern.replace("**/", "").replace("**", "x"),
            pattern.replace("**", "x/y"),
        ] {
            for header in [ADD, EDIT, DELETE] {
                let diff = [record(header, &path), record(EDIT, "README.md")].concat();
                assert_eq!(
                    selector::classify(&diff, true),
                    Some((false, true)),
                    "{path}"
                );
            }
        }
    }
    for required in [
        "crates/pinch64-ci/src/github.rs",
        "crates/pinch64-ci/src/lib.rs",
        "crates/pinch64-xtask/src/main.rs",
        "crates/pinch64-repo/src/main.rs",
        "crates/pinch64-repo/src/setup.rs",
        "tools/ci/aux-tools.toml",
        "crates/pinch64-package/build.rs",
        "crates/pinch64-package/src/fingerprint.rs",
        "crates/pinch64-package/src/interrupt.rs",
        "crates/pinch64-package/src/main.rs",
        "crates/pinch64-package/src/lib.rs",
        "**/Cargo.lock",
        "**/Cargo.toml",
        "deny.toml",
        ".cargo/**",
        ".github/actions/cargo-deny/**",
        ".github/workflows/advisories.yml",
        "tools/ci/select_checks.rs",
        "crates/pinch64-package/src/inputs.rs",
        "crates/pinch64-package/src/inputs/**",
        "crates/pinch64-package/src/advisories.rs",
        "crates/pinch64-package/src/advisories/**",
    ] {
        assert!(patterns.contains(&required), "{required}");
    }

    let checks = WORKFLOW
        .split_once("\n  checks:\n")
        .unwrap()
        .1
        .split_once("\n  lint:\n")
        .unwrap()
        .0;
    let (policy, lookup) = checks
        .split_once("      - name: Look up RustSec advisories for changed dependency inputs\n")
        .unwrap();
    assert!(policy.contains("    needs: scope\n"));
    assert_eq!(policy.matches("check bans licenses sources").count(), 2);
    assert!(lookup.contains("        if: needs.scope.outputs.advisories != 'false'\n"));
    assert!(lookup.contains("cargo xtask package advisories check"));
    assert!(!WORKFLOW.contains("continue-on-error"));
}

#[cfg(target_os = "linux")]
mod runner {
    use super::*;
    use crate::program::write_program;
    use serde_json::{Value, json};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use tempfile::TempDir;

    const SELECTOR: &str = "tools/ci/select_checks.rs";
    const SOURCE: &str = include_str!("../../../tools/ci/select_checks.rs");
    const ALL: &str = "native=true\nadvisories=true\n";
    const NATIVE: &str = "native=true\nadvisories=false\n";
    const PROSE: &str = "native=false\nadvisories=false\n";

    fn script(name: &str) -> String {
        let step = WORKFLOW
            .split_once(&format!("      - name: {name}\n"))
            .unwrap()
            .1;
        let body = step.split_once("        run: |\n").unwrap().1;
        body.lines()
            .take_while(|line| line.is_empty() || line.starts_with("          "))
            .map(|line| line.strip_prefix("          ").unwrap_or_default())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn run(command: &mut Command) -> String {
        let output = command.output().unwrap();
        assert!(output.status.success(), "{command:?}\n{output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    struct Repo {
        _temp: TempDir,
        root: PathBuf,
        tools: PathBuf,
    }

    impl Repo {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join("test ' repo");
            let tools = temp.path().join("tools");
            fs::create_dir(&root).unwrap();
            fs::create_dir(&tools).unwrap();
            let repo = Self {
                _temp: temp,
                root,
                tools,
            };
            repo.git(&["init", "-q", "-b", "main"]);
            repo.git(&["config", "user.email", "test@example.invalid"]);
            repo.git(&["config", "user.name", "Selector test"]);
            repo.write("README.md", "one");
            repo.write("docs/TESTING.md", "one");
            repo.write("crates/core.rs", "initial");
            repo.commit();
            repo
        }

        fn command(&self, name: impl AsRef<Path>) -> Command {
            let mut cmd = pinch64_ci::isolated_repository(name.as_ref(), &self.root);
            cmd.env(
                "PATH",
                format!(
                    "{}:{}",
                    self.tools.display(),
                    std::env::var("PATH").unwrap()
                ),
            )
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN");
            cmd
        }

        fn git(&self, args: &[&str]) -> String {
            run(self.command("git").args(args)).trim().into()
        }

        fn write(&self, path: &str, text: &str) {
            let file = self.root.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }

        fn tool(&self, name: &str, body: &str) {
            let path = self.tools.join(name);
            write_program(&path, &format!("#!/bin/sh\n{body}\n"));
        }

        fn commit(&self) {
            self.git(&["add", "."]);
            self.git(&["commit", "--allow-empty", "-qm", "fixture"]);
        }

        fn merge(&self) {
            self.git(&["checkout", "-qB", "change"]);
            self.commit();
            self.git(&["checkout", "-q", "main"]);
            self.git(&["merge", "-q", "--no-ff", "-m", "test", "change"]);
        }

        fn workflow(&self, overrides: &[(&str, &str)]) -> String {
            let temp = tempfile::tempdir().unwrap();
            let output = temp.path().join("output");
            let parents = self.git(&["rev-list", "-1", "--parents", "HEAD"]);
            let ids: Vec<_> = parents.split_whitespace().collect();
            let mut command = self.command("bash");
            command
                .args(["-eo", "pipefail", "-c", &script("Select native checks")])
                .env("GITHUB_EVENT_NAME", "pull_request")
                .env("GITHUB_SHA", ids[0])
                .env("GITHUB_BASE_REF", "main")
                .env("GITHUB_REPOSITORY", "boburning/pinch64")
                .env("PR_BASE", ids.get(1).unwrap_or(&"missing"))
                .env("PR_HEAD", ids.get(2).unwrap_or(&"missing"))
                .env("RUNNER_TEMP", temp.path())
                .env("GITHUB_OUTPUT", &output);
            for (key, value) in overrides {
                command.env(key, value);
            }
            run(&mut command);
            fs::read_to_string(output).unwrap()
        }
    }

    #[test]
    fn synthetic_checkout_ignores_a_callers_index_and_templates() {
        const CHILD: &str = "PINCH64_TEST_INDEX_PROBE";
        if std::env::var_os(CHILD).is_some() {
            let repo = Repo::new();
            assert!(repo.root.join(".git/index").is_file());
            assert!(!repo.root.join(".git/sentinel").exists());
            return;
        }
        let external = tempfile::tempdir().unwrap();
        let index = external.path().join("elsewhere");
        fs::write(external.path().join("sentinel"), "not part of this fixture").unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "runner::synthetic_checkout_ignores_a_callers_index_and_templates",
            ])
            .env(CHILD, "1")
            .env("GIT_INDEX_FILE", &index)
            .env("GIT_TEMPLATE_DIR", external.path())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("test result: ok. 1 passed;"));
        assert!(!index.exists());
    }

    #[test]
    fn workflow_requires_tested_parents_and_executes_only_the_base_selector() {
        let repo = Repo::new();
        repo.write(SELECTOR, SOURCE);
        repo.merge();
        assert_eq!(repo.workflow(&[]), ALL); // rollout from a base without this helper
        repo.write("docs/name with spaces\nand newline.md", "new");
        repo.write("README.md", "edited");
        repo.merge();
        assert_eq!(repo.workflow(&[]), PROSE);
        // The event may name an older base. Only main's history can vouch for
        // the tested one. Nothing after that lookup sees the token.
        assert!(WORKFLOW.contains(
            "GH_TOKEN: ${{ github.event_name != 'workflow_dispatch' && github.token || '' }}\n"
        ));
        let base = repo.git(&["rev-parse", "HEAD^1"]);
        let called = repo.tools.join("called");
        repo.tool(
            "gh",
            r#"echo "$GH_TOKEN $*" >> "$CALLED"; echo "$STATUS"; exit "$CODE""#,
        );
        let path = called.to_str().unwrap();
        for (status, code, expected) in [
            ("ahead", "0", PROSE),
            ("identical", "0", PROSE),
            ("behind", "0", ALL),
            ("diverged", "0", ALL),
            ("", "0", ALL),
            ("Not Found", "1", ALL),
            ("ahead\nbehind", "0", ALL),
        ] {
            assert_eq!(
                repo.workflow(&[
                    ("PR_BASE", "older"),
                    ("GH_TOKEN", "token"),
                    ("CALLED", path),
                    ("STATUS", status),
                    ("CODE", code),
                ]),
                expected,
                "{status}"
            );
            assert_eq!(
                fs::read_to_string(&called).unwrap(),
                format!(
                    "token api repos/boburning/pinch64/compare/{base}...main?per_page=1 --jq .status\n"
                )
            );
            fs::remove_file(&called).unwrap();
        }
        let vouched = [("CALLED", path), ("STATUS", "ahead"), ("CODE", "0")];
        assert_eq!(repo.workflow(&vouched), PROSE);
        assert!(!called.exists(), "an exact base needs no lookup");
        repo.tool(
            "rustc",
            r#"echo "${GH_TOKEN-no token}" > "$CALLED"; exit 1"#,
        );
        assert_eq!(
            repo.workflow(&[("CALLED", path), ("GH_TOKEN", "token")]),
            ALL
        );
        assert_eq!(fs::read_to_string(&called).unwrap(), "no token\n");
        fs::remove_file(repo.tools.join("rustc")).unwrap();
        repo.tool("gh", "exit 1");
        for name in ["GITHUB_SHA", "PR_HEAD", "PR_BASE", "GITHUB_BASE_REF"] {
            assert_eq!(repo.workflow(&[(name, "another")]), ALL, "{name}");
        }
        repo.write("site/style.css", "change");
        repo.merge();
        assert_eq!(repo.workflow(&[]), NATIVE);
        repo.write(
            SELECTOR,
            r#"fn main(){std::fs::write("untrusted", "ran").unwrap();}"#,
        );
        repo.write(
            "rust-toolchain.toml",
            "[toolchain]\npath = \"./untrusted\"\n",
        );
        repo.write(".cargo/config.toml", "[build]\nrustc = \"./untrusted\"\n");
        repo.merge();
        assert_eq!(repo.workflow(&[]), ALL);
        assert!(!repo.root.join("untrusted").exists());
    }

    #[test]
    fn missing_compiler_broken_base_or_bad_output_cannot_skip_checks() {
        let repo = Repo::new();
        repo.write(SELECTOR, "broken");
        repo.commit();
        repo.write(SELECTOR, r#"fn main(){println!("native=false");}"#);
        repo.merge();
        assert_eq!(repo.workflow(&[]), ALL);
        repo.write(SELECTOR, SOURCE);
        repo.merge();
        assert_eq!(repo.workflow(&[]), ALL);
        repo.write("README.md", "edited");
        repo.merge();
        repo.tool("rustc", r#"echo invoked > "$CALLED"; exit 1"#);
        let called = repo.tools.join("called");
        let path = called.to_str().unwrap();
        assert_eq!(repo.workflow(&[("CALLED", path)]), ALL);
        fs::remove_file(&called).unwrap();
        for (name, expected) in [("push", NATIVE), ("workflow_dispatch", ALL)] {
            assert_eq!(
                repo.workflow(&[
                    ("GITHUB_EVENT_NAME", name),
                    ("GITHUB_REF", "unexpected"),
                    ("CALLED", path)
                ]),
                expected
            );
            assert!(!called.exists());
        }
        assert_eq!(
            repo.workflow(&[
                ("GITHUB_EVENT_NAME", "push"),
                ("GITHUB_REF", "refs/heads/main"),
                ("GITHUB_REPOSITORY", "boburning/pinch64"),
                ("CALLED", path)
            ]),
            NATIVE
        );
        assert!(called.exists());
    }

    #[test]
    fn only_the_first_parent_diff_matters() {
        let repo = Repo::new();
        repo.write(SELECTOR, SOURCE);
        repo.commit();
        repo.git(&["checkout", "-qb", "docs"]);
        repo.write("README.md", "edited");
        repo.commit();
        repo.git(&["checkout", "-q", "main"]);
        repo.write("crates/core.rs", "unrelated base change");
        repo.commit();
        assert_eq!(repo.workflow(&[]), ALL);
        repo.git(&["merge", "-q", "--no-ff", "-m", "test", "docs"]);
        assert_eq!(repo.workflow(&[]), PROSE);
        repo.merge();
        assert_eq!(repo.workflow(&[]), ALL); // empty merge
        repo.git(&["mv", "crates/core.rs", "docs/new.md"]);
        repo.merge();
        assert_eq!(repo.workflow(&[]), NATIVE);
    }

    #[test]
    fn main_only_reuses_an_exact_single_prose_push_after_verified_parent() {
        let repo = Repo::new();
        let bin = repo.tools.join("select_checks");
        let called = repo.tools.join("called");
        let path = repo.tools.join("event.json");
        repo.write(SELECTOR, SOURCE);
        repo.commit();
        run(repo
            .command("rustc")
            .args(["--edition=2021", "-Dwarnings", SELECTOR, "-o"])
            .arg(&bin));
        let before = repo.git(&["rev-parse", "HEAD"]);
        repo.write("README.md", "edited");
        repo.commit();
        let head = repo.git(&["rev-parse", "HEAD"]);
        let event = json!({"ref":"refs/heads/main","before":before,"after":head,"forced":false});
        repo.tool(
            "cargo",
            "echo \"$*\" > \"$CALLED\"\necho \"$STATE\"\nexit \"$CODE\"",
        );
        let attempt = |event: &Value, overrides: &[(&str, &str)], consulted: bool| {
            fs::write(&path, event.to_string()).unwrap();
            let mut command = repo.command(&bin);
            command
                .env("GITHUB_EVENT_NAME", "push")
                .env("GITHUB_REPOSITORY", "boburning/pinch64")
                .env("GITHUB_REF", "refs/heads/main")
                .env("GITHUB_SHA", &head)
                .env("GITHUB_EVENT_PATH", &path)
                .env("CALLED", &called)
                .env("STATE", "success")
                .env("CODE", "0");
            for (key, value) in overrides {
                command.env(key, value);
            }
            let output = run(&mut command);
            assert_eq!(called.exists(), consulted, "{event} {overrides:?}");
            if consulted {
                assert_eq!(
                    fs::read_to_string(&called).unwrap(),
                    format!("xtask ci required-state {before}\n")
                );
                fs::remove_file(&called).unwrap();
            }
            output
        };
        assert_eq!(attempt(&event, &[], true), PROSE);
        for state in ["missing", "running", "failed", "unknown", "success\nfailed"] {
            assert_eq!(attempt(&event, &[("STATE", state)], true), NATIVE);
        }
        assert_eq!(attempt(&event, &[("CODE", "1")], true), NATIVE);
        for key in [
            "GITHUB_SHA",
            "GITHUB_REF",
            "GITHUB_REPOSITORY",
            "GITHUB_EVENT_PATH",
        ] {
            assert_eq!(attempt(&event, &[(key, "mismatch")], false), NATIVE);
        }
        for (key, replacement) in [
            ("forced", json!(true)),
            ("forced", json!(0)),
            ("ref", json!("other")),
            ("before", json!("earlier")),
            ("after", json!("later")),
        ] {
            let mut changed = event.clone();
            changed[key] = replacement;
            assert_eq!(attempt(&changed, &[], false), NATIVE);
        }
        for kind in [
            "schedule",
            "workflow_dispatch",
            "",
            "unknown",
            "pull_request",
        ] {
            assert_eq!(attempt(&event, &[("GITHUB_EVENT_NAME", kind)], false), ALL);
        }
        // A provisioning or compilation timeout must not consume the job.
        repo.tool(
            "timeout",
            r#"
test "$1" = "--kill-after=5s" || exit 2
test "$2" = "120s" || exit 2
test "$3" = cargo || exit 2
echo success
exit 124
"#,
        );
        assert_eq!(attempt(&event, &[], false), NATIVE);
        repo.write("crates/core.rs", "untested");
        repo.commit();
        repo.write("README.md", "new prose");
        repo.commit();
        let head = repo.git(&["rev-parse", "HEAD"]);
        let batch = json!({"ref":"refs/heads/main","before":before,"after":head,"forced":false});
        assert_eq!(attempt(&batch, &[("GITHUB_SHA", &head)], false), NATIVE);

        for (name, text) in [
            ("docs/compatibility.json", "added"),
            ("docs/compatibility.json", "changed"),
            ("Cargo.lock", "new"),
        ] {
            repo.write(name, text);
            repo.commit();
            let parent = repo.git(&["rev-parse", "HEAD^"]);
            let head = repo.git(&["rev-parse", "HEAD"]);
            let update =
                json!({"ref":"refs/heads/main","before":parent,"after":head,"forced":false});
            assert_eq!(attempt(&update, &[("GITHUB_SHA", &head)], false), NATIVE);
        }
        repo.tool("git", "exit 1");
        assert_eq!(attempt(&event, &[], false), NATIVE);
        assert_eq!(
            attempt(&event, &[("GITHUB_EVENT_NAME", "pull_request")], false),
            ALL
        );
    }

    #[test]
    fn required_rejects_missing_failed_cancelled_and_unselected_skips() {
        let mut results = json!({});
        let mut skippable = Vec::new();
        let mut current = "";
        for line in WORKFLOW.split_once("\njobs:\n").unwrap().1.lines() {
            if let Some(job) = line.strip_prefix("  ").and_then(|s| s.strip_suffix(':'))
                && !job.starts_with(' ')
            {
                current = job;
                if job != "required" {
                    results[job] = json!({"result":"success"});
                }
            }
            if line == "    if: needs.scope.outputs.native != 'false'" {
                skippable.push(current);
            }
        }
        for job in ["headless", "tests", "player", "frontends", "windows"] {
            assert!(skippable.contains(&job), "{job}");
        }
        let check = script("Require every check");
        let passes = |needs: &Value, native: &str| {
            Command::new("bash")
                .args(["-eo", "pipefail", "-c", &check])
                .env("NEEDS", needs.to_string())
                .env("NATIVE", native)
                .output()
                .unwrap()
                .status
                .success()
        };
        assert!(passes(&results, "true"));
        assert!(!passes(&json!({}), "true"));
        let mut reduced = results.clone();
        for job in &skippable {
            reduced[*job]["result"] = json!("skipped");
        }
        assert!(passes(&reduced, "false"));
        assert!(!passes(&reduced, ""));
        for job in results.as_object().unwrap().keys() {
            let mut missing = results.clone();
            missing.as_object_mut().unwrap().remove(job);
            assert!(!passes(&missing, "true"));
            for status in ["failure", "cancelled", "skipped", ""] {
                let mut changed = results.clone();
                changed[job]["result"] = json!(status);
                assert!(!passes(&changed, "true"), "{job} {status}");
                if status != "skipped" || !skippable.contains(&job.as_str()) {
                    let mut changed = reduced.clone();
                    changed[job]["result"] = json!(status);
                    assert!(!passes(&changed, "false"), "{job} {status}");
                }
            }
        }
    }
}
