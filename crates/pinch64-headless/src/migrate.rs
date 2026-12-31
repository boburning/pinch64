// SPDX-License-Identifier: GPL-3.0-or-later

//! `cartridge migrate-save`: preview another emulator's save file and,
//! for a selected image, convert it into new files that `cartridge run`
//! loads with `--save` and `--port-controller-pak`. `--write-back` returns
//! Pinch64 progress to the other emulator in a new copy of the source.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use pinch64_core::{CONTROLLER_PAK_BYTES, CartridgeImage, SaveBoard};
use pinch64_host::PakSpace;
use pinch64_host::save_migration::{self as migration, Medium, Profile, SourceFile};

use crate::Format;
use crate::result::lower_hex;

const SOURCE_MAX_BYTES: u64 = migration::MAX_SOURCE_BYTES as u64;

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum ProfileArg {
    /// `mupen64plus-core` and frontends built on it, such as RMG:
    /// `.eep`, `.sra`, `.fla` and `.mpk` files.
    Mupen64plus,
    /// Project64: `.eep`, `.sra` and `.fla` files, which may end early, and
    /// a one-card `.mpk` per controller.
    Project64,
    /// The `.srm` of Mupen64Plus-Next, ParaLLEl-N64 and Pinch64's libretro
    /// core.
    Combined,
}

impl From<ProfileArg> for Profile {
    fn from(arg: ProfileArg) -> Self {
        match arg {
            ProfileArg::Mupen64plus => Self::Mupen64Plus,
            ProfileArg::Project64 => Self::Project64,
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
    pub with_save: Option<&'a Path>,
    pub with_paks: &'a [(usize, PathBuf)],
    pub write_back: Option<&'a Path>,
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
const ENDS_EARLY: &str = "the file ends before the board does, and conversion reads the missing bytes as erased, as Project64 does for EEPROM and FlashRAM";
const ONE_CARD: &str = "a Project64 .mpk holds one Controller Pak, listed as port 1; its file name gives the controller (_Cont_N)";

pub fn migrate(request: &Request) -> Result<ExitCode, String> {
    let extension = request
        .source
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    let mut inputs = vec![("source save", request.source)];
    inputs.extend(request.image.map(|image| ("cartridge image", image)));
    inputs.extend(request.with_save.map(|save| ("--with-save", save)));
    inputs.extend(
        request
            .with_paks
            .iter()
            .map(|(_, path)| ("--with-pak", path.as_path())),
    );
    let mut outputs: Vec<(&str, &Path)> = Vec::new();
    outputs.extend(request.save_out.map(|path| ("--save-out", path)));
    outputs.extend(
        request
            .pak_out
            .iter()
            .map(|(_, path)| ("--pak-out", path.as_path())),
    );
    outputs.extend(request.write_back.map(|path| ("--write-back", path)));
    pinch64_host::check_output_paths(&inputs, &outputs)?;
    if request.write_back.is_some() && request.with_save.is_none() && request.with_paks.is_empty() {
        return Err("--write-back needs --with-save or --with-pak".into());
    }
    for (option, ports) in [
        ("--pak-out", request.pak_out),
        ("--with-pak", request.with_paks),
    ] {
        let mut seen = [false; migration::PAKS];
        for &(port, _) in ports {
            if std::mem::replace(&mut seen[port], true) {
                return Err(format!("more than one {option} for port {}", port + 1));
            }
        }
    }

    pinch64_host::save_file::check_external_path(request.source)?;
    let bytes = crate::case::read_bounded(request.source, SOURCE_MAX_BYTES, "source save")
        .map_err(|error| error.to_string())?;
    let file = migration::identify(request.profile, extension, bytes.len())
        .map_err(|error| format!("{}: {error}", request.source.display()))?;
    let preview = migration::preview(file, &bytes);

    let mut uncertainties = Vec::new();
    if preview.cartridge.iter().any(|region| region.words_reversed) {
        uncertainties.push(HOST_ORDER);
    }
    match file {
        SourceFile::Eeprom | SourceFile::Project64(Medium::Eeprom) if bytes.len() == 0x800 => {
            uncertainties.push(SHORT_EEPROM);
        }
        SourceFile::Project64Pak => uncertainties.push(ONE_CARD),
        _ => {}
    }

    let image = request
        .image
        .map(|path| crate::read_cartridge(path, Format::Text))
        .transpose()?;
    let board = image.as_ref().and_then(CartridgeImage::save_board);
    if let SourceFile::Project64(medium) = file {
        // Without an image, compare with the medium's smallest board.
        let needed = board.as_ref().map_or(
            match medium {
                Medium::Eeprom => 0x200,
                Medium::Sram => 0x8000,
                Medium::FlashRam => 0x2_0000,
            },
            |board| board.bytes,
        );
        if bytes.len() < needed {
            uncertainties.push(ENDS_EARLY);
        }
    }
    let with_save = match (request.with_save, board.as_ref()) {
        (None, _) => None,
        (Some(path), Some(board)) => Some(read_exact(path, board.bytes, "--with-save")?),
        (Some(_), None) => return Err("--with-save: the image has no recognized save board".into()),
    };
    let mut with_paks = [const { None }; migration::PAKS];
    for (port, path) in request.with_paks {
        let card = read_exact(path, CONTROLLER_PAK_BYTES, "--with-pak")?;
        with_paks[*port] = Some(<[u8; CONTROLLER_PAK_BYTES]>::try_from(card).expect("exact size"));
    }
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

    if let Some(path) = request.write_back {
        let paks = with_paks.each_ref().map(Option::as_ref);
        match migration::write_back(file, &bytes, board.as_ref(), with_save.as_deref(), &paks) {
            Ok(copy) => match pinch64_host::create_owned_state(path, &copy) {
                Ok(()) => written.push(Written {
                    what: format!(".{} for {}", file.extension(), file.profile().name()),
                    sha256: pinch64_host::sha256_hex(&copy),
                }),
                Err(error) => problems.push(format!("--write-back {}: {error}", path.display())),
            },
            Err(mismatch) => problems.push(format!(
                "--write-back {} was not written: {mismatch}",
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

/// A Pinch64 save or card to write back. A save must fill the image's board.
fn read_exact(path: &Path, bytes: usize, option: &str) -> Result<Vec<u8>, String> {
    pinch64_host::save_file::check_external_path(path)?;
    let data = crate::case::read_bounded(path, bytes as u64, option).map_err(|e| e.to_string())?;
    if data.len() != bytes {
        return Err(format!(
            "{option} {}: {} bytes, but {bytes} are needed",
            path.display(),
            data.len()
        ));
    }
    Ok(data)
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
