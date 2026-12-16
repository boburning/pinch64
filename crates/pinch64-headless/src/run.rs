// SPDX-License-Identifier: GPL-3.0-or-later

//! `pinch64 cartridge run`: boot a cartridge through the host session, run a
//! declared number of VI field requests, and report digests of what the guest
//! produced.
//!
//! The session is the same `pinch64_host::CartridgeSession` the desktop
//! adapter uses, so a digest here describes the canonical machine, not a
//! separate headless model.

mod paks;
pub use paks::PakOptions;
mod objective;
pub use objective::{MemoryObjective, parse_memory_objective};

use crate::Format;
use crate::result::{Outcome, hex32, hex64, lower_hex, stop_reason};
use pinch64_core::{ControllerState, IsViewerOutput, PhysicalAddress};
use pinch64_host::script::{Script, Start};
use pinch64_host::{CartridgeField, CartridgeSession, Halt, LaunchHardware, sha256_hex};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// A guest physical range whose bytes are digested after the last request.
#[derive(Clone, Copy, Debug)]
pub struct MemoryRange {
    pub physical: u32,
    pub length: u32,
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
    pub fields: u32,
    #[cfg(feature = "native-cpu")]
    pub native_cpu: bool,
    pub render: bool,
    pub rdp_draws: bool,
    pub replay_trace: bool,
    pub controller_polls: bool,
    pub cpu_exceptions: bool,
    pub memory: &'a [MemoryRange],
    pub until_memory: Option<&'a MemoryObjective>,
    pub vi_memory: Option<u32>,
    pub scanout: Option<&'a PathBuf>,
    /// The save board's committed bytes at boot.
    pub save: Option<&'a Path>,
    /// Where to write the save board's committed bytes after the run.
    pub save_out: Option<&'a Path>,
    pub paks: &'a PakOptions,
    pub hardware: LaunchHardware,
    /// With an IS-Viewer: stop after the request in which this text appears.
    pub until_output: Option<&'a str>,
    /// A per-field controller script for ports 1–4, in the desktop's format.
    pub input: Option<&'a Path>,
    /// A raw SD card image for an attached SummerCart64 board.
    pub sd_card: Option<&'a Path>,
    /// A new file for the SD card image with the guest's writes applied.
    pub sd_card_out: Option<&'a Path>,
    pub format: Format,
}

#[derive(serde::Serialize)]
struct Poll {
    guest_ticks: u64,
    bytes: Box<[u8]>,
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
    vi_memory: Option<Box<ViMemory>>,
    exceptions: Option<Box<Exceptions>>,
    polls: Option<Box<[Option<Poll>; 4]>>,
    #[cfg(feature = "rdp")]
    draws: Option<Box<pinch64_host::RdpDraws>>,
    audio: Option<AudioDigest>,
    replay_trace: Option<String>,
}

impl FieldRecord {
    fn json(&self, index: usize) -> serde_json::Value {
        let mut record = serde_json::json!({
            "index": index + 1,
            "outcome": self.outcome,
            "ticks": self.ticks,
            "scanout": self.scanout.as_ref().map(|scanout| serde_json::json!({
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
        if let Some(trace) = &self.replay_trace {
            record["replay_trace"] = trace.as_str().into();
        }
        if let Some(exceptions) = &self.exceptions {
            record["cpu_exceptions"] = exceptions.json();
        }
        if let Some(polls) = &self.polls {
            record["polls"] = serde_json::json!(polls);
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

#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum StartupStage {
    OutputPaths,
    ReadImage,
    ReadSave,
    ReadPak,
    Boot,
    Input,
    Renderer,
}

pub fn run(options: &RunOptions) -> Result<ExitCode, String> {
    // Preserve the original error for local stderr. Never embed paths, script
    // contents or driver messages in the machine-readable result.
    let failed = |stage: StartupStage| {
        if matches!(options.format, Format::Json) {
            let outcome = if matches!(stage, StartupStage::Renderer) && !cfg!(feature = "rdp") {
                Outcome::Unsupported
            } else {
                Outcome::Error
            };
            let report = serde_json::json!({
                "format": "pinch64-cartridge-startup",
                "version": 1,
                "outcome": outcome,
                "stage": stage,
                "requests_attempted": 0,
            });
            println!("{report}");
        }
    };

    let inputs: Vec<_> = [
        options.save.map(|p| ("--save", p)),
        Some(("cartridge image", options.image)),
        options.input.map(|p| ("--input", p)),
        options.sd_card.map(|p| ("--sd-card", p)),
    ]
    .into_iter()
    .flatten()
    .chain(options.paks.files())
    .collect();
    let outputs: Vec<_> = [
        options.save_out.map(|p| ("--save-out", p)),
        options.scanout.map(|p| ("--scanout", p.as_path())),
        options.sd_card_out.map(|p| ("--sd-card-out", p)),
    ]
    .into_iter()
    .flatten()
    .chain(options.paks.outputs())
    .collect();
    pinch64_host::check_output_paths(&inputs, &outputs)
        .inspect_err(|_| failed(StartupStage::OutputPaths))?;
    if let Some(out) = options.sd_card_out
        && out.symlink_metadata().is_ok()
    {
        failed(StartupStage::OutputPaths);
        return Err(format!(
            "--sd-card-out: {} already exists; name a new file",
            out.display()
        ));
    }
    let sd_card = match options.sd_card {
        Some(path) => {
            Some(crate::sd_card::read(path).inspect_err(|_| failed(StartupStage::ReadImage))?)
        }
        None => None,
    };
    let bytes = crate::case::read_bounded(
        options.image,
        pinch64_core::CARTRIDGE_ROM_MAX_BYTES as u64,
        "cartridge image",
    )
    .inspect_err(|_| failed(StartupStage::ReadImage))
    .map_err(|error| error.to_string())?;
    let save = match options.save {
        Some(path) => Some(
            crate::case::read_bounded(path, SAVE_READ_LIMIT, "save file")
                .inspect_err(|_| failed(StartupStage::ReadSave))
                .map_err(|error| error.to_string())?
                .into_boxed_slice(),
        ),
        None => None,
    };
    let save_id = save.as_deref().map(sha256_hex);
    let mut accessories = options
        .paks
        .read()
        .inspect_err(|_| failed(StartupStage::ReadPak))?;
    let mut session =
        CartridgeSession::boot_with_accessory(bytes, save, options.hardware, accessories[0].take())
            .inspect_err(|_| failed(StartupStage::Boot))
            .map_err(|error| format!("{}: {error}", options.image.display()))?;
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
    let initial_paks = paks::identities(&session);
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
    let script = match options.input {
        Some(path) => Some(
            load_script(
                path,
                &lower_hex(&session.cartridge_sha256()),
                &mut start,
                options.fields,
                options.hardware,
                options.sd_card.is_some(),
            )
            .map(|(script, clock)| {
                // A recorded clock replaces the default before any field.
                if let Some(clock) = clock {
                    assert!(
                        session.set_cartridge_clock(clock),
                        "a booted session with a clock accepts a whole-second state"
                    );
                }
                script
            })
            .inspect_err(|_| failed(StartupStage::Input))?,
        ),
        None => None,
    };
    let initial_save = session.save().map(sha256_hex);
    let device = if options.render {
        Some(
            attach_renderer(
                &mut session,
                options.hardware.expansion_pak,
                options.rdp_draws,
            )
            .inspect_err(|_| failed(StartupStage::Renderer))?,
        )
    } else {
        None
    };

    #[cfg(feature = "native-cpu")]
    let mut native = options.native_cpu.then(pinch64_core::NativeCpu::default);
    let mut fields = Vec::new();
    let mut halt = None;
    // Each field keeps only its digest; the latest image is kept for --scanout.
    let mut last = None;
    let mut output = IsViewerOutput::default();
    let mut found_output = false;
    let mut memory_sample = None;
    // Every captured frame of the run, in order, for the whole-run digest.
    let mut pcm = Sha256::new();
    let mut audio_frames = 0usize;
    let mut audio_incomplete = false;
    let diag_from: Option<u32> = std::env::var("P64_DIAG_FROM_FIELD").ok().and_then(|v| v.parse().ok());
    for index in 0..options.fields {
        if diag_from == Some(index) { eprintln!("p64-diag enable at field index {index}"); pinch64_core::pdiag::enable(); }
        {
            use std::sync::atomic::Ordering::Relaxed;
            let dump_fields: Vec<u32> = std::env::var("P64_DUMP_FIELDS").ok().map(|v| v.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or_default();
            let c: Vec<u64> = pinch64_core::pdiag::COUNTS.iter().map(|c| c.swap(0, Relaxed)).collect();
            if index < 40 || dump_fields.contains(&index) || dump_fields.contains(&(index.wrapping_sub(1))) {
                eprintln!("p64-field done={} vi_intr={} si_up={} si_rd={} mi_mask_w={}", index.wrapping_sub(1) as i32, c[0], c[1], c[2], c[3]);
            }
            pinch64_core::pdiag::FIELD.store(index, Relaxed);
            if dump_fields.contains(&index) {
                pinch64_core::pdiag::LOOP_SNAP.store(true, Relaxed);
                let cpu = session.machine().observe_cpu();
                let regs: Vec<String> = (0..32u8).map(|i| format!("r{i}={:#x}", cpu.register(i).unwrap_or(0))).collect();
                eprintln!("p64-dump field={index} pc={:#x} {}", cpu.pc.0, regs.join(" "));
                if let Some(e) = session.machine().exception_registers() { eprintln!("p64-dump field={index} epc={:#x} cause={:#x}", e.epc.0, e.cause); }
                if let Ok(dir) = std::env::var("P64_DUMP_DIR") {
                    let mut ram = Vec::with_capacity(8 << 20);
                    for a in (0..(8u32 << 20)).step_by(4) {
                        match session.machine().observe_word(PhysicalAddress(a)) { Some(w) => ram.extend(w.to_be_bytes()), None => break }
                    }
                    let path = std::path::Path::new(&dir).join(format!("ram-{index}.bin"));
                    eprintln!("p64-dump wrote {} bytes to {} ok={}", ram.len(), path.display(), std::fs::write(&path, &ram).is_ok());
                }
            }
        }
        let poll_start = options
            .controller_polls
            .then(|| session.machine().observe_cpu().time.ticks());
        let ports = script.as_ref().map_or_else(
            || [Some(ControllerState::default()), None, None, None],
            |script| script.ports_at(u64::from(index)),
        );
        let mut exceptions = Exceptions::default();
        let mut record = |registers| {
            exceptions.count += 1;
            exceptions.first.get_or_insert(registers);
        };
        let observe = options
            .cpu_exceptions
            .then_some(&mut record as &mut dyn FnMut(_));
        #[cfg(feature = "native-cpu")]
        let outcome = if let Some(cpu) = &mut native {
            session.run_native_field_observing_exceptions(ports, cpu, observe)
        } else {
            session.run_field_observing_exceptions(ports, observe)
        };
        #[cfg(not(feature = "native-cpu"))]
        let outcome = session.run_field_observing_exceptions(ports, observe);
        // Drain the capture every request so it never fills and drops frames.
        let batches = session.take_audio();
        let audio = batches.last().map(|last| {
            let mut bytes = Vec::new();
            for batch in &batches {
                bytes.extend(pcm_be(&batch.samples));
            }
            pcm.update(&bytes);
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
                pcm_sha256: sha256_hex(&bytes),
                incomplete,
            }
        });
        let drained = session.take_is_viewer_output();
        if let Some(text) = options.until_output {
            // Search only where the new bytes can complete a match.
            let from = output
                .bytes
                .len()
                .saturating_sub(text.len().saturating_sub(1));
            output.bytes.extend_from_slice(&drained.bytes);
            found_output = crate::contains_bytes(&output.bytes[from..], text.as_bytes());
        } else {
            output.bytes.extend_from_slice(&drained.bytes);
        }
        output.dropped += drained.dropped;
        let ticks = session.machine().observe_cpu().time.ticks();
        let vi_memory = match (options.vi_memory, &outcome) {
            (Some(length), CartridgeField::Field) => Some(ViMemory::observe(&session, length)),
            _ => None,
        };
        let (outcome, digest) = match outcome {
            CartridgeField::Field => {
                let image = scanout(&session);
                let digest = image.as_ref().map(|image| ScanoutDigest {
                    width: image.width,
                    height: image.height,
                    rgb_sha256: sha256_hex(&image.rgb),
                });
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
        // Poll history survives disconnects. Include only RD64B issues
        // from this request, as in desktop control's per-field report.
        let polls = poll_start.map(|start| {
            Box::new(std::array::from_fn(|port| {
                let (time, bytes) = session.machine().last_cartridge_poll(port)?;
                (time.ticks() >= start).then(|| Poll {
                    guest_ticks: time.ticks(),
                    bytes: bytes.into(),
                })
            }))
        });
        // The PPM destination retains the last image even on a blank or
        // halted request. Only this request's fresh scanout enters the trace.
        let replay_trace = options.replay_trace.then(|| {
            replay_trace(
                index,
                &session,
                digest.as_ref().and(last.as_ref()),
                &batches,
            )
        });
        fields.push(FieldRecord {
            replay_trace,
            exceptions: options.cpu_exceptions.then(|| Box::new(exceptions)),
            polls,
            outcome,
            ticks,
            scanout: digest,
            #[cfg(feature = "rdp")]
            draws: session.take_rdp_draws().map(Box::new),
            vi_memory,
            audio,
        });
        memory_sample = options
            .until_memory
            .map(|objective| objective.sample(&session, index + 1, halt.is_some()));
        if halt.is_some()
            || found_output
            || memory_sample
                .as_ref()
                .is_some_and(|sample| sample.finished())
        {
            break;
        }
    }
    if diag_from.is_some() {
        eprintln!("p64-diag final pc={:#x}", session.machine().observe_cpu().pc.0);
        pinch64_core::pdiag::dump();
        let cpu = session.machine().observe_cpu();
        let regs: Vec<String> = (0..32u8).map(|i| format!("r{i}={:#x}", cpu.register(i).unwrap_or(0))).collect();
        eprintln!("p64-diag final regs {}", regs.join(" "));
        let mut wanted: Vec<u64> = Vec::new();
        for pc in pinch64_core::pdiag::top_pcs(40) {
            for a in [Some(pc), pinch64_core::pdiag::ra_of(pc)].into_iter().flatten() {
                if !wanted.iter().any(|w| w.abs_diff(a) < 0x40) { wanted.push(a); }
            }
        }
        for pc in wanted {
            let base = ((pc as u32) & 0x1fff_fffc).saturating_sub(0x80);
            let words: Vec<String> = (0..64u32)
                .map(|i| session.machine().observe_word(PhysicalAddress(base + i * 4)).map_or("????????".to_owned(), |w| format!("{w:08x}")))
                .collect();
            eprintln!("p64-code top={pc:#x} base={base:#x} {}", words.join(" "));
        }
    }

    // `None` marks a range that is not observable guest memory, such as one
    // outside RDRAM. The report still lists it, and the command fails.
    let memory: Vec<(MemoryRange, Option<String>)> = options
        .memory
        .iter()
        .map(|&range| {
            let bytes = session
                .machine()
                .observe_bytes(PhysicalAddress(range.physical), range.length as usize);
            (range, bytes.map(sha256_hex))
        })
        .collect();
    let mut problems = Vec::new();
    let memory_objective =
        options
            .until_memory
            .zip(memory_sample.as_ref())
            .map(|(objective, sample)| {
                if sample.status() != "matched" {
                    problems.push(format!("--until-memory: {}", sample.status()));
                }
                objective.json(sample)
            });
    if options.vi_memory.is_some() {
        let mut probes = fields
            .iter()
            .enumerate()
            .filter_map(|(i, field)| field.vi_memory.as_ref().map(|vi| (i + 1, vi)))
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
                Err(error) => problems.push(error),
            },
            None => problems.push(format!(
                "--scanout: no field was scanned out, so {} was not written",
                path.display()
            )),
        }
    }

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

    let sd_card_report = if options.sd_card.is_some() {
        match crate::sd_card::report(session.machine(), options.sd_card_out) {
            Ok(report) => Some(report),
            Err(error) => {
                problems.push(error);
                None
            }
        }
    } else {
        None
    };
    let cartridge_sha256 = lower_hex(&session.cartridge_sha256());
    let state_digest = lower_hex(&session.machine().state_digest());
    // A halted session runs no further, so the machine is where it stopped.
    let cpu = session.machine().observe_cpu();
    let halt = halt.as_ref().map(|halt| {
        let (kind, detail) = describe_halt(halt);
        (kind, detail, hex64(cpu.pc.0), cpu.time.ticks())
    });
    let exported = options.paks.export(&session, &mut problems);
    let paks = paks::reports(&session, initial_paks, exported);
    match options.format {
        Format::Text => {
            println!("Cartridge SHA-256 {cartridge_sha256}");
            match &device {
                Some(device) => println!("Renderer paraLLEl-RDP: {device}"),
                None => println!("Renderer none"),
            }
            if let Some(objective) = &memory_objective {
                println!("Memory objective {objective}");
            }
            for (index, field) in fields.iter().enumerate() {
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
                println!("{line}");
                if let Some(trace) = &field.replay_trace {
                    println!("Trace {trace}");
                }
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
            for (range, sha256) in &memory {
                println!(
                    "Memory {}+{:#x} {}",
                    hex32(range.physical),
                    range.length,
                    sha256.as_deref().unwrap_or("unobservable")
                );
            }
            println!("State digest {state_digest}");
            #[cfg(feature = "native-cpu")]
            if let Some(cpu) = &native {
                println!("Engine native: {:?}", cpu.stats());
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
                    Some(paks::Report::Rumble { motor_on }) => {
                        println!("Port {port} Rumble Pak motor on: {motor_on}")
                    }
                    None => {}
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
                println!("SD card written sectors {}", card.written_sectors);
                println!("SD card SHA-256 {}", card.sha256);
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
                "requested_fields": options.fields,
                "fields": fields.iter().enumerate().map(|(index, field)| field.json(index)).collect::<Vec<_>>(),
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
            if paks.iter().any(Option::is_some) {
                json["paks"] = serde_json::json!(paks);
            }
            if let Some(objective) = memory_objective {
                json["memory_objective"] = objective;
            }
            #[cfg(feature = "native-cpu")]
            if let Some(cpu) = &native {
                json["execution"] = crate::result::native_execution(cpu.stats());
            }
            if let Some(card) = &sd_card_report {
                json["sd_card"] = serde_json::json!({
                    "written_sectors": card.written_sectors,
                    "sha256": card.sha256,
                });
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
    let halted = halt.is_some() && options.until_output.is_none();
    Ok(if halted || !problems.is_empty() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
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

#[cfg(feature = "rdp")]
fn attach_renderer(
    session: &mut CartridgeSession,
    expansion_pak: bool,
    count_draws: bool,
) -> Result<String, String> {
    let mut renderer = if expansion_pak {
        pinch64_host::Renderer::with_expansion_pak()
    } else {
        pinch64_host::Renderer::new()
    }
    .map_err(|error| format!("--render: no usable Vulkan device: {error}"))?;
    if count_draws {
        renderer.enable_draw_counts();
    }
    let device = renderer.rdp().device().to_string();
    if !session.attach_renderer(renderer) {
        return Err(String::from("--render: the renderer could not be attached"));
    }
    Ok(device)
}

#[cfg(not(feature = "rdp"))]
fn attach_renderer(_: &mut CartridgeSession, _: bool, _: bool) -> Result<String, String> {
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

/// Read `--input` and refuse a script for another cartridge or start, or one
/// whose declared end comes before the last requested field. When it
/// declares a boot clock for a run with a clock, `start` takes that clock and
/// it is returned for the session to boot with.
fn load_script(
    path: &Path,
    cartridge: &str,
    start: &mut Start,
    fields: u32,
    hardware: LaunchHardware,
    sd_card: bool,
) -> Result<(Script, Option<pinch64_core::CartridgeClock>), String> {
    let bytes = crate::case::read_bounded(path, INPUT_READ_LIMIT, "input script")
        .map_err(|error| error.to_string())?;
    let text = String::from_utf8(bytes)
        .map_err(|_| format!("{}: the input script is not UTF-8", path.display()))?;
    let script = Script::parse(&text).map_err(|error| format!("{}: {error}", path.display()))?;
    let clock = start.adopt_recorded_clock(script.start());
    script
        .check(cartridge, start)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    // A declared cartridge start always represents a console without IS-Viewer.
    if script.start().is_some() && hardware.is_viewer {
        return Err(format!(
            "{}: the input script declares a start without IS-Viewer; omit --is-viewer to replay it",
            path.display()
        ));
    }
    if script.start().is_some() && sd_card {
        return Err(format!(
            "{}: the input script declares a start without a SummerCart64; omit --sd-card to replay it",
            path.display()
        ));
    }
    if let Some(end) = script.end()
        && end < u64::from(fields)
    {
        return Err(format!(
            "{}: the input script ends before field {end}; request at most {end} fields",
            path.display()
        ));
    }
    Ok((script, clock))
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

fn write_save(path: &Path, bytes: &[u8]) -> Result<(), String> {
    pinch64_host::write_state(path, bytes)
        .map_err(|error| format!("--save-out {}: {error}", path.display()))
}

/// Binary PPM (P6): a header, then exactly the bytes `rgb_sha256` covers.
fn write_ppm(path: &Path, scanout: &Scanout) -> Result<(), String> {
    let error = |error: std::io::Error| format!("--scanout {}: {error}", path.display());
    let mut file = std::fs::File::create(path).map_err(error)?;
    write!(file, "P6\n{} {}\n255\n", scanout.width, scanout.height).map_err(error)?;
    file.write_all(&scanout.rgb).map_err(error)?;
    file.sync_all().map_err(error)
}
