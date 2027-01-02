// SPDX-License-Identifier: GPL-3.0-or-later

//! State files of `cartridge run`: `--state-out REQUEST=FILE` writes the
//! session's state before a request, and `--state FILE` starts a run there.
//!
//! A file is four lines of text and then the bytes of
//! [`CartridgeSnapshot::to_bytes`]:
//!
//! ```text
//! pinch64-cartridge-state 1
//! sha256 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08
//! request 180
//! render-scale 1
//! ```
//!
//! `sha256` covers every byte after its own line, so the two lines below it
//! cannot be changed apart from the machine state they describe. `request`
//! is the request the state was taken before, counted from the first
//! request of the run that wrote it. `render-scale` is the `--render-scale`
//! of that run, or `none` without `--render`: the snapshot bytes say only
//! whether a renderer was attached. They also name the cartridge and bind
//! the core build, the launch hardware, the port accessories and the
//! cheats, so the header repeats none of that. The digest guards against
//! accidents, not against an author who recomputes it, and the values
//! inside the machine state are trusted to come from this build's encoder:
//! load only files this build wrote.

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
    /// own place in it. With --movie-out the movie binds this file by
    /// digest. Supply it separately with --movie to verify the continuation.
    /// --roundtrip-after and --retire-from must
    /// name a request this run performs.
    #[arg(long, value_name = "FILE", conflicts_with_all = [
        "poll_input", "verify_trace", "input_digest", "voice_unit",
        "snap_station", "pak_change", "disk_change", "code_record",
    ])]
    state: Option<PathBuf>,
    /// Before request REQUEST, counted from 0 like script fields, write the
    /// session's state to this new file, for a later run's --state.
    /// Repeatable, once per request; REQUEST must be less than --fields.
    /// The file holds all of guest memory, so keep one made from a private
    /// game private. A state that cannot be taken or written, or whose
    /// request the run does not reach, fails the run. Excludes what no
    /// --state run can go on with: a Voice Recognition Unit, the Snap
    /// Station and --poll-input.
    #[arg(long, value_name = "REQUEST=FILE", value_parser = planned_state,
          conflicts_with_all = ["voice_unit", "snap_station", "poll_input"])]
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

    /// Refuse an output that exists, or whose directory does not: a state
    /// file is always a new file, and the run should not find out in its
    /// middle that it cannot be created.
    pub fn check_outputs(&self) -> Result<(), String> {
        for (_, path) in &self.state_out {
            if path.symlink_metadata().is_ok() {
                return Err(format!(
                    "--state-out: {} already exists; name a new file",
                    path.display()
                ));
            }
            let parent = match path.parent() {
                Some(parent) if !parent.as_os_str().is_empty() => parent,
                _ => Path::new("."),
            };
            if !parent.is_dir() {
                return Err(format!(
                    "--state-out {}: {} is not an existing directory",
                    path.display(),
                    parent.display()
                ));
            }
        }
        Ok(())
    }

    /// Read the `--state` file, if any, for a run of `requests` requests
    /// that renders at `scale`, or not at all. Nothing is restored yet.
    pub fn read(&self, requests: u32, scale: Option<u32>) -> Result<Option<Resume>, String> {
        self.state
            .as_deref()
            .map(|path| Resume::read(path, requests, scale))
            .transpose()
    }

    /// The states to write in a run of requests `first..requests` that
    /// renders at `scale`, or not at all.
    pub fn plan(
        &self,
        first: u32,
        requests: u32,
        scale: Option<u32>,
    ) -> Result<StateOuts<'_>, String> {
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
            scale,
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

/// What a state file says before its snapshot bytes.
#[derive(Debug, Eq, PartialEq)]
struct Header {
    /// The request the state was taken before.
    request: u32,
    /// The `--render-scale` of the run that wrote it, if it rendered.
    scale: Option<u32>,
}

/// A whole state file: the header of `header` and then `snapshot`.
fn encode(header: &Header, snapshot: &[u8]) -> Vec<u8> {
    let scale = header
        .scale
        .map_or_else(|| String::from("none"), |scale| scale.to_string());
    let mut covered = format!("request {}\nrender-scale {scale}\n", header.request).into_bytes();
    covered.extend_from_slice(snapshot);
    let mut file = format!("{TAG} {VERSION}\nsha256 {}\n", sha256_hex(&covered)).into_bytes();
    file.append(&mut covered);
    file
}

/// Split a state file into its header and its snapshot bytes.
fn parse(bytes: &[u8]) -> Result<(Header, &[u8]), String> {
    fn line(bytes: &[u8]) -> Option<(&str, &[u8])> {
        let end = bytes.iter().position(|&byte| byte == b'\n')?;
        Some((std::str::from_utf8(&bytes[..end]).ok()?, &bytes[end + 1..]))
    }
    let invalid = || String::from("not a Pinch64 cartridge state file");
    // A first line that is cut short is no state file either: nothing of it
    // can be told from another file that starts the same way.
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
    let damaged = || String::from("the state file is damaged or was cut short");
    let (sha256, covered) = line(rest)
        .and_then(|(second, rest)| Some((second.strip_prefix("sha256 ")?, rest)))
        .ok_or_else(damaged)?;
    if sha256 != sha256_hex(covered) {
        return Err(damaged());
    }
    // This build's encoder wrote what the digest covers, or someone who
    // recomputed it did.
    let (request, rest) = line(covered)
        .and_then(|(third, rest)| Some((decimal(third.strip_prefix("request ")?)?, rest)))
        .ok_or_else(damaged)?;
    let (scale, snapshot) = line(rest)
        .and_then(|(fourth, rest)| {
            let scale = match fourth.strip_prefix("render-scale ")? {
                "none" => None,
                scale => Some(decimal(scale)?),
            };
            Some((scale, rest))
        })
        .ok_or_else(damaged)?;
    // The machine state follows the header at once. A further line of the
    // header's kind is one this build does not write: say so here, before
    // the machine state's decoder takes it for another build's bytes.
    if let Some(extra) = header_line(snapshot) {
        return Err(format!(
            "the state file's header has a line this build does not read, `{extra}`, after `render-scale`"
        ));
    }
    Ok((Header { request, scale }, snapshot))
}

/// The first line of `bytes`, if it reads as a header line: a name of
/// lowercase letters and hyphens, a space and a value. The machine state's
/// own tag does not: it has no space before its first byte that is neither
/// a letter nor a hyphen.
fn header_line(bytes: &[u8]) -> Option<&str> {
    let end = bytes.iter().position(|&byte| byte == b'\n')?;
    let line = std::str::from_utf8(&bytes[..end]).ok()?;
    let (name, _) = line.split_once(' ')?;
    let named = !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte == b'-');
    named.then_some(line)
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
    fn read(path: &Path, requests: u32, scale: Option<u32>) -> Result<Self, String> {
        let label = format!("--state {}", path.display());
        let file = crate::case::read_bounded(path, STATE_LIMIT, "--state")
            .map_err(|error| error.to_string())?;
        let (header, _) = parse(&file).map_err(|error| format!("{label}: {error}"))?;
        let before_request = header.request;
        if before_request >= requests {
            return Err(format!(
                "{label}: the state was written before request {before_request}, which a run of {requests} requests does not reach; give the --fields of the run that wrote it, or more"
            ));
        }
        // Whether both render at all is the snapshot's to refuse, at the
        // restore.
        if let (Some(written), Some(scale)) = (header.scale, scale)
            && written != scale
        {
            return Err(format!(
                "{label}: the state was written with --render-scale {written}, so use it"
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

    pub fn checkpoint(&self) -> pinch64_host::movie::Checkpoint {
        pinch64_host::movie::Checkpoint {
            request: self.request(),
            sha256: self.report.sha256.clone(),
        }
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
                        ": use the --expansion-pak, --buffered-eeprom, --save-chip, --tv, --is-viewer, --sd-card and 64DD choices it was written with"
                    }
                    RestoreError::OtherAccessories => {
                        ": that includes a mouse and any other accessory in a controller port"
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
    /// The run's `--render-scale`, if it renders, for each file's header.
    scale: Option<u32>,
    entries: Vec<Entry<'a>>,
}

impl StateOuts<'_> {
    /// Write the state planned before `request`, if any, from a session
    /// between requests. Returns false when it could not be taken or
    /// written: the run stops there, before the request.
    pub fn write_before(&mut self, session: &mut CartridgeSession, request: u32) -> bool {
        let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.before_request == request)
        else {
            return true;
        };
        let header = Header {
            request,
            scale: self.scale,
        };
        let outcome = write(session, &header, entry.path);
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

/// Write the state of `session`, with `header`, to the new private file
/// `path`.
fn write(
    session: &mut CartridgeSession,
    header: &Header,
    path: &Path,
) -> Result<StateFile, String> {
    // Not expected between the requests of a run: a halt ends the run, and
    // a renderer publishes a request's output within it. If it happens, the
    // run fails here instead of taking the state at another request.
    let snapshot = session
        .snapshot()
        .ok_or("no state can be taken here: RDP output is pending or the renderer stopped")?;
    let file = encode(header, &snapshot.to_bytes());
    drop(snapshot);
    if file.len() as u64 > STATE_LIMIT {
        return Err(format!(
            "the state is {} bytes, more than the {STATE_LIMIT} that --state reads",
            file.len()
        ));
    }
    super::write_new_private(path, &file).map_err(|error| error.to_string())?;
    Ok(StateFile {
        before_request: header.request,
        bytes: file.len(),
        sha256: sha256_hex(&file),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SHA-256 of `request 180\nrender-scale 2\nsnapshot\nbytes\0`, from
    /// `printf 'request 180\nrender-scale 2\nsnapshot\nbytes\0' | sha256sum`.
    const DIGEST: &str = "2e313ffb63e326e6a5dd3d5c129545efbf20e60133060bb5983040918564091d";

    fn rendered(request: u32) -> Header {
        Header {
            request,
            scale: Some(2),
        }
    }

    #[test]
    fn a_header_binds_the_request_and_scale_to_the_snapshot_bytes() {
        let file = encode(&rendered(180), b"snapshot\nbytes\0");
        let expected = format!(
            "pinch64-cartridge-state 1\nsha256 {DIGEST}\nrequest 180\nrender-scale 2\nsnapshot\nbytes\0"
        );
        assert_eq!(file, expected.as_bytes());
        assert_eq!(parse(&file), Ok((rendered(180), &b"snapshot\nbytes\0"[..])));
        for header in [
            Header {
                request: 0,
                scale: None,
            },
            Header {
                request: u32::MAX,
                scale: Some(1),
            },
        ] {
            let file = encode(&header, b"");
            assert_eq!(parse(&file), Ok((header, &[][..])));
        }
    }

    #[test]
    fn a_changed_or_cut_file_is_refused() {
        let damaged = Err(String::from("the state file is damaged or was cut short"));
        let file = encode(&rendered(2), b"snapshot bytes");
        let text = String::from_utf8(file.clone()).unwrap();
        // Another request or scale for the same machine state.
        for (from, to) in [
            ("request 2\n", "request 5\n"),
            ("render-scale 2\n", "render-scale 1\n"),
            ("render-scale 2\n", "render-scale none\n"),
            ("snapshot bytes", "snapshot bytez"),
            ("snapshot bytes", "snapshot bytes\0"),
            ("render-scale 2\n", "render-scale 2\n\n"),
        ] {
            assert!(text.contains(from));
            assert_eq!(parse(text.replace(from, to).as_bytes()), damaged, "{to:?}");
        }
        // Every proper prefix that keeps the first line.
        let first = text.find('\n').unwrap() + 1;
        for length in first..file.len() {
            assert_eq!(parse(&file[..length]), damaged, "{length} bytes");
        }
        // A digest that holds, over lines this build does not write.
        for covered in [
            &b""[..],
            b"request 2\n",
            b"request 2\nrender-scale\n",
            b"request 2\nrender-scale 0x2\n",
            b"request -2\nrender-scale 2\n",
            b"request 4294967296\nrender-scale 2\n",
            b"requests 2\nrender-scale 2\n",
            b"render-scale 2\nrequest 2\n",
            b"request 2\r\nrender-scale 2\n",
        ] {
            let mut file = format!("{TAG} 1\nsha256 {}\n", sha256_hex(covered)).into_bytes();
            file.extend_from_slice(covered);
            assert_eq!(
                parse(&file),
                damaged,
                "{:?}",
                String::from_utf8_lossy(covered)
            );
        }
    }

    #[test]
    fn a_further_header_line_is_named_and_not_taken_for_machine_state() {
        // A digest that holds, over a header with a line too many.
        for extra in [
            "render-scale 1",
            "render-scale 2",
            "request 2",
            "cheats none",
            "x ",
        ] {
            let covered = format!("request 2\nrender-scale 2\n{extra}\nsnapshot bytes");
            let mut file = format!("{TAG} 1\nsha256 {}\n", sha256_hex(covered.as_bytes()));
            file.push_str(&covered);
            assert_eq!(
                parse(file.as_bytes()),
                Err(format!(
                    "the state file's header has a line this build does not read, `{extra}`, after `render-scale`"
                )),
                "{extra:?}"
            );
        }
        // Machine state is not a header line, whatever its first bytes.
        for snapshot in [
            &b"pinch64/cartridge-snapshot/v5\0 and more\n"[..],
            b"snapshot\nbytes\0",
            b"snapshot bytes",
            b"Snapshot bytes\n",
            b"render-scale\n",
            b" 2\n",
            b"render_scale 2\n",
            b"\xff\xfe 2\n",
            b"",
        ] {
            let file = encode(&rendered(2), snapshot);
            assert_eq!(
                parse(&file),
                Ok((rendered(2), snapshot)),
                "{:?}",
                String::from_utf8_lossy(snapshot)
            );
        }
    }

    #[test]
    fn other_files_and_versions_are_refused() {
        let not_state = Err(String::from("not a Pinch64 cartridge state file"));
        for file in [
            &b""[..],
            b"pinch64-cartridge-state 1",
            b"pinch64-cartridge-state 1\r\nsha256 0\n",
            b"pinch64-cartridge-state\nrequest 3\n",
            b"pinch64-cartridge-state one\nrequest 3\n",
            b"pinch64-cartridge-state +1\nrequest 3\n",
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
        // The version is read before anything it may have changed.
        assert_eq!(
            parse(b"pinch64-cartridge-state 2\nanything"),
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
