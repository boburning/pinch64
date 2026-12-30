// SPDX-License-Identifier: GPL-3.0-or-later

//! Install an immutable, content-addressed copy of this executable.
//! Snapshots describe the exact files we own, including for removal of an
//! installation whose executable has disappeared.

use super::repo::{GIT_TIMEOUT, Repo, atomic, digest, git, git_status, save};
use anyhow::{Context, Result, bail, ensure};
use clap::Subcommand;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::{env, fs};

const TEMPLATE: &[u8] = include_bytes!("../../../tools/hooks/codex-hooks.template.json");

#[derive(Subcommand)]
pub enum Action {
    /// Enable one or both integrations, preserving those already selected.
    Install {
        #[arg(long)]
        codex: bool,
        #[arg(long)]
        git: bool,
    },
    /// Replace the installed version with this reviewed build.
    Update,
    /// Reactivate the last distinct installation.
    Rollback,
    /// Verify the installed version and its launchers.
    Status,
    /// Check status, Git and local tools.
    Doctor,
    /// Remove the launchers owned by this installation.
    Uninstall,
    /// Clear this clone's session records and cancellation markers.
    Purge,
}

#[derive(Default, Deserialize, Serialize)]
struct Installation {
    current: Version,
    previous: Version,
}

// Accept snapshots from the previous installer. Empty {} means uninstalled.
// We never import or run installer code from an old checkout.
#[derive(Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
struct Version {
    version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    python: Option<PathBuf>,
    codex: bool,
    git: bool,
    files: BTreeMap<PathBuf, String>,
}

fn executable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn binary() -> Result<Vec<u8>> {
    Ok(fs::read(env::current_exe()?)?)
}

fn mode(path: &Path) -> u32 {
    if path.ends_with(".codex/hooks.json") {
        0o600
    } else {
        0o700
    }
}

pub fn template(bytes: &[u8]) -> Result<BTreeMap<String, Option<String>>> {
    let events: BTreeMap<String, Option<String>> = serde_json::from_slice(bytes)?;
    ensure!(!events.is_empty(), "Empty Codex hook template");
    for matcher in events.values().flatten() {
        Regex::new(matcher)?;
    }
    Ok(events)
}

fn configuration(command: &str) -> Result<String> {
    let mut hooks = Map::new();
    for (event, matcher) in template(TEMPLATE)? {
        let timeout = if matches!(event.as_str(), "Interrupt" | "SessionEnd") {
            1
        } else {
            5
        };
        let mut group = json!({
            "hooks": [{"type":"command", "command": format!("{command} codex"), "timeout":timeout}]
        });
        if let Some(matcher) = matcher {
            group["matcher"] = Value::String(matcher);
        }
        hooks.insert(event, Value::Array(vec![group]));
    }
    Ok(serde_json::to_string_pretty(&json!({"hooks": hooks}))? + "\n")
}

impl Version {
    fn installed(&self) -> bool {
        !self.version.is_empty()
    }

    fn artifact(&self, repo: &Repo) -> Result<PathBuf> {
        ensure!(
            self.version.len() == 64 && self.version.bytes().all(|c| c.is_ascii_hexdigit()),
            "Invalid local hook version"
        );
        Ok(repo
            .home
            .join(&self.version)
            .with_extension(if self.python.is_some() { "pyz" } else { "bin" }))
    }

    fn verify_artifact(&self, repo: &Repo) -> Result<()> {
        let path = self.artifact(repo)?;
        ensure!(
            path.symlink_metadata()?.is_file() && digest(fs::read(&path)?) == self.version,
            "Installed hook version changed"
        );
        ensure!(
            self.python
                .as_deref()
                .map_or_else(|| executable(&path), executable),
            "Hook executable unavailable"
        );
        Ok(())
    }

    fn build(repo: &Repo, codex: bool, git: bool) -> Result<Self> {
        let data = binary()?;
        let mut new = Self {
            version: digest(&data),
            codex,
            git,
            ..Self::default()
        };
        let artifact = new.artifact(repo)?;
        if !artifact.try_exists()? {
            atomic(&artifact, &data, 0o700, true)?;
        }
        let path = artifact.to_str().context("Expected a UTF-8 state path")?;
        ensure!(!path.contains(['\n', '\r']), "Invalid state path");
        let command = shlex::try_join([path, "installed", &repo.key])?;
        if codex {
            new.files.insert(
                repo.main.join(".codex/hooks.json"),
                configuration(&command)?,
            );
            new.files.insert(
                repo.common.join("pinch64-hooks"),
                format!("#!/bin/sh\nexec {command} local \"$@\"\n"),
            );
        }
        if git {
            for action in ["pre-commit", "pre-push"] {
                let wrapper = format!(
                    "#!/bin/sh\n{command} {action} || echo 'Pinch64 hook unavailable' >&2\n"
                );
                new.files
                    .insert(repo.common.join("hooks").join(action), wrapper);
            }
        }
        Ok(new)
    }

    fn validate_paths(&self, repo: &Repo) -> Result<()> {
        if !self.installed() {
            ensure!(*self == Self::default(), "Incomplete installation");
            return Ok(());
        }
        self.artifact(repo)?;
        let mut expected = vec![];
        if self.git {
            expected.extend([
                repo.common.join("hooks/pre-commit"),
                repo.common.join("hooks/pre-push"),
            ]);
        }
        if self.codex {
            expected.extend([
                repo.main.join(".codex/hooks.json"),
                repo.common.join("pinch64-hooks"),
            ]);
        }
        ensure!(
            !expected.is_empty()
                && self.files.len() == expected.len()
                && expected.iter().all(|p| self.files.contains_key(p)),
            "Unrecognized installation. Use the previous reviewed manager to uninstall it first."
        );
        Ok(())
    }

    fn check(&self, repo: &Repo) -> Result<()> {
        self.validate_paths(repo)?;
        for (path, bytes) in &self.files {
            ensure!(
                !path.parent().unwrap().is_symlink()
                    && path.symlink_metadata().is_ok_and(|m| m.is_file())
                    && fs::read(path)? == bytes.as_bytes(),
                "Installed hook missing or changed. Preserve local edits and reconcile manually."
            );
        }
        Ok(())
    }

    fn verify_launchers(&self) -> Result<()> {
        for path in self.files.keys() {
            if mode(path) == 0o700 {
                ensure!(
                    executable(path),
                    "Installed hook or launcher is no longer executable"
                );
            }
        }
        Ok(())
    }

    fn status(&self, repo: &Repo) -> Result<()> {
        self.check(repo)?;
        if !self.installed() {
            println!("{}", json!({"installed": false}));
            return Ok(());
        }
        self.verify_artifact(repo)?;
        self.verify_launchers()?;
        if self.git {
            for hook in ["hooks/pre-commit", "hooks/pre-push"] {
                let path = git(
                    &repo.root,
                    &["rev-parse", "--path-format=absolute", "--git-path", hook],
                )?;
                ensure!(
                    Path::new(String::from_utf8(path)?.trim_end_matches('\n'))
                        == repo.common.join(hook),
                    "Git resolves a different hook directory. Check core.hooksPath."
                );
            }
        }
        println!(
            "{}",
            json!({"version":self.version, "git":self.git, "codex":self.codex})
        );
        if self.python.is_some() || digest(binary()?) != self.version {
            println!("Build differs from installed copy. Review before update.");
        }
        Ok(())
    }
}

fn activate(repo: &Repo, path: &Path, old: Version, new: Version) -> Result<()> {
    old.check(repo)?;
    new.validate_paths(repo)?;
    if new.installed() {
        new.verify_artifact(repo)?;
    }
    if new.git {
        let (status, _) = git_status(
            &repo.root,
            &["config", "--get", "core.hooksPath"],
            GIT_TIMEOUT,
        )?;
        ensure!(
            status.code() == Some(1),
            "Existing core.hooksPath. Resolve the conflict manually."
        );
    }
    if old.codex || new.codex {
        ensure!(
            git(&repo.main, &["ls-files", "--", ".codex/hooks.json"])?.is_empty(),
            "Refusing to replace a versioned configuration"
        );
    }
    if old == new {
        return old.verify_launchers();
    }
    for output in new.files.keys() {
        let parent = output.parent().unwrap();
        ensure!(
            !parent.is_symlink()
                && !output.is_symlink()
                && (old.files.contains_key(output) || !output.try_exists()?),
            "Existing hook configuration. No files overwritten."
        );
        fs::create_dir_all(parent)?;
    }

    let mut changed = Vec::new();
    let publish = (|| -> Result<()> {
        for (output, text) in &new.files {
            atomic(
                output,
                text.as_bytes(),
                mode(output),
                !old.files.contains_key(output),
            )?;
            changed.push(output);
        }
        for output in old.files.keys().filter(|p| !new.files.contains_key(*p)) {
            fs::remove_file(output)?;
            changed.push(output);
        }
        let previous = new.installed().then_some(&old);
        save(
            path,
            &json!({"current": new, "previous": previous.map_or(json!({}), |v| json!(v))}),
        )
    })();

    if let Err(error) = publish {
        for output in changed.into_iter().rev() {
            if let Some(text) = old.files.get(output) {
                atomic(output, text.as_bytes(), mode(output), false)?;
            } else {
                fs::remove_file(output)?;
            }
        }
        return Err(error);
    }
    println!("Local hooks updated.");
    if new.codex {
        println!("Check /hooks for pending trust after installation or changes.");
    }
    Ok(())
}

pub fn manage(repo: &Repo, action: Action) -> Result<()> {
    let _lock = repo.lock()?;
    let path = repo.home.join("installation.json");
    let installation: Installation = if path.is_symlink() || path.try_exists()? {
        ensure!(
            path.symlink_metadata()?.is_file(),
            "Invalid installation file"
        );
        serde_json::from_slice(&fs::read(&path)?)?
    } else {
        Installation::default()
    };
    let old = installation.current;
    let new = match action {
        Action::Purge => {
            let sessions = repo.home.join("sessions");
            if sessions.try_exists()? {
                ensure!(
                    sessions.symlink_metadata()?.is_dir(),
                    "Invalid sessions directory"
                );
                fs::remove_dir_all(sessions)?;
            }
            return Ok(());
        }
        Action::Doctor | Action::Status => {
            old.status(repo)?;
            if matches!(action, Action::Doctor) {
                print!("{}", String::from_utf8(git(&repo.root, &["--version"])?)?);
                for tool in ["codex", "rustfmt"] {
                    let path = env::split_paths(&env::var_os("PATH").unwrap_or_default())
                        .map(|dir| dir.join(tool))
                        .find(|p| executable(p));
                    println!(
                        "{tool} {}",
                        path.as_deref().unwrap_or(Path::new("missing")).display()
                    );
                }
            }
            return Ok(());
        }
        Action::Install { codex, git } => {
            ensure!(codex || git, "Select --codex and/or --git");
            Version::build(repo, codex || old.codex, git || old.git)?
        }
        _ if !old.installed() => bail!("No local installation"),
        Action::Update => Version::build(repo, old.codex, old.git)?,
        Action::Rollback => {
            ensure!(installation.previous.installed(), "No previous version");
            installation.previous
        }
        Action::Uninstall => Version::default(),
    };
    activate(repo, &path, old, new)
}

#[test]
fn interrupted_publication_restores_previous_launchers_and_discards_temporary_files() {
    let temp = tempfile::tempdir().unwrap();
    let main = temp.path().join("synthetic");
    let common = main.join(".git");
    let repo = Repo {
        root: main.clone(),
        main,
        common,
        home: temp.path().join("state"),
        key: "local".to_string(),
    };
    let hooks = repo.common.join("hooks");
    fs::create_dir_all(&hooks).unwrap();
    let mut old = Version {
        version: "a".repeat(64),
        git: true,
        ..Version::default()
    };
    for name in ["pre-commit", "pre-push"] {
        let path = hooks.join(name);
        atomic(&path, b"old", 0o700, true).unwrap();
        old.files.insert(path, "old".into());
    }
    // A directory cannot be atomically replaced by the installation file.
    let destination = repo.home.join("installation.json");
    fs::create_dir_all(&destination).unwrap();
    let error = activate(&repo, &destination, old, Version::default()).unwrap_err();
    assert!(error.downcast_ref::<std::io::Error>().is_some(), "{error}");
    for name in ["pre-commit", "pre-push"] {
        let path = hooks.join(name);
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert!(executable(&path));
    }
    assert_eq!(fs::read_dir(hooks).unwrap().count(), 2);
    assert_eq!(fs::read_dir(repo.home).unwrap().count(), 1);
}
