// SPDX-License-Identifier: GPL-3.0-or-later

//! `pinch64 cartridge run`: boot a cartridge through the host session, run a
//! declared number of VI field requests, and report digests of what the guest
//! produced.
//!
//! The session is the same `pinch64_host::CartridgeSession` the desktop
//! adapter uses, so a digest here describes the canonical machine, not a
//! separate headless model.

use crate::Format;
use crate::result::{hex32, hex64, lower_hex, stop_reason};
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

/// Parse `PHYSICAL:LENGTH`. Each is the repository's `0x` hexadecimal form
/// (as in case manifests) or unsigned decimal digits.
pub fn parse_memory_range(text: &str) -> Result<MemoryRange, String> {
    let (physical, length) = text
        .split_once(':')
        .ok_or_else(|| String::from("expected PHYSICAL:LENGTH"))?;
    let number = |text: &str| -> Option<u32> {
        if text.starts_with("0x") {
            // At most eight digits, so the value fits.
            crate::case::parse_hex(text, 8).map(|value| value as u32)
        } else if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
            text.parse().ok()
        } else {
            None
        }
    };
    let physical =
        number(physical).ok_or_else(|| format!("invalid physical address {physical:?}"))?;
    let length = number(length)
        .filter(|&length| length > 0)
        .ok_or_else(|| format!("invalid length {length:?}: expected a positive count"))?;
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
    pub memory: &'a [MemoryRange],
    pub scanout: Option<&'a PathBuf>,
    /// The save board's committed bytes at boot.
    pub save: Option<&'a Path>,
    /// Where to write the save board's committed bytes after the run.
    pub save_out: Option<&'a Path>,
    pub hardware: LaunchHardware,
    /// With an IS-Viewer: stop after the request in which this text appears.
    pub until_output: Option<&'a str>,
    /// A per-field controller script for ports 1–4, in the desktop's format.
    pub input: Option<&'a Path>,
    pub format: Format,
}

/// One field request's result. `ticks` is the machine's guest time afterwards.
struct FieldRecord {
    outcome: &'static str,
    ticks: u64,
    scanout: Option<ScanoutDigest>,
    audio: Option<AudioDigest>,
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

pub fn run(options: &RunOptions) -> Result<ExitCode, String> {
    let bytes = crate::case::read_bounded(
        options.image,
        pinch64_core::CARTRIDGE_ROM_MAX_BYTES as u64,
        "cartridge image",
    )
    .map_err(|error| error.to_string())?;
    if let (Some(save), Some(out)) = (options.save, options.save_out)
        && same_file(save, out)
    {
        // Truncating the output would destroy the only input before the write.
        return Err(format!(
            "--save and --save-out both name {}: write the save to another file",
            out.display()
        ));
    }
    let save = match options.save {
        Some(path) => Some(
            crate::case::read_bounded(path, SAVE_READ_LIMIT, "save file")
                .map_err(|error| error.to_string())?
                .into_boxed_slice(),
        ),
        None => None,
    };
    // A cartridge run cold-boots with no accessory in any controller.
    let start = Start::Boot {
        save: save.as_deref().map(sha256_hex),
        pak: None,
        ports: Default::default(),
    };
    let mut session = CartridgeSession::boot_with_hardware(bytes, save, options.hardware)
        .map_err(|error| format!("{}: {error}", options.image.display()))?;
    let script = match options.input {
        Some(path) => Some(load_script(
            path,
            &lower_hex(&session.cartridge_sha256()),
            &start,
            options.fields,
            options.hardware,
        )?),
        None => None,
    };
    let initial_save = session.save().map(sha256_hex);
    let device = if options.render {
        Some(attach_renderer(
            &mut session,
            options.hardware.expansion_pak,
        )?)
    } else {
        None
    };

    #[cfg(feature = "rdp-publication-probe")]
    if let Ok(start) = std::env::var("PINCH64_PENDING_DRAW_REPEAT_AT") {
        if device.is_none() {
            return Err("Draw benchmark requires an attached renderer".into());
        }
        let start = start
            .parse()
            .map_err(|_| "Invalid draw benchmark request index")?;
        run_draw_probe_benchmark(&mut session, script.as_ref(), start, options.fields)?;
        return Ok(ExitCode::SUCCESS);
    }

    #[cfg(feature = "rdp-publication-probe")]
    let publication_probe =
        options.render && std::env::var_os("PINCH64_PENDING_DRAW_PROBE").is_some();
    #[cfg(feature = "rdp-publication-probe")]
    let publication_mode = match std::env::var("PINCH64_PENDING_DRAW_PROBE").as_deref() {
        Ok("disjoint") => pinch64_core::RdpPublicationMode::DisjointDma,
        Ok("join") => pinch64_core::RdpPublicationMode::JoinLoadWithDisjointDma,
        Ok("join-draw") => pinch64_core::RdpPublicationMode::JoinDrawWithDisjointDma,
        Ok("join-pages") => pinch64_core::RdpPublicationMode::JoinDrawAcrossDisjointPages,
        _ => pinch64_core::RdpPublicationMode::BoundaryProbe,
    };
    #[cfg(feature = "rdp-publication-probe")]
    let probe_split_after = std::env::var("PINCH64_PENDING_DRAW_SPLIT_AFTER")
        .ok()
        .and_then(|value| value.parse::<u32>().ok());
    #[cfg(feature = "rdp-publication-probe")]
    let mut probe_split_time = None;
    #[cfg(feature = "rdp-publication-probe")]
    if publication_probe {
        session.enable_rdp_publication_probe(publication_mode);
    }

    #[cfg(feature = "native-cpu")]
    let mut native = options.native_cpu.then(pinch64_core::NativeCpu::default);
    let mut fields = Vec::new();
    let mut halt = None;
    // Each field keeps only its digest; the latest image is kept for --scanout.
    let mut last = None;
    let mut output = IsViewerOutput::default();
    let mut found_output = false;
    // Every captured frame of the run, in order, for the whole-run digest.
    let mut pcm = Sha256::new();
    let mut audio_frames = 0usize;
    let mut audio_incomplete = false;
    for index in 0..options.fields {
        #[cfg(feature = "rdp-publication-probe")]
        if publication_probe && probe_split_after == Some(index) {
            eprintln!(
                "RDP_PENDING_DRAW_PREFIX {:?}",
                session.finish_rdp_publication_probe()
            );
            session.enable_rdp_publication_probe(publication_mode);
            probe_split_time = Some(std::time::Instant::now());
        }
        let run_reference = |session: &mut CartridgeSession| match &script {
            Some(script) => {
                let field = u64::from(index);
                session.run_field_with_controllers(script.state_at(field), script.ports_at(field))
            }
            None => session.run_field(ControllerState::default()),
        };
        #[cfg(feature = "native-cpu")]
        let outcome = if let Some(cpu) = &mut native {
            let field = u64::from(index);
            let (input, others) = script.as_ref().map_or_else(
                || (ControllerState::default(), [None; 3]),
                |script| (script.state_at(field), script.ports_at(field)),
            );
            session.run_native_field_with_controllers(input, others, cpu)
        } else {
            run_reference(&mut session)
        };
        #[cfg(not(feature = "native-cpu"))]
        let outcome = run_reference(&mut session);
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
        fields.push(FieldRecord {
            outcome,
            ticks,
            scanout: digest,
            audio,
        });
        if halt.is_some() || found_output {
            break;
        }
    }

    #[cfg(feature = "rdp-publication-probe")]
    if publication_probe {
        if let Some(start) = probe_split_time {
            eprintln!(
                "RDP_PENDING_DRAW_STEADY_SECONDS {:.6}",
                start.elapsed().as_secs_f64()
            );
        }
        eprintln!(
            "RDP_PENDING_DRAW {:?}",
            session.finish_rdp_publication_probe()
        );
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
    let save = initial_save.map(|initial_sha256| {
        let (kind, bytes) = save_board(&session).expect("a save at boot stays attached");
        SaveReport {
            kind,
            bytes: bytes.len(),
            initial_sha256,
            final_sha256: sha256_hex(bytes),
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

    let cartridge_sha256 = lower_hex(&session.cartridge_sha256());
    let state_digest = lower_hex(&session.machine().state_digest());
    // A halted session runs no further, so the machine is where it stopped.
    let cpu = session.machine().observe_cpu();
    let halt = halt.as_ref().map(|halt| {
        let (kind, detail) = describe_halt(halt);
        (kind, detail, hex64(cpu.pc.0), cpu.time.ticks())
    });
    match options.format {
        Format::Text => {
            println!("Cartridge SHA-256 {cartridge_sha256}");
            match &device {
                Some(device) => println!("Renderer paraLLEl-RDP: {device}"),
                None => println!("Renderer none"),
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
            match &save {
                Some(save) => println!(
                    "Save {} {} bytes initial {} final {}",
                    save.kind, save.bytes, save.initial_sha256, save.final_sha256
                ),
                None => println!("Save none"),
            }
            if options.hardware.expansion_pak {
                println!("Expansion Pak installed");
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
                "fields": fields.iter().enumerate().map(|(index, field)| serde_json::json!({
                    "index": index + 1,
                    "outcome": field.outcome,
                    "ticks": field.ticks,
                    "scanout": field.scanout.as_ref().map(|scanout| serde_json::json!({
                        "width": scanout.width,
                        "height": scanout.height,
                        "rgb_sha256": scanout.rgb_sha256,
                    })),
                    "audio": field.audio.as_ref().map(|audio| serde_json::json!({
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
                })).collect::<Vec<_>>(),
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
                })),
                "save_written": save_written,
                "state_digest": state_digest,
                "expansion_pak": options.hardware.expansion_pak,
            });
            #[cfg(feature = "native-cpu")]
            if let Some(cpu) = &native {
                json["execution"] = crate::result::native_execution(cpu.stats());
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
fn attach_renderer(session: &mut CartridgeSession, expansion_pak: bool) -> Result<String, String> {
    let renderer = if expansion_pak {
        pinch64_host::Renderer::with_expansion_pak()
    } else {
        pinch64_host::Renderer::new()
    }
    .map_err(|error| format!("--render: no usable Vulkan device: {error}"))?;
    let device = renderer.rdp().device().to_string();
    if !session.attach_renderer(renderer) {
        return Err(String::from("--render: the renderer could not be attached"));
    }
    Ok(device)
}

#[cfg(not(feature = "rdp"))]
fn attach_renderer(_: &mut CartridgeSession, _: bool) -> Result<String, String> {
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

#[cfg(feature = "rdp-publication-probe")]
fn run_draw_probe_benchmark(
    session: &mut CartridgeSession,
    script: Option<&Script>,
    start: u32,
    fields: u32,
) -> Result<(), String> {
    use pinch64_core::RdpPublicationMode;
    use std::time::Instant;

    const WARMUP: u32 = 8;
    const SAMPLE: u32 = 72;
    let end = start
        .checked_add(WARMUP + SAMPLE)
        .filter(|&end| end <= fields)
        .ok_or("Draw benchmark window exceeds the requested fields")?;
    let step = |session: &mut CartridgeSession, field: u32| {
        let field = u64::from(field);
        let (ports, other) = script.map_or_else(
            || (ControllerState::default(), [None; 3]),
            |script| (script.state_at(field), script.ports_at(field)),
        );
        match session.run_field_with_controllers(ports, other) {
            CartridgeField::Field => Ok(true),
            CartridgeField::NoField => Ok(false),
            CartridgeField::Halted(reason) => {
                Err(format!("Draw benchmark halted at {field}: {reason:?}"))
            }
        }
    };
    let warm = |session: &mut CartridgeSession, interval: std::ops::Range<u32>| {
        for field in interval {
            step(session, field)?;
            session.take_audio();
            session.take_is_viewer_output();
        }
        Ok::<(), String>(())
    };
    let observe = |session: &mut CartridgeSession| {
        let [mut time, mut video, mut source, mut audio, mut viewer] =
            [(); 5].map(|()| Sha256::new());
        let (mut gamma_fields, mut source_samples) = (0, 0);
        for field in start + WARMUP..end {
            let actual = step(session, field)?;
            let machine = session.machine();
            time.update(machine.observe_cpu().time.ticks().to_le_bytes());
            video.update([u8::from(actual)]);
            if actual {
                let display = session.frame().ok_or("Rendered field has no frame")?;
                video.update(display.width.to_le_bytes());
                video.update(display.height.to_le_bytes());
                video.update(display.rgba.as_flattened());
                let vi = machine.video_registers().ok_or("Missing VI")?;
                gamma_fields += u32::from(vi[0] & 4 != 0);
                if let Some(bytes) =
                    machine.observe_bytes(PhysicalAddress(vi[1] & 0x00ff_ffff), 256 * 1024)
                {
                    source.update(bytes);
                    source_samples += 1;
                }
            }
            let batches = session.take_audio();
            audio.update(batches.len().to_le_bytes());
            for batch in batches {
                audio.update(batch.clock_hz.to_le_bytes());
                audio.update(batch.clocks_per_sample.to_le_bytes());
                audio.update([u8::from(batch.incomplete)]);
                audio.update(batch.samples.len().to_le_bytes());
                audio.update(pcm_be(&batch.samples));
            }
            let output = session.take_is_viewer_output();
            viewer.update(output.bytes.len().to_le_bytes());
            viewer.update(output.dropped.to_le_bytes());
            viewer.update(output.bytes);
        }
        Ok::<_, String>((
            [time, video, source, audio, viewer].map(Digest::finalize),
            gamma_fields,
            source_samples,
        ))
    };

    warm(session, 0..start)?;
    let checkpoint = session
        .snapshot()
        .ok_or("Draw benchmark checkpoint is pending")?;
    warm(session, start..start + WARMUP)?;
    let uninterrupted_observations = observe(session)?;
    let uninterrupted_state = session.machine().state_digest();
    let mut restored = None;
    let modes = [
        ("reference", None),
        ("disjoint", Some(RdpPublicationMode::DisjointDma)),
        (
            "join-pages",
            Some(RdpPublicationMode::JoinDrawAcrossDisjointPages),
        ),
    ];
    for round in 0..3 {
        for step in 0..modes.len() {
            let (name, mode) = modes[(round + step) % modes.len()];
            session
                .restore(&checkpoint)
                .map_err(|error| error.to_string())?;
            warm(session, start..start + WARMUP)?;
            if let Some(mode) = mode {
                session.enable_rdp_publication_probe(mode);
            }
            let started = Instant::now();
            let observations = observe(session)?;
            let elapsed = started.elapsed().as_secs_f64();
            let state = session.machine().state_digest();
            if let Some((expected_observations, expected_state)) = &restored {
                let outputs_match = &observations == expected_observations;
                let state_matches = &state == expected_state;
                if !outputs_match || !state_matches {
                    return Err(format!(
                        "Draw benchmark differs from the restored reference in {name} (outputs match {outputs_match}, machine state matches {state_matches})"
                    ));
                }
            } else {
                assert_eq!(name, "reference");
                eprintln!(
                    "RDP_DRAW_RESTORE state_equal={} time_equal={} video_equal={} source_equal={} audio_equal={} viewer_equal={} gamma_fields={} source_samples={}",
                    state == uninterrupted_state,
                    observations.0[0] == uninterrupted_observations.0[0],
                    observations.0[1] == uninterrupted_observations.0[1],
                    observations.0[2] == uninterrupted_observations.0[2],
                    observations.0[3] == uninterrupted_observations.0[3],
                    observations.0[4] == uninterrupted_observations.0[4],
                    observations.1,
                    observations.2,
                );
                restored = Some((observations, state));
            }
            let joined = mode.map_or(0, |_| {
                session
                    .finish_rdp_publication_probe()
                    .joined_draws_after_dma
            });
            eprintln!(
                "RDP_DRAW_BENCH mode={name} round={} fields={SAMPLE} seconds={elapsed:.6} joined={joined}",
                round + 1
            );
        }
    }
    Ok(())
}

/// Read `--input` and refuse a script for another cartridge or start, or one
/// whose declared end comes before the last requested field.
fn load_script(
    path: &Path,
    cartridge: &str,
    start: &Start,
    fields: u32,
    hardware: LaunchHardware,
) -> Result<Script, String> {
    let bytes = crate::case::read_bounded(path, INPUT_READ_LIMIT, "input script")
        .map_err(|error| error.to_string())?;
    let text = String::from_utf8(bytes)
        .map_err(|_| format!("{}: the input script is not UTF-8", path.display()))?;
    let script = Script::parse(&text).map_err(|error| format!("{}: {error}", path.display()))?;
    script
        .check(cartridge, start)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    // `start boot` does not record launch hardware. Recordings come from the
    // desktop, which boots without an Expansion Pak or IS-Viewer, so such a
    // script could not replay the same machine here.
    if script.start().is_some() && hardware != LaunchHardware::default() {
        return Err(format!(
            "{}: the input script declares its start, which assumes no Expansion Pak or IS-Viewer; drop its `start` line to replay it with this hardware",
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
    Ok(script)
}

/// Largest save board: 128 KiB of FlashRAM or linear SRAM.
const SAVE_READ_LIMIT: u64 = 128 * 1024;

/// The save board's committed bytes, digested at boot and after the run.
struct SaveReport {
    kind: &'static str,
    bytes: usize,
    initial_sha256: String,
    final_sha256: String,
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

/// Whether two paths name one existing file, links resolved.
fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn write_save(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let error = |error: std::io::Error| format!("--save-out {}: {error}", path.display());
    let mut file = std::fs::File::create(path).map_err(error)?;
    file.write_all(bytes).map_err(error)?;
    file.sync_all().map_err(error)
}

/// Binary PPM (P6): a header, then exactly the bytes `rgb_sha256` covers.
fn write_ppm(path: &Path, scanout: &Scanout) -> Result<(), String> {
    let error = |error: std::io::Error| format!("--scanout {}: {error}", path.display());
    let mut file = std::fs::File::create(path).map_err(error)?;
    write!(file, "P6\n{} {}\n255\n", scanout.width, scanout.height).map_err(error)?;
    file.write_all(&scanout.rgb).map_err(error)?;
    file.sync_all().map_err(error)
}
