// SPDX-License-Identifier: GPL-3.0-or-later

//! Replay two cold boots. Only the first ordinary save crosses the boundary.
//! Both final saves and the resumed controller input have independent oracles.

use crate::{
    json_report,
    process::{capture, fingerprint, seconds},
    report,
};
use anyhow::{Context, Result, anyhow, ensure};
use clap::Args;
use pinch64_artifacts::{digest, lower_hex, read_input};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf, absolute},
    process::{Command, ExitCode},
    time::Duration,
};

#[derive(Args)]
pub(crate) struct Options {
    build: PathBuf,
    rom: PathBuf,
    #[arg(long, action=clap::ArgAction::Set, required=true, num_args=3, value_names=["INPUT","REQUESTS","SAVE_SHA256"])]
    earn: Vec<OsString>,
    #[arg(long, action=clap::ArgAction::Set, required=true, num_args=3, value_names=["INPUT","REQUESTS","SAVE_SHA256"])]
    resume: Vec<OsString>,
    /// One-based resume request and its expected non-neutral Joybus reply.
    #[arg(long, action=clap::ArgAction::Set, required=true, num_args=2, value_names=["REQUEST","P1_HEX"])]
    poll: Vec<String>,
    /// Expected final rendered frame, required for unchanged progress.
    #[arg(long)]
    resume_rgb: Option<String>,
    #[arg(long)]
    render: bool,
    #[arg(long)]
    expansion_pak: bool,
    /// Wall-clock limit per process.
    #[arg(long, value_parser=seconds, value_name="SECONDS")]
    timeout: Duration,
}

fn sha(value: &str) -> bool {
    value.len() == 64 && lower_hex(value)
}

struct Phase<'a> {
    script: &'a Path,
    count: u32,
    expected: &'a str,
}

impl<'a> Phase<'a> {
    fn parse(input: &'a [OsString]) -> Result<Self> {
        const ERROR: &str = "expected positive request count and lowercase save SHA-256";
        let count = input[1]
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
            .filter(|&n| n > 0)
            .context(ERROR)?;
        let expected = input[2].to_str().filter(|s| sha(s)).context(ERROR)?;
        Ok(Self {
            script: Path::new(&input[0]),
            count,
            expected,
        })
    }
}

struct Poll {
    request: usize,
    reply: [u8; 4],
}

impl Poll {
    fn parse(input: &[String], count: u32) -> Result<Self> {
        const ERROR: &str = "expected a resumed request and four non-neutral Joybus bytes";
        let request = input[0]
            .parse::<u32>()
            .ok()
            .filter(|n| (1..=count).contains(n))
            .context(ERROR)?;
        let mut bytes = [0; 4];
        let mut digits = input[1].as_str();
        for byte in &mut bytes {
            digits = digits.trim_start_matches(|c: char| c.is_ascii_whitespace());
            let pair = digits
                .get(..2)
                .filter(|s| s.bytes().all(|b| b.is_ascii_hexdigit()))
                .context(ERROR)?;
            *byte = u8::from_str_radix(pair, 16).context(ERROR)?;
            digits = &digits[2..];
        }
        ensure!(digits.trim_ascii().is_empty() && bytes != [0; 4], ERROR);
        Ok(Self {
            request: request as usize,
            reply: bytes,
        })
    }

    fn check(&self, report: &Value, frame: Option<&str>) -> Result<()> {
        let fields = report["fields"].as_array().context("missing fields")?;
        let row = &fields[self.request - 1];
        let poll = &row["polls"][0];
        ensure!(
            poll["bytes"] == json!(self.reply),
            "expected controller reply missing after restart"
        );
        if let Some(count) = poll.get("count") {
            ensure!(
                matches!(count.as_u64(), Some(1..)),
                "invalid controller poll count"
            );
        }
        let start = if self.request > 1 {
            fields[self.request - 2]["ticks"].as_u64().unwrap()
        } else {
            0
        };
        let end = row["ticks"].as_u64().unwrap();
        ensure!(
            poll["guest_ticks"]
                .as_u64()
                .is_some_and(|tick| (start..=end).contains(&tick)),
            "controller reply outside the requested interval"
        );
        if let Some(expected) = frame {
            ensure!(
                fields.last().unwrap()["scanout"]["rgb_sha256"] == expected,
                "unexpected final resumed frame"
            );
        }
        Ok(())
    }
}

impl Options {
    pub fn run(self) -> Result<ExitCode> {
        let earn = Phase::parse(&self.earn)?;
        let resume = Phase::parse(&self.resume)?;
        let poll = Poll::parse(&self.poll, resume.count)?;
        ensure!(
            self.resume_rgb
                .as_deref()
                .is_none_or(|rgb| self.render && sha(rgb)),
            "expected --render and lowercase RGB SHA-256"
        );
        ensure!(
            earn.expected != resume.expected || self.resume_rgb.is_some(),
            "unchanged progress needs a rendered continuation objective"
        );
        crate::process::interruptible()?;
        match self.replay(earn, resume, poll) {
            Ok(result) => {
                json_report(&result)?;
                Ok(ExitCode::SUCCESS)
            }
            Err(error) => {
                eprintln!("{error}");
                Ok(ExitCode::FAILURE)
            }
        }
    }

    fn replay(&self, earn: Phase<'_>, resume: Phase<'_>, poll: Poll) -> Result<Value> {
        let folder = pinch64_artifacts::private_tempdir()
            .context("could not create private replay directory")?;
        let build = fingerprint(&self.build)?;
        let cartridge = fingerprint(&self.rom)?;
        let first = folder.path().join("earned.sav");
        let mut result = json!({"executable_sha256":build});
        for (name, phase, previous) in [
            ("earn", &earn, None),
            ("resume", &resume, Some(earn.expected)),
        ] {
            let output = if previous.is_some() {
                folder.path().join("resumed.sav")
            } else {
                first.clone()
            };
            let mut child = Command::new(absolute(&self.build)?);
            child.current_dir(folder.path()).args([
                "cartridge",
                "run",
                "--format",
                "json",
                "--controller-polls",
            ]);
            if self.expansion_pak {
                child.arg("--expansion-pak");
            }
            if self.render {
                child.arg("--render");
            }
            child
                .arg("--fields")
                .arg(phase.count.to_string())
                .arg("--input")
                .arg(absolute(phase.script)?)
                .arg("--save-out")
                .arg(&output);
            if previous.is_some() {
                child.arg("--save").arg(&first);
            }
            child.arg(absolute(&self.rom)?);
            let (out, _) = capture(&mut child, Some(self.timeout)).map_err(|error| {
                if error.kind() == io::ErrorKind::Interrupted {
                    anyhow!("{name}: interrupted")
                } else if error.kind() == io::ErrorKind::TimedOut {
                    anyhow!("{name}: timed out")
                } else {
                    anyhow!("{name}: invalid report or missing output")
                }
            })?;
            ensure!(
                out.status.success(),
                "{name}: cartridge run failed (exit {})",
                out.status.code().unwrap_or(-1)
            );
            let report = report::read(&out.stdout).map_err(|e| anyhow!("{name}: {e}"))?;
            result[name] = self
                .check(&report, &output, phase, &cartridge, previous)
                .map_err(|e| anyhow!("{name}: {e}"))?;
            if previous.is_some() {
                ensure!(
                    report["renderer"] == result["renderer"],
                    "resume: renderer changed on reopen"
                );
                ensure!(
                    result[name]["save_kind"] == result["earn"]["save_kind"]
                        && result[name]["save_bytes"] == result["earn"]["save_bytes"]
                        && fingerprint(&first).is_ok_and(|digest| digest == earn.expected),
                    "resume: save or board changed on disk"
                );
                poll.check(&report, self.resume_rgb.as_deref())
                    .map_err(|e| anyhow!("resume: {e}"))?;
            } else if self.render {
                result["renderer"] = report["renderer"].clone();
            }
        }
        ensure!(
            fingerprint(&self.build)? == build,
            "executable changed during replay"
        );
        Ok(result)
    }

    fn check(
        &self,
        report: &Value,
        output: &Path,
        phase: &Phase<'_>,
        cartridge: &str,
        previous: Option<&str>,
    ) -> Result<Value> {
        let progress = report::progress(report, phase.count)?;
        ensure!(
            progress.requests == phase.count as usize
                && progress.fields != 0
                && !progress.halted
                && report.get("halt") == Some(&Value::Null),
            "incomplete field run"
        );
        ensure!(
            report["cartridge_sha256"] == cartridge
                && report["expansion_pak"] == self.expansion_pak
                && report.get("wider_view").is_none(),
            "unexpected cartridge or launch settings"
        );
        let renderer = report.get("renderer");
        if self.render {
            ensure!(
                renderer
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty()),
                "unexpected renderer selection"
            );
            ensure!(
                report["fields"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["scanout"]
                        .as_object()
                        .is_some_and(|object| !object.is_empty())),
                "no rendered field"
            );
        } else {
            ensure!(
                renderer == Some(&Value::Null),
                "unexpected renderer selection"
            );
        }
        let save = &report["save"];
        ensure!(
            report["save_written"] == true && save["busy"] == false,
            "no completed cartridge save"
        );
        let size = save["bytes"]
            .as_u64()
            .filter(|n| (1..=131072).contains(n))
            .context("invalid cartridge save size")? as usize;
        ensure!(
            matches!(save["kind"].as_str(), Some("eeprom" | "sram" | "flashram")),
            "invalid cartridge save size"
        );
        let data = read_input(output, size).context("invalid cartridge save size")?;
        ensure!(data.len() == size, "invalid cartridge save size");
        let blank = digest(&vec![0xff; size]);
        let initial = previous.unwrap_or(&blank);
        ensure!(
            save["initial_sha256"] == initial,
            "incorrect save mounted at boot"
        );
        ensure!(
            save["changed"] == (initial != phase.expected)
                && phase.expected != blank
                && save["final_sha256"] == phase.expected
                && digest(&data) == phase.expected,
            "committed progress differs from expectation"
        );
        Ok(
            json!({"requests":progress.requests,"completed_fields":progress.fields,"ticks":progress.ticks,
            "save_kind":save["kind"],"save_bytes":size}),
        )
    }
}
