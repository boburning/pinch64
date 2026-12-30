// SPDX-License-Identifier: GPL-3.0-or-later

//! Resume an unattended comparison without carrying timing samples or
//! report contents into the checkpoint. Only complete matches are published.

use crate::{
    process::{check_running, fingerprint, interruptible, seconds},
    report, route,
    run::{self, Format, Mode},
};
use anyhow::{Context, Result, ensure};
use clap::Args;
use pinch64_artifacts::{cartridge, digest, is_sha, read_input, write_new};
use serde_json::{Value, json};
use std::{
    env, io,
    path::{Path, PathBuf, absolute},
    process::ExitCode,
    time::Duration,
};

#[derive(Args)]
pub(crate) struct Options {
    /// Private local directory holding completed matches.
    #[arg(long, value_name = "DIR")]
    cache: PathBuf,
    #[arg(long,default_value="120",value_parser=clap::value_parser!(u32).range(1..))]
    fields: u32,
    #[arg(long,value_name="SECONDS",value_parser=seconds)]
    timeout: Duration,
    #[arg(long, value_enum)]
    rsp_blocks: Vec<Mode>,
    #[arg(long)]
    expansion_pak: bool,
    /// Render and require this exact cartridge run renderer string.
    #[arg(long)]
    renderer: Option<String>,
    #[arg(long, value_name = "SCRIPT")]
    input: Option<PathBuf>,
    base: PathBuf,
    candidate: PathBuf,
    #[arg(required = true, value_name = "ROM")]
    roms: Vec<PathBuf>,
}

impl Options {
    pub fn run(self) -> Result<ExitCode> {
        ensure!(
            self.renderer.as_ref().is_none_or(|s| !s.trim().is_empty()),
            "supply the exact renderer string for a rendered comparison"
        );
        ensure!(
            matches!(self.rsp_blocks.len(), 0 | 2),
            "supply --rsp-blocks once per arm"
        );
        ensure!(
            !self.rsp_blocks.is_empty() || env::var_os("PINCH64_NATIVE_RSP").is_none(),
            "unset PINCH64_NATIVE_RSP or explicitly select both --rsp-blocks modes"
        );
        interruptible()?;
        match self.sweep() {
            Ok(0) => Ok(ExitCode::SUCCESS),
            Ok(_) => Ok(ExitCode::FAILURE),
            Err(error) => {
                eprintln!("{error}");
                Ok(ExitCode::FAILURE)
            }
        }
    }

    fn sweep(&self) -> Result<usize> {
        let mut options = run::Options {
            fields: self.fields,
            runs: 1,
            timeout: Some(self.timeout),
            format: Format::Text,
            baseline: None,
            rsp_blocks: self.rsp_blocks.clone(),
            arg: vec!["--controller-polls".into(), "--input-digest".into()],
            rom: PathBuf::new(),
            builds: vec![absolute(&self.base)?, absolute(&self.candidate)?],
        };
        let mut sources = vec![env::current_exe()?];
        sources.extend(options.builds.iter().cloned());
        if self.expansion_pak {
            options.arg.push("--expansion-pak".into());
        }
        if self.renderer.is_some() {
            options.arg.push("--render".into());
        }
        if let Some(script) = &self.input {
            let script = absolute(script)?;
            sources.push(script.clone());
            options
                .arg
                .extend(["--input".into(), script.into_os_string()]);
        }
        options.validate()?;
        let fingerprints = || {
            sources
                .iter()
                .map(|path| fingerprint(path))
                .collect::<Result<Vec<_>>>()
        };
        let hashes = fingerprints()?;
        let unchanged = || fingerprints().is_ok_and(|current| current == hashes);
        let recipe = self.recipe(&sources, &hashes)?;
        pinch64_artifacts::cache_directory(&self.cache)?;
        let (mut fresh, mut reused, mut failed) = (0, 0, 0);
        for (n, rom) in self.roms.iter().enumerate() {
            check_running()?;
            let label = format!("case {}/{}", n + 1, self.roms.len());
            let outcome = (|| -> Result<bool> {
                options.rom = absolute(rom)?;
                let (raw, image) = cartridge::identity(&options.rom)?;
                let key = digest(format!("{recipe}:{raw}").as_bytes());
                let marker = format!("pinch64-sweep matched {key}\n");
                let path = self.cache.join(format!("{key}.ok"));
                if matched(&path, marker.as_bytes())? {
                    return Ok(false);
                }
                options.measure(|report, execution| self.check_case(report, execution, &image))?;
                ensure!(
                    cartridge::identity(&options.rom).is_ok_and(|(after, _)| raw == after)
                        && unchanged(),
                    "an input changed during comparison"
                );
                check_running()?;
                write_new(&path, marker.as_bytes(), "checkpoint")?;
                Ok(true)
            })();
            match outcome {
                Ok(true) => {
                    fresh += 1;
                    println!("{label} matched");
                }
                Ok(false) => {
                    reused += 1;
                    println!("{label} reused match");
                }
                Err(error) => {
                    failed += 1;
                    eprintln!("{label} failed: {error}");
                }
            }
        }
        check_running()?;
        ensure!(unchanged(), "a shared input changed during the sweep");
        println!("matched {fresh}, reused {reused}, failed {failed}");
        Ok(failed)
    }

    fn recipe(&self, sources: &[PathBuf], hashes: &[String]) -> Result<String> {
        // Native path bytes distinguish even non-Unicode names. Host and
        // driver settings contribute to the key without entering the marker.
        let paths: Vec<_> = sources[1..]
            .iter()
            .map(|path| path.as_os_str().as_encoded_bytes())
            .collect();
        let mut settings: Vec<_> = env::vars_os()
            .filter(|(key, _)| {
                let key = key.to_string_lossy();
                ["PINCH64_RDP_", "PARALLEL_RDP_", "GRANITE_", "VK_", "MESA_"]
                    .iter()
                    .any(|p| key.starts_with(p))
            })
            .map(|(key, value)| (key.into_encoded_bytes(), value.into_encoded_bytes()))
            .collect();
        settings.sort();
        Ok(digest(&serde_json::to_vec(&(
            host(),
            hashes,
            paths,
            self.fields,
            self.timeout,
            &self.rsp_blocks,
            self.expansion_pak,
            &self.renderer,
            settings,
        ))?))
    }

    fn check_case(&self, report: &Value, execution: &Value, image: &str) -> Result<()> {
        report::check_summary(
            report,
            image,
            self.expansion_pak,
            self.renderer.as_deref(),
            self.fields as usize,
        )?;
        let rows = report["fields"].as_array().unwrap();
        let mut start = 0;
        let mut frames = 0u64;
        let mut rendered = false;
        for (index, row) in rows.iter().enumerate() {
            let ticks = route::field_ticks(rows, index)?;
            let polls = row["polls"]
                .as_array()
                .filter(|p| p.len() == 4)
                .context("missing per-request controller polls")?;
            for poll in polls.iter().filter(|poll| !poll.is_null()) {
                report::check_poll(poll, start, ticks)?;
            }
            start = ticks;
            frames = frames
                .checked_add(report::audio_frames(row)?)
                .context("audio count overflow")?;
            let scanout = row.get("scanout").context("missing per-request scanout")?;
            if !scanout.is_null() {
                ensure!(self.renderer.is_some(), "unexpected scanout");
                if scanout.get("capture_stage").is_some() {
                    route::scanout(row)?;
                } else {
                    // The earlier v2 scanout omitted the capture stage.
                    ensure!(
                        ["width", "height"]
                            .iter()
                            .all(|key| matches!(scanout[*key].as_u64(), Some(1..)))
                            && is_sha(&scanout["rgb_sha256"]),
                        "invalid scanout"
                    );
                }
                rendered = true;
            }
        }
        ensure!(
            report["audio"]["frames"] == frames,
            "inconsistent total audio frames"
        );
        ensure!(self.renderer.is_none() || rendered, "no rendered output");
        ensure!(
            rows.iter().any(|row| row["outcome"] == "field"),
            "no VI field completed"
        );
        let stats = &execution["rsp_blocks"];
        ensure!(
            stats.is_null()
                || (stats.get("issued").is_some()
                    && (stats["enabled"] == false
                        || matches!(stats["issued"]["generated"].as_u64(), Some(1..)))),
            "missing RSP issues or no generated work on the enabled arm"
        );
        Ok(())
    }
}

fn host() -> Value {
    #[cfg(unix)]
    {
        let os = rustix::system::uname();
        json!([
            os.sysname().to_bytes(),
            os.nodename().to_bytes(),
            os.release().to_bytes(),
            os.machine().to_bytes()
        ])
    }
    #[cfg(windows)]
    {
        let os = windows_version::OsVersion::current();
        json!([
            "windows",
            gethostname::gethostname().as_encoded_bytes(),
            [os.major, os.minor, os.pack, os.build],
            env::consts::ARCH
        ])
    }
}

fn matched(path: &Path, expected: &[u8]) -> Result<bool> {
    let metadata = match path.symlink_metadata() {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    ensure!(!metadata.is_symlink(), "refusing a symlink as a checkpoint");
    ensure!(
        metadata.is_file()
            && metadata.len() == expected.len() as u64
            && read_input(path, expected.len())? == expected,
        "invalid checkpoint, retry in a new cache directory"
    );
    Ok(true)
}

#[cfg(test)]
mod tests;
