// SPDX-License-Identifier: GPL-3.0-or-later

use super::{
    Catalog, Observation, Options, Outcome, Revision, encoded,
    evidence::{Attempt, Request},
    recipe::{Image, Route, card, window},
    sha1,
};
use crate::process::{self, check_running, fingerprint};
use anyhow::{Context, Result, anyhow, ensure};
use indexmap::IndexMap;
use pinch64_artifacts::{cartridge, digest, lower_hex, parse_json, read_input, write_new};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
};
use time::{Date, OffsetDateTime, macros::format_description};

struct Plan<'a> {
    options: &'a Options,
    date: String,
    catalog: &'a Catalog,
    bad: HashSet<&'a str>,
    scripts: [(Route, String); 2],
    checker: PathBuf,
    hashes: [String; 2],
}

struct Case {
    revision: Revision,
    reused: bool,
    sha1: String,
    matched: Option<Value>,
}

#[derive(Serialize)]
struct Fragment {
    version: u8,
    revisions: Vec<Revision>,
    survey_sha1: IndexMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    catalog_matches: Option<Vec<Value>>,
}

impl Options {
    pub(super) fn survey(mut self, catalog: &Catalog) -> Result<ExitCode> {
        ensure!(
            self.build.len() == 40
                && lower_hex(&self.build)
                && !self.host.trim().is_empty()
                && !self.renderer.trim().is_empty(),
            "supply the exact build commit, a host description and the renderer string"
        );
        ensure!(
            !env::vars_os().any(|(name, _)| name.as_encoded_bytes().starts_with(b"PINCH64_")),
            "unset PINCH64_ variables: records describe the default settings"
        );
        let format = format_description!("[year]-[month]-[day]");
        let date = match self.date.take() {
            Some(text) => {
                ensure!(
                    text.len() == 10
                        && Date::parse(&text, format).is_ok_and(|date| date.year() > 0),
                    "--date must be YYYY-MM-DD"
                );
                text
            }
            None => OffsetDateTime::now_utc().date().format(format)?,
        };
        ensure!(
            !self.out.try_exists()? && !self.out.is_symlink(),
            "--out must name a new file"
        );
        self.executable = self
            .executable
            .canonicalize()
            .context("could not locate the headless executable")?;
        let checker = env::current_exe()?;
        let hashes = [fingerprint(&checker)?, fingerprint(&self.executable)?];
        let scripts = [
            (Route::Start, Route::Start.script(self.fields)?),
            (Route::Varied, Route::Varied.script(self.fields)?),
        ];
        pinch64_artifacts::cache_directory(&self.cache)?;
        process::interruptible()?;
        let plan = Plan {
            options: &self,
            date,
            catalog,
            bad: catalog.bad_digests(),
            scripts,
            checker,
            hashes,
        };
        plan.collect()
    }
}

impl Plan<'_> {
    fn collect(&self) -> Result<ExitCode> {
        let opts = self.options;
        let mut cases = IndexMap::new();
        let mut skipped = 0;
        let mut stdout = io::stdout().lock();
        let total = opts.roms.len();
        let cursor = AtomicUsize::new(0);
        // Run cases concurrently but report, deduplicate and merge in
        // input order. This also fixes the tie break for equal titles.
        thread::scope(|scope| -> Result<()> {
            let (tx, rx) = mpsc::channel();
            for _ in 0..usize::from(opts.jobs).min(total) {
                let sender = tx.clone();
                let next = &cursor;
                scope.spawn(move || {
                    while check_running().is_ok() {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(path) = opts.roms.get(i) else { break };
                        if sender.send((i, self.case(path))).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(tx);
            let mut pending = BTreeMap::new();
            let mut next = 0;
            for (index, result) in rx {
                check_running()?;
                pending.insert(index, result);
                while let Some(case) = pending.remove(&next) {
                    next += 1;
                    match case {
                        Ok(case) => {
                            let outcome = case.revision.observations[0].outcome.label();
                            writeln!(
                                stdout,
                                "case {next}/{total} {outcome}{}",
                                if case.reused { " (reused)" } else { "" }
                            )?;
                            stdout.flush()?;
                            cases.entry(case.revision.sha256.clone()).or_insert(case);
                        }
                        Err(error) => {
                            skipped += 1;
                            eprintln!("case {next}/{total} not surveyed: {error}");
                        }
                    }
                }
            }
            check_running()?;
            ensure!(next == total, "not all survey cases returned");
            Ok(())
        })?;
        self.unchanged()?;
        let mut fragment = Fragment {
            version: 1,
            revisions: vec![],
            survey_sha1: IndexMap::new(),
            catalog_matches: opts.matches.then(Vec::new),
        };
        let mut counts = BTreeMap::new();
        for (id, case) in cases {
            *counts
                .entry(case.revision.observations[0].outcome.label())
                .or_insert(0usize) += 1;
            fragment.revisions.push(case.revision);
            fragment.survey_sha1.insert(id, case.sha1);
            if let (Some(matches), Some(row)) = (&mut fragment.catalog_matches, case.matched) {
                matches.push(row);
            }
        }
        fragment
            .revisions
            .sort_by_cached_key(|r| (r.title.to_lowercase(), r.region.clone(), r.revision.clone()));
        check_running()?;
        write_new(&opts.out, &encoded(&fragment)?, "private survey fragment")?;
        let summary = if counts.is_empty() {
            "no records".into()
        } else {
            counts
                .into_iter()
                .map(|(outcome, count)| format!("{count} {outcome}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        writeln!(stdout, "{summary} ; {skipped} not surveyed")?;
        Ok(if skipped == 0 {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        })
    }

    fn unchanged(&self) -> Result<()> {
        ensure!(
            self.hashes
                == [
                    fingerprint(&self.checker)?,
                    fingerprint(&self.options.executable)?
                ],
            "a shared input changed during the survey"
        );
        Ok(())
    }

    fn case(&self, rom: &Path) -> Result<Case> {
        let opts = self.options;
        // Always re-read the actual bytes, even on a cache hit. A newer
        // catalog can flag a bad dump or change the optional association.
        let cart = cartridge::read(rom).map_err(|error| {
            if error.is::<io::Error>() || !rom.is_file() {
                anyhow!("unreadable cartridge image")
            } else {
                error
            }
        })?;
        let sha1 = sha1(&cart.bytes);
        ensure!(
            !self.bad.contains(cart.digest.as_str()) && !self.bad.contains(sha1.as_str()),
            "known bad dump, use identify for diagnostics"
        );
        let matched = if opts.matches {
            self.catalog.association(&cart, &sha1)?
        } else {
            None
        };
        let image = Image::from_header(&cart);
        let raw = cart.raw;
        drop(cart.bytes);
        // A resumed observation retains its original date. Timeouts and
        // parallelism affect only attempts, never the surveyed setup.
        let key = digest(&serde_json::to_vec(&json!([
            self.hashes,
            opts.fields,
            opts.expansion_pak,
            opts.renderer,
            opts.build,
            opts.host,
            raw
        ]))?);
        let checkpoint = opts.cache.join(format!("{key}.json"));
        ensure!(
            !checkpoint.is_symlink(),
            "refusing a symlink as a checkpoint"
        );
        if checkpoint.try_exists()? {
            let revision = load_checkpoint(&checkpoint, &key, &image)
                .map_err(|_| anyhow!("damaged checkpoint {key}.json"))?;
            return Ok(Case {
                revision,
                reused: true,
                sha1,
                matched,
            });
        }

        let revision = self.measure(rom, &image)?;
        ensure!(
            cartridge::identity(rom)?.0 == raw,
            "the image changed during its run"
        );
        if revision.observations[0].outcome.settled() {
            check_running()?;
            self.unchanged()?;
            if let Err(error) = write_new(
                &checkpoint,
                &encoded(&json!({"recipe":key,"revision":revision}))?,
                "survey checkpoint",
            ) {
                // Concurrent byte-identical cases can finish together.
                // Only accept an already complete record of the same run.
                if checkpoint.is_symlink() || load_checkpoint(&checkpoint, &key, &image).is_err() {
                    return Err(error);
                }
            }
        }
        Ok(Case {
            revision,
            reused: false,
            sha1,
            matched,
        })
    }

    fn measure(&self, rom: &Path, image: &Image) -> Result<Revision> {
        let opts = self.options;
        let work = pinch64_artifacts::private_tempdir()?;
        let mut board = None;
        let mut attempts = vec![];
        for (route, script) in &self.scripts {
            let mut attempt = opts.attempt(rom, &image.sha256, work.path(), *route, script)?;
            if let Some(save) = attempt.board.take() {
                board = save;
            }
            let passed = attempt.outcome == Outcome::Passed;
            attempts.push((*route, attempt));
            if passed {
                break;
            }
        }
        let (
            route,
            Attempt {
                mut outcome,
                mut detail,
                ..
            },
        ) = attempts.pop().unwrap();
        for (earlier, first) in attempts {
            // Any passing route establishes Boots. A negative needs every route.
            if outcome == Outcome::Failed && !first.outcome.settled() {
                outcome = first.outcome;
            }
            detail.push_str(&format!(
                " Route {} first ended {}: {}",
                earlier.name(),
                first.outcome.label(),
                first.detail
            ));
        }
        let rdram_mib = if opts.expansion_pak { 8 } else { 4 };
        let observation = Observation {
            id: format!(
                "survey-{}-{}-{rdram_mib}mib",
                &image.sha256[..12],
                &opts.build[..7]
            ),
            origin: "project".into(),
            tested_at: self.date.clone(),
            build: opts.build.clone(),
            host: format!("{}; renderer {}", opts.host, opts.renderer),
            adapter: "headless rdp".into(),
            cpu: "reference".into(),
            rdram_mib,
            setup: format!(
                "Cold boot with an erased save. Route {}: {} Other ports empty.",
                route.name(),
                route.description()
            ),
            scenario: format!(
                concat!(
                    "Unattended survey of {} field requests. Pass: RDP draws in two ",
                    "of the last {} requests, or three pictures there without VI gamma ",
                    "dither, and non-zero audio in the second half."
                ),
                opts.fields,
                window(opts.fields)
            ),
            level: (outcome == Outcome::Passed).then(|| "Boots".into()),
            outcome,
            result: detail,
            limits: concat!(
                "Unattended and unpaced with generic input. Picture correctness, audio quality, ",
                "speed, controls, saving and gameplay remain unverified. A failure can be a ",
                "silent screen these routes cannot leave."
            )
            .into(),
            evidence: vec![],
        };
        Ok(Revision {
            title: image.title.clone(),
            revision: image.revision.clone(),
            region: image.region.clone(),
            image: "Privately held retail cartridge image".into(),
            sha256: image.sha256.clone(),
            save_board: board,
            observations: vec![observation],
        })
    }
}

fn load_checkpoint(path: &Path, key: &str, image: &Image) -> Result<Revision> {
    let mut cached = parse_json(&read_input(path, 1024 * 1024)?)?;
    ensure!(cached["recipe"] == key, "wrong survey recipe");
    let revision: Revision = serde_json::from_value(cached["revision"].take())?;
    ensure!(
        revision.sha256 == image.sha256
            && revision.title == image.title
            && revision.region == image.region
            && revision.revision == image.revision
            && matches!(revision.observations.as_slice(),[o] if o.outcome.settled()),
        "unsettled checkpoint"
    );
    Ok(revision)
}

impl Options {
    fn attempt(
        &self,
        rom: &Path,
        image: &str,
        work: &Path,
        route: Route,
        script: &str,
    ) -> Result<Attempt> {
        let source = work.join(format!("{}.script", route.name()));
        fs::write(&source, script)?;
        let mut command = Command::new(&self.executable);
        command
            .args([
                "cartridge",
                "run",
                "--render",
                "--format",
                "json",
                "--fields",
            ])
            .arg(self.fields.to_string())
            .args(["--rdp-draws", "--vi-memory", "4", "--input"])
            .arg(&source);
        if self.expansion_pak {
            command.arg("--expansion-pak");
        }
        let pak = matches!(route, Route::Varied);
        if pak {
            let path = work.join(format!("{}.pak", route.name()));
            fs::write(&path, card())?;
            command.arg("--controller-pak").arg(path);
        } else {
            // The baseline measures an empty slot even on a verified rumble image.
            command.arg("--no-pak");
        }
        let output = match process::capture(command.arg(rom), Some(self.timeout)) {
            Ok((output, _)) => output,
            Err(error) if error.kind() == io::ErrorKind::TimedOut => {
                return Ok(Attempt {
                    outcome: Outcome::Timeout,
                    detail: format!("No report within {} s.", self.timeout.as_secs_f64()),
                    board: None,
                });
            }
            Err(error) => return Err(error).context("could not run the headless survey"),
        };
        let requested = Request {
            image,
            renderer: &self.renderer,
            fields: self.fields,
            expansion: self.expansion_pak,
            script: &digest(script.as_bytes()),
            pak,
        };
        requested.inspect(
            &output.stdout,
            &output.stderr,
            output.status.code().unwrap_or(-1),
        )
    }
}
