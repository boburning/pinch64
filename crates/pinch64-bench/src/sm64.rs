// SPDX-License-Identifier: GPL-3.0-or-later

//! Two experiments on one pinned recording. Read-driven playback checks
//! consumed words and repeats. Projecting onto a neutral VI schedule can
//! establish only offered input and the subset of observed reads.

use crate::{
    json_report,
    poll::{self, Boot, Expected, LIMIT, NEUTRAL, Run, Trial, Word},
};
use anyhow::{Context, Result, anyhow, ensure};
use clap::Args;
use pinch64_artifacts::{digest, read_input, write_new};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::ExitCode,
    time::Duration,
};

const MOVIE: &str = "8459b00348dedf80d0dab4181f79eb0c8507dd1256da389390b919bf66046555";
const GAME: &str = "17ce077343c6133f8c9f2d6d6d9a4ab62c8cd2aa57c40aea1f490b4c8bb21d91";
const BOOT: Boot<'static> = Boot {
    game: GAME,
    save: Some(("eeprom", 512)),
    expansion: false,
};
// Zero-based sample positions, independent of VI or request counts.
const START: usize = 117;
const STICK: usize = 1611;
const CASTLE: Expected = Expected {
    request: 3514,
    scanout: 3584,
    positive: 1774,
    control: 1774,
};

#[derive(Args)]
pub(crate) struct Options {
    movie: PathBuf,
    /// Frozen neutral headless report.
    #[arg(long)]
    seed: Option<PathBuf>,
    /// New private script directory for a proposal.
    #[arg(long,conflicts_with_all=["replay","run"])]
    write: Option<PathBuf>,
    /// Scripted headless report.
    #[arg(long, conflicts_with = "run")]
    replay: Option<PathBuf>,
    /// Withheld-Start report.
    #[arg(long, requires = "replay")]
    control: Option<PathBuf>,
    /// Run the pinned opening, withheld Start and repeat offline.
    #[arg(long, action = clap::ArgAction::Set, num_args=3,value_names=["EXE","ROM","NEW_DIR"])]
    run: Vec<PathBuf>,
    /// Center the stick for the castle control and repeat both arms.
    #[arg(long, requires = "run")]
    castle: bool,
    /// Compare against a frozen run directory.
    #[arg(long, requires = "run")]
    baseline: Option<PathBuf>,
}

fn opening(path: &Path) -> Result<Vec<Word>> {
    // The complete pin binds the header and untested tail. The latter
    // must never become implied playback input.
    let data = read_input(path, 562_892)?;
    ensure!(
        data.len() == 562_892 && digest(&data) == MOVIE,
        "expected the pinned US 120-star movie"
    );
    Ok(data[1024..1024 + 4 * LIMIT].as_chunks::<4>().0.to_vec())
}

fn controls(samples: &[Word], castle: bool) -> Vec<Word> {
    let mut result = samples.to_vec();
    if castle {
        for word in &mut result[STICK..] {
            word[2..].fill(0);
        }
    } else {
        result[START] = NEUTRAL;
    }
    result
}

struct Projection {
    states: Vec<Word>,
    control: Vec<Word>,
    start: usize,
}

fn project(samples: &[Word], counts: &[u8]) -> Result<Projection> {
    let mut cursor = 0;
    let mut start = None;
    let mut states = vec![];
    let mut control = vec![];
    for (i, &count) in counts.iter().enumerate() {
        let count = usize::from(count);
        ensure!(
            cursor + count.max(1) <= samples.len(),
            "request {i}: opening exhausted"
        );
        let state = samples[cursor];
        ensure!(
            count < 2 || (count == 2 && samples[cursor + 1] == state),
            "request {i}: distinct samples {cursor} and {}",
            cursor + 1
        );
        states.push(state);
        control.push(if cursor == START { NEUTRAL } else { state });
        if cursor == START && count > 0 {
            start = Some(i);
        }
        cursor += count;
    }
    Ok(Projection {
        states,
        control,
        start: start.context("no sampled Start in this window")?,
    })
}

pub(crate) fn trial<'a>(
    samples: &'a [Word],
    control: &'a [Word],
    castle: bool,
    baseline: Option<&'a Path>,
) -> Trial<'a> {
    Trial {
        boot: BOOT,
        requests: if castle { 3840 } else { 1280 },
        samples,
        control: Some(control),
        baseline,
        expected: castle.then_some(CASTLE),
        markers: BTreeMap::from([(START, "start_request"), (STICK, "stick_request")]),
        minimum: 136,
        repeats: if castle { 2 } else { 1 },
        timeout: Duration::from_secs(if castle { 480 } else { 240 }),
    }
}

impl Options {
    pub fn run(self) -> Result<ExitCode> {
        ensure!(
            self.seed.is_some() == (self.write.is_some() || self.replay.is_some()),
            "pair --seed with --write or --replay, and --control with --replay"
        );
        let samples = opening(&self.movie)?;
        let mut result = json!({"movie_sha256":MOVIE,"prefix_sha256":digest(samples.as_flattened()),
            "sample_limit":LIMIT,"start_sample":START,"result":"source_only"});
        if !self.run.is_empty() {
            crate::process::interruptible()?;
            ensure!(
                digest(&read_input(&self.run[1], 8_388_608)?) == GAME,
                "expected the exact US image, big-endian DAT 0717"
            );
            let control = controls(&samples, self.castle);
            let experiment = trial(&samples, &control, self.castle, self.baseline.as_deref());
            result["requests"] = json!(experiment.requests);
            result["runs"] = experiment.run(&self.run)?;
            result["result"] = json!("inspect_scenes_privately");
            if self.castle {
                result["stick_sample"] = json!(STICK);
                result["first_changed_scanout"] = json!(CASTLE.scanout);
            }
        } else if let Some(seed) = &self.seed {
            let neutral = Run::load(seed, BOOT)?;
            self.projected(&samples, neutral, &mut result)?;
        }
        json_report(&result)?;
        Ok(ExitCode::SUCCESS)
    }

    fn projected(&self, samples: &[Word], neutral: Run, result: &mut Value) -> Result<()> {
        let counts = neutral.counts();
        neutral.check_inputs(&vec![NEUTRAL; counts.len()], &json!({"source":"default"}))?;
        let Projection {
            states,
            control,
            start,
        } = project(samples, &counts)?;
        let expansion = neutral.report["expansion_pak"] == true;
        let positive = poll::script(&states, GAME, expansion, false);
        let negative = poll::script(&control, GAME, expansion, false);
        result["requests"] = json!(counts.len());
        result["samples"] = json!(counts.iter().copied().map(usize::from).sum::<usize>());
        result["start_request"] = json!(start);
        result["counts_sha256"] = json!(digest(&counts));
        result["script_sha256"] = json!(digest(positive.as_bytes()));
        result["control_sha256"] = json!(digest(negative.as_bytes()));
        if let Some(write) = &self.write {
            let dest = poll::private_directory(write)?;
            write_new(
                &dest.join("opening.txt"),
                positive.as_bytes(),
                "opening script",
            )?;
            write_new(
                &dest.join("without-start.txt"),
                negative.as_bytes(),
                "control script",
            )?;
            result["result"] = json!("proposed");
            return Ok(());
        }

        let check = |path: &Path, expected: &[Word], content: &str| -> Result<Run> {
            let run = Run::load(path, BOOT)?;
            ensure!(
                run.report["expansion_pak"] == expansion,
                "changed memory size"
            );
            run.check_inputs(
                expected,
                &json!({"source":"script","script_sha256":digest(content.as_bytes())}),
            )?;
            Ok(run)
        };
        let path = self
            .replay
            .as_deref()
            .ok_or_else(|| anyhow!("missing replay"))?;
        let actual = check(path, &states, &positive)?;
        for (i, (&count, group)) in counts.iter().zip(&actual.replies).enumerate() {
            ensure!(
                usize::from(count) == group.len(),
                "request {i}: expected {count} polls, observed {}",
                group.len()
            );
        }
        result["result"] = json!("input_match_only");
        if let Some(path) = &self.control {
            let withheld = check(path, &control, &negative)?;
            // The game may legitimately poll differently after the press.
            for i in 0..=start {
                ensure!(
                    actual.replies[i]
                        .iter()
                        .map(|r| r.tick)
                        .eq(withheld.replies[i].iter().map(|r| r.tick)),
                    "request {i}: control polling diverged before or at Start"
                );
            }
            result["result"] = json!("input_and_control_match_only");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
