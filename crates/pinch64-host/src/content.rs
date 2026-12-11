// SPDX-License-Identifier: GPL-3.0-or-later

//! Prepare local standalone content before acquiring progress or starting a machine.

use pinch64_core::{
    CARTRIDGE_ROM_MAX_BYTES, CARTRIDGE_ROM_MIN_BYTES, CartridgeCic, CartridgeImage,
    CartridgeImageError,
};
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use zip::read::{ArchiveOffset, Config, OwnedZipFileEntry};
use zip::result::ZipError;
use zip::unstable::read::ZipIterable;
use zip::{CompressionMethod, ZipReadOptions};

const ROM_LIMIT: u64 = CARTRIDGE_ROM_MAX_BYTES as u64;
// Enough for two aperture-sized images plus headers or incompressible DEFLATE overhead.
const ARCHIVE_LIMIT: u64 = 2 * ROM_LIMIT + 8 * 1024 * 1024;
const EXPANSION_LIMIT: u64 = 2 * ROM_LIMIT;
const ENTRY_LIMIT: usize = 4096;
const CHUNK: usize = 64 * 1024;
const PREPARE_TIME: Duration = Duration::from_secs(15);

pub enum Content {
    Ready(CartridgeImage),
    Choose(ArchiveChoices),
}

/// Keeps the original read-only file open while the player chooses. A member
/// is selected by its row in this list, even when names or labels coincide.
pub struct ArchiveChoices {
    source: File,
    len: u64,
    members: Vec<Member>,
}

struct Member {
    ordinal: usize,
    label: String,
    digest: [u8; 32],
}

#[derive(Debug)]
pub enum Error {
    Read(io::Error),
    Image(CartridgeImageError),
    Archive(ZipError),
    Unsupported(&'static str),
    Limit(&'static str),
    NoGame,
    Changed,
    UnknownSelection,
    Cancelled,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(err) => write!(f, "read game: {err}"),
            Self::Image(err) => write!(f, "recognize cartridge: {err}"),
            Self::Archive(err) => write!(f, "read ZIP: {err}"),
            Self::Unsupported(reason) | Self::Limit(reason) => f.write_str(reason),
            Self::NoGame => f.write_str("the ZIP has no supported cartridge images"),
            Self::Changed => f.write_str("the archive changed while opening; open it again"),
            Self::UnknownSelection => f.write_str("choose one of the listed archive entries"),
            Self::Cancelled => f.write_str("opening game was cancelled"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(err: io::Error) -> Self {
        if let Some(stop) = err.get_ref().and_then(|err| err.downcast_ref::<Stop>()) {
            return match stop {
                Stop::Cancelled => Self::Cancelled,
                Stop::TimedOut => Self::Limit("opening the game exceeded the time limit"),
                Stop::Input => Self::Limit("archive exceeded the input read limit"),
            };
        }
        Self::Read(err)
    }
}

impl From<ZipError> for Error {
    fn from(err: ZipError) -> Self {
        match err {
            ZipError::Io(err) if err.get_ref().is_some_and(|err| err.is::<Stop>()) => err.into(),
            other => Self::Archive(other),
        }
    }
}

#[derive(Debug)]
enum Stop {
    Cancelled,
    TimedOut,
    Input,
}

impl fmt::Display for Stop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for Stop {}

#[derive(Clone, Copy)]
struct Control<'a> {
    cancel: &'a AtomicBool,
    deadline: Instant,
}

impl<'a> Control<'a> {
    fn new(cancel: &'a AtomicBool) -> Self {
        Self {
            cancel,
            deadline: Instant::now() + PREPARE_TIME,
        }
    }

    fn check(self) -> io::Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            Err(io::Error::other(Stop::Cancelled))
        } else if Instant::now() >= self.deadline {
            Err(io::Error::other(Stop::TimedOut))
        } else {
            Ok(())
        }
    }
}

struct Source<'a> {
    file: BufReader<&'a mut File>,
    len: u64,
    position: u64,
    input_left: u64,
    control: Control<'a>,
}

impl Read for Source<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.control.check()?;
        let available = self.len.saturating_sub(self.position);
        if self.input_left == 0 && available != 0 && !bytes.is_empty() {
            return Err(io::Error::other(Stop::Input));
        }
        let limit = bytes.len().min(available.min(self.input_left) as usize);
        let count = self.file.read(&mut bytes[..limit])?;
        self.position += count as u64;
        self.input_left -= count as u64;
        Ok(count)
    }
}

impl Seek for Source<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.control.check()?;
        let absolute = match position {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
            SeekFrom::End(offset) => self.len.checked_add_signed(offset),
        }
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "archive offset out of range")
        })?;
        self.position = self.file.seek(SeekFrom::Start(absolute))?;
        Ok(self.position)
    }
}

/// Open raw dumps by signature or inspect a ZIP in central-directory order.
/// All reads are local. Only a prepared canonical image can enter a session.
pub fn open(path: &Path, cancel: &AtomicBool) -> Result<Content, Error> {
    let control = Control::new(cancel);
    control.check()?;
    if !fs::metadata(path)?.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "expected a regular file").into());
    }
    let mut source = File::open(path)?;
    let metadata = source.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "expected a regular file").into());
    }
    let len = metadata.len();
    let mut magic = [0; 6];
    source.read_exact(&mut magic[..len.min(6) as usize])?;
    match &magic[..4] {
        b"PK\x03\x04" | b"PK\x05\x06" => {}
        b"PK\x07\x08" => return Err(Error::Unsupported("split ZIP archives are unsupported")),
        b"7z\xbc\xaf" if magic[4..] == [0x27, 0x1c] => {
            return Err(Error::Unsupported("7-Zip games are not supported yet"));
        }
        [0x1f, 0x8b, ..] => return Err(Error::Unsupported("GZIP games are unsupported")),
        b"Rar!" => return Err(Error::Unsupported("RAR games are unsupported")),
        prefix => {
            let len = usize::try_from(len).unwrap_or(usize::MAX);
            CartridgeImage::check_layout(prefix.try_into().unwrap(), len).map_err(Error::Image)?;
            source.rewind()?;
            let mut bytes = allocate(len)?;
            for chunk in bytes.chunks_mut(CHUNK) {
                control.check()?;
                source.read_exact(chunk)?;
            }
            if source.read(&mut [0])? != 0 {
                return Err(Error::Changed);
            }
            return canonical(bytes, control).map(Content::Ready);
        }
    }
    if len > ARCHIVE_LIMIT {
        return Err(Error::Limit("ZIP file exceeds the supported size"));
    }

    let mut members = Vec::new();
    let mut expansion_left = EXPANSION_LIMIT;
    let mut archive = zip(&mut source, len, control)?;
    let entries = archive.files()?;
    let mut ordinal = 0;
    while let Some(entry) = entries.next() {
        control.check()?;
        let owned: OwnedZipFileEntry = entry?.into();
        // Borrow the entry metadata. An owned ZipFile drains the unread
        // compressed stream on drop, which is unnecessary for seekable ZIP.
        let entry = owned.as_ref();
        ordinal += 1;
        if entry.encrypted() {
            return Err(Error::Unsupported("encrypted ZIP archives are unsupported"));
        }
        if !entry.is_file() || entry.size() < CARTRIDGE_ROM_MIN_BYTES as u64 {
            continue;
        }
        if !matches!(
            entry.compression(),
            CompressionMethod::Stored | CompressionMethod::Deflated
        ) {
            return Err(Error::Unsupported(
                "ZIP uses a compression method other than Store or Deflate",
            ));
        }
        let size = entry.size();
        let name = entry.name()?;
        // A useful name is optional. The same cartridge layout check as raw
        // Open decides eligibility. Unrelated files cost a four-byte probe.
        let mut game = owned
            .as_ref()
            .with_reader(entries.reader_mut(), ZipReadOptions::new())?;
        let mut prefix = [0; CARTRIDGE_ROM_MIN_BYTES];
        let signature = prefix.first_chunk_mut::<4>().unwrap();
        game.read_exact(signature).map_err(zip_read)?;
        charge(&mut expansion_left, 4)?;
        let layout_len = size.min(ROM_LIMIT) as usize;
        if CartridgeImage::check_layout(*signature, layout_len).is_err() {
            continue;
        }
        if size > ROM_LIMIT {
            return Err(Error::Limit(
                "a ZIP cartridge exceeds the cartridge ROM aperture",
            ));
        }
        charge(&mut expansion_left, (CARTRIDGE_ROM_MIN_BYTES - 4) as u64)?;
        game.read_exact(&mut prefix[4..]).map_err(zip_read)?;
        let boot_area = CartridgeImage::from_bytes(prefix.to_vec()).map_err(Error::Image)?;
        if CartridgeCic::identify(&boot_area).is_none() {
            continue;
        }
        charge(&mut expansion_left, size - CARTRIDGE_ROM_MIN_BYTES as u64)?;
        let digest = hash_member(&mut game, &prefix, size, control)?;
        let label = member_label(&name);
        members.push(Member {
            ordinal,
            label,
            digest,
        });
    }
    drop(archive);
    let choices = ArchiveChoices {
        source,
        len,
        members,
    };
    match choices.members.len() {
        0 => Err(Error::NoGame),
        1 => choices.load(0, control).map(Content::Ready),
        _ => Ok(Content::Choose(choices)),
    }
}

impl ArchiveChoices {
    pub fn labels(&self) -> impl Iterator<Item = &str> {
        self.members.iter().map(|member| member.label.as_str())
    }

    pub fn select(self, row: usize, cancel: &AtomicBool) -> Result<CartridgeImage, Error> {
        self.load(row, Control::new(cancel))
    }

    fn load(mut self, row: usize, control: Control<'_>) -> Result<CartridgeImage, Error> {
        let member = self.members.get(row).ok_or(Error::UnknownSelection)?;
        if self.source.metadata()?.len() != self.len {
            return Err(Error::Changed);
        }
        let mut archive = zip(&mut self.source, self.len, control)?;
        let entries = archive.files()?;
        let mut chosen = None;
        for _ in 0..member.ordinal {
            chosen = Some(entries.next().ok_or(Error::Changed)??);
        }
        let entry: OwnedZipFileEntry = chosen.ok_or(Error::Changed)?.into();
        let entry = entry.as_ref();
        let len = usize::try_from(entry.size()).map_err(|_| Error::Changed)?;
        if len > CARTRIDGE_ROM_MAX_BYTES || !entry.is_file() || entry.encrypted() {
            return Err(Error::Changed);
        }
        let mut reader = entry.with_reader(entries.reader_mut(), ZipReadOptions::new())?;
        let mut bytes = allocate(len)?;
        let mut digest = Sha256::new();
        for chunk in bytes.chunks_mut(CHUNK) {
            control.check()?;
            reader.read_exact(chunk).map_err(zip_read)?;
            digest.update(&*chunk);
        }
        check_member_end(&mut reader)?;
        if digest.finalize().as_slice() != member.digest {
            return Err(Error::Changed);
        }
        canonical(bytes, control)
    }
}

fn zip<'a>(
    file: &'a mut File,
    len: u64,
    control: Control<'a>,
) -> Result<ZipIterable<Source<'a>>, Error> {
    let mut source = Source {
        file: BufReader::new(file),
        len,
        position: 0,
        input_left: ARCHIVE_LIMIT + 2 * 1024 * 1024,
        control,
    };
    check_footer(&mut source)?;
    let archive = ZipIterable::try_new(
        source,
        Config {
            archive_offset: ArchiveOffset::Known(0),
        },
    )?;
    if archive.len() > ENTRY_LIMIT {
        return Err(Error::Limit("ZIP contains too many entries"));
    }
    Ok(archive.enforce_header_consistency(true))
}

// The upstream reader allocates the ZIP64 end record's extensible data sector
// in one buffer. This product envelope fits in classic ZIP, so reject ZIP64
// directory locators before handing off parsing. ZIP64 per-entry fields in a
// classic directory are still understood by the library.
fn check_footer(source: &mut Source<'_>) -> Result<(), Error> {
    const END: usize = 22;
    const LOCATOR: usize = 20;
    let count = source
        .len
        .min((u16::MAX as usize + END + LOCATOR + 1) as u64) as usize;
    source.seek(SeekFrom::End(-(count as i64)))?;
    let mut tail = vec![0; count];
    source.read_exact(&mut tail)?;
    let mut found = false;
    for (start, footer) in tail.windows(END).enumerate() {
        if &footer[..4] != b"PK\x05\x06" {
            continue;
        }
        if start >= LOCATOR && &tail[start - LOCATOR..start - LOCATOR + 4] == b"PK\x06\x07" {
            return Err(Error::Unsupported("ZIP64 directories are unsupported"));
        }
        let comment = u16::from_le_bytes([footer[20], footer[21]]) as usize;
        found |= start + END + comment == count;
    }
    if !found {
        return Err(invalid_zip("missing or incomplete ZIP directory"));
    }
    Ok(())
}

fn charge(left: &mut u64, bytes: u64) -> Result<(), Error> {
    *left = left.checked_sub(bytes).ok_or(Error::Limit(
        "ZIP exceeds the cumulative cartridge expansion limit",
    ))?;
    Ok(())
}

fn allocate(len: usize) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(len)
        .map_err(|_| Error::Limit("not enough memory for the cartridge"))?;
    bytes.resize(len, 0);
    Ok(bytes)
}

fn canonical(bytes: Vec<u8>, control: Control<'_>) -> Result<CartridgeImage, Error> {
    control.check()?;
    let image = CartridgeImage::from_bytes(bytes).map_err(Error::Image)?;
    control.check()?;
    Ok(image)
}

fn hash_member(
    reader: &mut impl Read,
    prefix: &[u8],
    len: u64,
    control: Control<'_>,
) -> Result<[u8; 32], Error> {
    let mut digest = Sha256::new();
    digest.update(prefix);
    let mut buffer = [0; CHUNK];
    let mut left = len - prefix.len() as u64;
    while left != 0 {
        control.check()?;
        let chunk = &mut buffer[..left.min(CHUNK as u64) as usize];
        reader.read_exact(chunk).map_err(zip_read)?;
        digest.update(&*chunk);
        left -= chunk.len() as u64;
    }
    check_member_end(reader)?;
    Ok(digest.finalize().into())
}

fn check_member_end(reader: &mut impl Read) -> Result<(), Error> {
    // The upstream CRC reader reports a mismatch at EOF.
    if reader.read(&mut [0]).map_err(zip_read)? != 0 {
        return Err(invalid_zip("ZIP member exceeds its declared size"));
    }
    Ok(())
}

fn zip_read(err: io::Error) -> Error {
    if err.get_ref().is_some_and(|err| err.is::<Stop>()) {
        return err.into();
    }
    Error::Archive(ZipError::Io(err))
}

fn invalid_zip(reason: &'static str) -> Error {
    Error::Archive(ZipError::InvalidArchive(reason.into()))
}

fn member_label(name: &str) -> String {
    const MAX_LABEL_CHARS: usize = 240;
    let mut chars = name.chars();
    let mut label: String = chars
        .by_ref()
        .take(MAX_LABEL_CHARS)
        .map(|ch| match ch {
            '\u{061c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' => '�',
            ch if ch.is_control() => '�',
            ch => ch,
        })
        .collect();
    if chars.next().is_some() {
        label.push('…');
    }
    label
}

#[cfg(test)]
mod tests;
