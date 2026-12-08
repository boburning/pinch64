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
use pinch64_core::{ControllerState, PhysicalAddress};
use pinch64_host::{CartridgeField, CartridgeSession, Halt, sha256_hex};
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
    pub render: bool,
    pub memory: &'a [MemoryRange],
    pub scanout: Option<&'a PathBuf>,
    pub format: Format,
}

/// One field request's result. `retired` is the machine's total afterwards.
struct FieldRecord {
    outcome: &'static str,
    retired: u64,
    scanout: Option<ScanoutDigest>,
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
    let mut session = CartridgeSession::boot(bytes, None)
        .map_err(|error| format!("{}: {error}", options.image.display()))?;
    let device = if options.render {
        Some(attach_renderer(&mut session)?)
    } else {
        None
    };

    let mut fields = Vec::new();
    let mut halt = None;
    // Each field keeps only its digest; the latest image is kept for --scanout.
    let mut last = None;
    for _ in 0..options.fields {
        let outcome = session.run_field(ControllerState::default());
        let retired = session.machine().observe_cpu().time.retired();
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
            retired,
            scanout: digest,
        });
        if halt.is_some() {
            break;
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

    let cartridge_sha256 = lower_hex(&session.cartridge_sha256());
    let state_digest = lower_hex(&session.machine().state_digest());
    // A halted session runs no further, so the machine is where it stopped.
    let cpu = session.machine().observe_cpu();
    let halt = halt.as_ref().map(|halt| {
        let (kind, detail) = describe_halt(halt);
        (kind, detail, hex64(cpu.pc.0), cpu.time.retired())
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
                    "Field {} {} retired {}",
                    index + 1,
                    field.outcome,
                    field.retired
                );
                if let Some(scanout) = &field.scanout {
                    line += &format!(
                        " scanout {}x{} {}",
                        scanout.width, scanout.height, scanout.rgb_sha256
                    );
                }
                println!("{line}");
            }
            if let Some((kind, detail, pc, retired)) = &halt {
                match detail {
                    Some(detail) => println!("Halt {kind}: {detail}"),
                    None => println!("Halt {kind}"),
                }
                println!("Halt PC {pc} retired {retired}");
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
        }
        Format::Json => {
            let output = serde_json::json!({
                "format": "pinch64-cartridge-run",
                "version": 1,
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
                    "retired": field.retired,
                    "scanout": field.scanout.as_ref().map(|scanout| serde_json::json!({
                        "width": scanout.width,
                        "height": scanout.height,
                        "rgb_sha256": scanout.rgb_sha256,
                    })),
                })).collect::<Vec<_>>(),
                "halt": halt.as_ref().map(|(kind, detail, pc, retired)| serde_json::json!({
                    "kind": kind,
                    "detail": detail,
                    "pc": pc,
                    "retired": retired,
                })),
                "memory": memory.iter().map(|(range, sha256)| serde_json::json!({
                    "physical": hex32(range.physical),
                    "length": range.length,
                    "sha256": sha256,
                })).collect::<Vec<_>>(),
                "scanout_written": scanout_written,
                "state_digest": state_digest,
            });
            println!("{output}");
        }
    }
    for problem in &problems {
        eprintln!("{problem}");
    }
    Ok(if halt.is_some() || !problems.is_empty() {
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
fn attach_renderer(session: &mut CartridgeSession) -> Result<String, String> {
    let renderer = pinch64_host::Renderer::new()
        .map_err(|error| format!("--render: no usable Vulkan device: {error}"))?;
    let device = renderer.rdp().device().to_string();
    if !session.attach_renderer(renderer) {
        return Err(String::from("--render: the renderer could not be attached"));
    }
    Ok(device)
}

#[cfg(not(feature = "rdp"))]
fn attach_renderer(_: &mut CartridgeSession) -> Result<String, String> {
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

/// Binary PPM (P6): a header, then exactly the bytes `rgb_sha256` covers.
fn write_ppm(path: &Path, scanout: &Scanout) -> Result<(), String> {
    let error = |error: std::io::Error| format!("--scanout {}: {error}", path.display());
    let mut file = std::fs::File::create(path).map_err(error)?;
    write!(file, "P6\n{} {}\n255\n", scanout.width, scanout.height).map_err(error)?;
    file.write_all(&scanout.rgb).map_err(error)?;
    file.sync_all().map_err(error)
}
