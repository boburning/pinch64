// SPDX-License-Identifier: GPL-3.0-or-later

//! Learn the code of one private cartridge: seed a map from an interpreted
//! start, play a session natively, rebuild from what fell back and play it
//! again. Every native report must equal the interpreted run of the session.

use super::{private_outputs, read};
use anyhow::{Result, anyhow, bail, ensure};
use pinch64_artifacts::{cartridge, create_private_dir};
use pinch64_program::{
    BuildOptions, FALLBACK_LIMIT, Fallback, RetireRecord, Sweep, build, derive_image, digest,
    file_digest, native::check_live, parse_json, process, read_input, rebuild, write_new,
};
use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Child, Command},
};

#[derive(clap::Args)]
pub struct Options {
    /// Ordinary pinch64 binary, built with drawing.
    #[arg(long)]
    interpreter: PathBuf,
    /// Linux x86-64 pinch64-hybrid binary of the same source.
    #[arg(long)]
    binary: PathBuf,
    /// Private directory for the results. New unless --resume is given.
    #[arg(long)]
    work: PathBuf,
    /// Go on after an interruption with the same inputs and options.
    #[arg(long)]
    resume: bool,
    /// VI field requests in the session.
    #[arg(long, value_parser = clap::value_parser!(u32).range(2..))]
    fields: u32,
    /// Interpret this many requests for the first map. A third by default.
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
    seed_fields: Option<u32>,
    /// Play and rebuild this many times.
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=3))]
    rounds: u32,
    /// Controller script of the session.
    #[arg(long)]
    input: Option<PathBuf>,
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
        name: &'static str,
        round: u32,
        binary: &Path,
        fields: u32,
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
        for (key, value) in [("--input", &self.input), ("--save", &self.save)] {
            if let Some(path) = value {
                command.arg(key).arg(path);
            }
        }
        if self.expansion_pak {
            command.arg("--expansion-pak");
        }
        // A child that outlived an interrupted command can still write to the
        // old file. Give this run a new one.
        let part = report.with_added_extension("part");
        remove(&part)?;
        let errors = File::create(report.with_added_extension("err"))?;
        let child = command
            .args(extra)
            .arg(&self.rom)
            .stdout(File::create_new(part)?)
            .stderr(errors)
            .spawn()
            .map_err(|_| anyhow!("could not start the {name} run"))?;
        Ok(Step {
            name,
            round,
            child: Some(child),
        })
    }

    fn finish(&self, step: Step) -> Result<Value> {
        let report = self.path(step.name, step.round);
        if let Some(mut child) = step.child {
            ensure!(
                child.wait()?.success(),
                "the {} run failed, its messages are in the work directory",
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

    fn recipe(&self, seed: u32) -> Result<Value> {
        let file = |path: &Option<PathBuf>| path.as_deref().map(file_digest).transpose();
        Ok(json!({
            "format":"pinch64-learn","version":1,"cartridge_sha256":file_digest(&self.rom)?,
            "input_sha256":file(&self.input)?,"save_sha256":file(&self.save)?,
            "expansion_pak":self.expansion_pak,"render":!self.no_render,
            "fields":self.fields,"seed_fields":seed,"rounds":self.rounds,
            "interpreter_sha256":file_digest(&self.interpreter)?,
            "binary_sha256":file_digest(&self.binary)?,
            "program_sha256":file_digest(&std::env::current_exe()?.canonicalize()?)?,
        }))
    }

    pub fn run(mut self) -> Result<(u8, Value)> {
        private_outputs();
        for path in [&mut self.interpreter, &mut self.binary, &mut self.rom]
            .into_iter()
            .chain(&mut self.input)
            .chain(&mut self.save)
        {
            *path = path
                .canonicalize()
                .map_err(|_| anyhow!("an input file is missing"))?;
        }
        let seed_fields = self.seed_fields.unwrap_or(self.fields / 3).max(1);
        ensure!(
            seed_fields <= self.fields,
            "the first map needs no more requests than the session"
        );
        let image = cartridge::read(&self.rom)?.bytes;
        let recipe = serde_json::to_vec_pretty(&self.recipe(seed_fields)?)?;
        if !self.resume {
            create_private_dir(&self.work)
                .map_err(|_| anyhow!("could not create the work directory, it must be new"))?;
            write_new(&self.work.join("recipe.json"), &recipe, "recipe")?;
        }
        self.work = self.work.canonicalize()?;
        let _lock = self.lock()?;
        ensure!(
            read("recipe", &self.work.join("recipe.json"))? == recipe,
            "the work directory belongs to other inputs or options"
        );

        // Both interpreted runs are independent of the map.
        let control = self.start(
            "interpreted",
            0,
            &self.binary,
            self.fields,
            &["--discard-draws".as_ref()],
        )?;
        let record = self.path("record", 0);
        let seed = self.seed(&record, seed_fields);
        let control = self.finish(control)?;
        seed?;
        check_live(&control, self.fields)?;
        let seed = || RetireRecord::parse(&read("record", &record)?);
        let options = BuildOptions {
            derived_image: false,
            sweep: Sweep::Off,
        };
        let (mut map, mut summary) = build(&[seed()?], &image, options)?;
        let mut whole = None;
        let mut runs = Vec::new();
        for round in 0..=self.rounds {
            let bytes = whole.as_ref().unwrap_or(&image);
            let map_file = self.replace("map", round, map.as_bytes())?;
            let (plan, _) = pinch64_program::CodeMap::parse(map.as_bytes())?.plan(bytes)?;
            let plan = self.replace("plan", round, plan.as_bytes())?;
            let image_file = whole
                .as_ref()
                .map(|bytes| self.replace("image", round, bytes))
                .transpose()?;
            let last = round == self.rounds;
            let run = self.play(round, &plan, &map_file, image_file.as_deref(), last)?;
            let equal = run["report"] == control["report"];
            runs.push(json!({"report_equal":equal,"share":run["share"],
                "map":{"sections":summary["sections"]["mapped"],"functions":summary["functions"]["mapped"]}}));
            if !equal || last {
                let share = &runs.last().unwrap()["share"];
                let count = |key: &str| share[key].as_u64().unwrap_or(0);
                let native = count("compiled");
                let all = native
                    + ["stepped_inside", "stepped_outside", "interpreted"]
                        .map(count)
                        .iter()
                        .sum::<u64>();
                let percent = 100.0 * native as f64 / all.max(1) as f64;
                let result = json!({"format":"pinch64-learn","version":1,"passed":equal,
                    "fields":self.fields,"runs":runs,"compiled_percent":percent,
                    "map_sha256":digest(map.as_bytes()),
                    "image_sha256":digest(whole.as_ref().unwrap_or(&image))});
                return Ok((u8::from(!equal), result));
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
        }
        bail!("no session was played")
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

    fn seed(&self, record: &Path, fields: u32) -> Result<()> {
        self.clear(("seed", 0), &[record])?;
        let mut extra: Vec<&OsStr> = ["--format", "json", "--retire-record"]
            .map(OsStr::new)
            .into();
        extra.push(record.as_os_str());
        if !self.no_render {
            extra.push("--render".as_ref());
        }
        let step = self.start("seed", 0, &self.interpreter, fields, &extra)?;
        self.finish(step).map(drop)
    }

    fn play(
        &self,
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
        let mut extra: Vec<&OsStr> = vec!["--discard-draws".as_ref()];
        for (key, value) in &options {
            extra.extend([OsStr::new(key), value.as_os_str()]);
        }
        let step = self.start("native", round, &self.binary, self.fields, &extra)?;
        let run = self.finish(step)?;
        check_live(&run, self.fields)?;
        Ok(run)
    }
}
