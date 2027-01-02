// SPDX-License-Identifier: GPL-3.0-or-later

//! Run the unmodified upstream suite once. Only the diagnostic patch waits
//! for the progress write before entering a test and can safely skip it.

mod diagnostic;
mod identity;
mod report;
mod summary;

use crate::process;
use anyhow::{Context, Result, bail, ensure};
use clap::Args;
use pinch64_artifacts::{cartridge, parse_json};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const REPOSITORY: &str = "https://github.com/thelemmy/nemu64-test";
const REVISION: &str = "7c07e811515105a83688a9f2c602681a8bdd17fe";
const ROM: &str = "target/mips-nintendo64-none/release/n64-systemtest.z64";
const PATCH: &str = "conformance/nemu64-test/skip.patch";
type Skips = BTreeMap<String, String>;

struct Pin<'a> {
    revision: &'a str,
    patch: &'a Path,
    walker: &'a Path,
}

fn commit(text: &str) -> Result<String, &'static str> {
    pinch64_ci::valid_sha(text)
        .then(|| text.to_owned())
        .ok_or("expected a full lowercase Git commit")
}

#[derive(Clone, Copy, PartialEq, clap::ValueEnum, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum Level {
    Base,
    Timing,
    Cycle,
}

impl Level {
    fn category(self) -> &'static str {
        match self {
            Self::Base => "Base",
            Self::Timing => "Timing",
            Self::Cycle => "Cycle",
        }
    }
}

#[derive(Clone, Copy, PartialEq, clap::ValueEnum, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum Engine {
    Reference,
    Fast,
}

impl Engine {
    fn check(self, report: &Value) -> Result<()> {
        // A cartridge starts on Exact. Fast must actually take over during
        // the walk, even when a diagnostic round ends without a summary.
        let timing = &report["timing"];
        let effective = timing["effective"]
            .as_array()
            .context("missing timing boundaries")?;
        let requested = &timing["requested"];
        let Some((boot, changes)) = effective.split_first() else {
            bail!("missing boot timing");
        };
        let matches = match (self, changes) {
            (Self::Reference, []) => {
                report.get("engine").is_none() && requested == &boot["profile"]
            }
            (Self::Fast, [switch]) => {
                report["engine"] == "fast"
                    && requested["name"] == "fast"
                    && requested == &switch["profile"]
                    && switch["event"] == "switch"
                    && switch["request"].as_u64().is_some_and(|index| {
                        report["fields"]
                            .as_array()
                            .is_some_and(|fields| index < fields.len() as u64)
                    })
            }
            _ => false,
        };
        ensure!(
            matches && boot["event"] == "boot" && boot["profile"]["name"] == "exact",
            "report does not match the selected engine"
        );
        Ok(())
    }
}

#[derive(Args)]
pub struct Options {
    /// Checkout of the pinned nemu64-test revision, outside this workspace.
    nemu_dir: PathBuf,
    /// Staged headless Pinch64 executable (with rdp unless --no-render).
    pinch64: PathBuf,
    /// Fresh output directory or an existing walk to resume.
    out_dir: PathBuf,
    /// Deadline per guest build in whole host seconds.
    #[arg(long, default_value_t = 600, value_parser = clap::value_parser!(u64).range(1..))]
    build_timeout: u64,
    /// Deadline per emulator invocation in whole host seconds.
    #[arg(long, default_value_t = 300, value_parser = clap::value_parser!(u64).range(1..))]
    run_timeout: u64,
    /// Maximum guest execution requests per round.
    #[arg(long, default_value_t = 6000, value_parser = clap::value_parser!(u64).range(1..))]
    fields: u64,
    /// Run only this guest test level.
    #[arg(long, value_enum, default_value = "base")]
    level: Level,
    /// CPU timing engine for every round.
    #[arg(long, value_enum, default_value = "reference")]
    engine: Engine,
    /// Run without Vulkan rendering, for diagnostic use.
    #[arg(long)]
    no_render: bool,
    /// Print optional static CPU stop candidates from each embedded ELF.
    #[arg(long, value_name = "LLVM_READOBJ")]
    explain_stops: Option<PathBuf>,
    /// Caller-supplied source revision of the staged binary.
    #[arg(long, value_name = "COMMIT", value_parser = commit)]
    pinch64_source: Option<String>,
    /// Resume from the recorded identity and skips in OUT_DIR/skips.json.
    #[arg(long)]
    resume: bool,
}

fn publish(path: &Path, data: &[u8]) -> Result<()> {
    let mut temp =
        tempfile::NamedTempFile::new_in(path.parent().context("missing output directory")?)?;
    temp.write_all(data)?;
    temp.flush()?;
    process::check()?;
    temp.persist(path)?;
    Ok(())
}

fn write_json(path: &Path, value: &Value) -> Result<()> {
    let mut data = serde_json::to_vec_pretty(value)?;
    data.push(b'\n');
    publish(path, &data)
}

fn save_skips(path: &Path, identity: &Value, skips: &Skips) -> Result<()> {
    write_json(
        path,
        &json!({"format":"pinch64-nemu64-skips","version":1,
        "identity":identity,"skips":skips}),
    )
}

fn load_skips(path: &Path, identity: &Value) -> Result<Skips> {
    let record = parse_json(&fs::read(path)?)?;
    ensure!(
        record["format"] == "pinch64-nemu64-skips"
            && record["version"] == 1
            && &record["identity"] == identity,
        "legacy or incompatible run identity"
    );
    let skips: Skips =
        serde_json::from_value(record["skips"].clone()).context("invalid skip entries")?;
    ensure!(
        skips.iter().all(|(name, reason)| !name.is_empty()
            && !name.contains(['\r', '\n', '\0'])
            && !reason.is_empty()),
        "malformed skip entries"
    );
    ensure!(
        skips.is_empty() || !identity["skip_patch_sha256"].is_null(),
        "unpatched ROM cannot skip tests"
    );
    Ok(skips)
}

impl Options {
    pub fn run(mut self) -> Result<()> {
        self.pinch64 = std::path::absolute(&self.pinch64)?;
        self.nemu_dir = self.nemu_dir.canonicalize()?;
        self.walk(
            &Pin {
                revision: REVISION,
                patch: Path::new(PATCH),
                walker: &env::current_exe()?,
            },
            |skips| self.round(skips, process::run),
        )
    }

    fn guest_build(&self, skips: &Skips) -> Result<Command> {
        // The outer Cargo command may export Pinch64's RUSTUP_TOOLCHAIN and
        // target directories. Build this independent ROM with its own pin.
        let toolchain: toml::Value = toml::from_str(&fs::read_to_string(
            self.nemu_dir.join("rust-toolchain.toml"),
        )?)?;
        let channel = toolchain
            .get("toolchain")
            .and_then(|t| t.get("channel"))
            .and_then(|c| c.as_str())
            .filter(|c| c.starts_with("nightly-"))
            .context("missing pinned nemu64-test nightly")?;
        let mut command = Command::new("rustup");
        command
            .current_dir(&self.nemu_dir)
            .env_remove("RUSTUP_TOOLCHAIN")
            .env("CARGO_TARGET_DIR", self.nemu_dir.join("target"))
            .env("CARGO_BUILD_BUILD_DIR", self.nemu_dir.join("target"))
            .env(
                "NEMU64_SKIP_TESTS",
                skips
                    .keys()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
            .args([
                "run",
                channel,
                "cargo",
                "run",
                "--locked",
                "--release",
                "-q",
            ]);
        if self.level != Level::Base {
            command
                .args(["--no-default-features", "--features"])
                .arg(self.level.category().to_ascii_lowercase());
        }
        Ok(command)
    }

    fn flags(&self) -> Vec<String> {
        let mut args = vec![
            "--fields".into(),
            self.fields.to_string(),
            "--expansion-pak".into(),
            "--is-viewer".into(),
            "--until-output".into(),
            summary::MARKER.into(),
            "--format".into(),
            "json".into(),
        ];
        if self.engine == Engine::Fast {
            args.push("--fast".into());
        }
        if !self.no_render {
            args.push("--render".into());
        }
        args
    }

    fn round(
        &self,
        skips: &Skips,
        mut run: impl FnMut(&mut Command, &str, Option<u64>) -> Result<Output>,
    ) -> Result<Value> {
        let build = run(
            &mut self.guest_build(skips)?,
            "building the ROM",
            Some(self.build_timeout),
        )?;
        ensure!(
            build.status.success(),
            "building the ROM failed:\n{}",
            String::from_utf8_lossy(&build.stderr)
        );
        let rom = self.nemu_dir.join(ROM);
        let before = cartridge::identity(&rom).context("identifying the built test ROM")?;
        ensure!(before.0 == before.1, "expected a big-endian test ROM");
        let output = run(
            Command::new(&self.pinch64)
                .args(["cartridge", "run"])
                .arg(&rom)
                .args(self.flags()),
            "running Pinch64",
            Some(self.run_timeout),
        )?;
        let report = report::inspect(
            &output,
            self.fields,
            &self.out_dir.join("output.txt"),
            &before.1,
        )?;
        ensure!(
            cartridge::identity(&rom)? == before,
            "ROM image changed during execution"
        );
        Ok(report)
    }

    fn walk(&self, pin: &Pin<'_>, mut round: impl FnMut(&Skips) -> Result<Value>) -> Result<()> {
        let identity = identity::observe(self, pin)?;
        let check = || -> Result<()> {
            process::check()?;
            let current = identity::observe(self, pin)?;
            if current != identity {
                // Report only the fixed top-level names from our own observation.
                let changed = identity
                    .as_object()
                    .context("expected a walk identity")?
                    .keys()
                    .filter(|key| current.get(*key) != identity.get(*key))
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(", ");
                bail!(
                    "walk inputs changed ({changed}). Keep these results and start a fresh output directory"
                );
            }
            Ok(())
        };
        let out = &self.out_dir;
        fs::create_dir_all(out)?;
        ensure!(
            !out.canonicalize()?.starts_with(&self.nemu_dir),
            "place walk outputs outside the guest checkout"
        );
        let path = out.join("skips.json");
        let mut skips = if self.resume {
            load_skips(&path, &identity)
                .context("cannot resume; keep these results and start a fresh output directory")?
        } else {
            for file in ["skips.json", "report.json", "output.txt", "baseline.json"] {
                let entry = out.join(file);
                ensure!(
                    !entry.is_symlink() && !entry.try_exists()?,
                    "walk results already exist; use --resume or a fresh output directory"
                );
            }
            let skips = Skips::new();
            save_skips(&path, &identity, &skips)?;
            skips
        };
        let hooked = !identity["skip_patch_sha256"].is_null();
        println!(
            "ROM runner: {}",
            if hooked { "skip.patch" } else { "unpatched" }
        );
        loop {
            check()?;
            let report = round(&skips)?;
            check()?;
            self.engine.check(&report)?;
            write_json(&out.join("report.json"), &report)?;
            let viewer = &report["is_viewer"];
            let text = viewer["output"]
                .as_str()
                .context("missing IS-Viewer text")?;
            let (count, last) = summary::started(text, &skips)?;
            println!(
                "round {}: {} requests, {count} tests started or skipped, halt {}",
                skips.len() + 1,
                report["fields"]
                    .as_array()
                    .context("missing requests")?
                    .len(),
                report["halt"]
            );
            if viewer["output_found"] == true {
                return self.complete(pin, &identity, &skips, &report, text);
            }
            let reason = report::reason(&report, self.fields);
            let explain = || {
                diagnostic::explain(
                    self.explain_stops.as_deref(),
                    &report,
                    &self.nemu_dir.join(ROM),
                )
            };
            if !hooked {
                explain();
                bail!(
                    "unpatched ROM: {reason}; no test attributed. For a diagnostic walk apply skip.patch and use a fresh output directory"
                );
            }
            let test = last.context("the stop cannot be attributed to a test")?;
            println!("blocked {test}: {reason}");
            skips.insert(test.to_owned(), reason);
            save_skips(&path, &identity, &skips)?;
            explain();
        }
    }

    fn complete(
        &self,
        pin: &Pin<'_>,
        identity: &Value,
        skips: &Skips,
        report: &Value,
        text: &str,
    ) -> Result<()> {
        let (summary, tests) = summary::parse(text, skips, Some(self.level))?;
        let mut command = vec![
            "pinch64".to_owned(),
            "cartridge".into(),
            "run".into(),
            "ROM.z64".into(),
        ];
        command.extend(self.flags());
        let mut observed = json!({});
        for key in [
            "pinch64_version",
            "host",
            "renderer",
            "execution",
            "timing",
            "cartridge_sha256",
        ] {
            observed[key] = report[key].clone();
        }
        write_json(
            &self.out_dir.join("baseline.json"),
            &json!({
                "format":"pinch64-nemu64-baseline","version":2,"identity":identity,
                "observed":observed,
                "nemu64_test":{"repository":REPOSITORY,"revision":pin.revision,"skip_patch_sha256":identity["skip_patch_sha256"]},
                "command":command,"summary":summary,"tests":tests,
            }),
        )?;
        let mut counts = BTreeMap::<&str, usize>::new();
        for test in tests {
            *counts.entry(test.status).or_default() += 1;
        }
        println!("{summary}");
        println!(
            "{}",
            counts
                .iter()
                .map(|(status, count)| format!("{count} {status}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests;
