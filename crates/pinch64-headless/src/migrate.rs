// SPDX-License-Identifier: GPL-3.0-or-later

//! `cartridge migrate-save`: preview another emulator's save file and,
//! for a selected image, convert it into new files that `cartridge run`
//! loads with `--save` and `--port-controller-pak`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use pinch64_core::{CartridgeImage, SaveBoard};
use pinch64_host::PakSpace;
use pinch64_host::save_migration::{self as migration, Medium, Profile, SourceFile};

use crate::Format;
use crate::result::lower_hex;

/// The largest source file: the combined layout with a 128 KiB SRAM board.
const SOURCE_MAX_BYTES: u64 = (migration::combined::BYTES + 0x2_0000) as u64;

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum ProfileArg {
    /// `mupen64plus-core` and frontends built on it, such as RMG:
    /// `.eep`, `.sra`, `.fla` and `.mpk` files.
    Mupen64plus,
    /// The `.srm` of Mupen64Plus-Next, ParaLLEl-N64 and Pinch64's libretro
    /// core.
    Combined,
}

impl From<ProfileArg> for Profile {
    fn from(arg: ProfileArg) -> Self {
        match arg {
            ProfileArg::Mupen64plus => Self::Mupen64Plus,
            ProfileArg::Combined => Self::Combined,
        }
    }
}

pub struct Request<'a> {
    pub profile: Profile,
    pub source: &'a Path,
    pub image: Option<&'a Path>,
    pub save_out: Option<&'a Path>,
    pub pak_out: &'a [(usize, PathBuf)],
    pub format: Format,
}

#[derive(serde::Serialize)]
struct Report {
    profile: &'static str,
    extension: &'static str,
    bytes: usize,
    cartridge: Vec<Region>,
    controller_paks: Vec<Pak>,
    uncertainties: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    image: Option<ImageCheck>,
    written: Vec<Written>,
}

#[derive(serde::Serialize)]
struct Region {
    medium: &'static str,
    bytes: usize,
    byte_order: &'static str,
    content: &'static str,
}

#[derive(serde::Serialize)]
struct Pak {
    port: usize,
    directory: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    notes: Option<usize>,
}

#[derive(serde::Serialize)]
struct ImageCheck {
    sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    board: Option<String>,
    /// Why the file's cartridge save does not fit this board, if it does not.
    #[serde(skip_serializing_if = "Option::is_none")]
    mismatch: Option<String>,
}

#[derive(serde::Serialize)]
struct Written {
    what: String,
    sha256: String,
}

const HOST_ORDER: &str =
    "assumes a little-endian host wrote the byte-reversed words, as on x86 and ARM";
const SHORT_EEPROM: &str =
    "a 0x800-byte .eep also fits a 4 Kbit game when its last 0x600 bytes are erased";

pub fn migrate(request: &Request) -> Result<ExitCode, String> {
    let extension = request
        .source
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    let mut inputs = vec![("source save", request.source)];
    inputs.extend(request.image.map(|image| ("cartridge image", image)));
    let mut outputs: Vec<(&str, &Path)> = Vec::new();
    outputs.extend(request.save_out.map(|path| ("--save-out", path)));
    outputs.extend(
        request
            .pak_out
            .iter()
            .map(|(_, path)| ("--pak-out", path.as_path())),
    );
    pinch64_host::check_output_paths(&inputs, &outputs)?;
    let mut ports = [false; migration::PAKS];
    for &(port, _) in request.pak_out {
        if std::mem::replace(&mut ports[port], true) {
            return Err(format!("more than one --pak-out for port {}", port + 1));
        }
    }

    let bytes = crate::case::read_bounded(request.source, SOURCE_MAX_BYTES, "source save")
        .map_err(|error| error.to_string())?;
    let file = migration::identify(request.profile, extension, bytes.len())
        .map_err(|error| format!("{}: {error}", request.source.display()))?;
    let preview = migration::preview(file, &bytes);

    let mut uncertainties = Vec::new();
    if preview.cartridge.iter().any(|region| region.words_reversed) {
        uncertainties.push(HOST_ORDER);
    }
    if file == SourceFile::Eeprom && bytes.len() == 0x800 {
        uncertainties.push(SHORT_EEPROM);
    }

    let image = request
        .image
        .map(|path| crate::read_cartridge(path, Format::Text))
        .transpose()?;
    let board = image.as_ref().and_then(CartridgeImage::save_board);
    let converted = image
        .as_ref()
        .map(|_| migration::cartridge_save(file, &bytes, board.as_ref()));

    let mut written = Vec::new();
    let mut problems = Vec::new();
    if let Some(path) = request.save_out {
        match converted.as_ref().expect("--save-out requires --image") {
            Ok(save) => match pinch64_host::create_owned_state(path, save) {
                Ok(()) => written.push(Written {
                    what: "cartridge save".into(),
                    sha256: pinch64_host::sha256_hex(save),
                }),
                Err(error) => problems.push(format!("--save-out {}: {error}", path.display())),
            },
            Err(mismatch) => problems.push(format!(
                "--save-out {} was not written: {mismatch}",
                path.display()
            )),
        }
    }
    let cards = migration::controller_paks(file, &bytes);
    for (port, path) in request.pak_out {
        let Some(card) = cards.get(*port) else {
            problems.push(format!(
                "--pak-out {}={} was not written: {}",
                port + 1,
                path.display(),
                migration::Mismatch::NoPaks
            ));
            continue;
        };
        match pinch64_host::create_owned_state(path, card.as_slice()) {
            Ok(()) => written.push(Written {
                what: format!("Controller Pak {}", port + 1),
                sha256: pinch64_host::sha256_hex(card.as_slice()),
            }),
            Err(error) => problems.push(format!(
                "--pak-out {}={}: {error}",
                port + 1,
                path.display()
            )),
        }
    }

    let report = Report {
        profile: file.profile().name(),
        extension: file.extension(),
        bytes: bytes.len(),
        cartridge: preview
            .cartridge
            .iter()
            .map(|region| Region {
                medium: region.medium.name(),
                bytes: region.len,
                byte_order: if region.words_reversed {
                    "words byte-reversed"
                } else {
                    "cartridge"
                },
                content: region.content.name(),
            })
            .collect(),
        controller_paks: preview
            .paks
            .iter()
            .map(|pak| Pak {
                port: pak.port + 1,
                directory: match pak.space {
                    PakSpace::Blank => "blank",
                    PakSpace::Unknown => "unrecognized",
                    PakSpace::Formatted { .. } => "formatted",
                },
                notes: matches!(pak.space, PakSpace::Formatted { .. }).then_some(pak.notes),
            })
            .collect(),
        uncertainties,
        image: image.as_ref().map(|image| ImageCheck {
            sha256: lower_hex(&image.sha256()),
            board: board.as_ref().map(describe_board),
            mismatch: converted
                .as_ref()
                .and_then(|result| result.as_ref().err())
                .map(ToString::to_string),
        }),
        written,
    };
    match request.format {
        Format::Json => println!(
            "{}",
            serde_json::to_string(&report).expect("serializable report")
        ),
        Format::Text => print_text(&report),
    }
    for problem in &problems {
        eprintln!("{problem}");
    }
    Ok(if problems.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn describe_board(board: &SaveBoard) -> String {
    format!("{} {} bytes", Medium::of(board.device).name(), board.bytes)
}

fn print_text(report: &Report) {
    println!(
        "Profile {} .{} ({} bytes)",
        report.profile, report.extension, report.bytes
    );
    for region in &report.cartridge {
        println!(
            "{} {} bytes, {} byte order, {}",
            region.medium, region.bytes, region.byte_order, region.content
        );
    }
    for pak in &report.controller_paks {
        match pak.notes {
            Some(notes) => println!(
                "Controller Pak {} {}, {notes} notes",
                pak.port, pak.directory
            ),
            None => println!("Controller Pak {} {}", pak.port, pak.directory),
        }
    }
    for uncertainty in &report.uncertainties {
        println!("Uncertain: {uncertainty}");
    }
    if let Some(image) = &report.image {
        println!("Image SHA-256 {}", image.sha256);
        match (&image.board, &image.mismatch) {
            (Some(board), None) => println!("Save board {board}: the file's save fits"),
            (Some(board), Some(why)) => println!("Save board {board}: {why}"),
            (None, _) => println!("Save board none recognized"),
        }
    }
    for written in &report.written {
        println!("Wrote {} SHA-256 {}", written.what, written.sha256);
    }
}
