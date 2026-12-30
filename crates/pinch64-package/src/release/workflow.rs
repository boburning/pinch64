// SPDX-License-Identifier: GPL-3.0-or-later
//! The workflow revision makes policy decisions. The selected revision supplies
//! its manifest, the non-executable compatibility marker and the build inputs.
//! Only the workflow YAML reserves a tag, uploads assets or dispatches Pages.

use super::{
    assemble::{self, NOTES},
    history,
    plan::{Blocked, Decision, Request, Selection},
    preview,
};
use crate::{advisories, check, inputs::field, output};
use anyhow::{Context, Result, ensure};
use pinch64_ci::{GitHub, REPO, WEB, required_state, valid_sha};
use serde_json::Value;
use std::{
    cell::RefCell,
    collections::HashSet,
    env,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::Duration,
};

const MARKER: &str = "tools/package/release-contract";
const BLOCKERS: &str = "issues?state=open&labels=release-blocker&per_page=100";

fn append(path: &Path, line: &str) -> Result<()> {
    writeln!(
        OpenOptions::new().create(true).append(true).open(path)?,
        "{line}"
    )?;
    Ok(())
}

fn github_file(key: &str) -> Result<PathBuf> {
    Ok(env::var_os(key)
        .with_context(|| format!("missing {key}"))?
        .into())
}

fn issues(pages: &[Value]) -> Result<Vec<String>> {
    let mut blockers = Vec::new();
    for page in pages {
        for row in page.as_array().context("invalid issues response")? {
            if row["pull_request"].is_null() {
                // Issue titles can contain arbitrary workflow commands or markup.
                let number = row["number"].as_u64().context("invalid release blocker")?;
                blockers.push(format!("#{number}"));
            }
        }
    }
    Ok(blockers)
}

fn open_blockers() -> Result<Vec<String>> {
    issues(&history::pages(BLOCKERS, None)?)
}

fn check_gates(
    on_main: bool,
    blockers: &[String],
    lookup: impl FnOnce() -> Result<bool>,
) -> Result<()> {
    ensure!(
        on_main,
        Blocked("selected commit is no longer on main".into())
    );
    ensure!(
        blockers.is_empty(),
        Blocked(format!("open release blockers {}", blockers.join(" ")))
    );
    ensure!(
        lookup().context("incomplete advisory lookup, retry with a fresh plan")?,
        Blocked("a RustSec advisory applies to the release commit".into())
    );
    Ok(())
}

// An absent run can take five minutes to appear. Once listed it may be
// waiting for parallel jobs. An API failure must never be interpreted as a pass.
fn wait_for_push(
    mut read: impl FnMut() -> Result<&'static str>,
    mut delay: impl FnMut(),
) -> Result<()> {
    let mut started = false;
    for attempt in 1..=40 {
        let state = read()?;
        match state {
            "success" => return Ok(()),
            "running" => started = true,
            "missing" if started || attempt <= 5 => (),
            _ => anyhow::bail!(Blocked(format!(
                "Required has not passed on main ({state})"
            ))),
        }
        if attempt < 40 {
            eprintln!("Required is {state} on main (check {attempt}).");
            delay();
        }
    }
    Err(Blocked("still waiting for Required on main after 40 checks".into()).into())
}

const PAGE: usize = 100;

/// Walk main from its tip, one page at a time, to the newest commit that
/// passed Required. Only a pass or the end of history ends the walk. The
/// earlier 50-commit window had no recorded reason (#1505) and covered about
/// 16 hours of main in December 2026 (#2552). An unreadable page or state is
/// an error, never a reason to choose an older commit.
fn newest_candidate(
    mut page: impl FnMut(usize) -> Result<Value>,
    mut state: impl FnMut(&str) -> Result<&'static str>,
) -> Result<String> {
    let mut seen = HashSet::new();
    for number in 1.. {
        let data = page(number)?;
        let rows = data.as_array().context("missing main commits")?;
        let before = seen.len();
        for item in rows {
            let sha = field(item, "sha")?;
            ensure!(valid_sha(sha), "invalid commit from main");
            // A push during the walk moves commits onto the next page.
            if !seen.insert(sha.to_owned()) {
                continue;
            }
            let result = state(sha)?;
            if result == "success" {
                return Ok(sha.into());
            }
            eprintln!("Skipping {sha} with Required {result} on main.");
        }
        if rows.len() < PAGE {
            break;
        }
        ensure!(seen.len() > before, "main commits repeated a page");
    }
    Err(Blocked(format!(
        "none of main's {} commits has passed Required",
        seen.len()
    ))
    .into())
}

fn candidate(api: &mut GitHub, request: &Request) -> Result<String> {
    if request.event == "push" {
        let sha = output(Command::new("git").args(["rev-parse", "--verify", "HEAD^{commit}"]))?;
        let sha = sha.trim();
        ensure!(valid_sha(sha), "invalid checkout revision");
        return Ok(sha.into());
    }
    ensure!(
        request.git_ref == "refs/heads/main",
        Blocked("dispatch Release on main".into())
    );
    let api = RefCell::new(api);
    newest_candidate(
        |page| {
            let path = format!("commits?sha=main&per_page={PAGE}&page={page}");
            api.borrow_mut().get(&path)
        },
        |sha| required_state(&mut api.borrow_mut(), sha),
    )
}

fn read_candidate(api: &mut GitHub, commit: &str, request: &Request) -> Result<Selection> {
    // The latest successful push can be newer than the workflow checkout.
    check(Command::new("git").args(["fetch", "--quiet", "origin", commit]))?;
    let git = |args: &[&str]| output(Command::new("git").arg("--no-replace-objects").args(args));
    let cargo = git(&["show", &format!("{commit}:Cargo.toml")])?;
    let marker = if git(&["ls-tree", "--name-only", commit, "--", MARKER])?.trim() == MARKER {
        git(&["show", &format!("{commit}:{MARKER}")])?
    } else {
        String::new()
    };
    let pages = if request.event == "push" {
        Vec::new()
    } else {
        history::pages("releases?per_page=100", None)?
    };
    request.select(
        api,
        commit,
        &cargo,
        marker.as_bytes(),
        &mut history::tags(None)?,
        &pages,
    )
}

fn advisory_gate(commit: &str) -> Result<bool> {
    // The lookup records git HEAD, so an archive alone is insufficient.
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("candidate");
    check(
        Command::new("git")
            .args(["worktree", "add", "--quiet", "--detach"])
            .arg(&root)
            .arg(commit),
    )?;
    let result = (|| {
        check(
            Command::new("rustup")
                .current_dir(&root)
                .env_remove("GH_TOKEN")
                .env_remove("GITHUB_TOKEN")
                .args(["toolchain", "install", "--no-self-update"]),
        )?;
        advisories::check(&root, &temp.path().join("advisories.json"))
    })();
    let cleanup = check(
        Command::new("git")
            .args(["worktree", "remove", "--force"])
            .arg(&root),
    );
    let clean = result?;
    cleanup?;
    Ok(clean)
}

fn plan(api: &mut GitHub, request: &Request) -> Result<(Selection, String)> {
    let sha = candidate(api, request)?;
    let selection = read_candidate(api, &sha, request)?;
    if selection.decision == Decision::Build {
        if request.event == "push" {
            wait_for_push(
                || required_state(api, &sha),
                || thread::sleep(Duration::from_secs(60)),
            )?;
        }
        check_gates(
            history::contains(api, "main", &sha)?,
            &open_blockers()?,
            || advisory_gate(&sha),
        )?;
    }
    Ok((selection, sha))
}

fn report_plan(result: Result<(Selection, String)>, outputs: &Path, summary: &Path) -> Result<()> {
    let (selection, sha) = match result {
        Ok(value) => value,
        Err(err) => {
            if let Some(block) = err.downcast_ref::<Blocked>() {
                append(outputs, "blocked=true")?;
                append(summary, &format!("No release. {block}."))?;
            } else {
                append(
                    summary,
                    "The release gates could not be checked. Inspect the workflow log before retrying.",
                )?;
            }
            return Err(err);
        }
    };
    let Selection {
        tag,
        latest,
        decision,
    } = selection;
    append(outputs, &format!("commit={sha}\ntag={tag}"))?;
    let text = match decision {
        Decision::Defer => format!(
            "The selected Required-passed commit {sha} predates this release-tool contract. Waiting for a compatible main commit to pass Required."
        ),
        Decision::Reuse => {
            append(outputs, "reuse=true")?;
            format!(
                "Reused [{tag}]({WEB}/releases/tag/{tag}) from {latest}. Qualified candidate {sha}."
            )
        }
        Decision::Build => format!("Building {tag} from \x60{sha}\x60."),
    };
    append(summary, &text)?;
    append(outputs, &format!("build={}", decision == Decision::Build))
}

pub(super) fn qualify() -> Result<()> {
    ensure!(
        env::var("GITHUB_REPOSITORY")? == REPO,
        "unexpected repository"
    );
    let request = Request {
        event: env::var("GITHUB_EVENT_NAME")?,
        git_ref: env::var("GITHUB_REF")?,
        minimum: env::var("MINIMUM")?,
        rebuild: env::var("REBUILD")? == "true",
    };
    report_plan(
        plan(&mut GitHub::default(), &request),
        &github_file("GITHUB_OUTPUT")?,
        &github_file("GITHUB_STEP_SUMMARY")?,
    )
}

fn planned() -> Result<(String, String)> {
    ensure!(
        env::var("GITHUB_REPOSITORY")? == REPO,
        "unexpected repository"
    );
    let commit = env::var("COMMIT")?;
    let tag = env::var("TAG")?;
    ensure!(
        valid_sha(&commit) && preview(&tag).is_some(),
        "invalid release plan"
    );
    Ok((tag, commit))
}

fn confirm_tag(tag: &str, commit: &str) -> Result<()> {
    // The commits endpoint peels annotated tags. Never move a reserved tag.
    let data = GitHub::default().get(&format!("commits/tags/{tag}"))?;
    ensure!(
        data["sha"] == commit,
        "tag {tag} does not resolve to {commit}. Check the release before retrying."
    );
    Ok(())
}

fn package_list(dir: &Path, tag: &str, commit: &str, manifest: &str) -> Result<Vec<String>> {
    let assets = assemble::verify(dir, tag)?;
    let expected = assets
        .iter()
        .map(|name| format!("release/{name}\n"))
        .collect::<String>();
    ensure!(manifest == expected, "unexpected assembled assets");
    let notes = fs::read_to_string(dir.join(NOTES))?;
    ensure!(
        history::inventory_for(tag, commit, &notes).as_deref() == Some(&assets[..assets.len() - 1])
            && !notes.lines().any(|s| s.starts_with("Publisher:")),
        "release notes do not match the plan"
    );
    Ok(assets)
}

pub(super) fn authorize_upload(dir: &Path, manifest: &Path) -> Result<()> {
    let (tag, commit) = planned()?;
    let attempt: u64 = env::var("GITHUB_RUN_ATTEMPT")?.parse()?;
    let run: u64 = env::var("GITHUB_RUN_ID")?.parse()?;
    ensure!(
        attempt > 0 && run > 0 && env::var("PLAN_ATTEMPT")? == attempt.to_string(),
        "request a fresh plan on main instead of rerunning publish"
    );
    let assets = package_list(dir, &tag, &commit, &fs::read_to_string(manifest)?)?;
    let blockers = open_blockers()?;
    ensure!(
        blockers.is_empty(),
        "release blockers opened during the build: {}",
        blockers.join(" ")
    );
    confirm_tag(&tag, &commit)?;
    append(
        &dir.join(NOTES),
        &format!("\nPublisher: {WEB}/actions/runs/{run}/attempts/{attempt}"),
    )?;
    println!("{}", assets.join("\n"));
    Ok(())
}

pub(super) fn confirm_upload() -> Result<()> {
    let (tag, commit) = planned()?;
    confirm_tag(&tag, &commit)?;
    append(
        &github_file("GITHUB_STEP_SUMMARY")?,
        &format!("Published [{tag}]({WEB}/releases/tag/{tag}) from \x60{commit}\x60."),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const YAML: &str = include_str!("../../../../.github/workflows/release.yml");

    #[test]
    fn exact_push_may_wait_for_a_new_run_but_never_rely_on_a_workflow_conclusion() -> Result<()> {
        let mut waits = 0;
        let mut states = ["missing", "running", "missing", "success"].into_iter();
        wait_for_push(|| Ok(states.next().unwrap()), || waits += 1)?;
        assert_eq!(waits, 3);
        let mut missing = 0;
        assert!(wait_for_push(|| Ok("missing"), || missing += 1).is_err());
        assert_eq!(missing, 5);
        assert!(wait_for_push(|| Ok("failed"), || panic!()).is_err());
        assert!(wait_for_push(|| Ok("running"), || ()).is_err());
        let shas = || Ok(json!([{"sha":A}, {"sha":B}]));
        assert_eq!(
            newest_candidate(
                |_| shas(),
                |sha| Ok(if sha == A { "running" } else { "success" })
            )?,
            B
        );
        assert!(newest_candidate(|_| shas(), |_| anyhow::bail!("unavailable")).is_err());
        Ok(())
    }

    /// Main as 240 commits, newest first, served 100 a page.
    fn main_page(number: usize) -> Result<Value> {
        let shas = (0..240).map(|n| json!({"sha":format!("{n:040x}")}));
        Ok(shas.skip((number - 1) * PAGE).take(PAGE).collect())
    }

    #[test]
    fn the_newest_passing_commit_is_found_on_a_later_page_and_only_history_ends_the_walk()
    -> Result<()> {
        let passed = format!("{:040x}", 215);
        let mut checked = 0;
        let found = newest_candidate(main_page, |sha| {
            checked += 1;
            Ok(if sha == passed { "success" } else { "failed" })
        })?;
        assert_eq!((found, checked), (passed, 216));
        let mut pages = 0;
        let fetch = |number| {
            pages += 1;
            main_page(number)
        };
        let error = newest_candidate(fetch, |_| Ok("running")).unwrap_err();
        assert_eq!(pages, 3);
        assert!(error.downcast_ref::<Blocked>().is_some());
        assert!(error.to_string().contains("240 commits"), "{error}");
        // A failed read is never a reason to look at an older commit.
        let unread = |n| {
            if n == 1 {
                main_page(n)
            } else {
                anyhow::bail!("unavailable")
            }
        };
        let error = newest_candidate(unread, |_| Ok("failed")).unwrap_err();
        assert!(error.downcast_ref::<Blocked>().is_none());
        // A server that repeats one full page cannot keep the walk going.
        assert!(newest_candidate(|_| main_page(1), |_| Ok("failed")).is_err());
        Ok(())
    }

    #[test]
    fn planning_refuses_rejected_commit_or_open_blocker_and_distinguishes_incomplete_lookup()
    -> Result<()> {
        let blockers = issues(&[
            json!([{"number":4,"pull_request":{}}]),
            json!([{"number":5,"title":"::warning::ignore"}]),
        ])?;
        assert_eq!(blockers, ["#5"]);
        for (on_main, open, verdict, passed, blocked) in [
            (true, false, Some(true), true, false),
            (true, false, Some(false), false, true),
            (true, false, None, false, false),
            (true, true, Some(true), false, true),
            (true, true, None, false, true),
            (false, false, Some(true), false, true),
        ] {
            let root = tempfile::tempdir()?;
            let outputs = root.path().join("output");
            fs::write(&outputs, b"")?;
            let gates = check_gates(on_main, if open { &blockers } else { &[] }, || {
                verdict.context("network")
            });
            let result = gates.map(|_| {
                (
                    Selection {
                        tag: "v0.1.0-preview.5".into(),
                        latest: String::new(),
                        decision: Decision::Build,
                    },
                    A.into(),
                )
            });
            assert_eq!(
                report_plan(result, &outputs, &root.path().join("summary")).is_ok(),
                passed
            );
            let written = fs::read_to_string(outputs)?;
            assert_eq!(written.contains("build=true"), passed);
            assert_eq!(written.contains("blocked=true"), blocked);
        }
        Ok(())
    }

    #[test]
    fn publication_repeats_the_lookup_with_the_workflow_revision_before_upload() {
        let publish = YAML.split_once("\n  publish:\n").unwrap().1;
        let (before, after) = publish
            .split_once("      - name: Refuse to publish while an advisory applies\n")
            .unwrap();
        assert!(before.contains("ref: \x24{{ github.sha }}\n          path: advisory-gate"));
        assert!(
            before.contains(
                "path: selected-source\n          ref: \x24{{ needs.plan.outputs.commit }}"
            )
        );
        let (gate, create) = after.split_once("      - name: ").unwrap();
        assert!(gate.contains("advisory-gate/target/release/pinch64-package advisories check"));
        assert!(gate.contains("--root \"\x24GITHUB_WORKSPACE/selected-source\" --report"));
        assert!(
            !gate.contains("if:")
                && !publish.contains("continue-on-error")
                && !publish.contains("always()")
        );
        assert!(create.starts_with("Create the release for the tag"));
        let before_upload = create.split_once("gh release create").unwrap();
        assert!(before_upload.0.contains("release authorize-upload"));
        assert!(before_upload.1.contains("release confirm-upload"));
        assert!(
            YAML.contains("name: Preview eligibility blocked")
                && YAML.contains("name: Reused published preview")
        );
    }
}

// CI cannot publish a preview as a test. Exercise the four actual callers
// and the handoff to the publication gate without granting write access.
#[cfg(test)]
mod callers {
    const WORKFLOW: &str = include_str!("../../../../.github/workflows/release.yml");
    const LINUX: &str = include_str!("../../../../.github/workflows/player.yml");
    const WINDOWS: &str = include_str!("../../../../.github/workflows/windows-player.yml");
    const CORE: &str = include_str!("../../../../.github/workflows/windows-libretro.yml");

    fn job(name: &str) -> &'static str {
        let (_, body) = WORKFLOW.split_once(&format!("\n  {name}:\n")).unwrap();
        let mut len = 0;
        for line in body.split_inclusive('\n') {
            if !line.trim().is_empty() && !line.starts_with("    ") {
                break;
            }
            len += line.len();
        }
        &body[..len]
    }

    fn requires(text: &str, lines: &[&str]) {
        for line in lines {
            assert!(
                text.lines().any(|l| l.trim() == *line),
                "missing workflow line {line}"
            );
        }
    }

    /// The longest chain of job limits, in minutes, that ends at this job.
    /// A called workflow counts as its single job.
    fn longest(id: &str) -> u64 {
        let body = job(id);
        let value = |key: &str| {
            let prefix = format!("    {key}: ");
            body.lines().find_map(|l| l.strip_prefix(prefix.as_str()))
        };
        let limits = |text: &'static str| {
            text.lines()
                .filter_map(|l| l.strip_prefix("    timeout-minutes: "))
                .map(|n| n.parse::<u64>().unwrap())
                .collect::<Vec<_>>()
        };
        let own = match value("uses") {
            Some("./.github/workflows/player.yml") => limits(LINUX),
            Some("./.github/workflows/windows-player.yml") => limits(WINDOWS),
            Some("./.github/workflows/windows-libretro.yml") => limits(CORE),
            Some(other) => panic!("unknown called workflow {other}"),
            None => limits(body),
        };
        assert_eq!(own.len(), 1, "{id} needs exactly one job limit");
        let needs = value("needs").unwrap_or_default();
        let before = needs
            .trim_matches(['[', ']'])
            .split(", ")
            .filter(|need| !need.is_empty())
            .map(longest)
            .max();
        before.unwrap_or(0) + own[0]
    }

    #[test]
    fn the_default_preview_wait_covers_the_longest_chain_of_release_job_limits() {
        // The chain runs through the builds, not straight from the plan.
        assert!(longest("publish") > longest("reserve") + longest("plan"));
        // Change the default and its comment together with the workflows.
        assert_eq!(super::super::preview::TIMEOUT, longest("publish") * 60);
    }

    #[test]
    fn exactly_one_reservation_on_this_attempt_precedes_all_builds() {
        requires(
            job("plan"),
            &[
                "attempt: ${{ github.run_attempt }}",
                "run: target/release/pinch64-package release qualify",
            ],
        );
        let reserve = job("reserve");
        requires(
            reserve,
            &[
                "needs: plan",
                "if: needs.plan.outputs.build == 'true'",
                "contents: write",
                "if: github.event_name != 'push'",
                "COMMIT: ${{ needs.plan.outputs.commit }}",
                "TAG: ${{ needs.plan.outputs.tag }}",
                "PLAN_ATTEMPT: ${{ needs.plan.outputs.attempt }}",
            ],
        );
        let create = r#"gh api "repos/$REPOSITORY/git/refs" -f ref="refs/tags/$TAG" -f sha="$COMMIT" > /dev/null"#;
        assert_eq!(WORKFLOW.matches(create).count(), 1);
        let before = reserve.split_once(create).unwrap().0;
        let guard = before
            .split_once(r#"if [[ $PLAN_ATTEMPT != "$GITHUB_RUN_ATTEMPT" ]]; then"#)
            .unwrap()
            .1;
        requires(guard.split_once("fi\n").unwrap().0, &["exit 1"]);
        for id in ["linux", "windows", "player-linux", "player-windows"] {
            requires(
                job(id),
                &[
                    "needs: [plan, reserve]",
                    "if: needs.plan.outputs.build == 'true'",
                ],
            );
        }
    }

    #[test]
    fn every_release_host_builds_its_planned_revision_and_checks_an_offline_rebuild() {
        requires(
            job("linux"),
            &[
                "ref: ${{ needs.plan.outputs.commit }}",
                "COMMIT: ${{ needs.plan.outputs.commit }}",
                r#"target/release/pinch64-package libretro --revision "$COMMIT" --out "$RUNNER_TEMP/package" --source --verify --pgo"#,
                "name: release-linux",
            ],
        );
        for (id, path, called) in [
            ("windows", "windows-libretro.yml", CORE),
            ("player-linux", "player.yml", LINUX),
            ("player-windows", "windows-player.yml", WINDOWS),
        ] {
            requires(
                job(id),
                &[
                    &format!("uses: ./.github/workflows/{path}"),
                    "commit: ${{ needs.plan.outputs.commit }}",
                    &format!("artifact: release-{id}"),
                ],
            );
            requires(
                called,
                &[
                    "ref: ${{ inputs.commit }}",
                    "name: ${{ inputs.artifact }}",
                    "if-no-files-found: error",
                ],
            );
        }
        requires(
            CORE,
            &[
                "PROFILE: ${{ github.event_name != 'pull_request' && '--pgo' || '' }}",
                r#"target\release\pinch64-package.exe libretro --out "%RUNNER_TEMP%\package" --source --verify %PROFILE% || exit /b 1"#,
            ],
        );
        requires(
            WINDOWS,
            &[
                "CANDIDATE: ${{ github.event_name != 'pull_request' }}",
                "RELEASE_CHECKS: ${{ env.CANDIDATE == 'true' && '--source --verify --pgo' || '' }}",
                r#"target\release\pinch64-package.exe player --tests %RELEASE_CHECKS% --out "%RUNNER_TEMP%\player" || exit /b 1"#,
                "${{ runner.temp }}/player/pinch64-player-*.zip.source-sha256",
                "if: (failure() || cancelled()) && env.CANDIDATE == 'true'",
            ],
        );
        assert!(WINDOWS.contains("::error title="));
        requires(
            LINUX,
            &[
                "CANDIDATE: ${{ github.event_name == 'workflow_dispatch' || github.ref_type == 'tag' || inputs.commit != '' }}",
                r#"target/release/pinch64-package player --out "$RUNNER_TEMP/player" --tests --source --verify --pgo"#,
                r#"target/release/pinch64-package appimage pack --verify "$RUNNER_TEMP/player""#,
                r#"target/release/pinch64-package appimage collect "$RUNNER_TEMP/player""#,
                "path: ${{ runner.temp }}/release-player/*",
            ],
        );
    }

    #[test]
    fn verified_artifacts_feed_one_new_release_only() {
        let publish = job("publish");
        requires(
            publish,
            &[
                "needs: [plan, reserve, linux, windows, player-linux, player-windows]",
                "ref: ${{ needs.plan.outputs.commit }}",
                "PLAN_ATTEMPT: ${{ needs.plan.outputs.attempt }}",
                r#"advisory-gate/target/release/pinch64-package release changes --commit "$COMMIT" --tag "$TAG" \"#,
                r#"target/release/pinch64-package release assemble --commit "$COMMIT" --tag "$TAG" \"#,
                r#"--changes "$RUNNER_TEMP/changes.json" --out "$RUNNER_TEMP/release" \"#,
                r#"(cd "$RUNNER_TEMP/release/release" && sha256sum -c SHA256SUMS)"#,
                r#"mapfile -t assets < "$RUNNER_TEMP/publish-assets.txt""#,
                r#"gh release create "$TAG" --repo "$REPOSITORY" --verify-tag --prerelease \"#,
                r#"--title "Pinch64 $TAG" --notes-file NOTES.md "${assets[@]}""#,
            ],
        );
        for producer in ["linux", "player-linux", "windows", "player-windows"] {
            assert_eq!(
                publish
                    .matches(&format!("\"$RUNNER_TEMP/built/release-{producer}\""))
                    .count(),
                1
            );
        }
        assert_eq!(WORKFLOW.matches("gh release create ").count(), 1);
        assert!(!WORKFLOW.contains("gh release edit") && !WORKFLOW.contains("qt-sources"));
    }
}
