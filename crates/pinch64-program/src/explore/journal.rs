// SPDX-License-Identifier: GPL-3.0-or-later

//! One same-filesystem directory rename commits an attempt. Replay all
//! committed decisions and receipts before touching an incomplete attempt.
//! A progress watermark catches a missing tail and may lag one rename.

use super::{
    driver::{Output, Runner},
    node_folder, read_record, script,
    state::State,
};
use crate::{digest, file_digest, parse_json, read_input, record::Pair};
use anyhow::{Result, anyhow, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::Write as _,
    path::{Path, PathBuf},
};

const METADATA_LIMIT: usize = 64 * 1024;

fn metadata(path: &Path, what: &str) -> Result<Value> {
    let error = || anyhow!("the work directory has no readable {what}");
    ensure!(!path.is_symlink(), error());
    read_input(path, METADATA_LIMIT)
        .and_then(|bytes| parse_json(&bytes))
        .map_err(|_| error())
}

fn fingerprint(value: &Value) -> String {
    let mut sorted = value.clone();
    sorted.sort_all_objects();
    digest(&serde_json::to_vec(&sorted).unwrap())
}

fn pretty(value: &Value) -> Vec<u8> {
    let mut bytes = serde_json::to_vec_pretty(value).unwrap();
    bytes.push(b'\n');
    bytes
}

fn pending(work: &Path) -> std::io::Result<tempfile::TempDir> {
    tempfile::Builder::new()
        .prefix(".pending-")
        .tempdir_in(work)
}

/// Only progress is overwritten. The caller holds the directory lock.
fn publish(work: &Path, name: &str, value: &Value) -> Result<()> {
    let stage = pending(work)?;
    let mut file = tempfile::NamedTempFile::new_in(stage.path())?;
    file.write_all(&pretty(value))?;
    file.flush()?;
    let destination = work.join(name);
    if name == "progress.json" {
        file.persist(destination).map_err(|error| error.error)?;
    } else {
        file.persist_noclobber(destination)
            .map_err(|error| error.error)?;
    }
    Ok(())
}

fn progress(recipe: &str, count: usize, last: Option<&Value>) -> Value {
    json!({"recipe_sha256":recipe,"committed":count,"last_receipt_sha256":last.map(fingerprint)})
}

fn artifacts(folder: &Path, kept: bool, sealed: bool, allow_dumps: bool) -> Result<()> {
    let mut expected = HashSet::from(["input.script"]);
    if kept {
        expected.extend(["state", "retire.json"]);
    }
    if sealed {
        expected.insert("receipt.json");
    }
    let wrong = || anyhow!("an attempt has missing or unexpected files");
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name().into_string().map_err(|_| wrong())?;
        if kept && allow_dumps && matches!(name.as_str(), "memory-400000.bin" | "memory-800000.bin")
        {
            continue;
        }
        ensure!(expected.remove(name.as_str()), wrong());
        ensure!(
            entry.file_type()?.is_file()
                && (name == "input.script" || entry.metadata()?.len() != 0),
            "an attempt has missing or incomplete files"
        );
    }
    ensure!(expected.is_empty(), wrong());
    Ok(())
}

pub(super) struct Attempt<'a> {
    pub number: usize,
    pub parent: Option<usize>,
    pub style: &'static str,
    pub start: u32,
    /// Exclusive end. The saved state stands before end - 1.
    pub end: u32,
    pub lines: &'a [script::Line],
}

pub(super) struct Kept {
    pub summary: Value,
    pub gain: usize,
}

pub(super) struct Journal<'a> {
    work: &'a Path,
    recipe: String,
    initial: Option<&'a Path>,
    render: bool,
    keep: u64,
    committed: BTreeMap<usize, (PathBuf, Value)>,
    lagging: bool,
    prepared: bool,
    complete: bool,
}

impl<'a> Journal<'a> {
    pub fn open(
        work: &'a Path,
        recipe: &Value,
        initial: Option<&'a Path>,
        render: bool,
        keep: u64,
        total: usize,
        resume: bool,
    ) -> Result<Self> {
        let hash = fingerprint(recipe);
        let recipe_path = work.join("recipe.json");
        if resume {
            ensure!(
                recipe_path.is_file(),
                "the work directory has no recipe for resume"
            );
            ensure!(
                metadata(&recipe_path, "run recipe")? == *recipe,
                "the run recipe does not match, resume requires identical inputs and tools"
            );
        } else {
            // Publish the recipe last. If it exists, progress must too.
            publish(work, "progress.json", &progress(&hash, 0, None))?;
            publish(work, "recipe.json", recipe)?;
        }
        let mut committed = BTreeMap::new();
        let invalid = || anyhow!("the work directory has invalid committed attempts");
        let receipt_error = || anyhow!("a committed attempt receipt is invalid");
        for kind in ["nodes", "trials"] {
            let root = work.join(kind);
            ensure!(!root.is_symlink(), invalid());
            if !root.try_exists()? {
                continue;
            }
            ensure!(root.is_dir(), invalid());
            for entry in fs::read_dir(root)? {
                let entry = entry?;
                ensure!(entry.file_type()?.is_dir(), invalid());
                let folder = entry.path();
                let mut sealed =
                    metadata(&folder.join("receipt.json"), "committed attempt receipt")?;
                ensure!(
                    sealed.as_object().is_some_and(|v| v.len() == 2)
                        && sealed["receipt"].is_object(),
                    receipt_error()
                );
                let receipt = sealed["receipt"].take();
                ensure!(
                    sealed["sha256"] == fingerprint(&receipt) && receipt["recipe_sha256"] == hash,
                    receipt_error()
                );
                let n = receipt["attempt"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or_else(invalid)?;
                ensure!(
                    n < total && committed.insert(n, (folder, receipt)).is_none(),
                    invalid()
                );
            }
        }
        ensure!(
            committed.keys().copied().eq(0..committed.len()),
            "the work directory has a gap in committed attempts"
        );
        let watermark = metadata(&work.join("progress.json"), "attempt progress")?;
        let bad = || anyhow!("the work directory has inconsistent attempt progress");
        let n = watermark["committed"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(bad)?;
        ensure!(n <= committed.len() && committed.len() - n <= 1, bad());
        let last = n.checked_sub(1).map(|i| &committed[&i].1);
        ensure!(watermark == progress(&hash, n, last), bad());
        let manifest = work.join("manifest.json");
        let complete = manifest.is_symlink() || manifest.try_exists()?;
        ensure!(
            !complete || n == total,
            "the completed manifest has missing committed attempts"
        );
        Ok(Self {
            work,
            recipe: hash,
            initial,
            render,
            keep,
            lagging: n != committed.len(),
            committed,
            prepared: false,
            complete,
        })
    }

    fn prepare(&mut self) -> Result<()> {
        if self.prepared {
            return Ok(());
        }
        for entry in fs::read_dir(self.work)? {
            let entry = entry?;
            if entry
                .file_name()
                .as_encoded_bytes()
                .starts_with(b".pending-")
            {
                ensure!(
                    entry.file_type()?.is_dir(),
                    "the work directory has an invalid pending attempt"
                );
                fs::remove_dir_all(entry.path())?;
            }
        }
        if self.lagging {
            let count = self.committed.len();
            let last = &self.committed[&(count - 1)].1;
            publish(
                self.work,
                "progress.json",
                &progress(&self.recipe, count, Some(last)),
            )?;
        }
        self.prepared = true;
        Ok(())
    }

    fn destination(&self, number: usize, node: Option<usize>) -> PathBuf {
        match node {
            Some(id) => node_folder(self.work, id),
            None => self.work.join("trials").join(format!("{number:05}")),
        }
    }

    pub fn attempt(
        &mut self,
        runner: &Runner,
        probe: Attempt<'_>,
        covered: &mut HashSet<Pair>,
        next_id: usize,
    ) -> Result<Option<Kept>> {
        runner.check()?;
        let Attempt {
            number,
            parent,
            style,
            start,
            end,
            lines,
        } = probe;
        let input = script::text(lines);
        let input_hash = digest(input.as_bytes());
        let threshold = self.keep;
        let keep = |gain: usize| number == 0 || gain as u64 >= threshold;
        let previous = self.committed.get(&number);
        let stage;
        let (folder, prior_gain) = if let Some((folder, receipt)) = previous {
            let gain = receipt["new"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| anyhow!("a committed attempt receipt is invalid"))?;
            ensure!(
                *folder == self.destination(number, keep(gain).then_some(next_id)),
                "a committed attempt has an unexpected destination"
            );
            (folder.clone(), Some(gain))
        } else {
            self.prepare()?;
            stage = pending(self.work)?;
            let folder = stage.path().join("attempt");
            fs::create_dir(&folder)?;
            fs::write(folder.join("input.script"), &input)?;
            let from_parent = parent.map(|id| node_folder(self.work, id).join("state"));
            runner.invoke(
                end,
                &folder,
                from_parent.as_deref().or(self.initial),
                Output::Play { start },
            )?;
            (folder, None)
        };

        // Even a rejected fresh attempt must have produced a complete
        // state and retire record. A rejected receipt keeps neither.
        let has_state = prior_gain.is_none_or(keep);
        artifacts(&folder, has_state, prior_gain.is_some(), self.complete)?;
        ensure!(
            digest(&fs::read(folder.join("input.script"))?) == input_hash,
            "a run changed its input script"
        );
        let mut files = json!({"input.script":input_hash});
        let deep = self.initial.is_some();
        let gain = if has_state {
            let snapshot = folder.join("state");
            let state_hash = if deep {
                State::snapshot(&snapshot, self.render, end - 1)?
            } else {
                file_digest(&snapshot)?
            };
            let (record_hash, found) = read_record(&folder, deep.then_some((start, end)))?;
            let gain = found.iter().filter(|pair| !covered.contains(*pair)).count();
            ensure!(
                prior_gain.is_none_or(|n| gain == n),
                "a committed attempt has inconsistent coverage"
            );
            if keep(gain) {
                files["state"] = json!(state_hash);
                files["retire.json"] = json!(record_hash);
                covered.extend(found);
            } else {
                fs::remove_file(snapshot)?;
                fs::remove_file(folder.join("retire.json"))?;
            }
            gain
        } else {
            prior_gain.unwrap()
        };

        let node = keep(gain).then_some(next_id);
        let receipt = json!({"recipe_sha256":self.recipe,"attempt":number,"parent":parent,"style":style,
            "start":start,"end":end-1,"new":gain,"node":node,"files":files});
        if let Some((_, original)) = self.committed.get(&number) {
            ensure!(
                receipt == *original,
                "a committed attempt does not match its receipt and seeded input"
            );
        } else {
            let sealed = json!({"receipt":receipt,"sha256":fingerprint(&receipt)});
            crate::write_new(
                &folder.join("receipt.json"),
                &pretty(&sealed),
                "attempt receipt",
            )?;
            artifacts(&folder, node.is_some(), true, false)?;
            let destination = self.destination(number, node);
            fs::create_dir_all(destination.parent().unwrap())?;
            ensure!(
                !destination.is_symlink() && !destination.try_exists()?,
                "a committed attempt already occupies the destination"
            );
            runner.check()?;
            fs::rename(folder, destination)?;
            publish(
                self.work,
                "progress.json",
                &progress(&self.recipe, number + 1, Some(&receipt)),
            )?;
        }
        Ok(node.map(|id|{
            let mut summary=json!({"id":id,"parent":parent,"style":style,"start":start,"end":end-1,
                "new":gain,"script_sha256":input_hash,"record_sha256":files["retire.json"]});
            if deep {summary["state_sha256"]=files["state"].clone();}
            Kept{summary,gain}
        }))
    }

    pub fn finish(mut self, manifest: &Value) -> Result<()> {
        self.prepare()?;
        if self.complete {
            let path = self.work.join("manifest.json");
            ensure!(
                !path.is_symlink() && path.is_file() && fs::read(path)? == pretty(manifest),
                "the completed manifest does not match its committed attempts"
            );
            Ok(())
        } else {
            publish(self.work, "manifest.json", manifest)
        }
    }
}
