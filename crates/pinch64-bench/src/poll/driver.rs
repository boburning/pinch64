// SPDX-License-Identifier: GPL-3.0-or-later

use super::{Boot, Run, Word, script};
use crate::process::{check_running, timed};
use anyhow::{Context, Result, anyhow, bail, ensure};
use pinch64_artifacts::{parse_json, read_input, write_new};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::File,
    io,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
pub(crate) struct Expected {
    pub request: usize,
    pub scanout: usize,
    pub positive: usize,
    pub control: usize,
}

pub(crate) struct Trial<'a> {
    pub boot: Boot<'a>,
    pub requests: usize,
    pub samples: &'a [Word],
    pub control: Option<&'a [Word]>,
    pub baseline: Option<&'a Path>,
    pub expected: Option<Expected>,
    pub markers: BTreeMap<usize, &'static str>,
    pub minimum: usize,
    pub repeats: usize,
    pub timeout: Duration,
}

pub(crate) fn private_directory(path: &Path) -> Result<PathBuf> {
    let base = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    let dest = base.join(
        path.file_name()
            .context("expected a new private directory")?,
    );
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()?;
    ensure!(
        !dest.starts_with(checkout)
            && !base
                .ancestors()
                .any(|p| p.join(".git").try_exists().unwrap_or(true)),
        "keep inputs and results outside the checkout"
    );
    pinch64_artifacts::create_private_dir(&dest)
        .context("expected a new private result directory")?;
    Ok(dest)
}

pub(super) struct Launch<'a> {
    pub paths: &'a [PathBuf],
    pub directory: &'a Path,
    pub name: &'static str,
    pub label: &'static str,
    pub timeout: Duration,
    pub requests: usize,
    pub expansion: bool,
}

fn execute(job: Launch<'_>) -> Result<Duration> {
    let Launch {
        paths,
        directory,
        name,
        label,
        timeout,
        requests,
        expansion,
    } = job;
    let path = directory.join(format!("{label}.json"));
    let mut command = Command::new(paths[0].canonicalize()?);
    command
        .args(["cartridge", "run", "--render", "--fields"])
        .arg(requests.to_string())
        .args(["--format", "json", "--poll-input"])
        .arg(directory.join(format!("{name}.poll")))
        .arg("--scanout")
        .arg(directory.join(format!("{label}.ppm")));
    if expansion {
        command.arg("--expansion-pak");
    }
    command
        .arg(paths[1].canonicalize()?)
        .stdout(File::create_new(&path)?)
        .stderr(File::create_new(directory.join(format!("{label}.log")))?);
    let (status, elapsed) = timed(&mut command, Some(timeout)).map_err(|error| {
        if error.kind() == io::ErrorKind::TimedOut {
            anyhow!("{label}: exceeded {} seconds", timeout.as_secs())
        } else {
            anyhow!("{label}: {error}")
        }
    })?;
    if !status.success() {
        if let Ok(raw) = read_input(&path, 16 * 1024 * 1024)
            && let Ok(report) = parse_json(&raw)
            && let Some(error) = report["input"]["error"].as_str().filter(|e| !e.is_empty())
        {
            bail!("{label}: {error}");
        }
        bail!("{label}: {status}, inspect {label}.log and JSON input.error");
    }
    Ok(elapsed)
}

fn seconds(duration: Duration) -> f64 {
    (duration.as_secs_f64() * 1000.).round_ties_even() / 1000.
}

impl Trial<'_> {
    pub(crate) fn run(self, paths: &[PathBuf]) -> Result<Value> {
        self.run_with(paths, execute)
    }

    pub(super) fn run_with(
        mut self,
        paths: &[PathBuf],
        mut execute: impl FnMut(Launch<'_>) -> Result<Duration>,
    ) -> Result<Value> {
        let mut arms = vec![("positive", self.samples)];
        let mut change = None;
        if let Some(control) = self.control {
            let first = control
                .iter()
                .zip(self.samples)
                .position(|(a, b)| a != b)
                .filter(|_| control.len() == self.samples.len())
                .context("need an isolated control of equal length")?;
            let marker = *self.markers.entry(first).or_insert("changed_request");
            change = Some((first, marker));
            arms.push(("control", control));
        }
        let directory = private_directory(&paths[2])?;
        for &(name, sequence) in &arms {
            let content = script(sequence, self.boot.game, self.boot.expansion, true);
            let path = format!("{name}.poll");
            if let Some(baseline) = self.baseline {
                ensure!(
                    read_input(&baseline.join(&path), 65536)? == content.as_bytes(),
                    "{name}: changed frozen inputs"
                );
            }
            write_new(&directory.join(&path), content.as_bytes(), "poll script")?;
        }

        let mut summary = json!({});
        let mut originals: Vec<Run> = vec![];
        let mut jobs = vec![("positive", 0)];
        if self.control.is_some() {
            jobs.push(("control", 1));
        }
        jobs.extend(
            [("repeat", 0), ("control-repeat", 1)]
                .into_iter()
                .take(self.repeats),
        );
        for (label, arm) in jobs {
            check_running()?;
            let (name, sequence) = arms[arm];
            let elapsed = execute(Launch {
                paths,
                directory: &directory,
                name,
                label,
                timeout: self.timeout,
                requests: self.requests,
                expansion: self.boot.expansion,
            })?;
            let verifying = Instant::now();
            let run = Run::load_complete(
                &directory.join(format!("{label}.json")),
                self.boot,
                self.requests,
            )?;
            if let Some(baseline) = self.baseline {
                let frozen = Run::load_complete(
                    &baseline.join(format!("{name}.json")),
                    self.boot,
                    self.requests,
                )?;
                frozen.compare(&run)?;
            }
            let mut result = run.delivered(sequence, self.boot, &self.markers)?;
            let reads = result["samples"].as_u64().unwrap() as usize;
            ensure!(
                reads >= self.minimum,
                "{label}: only {reads} reads, need at least {}",
                self.minimum
            );
            if let Some((changed, marker)) = change {
                let index = result[marker].as_u64().with_context(|| {
                    format!("{label}: {reads} reads, never reached changed sample {changed}")
                })? as usize;
                if let Some(expected) = self.expected {
                    ensure!(
                        index == expected.request,
                        "{label}: expected sample {changed} at request {}, observed {index}",
                        expected.request
                    );
                    let count = if arm == 0 {
                        expected.positive
                    } else {
                        expected.control
                    };
                    ensure!(
                        reads == count,
                        "{label}: expected {count} reads, observed {reads}"
                    );
                }
                if label == "control" {
                    originals[0].check_control(
                        &run,
                        summary["positive"][marker].as_u64().unwrap() as usize,
                        self.expected.map(|e| e.scanout),
                    )?;
                }
            }
            result["seconds"] = json!(seconds(elapsed));
            result["rgb_sha256"] = json!(run.final_image(&directory.join(format!("{label}.ppm")))?);
            if let Some(original) = originals.get(arm) {
                original.compare(&run)?;
            } else {
                originals.push(run);
            }
            result["verification_seconds"] = json!(seconds(verifying.elapsed()));
            summary[label] = result;
        }
        check_running()?;
        Ok(summary)
    }
}
