// SPDX-License-Identifier: GPL-3.0-or-later

//! Inspect a local recording or submission ZIP. Replaying a known case
//! additionally checks the full movie pin, cartridge association, delivery,
//! withheld input and repeat runs. Scene interpretation remains private.

mod movie;

use crate::{
    catalog::{Catalog, sha1},
    json_report,
    poll::{Boot, Expected, LIMIT, Trial, Word},
};
use anyhow::{Context, Result, ensure};
use clap::{Args, ValueEnum};
use pinch64_artifacts::cartridge::{self, Cartridge};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    process::ExitCode,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, ValueEnum)]
enum Case {
    Raceway,
    Wetrix,
    Smash,
}

struct Recipe<'a> {
    pin: &'a str,
    archive: &'a str,
    save: Option<(&'static str, usize)>,
    requests: usize,
    clear: Option<(&'a str, usize, usize)>,
    expected: Option<Expected>,
}

impl Case {
    // Independently reproduced controls. The runner guide records the
    // sources, expected scenes and limits of each observation.
    fn recipe(self) -> Recipe<'static> {
        match self {
            Self::Raceway => Recipe {
                pin: "40fd500d9a6f95746ee418367d5be1ecd41ca9062cca0af1763e84f4fd2b44bb",
                archive: "0413",
                save: Some(("eeprom", 512)),
                requests: 2434,
                clear: Some(("B", 260, 266)),
                expected: Some(Expected {
                    request: 1053,
                    scanout: 1062,
                    positive: 951,
                    control: 951,
                }),
            },
            Self::Wetrix => Recipe {
                pin: "31b6d263851701d8b3b1da7e76cfd915cd91c53c6848bb191b710aa5af2bdc3e",
                archive: "0843",
                save: None,
                requests: 1280,
                clear: Some(("X", 425, 435)),
                expected: Some(Expected {
                    request: 612,
                    scanout: 618,
                    positive: 703,
                    control: 699,
                }),
            },
            Self::Smash => Recipe {
                pin: "6549dd15fd6e13319d04ddbc3770746e3ed0af92963b32bcd3490607415e52e2",
                archive: "0722",
                save: Some(("sram", 32768)),
                requests: 1100,
                clear: Some(("A", 990, 990)),
                expected: Some(Expected {
                    request: 1002,
                    scanout: 1003,
                    positive: 1088,
                    control: 1088,
                }),
            },
        }
    }
}

#[derive(Args)]
pub(crate) struct Options {
    movie: PathBuf,
    /// Pin the complete M64, including unused bytes.
    #[arg(long)]
    sha256: Option<String>,
    /// List prefix changes by sample.
    #[arg(long)]
    changes: bool,
    #[arg(long, action = clap::ArgAction::Set, num_args=3,value_names=["EXE","ROM","NEW_DIR"])]
    run: Vec<PathBuf>,
    /// Compare with a frozen run directory.
    #[arg(long, requires = "run")]
    baseline: Option<PathBuf>,
    /// Verify a known pin or run both arms twice.
    #[arg(long, value_enum, conflicts_with = "trial")]
    case: Option<Case>,
    /// Exploratory run with none, eeprom4, eeprom16, sram or flashram.
    #[arg(long, action = clap::ArgAction::Set, num_args=3,value_names=["DAT","SAVE","REQUESTS"],requires="run")]
    trial: Vec<String>,
    /// Use 8 MiB for a trial.
    #[arg(long, requires = "trial")]
    expansion_pak: bool,
    /// Clear one input over an inclusive range for the trial control.
    #[arg(long, action = clap::ArgAction::Set, num_args=3,value_names=["A|B|START|R|X|Y","FIRST","LAST"],requires="trial")]
    clear: Vec<String>,
}

fn game(catalog: &Catalog, image: &Cartridge, archive: &str, movie: &[u8]) -> Result<()> {
    let matched = catalog.association(image, &sha1(&image.bytes))?;
    ensure!(
        matched.is_some_and(|row| row["result"] == "direct"
            && row["dump_status"] == "verified"
            && row["archive_id"] == archive),
        "expected direct verified DAT {archive}"
    );
    let rom = &image.bytes;
    // Header metadata can veto an association. It cannot establish one.
    ensure!(
        movie::text(&movie[196..228]) == movie::text(&rom[32..52])
            && movie[228..232] == rom[16..20]
            && movie[232..234] == [rom[62], 0],
        "M64 title, CRC or country disagrees with game"
    );
    Ok(())
}

fn cleared(samples: &[Word], (field, first, last): (&str, usize, usize)) -> Result<Vec<Word>> {
    const ERROR: &str = "expected A, B, START, R, X or Y and a range within the prefix";
    let (byte, mask) = match field {
        "A" => (0, 0x80),
        "B" => (0, 0x40),
        "START" => (0, 0x10),
        "R" => (1, 0x10),
        "X" => (2, 0xff),
        "Y" => (3, 0xff),
        _ => anyhow::bail!(ERROR),
    };
    ensure!(first <= last && last < samples.len(), ERROR);
    let mut control = samples.to_vec();
    for word in &mut control[first..=last] {
        word[byte] &= !mask;
    }
    ensure!(
        control[first] != samples[first],
        "control must change the first selected sample"
    );
    Ok(control)
}

impl Options {
    fn recipe(&self) -> Result<Option<Recipe<'_>>> {
        if let Some(case) = self.case {
            let recipe = case.recipe();
            ensure!(
                self.sha256.as_deref().is_none_or(|hash| hash == recipe.pin),
                "conflicting case pin"
            );
            return Ok(Some(recipe));
        }
        if self.trial.is_empty() {
            ensure!(self.run.is_empty(), "--run requires --case or --trial");
            return Ok(None);
        }
        const ERROR: &str = "trial needs --sha256, a supported save type and 1..8192 requests";
        let pin = self.sha256.as_deref().context(ERROR)?;
        let save = match self.trial[1].as_str() {
            "none" => None,
            "eeprom4" => Some(("eeprom", 512)),
            "eeprom16" => Some(("eeprom", 2048)),
            "sram" => Some(("sram", 32768)),
            "flashram" => Some(("flashram", 131072)),
            _ => anyhow::bail!(ERROR),
        };
        let requests = self.trial[2]
            .parse()
            .ok()
            .filter(|n| (1..=8192).contains(n))
            .context(ERROR)?;
        let clear = if self.clear.is_empty() {
            None
        } else {
            Some((
                self.clear[0].as_str(),
                self.clear[1].parse()?,
                self.clear[2].parse()?,
            ))
        };
        Ok(Some(Recipe {
            pin,
            archive: &self.trial[0],
            save,
            requests,
            clear,
            expected: None,
        }))
    }

    pub fn run(self) -> Result<ExitCode> {
        let began = Instant::now();
        let recipe = self.recipe()?;
        let pin = recipe.as_ref().map(|r| r.pin).or(self.sha256.as_deref());
        let movie::Movie {
            bytes,
            samples,
            mut information,
        } = movie::inspect(&self.movie, pin)?;
        information["result"] = json!("source_only");
        if self.changes {
            let mut changes = vec![];
            for (i, &[a, b, x, y]) in samples.iter().enumerate() {
                if i == 0 || samples[i] != samples[i - 1] {
                    changes.push(json!([i, format!("0x{a:02x}{b:02x}"), x as i8, y as i8]));
                }
            }
            information["changes"] = Value::Array(changes);
        }
        if !self.run.is_empty() {
            crate::process::interruptible()?;
            let recipe = recipe.unwrap();
            let image = cartridge::read(&self.run[1])?;
            game(&Catalog::load()?, &image, recipe.archive, &bytes)?;
            let game = image.digest;
            drop(image.bytes);
            let control = recipe
                .clear
                .map(|clear| cleared(&samples, clear))
                .transpose()?;
            information["requests"] = json!(recipe.requests);
            information["preparation_seconds"] =
                json!((began.elapsed().as_secs_f64() * 1000.).round_ties_even() / 1000.);
            information["result"] = json!(if recipe.expected.is_some() {
                "inspect_scenes_privately"
            } else {
                "exploratory_only"
            });
            information["runs"] = Trial {
                boot: Boot {
                    game: &game,
                    save: recipe.save,
                    expansion: self.expansion_pak,
                },
                requests: recipe.requests,
                samples: &samples,
                control: control.as_deref(),
                baseline: self.baseline.as_deref(),
                expected: recipe.expected,
                markers: BTreeMap::new(),
                minimum: recipe.clear.map_or(1, |(_, _, last)| last + 1),
                repeats: if recipe.expected.is_some() { 2 } else { 0 },
                timeout: Duration::from_secs(480),
            }
            .run(&self.run)?;
            if let Some((field, first, last)) = recipe.clear {
                information["control"] =
                    json!({"clear":field,"first_sample":first,"last_sample":last});
            }
            if let Some(expected) = recipe.expected {
                information["first_changed_scanout"] = json!(expected.scanout);
            }
        }
        json_report(&information)?;
        Ok(ExitCode::SUCCESS)
    }
}

#[cfg(test)]
mod tests;
