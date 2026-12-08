// SPDX-License-Identifier: GPL-3.0-or-later

//! `pinch64 cartridge run`: boot a cartridge through the host session, run a
//! declared number of VI field requests, and report digests of what the guest
//! produced.
//!
//! The session is the same `pinch64_host::CartridgeSession` the desktop and
//! libretro adapters use, so a digest here describes the canonical machine,
//! not a separate headless model.

use crate::Format;
use crate::result::{hex32, lower_hex, stop_reason};
use pinch64_core::{ControllerState, PhysicalAddress};
use pinch64_host::{CartridgeField, CartridgeSession, Halt};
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

/// Parse `PHYSICAL:LENGTH`, both `0x`-prefixed hexadecimal or decimal.
pub fn parse_memory_range(text: &str) -> Result<MemoryRange, String> {
    let (physical, length) = text
        .split_once(':')
        .ok_or_else(|| String::from("expected PHYSICAL:LENGTH"))?;
    let number = |text: &str| match text.strip_prefix("0x") {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    };
    let physical =
        number(physical).ok_or_else(|| format!("invalid physical address {physical:?}"))?;
    let length = number(length)
        .filter(|&length| length > 0)
        .ok_or_else(|| format!("invalid length {length:?}: expected a positive count"))?;
    if physical.checked_add(length).is_none() {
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
    scanout: Option<ScanoutRecord>,
}

struct ScanoutRecord {
    width: u32,
    height: u32,
    /// Row-major RGB8 bytes: the renderer's image without its alpha channel.
    rgb: Vec<u8>,
}

impl ScanoutRecord {
    fn sha256(&self) -> String {
        lower_hex(&Sha256::digest(&self.rgb))
    }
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
    for _ in 0..options.fields {
        let outcome = session.run_field(ControllerState::default());
        let retired = session.machine().observe_cpu().time.retired();
        match outcome {
            CartridgeField::Field => fields.push(FieldRecord {
                outcome: "field",
                retired,
                scanout: scanout(&session),
            }),
            CartridgeField::NoField => fields.push(FieldRecord {
                outcome: "no_field",
                retired,
                scanout: None,
            }),
            CartridgeField::Halted(reason) => {
                fields.push(FieldRecord {
                    outcome: "halted",
                    retired,
                    scanout: None,
                });
                halt = Some(reason);
                break;
            }
        }
    }

    let mut memory = Vec::new();
    for range in options.memory {
        let bytes = session
            .machine()
            .observe_bytes(PhysicalAddress(range.physical), range.length as usize)
            .ok_or_else(|| {
                format!(
                    "memory {}+{:#x} is not observable guest memory",
                    hex32(range.physical),
                    range.length
                )
            })?;
        memory.push((range, lower_hex(&Sha256::digest(bytes))));
    }

    let last = fields.iter().rev().find_map(|field| field.scanout.as_ref());
    if let Some(path) = options.scanout {
        let last = last.ok_or_else(|| {
            String::from("--scanout: no field was scanned out (renderer attached with --render?)")
        })?;
        write_ppm(path, last)?;
    }

    let cartridge_sha256 = lower_hex(&session.cartridge_sha256());
    let state_digest = lower_hex(&session.machine().state_digest());
    let halt = halt.as_ref().map(describe_halt);
    match options.format {
        Format::Text => {
            println!("Cartridge SHA-256 {cartridge_sha256}");
            match &device {
                Some(device) => println!("Renderer paraLLEl-RDP on {device}"),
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
                        scanout.width,
                        scanout.height,
                        scanout.sha256()
                    );
                }
                println!("{line}");
            }
            if let Some((kind, detail)) = &halt {
                match detail {
                    Some(detail) => println!("Halt {kind}: {detail}"),
                    None => println!("Halt {kind}"),
                }
            }
            for (range, sha256) in &memory {
                println!(
                    "Memory {}+{:#x} {sha256}",
                    hex32(range.physical),
                    range.length
                );
            }
            println!("State digest {state_digest}");
        }
        Format::Json => {
            let output = serde_json::json!({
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
                        "rgb_sha256": scanout.sha256(),
                    })),
                })).collect::<Vec<_>>(),
                "halt": halt.as_ref().map(|(kind, detail)| serde_json::json!({
                    "kind": kind,
                    "detail": detail,
                })),
                "memory": memory.iter().map(|(range, sha256)| serde_json::json!({
                    "physical": hex32(range.physical),
                    "length": range.length,
                    "sha256": sha256,
                })).collect::<Vec<_>>(),
                "state_digest": state_digest,
            });
            println!("{output}");
        }
    }
    Ok(if halt.is_some() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

/// The halt's kind, plus the machine stop or renderer error behind it.
fn describe_halt(halt: &Halt) -> (String, Option<String>) {
    let machine = |prefix: &str, exit| {
        let (reason, detail) = stop_reason(exit);
        let kind = format!("{prefix}{reason}");
        (kind, detail)
    };
    match halt {
        Halt::Machine(exit) => machine("", *exit),
        Halt::Stalled(exit) => machine("stalled_", *exit),
        #[cfg(feature = "rdp")]
        Halt::Render(error) => (String::from("render"), Some(error.to_string())),
    }
}

#[cfg(feature = "rdp")]
fn attach_renderer(session: &mut CartridgeSession) -> Result<String, String> {
    let renderer = pinch64_host::Renderer::new()
        .map_err(|error| format!("--render: no usable Vulkan device: {error}"))?;
    let device = renderer.rdp().device();
    let device = format!(
        "{} ({}, {})",
        device.device_name, device.driver_name, device.driver_info
    );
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
fn scanout(session: &CartridgeSession) -> Option<ScanoutRecord> {
    let frame = session.frame()?;
    Some(ScanoutRecord {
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
fn scanout(_: &CartridgeSession) -> Option<ScanoutRecord> {
    None
}

/// Binary PPM (P6): a header, then exactly the bytes `rgb_sha256` covers.
fn write_ppm(path: &Path, scanout: &ScanoutRecord) -> Result<(), String> {
    let error = |error: std::io::Error| format!("--scanout {}: {error}", path.display());
    let mut file = std::fs::File::create(path).map_err(error)?;
    write!(file, "P6\n{} {}\n255\n", scanout.width, scanout.height).map_err(error)?;
    file.write_all(&scanout.rgb).map_err(error)?;
    file.sync_all().map_err(error)
}
