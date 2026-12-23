// SPDX-License-Identifier: GPL-3.0-or-later

//! State files of `cartridge run`: `--state-out REQUEST=FILE` writes the
//! session's state before a request, and `--state FILE` starts a run there.
//!
//! A file is two lines of text and then the bytes of
//! [`CartridgeSnapshot::to_bytes`]:
//!
//! ```text
//! pinch64-cartridge-state 1
//! request 180
//! ```
//!
//! `request` is the request the state was taken before, counted from the
//! first request of the run that wrote it. The snapshot bytes name the
//! cartridge and bind the core build, the launch hardware, the cheats and
//! whether a renderer was attached, so the header repeats none of that.
//! Values inside the machine state are trusted to come from this build's
//! encoder: load only files this build wrote.

use pinch64_host::{CartridgeSession, CartridgeSnapshot, RestoreError, sha256_hex};
use std::path::{Path, PathBuf};

/// The name on the first line of a state file.
const TAG: &str = "pinch64-cartridge-state";
/// The layout after the name. Change it with the header's lines; the
/// snapshot bytes carry their own tag.
const VERSION: u32 = 1;
/// A state holds all of RDRAM, and the sectors and blocks the guest wrote
/// to an SD card or disk. Larger states are not written, so every file
/// written can be read.
const STATE_LIMIT: u64 = 64 * 1024 * 1024;

#[derive(clap::Args)]
pub struct StateOptions {
    /// Start from a --state-out FILE instead of from boot: boot the same
    /// image with the same memory, save, Pak and --render choices, restore
    /// the state and go on at the request it was written before. --fields,
    /// --input fields and every reported request still count from the
    /// first request of the run that wrote it, so the same --input and
    /// --fields give the fields an uninterrupted run would. The report
    /// covers only the requests this run performs. Load only your own
    /// files: the state is trusted, and bound to this build. Excludes
    /// options that describe a run from its first request or keep their
    /// own place in it.
    #[arg(long, value_name = "FILE", conflicts_with_all = [
        "movie", "movie_out", "poll_input", "verify_trace", "input_digest", "voice_unit",
        "snap_station", "pak_change", "disk_change", "code_record",
    ])]
    state: Option<PathBuf>,
    /// Before request REQUEST, counted from 0 like script fields, write the
    /// session's state to this new file, for a later run's --state.
    /// Repeatable, once per request; REQUEST must be less than --fields.
    /// The file holds all of guest memory, so keep one made from a private
    /// game private. A state that cannot be taken or written, or whose
    /// request the run does not reach, fails the run.
    #[arg(long, value_name = "REQUEST=FILE", value_parser = planned_state)]
    state_out: Vec<(u32, PathBuf)>,
}

fn planned_state(text: &str) -> Result<(u32, PathBuf), String> {
    let (request, file) = text.split_once('=').ok_or("expected REQUEST=FILE")?;
    let request = decimal(request).ok_or("expected a request number from 0")?;
    if file.is_empty() {
        return Err("expected a file after REQUEST=".into());
    }
    Ok((request, file.into()))
}

/// Unsigned decimal digits, as the header writes them.
fn decimal(text: &str) -> Option<u32> {
    (!text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

impl StateOptions {
    /// The file a run only reads, for the output alias check.
    pub fn input(&self) -> Option<(&'static str, &Path)> {
        self.state.as_deref().map(|path| ("--state", path))
    }

    /// The files a run writes, for the output alias check.
    pub fn outputs(&self) -> impl Iterator<Item = (&'static str, &Path)> {
        self.state_out
            .iter()
            .map(|(_, path)| ("--state-out", path.as_path()))
    }

    /// Refuse an output that exists: a state file is always a new file.
    pub fn check_outputs(&self) -> Result<(), String> {
        match self
            .state_out
            .iter()
            .find(|(_, path)| path.symlink_metadata().is_ok())
        {
            Some((_, path)) => Err(format!(
                "--state-out: {} already exists; name a new file",
                path.display()
            )),
            None => Ok(()),
        }
    }

    /// Read the `--state` file, if any, for a run of `requests` requests.
    /// Nothing is restored yet.
    pub fn read(&self, requests: u32) -> Result<Option<Resume>, String> {
        self.state
            .as_deref()
            .map(|path| Resume::read(path, requests))
            .transpose()
    }

    /// The states to write in a run of requests `first..requests`.
    pub fn plan(&self, first: u32, requests: u32) -> Result<StateOuts<'_>, String> {
        let mut planned: Vec<_> = self
            .state_out
            .iter()
            .map(|(request, path)| (*request, path.as_path()))
            .collect();
        planned.sort_by_key(|&(request, _)| request);
        if let Some(pair) = planned.windows(2).find(|pair| pair[0].0 == pair[1].0) {
            return Err(format!("--state-out: request {} is given twice", pair[0].0));
        }
        if planned
            .last()
            .is_some_and(|&(request, _)| request >= requests)
        {
            return Err("--state-out request numbers must be less than the request count".into());
        }
        if let Some(&(request, _)) = planned.first().filter(|&&(request, _)| request < first) {
            return Err(format!(
                "--state-out: request {request} is before request {first}, where --state starts this run"
            ));
        }
        Ok(StateOuts {
            entries: planned
                .into_iter()
                .map(|(before_request, path)| Entry {
                    before_request,
                    path,
                    outcome: None,
                })
                .collect(),
        })
    }
}

/// The two header lines of a state taken before `request`.
fn header(request: u32) -> String {
    format!("{TAG} {VERSION}\nrequest {request}\n")
}

/// Split a state file into the request it was taken before and its
/// snapshot bytes.
fn parse(bytes: &[u8]) -> Result<(u32, &[u8]), String> {
    let invalid = || String::from("not a Pinch64 cartridge state file");
    fn line(bytes: &[u8]) -> Option<(&str, &[u8])> {
        let end = bytes.iter().position(|&byte| byte == b'\n')?;
        Some((std::str::from_utf8(&bytes[..end]).ok()?, &bytes[end + 1..]))
    }
    let (version, rest) = line(bytes)
        .and_then(|(first, rest)| Some((first.strip_prefix(TAG)?.strip_prefix(' ')?, rest)))
        .ok_or_else(invalid)?;
    match decimal(version) {
        Some(VERSION) => {}
        Some(other) => {
            return Err(format!(
                "state file version {other}, but this build reads version {VERSION}"
            ));
        }
        None => return Err(invalid()),
    }
    line(rest)
        .and_then(|(second, rest)| Some((decimal(second.strip_prefix("request ")?)?, rest)))
        .ok_or_else(invalid)
}

/// What the report says of one state file.
#[derive(serde::Serialize)]
pub struct StateFile {
    before_request: u32,
    /// The size and SHA-256 of the whole file, header included.
    bytes: usize,
    sha256: String,
}

impl StateFile {
    pub fn text(&self) -> String {
        format!(
            "before request {} {} bytes SHA-256 {}",
            self.before_request, self.bytes, self.sha256
        )
    }
}

/// A `--state` file that was read and not yet restored.
pub struct Resume {
    label: String,
    file: Vec<u8>,
    report: StateFile,
}

impl Resume {
    fn read(path: &Path, requests: u32) -> Result<Self, String> {
        let label = format!("--state {}", path.display());
        let file = crate::case::read_bounded(path, STATE_LIMIT, "--state")
            .map_err(|error| error.to_string())?;
        let (before_request, _) = parse(&file).map_err(|error| format!("{label}: {error}"))?;
        if before_request >= requests {
            return Err(format!(
                "{label}: the state is of a run before its request {before_request}, so --fields must be greater than {before_request}"
            ));
        }
        let report = StateFile {
            before_request,
            bytes: file.len(),
            sha256: sha256_hex(&file),
        };
        Ok(Self {
            label,
            file,
            report,
        })
    }

    /// The request the run goes on at.
    pub fn request(&self) -> u32 {
        self.report.before_request
    }

    /// Restore the state into `session`, booted and with its renderer
    /// attached as for the run that wrote the file, and report the file.
    /// A refusal leaves the session as booted.
    pub fn restore(self, session: &mut CartridgeSession) -> Result<StateFile, String> {
        let (_, snapshot) = parse(&self.file).expect("parsed when read");
        let rendering = session.renderer_attached();
        CartridgeSnapshot::from_bytes(snapshot, session)
            .and_then(|snapshot| session.restore_owned(snapshot))
            .map_err(|error| {
                let hint = match error {
                    RestoreError::OtherRenderer if rendering => {
                        ": the state was written without --render, so omit it"
                    }
                    RestoreError::OtherRenderer => {
                        ": the state was written with --render, so add it"
                    }
                    RestoreError::OtherHardware => {
                        ": use the --expansion-pak, --buffered-eeprom, --is-viewer, --sd-card and 64DD choices it was written with"
                    }
                    _ => "",
                };
                format!("{}: {error}{hint}", self.label)
            })?;
        Ok(self.report)
    }
}

/// One planned `--state-out` file and what became of it.
struct Entry<'a> {
    before_request: u32,
    path: &'a Path,
    /// `None` until the run reaches the request.
    outcome: Option<Result<StateFile, String>>,
}

/// The `--state-out` files of a run, in request order.
pub struct StateOuts<'a> {
    entries: Vec<Entry<'a>>,
}

impl StateOuts<'_> {
    /// Write the state planned before `request`, if any, from a session
    /// between requests. Returns false when it could not be taken or
    /// written: the run stops there, before the request.
    pub fn write_before(&mut self, session: &CartridgeSession, request: u32) -> bool {
        let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.before_request == request)
        else {
            return true;
        };
        let outcome = write(session, request, entry.path);
        let written = outcome.is_ok();
        entry.outcome = Some(outcome);
        written
    }

    /// Whether the run asked for any state file.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Why the run fails, once for each state that was not written.
    pub fn problems(&self) -> impl Iterator<Item = String> {
        self.entries.iter().filter_map(|entry| {
            let reason = match &entry.outcome {
                Some(Ok(_)) => return None,
                Some(Err(reason)) => reason.clone(),
                None => format!("the run stopped before request {}", entry.before_request),
            };
            Some(format!(
                "--state-out {}={}: {reason}",
                entry.before_request,
                entry.path.display()
            ))
        })
    }

    /// One `State file` line for each planned file.
    pub fn lines(&self) -> impl Iterator<Item = String> {
        self.entries.iter().map(|entry| match &entry.outcome {
            Some(Ok(file)) => format!("State file written {}", file.text()),
            Some(Err(_)) => format!(
                "State file not written before request {}",
                entry.before_request
            ),
            None => format!(
                "State file not reached before request {}",
                entry.before_request
            ),
        })
    }

    /// The report's `states`: each planned file with its `status`, and
    /// `bytes` and `sha256` once written.
    pub fn json(&self) -> serde_json::Value {
        self.entries
            .iter()
            .map(|entry| match &entry.outcome {
                Some(Ok(file)) => {
                    let mut report = serde_json::json!(file);
                    report["status"] = "written".into();
                    report
                }
                Some(Err(_)) => serde_json::json!({
                    "before_request": entry.before_request, "status": "failed",
                }),
                None => serde_json::json!({
                    "before_request": entry.before_request, "status": "not_reached",
                }),
            })
            .collect()
    }
}

/// Write the state of `session`, which is before `request`, to the new
/// private file `path`.
fn write(session: &CartridgeSession, request: u32, path: &Path) -> Result<StateFile, String> {
    // Not expected between the requests of a run: a halt ends the run, and
    // a renderer publishes a request's output within it. If it happens, the
    // run fails here instead of taking the state at another request.
    let snapshot = session
        .snapshot()
        .ok_or("no state can be taken here: RDP output is pending or the renderer stopped")?;
    let mut file = header(request).into_bytes();
    file.extend(snapshot.to_bytes());
    drop(snapshot);
    if file.len() as u64 > STATE_LIMIT {
        return Err(format!(
            "the state is {} bytes, more than the {STATE_LIMIT} that --state reads",
            file.len()
        ));
    }
    super::write_new_private(path, &file).map_err(|error| error.to_string())?;
    Ok(StateFile {
        before_request: request,
        bytes: file.len(),
        sha256: sha256_hex(&file),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_header_names_the_request_before_the_snapshot_bytes() {
        let mut file = header(180).into_bytes();
        assert_eq!(file, b"pinch64-cartridge-state 1\nrequest 180\n");
        file.extend(b"snapshot\nbytes\0");
        assert_eq!(parse(&file), Ok((180, &b"snapshot\nbytes\0"[..])));
        assert_eq!(parse(header(0).as_bytes()), Ok((0, &[][..])));
        assert_eq!(parse(header(u32::MAX).as_bytes()), Ok((u32::MAX, &[][..])));
    }

    #[test]
    fn other_files_and_versions_are_refused() {
        let not_state = Err(String::from("not a Pinch64 cartridge state file"));
        for file in [
            &b""[..],
            b"pinch64-cartridge-state 1",
            b"pinch64-cartridge-state 1\n",
            b"pinch64-cartridge-state 1\nrequest 3",
            b"pinch64-cartridge-state 1\nrequest\n",
            b"pinch64-cartridge-state 1\nrequest -3\n",
            b"pinch64-cartridge-state 1\nrequest +3\n",
            b"pinch64-cartridge-state 1\nrequest 4294967296\n",
            b"pinch64-cartridge-state 1\nrequests 3\n",
            b"pinch64-cartridge-state 1\r\nrequest 3\n",
            b"pinch64-cartridge-state\nrequest 3\n",
            b"pinch64-cartridge-state one\nrequest 3\n",
            b"pinch64-cartridge-states 1\nrequest 3\n",
            b"pinch64-session-recovery 1\nrequests 3\n",
            b"pinch64/cartridge-snapshot/v5\0",
            b"\xff\xfe\nrequest 3\n",
        ] {
            assert_eq!(
                parse(file),
                not_state,
                "{:?}",
                String::from_utf8_lossy(file)
            );
        }
        assert_eq!(
            parse(b"pinch64-cartridge-state 2\nrequest 3\n"),
            Err(String::from(
                "state file version 2, but this build reads version 1"
            ))
        );
    }

    #[test]
    fn a_planned_state_names_its_request_and_file() {
        assert_eq!(planned_state("3=a.state"), Ok((3, "a.state".into())));
        assert_eq!(planned_state("0=dir/b=c"), Ok((0, "dir/b=c".into())));
        for text in [
            "a.state",
            "=a.state",
            "-1=a.state",
            "+1=a.state",
            "x=a",
            "3=",
        ] {
            assert!(planned_state(text).is_err(), "{text:?}");
        }
    }
}
