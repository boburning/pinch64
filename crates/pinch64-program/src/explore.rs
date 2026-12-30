// SPDX-License-Identifier: GPL-3.0-or-later

//! Search for additional observed code by replaying controller scripts
//! from snapshots. The searcher prepares evidence. Its receipts are local
//! recovery data, not independent verification of the guest's behavior.

mod draws;
mod driver;
mod image;
mod journal;
mod script;
mod state;

pub use script::presses;

use crate::{LIMIT, RetireRecord, digest, file_digest, read_input, record::Pair};
use anyhow::{Result, anyhow, ensure};
use draws::Draws;
use driver::{Runner, resolve};
use journal::{Attempt, Journal, Kept};
use script::Line;
use serde_json::{Value, json};
use state::State;
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

const FORMAT: &str = "pinch64-explore";
const GENERATOR: &str = "mt19937-v1";

/// One trusted headless build and its fixed launch choices. A bare
/// executable name uses the host PATH. Explicit paths select a file.
pub struct Explorer<'a> {
    pub binary: &'a Path,
    pub image: &'a Path,
    pub work: &'a Path,
    pub render: bool,
    pub expansion_pak: bool,
    /// Set from a cancellation handler. An interrupted run may resume
    /// with the same recipe, including the exact two executable files.
    pub interrupted: Option<&'a AtomicBool>,
}

pub struct Options<'a> {
    pub seed: u32,
    pub rounds: u32,
    pub tries: u32,
    pub fields: u32,
    pub start_fields: u32,
    pub keep: u64,
    pub last: u32,
    pub start_script: Option<&'a Path>,
    pub start_state: Option<&'a Path>,
    pub resume: bool,
}

impl Default for Options<'_> {
    fn default() -> Self {
        Self {
            seed: 0,
            rounds: 10,
            tries: 1,
            fields: 600,
            start_fields: 600,
            keep: 50,
            last: 0,
            start_script: None,
            start_state: None,
            resume: false,
        }
    }
}

impl Options<'_> {
    fn recipe(&self, launch: &[&str]) -> Result<Value> {
        ensure!(
            self.rounds <= 100_000
                && (1..=64).contains(&self.tries)
                && (2..=1_000_000).contains(&self.fields)
                && (2..=10_000_000).contains(&self.start_fields)
                && (1..=1 << 32).contains(&self.keep)
                && self.last <= 100_000,
            "invalid exploration options"
        );
        Ok(
            json!({"seed":self.seed,"rounds":self.rounds,"tries":self.tries,"fields":self.fields,
            "start_fields":self.start_fields,"keep":self.keep,"last":self.last,"launch":launch}),
        )
    }
}

struct Node {
    kept: Kept,
    end: u32,
    visits: u32,
    lines: Vec<Line>,
}

fn node_folder(work: &Path, id: usize) -> PathBuf {
    work.join("nodes").join(format!("{id:04}"))
}

/// Reuse the builder's retire-record checks before accepting observations.
/// A partial segment from a deep start cannot be treated as a valid trial.
fn read_record(folder: &Path, span: Option<(u32, u32)>) -> Result<(String, Vec<Pair>)> {
    let data = read_input(&folder.join("retire.json"), LIMIT)?;
    let record =
        RetireRecord::parse(&data).map_err(|_| anyhow!("a run wrote no readable retire record"))?;
    if let Some((start, end)) = span {
        ensure!(
            record.idle.is_some() && record.from_request == start && record.requests == end - start,
            "a deep-start retire record does not cover the requested post-start span"
        );
    }
    let pairs = record
        .instructions
        .into_iter()
        .map(|(pc, word, _)| (pc, word))
        .collect();
    Ok((digest(&data), pairs))
}

fn private(error: anyhow::Error) -> anyhow::Error {
    if error.is::<std::io::Error>() {
        anyhow!("a work directory file could not be read or written")
    } else {
        error
    }
}

impl Explorer<'_> {
    fn launch(&self) -> Vec<&'static str> {
        let mut flags = vec![];
        if self.render {
            flags.push("--render");
        }
        if self.expansion_pak {
            flags.push("--expansion-pak");
        }
        flags
    }

    /// Start a new work directory or fully validate and continue a prior
    /// run. Completed attempts never cause a second guest execution.
    pub fn run(&self, options: &Options<'_>) -> Result<Value> {
        self.explore(options).map_err(private)
    }

    fn explore(&self, options: &Options<'_>) -> Result<Value> {
        let search = options.recipe(&self.launch())?;
        let binary = resolve(self.binary)?;
        let image_hash = digest(&read_input(self.image, LIMIT).map_err(|e| anyhow!("image: {e}"))?);
        let state = options
            .start_state
            .map(|path| State::read(path, self.render))
            .transpose()?;
        let initial = options.start_state.map(fs::canonicalize).transpose()?;
        if let Some(path) = &initial
            && self.work.try_exists()?
        {
            ensure!(
                !path.starts_with(self.work.canonicalize()?),
                "the start state must stay outside the disposable exploration work directory"
            );
        }
        let first = state.as_ref().map_or(0, |state| state.request);
        let end = first
            .checked_add(options.start_fields)
            .ok_or_else(|| anyhow!("the start segment would exceed the headless request count"))?;
        let (lines, source_hash) = if let Some(path) = options.start_script {
            let data = read_input(path, LIMIT)
                .map_err(|_| anyhow!("start script: could not read it as text"))?;
            (script::read(&data, first, end)?, Some(digest(&data)))
        } else {
            (vec![], None)
        };
        let start_hash = digest(script::text(&lines).as_bytes());

        // Manifest v1 starts at boot, v2 at a trusted checkpoint. Keep
        // build identity local to the journal and out of the report.
        let mut report = json!({"format":FORMAT,"generator":GENERATOR,
            "version":if state.is_some(){2}else{1},"image_sha256":image_hash,
            "options":search,"start_script_sha256":start_hash});
        if let Some(state) = &state {
            report["start_state"] = state.identity();
        }
        let mut recipe = report.clone();
        recipe["journal_version"] = json!(2);
        recipe["start_source_sha256"] = json!(source_hash);
        recipe["binary_sha256"] = json!(file_digest(&binary)?);
        recipe["program_sha256"] = json!(file_digest(&std::env::current_exe()?.canonicalize()?)?);

        if options.resume {
            ensure!(
                !self.work.is_symlink() && self.work.is_dir(),
                "resume needs the existing work directory of a run"
            );
            // Only uncommitted staging directories can be cleaned. Never
            // remove an input provided from one of them, even an identical copy.
            let work = self.work.canonicalize()?;
            for input in [
                Some(self.image),
                Some(binary.as_path()),
                options.start_script,
            ]
            .into_iter()
            .flatten()
            {
                let path = input.canonicalize()?;
                if let Ok(relative) = path.strip_prefix(&work) {
                    ensure!(
                        !relative
                            .iter()
                            .next()
                            .is_some_and(|name| name.as_encoded_bytes().starts_with(b".pending-")),
                        "keep input files outside the pending exploration directories"
                    );
                }
            }
        } else {
            pinch64_artifacts::create_private_dir(self.work)
                .map_err(|_| anyhow!("could not create the work directory, it must be new"))?;
        }
        let runner = Runner::lock(self, binary)?;
        let trials = options.rounds * options.tries;
        let mut journal = Journal::open(
            self.work,
            &recipe,
            initial.as_deref(),
            self.render,
            options.keep,
            1 + trials as usize,
            options.resume,
        )?;
        let mut covered = HashSet::new();
        let initial = Attempt {
            number: 0,
            parent: None,
            style: "start",
            lines: &lines,
            start: first,
            end,
        };
        let kept = journal
            .attempt(&runner, initial, &mut covered, 0)?
            .expect("always keep the initial segment");
        let mut nodes = vec![Node {
            kept,
            end: end - 1,
            visits: 0,
            lines,
        }];
        let mut generator = Draws::new(options.seed);
        let mut number = 0;
        for _ in 0..options.rounds {
            let offset = if options.last == 0 {
                0
            } else {
                nodes.len().saturating_sub(options.last as usize)
            };
            let pool = nodes[offset..]
                .iter()
                .map(|node| (node.kept.gain, node.visits));
            for index in generator.parents(pool, options.tries) {
                let id = offset + index;
                let parent = &mut nodes[id];
                parent.visits += 1;
                number += 1;
                let start = parent.end;
                let end = start
                    .checked_add(options.fields)
                    .ok_or_else(|| anyhow!("a segment would exceed the headless request count"))?;
                // The parent snapshot stands just before its final field.
                // Replay that field with this trial's input, not the parent's.
                let mut lines: Vec<_> = parent
                    .lines
                    .iter()
                    .take_while(|line| line.field < start)
                    .copied()
                    .collect();
                let style = generator.segment(&mut lines, start, end);
                let probe = Attempt {
                    number,
                    parent: Some(id),
                    style,
                    lines: &lines,
                    start,
                    end,
                };
                if let Some(kept) = journal.attempt(&runner, probe, &mut covered, nodes.len())? {
                    nodes.push(Node {
                        kept,
                        end: end - 1,
                        visits: 0,
                        lines,
                    });
                }
            }
        }
        runner.check()?;
        let fields_run =
            u64::from(options.start_fields) + u64::from(trials) * u64::from(options.fields);
        report["trials"] = trials.into();
        report["fields_run"] = fields_run.into();
        report["pairs"] = covered.len().into();
        report["nodes"] = Value::Array(nodes.into_iter().map(|node| node.kept.summary).collect());
        journal.finish(&report)?;
        Ok(report)
    }

    /// Regenerate and select RDRAM dumps from a complete v1 or v2 manifest.
    /// Return a derived image and its layout without publishing either.
    pub fn image(&self, min_gain: u64, max_dumps: usize) -> Result<(Vec<u8>, Value)> {
        image::derive(self, min_gain, max_dumps).map_err(private)
    }
}
