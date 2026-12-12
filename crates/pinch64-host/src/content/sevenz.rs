// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use sevenz_turbo::{Archive, ArchiveEntry, ArchiveLimits, ArchiveReader, EncoderMethod, Password};

const MIB: u64 = 1024 * 1024;
const SIGNATURE_HEADER: usize = 32;
const MEMBER_LIMIT: u64 = 64 * MIB;
const SOLID_PREFIX_LIMIT: u64 = 64 * MIB;
const UNPACKED_LIMIT: u64 = 128 * MIB;
const PACKED_LIMIT: u64 = 136 * MIB;
const SELECT_INPUT_LIMIT: u64 = 138 * MIB;

// 0.31.3 checks encoded metadata CRCs when declared, but has no public
// option to require one. Keep this candidate opt-in during qualification.
fn limits() -> ArchiveLimits {
    // The library's decoder model is separate from the two header buffers,
    // count-bounded metadata and the host's selected image allocation.
    let mut limits = ArchiveLimits::new(40 * MIB, 128 * 1024);
    limits.max_header_unpacked_bytes = 512 * 1024;
    limits.max_header_depth = 2;
    limits.max_entries = 256;
    limits.max_name_bytes = 1024;
    limits.max_total_name_bytes = 128 * 1024;
    limits.max_coders_per_block = 1;
    limits.max_streams_per_coder = 1;
    limits.max_total_coders = 256;
    limits.with_max_unpack_bytes(UNPACKED_LIMIT)
}

struct Input<'a> {
    source: Source<'a>,
    prefix: [u8; SIGNATURE_HEADER],
}

impl Read for Input<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.source.control.check()?;
        let limit = bytes.len().min(CHUNK);
        let bytes = &mut bytes[..limit];
        if self.source.position >= SIGNATURE_HEADER as u64 || bytes.is_empty() {
            let count = self.source.read(bytes)?;
            self.source.control.check()?;
            return Ok(count);
        }
        if self.source.input_left == 0 {
            return Err(io::Error::other(Stop::Input));
        }
        let start = self.source.position as usize;
        let count = bytes.len().min(SIGNATURE_HEADER - start);
        let count = (count as u64).min(self.source.input_left) as usize;
        self.source.seek(SeekFrom::Start((start + count) as u64))?;
        bytes[..count].copy_from_slice(&self.prefix[start..start + count]);
        self.source.input_left -= count as u64;
        Ok(count)
    }
}

impl Seek for Input<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.source.control.check()?;
        let offset = self.source.seek_offset(position)?;
        if offset > self.source.len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "7-Zip offset is outside the archive",
            ));
        }
        self.source.seek(SeekFrom::Start(offset))
    }
}

fn reader<'a>(
    file: &'a mut File,
    len: u64,
    control: Control<'a>,
    input_left: u64,
) -> Result<ArchiveReader<Input<'a>>, Error> {
    if len < SIGNATURE_HEADER as u64 {
        return Err(invalid("incomplete 7-Zip signature header"));
    }
    let mut source = Source {
        file,
        len,
        position: 0,
        input_left,
        control,
        footer: Vec::new(),
    };
    source.rewind()?;
    let mut prefix = [0; SIGNATURE_HEADER];
    source.read_exact(&mut prefix)?;
    // The library otherwise recovers this form by scanning with end-header
    // CRC verification disabled. Parse and decode against the same fixed bytes.
    if prefix[8..].iter().all(|&byte| byte == 0) {
        return Err(Error::Unsupported(
            "7-Zip archives with an unavailable start header are unsupported",
        ));
    }
    let mut archive =
        ArchiveReader::with_limits(Input { source, prefix }, Password::empty(), limits())
            .map_err(decode_error)?;
    archive.set_threads(1);
    archive.set_verify_checksums(true);
    control.check()?;
    Ok(archive)
}

struct BlockPlan {
    files: Range<usize>,
    unpacked: u64,
}

fn plan(archive: &Archive, control: Control<'_>) -> Result<Vec<BlockPlan>, Error> {
    if archive.pack_sizes().len() != archive.blocks.len() {
        return Err(Error::Unsupported(
            "7-Zip requires one packed stream per data block",
        ));
    }
    if archive
        .files
        .iter()
        .any(|file| file.is_anti_item || file.is_symlink())
    {
        return Err(Error::Unsupported(
            "7-Zip links and archive update entries are unsupported",
        ));
    }
    let mut plans = Vec::with_capacity(archive.blocks.len());
    for index in 0..archive.blocks.len() {
        control.check()?;
        let coders = archive.block_coders(index);
        if !matches!(coders, [coder] if coder.encoder_method_id() == EncoderMethod::ID_LZMA2) {
            return Err(Error::Unsupported(
                "7-Zip data blocks require a single LZMA2 coder",
            ));
        }
        if !matches!(archive.block_pack_streams(index).as_slice(), [packed] if packed.size != 0) {
            return Err(invalid("7-Zip data block has no single packed stream"));
        }
        let start = *archive
            .stream_map
            .block_first_file_index
            .get(index)
            .ok_or_else(|| invalid("7-Zip data block has no first member"))?;
        let substreams = archive.block_sub_streams(index);
        let end = start
            .checked_add(substreams.len())
            .ok_or_else(|| invalid("7-Zip data block has too many member streams"))?;
        let files = archive
            .files
            .get(start..end)
            .filter(|files| !files.is_empty())
            .ok_or_else(|| invalid("7-Zip data block has no matching members"))?;
        let mut unpacked = 0u64;
        for (offset, (file, stream)) in files.iter().zip(substreams).enumerate() {
            if archive.stream_map.file_block_index.get(start + offset) != Some(&Some(index))
                || !file.has_stream
                || file.is_directory()
                || file.size == 0
                || file.size != stream.size
            {
                return Err(invalid("7-Zip member does not match its data stream"));
            }
            if !archive.blocks[index].has_crc && (!file.has_crc || stream.crc.is_none()) {
                return Err(Error::Unsupported(
                    "7-Zip data blocks require complete CRC coverage",
                ));
            }
            if file.size > MEMBER_LIMIT || unpacked > SOLID_PREFIX_LIMIT {
                return Err(Error::Limit(
                    "7-Zip member or solid prefix exceeds the supported size",
                ));
            }
            unpacked = unpacked
                .checked_add(file.size)
                .ok_or_else(|| invalid("7-Zip data block decoded size overflow"))?;
        }
        if unpacked > UNPACKED_LIMIT || unpacked != archive.blocks[index].get_unpack_size() {
            return Err(invalid(
                "7-Zip data block decoded size does not match its members",
            ));
        }
        plans.push(BlockPlan {
            files: start..end,
            unpacked,
        });
    }
    for (ordinal, file) in archive.files.iter().enumerate() {
        let block = *archive
            .stream_map
            .file_block_index
            .get(ordinal)
            .ok_or_else(|| invalid("7-Zip has no data mapping for a member"))?;
        let mapped = block.is_some_and(|index| {
            plans
                .get(index)
                .is_some_and(|plan| plan.files.contains(&ordinal))
        });
        if file.has_stream != mapped || (!file.has_stream && block.is_some()) {
            return Err(Error::Unsupported(
                "7-Zip archives with an irregular solid member layout are unsupported",
            ));
        }
    }
    Ok(plans)
}

struct Budget {
    input_left: u64,
    // Metadata buffers and the library's end-of-stream probes have separate
    // bounds. This balance accounts for the payload delivered to the host.
    decoded_left: u64,
}

impl Budget {
    fn select() -> Self {
        Self {
            input_left: SELECT_INPUT_LIMIT,
            decoded_left: UNPACKED_LIMIT,
        }
    }
}

fn read_decoded(
    reader: &mut dyn Read,
    bytes: &mut [u8],
    left: &mut u64,
    control: Control<'_>,
) -> Result<(), sevenz_turbo::Error> {
    control.check()?;
    *left = left
        .checked_sub(bytes.len() as u64)
        .ok_or_else(|| io::Error::other(Stop::Expansion))?;
    reader.read_exact(bytes)?;
    control.check()?;
    Ok(())
}

fn walk_block(
    reader: &mut ArchiveReader<Input<'_>>,
    index: usize,
    plan: &BlockPlan,
    decoded_left: &mut u64,
    control: Control<'_>,
    mut visit: impl FnMut(
        usize,
        &ArchiveEntry,
        &mut dyn Read,
        &mut u64,
    ) -> Result<(), sevenz_turbo::Error>,
) -> Result<(), Error> {
    control.check()?;
    if plan.unpacked > *decoded_left {
        return Err((&Stop::Expansion).into());
    }
    let block = reader.block_decoder(index).map_err(decode_error)?;
    if block.entries().len() != plan.files.len() {
        return Err(invalid("7-Zip data block does not match its member table"));
    }
    let mut files = plan.files.clone();
    let finished = block
        .for_each_entries(&mut |entry, bytes| {
            let ordinal = files.next().ok_or(sevenz_turbo::Error::Corrupted(
                "unexpected 7-Zip block member".into(),
            ))?;
            visit(ordinal, entry, bytes, decoded_left)?;
            Ok(true)
        })
        .map_err(decode_error)?;
    if !finished || !files.is_empty() {
        return Err(invalid("7-Zip data block did not complete"));
    }
    control.check()?;
    Ok(())
}

fn drain(
    reader: &mut dyn Read,
    mut remaining: u64,
    left: &mut u64,
    control: Control<'_>,
    mut consume: impl FnMut(&[u8]),
) -> Result<(), sevenz_turbo::Error> {
    let mut buffer = [0; CHUNK];
    while remaining != 0 {
        let bytes = &mut buffer[..remaining.min(CHUNK as u64) as usize];
        read_decoded(reader, bytes, left, control)?;
        consume(bytes);
        remaining -= bytes.len() as u64;
    }
    Ok(())
}

fn discover(
    ordinal: usize,
    entry: &ArchiveEntry,
    reader: &mut dyn Read,
    left: &mut u64,
    control: Control<'_>,
) -> Result<Option<Member>, sevenz_turbo::Error> {
    let mut remaining = entry.size;
    if remaining >= CARTRIDGE_ROM_MIN_BYTES as u64 {
        let mut prefix = [0; CARTRIDGE_ROM_MIN_BYTES];
        read_decoded(reader, &mut prefix, left, control)?;
        remaining -= prefix.len() as u64;
        let signature = *prefix.first_chunk::<4>().unwrap();
        if CartridgeImage::check_layout(signature, entry.size as usize).is_ok()
            && CartridgeImage::from_bytes(prefix.to_vec())
                .is_ok_and(|image| CartridgeCic::identify(&image).is_some())
        {
            let mut digest = Sha256::new();
            digest.update(prefix);
            drain(reader, remaining, left, control, |chunk| {
                digest.update(chunk)
            })?;
            return Ok(Some(Member {
                ordinal,
                label: member_label(&entry.name),
                digest: digest.finalize().into(),
            }));
        }
    }
    drain(reader, remaining, left, control, |_| {})?;
    Ok(None)
}

pub(super) fn open(mut file: File, len: u64, control: Control<'_>) -> Result<Content, Error> {
    if len > PACKED_LIMIT {
        return Err(Error::Limit("7-Zip file exceeds the supported size"));
    }
    let mut budget = Budget {
        input_left: 2 * SELECT_INPUT_LIMIT - 6, // The initial Open signature probe.
        decoded_left: 2 * UNPACKED_LIMIT,
    };
    let mut archive = reader(&mut file, len, control, budget.input_left)?;
    let plans = plan(archive.archive(), control)?;
    let mut members = Vec::new();
    for (index, block) in plans.iter().enumerate() {
        if archive.archive().files[block.files.clone()]
            .iter()
            .all(|entry| entry.size < CARTRIDGE_ROM_MIN_BYTES as u64)
        {
            continue;
        }
        walk_block(
            &mut archive,
            index,
            block,
            &mut budget.decoded_left,
            control,
            |ordinal, entry, stream, left| {
                members.extend(discover(ordinal, entry, stream, left, control)?);
                Ok(())
            },
        )?;
    }
    budget.input_left = archive.source_mut().source.input_left;
    drop(archive);
    if file.metadata()?.len() != len {
        return Err(Error::Changed);
    }
    control.check()?;
    match members.as_slice() {
        [] => Err(Error::Archive(ArchiveError::NoSevenzGame)),
        [member] => load(&mut file, len, member, control, budget).map(Content::Ready),
        _ => Ok(Content::Choose(ArchiveChoices {
            source: file,
            len,
            members,
            format: ArchiveFormat::Sevenz,
        })),
    }
}

pub(super) fn select(
    file: &mut File,
    len: u64,
    member: &Member,
    control: Control<'_>,
) -> Result<CartridgeImage, Error> {
    load(file, len, member, control, Budget::select())
}

fn load(
    file: &mut File,
    len: u64,
    member: &Member,
    control: Control<'_>,
    mut budget: Budget,
) -> Result<CartridgeImage, Error> {
    let mut archive = reader(file, len, control, budget.input_left)?;
    let plans = plan(archive.archive(), control)?;
    let parsed = archive.archive();
    let entry = parsed.files.get(member.ordinal).ok_or(Error::Changed)?;
    let index = parsed
        .stream_map
        .file_block_index
        .get(member.ordinal)
        .copied()
        .flatten()
        .ok_or(Error::Changed)?;
    let plan = plans.get(index).ok_or(Error::Changed)?;
    if entry.size < CARTRIDGE_ROM_MIN_BYTES as u64 || !plan.files.contains(&member.ordinal) {
        return Err(Error::Changed);
    }
    let mut bytes = allocate(entry.size as usize)?;
    let mut digest = Sha256::new();
    walk_block(
        &mut archive,
        index,
        plan,
        &mut budget.decoded_left,
        control,
        |ordinal, entry, stream, left| {
            if ordinal == member.ordinal {
                for chunk in bytes.chunks_mut(CHUNK) {
                    read_decoded(stream, chunk, left, control)?;
                    digest.update(&*chunk);
                }
                Ok(())
            } else {
                drain(stream, entry.size, left, control, |_| {})
            }
        },
    )?;
    drop(archive);
    if digest.finalize().as_slice() != member.digest || file.metadata()?.len() != len {
        return Err(Error::Changed);
    }
    canonical(bytes, control)
}

fn invalid(reason: &'static str) -> Error {
    Error::Archive(ArchiveError::Sevenz(sevenz_turbo::Error::Corrupted(
        reason.into(),
    )))
}

fn decode_error(err: sevenz_turbo::Error) -> Error {
    use sevenz_turbo::Error as DecodeError;
    if let Some(stop) = err
        .io_error()
        .and_then(io::Error::get_ref)
        .and_then(|cause| cause.downcast_ref::<Stop>())
    {
        return stop.into();
    }
    if err.limit_hit().is_some() || matches!(err, DecodeError::MaxMemLimited { .. }) {
        return Error::Limit("7-Zip archive exceeds the supported metadata or decoder limits");
    }
    if err.is_password_required() {
        return Error::Unsupported("encrypted 7-Zip archives are unsupported");
    }
    match err {
        DecodeError::Cancelled => Error::Cancelled,
        DecodeError::Unsupported(_)
        | DecodeError::UnsupportedCompressionMethod(_)
        | DecodeError::ExternalUnsupported
        | DecodeError::UnsupportedVersion { .. } => {
            Error::Unsupported("7-Zip archive uses an unsupported format or coder")
        }
        other => Error::Archive(ArchiveError::Sevenz(other)),
    }
}

#[cfg(test)]
mod tests;
