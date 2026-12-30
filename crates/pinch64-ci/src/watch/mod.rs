// SPDX-License-Identifier: GPL-3.0-or-later

mod events;
mod progress;
mod state;
#[cfg(test)]
mod tests;
use crate::workflows;

use anyhow::{Context, Result, ensure};
use clap::{ArgGroup, Args};
use pinch64_ci::{GitHub, REPO, WEB, main_result, valid_sha};
use serde_json::{Value, json};
use signal_hook::{
    consts::{SIGINT, SIGTERM},
    flag,
};
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const JOB_REFRESH: Duration = Duration::from_secs(40);

trait Api {
    fn fetch(&mut self, path: &str, conditional: bool) -> Result<Option<Value>>;
    /// One attempt, for a read that must not hold up its caller.
    fn once(&mut self, path: &str) -> Result<Value> {
        self.read(path)
    }
    fn read(&mut self, path: &str) -> Result<Value> {
        self.fetch(path, false)?
            .context("Expected a fresh response")
    }
    fn reset(&mut self);
}

impl Api for GitHub {
    fn fetch(&mut self, path: &str, conditional: bool) -> Result<Option<Value>> {
        self.watch_read(path, conditional)
    }
    fn once(&mut self, path: &str) -> Result<Value> {
        self.get(path)
    }
    fn reset(&mut self) {
        self.clear_cache();
    }
}

fn check_pr(api: &mut impl Api, number: u64, sha: &str) -> Result<Value> {
    let pr = api.read(&format!("pulls/{number}"))?;
    ensure!(
        pr["number"] == number
            && pr["base"]["repo"]["full_name"] == REPO
            && pr["head"]["sha"] == sha
            && pr["base"]["ref"] == "main",
        "PR head or base changed. Reassess the candidate."
    );
    ensure!(
        pr["merged"] == false,
        "Check merge state ({}). Resume on main if merged.",
        pr["merge_commit_sha"]
    );
    ensure!(
        pr["state"] == "open" && pr["mergeable"] != false,
        "PR closed or conflicting. Inspect before continuing."
    );
    Ok(pr)
}

/// Report `main` once for the merge decision. An unfinished or unreadable
/// result never holds up the PR, so this read is not repeated on failure.
fn main_note(api: &mut impl Api) -> String {
    match main_result(|path| api.once(path)) {
        Ok(Some(main)) if main.passed => {
            format!(
                "Newest finished main CI passed on {} {}",
                main.sha, main.url
            )
        }
        Ok(Some(main)) => format!(
            "MAIN CI FAILED on {} {}\nCheck for an existing fix, or claim one and fix it forward before merging related work. Unrelated work can continue.",
            main.sha, main.url
        ),
        Ok(None) => "No recent main CI run has finished. This does not hold up the PR.".into(),
        Err(error) => {
            format!("Could not read main CI ({error:#}). This does not hold up the PR.")
        }
    }
}

fn squash_message(pr: &Value) -> Result<Value> {
    let title = pr["title"].as_str().context("Missing PR title")?;
    ensure!(
        !title.is_empty()
            && title.trim() == title
            && !title
                .chars()
                .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')),
        "Use a nonempty, single-line PR title without surrounding whitespace or controls"
    );
    let number = pr["number"]
        .as_u64()
        .filter(|n| *n > 0)
        .context("Invalid PR number")?;
    let sha = pr["head"]["sha"]
        .as_str()
        .filter(|s| valid_sha(s))
        .context("Invalid PR head")?;
    ensure!(
        pr["draft"] == false
            && pr
                .get("body")
                .is_some_and(|body| body.is_null() || body.is_string()),
        "Cannot capture a merge message from draft or invalid PR metadata"
    );
    Ok(
        json!({"sha":sha,"merge_method":"squash","commit_title":format!("{title} (#{number})"),
        "commit_message":pr["body"].as_str().unwrap_or("")}),
    )
}

/// Publish the whole request at once, without overwriting a file created
/// between argument validation and the final API observation.
fn export(path: &Path, pr: &Value) -> Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&mut file, &squash_message(pr)?)?;
    writeln!(file)?;
    file.persist_noclobber(path)?;
    Ok(())
}

fn cli() -> Option<PathBuf> {
    let paths = env::var_os("PATH")?;
    let names = if cfg!(windows) {
        &["gh.exe"][..]
    } else {
        &["gh", "gh.exe"][..]
    };
    names.iter().find_map(|name| {
        env::split_paths(&paths).map(|p| p.join(name)).find(|path| {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                path.metadata()
                    .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            }
            #[cfg(not(unix))]
            {
                path.is_file()
            }
        })
    })
}

#[derive(Args)]
#[command(group(ArgGroup::new("scope").args(["pr","main"]).required(true)))]
pub struct Wait {
    /// PR number, followed by its expected head.
    #[arg(long, value_parser=clap::value_parser!(u64).range(1..))]
    pr: Option<u64>,
    /// Cover one or more confirmed squashes.
    #[arg(long)]
    main: bool,
    #[arg(required = true, value_name = "SHA")]
    commits: Vec<String>,
    /// Use unauthenticated REST only.
    #[arg(long)]
    public: bool,
    /// Seconds. Defaults to longest selected PR job + 10 minutes, or 2700 on main.
    #[arg(long, value_parser=clap::value_parser!(u64).range(1..))]
    timeout: Option<u64>,
    /// Export final title and body as merge API JSON to a new file. Never merges.
    #[arg(long, conflicts_with = "main", value_name = "FILE")]
    merge_message: Option<PathBuf>,
}

impl Wait {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.pr.is_none() || self.commits.len() == 1,
            "Supply one PR number and one head SHA"
        );
        ensure!(
            self.commits.iter().all(|s| valid_sha(s)),
            "Supply full lowercase commit SHAs"
        );
        if let Some(path) = &self.merge_message {
            ensure!(
                path.to_str().is_some_and(|s| !s.is_empty())
                    && fs::symlink_metadata(path)
                        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound),
                "--merge-message needs a new file path"
            );
        }
        Ok(())
    }

    fn resume(&self) -> String {
        let mut argv: Vec<String> = ["cargo", "xtask", "ci", "wait"].map(String::from).into();
        if let Some(n) = self.pr {
            argv.extend(["--pr".into(), n.to_string()]);
        } else {
            argv.push("--main".into());
        }
        argv.extend_from_slice(&self.commits);
        if self.public {
            argv.push("--public".into());
        }
        if let Some(seconds) = self.timeout {
            argv.extend(["--timeout".into(), seconds.to_string()]);
        }
        if let Some(path) = &self.merge_message {
            argv.extend(["--merge-message".into(), path.display().to_string()]);
            return format!("argument vector (JSON) {}", json!(argv));
        }
        argv.join(" ")
    }

    fn wait(
        &self,
        api: &mut GitHub,
        cli: Option<&Path>,
        counts: &mut events::Counts,
        start: Instant,
    ) -> Result<String> {
        let interrupted = Arc::new(AtomicBool::new(false));
        for sig in [SIGINT, SIGTERM] {
            flag::register(sig, interrupted.clone())?;
        }
        api.interrupted = Some(interrupted.clone());
        if let Some(seconds) = self.timeout {
            api.deadline = Some(
                start
                    .checked_add(Duration::from_secs(seconds))
                    .context("Invalid timeout")?,
            );
        }
        let (mut watch, budget) =
            state::Watch::start(api, self.pr, &self.commits, Path::new(".github/workflows"))?;
        // Cloud sessions open PRs as drafts. Say so now and not after the whole
        // run. The export checks again, because a PR can return to draft.
        ensure!(
            self.merge_message.is_none() || !watch.draft,
            "The PR is a draft, and a draft cannot give a merge message. Mark it ready for review, or wait without --merge-message."
        );
        let end = match api.deadline {
            Some(end) => end,
            None => start
                .checked_add(budget)
                .context("Invalid workflow timeout")?,
        };
        api.deadline = Some(end);
        let mut wakeups = None;
        let mut refresh = false;
        while Instant::now() < end {
            let result = watch.inspect(api, start.elapsed(), refresh)?;
            ensure!(!interrupted.load(Ordering::Relaxed), "Interrupted");
            if Instant::now() >= end {
                break;
            }
            if let Some(mut success) = result {
                if let Some(path) = &self.merge_message {
                    export(path, &success.pr.context("Missing final PR")?)?;
                    success.message.push_str(&format!(
                        "\nReview squash message in {}. No merge performed.",
                        path.display()
                    ));
                }
                if self.pr.is_some() {
                    success.message.push('\n');
                    success.message.push_str(&main_note(api));
                    ensure!(!interrupted.load(Ordering::Relaxed), "Interrupted");
                }
                return Ok(success.message);
            }
            let source = cli.zip(self.pr);
            refresh = wakeups
                .get_or_insert_with(|| events::Wakeups::new(source, end, &interrupted, counts))
                .next(counts)?;
        }
        anyhow::bail!(
            "Timed out after {}s. Pending: {}",
            (end - start).as_secs(),
            watch.pending()
        )
    }

    pub fn run(self) -> ExitCode {
        if let Err(e) = self.validate() {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
        let cli = (!self.public).then(cli).flatten();
        let mut api = cli.clone().map_or_else(GitHub::public, GitHub::with_cli);
        let start = Instant::now();
        let mut counts = events::Counts::default();
        let result = self.wait(&mut api, cli.as_deref(), &mut counts, start);
        let status = match result {
            Ok(message) => {
                println!("{message}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                let target = self.pr.map_or_else(
                    || format!("{WEB}/actions/workflows/ci.yml"),
                    |n| format!("{WEB}/pull/{n}"),
                );
                eprintln!(
                    "Unverified. {error:#}\nInspect {target} for {}\nResume after reconciling: {}",
                    self.commits.join(" "),
                    self.resume()
                );
                if self.merge_message.is_some() {
                    eprintln!(
                        "No message export is confirmed. Inspect any existing destination and choose a new path. Pass JSON arguments using your shell's quoting rules."
                    );
                }
                ExitCode::FAILURE
            }
        };
        eprintln!(
            "{} API reads ({} unchanged), {} subscription requests, {} stream attachments, {} events, {:.1}s",
            api.reads,
            api.unchanged,
            counts.writes,
            counts.attachments,
            counts.events,
            start.elapsed().as_secs_f64()
        );
        status
    }
}
