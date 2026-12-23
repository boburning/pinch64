// SPDX-License-Identifier: GPL-3.0-or-later

//! Pictures of chosen requests of `cartridge run` (`--shots` with
//! `--shot-fields`) and a per-field measure of how much the picture changed
//! (`--picture-stats`). Both read the field's scan-out after its request
//! and nothing of the guest.

use super::Scanout;
use super::picture::{Grid, Signature};
use std::path::{Path, PathBuf};

#[derive(clap::Args)]
pub struct PictureOptions {
    /// Write the picture of each request that --shot-fields selects to this
    /// existing directory as `field-NNNNNN.ppm`, a binary PPM (P6) whose
    /// pixel bytes are exactly those the field's digest covers. NNNNNN is
    /// the request number, counted from 0 like script fields. A request
    /// that scans out no picture has no file. Files are new: an existing
    /// one stops the run after that request and fails it. The directory
    /// must hold no other output of the run, such as --scanout or
    /// --state-out: name those elsewhere.
    #[arg(long, value_name = "DIR", requires_all = ["render", "shot_fields"])]
    shots: Option<PathBuf>,
    /// The requests --shots writes: a comma list of N, A..B (from A up to
    /// but not B), A..B:STEP (every STEP from A) and every:STEP (0, STEP,
    /// twice STEP and so on), such as `0,60..120:10,every:300`.
    #[arg(long, value_name = "SPEC", requires = "shots")]
    shot_fields: Option<ShotFields>,
    /// Report each picture's brightness and how far it is from the picture
    /// before it: `picture` with `luma` and `delta` in each JSON field that
    /// has a scan-out, and the same on the text field line. A delta of 0 is
    /// a still screen at the 32 by 24 cells that are compared.
    #[arg(long, requires = "render")]
    picture_stats: bool,
}

impl PictureOptions {
    /// Check before the run that pictures can be written, and that none of
    /// the run's other `outputs` is a file in their directory: several of
    /// those writers replace a file, and a replaced picture would still be
    /// listed with the signature of the one first written.
    pub fn check_outputs(&self, outputs: &[(&str, &Path)]) -> Result<(), String> {
        let Some(dir) = &self.shots else {
            return Ok(());
        };
        let refused = || format!("--shots {}: not an existing directory", dir.display());
        if !dir.is_dir() {
            return Err(refused());
        }
        let shots = dir.canonicalize().map_err(|_| refused())?;
        for &(flag, path) in outputs {
            if directories_of(path).any(|directory| directory == shots) {
                return Err(format!(
                    "--shots {}: {flag} names {} in that directory; pictures need a directory of their own",
                    dir.display(),
                    path.display()
                ));
            }
        }
        Ok(())
    }

    /// The run's picture observer.
    pub fn start(&self) -> Pictures<'_> {
        Pictures {
            shots: self.shots.as_deref().zip(self.shot_fields.as_ref()),
            stats: self.picture_stats,
            previous: None,
            written: Vec::new(),
            problem: None,
        }
    }
}

/// The resolved directories that hold the file `output` names: of the name
/// itself, and of the file a link there leads to. A directory that does
/// not exist holds nothing that could be replaced.
fn directories_of(output: &Path) -> impl Iterator<Item = PathBuf> {
    let named = match output.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let linked = output.canonicalize().ok();
    [
        named.canonicalize().ok(),
        linked.and_then(|file| Some(file.parent()?.to_owned())),
    ]
    .into_iter()
    .flatten()
}

/// Part of a `--shot-fields` list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Selection {
    /// `N`.
    One(u32),
    /// `A..B` or `A..B:STEP`: every `step` from `start`, below `end`.
    Range { start: u32, end: u32, step: u32 },
    /// `every:STEP`: the multiples of `step`.
    Every(u32),
}

/// The requests that `--shot-fields` selects.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShotFields(Vec<Selection>);

impl ShotFields {
    /// Whether the picture of `request`, counted from 0, is wanted.
    pub fn selects(&self, request: u32) -> bool {
        self.0.iter().any(|selection| match *selection {
            Selection::One(one) => request == one,
            Selection::Range { start, end, step } => {
                (start..end).contains(&request) && (request - start).is_multiple_of(step)
            }
            Selection::Every(step) => request.is_multiple_of(step),
        })
    }
}

impl std::str::FromStr for ShotFields {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        // Digits only: `parse` alone would also take a sign.
        let number = |text: &str, what: &str| -> Result<u32, String> {
            (!text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()))
                .then(|| text.parse().ok())
                .flatten()
                .ok_or_else(|| format!("{text:?} is not {what}"))
        };
        let step = |text: &str| match number(text, "a step")? {
            0 => Err(String::from("a step must be at least 1")),
            step => Ok(step),
        };
        let selection = |part: &str| -> Result<Selection, String> {
            if let Some(every) = part.strip_prefix("every:") {
                return step(every).map(Selection::Every);
            }
            let Some((start, rest)) = part.split_once("..") else {
                return number(part, "a request number, A..B, A..B:STEP or every:STEP")
                    .map(Selection::One);
            };
            let (end, step) = match rest.split_once(':') {
                Some((end, every)) => (end, step(every)?),
                None => (rest, 1),
            };
            let (start, end) = (
                number(start, "a request number")?,
                number(end, "a request number")?,
            );
            if start >= end {
                return Err(format!("{part:?} selects nothing: A must be below B"));
            }
            Ok(Selection::Range { start, end, step })
        };
        text.split(',')
            .map(selection)
            .collect::<Result<_, _>>()
            .map(Self)
    }
}

/// How bright a field's picture is and how far it is from the one before.
#[derive(serde::Serialize)]
pub struct Stats {
    /// [`Signature::mean_luma`].
    pub luma: u32,
    /// [`Signature::distance`] from the previous picture of the run, or
    /// `None` for its first.
    pub delta: Option<u32>,
}

/// One written picture.
#[derive(serde::Serialize)]
struct Shot {
    request: u32,
    /// The file's name in the `--shots` directory.
    file: String,
    #[serde(serialize_with = "as_text")]
    signature: Signature,
}

fn as_text<S: serde::Serializer>(signature: &Signature, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_str(signature)
}

/// What a run does with each field's picture.
pub struct Pictures<'a> {
    /// Where to write which requests' pictures.
    shots: Option<(&'a Path, &'a ShotFields)>,
    /// Whether fields report [`Stats`].
    stats: bool,
    /// The signature of the last picture seen, for the next delta.
    previous: Option<Signature>,
    written: Vec<Shot>,
    /// The write that failed, which ends the run.
    problem: Option<String>,
}

impl Pictures<'_> {
    /// Take the picture that `request` scanned out, if it did: write it if
    /// it is selected, and return its statistics if they are reported.
    pub(super) fn observe(&mut self, request: u32, picture: Option<&Scanout>) -> Option<Stats> {
        let shot = self
            .shots
            .filter(|(_, fields)| fields.selects(request))
            .map(|(dir, _)| dir);
        if shot.is_none() && !self.stats {
            return None;
        }
        // A picture without pixels has no signature, file or statistics.
        let picture = picture?;
        let signature =
            Signature::of_rgb(Grid::DEFAULT, picture.width, picture.height, &picture.rgb)?;
        if let Some(dir) = shot {
            let file = format!("field-{request:06}.ppm");
            let path = dir.join(&file);
            match super::write_new_private(&path, &ppm(picture)) {
                Ok(()) => self.written.push(Shot {
                    request,
                    file,
                    signature: signature.clone(),
                }),
                Err(error) => self.problem = Some(format!("--shots {}: {error}", path.display())),
            }
        }
        if !self.stats {
            return None;
        }
        let delta = self
            .previous
            .as_ref()
            .and_then(|previous| previous.distance(&signature));
        let luma = signature.mean_luma();
        self.previous = Some(signature);
        Some(Stats { luma, delta })
    }

    /// Whether a picture could not be written, so the run stops.
    pub fn failed(&self) -> bool {
        self.problem.is_some()
    }

    /// Why the run fails, if a picture could not be written.
    pub fn problem(&self) -> Option<String> {
        self.problem.clone()
    }

    /// One `Shot` line for each written picture.
    pub fn lines(&self) -> impl Iterator<Item = String> {
        self.written.iter().map(|shot| {
            format!(
                "Shot request {} {} {}",
                shot.request, shot.file, shot.signature
            )
        })
    }

    /// The report's `shots`, with `--shots`: each written picture's
    /// `request`, `file` name and `signature`.
    pub fn json(&self) -> Option<serde_json::Value> {
        self.shots.map(|_| serde_json::json!(self.written))
    }
}

/// Binary PPM (P6): a header, then exactly the bytes `rgb_sha256` covers,
/// as `--scanout` writes.
fn ppm(picture: &Scanout) -> Vec<u8> {
    let mut ppm = format!("P6\n{} {}\n255\n", picture.width, picture.height).into_bytes();
    ppm.extend_from_slice(&picture.rgb);
    ppm
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selected(spec: &str, below: u32) -> Vec<u32> {
        let fields: ShotFields = spec
            .parse()
            .unwrap_or_else(|error| panic!("{spec}: {error}"));
        (0..below)
            .filter(|&request| fields.selects(request))
            .collect()
    }

    #[test]
    fn a_spec_selects_its_numbers_ranges_and_steps() {
        assert_eq!(selected("7", 20), [7]);
        assert_eq!(selected("0,3,3,19", 20), [0, 3, 19]);
        assert_eq!(selected("4..8", 20), [4, 5, 6, 7]);
        assert_eq!(selected("4..5", 20), [4]);
        assert_eq!(selected("3..12:4", 20), [3, 7, 11]);
        assert_eq!(selected("3..11:4", 20), [3, 7]);
        assert_eq!(selected("every:6", 20), [0, 6, 12, 18]);
        assert_eq!(selected("every:1", 3), [0, 1, 2]);
        assert_eq!(selected("1,every:8,10..14:2", 20), [0, 1, 8, 10, 12, 16]);
        assert!(selected("4294967295", 20).is_empty());
        assert_eq!(
            "0..4294967295:4294967295".parse(),
            Ok(ShotFields(vec![Selection::Range {
                start: 0,
                end: u32::MAX,
                step: u32::MAX
            }]))
        );
    }

    #[test]
    fn a_bad_spec_is_refused() {
        for spec in [
            "",
            ",",
            "1,",
            ",1",
            "1,,2",
            "x",
            "-1",
            "+1",
            " 1",
            "1 ",
            "0x10",
            "4294967296",
            "3..",
            "..3",
            "3...5",
            "5..5",
            "5..3",
            "3-5",
            "3..5:",
            "3..5:0",
            "3..5:x",
            "3..5:1:2",
            "every",
            "every:",
            "every:0",
            "every:-2",
            "every:2..4",
            "Every:2",
            "each:2",
        ] {
            assert!(spec.parse::<ShotFields>().is_err(), "{spec:?}");
        }
    }

    fn solid(value: u8) -> Scanout {
        Scanout {
            width: 64,
            height: 48,
            rgb: vec![value; 3 * 64 * 48],
        }
    }

    #[test]
    fn statistics_compare_each_picture_with_the_one_before() {
        let options = PictureOptions {
            shots: None,
            shot_fields: None,
            picture_stats: true,
        };
        let mut pictures = options.start();
        let stats = |stats: Option<Stats>| stats.map(|stats| (stats.luma, stats.delta));
        assert_eq!(
            stats(pictures.observe(0, Some(&solid(10)))),
            Some((10, None))
        );
        assert_eq!(
            stats(pictures.observe(1, Some(&solid(10)))),
            Some((10, Some(0)))
        );
        // A request without a picture is skipped, not compared.
        assert_eq!(stats(pictures.observe(2, None)), None);
        assert_eq!(
            stats(pictures.observe(3, Some(&solid(12)))),
            Some((12, Some(200)))
        );
        let empty = Scanout {
            width: 0,
            height: 0,
            rgb: Vec::new(),
        };
        assert_eq!(stats(pictures.observe(4, Some(&empty))), None);
        assert_eq!(
            stats(pictures.observe(5, Some(&solid(12)))),
            Some((12, Some(0)))
        );
        assert!(!pictures.failed());
        assert_eq!(pictures.json(), None);
    }

    #[test]
    fn nothing_is_computed_without_an_option() {
        let options = PictureOptions {
            shots: None,
            shot_fields: None,
            picture_stats: false,
        };
        let mut pictures = options.start();
        assert!(pictures.observe(0, Some(&solid(10))).is_none());
        assert!(pictures.previous.is_none());
    }
}
