// SPDX-License-Identifier: GPL-3.0-or-later

//! Learn the code of one private cartridge: seed a map from an interpreted
//! start, play a session natively, rebuild from what fell back and play it
//! again. Optionally test that plan on another script. Every native report
//! must equal the interpreted run of its own session.

use super::{private_outputs, read};
use anyhow::{Result, anyhow, ensure};
use pinch64_artifacts::{cartridge, create_private_dir};
use pinch64_program::{
    BuildOptions, FALLBACK_LIMIT, Fallback, LIMIT, RetireRecord, Sweep, build, derive_image,
    digest, file_digest,
    native::{check_live, partition, share_from_request},
    parse_json, process, read_input, rebuild, write_new,
};
use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};

#[derive(clap::Args)]
pub struct Options {
    /// Ordinary pinch64 binary, built with drawing.
    #[arg(long)]
    interpreter: PathBuf,
    /// Linux x86-64 pinch64-hybrid binary of the same source.
    #[arg(long)]
    binary: PathBuf,
    /// Private directory for the results. Must be new unless --resume is given.
    #[arg(long)]
    work: PathBuf,
    /// Go on after an interruption with the same inputs and options.
    #[arg(long)]
    resume: bool,
    /// VI field requests in the session.
    #[arg(long, value_parser = clap::value_parser!(u32).range(2..))]
    fields: u32,
    /// Also count CPU paths from this input request (zero at power-on) to the end of each native run.
    #[arg(long, value_name = "N")]
    share_from_request: Option<u64>,
    /// Interpret this many requests for the first map. A third by default.
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
    seed_fields: Option<u32>,
    /// Play and rebuild this many times.
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=3))]
    rounds: u32,
    /// Controller script of the session.
    #[arg(long)]
    input: Option<PathBuf>,
    /// Check the final plan on a different controller script, without learning from it.
    #[arg(long, value_name = "FILE")]
    holdout_input: Option<PathBuf>,
    /// Save data at the start. The file is only read.
    #[arg(long)]
    save: Option<PathBuf>,
    #[arg(long)]
    expansion_pak: bool,
    /// Don't draw in the interpreted start.
    #[arg(long)]
    no_render: bool,
    rom: PathBuf,
}

/// One run of a child. Its report gets the final name only after success, so
/// a report under that name is complete, as are the step's other files.
struct Step {
    name: &'static str,
    round: u32,
    child: Option<Child>,
}

/// What a run needs for as long as it lasts: the directory's lock, and the
/// digests that its files must still have at its end.
struct Held {
    lock: File,
    inputs: Value,
}

struct Comparison {
    equal: bool,
    compiled_percent: f64,
    result: Value,
}

fn remove(path: &Path) -> Result<()> {
    if path.try_exists()? {
        fs::remove_file(path)?;
    }
    Ok(())
}

impl Options {
    fn path(&self, name: &str, round: u32) -> PathBuf {
        self.work.join(format!("{name}.{round}"))
    }

    fn start(
        &self,
        held: &Held,
        (name, round): (&'static str, u32),
        binary: &Path,
        fields: u32,
        input: Option<&Path>,
        extra: &[&OsStr],
    ) -> Result<Step> {
        let report = self.path(name, round);
        if report.try_exists()? {
            return Ok(Step {
                name,
                round,
                child: None,
            });
        }
        let mut command: Command = process::command(binary)?;
        command.args(["cartridge", "run", "--fields"]);
        command.arg(fields.to_string());
        for (key, value) in [("--input", input), ("--save", self.save.as_deref())] {
            if let Some(path) = value {
                command.arg(key).arg(path);
            }
        }
        if self.expansion_pak {
            command.arg("--expansion-pak");
        }
        let part = report.with_added_extension("part");
        let errors = File::create(report.with_added_extension("err"))?;
        let child = command
            .args(extra)
            .arg(&self.rom)
            // A run doesn't read its standard input. It keeps the lock while
            // a run outlives a killed command.
            .stdin(Stdio::from(held.lock.try_clone()?))
            .stdout(File::create(part)?)
            .stderr(errors)
            .spawn()
            .map_err(|_| anyhow!("could not start the {name} run"))?;
        Ok(Step {
            name,
            round,
            child: Some(child),
        })
    }

    fn finish(&self, held: &Held, step: Step) -> Result<Value> {
        let report = self.path(step.name, step.round);
        if let Some(mut child) = step.child {
            ensure!(
                child.wait()?.success(),
                "the {} run failed, its messages are in the work directory",
                step.name
            );
            // A run of other files must not get its final name.
            ensure!(
                self.inputs().is_ok_and(|inputs| inputs == held.inputs),
                "an input or a binary changed during the {} run",
                step.name
            );
            fs::rename(report.with_added_extension("part"), &report)?;
        }
        parse_json(&read("report", &report)?)
    }

    /// Later steps can be derived again from the files of the runs.
    fn replace(&self, name: &str, round: u32, data: &[u8]) -> Result<PathBuf> {
        let path = self.path(name, round);
        remove(&path)?;
        write_new(&path, data, name)?;
        Ok(path)
    }

    /// The files that the runs open.
    fn inputs(&self) -> Result<Value> {
        let file = |path: &Option<PathBuf>| path.as_deref().map(file_digest).transpose();
        let mut inputs = json!({
            "cartridge_sha256":file_digest(&self.rom)?,
            "input_sha256":file(&self.input)?,"save_sha256":file(&self.save)?,
            "interpreter_sha256":file_digest(&self.interpreter)?,
            "binary_sha256":file_digest(&self.binary)?,
        });
        if let Some(other) = file(&self.holdout_input)? {
            ensure!(
                inputs["input_sha256"] != other,
                "the holdout script is identical to the learning script"
            );
            inputs["holdout_input_sha256"] = json!(other);
        }
        Ok(inputs)
    }

    pub fn run(mut self) -> Result<(u8, Value)> {
        private_outputs();
        for path in [&mut self.interpreter, &mut self.binary, &mut self.rom]
            .into_iter()
            .chain(&mut self.input)
            .chain(&mut self.holdout_input)
            .chain(&mut self.save)
        {
            *path = path.canonicalize().map_err(|_| {
                anyhow!("a binary, the cartridge, the input or the save is missing")
            })?;
        }
        let seed_fields = self.seed_fields.unwrap_or(self.fields / 3).max(1);
        ensure!(
            seed_fields <= self.fields,
            "the first map needs no more requests than the session"
        );
        let cartridge = cartridge::read(&self.rom)?;
        let image = cartridge.bytes;
        // A memory file adds up to 4 MiB of earlier pages.
        let memory = (if self.expansion_pak { 8 } else { 4 } + 4) << 20;
        ensure!(
            image.len() + self.rounds as usize * memory <= LIMIT,
            "the cartridge and the memory of its rounds exceed 64 MiB"
        );
        let inputs = self.inputs()?;
        let mut recipe = json!({
            "format":"pinch64-learn","version":1,"inputs":inputs,
            "expansion_pak":self.expansion_pak,"render":!self.no_render,
            "fields":self.fields,"seed_fields":seed_fields,"rounds":self.rounds,
            "program_sha256":file_digest(&std::env::current_exe()?.canonicalize()?)?,
        });
        if let Some(from) = self.share_from_request {
            recipe["share_from_request"] = json!(from);
        }
        let recipe = serde_json::to_vec_pretty(&recipe)?;
        if !self.resume {
            create_private_dir(&self.work)
                .map_err(|_| anyhow!("could not create the work directory, it must be new"))?;
            write_new(&self.work.join("recipe.json"), &recipe, "recipe")?;
        }
        self.work = self
            .work
            .canonicalize()
            .map_err(|_| anyhow!("the work directory is missing"))?;
        let held = Held {
            lock: self.lock()?,
            inputs,
        };
        ensure!(
            read("recipe", &self.work.join("recipe.json"))? == recipe,
            "the work directory belongs to other inputs or options"
        );

        // Both interpreted runs are independent of the map.
        let mut control = self.start(
            &held,
            ("interpreted", 0),
            &self.binary,
            self.fields,
            self.input.as_deref(),
            &self.hybrid_options(),
        )?;
        let record = self.path("record", 0);
        if let Err(error) = self.seed(&held, &record, seed_fields) {
            if let Some(child) = &mut control.child {
                let _ = process::terminate(child, Duration::from_secs(10));
            }
            return Err(error);
        }
        let control = self.finish(&held, control)?;
        self.check_control(&control)?;
        let seed = || RetireRecord::parse(&read("record", &record)?);
        let options = BuildOptions {
            derived_image: false,
            sweep: Sweep::Off,
        };
        let (mut map, mut summary) = build(&[seed()?], &image, options)?;
        let mut whole = None;
        let mut runs = Vec::new();
        let mut round = 0;
        loop {
            let bytes = whole.as_ref().unwrap_or(&image);
            let map_file = self.replace("map", round, map.as_bytes())?;
            let (plan, _) = pinch64_program::CodeMap::parse(map.as_bytes())?.plan(bytes)?;
            let plan = self.replace("plan", round, plan.as_bytes())?;
            let image_file = whole
                .as_ref()
                .map(|bytes| self.replace("image", round, bytes))
                .transpose()?;
            let last = round == self.rounds;
            let run = self.play(&held, round, &plan, &map_file, image_file.as_deref(), last)?;
            let mut check = self.compare(&control, &run)?;
            check.result["map"] = json!({
                "sections":summary["sections"]["mapped"],"functions":summary["functions"]["mapped"]});
            runs.push(check.result);
            if !check.equal || last {
                let mut result = json!({"format":"pinch64-learn","version":1,
                    "fields":self.fields,"runs":runs,"compiled_percent":check.compiled_percent,
                    "map_sha256":digest(map.as_bytes()),
                    "image_sha256":digest(whole.as_ref().unwrap_or(&image))});
                let mut passed = check.equal;
                if passed && let Some(input) = &self.holdout_input {
                    // Don't keep the two full training reports for another session.
                    drop((control, run));
                    let mut other = self.holdout(&held, input, &plan, &cartridge.digest)?;
                    other.result["compiled_percent"] = json!(other.compiled_percent);
                    result["holdout"] = other.result;
                    passed = other.equal;
                }
                result["passed"] = json!(passed);
                return Ok((u8::from(!passed), result));
            }
            let mut dumps = Vec::new();
            for n in 0..=round {
                dumps.push(read("memory", &self.path("memory", n))?);
            }
            let files = (0..=round).map(|n| {
                Ok(Fallback {
                    words: read_input(&self.path("words", n), FALLBACK_LIMIT)?,
                    run: parse_json(&read("report", &self.path("native", n))?)?,
                    memory: Some(read("memory", &self.path("memory", n))?),
                })
            });
            (map, summary) = rebuild(vec![seed()?], &image, options, files, None)?;
            whole = Some(derive_image(&image, &dumps)?.0);
            round += 1;
        }
    }

    fn lock(&self) -> Result<File> {
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.work.join(".run.lock"))?;
        lock.try_lock()
            .map_err(|_| anyhow!("another run is using the work directory"))?;
        Ok(lock)
    }

    /// Remove what an interrupted step left behind.
    fn clear(&self, step: (&str, u32), files: &[&Path]) -> Result<()> {
        if !self.path(step.0, step.1).try_exists()? {
            for path in files {
                remove(path)?;
            }
        }
        Ok(())
    }

    fn seed(&self, held: &Held, record: &Path, fields: u32) -> Result<()> {
        self.clear(("seed", 0), &[record])?;
        let mut extra: Vec<&OsStr> = ["--format", "json", "--retire-record"]
            .map(OsStr::new)
            .into();
        extra.push(record.as_os_str());
        if !self.no_render {
            extra.push("--render".as_ref());
        }
        let step = self.start(
            held,
            ("seed", 0),
            &self.interpreter,
            fields,
            self.input.as_deref(),
            &extra,
        )?;
        self.finish(held, step).map(drop)
    }

    fn hybrid_options(&self) -> Vec<&OsStr> {
        let mut extra: Vec<&OsStr> = vec!["--discard-draws".as_ref()];
        if self.share_from_request.is_some() {
            extra.push("--share-by-request".as_ref());
        }
        extra
    }

    fn play(
        &self,
        held: &Held,
        round: u32,
        plan: &Path,
        map: &Path,
        image: Option<&Path>,
        last: bool,
    ) -> Result<Value> {
        let (words, memory) = (self.path("words", round), self.path("memory", round));
        self.clear(("native", round), &[&words, &memory])?;
        let mut options = vec![("--plan", plan)];
        if !last {
            options.extend([
                ("--fallback-map", map),
                ("--fallback-record", &words),
                ("--fallback-memory", &memory),
            ]);
            options.extend(image.map(|path| ("--derived-image", path)));
        }
        let mut extra = self.hybrid_options();
        for (key, value) in &options {
            extra.extend([OsStr::new(key), value.as_os_str()]);
        }
        let step = self.start(
            held,
            ("native", round),
            &self.binary,
            self.fields,
            self.input.as_deref(),
            &extra,
        )?;
        self.finish(held, step)
    }

    fn check_control(&self, control: &Value) -> Result<u64> {
        let stops = check_live(control, self.fields)?;
        if let Some(from) = self.share_from_request {
            share_from_request(control, stops, from)?;
        }
        Ok(stops.last().unwrap()["at"]["retired"].as_u64().unwrap())
    }

    fn compare(&self, control: &Value, run: &Value) -> Result<Comparison> {
        let stops = check_live(run, self.fields)?;
        let equal = run["report"] == control["report"];
        let mut result = json!({"report_equal":equal,"share":run["share"]});
        if let Some(from) = self.share_from_request {
            result["interval"] = share_from_request(run, stops, from)?;
            ensure!(
                run["share_by_request"][0]["request"] == control["share_by_request"][0]["request"],
                "different CPU request numbering"
            );
        }
        let retired = stops.last().unwrap()["at"]["retired"].as_u64().unwrap_or(0);
        ensure!(
            retired > 0 && partition(&run["share"], retired)?,
            "inconsistent CPU share"
        );
        let native = run["share"]["compiled"].as_u64().unwrap_or(0);
        let compiled_percent = 100.0 * native as f64 / retired as f64;
        Ok(Comparison {
            equal,
            compiled_percent,
            result,
        })
    }

    /// A separate session from power-on. Neither run records fallback.
    fn holdout(&self, held: &Held, input: &Path, plan: &Path, rom: &str) -> Result<Comparison> {
        let play = |name, options: &[&OsStr]| {
            let step = self.start(held, name, &self.binary, self.fields, Some(input), options)?;
            self.finish(held, step)
        };
        let mut options = self.hybrid_options();
        let control = play(("holdout-control", 0), &options)?;
        let retired = self.check_control(&control)?;
        // Two copies of the learning reports could agree on resume.
        // Establish which script the control actually used.
        let launch = json!({
            "input_sha256":held.inputs["holdout_input_sha256"],
            "save_sha256":held.inputs["save_sha256"], "expansion_pak":self.expansion_pak,
        });
        ensure!(
            control["report"]["rom_sha256"] == rom
                && control["report"]["launch"] == launch
                && control["report"]["draws_discarded"] == true
                && control["share"]["compiled"] == 0
                && partition(&control["share"], retired)?,
            "unexpected holdout control"
        );
        options.extend([OsStr::new("--plan"), plan.as_os_str()]);
        let run = play(("holdout-native", self.rounds), &options)?;
        self.compare(&control, &run)
    }
}
