// SPDX-License-Identifier: GPL-3.0-or-later

//! `pinch64 cartridge run`: boot a cartridge through the host session, run a
//! declared number of VI field requests, and report digests of what the guest
//! produced.
//!
//! The session is the same `pinch64_host::CartridgeSession` the desktop
//! adapter uses, so a digest here describes the canonical machine, not a
//! separate headless model.

mod code_metadata;
#[cfg(feature = "native-cpu")]
mod cpu_interval;
#[cfg(feature = "native-cpu")]
pub use cpu_interval::{CpuInterval, parse_cpu_interval};
mod mouse;
mod paks;
mod picture;
mod poll_input;
pub mod rollback;
#[cfg(feature = "room")]
pub mod room;
mod route;
#[cfg(feature = "native-rsp")]
mod rsp_spans;
mod shots;
mod snap_station;
mod state;
mod verify;
mod voice;
pub use mouse::MouseOptions;
pub use paks::PakOptions;
pub(crate) use paks::{extra_port_file, port_file};
pub use route::RouteOptions;
pub use shots::PictureOptions;
pub use state::StateOptions;
pub use voice::VoiceOptions;
mod objective;
pub use objective::{MemoryObjective, parse_memory_objective};

use crate::result::{hex32, hex64, lower_hex, stop_reason};
use crate::{Format, StartupStage};
use pinch64_core::{AiActivity, ControllerState, PhysicalAddress};
use pinch64_host::script::{Recorder, Script, Start};
use pinch64_host::{
    CartridgeField, CartridgeSession, Halt, InputDigest, LaunchHardware, sha256_hex,
};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// A guest physical range whose bytes are digested after the last request.
#[derive(Clone, Copy, Debug)]
pub struct MemoryRange {
    pub physical: u32,
    pub length: u32,
}

/// Digest work that a player does not do. A research build leaves it out of
/// the CPU time it reports for a field.
fn outside_measurement<T>(work: impl FnOnce() -> T) -> T {
    #[cfg(feature = "hybrid")]
    return pinch64_hybrid::unmeasured(work);
    #[cfg(not(feature = "hybrid"))]
    work()
}

fn number(text: &str) -> Option<u32> {
    if text.starts_with("0x") {
        // At most eight digits, so the value fits.
        crate::case::parse_hex(text, 8).map(|value| value as u32)
    } else if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
        text.parse().ok()
    } else {
        None
    }
}

pub fn parse_length(length: &str) -> Result<u32, String> {
    number(length)
        .filter(|&length| length > 0)
        .ok_or_else(|| format!("invalid length {length:?}: expected a positive count"))
}

/// Parse `PHYSICAL:LENGTH`. Each is the repository's `0x` hexadecimal form
/// (as in case manifests) or unsigned decimal digits.
pub fn parse_memory_range(text: &str) -> Result<MemoryRange, String> {
    let (physical, length) = text
        .split_once(':')
        .ok_or_else(|| String::from("expected PHYSICAL:LENGTH"))?;
    let physical =
        number(physical).ok_or_else(|| format!("invalid physical address {physical:?}"))?;
    let length = parse_length(length)?;
    if u64::from(physical) + u64::from(length) > 1 << 32 {
        return Err(String::from(
            "the range ends past the 32-bit physical space",
        ));
    }
    Ok(MemoryRange { physical, length })
}

pub struct RunOptions<'a> {
    pub image: &'a Path,
    /// `image` is a 64DD IPL: boot a console with the drive and no cartridge.
    pub disk_drive: bool,
    /// A 64DD IPL to attach beside the cartridge `image`.
    pub disk_drive_ipl: Option<&'a Path>,
    /// A 64DD disk to insert with `disk_drive` or `disk_drive_ipl`.
    pub disk: Option<&'a Path>,
    /// Where to write the disk in the drive at the end with the guest's
    /// writes applied.
    pub disk_out: Option<&'a Path>,
    /// Disks taken out and inserted between requests.
    pub disk_changes: &'a [crate::disk::PlannedChange],
    /// The request count. `None` takes it from `movie`.
    pub fields: Option<u32>,
    #[cfg(feature = "native-cpu")]
    pub native_cpu: bool,
    #[cfg(feature = "native-cpu")]
    pub require_native_retirement: bool,
    #[cfg(feature = "native-cpu")]
    pub cpu_interval: Option<CpuInterval>,
    #[cfg(feature = "native-cpu")]
    pub cpu_requests: bool,
    #[cfg(feature = "native-rsp")]
    pub rsp_block_stats: bool,
    #[cfg(feature = "native-rsp")]
    pub require_rsp_segment: bool,
    #[cfg(feature = "native-rsp")]
    pub rsp_requests: bool,
    /// Write the word sequences of address-independent RSP plans compiled
    /// on demand to this new file.
    #[cfg(feature = "native-rsp")]
    pub rsp_spans_out: Option<&'a Path>,
    /// Prepare RSP plans for the sequences in these files before the first request.
    #[cfg(feature = "native-rsp")]
    pub rsp_prepare: &'a [PathBuf],
    pub render: bool,
    /// Launch-only rendering scale, 1 or 2. See `pinch64_rdp::RenderScale`.
    pub render_scale: u32,
    /// Whether scanouts add the VI's gamma dither noise where the guest
    /// asks for it. Display only: no state file or movie holds it.
    pub vi_gamma_dither: bool,
    pub rdp_draws: bool,
    pub replay_trace: bool,
    pub roundtrip_after: Option<u32>,
    pub controller_polls: bool,
    pub cpu_exceptions: bool,
    pub ai_activity: bool,
    pub memory: &'a [MemoryRange],
    /// Where to write the bytes of the one `memory` range after the run.
    pub memory_out: Option<&'a Path>,
    pub until_memory: Option<&'a MemoryObjective>,
    pub vi_memory: Option<u32>,
    pub scanout: Option<&'a PathBuf>,
    /// State files to write before requests and one to start from.
    pub states: &'a StateOptions,
    /// Pictures of chosen requests and per-field picture statistics.
    pub pictures: &'a PictureOptions,
    /// A route that supplies the controllers and waits for pictures.
    pub routes: &'a RouteOptions,
    /// The save board's committed bytes at boot.
    pub save: Option<&'a Path>,
    /// Where to write the save board's committed bytes after the run.
    pub save_out: Option<&'a Path>,
    pub paks: &'a PakOptions,
    pub voice: &'a VoiceOptions,
    pub mouse: &'a MouseOptions,
    pub hardware: LaunchHardware,
    /// With an IS-Viewer: stop after the request in which this text appears.
    pub until_output: Option<&'a str>,
    /// A local ELF that names the final PC and the first exception taken.
    pub symbols: Option<&'a Path>,
    /// A per-field controller script for ports 1–4, in the desktop's format.
    pub input: Option<&'a Path>,
    pub poll_input: Option<&'a Path>,
    /// Report the controller states supplied to the requests that run.
    pub input_digest: bool,
    /// A recorded replay trace that each request must match.
    pub verify_trace: Option<&'a Path>,
    /// A movie whose script drives the run and whose rows each request must match.
    pub movie: Option<&'a Path>,
    /// Where to write a movie of this run.
    pub movie_out: Option<&'a Path>,
    /// A raw SD card image for an attached SummerCart64 board.
    pub sd_card: Option<&'a Path>,
    /// A new file for the SD card image with the guest's writes applied.
    pub sd_card_out: Option<&'a Path>,
    /// A GameShark cheat file applied before every field request.
    pub cheats: Option<&'a Path>,
    /// BPS patches applied in order to the cartridge image before boot.
    pub patches: &'a [std::path::PathBuf],
    /// Requests before which the GameShark button is held.
    pub gameshark_presses: &'a [u32],
    /// A new file for the fetched code lines and cartridge loads, as JSON lines.
    pub code_record: Option<&'a Path>,
    /// Name the CPU store behind each recorded word (needs `code_record`).
    pub code_stores: bool,
    /// Capture and replay this PC range (needs `code_stores`).
    pub code_replay: Option<std::ops::Range<u32>>,
    /// A file for the line versions a clean replay reproduced.
    pub code_replay_out: Option<&'a Path>,
    /// A replay file to check this run's fetched lines against (needs
    /// `code_record`).
    pub code_verify: Option<&'a Path>,
    /// A new file for the retired instruction counts and call targets.
    pub retire_record: Option<&'a Path>,
    /// The first request the retire record counts.
    pub retire_from: u32,
    pub format: Format,
}

#[derive(serde::Serialize)]
struct Poll {
    count: u64,
    #[serde(flatten)]
    last: PollReply,
    #[serde(skip_serializing_if = "Option::is_none")]
    first: Option<PollReply>,
}

#[derive(serde::Serialize)]
struct PollReply {
    guest_ticks: u64,
    bytes: Box<[u8]>,
}

impl PollReply {
    fn new((time, bytes): (pinch64_core::GuestTime, &[u8])) -> Self {
        Self {
            guest_ticks: time.ticks(),
            bytes: bytes.into(),
        }
    }
}

#[derive(Default)]
struct Exceptions {
    count: u64,
    first: Option<pinch64_core::ExceptionRegisters>,
}

impl Exceptions {
    fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "count": self.count,
            "first": self.first.map(|regs| serde_json::json!({
                "guest_ticks": regs.time.ticks(),
                "epc": format!("{:016x}", regs.epc.0),
                "cause": regs.cause,
                "fcsr": regs.fcsr,
            })),
        })
    }
}

/// One field request's result. `ticks` is the machine's guest time afterwards.
struct FieldRecord {
    outcome: &'static str,
    ticks: u64,
    scanout: Option<ScanoutDigest>,
    picture: Option<shots::Stats>,
    vi_memory: Option<Box<ViMemory>>,
    exceptions: Option<Box<Exceptions>>,
    polls: Option<Box<[Option<Poll>; 4]>>,
    #[cfg(feature = "rdp")]
    draws: Option<Box<pinch64_host::RdpDraws>>,
    audio: Option<AudioDigest>,
    ai_activity: Option<Box<AiActivity>>,
    replay_trace: Option<String>,
    #[cfg(feature = "native-cpu")]
    native: Option<NativeRequest>,
    #[cfg(feature = "native-rsp")]
    rsp: Option<RspRequest>,
}

/// RSP plans compiled on demand or taken from preparation during one request.
#[cfg(feature = "native-rsp")]
#[derive(serde::Serialize)]
struct RspRequest {
    compiled: u64,
    compilation_ns: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    prepared_used: Option<u64>,
}

/// Native CPU work during one request, the change in the engine's counters.
#[cfg(feature = "native-cpu")]
struct NativeRequest {
    compiled_regions: u64,
    compilation_attempts: u64,
    compilation_ns: u128,
    native_retired: u64,
    reference_retired: u64,
    elapsed_ns: u128,
}

#[cfg(feature = "native-cpu")]
impl NativeRequest {
    fn between(
        before: &pinch64_core::NativeCpuStats,
        after: &pinch64_core::NativeCpuStats,
        elapsed: std::time::Duration,
    ) -> Self {
        Self {
            compiled_regions: after.compiled_regions - before.compiled_regions,
            compilation_attempts: after.compilation_attempts - before.compilation_attempts,
            compilation_ns: after.compilation_ns - before.compilation_ns,
            native_retired: after.retired - before.retired,
            reference_retired: after.reference_retired - before.reference_retired,
            elapsed_ns: elapsed.as_nanos(),
        }
    }
}

impl FieldRecord {
    fn json(&self, index: usize) -> serde_json::Value {
        let mut record = serde_json::json!({
            "index": index + 1,
            "outcome": self.outcome,
            "ticks": self.ticks,
            "scanout": self.scanout.as_ref().map(|scanout| serde_json::json!({
                "capture_stage": "renderer_scanout",
                "width": scanout.width,
                "height": scanout.height,
                "rgb_sha256": scanout.rgb_sha256,
            })),
            "audio": self.audio.as_ref().map(|audio| serde_json::json!({
                "frames": audio.frames,
                "clock_hz": audio.clock_hz,
                "clocks_per_sample": audio.clocks_per_sample,
                "segments": audio.segments.iter().map(|&(frames, clock_hz, clocks_per_sample)| serde_json::json!({
                    "frames": frames,
                    "clock_hz": clock_hz,
                    "clocks_per_sample": clocks_per_sample,
                })).collect::<Vec<_>>(),
                "pcm_sha256": audio.pcm_sha256,
                "incomplete": audio.incomplete,
            })),
        });
        if let Some(picture) = &self.picture {
            record["picture"] = serde_json::json!(picture);
        }
        if let Some(trace) = &self.replay_trace {
            record["replay_trace"] = trace.as_str().into();
        }
        if let Some(exceptions) = &self.exceptions {
            record["cpu_exceptions"] = exceptions.json();
        }
        if let Some(polls) = &self.polls {
            record["polls"] = serde_json::json!(polls);
        }
        if let Some(activity) = &self.ai_activity {
            record["ai_activity"] = serde_json::json!(activity);
        }
        if let Some(vi) = &self.vi_memory {
            record["vi_memory"] = serde_json::json!({
                "registers": vi.registers.map(hex32),
                "physical": hex32(vi.registers[1]),
                "length": vi.length,
                "sha256": vi.sha256,
            });
        }
        #[cfg(feature = "rdp")]
        if let Some(draws) = &self.draws {
            record["rdp_draws"] = draw_report(draws);
        }
        #[cfg(feature = "native-rsp")]
        if let Some(rsp) = &self.rsp {
            record["rsp_blocks"] = serde_json::json!(rsp);
        }
        #[cfg(feature = "native-cpu")]
        if let Some(native) = &self.native {
            record["execution"] = serde_json::json!({
                "compiled_regions": native.compiled_regions,
                "compilation_attempts": native.compilation_attempts,
                "compilation_ns": native.compilation_ns as u64,
                "native_retired": native.native_retired,
                "reference_retired": native.reference_retired,
                "elapsed_ns": native.elapsed_ns as u64,
            });
        }
        record
    }
}

#[cfg(feature = "rdp")]
fn draw_report(draws: &pinch64_host::RdpDraws) -> serde_json::Value {
    serde_json::json!({
        "targets": draws.targets.iter().map(|target| serde_json::json!({
            "physical": hex32(target.physical),
            "width": target.width,
            "bytes_per_pixel": target.bytes_per_pixel,
            "triangles": target.triangles,
            "texture_rectangles": target.texture_rectangles,
            "fill_rectangles": target.fill_rectangles,
        })).collect::<Vec<_>>(),
        "unassigned": draws.unassigned,
        "omitted": draws.omitted,
        "publications": draws.publications,
    })
}

/// A physical probe at the raw VI origin, independent of output geometry.
struct ViMemory {
    registers: [u32; 14],
    length: u32,
    sha256: Option<String>,
}

impl ViMemory {
    fn observe(session: &CartridgeSession, length: u32) -> Box<Self> {
        let machine = session.machine();
        let registers = machine
            .video_registers()
            .expect("a cartridge field has a VI");
        let sha256 = machine
            .observe_bytes(PhysicalAddress(registers[1]), length as usize)
            .map(sha256_hex);
        Box::new(Self {
            registers,
            length,
            sha256,
        })
    }
}

/// The guest PCM captured during one request, before any host processing.
struct AudioDigest {
    frames: usize,
    /// The AI rate of the request's last captured frame.
    clock_hz: u32,
    clocks_per_sample: u16,
    /// One `(frames, clock_hz, clocks_per_sample)` per contiguous rate, in
    /// order: more than one when the guest changed its rate in the request.
    segments: Vec<(usize, u32, u16)>,
    /// SHA-256 of the frames as interleaved big-endian signed 16-bit
    /// left/right pairs, the order AI reads them from RDRAM.
    pcm_sha256: String,
    incomplete: bool,
}

/// Interleaved big-endian bytes of `samples`.
fn pcm_be(samples: &[[i16; 2]]) -> Vec<u8> {
    samples
        .as_flattened()
        .iter()
        .flat_map(|sample| sample.to_be_bytes())
        .collect()
}

struct ScanoutDigest {
    width: u32,
    height: u32,
    /// SHA-256 of the field's [`Scanout::rgb`].
    rgb_sha256: String,
}

/// A field's image as row-major RGB8 bytes: the renderer's scanout without
/// its alpha channel.
struct Scanout {
    width: u32,
    height: u32,
    rgb: Vec<u8>,
}

/// Match the desktop recording, including its zero-based request number,
/// XRGB words and guest PCM before resampling. Ordinary JSON digests use
/// different byte orders and cannot be substituted for either trace token.
fn replay_trace(
    index: u32,
    session: &CartridgeSession,
    image: Option<&Scanout>,
    batches: &[pinch64_core::AudioBatch],
) -> String {
    let pixels;
    let video = if let Some(image) = image.filter(|image| image.width != 0) {
        let side = |n| u16::try_from(n).expect("a VI scanout side fits u16");
        pixels = image
            .rgb
            .as_chunks::<3>()
            .0
            .iter()
            .map(|&[r, g, b]| u32::from_be_bytes([0, r, g, b]))
            .collect::<Vec<_>>();
        Some((side(image.width), side(image.height), pixels.as_slice()))
    } else {
        None
    };
    let samples: Vec<_> = batches
        .iter()
        .flat_map(|batch| batch.samples.iter().copied())
        .collect();
    pinch64_host::trace_line(
        u64::from(index),
        &session.machine().state_digest(),
        video,
        &samples,
    )
}

/// Exercise the production codec without accepting external state bytes.
/// Previous request outputs have already been drained by the caller.
fn roundtrip(session: &mut CartridgeSession) -> Result<(usize, String), String> {
    let snapshot = session.snapshot().ok_or("checkpoint unavailable")?;
    let bytes = snapshot.to_bytes();
    drop(snapshot);
    let decoded = pinch64_host::CartridgeSnapshot::from_bytes(&bytes, session)
        .map_err(|error| format!("decode failed: {error}"))?;
    session
        .restore_owned(decoded)
        .map_err(|error| format!("restore failed: {error}"))?;
    Ok((bytes.len(), sha256_hex(&bytes)))
}

pub fn run(options: &RunOptions) -> Result<ExitCode, String> {
    // Read before running, so the report states the file the run used.
    let symbols = options.symbols.map(crate::symbols::read);
    let mut first_exception = None;
    let inputs: Vec<_> = [
        options.save.map(|p| ("--save", p)),
        Some(("cartridge image", options.image)),
        options.input.map(|p| ("--input", p)),
        options.poll_input.map(|p| ("--poll-input", p)),
        options.verify_trace.map(|p| ("--verify-trace", p)),
        options.movie.map(|p| ("--movie", p)),
        options.cheats.map(|p| ("--cheats", p)),
        options.sd_card.map(|p| ("--sd-card", p)),
        options.disk_drive_ipl.map(|p| ("--disk-drive-ipl", p)),
        options.disk.map(|p| ("--disk", p)),
        options.code_verify.map(|p| ("--code-verify", p)),
        // Only an existing ELF can be overwritten, and a missing one stays
        // a nonfatal rejection.
        options
            .symbols
            .filter(|p| p.symlink_metadata().is_ok())
            .map(|p| ("--symbols", p)),
    ]
    .into_iter()
    .flatten()
    .chain(options.states.input())
    .chain(options.routes.input())
    .chain(rsp_prepare_inputs(options))
    .chain(options.patches.iter().map(|p| ("--patch", p.as_path())))
    .chain(options.paks.files())
    .chain(crate::disk::files(options.disk_changes))
    .collect();
    let outputs: Vec<_> = [
        options.save_out.map(|p| ("--save-out", p)),
        options.scanout.map(|p| ("--scanout", p.as_path())),
        options.sd_card_out.map(|p| ("--sd-card-out", p)),
        options.disk_out.map(|p| ("--disk-out", p)),
        options.code_record.map(|p| ("--code-record", p)),
        options.code_replay_out.map(|p| ("--code-replay-out", p)),
        options.retire_record.map(|p| ("--retire-record", p)),
        options.memory_out.map(|p| ("--memory-out", p)),
        options.movie_out.map(|p| ("--movie-out", p)),
        #[cfg(feature = "native-rsp")]
        options.rsp_spans_out.map(|p| ("--rsp-spans-out", p)),
    ]
    .into_iter()
    .flatten()
    .chain(options.paks.outputs())
    .chain(options.states.outputs())
    .chain(options.routes.output())
    .collect();
    pinch64_host::check_output_paths(&inputs, &outputs)
        .inspect_err(|_| options.format.startup_failure(StartupStage::OutputPaths))?;
    options
        .states
        .check_outputs()
        .and_then(|()| options.routes.check_output())
        .and_then(|()| options.pictures.check_outputs(&outputs))
        .inspect_err(|_| options.format.startup_failure(StartupStage::OutputPaths))?;
    for (flag, out) in [
        ("--sd-card-out", options.sd_card_out),
        ("--disk-out", options.disk_out),
        ("--code-record", options.code_record),
        ("--code-replay-out", options.code_replay_out),
        ("--retire-record", options.retire_record),
        ("--memory-out", options.memory_out),
        ("--movie-out", options.movie_out),
        #[cfg(feature = "native-rsp")]
        ("--rsp-spans-out", options.rsp_spans_out),
    ] {
        if let Some(out) = out
            && out.symlink_metadata().is_ok()
        {
            options.format.startup_failure(StartupStage::OutputPaths);
            return Err(format!(
                "{flag}: {} already exists; name a new file",
                out.display()
            ));
        }
    }
    let movie = options
        .movie
        .map(|path| read_movie(path, options.render.then_some(options.render_scale)))
        .transpose()
        .inspect_err(|_| options.format.startup_failure(StartupStage::Input))?;
    let requests = match (options.fields, &movie) {
        (Some(fields), None) => fields,
        (None, Some((movie, _))) => movie.requests(),
        (Some(fields), Some((movie, _))) if fields == movie.requests() => fields,
        (Some(fields), Some((movie, _))) => {
            options.format.startup_failure(StartupStage::Input);
            return Err(format!(
                "--movie covers {} requests, but --fields asks for {fields}",
                movie.requests()
            ));
        }
        (None, None) => unreachable!("clap requires --fields without --movie"),
    };
    // Keep the core identity for the report, the resolved cartridge for
    // the check before boot and the halt for the end; the run takes the rest.
    let (movie_core, movie_cartridge, movie_halt, movie_drive, movie_devices, movie_cheats, movie) =
        match movie {
            Some((movie, sha256)) => {
                let core = movie.core().to_owned();
                let cartridge = movie.cartridge();
                let halt = movie.halt().map(str::to_owned);
                let drive = (movie.drive().cloned(), movie.disks().to_vec());
                let devices = movie.devices().clone();
                let cheats = (movie.cheats().cloned(), movie.presses().to_vec());
                let (script, voice, paks, trace) = movie.into_parts();
                (
                    Some(core),
                    Some(cartridge),
                    Some(halt),
                    Some(drive),
                    Some(devices),
                    cheats,
                    Some((script, voice, paks, trace, sha256)),
                )
            }
            None => (None, None, None, None, None, (None, Vec::new()), None),
        };
    let (movie_cheats, movie_presses) = movie_cheats;
    #[cfg(feature = "native-cpu")]
    if options
        .cpu_interval
        .is_some_and(|i| i.after_request >= requests)
    {
        options.format.startup_failure(StartupStage::Input);
        return Err("--cpu-interval request count must be less than the request count".into());
    }
    if options.voice.last_say().is_some_and(|n| n >= requests) {
        options.format.startup_failure(StartupStage::Input);
        return Err("--say request numbers must be less than the request count".into());
    }
    // A start line names a Transfer Pak by its cartridge, so a movie can
    // neither record nor replay an empty one.
    if let Some(port) = options.paks.empty_transfer_pak()
        && let Some(option) = [
            options.movie.map(|_| "--movie"),
            options.movie_out.map(|_| "--movie-out"),
        ]
        .into_iter()
        .flatten()
        .next()
    {
        options.format.startup_failure(StartupStage::Input);
        return Err(format!(
            "{option} cannot name the empty Transfer Pak in port {port}"
        ));
    }
    if options.paks.last_change().is_some_and(|n| n >= requests) {
        options.format.startup_failure(StartupStage::Input);
        return Err("--pak-change request numbers must be less than the request count".into());
    }
    if crate::disk::last_change(options.disk_changes).is_some_and(|n| n >= requests) {
        options.format.startup_failure(StartupStage::Input);
        return Err("--disk-change request numbers must be less than the request count".into());
    }
    if options.gameshark_presses.iter().any(|&n| n >= requests) {
        options.format.startup_failure(StartupStage::Input);
        return Err("--gameshark-press request numbers must be less than the request count".into());
    }
    if options.roundtrip_after.is_some_and(|n| n >= requests) {
        options.format.startup_failure(StartupStage::Input);
        return Err("--roundtrip-after must be less than the request count".into());
    }
    let retire_from = options.retire_record.map(|_| options.retire_from);
    if retire_from.is_some_and(|n| n >= requests) {
        options.format.startup_failure(StartupStage::Input);
        return Err("--retire-from must be less than the request count".into());
    }
    // Parsed before boot. Its program is checked once the image is loaded.
    let route = options
        .routes
        .read()
        .inspect_err(|_| options.format.startup_failure(StartupStage::Input))?;
    // Read before boot: a state names the request this run starts at.
    let scale = options.render.then_some(options.render_scale);
    let resume = options
        .states
        .read(requests, scale)
        .inspect_err(|_| options.format.startup_failure(StartupStage::Resume))?;
    let first_request = resume.as_ref().map_or(0, state::Resume::request);
    let mut state_outs = options
        .states
        .plan(first_request, requests, scale)
        .inspect_err(|_| options.format.startup_failure(StartupStage::Input))?;
    // A boundary below the state's request is never reached: say so now
    // instead of after the run.
    #[cfg(feature = "native-cpu")]
    let interval_request = options.cpu_interval.map(|interval| interval.after_request);
    #[cfg(not(feature = "native-cpu"))]
    let interval_request = None;
    for (flag, request) in [
        ("--roundtrip-after", options.roundtrip_after),
        ("--cpu-interval", interval_request),
        ("--retire-from", retire_from),
    ] {
        if let Some(request) = request.filter(|&request| request < first_request) {
            options.format.startup_failure(StartupStage::Input);
            return Err(format!(
                "{flag}: request {request} is before request {first_request}, where --state starts this run"
            ));
        }
    }
    let (mut verifier, movie, movie_voice, movie_paks) = match (options.verify_trace, movie) {
        (Some(path), None) => (
            Some(
                verify::Verifier::read(path, requests)
                    .inspect_err(|_| options.format.startup_failure(StartupStage::Input))?,
            ),
            None,
            None,
            None,
        ),
        (None, Some((script, voice, paks, trace, sha256))) => (
            Some(verify::Verifier::new("--movie", trace)),
            Some((script, sha256)),
            voice,
            Some(paks),
        ),
        (None, None) => (None, None, None, None),
        (Some(_), Some(_)) => unreachable!("clap refuses --verify-trace with --movie"),
    };
    // As clap refuses --state-out with --voice-unit: --state takes no unit.
    if movie_voice.is_some() && !state_outs.is_empty() {
        options.format.startup_failure(StartupStage::Input);
        return Err(
            "--state-out: the movie plugs in a Voice Recognition Unit, and no --state run can go on with one"
                .into(),
        );
    }
    let sd_card = match options.sd_card {
        Some(path) => Some(
            crate::sd_card::read(path)
                .inspect_err(|_| options.format.startup_failure(StartupStage::ReadImage))?,
        ),
        None => None,
    };
    let (limit, what) = if options.disk_drive {
        (pinch64_core::DISK_DRIVE_IPL_BYTES, "64DD IPL")
    } else {
        (pinch64_core::CARTRIDGE_ROM_MAX_BYTES, "cartridge image")
    };
    let bytes = crate::case::read_bounded(options.image, limit as u64, what)
        .inspect_err(|_| options.format.startup_failure(StartupStage::ReadImage))
        .map_err(|error| error.to_string())?;
    let (bytes, patched) = if options.patches.is_empty() {
        (bytes, None)
    } else {
        let (bytes, patched) = apply_patches(options.patches, options.format, bytes)?;
        (bytes, Some(patched))
    };
    let save = match options.save {
        Some(path) => Some(
            crate::case::read_bounded(path, SAVE_READ_LIMIT, "save file")
                .inspect_err(|_| options.format.startup_failure(StartupStage::ReadSave))
                .map_err(|error| error.to_string())?
                .into_boxed_slice(),
        ),
        None => None,
    };
    let save_id = save.as_deref().map(sha256_hex);
    // Clap refuses --cheats with --movie, whose own codes apply instead.
    // The SHA-256 of a movie's codes is that of their lines as a cheat file.
    let cheats = match movie_cheats {
        Some(cheats) => {
            let sha256 = cheats
                .sha256()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            Some((cheats, sha256))
        }
        None => options
            .cheats
            .map(|path| read_cheats(path, options.hardware.expansion_pak))
            .transpose()
            .inspect_err(|_| options.format.startup_failure(StartupStage::Input))?,
    };
    let mut cheat_stores = 0;
    let mut cheat_skips = 0;
    let (mut accessories, game_boy_saves) = options
        .paks
        .read()
        .inspect_err(|_| options.format.startup_failure(StartupStage::ReadPak))?;
    // A movie's Bio Sensors replace the option, which clap refuses with
    // `--movie`.
    for sensor in movie_devices
        .iter()
        .flat_map(|devices| &devices.bio_sensors)
    {
        let slot = &mut accessories[usize::from(sensor.port) - 1];
        if slot.is_some() {
            options.format.startup_failure(StartupStage::Input);
            return Err(format!(
                "--movie {}: port {} holds the movie's Bio Sensor, but the options put a Pak there",
                options.movie.expect("read").display(),
                sensor.port
            ));
        }
        *slot = Some(pinch64_host::Accessory::BioSensor {
            beats_per_minute: sensor.beats_per_minute,
        });
    }
    let mut planned_changes = options
        .paks
        .changes()
        .inspect_err(|_| options.format.startup_failure(StartupStage::ReadPak))?;
    let mut disk_changes = (!options.disk_changes.is_empty())
        .then(|| crate::disk::Changes::load(options.disk_changes, options.format))
        .transpose()?;
    if let Some(expected) = &movie_paks {
        let planned = paks::planned_events(&planned_changes);
        if planned != *expected {
            options.format.startup_failure(StartupStage::Input);
            let list = |events: &[pinch64_host::movie::PakEvent]| {
                if events.is_empty() {
                    "none".to_owned()
                } else {
                    events
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            };
            return Err(format!(
                "--movie {}: the movie's Pak changes are {}, but the --pak-change options give {}; pass one --pak-change per `pak` line at its request",
                options.movie.expect("read").display(),
                list(expected),
                list(&planned)
            ));
        }
    }
    // The resolved cartridge goes into a recorded movie.
    let (mut session, cartridge) = if options.disk_drive {
        // Clap refuses a save and an SD card with --disk-drive.
        boot_disk_drive(options, bytes, accessories[0].take())
    } else {
        boot_cartridge(options, bytes, save, movie_cartridge, accessories[0].take())
    }?;
    // A drive alone has no cartridge to resolve; its line names the
    // television the console booted with.
    let cartridge = cartridge.unwrap_or_else(|| {
        pinch64_host::movie::Cartridge::disk_drive_alone(session.machine().uses_pal_video_clock())
    });
    // The drive and the disk changes go into a recorded movie, and a
    // replay's must match before the first request.
    let drive = drive_line(&session);
    let planned_disks = disk_changes
        .as_ref()
        .map(crate::disk::Changes::events)
        .unwrap_or_default();
    if let Some((recorded, recorded_disks)) = &movie_drive {
        let label = format!("--movie {}", options.movie.expect("read").display());
        let fail = |error: String| {
            options.format.startup_failure(StartupStage::Input);
            Err(format!("{label}: {error}"))
        };
        if movie_cartridge != Some(cartridge) {
            return fail(format!(
                "the movie was recorded on a console resolved as `{}`, but this run boots `{cartridge}`",
                movie_cartridge.expect("read")
            ));
        }
        if *recorded != drive {
            let describe = |drive: &Option<pinch64_host::movie::DiskDrive>| {
                drive
                    .as_ref()
                    .map_or("no 64DD".to_owned(), |drive| format!("`{drive}`"))
            };
            return fail(format!(
                "the movie was recorded with {}, but this run has {}; pass the same --disk-drive or --disk-drive-ipl IPL and --disk",
                describe(recorded),
                describe(&drive)
            ));
        }
        if *recorded_disks != planned_disks {
            let list = |events: &[pinch64_host::movie::DiskEvent]| {
                if events.is_empty() {
                    "none".to_owned()
                } else {
                    events
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            };
            return fail(format!(
                "the movie's disk changes are {}, but the --disk-change options give {}; pass one --disk-change per `disk` line at its request, in its order",
                list(recorded_disks),
                list(&planned_disks)
            ));
        }
    }
    // Workspace builds unify `native-rsp` into the host through the player
    // frontends; this reference tool runs blocks only with its own feature.
    if !cfg!(feature = "native-rsp") {
        session.set_native_rsp(false);
    }
    #[cfg(feature = "hybrid")]
    if let Some(requested) = pinch64_hybrid::Options::from_environment() {
        session.set_flat_engine(
            || {
                let options = pinch64_hybrid::Options::from_environment().expect("still set");
                Box::new(pinch64_hybrid::Hybrid::new(options))
            },
            requested.contract,
        );
        session.set_flat_request(pinch64_hybrid::request_size());
        session.set_flat_waits_for_rsp(std::env::var_os("PINCH64_HYBRID_RSP_WAITS").is_some());
        if let Some(log) = pinch64_hybrid::bus::log_from_environment()? {
            if options.paks.has_snap_station() {
                return Err("PINCH64_BUS_LOG cannot follow a kiosk reset".into());
            }
            session.attach_bus_log(log);
        }
    }
    // A movie's presses replace the options, which clap refuses with it.
    let mut presses = if movie_presses.is_empty() {
        options.gameshark_presses.to_vec()
    } else {
        movie_presses
    };
    presses.sort_unstable();
    presses.dedup();
    // A file that names its cartridges refuses any other before the first
    // request.
    if let Some((cheats, _)) = &cheats
        && let Err(error) =
            cheats.check_cartridge(session.machine().cartridge_image().map(|image| &**image))
    {
        options.format.startup_failure(StartupStage::Input);
        return Err(format!(
            "--cheats {}: {error}",
            options
                .cheats
                .expect("only a file names cartridges")
                .display()
        ));
    }
    // Snapshots, including `--roundtrip-after`, record the active cheats.
    session.set_cheats(cheats.as_ref().map(|(cheats, _)| cheats.clone()));
    if options.sd_card.is_some() {
        session
            .attach_sd_card(sd_card)
            .expect("a freshly booted cartridge session takes the board");
    }
    for (port, accessory) in accessories.into_iter().enumerate().skip(1) {
        if accessory.is_some() {
            assert!(
                session.set_extra_accessory(port, accessory),
                "fresh boot has a finished tick"
            );
        }
    }
    // A movie's unit replaces the options, which clap refuses with `--movie`.
    let mut voice = match &movie_voice {
        Some(unit) => voice::VoiceRun::replay(&mut session, unit)
            .map(Some)
            .map_err(|error| {
                format!(
                    "--movie {}: {error}",
                    options.movie.expect("read").display()
                )
            }),
        None => options.voice.start(&mut session),
    }
    .inspect_err(|_| options.format.startup_failure(StartupStage::Input))?;
    // A movie's mouse replaces the option, which clap refuses with `--movie`.
    let mouse = options
        .mouse
        .start(
            &mut session,
            movie_devices.as_ref().and_then(|devices| devices.mouse),
        )
        .inspect_err(|_| options.format.startup_failure(StartupStage::Input))?;
    // What a recorded movie names beside the script: the mouse and the
    // Bio Sensors fitted at boot.
    let devices = pinch64_host::movie::Devices {
        mouse: mouse.map(|port| port as u8 + 1),
        bio_sensors: (0..4)
            .filter_map(|port| {
                Some(pinch64_host::movie::BioSensor {
                    port: port as u8 + 1,
                    beats_per_minute: session.machine().bio_sensor(port)?,
                })
            })
            .collect(),
    };
    // A kiosk reset replaces the machine, and these diagnostics live in it
    // or count from its start, so a run cannot carry them across one.
    if options.paks.has_snap_station() {
        #[cfg(feature = "native-rsp")]
        let rsp = [
            options.rsp_block_stats.then_some("--rsp-block-stats"),
            options
                .require_rsp_segment
                .then_some("--require-rsp-segment"),
            options.rsp_spans_out.map(|_| "--rsp-spans-out"),
            (!options.rsp_prepare.is_empty()).then_some("--rsp-prepare"),
        ];
        #[cfg(not(feature = "native-rsp"))]
        let rsp = [];
        #[cfg(feature = "native-cpu")]
        let cpu = [
            options.cpu_interval.map(|_| "--cpu-interval"),
            options
                .require_native_retirement
                .then_some("--require-native-retirement"),
        ];
        #[cfg(not(feature = "native-cpu"))]
        let cpu = [];
        if let Some(flag) = [
            options.ai_activity.then_some("--ai-activity"),
            options.code_record.map(|_| "--code-record"),
            options.code_stores.then_some("--code-stores"),
            options.code_replay.as_ref().map(|_| "--code-replay"),
            options.retire_record.map(|_| "--retire-record"),
        ]
        .into_iter()
        .chain(rsp)
        .chain(cpu)
        .flatten()
        .next()
        {
            options.format.startup_failure(StartupStage::Input);
            return Err(format!(
                "--snap-station: {flag} does not survive the console reset the station asks for"
            ));
        }
    }
    if let Some(dir) = options.paks.snap_station_out() {
        snap_station::check_out(dir)
            .inspect_err(|_| options.format.startup_failure(StartupStage::OutputPaths))?;
    }
    let mut kiosk = options
        .paks
        .has_snap_station()
        .then(|| snap_station::Kiosk::new(cfg!(feature = "rdp") && options.render));
    let mut kiosk_error = None;
    let mut initial_paks = paks::identities(&session, &game_boy_saves);
    let initial_game_boy_rams = paks::game_boy_rams(&session);
    let [pak, second, third, fourth] = initial_paks.clone();
    // A cartridge clock starts at the core's default time, in guest time only.
    let mut start = Start::Boot {
        expansion_pak: options.hardware.expansion_pak,
        eeprom_mode: options.hardware.eeprom_mode,
        save: save_id,
        clock: session
            .cartridge_clock()
            .map(|clock| Start::clock_blocks(&clock)),
        pak,
        ports: [second, third, fourth],
    };
    let by_poll = options.poll_input.is_some();
    let script = match (movie, options.input.or(options.poll_input)) {
        (Some((script, sha256)), _) => {
            let label = format!("--movie {}", options.movie.expect("read").display());
            Some((label, script, sha256))
        }
        (None, Some(path)) => Some(
            load_script(path, by_poll)
                .map(|(script, sha256)| (path.display().to_string(), script, sha256))
                .inspect_err(|_| options.format.startup_failure(StartupStage::Input))?,
        ),
        (None, None) => None,
    };
    // Attached media that a script's declared start excludes: what each is
    // and its option.
    let attached: Vec<_> = [
        options.sd_card.map(|_| ("a SummerCart64", "--sd-card")),
        options
            .paks
            .has_bio_sensor()
            .then_some(("a Bio Sensor", "--bio-sensor")),
        options
            .paks
            .has_snap_station()
            .then_some(("a Snap Station", "--snap-station")),
        options
            .paks
            .empty_transfer_pak()
            .map(|_| ("an empty Transfer Pak", "--transfer-pak PORT=none")),
        // A movie names its drive, checked before boot.
        options
            .disk_drive_ipl
            .filter(|_| movie_drive.is_none())
            .map(|_| ("a 64DD", "--disk-drive-ipl")),
    ]
    .into_iter()
    .flatten()
    .collect();
    let script = match script {
        Some((label, script, sha256)) => {
            let (script, clock) = check_script(
                &label,
                script,
                &lower_hex(&session.cartridge_sha256()),
                &mut start,
                (!by_poll).then_some(requests),
                options.hardware,
                &attached,
            )
            .inspect_err(|_| options.format.startup_failure(StartupStage::Input))?;
            // A recorded clock replaces the default before any field.
            if let Some(clock) = clock {
                assert!(
                    session.set_cartridge_clock(clock),
                    "a booted session with a clock accepts a whole-second state"
                );
            }
            Some((script, sha256))
        }
        None => None,
    };
    let (script, script_sha256) = script.unzip();
    // A route's resolved script declares this start, like a movie's.
    let mut route = route
        .map(|route| {
            let excluded = options
                .hardware
                .is_viewer
                .then_some(("IS-Viewer", "--is-viewer"))
                .or(attached.first().copied());
            let program = lower_hex(&session.cartridge_sha256());
            options.routes.start(route, &program, &start, excluded)
        })
        .transpose()
        .inspect_err(|_| options.format.startup_failure(StartupStage::Input))?;
    // The start now names any recorded clock, so the movie repeats it.
    let mut recorder = options
        .movie_out
        .map(|_| Recorder::new(&lower_hex(&session.cartridge_sha256()), &start));
    let mut movie_rows = Vec::new();
    let initial_save = session.save().map(sha256_hex);
    if options.render {
        attach_renderer(
            &mut session,
            options.hardware.expansion_pak,
            options.render_scale,
            options.vi_gamma_dither,
            options.rdp_draws,
            options.format,
        )?;
    }
    // The session now has the hardware, media, cheats and renderer that a
    // state is checked against.
    let resumed = resume
        .map(|resume| resume.restore(&mut session))
        .transpose()
        .inspect_err(|_| options.format.startup_failure(StartupStage::Resume))?;
    // A restore replaces the renderer and its diagnostic counters.
    #[cfg(feature = "rdp")]
    if resumed.is_some() && options.rdp_draws {
        session.enable_rdp_draws();
    }

    if options.ai_activity {
        session.enable_ai_activity();
    }
    if let Some(range) = options.code_replay.clone() {
        session.enable_code_capture(range);
    } else if options.code_stores {
        session.enable_code_store_record();
    } else if options.code_record.is_some() {
        session.enable_code_record();
    }
    #[cfg(feature = "native-rsp")]
    let track_rsp = options.rsp_block_stats || options.require_rsp_segment;
    #[cfg(feature = "native-rsp")]
    if track_rsp {
        session.enable_rsp_issue_stats();
    }
    #[cfg(feature = "native-rsp")]
    if options.rsp_spans_out.is_some() {
        session.record_rsp_spans();
    }
    #[cfg(feature = "native-rsp")]
    let rsp_prepare = (!options.rsp_prepare.is_empty()).then(|| -> Result<(), String> {
        let mut spans = Vec::new();
        for path in options.rsp_prepare {
            spans.extend(
                rsp_spans::read(path).map_err(|reason| format!("{}: {reason}", path.display()))?,
            );
        }
        session.prepare_rsp_spans(spans);
        Ok(())
    });
    #[cfg(feature = "native-rsp")]
    let prepared = matches!(rsp_prepare, Some(Ok(())));
    #[cfg(feature = "native-cpu")]
    let mut native = options.native_cpu.then(pinch64_core::NativeCpu::default);
    #[cfg(feature = "native-cpu")]
    let mut interval_start = None;
    let mut fields = Vec::new();
    let mut halt = None;
    // Each field keeps only its digest; the latest image is kept for --scanout.
    let mut last = None;
    let mut output = crate::viewer::Transcript::default();
    let mut found_output = false;
    let mut usb = crate::sd_card::UsbLog::default();
    let mut memory_sample = None;
    let mut input_digest = options.input_digest.then(InputDigest::default);
    // Every captured frame of the run, in order, for the whole-run digest.
    let mut pcm = Sha256::new();
    let mut audio_frames = 0usize;
    let mut audio_incomplete = false;
    let mut checkpoint = None;
    let mut pictures = options.pictures.start();
    let mut cursor = 0;
    let mut poll_error = None;
    let mut motors = paks::MotorLog::default();
    let mut pak_changes = Vec::new();
    let mut disk_change_reports = Vec::new();
    // A console booted from the drive alone is named by its boot disk, even
    // after a --disk-change.
    let boot_sha256 = lower_hex(&session.cartridge_sha256());
    // A run from --state goes on at the request its state was taken before.
    // Earlier requests are neither run nor reported.
    #[cfg(feature = "hybrid")]
    let mut auto = pinch64_hybrid::moves_by_itself().then(pinch64_hybrid::auto::Auto::default);
    // Whether the ordinary machine was to run the last field, and whether the
    // machines changed places for it.
    #[cfg(feature = "hybrid")]
    let (mut held_last, mut switched) = (None, false);
    #[cfg(feature = "hybrid")]
    let mut saved = [0; 2];
    for index in first_request..requests {
        #[cfg(feature = "hybrid")]
        if std::env::var_os("PINCH64_FIELD_CPU").is_some() {
            use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
            let hash = |bytes: Option<&[u8]>| {
                BuildHasherDefault::<DefaultHasher>::default().hash_one(bytes)
            };
            let now = pinch64_hybrid::unmeasured(|| {
                [
                    hash(session.save()),
                    hash(session.controller_pak().map(|pak| &pak[..])),
                ]
            });
            if now != saved {
                eprintln!("saved before field {index}: {now:x?}");
                saved = now;
            }
        }
        #[cfg(feature = "hybrid")]
        if let Some(held) = match &mut auto {
            Some(auto) => Some(auto.ordinary(index.into(), pinch64_hybrid::graphics_tasks())),
            None => pinch64_hybrid::held_at(index.into()),
        } {
            session.hold_flat(held);
            if switched && let Some(stats) = session.flat_stats() {
                eprintln!(
                    "switch {} engaged {:?} released {:?} now {}",
                    index - 1,
                    stats.engaged_at,
                    stats.released_at,
                    session.machine().observe_cpu().time.ticks()
                );
            }
            switched = held_last.is_some_and(|was| was != held);
            if switched && auto.is_some() {
                eprintln!("auto {index} ordinary {held}");
            }
            held_last = Some(held);
        }
        #[cfg(feature = "hybrid")]
        if pinch64_hybrid::reload_before(index.into()) {
            let snapshot = session.snapshot().ok_or("no snapshot here")?;
            session
                .restore_owned(snapshot)
                .map_err(|error| error.to_string())?;
        }
        #[cfg(feature = "hybrid")]
        {
            let read = || {
                [8, 4].into_iter().find_map(|mebibytes| {
                    session
                        .machine()
                        .observe_bytes(pinch64_core::PhysicalAddress(0), mebibytes << 20)
                        .map(<[u8]>::to_vec)
                })
            };
            if let Some(path) = pinch64_hybrid::wide::dump_path(index.into())
                && let Some(ram) = read()
            {
                std::fs::write(&path, ram).map_err(|error| format!("{path}: {error}"))?;
            }
            pinch64_hybrid::wide::look(index.into(), read);
        }
        // The kiosk resets the console between requests, as the game asked
        // during the previous one. Its replacement starts a new timeline.
        if let Some(kiosk) = &mut kiosk
            && kiosk.reset_if_due(&mut session, index)
        {
            #[cfg(feature = "native-cpu")]
            if let Some(native) = &mut native {
                native.restart();
            }
            #[cfg(feature = "rdp")]
            if options.rdp_draws {
                session.enable_rdp_draws();
            }
        }
        // Only restore if the run actually continues past this boundary.
        // Do not consume input or count a request on a restore failure.
        if options.roundtrip_after == Some(index) {
            let result = roundtrip(&mut session);
            let failed = result.is_err();
            checkpoint = Some(result);
            if failed {
                break;
            }
            // A restore replaces the renderer and its diagnostic counters.
            #[cfg(feature = "rdp")]
            if options.rdp_draws {
                session.enable_rdp_draws();
            }
        }
        // Before anything of this request changes the session. Do not
        // consume input or count a request without its state file.
        if !state_outs.write_before(&session, index) {
            break;
        }
        // The record is not machine state: a --state or --roundtrip-after
        // restore leaves it as it is.
        if retire_from == Some(index) {
            session.enable_retire_record();
        }
        if by_poll && script.as_ref().and_then(Script::end) == Some(cursor) {
            poll_error = Some(format!(
                "request {index}: poll input exhausted at sample {cursor}"
            ));
            break;
        }
        pak_changes.extend(paks::apply(
            &mut session,
            &mut planned_changes,
            index,
            &mut initial_paks,
        ));
        if let Some(changes) = &mut disk_changes {
            disk_change_reports.extend(changes.apply(&mut session, index));
        }
        // The session applies codes only while the game has the VI enabled.
        session.set_gameshark_button(presses.binary_search(&index).is_ok());
        let applied = session.apply_cheats();
        cheat_stores += applied.stores;
        cheat_skips += applied.skipped;
        #[cfg(feature = "native-cpu")]
        if let Some(interval) = options.cpu_interval.filter(|i| i.after_request == index) {
            interval_start = Some(interval.begin(native.as_mut().expect("native engine required")));
        }
        // A route that counts reads observes them as --controller-polls does.
        if options.controller_polls || route.as_ref().is_some_and(route::Run::counts_reads) {
            session.begin_controller_polls();
        }
        let mut ports = script.as_ref().map_or_else(
            || [Some(ControllerState::default()), None, None, None],
            |script| script.ports_at(if by_poll { cursor } else { u64::from(index) }),
        );
        if let Some(route) = &mut route {
            ports = route.ports(index);
        }
        if let Some(voice) = &mut voice {
            if ports[voice.port].is_some() {
                poll_error = Some(format!(
                    "request {index}: the input gives a controller for port {}, which holds the Voice Recognition Unit",
                    voice.port + 1
                ));
                break;
            }
            voice.apply(&mut session, index);
        }
        if let Some(digest) = &mut input_digest {
            digest.record(&ports);
        }
        // The script's entry for the mouse's port is the mouse's input.
        if let Some(recorder) = &mut recorder {
            recorder.record(u64::from(index), ports);
        }
        if let Some(port) = mouse {
            mouse::apply(&mut session, port, &mut ports);
        }
        if kiosk.is_some()
            && let Err(error) = snap_station::connect(index, &mut ports)
        {
            poll_error = Some(error);
            break;
        }
        let mut exceptions = Exceptions::default();
        let mut record = |registers| {
            exceptions.count += 1;
            exceptions.first.get_or_insert(registers);
        };
        let observe = (options.cpu_exceptions
            || (matches!(symbols, Some(Ok(_))) && first_exception.is_none()))
        .then_some(&mut record as &mut dyn FnMut(_));
        #[cfg(feature = "native-rsp")]
        let rsp_before = options.rsp_requests.then(|| {
            let machine = session.machine();
            (
                machine.rsp_compilation_stats(),
                prepared.then(|| machine.rsp_prepared().used),
            )
        });
        #[cfg(feature = "native-cpu")]
        let mut native_request = None;
        #[cfg(feature = "native-cpu")]
        let outcome = if let Some(cpu) = &mut native {
            let (before, start) = (cpu.stats(), std::time::Instant::now());
            let outcome = session.run_native_field_observing_exceptions(ports, cpu, observe);
            native_request = options
                .cpu_requests
                .then(|| NativeRequest::between(&before, &cpu.stats(), start.elapsed()));
            outcome
        } else {
            session.run_field_observing_exceptions(ports, observe)
        };
        #[cfg(not(feature = "native-cpu"))]
        let outcome = session.run_field_observing_exceptions(ports, observe);
        #[cfg(feature = "hybrid")]
        pinch64_hybrid::unmeasured(|| session.checkpoint_bus_log());
        let ai_activity = session.take_ai_activity().map(Box::new);
        // Drain the capture every request so it never fills and drops frames.
        let batches = session.take_audio();
        let audio = batches.last().map(|last| {
            let mut bytes = Vec::new();
            for batch in &batches {
                bytes.extend(pcm_be(&batch.samples));
            }
            let (_, pcm_sha256) = outside_measurement(|| (pcm.update(&bytes), sha256_hex(&bytes)));
            let frames = bytes.len() / 4;
            let incomplete = batches.iter().any(|batch| batch.incomplete);
            audio_frames += frames;
            audio_incomplete |= incomplete;
            AudioDigest {
                frames,
                clock_hz: last.clock_hz,
                clocks_per_sample: last.clocks_per_sample,
                segments: batches
                    .iter()
                    .map(|batch| (batch.samples.len(), batch.clock_hz, batch.clocks_per_sample))
                    .collect(),
                pcm_sha256,
                incomplete,
            }
        });
        found_output = output.append(session.take_is_viewer_output(), options.until_output);
        usb.append(session.take_sc64_usb_output());
        let ticks = session.machine().observe_cpu().time.ticks();
        let vi_memory = match (options.vi_memory, &outcome) {
            (Some(length), CartridgeField::Field) => Some(ViMemory::observe(&session, length)),
            _ => None,
        };
        #[cfg(feature = "hybrid")]
        {
            #[cfg(feature = "native-rsp")]
            let compiled = {
                let stats = session.machine().rsp_compilation_stats();
                [stats.compiled, stats.compilation_ns]
            };
            #[cfg(not(feature = "native-rsp"))]
            let compiled = [0; 2];
            pinch64_hybrid::report_field_cpu(session.machine().video_registers(), compiled);
        }
        let (outcome, digest) = match outcome {
            CartridgeField::Field => {
                let image = scanout(&session);
                let digest = image.as_ref().map(|image| ScanoutDigest {
                    width: image.width,
                    height: image.height,
                    rgb_sha256: outside_measurement(|| sha256_hex(&image.rgb)),
                });
                #[cfg(feature = "hybrid")]
                if let Some(image) = &image
                    && let Some(path) = pinch64_hybrid::shot_path(index as u64)
                {
                    let mut bytes =
                        format!("P6 {} {} 255\n", image.width, image.height).into_bytes();
                    bytes.extend_from_slice(&image.rgb);
                    if let Err(error) = std::fs::write(&path, bytes) {
                        eprintln!("{}: {error}", path.display());
                    }
                }
                if image.is_some() {
                    last = image;
                }
                ("field", digest)
            }
            CartridgeField::NoField => ("no_field", None),
            CartridgeField::Halted(reason) => {
                halt = Some(reason);
                ("halted", None)
            }
        };
        // Only this request's own picture: `last` may be an older one.
        let picture = pictures.observe(index, digest.as_ref().and(last.as_ref()));
        if let Some(route) = &mut route {
            // The connected button reads of controller 1 in this request:
            // none outside an observation, which only a route that counts
            // reads or --controller-polls begins.
            let reads = session
                .machine()
                .cartridge_polls(0)
                .map_or(0, |polls| polls.count);
            route.observe(index, ticks, digest.as_ref().and(last.as_ref()), reads);
        }
        let polls = options.controller_polls.then(|| {
            Box::new(std::array::from_fn(|port| {
                let polls = session.machine().cartridge_polls(port)?;
                Some(Poll {
                    count: polls.count,
                    last: PollReply::new(polls.last),
                    first: (polls.count > 1).then(|| PollReply::new(polls.first)),
                })
            }))
        });
        if by_poll {
            let previous = fields.last().map_or(0, |f: &FieldRecord| f.ticks);
            let script = script.as_ref().expect("loaded poll input");
            match poll_input::consumed(script, cursor, polls.as_deref(), previous, ticks) {
                Ok(count) => cursor += count,
                Err(reason) => {
                    poll_error = Some(format!("request {index}, sample {cursor}: {reason}"))
                }
            }
        }
        // The PPM destination retains the last image even on a blank or
        // halted request. Only this request's fresh scanout enters the trace.
        let trace_line =
            (options.replay_trace || verifier.is_some() || recorder.is_some()).then(|| {
                replay_trace(
                    index,
                    &session,
                    digest.as_ref().and(last.as_ref()),
                    &batches,
                )
            });
        let diverged = verifier
            .as_mut()
            .zip(trace_line.as_deref())
            .is_some_and(|(verifier, line)| verifier.check(index, line));
        if recorder.is_some() {
            movie_rows.push(trace_line.clone().expect("traced for the movie"));
        }
        let replay_trace = trace_line.filter(|_| options.replay_trace);
        // Name the first exception while the field's code is still loaded.
        if let (Some(Ok(symbols)), None, Some(registers)) =
            (&symbols, &first_exception, exceptions.first)
        {
            first_exception = Some((index, symbols.lookup(session.machine(), registers.epc)));
        }
        let scanned = digest.is_some();
        fields.push(FieldRecord {
            replay_trace,
            exceptions: options.cpu_exceptions.then(|| Box::new(exceptions)),
            polls,
            outcome,
            ticks,
            scanout: digest,
            picture,
            #[cfg(feature = "rdp")]
            draws: session.take_rdp_draws().map(Box::new),
            vi_memory,
            audio,
            ai_activity,
            #[cfg(feature = "native-cpu")]
            native: native_request,
            #[cfg(feature = "native-rsp")]
            rsp: rsp_before.map(|(before, used)| {
                let machine = session.machine();
                let after = machine.rsp_compilation_stats();
                RspRequest {
                    compiled: after.compiled - before.compiled,
                    compilation_ns: after.compilation_ns - before.compilation_ns,
                    prepared_used: used.map(|prior| machine.rsp_prepared().used - prior),
                }
            }),
        });
        motors.sample(&session, index + 1);
        if let Some(kiosk) = &mut kiosk
            && halt.is_none()
        {
            // Only this request's own picture: `last` may be an older one.
            let field = scanned
                .then_some(last.as_ref())
                .flatten()
                .map(|image| (image.width, image.height, image.rgb.as_slice()));
            if let Err(error) =
                kiosk.after_request(&session, field, options.paks.snap_station_out())
            {
                kiosk_error = Some(error);
                break;
            }
        }
        memory_sample = options
            .until_memory
            .map(|objective| objective.sample(&session, index + 1, halt.is_some()));
        if halt.is_some()
            || diverged
            || poll_error.is_some()
            || pictures.failed()
            || route.as_ref().is_some_and(route::Run::stopped)
            || found_output
            || memory_sample
                .as_ref()
                .is_some_and(|sample| sample.finished())
        {
            break;
        }
    }

    let mut problems = Vec::new();
    if let Some(error) = &poll_error {
        problems.push(error.clone());
    }
    problems.extend(kiosk_error);
    problems.extend(pictures.problem());
    problems.extend(state_outs.problems());
    let route = route.map(|route| route.finish(fields.len() as u32, requests, halt.is_some()));
    problems.extend(route.iter().flat_map(route::Report::problems));
    if let Some(kiosk) = &mut kiosk {
        kiosk.finish();
    }
    problems.extend(verifier.as_ref().and_then(verify::Verifier::problem));
    // A movie of a halted run is reproduced only by the same kind of halt
    // during its last request. An earlier halt or divergence already fails.
    let mut halt_reproduced = false;
    if let Some(Some(recorded)) = &movie_halt {
        let last = requests - 1;
        let complete = verifier
            .as_ref()
            .is_some_and(|verifier| verifier.result() == "complete");
        // A renderer halt depends on the host, so it never reproduces one.
        let running = halt
            .as_ref()
            .map(|halt| (describe_halt(halt).0, movie_halt_kind(halt).is_some()));
        match running {
            Some((running, true)) if complete && running == *recorded => halt_reproduced = true,
            Some((running, guest)) if complete => problems.push(format!(
                "--movie: request {last} halted as {running}{}, but the recording halted as {recorded}",
                if guest { "" } else { ", which depends on the host" }
            )),
            None if complete => problems.push(format!(
                "--movie: the recording halted during request {last} as {recorded}, but this run did not halt"
            )),
            _ => {}
        }
    }
    #[cfg(feature = "native-cpu")]
    let interval_report = options.cpu_interval.map(|interval| {
        interval.report(
            interval_start,
            native.as_ref().expect("native engine required").stats(),
            &mut problems,
        )
    });
    // `None` marks a range that is not observable guest memory, such as one
    // outside RDRAM. The report still lists it, and the command fails.
    let mut memory_written = false;
    let memory: Vec<(MemoryRange, Option<String>)> = options
        .memory
        .iter()
        .map(|&range| {
            let bytes = session
                .machine()
                .observe_bytes(PhysicalAddress(range.physical), range.length as usize);
            // The file holds the bytes that the digest beside it covers.
            if let (Some(path), Some(bytes)) = (options.memory_out, bytes) {
                match write_new_private(path, bytes) {
                    Ok(()) => memory_written = true,
                    Err(error) => {
                        problems.push(format!("--memory-out {}: {error}", path.display()));
                    }
                }
            }
            (range, bytes.map(sha256_hex))
        })
        .collect();
    let input_sha256 = input_digest.map(|digest| lower_hex(&digest.finish()));
    let checkpoint_report = options.roundtrip_after.map(|after_request| {
        let mut report = serde_json::json!({"after_request": after_request});
        match checkpoint {
            Some(Ok((bytes, sha256))) => {
                report["status"] = "restored".into();
                report["bytes"] = bytes.into();
                report["sha256"] = sha256.into();
            }
            Some(Err(error)) => {
                report["status"] = "failed".into();
                problems.push(format!("--roundtrip-after {after_request}: {error}"));
            }
            None => {
                report["status"] = "not_reached".into();
                problems.push(format!(
                    "--roundtrip-after {after_request}: run stopped before continuation"
                ));
            }
        }
        report
    });
    #[cfg(feature = "native-cpu")]
    crate::report_publication_failure(native.as_ref());
    #[cfg(feature = "native-rsp")]
    if let Some(reason) = session.machine().rsp_publication_failure() {
        eprintln!("native RSP compilation stopped after code publication failed ({reason})");
    }
    #[cfg(feature = "native-cpu")]
    if options.require_native_retirement {
        let stats = native.as_ref().expect("native engine required").stats();
        let before = match (options.cpu_interval, interval_start) {
            (_, Some((start, _))) => start,
            (Some(_), None) => stats, // No work after an unreached boundary.
            (None, None) => Default::default(),
        };
        let retired = stats.retired - before.retired;
        let entries = stats.entries - before.entries;
        let empty = stats.zero_retirement_entries - before.zero_retirement_entries;
        if retired == 0 || entries <= empty {
            problems.push(format!(
                "--require-native-retirement: expected generated work, got {retired} native retirements in {entries} entries ({empty} with zero retirements)"
            ));
        }
    }
    let memory_objective =
        options
            .until_memory
            .zip(memory_sample.as_ref())
            .map(|(objective, sample)| {
                let status = sample.status(requests);
                if status != "matched" {
                    problems.push(format!("--until-memory: {status}"));
                }
                objective.json(sample, requests)
            });
    if options.vi_memory.is_some() {
        let mut probes = fields
            .iter()
            .enumerate()
            .filter_map(|(i, field)| {
                let index = first_request as usize + i + 1;
                field.vi_memory.as_ref().map(|vi| (index, vi))
            })
            .peekable();
        if probes.peek().is_none() {
            problems.push("--vi-memory: no VI field started".to_owned());
        } else if let Some((index, vi)) = probes.find(|(_, vi)| vi.sha256.is_none()) {
            problems.push(format!(
                "--vi-memory: field {index} at {}+{:#x} is not observable guest memory",
                hex32(vi.registers[1]),
                vi.length
            ));
        }
    }
    for (range, sha256) in &memory {
        if sha256.is_none() {
            problems.push(format!(
                "memory {}+{:#x} is not observable guest memory",
                hex32(range.physical),
                range.length
            ));
        }
    }
    let mut scanout_written = false;
    if let Some(path) = options.scanout {
        match &last {
            Some(image) => match write_ppm(path, image) {
                Ok(()) => scanout_written = true,
                Err(error) => problems.push(format!("--scanout {}: {error}", path.display())),
            },
            None => problems.push(format!(
                "--scanout: no field was scanned out, so {} was not written",
                path.display()
            )),
        }
    }

    let code_replay = options
        .code_replay
        .as_ref()
        .and_then(|_| session.replay_code_capture());
    let image_sha256 = boot_sha256.clone();
    let mut code_verify = None;
    let code_record = options.code_record.map(|path| {
        let record = session.take_code_record().expect("enabled at boot");
        code_verify = options
            .code_verify
            .map(|file| code_metadata::verify(file, &image_sha256, &record));
        let written = match write_code_record(path, &record, options.code_stores) {
            Ok(()) => true,
            Err(error) => {
                problems.push(format!("--code-record {}: {error}", path.display()));
                false
            }
        };
        if record.dropped > 0 {
            eprintln!(
                "--code-record: {} entries past the record limit were dropped",
                record.dropped
            );
        }
        (record, written)
    });
    let retire_record = options.retire_record.map(|path| {
        // Requests from --retire-from on that this run performed.
        let counted = (first_request + fields.len() as u32).saturating_sub(options.retire_from);
        let record = session.take_retire_record();
        let written = if counted == 0 {
            problems.push(format!(
                "--retire-record: the run ended before request {}, so {} was not written",
                options.retire_from,
                path.display()
            ));
            false
        } else if let Some(record) = &record {
            let header = RetireHeader {
                cartridge_sha256: &image_sha256,
                from_request: options.retire_from,
                requests: counted,
            };
            write_new(path, |file| write_retire_record(file, &header, record))
                .map_err(|error| {
                    problems.push(format!("--retire-record {}: {error}", path.display()));
                })
                .is_ok()
        } else {
            // An empty file would read as a run that retired nothing.
            problems.push(format!(
                "--retire-record: the machine kept no record, so {} was not written",
                path.display()
            ));
            false
        };
        (record.unwrap_or_default(), counted, written)
    });
    let mut replay_out = None;
    if let (Some(path), Some((record, _))) = (options.code_replay_out, &code_record) {
        let replay = code_replay.as_ref().zip(options.code_replay.as_ref());
        // A replay always runs when one was requested; never list image
        // versions alone as if it had.
        let exported = if options.code_replay.is_some() && replay.is_none() {
            Err("the replay did not run".to_string())
        } else {
            code_metadata::export(replay, record, &image_sha256)
        };
        match exported {
            Ok((text, counts)) => match write_new_private(path, text.as_bytes()) {
                Ok(()) => replay_out = Some(counts),
                Err(error) => {
                    problems.push(format!("--code-replay-out {}: {error}", path.display()));
                }
            },
            Err(error) => problems.push(format!("--code-replay-out: {error}")),
        }
    }

    // A movie records only utterances that the game read.
    let voice_problems = voice
        .as_mut()
        .map(|voice| voice.finish(&session, fields.len() as u32))
        .unwrap_or_default();
    let movie_out = options.movie_out.zip(recorder).map(|(path, recorder)| {
        // A movie needs the whole run, or one that a guest-side halt ended,
        // and every Pak change it planned.
        let ran = movie_rows.len();
        let complete = match &halt {
            Some(halt) => movie_halt_kind(halt)
                .ok_or_else(|| {
                    format!(
                        "request {} halted in the renderer, which depends on the host",
                        ran.saturating_sub(1)
                    )
                })
                .map(Some),
            None if ran != requests as usize => Err(format!(
                "the run stopped after {ran} of {requests} requests"
            )),
            None => Ok(None),
        }
        .and_then(|halt| paks::made_events(&planned_changes, &pak_changes).map(|paks| (paks, halt)))
        .and_then(|recorded| {
            let made = disk_change_reports
                .iter()
                .all(|report| report.problem().is_none());
            let pending = disk_changes
                .as_ref()
                .is_some_and(|changes| changes.pending().next().is_some());
            if made && !pending {
                Ok(recorded)
            } else {
                Err("a disk change planned by --disk-change was not made".to_owned())
            }
        })
        .and_then(|recorded| {
            if voice_problems.is_empty() {
                Ok(recorded)
            } else {
                Err("an utterance planned by --say was not said or not read".to_owned())
            }
        });
        write_movie(
            path,
            recorder,
            complete.map(|(paks, halt)| Recorded {
                devices: devices.clone(),
                drive: drive.clone(),
                disks: planned_disks.clone(),
                voice: voice.as_ref().map(voice::VoiceRun::recorded),
                paks,
                cheats: cheats.as_ref().map(|(cheats, _)| cheats.clone()),
                presses: presses
                    .iter()
                    .copied()
                    // A movie records presses only with codes to press for.
                    .filter(|&press| {
                        (press as usize) < movie_rows.len()
                            && cheats
                                .as_ref()
                                .is_some_and(|(cheats, _)| !cheats.is_empty())
                    })
                    .collect(),
                halt,
                rows: movie_rows,
            }),
            options.render.then_some(options.render_scale),
            cartridge,
            &mut problems,
        )
        .unwrap_or(MovieOut {
            requests: ran,
            sha256: None,
        })
    });
    let pcm_sha256 = lower_hex(&pcm.finalize());
    let eeprom_activity = session.machine().eeprom_activity();
    let save = initial_save.map(|initial_sha256| {
        let (kind, bytes) = save_board(&session).expect("a save at boot stays attached");
        SaveReport {
            kind,
            bytes: bytes.len(),
            initial_sha256,
            final_sha256: sha256_hex(bytes),
            busy: session.machine().cartridge_save_busy(),
        }
    });
    let mut save_written = false;
    if let Some(path) = options.save_out {
        match save_board(&session) {
            Some((_, bytes)) => match write_save(path, bytes) {
                Ok(()) => save_written = true,
                Err(error) => problems.push(error),
            },
            None => problems.push(format!(
                "--save-out: the image has no recognized save board, so {} was not written",
                path.display()
            )),
        }
    }

    let sd_card_report = options
        .sd_card
        .map(|_| crate::sd_card::report(session.machine(), options.sd_card_out, usb));
    let disk_report =
        (options.disk.is_some() || disk_changes.is_some() || options.disk_out.is_some())
            .then(|| crate::disk::report(session.machine(), options.disk_out));
    let cartridge_sha256 = boot_sha256;
    let drive_ipl_sha256 = session
        .machine()
        .disk_drive_ipl()
        .map(|ipl| lower_hex(&ipl.sha256()));
    #[cfg(feature = "native-rsp")]
    let rsp_blocks = track_rsp.then(|| {
        let stats = session.machine().rsp_block_stats();
        let issued = session
            .machine()
            .rsp_issue_stats()
            .expect("RSP issue tracking enabled before the first request");
        if options.require_rsp_segment && stats.segment_calls == 0 {
            problems.push(format!(
                "--require-rsp-segment: expected generated RSP scalar work, got 0 segment calls in {} block runs (enabled: {})",
                stats.runs, stats.enabled
            ));
        }
        serde_json::json!({
            "enabled": stats.enabled,
            "runs": stats.runs,
            "clocks": stats.clocks,
            "block_words": stats.block_words,
            "issue_pairs": issued.pairs,
            "segment_calls": stats.segment_calls,
            "interpreted_words": stats.interpreted,
            "builds": stats.builds,
            "compiled": stats.compiled,
            "promotions": stats.promotions,
            "product_words": stats.product_words,
            "sum_words": stats.sum_words,
            "select_words": stats.select_words,
            "logic_words": stats.logic_words,
            "move_words": stats.move_words,
            "transfer_words": stats.transfer_words,
            "flushes": stats.flushes,
            "issued": {
                "generated": issued.generated,
                "helpers": issued.helpers,
                "jumps": issued.jumps,
                "outside": issued.outside,
            },
        })
    });
    #[cfg(feature = "native-rsp")]
    let rsp_prepare = rsp_prepare.map(|result| match result {
        Err(reason) => serde_json::json!({"status": "rejected", "reason": reason}),
        Ok(()) => {
            let prepared = session.machine().rsp_prepared();
            serde_json::json!({
                "status": "prepared",
                "spans": prepared.spans,
                "compiled": prepared.compiled,
                "refused": prepared.refused,
                "used": prepared.used,
                "compilation_ns": prepared.compilation_ns,
            })
        }
    });
    #[cfg(feature = "native-rsp")]
    let rsp_spans_out = options.rsp_spans_out.map(|path| {
        let spans = session.machine().recorded_rsp_spans();
        let written = match rsp_spans::write(path, spans) {
            Ok(()) => true,
            Err(error) => {
                problems.push(format!("--rsp-spans-out {}: {error}", path.display()));
                false
            }
        };
        serde_json::json!({"spans": spans.len(), "written": written})
    });
    #[cfg(feature = "hybrid")]
    {
        if let Some(stats) = session.flat_stats() {
            eprintln!("hybrid machine: {stats:?}");
        }
        if let Some(path) = std::env::var_os("PINCH64_HYBRID_SHARE") {
            let at = session.machine().flat_position();
            let stats = session.flat_stats();
            let report = session
                .flat_engine()
                .zip(stats)
                .and_then(|(engine, stats)| {
                    let engine = engine.as_any().downcast_mut()?;
                    Some(pinch64_hybrid::share::report(engine, &stats, at))
                });
            let written = report
                .unwrap_or_else(|| Err("the runtime did not run".to_owned()))
                .and_then(|text| std::fs::write(&path, text).map_err(|error| error.to_string()));
            if let Err(error) = written {
                problems.push(format!("PINCH64_HYBRID_SHARE: {error}"));
            }
        }
        if let Some(log) = session.detach_bus_log() {
            match log.finish() {
                Ok(summary) => {
                    eprintln!("bus log: {summary:?}");
                    let identity = pinch64_hybrid::bus::identity(&summary);
                    match std::env::var_os("PINCH64_BUS_LOG_IDENTITY") {
                        None => eprintln!("bus log identity: {identity}"),
                        Some(path) => {
                            if let Err(error) = std::fs::write(&path, identity + "\n") {
                                problems.push(format!("PINCH64_BUS_LOG_IDENTITY: {error}"));
                            }
                        }
                    }
                }
                Err(error) => problems.push(format!("PINCH64_BUS_LOG: {error}")),
            }
        }
        pinch64_hybrid::report_thread_cpu();
    }
    let state_digest = lower_hex(&session.machine().state_digest());
    // Reported only when it is not the runtime's own, so that a run under a
    // setting shows it and other reports stay as they were.
    #[cfg(feature = "hybrid")]
    let flat_contract =
        Some(session.machine().flat_contract()).filter(|contract| *contract != Default::default());
    // A halted session runs no further, so the machine is where it stopped.
    let cpu = session.machine().observe_cpu();
    let halt = halt.as_ref().map(|halt| {
        let (kind, detail) = describe_halt(halt);
        (kind, detail, hex64(cpu.pc.0), cpu.time.ticks())
    });
    let symbols = symbols.map(|symbols| {
        symbols.map(|symbols| {
            let pc = symbols.lookup(session.machine(), cpu.pc);
            let fills = code_record
                .as_ref()
                .map(|(record, _)| symbols.fills(session.machine(), &record.lines));
            (
                symbols.sha256().to_owned(),
                pc,
                symbols.code(session.machine()),
                fills,
            )
        })
    });
    for change in &pak_changes {
        if change.outcome != "done" {
            problems.push(format!(
                "--pak-change {}:{}={}: {}",
                change.planned, change.port, change.change, change.outcome
            ));
        }
    }
    problems.extend(paks::pending(&planned_changes, fields.len() as u32));
    problems.extend(
        disk_change_reports
            .iter()
            .filter_map(crate::disk::ChangeReport::problem),
    );
    if let Some(changes) = &disk_changes {
        problems.extend(changes.pending());
    }
    problems.extend(voice_problems);
    if movie_core.is_some() {
        problems.extend(paks::moved(&pak_changes));
    }
    let exported = options.paks.export(&session, &mut problems);
    let paks = paks::reports(
        &session,
        initial_paks,
        initial_game_boy_rams,
        exported,
        &motors,
    );
    // A restore or cold restart may change the renderer or its memory path.
    // Take the description and profile from the same attachment.
    #[cfg(feature = "rdp")]
    let device = session.renderer_device().map(ToString::to_string);
    #[cfg(not(feature = "rdp"))]
    let device: Option<String> = None;
    match options.format {
        Format::Text => {
            println!("Cartridge SHA-256 {cartridge_sha256}");
            if let Some(sha256) = input_sha256 {
                println!("Input SHA-256 {sha256}");
            }
            if let Some(patched) = &patched {
                println!("{}", patched.text());
            }
            if let Some((cheats, sha256)) = &cheats {
                println!(
                    "Cheats {} codes SHA-256 {sha256} stores {cheat_stores} skipped {cheat_skips}",
                    cheats.len()
                );
            }
            if let Some(report) = checkpoint_report {
                println!("Roundtrip {report}");
            }
            if let Some(state) = &resumed {
                println!("State file restored {}", state.text());
            }
            for line in state_outs.lines() {
                println!("{line}");
            }
            if let Some(out) = &movie_out {
                match &out.sha256 {
                    Some(sha256) => {
                        println!("Movie written {} requests SHA-256 {sha256}", out.requests)
                    }
                    None => println!("Movie not written"),
                }
            }
            match &device {
                Some(device) => println!("Renderer paraLLEl-RDP: {device}"),
                None => println!("Renderer none"),
            }
            #[cfg(feature = "rdp")]
            if let Some(current) = session.renderer_device() {
                println!("Renderer profile {}", current.profile);
                #[cfg(feature = "native-cpu")]
                let cpu = if native.is_some() {
                    "native"
                } else {
                    "reference"
                };
                #[cfg(not(feature = "native-cpu"))]
                let cpu = "reference";
                let rsp = if session.native_rsp() {
                    "native"
                } else {
                    "reference"
                };
                println!("Timing exact, CPU {cpu}, RSP {rsp}");
            }
            if let Some(objective) = &memory_objective {
                println!("Memory objective {objective}");
            }
            if let Some(verifier) = &verifier {
                if let Some(recorded) = &movie_core {
                    let running = lower_hex(&pinch64_core::snapshot_schema());
                    let same = if *recorded == running {
                        "same"
                    } else {
                        "differs"
                    };
                    println!("Movie core {same} recorded {recorded} running {running}");
                    if let Some(Some(kind)) = &movie_halt {
                        println!("Movie halt {kind} during request {}", requests - 1);
                    }
                }
                println!("{}", verifier.text());
            }
            for (index, field) in (first_request as usize..).zip(&fields) {
                let mut line = format!(
                    "Field {} {} ticks {}",
                    index + 1,
                    field.outcome,
                    field.ticks
                );
                if let Some(scanout) = &field.scanout {
                    line += &format!(
                        " scanout {}x{} {}",
                        scanout.width, scanout.height, scanout.rgb_sha256
                    );
                }
                if let Some(picture) = &field.picture {
                    line += &format!(" picture luma {}", picture.luma);
                    match picture.delta {
                        Some(delta) => line += &format!(" delta {delta}"),
                        None => line += " delta none",
                    }
                }
                if let Some(exceptions) = &field.exceptions {
                    line += &format!(" cpu_exceptions {}", exceptions.json());
                }
                if let Some(polls) = &field.polls {
                    line += &format!(" polls {}", serde_json::json!(polls));
                }
                if let Some(vi) = &field.vi_memory {
                    line += &format!(
                        " vi-memory {}+{:#x} {} vi-registers {}",
                        hex32(vi.registers[1]),
                        vi.length,
                        vi.sha256.as_deref().unwrap_or("unobservable"),
                        vi.registers.map(hex32).join(" ")
                    );
                }
                #[cfg(feature = "rdp")]
                if let Some(draws) = &field.draws {
                    line += &format!(" rdp-draws {}", draw_report(draws));
                }
                if let Some(audio) = &field.audio {
                    line += &format!(
                        " audio {} frames {}/{} {}{}",
                        audio.frames,
                        audio.clock_hz,
                        audio.clocks_per_sample,
                        audio.pcm_sha256,
                        if audio.incomplete { " incomplete" } else { "" }
                    );
                    if audio.segments.len() > 1 {
                        let segments: Vec<String> = audio
                            .segments
                            .iter()
                            .map(|(frames, clock_hz, clocks_per_sample)| {
                                format!("{frames}@{clock_hz}/{clocks_per_sample}")
                            })
                            .collect();
                        line += &format!(" segments {}", segments.join("+"));
                    }
                }
                if let Some(activity) = &field.ai_activity {
                    line += &format!(" ai_activity {}", serde_json::json!(activity));
                }
                println!("{line}");
                if let Some(trace) = &field.replay_trace {
                    println!("Trace {trace}");
                }
            }
            for line in pictures.lines() {
                println!("{line}");
            }
            for line in route.iter().flat_map(route::Report::lines) {
                println!("{line}");
            }
            println!(
                "Audio {audio_frames} frames {pcm_sha256}{}",
                if audio_incomplete { " incomplete" } else { "" }
            );
            if let Some((kind, detail, pc, ticks)) = &halt {
                match detail {
                    Some(detail) => println!("Halt {kind}: {detail}"),
                    None => println!("Halt {kind}"),
                }
                println!("Halt PC {pc} ticks {ticks}");
            }
            match &symbols {
                Some(Ok((sha256, pc, code, fills))) => {
                    println!("Symbols SHA-256 {sha256}");
                    println!("Symbol PC {} {}", pc.address, pc.text());
                    if let Some((index, epc)) = &first_exception {
                        println!(
                            "Symbol first exception EPC {} {} (request {index})",
                            epc.address,
                            epc.text(),
                        );
                    }
                    println!("Symbol code {}", code.text());
                    if let Some(fills) = fills {
                        println!("Symbol fills {}", fills.text());
                    }
                }
                Some(Err(why)) => println!("Symbols rejected: {why}"),
                None => {}
            }
            for (range, sha256) in &memory {
                println!(
                    "Memory {}+{:#x} {}",
                    hex32(range.physical),
                    range.length,
                    sha256.as_deref().unwrap_or("unobservable")
                );
            }
            if options.memory_out.is_some() {
                let not = if memory_written { "" } else { "not " };
                println!("Memory file {not}written");
            }
            if let Some((record, written)) = &code_record {
                println!(
                    "Code record {} lines {} loads {} reads {} dropped{}",
                    record.lines.len(),
                    record.loads.len(),
                    record.reads.len(),
                    record.dropped,
                    if *written { "" } else { " not written" }
                );
            }
            if let Some((record, counted, written)) = &retire_record {
                println!(
                    "Retire record from request {} over {counted}: {} retired, {} idle skipped, {} instructions, {} call targets{}",
                    options.retire_from,
                    record.retired,
                    record.idle_skipped,
                    record.instructions.len(),
                    record.call_targets.len(),
                    if *written { "" } else { " not written" }
                );
            }
            println!("State digest {state_digest}");
            #[cfg(feature = "hybrid")]
            if let Some(contract) = &flat_contract {
                println!("Flat contract {contract:?}");
            }
            #[cfg(feature = "native-rsp")]
            if let Some(stats) = rsp_blocks {
                println!("RSP blocks {stats}");
            }
            #[cfg(feature = "native-cpu")]
            if let Some(cpu) = &native {
                println!("Engine native: {:?}", cpu.stats());
                if let Some(interval) = interval_report {
                    println!("CPU interval {interval}");
                }
            }
            for change in &pak_changes {
                println!(
                    "Pak change before request {} port {} {}: {}",
                    change.request, change.port, change.change, change.outcome
                );
            }
            for (port, pak) in (1..).zip(&paks) {
                match pak {
                    Some(paks::Report::Controller {
                        initial_sha256,
                        final_sha256,
                        written,
                        ..
                    }) => {
                        println!(
                            "Port {port} Controller Pak initial {initial_sha256} final {final_sha256}"
                        );
                        if let Some(written) = written {
                            println!("Port {port} Controller Pak written: {written}");
                        }
                    }
                    Some(paks::Report::Rumble { motor_on, requests }) => {
                        println!("Port {port} Rumble Pak motor on: {motor_on}");
                        if let (Some(first), Some(last)) = (requests.first_on, requests.last_on) {
                            println!(
                                "Port {port} Rumble Pak motor on at the end of {} requests (first {first}, last {last})",
                                requests.on_requests
                            );
                        }
                    }
                    Some(paks::Report::BioSensor { beats_per_minute }) => {
                        println!("Port {port} Bio Sensor at {beats_per_minute} beats per minute");
                    }
                    Some(paks::Report::TransferPak {
                        rom_sha256,
                        final_ram_sha256,
                        written,
                        ..
                    }) => {
                        match rom_sha256 {
                            Some(rom) => println!("Port {port} Transfer Pak Game Boy ROM {rom}"),
                            None => println!("Port {port} Transfer Pak with no cartridge"),
                        }
                        if let Some(ram) = final_ram_sha256 {
                            println!("Port {port} Transfer Pak Game Boy RAM final {ram}");
                        }
                        if let Some(written) = written {
                            println!("Port {port} Game Boy save written: {written}");
                        }
                    }
                    Some(paks::Report::SnapStation { step, photos_shown }) => {
                        println!(
                            "Port {port} Snap Station at step {step:#04x} with {photos_shown} photos shown"
                        );
                    }
                    None => {}
                }
            }
            if let Some(kiosk) = &kiosk {
                for line in kiosk.lines() {
                    println!("{line}");
                }
            }
            match &save {
                Some(save) => {
                    println!(
                        "Save {} {} bytes initial {} final {}",
                        save.kind, save.bytes, save.initial_sha256, save.final_sha256
                    );
                    if save.busy {
                        println!(
                            "Save operation unfinished. Only committed bytes are reported or exported."
                        );
                    }
                }
                None => println!("Save none"),
            }
            if options.hardware.eeprom_mode == pinch64_core::EepromMode::Buffered {
                println!("Homebrew EEPROM writes buffered until each SI reply");
            }
            if let Some(activity) = eeprom_activity
                && (activity.writes_busy != 0 || activity.reads_busy != 0)
            {
                println!(
                    "EEPROM contention recorded (writes accepted {}, writes busy {}, reads busy {}). Guests can retry busy commands.",
                    activity.writes_accepted, activity.writes_busy, activity.reads_busy
                );
            }
            if options.hardware.expansion_pak {
                println!("Expansion Pak installed");
            }
            if let Some(card) = &sd_card_report {
                card.print();
            }
            if let Some(sha256) = &drive_ipl_sha256 {
                println!("Disk drive IPL SHA-256 {sha256}");
            }
            for change in &disk_change_reports {
                change.print();
            }
            if let Some(disk) = &disk_report {
                disk.print();
            }
            if options.hardware.is_viewer {
                println!("IS-Viewer bytes {}", output.bytes.len());
                println!("IS-Viewer dropped {}", output.dropped);
                if options.until_output.is_some() {
                    println!("Output found {found_output}");
                }
                println!("--- IS-Viewer output ---");
                print!("{}", String::from_utf8_lossy(&output.bytes));
            }
        }
        Format::Json => {
            let mut json = serde_json::json!({
                "format": "pinch64-cartridge-run",
                "version": 2,
                "pinch64_version": env!("CARGO_PKG_VERSION"),
                "host": {
                    "os": std::env::consts::OS,
                    "arch": std::env::consts::ARCH,
                },
                "cartridge_sha256": cartridge_sha256,
                "renderer": device,
                "requested_fields": requests,
                "input": match script_sha256 {
                    Some(sha256) if by_poll => serde_json::json!({
                        "source": "poll_script", "script_sha256": sha256,
                        "consumed": cursor, "error": poll_error,
                    }),
                    Some(sha256) if movie_core.is_some() => serde_json::json!({"source": "movie", "movie_sha256": sha256}),
                    Some(sha256) => serde_json::json!({"source": "script", "script_sha256": sha256}),
                    None => match &route {
                        Some(route) => serde_json::json!({"source": "route", "route_sha256": route.sha256()}),
                        None => serde_json::json!({"source": "default"}),
                    },
                },
                "fields": (first_request as usize..).zip(&fields).map(|(index, field)| field.json(index)).collect::<Vec<_>>(),
                "audio": {
                    "frames": audio_frames,
                    "pcm_sha256": pcm_sha256,
                    "incomplete": audio_incomplete,
                },
                "halt": halt.as_ref().map(|(kind, detail, pc, ticks)| serde_json::json!({
                    "kind": kind,
                    "detail": detail,
                    "pc": pc,
                    "ticks": ticks,
                })),
                "memory": memory.iter().map(|(range, sha256)| serde_json::json!({
                    "physical": hex32(range.physical),
                    "length": range.length,
                    "sha256": sha256,
                })).collect::<Vec<_>>(),
                "scanout_written": scanout_written,
                "save": save.as_ref().map(|save| serde_json::json!({
                    "kind": save.kind,
                    "bytes": save.bytes,
                    "initial_sha256": save.initial_sha256,
                    "final_sha256": save.final_sha256,
                    "changed": save.initial_sha256 != save.final_sha256,
                    "busy": save.busy,
                })),
                "eeprom_activity": eeprom_activity.map(|activity| serde_json::json!({
                    "writes_accepted": activity.writes_accepted,
                    "writes_busy": activity.writes_busy,
                    "reads_busy": activity.reads_busy,
                })),
                "save_written": save_written,
                "state_digest": state_digest,
                "expansion_pak": options.hardware.expansion_pak,
            });
            if options.render_scale != 1 {
                json["render_scale"] = options.render_scale.into();
            }
            // Present only when switched off, so other reports stay as they were.
            if !options.vi_gamma_dither {
                json["vi_gamma_dither"] = false.into();
            }
            #[cfg(feature = "hybrid")]
            if let Some(contract) = &flat_contract {
                json["flat_contract"] = serde_json::json!(contract);
            }
            if let Some(report) = checkpoint_report {
                json["roundtrip"] = report;
            }
            if let Some(state) = &resumed {
                json["state"] = serde_json::json!(state);
            }
            if !state_outs.is_empty() {
                json["states"] = state_outs.json();
            }
            if let Some(shots) = pictures.json() {
                json["shots"] = shots;
            }
            if let Some(route) = &route {
                json["route"] = route.json();
            }
            if options.memory_out.is_some() {
                json["memory_written"] = memory_written.into();
            }
            if let Some((record, written)) = &code_record {
                json["code_record"] = serde_json::json!({
                    "lines": record.lines.len(),
                    "changes": record.changes.len(),
                    "loads": record.loads.len(),
                    "reads": record.reads.len(),
                    "dropped": record.dropped,
                    "written": written,
                    "stores": options.code_stores,
                });
            }
            if let Some((record, counted, written)) = &retire_record {
                json["retire_record"] = serde_json::json!({
                    "from_request": options.retire_from,
                    "requests": counted,
                    "retired": record.retired,
                    "idle_skipped": record.idle_skipped,
                    "instructions": record.instructions.len(),
                    "call_targets": record.call_targets.len(),
                    "written": written,
                });
            }
            if let Some(replay) = &code_replay {
                json["code_replay"] = serde_json::json!({
                    "segments": replay.segments,
                    "captured_steps": replay.captured_steps,
                    "replayed_steps": replay.replayed_steps,
                    "external_bytes": replay.external_bytes,
                    "external_addresses": replay.external_addresses,
                    "rom_bytes": replay.rom_bytes,
                    "past_image_bytes": replay.past_image_bytes,
                    "sp_words": replay.sp_words,
                    "register_mismatches": replay.register_mismatches,
                    "call_register_inputs": replay.call_register_inputs,
                    "exception_exits": replay.exception_exits,
                    "exit_mismatches": replay.exit_mismatches,
                    "words_checked": replay.words_checked,
                    "words_matched": replay.words_matched,
                    "dropped": replay.dropped,
                });
            }
            if let Some(out) = replay_out {
                if code_replay.is_some() {
                    json["code_replay"]["out"] = out.replay_json();
                }
                json["code_replay_out"] = out.to_json();
            }
            if let Some(verify) = &code_verify {
                json["code_verify"] = verify.clone();
            }
            #[cfg(feature = "rdp")]
            if let Some(current) = session.renderer_device() {
                json["renderer_profile"] = serde_json::json!(current.profile);
                json["timing_contract"] = "exact".into();
            }
            if let Some(sha256) = input_sha256 {
                json["input_sha256"] = sha256.into();
            }
            match &symbols {
                Some(Ok((sha256, pc, code, fills))) => {
                    json["symbols"] = serde_json::json!({
                        "sha256": sha256,
                        "pc": pc,
                        "code": code,
                        "fills": fills,
                        "first_exception": first_exception.as_ref().map(|(index, epc)| {
                            serde_json::json!({"request": index, "epc": epc})
                        }),
                    });
                }
                Some(Err(why)) => json["symbols"] = serde_json::json!({ "rejected": why }),
                None => {}
            }
            if paks.iter().any(Option::is_some) {
                json["paks"] = serde_json::json!(paks);
            }
            if !pak_changes.is_empty() {
                json["pak_changes"] = serde_json::json!(pak_changes);
            }
            if let Some(sha256) = &drive_ipl_sha256 {
                json["disk_drive"] = serde_json::json!({ "ipl_sha256": sha256 });
            }
            if !disk_change_reports.is_empty() {
                json["disk_changes"] = serde_json::json!(disk_change_reports);
            }
            if let Some(voice) = &voice {
                json["voice_unit"] = voice.report(&session);
            }
            if let Some(port) = mouse {
                json["mouse"] = serde_json::json!({ "port": port + 1 });
            }
            if let Some(kiosk) = &kiosk {
                json["snap_station"] = kiosk.report(&session, options.paks.snap_station_out());
            }
            if let Some(objective) = memory_objective {
                json["memory_objective"] = objective;
            }
            if let Some(verifier) = &verifier {
                match &movie_core {
                    Some(recorded) => {
                        let running = lower_hex(&pinch64_core::snapshot_schema());
                        let mut report = verifier.json();
                        report["core"] = serde_json::json!({
                            "recorded": recorded,
                            "same": *recorded == running,
                            "running": running,
                        });
                        report["halt"] =
                            serde_json::json!(movie_halt.as_ref().and_then(Option::as_deref));
                        json["movie"] = report;
                    }
                    None => json["verify_trace"] = verifier.json(),
                }
            }
            if let Some(patched) = &patched {
                json["patches"] = patched.json();
            }
            if let Some((cheats, sha256)) = &cheats {
                json["cheats"] = serde_json::json!({
                    "sha256": sha256,
                    "codes": cheats.len(),
                    "stores": cheat_stores,
                    "skipped": cheat_skips,
                });
            }
            if let Some(out) = &movie_out {
                json["movie_out"] = serde_json::json!({
                    "requests": out.requests,
                    "written": out.sha256.is_some(),
                    "sha256": out.sha256,
                });
            }
            #[cfg(feature = "native-cpu")]
            if let Some(cpu) = &native {
                json["execution"] = crate::result::native_execution(cpu.stats());
                if let Some(interval) = interval_report {
                    json["execution"]["interval"] = interval;
                }
            }
            #[cfg(feature = "native-rsp")]
            if let Some(report) = rsp_prepare {
                json["rsp_prepare"] = report;
            }
            #[cfg(feature = "native-rsp")]
            if let Some(report) = rsp_spans_out {
                json["rsp_spans_out"] = report;
            }
            #[cfg(feature = "native-rsp")]
            if let Some(stats) = rsp_blocks {
                json["rsp_blocks"] = stats;
            }
            if let Some(card) = &sd_card_report {
                json["sd_card"] = card.json();
            }
            if let Some(disk) = &disk_report {
                json["disk"] = disk.json();
            }
            if options.hardware.eeprom_mode == pinch64_core::EepromMode::Buffered {
                json["buffered_eeprom"] = true.into();
            }
            if options.hardware.is_viewer {
                json["is_viewer"] = serde_json::json!({
                    "output": String::from_utf8_lossy(&output.bytes),
                    "bytes": output.bytes.len(),
                    "dropped": output.dropped,
                });
                if options.until_output.is_some() {
                    json["is_viewer"]["output_found"] = found_output.into();
                }
            }
            println!("{json}");
        }
    }
    if let Some(error) = sd_card_report.and_then(crate::sd_card::Report::export_error) {
        problems.push(error);
    }
    if let Some(error) = disk_report.and_then(crate::disk::Report::export_error) {
        problems.push(error);
    }
    if let Some(text) = options.until_output
        && !found_output
    {
        problems.push(format!("--until-output: {text:?} did not appear"));
    }
    for problem in &problems {
        eprintln!("{problem}");
    }
    // With --until-output, finding the text is the success condition, so a
    // halt after it appeared (in the same request) does not fail the run.
    let halted = halt.is_some() && options.until_output.is_none() && !halt_reproduced;
    Ok(if halted || !problems.is_empty() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

/// The kind of a halt that a movie can record: a guest-side stop, which
/// the same core reproduces from the same input. A renderer failure
/// depends on the host, so it has none. The kind, `stalled_` prefix
/// included, is part of the movie format.
fn movie_halt_kind(halt: &Halt) -> Option<String> {
    match halt {
        Halt::Machine(_) | Halt::Stalled(_) => Some(describe_halt(halt).0),
        #[allow(unreachable_patterns)]
        _ => None,
    }
}

/// The halt's kind, plus the machine stop or renderer error behind it.
fn describe_halt(halt: &Halt) -> (String, Option<String>) {
    let machine = |prefix: &str, exit| {
        let (reason, detail) = stop_reason(exit);
        (format!("{prefix}{reason}"), detail)
    };
    match halt {
        Halt::Machine(exit) => machine("", *exit),
        Halt::Stalled(exit) => machine("stalled_", *exit),
        #[cfg(feature = "rdp")]
        Halt::Render(error) => (String::from("render"), Some(error.to_string())),
        // Cargo unifies features: `pinch64-host/rdp` can be on while this
        // crate's `rdp` is off, and then `Halt::Render` exists here too.
        #[allow(unreachable_patterns)]
        other => (String::from("other"), Some(format!("{other:?}"))),
    }
}

type Booted = (CartridgeSession, Option<pinch64_host::movie::Cartridge>);

/// The 64DD a session booted with, as a movie line: its IPL and the disk
/// in the drive, by SHA-256.
fn drive_line(session: &CartridgeSession) -> Option<pinch64_host::movie::DiskDrive> {
    let machine = session.machine();
    machine
        .disk_drive_ipl()
        .map(|ipl| pinch64_host::movie::DiskDrive {
            ipl: lower_hex(&ipl.sha256()),
            disk: machine.disk_image().map(|disk| lower_hex(&disk.sha256())),
        })
}

fn boot_disk_drive(
    options: &RunOptions,
    bytes: Vec<u8>,
    accessory: Option<pinch64_host::Accessory>,
) -> Result<Booted, String> {
    let disk = options
        .disk
        .map(|path| crate::read_disk_image(path, options.format))
        .transpose()?;
    pinch64_core::DiskDriveIpl::new(bytes.into())
        .map_err(|error| format!("{}: 64DD IPL: {error}", options.image.display()))
        .and_then(|ipl| {
            CartridgeSession::boot_disk_drive(ipl, disk, options.hardware, accessory)
                .map(|session| (session, None))
                .map_err(|error| format!("{}: {error}", options.image.display()))
        })
        .inspect_err(|_| options.format.startup_failure(StartupStage::Boot))
}

fn boot_cartridge(
    options: &RunOptions,
    bytes: Vec<u8>,
    save: Option<Box<[u8]>>,
    movie_cartridge: Option<pinch64_host::movie::Cartridge>,
    accessory: Option<pinch64_host::Accessory>,
) -> Result<Booted, String> {
    let image = pinch64_core::CartridgeImage::from_bytes(bytes)
        .map_err(pinch64_host::CartridgeLoadError::Image)
        .inspect_err(|_| options.format.startup_failure(StartupStage::Boot))
        .map_err(|error| format!("{}: {error}", options.image.display()))?;
    // Compare before boot, which refuses a save that does not fit the board
    // this build resolves, so that the reason names the movie.
    let cartridge = pinch64_host::movie::Cartridge::of(&image);
    if let Some(recorded) = movie_cartridge
        && recorded != cartridge
    {
        options.format.startup_failure(StartupStage::Input);
        return Err(format!(
            "--movie {}: the movie was recorded where the core resolved this image as `{recorded}`, but this build resolves `{cartridge}`; it would run another machine, so record the run again with this build",
            options.movie.expect("read").display()
        ));
    }
    let drive = options
        .disk_drive_ipl
        .map(|path| {
            let ipl = crate::read_disk_drive_ipl(path, options.format)?;
            let disk = options
                .disk
                .map(|path| crate::read_disk_image(path, options.format))
                .transpose()?;
            Ok::<_, String>((ipl, disk))
        })
        .transpose()?;
    match drive {
        Some((ipl, disk)) => CartridgeSession::boot_image_with_disk_drive(
            image,
            save,
            options.hardware,
            accessory,
            ipl,
            disk,
        ),
        None => CartridgeSession::boot_image(image, save, options.hardware, accessory),
    }
    .map(|session| (session, Some(cartridge)))
    .inspect_err(|_| options.format.startup_failure(StartupStage::Boot))
    .map_err(|error| format!("{}: {error}", options.image.display()))
}

#[cfg(feature = "rdp")]
fn attach_renderer(
    session: &mut CartridgeSession,
    expansion_pak: bool,
    scale: u32,
    vi_gamma_dither: bool,
    count_draws: bool,
    format: Format,
) -> Result<String, String> {
    let scale = match scale {
        1 => pinch64_host::RenderScale::Native,
        2 => pinch64_host::RenderScale::Double,
        _ => {
            format.startup_failure(StartupStage::Renderer);
            return Err(format!("--render-scale: {scale} is not 1 or 2"));
        }
    };
    let mut renderer =
        pinch64_host::Renderer::scaled(pinch64_host::RdpDevice::Own, expansion_pak, scale)
            .map_err(|error| {
                if let Some(mut report) = format.startup_report(StartupStage::Renderer) {
                    if let pinch64_host::RdpError::Capability(reason) = error {
                        report["renderer_refusal"] = serde_json::json!(reason);
                    }
                    println!("{report}");
                }
                format!("--render: no usable Vulkan device: {error}")
            })?;
    if count_draws {
        renderer.enable_draw_counts();
    }
    // The session keeps this for every renderer it builds after a restore.
    renderer.set_vi_gamma_dither(vi_gamma_dither);
    let device = renderer.rdp().device().to_string();
    if !session.attach_renderer(renderer) {
        format.startup_failure(StartupStage::Renderer);
        return Err(String::from("--render: the renderer could not be attached"));
    }
    Ok(device)
}

#[cfg(not(feature = "rdp"))]
fn attach_renderer(
    _: &mut CartridgeSession,
    _: bool,
    _: u32,
    _: bool,
    _: bool,
    format: Format,
) -> Result<String, String> {
    format.startup_failure(StartupStage::Renderer);
    Err(String::from(
        "--render: this build has no renderer; rebuild pinch64-headless with --features rdp",
    ))
}

#[cfg(feature = "rdp")]
fn scanout(session: &CartridgeSession) -> Option<Scanout> {
    let frame = session.frame()?;
    Some(Scanout {
        width: frame.width,
        height: frame.height,
        rgb: frame
            .rgba
            .iter()
            .flat_map(|&[r, g, b, _]| [r, g, b])
            .collect(),
    })
}

#[cfg(not(feature = "rdp"))]
fn scanout(_: &CartridgeSession) -> Option<Scanout> {
    None
}

/// Largest controller script read by `--input`.
const INPUT_READ_LIMIT: u64 = 16 * 1024 * 1024;

/// Read and parse an input script: a poll-input script with `poll`,
/// otherwise a desktop-format script. Returns its SHA-256 too.
fn load_script(path: &Path, poll: bool) -> Result<(Script, String), String> {
    let bytes = crate::case::read_bounded(path, INPUT_READ_LIMIT, "input script")
        .map_err(|error| error.to_string())?;
    let sha256 = sha256_hex(&bytes);
    let text = String::from_utf8(bytes)
        .map_err(|_| format!("{}: the input script is not UTF-8", path.display()))?;
    let script = if poll {
        poll_input::parse(&text)
    } else {
        Script::parse(&text)
    }
    .map_err(|error| format!("{}: {error}", path.display()))?;
    Ok((script, sha256))
}

/// Refuse a script for another cartridge, start or launch, or one that ends
/// before `fields`. Returns the clock a recorded boot names, which `start`
/// now names too. `label` prefixes errors.
fn check_script(
    label: &str,
    script: Script,
    cartridge: &str,
    start: &mut Start,
    fields: Option<u32>,
    hardware: LaunchHardware,
    // Attached media a declared start excludes: what it is and its option.
    attached: &[(&str, &str)],
) -> Result<(Script, Option<pinch64_core::CartridgeClock>), String> {
    let clock = start.adopt_recorded_clock(script.start());
    script
        .check(cartridge, start)
        .map_err(|error| format!("{label}: {error}"))?;
    // A declared cartridge start always represents a console without IS-Viewer.
    if script.start().is_some() && hardware.is_viewer {
        return Err(format!(
            "{label}: the input script declares a start without IS-Viewer; omit --is-viewer to replay it"
        ));
    }
    if script.start().is_some()
        && let Some((what, option)) = attached.first()
    {
        return Err(format!(
            "{label}: the input script declares a start without {what}; omit {option} to replay it"
        ));
    }
    if let (Some(fields), Some(end)) = (fields, script.end())
        && end < u64::from(fields)
    {
        return Err(format!(
            "{label}: the input script ends before field {end}; request at most {end} fields"
        ));
    }
    Ok((script, clock))
}

/// The result of `--movie-out`: the movie's request count and the file's
/// SHA-256 once written.
struct MovieOut {
    requests: usize,
    sha256: Option<String>,
}

/// What a recorded run adds to its script: the Voice Recognition Unit and
/// what was said to it, the Pak changes it made, the cheat codes it
/// applied, the kind of a halt that ended it, and each request's trace row.
struct Recorded {
    drive: Option<pinch64_host::movie::DiskDrive>,
    disks: Vec<pinch64_host::movie::DiskEvent>,
    devices: pinch64_host::movie::Devices,
    voice: Option<pinch64_host::movie::VoiceUnit>,
    paks: Vec<pinch64_host::movie::PakEvent>,
    cheats: Option<pinch64_host::cheats::Cheats>,
    presses: Vec<u32>,
    halt: Option<String>,
    rows: Vec<String>,
}

/// Write the movie of a complete run, or say why the run cannot be
/// recorded. Returns `None` when nothing was written, after adding the
/// reason to `problems`.
fn write_movie(
    path: &Path,
    recorder: Recorder,
    complete: Result<Recorded, String>,
    render: Option<u32>,
    cartridge: pinch64_host::movie::Cartridge,
    problems: &mut Vec<String>,
) -> Option<MovieOut> {
    use pinch64_host::movie::{CheatParts, DriveParts, Movie, Render};
    let Recorded {
        drive,
        disks,
        devices,
        voice,
        paks,
        cheats,
        presses,
        halt,
        rows,
    } = complete
        .map_err(|error| {
            problems.push(format!(
                "--movie-out: {error}, so {} was not written",
                path.display()
            ));
        })
        .ok()?;
    let script = recorder.finish(rows.len() as u64);
    let movie = Movie::new(
        &pinch64_core::snapshot_schema(),
        render.map_or(Render::Off, Render::Scale),
        cartridge,
        &script,
        DriveParts {
            drive: drive.as_ref(),
            disks: &disks,
        },
        &devices,
        voice.as_ref(),
        &paks,
        CheatParts {
            cheats: cheats.as_ref(),
            presses: &presses,
        },
        halt.as_deref(),
        &rows,
    )
    .map_err(|error| problems.push(format!("--movie-out: {error}")))
    .ok()?;
    let text = movie.to_text();
    match write_new_private(path, text.as_bytes()) {
        Ok(()) => Some(MovieOut {
            requests: rows.len(),
            sha256: Some(sha256_hex(text.as_bytes())),
        }),
        Err(error) => {
            problems.push(format!("--movie-out {}: {error}", path.display()));
            None
        }
    }
}

/// The patches a run applied, for its report.
pub(crate) struct Patched {
    /// The canonical SHA-256 of the image before the patches, if the file
    /// was a cartridge image.
    original_sha256: Option<String>,
    /// Each patch's file SHA-256 and the view of its source that matched.
    pub(crate) patches: Vec<(String, pinch64_host::patch::SourceView)>,
}

impl Patched {
    fn view(view: pinch64_host::patch::SourceView) -> &'static str {
        match view {
            pinch64_host::patch::SourceView::AsGiven => "as_given",
            pinch64_host::patch::SourceView::Canonical => "canonical",
        }
    }

    fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "original_sha256": self.original_sha256,
            "applied": self.patches.iter().map(|(sha256, view)| serde_json::json!({
                "sha256": sha256,
                "source": Self::view(*view),
            })).collect::<Vec<_>>(),
        })
    }

    fn text(&self) -> String {
        let list: Vec<String> = self
            .patches
            .iter()
            .map(|(sha256, view)| format!("{sha256} ({})", Self::view(*view)))
            .collect();
        format!(
            "Patched from {} with {}",
            self.original_sha256
                .as_deref()
                .unwrap_or("an image that is not a cartridge"),
            list.join(", ")
        )
    }
}

/// Read, check and apply the `--patch` files in order to the raw image,
/// before boot, holding one patch at a time. Nothing is written, so a
/// refusal leaves every file as it was.
pub(crate) fn apply_patches(
    paths: &[std::path::PathBuf],
    format: Format,
    bytes: Vec<u8>,
) -> Result<(Vec<u8>, Patched), String> {
    let original_sha256 = pinch64_core::CartridgeImage::from_bytes(bytes.clone())
        .ok()
        .map(|image| lower_hex(&image.sha256()));
    let fail = |error: String| {
        format.startup_failure(StartupStage::Input);
        error
    };
    let mut current = bytes;
    let mut patches = Vec::new();
    for path in paths {
        let label = format!("--patch {}", path.display());
        let patch =
            crate::case::read_bounded(path, pinch64_host::patch::PATCH_READ_LIMIT, "--patch")
                .map_err(|error| fail(error.to_string()))?;
        let sha256 = sha256_hex(&patch);
        let patch = pinch64_host::patch::Bps::parse(patch)
            .map_err(|error| fail(format!("{label}: {error}")))?;
        let (result, view) = pinch64_host::patch::apply(current, &patch)
            .map_err(|error| fail(format!("{label}: {error}")))?;
        current = result;
        patches.push((sha256, view));
    }
    // Name the patches, not the image file, if their result is no cartridge.
    let signature = current.first_chunk::<4>().copied().unwrap_or_default();
    pinch64_core::CartridgeImage::check_layout(signature, current.len())
        .map_err(|error| fail(format!("--patch: the patched image: {error}")))?;
    Ok((
        current,
        Patched {
            original_sha256,
            patches,
        },
    ))
}

/// As in the player. The largest file RetroArch offers is under 1 MiB.
const CHEATS_READ_LIMIT: u64 = 4 << 20;

/// Read and check a cheat file before boot against the installed RDRAM.
/// Returns the cheats and the file's SHA-256.
fn read_cheats(
    path: &Path,
    expansion_pak: bool,
) -> Result<(pinch64_host::cheats::Cheats, String), String> {
    let bytes = crate::case::read_bounded(path, CHEATS_READ_LIMIT, "--cheats")
        .map_err(|error| error.to_string())?;
    let sha256 = sha256_hex(&bytes);
    let label = format!("--cheats {}", path.display());
    let text = String::from_utf8(bytes).map_err(|_| format!("{label}: not UTF-8 text"))?;
    let rdram = if expansion_pak { 8 << 20 } else { 4 << 20 };
    let cheats = pinch64_host::cheats::Cheats::parse(&text, rdram)
        .map_err(|error| format!("{label}: {error}"))?;
    Ok((cheats, sha256))
}

/// A movie is the script plus one trace row per request. 64 MiB holds
/// more than 250,000 rows, over an hour of NTSC fields.
const MOVIE_READ_LIMIT: u64 = 64 * 1024 * 1024;

/// Read and parse a movie before boot, and refuse one recorded with other
/// rendering: `render` is this run's launch scale, or `None` without
/// rendering. Returns the movie and the file's SHA-256.
fn read_movie(
    path: &Path,
    render: Option<u32>,
) -> Result<(pinch64_host::movie::Movie, String), String> {
    use pinch64_host::movie::{Movie, Render};
    let bytes = crate::case::read_bounded(path, MOVIE_READ_LIMIT, "--movie")
        .map_err(|error| error.to_string())?;
    let sha256 = sha256_hex(&bytes);
    let label = format!("--movie {}", path.display());
    let text = String::from_utf8(bytes).map_err(|_| format!("{label}: not UTF-8 text"))?;
    let movie = Movie::parse(&text).map_err(|error| format!("{label}: {error}"))?;
    let wanted = render.map_or(Render::Off, Render::Scale);
    if movie.render() != wanted {
        let flags = |render| match render {
            Render::Off => "no --render".to_owned(),
            Render::Scale(1) => "--render".to_owned(),
            Render::Scale(scale) => format!("--render --render-scale {scale}"),
        };
        return Err(format!(
            "{label}: the movie was recorded with {}, but this run has {}",
            flags(movie.render()),
            flags(wanted)
        ));
    }
    Ok((movie, sha256))
}

/// Largest save board: 128 KiB of FlashRAM or linear SRAM.
const SAVE_READ_LIMIT: u64 = 128 * 1024;

/// The save board's committed bytes, digested at boot and after the run.
struct SaveReport {
    kind: &'static str,
    bytes: usize,
    initial_sha256: String,
    final_sha256: String,
    busy: bool,
}

/// The kind of the session's save board and its committed bytes, or `None`
/// for an image without one. Bytes are in the board's own order, as
/// `CartridgeSession::save` gives them.
fn save_board(session: &CartridgeSession) -> Option<(&'static str, &[u8])> {
    let machine = session.machine();
    let (kind, bytes) = if let Some(bytes) = machine.cartridge_eeprom_bytes() {
        ("eeprom", bytes)
    } else if let Some(bytes) = machine.cartridge_sram_bytes() {
        ("sram", bytes)
    } else {
        ("flashram", machine.cartridge_flashram()?.as_slice())
    };
    debug_assert_eq!(session.save(), Some(bytes));
    Some((kind, bytes))
}

/// One JSON object per line in guest-tick order, a load before a fill at
/// the same tick. Addresses are `0x` hex as in the report's `memory`; line
/// bytes are lowercase hex. With `stores`, each line also lists the PC of the
/// store behind each word, or `null`. A failed write removes the file this
/// run created.
fn write_code_record(
    path: &Path,
    record: &pinch64_core::CodeRecord,
    stores: bool,
) -> std::io::Result<()> {
    write_new(path, |file| write_code_entries(file, record, stores))
}

/// What a retire record file says of its run beside the counts.
struct RetireHeader<'a> {
    cartridge_sha256: &'a str,
    from_request: u32,
    requests: u32,
}

/// One JSON document, `pinch64-retire-record` version 2. `instructions`
/// holds `[pc, word, count]` in order of PC and then word, one per line,
/// `call_targets` holds `[pc, word]` in the same order, and `idle` holds
/// `[pc, count]` in order of PC. A PC is the low 32 bits of the virtual
/// address, in decimal like every number here. Version 1 had no `idle`.
fn write_retire_record(
    file: &std::fs::File,
    header: &RetireHeader,
    record: &pinch64_core::RetireRecord,
) -> std::io::Result<()> {
    use std::io::Write;
    let mut out = std::io::BufWriter::new(file);
    writeln!(
        out,
        "{{\"format\":\"pinch64-retire-record\",\"version\":2,\"cartridge_sha256\":\"{}\",\"from_request\":{},\"requests\":{},\"retired\":{},\"idle_skipped\":{},",
        header.cartridge_sha256,
        header.from_request,
        header.requests,
        record.retired,
        record.idle_skipped
    )?;
    write!(out, "\"instructions\":[")?;
    for (index, (pc, word, count)) in record.instructions.iter().enumerate() {
        let comma = if index == 0 { "" } else { "," };
        write!(out, "{comma}\n[{pc},{word},{count}]")?;
    }
    write!(out, "\n],\n\"call_targets\":[")?;
    for (index, (pc, word)) in record.call_targets.iter().enumerate() {
        let comma = if index == 0 { "" } else { "," };
        write!(out, "{comma}\n[{pc},{word}]")?;
    }
    write!(out, "\n],\n\"idle\":[")?;
    for (index, (pc, count)) in record.idle.iter().enumerate() {
        let comma = if index == 0 { "" } else { "," };
        write!(out, "{comma}\n[{pc},{count}]")?;
    }
    writeln!(out, "\n]}}")?;
    out.flush()
}

fn write_new_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_new(path, |mut file| std::io::Write::write_all(&mut file, bytes))
}

/// Create a new file readable only by its owner on Unix, and remove it if
/// writing fails.
fn write_new(
    path: &Path,
    write: impl FnOnce(&std::fs::File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(path)?;
    let written = write(&file).and_then(|()| file.sync_all());
    if written.is_err() {
        drop(file);
        let _ = std::fs::remove_file(path);
    }
    written
}

fn write_code_entries(
    file: &std::fs::File,
    record: &pinch64_core::CodeRecord,
    stores: bool,
) -> std::io::Result<()> {
    use std::io::Write;
    let mut out = std::io::BufWriter::new(file);
    #[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
    enum Entry {
        Load,
        Read,
        Line,
    }
    // Order small keys rather than whole entries. A stable sort keeps each
    // list's own order and puts a load before a read before a fill at the
    // same tick, even if a restore made the record's times step back.
    let mut order: Vec<(u64, Entry, usize)> = record
        .loads
        .iter()
        .enumerate()
        .map(|(index, load)| (load.at.ticks(), Entry::Load, index))
        .chain(
            record
                .reads
                .iter()
                .enumerate()
                .map(|(index, read)| (read.at.ticks(), Entry::Read, index)),
        )
        .chain(
            record
                .lines
                .iter()
                .enumerate()
                .map(|(index, line)| (line.at.ticks(), Entry::Line, index)),
        )
        .collect();
    order.sort_by_key(|&(ticks, entry, _)| (ticks, entry));
    for (_, entry, index) in order {
        let json = if entry == Entry::Read {
            let read = &record.reads[index];
            serde_json::json!({"read": {
                "ticks": read.at.ticks(),
                "pc": hex32(read.pc),
                "cartridge": hex32(read.cartridge),
                "length": read.length,
            }})
        } else if entry == Entry::Line {
            let line = &record.lines[index];
            let mut json = serde_json::json!({"line": {
                "ticks": line.at.ticks(),
                "physical": hex32(line.physical.0),
                "bytes": lower_hex(&line.bytes),
            }});
            if stores {
                json["line"]["stores"] = line.stores.map(|pc| pc.map(hex32)).into();
                json["line"]["rom"] = line.rom.map(|address| address.map(hex32)).into();
            }
            json
        } else {
            let load = &record.loads[index];
            serde_json::json!({"load": {
                "ticks": load.at.ticks(),
                "cartridge": hex32(load.cartridge),
                "dram": hex32(load.dram),
                "length": load.length,
            }})
        };
        writeln!(out, "{json}")?;
    }
    out.flush()
}

fn write_save(path: &Path, bytes: &[u8]) -> Result<(), String> {
    pinch64_host::write_state(path, bytes)
        .map_err(|error| format!("--save-out {}: {error}", path.display()))
}

/// Binary PPM (P6): a header, then exactly the bytes `rgb_sha256` covers.
fn write_ppm(path: &Path, scanout: &Scanout) -> Result<(), pinch64_host::WriteStateError> {
    // A writable directory alone can permit replacing a read-only file.
    // Keep the original access check without truncating the previous frame.
    if path.try_exists()? {
        std::fs::OpenOptions::new().write(true).open(path)?;
    }
    let mut ppm = format!("P6\n{} {}\n255\n", scanout.width, scanout.height).into_bytes();
    ppm.extend_from_slice(&scanout.rgb);
    pinch64_host::write_state(path, &ppm)
}

#[cfg(feature = "native-rsp")]
fn rsp_prepare_inputs<'a>(
    options: &RunOptions<'a>,
) -> impl Iterator<Item = (&'static str, &'a Path)> {
    options
        .rsp_prepare
        .iter()
        .map(|p| ("--rsp-prepare", p.as_path()))
}

#[cfg(not(feature = "native-rsp"))]
fn rsp_prepare_inputs<'a>(_: &RunOptions<'a>) -> std::iter::Empty<(&'static str, &'a Path)> {
    std::iter::empty()
}
