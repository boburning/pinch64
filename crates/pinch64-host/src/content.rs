// SPDX-License-Identifier: GPL-3.0-or-later

//! Prepare local standalone content before acquiring progress or starting a machine.

use crate::patch::{self, Bps, PATCH_READ_LIMIT, Refusal};
use flate2::{Decompress, FlushDecompress, Status};
use pinch64_core::{
    CARTRIDGE_ROM_MAX_BYTES, CARTRIDGE_ROM_MIN_BYTES, CartridgeCic, CartridgeImage,
    CartridgeImageError, GameBoyCartridge, Ipl3BootError,
};
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use zip::read::{ArchiveOffset, Config, ZipFileEntry};
use zip::result::ZipError;
use zip::unstable::format::blocks::Zip32CentralDirectoryEnd;
use zip::unstable::read::{ZipIterable, ZipIterableFiles};
use zip::{CompressionMethod, HasZipMetadata};

mod seven_zip;

const ROM_LIMIT: u64 = CARTRIDGE_ROM_MAX_BYTES as u64;
// Enough for two aperture-sized images plus headers or incompressible DEFLATE overhead.
const ARCHIVE_LIMIT: u64 = 2 * ROM_LIMIT + 8 * 1024 * 1024;
const EXPANSION_LIMIT: u64 = 2 * ROM_LIMIT;
const ENTRY_LIMIT: usize = 4096;
const CHUNK: usize = 64 * 1024;
// A time budget for one preparation: a raw file or an archive, both looks of
// `open_to_play` together, one `select`, one patch. It is checked between
// chunks like cancellation, so it does not interrupt a read that the system
// leaves unanswered.
//
// The limits above already bound the bytes read and decoded, so the work
// ends on any storage that keeps answering. The budget stays for the opens
// that nobody can stop. This is the reason found in the code on December 30,
// 2026; none was recorded when the budget was added. The player reads the Game Boy cartridge of a Transfer Pak
// with a flag that nothing sets and names this deadline as its bound. A
// confirmed recovery opens the game again and its player cannot cancel. The
// cartridge diagnostic passes a flag that nothing sets. In the library
// check, which stops when its panel closes, a game starts or a new check
// begins, the budget keeps one slow file from holding up the others. The opening screen has Cancel but shows
// no progress, so without the budget a slow open looks like a hang.
//
// The cost is that a real game on slow storage is refused: 64 MiB in 15
// seconds is about 4 MiB/s. Remove the budget, or make it report slow
// progress, once every caller passes a flag that its player can set and the
// opening screen shows progress (#2561).
//
// #593 chose 15 seconds and did not measure it (#2552). It measured 0.9 s to
// open a zero-padded 252 MiB ZIP. The player guide says a large 7z takes a
// few seconds and that several large games in one archive can reach the limit.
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
    format: Format,
    members: Vec<Member>,
    boot_code: BootCode,
}

#[derive(Clone, Copy)]
enum Format {
    Zip,
    SevenZip,
}

/// `ordinal` counts the entries of the archive in their order: from one in
/// a ZIP and from zero in a 7z.
struct Member {
    ordinal: usize,
    label: String,
    version: u8,
    digest: [u8; 32],
}

#[derive(Debug)]
pub enum Error {
    Read(io::Error),
    Image(CartridgeImageError),
    Boot(Ipl3BootError),
    /// The archive is damaged.
    Archive(String),
    Unsupported(&'static str),
    Limit(&'static str),
    NoGame,
    Changed,
    UnknownSelection,
    /// The patch file can't be read, or makes no game.
    Patch(String),
    /// The patch was made for another image.
    OtherPatch,
    Cancelled,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(err) => write!(f, "read game: {err}"),
            Self::Image(err) => write!(f, "recognize cartridge: {err}"),
            Self::Boot(err) => write!(f, "authenticate cartridge: {err}"),
            Self::Archive(err) => write!(f, "read archive: {err}"),
            Self::Unsupported(reason) | Self::Limit(reason) => f.write_str(reason),
            Self::NoGame => f.write_str("the archive has no supported cartridge images"),
            Self::Changed => f.write_str("the archive changed while opening; open it again"),
            Self::UnknownSelection => f.write_str("choose one of the listed archive entries"),
            Self::Patch(reason) => write!(f, "read patch: {reason}"),
            Self::OtherPatch => f.write_str("the patch was made for another game or revision"),
            Self::Cancelled => f.write_str("opening game was cancelled"),
        }
    }
}

impl std::error::Error for Error {}

const TIMED_OUT: &str = "opening the game exceeded the time limit";
const NO_MEMORY: &str = "not enough memory for the cartridge";
const OVER_APERTURE: &str = "an archived cartridge exceeds the cartridge ROM aperture";

impl Error {
    /// Whether another try with the same bytes could end differently.
    pub(crate) fn is_transient(&self) -> bool {
        matches!(
            self,
            Self::Read(_) | Self::Changed | Self::Cancelled | Self::Limit(TIMED_OUT | NO_MEMORY)
        )
    }
}

impl From<io::Error> for Error {
    fn from(err: io::Error) -> Self {
        if let Some(stop) = err.get_ref().and_then(|err| err.downcast_ref::<Stop>()) {
            return match stop {
                Stop::Cancelled => Self::Cancelled,
                Stop::TimedOut => Self::Limit(TIMED_OUT),
                Stop::Input => Self::Limit("archive exceeded the input read limit"),
            };
        }
        Self::Read(err)
    }
}

impl From<ZipError> for Error {
    fn from(err: ZipError) -> Self {
        match err {
            ZipError::Io(err) => decoded(err),
            other => Self::Archive(other.to_string()),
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
    boot_code: BootCode,
}

/// Which IPL3s an image may have.
#[derive(Clone, Copy, PartialEq)]
enum BootCode {
    /// Only those that a supported CIC accepts.
    Accepted,
    /// Changed ones too. See [`open_to_play`].
    Any,
}

impl BootCode {
    fn takes(self, image: &CartridgeImage) -> bool {
        self == Self::Any || CartridgeCic::identify(image).is_some()
    }
}

impl<'a> Control<'a> {
    fn new(cancel: &'a AtomicBool) -> Self {
        Self {
            cancel,
            deadline: Instant::now() + PREPARE_TIME,
            boot_code: BootCode::Accepted,
        }
    }

    fn with(self, boot_code: BootCode) -> Self {
        Self { boot_code, ..self }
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
    file: &'a mut File,
    len: u64,
    position: u64,
    input_left: u64,
    control: Control<'a>,
    footer: Vec<u8>,
}

impl Read for Source<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.control.check()?;
        let available = self.len.saturating_sub(self.position);
        if self.input_left == 0 && available != 0 && !bytes.is_empty() {
            return Err(io::Error::other(Stop::Input));
        }
        let limit = bytes.len().min(available.min(self.input_left) as usize);
        let footer_start = self.len - self.footer.len() as u64;
        let count = if limit == 0 {
            0
        } else if self.position >= footer_start {
            let offset = (self.position - footer_start) as usize;
            bytes[..limit].copy_from_slice(&self.footer[offset..offset + limit]);
            limit
        } else {
            let limit = limit.min((footer_start - self.position) as usize);
            self.file.read(&mut bytes[..limit])?
        };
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
        // The system would refuse some offsets with an error of its own, which
        // must not pass for a failure to read.
        .filter(|absolute| *absolute <= self.len)
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "archive offset out of range")
        })?;
        self.position = self.file.seek(SeekFrom::Start(absolute))?;
        Ok(self.position)
    }
}

/// Open raw dumps by signature or inspect an archive in its own order.
/// All reads are local. Only a prepared canonical image can enter a session.
pub fn open(path: &Path, cancel: &AtomicBool) -> Result<Content, Error> {
    open_with(path, Control::new(cancel))
}

/// [`open`], for a session from
/// [`boot_image_to_play`](crate::CartridgeSession::boot_image_to_play). Where
/// it finds no game, this takes images whose boot code was changed, so that
/// no supported CIC accepts it.
pub fn open_to_play(path: &Path, cancel: &AtomicBool) -> Result<Content, Error> {
    // Both looks share one time limit.
    let control = Control::new(cancel);
    match open_with(path, control) {
        Err(Error::Boot(_) | Error::NoGame) => open_with(path, control.with(BootCode::Any)),
        opened => opened,
    }
}

fn open_with(path: &Path, control: Control<'_>) -> Result<Content, Error> {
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
            within_limit(len)?;
            return seven_zip::open(source, len, control);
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
    within_limit(len)?;

    let mut members = Vec::new();
    let mut expansion_left = EXPANSION_LIMIT;
    let (mut archive, directory) = zip(&mut source, len, control)?;
    let entries = archive.files()?;
    let mut ordinal = 0;
    let mut cursor = directory.start;
    let mut ranges = Vec::new();
    while let Some(entry) = next_entry(entries, &mut cursor, directory.end)? {
        control.check()?;
        ordinal += 1;
        if entry.encrypted() {
            return Err(Error::Unsupported("encrypted ZIP archives are unsupported"));
        }
        let reader = entries.reader_mut();
        let (data, range) = member_range(&entry, reader, directory.start)?;
        ranges.push(range);
        if !entry.is_file() || entry.size() < CARTRIDGE_ROM_MIN_BYTES as u64 {
            continue;
        }
        let size = entry.size();
        let name = entry.name()?;
        // A useful name is optional. The same cartridge layout check as raw
        // Open decides eligibility. Unrelated files cost a four-byte probe.
        let mut game = member_reader(&entry, reader, data)?;
        let mut prefix = [0; CARTRIDGE_ROM_MIN_BYTES];
        let signature = prefix.first_chunk_mut::<4>().unwrap();
        game.read_exact(signature).map_err(decoded)?;
        charge(&mut expansion_left, 4)?;
        let layout_len = size.min(ROM_LIMIT) as usize;
        if CartridgeImage::check_layout(*signature, layout_len).is_err() {
            continue;
        }
        if size > ROM_LIMIT {
            return Err(Error::Limit(OVER_APERTURE));
        }
        charge(&mut expansion_left, (CARTRIDGE_ROM_MIN_BYTES - 4) as u64)?;
        game.read_exact(&mut prefix[4..]).map_err(decoded)?;
        let boot_area = CartridgeImage::from_bytes(prefix.to_vec()).map_err(Error::Image)?;
        if !control.boot_code.takes(&boot_area) {
            continue;
        }
        charge(&mut expansion_left, size - CARTRIDGE_ROM_MIN_BYTES as u64)?;
        let digest = hash_member(&mut game, &prefix, size, entry.crc32(), control)?;
        let label = member_label(&name);
        members.push(Member {
            ordinal,
            label,
            version: boot_area.header().version,
            digest,
        });
    }
    if cursor != directory.end {
        return Err(invalid(
            "ZIP directory record count does not match its size",
        ));
    }
    check_overlaps(&mut ranges)?;
    drop(archive);
    distinguish_labels(&mut members);
    control.check()?;
    let choices = ArchiveChoices {
        source,
        len,
        format: Format::Zip,
        members,
        boot_code: control.boot_code,
    };
    match choices.members.len() {
        0 => Err(Error::NoGame),
        1 => choices.load(0, control).map(Content::Ready),
        _ => Ok(Content::Choose(choices)),
    }
}

/// The largest Game Boy ROM, 8 MiB (Pan Docs, The Cartridge Header, 0148).
pub(crate) const GAME_BOY_ROM_LIMIT: usize = 0x8000 << 8;

/// Read a Game Boy cartridge ROM from a raw dump, or from a ZIP whose one
/// member passes the Game Boy header check. The ZIP is checked as strictly
/// as a game's: its records, member CRCs and the read limits.
pub fn open_game_boy(path: &Path, cancel: &AtomicBool) -> Result<Vec<u8>, Error> {
    let control = Control::new(cancel);
    control.check()?;
    // Opening a FIFO for reading would wait for a writer.
    if !fs::metadata(path)?.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "expected a regular file").into());
    }
    let mut source = File::open(path)?;
    let metadata = source.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "expected a regular file").into());
    }
    let len = metadata.len();
    let mut magic = [0; 4];
    let probe = &mut magic[..len.min(4) as usize];
    source.read_exact(probe)?;
    if !matches!(&magic, b"PK\x03\x04" | b"PK\x05\x06") {
        // A damaged archive can pass the raw cartridge size and mapper
        // checks. Never mount the container itself or key a save by it.
        if &magic == b"PK\x07\x08" {
            return Err(Error::Unsupported("split ZIP archives are unsupported"));
        }
        if &magic == b"7z\xbc\xaf" {
            return Err(Error::Unsupported(
                "a Game Boy cartridge cannot be read from a 7z archive",
            ));
        }
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
        {
            return Err(invalid("missing ZIP signature"));
        }
        if len > GAME_BOY_ROM_LIMIT as u64 {
            return Err(Error::Limit("the Game Boy ROM exceeds 8 MiB"));
        }
        source.rewind()?;
        let mut bytes = allocate(len as usize)?;
        for chunk in bytes.chunks_mut(CHUNK) {
            control.check()?;
            source.read_exact(chunk)?;
        }
        if source.read(&mut [0])? != 0 {
            return Err(Error::Changed);
        }
        return Ok(bytes);
    }
    within_limit(len)?;
    let mut expansion_left = EXPANSION_LIMIT;
    let (mut archive, directory) = zip(&mut source, len, control)?;
    let entries = archive.files()?;
    let mut cursor = directory.start;
    let mut ranges = Vec::new();
    let mut found = None;
    while let Some(entry) = next_entry(entries, &mut cursor, directory.end)? {
        control.check()?;
        if entry.encrypted() {
            return Err(Error::Unsupported("encrypted ZIP archives are unsupported"));
        }
        let reader = entries.reader_mut();
        let (data, range) = member_range(&entry, reader, directory.start)?;
        ranges.push(range);
        // Every supported ROM is 32 KiB times a power of two.
        let size = entry.size();
        if !entry.is_file()
            || size < 0x8000
            || size > GAME_BOY_ROM_LIMIT as u64
            || !size.is_power_of_two()
        {
            continue;
        }
        // Probe the header first: a raw 32 KiB battery save beside the ROM
        // must not pass as a cartridge.
        let mut member = member_reader(&entry, reader, data)?;
        let mut header = [0; GAME_BOY_HEADER_END];
        charge(&mut expansion_left, header.len() as u64)?;
        member.read_exact(&mut header).map_err(decoded)?;
        if !game_boy_header_checks(&header) {
            continue;
        }
        charge(&mut expansion_left, size - header.len() as u64)?;
        let mut bytes = allocate(size as usize)?;
        bytes[..header.len()].copy_from_slice(&header);
        let mut crc = crc32fast::Hasher::new();
        crc.update(&header);
        for chunk in bytes[header.len()..].chunks_mut(CHUNK) {
            control.check()?;
            member.read_exact(chunk).map_err(decoded)?;
            crc.update(chunk);
        }
        check_member_end(&mut member, crc, entry.crc32())?;
        if GameBoyCartridge::check_rom(&bytes).is_err() {
            continue;
        }
        if found.is_some() {
            return Err(Error::Unsupported(
                "the ZIP has more than one Game Boy cartridge; extract the one to use",
            ));
        }
        found = Some(bytes);
    }
    if cursor != directory.end {
        return Err(invalid(
            "ZIP directory record count does not match its size",
        ));
    }
    check_overlaps(&mut ranges)?;
    found.ok_or(Error::Unsupported(
        "the ZIP has no supported Game Boy cartridge",
    ))
}

const GAME_BOY_HEADER_END: usize = 0x150;

/// The header checksum the Game Boy boot ROM checks before running a
/// cartridge (Pan Docs, The Cartridge Header, 014D).
fn game_boy_header_checks(header: &[u8; GAME_BOY_HEADER_END]) -> bool {
    let sum = header[0x134..=0x14c]
        .iter()
        .fold(0u8, |sum, byte| sum.wrapping_sub(*byte).wrapping_sub(1));
    sum == header[0x14d]
}

impl ArchiveChoices {
    pub fn labels(&self) -> impl Iterator<Item = &str> {
        self.members.iter().map(|member| member.label.as_str())
    }

    pub fn select(self, row: usize, cancel: &AtomicBool) -> Result<CartridgeImage, Error> {
        let control = Control::new(cancel).with(self.boot_code);
        self.load(row, control)
    }

    fn load(mut self, row: usize, control: Control<'_>) -> Result<CartridgeImage, Error> {
        let member = self.members.get(row).ok_or(Error::UnknownSelection)?;
        if self.source.metadata()?.len() != self.len {
            return Err(Error::Changed);
        }
        if let Format::SevenZip = self.format {
            return seven_zip::load(&mut self.source, self.len, member, control);
        }
        let (mut archive, directory) = zip(&mut self.source, self.len, control)?;
        let entries = archive.files()?;
        let mut cursor = directory.start;
        let mut chosen = None;
        for _ in 0..member.ordinal {
            chosen = next_entry(entries, &mut cursor, directory.end)?;
        }
        let entry = chosen.ok_or(Error::Changed)?;
        let len = usize::try_from(entry.size()).map_err(|_| Error::Changed)?;
        if len > CARTRIDGE_ROM_MAX_BYTES || !entry.is_file() || entry.encrypted() {
            return Err(Error::Changed);
        }
        let source = entries.reader_mut();
        let (data, _) = member_range(&entry, source, directory.start)?;
        let mut reader = member_reader(&entry, source, data)?;
        read_member(&mut reader, len, entry.crc32(), member, control)
    }
}

/// Read the chosen member again, and refuse it unless it is the one listed.
fn read_member(
    reader: &mut impl Read,
    len: usize,
    expected_crc: u32,
    member: &Member,
    control: Control<'_>,
) -> Result<CartridgeImage, Error> {
    let mut bytes = allocate(len)?;
    let mut source_hash = Some(Sha256::new());
    let mut crc = crc32fast::Hasher::new();
    for (index, chunk) in bytes.chunks_mut(CHUNK).enumerate() {
        control.check()?;
        reader.read_exact(chunk).map_err(decoded)?;
        // Only the selected bytes determine whether normalization is a no-op.
        // A swapped dump needs its own digest before the in-place swap.
        if index == 0 && chunk.starts_with(&CartridgeImage::Z64_SIGNATURE) {
            source_hash = None;
        }
        if let Some(hash) = &mut source_hash {
            hash.update(&*chunk);
        }
        crc.update(chunk);
    }
    check_member_end(reader, crc, expected_crc)?;
    control.check()?;
    if let Some(hash) = source_hash {
        if hash.finalize().as_slice() != member.digest {
            return Err(Error::Changed);
        }
        return canonical(bytes, control);
    }

    let image = CartridgeImage::from_bytes(bytes).map_err(|_| Error::Changed)?;
    if image.sha256() != member.digest {
        return Err(Error::Changed);
    }
    authenticate(image, control)
}

fn zip<'a>(
    file: &'a mut File,
    len: u64,
    control: Control<'a>,
) -> Result<(ZipIterable<Source<'a>>, Range<u64>), Error> {
    let mut source = Source {
        file,
        len,
        position: 0,
        input_left: ARCHIVE_LIMIT + 2 * 1024 * 1024,
        control,
        footer: Vec::new(),
    };
    let (footer, directory, count) = read_footer(&mut source)?;
    source.footer = footer;
    let archive = ZipIterable::try_new(
        source,
        Config {
            archive_offset: ArchiveOffset::Known(0),
        },
    )?;
    if archive.len() != count {
        return Err(invalid("ZIP directory records disagree"));
    }
    Ok((archive.enforce_header_consistency(true), directory))
}

// The upstream reader allocates the ZIP64 end record's extensible data sector
// in one buffer. This product envelope fits in classic ZIP, so reject ZIP64
// directory locators before handing off parsing. ZIP64 per-entry fields in a
// classic directory are still understood by the library.
fn read_footer(source: &mut Source<'_>) -> Result<(Vec<u8>, Range<u64>, usize), Error> {
    const END: usize = 22;
    const LOCATOR: usize = 20;
    // The pinned ZipIterable searches a 64 KiB comment range plus
    // the in-memory end record and its magic. Freeze even the locator
    // immediately before the earliest record it could consider.
    const READER_SEARCH: usize =
        (1 << 16) + size_of::<Zip32CentralDirectoryEnd>() + size_of::<u32>();
    let count = source.len.min((READER_SEARCH + LOCATOR) as u64) as usize;
    source.seek(SeekFrom::End(-(count as i64)))?;
    let mut tail = vec![0; count];
    source.read_exact(&mut tail)?;
    let mut found = None;
    for (start, footer) in tail.windows(END).enumerate() {
        if &footer[..4] != b"PK\x05\x06" {
            continue;
        }
        let comment = u16::from_le_bytes([footer[20], footer[21]]) as usize;
        let complete = start + END + comment == count;
        if start >= LOCATOR && &tail[start - LOCATOR..start - LOCATOR + 4] == b"PK\x06\x07" {
            // For earlier end records, the library only probes a locator
            // when a classic field has its ZIP64 sentinel value.
            // Parse its fixed fields without loading a false record's comment.
            let mut header = [0; END];
            header[..20].copy_from_slice(&footer[..20]);
            if complete || Zip32CentralDirectoryEnd::parse(&mut header.as_slice())?.may_be_zip64() {
                return Err(Error::Unsupported("ZIP64 directories are unsupported"));
            }
        }
        if complete && found.replace(start).is_some() {
            return Err(invalid("ambiguous ZIP directory end records"));
        }
    }
    let start = found.ok_or_else(|| invalid("missing or incomplete ZIP directory"))?;
    let end = Zip32CentralDirectoryEnd::parse(&mut &tail[start..])?;
    if end.may_be_zip64() {
        return Err(Error::Unsupported("ZIP64 directories are unsupported"));
    }
    if end.disk_number != 0
        || end.disk_with_central_directory != 0
        || end.number_of_files_on_this_disk != end.number_of_files
    {
        return Err(Error::Unsupported("split ZIP archives are unsupported"));
    }
    let count = usize::from(end.number_of_files);
    if count > ENTRY_LIMIT {
        return Err(Error::Limit("ZIP contains too many entries"));
    }
    let directory_start = u64::from(end.central_directory_offset);
    let directory_end = directory_start + u64::from(end.central_directory_size);
    if directory_end != source.len - tail.len() as u64 + start as u64 {
        return Err(invalid("ZIP directory does not end at its footer"));
    }
    // The upstream EOCD search sees the same bytes that passed this check,
    // even if another process rewrites the original during preparation.
    Ok((tail, directory_start..directory_end, count))
}

fn next_entry(
    entries: &mut ZipIterableFiles<Source<'_>>,
    cursor: &mut u64,
    directory_end: u64,
) -> Result<Option<ZipFileEntry<'static>>, Error> {
    let Some(entry) = entries.next().transpose()? else {
        return Ok(None);
    };
    let end = entries.reader_mut().stream_position()?;
    if entry.central_header_start() != *cursor || end <= *cursor || end > directory_end {
        return Err(invalid("ZIP record crosses the central directory boundary"));
    }
    *cursor = end;
    Ok(Some(entry))
}

fn member_range(
    entry: &ZipFileEntry<'_>,
    source: &mut Source<'_>,
    directory: u64,
) -> Result<(u64, Range<u64>), Error> {
    let start = entry.header_start();
    // The consistency pass caches the start from the checked local header.
    let data = entry.get_metadata().data_start(source)?;
    let end = data
        .checked_add(entry.compressed_size())
        .filter(|end| *end <= directory)
        .ok_or_else(|| invalid("ZIP member extends into the central directory"))?;
    let end = check_descriptor(entry, source, end, directory)?;
    Ok((data, start..end))
}

fn member_reader<'a>(
    entry: &ZipFileEntry<'_>,
    source: &'a mut Source<'_>,
    data: u64,
) -> Result<Box<dyn Read + 'a>, Error> {
    source.seek(SeekFrom::Start(data))?;
    let compressed = entry.compressed_size();
    let input = source.take(compressed);
    let reader: Box<dyn Read> = match entry.compression() {
        CompressionMethod::Stored if compressed == entry.size() => Box::new(input),
        CompressionMethod::Stored => return Err(invalid("stored ZIP member sizes disagree")),
        CompressionMethod::Deflated => Box::new(ExactDeflate {
            input: BufReader::new(input),
            decoder: Decompress::new(false),
            compressed,
            finished: false,
        }),
        _ => {
            return Err(Error::Unsupported(
                "ZIP uses a compression method other than Store or Deflate",
            ));
        }
    };
    Ok(reader)
}

// The higher-level Deflate reader can report EOF while leaving input unread.
// Keep the library's stream-end status and counters so ZIP framing is exact.
struct ExactDeflate<R> {
    input: R,
    decoder: Decompress,
    compressed: u64,
    finished: bool,
}

impl<R: BufRead> Read for ExactDeflate<R> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if self.finished || output.is_empty() {
            return Ok(0);
        }
        loop {
            let bytes = self.input.fill_buf()?;
            let before_in = self.decoder.total_in();
            let before_out = self.decoder.total_out();
            let status = self
                .decoder
                .decompress(bytes, output, FlushDecompress::None)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            let consumed = (self.decoder.total_in() - before_in) as usize;
            let decoded = (self.decoder.total_out() - before_out) as usize;
            self.input.consume(consumed);
            if status == Status::StreamEnd {
                if self.decoder.total_in() != self.compressed {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "trailing data in ZIP Deflate member",
                    ));
                }
                self.finished = true;
                return Ok(decoded);
            }
            if decoded != 0 {
                return Ok(decoded);
            }
            if consumed == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "incomplete ZIP Deflate member",
                ));
            }
        }
    }
}

fn check_descriptor(
    entry: &ZipFileEntry<'_>,
    source: &mut Source<'_>,
    end: u64,
    directory: u64,
) -> Result<u64, Error> {
    if !entry.flags().is_using_data_descriptor() {
        return Ok(end);
    }
    let mut bytes = [0; 24];
    let count = (directory - end).min(bytes.len() as u64) as usize;
    source.seek(SeekFrom::Start(end))?;
    source.read_exact(&mut bytes[..count]).map_err(decoded)?;
    // ZIP descriptors permit an optional signature and either size width.
    // Check both signature interpretations because a raw CRC can equal the signature.
    for start in [0, 4] {
        if start == 4 && !bytes[..count].starts_with(b"PK\x07\x08") {
            continue;
        }
        let Some(crc) = bytes[..count].get(start..start + 4) else {
            continue;
        };
        if crc != entry.crc32().to_le_bytes() {
            continue;
        }
        let sizes = &bytes[start + 4..count];
        let compressed = entry.compressed_size().to_le_bytes();
        let expanded = entry.size().to_le_bytes();
        for width in [8, 4] {
            if width == 4
                && [entry.compressed_size(), entry.size()]
                    .into_iter()
                    .any(|v| v > u32::MAX.into())
            {
                continue;
            }
            if sizes.get(..width) == Some(&compressed[..width])
                && sizes.get(width..2 * width) == Some(&expanded[..width])
            {
                return Ok(end + (start + 4 + 2 * width) as u64);
            }
        }
    }
    Err(invalid(
        "ZIP data descriptor disagrees with the central directory",
    ))
}

fn check_overlaps(ranges: &mut [Range<u64>]) -> Result<(), Error> {
    ranges.sort_unstable_by_key(|range| range.start);
    if ranges.windows(2).any(|pair| pair[0].end > pair[1].start) {
        return Err(invalid("ZIP cartridge entries overlap"));
    }
    Ok(())
}

fn charge(left: &mut u64, bytes: u64) -> Result<(), Error> {
    *left = left.checked_sub(bytes).ok_or(Error::Limit(
        "the archive exceeds the cumulative expansion limit",
    ))?;
    Ok(())
}

fn within_limit(len: u64) -> Result<(), Error> {
    if len > ARCHIVE_LIMIT {
        return Err(Error::Limit("the archive exceeds the supported size"));
    }
    Ok(())
}

fn allocate(len: usize) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(len)
        .map_err(|_| Error::Limit(NO_MEMORY))?;
    bytes.resize(len, 0);
    Ok(bytes)
}

/// The game that this BPS patch makes from `image`. Its identity, and so its
/// progress, is that of its own bytes. The patch file is only read, and its
/// SHA-256 comes with the game. Many patches change the boot code, so the game
/// is one for [`boot_image_to_play`](crate::CartridgeSession::boot_image_to_play),
/// like those of [`open_to_play`].
pub fn patched(
    image: &CartridgeImage,
    patch: &Path,
    cancel: &AtomicBool,
) -> Result<(CartridgeImage, [u8; 32]), Error> {
    let control = Control::new(cancel).with(BootCode::Any);
    let read = || -> Result<Vec<u8>, Error> {
        control.check()?;
        // Opening a pipe or a device could wait forever.
        if !fs::metadata(patch)?.is_file() {
            return Err(Error::Patch("expected a regular file".to_owned()));
        }
        let mut file = File::open(patch)?.take(PATCH_READ_LIMIT + 1);
        let mut bytes = Vec::new();
        while (&mut file).take(CHUNK as u64).read_to_end(&mut bytes)? != 0 {
            control.check()?;
        }
        if bytes.len() as u64 > PATCH_READ_LIMIT {
            return Err(Error::Patch("it is larger than any patch".to_owned()));
        }
        Ok(bytes)
    };
    let bytes = read().map_err(|error| match error {
        Error::Read(error) => Error::Patch(error.to_string()),
        other => other,
    })?;
    let digest = Sha256::digest(&bytes).into();
    let patch = Bps::parse(bytes).map_err(Error::Patch)?;
    control.check()?;
    let bytes = patch::apply_to_image(image, &patch).map_err(|refusal| match refusal {
        Refusal::OtherImage => Error::OtherPatch,
        Refusal::Damaged(reason) => Error::Patch(reason),
    })?;
    let image = canonical(bytes, control).map_err(|error| match error {
        Error::Image(_) | Error::Boot(_) => Error::Patch(format!("its result: {error}")),
        other => other,
    })?;
    Ok((image, digest))
}

fn canonical(bytes: Vec<u8>, control: Control<'_>) -> Result<CartridgeImage, Error> {
    control.check()?;
    let image = CartridgeImage::from_bytes(bytes).map_err(Error::Image)?;
    authenticate(image, control)
}

fn authenticate(image: CartridgeImage, control: Control<'_>) -> Result<CartridgeImage, Error> {
    if !control.boot_code.takes(&image) {
        return Err(Error::Boot(Ipl3BootError::ChecksumMismatch {
            actual: image.ipl2_checksum(CartridgeCic::Nus6102.seed()),
        }));
    }
    control.check()?;
    Ok(image)
}

fn hash_member(
    reader: &mut impl Read,
    prefix: &[u8],
    len: u64,
    expected_crc: u32,
    control: Control<'_>,
) -> Result<[u8; 32], Error> {
    let mut digest = Sha256::new();
    digest.update(prefix);
    let mut crc = crc32fast::Hasher::new();
    crc.update(prefix);
    let mut buffer = [0; CHUNK];
    let mut left = len - prefix.len() as u64;
    while left != 0 {
        control.check()?;
        let chunk = &mut buffer[..left.min(CHUNK as u64) as usize];
        reader.read_exact(chunk).map_err(decoded)?;
        digest.update(&*chunk);
        crc.update(chunk);
        left -= chunk.len() as u64;
    }
    check_member_end(reader, crc, expected_crc)?;
    Ok(digest.finalize().into())
}

fn check_member_end(
    reader: &mut impl Read,
    crc: crc32fast::Hasher,
    expected: u32,
) -> Result<(), Error> {
    if reader.read(&mut [0]).map_err(decoded)? != 0 {
        return Err(invalid("archive member exceeds its declared size"));
    }
    if crc.finalize() != expected {
        return Err(invalid("archived cartridge CRC does not match"));
    }
    Ok(())
}

/// What an error while reading archive data means. Only the system reports
/// a failure with its own code. Every other one is about the data.
fn decoded(err: io::Error) -> Error {
    if err.raw_os_error().is_some() || err.get_ref().is_some_and(|err| err.is::<Stop>()) {
        return err.into();
    }
    if err.kind() == io::ErrorKind::OutOfMemory {
        return Error::Limit(NO_MEMORY);
    }
    Error::Archive(err.to_string())
}

fn invalid(reason: &str) -> Error {
    Error::Archive(reason.into())
}

// Compare the final display strings, including collisions caused by elision
// or sanitization. Sort references only: selection still uses archive order.
fn distinguish_labels(members: &mut [Member]) {
    let mut sorted: Vec<_> = members.iter_mut().collect();
    sorted.sort_unstable_by(|a, b| a.label.cmp(&b.label));
    for group in sorted.chunk_by_mut(|a, b| a.label == b.label) {
        // Give names that imitate a generated suffix their own hint too.
        let label = &group[0].label;
        if group.len() > 1 || (label.ends_with(']') && label.contains(" [v")) {
            for member in group {
                // A short hint about the file as stored, never a progress key.
                let digest = crate::hex(&member.digest);
                member
                    .label
                    .push_str(&format!(" [v{} · {}]", member.version, &digest[..8]));
            }
        }
    }
}

fn member_label(name: &str) -> String {
    const HALF: usize = 120;
    let mut chars = name.chars().map(|ch| match ch {
        '\u{061c}'
        | '\u{200e}'
        | '\u{200f}'
        | '\u{2028}'..='\u{202e}'
        | '\u{2066}'..='\u{2069}' => '�',
        ch if ch.is_control() => '�',
        ch => ch,
    });
    let mut label: String = chars.by_ref().take(HALF).collect();
    if chars.clone().nth(HALF).is_some() {
        label.push('…');
        let tail: Vec<_> = chars.rev().take(HALF).collect();
        label.extend(tail.into_iter().rev());
    } else {
        label.extend(chars);
    }
    label
}

#[cfg(test)]
mod tests;
