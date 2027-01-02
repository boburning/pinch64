// SPDX-License-Identifier: GPL-3.0-or-later

mod explorer;
mod learn;
mod trial;

use anyhow::{Result, anyhow, ensure};
use clap::{Parser, Subcommand};
use pinch64_program::carry::{Versions, carry_cheats, carry_functions};
use pinch64_program::{
    BuildOptions, CodeMap, FALLBACK_LIMIT, Fallback, LIMIT, MapKey, RetireRecord, Sweep, build,
    code_origin, derive_image, measure, parse_json, read_input, rebuild, write_new,
};
use serde_json::Value;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Prepare and check a program locally. Keep a private game's artifacts private.
#[derive(Parser)]
#[command(name = "pinch64-program", bin_name = "cargo xtask program")]
struct Cli {
    #[command(subcommand)]
    command: Task,
}

#[derive(Subcommand)]
enum Task {
    /// Carry a cheat file from one version of a game to another.
    Carry {
        /// New cheat file for the second version, in the same form.
        #[arg(long)]
        out: PathBuf,
        /// Main memory of the version that the cheats are for, from address
        /// zero, as `cartridge run --memory 0:0x400000 --memory-out` has it.
        from_memory: PathBuf,
        /// The same of the other version, at about the same point of the game.
        to_memory: PathBuf,
        cheats: PathBuf,
    },
    /// Carry a code map from one version of a game to another.
    CarryMap {
        /// New code map for the second version.
        #[arg(long)]
        out: PathBuf,
        /// Main memory of the version that the map is for, from address zero.
        from_memory: PathBuf,
        /// The same of the other version, at about the same point of the game.
        to_memory: PathBuf,
        map: PathBuf,
    },
    /// Search for additional observed code with deterministic controller scripts.
    Explore(explorer::Request),
    /// Compare instruction-cache fills with PI loads and the z64 image.
    CodeOrigin {
        /// Distance in bytes between guest PCs linked to a routine.
        #[arg(long, default_value = "0x100", value_parser = window_size)]
        window: u32,
        /// A cartridge run --code-record JSON-lines file.
        record: PathBuf,
        image: PathBuf,
    },
    /// Check function starts against an independently supplied decompilation key.
    MapKey {
        /// Maximum absent percentage for a scored check.
        #[arg(long, default_value = "5", allow_negative_numbers = true)]
        threshold: String,
        /// List the lowest N absent starts (private addresses).
        #[arg(long, default_value = "0")]
        list: String,
        map: PathBuf,
        image: PathBuf,
        key: PathBuf,
    },
    /// Check all nine live and replay conditions against the Fast v8 interpreter.
    NativeTrial(trial::Options),
    /// Learn a cartridge's code: play it natively, rebuild its map, play again.
    Learn(learn::Options),
    /// Construct a new symbol map from one or more retire records.
    MapBuild {
        #[arg(long)]
        out: PathBuf,
        /// Permit mapping against a different image, with unverified provenance.
        #[arg(long)]
        derived_image: bool,
        /// Do not sweep for starts between and beyond known functions.
        #[arg(long, conflicts_with = "check_sweep")]
        no_sweep: bool,
        /// Require calls in the section and an early stack frame when sweeping.
        #[arg(long)]
        check_sweep: bool,
        /// Bind fallback words to their trusted run report. Repeat in order.
        #[arg(long,num_args=2,value_names=["WORDS","RUN"])]
        fallback_record: Vec<PathBuf>,
        /// Join a run's memory file to the image for its step and all later
        /// ones. Repeat in the order of the records that have one.
        #[arg(long, requires = "fallback_record", value_name = "MEMORY")]
        fallback_memory: Vec<PathBuf>,
        /// Score a fixed whole retire record without using it for placement.
        /// Compare coverage before and after a --fallback-record rebuild.
        /// Use map-share to score a single map.
        #[arg(long, requires = "fallback_record")]
        holdout: Option<PathBuf>,
        image: PathBuf,
        #[arg(required = true)]
        records: Vec<PathBuf>,
    },
    /// Count the retired instructions covered by a symbol map.
    MapShare {
        /// Minimum percentage of retired instructions inside the map.
        #[arg(long, default_value = "95", allow_negative_numbers = true)]
        threshold: String,
        /// Report the largest N outside ranges (private addresses).
        #[arg(long, default_value = "0")]
        ranges: String,
        /// Score a non-cartridge image without certifying how it was derived.
        #[arg(long)]
        derived_image: bool,
        record: PathBuf,
        map: PathBuf,
        image: PathBuf,
    },
    /// Emit the line-oriented plan for pinch64-hybrid cartridge native-build.
    NativePlan {
        map: PathBuf,
        image: PathBuf,
        plan: PathBuf,
    },
    /// Append memory dumps to a z64 image, in order, and report their digests.
    DerivedImage {
        #[arg(long)]
        out: PathBuf,
        image: PathBuf,
        #[arg(required = true)]
        dumps: Vec<PathBuf>,
    },
}

fn read(role: &str, path: &Path) -> Result<Vec<u8>> {
    read_input(path, LIMIT).map_err(|e| anyhow!("{role}: {e}"))
}

// Code origin and native planning accept full cartridge images. Derived
// images, fallback comparisons and evidence files retain their own bounds.
fn cartridge_bytes(path: &Path) -> Result<Vec<u8>> {
    read_input(path, pinch64_artifacts::cartridge::MAX_BYTES).map_err(|e| anyhow!("image: {e}"))
}

fn listed(role: &str, text: &str) -> Result<usize> {
    ensure!(
        (1..=4).contains(&text.len())
            && text.bytes().all(|c| c.is_ascii_digit())
            && (text == "0" || !text.starts_with('0')),
        "expected a count of {role} from 0 to 9999"
    );
    Ok(text.parse()?)
}

fn window_size(value: &str) -> Result<u32, &'static str> {
    let lower = value.to_ascii_lowercase();
    let (digits, base) = if let Some(hex) = lower.strip_prefix("0x") {
        (hex, 16)
    } else if let Some(octal) = lower.strip_prefix("0o") {
        (octal, 8)
    } else if let Some(binary) = lower.strip_prefix("0b") {
        (binary, 2)
    } else {
        (value, 10)
    };
    u32::from_str_radix(digits, base).map_err(|_| "expected a non-negative 32-bit window")
}

fn private_outputs() {
    // Set only in the dedicated command process, before any child is born.
    #[cfg(unix)]
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o077));
}

fn run(command: Task) -> Result<(u8, Value)> {
    match command {
        Task::Carry {
            out,
            from_memory,
            to_memory,
            cheats,
        } => {
            let versions = Versions::compare(
                &read("first memory file", &from_memory)?,
                &read("second memory file", &to_memory)?,
            )?;
            let cheats = read("cheat file", &cheats)?;
            // Published lists also come in older encodings. Only names differ.
            let (text, report) = carry_cheats(&versions, &String::from_utf8_lossy(&cheats))?;
            write_new(&out, text.as_bytes(), "cheat file")?;
            Ok((0, report))
        }
        Task::CarryMap {
            out,
            from_memory,
            to_memory,
            map,
        } => {
            let versions = Versions::compare(
                &read("first memory file", &from_memory)?,
                &read("second memory file", &to_memory)?,
            )?;
            let map = CodeMap::parse(&read("map", &map)?)?;
            let (text, report) = carry_functions(&versions, &map);
            write_new(&out, text.as_bytes(), "code map")?;
            Ok((0, report))
        }
        Task::Explore(request) => request.run(),
        Task::CodeOrigin {
            record,
            image,
            window,
        } => {
            ensure!(record.is_file(), "expected a code record file");
            let file = std::fs::File::open(record)
                .map_err(|_| anyhow!("could not read the code record"))?;
            let reader = std::io::BufReader::new(file);
            Ok((0, code_origin(reader, &cartridge_bytes(&image)?, window)?))
        }
        Task::MapKey {
            threshold,
            list,
            map,
            image,
            key,
        } => {
            let list = listed("starts", &list)?;
            let map = CodeMap::parse(&read("map", &map)?)?;
            let image = read("image", &image)?;
            let key = MapKey::parse(&read("key", &key)?)?;
            let (verdict, report) = key.check(&map, &image, &threshold, list)?;
            Ok((verdict.status(), report))
        }
        Task::NativeTrial(options) => options.run(),
        Task::Learn(options) => options.run(),
        Task::MapBuild {
            out,
            derived_image,
            no_sweep,
            check_sweep,
            fallback_record,
            fallback_memory,
            holdout,
            image,
            records,
        } => {
            let image = read("image", &image)?;
            let records = records
                .iter()
                .map(|path| RetireRecord::parse(&read("record", path)?))
                .collect::<Result<Vec<_>>>()?;
            let sweep = if no_sweep {
                Sweep::Off
            } else if check_sweep {
                Sweep::Checked
            } else {
                Sweep::On
            };
            let options = BuildOptions {
                derived_image,
                sweep,
            };
            let (text, summary) = if fallback_record.is_empty() {
                build(&records, &image, options)?
            } else {
                let mut dumps = fallback_memory.iter();
                let files = fallback_record.as_chunks::<2>().0.iter().map(|pair| {
                    let run = parse_json(&read("trusted run", &pair[1])?)?;
                    let named = run["fallback"].get("memory_sha256").is_some();
                    Ok(Fallback {
                        words: read_input(&pair[0], FALLBACK_LIMIT)?,
                        memory: named
                            .then(|| dumps.next())
                            .flatten()
                            .map(|path| read("memory", path))
                            .transpose()?,
                        run,
                    })
                });
                let holdout = holdout
                    .as_ref()
                    .map(|path| RetireRecord::parse(&read("holdout", path)?))
                    .transpose()?;
                let rebuilt = rebuild(records, &image, options, files, holdout.as_ref())?;
                ensure!(
                    dumps.next().is_none(),
                    "a memory file has no fallback record that names one"
                );
                rebuilt
            };
            write_new(&out, text.as_bytes(), "map file")?;
            Ok((0, summary))
        }
        Task::MapShare {
            threshold,
            ranges,
            derived_image,
            record,
            map,
            image,
        } => {
            let listed = listed("ranges", &ranges)?;
            let record = RetireRecord::parse(&read("record", &record)?)?;
            let map = CodeMap::parse(&read("map", &map)?)?;
            let image = read("image", &image)?;
            let (verdict, result) =
                measure(&record, &map, &image, &threshold, listed, derived_image)?;
            Ok((verdict.status(), result))
        }
        Task::NativePlan { map, image, plan } => {
            let map = CodeMap::parse(&read("map", &map)?)?;
            let (text, counts) = map.plan(&cartridge_bytes(&image)?)?;
            write_new(&plan, text.as_bytes(), "plan")?;
            Ok((0, counts))
        }
        Task::DerivedImage { out, image, dumps } => {
            let image = read("image", &image)?;
            let mut size = image.len();
            let dumps = dumps
                .iter()
                .map(|path| {
                    let data = read("dump", path)?;
                    size += data.len();
                    ensure!(
                        size <= LIMIT,
                        "the derived image is larger than the readers accept"
                    );
                    Ok(data)
                })
                .collect::<Result<Vec<_>>>()?;
            let (whole, layout) = derive_image(&image, &dumps)?;
            write_new(&out, &whole, "derived image")?;
            Ok((0, layout))
        }
    }
}

fn main() -> ExitCode {
    let args = match Cli::try_parse() {
        Ok(args) => args,
        Err(error) if !error.use_stderr() => error.exit(),
        Err(_) => {
            // clap diagnostics can quote paths or private arguments.
            eprintln!("invalid arguments, see --help");
            return ExitCode::from(2);
        }
    };
    match run(args.command) {
        Ok((status, output)) => {
            let mut out = std::io::stdout().lock();
            if serde_json::to_writer_pretty(&mut out, &output).is_err()
                || writeln!(out).is_err()
                || out.flush().is_err()
            {
                eprintln!("could not write the report");
                return ExitCode::from(2);
            }
            ExitCode::from(status)
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(2)
        }
    }
}
