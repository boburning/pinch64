// SPDX-License-Identifier: GPL-3.0-or-later

use super::{cartridge_bytes, private_outputs, read};
use anyhow::{Result, anyhow, ensure};
use pinch64_program::{
    CodeMap,
    native::{Run, Trial, check_live, check_receipt, check_replay},
    parse_json, process, write_new,
};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

#[derive(clap::Args)]
pub struct Options {
    /// Linux x86-64 pinch64-hybrid binary.
    #[arg(long)]
    binary: PathBuf,
    #[arg(long)]
    map: PathBuf,
    /// Image supplying the map's instruction bytes.
    #[arg(long)]
    image: PathBuf,
    /// New private directory.
    #[arg(long)]
    work: PathBuf,
    /// Bounded VI field requests.
    #[arg(long,value_parser=clap::value_parser!(u32).range(1..))]
    fields: u32,
    /// Keep the large bus stream after replay.
    #[arg(long)]
    keep_log: bool,
    rom: PathBuf,
}

fn object(path: &Path) -> Result<Value> {
    let value = parse_json(&read("trial evidence", path)?)?;
    ensure!(
        value.as_object().is_some_and(|o| !o.is_empty()),
        "expected a nonempty trial object"
    );
    Ok(value)
}

impl Options {
    fn invoke(&self, name: &str, command: &mut Command, timeout: Option<Duration>) -> Result<Run> {
        let output = self.work.join(format!("{name}.json"));
        command
            .stdout(File::create_new(&output)?)
            .stderr(File::create_new(self.work.join(format!("{name}.err")))?);
        let status = match timeout {
            Some(limit) => process::bounded(command, limit)?,
            None => command.status()?,
        };
        // A failed replay can stop before it supplies any counts. Its
        // diagnostics cannot prove compiled work or checkpoint equality.
        let data = if name == "replay" && !status.success() {
            json!({})
        } else {
            object(&output)?
        };
        Ok(Run {
            status: status.code().unwrap_or(-1),
            data,
        })
    }

    fn play(
        &self,
        name: &str,
        option: Option<(&str, &Path)>,
        timeout: Option<Duration>,
    ) -> Result<Run> {
        let mut command = process::command(&self.binary)?;
        command
            .args(["cartridge", "run", "--fields"])
            .arg(self.fields.to_string())
            .arg(std::path::absolute(&self.rom)?);
        if let Some((key, value)) = option {
            command.arg(key).arg(value);
        }
        let run = self.invoke(name, &mut command, timeout)?;
        check_live(&run.data, self.fields)?;
        Ok(run)
    }

    pub fn run(self) -> Result<(u8, Value)> {
        private_outputs();
        fs::create_dir(&self.work)
            .map_err(|_| anyhow!("cannot create the private work directory"))?;
        let plan = self.work.join("cpu.plan");
        let map = CodeMap::parse(&read("map", &self.map)?)?;
        let (text, stats) = map.plan(&cartridge_bytes(&self.image)?)?;
        write_new(&plan, text.as_bytes(), "plan")?;
        write_new(
            &self.work.join("plan.json"),
            &serde_json::to_vec_pretty(&stats)?,
            "plan summary",
        )?;
        write_new(&self.work.join("plan.err"), &[], "plan diagnostics")?;

        let recording = self.work.join("recording");
        let started = Instant::now();
        let logged = self.play("interpreted", Some(("--record", &recording)), None)?;
        let elapsed = started.elapsed();
        let receipt = recording.join("identity.json");
        let identity = object(&receipt)?;
        check_receipt(&identity)?;
        let compiled = self.play("compiled", Some(("--plan", &plan)), None)?;
        let log = recording.join("bus.log");
        let mut command = process::command(&self.binary)?;
        command
            .args(["cartridge", "bus-replay", "--identity"])
            .arg(&receipt)
            .arg("--plan")
            .arg(&plan)
            .arg(&log);
        let replay = self.invoke("replay", &mut command, None)?;
        if replay.status == 0 {
            check_replay(&replay.data, &identity)?;
        }
        if !self.keep_log {
            fs::remove_file(&log)?;
        }
        let trial = Trial {
            fields: self.fields,
            plan: stats,
            logged,
            compiled,
            identity,
            replay,
        };
        // Never let host timing prevent a verdict. The timeout is wall
        // time, while the reported ratio uses only thread CPU times.
        let limit = Duration::from_secs(10) + elapsed * 4;
        let control = self.play("control", None, Some(limit));
        let report =
            trial.report(control.as_ref().map_err(
                |err| match err.downcast_ref::<io::Error>() {
                    Some(error) if error.kind() == io::ErrorKind::TimedOut => "TimeoutExpired",
                    Some(_) => "OSError",
                    None => "ValueError",
                },
            ))?;
        Ok((u8::from(report["passed"] != true), report))
    }
}
