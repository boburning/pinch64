// SPDX-License-Identifier: GPL-3.0-or-later

//! Read the accepted checkout's narrow trigger and step format. Never run
//! a selector, workflow or other program taken from the proposed changes.

use anyhow::{Context, Result, ensure};
use glob::{MatchOptions, Pattern};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

type Names = BTreeSet<String>;
const DIRECTORY: &str = ".github/workflows";

pub fn changed_paths(count: u64, mut page: impl FnMut(u64) -> Result<Value>) -> Result<Names> {
    ensure!(
        (1..=3000).contains(&count),
        "Cannot establish scope from the PR files API"
    );
    let mut current = Names::new();
    let mut old = Names::new();
    for start in (0..count).step_by(100) {
        let data = page(start / 100 + 1)?;
        let rows = data.as_array().context("Invalid PR files")?;
        ensure!(
            rows.len() as u64 == (count - start).min(100),
            "Incomplete PR files"
        );
        for row in rows {
            let filename = |key: &str| -> Result<String> {
                Ok(row[key]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .context("Missing PR file name")?
                    .into())
            };
            ensure!(
                current.insert(filename("filename")?),
                "Duplicate PR filename"
            );
            match row["status"].as_str() {
                Some("renamed") => {
                    old.insert(filename("previous_filename")?);
                }
                Some("added" | "removed" | "modified" | "copied" | "changed") => (),
                _ => anyhow::bail!("Unrecognized PR change"),
            }
        }
    }
    current.extend(old);
    Ok(current)
}

fn matches(pattern: &str, paths: &Names) -> Result<bool> {
    let prefix = pattern.strip_suffix("/**");
    let literal = prefix.unwrap_or(pattern);
    ensure!(
        !literal.is_empty()
            && !literal.contains("**")
            && literal
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_./*-".contains(&c)),
        "Unsupported path filter {pattern:?}"
    );
    let pattern = Pattern::new(literal)?;
    let options = MatchOptions {
        case_sensitive: true,
        require_literal_separator: true,
        require_literal_leading_dot: false,
    };
    let depth = literal.split('/').count();
    Ok(paths.iter().any(|path| {
        let value = if prefix.is_some() {
            let Some((end, _)) = path.match_indices('/').nth(depth - 1) else {
                return false;
            };
            &path[..end]
        } else {
            path
        };
        pattern.matches_with(value, options)
    }))
}

fn applies(text: &str, paths: &Names) -> Result<bool> {
    let mut lines = text
        .lines()
        .filter(|s| !s.trim().is_empty() && !s.trim_start().starts_with('#'));
    lines
        .find(|s| *s == "on:")
        .context("Expected literal on:")?;
    let block: Vec<_> = lines.take_while(|line| line.starts_with(' ')).collect();
    let mut triggers = block
        .iter()
        .enumerate()
        .filter(|(_, line)| line.contains("pull_request"));
    let Some((index, &"  pull_request:")) = triggers.next() else {
        ensure!(
            !block.iter().any(|line| line.contains("pull_request")),
            "Inspect PR trigger"
        );
        return Ok(false);
    };
    ensure!(triggers.next().is_none(), "Ambiguous PR trigger");
    let mut filters = block[index + 1..]
        .iter()
        .copied()
        .take_while(|line| line.starts_with("    "));
    let Some(first) = filters.next() else {
        return Ok(true);
    };
    ensure!(first == "    paths:", "Unsupported PR filter {first:?}");
    let mut active = false;
    let mut any = false;
    for line in filters {
        let pattern = line
            .strip_prefix("      - \"")
            .and_then(|s| s.strip_suffix('"'))
            .context("Inspect literal PR paths")?;
        active |= matches(pattern, paths)?;
        any = true;
    }
    ensure!(any, "Empty paths list");
    Ok(active)
}

pub fn selected(paths: &Names, directory: &Path) -> Result<BTreeMap<String, u64>> {
    let mut expected = BTreeMap::new();
    for entry in fs::read_dir(directory)? {
        let file = entry?.path();
        if !matches!(
            file.extension().and_then(|s| s.to_str()),
            Some("yml" | "yaml")
        ) {
            continue;
        }
        let text = fs::read_to_string(&file)?;
        let name = file
            .file_name()
            .and_then(|s| s.to_str())
            .context("Non-UTF8 workflow name")?;
        if applies(&text, paths).with_context(|| format!("Inspect triggers in {name}"))? {
            let limits = text
                .lines()
                .filter_map(|line| line.strip_prefix("    timeout-minutes: "))
                .map(str::parse::<u64>)
                .collect::<Result<Vec<_>, _>>()?;
            let minutes = limits
                .into_iter()
                .max()
                .filter(|t| *t > 0)
                .with_context(|| format!("Inspect timeouts in {name}"))?;
            expected.insert(format!("{DIRECTORY}/{name}"), minutes);
        }
    }
    Ok(expected)
}

pub fn commands(path: &str, directory: &Path) -> Result<Names> {
    let name = path
        .strip_prefix(".github/workflows/")
        .context("Unexpected workflow directory")?;
    let stem = name
        .strip_suffix(".yml")
        .or_else(|| name.strip_suffix(".yaml"))
        .context("Unexpected workflow file")?;
    ensure!(
        !stem.is_empty()
            && stem
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)),
        "Unrecognized platform workflow {path:?}"
    );
    let text = fs::read_to_string(directory.join(name))?.replace("\r\n", "\n");
    commands_in(&text, true).with_context(|| format!("Inspect platform commands in {path}"))
}

pub fn commands_in(text: &str, platform: bool) -> Result<Names> {
    let mut required = Names::new();
    for step in text.split("\n      - name: ").skip(1) {
        let mut lines = step.lines();
        let label = lines.next().context("Empty step name")?;
        if !lines.clone().any(|s| s.starts_with("        run:")) {
            continue;
        }
        // The player workflow explicitly selects the development route on PRs.
        if let Some(line) = lines.find(|s| s.starts_with("        if:"))
            && !(platform && line == "        if: env.CANDIDATE != 'true'")
        {
            continue;
        }
        ensure!(
            !label.is_empty() && required.insert(label.to_owned()),
            "Ambiguous command name {label}"
        );
    }
    ensure!(!required.is_empty(), "No unconditional command found");
    Ok(required)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pinch64_ci::CI;
    use serde_json::json;

    #[test]
    fn reads_all_pages_and_both_rename_sides() -> Result<()> {
        let page: Vec<_> = (1..=100)
            .map(|i| json!({"filename":i.to_string(),"status":"added"}))
            .collect();
        let paths = changed_paths(101, |n| {
            Ok(if n == 1 {
                json!(page)
            } else {
                json!([{"filename":"after","previous_filename":"before","status":"renamed"}])
            })
        })?;
        assert_eq!(paths.len(), 102);
        assert!(paths.contains("before") && paths.contains("after"));
        for n in [0, 1, 99, 101, 3001] {
            assert!(changed_paths(n, |_| Ok(json!(page))).is_err());
        }
        for row in [
            json!({"filename":"x","status":"renamed"}),
            json!({"filename":"x","status":"unknown"}),
            json!({}),
        ] {
            assert!(changed_paths(1, |_| Ok(json!([row]))).is_err());
        }
        assert!(changed_paths(2, |_| Ok(json!([page[0], page[0]]))).is_err());
        Ok(())
    }

    #[test]
    fn path_matching_is_case_sensitive_and_rejects_unfamiliar_filters() -> Result<()> {
        let file = "on:\n  push:\n    paths:\n      - \"push\"\n  pull_request:\n    paths:\n      - \"a/*.py\"\n  # comment\n      - \"b/*/lib.rs\"\n# more\n      - \"third_party/**\"\n  workflow_dispatch:\n";
        for name in ["a/.one.py", "b/pkg/lib.rs", "third_party/x/y"] {
            assert!(applies(file, &Names::from([name.into()]))?);
        }
        let paths = Names::from([
            "push".into(),
            "a/dir/f.py".into(),
            "a/fXpy".into(),
            "b/other/Lib.rs".into(),
            "third_party".into(),
        ]);
        assert!(!applies(file, &paths)?);
        for invalid in ["paths-ignore:", "branches:"] {
            assert!(applies(&file.replace("paths:", invalid), &paths).is_err());
        }
        for invalid in ["!b/**", "b/**/src", "b/?.rs"] {
            assert!(applies(&file.replace("b/*/lib.rs", invalid), &paths).is_err());
        }
        Ok(())
    }

    #[test]
    fn windows_storage_selects_both_routes_and_expected_steps() -> Result<()> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows");
        const SESSION: &str = ".github/workflows/windows-session.yml";
        const SERVICE: &str = ".github/workflows/windows-service.yml";
        const PLAYER: &str = ".github/workflows/windows-player.yml";
        let patterns = |name: &str| -> Result<Vec<String>> {
            Ok(fs::read_to_string(dir.join(name))?
                .lines()
                .filter(|line| line.starts_with("      - \""))
                .map(String::from)
                .collect())
        };
        let session_paths = patterns("windows-session.yml")?;
        assert!(!session_paths.is_empty());
        assert_eq!(session_paths, patterns("windows-service.yml")?);
        let storage = "crates/pinch64-host/src/storage.rs";
        for path in [
            storage,
            "crates/pinch64-bench/src/player/interval.rs",
            "crates/pinch64-bench/src/windows/lease.rs",
            "crates/pinch64-bench/tests/player.rs",
            "crates/pinch64-desktop/src/cartridge.rs",
            "crates/pinch64-player/src/progress.rs",
            SESSION,
            SERVICE,
        ] {
            let jobs = selected(&Names::from([path.to_owned()]), &dir)?;
            for workflow in [SESSION, SERVICE] {
                assert_eq!(jobs.get(workflow), Some(&30), "{path} needs {workflow}");
            }
            assert!(!jobs.contains_key(PLAYER), "{path}");
        }
        let presentation = Names::from([
            "site/style.css".into(),
            "crates/pinch64-slint/ui/gamepad-panel.slint".into(),
        ]);
        assert!(!selected(&presentation, &dir)?.contains_key(SESSION));
        let paths = Names::from([storage.to_owned(), "crates/pinch64-slint/Cargo.toml".into()]);
        let expected = selected(&paths, &dir)?;
        assert!(expected.contains_key(PLAYER));
        assert_eq!(
            commands(PLAYER, &dir)?,
            Names::from(
                [
                    "Install the pinned Rust toolchain",
                    "Fetch locked crates",
                    "Test the controls and build the Windows player",
                    "Verify the archive and open and close Home outside the build tree",
                    "Verify that a wrong shortcut is explained in a window",
                ]
                .map(String::from)
            )
        );
        assert!(expected.contains_key(CI));
        for (file, step) in [
            (
                "windows-session",
                "Check cross-process benchmark leases and player measurements",
            ),
            (
                "windows-session",
                "Exercise SDL control, cartridge replay and save recovery",
            ),
            (
                "windows-service",
                "Check standalone controllers, saves and recovery without Slint",
            ),
        ] {
            let path = format!("{DIRECTORY}/{file}.yml");
            assert_eq!(expected[&path], 30);
            assert!(commands(&path, &dir)?.contains(step));
        }
        let all = selected(
            &Names::from(["crates/pinch64-package/src/verify/player.rs".into()]),
            &dir,
        )?;
        assert!(all.contains_key(CI));
        for platform in ["player", "windows-player", "windows-libretro"] {
            let file = format!("{DIRECTORY}/{platform}.yml");
            assert!(all.contains_key(&file));
            assert!(!commands(&file, &dir)?.is_empty());
        }
        assert!(commands(".github/workflows/../../untrusted.yml", &dir).is_err());
        Ok(())
    }
}
