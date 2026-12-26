// SPDX-License-Identifier: GPL-3.0-or-later

//! Read games from 7z archives, following `7zFormat.txt` from the public
//! domain LZMA SDK.
//!
//! A 7z archive ends in a header, itself usually compressed, that describes
//! blocks of data. Each block decodes to one member after another, so a
//! later member needs all that is before it. This reader knows only what
//! loading a game needs. It takes no size or count from the header before
//! checking it, has one decoder at a time and accepts a game only when its
//! checksum matches and its block ends exactly where the header says.

use super::*;
use lzma_rust2::{Lzma2Reader, LzmaReader};
use std::io::Take;

const SIGNATURE_HEADER: u64 = 32;
/// For the header as stored, and again as decoded. 4,096 long names fit.
const HEADER_LIMIT: u64 = 2 * 1024 * 1024;
/// 7-Zip offers dictionaries up to this size for its strongest level.
const DICTIONARY_LIMIT: u64 = 256 * 1024 * 1024;
/// 7-Zip refuses more coders, and more streams for a coder.
const CODER_LIMIT: usize = 32;

/// Property ids.
mod id {
    pub const END: u8 = 0x00;
    pub const HEADER: u8 = 0x01;
    pub const ARCHIVE_PROPERTIES: u8 = 0x02;
    pub const ADDITIONAL_STREAMS: u8 = 0x03;
    pub const MAIN_STREAMS: u8 = 0x04;
    pub const FILES: u8 = 0x05;
    pub const PACK_INFO: u8 = 0x06;
    pub const UNPACK_INFO: u8 = 0x07;
    pub const SUBSTREAMS: u8 = 0x08;
    pub const SIZE: u8 = 0x09;
    pub const CRC: u8 = 0x0a;
    pub const FOLDER: u8 = 0x0b;
    pub const UNPACK_SIZE: u8 = 0x0c;
    pub const UNPACK_COUNT: u8 = 0x0d;
    pub const EMPTY_STREAM: u8 = 0x0e;
    pub const NAMES: u8 = 0x11;
    pub const ENCODED_HEADER: u8 = 0x17;
}

/// Data that decodes as a whole. The format calls it a folder.
struct Block {
    method: Method,
    packed: Range<u64>,
    size: u64,
    crc: Option<u32>,
    members: Vec<Stored>,
}

/// A member with data, in the order of the archive.
struct Stored {
    name: String,
    size: u64,
    crc: Option<u32>,
}

#[derive(Clone, Copy)]
enum Method {
    Copy,
    Lzma { properties: u8, dictionary: u32 },
    Lzma2 { dictionary: u32 },
    Unsupported(&'static str),
}

pub(super) fn open(mut file: File, len: u64, control: Control<'_>) -> Result<Content, Error> {
    let mut source = source(&mut file, len, control);
    let mut expansion_left = EXPANSION_LIMIT;
    let mut members = Vec::new();
    let mut unsupported = None;
    let mut ordinal = 0;
    // Decoding is slow, so the first game is kept in case it is the only one.
    let mut only = Some(Vec::new());
    for block in read_header(&mut source)? {
        let first = ordinal;
        ordinal += block.members.len();
        let Some(last) = block.members.iter().rposition(may_be_game) else {
            continue;
        };
        if let Method::Unsupported(reason) = block.method {
            // Never open another game as if this one were not there. Only its
            // name can tell, because its content can't be read.
            if block.members.iter().any(is_named_as_game) {
                return Err(Error::Unsupported(reason));
            }
            unsupported = Some(reason);
            continue;
        }
        let mut data = Decoder::new(&block, &mut source)?;
        let games = members.len();
        let mut unread = 0;
        for (index, stored) in block.members[..=last].iter().enumerate() {
            skip(&mut data, unread, &mut expansion_left, control)?;
            let mut member = data.by_ref().take(stored.size);
            if may_be_game(stored)
                && let Some((version, digest)) =
                    inspect(&mut member, stored, &mut only, &mut expansion_left, control)?
            {
                members.push(Member {
                    ordinal: first + index,
                    label: member_label(&stored.name),
                    version,
                    digest,
                });
                if members.len() > 1 {
                    only = None;
                }
            }
            unread = member.limit();
        }
        // Without a game, the rest of the block does not matter.
        if members.len() == games {
            continue;
        }
        let after = block.members[last + 1..].iter().map(|stored| stored.size);
        let rest = unread + after.sum::<u64>();
        skip(&mut data, rest, &mut expansion_left, control)?;
        data.finish()?;
    }
    if members.is_empty() {
        return Err(unsupported.map_or(Error::NoGame, Error::Unsupported));
    }
    if let Some(bytes) = only {
        return canonical(bytes, control).map(Content::Ready);
    }
    distinguish_labels(&mut members);
    control.check()?;
    Ok(Content::Choose(ArchiveChoices {
        source: file,
        len,
        format: Format::SevenZip,
        members,
        boot_code: control.boot_code,
    }))
}

pub(super) fn load(
    file: &mut File,
    len: u64,
    member: &Member,
    control: Control<'_>,
) -> Result<CartridgeImage, Error> {
    let mut source = source(file, len, control);
    let mut index = member.ordinal;
    for block in read_header(&mut source)? {
        let Some(stored) = block.members.get(index) else {
            index -= block.members.len();
            continue;
        };
        if stored.size > ROM_LIMIT {
            return Err(Error::Changed);
        }
        let before = block.members[..index].iter().map(|stored| stored.size);
        let mut data = Decoder::new(&block, &mut source)?;
        skip(&mut data, before.sum(), &mut { EXPANSION_LIMIT }, control)?;
        let crc = stored.crc.ok_or(Error::Changed)?;
        // The whole block was checked when the games were listed, and the
        // digest from then still has to match.
        let mut reader = data.by_ref().take(stored.size);
        return read_member(&mut reader, stored.size as usize, crc, member, control);
    }
    Err(Error::Changed)
}

fn source<'a>(file: &'a mut File, len: u64, control: Control<'a>) -> Source<'a> {
    Source {
        file,
        len,
        position: 0,
        input_left: ARCHIVE_LIMIT + HEADER_LIMIT,
        control,
        footer: Vec::new(),
    }
}

fn may_be_game(stored: &Stored) -> bool {
    stored.size >= CARTRIDGE_ROM_MIN_BYTES as u64
}

fn is_named_as_game(stored: &Stored) -> bool {
    let extension = Path::new(&stored.name).extension();
    may_be_game(stored)
        && ["z64", "n64", "v64"]
            .iter()
            .any(|known| extension.is_some_and(|ext| ext.eq_ignore_ascii_case(known)))
}

/// Passes on what it reads, and also appends it to the copy.
struct Tee<'a, R> {
    input: &'a mut R,
    copy: &'a mut Vec<u8>,
}

impl<R: Read> Read for Tee<'_, R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let count = self.input.read(bytes)?;
        self.copy.extend_from_slice(&bytes[..count]);
        Ok(count)
    }
}

/// The version and stored digest of a member that is a supported cartridge.
/// The name decides nothing, as with raw files and ZIP members. An empty
/// `copy` receives its bytes.
fn inspect(
    member: &mut Take<impl Read>,
    stored: &Stored,
    copy: &mut Option<Vec<u8>>,
    expansion_left: &mut u64,
    control: Control<'_>,
) -> Result<Option<(u8, [u8; 32])>, Error> {
    charge(expansion_left, 4)?;
    let mut prefix = [0; CARTRIDGE_ROM_MIN_BYTES];
    let signature = prefix.first_chunk_mut::<4>().unwrap();
    member.read_exact(signature).map_err(decoded)?;
    let layout_len = stored.size.min(ROM_LIMIT) as usize;
    if CartridgeImage::check_layout(*signature, layout_len).is_err() {
        return Ok(None);
    }
    if stored.size > ROM_LIMIT {
        return Err(Error::Limit(OVER_APERTURE));
    }
    charge(expansion_left, prefix.len() as u64 - 4)?;
    member.read_exact(&mut prefix[4..]).map_err(decoded)?;
    let boot_area = CartridgeImage::from_bytes(prefix.to_vec()).map_err(Error::Image)?;
    if !control.boot_code.takes(&boot_area) {
        return Ok(None);
    }
    let crc = stored
        .crc
        .ok_or_else(|| invalid("a 7z cartridge has no checksum"))?;
    charge(expansion_left, member.limit())?;
    let digest = match copy {
        Some(copy) if copy.is_empty() => {
            copy.try_reserve_exact(stored.size as usize)
                .map_err(|_| Error::Limit(NO_MEMORY))?;
            copy.extend_from_slice(&prefix);
            let mut member = Tee {
                input: member,
                copy,
            };
            hash_member(&mut member, &prefix, stored.size, crc, control)?
        }
        _ => hash_member(member, &prefix, stored.size, crc, control)?,
    };
    Ok(Some((boot_area.header().version, digest)))
}

/// Decode data that is only in the way of what comes after it.
fn skip(
    data: &mut Decoder<'_, '_>,
    mut left: u64,
    expansion_left: &mut u64,
    control: Control<'_>,
) -> Result<(), Error> {
    charge(expansion_left, left)?;
    let mut buffer = [0; CHUNK];
    while left != 0 {
        control.check()?;
        let chunk = &mut buffer[..left.min(CHUNK as u64) as usize];
        data.read_exact(chunk).map_err(decoded)?;
        left -= chunk.len() as u64;
    }
    Ok(())
}

type Packed<'a, 'b> = Take<&'a mut Source<'b>>;

struct Decoder<'a, 'b> {
    stream: Stream<'a, 'b>,
    control: Control<'b>,
}

enum Stream<'a, 'b> {
    Copy(Packed<'a, 'b>),
    Lzma(Box<LzmaReader<Packed<'a, 'b>>>),
    Lzma2(Box<Lzma2Reader<Packed<'a, 'b>>>),
}

impl<'a, 'b> Decoder<'a, 'b> {
    fn new(block: &Block, source: &'a mut Source<'b>) -> Result<Self, Error> {
        let control = source.control;
        source.seek(SeekFrom::Start(block.packed.start))?;
        let packed = block.packed.end - block.packed.start;
        let input = source.take(packed);
        // No distance reaches back past the start of the block.
        let window = |dictionary: u32| {
            let window = u64::from(dictionary).min(block.size).max(4096);
            if window > DICTIONARY_LIMIT {
                return Err(Error::Limit("the 7z dictionary exceeds the supported size"));
            }
            Ok(window as u32)
        };
        let stream = match block.method {
            Method::Copy if packed != block.size => {
                return Err(invalid("stored 7z block sizes disagree"));
            }
            Method::Copy => Stream::Copy(input),
            Method::Lzma {
                properties,
                dictionary,
            } => {
                let dictionary = window(dictionary)?;
                let mut decoder =
                    LzmaReader::new_with_props(input, block.size, properties, dictionary, None)
                        .map_err(|err| decoded(stopped(err, control)))?;
                decoder.set_relaxed_end_condition(false);
                Stream::Lzma(Box::new(decoder))
            }
            Method::Lzma2 { dictionary } => {
                Stream::Lzma2(Box::new(Lzma2Reader::new(input, window(dictionary)?, None)))
            }
            Method::Unsupported(reason) => return Err(Error::Unsupported(reason)),
        };
        Ok(Self { stream, control })
    }

    /// Check that the stream ends here, and that it used all of its input.
    fn finish(mut self) -> Result<(), Error> {
        let extra = match self.stream {
            // The first has no end of its own. The second has checked its end
            // with the last byte.
            Stream::Copy(_) | Stream::Lzma(_) => 0,
            Stream::Lzma2(_) => self.read(&mut [0]).map_err(decoded)?,
        };
        let unused = match self.stream {
            Stream::Copy(input) => input.limit(),
            Stream::Lzma(decoder) => {
                let (input, buffered) = decoder.into_parts();
                input.limit() + buffered.len() as u64
            }
            Stream::Lzma2(decoder) => decoder.into_inner().limit(),
        };
        if extra != 0 || unused != 0 {
            return Err(invalid("a 7z block does not end where its header says"));
        }
        Ok(())
    }
}

impl Read for Decoder<'_, '_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        match &mut self.stream {
            Stream::Copy(input) => input.read(bytes),
            Stream::Lzma(decoder) => decoder.read(bytes),
            Stream::Lzma2(decoder) => decoder.read(bytes),
        }
        .map_err(|err| stopped(err, self.control))
    }
}

/// The LZMA decoder repeats an error of its input without what caused it, so
/// ask again whether the player stopped or the time ran out.
fn stopped(err: io::Error, control: Control<'_>) -> io::Error {
    control.check().err().unwrap_or(err)
}

/// The blocks with their members, in the order of the archive.
fn read_header(source: &mut Source<'_>) -> Result<Vec<Block>, Error> {
    source.rewind()?;
    let mut start = [0; SIGNATURE_HEADER as usize];
    source.read_exact(&mut start).map_err(decoded)?;
    let (_, start) = start.split_at(6);
    let (version, start) = start.split_at(2);
    let (crc, position) = start.split_at(4);
    if version[0] != 0 {
        return Err(Error::Unsupported("this 7z version is unsupported"));
    }
    if crc32fast::hash(position).to_le_bytes() != crc {
        return Err(invalid("the 7z start header is damaged"));
    }
    let word = |at: usize| u64::from_le_bytes(*position[at..].first_chunk().unwrap());
    let (offset, size) = (word(0), word(8));
    let crc = u32::from_le_bytes(*position[16..].first_chunk().unwrap());
    if size == 0 {
        return Ok(Vec::new());
    }
    let data_end = SIGNATURE_HEADER
        .checked_add(offset)
        .filter(|start| start.checked_add(size) == Some(source.len))
        .ok_or_else(|| invalid("the 7z file does not end at its header"))?;
    if size > HEADER_LIMIT {
        return Err(Error::Limit(HEADER_SIZE));
    }
    source.seek(SeekFrom::Start(data_end))?;
    let mut bytes = allocate(size as usize)?;
    source.read_exact(&mut bytes).map_err(decoded)?;
    check_header(&bytes, Some(crc))?;
    if let Some(encoded) = bytes.strip_prefix(&[id::ENCODED_HEADER]) {
        bytes = decode_header(Header(encoded), data_end, source)?;
    }
    let mut header = Header(&bytes);
    header.expect(id::HEADER)?;
    let blocks = header.archive(data_end)?;
    header.finish()?;
    Ok(blocks)
}

const HEADER_SIZE: &str = "the 7z header exceeds the supported size";

fn check_header(bytes: &[u8], crc: Option<u32>) -> Result<(), Error> {
    if crc != Some(crc32fast::hash(bytes)) {
        return Err(invalid("the 7z header checksum does not match"));
    }
    Ok(())
}

fn decode_header(
    mut encoded: Header<'_>,
    data_end: u64,
    source: &mut Source<'_>,
) -> Result<Vec<u8>, Error> {
    let blocks = encoded.streams(data_end)?;
    encoded.finish()?;
    let [block] = &blocks[..] else {
        return Err(invalid("a 7z header must be one block"));
    };
    let [stored] = &block.members[..] else {
        return Err(invalid("a 7z header must be one stream"));
    };
    if block.size > HEADER_LIMIT || block.packed.end - block.packed.start > HEADER_LIMIT {
        return Err(Error::Limit(HEADER_SIZE));
    }
    let mut data = Decoder::new(block, source)?;
    let mut bytes = allocate(block.size as usize)?;
    data.read_exact(&mut bytes).map_err(decoded)?;
    data.finish()?;
    check_header(&bytes, stored.crc)?;
    Ok(bytes)
}

/// The unread part of a header.
struct Header<'a>(&'a [u8]);

fn truncated() -> Error {
    invalid("the 7z header is incomplete")
}

impl<'a> Header<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], Error> {
        let (taken, rest) = self.0.split_at_checked(count).ok_or_else(truncated)?;
        self.0 = rest;
        Ok(taken)
    }

    fn byte(&mut self) -> Result<u8, Error> {
        Ok(self.take(1)?[0])
    }

    fn expect(&mut self, id: u8) -> Result<(), Error> {
        if self.byte()? != id {
            return Err(invalid("the 7z header has an unexpected property"));
        }
        Ok(())
    }

    /// Whether the next property is this one, which is then read.
    fn next_is(&mut self, id: u8) -> bool {
        let rest = self.0.strip_prefix(&[id]);
        self.0 = rest.unwrap_or(self.0);
        rest.is_some()
    }

    fn finish(self) -> Result<(), Error> {
        if !self.0.is_empty() {
            return Err(invalid("the 7z header has trailing data"));
        }
        Ok(())
    }

    /// The leading one bits of the first byte count the bytes that follow.
    /// Its other bits are the high end of the value.
    fn number(&mut self) -> Result<u64, Error> {
        let first = self.byte()?;
        let extra = first.leading_ones() as usize;
        let mut low = [0; 8];
        low[..extra].copy_from_slice(self.take(extra)?);
        let high = u64::from(first) & (0x7f >> extra);
        // With seven or eight more bytes there are no high bits.
        Ok(u64::from_le_bytes(low) | high.checked_shl(8 * extra as u32).unwrap_or(0))
    }

    fn count(&mut self, limit: usize) -> Result<usize, Error> {
        let count = self.number()?;
        if count > limit as u64 {
            return Err(Error::Limit("the 7z archive has too many entries"));
        }
        Ok(count as usize)
    }

    /// One bit for each item, from the high bit of each byte.
    fn bits(&mut self, count: usize) -> Result<impl Iterator<Item = bool> + use<'a>, Error> {
        let bytes = self.take(count.div_ceil(8))?;
        Ok((0..count).map(|bit| bytes[bit / 8] & (0x80 >> (bit % 8)) != 0))
    }

    fn checksums(&mut self, count: usize) -> Result<Vec<Option<u32>>, Error> {
        let defined: Vec<bool> = if self.byte()? == 0 {
            self.bits(count)?.collect()
        } else {
            vec![true; count]
        };
        let read = |defined: bool| {
            let crc = defined.then(|| self.take(4)).transpose()?;
            Ok(crc.map(|crc| u32::from_le_bytes(crc.try_into().unwrap())))
        };
        defined.into_iter().map(read).collect()
    }

    fn archive(&mut self, data_end: u64) -> Result<Vec<Block>, Error> {
        if self.next_is(id::ARCHIVE_PROPERTIES) {
            while self.byte()? != id::END {
                self.sized()?;
            }
        }
        if self.next_is(id::ADDITIONAL_STREAMS) {
            return Err(Error::Unsupported("this 7z header is unsupported"));
        }
        let mut blocks = if self.next_is(id::MAIN_STREAMS) {
            self.streams(data_end)?
        } else {
            Vec::new()
        };
        if self.next_is(id::FILES) {
            self.name(&mut blocks)?;
        } else if !blocks.is_empty() {
            return Err(invalid("the 7z header lists data without files"));
        }
        self.expect(id::END)?;
        Ok(blocks)
    }

    /// The bytes of a property that starts with its size.
    fn sized(&mut self) -> Result<&'a [u8], Error> {
        let size = self.number()?;
        self.take(usize::try_from(size).map_err(|_| truncated())?)
    }

    fn streams(&mut self, data_end: u64) -> Result<Vec<Block>, Error> {
        let packed = if self.next_is(id::PACK_INFO) {
            self.packed(data_end)?
        } else {
            Vec::new()
        };
        let mut blocks = if self.next_is(id::UNPACK_INFO) {
            self.blocks(&packed)?
        } else if packed.is_empty() {
            Vec::new()
        } else {
            return Err(invalid("the 7z header lists data without blocks"));
        };
        if self.next_is(id::SUBSTREAMS) {
            self.members(&mut blocks)?;
        }
        self.expect(id::END)?;
        Ok(blocks)
    }

    /// Where each packed stream is. They follow one another before the header.
    fn packed(&mut self, data_end: u64) -> Result<Vec<Range<u64>>, Error> {
        let past_end = || invalid("7z data extends into the header");
        let mut start = self
            .number()?
            .checked_add(SIGNATURE_HEADER)
            .ok_or_else(past_end)?;
        let count = self.count(4 * ENTRY_LIMIT)?;
        self.expect(id::SIZE)?;
        let mut ranges = Vec::new();
        for _ in 0..count {
            let end = start
                .checked_add(self.number()?)
                .filter(|end| *end <= data_end)
                .ok_or_else(past_end)?;
            ranges.push(start..end);
            start = end;
        }
        if self.next_is(id::CRC) {
            self.checksums(count)?;
        }
        self.expect(id::END)?;
        Ok(ranges)
    }

    fn blocks(&mut self, packed: &[Range<u64>]) -> Result<Vec<Block>, Error> {
        self.expect(id::FOLDER)?;
        let count = self.count(ENTRY_LIMIT)?;
        self.internal()?;
        let mut packed = packed.iter();
        let mut blocks = Vec::new();
        let mut outputs = Vec::new();
        for _ in 0..count {
            let coders = self.coders()?;
            let first = packed.next().cloned();
            if coders.packed > 1 {
                packed.nth(coders.packed - 2);
            }
            blocks.push(Block {
                method: coders.method,
                packed: first.ok_or_else(|| invalid("a 7z block has no data"))?,
                size: 0,
                crc: None,
                members: Vec::new(),
            });
            outputs.push((coders.outputs, coders.main));
        }
        if packed.next().is_some() {
            return Err(invalid("7z data belongs to no block"));
        }
        self.expect(id::UNPACK_SIZE)?;
        for (block, (outputs, main)) in blocks.iter_mut().zip(outputs) {
            for output in 0..outputs {
                let size = self.number()?;
                if output == main {
                    block.size = size;
                }
            }
        }
        if self.next_is(id::CRC) {
            for (block, crc) in blocks.iter_mut().zip(self.checksums(count)?) {
                block.crc = crc;
            }
        }
        self.expect(id::END)?;
        for block in &mut blocks {
            block.members.push(Stored {
                name: String::new(),
                size: block.size,
                crc: block.crc,
            });
        }
        Ok(blocks)
    }

    /// The format can keep a list outside the header. Nothing writes that.
    fn internal(&mut self) -> Result<(), Error> {
        if self.byte()? != 0 {
            return Err(Error::Unsupported("this 7z header is unsupported"));
        }
        Ok(())
    }

    fn coders(&mut self) -> Result<Coders, Error> {
        let count = self.count(CODER_LIMIT)?;
        let (mut inputs, mut outputs) = (0, 0);
        let mut method = Method::Unsupported("this 7z archive needs an unsupported filter");
        for _ in 0..count {
            let flags = self.byte()?;
            let id = self.take(usize::from(flags & 0xf))?;
            let (coder_inputs, coder_outputs) = if flags & 0x10 != 0 {
                (self.count(CODER_LIMIT)?, self.count(CODER_LIMIT)?)
            } else {
                (1, 1)
            };
            inputs += coder_inputs;
            outputs += coder_outputs;
            let properties = if flags & 0x20 != 0 {
                self.sized()?
            } else {
                &[]
            };
            if flags & 0xc0 != 0 {
                return Err(Error::Unsupported("this 7z header is unsupported"));
            }
            if id == [0x06, 0xf1, 0x07, 0x01] {
                method = Method::Unsupported("7z archives with a password are unsupported");
            } else if count == 1 && (coder_inputs, coder_outputs) == (1, 1) {
                method = Method::new(id, properties)?;
            }
        }
        // Each connection joins an output of one coder to an input of another.
        let connections = outputs
            .checked_sub(1)
            .filter(|connections| *connections < inputs)
            .ok_or_else(|| invalid("a 7z block has no result"))?;
        let mut unbound: Vec<usize> = (0..outputs).collect();
        for _ in 0..connections {
            self.count(inputs - 1)?;
            let output = self.count(outputs - 1)?;
            unbound.retain(|other| *other != output);
        }
        let [main] = unbound[..] else {
            return Err(invalid("a 7z block has more than one result"));
        };
        let packed = inputs - connections;
        if packed > 1 {
            for _ in 0..packed {
                self.count(inputs - 1)?;
            }
        }
        Ok(Coders {
            method,
            outputs,
            main,
            packed,
        })
    }

    /// Divide the blocks into members.
    fn members(&mut self, blocks: &mut [Block]) -> Result<(), Error> {
        let mut counts = vec![1; blocks.len()];
        if self.next_is(id::UNPACK_COUNT) {
            let mut left = ENTRY_LIMIT;
            for count in &mut counts {
                *count = self.count(left)?;
                left -= *count;
            }
        }
        // A block of one member is as long as it, so its size is left out.
        let sizes = self.next_is(id::SIZE);
        for (block, &count) in blocks.iter_mut().zip(&counts) {
            block.members.clear();
            let mut left = block.size;
            for index in 0..count {
                let size = if index + 1 == count {
                    left
                } else if sizes {
                    self.number()?
                } else {
                    return Err(truncated());
                };
                left = left
                    .checked_sub(size)
                    .ok_or_else(|| invalid("7z members are larger than their block"))?;
                block.members.push(Stored {
                    name: String::new(),
                    size,
                    crc: block.crc.filter(|_| count == 1),
                });
            }
        }
        if self.next_is(id::CRC) {
            let mut unknown: Vec<_> = blocks
                .iter_mut()
                .flat_map(|block| &mut block.members)
                .filter(|member| member.crc.is_none())
                .collect();
            let found = self.checksums(unknown.len())?;
            for (member, crc) in unknown.iter_mut().zip(found) {
                member.crc = crc;
            }
        }
        self.expect(id::END)
    }

    /// Name the members. Folders and empty files have no data.
    fn name(&mut self, blocks: &mut [Block]) -> Result<(), Error> {
        let count = self.count(ENTRY_LIMIT)?;
        let mut names = vec![String::new(); count];
        let mut empty = vec![false; count];
        loop {
            let property = self.byte()?;
            if property == id::END {
                break;
            }
            let mut value = Header(self.sized()?);
            match property {
                id::NAMES => {
                    value.internal()?;
                    for name in &mut names {
                        *name = value.text()?;
                    }
                    value.finish()?;
                }
                id::EMPTY_STREAM => empty = value.bits(count)?.collect(),
                // Times, attributes and padding.
                _ => {}
            }
        }
        let mut members = blocks.iter_mut().flat_map(|block| &mut block.members);
        for (name, _) in names.into_iter().zip(empty).filter(|(_, empty)| !empty) {
            let member = members
                .next()
                .ok_or_else(|| invalid("a file in the 7z archive has no data"))?;
            member.name = name;
        }
        if members.next().is_some() {
            return Err(invalid("data in the 7z archive belongs to no file"));
        }
        Ok(())
    }

    /// UTF-16 up to a zero.
    fn text(&mut self) -> Result<String, Error> {
        let mut units = Vec::new();
        loop {
            match u16::from_le_bytes(self.take(2)?.try_into().unwrap()) {
                0 => return Ok(String::from_utf16_lossy(&units)),
                unit => units.push(unit),
            }
        }
    }
}

struct Coders {
    method: Method,
    outputs: usize,
    /// The output that is the data of the block.
    main: usize,
    packed: usize,
}

impl Method {
    fn new(id: &[u8], properties: &[u8]) -> Result<Self, Error> {
        let invalid = || invalid("a 7z block has invalid decoder settings");
        Ok(match id {
            [0x00] => Self::Copy,
            [0x03, 0x01, 0x01] => {
                let (&[properties], dictionary) =
                    properties.split_first_chunk().ok_or_else(invalid)?;
                let dictionary = dictionary.try_into().map_err(|_| invalid())?;
                Self::Lzma {
                    properties,
                    dictionary: u32::from_le_bytes(dictionary),
                }
            }
            [0x21] => {
                let &[size] = properties else {
                    return Err(invalid());
                };
                Self::Lzma2 {
                    dictionary: match size {
                        0..40 => (2 | u32::from(size & 1)) << (size / 2 + 11),
                        40 => u32::MAX,
                        _ => return Err(invalid()),
                    },
                }
            }
            _ => Self::Unsupported("this 7z archive uses a method other than LZMA, LZMA2 or Copy"),
        })
    }
}

#[cfg(test)]
mod tests;
