// SPDX-License-Identifier: GPL-3.0-or-later

//! CLI policy for the independent explorer. Only this binary sets the
//! process-wide file mask and installs the interactive interrupt handler.

use anyhow::{Result, anyhow, bail, ensure};
use clap::{Args, Subcommand};
use pinch64_artifacts::write_new_checked;
use pinch64_program::explore::{Explorer, Options, presses};
use serde_json::Value;
use std::{
    path::PathBuf,
    str::FromStr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Args)]
pub struct Request {
    #[command(subcommand)]
    task: Action,
}

#[derive(Args)]
struct Game {
    /// Trusted headless pinch64 executable.
    #[arg(long)]
    binary: PathBuf,
    /// Private local exploration directory.
    #[arg(long)]
    work: PathBuf,
    #[arg(long)]
    no_render: bool,
    #[arg(long)]
    expansion_pak: bool,
    image: PathBuf,
}

fn count<T: FromStr>(input: &str) -> Result<T, &'static str> {
    if input.bytes().all(|c| c.is_ascii_digit())
        && let Ok(n) = input.parse()
    {
        return Ok(n);
    }
    Err("expected an unsigned decimal count")
}

#[derive(Subcommand)]
enum Action {
    /// Explore from boot or a trusted checkpoint. Keep attempts that find new code.
    #[command(args_override_self = true)]
    Run {
        #[command(flatten)]
        game: Game,
        /// Continue the identical recipe in an existing work directory.
        #[arg(long)]
        resume: bool,
        #[arg(long,default_value_t=Options::default().seed,value_parser=count::<u32>)]
        seed: u32,
        #[arg(long,default_value_t=Options::default().rounds,value_parser=count::<u32>)]
        rounds: u32,
        /// Segments tried per round.
        #[arg(long,default_value_t=Options::default().tries,value_parser=count::<u32>)]
        tries: u32,
        /// Requests per trial.
        #[arg(long,default_value_t=Options::default().fields,value_parser=count::<u32>)]
        fields: u32,
        /// New PC and word pairs required to keep a trial.
        #[arg(long,default_value_t=Options::default().keep,value_parser=count::<u64>)]
        keep: u64,
        /// Choose among only the N latest snapshots, or zero for all.
        #[arg(long,default_value_t=Options::default().last,value_parser=count::<u32>)]
        last: u32,
        #[arg(long,default_value_t=Options::default().start_fields,value_parser=count::<u32>)]
        start_fields: u32,
        /// Trusted same-build state file, stored outside the work directory.
        #[arg(long)]
        start_state: Option<PathBuf>,
        /// Input from the first request of the start segment, in absolute fields.
        #[arg(long)]
        start_script: Option<PathBuf>,
    },
    /// Append selected memory dumps from a completed exploration.
    Image {
        #[command(flatten)]
        game: Game,
        #[arg(long)]
        out: PathBuf,
        /// Minimum newly covered pairs per selected dump.
        #[arg(long,default_value="40",value_parser=count::<u64>)]
        min_gain: u64,
        #[arg(long,default_value="10",value_parser=count::<usize>)]
        max_dumps: usize,
    },
    /// Write fixed presses, using hexadecimal button masks.
    Script {
        #[arg(long)]
        out: PathBuf,
        /// Total fields, including the final release.
        #[arg(long,value_parser=count::<u32>)]
        fields: u32,
        /// Fields per press. Leave a release field before the next press.
        #[arg(long,default_value="3",value_parser=count::<u32>)]
        hold: u32,
        #[arg(required = true, value_name = "FIRST:EVERY:COUNT:BUTTONS")]
        presses: Vec<String>,
    },
}

impl Game {
    fn explorer<'a>(&'a self, interrupted: &'a AtomicBool) -> Explorer<'a> {
        Explorer {
            binary: &self.binary,
            image: &self.image,
            work: &self.work,
            render: !self.no_render,
            expansion_pak: self.expansion_pak,
            interrupted: Some(interrupted),
        }
    }
}

impl Request {
    pub fn run(self) -> Result<(u8, Value)> {
        super::private_outputs();
        let interrupted = Arc::new(AtomicBool::new(false));
        let flag = interrupted.clone();
        ctrlc::try_set_handler(move || flag.store(true, Ordering::Relaxed))
            .map_err(|_| anyhow!("could not install the interrupt handler"))?;
        let check = || {
            ensure!(!interrupted.load(Ordering::Relaxed), "interrupted");
            Ok(())
        };
        let search = matches!(self.task, Action::Run { .. });
        let result = match self.task {
            Action::Run {
                game,
                resume,
                seed,
                rounds,
                tries,
                fields,
                keep,
                last,
                start_fields,
                start_state,
                start_script,
            } => game.explorer(&interrupted).run(&Options {
                seed,
                rounds,
                tries,
                fields,
                keep,
                last,
                start_fields,
                resume,
                start_script: start_script.as_deref(),
                start_state: start_state.as_deref(),
            }),
            Action::Image {
                game,
                out,
                min_gain,
                max_dumps,
            } => game
                .explorer(&interrupted)
                .image(min_gain, max_dumps)
                .and_then(|(bytes, report)| {
                    check()?;
                    write_new_checked(&out, &bytes, "derived image", check)?;
                    Ok(report)
                }),
            Action::Script {
                out,
                fields,
                hold,
                presses: specs,
            } => presses(fields, hold, &specs, check).and_then(|(script, report)| {
                check()?;
                write_new_checked(&out, script.as_bytes(), "script", check)?;
                Ok(report)
            }),
        };
        if interrupted.load(Ordering::Relaxed) && result.is_err() {
            if search {
                bail!("run interrupted, use --resume with the same recipe");
            }
            bail!("interrupted");
        }
        Ok((0, result?))
    }
}
