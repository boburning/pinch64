// SPDX-License-Identifier: GPL-3.0-or-later

//! A 64DD disk image in the NDD dump format, also read from MAME dumps and
//! SDK D64 images, which [`DiskImage::from_dump`] converts to NDD.
//!
//! An NDD dump (`0x3DEC800` bytes) stores the disk's 4,316 logical blocks
//! (LBAs) in order, each as 85 user sectors of its zone's sector size,
//! with no C2 parity. The drive addresses a head, a track and one of the
//! track's two blocks, so the image maps each LBA to that position through
//! the system area's disk type and defect tables. The tables and the
//! mapping follow mupen64plus
//! [`disk.c`/`disk.h`](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/src/device/dd/disk.c)
//! (`LBAToPhys`, `LBAToByteA`, `scan_and_expand_disk_format`), which ares's
//! importer
//! ([`nintendo-64dd.cpp`](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/mia/medium/nintendo-64dd.cpp))
//! also uses to lay the dump out by track.
//!
//! The image itself stays read-only: blocks the guest writes are kept
//! beside it in [`DiskWrites`], which is guest state.
//!
//! Blocks the drive cannot read follow ares's importer error table: on a
//! retail disk LBA 12, which retail drives never read (the IPL treats a
//! readable LBA 12 as a copied disk), and any retail or development system
//! block whose 85 sectors do not repeat a valid record. Marking a disk ID
//! block (LBA 14 or 15) unreadable when its own sectors do not repeat, and
//! refusing an image where neither does, are Pinch64 choices: ares marks
//! table positions 14 and 15, which are LBAs 15 and 14, and accepts the
//! image.

use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fmt, sync::Arc};

/// The size of an NDD dump.
pub const DISK_IMAGE_BYTES: usize = 0x3dec800;
/// The size of a MAME dump, which stores every physical track by zone.
pub const MAME_DISK_IMAGE_BYTES: usize = 0x435b0c0;
/// The largest disk image of any format [`DiskImage::from_dump`] reads.
pub const DISK_DUMP_MAX_BYTES: usize = MAME_DISK_IMAGE_BYTES;
/// A D64 image's header: the system record at 0, the disk ID at 0x100.
const D64_HEADER_BYTES: usize = 0x200;
const D64_ID: usize = 0x100;
/// The D64 sizes ares's importer accepts.
const D64_SIZES: std::ops::Range<usize> = 0x4f08..0x3d79140;
/// Each physical zone's first byte in a MAME dump (ares
/// `startOffsetTable`, mupen64plus `start_offset`).
const MAME_ZONE_START: [u32; 16] = [
    0x0000000, 0x05f15e0, 0x0b79d00, 0x10801a0, 0x1523720, 0x1963d80, 0x1d414c0, 0x20bbce0,
    0x23196e0, 0x28a1e00, 0x2df5dc0, 0x3299340, 0x36d99a0, 0x3ab70e0, 0x3e31900, 0x4149200,
];
/// LBAs before the ROM area, which a D64 numbers from.
const SYSTEM_AREA_LBAS: u16 = 24;

/// User sectors in a block.
pub(crate) const SECTORS_PER_BLOCK: usize = 85;
/// Logical blocks on a disk.
const LBAS: usize = 0x10dc;
/// Retail drives never read this block.
const PROTECTED_LBA: u16 = 12;
const DISK_ID_LBAS: [u16; 2] = [14, 15];
const RETAIL_SYSTEM_LBAS: [u16; 4] = [0, 1, 8, 9];
const DEVELOPMENT_SYSTEM_LBAS: [u16; 4] = [2, 3, 10, 11];
/// System area record bytes per sector, retail and development.
const RETAIL_SYSTEM_BYTES: usize = 0xe8;
const DEVELOPMENT_SYSTEM_BYTES: usize = 0xc0;
const DEFECT_ENTRIES: usize = 0xc0;
const JAPAN_REGION: u32 = 0xe848_d316;
const USA_REGION: u32 = 0x2263_ee56;
const RETAIL_REGIONS: [u32; 2] = [JAPAN_REGION, USA_REGION];
const DEVELOPMENT_REGION: u32 = 0;

/// Tracks the drive's seek command accepts, per head.
pub(crate) const TRACKS: u16 = 0x5d8;

/// Sector bytes in each physical zone: head 0 zones 0–7, then head 1
/// zones 1–7 continue at index 8 (`zone_sec_size_phys`).
const ZONE_SECTOR_BYTES: [usize; 9] = [232, 216, 208, 192, 176, 160, 144, 128, 112];

/// The first track of each head 0 zone, then the last track of each head 1
/// zone (`TrackZoneTable`), indexed by physical zone 0–15.
const ZONE_TRACK: [u16; 16] = [
    0x000, 0x09e, 0x13c, 0x1d1, 0x266, 0x2fb, 0x390, 0x425, 0x091, 0x12f, 0x1c4, 0x259, 0x2ee,
    0x383, 0x418, 0x48a,
];

/// The LBA after each virtual zone, per disk type (`VZoneLBATable`).
const VZONE_LBA_END: [[u16; 16]; 7] = [
    [
        0x0124, 0x0248, 0x035A, 0x047E, 0x05A2, 0x06B4, 0x07C6, 0x08D8, 0x09EA, 0x0AB6, 0x0B82,
        0x0C94, 0x0DA6, 0x0EB8, 0x0FCA, 0x10DC,
    ],
    [
        0x0124, 0x0248, 0x035A, 0x046C, 0x057E, 0x06A2, 0x07C6, 0x08D8, 0x09EA, 0x0AFC, 0x0BC8,
        0x0C94, 0x0DA6, 0x0EB8, 0x0FCA, 0x10DC,
    ],
    [
        0x0124, 0x0248, 0x035A, 0x046C, 0x057E, 0x0690, 0x07A2, 0x08C6, 0x09EA, 0x0AFC, 0x0C0E,
        0x0CDA, 0x0DA6, 0x0EB8, 0x0FCA, 0x10DC,
    ],
    [
        0x0124, 0x0248, 0x035A, 0x046C, 0x057E, 0x0690, 0x07A2, 0x08B4, 0x09C6, 0x0AEA, 0x0C0E,
        0x0D20, 0x0DEC, 0x0EB8, 0x0FCA, 0x10DC,
    ],
    [
        0x0124, 0x0248, 0x035A, 0x046C, 0x057E, 0x0690, 0x07A2, 0x08B4, 0x09C6, 0x0AD8, 0x0BEA,
        0x0D0E, 0x0E32, 0x0EFE, 0x0FCA, 0x10DC,
    ],
    [
        0x0124, 0x0248, 0x035A, 0x046C, 0x057E, 0x0690, 0x07A2, 0x086E, 0x0980, 0x0A92, 0x0BA4,
        0x0CB6, 0x0DC8, 0x0EEC, 0x1010, 0x10DC,
    ],
    [
        0x0124, 0x0248, 0x035A, 0x046C, 0x057E, 0x0690, 0x07A2, 0x086E, 0x093A, 0x0A4C, 0x0B5E,
        0x0C70, 0x0D82, 0x0E94, 0x0FB8, 0x10DC,
    ],
];

/// The physical zone of each virtual zone, per disk type
/// (`DiskTypeZones`). Zones 8–15 are on head 1.
const VZONE_PZONE: [[u8; 16]; 7] = [
    [0, 1, 2, 9, 8, 3, 4, 5, 6, 7, 15, 14, 13, 12, 11, 10],
    [0, 1, 2, 3, 10, 9, 8, 4, 5, 6, 7, 15, 14, 13, 12, 11],
    [0, 1, 2, 3, 4, 11, 10, 9, 8, 5, 6, 7, 15, 14, 13, 12],
    [0, 1, 2, 3, 4, 5, 12, 11, 10, 9, 8, 6, 7, 15, 14, 13],
    [0, 1, 2, 3, 4, 5, 6, 13, 12, 11, 10, 9, 8, 7, 15, 14],
    [0, 1, 2, 3, 4, 5, 6, 7, 14, 13, 12, 11, 10, 9, 8, 15],
    [0, 1, 2, 3, 4, 5, 6, 7, 15, 14, 13, 12, 11, 10, 9, 8],
];

/// Where an LBA sits on the disk and in the dump.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Block {
    head: u8,
    track: u16,
    block: u8,
    /// Physical zone 0–15; zones 8–15 are on head 1.
    pzone: u8,
    /// Byte offset of the block in the dump.
    offset: u32,
    sector_bytes: u16,
}

/// A user-supplied 64DD disk image.
#[derive(Clone)]
pub struct DiskImage {
    bytes: Arc<[u8]>,
    sha256: [u8; 32],
    disk_type: u8,
    development: bool,
    region: DiskRegion,
    /// The LBA at each head, track and block, `u16::MAX` where none.
    positions: Arc<[u16]>,
    blocks: Arc<[Block]>,
    /// LBAs the drive reads with C1 errors.
    unreadable: Arc<[u16]>,
}

/// The market a disk's system area names, which selects the IPL that
/// boots it: retail drives check the region, and development disks need a
/// development IPL.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiskRegion {
    Japan,
    Usa,
    Development,
}

/// Rejection of a disk image.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiskImageError {
    /// The image is not an NDD dump's size.
    Size(usize),
    /// No retail or development system area block holds a valid,
    /// repeated record.
    SystemArea,
    /// Neither disk ID block repeats its record.
    DiskId,
    /// A D64 image's header is not a valid record, or the image's size
    /// does not match the areas the header lists.
    D64,
}

impl fmt::Display for DiskImageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Size(bytes) => write!(
                formatter,
                "{bytes} bytes is not a 64DD NDD ({DISK_IMAGE_BYTES} bytes), MAME ({MAME_DISK_IMAGE_BYTES} bytes) or D64 disk image"
            ),
            Self::D64 => formatter.write_str("the D64 header does not describe this image"),
            Self::SystemArea => formatter.write_str("the disk image has no valid system area"),
            Self::DiskId => formatter.write_str("the disk image has no valid disk ID block"),
        }
    }
}

impl std::error::Error for DiskImageError {}

/// A system area record found at `lba`, or `None` when the block is not
/// a valid record repeated across its sectors.
fn system_record(bytes: &[u8], lba: u16, development: bool) -> Option<&[u8]> {
    let record_bytes = if development {
        DEVELOPMENT_SYSTEM_BYTES
    } else {
        RETAIL_SYSTEM_BYTES
    };
    let start = usize::from(lba) * ZONE_SECTOR_BYTES[0] * SECTORS_PER_BLOCK;
    // The defect list runs to 0xe0, past a development record's sector.
    let record = &bytes[start..start + RETAIL_SYSTEM_BYTES];
    let region = u32::from_be_bytes(record[..4].try_into().expect("record"));
    let region_valid = if development {
        region == DEVELOPMENT_REGION
    } else {
        RETAIL_REGIONS.contains(&region)
    };
    let valid = region_valid
        && record[4] == 0x10
        && (0x10..0x17).contains(&record[5])
        && record[0x18..0x1c] == [0xff; 4]
        && record[0x1c] == 0x80
        // Each zone's defect list ends at or after the previous one's,
        // within the 192 entries at 0x20.
        && record[8..24].is_sorted()
        && usize::from(record[23]) <= DEFECT_ENTRIES;
    (valid && repeats(&bytes[start..], record_bytes)).then_some(record)
}

/// Whether the first sector of `block` repeats in all 85 sectors.
fn repeats(block: &[u8], sector_bytes: usize) -> bool {
    let first = &block[..sector_bytes];
    block[..sector_bytes * SECTORS_PER_BLOCK]
        .chunks_exact(sector_bytes)
        .all(|sector| sector == first)
}

impl DiskImage {
    /// Validate an NDD dump and map its blocks.
    pub fn new(bytes: Arc<[u8]>) -> Result<Self, DiskImageError> {
        if bytes.len() != DISK_IMAGE_BYTES {
            return Err(DiskImageError::Size(bytes.len()));
        }
        let mut unreadable = Vec::new();
        let mut system = None;
        for lba in RETAIL_SYSTEM_LBAS {
            match system_record(&bytes, lba, false) {
                Some(record) => {
                    system.get_or_insert(record);
                }
                None => unreadable.push(lba),
            }
        }
        let development = system.is_none();
        // A development disk's retail system blocks stay unreadable.
        if development {
            for lba in DEVELOPMENT_SYSTEM_LBAS {
                match system_record(&bytes, lba, true) {
                    Some(record) => {
                        system.get_or_insert(record);
                    }
                    None => unreadable.push(lba),
                }
            }
        } else {
            unreadable.push(PROTECTED_LBA);
        }
        let system = system.ok_or(DiskImageError::SystemArea)?;
        let block_bytes = ZONE_SECTOR_BYTES[0] * SECTORS_PER_BLOCK;
        let id_valid = DISK_ID_LBAS.map(|lba| {
            let start = usize::from(lba) * block_bytes;
            repeats(&bytes[start..], RETAIL_SYSTEM_BYTES)
        });
        if !id_valid.contains(&true) {
            return Err(DiskImageError::DiskId);
        }
        for (lba, valid) in DISK_ID_LBAS.into_iter().zip(id_valid) {
            if !valid {
                unreadable.push(lba);
            }
        }
        unreadable.sort_unstable();
        let disk_type = system[5] & 0xf;
        let region = if development {
            DiskRegion::Development
        } else if system[..4] == USA_REGION.to_be_bytes() {
            DiskRegion::Usa
        } else {
            DiskRegion::Japan
        };
        let blocks: Arc<[Block]> = Self::map(system, disk_type).into();
        let mut positions = vec![u16::MAX; 2 * usize::from(TRACKS) * 2];
        for (lba, block) in blocks.iter().enumerate() {
            positions[Self::position(block.head, block.track, block.block)] =
                u16::try_from(lba).expect("4,316 LBAs");
        }
        let sha256 = Sha256::digest(&bytes).into();
        Ok(Self {
            bytes,
            sha256,
            disk_type,
            development,
            region,
            positions: positions.into(),
            blocks,
            unreadable: unreadable.into(),
        })
    }

    /// Read a disk image in any supported format, chosen by its size: an
    /// NDD dump, a MAME dump or a D64 image. MAME and D64 images become
    /// the NDD dump of the same disk, which then names and saves it.
    pub fn from_dump(bytes: &[u8]) -> Result<Self, DiskImageError> {
        match bytes.len() {
            DISK_IMAGE_BYTES => Self::new(bytes.into()),
            MAME_DISK_IMAGE_BYTES => Self::from_mame(bytes),
            length if D64_SIZES.contains(&length) => Self::from_d64(bytes),
            length => Err(DiskImageError::Size(length)),
        }
    }

    /// A MAME dump stores each physical zone's tracks in order, two blocks
    /// per track, from [`MAME_ZONE_START`]; head 1's zones count their
    /// tracks from the zone's first track, as ares's importer lays an NDD
    /// out. Its system area blocks sit where an NDD's do, except that the
    /// development blocks 2 and 3, and 10 and 11, trade places, so either
    /// layout finds the record.
    fn from_mame(mame: &[u8]) -> Result<Self, DiskImageError> {
        let system = RETAIL_SYSTEM_LBAS
            .iter()
            .find_map(|&lba| system_record(mame, lba, false))
            .or_else(|| {
                // In NDD order, as `new` then searches them: LBA 2 is
                // physical block 3 and LBA 10 block 11.
                DEVELOPMENT_SYSTEM_LBAS
                    .iter()
                    .find_map(|&lba| system_record(mame, lba ^ 1, true))
            })
            .ok_or(DiskImageError::SystemArea)?;
        let mut ndd = vec![0; DISK_IMAGE_BYTES];
        for block in Self::map(system, system[5] & 0xf) {
            let pzone = usize::from(block.pzone);
            let first_track = ZONE_TRACK[if pzone > 7 { pzone - 8 } else { pzone }];
            let block_bytes = usize::from(block.sector_bytes) * SECTORS_PER_BLOCK;
            let from = MAME_ZONE_START[pzone] as usize
                + usize::from(block.track - first_track) * 2 * block_bytes
                + usize::from(block.block) * block_bytes;
            // A defect list longer than the zone's spare tracks would move
            // blocks past the zone.
            let zone_end = MAME_ZONE_START
                .get(pzone + 1)
                .map_or(MAME_DISK_IMAGE_BYTES, |&start| start as usize);
            if from + block_bytes > zone_end {
                return Err(DiskImageError::SystemArea);
            }
            let to = block.offset as usize;
            ndd[to..to + block_bytes].copy_from_slice(&mame[from..from + block_bytes]);
        }
        Self::new(ndd.into())
    }

    /// A D64 image, the SDK's master format, holds a 0x200-byte header (the
    /// system record, then the disk ID at 0x100), then the ROM area's
    /// blocks from LBA 24 through the header's last ROM LBA and the RAM
    /// area's listed blocks, in LBA order. As ares's importer does, the
    /// header is checked, the disk becomes a development disk whose four
    /// development system blocks repeat the header's first 0xc0 bytes with
    /// the format byte 0x10 and the disk type's 0x10 flag set, and both
    /// disk ID blocks repeat the ID. Blocks the image lacks read zero.
    fn from_d64(d64: &[u8]) -> Result<Self, DiskImageError> {
        let header = &d64[..D64_HEADER_BYTES];
        let half = |at: usize| u16::from_be_bytes([header[at], header[at + 1]]);
        // ares `createErrorTable`: only these header bytes may be set.
        let may_be_set = |at: usize| matches!(at, 0x05..=0x07 | 0x1c..=0x1f | 0xe0..=0xe5 | 0x100..0x120 | 0x1e8);
        let disk_type = header[5];
        let (rom_end, ram_start, ram_end) = (half(0xe0), half(0xe2), half(0xe4));
        let valid = (0..D64_HEADER_BYTES).all(|at| may_be_set(at) || header[at] == 0)
            && disk_type < 7
            && header[6] < 2
            && header[0x1c] == 0x80
            && header[0x1d] < 0x80
            && header[0xe0] <= 0x10
            && !(0x11..0xff).contains(&header[0xe2])
            && !(0x11..0xff).contains(&header[0xe4])
            && (ram_start == 0xffff) == (ram_end == 0xffff);
        if !valid {
            return Err(DiskImageError::D64);
        }
        let mut system = [0; RETAIL_SYSTEM_BYTES];
        system[..DEVELOPMENT_SYSTEM_BYTES].copy_from_slice(&header[..DEVELOPMENT_SYSTEM_BYTES]);
        system[4] = 0x10;
        system[5] = 0x10 | disk_type;
        // An SDK header leaves the record's reserved word zero, which ares
        // and mupen64plus show the guest; an NDD dump's system record holds
        // 0xffffffff there, and without it the converted disk would not be
        // a valid NDD dump, so the guest sees 0xffffffff here.
        system[0x18..0x1c].fill(0xff);
        let rom = SYSTEM_AREA_LBAS..=SYSTEM_AREA_LBAS.saturating_add(rom_end);
        let ram = (ram_start != 0xffff).then(|| {
            SYSTEM_AREA_LBAS.saturating_add(ram_start)..=SYSTEM_AREA_LBAS.saturating_add(ram_end)
        });
        // ares's `transform` skips every LBA past the RAM area's end, so a
        // ROM area that runs past it is cut there.
        let stored = |lba: u16| match &ram {
            Some(ram) => (rom.contains(&lba) || ram.contains(&lba)) && lba <= *ram.end(),
            None => rom.contains(&lba),
        };
        let blocks = Self::map(&system, disk_type);
        let block_bytes = |block: &Block| usize::from(block.sector_bytes) * SECTORS_PER_BLOCK;
        let size = D64_HEADER_BYTES
            + (0..LBAS as u16)
                .filter(|&lba| stored(lba))
                .map(|lba| block_bytes(&blocks[usize::from(lba)]))
                .sum::<usize>();
        if d64.len() != size {
            return Err(DiskImageError::D64);
        }
        let mut ndd = vec![0; DISK_IMAGE_BYTES];
        let system_block = ZONE_SECTOR_BYTES[0] * SECTORS_PER_BLOCK;
        for lba in DEVELOPMENT_SYSTEM_LBAS {
            let start = usize::from(lba) * system_block;
            // 85 records, as ares writes; the rest of the block stays zero.
            for sector in ndd[start..start + DEVELOPMENT_SYSTEM_BYTES * SECTORS_PER_BLOCK]
                .as_chunks_mut::<DEVELOPMENT_SYSTEM_BYTES>()
                .0
            {
                sector.copy_from_slice(&system[..DEVELOPMENT_SYSTEM_BYTES]);
            }
        }
        for lba in DISK_ID_LBAS {
            let start = usize::from(lba) * system_block;
            for sector in ndd[start..start + system_block]
                .as_chunks_mut::<RETAIL_SYSTEM_BYTES>()
                .0
            {
                sector.copy_from_slice(&header[D64_ID..D64_ID + RETAIL_SYSTEM_BYTES]);
            }
        }
        let mut from = D64_HEADER_BYTES;
        for (lba, block) in (0..LBAS as u16).zip(&blocks) {
            if stored(lba) {
                let length = block_bytes(block);
                let to = block.offset as usize;
                ndd[to..to + length].copy_from_slice(&d64[from..from + length]);
                from += length;
            }
        }
        // The retail system blocks stay blank, so the drive reads them with
        // C1 errors, and LBA 12 reads, as on a development disk.
        Self::new(ndd.into()).map_err(|_| DiskImageError::D64)
    }

    fn position(head: u8, track: u16, block: u8) -> usize {
        (usize::from(head) * usize::from(TRACKS) + usize::from(track)) * 2 + usize::from(block)
    }

    /// Each LBA's head, track, block and dump offset (`LBAToPhys`,
    /// `LBAToByteA`).
    fn map(system: &[u8], disk_type: u8) -> Vec<Block> {
        let defect_ends = &system[8..24];
        let defects = &system[0x20..0x20 + DEFECT_ENTRIES];
        let lba_ends = &VZONE_LBA_END[usize::from(disk_type)];
        let mut offset = 0u32;
        let mut vzone = 0;
        (0..LBAS as u16)
            .map(|lba| {
                if lba >= lba_ends[vzone] {
                    vzone += 1;
                }
                let pzone = usize::from(VZONE_PZONE[usize::from(disk_type)][vzone]);
                let head = u8::from(pzone > 7);
                let zone_start = if vzone == 0 { 0 } else { lba_ends[vzone - 1] };
                let relative = (lba - zone_start) >> 1;
                // Head 1 counts its tracks inward from the zone's last one.
                let (mut track, first_track) = if head == 0 {
                    (ZONE_TRACK[pzone] + relative, ZONE_TRACK[pzone])
                } else {
                    (ZONE_TRACK[pzone] - relative, ZONE_TRACK[pzone - 8])
                };
                let mut defect = if pzone == 0 {
                    0
                } else {
                    usize::from(defect_ends[pzone - 1])
                };
                let end = usize::from(defect_ends[pzone]);
                while defect < end && u16::from(defects[defect]) + first_track <= track {
                    track += 1;
                    defect += 1;
                }
                let sector_bytes = ZONE_SECTOR_BYTES[if head == 0 { pzone } else { pzone - 7 }];
                let block = Block {
                    head,
                    track,
                    block: u8::from(matches!(lba & 3, 1 | 2)),
                    pzone: pzone as u8,
                    offset,
                    sector_bytes: sector_bytes as u16,
                };
                offset += (sector_bytes * SECTORS_PER_BLOCK) as u32;
                block
            })
            .collect()
    }

    /// The SHA-256 of the image, which names it in snapshots.
    pub fn sha256(&self) -> [u8; 32] {
        self.sha256
    }

    /// The disk type, 0–6, from the system area.
    pub fn disk_type(&self) -> u8 {
        self.disk_type
    }

    /// Whether the system area is a development disk's.
    pub fn development(&self) -> bool {
        self.development
    }

    /// The region the system area names.
    pub fn region(&self) -> DiskRegion {
        self.region
    }

    /// The LBA at a head, track and block, if any.
    pub(crate) fn lba(&self, head: u8, track: u16, block: u8) -> Option<u16> {
        (head < 2 && track < TRACKS && block < 2)
            .then(|| self.positions[Self::position(head, track, block)])
            .filter(|&lba| lba != u16::MAX)
    }

    /// Whether the drive reads `lba` with C1 errors.
    pub(crate) fn unreadable(&self, lba: u16) -> bool {
        self.unreadable.binary_search(&lba).is_ok()
    }

    /// `lba`'s bytes in the image.
    fn block(&self, lba: u16) -> &[u8] {
        let block = self.blocks[usize::from(lba)];
        let offset = block.offset as usize;
        &self.bytes[offset..offset + usize::from(block.sector_bytes) * SECTORS_PER_BLOCK]
    }

    /// The bytes of user sector `sector` of `lba`, `length` bytes apart,
    /// clipped to the block.
    fn sector_range(block_bytes: usize, sector: usize, length: usize) -> std::ops::Range<usize> {
        let start = (sector * length).min(block_bytes);
        start..(start + length).min(block_bytes)
    }

    /// Copy user sector `sector` of `lba`, `output.len()` bytes apart, into
    /// `output`, as last written. Bytes past the block read zero.
    pub(crate) fn read_sector(
        &self,
        writes: &DiskWrites,
        lba: u16,
        sector: usize,
        output: &mut [u8],
    ) {
        let block = writes
            .blocks
            .get(&lba)
            .map_or_else(|| self.block(lba), |block| &block[..]);
        let range = Self::sector_range(block.len(), sector, output.len());
        output.fill(0);
        output[..range.len()].copy_from_slice(&block[range]);
    }

    /// Write `input` as user sector `sector` of `lba`, `input.len()` bytes
    /// apart. Bytes past the block are dropped.
    pub(crate) fn write_sector(
        &self,
        writes: &mut DiskWrites,
        lba: u16,
        sector: usize,
        input: &[u8],
    ) {
        let block = writes
            .blocks
            .entry(lba)
            .or_insert_with(|| self.block(lba).into());
        let range = Self::sector_range(block.len(), sector, input.len());
        let length = range.len();
        block[range].copy_from_slice(&input[..length]);
    }
}

impl DiskImage {
    /// Whether every block in `writes` is one of this disk's blocks, whole:
    /// a decoded snapshot's writes must fit the disk that restores them.
    pub(crate) fn fits(&self, writes: &DiskWrites) -> bool {
        writes.blocks.iter().all(|(&lba, block)| {
            self.blocks.get(usize::from(lba)).is_some_and(|place| {
                block.len() == usize::from(place.sector_bytes) * SECTORS_PER_BLOCK
            })
        })
    }

    /// The image as an NDD dump with each block in `writes` in place.
    pub(crate) fn with_writes(&self, writes: &DiskWrites) -> Vec<u8> {
        let mut bytes = self.bytes.to_vec();
        for (&lba, block) in &writes.blocks {
            let offset = self.blocks[usize::from(lba)].offset as usize;
            bytes[offset..offset + block.len()].copy_from_slice(block);
        }
        bytes
    }
}

impl fmt::Debug for DiskImage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DiskImage")
            .field("disk_type", &self.disk_type)
            .field("development", &self.development)
            .field("region", &self.region)
            .finish_non_exhaustive()
    }
}

/// Blocks the guest wrote to a disk, by LBA, each whole as last written.
/// The disk image itself never changes; a host keeps these beside it.
#[derive(Clone, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DiskWrites {
    blocks: BTreeMap<u16, Box<[u8]>>,
}

/// The first bytes of a [`DiskWrites`] file, with its format version.
const WRITES_MAGIC: [u8; 8] = *b"P64DDW\x00\x01";

/// Rejection of a [`DiskWrites`] file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiskWritesError {
    /// The bytes are not a disk writes file of this version, or are cut
    /// short or hold blocks the disk does not have.
    Format,
    /// The file holds writes to another disk.
    OtherDisk,
}

impl fmt::Display for DiskWritesError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Format => "not a Pinch64 64DD disk writes file",
            Self::OtherDisk => "the file holds writes to another disk",
        })
    }
}

impl std::error::Error for DiskWritesError {}

impl DiskWrites {
    /// How many blocks the guest has written.
    pub fn len(&self) -> usize {
        self.blocks.len()
    }

    /// Whether the guest has written nothing.
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// A file holding these writes to `disk`: [`WRITES_MAGIC`], the
    /// disk's SHA-256, the block count as a big-endian `u32`, then each
    /// block as its big-endian `u16` LBA and its bytes, in LBA order.
    pub fn to_file(&self, disk: &DiskImage) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(
            44 + self
                .blocks
                .values()
                .map(|block| 2 + block.len())
                .sum::<usize>(),
        );
        bytes.extend(WRITES_MAGIC);
        bytes.extend(disk.sha256());
        bytes.extend(
            u32::try_from(self.blocks.len())
                .expect("4,316 LBAs")
                .to_be_bytes(),
        );
        for (lba, block) in &self.blocks {
            bytes.extend(lba.to_be_bytes());
            bytes.extend(&block[..]);
        }
        bytes
    }

    /// Read a file [`to_file`](Self::to_file) wrote for `disk`.
    pub fn from_file(disk: &DiskImage, bytes: &[u8]) -> Result<Self, DiskWritesError> {
        let rest = bytes
            .strip_prefix(&WRITES_MAGIC)
            .ok_or(DiskWritesError::Format)?;
        let (sha256, rest) = rest
            .split_first_chunk::<32>()
            .ok_or(DiskWritesError::Format)?;
        if *sha256 != disk.sha256() {
            return Err(DiskWritesError::OtherDisk);
        }
        let (count, mut rest) = rest
            .split_first_chunk::<4>()
            .ok_or(DiskWritesError::Format)?;
        let mut blocks = BTreeMap::new();
        for _ in 0..u32::from_be_bytes(*count) {
            let (lba, after) = rest
                .split_first_chunk::<2>()
                .ok_or(DiskWritesError::Format)?;
            let lba = u16::from_be_bytes(*lba);
            let length = disk
                .blocks
                .get(usize::from(lba))
                .map(|place| usize::from(place.sector_bytes) * SECTORS_PER_BLOCK)
                .ok_or(DiskWritesError::Format)?;
            if after.len() < length || blocks.contains_key(&lba) {
                return Err(DiskWritesError::Format);
            }
            let (block, after) = after.split_at(length);
            blocks.insert(lba, block.into());
            rest = after;
        }
        if !rest.is_empty() {
            return Err(DiskWritesError::Format);
        }
        Ok(Self { blocks })
    }

    pub(crate) fn hash_state(&self, hash: &mut Sha256) {
        hash.update((self.blocks.len() as u64).to_be_bytes());
        for (lba, block) in &self.blocks {
            hash.update(lba.to_be_bytes());
            hash.update(block);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const BLOCK: usize = 232 * SECTORS_PER_BLOCK;

    /// A retail disk of `disk_type` whose system area lists `defects`
    /// (zone, track within the zone) and whose disk ID blocks are blank.
    pub(crate) fn image(disk_type: u8, defects: &[(usize, u8)]) -> Vec<u8> {
        let mut record = [0u8; RETAIL_SYSTEM_BYTES];
        record[..4].copy_from_slice(&RETAIL_REGIONS[0].to_be_bytes());
        record[4] = 0x10;
        record[5] = 0x10 | disk_type;
        let mut entries = 0;
        for zone in 0..16 {
            for &(_, track) in defects.iter().filter(|&&(at, _)| at == zone) {
                record[0x20 + entries] = track;
                entries += 1;
            }
            record[8 + zone] = entries as u8;
        }
        record[0x18..0x1c].fill(0xff);
        record[0x1c] = 0x80;
        let mut bytes = vec![0; DISK_IMAGE_BYTES];
        for lba in RETAIL_SYSTEM_LBAS {
            let start = usize::from(lba) * BLOCK;
            for sector in bytes[start..start + BLOCK]
                .as_chunks_mut::<RETAIL_SYSTEM_BYTES>()
                .0
            {
                *sector = record;
            }
        }
        bytes
    }

    fn disk(bytes: Vec<u8>) -> DiskImage {
        DiskImage::new(bytes.into()).unwrap()
    }

    /// Block sizes by physical zone, head 1's zones 1–7 at 8–15, and the
    /// first track of each head 0 zone, from ares's importer
    /// (`blockSizeTable`, `trackPhysicalTable`), independent of the image's
    /// own tables.
    const ARES_BLOCK_BYTES: [usize; 9] = [
        0x4d08, 0x47b8, 0x4510, 0x3fc0, 0x3a70, 0x3520, 0x2fd0, 0x2a80, 0x2530,
    ];
    const ARES_TRACKS: [u32; 16] = [
        0x000, 0x09e, 0x13c, 0x1d1, 0x266, 0x2fb, 0x390, 0x425, 0x091, 0x12f, 0x1c4, 0x259, 0x2ee,
        0x383, 0x418, 0x48a,
    ];

    /// The MAME dump offset and size of each LBA of a disk whose system
    /// record is `record`, as ares's `transform` lays an NDD out.
    fn ares_mame_layout(record: &[u8]) -> Vec<(usize, usize)> {
        let disk_type = usize::from(record[5] & 0xf);
        let mut vzone = 0;
        (0..LBAS as u32)
            .map(|lba| {
                if lba >= u32::from(VZONE_LBA_END[disk_type][vzone]) {
                    vzone += 1;
                }
                let pzone = usize::from(VZONE_PZONE[disk_type][vzone]);
                let head = pzone > 7;
                let mut lba_vzone = lba;
                if vzone > 0 {
                    lba_vzone -= u32::from(VZONE_LBA_END[disk_type][vzone - 1]);
                }
                let track_start = ARES_TRACKS[if head { pzone - 8 } else { pzone }];
                let mut track = ARES_TRACKS[pzone];
                if head {
                    track -= lba_vzone >> 1;
                } else {
                    track += lba_vzone >> 1;
                }
                let mut defect = if pzone > 0 {
                    usize::from(record[8 + pzone - 1])
                } else {
                    0
                };
                let mut amount = usize::from(record[8 + pzone]) - defect;
                while amount != 0 && u32::from(record[0x20 + defect]) + track_start <= track {
                    track += 1;
                    defect += 1;
                    amount -= 1;
                }
                let block = usize::from(!matches!(lba & 3, 0 | 3));
                let size = ARES_BLOCK_BYTES[if head { pzone - 7 } else { pzone }];
                let offset = MAME_ZONE_START[pzone] as usize
                    + (track - track_start) as usize * size * 2
                    + size * block;
                (offset, size)
            })
            .collect()
    }

    #[test]
    fn the_mame_zone_starts_follow_the_zone_sizes() {
        // Each zone holds every physical track, spares included
        // (mupen64plus `ZoneTracks`), two blocks each.
        const ZONE_TRACKS: [usize; 16] = [
            158, 158, 149, 149, 149, 149, 149, 114, 158, 158, 149, 149, 149, 149, 149, 114,
        ];
        let mut start = 0;
        for pzone in 0..16 {
            assert_eq!(MAME_ZONE_START[pzone] as usize, start, "zone {pzone}");
            let bytes = ARES_BLOCK_BYTES[if pzone > 7 { pzone - 7 } else { pzone }];
            start += ZONE_TRACKS[pzone] * 2 * bytes;
        }
        assert_eq!(start, MAME_DISK_IMAGE_BYTES);
    }

    #[test]
    fn a_mame_dump_reads_as_the_same_disk_as_its_ndd_dump() {
        for (disk_type, defects) in [(0, &[(5, 1), (9, 2)][..]), (3, &[(12, 7)][..])] {
            let mut ndd = image(disk_type, defects);
            let record = ndd[..RETAIL_SYSTEM_BYTES].to_vec();
            let layout = ares_mame_layout(&record);
            // Mark each block past the system area with its LBA.
            let mut at = 0;
            for (lba, &(_, size)) in layout.iter().enumerate() {
                if lba >= 24 {
                    ndd[at..at + size].fill((lba % 251) as u8 + 1);
                }
                at += size;
            }
            let mut mame = vec![0; MAME_DISK_IMAGE_BYTES];
            let mut at = 0;
            for &(offset, size) in &layout {
                mame[offset..offset + size].copy_from_slice(&ndd[at..at + size]);
                at += size;
            }
            let from_mame = DiskImage::from_dump(&mame).unwrap();
            assert_eq!(
                from_mame.sha256(),
                disk(ndd.clone()).sha256(),
                "type {disk_type}"
            );
            assert_eq!(
                DiskImage::from_dump(&ndd).unwrap().sha256(),
                from_mame.sha256()
            );
        }
    }

    #[test]
    fn a_mame_dump_with_more_defects_than_spare_tracks_is_refused() {
        // Thirteen defects in head 1's innermost zone would move its blocks
        // past the end of the dump; in zone 1, into zone 2.
        for zone in [15, 1] {
            let ndd = image(0, &[(zone, 0); 13]);
            let mut mame = vec![0; MAME_DISK_IMAGE_BYTES];
            for lba in RETAIL_SYSTEM_LBAS {
                let start = usize::from(lba) * BLOCK;
                mame[start..start + BLOCK].copy_from_slice(&ndd[start..start + BLOCK]);
            }
            assert_eq!(
                DiskImage::from_dump(&mame).unwrap_err(),
                DiskImageError::SystemArea,
                "zone {zone}"
            );
        }
    }

    /// A D64 header for a type 0 disk with ROM LBAs 24–25 and RAM LBA
    /// 0x5a2, the first of type 0's RAM area.
    fn d64_header() -> Vec<u8> {
        let mut header = vec![0; D64_HEADER_BYTES];
        header[0x1c] = 0x80;
        header[0xe0..0xe2].copy_from_slice(&1u16.to_be_bytes());
        header[0xe2..0xe4].copy_from_slice(&(0x5a2u16 - 24).to_be_bytes());
        header[0xe4..0xe6].copy_from_slice(&(0x5a2u16 - 24).to_be_bytes());
        header[0x100..0x104].copy_from_slice(b"NTST");
        header
    }

    #[test]
    fn a_d64_image_becomes_a_development_ndd_dump() {
        // Two zone 0 blocks, then one block of physical zone 3 (192-byte
        // sectors), which holds LBA 0x5a2 on a type 0 disk.
        let mut d64 = d64_header();
        d64.extend([0x24; 0x4d08]);
        d64.extend([0x25; 0x4d08]);
        d64.extend([0xa2; 0x3fc0]);
        let disk = DiskImage::from_dump(&d64).unwrap();
        assert!(disk.development());
        assert_eq!(disk.disk_type(), 0);
        let writes = DiskWrites::default();
        let sector = |lba: u16, bytes: usize| {
            let mut output = vec![0; bytes];
            disk.read_sector(&writes, lba, 3, &mut output);
            output
        };
        assert_eq!(sector(24, 232), [0x24; 232]);
        assert_eq!(sector(25, 232), [0x25; 232]);
        assert_eq!(sector(26, 232), [0; 232]);
        assert_eq!(sector(0x5a2, 192), [0xa2; 192]);
        assert_eq!(sector(0x5a1, 208), [0; 208]);
        assert_eq!(sector(14, 232)[..4], *b"NTST");
        assert_eq!(sector(15, 232)[..4], *b"NTST");
        let mut record = [0; 0xc0];
        record[4] = 0x10;
        record[5] = 0x10;
        record[0x18..0x1c].fill(0xff);
        record[0x1c] = 0x80;
        for lba in DEVELOPMENT_SYSTEM_LBAS {
            assert_eq!(sector(lba, 0xc0), record, "LBA {lba}");
        }
        // 85 records, as ares writes, and zero after them.
        let ndd = disk.with_writes(&writes);
        for lba in DEVELOPMENT_SYSTEM_LBAS {
            let start = usize::from(lba) * BLOCK;
            assert!(
                ndd[start + 85 * 0xc0..start + BLOCK]
                    .iter()
                    .all(|&byte| byte == 0)
            );
        }
        let unreadable: Vec<_> = (0..24).filter(|&lba| disk.unreadable(lba)).collect();
        assert_eq!(unreadable, RETAIL_SYSTEM_LBAS);
        // The NDD form loads again as the same disk.
        assert_eq!(DiskImage::from_dump(&ndd).unwrap().sha256(), disk.sha256());
    }

    #[test]
    fn a_d64_image_must_match_its_header() {
        let mut d64 = d64_header();
        d64.extend(vec![0; 2 * 0x4d08 + 0x3fc0]);
        assert!(DiskImage::from_dump(&d64).is_ok());
        let mut short = d64.clone();
        short.truncate(d64.len() - 1);
        assert_eq!(
            DiskImage::from_dump(&short).unwrap_err(),
            DiskImageError::D64
        );
        // Without RAM the image ends after the ROM area.
        let mut no_ram = d64.clone();
        no_ram[0xe2..0xe6].fill(0xff);
        no_ram.truncate(D64_HEADER_BYTES + 2 * 0x4d08);
        assert!(DiskImage::from_dump(&no_ram).is_ok());
        // As in ares, a RAM area that ends before the ROM area cuts it:
        // ROM LBAs 24–27 with RAM LBA 25 store only LBAs 24 and 25.
        let mut cut = d64_header();
        cut[0xe0..0xe2].copy_from_slice(&3u16.to_be_bytes());
        cut[0xe2..0xe6].copy_from_slice(&[0, 1, 0, 1]);
        cut.extend(vec![0; 2 * 0x4d08]);
        assert!(DiskImage::from_dump(&cut).is_ok());
        for (at, value) in [(0x00, 0xe8), (0x05, 7), (0x1c, 0), (0xe4, 0xff)] {
            let mut bad = d64.clone();
            bad[at] = value;
            assert_eq!(
                DiskImage::from_dump(&bad).unwrap_err(),
                DiskImageError::D64,
                "byte {at:#x}"
            );
        }
        assert_eq!(
            DiskImage::from_dump(&[0; 0x100]).unwrap_err(),
            DiskImageError::Size(0x100)
        );
    }

    #[test]
    fn every_disk_type_fills_the_dump_and_maps_each_block_to_its_own_place() {
        for disk_type in 0..7 {
            let disk = disk(image(disk_type, &[]));
            let last = disk.blocks.last().unwrap();
            let end = last.offset as usize + usize::from(last.sector_bytes) * SECTORS_PER_BLOCK;
            assert_eq!(end, DISK_IMAGE_BYTES, "type {disk_type}");
            for (lba, block) in disk.blocks.iter().enumerate() {
                assert_eq!(
                    disk.lba(block.head, block.track, block.block),
                    Some(lba as u16),
                    "type {disk_type} LBA {lba}"
                );
            }
        }
    }

    #[test]
    fn blocks_alternate_on_each_track_and_head_1_counts_inward() {
        let disk = disk(image(0, &[]));
        // Pairs of LBAs share a track; the block order is 0, 1, 1, 0.
        for (lba, track, block) in [(0, 0, 0), (1, 0, 1), (2, 1, 1), (3, 1, 0), (12, 6, 0)] {
            assert_eq!(disk.lba(0, track, block), Some(lba));
        }
        // Type 0's fourth virtual zone is head 1's zone 1, from its last track.
        assert_eq!(disk.lba(1, 0x12f, 1), Some(0x35a));
        assert_eq!(disk.lba(1, 0x12e, 0), Some(0x35c));
        assert_eq!(disk.blocks[0x35a].sector_bytes, 208);
        assert_eq!(disk.lba(0, TRACKS, 0), None);
        assert_eq!(disk.lba(2, 0, 0), None);
    }

    #[test]
    fn a_defect_track_is_skipped() {
        // Zone 0's track 3 is bad, so LBAs 6 and 7 move to track 4.
        let disk = disk(image(0, &[(0, 3)]));
        assert_eq!(disk.lba(0, 3, 0), None);
        assert_eq!(disk.lba(0, 3, 1), None);
        assert_eq!(disk.lba(0, 4, 1), Some(6));
        assert_eq!(disk.lba(0, 4, 0), Some(7));
        assert_eq!(disk.lba(0, 2, 0), Some(4));
    }

    #[test]
    fn a_head_1_defect_counts_from_the_zones_inner_track() {
        // Type 0's fourth virtual zone is head 1's zone 1 (physical zone 9),
        // tracks 0x9e–0x12f, filled from 0x12f inward. As in `LBAToPhys`,
        // a defect's track counts from 0x9e and the skip moves outward: a
        // defect at 0xa0 moves the LBAs at 0xa0 and beyond out one track.
        let clean = disk(image(0, &[]));
        let disk = disk(image(0, &[(9, 2)]));
        for (track, block) in [(0x12f, 1), (0x12f, 0), (0xa0, 0), (0xa0, 1)] {
            assert_eq!(disk.lba(1, track + 1, block), clean.lba(1, track, block));
        }
        for (track, block) in [(0x9f, 0), (0x9e, 1)] {
            assert_eq!(disk.lba(1, track, block), clean.lba(1, track, block));
        }
        assert_eq!(disk.lba(1, 0xa0, 0), None);
    }

    #[test]
    fn a_damaged_disk_id_block_is_unreadable() {
        let mut bytes = image(0, &[]);
        bytes[15 * BLOCK + 3 * RETAIL_SYSTEM_BYTES] = 1;
        let disk = disk(bytes);
        assert!(disk.unreadable(15));
        assert!(!disk.unreadable(14));
    }

    #[test]
    fn a_defect_table_past_its_192_entries_is_refused() {
        let mut bytes = image(0, &[]);
        for lba in RETAIL_SYSTEM_LBAS {
            let start = usize::from(lba) * BLOCK;
            for sector in 0..SECTORS_PER_BLOCK {
                bytes[start + sector * RETAIL_SYSTEM_BYTES + 8..][..16].fill(0xff);
            }
        }
        assert_eq!(
            DiskImage::new(bytes.into()).unwrap_err(),
            DiskImageError::SystemArea
        );
        let mut bytes = image(0, &[]);
        for lba in RETAIL_SYSTEM_LBAS {
            let start = usize::from(lba) * BLOCK;
            for sector in 0..SECTORS_PER_BLOCK {
                // Zone 1's list would end before zone 0's.
                bytes[start + sector * RETAIL_SYSTEM_BYTES + 8] = 2;
            }
        }
        assert_eq!(
            DiskImage::new(bytes.into()).unwrap_err(),
            DiskImageError::SystemArea
        );
    }

    #[test]
    fn a_retail_disk_cannot_read_lba_12_or_a_damaged_system_block() {
        let mut bytes = image(1, &[]);
        bytes[8 * BLOCK + 5 * RETAIL_SYSTEM_BYTES] ^= 1;
        let disk = disk(bytes);
        assert_eq!(disk.disk_type(), 1);
        assert!(!disk.development());
        let unreadable: Vec<_> = (0..LBAS as u16)
            .filter(|&lba| disk.unreadable(lba))
            .collect();
        assert_eq!(unreadable, [8, 12]);
    }

    #[test]
    fn a_writes_file_round_trips_for_its_own_disk_only() {
        let disk = disk(image(0, &[]));
        let mut writes = DiskWrites::default();
        disk.write_sector(&mut writes, 0x5a2, 3, &[0xab; 192]);
        disk.write_sector(&mut writes, 30, 0, &[0xcd; 232]);
        let file = writes.to_file(&disk);
        assert_eq!(file[..8], WRITES_MAGIC);
        assert_eq!(DiskWrites::from_file(&disk, &file), Ok(writes.clone()));
        let empty = DiskWrites::default().to_file(&disk);
        assert_eq!(empty.len(), 44);
        assert_eq!(
            DiskWrites::from_file(&disk, &empty),
            Ok(DiskWrites::default())
        );

        let other = super::DiskImage::new(image(1, &[]).into()).unwrap();
        assert_eq!(
            DiskWrites::from_file(&other, &file),
            Err(DiskWritesError::OtherDisk)
        );
        let format = |change: &dyn Fn(&mut Vec<u8>)| {
            let mut bytes = file.clone();
            change(&mut bytes);
            DiskWrites::from_file(&disk, &bytes)
        };
        assert_eq!(
            format(&|b| b[7] = 2),
            Err(DiskWritesError::Format),
            "version"
        );
        assert_eq!(
            format(&|b| b.truncate(b.len() - 1)),
            Err(DiskWritesError::Format)
        );
        assert_eq!(format(&|b| b.push(0)), Err(DiskWritesError::Format));
        // An LBA past the disk's 4,292.
        assert_eq!(
            format(&|b| b[44..46].copy_from_slice(&[0xff, 0xff])),
            Err(DiskWritesError::Format)
        );
        // The same block twice.
        let mut twice = file.clone();
        twice[40..44].copy_from_slice(&3u32.to_be_bytes());
        let first = 44..44 + 2 + 232 * 85;
        twice.extend_from_within(first);
        assert_eq!(
            DiskWrites::from_file(&disk, &twice),
            Err(DiskWritesError::Format)
        );
    }

    #[test]
    fn a_retail_disk_names_its_region() {
        let mut bytes = image(0, &[]);
        assert_eq!(disk(bytes.clone()).region(), DiskRegion::Japan);
        for lba in RETAIL_SYSTEM_LBAS {
            let start = usize::from(lba) * BLOCK;
            for sector in bytes[start..start + BLOCK]
                .as_chunks_mut::<RETAIL_SYSTEM_BYTES>()
                .0
            {
                sector[..4].copy_from_slice(&USA_REGION.to_be_bytes());
            }
        }
        let disk = disk(bytes);
        assert!(!disk.development());
        assert_eq!(disk.region(), DiskRegion::Usa);
    }

    #[test]
    fn a_development_disk_reads_lba_12() {
        let mut bytes = image(2, &[]);
        let record = bytes[..DEVELOPMENT_SYSTEM_BYTES].to_vec();
        bytes[..4 * BLOCK].fill(0);
        bytes[8 * BLOCK..12 * BLOCK].fill(0);
        let mut record = record;
        record[..4].fill(0);
        for sector in bytes[3 * BLOCK..4 * BLOCK]
            .as_chunks_mut::<DEVELOPMENT_SYSTEM_BYTES>()
            .0
        {
            sector.copy_from_slice(&record);
        }
        let disk = disk(bytes);
        assert!(disk.development());
        assert_eq!(disk.disk_type(), 2);
        assert_eq!(disk.region(), DiskRegion::Development);
        let unreadable: Vec<_> = (0..LBAS as u16)
            .filter(|&lba| disk.unreadable(lba))
            .collect();
        assert_eq!(unreadable, [0, 1, 2, 8, 9, 10, 11]);
    }

    #[test]
    fn images_without_a_system_area_or_disk_id_are_refused() {
        assert_eq!(
            DiskImage::new(vec![0; 64].into()).unwrap_err(),
            DiskImageError::Size(64)
        );
        let mut bytes = image(0, &[]);
        for lba in RETAIL_SYSTEM_LBAS {
            bytes[usize::from(lba) * BLOCK + 0x1c] = 0;
        }
        assert_eq!(
            DiskImage::new(bytes.into()).unwrap_err(),
            DiskImageError::SystemArea
        );
        let mut bytes = image(0, &[]);
        for lba in DISK_ID_LBAS {
            bytes[usize::from(lba) * BLOCK + RETAIL_SYSTEM_BYTES] = 1;
        }
        assert_eq!(
            DiskImage::new(bytes.into()).unwrap_err(),
            DiskImageError::DiskId
        );
    }

    #[test]
    fn written_sectors_read_back_and_the_image_stays_unchanged() {
        let mut bytes = image(0, &[]);
        let lba = 30;
        let offset = usize::from(lba) * BLOCK;
        bytes[offset..offset + BLOCK].fill(0x5a);
        let disk = disk(bytes);
        let mut writes = DiskWrites::default();
        disk.write_sector(&mut writes, lba, 2, &[7; 232]);
        let mut sector = [0; 232];
        disk.read_sector(&writes, lba, 2, &mut sector);
        assert_eq!(sector, [7; 232]);
        disk.read_sector(&writes, lba, 1, &mut sector);
        assert_eq!(sector, [0x5a; 232]);
        disk.read_sector(&DiskWrites::default(), lba, 2, &mut sector);
        assert_eq!(sector, [0x5a; 232]);
        // A sector past the block's end reads zero and drops writes.
        disk.write_sector(&mut writes, lba, 85, &[9; 232]);
        disk.read_sector(&writes, lba, 85, &mut sector);
        assert_eq!(sector, [0; 232]);

        // The written dump holds the write at the block's place in zone 0.
        let written = disk.with_writes(&writes);
        let sector_2 = offset + 2 * 232;
        assert_eq!(written[sector_2..sector_2 + 232], [7; 232]);
        assert_eq!(written[..sector_2], disk.bytes[..sector_2]);
        assert_eq!(written[sector_2 + 232..], disk.bytes[sector_2 + 232..]);
        assert_eq!(writes.len(), 1);
        assert!(disk.fits(&writes));

        // A decoded snapshot's blocks must be the disk's own, whole.
        for (lba, length) in [(LBAS as u16, BLOCK), (lba, BLOCK - 1)] {
            let mut odd = DiskWrites::default();
            odd.blocks.insert(lba, vec![0; length].into());
            assert!(!disk.fits(&odd), "LBA {lba}, {length} bytes");
        }
    }
}
