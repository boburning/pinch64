// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{
    Accessory, CartridgeImage, DiskDriveIpl, DiskImage, DiskWrites, EepromMode, Machine,
    PhysicalAddress, VirtualAddress, m1::CONTROLLER_PAK_BYTES,
};
use std::{fmt, sync::Arc};

const CIC_6102_7101_SEED: u8 = 0x3f;
const CIC_6102_7101_CHECKSUM: [u8; 6] = [0xa5, 0x36, 0xc0, 0xf1, 0xd8, 0x59];
const IPL3_ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_a400_0040);
const IPL3_DMEM_START: u32 = 0x0400_0040;
const IPL3_ROM_START: usize = 0x40;
const IPL3_ROM_END: usize = 0x1000;
const IMEM_START: u32 = 0x0400_1000;
/// The first eight IPL2 instructions, which IPL1 copied to SP IMEM and which
/// stay there when IPL2 enters IPL3. The X105 IPL3 uses them as the key that
/// decrypts its RSP stage. These are PIF ROM bytes, included under the
/// owner's approval recorded in docs/DEPENDENCIES.md. The values are taken
/// from mupen64plus `src/device/pif/bootrom_hle.c` at
/// eb403312affbf1e17ad3338367e9a998b2dc90a0 (file copyright 2016 Bobby
/// Smiles, GPL-2.0-or-later); that license does not cover the bytes.
const IPL2_IMEM_RESIDUE: [u32; 8] = [
    0x3c0d_bfc0,
    0x8da8_07fc,
    0x25ad_07c0,
    0x3108_0080,
    0x5500_fffc,
    0x3c0d_bfc0,
    0x8da8_0024,
    0x3c0b_b000,
];

/// Cartridge CIC families that the cold IPL2 handoff authenticates: the
/// retail ones and 5167.
///
/// IPL2 hashes the cartridge IPL3 with the CIC's seed and compares the
/// six-byte result with the checksum the CIC reports. NTSC and PAL chips
/// of one family share both values, except 6101, 7102 and 5167. Region still
/// comes from the cartridge header.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CartridgeCic {
    /// CIC-NUS-6101.
    Nus6101,
    /// CIC-NUS-6102 and CIC-NUS-7101.
    Nus6102,
    /// CIC-NUS-7102.
    Nus7102,
    /// CIC-NUS-6103 and CIC-NUS-7103.
    Nus6103,
    /// CIC-NUS-6105 and CIC-NUS-7105.
    Nus6105,
    /// CIC-NUS-6106 and CIC-NUS-7106.
    Nus6106,
    /// CIC-NUS-5167, on cartridges converted from 64DD disks.
    Nus5167,
}

impl CartridgeCic {
    /// Every supported family, in identification order.
    pub const ALL: [Self; 7] = [
        Self::Nus6102,
        Self::Nus6101,
        Self::Nus7102,
        Self::Nus6103,
        Self::Nus6105,
        Self::Nus6106,
        Self::Nus5167,
    ];

    /// The seed IPL2 receives from the CIC and passes to IPL3 in `s6`.
    pub const fn seed(self) -> u8 {
        match self {
            Self::Nus6101 | Self::Nus6102 | Self::Nus7102 => CIC_6102_7101_SEED,
            Self::Nus6103 => 0x78,
            Self::Nus6105 => 0x91,
            Self::Nus6106 => 0x85,
            Self::Nus5167 => 0xdd,
        }
    }

    /// The IPL2 checksum the CIC reports for its genuine IPL3.
    pub const fn checksum(self) -> [u8; 6] {
        match self {
            Self::Nus6101 => [0x45, 0xcc, 0x73, 0xee, 0x31, 0x7a],
            Self::Nus6102 => CIC_6102_7101_CHECKSUM,
            Self::Nus7102 => [0x44, 0x16, 0x0e, 0xc5, 0xd9, 0xaf],
            Self::Nus6103 => [0x58, 0x6f, 0xd4, 0x70, 0x98, 0x67],
            Self::Nus6105 => [0x86, 0x18, 0xa4, 0x5b, 0xc2, 0xd3],
            Self::Nus6106 => [0x2b, 0xba, 0xd4, 0xe6, 0xeb, 0x74],
            Self::Nus5167 => [0x08, 0x3c, 0x6c, 0x77, 0xe0, 0xb1],
        }
    }

    /// The family name used in reports.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Nus6101 => "6101",
            Self::Nus6102 => "6102/7101",
            Self::Nus7102 => "7102",
            Self::Nus6103 => "6103/7103",
            Self::Nus6105 => "6105/7105",
            Self::Nus6106 => "6106/7106",
            Self::Nus5167 => "5167",
        }
    }

    /// The family whose seed and checksum authenticate this IPL3, if any.
    pub fn identify(cartridge: &CartridgeImage) -> Option<Self> {
        Self::identify_with(|seed| cartridge.ipl2_checksum(seed))
    }

    fn identify_with(mut checksum: impl FnMut(u8) -> [u8; 6]) -> Option<Self> {
        let mut computed: Vec<(u8, [u8; 6])> = Vec::with_capacity(5);
        Self::ALL.into_iter().find(|cic| {
            let seed = cic.seed();
            let value = match computed.iter().find(|(known, _)| *known == seed) {
                Some(&(_, value)) => value,
                None => {
                    let value = checksum(seed);
                    computed.push((seed, value));
                    value
                }
            };
            value == cic.checksum()
        })
    }
}

/// The CICs that authenticate a 64DD IPL, with seeds and IPL2 checksums
/// from the [pinned ares CIC table](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cic/cic.cpp).
/// Only the retail 8303 has been tested with a real IPL image.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiskDriveCic {
    /// CIC-NUS-8303, the retail Japanese drive.
    Nus8303,
    /// CIC-NUS-8401, a Japanese development drive.
    Nus8401,
    /// The US development drive.
    DevelopmentUs,
}

impl DiskDriveCic {
    /// Every supported drive, in identification order.
    pub const ALL: [Self; 3] = [Self::Nus8303, Self::Nus8401, Self::DevelopmentUs];

    /// The seed IPL2 receives from the CIC and passes to IPL3 in `s6`.
    pub const fn seed(self) -> u8 {
        match self {
            Self::Nus8303 | Self::Nus8401 => 0xdd,
            Self::DevelopmentUs => 0xde,
        }
    }

    /// The IPL2 checksum the CIC reports for its genuine IPL3.
    pub const fn checksum(self) -> [u8; 6] {
        match self {
            Self::Nus8303 => [0x32, 0xb2, 0x94, 0xe2, 0xab, 0x90],
            Self::Nus8401 => [0x6e, 0xe8, 0xd9, 0xe8, 0x49, 0x70],
            Self::DevelopmentUs => [0x05, 0xba, 0x2e, 0xf0, 0xa5, 0xf1],
        }
    }

    /// The drive whose seed and checksum authenticate this IPL's IPL3.
    pub fn identify(ipl: &DiskDriveIpl) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|cic| ipl.ipl2_checksum(cic.seed()) == cic.checksum())
    }
}

/// Rejection before the cartridge's boot code can run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ipl3BootError {
    /// No CIC the entry accepts authenticates the IPL3. `actual` is the
    /// checksum with the 6102/7101 seed.
    ChecksumMismatch {
        actual: [u8; 6],
    },
    /// No 64DD CIC authenticates the IPL's IPL3. `actual` is the checksum
    /// with the 8303 seed.
    DiskDriveChecksumMismatch {
        actual: [u8; 6],
    },
    SaveNotDeclared,
    BufferedEepromUnavailable,
    SaveSizeMismatch {
        expected: usize,
        actual: usize,
    },
}

impl fmt::Display for Ipl3BootError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ChecksumMismatch { actual } => {
                formatter.write_str(
                    "IPL2 checksum matches no accepted CIC; CIC 6102/7101 IPL2 checksum mismatch (calculated ",
                )?;
                for byte in actual {
                    write!(formatter, "{byte:02x}")?;
                }
                formatter.write_str(")")
            }
            Self::DiskDriveChecksumMismatch { actual } => {
                formatter.write_str(
                    "the 64DD IPL matches no accepted CIC; CIC 8303 IPL2 checksum mismatch (calculated ",
                )?;
                for byte in actual {
                    write!(formatter, "{byte:02x}")?;
                }
                formatter.write_str(")")
            }
            Self::SaveNotDeclared => {
                formatter.write_str("cartridge has no supported save configuration")
            }
            Self::BufferedEepromUnavailable => formatter.write_str(
                "buffered EEPROM requires a homebrew image declaring 4 or 16 Kbit EEPROM",
            ),
            Self::SaveSizeMismatch { expected, actual } => {
                write!(
                    formatter,
                    "cartridge save requires {expected} bytes, received {actual}"
                )
            }
        }
    }
}

impl std::error::Error for Ipl3BootError {}

impl Machine {
    /// The normalized, immutable image currently mounted in this machine.
    pub fn cartridge_image(&self) -> Option<&Arc<CartridgeImage>> {
        self.cartridge.as_ref()
    }

    /// Carry the 64DD's battery-backed clock from `previous` into this
    /// machine's drive, as a console reset keeps it, and what the guest wrote
    /// to the same disk. The fraction of a second already counted starts
    /// again. Returns whether both machines have a drive.
    pub fn carry_disk_drive_from(&mut self, previous: &Self) -> bool {
        match (self.disk_drive.as_mut(), previous.disk_drive.as_ref()) {
            (Some(drive), Some(old)) => {
                drive.carry_clock(old, previous.cpu.time);
                drive.carry_writes(old);
                true
            }
            _ => false,
        }
    }

    /// Attach a 64DD holding `ipl` to a console that boots its cartridge, as
    /// when a cartridge and the drive are both present at power-on: IPL2
    /// still boots the cartridge, and the guest finds the drive's registers
    /// at `0x05000500` and its IPL ROM at `0x06000000`. The IPL is not
    /// authenticated, since nothing boots it. Returns false without a
    /// cartridge, when a drive is already attached or once guest time has
    /// started.
    pub fn attach_disk_drive(&mut self, ipl: DiskDriveIpl) -> bool {
        if self.cartridge.is_none()
            || self.disk_drive.is_some()
            || self.cpu.time != crate::GuestTime::default()
        {
            return false;
        }
        self.disk_drive = Some(crate::disk_drive::DiskDrive::new(ipl));
        true
    }

    /// Insert `disk` into the attached 64DD, which then reports a disk
    /// present and changed. Returns false without a drive, or when a disk is
    /// already inserted.
    pub fn insert_disk(&mut self, disk: DiskImage) -> bool {
        self.disk_drive
            .as_mut()
            .is_some_and(|drive| drive.insert(disk))
    }

    /// Take the disk out of the attached 64DD, as pressing its eject button
    /// would, even while the guest is using it: see
    /// [`written_disk_image`](Self::written_disk_image) for what is
    /// returned. The drive then reports no disk until [`insert_disk`](Self::insert_disk).
    /// Returns `None` without a drive or a disk.
    pub fn eject_disk(&mut self) -> Option<(Vec<u8>, usize)> {
        self.disk_drive
            .as_mut()
            .and_then(crate::disk_drive::DiskDrive::eject)
    }

    /// Take the disk out of the attached 64DD as [`eject_disk`](Self::eject_disk)
    /// does, returning the inserted image unchanged and what the guest wrote
    /// to it, which [`insert_disk_with_writes`](Self::insert_disk_with_writes)
    /// can put back under the same disk identity.
    pub fn take_disk(&mut self) -> Option<(DiskImage, DiskWrites)> {
        self.disk_drive
            .as_mut()
            .and_then(crate::disk_drive::DiskDrive::take)
    }

    /// Insert `disk` as [`insert_disk`](Self::insert_disk) does, with
    /// `writes` as what the guest wrote to it before. Returns false without
    /// a drive, when a disk is already inserted, or when `writes` does not
    /// fit `disk`.
    pub fn insert_disk_with_writes(&mut self, disk: DiskImage, writes: DiskWrites) -> bool {
        self.disk_drive
            .as_mut()
            .is_some_and(|drive| drive.insert_with_writes(disk, writes))
    }

    /// What the guest wrote to the disk in the attached 64DD, if any.
    pub fn disk_writes(&self) -> Option<&DiskWrites> {
        self.disk_drive
            .as_ref()
            .and_then(crate::disk_drive::DiskDrive::writes)
    }

    /// Replace what the guest wrote to the inserted disk with `writes`, as
    /// a host does before the console runs to resume a disk written in an
    /// earlier session. The drive's status does not change. Returns false,
    /// changing nothing, once the console has run, without a disk, or when
    /// `writes` does not fit it.
    pub fn set_disk_writes(&mut self, writes: DiskWrites) -> bool {
        self.cpu.time == crate::GuestTime::default()
            && self
                .disk_drive
                .as_mut()
                .is_some_and(|drive| drive.set_writes(writes))
    }

    /// The disk in the attached 64DD, if any.
    pub fn disk_image(&self) -> Option<&DiskImage> {
        self.disk_drive
            .as_ref()
            .and_then(crate::disk_drive::DiskDrive::disk)
    }

    /// The disk in the attached 64DD as an NDD dump with what the guest
    /// wrote to it in place, and the number of blocks the guest wrote. The
    /// inserted image itself never changes.
    pub fn written_disk_image(&self) -> Option<(Vec<u8>, usize)> {
        self.disk_drive
            .as_ref()
            .and_then(crate::disk_drive::DiskDrive::written_disk)
    }

    /// The IPL of the attached 64DD, if the machine has one.
    pub fn disk_drive_ipl(&self) -> Option<&DiskDriveIpl> {
        self.disk_drive
            .as_ref()
            .map(crate::disk_drive::DiskDrive::ipl)
    }

    /// Authenticate the IPL3 against each supported CIC and enter it using the
    /// cartridge destination.
    ///
    /// Recognized PAL and PAL-M destinations select their respective handoffs.
    /// The default is NTSC, including homebrew images that permit any region.
    pub fn start_cartridge_ipl3(cartridge: CartridgeImage) -> Result<Self, Ipl3BootError> {
        Self::start_shared_cartridge_ipl3(Arc::new(cartridge), None, None, EepromMode::Timed)
    }

    /// Authenticate a cold IPL3 launch with caller-owned committed save bytes.
    ///
    /// The cartridge configuration must select a supported save device.
    /// Contents must match the selected capacity exactly. This restores
    /// storage while starting the device and pending operations in cold state.
    pub fn start_cartridge_ipl3_with_save(
        cartridge: CartridgeImage,
        contents: Box<[u8]>,
    ) -> Result<Self, Ipl3BootError> {
        Self::start_shared_cartridge_ipl3(
            Arc::new(cartridge),
            Some(contents),
            None,
            EepromMode::Timed,
        )
    }

    /// Authenticate a cold IPL3 launch with a Controller Pak in port 1.
    ///
    /// The optional cartridge save follows the normal cold-import rules.
    /// The initialized Pak reports its insertion on the first Info request.
    pub fn start_cartridge_ipl3_with_controller_pak(
        cartridge: CartridgeImage,
        save_contents: Option<Box<[u8]>>,
        controller_pak: Box<[u8; CONTROLLER_PAK_BYTES]>,
    ) -> Result<Self, Ipl3BootError> {
        Self::start_shared_cartridge_ipl3(
            Arc::new(cartridge),
            save_contents,
            Some(Accessory::ControllerPak(controller_pak)),
            EepromMode::Timed,
        )
    }

    /// Authenticate a cold IPL3 launch with a Rumble Pak in port 1.
    ///
    /// The optional cartridge save follows the normal cold-import rules. The
    /// motor starts stopped, and the Pak reports its insertion on the first
    /// Info request.
    pub fn start_cartridge_ipl3_with_rumble_pak(
        cartridge: CartridgeImage,
        save_contents: Option<Box<[u8]>>,
    ) -> Result<Self, Ipl3BootError> {
        Self::start_shared_cartridge_ipl3(
            Arc::new(cartridge),
            save_contents,
            Some(Accessory::RumblePak),
            EepromMode::Timed,
        )
    }

    /// Authenticate a cold IPL3 launch with a Transfer Pak in port 1,
    /// holding `game_boy` if any.
    ///
    /// The optional cartridge save follows the normal cold-import rules. The
    /// Pak starts unpowered, the Game Boy cartridge's mapper in its power-on
    /// state, and the Pak reports its insertion on the first Info request.
    pub fn start_cartridge_ipl3_with_transfer_pak(
        cartridge: CartridgeImage,
        save_contents: Option<Box<[u8]>>,
        game_boy: Option<crate::GameBoyCartridge>,
    ) -> Result<Self, Ipl3BootError> {
        Self::start_shared_cartridge_ipl3(
            Arc::new(cartridge),
            save_contents,
            Some(Accessory::TransferPak(game_boy)),
            EepromMode::Timed,
        )
    }

    /// Authenticate and cold-boot a shared, normalized cartridge image.
    /// Each machine starts with fresh devices. Optional committed save bytes
    /// must match the declared save board, and the accessory goes in port 1.
    /// Buffered writes require a homebrew EEPROM declaration.
    pub fn start_shared_cartridge_ipl3(
        cartridge: Arc<CartridgeImage>,
        save_contents: Option<Box<[u8]>>,
        accessory: Option<Accessory>,
        eeprom_mode: EepromMode,
    ) -> Result<Self, Ipl3BootError> {
        let cic = CartridgeCic::identify(&cartridge).ok_or(Ipl3BootError::ChecksumMismatch {
            actual: cartridge.ipl2_checksum(CIC_6102_7101_SEED),
        })?;
        Self::start_shared_ipl3_as(cic, cartridge, save_contents, accessory, eeprom_mode)
    }

    /// [`Self::start_shared_cartridge_ipl3`] for a host that also plays games
    /// with changed boot code. An IPL3 that no CIC authenticates starts as if
    /// a 6102, or a 7101 on a PAL console, had accepted it. A console would
    /// stop there. An IPL3 that a CIC authenticates starts as it always does.
    pub fn start_shared_cartridge_with_any_ipl3(
        cartridge: Arc<CartridgeImage>,
        save_contents: Option<Box<[u8]>>,
        accessory: Option<Accessory>,
        eeprom_mode: EepromMode,
    ) -> Result<Self, Ipl3BootError> {
        let cic = CartridgeCic::identify(&cartridge).unwrap_or(CartridgeCic::Nus6102);
        Self::start_shared_ipl3_as(cic, cartridge, save_contents, accessory, eeprom_mode)
    }

    fn start_shared_ipl3_as(
        cic: CartridgeCic,
        cartridge: Arc<CartridgeImage>,
        save_contents: Option<Box<[u8]>>,
        accessory: Option<Accessory>,
        eeprom_mode: EepromMode,
    ) -> Result<Self, Ipl3BootError> {
        let television_type = cartridge.boot_television().console();
        let mut machine =
            Self::start_ipl3_as(cartridge, cic, television_type, save_contents, eeprom_mode)?;
        machine.insert_port_one_accessory(accessory);
        Ok(machine)
    }

    fn insert_port_one_accessory(&mut self, accessory: Option<Accessory>) {
        let time = self.cpu.time;
        let si = self.cartridge_si.as_mut().expect("console SI");
        match accessory {
            Some(Accessory::ControllerPak(contents)) => si.attach_controller_pak(contents),
            Some(Accessory::RumblePak) => si.attach_rumble_pak(),
            Some(Accessory::TransferPak(game_boy)) => si.attach_transfer_pak(game_boy, time),
            Some(Accessory::BioSensor { beats_per_minute }) => {
                si.attach_bio_sensor(beats_per_minute, time)
            }
            Some(Accessory::SnapStation { step, photos_shown }) => {
                si.attach_snap_station(step, photos_shown)
            }
            None => {}
        }
    }

    /// Authenticate a 64DD IPL and cold-boot the console with the drive
    /// attached, no disk inserted and an empty cartridge slot.
    ///
    /// IPL2 takes the drive's CIC seed and boots from the IPL ROM at
    /// `0x06000000` instead of the cartridge: `s3` reports the 64DD as the
    /// boot device, and the PI Domain 1 timing comes from the IPL's first
    /// word, as in the
    /// [mupen64plus boot ROM HLE](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/src/device/pif/bootrom_hle.c).
    /// The drives are Japanese and American NTSC units. `accessory`, if any,
    /// is in port 1's controller as in [`Self::start_shared_cartridge_ipl3`].
    pub fn start_disk_drive_ipl3(
        ipl: DiskDriveIpl,
        accessory: Option<Accessory>,
    ) -> Result<Self, Ipl3BootError> {
        let cic = DiskDriveCic::identify(&ipl).ok_or(Ipl3BootError::DiskDriveChecksumMismatch {
            actual: ipl.ipl2_checksum(DiskDriveCic::Nus8303.seed()),
        })?;
        let mut machine = Self::start_authenticated_disk_drive_ipl3(ipl, cic);
        machine.insert_port_one_accessory(accessory);
        Ok(machine)
    }

    fn start_authenticated_disk_drive_ipl3(ipl: DiskDriveIpl, cic: DiskDriveCic) -> Self {
        let mut machine = Self::console_profile(None, IPL3_ENTRY, crate::Television::Ntsc, None);
        let boot = BootMedia {
            bootcode: &ipl.bytes()[..IPL3_ROM_END],
            seed: cic.seed(),
            television_type: crate::Television::Ntsc,
            disk_drive: true,
        };
        machine.hand_off_to_ipl3(boot, EepromMode::Timed, false);
        machine.disk_drive = Some(crate::disk_drive::DiskDrive::new(ipl));
        machine
    }

    /// Authenticate and enter the cartridge's IPL3 for a cold NTSC CIC-6102 boot.
    ///
    /// Guest time starts at the IPL2 handoff. This implements the checksum and
    /// handoff directly. Later RDRAM initialization still runs as guest code.
    pub fn start_ntsc_6102_ipl3(cartridge: CartridgeImage) -> Result<Self, Ipl3BootError> {
        Self::start_6102_7101_ipl3(cartridge, crate::Television::Ntsc, None)
    }

    /// Authenticate and enter the cartridge's IPL3 for a cold PAL CIC-7101 boot.
    ///
    /// The seed and IPL2 checksum match CIC-6102. Guest IPL3 sees the PAL
    /// television flag, and device execution continues on the reference profile.
    pub fn start_pal_7101_ipl3(cartridge: CartridgeImage) -> Result<Self, Ipl3BootError> {
        Self::start_6102_7101_ipl3(cartridge, crate::Television::Pal, None)
    }

    fn start_6102_7101_ipl3(
        cartridge: CartridgeImage,
        television_type: crate::Television,
        save_contents: Option<Box<[u8]>>,
    ) -> Result<Self, Ipl3BootError> {
        let actual = cartridge.ipl2_checksum(CIC_6102_7101_SEED);
        if actual != CIC_6102_7101_CHECKSUM {
            return Err(Ipl3BootError::ChecksumMismatch { actual });
        }
        Self::start_ipl3_as(
            Arc::new(cartridge),
            CartridgeCic::Nus6102,
            television_type,
            save_contents,
            EepromMode::Timed,
        )
    }

    /// Hand off to the cartridge's IPL3 as `cic` does once it accepts it. The
    /// caller has authenticated it, or chose to start it without that.
    fn start_ipl3_as(
        cartridge: Arc<CartridgeImage>,
        cic: CartridgeCic,
        television_type: crate::Television,
        save_contents: Option<Box<[u8]>>,
        eeprom_mode: EepromMode,
    ) -> Result<Self, Ipl3BootError> {
        if eeprom_mode == EepromMode::Buffered && !cartridge.supports_buffered_eeprom() {
            return Err(Ipl3BootError::BufferedEepromUnavailable);
        }
        if let Some(contents) = &save_contents {
            let save = cartridge
                .configured_save()
                .ok_or(Ipl3BootError::SaveNotDeclared)?;
            let expected = save.byte_count();
            let actual = contents.len();
            if actual != expected {
                return Err(Ipl3BootError::SaveSizeMismatch { expected, actual });
            }
        }

        let mut machine = Self::cartridge_profile(
            cartridge.clone(),
            IPL3_ENTRY,
            television_type,
            save_contents,
        );
        let boot = BootMedia {
            bootcode: &cartridge.bytes()[..IPL3_ROM_END],
            seed: cic.seed(),
            television_type,
            disk_drive: false,
        };
        machine.hand_off_to_ipl3(boot, eeprom_mode, cic == CartridgeCic::Nus6105);
        Ok(machine)
    }

    /// Leave the console as IPL2 does on entering IPL3 from `boot`.
    fn hand_off_to_ipl3(&mut self, boot: BootMedia<'_>, eeprom_mode: EepromMode, x105: bool) {
        self.vi.as_mut().expect("console VI").enter_cold_handoff();
        let si = self.cartridge_si.as_mut().expect("console SI");
        si.enter_cold_handoff(eeprom_mode);
        if x105 {
            si.attach_x105_challenge();
        }
        self.ri.as_mut().expect("console RI").enable_chip_routing();
        let rsp = self.rsp.as_mut().expect("console SP");
        let pi = self.pi.as_mut().expect("console PI");
        let cop0 = self.cop0.as_mut().expect("console CPU control");
        let rom = boot.bootcode;

        let timing = u32::from_be_bytes(rom[..4].try_into().expect("validated header"));
        pi.set_rom_timing(timing);
        for (index, word) in rom[IPL3_ROM_START..IPL3_ROM_END]
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
        {
            let address = PhysicalAddress(IPL3_DMEM_START + index as u32 * 4);
            assert!(rsp.write_local_word(address, u32::from_be_bytes(*word)));
        }
        for (index, &word) in IPL2_IMEM_RESIDUE.iter().enumerate() {
            let address = PhysicalAddress(IMEM_START + index as u32 * 4);
            assert!(rsp.write_local_word(address, word));
        }
        rsp.enable_cpu_clock();
        self.cpu_stall = Some(crate::cpu_stall::CpuStall::default());

        // IPL1 and IPL2 leave the CPU in the big-endian kernel profile
        // with CU0, CU1, FR and cached KSEG0 enabled.
        cop0.status = 0x3400_0000;
        cop0.config = (cop0.config & !7) | 3;
        // s3..s7 are the boot device (0 cartridge, 1 64DD), television
        // type, reset type, CIC seed and PIF version. The IPL1 stack points
        // into SP IMEM.
        self.cpu.gpr[19..24].copy_from_slice(&[
            u64::from(boot.disk_drive),
            boot.television_type as u64,
            0,
            u64::from(boot.seed),
            // MPAL IPL2 ORs 4 into the modeled PIF version bit.
            if boot.television_type == crate::Television::Mpal {
                5
            } else {
                1
            },
        ]);
        self.cpu.gpr[29] = 0xffff_ffff_a400_1ff0;
        // IPL2 runs from SP IMEM and enters IPL3 through t3, leaving its
        // return address in ra. The X105 IPL3 reads its own words through
        // t3 before anything sets it.
        self.cpu.gpr[11] = IPL3_ENTRY.0;
        self.cpu.gpr[31] = 0xffff_ffff_a400_1550;
    }
}

/// What IPL2 boots: the first 4 KiB of the cartridge ROM or 64DD IPL.
struct BootMedia<'a> {
    bootcode: &'a [u8],
    seed: u8,
    television_type: crate::Television,
    disk_drive: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Access, ControllerState, ExecutionExit, RunReport, RunRequest};

    mod code_capture;
    mod dirty_refill;
    mod dpc_reads;
    mod index_writeback;
    mod ksu;
    mod lwc1;
    mod rcp_reads;
    mod refill;
    mod refill_spill;
    mod sp_clocks;
    mod sp_dma_timing;
    mod sp_dmem_read;
    mod sp_read_phase;
    mod sp_status_command;
    mod store_buffer;
    mod store_busy;
    mod vi_handoff;
    mod vi_reads;

    const BOOT_JOYBUS_EXCHANGE: [u32; 21] = [
        0x3c08_a480, // lui t0, $a480, SI
        0x3c09_bfc0, // lui t1, $bfc0, PIF
        0x340a_0200, // ori t2, zero, $200
        0xad0a_0000, // sw t2, SI_DRAM_ADDR
        0x3c0b_1fc0, // lui t3, $1fc0
        0x356b_07c0, // ori t3, t3, $07c0
        0xad0b_0010, // sw t3, WR64B
        0x8d0c_0018, // poll: lw t4, SI_STATUS
        0x318c_0001, // andi t4, t4, DMA_BUSY
        0x1580_fffd, // bnez t4, poll
        0,
        0x8d22_07fc, // lw v0, PIF control word
        0xad00_0018, // acknowledge the WR64B
        0x340a_0280, // ori t2, zero, $280
        0xad0a_0000, // sw t2, SI_DRAM_ADDR
        0xad0b_0004, // sw t3, RD64B
        0,
        0x8d0c_0018, // poll RD64B before examining the response
        0x318c_0001,
        0x1580_fffd,
        0,
    ];

    fn handoff_with_probe(program: &[u32]) -> Machine {
        let image = include_bytes!("../tests/fixtures/libdragon-ipl3-compat.z64");
        let mut machine =
            Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(image.to_vec()).unwrap())
                .unwrap();
        install_probe(&mut machine, program);
        machine
    }

    #[test]
    fn cold_chip_remapping_preserves_contents_for_cpu_cache_and_dma() {
        // Each programmed ID selects a 2 MiB chip. Move the two IDs
        // through an unused slot so software never creates a duplicate.
        let setup = [
            0x3c08_a3f0, // t0 = chip ID 0 register bank
            0x3509_0800, // t1 = ID 2 register bank
            0x350a_1000, // t2 = ID 4 register bank
            0x3c0b_0800, // t3 = encoded ID 2
            0x3c0d_a000, // t5 = low logical 2 MiB
            0x35ad_0040,
            0x3c0e_a020, // t6 = next logical 2 MiB
            0x35ce_0040, // keep CPU and audio probes clear of the SI buffer
            0x3402_1122,
            0x3403_3344,
            0xada2_0000, // store $1122 to ID 0
            0xadc3_0000, // store $3344 to ID 2
            0x3c02_1000, // encoded ID 4
            0xad02_0004, // ID 0 -> 4
            0xad20_0004, // ID 2 -> 0
            0xad4b_0004, // ID 4 -> 2
        ];
        let readback = [
            0x8db0_0000, // lw s0 from ID 0, now $3344
            0x8dd1_0000, // lw s1 from ID 2, now $1122
            0x3c08_a404, // t0 = SP registers
            0xad00_0000, // SP_MEM_ADDR = DMEM 0
            0x3c02_0020, // v0 = physical address for ID 2
            0x3442_0040,
            0xad02_0004, // SP_DRAM_ADDR
            0xad00_0008, // SP_RD_LEN starts one beat
            0x3c08_a400, // t0 = SP DMEM
            0x8d12_0000, // lw s2, resulting DMA data
            0x3c08_8000, // t0 = cached logical ID 0
            0x3508_0040,
            0x8d13_0000, // lw s3, first cache fill
            0x3414_5566,
            0xad14_0000, // cached store to the remapped chip
            0x8db5_0000, // s5 still sees the old uncached value
            0xbd19_0000, // cache Hit Writeback D
            0x8db6_0000, // s6 sees the published writeback
            0x3c08_a460, // t0 = PI registers
            0x3c02_0020,
            0x3442_0048, // v0 = physical address in ID 2
            0xad02_0000, // PI_DRAM_ADDR
            0x3c02_1000, // v0 = cartridge header
            0xad02_0004, // PI_CART_ADDR
            0x3402_0007,
            0xad02_000c, // PI_WR_LEN, copy eight bytes
            0x8d02_0010, // lw v0, PI_STATUS
            0x3042_0001, // andi v0, v0, DMA_BUSY
            0x1440_fffd, // bnez v0, poll
            0,
            0x9dd7_0008, // lwu s7, PI result in remapped ID 2
            0x3c08_a450, // t0 = AI registers
            0x3402_0001,
            0xad02_0008, // AI_CONTROL
            0x3c02_0020, // v0 = physical address for ID 2
            0x3442_0040,
            0xad02_0000, // AI_DRAM_ADDR
            0x3402_0008,
            0xad02_0004, // AI_LEN, two stereo frames
            0x3c08_a480, // t0 = SI registers
            0x3c0a_001f,
            0x354a_ffe0, // t2 = buffer straddling IDs 0 and 2
            0xad0a_0000, // SI_DRAM_ADDR
            0x3c0b_1fc0,
            0x356b_07c0, // t3 = PIF RAM
            0xad0b_0010, // WR64B
            0x8d0c_0018, // poll: lw t4, SI_STATUS
            0x318c_0001, // andi t4, t4, DMA_BUSY
            0x1580_fffd, // bnez t4, poll
            0,
            0xad00_0018, // acknowledge SI
            0xadc0_ffcc, // clear the second chip's marker in RDRAM after WR64B
            0xad0a_0000, // SI_DRAM_ADDR
            0xad0b_0004, // RD64B
            0x8d0c_0018, // wait for publication on both chips
            0x318c_0001,
            0x1580_fffd,
            0,
        ];
        let image = include_bytes!("../tests/fixtures/libdragon-ipl3-compat.z64");
        let mut machine =
            Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(image.to_vec()).unwrap())
                .unwrap();
        write_dmem_probe(&mut machine, &[setup.as_slice(), &readback].concat());
        // Prepare the digital chip-register bus independently from the
        // unqualified analog calibration.
        prepare_probe_rdram(&mut machine);
        assert_eq!(
            run_probe(&mut machine, setup.len() as u64).exit,
            ExecutionExit::BudgetExhausted
        );
        let mut frame = [0; 64];
        frame[..8].copy_from_slice(&[1, 4, 1, 0, 0, 0, 0, 0xfe]);
        frame[45] = 0x6d;
        frame[63] = 9;
        for (index, byte) in frame.into_iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(0x001f_ffe0 + index as u32), byte)
                .unwrap();
        }
        assert!(machine.set_controller(ControllerState {
            buttons: 0x1234,
            x: -28,
            y: 98,
        }));
        let snapshot = machine.snapshot();
        let mut digest = None;
        for _ in 0..2 {
            finish_polling_probe(&mut machine, setup.len() + readback.len());
            let cpu = machine.observe_cpu();
            for (register, value) in [
                (16, 0x3344),
                (17, 0x1122),
                (18, 0x1122),
                (19, 0x3344),
                (21, 0x3344),
                (22, 0x5566),
                (23, 0x8037_1240),
            ] {
                assert_eq!(cpu.register(register), Some(value), "r{register}");
            }
            assert_eq!(
                machine.audio_samples().unwrap().samples,
                [[0, 0x1122], [0, 0]]
            );
            assert_eq!(
                machine.observe_bytes(PhysicalAddress(0x001f_ffe3), 4),
                Some(&[0x12, 0x34, 228, 98][..])
            );
            assert_eq!(
                machine.observe_bytes(PhysicalAddress(0x0020_000d), 1),
                Some(&[0x6d][..])
            );
            assert_eq!(
                machine.observe_bytes(PhysicalAddress(0x0020_001f), 1),
                Some(&[0][..])
            );
            let end = machine.state_digest();
            assert_eq!(*digest.get_or_insert(end), end);
            machine.restore(&snapshot);
        }
    }

    #[test]
    fn cold_linked_cache_hits_survive_chip_remapping() {
        let program = [
            0x3c08_a000, // t0 = uncached logical ID 0
            0x3c09_8000, // t1 = cached logical ID 0
            0x3402_1357,
            0xad02_0080, // initial value in chip 0
            0x8d23_0080, // fill a cached line
            0x3c0a_a3f0, // t2 = chip ID 0 register bank
            0x3c0b_1000, // t3 = encoded ID 4
            0xad4b_0004, // move chip ID 0 to ID 4
            0x8d24_0080, // the cached value is still a hit
            0xc125_0080, // LL hits the same line
            0x3406_2468,
            0xe126_0080, // SC updates that line
            0x8d27_0080, // observe the conditional store
            0xd12b_0080, // LLD sees the word and the adjacent zero word
            0x356b_abcd,
            0xf12b_0080, // SCD updates the same cached doubleword
            0xdd29_0080,
            0x8d02_0080, // the old chip ID no longer answers, so this reads zero
        ];
        let mut machine = handoff_with_probe(&program);
        prepare_probe_rdram(&mut machine);
        assert_eq!(run_probe(&mut machine, 9).retired, 9);
        assert_eq!(machine.observe_cpu().register(4), Some(0x1357));
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(0x0040_0080), 4),
            Some(&[0, 0, 0x13, 0x57][..])
        );
        let snapshot = machine.snapshot();
        let mut digest = None;
        for _ in 0..2 {
            assert_eq!(
                run_probe(&mut machine, 9),
                RunReport {
                    exit: ExecutionExit::BudgetExhausted,
                    retired: 9,
                }
            );
            let cpu = machine.observe_cpu();
            assert_eq!(cpu.register(2), Some(0));
            assert_eq!(cpu.register(5), Some(0x1357));
            assert_eq!(cpu.register(6), Some(1));
            assert_eq!(cpu.register(7), Some(0x2468));
            assert_eq!(cpu.register(11), Some(1));
            assert_eq!(cpu.register(9), Some(0x2468_0000_abcd));
            let end = machine.state_digest();
            assert_eq!(*digest.get_or_insert(end), end);
            machine.restore(&snapshot);
        }
    }

    #[test]
    fn cold_accesses_where_no_chip_answers_read_zero_and_drop_writes() {
        // Retail IPL3 finds the end of memory by test-writing the next
        // module slot and reading it back. On the two-chip profile, the
        // third 2 MiB slot at physical 0x0040_0000 has no device.
        let program = [
            0x3c08_a040, // t0 = uncached physical 0x0040_0000
            0x3c09_a000, // t1 = chip ID 0
            0x3c0a_a020, // t2 = chip ID 2
            0x2402_ffff, // v0 = -1
            0xad22_0000, // mark chip 0
            0xad42_0000, // mark chip 2
            0xad02_0004, // sw to the absent slot is ignored
            0xad02_0000,
            0xa102_0009, // sb is ignored
            0xfd02_0010, // sd is ignored
            0x8d03_0004, // lw v1 reads zero
            0x8104_0009, // lb a0 reads zero
            0xdd05_0010, // ld a1 reads zero
            0x3c0b_a3f0, // t3 = last word below the chip-register aperture
            0x8d66_fffc, // lw a2 reads zero
            0xad62_fffc, // sw is ignored
            0x3c0c_8040, // t4 = cached physical 0x0040_0000
            0x8d87_0000, // lw a3: the line fill from no device reads zero
            0xad82_0004, // the store dirties the cached line
            0x8d88_0004, // lw t0 hits the stored word
            0xbd95_0000, // cache Hit Writeback Invalidate D: writeback is discarded
            0x8d89_0004, // lw t1 refills zero
            0xbd8d_0000, // Create Dirty Exclusive for no device stays uncovered
        ];
        // Before the RI selects the chip bus, memory space is not qualified,
        // whether or not a chip will later answer the address.
        for upper in [0x3c08_a000, 0x3c08_a040] {
            let image = include_bytes!("../tests/fixtures/libdragon-ipl3-compat.z64");
            let mut cold =
                Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(image.to_vec()).unwrap())
                    .unwrap();
            write_dmem_probe(&mut cold, &[upper, 0x8d03_0004]);
            assert_eq!(
                run_probe(&mut cold, 2).exit,
                ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(0xffff_ffff_0000_0004 | u64::from(upper << 16)),
                    access: Access::Load,
                }
            );
        }

        let mut machine = handoff_with_probe(&program);
        let snapshot = machine.snapshot();
        let mut digest = None;
        for _ in 0..2 {
            assert_eq!(
                run_probe(&mut machine, program.len() as u64),
                RunReport {
                    exit: ExecutionExit::UnsupportedAddress {
                        address: VirtualAddress(0xffff_ffff_8040_0000),
                        access: Access::Store,
                    },
                    retired: program.len() as u64 - 1,
                }
            );
            let cpu = machine.observe_cpu();
            for register in [3, 4, 5, 6, 7, 9] {
                assert_eq!(cpu.register(register), Some(0), "r{register}");
            }
            assert_eq!(cpu.register(8), Some(0xffff_ffff_ffff_ffff));
            // Neither installed chip aliases the absent slot.
            for chip in [0, 0x0020_0000] {
                assert_eq!(
                    machine.observe_bytes(PhysicalAddress(chip), 0x18),
                    Some(&[[0xff; 4].as_slice(), &[0; 0x14]].concat()[..])
                );
            }
            let end = machine.state_digest();
            assert_eq!(*digest.get_or_insert(end), end);
            machine.restore(&snapshot);
        }
    }

    #[test]
    fn missing_ack_survives_reads_and_restore_until_any_error_write() {
        // N64brew RDRAM Interface r5302, RI_ERROR and RI_CURRENT_LOAD.
        // Even a zero write clears Ack. Reading the complete error word
        // would also need UnexpectedNAck and OverRangeError.
        for engine in [crate::Engine::Exact, crate::Engine::Fast] {
            for clear in [0xad20_0018u32, 0xad22_0018] {
                // sw zero/v0, RI_ERROR(t1)
                let program = [
                    0x3c08_a040,
                    0x8d03_0000, // probe absent slot
                    0x3c09_a470,
                    0x8d22_0008, // read CURRENT_LOAD
                    0x8d23_0028, // read again via mirror
                    clear,
                    0x8d24_0008,
                    0x8d25_0018, // lw a1, RI_ERROR(t1)
                ];
                let mut machine = handoff_with_probe(&[]);
                // Run above the exception vectors so Fast can take over.
                machine.cpu.pc = VirtualAddress(CACHED_CODE + 0x1000);
                for (word, bytes) in program
                    .iter()
                    .zip(machine.ram[0x1000..].as_chunks_mut::<4>().0)
                {
                    bytes.copy_from_slice(&word.to_be_bytes());
                }
                machine.set_engine(engine);
                assert_eq!(run_probe(&mut machine, 4).retired, 4);
                assert_eq!(machine.engine(), engine);
                let snapshot = machine.snapshot();
                let mut end = None;
                for _ in 0..2 {
                    assert_eq!(
                        run_probe(&mut machine, 4),
                        RunReport {
                            retired: 3,
                            exit: ExecutionExit::UnsupportedAddress {
                                address: VirtualAddress(0xffff_ffff_a470_0018),
                                access: Access::Load,
                            },
                        }
                    );
                    let cpu = machine.observe_cpu();
                    assert_eq!(cpu.register(2), Some(0x1f));
                    assert_eq!(cpu.register(3), Some(0x1f));
                    assert_eq!(cpu.register(4), Some(0x1e));
                    let result = (machine.cpu.time, machine.state_digest());
                    assert_eq!(*end.get_or_insert(result), result);
                    machine.restore(&snapshot);
                }
            }
        }
    }

    #[test]
    fn pi_dma_past_installed_rdram_drops_its_tail_and_completes() {
        // 256 bytes across the end of the fixture's 4 MiB: 128 land, 128 meet
        // no chip.
        const END: usize = 0x0040_0000;
        const START: usize = END - 0x80;
        const SOURCE: usize = 0x40;
        const PI_STATUS: PhysicalAddress = PhysicalAddress(0x0460_0010);
        let image = include_bytes!("../tests/fixtures/libdragon-ipl3-compat.z64");
        let transfer = |dram: usize, cart: u32, length_register: u32| {
            let mut machine = stall_probe(
                UNCACHED_CODE,
                &[
                    0xad2c_0000,                   // sw t4, PI_DRAM_ADDR
                    0xad2a_0004,                   // sw t2, PI_CART_ADDR
                    0xad2b_0000 | length_register, // sw t3, PI_RD_LEN or PI_WR_LEN
                    0x1000_ffff,                   // b .
                    0,
                ],
            );
            machine.cpu.gpr[9] = 0xffff_ffff_a460_0000;
            machine.cpu.gpr[10] = u64::from(cart);
            machine.cpu.gpr[11] = 0xff;
            machine.cpu.gpr[12] = dram as u64;
            machine.ram[START..END].fill(0xa5);
            assert_eq!(run_probe(&mut machine, 3).retired, 3);
            machine
        };
        let finish = |machine: &mut Machine| {
            let start = machine.cpu.time.ticks();
            while !machine.pi.as_ref().unwrap().dma_idle() {
                assert_eq!(run_probe(machine, 1).retired, 1);
            }
            let status = machine.pi.as_ref().unwrap().read_word(PI_STATUS);
            assert_eq!(status, Some(8)); // interrupt, idle, no error
            machine.cpu.time.ticks() - start
        };

        let mut machine = transfer(START, 0x1000_0000 + SOURCE as u32, 0xc);
        let mut replay = Machine::new(VirtualAddress(0));
        // Stop between the two buffers, so the replay starts at the absent chip.
        while machine.ram[START] == 0xa5 && machine.ram[END - 1] == 0xa5 {
            assert_eq!(run_probe(&mut machine, 1).retired, 1);
        }
        assert!(!machine.pi.as_ref().unwrap().dma_idle());
        replay.restore(&machine.snapshot());
        for candidate in [&mut machine, &mut replay] {
            finish(candidate);
            assert_eq!(
                candidate.ram[START..END],
                image[SOURCE..SOURCE + 0x80],
                "the answered half lands"
            );
            let pi = candidate.pi.as_ref().unwrap();
            let cursor = pi.read_word(PhysicalAddress(0x0460_0000));
            assert_eq!(cursor, Some(END as u32 + 0x80));
        }
        assert_eq!(machine.state_digest(), replay.state_digest());
        // A transfer that starts past installed memory changes no byte and
        // takes as long as one of the same shape inside it.
        let mut outside = transfer(END, 0x1000_0000 + SOURCE as u32, 0xc);
        let before = outside.ram.clone();
        let absent = finish(&mut outside);
        assert!(outside.ram == before);
        let present = finish(&mut transfer(END - 0x100, 0x1000_0000 + SOURCE as u32, 0xc));
        assert_eq!(absent, present);

        // An outbound transfer latches its last halfword on the PI bus: zero.
        let mut outbound = transfer(START, 0x1800_0000, 8);
        finish(&mut outbound);
        let latch = outbound
            .pi
            .as_ref()
            .unwrap()
            .read_word(PhysicalAddress(0x0460_0034));
        assert_eq!(latch, Some(0));

        // The 24-bit address must not run out, and a refusal starts nothing.
        for (dram, served) in [(0x00ff_fef8, true), (0x00ff_ff00, false)] {
            let mut machine = stall_probe(UNCACHED_CODE, &[0xad2c_0000, 0xad2a_0004, 0xad2b_000c]);
            machine.cpu.gpr[9] = 0xffff_ffff_a460_0000;
            machine.cpu.gpr[10] = 0x1000_0040;
            machine.cpu.gpr[11] = 0xff;
            machine.cpu.gpr[12] = dram;
            assert_eq!(run_probe(&mut machine, 2).retired, 2);
            let report = run_probe(&mut machine, 1);
            assert_eq!(machine.pi.as_ref().unwrap().dma_idle(), !served);
            if served {
                assert_eq!(report.retired, 1);
            } else {
                assert_eq!(
                    report,
                    RunReport {
                        exit: ExecutionExit::UnsupportedAddress {
                            address: VirtualAddress(0xffff_ffff_a460_000c),
                            access: Access::Store,
                        },
                        retired: 0,
                    }
                );
            }
        }
    }

    #[test]
    fn cold_unanswered_access_boundaries_stay_explicit() {
        const ABSENT: u32 = 0x3c08_a040; // t0 = uncached physical 0x0040_0000
        const LOAD: u32 = 0x8d03_0004; // lw v1, 4(t0)
        const STORE: u32 = 0xad02_0004; // sw v0, 4(t0)
        const RI: u32 = 0x3c09_a470; // t1 = RI registers
        const CURRENT_LOAD: u32 = 0x8d22_0008; // lw v0, RI_CURRENT_LOAD
        let unsupported = |address: u64, access| ExecutionExit::UnsupportedAddress {
            address: VirtualAddress(address),
            access,
        };

        // https://n64brew.dev/wiki/RDRAM_Interface?oldid=5302
        // RI_CURRENT_LOAD mirrors STOP_R and TSEL[0] (both set in this
        // probe), two high bits at 2:1 and RI_ERROR.MissingAck at bit 0.
        let mut machine = handoff_with_probe(&[RI, CURRENT_LOAD]);
        assert_eq!(
            run_probe(&mut machine, 2).exit,
            ExecutionExit::BudgetExhausted
        );
        assert_eq!(machine.observe_cpu().register(2), Some(0x1e));
        // lb v1, 4(t0) and lwl v1, 4(t0) take the narrow and merge paths.
        for access in [LOAD, STORE, 0x8103_0004, 0x8903_0004] {
            let mut machine = handoff_with_probe(&[ABSENT, access, RI, CURRENT_LOAD]);
            assert_eq!(
                run_probe(&mut machine, 4),
                RunReport {
                    exit: ExecutionExit::BudgetExhausted,
                    retired: 4,
                }
            );
            assert_eq!(machine.observe_cpu().register(2), Some(0x1f));
        }
        // The same aligned RI word supplies the low byte and a full LWR.
        // A byte store also drives a word and clears Ack regardless of data.
        let mut machine = handoff_with_probe(&[
            ABSENT,
            LOAD,
            RI,
            0x9124_000b, // lbu a0, 11(t1)
            0x9925_000b, // lwr a1, 11(t1)
            0xa120_001b, // sb zero, 27(t1)
            CURRENT_LOAD,
        ]);
        assert_eq!(run_probe(&mut machine, 7).retired, 7);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(4), Some(0x1f));
        assert_eq!(cpu.register(5), Some(0x1f));
        assert_eq!(cpu.register(2), Some(0x1e));

        // Recording the unanswered access is part of the guest state. The
        // same zero byte load differs only by it once t0 is overwritten.
        // Use LB here because an installed word and a missing word now
        // have different service times.
        let byte_load = 0x8103_0004;
        let mut recorded = handoff_with_probe(&[byte_load, ABSENT]);
        let mut skipped = handoff_with_probe(&[byte_load, ABSENT]);
        recorded.cpu.gpr[8] = 0xffff_ffff_a040_0000;
        skipped.cpu.gpr[8] = 0xffff_ffff_a000_0000;
        for machine in [&mut recorded, &mut skipped] {
            assert_eq!(run_probe(machine, 2).exit, ExecutionExit::BudgetExhausted);
        }
        assert_eq!(recorded.observe_cpu(), skipped.observe_cpu());
        assert_ne!(recorded.state_digest(), skipped.state_digest());

        // A cached fill from no device, or a writeback after the line's chip
        // moved away, is unanswered too.
        let fill = [0x3c0c_8040, 0x8d87_0000, 0x3c0e_a470, 0x8dc2_0008];
        let writeback = [
            0x3c09_8000, // t1 = cached chip ID 0
            0x3402_1357,
            0xad22_0080, // dirty a line of chip 0
            0x3c0a_a3f0, // t2 = chip ID 0 register bank
            0x3c0b_1000, // t3 = encoded ID 4
            0xad4b_0004, // move chip ID 0 to ID 4
            0xbd39_0080, // cache Hit Writeback D: no chip answers
            0x3c0e_a470, // t6 = RI registers
            0x8dc2_0008, // lw v0, RI_CURRENT_LOAD
        ];
        // The same moved-chip line written back by eviction on a fill from
        // chip 2, by Create Dirty Exclusive there, or by Index Writeback.
        let moved = &writeback[..6];
        let ri_read = &writeback[7..];
        let chip_2 = 0x3c0c_8020; // t4 = cached chip ID 2, same cache index
        let victims = [
            [chip_2, 0x8d84_0080], // lw a0 fills from chip 2
            [chip_2, 0xbd8d_0080], // cache Create Dirty Exclusive D
            [chip_2, 0xbd21_0080], // cache Index Writeback Invalidate D
        ]
        .map(|victim| [moved, &victim, ri_read].concat());
        for program in [&fill[..], &writeback, &victims[0], &victims[1], &victims[2]] {
            let mut machine = handoff_with_probe(program);
            let length = program.len() as u64;
            assert_eq!(
                run_probe(&mut machine, length),
                RunReport {
                    exit: ExecutionExit::BudgetExhausted,
                    retired: length,
                }
            );
            assert_eq!(machine.observe_cpu().register(2), Some(0x1f));
        }
        // Without the move, the same writeback is answered.
        let mut answered = writeback;
        answered[5] = 0;
        let mut machine = handoff_with_probe(&answered);
        assert_eq!(
            run_probe(&mut machine, answered.len() as u64).exit,
            ExecutionExit::BudgetExhausted
        );
        assert_eq!(machine.observe_cpu().register(2), Some(0x1e));

        // MI Repeat and Upper modes do not extend to unanswered space.
        for mode in [0x010f, 0x2000] {
            for (access, kind) in [(LOAD, Access::Load), (STORE, Access::Store)] {
                let program = [
                    0x3c0b_a430,        // t3 = MI_MODE
                    0x3402_0000 | mode, // v0 = mode command
                    0xad62_0000,        // sw v0, MI_MODE
                    ABSENT,
                    access,
                ];
                let mut machine = handoff_with_probe(&program);
                assert_eq!(
                    run_probe(&mut machine, 5),
                    RunReport {
                        exit: unsupported(0xffff_ffff_a040_0004, kind),
                        retired: 4,
                    }
                );
                assert_eq!(machine.observe_cpu().register(3), Some(0));
            }
        }
        // Nor do cached misses with a dirty victim while Repeat is armed.
        for (access, kind) in [(LOAD, Access::Load), (STORE, Access::Store)] {
            let program = [
                0x3c09_8000, // t1 = cached chip ID 0
                0xad22_0000, // dirty the line at index 0
                0x3c0b_a430, // t3 = MI_MODE
                0x3402_010f,
                0xad62_0000, // arm Repeat
                0x3c08_8040, // t0 = cached physical 0x0040_0000
                access,
            ];
            let mut machine = handoff_with_probe(&program);
            assert_eq!(run_probe(&mut machine, 6).retired, 6);
            assert_eq!(
                run_probe(&mut machine, 1),
                RunReport {
                    exit: unsupported(0xffff_ffff_8040_0004, kind),
                    retired: 0,
                }
            );
            // A writeback of the dirty line would have used Repeat up.
            assert_eq!(machine.mi.as_ref().unwrap().repeat_length(), Some(16));
        }
    }

    #[test]
    fn cold_current_changes_bus_reads_without_changing_stored_chip_data() {
        let program = [
            0x3c08_a3f0, // t0 = chip 0 register bank
            0x3c09_a000, // t1 = chip 0 data
            0x3c0a_a020, // t2 = chip 2 data
            0x3c0b_a430, // t3 = MI_MODE
            0x3c02_abcd,
            0x3442_53e7,
            0xad22_0080, // store identical data to both chips
            0xad42_0080,
            0x3c0c_02c0,
            0x358c_c0c0, // DeviceEnable and manual CCI=0
            0xad0c_000c, // weak current at chip 0 only
            0x9d30_0080, // s0 reads no set bits from the weak chip
            0x9d51_0080, // s1 reads unchanged data from chip 2
            0x3c0d_8000, // cached alias of chip 0
            0x9db2_0080, // s2 fills the cache from the weak response
            0x340c_2000, // MI_MODE Set Upper
            0xad6c_0000,
            0x9d13_000c, // s3 = manual Mode readback
            0x3c0c_8200, // DeviceEnable and automatic CCI=63
            0xad0c_000c,
            0x9d14_000c, // s4 = automatic Mode readback
            0x340c_1000, // MI_MODE Clear Upper
            0xad6c_0000,
            0x9d35_0080, // s5 sees the original word at stable current
            0x9db6_0080, // s6 sees the earlier weak cached response
            0x3c0c_02c0,
            0x358c_8000, // DeviceEnable and manual CCI=11
            0xad0c_000c,
            0x9d30_0080, // independently sampled intermediate reads
            0x9d31_0080,
            0x9d32_0080,
        ];
        let mut machine = handoff_with_probe(&program);
        let low = run_probe(&mut machine, 15);
        assert_eq!(low.exit, ExecutionExit::BudgetExhausted);
        assert_eq!(low.retired, 15);
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(16), Some(0));
        assert_eq!(cpu.register(17), Some(0xabcd_53e7));
        assert_eq!(cpu.register(18), Some(0));
        assert_eq!(
            machine.observe_word(PhysicalAddress(0x80)),
            Some(0xabcd_53e7)
        );
        let snapshot = machine.snapshot();
        let mut digest = None;
        for _ in 0..2 {
            let result = run_probe(&mut machine, 16);
            assert_eq!(result.exit, ExecutionExit::BudgetExhausted);
            assert_eq!(result.retired, 16);
            let cpu = machine.observe_cpu();
            assert_eq!(cpu.register(19), Some(0xc200_0000));
            assert_eq!(cpu.register(20), Some(0x42c0_c0c0));
            assert_eq!(cpu.register(21), Some(0xabcd_53e7));
            assert_eq!(cpu.register(22), Some(0));
            let samples = [16, 17, 18].map(|register| cpu.register(register).unwrap());
            assert!(samples.iter().all(|sample| sample & !0xabcd_53e7 == 0));
            assert!(
                samples
                    .iter()
                    .any(|&sample| sample != 0 && sample != 0xabcd_53e7)
            );
            assert!(samples.windows(2).any(|pair| pair[0] != pair[1]));
            let end = machine.state_digest();
            assert_eq!(*digest.get_or_insert(end), end);
            machine.restore(&snapshot);
        }
    }

    #[test]
    fn authenticated_ipl3_loads_and_executes_a_cartridge_payload() {
        // Libdragon's compatibility IPL3 copies the flat binary at ROM
        // $1000 to the header entry, with length from header offset $10.
        // Neither this header field nor the payload changes authenticated IPL3.
        let mut image = include_bytes!("../tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
        let payload: Vec<_> = [
            0x3c08_a000u32, // lui t0, $a000
            0x2402_2468,    // addiu v0, zero, $2468
            0xad02_2000,    // sw v0, $2000(t0)
            0,
        ]
        .into_iter()
        .flat_map(u32::to_be_bytes)
        .collect();
        image[0x10..0x14].copy_from_slice(&(payload.len() as u32).to_be_bytes());
        image.extend_from_slice(&payload);
        let mut machine =
            Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(image).unwrap()).unwrap();
        // The copied stage has completed PI DMA and is about to write MI_INTR.
        let result = machine.run(RunRequest {
            stop_at: Some(VirtualAddress(0xffff_ffff_803f_ffc4)),
            instruction_budget: 2_000_000,
            event_at: None,
        });
        assert_eq!(result.exit, ExecutionExit::ReachedPc);
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(0x400), payload.len()),
            Some(payload.as_slice())
        );
        assert_eq!(
            machine.observe_word(PhysicalAddress(0x318)),
            Some(4 * 1024 * 1024)
        );
        let checkpoint = machine.observe_cpu();
        let snapshot = machine.snapshot();
        let mut digest = None;
        for _ in 0..2 {
            machine.restore(&snapshot);
            assert_eq!(machine.observe_cpu(), checkpoint);
            assert_eq!(machine.observe_word(PhysicalAddress(0x2000)), Some(0));
            let result = machine.run(RunRequest {
                stop_at: Some(VirtualAddress(0xffff_ffff_8000_040c)),
                instruction_budget: 2_000_000,
                event_at: None,
            });
            assert_eq!(result.exit, ExecutionExit::ReachedPc);
            assert!(result.retired > 0);
            assert_eq!(machine.observe_word(PhysicalAddress(0x2000)), Some(0x2468));
            let end = machine.state_digest();
            assert_eq!(*digest.get_or_insert(end), end);
        }
    }

    #[test]
    fn cold_cartridge_cpu_advances_the_rsp_at_the_nominal_clock_after_release() {
        // RSP clock is 62.5 MHz and CPU PClock is 93.75 MHz. With one
        // nominal PClock per reference CPU retirement, ticks land at
        // retirements 2 and 3 of every group of three. The CPU word access
        // sees state before the devices advance for that retirement.
        let program = [
            0x3c08_a404, // t0 = SP_STATUS
            0x3c09_a400, // t1 = SP DMEM
            0x3c0a_a408, // t2 = SP_PC
            0x240b_0101, // enable BREAK IRQ and release HALT
            0xad0b_0010, // CPU #5, RSP ADDIU at this boundary
            0x8d04_0010, // CPU #6, read running status, then RSP stores
            0x8d05_0010, // CPU #7, read running status, no RSP tick
            0x8d06_0010, // CPU #8, read running status, then RSP BREAK
            0x8d07_0010, // CPU #9, read HALT | BROKE | INTR_BREAK
            0x8d28_0000, // resulting SP DMEM word
            0x8d49_0000, // resulting SP PC
            0x3c0b_a430,
            0x8d6c_0008, // MI SP pending
        ];
        let mut machine = cpu_rsp_probe(&program, &[0x2401_0055, 0xac01_0000, 0x0000_000d]);
        assert_eq!(
            run_probe(&mut machine, 7),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 7
            }
        );
        let snapshot = machine.snapshot();
        let mut terminal = None;
        for _ in 0..2 {
            let retired = (program.len() - 7) as u64;
            assert_eq!(
                run_probe(&mut machine, retired),
                RunReport {
                    exit: ExecutionExit::BudgetExhausted,
                    retired
                }
            );
            let cpu = machine.observe_cpu();
            for (reg, value) in [
                (4, 0x40),
                (5, 0x40),
                (6, 0x40),
                (7, 0x43),
                (8, 0x55),
                (9, 12),
                (12, 1),
            ] {
                assert_eq!(cpu.register(reg), Some(value), "r{reg}");
            }
            let end = machine.state_digest();
            assert_eq!(*terminal.get_or_insert(end), end);
            machine = Machine::new(VirtualAddress(0));
            machine.restore(&snapshot);
        }
    }

    #[test]
    fn a_dependent_rsp_move_waits_for_a_late_load_result() {
        // The RSP loads at tick #8, then interlocks for the ticks at #9 and
        // #11 before its dependent MTC0 issues at #12. A CPU read at a tick
        // precedes that tick's issue, so signal 0 first shows at #13.
        let program = [
            0x3c08_a404, // t0 = SP_STATUS
            0x3c09_a400, // t1 = SP DMEM
            0x240a_0400, // t2 = set signal 0
            0xad2a_0000, // CPU #4, DMEM word 0 while halted
            0x240b_0001, // t3 = clear HALT
            0,
            0,
            0xad0b_0010, // CPU #8, release; RSP LW $1, 0($0)
            0x8d04_0010, // CPU #9, interlock
            0x8d05_0010, // CPU #10, no RSP tick
            0x8d06_0010, // CPU #11, interlock
            0x8d07_0010, // CPU #12, then RSP MTC0 $1, SP_STATUS
            0x8d10_0010, // CPU #13
        ];
        let rsp = [0x8c01_0000, 0x4081_2000, 0x0000_000d];
        let mut machine = cpu_rsp_probe(&program, &rsp);
        // Snapshot inside the interlock; a restore must finish it the same way.
        assert_eq!(run_probe(&mut machine, 9).retired, 9);
        let snapshot = machine.snapshot();
        let mut restored = Machine::new(VirtualAddress(0));
        restored.restore(&snapshot);
        let remaining = program.len() as u64 - 9;
        let mut digest = None;
        for machine in [&mut machine, &mut restored] {
            assert_eq!(run_probe(machine, remaining).retired, remaining);
            let cpu = machine.observe_cpu();
            for register in 4..=7 {
                assert_eq!(cpu.register(register), Some(0), "r{register}");
            }
            assert_eq!(cpu.register(16), Some(0x80), "signal 0 set");
            let end = machine.state_digest();
            assert_eq!(*digest.get_or_insert(end), end);
        }
    }

    #[test]
    fn cpu_sp_memory_accesses_land_before_the_same_ticks_rsp_issue() {
        // Ticks fall on retirements 8, 9, 11, 12, 14 and 15 after the release.
        // At retirement 9 the CPU stores the DMEM word the RSP loads; at 11
        // it replaces the IMEM word the RSP fetches next. That store reads
        // the loaded register, so it interlocks at 11 and 12 and issues at
        // 14; BREAK follows at 15. Both CPU effects show.
        let program = [
            0x3c08_a404, // t0 = SP_STATUS
            0x3c09_a400, // t1 = SP DMEM
            0x240a_0077, // t2 = 0x77
            0x3c0c_ac01, // t4 = sw $1, 8($0)
            0x358c_0008,
            0x240b_0001, // t3 = clear HALT
            0,
            0xad0b_0010, // CPU #8, release; RSP NOP
            0xad2a_0000, // CPU #9, DMEM word 0, then RSP LW $1, 0($0)
            0,           // CPU #10, no RSP tick
            0xad2c_1008, // CPU #11, IMEM word 8, then RSP fetches it
            0,           // CPU #12, interlock
            0,           // CPU #13, no RSP tick
            0,           // CPU #14, then RSP SW $1, 8($0)
            0x8d24_0008, // CPU #15, a0 = DMEM word 8, then RSP BREAK
            0x8d05_0010, // CPU #16, a1 = SP_STATUS
        ];
        let rsp = [0, 0x8c01_0000, 0x0000_000d, 0x0000_000d];
        let mut machine = cpu_rsp_probe(&program, &rsp);
        let retired = program.len() as u64;
        assert_eq!(
            run_probe(&mut machine, retired),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired
            }
        );
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(4), Some(0x77));
        assert_eq!(cpu.register(5), Some(0x3), "halted and broke");
    }

    #[test]
    fn unsupported_rsp_tick_retries_without_retiring_the_cpu_again() {
        let program = [
            0x3c08_a404, // t0 = SP_STATUS
            0x2409_0001, // clear HALT
            0xad09_0010, // CPU #3, RSP ADDIU at this boundary
            0,
            0x2404_1234, // CPU #5, next RSP instruction is unsupported
            0x2404_5678, // must wait for the pending RSP tick
        ];
        let mut machine = cpu_rsp_probe(&program, &[0x2401_0055, 0xffff_ffff]);
        assert_eq!(
            run_probe(&mut machine, 4).exit,
            ExecutionExit::BudgetExhausted
        );
        let next_pc = VirtualAddress(0xffff_ffff_a000_0014);
        let exit = ExecutionExit::RspUnsupportedInstruction {
            pc: 4,
            word: 0xffff_ffff,
        };
        assert_eq!(
            machine.run(RunRequest {
                stop_at: Some(next_pc),
                instruction_budget: 1,
                event_at: None,
            }),
            RunReport { exit, retired: 1 }
        );
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.pc, next_pc);
        assert_eq!(cpu.time.ticks(), 5);
        assert_eq!(cpu.register(4), Some(0x1234));
        let snapshot = machine.snapshot();
        let digest = machine.state_digest();
        let mut restored = Machine::new(VirtualAddress(0));
        restored.restore(&snapshot);
        for machine in [&mut machine, &mut restored] {
            assert_eq!(machine.run_rsp(1), None);
            assert_eq!(
                run_probe(machine, 0),
                RunReport {
                    exit: ExecutionExit::BudgetExhausted,
                    retired: 0
                }
            );
            assert_eq!(run_probe(machine, 1), RunReport { exit, retired: 0 });
            assert_eq!(machine.observe_cpu(), cpu);
            assert_eq!(machine.state_digest(), digest);
        }
    }

    /// A cold cartridge machine running `program` from physical 0 through
    /// `pc`, with the CPU stall model the handoff enables.
    fn stall_probe(pc: u64, program: &[u32]) -> Machine {
        let mut machine = handoff_with_probe(&[]);
        assert_eq!(
            machine.cpu_stall,
            Some(crate::cpu_stall::CpuStall::default())
        );
        machine.cpu.pc = VirtualAddress(pc);
        for (i, &word) in program.iter().enumerate() {
            machine.ram[4 * i..4 * i + 4].copy_from_slice(&word.to_be_bytes());
        }
        machine
    }

    fn pending_stall(machine: &Machine) -> u32 {
        machine.cpu_stall.expect("stall model").pending
    }

    const UNCACHED_CODE: u64 = 0xffff_ffff_a000_0000;
    const CACHED_CODE: u64 = 0xffff_ffff_8000_0000;
    const UNCACHED_ROM: u64 = 0xffff_ffff_b000_0000;

    #[test]
    fn immediate_integer_use_of_a_cop0_read_takes_one_more_clock() {
        fn pair_clocks(read: u32, next: u32) -> u64 {
            let mut machine = stall_probe(CACHED_CODE, &[0, 0, read, next]);
            // Warm the line, then make backing RAM disagree with the
            // instruction the CPU will actually see.
            assert_eq!(run_probe(&mut machine, 2).retired, 2);
            machine.ram[12..16].fill(0);
            let start = machine.cpu.time.ticks();
            assert_eq!(run_probe(&mut machine, 2).retired, 2);
            assert_eq!(pending_stall(&machine), 0);
            machine.cpu.time.ticks() - start
        }

        // nemu64-test 9a8b9f7d CPURegisterDependency measures the first
        // two pairs with both transfer widths. Cause polling also uses
        // the result in rt (SRL). A destination in rd is independent.
        for read in [0x4006_3000, 0x4026_3000] {
            // mfc0 / dmfc0 a2, Wired
            for (next, clocks) in [
                (0x24c7_0001, 3), // addiu a3, a2, 1
                (0x24e7_0001, 2), // addiu a3, a3, 1
                (0x0006_3bc2, 3), // srl a3, a2, 15
                (0x00e7_3021, 2), // addu a2, a3, a3
                (0x00c6_3023, 3), // subu a2, a2, a2 (one interlock)
                (0x24e6_0001, 3), // addiu a2, a3, 1 (encoded rt)
                (0x3c06_0001, 3), // lui a2, 1
                (0x0006_383c, 3), // dsll32 a3, a2, 0
            ] {
                assert_eq!(
                    pair_clocks(read, next),
                    clocks,
                    "{read:08x} then {next:08x}"
                );
            }
        }
        // A write discarded by $zero cannot create a dependency.
        assert_eq!(pair_clocks(0x4000_3000, 0x2407_0001), 2);
    }

    #[test]
    fn cop0_read_does_not_fetch_a_cold_successor() {
        let mut program = [0; 9];
        program[7] = 0x4006_3000; // mfc0 a2, Wired
        program[8] = 0x24c7_0001; // addiu a3, a2, 1 on the next line
        let mut machine = stall_probe(CACHED_CODE, &program);
        assert_eq!(run_probe(&mut machine, 8).retired, 8);
        assert_eq!(pending_stall(&machine), 0);
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        assert_eq!(machine.cpu.gpr[7], 1);
        assert_eq!(pending_stall(&machine), 44);
    }

    #[test]
    fn cop0_read_in_a_slot_interlocks_the_resumed_instruction_across_restore() {
        let dependent = 0x24c7_0001; // addiu a3, a2, 1
        let unrelated = 0x2407_002a; // addiu a3, zero, 42
        for (skipped, target, stall, value) in
            [(unrelated, dependent, 1, 1), (dependent, unrelated, 0, 42)]
        {
            let program = [
                0,           // pay the cold fill
                0x1000_0002, // beq zero, zero, target
                0x4026_3000, // dmfc0 a2, Wired
                skipped,
                target,
            ];
            let mut machine = stall_probe(CACHED_CODE, &program);
            assert_eq!(run_probe(&mut machine, 3).retired, 3);
            assert_eq!(machine.cpu.pc, VirtualAddress(CACHED_CODE + 16));
            assert_eq!(pending_stall(&machine), stall);
            let saved = crate::Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
            let before = machine.cpu.time.ticks();
            assert_eq!(run_probe(&mut machine, 1).retired, 1);
            assert_eq!(machine.cpu.gpr[7], value);
            assert_eq!(machine.cpu.time.ticks(), before + u64::from(stall) + 1);
            let finished = machine.state_digest();

            machine.restore_owned(saved);
            let at = crate::GuestTime::from_ticks(before + u64::from(stall));
            let report = machine.run_integer_ir(RunRequest {
                stop_at: None,
                instruction_budget: 1,
                event_at: Some(at),
            });
            assert_eq!(report.run.exit, ExecutionExit::EventDue { at });
            assert_eq!(report.run.retired, 0);
            assert_eq!(machine.cpu.time, at);
            assert_eq!(run_probe(&mut machine, 1).retired, 1);
            assert_eq!(machine.state_digest(), finished);
        }
    }

    #[test]
    fn count_operand_matches_both_halves_of_the_register_only_probe() {
        // Accu64 #1361. Bracket sixteen identical four-word groups with
        // adjacent Count reads so the endpoint halves are observable.
        for (spaced, half, raw, operand, clocks) in [
            (false, 0, 39, 39, 83),
            (false, 1, 40, 39, 83),
            (true, 0, 31, 31, 67),
            (true, 1, 32, 32, 67),
        ] {
            let mut program = vec![0; 16];
            for (index, word) in program[..9].iter_mut().enumerate() {
                *word = 0xbe34_0040 + 32 * index as u32; // Fill I via s1
            }
            program[12 - half] = 0x4080_4800; // mtc0 zero, Count
            program.extend([0x4008_4800, 0x4009_4800, 0]); // t0, t1, NOP
            for _ in 0..16 {
                program.push(0x400a_4800); // mfc0 t2, Count
                let subu = 0x0148_5823; // subu t3, t2, t0
                program.extend(if spaced {
                    [0x25, 0x25, subu]
                } else {
                    [subu, 0x25, 0x25]
                });
            }
            program.extend([0x400c_4800, 0x400d_4800]); // t4, t5
            let mut machine = stall_probe(CACHED_CODE, &program);
            machine.cpu.gpr[17] = CACHED_CODE;
            let budget = program.len() as u64;
            assert_eq!(run_probe(&mut machine, budget).retired, budget);
            let gpr = machine.cpu.gpr;
            assert_eq!(gpr[9] - gpr[8], half as u64);
            assert_eq!(
                2 * (gpr[12] - gpr[8]) + (gpr[13] - gpr[12]) - half as u64,
                clocks
            );
            assert_eq!(gpr[11], operand);
            assert_eq!(gpr[10] - gpr[8], raw, "spaced={spaced} half={half}");
        }
    }

    #[test]
    fn count_operand_survives_the_interlock_and_restores_before_or() {
        // Accu64 #1418 uses OR to copy the earlier operand and SUBU
        // to recover the half from the retained MFC0 destination.
        let program = [
            0,
            0x408f_4800, // mtc0 t7, Count
            0,
            0,
            0x4008_4800, // mfc0 t0, Count just before the first increment
            0x0100_4825, // or t1, t0, zero
            0x0109_5023, // subu t2, t0, t1
            0x0100_5825, // or t3, t0, zero
        ];
        for (seed, retained) in [
            (0x7fff_ffff, 0xffff_ffff_8000_0000),
            (0xffff_ffff_ffff_ffff, 0),
        ] {
            let mut machine = stall_probe(CACHED_CODE, &program);
            machine.cpu.gpr[15] = seed;
            assert_eq!(run_probe(&mut machine, 5).retired, 5);
            assert_eq!(pending_stall(&machine), 1);
            let at = crate::GuestTime::from_ticks(machine.cpu.time.ticks() + 1);
            let request = RunRequest {
                event_at: Some(at),
                stop_at: None,
                instruction_budget: 3,
            };
            assert_eq!(
                machine.run(request),
                RunReport {
                    exit: ExecutionExit::EventDue { at },
                    retired: 0
                }
            );
            assert_eq!(pending_stall(&machine), 0);
            let saved = crate::Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
            assert_eq!(run_probe(&mut machine, 3).retired, 3);
            assert_eq!(&machine.cpu.gpr[8..12], &[retained, seed, 1, retained]);
            assert_eq!(machine.cpu.time.ticks(), at.ticks() + 3);
            let expected = machine.state_digest();
            machine.restore(&saved);
            let report = machine.run_integer_ir(RunRequest {
                event_at: None,
                ..request
            });
            assert_eq!(report.ir_retired, 3);
            assert_eq!(machine.state_digest(), expected);
        }
    }

    #[test]
    fn count_operand_in_a_backedge_slot_follows_the_branch_target() {
        let program = [
            0,
            0x0008_4825, // or t1, zero, t0
            0x408f_4800, // mtc0 t7, Count
            0,
            0x1000_fffc, // beq zero, zero, back to OR
            0x4008_4800, // mfc0 t0, Count
            0,
        ];
        let mut machine = stall_probe(CACHED_CODE, &program);
        machine.cpu.gpr[15] = 64;
        let initial = machine.snapshot();
        assert_eq!(run_probe(&mut machine, 6).retired, 6);
        assert_eq!(pending_stall(&machine), 1);
        assert_eq!(machine.cpu.pc, VirtualAddress(CACHED_CODE + 4));
        let pending = machine.snapshot_bytes();
        let digest = machine.state_digest();
        machine.cpu_stall.as_mut().unwrap().count_writeback = None;
        assert_ne!(machine.state_digest(), digest);
        let saved = crate::Snapshot::from_bytes(&pending, &machine).unwrap();
        machine.restore(&saved);
        assert_eq!(machine.state_digest(), digest);
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        assert_eq!(&machine.cpu.gpr[8..10], &[65, 64]);

        let expected = machine.state_digest();
        let request = RunRequest {
            instruction_budget: 7,
            event_at: None,
            stop_at: None,
        };
        machine.restore(&initial);
        assert_eq!(machine.run_integer_ir(request).run.retired, 7);
        assert_eq!(machine.state_digest(), expected);
    }

    #[test]
    fn count_operand_snapshot_rejects_an_invalid_destination() {
        let mut machine = stall_probe(CACHED_CODE, &[0]);
        for register in [0, 32] {
            machine.cpu_stall.as_mut().unwrap().count_writeback = Some(register);
            assert_eq!(
                crate::Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).err(),
                Some(crate::SnapshotError::InvalidState)
            );
        }
    }

    #[test]
    fn count_operand_is_flushed_if_compare_preempts_the_consumer() {
        let mut machine = stall_probe(
            CACHED_CODE,
            &[
                0,
                0x408f_4800, // mtc0 t7, Count
                0,
                0,
                0x4008_4800, // mfc0 t0, Count
                0x2509_0001, // addiu t1, t0, 1
            ],
        );
        machine.cpu.gpr[15] = 64;
        assert_eq!(run_probe(&mut machine, 4).retired, 4);
        let cop0 = machine.cop0.as_mut().unwrap();
        cop0.compare = 65;
        cop0.status |= 0x8001;
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        assert_eq!(machine.cpu_stall.unwrap().count_writeback, Some(8));
        assert_eq!(
            run_probe(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::InterruptDelivered,
                retired: 0,
            }
        );
        assert_eq!(
            machine.cop0.as_ref().unwrap().epc,
            VirtualAddress(CACHED_CODE + 20)
        );
        assert_eq!(machine.cpu.gpr[8], 64);
        assert_eq!(machine.cpu_stall.unwrap().count_writeback, None);
    }

    #[test]
    fn count_sees_two_clocks_per_cop0_write_and_one_per_read() {
        // nemu64-test 9a8b9f7d, SingleInstructionCPUTiming. Two writes
        // between the samples keep both reads on the same Count phase.
        for write in [
            0x4080_3800, // mtc0 zero, $7
            0x40a0_0800, // dmtc0 zero, Random (read-only)
            0x4080_5000, // mtc0 zero, EntryHi
            0x40a0_1000, // dmtc0 zero, EntryLo0
        ] {
            let program = [
                0,           // pay the cold line fill
                0x4008_4800, // mfc0 t0, Count
                write,
                write,
                0x402a_3000, // dmfc0 t2, Wired
                0x4029_4800, // dmfc0 t1, Count
            ];
            let mut machine = stall_probe(CACHED_CODE, &program);
            let count = program.len() as u64;
            assert_eq!(run_probe(&mut machine, count).retired, count);
            let gpr = &machine.cpu.gpr;
            assert_eq!(
                (gpr[9] as u32).wrapping_sub(gpr[8] as u32),
                3,
                "{write:08x}"
            );
            assert_eq!(pending_stall(&machine), 0);

            let mut mixed = stall_probe(CACHED_CODE, &program);
            let report = mixed.run_integer_ir(RunRequest {
                stop_at: None,
                instruction_budget: count,
                event_at: None,
            });
            assert_eq!(report.ir_retired, count);
            assert_eq!(mixed.state_digest(), machine.state_digest());
        }
    }

    #[test]
    fn cop0_write_finishes_its_clock_before_timer_delivery_across_restore() {
        let program = [
            0,           // pay the cold line fill
            0,           // align the write to an even tick
            0x4088_3800, // mtc0 t0, $7
            0x2409_0001, // addiu t1, zero, 1
        ];
        let mut machine = stall_probe(CACHED_CODE, &program);
        machine.cpu.gpr[8] = 0x1234;
        assert_eq!(run_probe(&mut machine, 2).retired, 2);
        let issue = machine.cpu.time.ticks();
        assert_eq!(issue % 2, 0);
        let cop0 = machine.cop0.as_mut().unwrap();
        cop0.compare = cop0.count_offset.wrapping_add((issue / 2) as u32 + 1);
        cop0.status |= 0x8001; // IM7 | IE
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        let cop0 = machine.cop0.as_ref().unwrap();
        assert_eq!(cop0.write_latch, 0x1234);
        let random = cop0.tlb.read_word(1);
        assert_eq!(machine.cpu.time.ticks(), issue + 1);
        let saved = crate::Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
        for restore in [false, true] {
            if restore {
                machine.restore(&saved);
            }
            assert_eq!(
                run_probe(&mut machine, 1),
                RunReport {
                    exit: ExecutionExit::InterruptDelivered,
                    retired: 0,
                }
            );
            assert_eq!(machine.cpu.time.ticks(), issue + 2);
            assert_eq!(machine.cop0.as_ref().unwrap().tlb.read_word(1), random);
            assert_eq!(machine.cpu.gpr[9], 0);
        }
    }

    #[test]
    fn count_sees_the_full_integer_multiply_and_divide_interlock() {
        // NEC table 3-12 gives the producer's total PClocks. Keep both
        // Count reads on the same phase and the entire probe on one line.
        // Independent instructions between the producer and MFLO still
        // take their own clocks, as in nemu64-test's interlock probe.
        for (producer, nops, counts, result) in [
            (0x014b_0018, 1, 4, 84), // MULT
            (0x014b_0019, 1, 4, 84), // MULTU
            (0x014b_001c, 2, 6, 84), // DMULT
            (0x014b_001d, 2, 6, 84), // DMULTU
            (0x014b_001a, 1, 20, 5), // DIV
            (0x014b_001b, 1, 20, 5), // DIVU
            (0x014b_001e, 1, 36, 5), // DDIV
            (0x014b_001f, 1, 36, 5), // DDIVU
        ] {
            let mut code = vec![
                0,           // pay the I-cache fill before sampling
                0x4008_4800, // mfc0 t0, Count
                producer,    // t2, t3
            ];
            code.extend(std::iter::repeat_n(0, nops));
            code.extend([0x0000_6012, 0x4009_4800]); // mflo t4 / mfc0 t1, Count
            let mut machine = stall_probe(CACHED_CODE, &code);
            machine.cpu.gpr[10] = 21;
            machine.cpu.gpr[11] = 4;
            assert_eq!(
                run_probe(&mut machine, code.len() as u64).retired,
                code.len() as u64
            );
            let gpr = &machine.cpu.gpr;
            assert_eq!(
                (gpr[9] as u32).wrapping_sub(gpr[8] as u32),
                counts,
                "{producer:08x}"
            );
            assert_eq!(gpr[12], result);
        }
    }

    #[test]
    fn refused_division_neither_retires_nor_stalls() {
        let word = 0x014b_001a; // div zero, t2, t3
        let mut machine = stall_probe(CACHED_CODE, &[0, word]);
        machine.cpu.gpr[10] = 32;
        machine.cpu.gpr[11] = 0xffff_ffe8_0000_0030; // unresolved final quotient digit
        let before = machine.cpu.time.ticks();
        let report = run_probe(&mut machine, 2);
        assert_eq!(report.exit, ExecutionExit::UnsupportedInstruction { word });
        assert_eq!(report.retired, 1);
        assert_eq!(pending_stall(&machine), 0);
        assert_eq!(machine.cpu.time.ticks(), before + 1 + 44);
        assert_eq!(machine.cpu.pc, VirtualAddress(CACHED_CODE + 4));
    }

    #[test]
    fn an_uncached_fetch_stalls_after_its_instruction_retires() {
        // Pinned CEN64 holds the pipeline 38 cycles for an uncached word.
        let mut machine = stall_probe(UNCACHED_CODE, &[0, 0, 0]);
        let start = machine.cpu.time.ticks();
        assert_eq!(
            run_probe(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 1
            }
        );
        assert_eq!(machine.cpu.time.ticks(), start + 1);
        assert_eq!(pending_stall(&machine), 38);
        // The stall elapses before the next instruction, which then owes its own.
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        assert_eq!(machine.cpu.time.ticks(), start + 1 + 38 + 1);
        assert_eq!(pending_stall(&machine), 38);
        assert_eq!(machine.cpu.pc, VirtualAddress(UNCACHED_CODE + 8));
    }

    #[test]
    fn the_code_record_reports_a_miss_and_an_explicit_fill() {
        // The fetch of line 0 misses. CACHE Fill I loads 0x1000 before the
        // jump, so executing it later is a hit with nothing new to record.
        let mut machine = stall_probe(CACHED_CODE, &[0, 0xbd14_0000, 0x0120_0008, 0]);
        machine.cpu.gpr[8] = CACHED_CODE + 0x1000;
        machine.cpu.gpr[9] = CACHED_CODE + 0x1000;
        machine.ram[0x1000..0x1004].copy_from_slice(&0x3402_1234u32.to_be_bytes());
        machine.enable_code_record();
        assert_eq!(run_probe(&mut machine, 5).retired, 5);
        assert_eq!(machine.cpu.gpr[2], 0x1234);
        let record = machine.take_code_record().unwrap();
        let lines: Vec<_> = record.lines.iter().map(|line| line.physical.0).collect();
        assert_eq!(lines, [0, 0x1000]);
        assert_eq!(record.lines[0].bytes[4..8], 0xbd14_0000u32.to_be_bytes());
        assert_eq!(record.lines[1].bytes[..4], 0x3402_1234u32.to_be_bytes());
        assert!(record.loads.is_empty());
    }

    #[test]
    fn the_code_record_lists_each_change_when_a_line_returns_to_earlier_code() {
        // CACHE Fill I reloads line 0x1000 four times. RAM holds A, B, A, A.
        let fill = 0xbd14_0000; // cache Fill I, 0(t0)
        let mut machine = stall_probe(CACHED_CODE, &[fill, fill, fill, fill]);
        machine.cpu.gpr[8] = CACHED_CODE + 0x1000;
        let (a, b) = (0x2402_0001u32, 0x2402_0002u32);
        machine.enable_code_record();
        for word in [a, b, a, a] {
            machine.ram[0x1000..0x1004].copy_from_slice(&word.to_be_bytes());
            assert_eq!(run_probe(&mut machine, 1).retired, 1);
        }
        let record = machine.take_code_record().unwrap();
        let first = |bytes: &[u8]| u32::from_be_bytes(bytes[..4].try_into().unwrap());
        let changes: Vec<_> = (record.changes.iter())
            .filter(|change| change.physical.0 == 0x1000)
            .map(|change| (first(&change.bytes), change.replaced.map(|r| first(&r))))
            .collect();
        assert_eq!(changes, [(a, None), (b, Some(a)), (a, Some(b))]);
        let lines = record.lines.iter().filter(|line| line.physical.0 == 0x1000);
        assert_eq!(lines.count(), 2);
    }

    #[test]
    fn the_store_record_names_the_store_behind_each_fetched_word() {
        // Store three words of a line, write it back, then run it. The
        // halfword store leaves word 1 partly written, and another writer
        // replaces word 2 before the fetch.
        let program = [
            0xad0a_0000, // sw t2, 0(t0)
            0xa50b_0004, // sh t3, 4(t0)
            0xad0c_0008, // sw t4, 8(t0)
            0xbd19_0000, // cache Hit Writeback D, 0(t0)
            0x0100_0008, // jr t0
            0,
        ];
        let mut machine = stall_probe(CACHED_CODE, &program);
        machine.cpu.gpr[8] = CACHED_CODE + 0x1000;
        machine.cpu.gpr[10] = 0x3402_1234; // ori v0, zero, 0x1234
        machine.cpu.gpr[11] = 0x3403; // upper half of ori v1, zero, 0x56
        machine.cpu.gpr[12] = 0x2404_0007; // addiu a0, zero, 7
        machine.ram[0x1004..0x1008].copy_from_slice(&0x56u32.to_be_bytes());
        machine.enable_code_store_record();
        assert_eq!(run_probe(&mut machine, 4).retired, 4);
        machine.ram[0x1008..0x100c].copy_from_slice(&0x2404_0009u32.to_be_bytes());
        assert_eq!(run_probe(&mut machine, 5).retired, 5);
        assert_eq!(machine.cpu.gpr[2..5], [0x1234, 0x56, 9]);
        let record = machine.take_code_record().unwrap();
        let lines: Vec<_> = record.lines.iter().map(|line| line.physical.0).collect();
        assert_eq!(lines, [0, 0x1000]);
        assert_eq!(record.lines[0].stores, [None; 8]);
        let mut stores = [None; 8];
        stores[0] = Some(CACHED_CODE as u32);
        assert_eq!(record.lines[1].stores, stores);
    }

    #[test]
    fn uncached_and_delay_slot_stores_are_named() {
        // KSEG1 stores reach RDRAM directly. The second is in a branch
        // delay slot. The jump's own slot stays empty: a KSEG1 store there
        // could race the target's fill.
        let program = [
            0xad2a_0000, // sw t2, 0(t1)
            0x1000_0002, // b jump
            0xad2b_0004, // sw t3, 4(t1)
            0,
            0x0100_0008, // jump: jr t0
            0,
        ];
        let mut machine = stall_probe(CACHED_CODE, &program);
        machine.cpu.gpr[8] = CACHED_CODE + 0x1000;
        machine.cpu.gpr[9] = UNCACHED_CODE + 0x1000;
        machine.cpu.gpr[10] = 0x3402_1234; // ori v0, zero, 0x1234
        machine.cpu.gpr[11] = 0x3403_0056; // ori v1, zero, 0x56
        machine.enable_code_store_record();
        assert_eq!(run_probe(&mut machine, 7).retired, 7);
        assert_eq!(machine.cpu.gpr[2..4], [0x1234, 0x56]);
        let record = machine.take_code_record().unwrap();
        let line = record
            .lines
            .iter()
            .find(|line| line.physical.0 == 0x1000)
            .unwrap();
        let mut stores = [None; 8];
        stores[0] = Some(CACHED_CODE as u32);
        stores[1] = Some(CACHED_CODE as u32 + 8);
        assert_eq!(line.stores, stores);
    }

    #[test]
    fn a_restore_keeps_fills_but_requires_fresh_stores_for_new_attribution() {
        // Across an explicit fill, write three instructions through KSEG1
        // and run them through KSEG0. Restore with the fill stall pending.
        // Only word 2 has all four bytes written again after the restore.
        let program = [
            0xad2a_0000, // sw t2, 0(t1)
            0xa52b_0004, // sh t3, 4(t1)
            0xa12c_0006, // sb t4, 6(t1)
            0xbd14_0020, // cache Fill I, 32(t0)
            0xa12d_0007, // sb t5, 7(t1)
            0xad2e_0008, // sw t6, 8(t1)
            0xbd14_0020, // repeat the same fill
            0x0100_0008, // jr t0
            0,
        ];
        for owned in [false, true] {
            let mut machine = stall_probe(CACHED_CODE, &program);
            machine.cpu.gpr[8] = CACHED_CODE + 0x1000;
            machine.cpu.gpr[9] = UNCACHED_CODE + 0x1000;
            machine.cpu.gpr[10] = 0x3402_1234;
            machine.cpu.gpr[11] = 0x3403;
            machine.cpu.gpr[12] = 0x56;
            machine.cpu.gpr[13] = 0x78;
            machine.cpu.gpr[14] = 0x3404_0009;
            machine.enable_code_store_record();
            assert_eq!(run_probe(&mut machine, 4).retired, 4);
            assert!(pending_stall(&machine) > 0);
            let bytes = machine.snapshot_bytes();
            let saved = crate::Snapshot::from_bytes(&bytes, &machine).unwrap();
            assert_eq!(run_probe(&mut machine, 8).retired, 8);
            assert_eq!(machine.cpu.gpr[2..5], [0x1234, 0x5678, 9]);
            let expected = machine.state_digest();

            if owned {
                machine.restore_owned(saved);
            } else {
                machine.restore(&saved);
            }
            assert_eq!(machine.snapshot_bytes(), bytes);
            assert_eq!(run_probe(&mut machine, 8).retired, 8);
            assert_eq!(machine.state_digest(), expected);
            let lines = machine.take_code_record().unwrap().lines;
            // The explicit fill at 0x1020 and the delay slot at 0x20
            // remain duplicates. Only the target changes attribution.
            let addresses: Vec<_> = lines.iter().map(|line| line.physical.0).collect();
            assert_eq!(addresses, [0, 0x1020, 0x20, 0x1000, 0x1000]);
            assert_eq!(lines[3].bytes, lines[4].bytes);
            let pc = CACHED_CODE as u32;
            assert_eq!(
                lines[3].stores[..3],
                [Some(pc), Some(pc + 16), Some(pc + 20)]
            );
            assert_eq!(lines[4].stores[..3], [None, None, Some(pc + 20)]);
        }
    }

    #[test]
    fn store_tracking_sees_a_loop_of_stores_and_leaves_the_guest_alike() {
        // A store loop that the resident path would otherwise batch fills a
        // line with addiu v0, v0, 1, which then runs. D-cache lines hold 16
        // bytes, so two writebacks cover it.
        let program = [
            0x2509_0020, // addiu t1, t0, 32
            0xad0a_0000, // loop: sw t2, 0(t0)
            0x2508_0004, // addiu t0, t0, 4
            0x1509_fffd, // bne t0, t1, loop
            0,
            0x2508_ffe0, // addiu t0, t0, -32
            0xbd19_0000, // cache Hit Writeback D, 0(t0)
            0xbd19_0010, // cache Hit Writeback D, 16(t0)
            0x0100_0008, // jr t0
            0,
        ];
        let run = |track: bool| {
            let mut machine = stall_probe(CACHED_CODE, &program);
            machine.cpu.gpr[8] = CACHED_CODE + 0x1000;
            machine.cpu.gpr[10] = 0x2442_0001;
            if track {
                machine.enable_code_store_record();
            }
            assert_eq!(run_probe(&mut machine, 1 + 8 * 4 + 5 + 8).retired, 46);
            assert_eq!(machine.cpu.gpr[2], 8);
            (machine.state_digest(), machine.take_code_record())
        };
        let (tracked, record) = run(true);
        let (untracked, _) = run(false);
        assert_eq!(tracked, untracked);
        let record = record.unwrap();
        let line = record
            .lines
            .iter()
            .find(|line| line.physical.0 == 0x1000)
            .unwrap();
        assert_eq!(line.stores, [Some(CACHED_CODE as u32 + 4); 8]);
    }

    #[test]
    fn explicit_fill_publishes_once_before_a_resumable_stall() {
        // Jump to the newly filled line after the service window.
        let mut machine = stall_probe(CACHED_CODE, &[0, 0xbd14_0000, 0x0120_0008, 0]);
        machine.cpu.gpr[8] = CACHED_CODE + 0x1000;
        machine.cpu.gpr[9] = CACHED_CODE + 0x1000;
        machine.ram[0x1000..0x1004].copy_from_slice(&0x3402_1234u32.to_be_bytes());
        assert_eq!(run_probe(&mut machine, 2).retired, 2);
        let start = machine.cpu.time.ticks();
        // A new memory value must not become visible through the I-cache.
        machine.ram[0x1000..0x1004].fill(0);
        let at = crate::GuestTime::from_ticks(start + 17);
        assert_eq!(
            machine.run(RunRequest {
                instruction_budget: 3,
                event_at: Some(at),
                stop_at: None,
            }),
            RunReport {
                exit: ExecutionExit::EventDue { at },
                retired: 0
            }
        );
        assert_eq!(pending_stall(&machine), 27);
        let saved = crate::Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
        assert_eq!(run_probe(&mut machine, 3).retired, 3);
        assert_eq!(machine.cpu.time.ticks(), start + 44 + 3);
        assert_eq!(machine.cpu.gpr[2], 0x1234);
        assert_eq!(pending_stall(&machine), 0);
        let expected = machine.state_digest();
        machine.restore(&saved);
        let report = machine.run_integer_ir(RunRequest {
            instruction_budget: 3,
            event_at: None,
            stop_at: None,
        });
        assert_eq!(report.ir_retired, 3);
        assert_eq!(machine.state_digest(), expected);
    }

    #[test]
    fn explicit_instruction_cache_fill_has_a_22_count_marginal_cost() {
        // Accu64 probe 1528 (7f80f1d7) measured lower bands that rise by 24
        // Count per Fill and 2 per NOP iteration on two cold NTSC hardware
        // boots. Compare the slopes to leave the fixed entry cost unconstrained.
        for stride in [0u32, 32] {
            let elapsed = |fills: u32, operation| {
                let program = [
                    0,
                    0,
                    0x4008_4800,          // mfc0 t0, Count
                    operation,            // cache 0x14, 0(t2) or nop
                    0x256b_ffff,          // addiu t3, t3, -1
                    0x1560_fffd,          // bnez t3, operation
                    0x254a_0000 | stride, // addiu t2, t2, stride
                    0x4009_4800,          // mfc0 t1, Count
                ];
                let mut machine = stall_probe(CACHED_CODE, &program);
                let target = CACHED_CODE + 0x1000;
                machine.cpu.gpr[10] = target;
                machine.cpu.gpr[11] = u64::from(fills);
                // Warm the code line before the opening Count read.
                assert_eq!(run_probe(&mut machine, 2).retired, 2);
                let budget = u64::from(fills) * 4 + 2;
                assert_eq!(run_probe(&mut machine, budget).retired, budget);
                assert_eq!(machine.cpu.pc, VirtualAddress(CACHED_CODE + 32));
                let gpr = &machine.cpu.gpr;
                assert_eq!(gpr[10], target + u64::from(stride) * u64::from(fills));
                i64::from((gpr[9] as u32).wrapping_sub(gpr[8] as u32))
            };
            let excess = |fills| elapsed(fills, 0xbd54_0000) - elapsed(fills, 0);
            let single_fill = excess(1);
            for fills in [2, 4, 8] {
                assert_eq!(
                    excess(fills) - single_fill,
                    22 * i64::from(fills - 1),
                    "{fills} fills, target stride {stride}"
                );
            }
        }
    }

    #[test]
    fn branch_demand_matches_accu64_cold_and_warm_count_windows() {
        // Accu64 ID 39. Warm the caller and both neighbors, including
        // the line holding the last slot's return delay instruction.
        for slot in 0..8 {
            let measure = |skip: u64, warm| {
                let mut program = [0; 73];
                program[1] = 0xbd14_ffe0; // cache Fill I, -32(t0)
                program[2] = 0xbd14_0020; // cache Fill I, 32(t0)
                if warm {
                    program[3] = 0xbd14_0000; // cache Fill I, 0(t0)
                }
                program[9] = 0x4009_4800; // mfc0 t1, Count
                program[12] = 0x0140_f809; // jalr t2
                program[14] = 0x400b_4800; // mfc0 t3, Count
                program[64 + slot] = 0x03e0_0008; // jr ra
                program[65 + slot] = 0x3402_4000 | slot as u32; // ori v0, zero, signature
                let mut m = stall_probe(CACHED_CODE + 4 * skip, &program);
                m.cpu.gpr[8] = CACHED_CODE + 0x100;
                m.cpu.gpr[10] = m.cpu.gpr[8] + 4 * slot as u64;
                let budget = 17 - skip;
                assert_eq!(run_probe(&mut m, budget).retired, budget);
                assert_eq!(m.cpu.pc, VirtualAddress(CACHED_CODE + 60));
                assert_eq!(m.cpu.gpr[2], 0x4000 + slot as u64);
                (m.cpu.gpr[11] as u32).wrapping_sub(m.cpu.gpr[9] as u32)
            };
            let mut samples = [0, 1].map(|skip| {
                let warm = measure(skip, true);
                let cold = measure(skip, false);
                (warm, cold)
            });
            samples.sort_unstable();
            assert_eq!(samples.map(|(warm, _)| warm), [3, 4], "slot {slot}");
            for (warm, cold) in samples {
                assert!((25..=26).contains(&cold), "slot {slot}, cold {cold}");
                assert!((21..=23).contains(&(cold - warm)));
            }
        }
    }

    #[test]
    fn sequential_demand_keeps_the_branch_and_its_cached_slot_through_restore() {
        let mut program = [0; 10];
        program[8] = 0x1000_fff7; // b back to word zero, first word on line two
        program[9] = 0x2402_0017; // addiu v0, zero, 23
        let mut machine = stall_probe(CACHED_CODE, &program);
        let start = machine.cpu.time.ticks();
        assert_eq!(run_probe(&mut machine, 8).retired, 8);
        assert_eq!(machine.cpu.time.ticks(), start + 8 + 44);
        assert_eq!(pending_stall(&machine), 0);
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        assert_eq!(machine.cpu.time.ticks(), start + 9 + 44);
        assert_eq!(pending_stall(&machine), 44);

        // Leave one tick of the second fill unpaid. Changing backing
        // RAM must not replace the slot in the installed line.
        machine.ram[36..40].fill(0);
        let at = crate::GuestTime::from_ticks(start + 9 + 44 + 43);
        let mut request = RunRequest {
            instruction_budget: 1,
            event_at: Some(at),
            stop_at: None,
        };
        assert_eq!(
            machine.run(request),
            RunReport {
                exit: ExecutionExit::EventDue { at },
                retired: 0,
            }
        );
        assert_eq!(pending_stall(&machine), 1);
        let saved = crate::Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        assert_eq!(machine.cpu.time.ticks(), start + 10 + 2 * 44);
        assert_eq!(machine.cpu.pc, VirtualAddress(CACHED_CODE));
        assert_eq!(machine.cpu.gpr[2], 23);
        assert_eq!(pending_stall(&machine), 0);
        let expected = machine.state_digest();
        machine.restore(&saved);
        request.event_at = None;
        assert_eq!(machine.run_integer_ir(request).ir_retired, 1);
        assert_eq!(machine.state_digest(), expected);
    }

    #[test]
    fn instruction_index_invalidate_matches_accu64_sweeps() {
        // Accu64 #1524. Keep the four-instruction loop and both Count
        // reads plus the closing read's successor on line zero. Only
        // the last sweep also invalidates that line. ADDIU is already
        // fetched. BNEZ pays the demand miss.
        for (op, first, expected) in [
            (0x0100_5025, 0x4020, [1022, 1023]), // or t2, t0, zero (control)
            (0xbd00_0000, 0x4020, [2300, 2300]), // cache Index Invalidate I, 0(t0)
            (0xbd00_0000, 0x4000, [2322, 2322]),
        ] {
            for valid in [false, true] {
                let mut samples = [0; 2];
                for (skip, sample) in samples.iter_mut().enumerate() {
                    let program = [
                        0,           // vary the Count phase
                        0x400e_4800, // mfc0 t6, Count
                        op,
                        0x2529_ffff, // addiu t1, t1, -1
                        0x1520_fffd, // bnez t1, loop
                        0x2508_0020, // addiu t0, t0, 32
                        0x400f_4800, // mfc0 t7, Count
                    ];
                    let mut machine = stall_probe(CACHED_CODE, &program);
                    machine.cpu.pc = VirtualAddress(CACHED_CODE + 4 * skip as u64);
                    machine.cpu.gpr[8] = CACHED_CODE + first;
                    machine.cpu.gpr[9] = 511;
                    let cache = machine.icache.get_or_insert_with(Box::default);
                    for offset in (first..first + 511 * 32).step_by(32) {
                        cache.write_indexed_tag(
                            VirtualAddress(CACHED_CODE + offset),
                            offset as u32 >> 12,
                            valid,
                        );
                    }
                    let budget = 4 * 511 + 3 - skip as u64;
                    assert_eq!(run_probe(&mut machine, budget).retired, budget);
                    assert_eq!(machine.cpu.gpr[8], CACHED_CODE + first + 511 * 32);
                    *sample = machine.cpu.gpr[15].wrapping_sub(machine.cpu.gpr[14]) as u32;
                }
                samples.sort_unstable();
                assert_eq!(samples, expected, "op={op:08x}, valid={valid}");
            }
        }
    }

    #[test]
    fn instruction_index_invalidate_preserves_only_the_already_fetched_word() {
        let program = [
            0,
            0xbd00_0000, // cache Index Invalidate I, 0(t0)
            0x2402_0001, // addiu v0, zero, 1
            0x2403_0003, // addiu v1, zero, 3
        ];
        let mut machine = stall_probe(CACHED_CODE, &program);
        machine.cpu.gpr[8] = UNCACHED_CODE + 0x4000; // same index, different tag
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        machine.ram[8..12].copy_from_slice(&0x2402_0002u32.to_be_bytes());
        machine.ram[12..16].copy_from_slice(&0x2403_0004u32.to_be_bytes());
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        let start = machine.cpu.time.ticks();
        let at = crate::GuestTime::from_ticks(start + 2);
        let request = RunRequest {
            instruction_budget: 2,
            event_at: Some(at),
            stop_at: None,
        };
        assert_eq!(
            machine.run(request),
            RunReport {
                exit: ExecutionExit::EventDue { at },
                retired: 0,
            }
        );
        let cache = machine.icache.as_ref().unwrap();
        assert_eq!(cache.read_indexed_tag(VirtualAddress(CACHED_CODE)), 0x400);
        assert_eq!(pending_stall(&machine), 3);
        let saved = crate::Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        assert_eq!(machine.cpu.gpr[2], 1); // already fetched
        assert_eq!(machine.cpu.time.ticks(), start + 6);
        assert_eq!(pending_stall(&machine), 0);
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        assert_eq!(machine.cpu.gpr[3], 4); // fresh demand fill
        assert_eq!(pending_stall(&machine), 44);
        let expected = machine.state_digest();
        machine.restore(&saved);
        let resumed = machine.run_integer_ir(RunRequest {
            instruction_budget: 2,
            event_at: None,
            stop_at: None,
        });
        assert_eq!(resumed.ir_retired, 2);
        assert_eq!(machine.state_digest(), expected);
    }

    #[test]
    fn invalidated_fetch_survives_a_refused_store_but_not_an_interrupt() {
        let mut machine = stall_probe(
            CACHED_CODE,
            &[
                0xbd00_0000, // cache Index Invalidate I, 0(t0)
                0xad20_0000, // sw zero, 0(t1)
            ],
        );
        machine.cpu.gpr[8] = CACHED_CODE;
        machine.cpu.gpr[9] = 0xffff_ffff_a4f0_0000;
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        machine.ram[4..8].fill(0); // a refetch would retire NOP
        for _ in 0..2 {
            let report = run_probe(&mut machine, 1);
            assert_eq!(report.retired, 0);
            assert!(matches!(
                report.exit,
                ExecutionExit::UnsupportedAddress { .. }
            ));
            assert!(machine.cpu_stall.unwrap().invalidated_fetch);
        }
        let cop0 = machine.cop0.as_mut().unwrap();
        cop0.cause |= 0x100;
        cop0.status = 0x101;
        assert_eq!(
            run_probe(&mut machine, 1).exit,
            ExecutionExit::InterruptDelivered
        );
        assert_eq!(
            machine.cop0.as_ref().unwrap().epc,
            VirtualAddress(CACHED_CODE + 4)
        );
        assert!(!machine.cpu_stall.unwrap().invalidated_fetch);
    }

    #[test]
    fn invalidated_fetch_requires_a_retained_line_and_changes_the_digest() {
        let mut machine = stall_probe(CACHED_CODE, &[0, 0]);
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        let before = machine.state_digest();
        machine.cpu_stall.as_mut().unwrap().invalidated_fetch = true;
        assert_ne!(machine.state_digest(), before);
        assert_eq!(
            crate::Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).err(),
            Some(crate::SnapshotError::InvalidState)
        );
    }

    #[test]
    fn cached_integer_load_interlocks_match_the_pinned_addiu_pairs() {
        // nemu64-test 9a8b9f7d, CPURegisterDependency. Every producer
        // below has both an immediate consumer and an unrelated control.
        for load in [
            0x8106_1000,
            0x9106_1000, // LB, LBU
            0x8506_1000,
            0x9506_1000, // LH, LHU
            0x8d06_1000,
            0x9d06_1000,
            0xdd06_1000, // LW, LWU, LD
            0x8906_1000,
            0x9906_1000, // LWL, LWR
            0x6906_1000,
            0x6d06_1000, // LDL, LDR
            0xc106_1000,
            0xd106_1000, // LL, LLD
        ] {
            let program = [
                0x3c08_8000, // lui t0, $8000
                0x8d00_1000, // warm a data line
                0,
                load,
                0x24c7_0000, // addiu a3, a2, 0
                load,
                0x24e4_0000, // addiu a0, a3, 0
            ];
            let mut machine = stall_probe(CACHED_CODE, &program);
            assert_eq!(run_probe(&mut machine, 3).retired, 3);
            let start = machine.cpu.time.ticks();
            assert_eq!(run_probe(&mut machine, 2).retired, 2);
            assert_eq!(machine.cpu.time.ticks() - start, 3, "{load:08x}");
            assert_eq!(run_probe(&mut machine, 2).retired, 2);
            assert_eq!(machine.cpu.time.ticks() - start, 5, "{load:08x}");
        }
    }

    #[test]
    fn cached_load_consumers_follow_encoded_fields_and_register_banks() {
        // Pinned CPURegisterDependency. Stop on the LB itself so the
        // next instruction's own cost (e.g. DIV) cannot hide the delay.
        for (load, next, owed) in [
            (0x8106_1000, 0x8d06_1004, 1), // same destination, LW
            (0x8106_1000, 0x8d07_1004, 0), // unrelated LW
            (0x8106_1000, 0x00c0_001a, 1), // DIV a2, zero
            (0x8106_1000, 0x0000_3012, 0), // MFLO a2 (rd)
            (0x810a_1000, 0x040a_0000, 1), // TLTI zero, 0 (rt encodes 10)
            (0x8106_1000, 0x00c0_0040, 1), // SLL with rs=a2
            (0x8106_1000, 0x00c0_007f, 1), // DSRA32 with rs=a2
            (0x8106_1000, 0x00c0_004f, 1), // SYNC with rs=a2
            (0x8106_1000, 0x0006_004f, 1), // SYNC with rt=a2
            (0x8106_1000, 0x0000_304f, 0), // SYNC with rd=a2
            // Fixed fields that decoding ignores leave the comparison alone.
            (0x8106_1000, 0x0106_3856, 1), // DSRLV rt=a2 with sa=1
            (0x8106_1000, 0x0107_3056, 0), // DSRLV rd=a2 with sa=1
            (0x8106_1000, 0x00c0_3861, 1), // ADDU rs=a2 with sa=1
            (0x8106_1000, 0x00c0_3858, 1), // MULT rs=a2 with rd=a3, sa=1
            (0x8106_1000, 0x0106_0008, 1), // JR t0 with rt=a2
            (0x8106_1000, 0x0006_008f, 1), // SYNC with rt=a2, sa=2
            (0x8106_1000, 0x5806_0001, 1), // BLEZL with rt=a2
            (0x8106_1000, 0x3cc7_0000, 1), // LUI with rs=a2
            (0x8106_1000, 0x3c07_0000, 0), // canonical LUI a3
            (0x8106_1000, 0x00e0_3013, 0), // MTLO with rd=a2
            (0x8106_1000, 0x0006_0011, 1), // MTHI with rt=a2
            (0x8106_1000, 0x00c0_3812, 1), // MFLO with rs=a2
            (0x8106_1000, 0x0006_3810, 1), // MFHI with rt=a2
            (0x8104_1000, 0x4080_3800, 1), // MTC0 zero, $7 (rs encodes 4)
            (0x8104_1000, 0x4487_3000, 0), // MTC1 a3, f6
            (0x8106_1000, 0x4486_0000, 1), // MTC1 a2, f0
            (0x8106_1000, 0xc506_1004, 0), // LWC1 f6, $1004(t0)
            (0x8106_1000, 0xe4c0_0000, 1), // SWC1 f0, 0(a2)
            (0x8106_1000, 0x0cc0_0000, 0), // JAL target bits
            // Only BGEZAL supports RA as both source and link register.
            (0x811f_1000, 0x07f1_0000, 1), // BGEZAL ra
            (0x811f_1000, 0x07f0_0000, 0), // unsupported BLTZAL ra
            (0x811f_1000, 0x07f3_0000, 0), // unsupported BGEZALL ra
        ] {
            let mut machine = stall_probe(CACHED_CODE, &[0x3c08_8000, 0x8d00_1000, 0, load, next]);
            assert_eq!(run_probe(&mut machine, 4).retired, 4);
            assert_eq!(pending_stall(&machine), owed, "{load:08x} -> {next:08x}");
        }
    }

    #[test]
    fn cached_load_consumers_preserve_a_chain_through_a_pending_store() {
        let program = [
            0x3c08_8000, // lui t0, $8000
            0x3508_1000, // ori t0, t0, $1000
            0x8d0b_0000, // lw t3, 0(t0)
            0x8d6b_0004, // lw t3, 4(t3)
            0xad0b_0008, // sw t3, 8(t0)
            0x8d0c_0008, // lw t4, 8(t0)
            0x518b_0002, // beql t4, t3, target
            0,
        ];
        let mut machine = stall_probe(CACHED_CODE, &program);
        machine.ram[0x1000..0x1008].copy_from_slice(&[0x80, 0, 0x10, 0, 1, 2, 3, 4]);
        let mut ir = stall_probe(CACHED_CODE, &program);
        ir.restore(&machine.snapshot());
        assert_eq!(run_probe(&mut machine, 3).retired, 3);
        assert_eq!(pending_stall(&machine), 42); // 41 for a clean fill plus one delay
        let first = machine.cpu.time.ticks();
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        assert_eq!(machine.cpu.time.ticks(), first + 43);
        assert_eq!(machine.cpu.gpr[11], 0x0102_0304);
        assert_eq!(pending_stall(&machine), 1);
        let saved = crate::Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
        let request = RunRequest {
            event_at: Some(crate::GuestTime::from_ticks(first + 44)),
            instruction_budget: 8,
            stop_at: None,
        };
        assert_eq!(machine.run(request).retired, 0);
        assert_eq!(machine.cpu.pc, VirtualAddress(CACHED_CODE + 16));
        let report = ir.run_integer_ir(request);
        assert_eq!(report.ir_retired, 4);
        assert_eq!(report.run.retired, 4);
        assert_eq!(machine.state_digest(), ir.state_digest());
        machine.restore(&saved);
        assert_eq!(run_probe(&mut machine, 4).retired, 4);
        // After the second LW, wait for its use, the store port and BEQL's input.
        assert_eq!(machine.cpu.time.ticks(), first + 43 + 4 + 3);
        assert_eq!(machine.cpu.gpr[12], 0x0102_0304);
        assert_eq!(machine.cpu.pc, VirtualAddress(CACHED_CODE + 36));
        let report = ir.run_integer_ir(RunRequest {
            event_at: None,
            instruction_budget: 4,
            stop_at: None,
        });
        assert_eq!(report.ir_retired, 4);
        assert_eq!(report.run.retired, 4);
        assert_eq!(machine.state_digest(), ir.state_digest());
    }

    #[test]
    fn cached_integer_load_interlock_outlasts_a_miss_across_restore() {
        let program = [
            0x3c08_8000, // lui t0, $8000
            0x1000_0002, // beq zero, zero, target
            0x8d06_1000, // lw a2, $1000(t0)
            0,
            0x24c7_0001, // target: addiu a3, a2, 1
        ];
        let mut machine = stall_probe(CACHED_CODE, &program);
        machine.ram[0x1003] = 41;
        assert_eq!(run_probe(&mut machine, 3).retired, 3);
        assert_eq!(machine.cpu.pc, VirtualAddress(CACHED_CODE + 16));
        // NEC 4.6.5: the load delay lasts one tick past the D-cache miss.
        assert_eq!(pending_stall(&machine), 42);
        let at = crate::GuestTime::from_ticks(machine.cpu.time.ticks() + 41);
        let request = RunRequest {
            instruction_budget: 1,
            event_at: Some(at),
            stop_at: None,
        };
        assert_eq!(
            machine.run(request),
            RunReport {
                exit: ExecutionExit::EventDue { at },
                retired: 0
            }
        );
        assert_eq!(pending_stall(&machine), 1);
        assert_eq!(machine.cpu.gpr[6], 41);
        let snapshot = crate::Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        assert_eq!(machine.cpu.time.ticks(), at.ticks() + 2);
        assert_eq!(machine.cpu.gpr[7], 42);
        let finished = machine.state_digest();
        machine.restore_owned(snapshot);
        let report = machine.run_integer_ir(RunRequest {
            event_at: None,
            ..request
        });
        assert_eq!(report.ir_retired, 1);
        assert_eq!(machine.state_digest(), finished);
    }

    #[test]
    fn an_isolated_lw_miss_matches_the_cold_minus_hot_console_window() {
        // nemu64-test LoadMissVIDisabled replaces the same D-cache index
        // from 8 KiB away before loading to zero. Keep both samples and
        // the warmup inside one I-cache line. The trailing NOP pays the
        // entire load stall without consuming the result.
        let mut machine = stall_probe(
            CACHED_CODE,
            &[
                0x8d00_2000, // lw zero, 8192(t0)
                0,
                0x8d00_0000, // lw zero, 0(t0), clean miss
                0,
                0x8d00_0000, // same address, now hot
                0,
            ],
        );
        machine.cpu.gpr[8] = 0xffff_ffff_8010_0000;
        let mut sample = || {
            let start = machine.cpu.time.ticks();
            assert_eq!(run_probe(&mut machine, 2).retired, 2);
            machine.cpu.time.ticks() - start
        };
        sample();
        let cold = sample();
        let hot = sample();
        assert_eq!(hot, 2);
        // Accu64 #789, independent cold and hot observations in Count.
        assert!((40..=42).contains(&(cold - hot)), "cold {cold}, hot {hot}");
        // nemu64-test: 41 +/- 1 clocks including issue, excluding NOP.
        assert!((40..=42).contains(&(cold - 1)), "cold {cold}");
    }

    #[test]
    fn clean_read_delay_samples_the_vi_window_at_issue() {
        // A hot countdown loop puts three independent misses just before,
        // inside and just after a one-line picture. Use three untouched
        // 1 MiB banks to isolate VI timing. Shorten the leap so
        // both VI transitions land inside outstanding misses.
        let program = [
            0x2409_0510, // li t1, 1296
            0x2529_ffff, // addiu t1, t1, -1
            0x1520_fffe, // bnez t1, -2
            0,
            0x8d00_0000, // lw zero, 0(t0)
            0x8d40_0010, // lw zero, 16(t2)
            0x8d60_0020, // lw zero, 32(t3)
        ];
        let mut machine = stall_probe(CACHED_CODE, &program);
        machine.cpu.gpr[8] = 0xffff_ffff_8010_0000;
        machine.cpu.gpr[10] = 0xffff_ffff_8020_0000;
        machine.cpu.gpr[11] = 0xffff_ffff_8030_0000;
        let vi = machine.vi.as_mut().unwrap();
        vi.write(0, 2);
        vi.write(2, 320);
        vi.write(6, 525);
        vi.write(7, 3093);
        vi.write(8, 30);
        vi.write(9, 0x006c_02ec);
        vi.write(10, 0x0002_0004);

        assert_eq!(run_probe(&mut machine, 3890).retired, 3890);
        assert_eq!(machine.vi.as_ref().unwrap().read(4), 0);
        assert_eq!(pending_stall(&machine), 41);
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        assert_eq!(machine.vi.as_ref().unwrap().read(4), 2);
        // nemu64-test measures a one-clock median difference.
        assert_eq!(pending_stall(&machine), 42);
        let start = machine.cpu.time.ticks();
        let at = crate::GuestTime::from_ticks((2078u64 * 93_750_000).div_ceil(48_681_818));
        let request = RunRequest {
            instruction_budget: 1,
            event_at: Some(at),
            stop_at: None,
        };
        assert_eq!(machine.run(request).exit, ExecutionExit::EventDue { at });
        assert_eq!(machine.vi.as_ref().unwrap().read(4), 4);
        let saved = crate::Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
        let finish = |machine: &mut Machine| {
            assert_eq!(run_probe(machine, 1).retired, 1);
            assert_eq!(machine.cpu.time.ticks(), start + 43);
            assert_eq!(pending_stall(machine), 41);
            machine.state_digest()
        };
        let expected = finish(&mut machine);
        machine.restore(&saved);
        assert_eq!(finish(&mut machine), expected);
    }

    #[test]
    fn only_clean_load_fills_in_an_open_picture_window_take_the_extra_clock() {
        const OPEN: u32 = 0x006c_02ec;
        for (control, width, horizontal, load) in [
            (3, 320, OPEN, 42),
            (3, 320, 0, 41),
            (2, 320, 0x02ec_006c, 41),
            (2, 0, OPEN, 41),
            (1, 320, OPEN, 41),
            (0, 320, OPEN, 41),
        ] {
            let mut machine = stall_probe(
                CACHED_CODE,
                &[
                    0,           // warm the instruction line
                    0x8d00_0000, // lw zero, 0(t0)
                    0x8d00_0004, // same-line hit
                    0xad00_0810, // store in the next row, adjacent load
                    0x8d00_2810, // dirty replacement
                ],
            );
            machine.cpu.gpr[8] = 0xffff_ffff_8010_0000;
            let vi = machine.vi.as_mut().unwrap();
            vi.write(0, control);
            vi.write(2, width);
            vi.write(6, 525);
            vi.write(9, horizontal);
            vi.write(10, 0x0000_01e0);
            assert_eq!(run_probe(&mut machine, 1).retired, 1);
            for delay in [load, 0, 45 + 1, 41] {
                assert_eq!(run_probe(&mut machine, 1).retired, 1);
                assert_eq!(pending_stall(&machine), delay);
            }
        }
    }

    #[test]
    fn register_and_unanswered_fills_keep_the_fallback_delay() {
        // Outside the regular RDRAM load measurements. A second LW to
        // the same line can hit even if no RDRAM chip answered the fill.
        for base in [0xffff_ffff_83f0_0000, 0xffff_ffff_8040_0000] {
            let mut machine = stall_probe(CACHED_CODE, &[0, 0x8d09_0000, 0x8d0a_0000]);
            machine.cpu.gpr[8] = base;
            assert_eq!(run_probe(&mut machine, 2).retired, 2, "{base:#x}");
            assert_eq!(pending_stall(&machine), 44);
            assert_eq!(run_probe(&mut machine, 1).retired, 1);
            assert_eq!(machine.cpu.gpr[9], machine.cpu.gpr[10]);
            assert_eq!(pending_stall(&machine), 0);
        }
    }

    #[test]
    fn uncached_fetches_give_a_dirty_replacement_time_to_finish() {
        // The three lines share one index. Each uncached instruction
        // fetch leaves enough time for the eviction to complete.
        let program = [
            0x3c08_8000, // lui t0, $8000
            0x8d09_1000, // lw t1, $1000(t0): fill
            0xad09_1000, // sw t1, $1000(t0): hit, dirties the line
            0x8d0a_3000, // lw t2, $3000(t0): fill and dirty write-back
            0x8d0b_5000, // lw t3, $5000(t0): fill over a clean line
        ];
        let mut machine = stall_probe(UNCACHED_CODE, &program);
        let start = machine.cpu.time.ticks();
        let fetch = 38;
        let owed = [fetch, fetch + 41, fetch, fetch + 41, fetch + 41];
        let mut elapsed = 0;
        for (index, stall) in owed.into_iter().enumerate() {
            assert_eq!(run_probe(&mut machine, 1).retired, 1);
            elapsed += 1;
            assert_eq!(machine.cpu.time.ticks(), start + elapsed, "word {index}");
            assert_eq!(pending_stall(&machine), stall, "word {index}");
            elapsed += u64::from(stall);
        }
    }

    #[test]
    fn data_index_load_tag_matches_the_pinned_cached_ld_pairs() {
        // nemu64-test 9a8b9f7d CPURegisterDependency. The second pair
        // names A0 but emits LD A1, which matches the CACHE op field.
        for (load, cache, clocks) in [
            (0xdc6c_0000, 0xbc65_0000, 7), // independent
            (0xdc65_0000, 0xbc65_0000, 8), // rt = 5
            (0xdc6c_0000, 0xbd85_0000, 8), // rs = t4
        ] {
            let program = [
                0xdc60_0000, // ld zero, 0(v1) warms the indexed line
                0,
                load,
                cache,
                0,           // separate CACHE and MFC0
                0x4006_e000, // mfc0 a2, TagLo
            ];
            let mut machine = stall_probe(CACHED_CODE, &program);
            machine.cpu.gpr[3] = CACHED_CODE + 0x1000;
            // The loaded address aliases the index with a different PFN.
            machine.ram[0x1000..0x1008].copy_from_slice(&(CACHED_CODE + 0x3000).to_be_bytes());
            assert_eq!(run_probe(&mut machine, 2).retired, 2);
            let start = machine.cpu.time.ticks();
            let mut ir = stall_probe(CACHED_CODE, &program);
            ir.restore(&machine.snapshot());
            assert_eq!(run_probe(&mut machine, 2).retired, 2);
            assert_eq!(pending_stall(&machine), 5);
            assert_eq!(machine.cpu.time.ticks(), start + clocks - 5);
            assert_eq!(run_probe(&mut machine, 2).retired, 2);
            assert_eq!(machine.cpu.time.ticks(), start + clocks + 2);
            assert_eq!(machine.cpu.gpr[6], 0x1c0); // valid PFN 1
            let report = ir.run_integer_ir(RunRequest {
                instruction_budget: 4,
                event_at: None,
                stop_at: None,
            });
            assert_eq!(report.ir_retired, 4);
            assert_eq!(machine.state_digest(), ir.state_digest());
        }
    }

    #[test]
    fn data_index_load_tag_cost_excludes_instruction_tags_and_refused_operands() {
        let word = 0xbd05_0000; // cache Index Load Tag D, 0(t0)
        let mut machine = stall_probe(CACHED_CODE, &[0xbd04_0000, word]);
        machine.cpu.gpr[8] = UNCACHED_CODE;
        let start = machine.cpu.time.ticks();
        let report = run_probe(&mut machine, 2);
        assert_eq!(report.exit, ExecutionExit::UnsupportedInstruction { word });
        assert_eq!(report.retired, 1); // Index Load Tag I accepts KSEG1
        // Index Load Tag I takes six more clocks. The refused operation
        // takes none.
        assert_eq!(machine.cpu.time.ticks(), start + 44 + 1 + 6);
        assert_eq!(pending_stall(&machine), 0);
    }

    #[test]
    fn data_index_load_tag_preserves_the_dirty_line_through_a_partial_stall() {
        let program = [
            0xad09_1000, // sw t1, $1000(t0)
            0,
            0,
            0xbd05_3000, // cache Index Load Tag D, $3000(t0)
            0,
            0x400a_e000, // mfc0 t2, TagLo
            0x8d0b_1000, // lw t3, $1000(t0)
        ];
        let mut machine = stall_probe(CACHED_CODE, &program);
        machine.cpu.gpr[8] = CACHED_CODE;
        machine.cpu.gpr[9] = 0x1234_5678;
        machine.ram[0x1000..0x1004].fill(0);
        assert_eq!(run_probe(&mut machine, 4).retired, 4);
        let start = machine.cpu.time.ticks();
        let at = crate::GuestTime::from_ticks(start + 3);
        assert_eq!(
            machine.run(RunRequest {
                instruction_budget: 3,
                event_at: Some(at),
                stop_at: None,
            }),
            RunReport {
                exit: ExecutionExit::EventDue { at },
                retired: 0
            }
        );
        assert_eq!(machine.cop0.as_ref().unwrap().tag_lo, 0x1c0);
        assert_eq!(pending_stall(&machine), 2);
        let saved = crate::Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
        assert_eq!(run_probe(&mut machine, 3).retired, 3);
        assert_eq!(machine.cpu.time.ticks(), start + 8);
        assert_eq!(machine.cpu.gpr[10], 0x1c0);
        assert_eq!(machine.cpu.gpr[11], 0x1234_5678);
        assert_eq!(&machine.ram[0x1000..0x1004], &[0; 4]);
        assert_eq!(pending_stall(&machine), 0);
        let expected = machine.state_digest();
        machine.restore(&saved);
        assert_eq!(run_probe(&mut machine, 3).retired, 3);
        assert_eq!(machine.state_digest(), expected);
    }

    #[test]
    fn data_index_writeback_matches_clean_spaced_and_leading_accu64_sweeps() {
        // Accu64 #32 and the paired 16-line probe. Same warm loop with
        // either no dirty lines or sixteen, spaced or adjacent.
        let sweep = |stride: u32| {
            let mut program = vec![0];
            for index in 0u32..512 {
                let access = if index < 16 * stride && index.is_multiple_of(stride) {
                    0xad0a_0000 // sw t2, offset(t0)
                } else {
                    0x8d00_0000 // lw zero, offset(t0)
                };
                program.push(access | (index * 16));
            }
            program.push(0xbd74_0820); // cache Fill I, $820(t3) warms the timed loop
            program.push(0xbd74_0840); // also warm the closing Count's successor
            program.resize(0x820 / 4, 0);
            // Skip one final NOP after setup. Changing the phase before the
            // fills instead can be absorbed by their RCP admission times.
            program[0x814 / 4] = 0x1580_0002; // bnez t4, opening Count
            program.extend([
                0x400e_4800, // mfc0 t6, Count
                0,
                0,
                0xbd01_0000, // cache Index Writeback Invalidate D, 0(t0)
                0x2529_ffff, // addiu t1, t1, -1
                0x1520_fffd, // bnez t1, loop
                0x2508_0010, // addiu t0, t0, 16
                0x400f_4800, // mfc0 t7, Count
            ]);
            let mut samples = [0; 2];
            for (skip, sample) in samples.iter_mut().enumerate() {
                let mut machine = stall_probe(CACHED_CODE, &program);
                machine.cpu.gpr[8] = CACHED_CODE + 0x4000;
                machine.cpu.gpr[9] = 512;
                machine.cpu.gpr[10] = 0x1234_5678;
                machine.cpu.gpr[11] = CACHED_CODE;
                machine.cpu.gpr[12] = skip as u64;
                let budget = (program.len() - skip + 511 * 4) as u64;
                assert_eq!(run_probe(&mut machine, budget).retired, budget);
                assert_eq!(machine.cpu.gpr[8], CACHED_CODE + 0x6000);
                *sample = machine.cpu.gpr[15].wrapping_sub(machine.cpu.gpr[14]) as u32;
            }
            samples.sort_unstable();
            samples
        };
        let clean = sweep(0);
        assert_eq!(clean, [2561, 2562]);
        assert_eq!(sweep(32), [2593, 2594]);
        // Compare the quiet loop with the late hardware opening,
        // outside the large early contention peak.
        for (dense, base) in sweep(1).into_iter().zip(clean) {
            assert!((71..=73).contains(&(dense - base)));
        }
    }

    #[test]
    fn data_index_writeback_stalls_after_publishing_the_dirty_victim_once() {
        let program = [
            0xad09_0000, // sw t1, 0(t0)
            0,
            0,
            0xbd61_0000, // cache Index Writeback Invalidate D, 0(t3)
            0xbd61_0000, // same index, now invalid
            0x8d0a_0000, // lw t2, 0(t0)
        ];
        let mut machine = stall_probe(CACHED_CODE, &program);
        machine.cpu.gpr[8] = CACHED_CODE + 0x4000;
        machine.cpu.gpr[9] = 0x1234_5678;
        machine.cpu.gpr[11] = UNCACHED_CODE + 0x6000;
        machine.ram[0x4000..0x4010].fill(0x55);
        machine.ram[0x6000..0x6010].fill(0x66);
        assert_eq!(run_probe(&mut machine, 3).retired, 3);
        machine.ram[0x400c..0x4010].fill(0x77);
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        assert_eq!(&machine.ram[0x4000..0x4004], &0x1234_5678u32.to_be_bytes());
        assert_eq!(&machine.ram[0x4004..0x4010], &[0x55; 12]);
        assert_eq!(&machine.ram[0x6000..0x6010], &[0x66; 16]);
        assert_eq!(pending_stall(&machine), 10);
        let start = machine.cpu.time.ticks();
        let at = crate::GuestTime::from_ticks(start + 7);
        let request = RunRequest {
            instruction_budget: 2,
            event_at: Some(at),
            stop_at: None,
        };
        assert_eq!(
            machine.run(request),
            RunReport {
                exit: ExecutionExit::EventDue { at },
                retired: 0,
            }
        );
        assert_eq!(pending_stall(&machine), 3);
        machine.ram[0x4000..0x4004].fill(0x33);
        let saved = crate::Snapshot::from_bytes(&machine.snapshot_bytes(), &machine).unwrap();
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        assert_eq!(pending_stall(&machine), 4); // an invalid line
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        assert_eq!(machine.cpu.time.ticks(), start + 16);
        assert_eq!(machine.cpu.gpr[10], 0x3333_3333);
        assert_eq!(pending_stall(&machine), 41); // clean LW refill
        let expected = machine.state_digest();
        machine.restore(&saved);
        let resumed = machine.run_integer_ir(RunRequest {
            event_at: None,
            ..request
        });
        assert_eq!(resumed.ir_retired, 2);
        assert_eq!(machine.state_digest(), expected);
    }

    #[test]
    fn data_index_writeback_refused_before_any_effect_owes_no_clocks() {
        let word = 0xbd01_0000;
        let mut machine = stall_probe(
            CACHED_CODE,
            &[
                0xad09_0000, // sw t1, 0(t0)
                0x408a_e000, // mtc0 t2, TagLo
                0,
                0xbd09_0000, // cache Index Store Tag D, 0(t0)
                0,           // elapse its clocks
                word,
            ],
        );
        machine.cpu.gpr[8] = CACHED_CODE + 0x4000;
        machine.cpu.gpr[9] = 0x1234_5678;
        machine.cpu.gpr[10] = 0x0100_00c0; // dirty tag points outside RDRAM
        assert_eq!(run_probe(&mut machine, 5).retired, 5);
        let before = machine.state_digest();
        let report = run_probe(&mut machine, 1);
        assert_eq!(report.exit, ExecutionExit::UnsupportedInstruction { word });
        assert_eq!(report.retired, 0);
        assert_eq!(machine.state_digest(), before);
    }

    #[test]
    fn data_cache_hit_writeback_invalidate_matches_paired_console_controls() {
        // Accu64 #1418–1420 use the same Count reads and two resident
        // lines. Subtract the NOP control at the same opening phase.
        fn sample(dirty: u8, pair: [u32; 2], sync: u32, skip: u64) -> (u64, u32) {
            let program = [
                0,
                if dirty & 1 == 0 {
                    0x8e20_0000
                } else {
                    0xae2c_0000
                }, // lw zero / sw t4, 0(s1)
                if dirty & 2 == 0 {
                    0x8e40_0000
                } else {
                    0xae4c_0000
                }, // lw zero / sw t4, 0(s2)
                0xbdb4_0020, // cache Fill I, 32(t5)
                0xbdb4_0040, // warm the successor of the closing Count
                0x15c0_0002, // bnez t6, Count start (shift phase after fills)
                0,
                0,
                0x4008_4800, // mfc0 t0, Count
                0x0100_4825, // or t1, t0, zero
                0x0109_5023, // subu t2, t0, t1
                0,
                pair[0],
                pair[1],
                sync,
                0x400b_4800, // mfc0 t3, Count
            ];
            let mut machine = stall_probe(CACHED_CODE, &program);
            machine.cpu.gpr[12] = 0x1234_5678;
            machine.cpu.gpr[13] = CACHED_CODE;
            machine.cpu.gpr[14] = skip;
            machine.cpu.gpr[17] = CACHED_CODE + 0x000a_eaf0;
            machine.cpu.gpr[18] = CACHED_CODE + 0x0006_2bf0;
            let budget = program.len() as u64 - skip;
            assert_eq!(run_probe(&mut machine, budget).retired, budget);
            let elapsed = machine.cpu.gpr[11].wrapping_sub(machine.cpu.gpr[8]) as u32;
            (machine.cpu.gpr[10], elapsed)
        }

        // Hit Writeback Invalidate D, 0(s1) and 0(s2)
        let pair = [0xbe35_0000, 0xbe55_0000];
        for (mask, extra_count) in [(0, 6), (1, 8), (2, 8), (3, 10)] {
            let mut controls = [(0, 0); 2];
            for (skip, row) in controls.iter_mut().enumerate() {
                let (half, control) = sample(mask, [0, 0], 0, skip as u64);
                *row = (half, control);
                for sync in [0, 0x0000_000f] {
                    assert_eq!(
                        sample(mask, pair, sync, skip as u64),
                        (half, control + extra_count),
                        "mask={mask}, skip={skip}, sync={sync}"
                    );
                }
            }
            controls.sort_unstable();
            assert_eq!(controls, [(0, 4), (1, 3)]);
        }
    }

    #[test]
    fn cache_operations_take_their_measured_base_clocks() {
        // nemu64-test 2084333, "Timing: CACHE instruction operations", less
        // the issue clock. The target's line is absent from both caches.
        for (operation, clocks) in [
            (0x05, 6), // D Index Load Tag
            (0x09, 6), // D Index Store Tag
            (0x01, 5), // D Index Writeback Invalidate
            (0x11, 5), // D Hit Invalidate
            (0x15, 5), // D Hit Writeback Invalidate
            (0x19, 5), // D Hit Writeback
            (0x00, 6), // I Index Invalidate
            (0x04, 7), // I Index Load Tag
            (0x08, 7), // I Index Store Tag
            (0x10, 6), // I Hit Invalidate
            (0x18, 6), // I Hit Writeback
        ] {
            let word = 0xbd00_1000 | operation << 16;
            let mut machine = stall_probe(CACHED_CODE, &[word]);
            machine.cpu.gpr[8] = CACHED_CODE;
            assert_eq!(run_probe(&mut machine, 1).retired, 1);
            // The first instruction also owes its own line's fill.
            assert_eq!(pending_stall(&machine), 44 + clocks - 1, "{word:#x}");
        }

        // Create Dirty Exclusive D takes seven clocks for a clean or an
        // invalid line and five for a dirty one (Accu64 #1668). Another
        // line's dirty victim follows the writeback invalidates.
        let mut machine = stall_probe(
            CACHED_CODE,
            &[
                0,
                0xbd0d_1000,
                0xbd0d_1000,
                0xad00_1000, // sw zero, $1000(t0) dirties the created line
                0xbd0d_1000,
                0xbd0d_3000,
            ],
        );
        machine.cpu.gpr[8] = CACHED_CODE;
        for stall in [44, 6, 6, 0, 4, 10] {
            assert_eq!(run_probe(&mut machine, 1).retired, 1);
            assert_eq!(pending_stall(&machine), stall);
        }

        // Hit Invalidate I takes two more clocks for a line it holds (HCM1).
        let mut machine = stall_probe(CACHED_CODE, &[0, 0xbd14_1000, 0xbd10_1000, 0xbd10_1000]);
        machine.cpu.gpr[8] = CACHED_CODE;
        assert_eq!(run_probe(&mut machine, 2).retired, 2);
        for stall in [7, 5] {
            assert_eq!(run_probe(&mut machine, 1).retired, 1);
            assert_eq!(pending_stall(&machine), stall);
        }
    }

    #[test]
    fn data_cache_hit_writeback_trains_match_accu64() {
        // Accu64 HWI1. Clocks of a warm four-instruction loop over 25 lines,
        // less the one of its opening stamp.
        const LINES: u64 = 25;
        let train = |word: u32, dirty: &[u32]| {
            let mut program = vec![0];
            program.extend((0..LINES as u32).map(|line| {
                let load = if dirty.contains(&line) {
                    0xad0a_0000 // sw t2, offset(t0)
                } else {
                    0x8d00_0000 // lw zero, offset(t0)
                };
                load | (line * 16)
            }));
            program.push(0xbd74_0820); // cache Fill I, $820(t3) warms the loop
            program.resize(0x820 / 4, 0);
            program.extend([
                word,
                0x2529_ffff, // addiu t1, t1, -1
                0x1520_fffd, // bnez t1, loop
                0x2508_0010, // addiu t0, t0, 16
            ]);
            let mut machine = stall_probe(CACHED_CODE, &program);
            machine.cpu.gpr[8] = CACHED_CODE + 0x4000;
            machine.cpu.gpr[9] = LINES;
            machine.cpu.gpr[11] = CACHED_CODE;
            assert_eq!(run_probe(&mut machine, 0x820 / 4).retired, 0x820 / 4);
            let start = machine.cpu.time.ticks() + u64::from(pending_stall(&machine));
            assert_eq!(run_probe(&mut machine, LINES * 4).retired, LINES * 4);
            machine.cpu.time.ticks() + u64::from(pending_stall(&machine)) - start
        };
        let (write_back, invalidate) = (0xbd19_0000, 0xbd15_0000);
        assert_eq!(train(0, &[]), 100);
        assert_eq!(train(write_back | 0x2000, &[]), 200); // other tags
        for (dirty, kept, dropped) in [
            (&[][..], 200, 250),
            (&[24], 206, 254),
            (&[0, 8, 16, 24], 224, 266),
            (&[21, 22, 23, 24], 224, 266),
        ] {
            assert_eq!(train(write_back, dirty), kept, "{dirty:?}");
            assert_eq!(train(invalidate, dirty), dropped, "{dirty:?}");
        }
        // Inferred. A long dirty train settles at the 21 clocks per line of
        // the indexed operation.
        let every: Vec<u32> = (0..25).collect();
        assert_eq!(train(write_back, &every), 4 * 14 + 16 + 20 * 21);
    }

    #[test]
    fn data_cache_hit_operations_charge_by_operation_and_resident_state() {
        let original = 0x1234_5678u32;
        let dirty = 0x2345_6789u32;
        let replacement = 0x3456_789au32;
        // Each operation starts on a clean line and runs again on a dirty line.
        for (operation, store_fill, write_back, repeat, load_fill, published, loaded) in [
            (0xbd15_1000, 38, 10, 4, 41, dirty, replacement), // Hit Writeback Invalidate D
            (0xbd19_1000, 0, 10, 4, 0, dirty, dirty),         // Hit Writeback D
            // Hit Invalidate D. The reload retires at clock 150, an RCP
            // edge, so the 22-clock row hit takes 33 more CPU clocks.
            (0xbd11_1000, 38, 6, 4, 33, original, replacement), // Hit Invalidate D
        ] {
            let program = [
                0x8d09_1000,        // lw t1, $1000(t0): fill the line clean
                operation,          // clean hit
                0xad0a_1000,        // sw t2, $1000(t0): dirty the line
                operation + 0x2000, // $3000(t0): same index, different tag
                operation,          // dirty hit
                operation,          // retained clean line or invalid line
                0x8d02_1000,        // lw v0, $1000(t0)
            ];
            let mut machine = stall_probe(CACHED_CODE, &program);
            machine.cpu.gpr[8] = CACHED_CODE;
            machine.cpu.gpr[10] = u64::from(dirty);
            let target = 0x1000..0x1004;
            machine.ram[target.clone()].copy_from_slice(&original.to_be_bytes());

            assert_eq!(run_probe(&mut machine, 2).retired, 2);
            let clean = if operation == 0xbd19_1000 { 4 } else { 6 };
            assert_eq!(pending_stall(&machine), clean, "clean hit {operation:#x}");
            assert_eq!(run_probe(&mut machine, 1).retired, 1);
            assert_eq!(
                pending_stall(&machine),
                store_fill,
                "store after {operation:#x}"
            );
            assert_eq!(run_probe(&mut machine, 1).retired, 1);
            assert_eq!(pending_stall(&machine), 4, "tag miss {operation:#x}");
            assert_eq!(machine.ram[target.clone()], original.to_be_bytes());

            let retired_at = machine.cpu.time.ticks() + 4 + 1;
            assert_eq!(run_probe(&mut machine, 1).retired, 1);
            assert_eq!(machine.cpu.time.ticks(), retired_at);
            assert_eq!(
                pending_stall(&machine),
                write_back,
                "dirty hit {operation:#x}"
            );
            assert_eq!(machine.ram[target.clone()], published.to_be_bytes());

            if write_back != 0 {
                let at = crate::GuestTime::from_ticks(retired_at + u64::from(write_back) - 1);
                assert_eq!(
                    machine.run(RunRequest {
                        stop_at: None,
                        instruction_budget: 1,
                        event_at: Some(at),
                    }),
                    RunReport {
                        exit: ExecutionExit::EventDue { at },
                        retired: 0,
                    }
                );
                assert_eq!(machine.cpu.time, at);
                assert_eq!(machine.cpu.pc, VirtualAddress(CACHED_CODE + 20));
                assert_eq!(pending_stall(&machine), 1);
            }

            // A backing-memory update distinguishes the retained clean line
            // from one that must be refilled. The repeat CACHE must leave it alone.
            machine.ram[target.clone()].copy_from_slice(&replacement.to_be_bytes());
            assert_eq!(run_probe(&mut machine, 1).retired, 1);
            assert_eq!(
                machine.cpu.time.ticks(),
                retired_at + u64::from(write_back) + 1
            );
            assert_eq!(pending_stall(&machine), repeat, "repeat {operation:#x}");
            assert_eq!(machine.ram[target], replacement.to_be_bytes());
            assert_eq!(run_probe(&mut machine, 1).retired, 1);
            assert_eq!(
                pending_stall(&machine),
                load_fill,
                "reload after {operation:#x}"
            );
            assert_eq!(machine.cpu.register(2), Some(u64::from(loaded)));
        }
    }

    #[test]
    fn uncached_fetch_and_loads_stall_while_a_buffered_sb_and_failed_sc_do_not() {
        let program = [
            0x3c08_a000, // lui t0, $a000
            0xdd09_0100, // ld t1, $100(t0)
            0x890a_0101, // lwl t2, $101(t0)
            0xa109_0200, // sb t1, $200(t0)
            0xe10b_0100, // sc t3, $100(t0): LLBit clear, so no access
        ];
        let mut machine = stall_probe(UNCACHED_CODE, &program);
        let fetch = 38;
        for (index, stall) in [fetch, fetch + 38, fetch + 38, fetch, fetch]
            .into_iter()
            .enumerate()
        {
            assert_eq!(run_probe(&mut machine, 1).retired, 1, "word {index}");
            assert_eq!(pending_stall(&machine), stall, "word {index}");
        }
        assert_eq!(machine.cpu.register(11), Some(0));
    }

    #[test]
    fn uncached_rom_data_reads_use_the_live_pi_domain_timing() {
        let program = [
            0x9d02_0000, // lwu v0, 0(t0)
            0x9503_0022, // lhu v1, $22(t0)
            0xad20_0014, // sw zero, DOM1_LAT
            0xad20_0018, // sw zero, DOM1_PWD
            0xad20_001c, // sw zero, DOM1_PGS
            0xad20_0020, // sw zero, DOM1_RLS
            0x9d04_0000, // lwu a0, 0(t0)
            0x9105_0021, // lbu a1, $21(t0)
            0x9506_0022, // lhu a2, $22(t0)
            0x2407_0001, // addiu a3, zero, 1
        ];
        let mut machine = stall_probe(UNCACHED_CODE, &program);
        machine.cpu.gpr[8] = UNCACHED_ROM;
        machine.cpu.gpr[9] = 0xffff_ffff_a460_0000;

        // The fixture's header gives 512-byte pages and 125 RCP clocks
        // for two halfwords in one page, rounding 187.5 PClocks up to 188.
        let start = machine.cpu.time.ticks();
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        assert_eq!(machine.cpu.time.ticks(), start + 1);
        assert_eq!(machine.cpu.register(2), Some(0x8037_1240));
        assert_eq!(pending_stall(&machine), 38 + 188);
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        assert_eq!(machine.cpu.register(3), Some(0x7261));
        assert_eq!(pending_stall(&machine), 38 + 188);

        assert_eq!(run_probe(&mut machine, 4).retired, 4);
        // With all four fields cleared, a single page costs 29 PClocks
        // before the 38-clock floor. The odd byte aligns down to $20.
        // The halfword at $22 reads across two four-byte pages in 51 clocks.
        for (register, value, stall) in [(4, 0x8037_1240, 38), (5, 0x69, 38), (6, 0x7261, 51)] {
            assert_eq!(run_probe(&mut machine, 1).retired, 1);
            assert_eq!(machine.cpu.register(register), Some(value));
            assert_eq!(pending_stall(&machine), 38 + stall);
        }

        let retired_at = machine.cpu.time.ticks();
        let at = crate::GuestTime::from_ticks(retired_at + 88);
        assert_eq!(
            machine.run(RunRequest {
                stop_at: None,
                instruction_budget: 1,
                event_at: Some(at),
            }),
            RunReport {
                exit: ExecutionExit::EventDue { at },
                retired: 0,
            }
        );
        assert_eq!(pending_stall(&machine), 1);
        let mut replay = Machine::new(VirtualAddress(0));
        replay.restore(&machine.snapshot());
        for candidate in [&mut machine, &mut replay] {
            assert_eq!(run_probe(candidate, 1).retired, 1);
            assert_eq!(candidate.cpu.time.ticks(), retired_at + 90);
            assert_eq!(candidate.cpu.register(7), Some(1));
        }
        assert_eq!(machine.state_digest(), replay.state_digest());
    }

    #[test]
    fn uncached_rom_fetch_and_forwarded_write_keep_fixed_stalls() {
        // The fixture has a NOP in the second header word.
        let mut fetch = stall_probe(UNCACHED_ROM + 4, &[]);
        assert_eq!(run_probe(&mut fetch, 1).retired, 1);
        assert_eq!(pending_stall(&fetch), 38);

        let program = [
            0xad0a_0004, // sw t2, 4(t0)
            0x9d02_0000, // lwu v0, 0(t0): pending write latch
            0x9d03_0000, // lwu v1, 0(t0): immutable ROM
        ];
        let mut machine = stall_probe(UNCACHED_CODE, &program);
        machine.cpu.gpr[8] = UNCACHED_ROM;
        machine.cpu.gpr[10] = 0x1234_5678;
        let status = PhysicalAddress(0x0460_0010);
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        assert_eq!(pending_stall(&machine), 76);
        assert_eq!(machine.pi.as_ref().unwrap().read_word(status), Some(2));
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        assert_eq!(machine.cpu.register(2), Some(0x1234_5678));
        assert_eq!(pending_stall(&machine), 76);
        assert_eq!(machine.pi.as_ref().unwrap().read_word(status), Some(4)); // PBA1 ERROR
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        assert_eq!(machine.cpu.register(3), Some(0x8037_1240));
        assert_eq!(pending_stall(&machine), 38 + 188);
    }

    #[test]
    fn uncached_rom_data_reads_during_pi_dma_keep_the_fixed_stall() {
        let program = [
            0xad2c_0000, // sw t4, PI_DRAM_ADDR
            0xad2a_0004, // sw t2, PI_CART_ADDR
            0xad2b_000c, // sw t3, PI_WR_LEN
            0x9d02_0000, // lwu v0, 0(t0): read ROM during the DMA
        ];
        let mut machine = stall_probe(UNCACHED_CODE, &program);
        machine.cpu.gpr[8] = UNCACHED_ROM;
        machine.cpu.gpr[9] = 0xffff_ffff_a460_0000;
        machine.cpu.gpr[10] = 0x1000_0040;
        machine.cpu.gpr[11] = 0x7f; // 128 bytes from inside the fixture.
        machine.cpu.gpr[12] = 0x200;
        assert_eq!(run_probe(&mut machine, 3).retired, 3);
        assert!(!machine.pi.as_ref().unwrap().dma_idle());
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        assert_eq!(machine.cpu.register(2), Some(0)); // unprimed PI latch
        assert_eq!(pending_stall(&machine), 76);
        let pi = machine.pi.as_ref().unwrap();
        assert!(!pi.dma_idle());
        assert_eq!(pi.read_word(PhysicalAddress(0x0460_0034)), Some(0));
        assert_eq!(pi.read_word(PhysicalAddress(0x0460_0010)), Some(5)); // ERROR | DMA_BUSY
    }

    #[test]
    fn a_request_can_stop_inside_a_stall_and_resume_from_a_snapshot() {
        let mut machine = stall_probe(UNCACHED_CODE, &[0, 0x2408_0001, 0]);
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        let retired_at = machine.cpu.time;
        let at = crate::GuestTime::from_ticks(retired_at.ticks() + 10);
        assert_eq!(
            machine.run(RunRequest {
                stop_at: None,
                instruction_budget: 1,
                event_at: Some(at),
            }),
            RunReport {
                exit: ExecutionExit::EventDue { at },
                retired: 0
            }
        );
        assert_eq!(pending_stall(&machine), 28);
        let mut replay = Machine::new(VirtualAddress(0));
        replay.restore(&machine.snapshot());
        assert_eq!(replay.state_digest(), machine.state_digest());
        for candidate in [&mut machine, &mut replay] {
            assert_eq!(run_probe(candidate, 1).retired, 1);
            assert_eq!(candidate.cpu.time.ticks(), retired_at.ticks() + 38 + 1);
            assert_eq!(candidate.cpu.register(8), Some(1));
        }
        assert_eq!(machine.state_digest(), replay.state_digest());
    }

    #[test]
    fn a_vi_line_becomes_visible_on_its_due_tick_during_a_cpu_stall() {
        let mut machine = stall_probe(UNCACHED_CODE, &[0; 102]);
        let vi = machine.vi.as_mut().unwrap();
        vi.write(0, 2); // Enable 16-bit output.
        vi.write(3, 2); // Interrupt on line 1.
        vi.write(6, 525); // Progressive NTSC.
        vi.write(8, 3093); // First active line's horizontal leap.
        vi.write(10, 0x0002_0008); // Begin the active image on line 1.

        // The modeled startup delay is 2,048 VI clocks. Convert it to
        // PClocks independently of the scheduler's advertised deadline.
        let line = (2048u64 * 93_750_000).div_ceil(48_681_818);
        assert_eq!(run_probe(&mut machine, 102).retired, 102);
        let retired_at = 1 + 101 * 39; // First NOP, then 38 + 1 clocks each.
        assert_eq!(machine.cpu.time.ticks(), retired_at);
        assert_eq!(pending_stall(&machine), 38);
        let pc = machine.cpu.pc;
        let mut replay = Machine::new(VirtualAddress(0));
        replay.restore(&machine.snapshot());

        let check = |candidate: &mut Machine, tick, current, irq| {
            let at = crate::GuestTime::from_ticks(tick);
            assert_eq!(
                candidate.run(RunRequest {
                    stop_at: None,
                    instruction_budget: 1,
                    event_at: Some(at),
                }),
                RunReport {
                    exit: ExecutionExit::EventDue { at },
                    retired: 0
                }
            );
            assert_eq!(candidate.cpu.pc, pc);
            assert_eq!(candidate.cpu.time, at);
            assert_eq!(pending_stall(candidate), 38 - (tick - retired_at) as u32);
            let vi = candidate.vi.as_ref().unwrap();
            assert_eq!(vi.read(4), current, "VI_V_CURRENT at {tick}");
            assert_eq!(vi.interrupt_pending(), irq, "VI interrupt at {tick}");
            assert_eq!(vi.field_started_at(line), irq, "VI field start at {tick}");
            assert!(!vi.field_started_at(line - 1));
            assert!(!vi.field_started_at(line + 1));
        };

        check(&mut machine, line - 1, 0, false);
        check(&mut machine, line, 2, true);
        check(&mut machine, line + 1, 2, true);
        // The replay crosses the VI deadline within one request. A caller
        // stop on the previous tick would force a scheduling refresh.
        check(&mut replay, line + 1, 2, true);
        assert_eq!(machine.state_digest(), replay.state_digest());
    }

    #[test]
    fn uncached_reads_observe_an_sp_dma_beat_during_the_first_stall() {
        let engines: [fn(&mut Machine, RunRequest) -> RunReport; 2] =
            [Machine::run, |machine, request| {
                let report = machine.run_integer_ir(request);
                assert_eq!(report.ir_retired, report.run.retired);
                report.run
            }];
        let request = RunRequest {
            stop_at: None,
            instruction_budget: 1,
            event_at: None,
        };
        let completed_load = RunReport {
            exit: ExecutionExit::BudgetExhausted,
            retired: 1,
        };
        for run in engines {
            let mut machine = stall_probe(
                UNCACHED_CODE,
                &[
                    0x8d02_0000, // lw v0, 0(t0)
                    0x8d03_0000, // lw v1, 0(t0)
                ],
            );
            machine.cpu.gpr[8] = 0xffff_ffff_a000_1200; // Uncached RDRAM.
            machine.cpu.gpr[3] = 0;
            machine.cop0.as_mut().unwrap().status &= !1; // IE
            let target = 0x1200..0x1208;
            let before = [1, 2, 3, 4, 5, 6, 7, 8];
            let after = [0x10, 0x20, 0x30, 0x40, 0x50, 0x60, 0x70, 0x80];
            machine.ram[target.clone()].copy_from_slice(&before);

            let sp = machine.rsp.as_mut().unwrap();
            assert!(sp.cpu_clock_idle());
            assert!(sp.write_local_word(PhysicalAddress(0x0400_0000), 0x1020_3040));
            assert!(sp.write_local_word(PhysicalAddress(0x0400_0004), 0x5060_7080));
            assert!(sp.write_reg(PhysicalAddress(0x0404_0000), 0));
            assert!(sp.write_reg(PhysicalAddress(0x0404_0004), target.start as u32));
            assert!(sp.write_reg(PhysicalAddress(0x0404_000c), 7)); // WR_LEN: one eight-byte beat.

            let start = machine.cpu.time.ticks();
            let mut uninterrupted = Machine::new(VirtualAddress(0));
            uninterrupted.restore(&machine.snapshot());
            assert_eq!(run(&mut machine, request), completed_load);
            assert_eq!(machine.cpu.time.ticks(), start + 1);
            assert_eq!(machine.cpu.register(2), Some(0x0102_0304));
            assert_eq!(machine.ram[target.clone()], before);
            assert!(machine.rsp.as_ref().unwrap().dma_active());
            // Uncached fetch owes 38 ticks and the RDRAM word load owes 31.
            assert_eq!(pending_stall(&machine), 69);
            let mut restored = Machine::new(VirtualAddress(0));
            restored.restore(&machine.snapshot());

            // The first DMA beat lands 25 CPU ticks after WR_LEN, counting
            // the load's retirement, inside the still-owed stall.
            let at = crate::GuestTime::from_ticks(start + 25);
            assert_eq!(
                run(
                    &mut machine,
                    RunRequest {
                        event_at: Some(at),
                        ..request
                    }
                ),
                RunReport {
                    exit: ExecutionExit::EventDue { at },
                    retired: 0
                }
            );
            assert_eq!(machine.cpu.time, at);
            assert_eq!(machine.cpu.pc, VirtualAddress(UNCACHED_CODE + 4));
            assert_eq!(machine.cpu.register(3), Some(0));
            assert_eq!(pending_stall(&machine), 45);
            assert_eq!(machine.ram[target.clone()], after);
            assert!(!machine.rsp.as_ref().unwrap().dma_active());

            // The restored request crosses the DMA deadline without a caller stop.
            for candidate in [&mut machine, &mut restored] {
                assert_eq!(run(candidate, request), completed_load);
            }
            assert_eq!(
                run(
                    &mut uninterrupted,
                    RunRequest {
                        instruction_budget: 2,
                        ..request
                    }
                ),
                RunReport {
                    retired: 2,
                    ..completed_load
                }
            );
            for candidate in [&machine, &restored, &uninterrupted] {
                assert_eq!(candidate.cpu.time.ticks(), start + 1 + 69 + 1);
                assert_eq!(candidate.cpu.register(2), Some(0x0102_0304));
                assert_eq!(candidate.cpu.register(3), Some(0x1020_3040));
                assert_eq!(candidate.ram[target.clone()], after);
                assert!(!candidate.rsp.as_ref().unwrap().dma_active());
                assert_eq!(pending_stall(candidate), 69);
            }
            assert_eq!(machine.state_digest(), restored.state_digest());
            assert_eq!(machine.state_digest(), uninterrupted.state_digest());
        }
    }

    #[test]
    fn an_interrupt_waits_for_the_stall_and_random_skips_it() {
        let mut machine = stall_probe(UNCACHED_CODE, &[0, 0]);
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        let retired_at = machine.cpu.time.ticks();
        let random = machine.cop0.as_ref().unwrap().tlb.read_word(1);
        let cop0 = machine.cop0.as_mut().unwrap();
        // Count matches Compare 20 ticks into the 38-tick stall.
        cop0.compare = ((retired_at + 20) / 2) as u32 + cop0.count_offset;
        cop0.status |= 0x8001; // IM7 | IE
        let report = run_probe(&mut machine, 1);
        assert_eq!(report.exit, ExecutionExit::InterruptDelivered);
        assert_eq!(report.retired, 0);
        assert_eq!(machine.cpu.time.ticks(), retired_at + 38);
        assert_eq!(machine.cop0.as_ref().unwrap().tlb.read_word(1), random);
    }

    #[test]
    fn a_refused_access_charges_no_stall() {
        // A store to unmapped RCP space stops before effects.
        let program = [0x3c08_a4f0, 0xad00_0000];
        let mut machine = stall_probe(UNCACHED_CODE, &program);
        assert_eq!(run_probe(&mut machine, 1).retired, 1);
        let at = crate::GuestTime::from_ticks(machine.cpu.time.ticks() + 38);
        assert_eq!(
            machine
                .run(RunRequest {
                    stop_at: None,
                    instruction_budget: 1,
                    event_at: Some(at),
                })
                .exit,
            ExecutionExit::EventDue { at }
        );
        let before = machine.state_digest();
        let report = run_probe(&mut machine, 1);
        assert!(
            matches!(report.exit, ExecutionExit::UnsupportedAddress { .. }),
            "{report:?}"
        );
        assert_eq!(report.retired, 0);
        assert_eq!(machine.state_digest(), before);
    }

    /// Device and RSP-phase probes count exact retirements between their
    /// accesses. Run them at one tick per retirement, so memory stalls do
    /// not move those events; the stall model has its own tests.
    fn without_memory_stalls(machine: &mut Machine) {
        machine.cpu_stall = None;
    }

    fn cpu_rsp_probe(cpu_program: &[u32], rsp_program: &[u32]) -> Machine {
        // Run the CPU from uncached RDRAM, independent of SP local memory,
        // using the cartridge handoff device state.
        let mut machine = handoff_with_probe(&[]);
        without_memory_stalls(&mut machine);
        machine.cpu.pc = VirtualAddress(0xffff_ffff_a000_0000);
        for (i, &word) in cpu_program.iter().enumerate() {
            machine.ram[4 * i..4 * i + 4].copy_from_slice(&word.to_be_bytes());
        }
        let rsp = machine.rsp.as_mut().unwrap();
        for (i, &word) in rsp_program.iter().enumerate() {
            assert!(rsp.write_local_word(PhysicalAddress(0x0400_1000 + i as u32 * 4), word));
        }
        machine
    }

    fn install_probe(machine: &mut Machine, program: &[u32]) {
        prepare_probe_rdram(machine);
        write_dmem_probe(machine, program);
    }

    fn prepare_chip_register_bus(ri: &mut crate::ri::RdramInterface) {
        for (offset, word) in [(4, 0x40), (8, 0), (12, 0x14), (0, 0x0e)] {
            assert!(ri.write_word(PhysicalAddress(0x0470_0000 + offset), word));
        }
        assert!(ri.write_broadcast_delay(PhysicalAddress(0x03f8_0008), 0x1808_2838, Some(16)));
    }

    fn prepare_probe_rdram(machine: &mut Machine) {
        if machine
            .rdram_map()
            .covers(0, Machine::BASE_RDRAM_BYTES as u32)
        {
            return;
        }
        // The synthetic CPU and device probes skip chip discovery. Set
        // up the normal digital two-chip layout before accessing RAM.
        let ri = machine.ri.as_mut().unwrap();
        prepare_chip_register_bus(ri);
        for (address, word) in [
            (0x03f0_0004, 0x1000_0000), // first disabled chip moves to ID 4
            (0x03f0_100c, 0x4600_0000), // enable ID 4
            (0x03f0_0004, 0x0800_0000), // remaining chip moves to ID 2
            (0x03f0_080c, 0x4600_0000), // enable ID 2
            (0x03f0_1004, 0),           // first chip moves to ID 0
        ] {
            assert!(ri.write_chip_word(PhysicalAddress(address), word));
        }
    }

    fn write_dmem_probe(machine: &mut Machine, program: &[u32]) {
        // Exercise the authenticated handoff's device state with an authored
        // guest probe independent of the remaining libdragon IPL3 code.
        let rsp = machine.rsp.as_mut().unwrap();
        for (index, &word) in program.iter().enumerate() {
            assert!(
                rsp.write_local_word(PhysicalAddress(IPL3_DMEM_START + 4 * index as u32), word)
            );
        }
    }

    fn run_probe(machine: &mut Machine, budget: u64) -> RunReport {
        machine.run(RunRequest {
            stop_at: None,
            instruction_budget: budget,
            event_at: None,
        })
    }

    fn finish_polling_probe(machine: &mut Machine, words: usize) {
        let report = machine.run(RunRequest {
            stop_at: Some(VirtualAddress(IPL3_ENTRY.0 + words as u64 * 4)),
            instruction_budget: 65_536,
            event_at: None,
        });
        assert_eq!(report.exit, ExecutionExit::ReachedPc, "{report:?}");
    }

    fn save_fixture(code: u8) -> Vec<u8> {
        let mut rom = include_bytes!("../tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
        rom[0x3c..0x3e].copy_from_slice(b"ED");
        rom[0x3e] = b'P';
        rom[0x3f] = code << 4;
        rom
    }

    fn run_sram_transfer(machine: &mut Machine, cart_address: u32, length_store: u32) {
        let probe = [
            0x3c08_a460,                           // lui t0, $a460 (PI)
            0x3409_0200,                           // ori t1, zero, $200
            0xad09_0000,                           // sw t1, PI_DRAM_ADDR
            0x3c09_0000 | (cart_address >> 16),    // lui t1, SRAM address upper
            0x3529_0000 | (cart_address & 0xffff), // ori t1, SRAM address lower
            0xad09_0004,                           // sw t1, PI_CART_ADDR
            0x3409_0007,                           // ori t1, zero, 7 (transfer eight bytes)
            length_store,
            0x8d0a_0010, // lw t2, PI_STATUS
            0x314a_0001, // andi t2, t2, DMA_BUSY
            0x1540_fffd, // bne t2, zero, poll
            0,
        ];
        install_probe(machine, &probe);
        let report = machine.run(RunRequest {
            stop_at: Some(VirtualAddress(IPL3_ENTRY.0 + probe.len() as u64 * 4)),
            instruction_budget: 512,
            event_at: None,
        });
        assert_eq!(report.exit, ExecutionExit::ReachedPc);
    }

    #[test]
    fn cold_sram_restart_recovers_bytes_written_by_the_guest() {
        let rom = save_fixture(3);
        let image = CartridgeImage::from_bytes(rom.clone()).unwrap();
        let mut first = Machine::start_cartridge_ipl3(image).unwrap();
        prepare_probe_rdram(&mut first);
        let data = [0xde, 0xad, 0xbe, 0xef, 0x08, 0x17, 0x00, 0xff];
        for (index, byte) in data.into_iter().enumerate() {
            first
                .record_test_write(PhysicalAddress(0x200 + index as u32), byte)
                .unwrap();
        }
        run_sram_transfer(&mut first, 0x0800_0000, 0xad09_0008); // sw t1, PI_RD_LEN
        let committed = first.cartridge_sram().unwrap();
        assert_eq!(committed[..8], data);

        let image = CartridgeImage::from_bytes(rom).unwrap();
        let mut restarted =
            Machine::start_cartridge_ipl3_with_save(image, Box::new(*committed)).unwrap();
        assert_eq!(restarted.observe_cpu().register(20), Some(0)); // PAL
        run_sram_transfer(&mut restarted, 0x0800_0000, 0xad09_000c); // sw t1, PI_WR_LEN
        assert_eq!(
            restarted.observe_bytes(PhysicalAddress(0x200), 8),
            Some(&data[..])
        );
    }

    #[test]
    fn cold_linear_sram_import_supplies_the_last_guest_readable_doubleword() {
        let mut rom = save_fixture(6);
        for chunk in rom.as_chunks_mut::<2>().0 {
            chunk.reverse();
        }
        let data = [0x10, 0x87, 0x25, 0x4b, 0xc8, 0xde, 0x36, 0x9a];
        let mut contents = vec![0x6c; 128 * 1024];
        contents[0x1fff8..].copy_from_slice(&data);
        let mut machine = Machine::start_cartridge_ipl3_with_save(
            CartridgeImage::from_bytes(rom).unwrap(),
            contents.into_boxed_slice(),
        )
        .unwrap();
        assert_eq!(machine.observe_cpu().register(20), Some(0)); // PAL
        assert!(machine.cartridge_sram().is_none());
        run_sram_transfer(&mut machine, 0x0801_fff8, 0xad09_000c);
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(0x200), 8),
            Some(data.as_slice())
        );
    }

    #[test]
    fn cold_save_import_uses_each_declared_capacity_and_preserves_raw_byte_order() {
        for (code, bytes, dump_unit) in [(1, 512, 2), (2, 2048, 4), (5, 128 * 1024, 4)] {
            let mut rom = save_fixture(code);
            for unit in rom.chunks_exact_mut(dump_unit) {
                unit.reverse();
            }
            let erased =
                Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(rom.clone()).unwrap())
                    .unwrap();
            let explicit_erased = Machine::start_cartridge_ipl3_with_save(
                CartridgeImage::from_bytes(rom.clone()).unwrap(),
                vec![0xff; bytes].into_boxed_slice(),
            )
            .unwrap();
            assert_eq!(erased.state_digest(), explicit_erased.state_digest());

            let mut data = vec![0x35; bytes].into_boxed_slice();
            data[..4].copy_from_slice(&[0x11, 0x22, 0xf0, 0xbe]);
            data[bytes - 1] = 0x7f;
            let imported = Machine::start_cartridge_ipl3_with_save(
                CartridgeImage::from_bytes(rom).unwrap(),
                data.clone(),
            )
            .unwrap();
            let observed = if code == 5 {
                imported.cartridge_flashram().unwrap().as_slice()
            } else {
                assert_eq!(imported.cartridge_eeprom().is_some(), code == 1);
                imported.cartridge_eeprom_bytes().unwrap()
            };
            assert_eq!(observed, data.as_ref());
            assert_ne!(imported.state_digest(), erased.state_digest());
        }
    }

    #[test]
    fn cold_save_import_rejects_undeclared_or_wrong_size_saves_and_authenticates_ipl3() {
        for code in [0, 7] {
            let image = CartridgeImage::from_bytes(save_fixture(code)).unwrap();
            assert!(matches!(
                Machine::start_cartridge_ipl3_with_save(image, vec![0; 512].into_boxed_slice()),
                Err(Ipl3BootError::SaveNotDeclared)
            ));
        }
        for (code, capacity) in [(2, 2048), (4, 96 * 1024), (6, 128 * 1024)] {
            let image = CartridgeImage::from_bytes(save_fixture(code)).unwrap();
            assert!(matches!(
                Machine::start_cartridge_ipl3_with_save(image, vec![0; 512].into_boxed_slice()),
                Err(Ipl3BootError::SaveSizeMismatch { expected, actual: 512 }) if expected == capacity
            ));
        }

        let mut rom = save_fixture(1);
        rom[0x40] ^= 1;
        let image = CartridgeImage::from_bytes(rom).unwrap();
        assert!(matches!(
            Machine::start_cartridge_ipl3_with_save(image, vec![0; 512].into_boxed_slice()),
            Err(Ipl3BootError::ChecksumMismatch { .. })
        ));
    }

    #[test]
    fn handoff_uses_the_console_audio_clock() {
        // First sample after ceil(1104 * 93,750,000 / VI clock) ticks.
        for (country, clock, ticks) in [
            (b'P', 49_656_530, 2085),
            (b'E', 48_681_818, 2127),
            (b'B', 48_628_316, 2129),
        ] {
            let mut image = include_bytes!("../tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
            image[0x3e] = country;
            let mut machine =
                Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(image).unwrap()).unwrap();
            without_memory_stalls(&mut machine);
            install_probe(
                &mut machine,
                &[
                    0x3c08_a450, // lui t0, $a450 (AI)
                    0x3c09_a000, // lui t1, $a000 (uncached RAM)
                    0x3c0a_1234, // lui t2, $1234
                    0x354a_abcd, // ori t2, t2, $abcd
                    0xad2a_0200, // sw t2, $200(t1), first stereo frame
                    0x340b_044f, // ori t3, zero, 1103
                    0xad0b_0010, // sw t3, AI_DACRATE
                    0x340b_000f, // ori t3, zero, 15
                    0xad0b_0014, // sw t3, AI_BITRATE
                    0x340b_0001, // ori t3, zero, 1
                    0xad0b_0008, // sw t3, AI_CONTROL
                    0x340b_0200, // ori t3, zero, $200
                    0xad0b_0000, // sw t3, AI_DRAM_ADDR
                    0x340b_0008, // ori t3, zero, 8
                    0xad0b_0004, // sw t3, AI_LEN
                    0x340b_0001, // ori t3, zero, 1
                    0xad0b_0008, // sw t3, AI_CONTROL again while busy
                    0x1000_ffff, // beq zero, zero, .
                    0,
                ],
            );
            assert_eq!(
                run_probe(&mut machine, 15 + ticks - 1),
                RunReport {
                    exit: ExecutionExit::BudgetExhausted,
                    retired: 15 + ticks - 1
                }
            );
            assert!(machine.audio_samples().is_none());
            assert_eq!(run_probe(&mut machine, 1).retired, 1);
            let audio = machine.audio_samples().unwrap();
            assert_eq!((audio.clock_hz, audio.clocks_per_sample), (clock, 1104));
            assert_eq!(audio.samples, [[0x1234, -21555]]);
        }
    }

    #[test]
    fn cold_pif_control_word_accepts_boot_termination_and_keeps_the_running_flag() {
        // The pinned SM5 boot model clears the post-checksum command, and
        // libultra reads the last word, sets bit 3 and writes it back.
        let mut machine = handoff_with_probe(&[
            0x3c08_bfc0, // lui t0, $bfc0, PIF
            0x3c09_a480, // lui t1, $a480, SI
            0x8d02_07fc, // lw v0, PIF RAM last word
            0x344a_0008, // ori t2, v0, 8
            0xad0a_07fc, // sw t2, PIF RAM last word
            0x8d23_0018, // lw v1, SI_STATUS while write pending
            0x8d04_07fc, // lw a0, PIF control cleared on completion
            0x8d25_0018, // lw a1, SI_STATUS with the completed interrupt
            0xad0a_07fc, // sw t2, bit 3 again in running mode
            0x8d06_07fc, // lw a2, waits for WR4B and sees the running flag
            0x8d25_0018, // lw a1, SI_STATUS after the flag write completes
        ]);
        without_memory_stalls(&mut machine);
        assert_eq!(
            run_probe(&mut machine, 5),
            RunReport {
                exit: ExecutionExit::BudgetExhausted,
                retired: 5
            }
        );
        assert_eq!(machine.observe_cpu().register(2), Some(0));
        let mut replay = Machine::new(VirtualAddress(0));
        replay.restore(&machine.snapshot());
        for candidate in [&mut machine, &mut replay] {
            assert_eq!(run_probe(candidate, 3).retired, 3);
            let cpu = candidate.observe_cpu();
            assert_eq!(cpu.register(3), Some(3));
            assert_eq!(cpu.register(4), Some(0));
            assert_eq!(cpu.register(5), Some(0x1000));
            // In running mode bit 3 is a Joybus flag, not a command. The PIF
            // stores it and clears nothing (pinned PIF-SM5 cmodel and ares).
            assert_eq!(run_probe(candidate, 3).retired, 3);
            // The immediate RD4B sees the completed flag, and SI still
            // reports the unacknowledged completion on the following read.
            assert_eq!(candidate.observe_cpu().register(5), Some(0x1000));
            assert_eq!(candidate.observe_cpu().register(6), Some(8));
        }
        assert_eq!(machine.state_digest(), replay.state_digest());
    }

    fn write_joybus_frame(machine: &mut Machine, frame: [u8; 64]) {
        for (offset, byte) in frame.into_iter().enumerate() {
            machine
                .record_test_write(PhysicalAddress(0x200 + offset as u32), byte)
                .unwrap();
        }
    }

    fn us_sm64_save_header() -> Vec<u8> {
        // Reuse the redistribution-safe IPL3 and configure only the
        // factual identifying fields from the North American revision.
        let mut rom = save_fixture(0);
        rom[0x10..0x18].copy_from_slice(&[0x63, 0x5a, 0x2b, 0xff, 0x8b, 0x02, 0x23, 0x26]);
        rom[0x3b..0x40].copy_from_slice(b"NSME\0");
        rom
    }

    #[test]
    fn buffering_requires_homebrew_eeprom_even_when_a_header_hint_selects_the_same_chip() {
        for rom in [
            us_sm64_save_header(),
            save_fixture(0),
            save_fixture(3),
            save_fixture(5),
        ] {
            let image = CartridgeImage::from_bytes(rom).unwrap();
            assert!(matches!(
                Machine::start_shared_cartridge_ipl3(
                    Arc::new(image),
                    None,
                    None,
                    EepromMode::Buffered
                ),
                Err(Ipl3BootError::BufferedEepromUnavailable)
            ));
        }
    }

    #[test]
    fn us_sm64_header_selects_eeprom_for_an_authenticated_guest_block_read() {
        let mut rom = us_sm64_save_header();
        for chunk in rom.as_chunks_mut::<2>().0 {
            chunk.reverse();
        }
        let erased =
            Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(rom.clone()).unwrap())
                .unwrap();
        assert_eq!(erased.cartridge_eeprom(), Some(&[0xff; 512]));
        let data = [0x64, 0x85, 0x37, 0xc8, 0x3e, 0xa9, 0x01, 0xed];
        let mut contents = Box::new([0x6c; 512]);
        contents[504..].copy_from_slice(&data);
        let mut machine = Machine::start_cartridge_ipl3_with_save(
            CartridgeImage::from_bytes(rom).unwrap(),
            contents,
        )
        .unwrap();
        assert_eq!(machine.observe_cpu().register(20), Some(1)); // NTSC
        install_probe(&mut machine, &BOOT_JOYBUS_EXCHANGE);
        let mut frame = [0; 64];
        // Four channel skips, EEPROM block read in channel 4, end marker.
        frame[4..8].copy_from_slice(&[2, 8, 4, 63]);
        frame[16] = 0xfe;
        frame[63] = 9;
        write_joybus_frame(&mut machine, frame);
        finish_polling_probe(&mut machine, BOOT_JOYBUS_EXCHANGE.len());
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(0x288), 8),
            Some(data.as_slice())
        );
        assert_eq!(machine.last_controller_sample(), None);
    }

    /// The save sizes on the board a cold IPL3 launch selects for this header.
    fn selected_save(rom: Vec<u8>) -> (Option<usize>, Option<usize>, bool) {
        let machine =
            Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(rom).unwrap()).unwrap();
        (
            machine.cartridge_eeprom_bytes().map(<[u8]>::len),
            machine.cartridge_sram_bytes().map(<[u8]>::len),
            machine.cartridge_flashram().is_some(),
        )
    }

    #[test]
    fn retail_save_board_follows_the_game_id_region_and_revision() {
        // The game ID alone selects the board; checksums, region and
        // revision do not change it here.
        for offset in [0x10, 0x14, 0x3e, 0x3f] {
            let mut rom = us_sm64_save_header();
            rom[offset] ^= 1;
            assert_eq!(
                selected_save(rom),
                (Some(512), None, false),
                "offset {offset:x}"
            );
        }
        for offset in [0x3b, 0x3c, 0x3d] {
            let mut rom = us_sm64_save_header();
            rom[offset] ^= 1;
            assert_eq!(
                selected_save(rom.clone()),
                (None, None, false),
                "offset {offset:x}"
            );
            assert!(matches!(
                Machine::start_cartridge_ipl3_with_save(
                    CartridgeImage::from_bytes(rom).unwrap(),
                    Box::new([0; 512])
                ),
                Err(Ipl3BootError::SaveNotDeclared)
            ));
        }
        let with_code = |code: &[u8; 5]| {
            let mut rom = us_sm64_save_header();
            rom[0x3b..0x40].copy_from_slice(code);
            selected_save(rom)
        };
        for (code, expected) in [
            (b"NZSE\0", (None, None, true)),
            (b"NFZP\0", (None, Some(32 * 1024), false)),
            (b"CDZJ\0", (None, Some(96 * 1024), false)),
            (b"NB7E\0", (Some(2048), None, false)),
            (b"NABE\0", (Some(512), None, false)),
            (b"NSMJ\x03", (Some(512), None, false)),
            (b"NWRJ\x02", (Some(512), None, false)),
            // Region and revision exceptions.
            (b"NK4J\x01", (None, Some(32 * 1024), false)),
            (b"NK4J\x02", (Some(2048), None, false)),
            (b"NK4E\0", (Some(2048), None, false)),
            (b"ND3J\0", (Some(2048), None, false)),
            (b"ND3E\0", (None, None, false)),
            (b"ND4J\0", (Some(2048), None, false)),
            (b"ND4E\0", (None, None, false)),
            (b"NWTJ\0", (Some(512), None, false)),
            (b"NWTE\0", (None, None, false)),
            (b"N3HJ\0", (None, Some(32 * 1024), false)),
            (b"N3HE\0", (None, None, false)),
            (b"NDKJ\0", (Some(512), None, false)),
            (b"NDKE\0", (None, None, false)),
        ] {
            assert_eq!(with_code(code), expected, "{}", code.escape_ascii());
        }
        // A homebrew declaration takes precedence over the retail board.
        let mut rom = us_sm64_save_header();
        rom[0x3c..0x3e].copy_from_slice(b"ED");
        rom[0x3f] = 0x20;
        assert_eq!(selected_save(rom), (Some(2048), None, false));
    }

    #[test]
    fn cold_pif_dma_can_prepare_joybus_as_it_terminates_boot() {
        let mut machine = handoff_with_probe(&BOOT_JOYBUS_EXCHANGE);
        without_memory_stalls(&mut machine);
        let mut frame = [0; 64];
        frame[..8].copy_from_slice(&[1, 4, 1, 0, 0, 0, 0, 0xfe]);
        frame[63] = 9; // prepare Joybus and terminate boot
        write_joybus_frame(&mut machine, frame);
        assert!(machine.set_controller(ControllerState {
            buttons: 0x1234,
            x: -28,
            y: 98
        }));
        assert_eq!(run_probe(&mut machine, 8).retired, 8);
        assert_eq!(machine.observe_cpu().register(12), Some(1)); // first poll sees DMA_BUSY
        assert_eq!(run_probe(&mut machine, 8).retired, 8);
        assert_eq!(machine.observe_cpu().register(2), Some(0));
        assert_eq!(machine.last_controller_sample(), None);
        assert_eq!(run_probe(&mut machine, 5).retired, 5);
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(0x283), 4),
            Some(&[0x12, 0x34, 228, 98][..])
        );
        assert_eq!(
            machine.last_controller_sample(),
            // Seven instructions through WR64B, two four-instruction polls,
            // then four instructions before the read samples the controller.
            Some(crate::GuestTime::from_ticks(19))
        );
    }

    #[test]
    fn running_pif_keeps_bit_3_through_joybus_dma_and_refuses_bit_2() {
        let mut machine = handoff_with_probe(&[
            0x3c08_a480, // lui t0, $a480, SI
            0x3c09_bfc0, // lui t1, $bfc0, PIF
            0x3c0b_1fc0, // lui t3, $1fc0
            0x356b_07c0, // ori t3, t3, $07c0
            0x340a_0200, // ori t2, zero, $200
            0xad0a_0000, // sw t2, SI_DRAM_ADDR
            0xad0b_0010, // sw t3, WR64B terminating boot
            0,
            0xad00_0018, // acknowledge
            0x340a_0300, // ori t2, zero, $300
            0xad0a_0000, // sw t2, SI_DRAM_ADDR
            0xad0b_0010, // sw t3, WR64B configuring Joybus with bit 3
            0,
            0x8d22_07fc, // lw v0, PIF control word
            0xad00_0018, // acknowledge
            0x340a_0280, // ori t2, zero, $280
            0xad0a_0000, // sw t2, SI_DRAM_ADDR
            0xad0b_0004, // sw t3, RD64B
            0,
            0xad00_0018, // acknowledge
            0x340a_0380, // ori t2, zero, $380
            0xad0a_0000, // sw t2, SI_DRAM_ADDR
            0xad0b_0010, // sw t3, WR64B with bits 2 and 3
        ]);
        without_memory_stalls(&mut machine);
        let write_frame = |machine: &mut Machine, base: u32, frame: [u8; 64]| {
            for (offset, byte) in frame.into_iter().enumerate() {
                machine
                    .record_test_write(PhysicalAddress(base + offset as u32), byte)
                    .unwrap();
            }
        };
        let mut frame = [0; 64];
        frame[63] = 8;
        write_frame(&mut machine, 0x200, frame);
        frame[..8].copy_from_slice(&[1, 4, 1, 0, 0, 0, 0, 0xfe]);
        frame[63] = 9;
        write_frame(&mut machine, 0x300, frame);
        frame[63] = 0x0c;
        write_frame(&mut machine, 0x380, frame);
        assert!(machine.set_controller(ControllerState {
            buttons: 0x1234,
            x: -28,
            y: 98
        }));
        assert_eq!(run_probe(&mut machine, 22).retired, 22);
        // Configuration cleared only bit 0, and RD64B returns the flag.
        assert_eq!(machine.observe_cpu().register(2), Some(8));
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(0x283), 4),
            Some(&[0x12, 0x34, 228, 98][..])
        );
        assert_eq!(
            machine.observe_bytes(PhysicalAddress(0x2bf), 1),
            Some(&[8][..])
        );
        let before = machine.state_digest();
        assert_eq!(
            run_probe(&mut machine, 1),
            RunReport {
                exit: ExecutionExit::UnsupportedAddress {
                    address: VirtualAddress(0xffff_ffff_a480_0010),
                    access: Access::Store,
                },
                retired: 0,
            }
        );
        assert_eq!(machine.state_digest(), before);
    }

    #[test]
    fn ipl3_boot_configures_cpu_and_pi_from_the_documented_handoff() {
        let image = include_bytes!("../tests/fixtures/libdragon-ipl3-compat.z64");
        let mut machine =
            Machine::start_ntsc_6102_ipl3(CartridgeImage::from_bytes(image.to_vec()).unwrap())
                .unwrap();
        let cop0 = machine.cop0.unwrap();
        assert_eq!(
            cop0.read_word(12, machine.cpu.time, false),
            Some(0x3400_0000)
        );
        assert_eq!(
            cop0.read_word(16, machine.cpu.time, false),
            Some(0x7006_e463)
        );
        let rsp = machine.rsp.as_ref().unwrap();
        for (address, word) in [
            (0x0400_003c, 0),
            (0x0400_0040, 0x3044_d236),
            (0x0400_0ffc, 0x6560_86b9),
            (0x0400_1000, 0x3c0d_bfc0), // IPL2 residue
            (0x0400_101c, 0x3c0b_b000),
            (0x0400_1020, 0),
        ] {
            assert_eq!(rsp.read_local_word(PhysicalAddress(address)), Some(word));
        }
        let pi = machine.pi.unwrap();
        for (offset, value) in [(0x14, 0x40), (0x18, 0x12), (0x1c, 7), (0x20, 3)] {
            assert_eq!(
                pi.read_word(PhysicalAddress(0x0460_0000 + offset)),
                Some(value)
            );
        }

        let before_load = machine.run(crate::RunRequest {
            stop_at: Some(VirtualAddress(0xffff_ffff_a400_0628)),
            instruction_budget: 4000,
            event_at: None,
        });
        assert_eq!(before_load.exit, crate::ExecutionExit::ReachedPc);
        let ri = machine.ri.unwrap();
        // libdragon's cold path sets AutoCC before the RAC load command.
        assert_eq!(ri.read_word(PhysicalAddress(0x0470_0004)), Some(0x40));
        assert_eq!(ri.read_word(PhysicalAddress(0x0470_000c)), Some(0));
    }

    // Seeds and IPL2 checksums from the pinned ares CIC table
    // (ares/n64/cic/cic.cpp at 99a40a48677075c4b6b120ef69c656fe48fbed98)
    // and N64brew PIF-NUS checksum information, rev. 5759.
    const PUBLISHED_CICS: [(CartridgeCic, u8, u64); 7] = [
        (CartridgeCic::Nus6101, 0x3f, 0x45cc_73ee_317a),
        (CartridgeCic::Nus6102, 0x3f, 0xa536_c0f1_d859),
        (CartridgeCic::Nus7102, 0x3f, 0x4416_0ec5_d9af),
        (CartridgeCic::Nus6103, 0x78, 0x586f_d470_9867),
        (CartridgeCic::Nus6105, 0x91, 0x8618_a45b_c2d3),
        (CartridgeCic::Nus6106, 0x85, 0x2bba_d4e6_eb74),
        (CartridgeCic::Nus5167, 0xdd, 0x083c_6c77_e0b1),
    ];

    fn checksum_bytes(value: u64) -> [u8; 6] {
        value.to_be_bytes()[2..].try_into().unwrap()
    }

    #[test]
    fn each_published_cic_checksum_identifies_its_family() {
        for (expected, seed, value) in PUBLISHED_CICS {
            assert_eq!(expected.seed(), seed, "{expected:?}");
            assert_eq!(expected.checksum(), checksum_bytes(value), "{expected:?}");
            let mut seeds = Vec::new();
            let identified = CartridgeCic::identify_with(|requested| {
                seeds.push(requested);
                if requested == seed {
                    checksum_bytes(value)
                } else {
                    // A different seed never reproduces another family's value.
                    [requested; 6]
                }
            });
            assert_eq!(identified, Some(expected));
            // Families sharing a seed reuse one checksum computation.
            let mut unique = seeds.clone();
            unique.sort_unstable();
            unique.dedup();
            assert_eq!(unique.len(), seeds.len(), "{expected:?}");
        }
    }

    #[test]
    fn an_unpublished_checksum_matches_no_cic() {
        let mut seeds = Vec::new();
        let identified = CartridgeCic::identify_with(|seed| {
            seeds.push(seed);
            [0; 6]
        });
        assert_eq!(identified, None);
        seeds.sort_unstable();
        assert_eq!(seeds, [0x3f, 0x78, 0x85, 0x91, 0xdd]);
        // The Aleck64 and US 64DD seeds stay outside cartridge boot.
        for seed in [0xac, 0xde] {
            assert!(CartridgeCic::ALL.iter().all(|cic| cic.seed() != seed));
        }
    }

    #[test]
    fn the_libdragon_ipl3_identifies_as_6102_7101() {
        let image = include_bytes!("../tests/fixtures/libdragon-ipl3-compat.z64");
        let cartridge = CartridgeImage::from_bytes(image.to_vec()).unwrap();
        assert_eq!(
            CartridgeCic::identify(&cartridge),
            Some(CartridgeCic::Nus6102)
        );
    }

    #[test]
    fn a_5167_boots_as_a_cartridge_with_the_64dd_seed() {
        // ares gives 5167 the cartridge type and the seed of the 8303 disk
        // drive, whose handoff has s3 = 1. Only the X105 answers a challenge.
        let image = include_bytes!("../tests/fixtures/libdragon-ipl3-compat.z64");
        let cartridge = Arc::new(CartridgeImage::from_bytes(image.to_vec()).unwrap());
        let machine = Machine::start_ipl3_as(
            cartridge,
            CartridgeCic::Nus5167,
            crate::Television::Ntsc,
            None,
            EepromMode::Timed,
        )
        .unwrap();
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.pc, IPL3_ENTRY);
        for (register, expected) in [(19, 0), (20, 1), (21, 0), (22, 0xdd), (23, 1)] {
            assert_eq!(cpu.register(register), Some(expected), "r{register}");
        }
    }

    #[test]
    fn a_64dd_ipl_boots_as_the_64dd_with_its_drive_seed_and_timing() {
        // Seeds and checksums from the pinned ares CIC table (as above);
        // s3 = 1 for the 64DD and Domain 1 timing from the IPL's first word
        // follow mupen64plus bootrom_hle.c at eb40331.
        for (cic, seed, checksum) in [
            (DiskDriveCic::Nus8303, 0xdd_u8, 0x32b2_94e2_ab90),
            (DiskDriveCic::Nus8401, 0xdd, 0x6ee8_d9e8_4970),
            (DiskDriveCic::DevelopmentUs, 0xde, 0x05ba_2ef0_a5f1),
        ] {
            assert_eq!(cic.checksum(), checksum_bytes(checksum), "{cic:?}");
            let mut bytes = vec![0; crate::DISK_DRIVE_IPL_BYTES];
            // The retail IPL's header word: latency $40, pulse width 7, page
            // size 7 and release 2, where cartridges' $80371240 has pulse
            // width $12 and release 3.
            bytes[..4].copy_from_slice(&[0x80, 0x27, 0x07, 0x40]);
            for (index, byte) in bytes[IPL3_ROM_START..IPL3_ROM_END].iter_mut().enumerate() {
                *byte = index as u8;
            }
            let ipl = DiskDriveIpl::new(Arc::from(bytes.clone())).unwrap();
            let machine = Machine::start_authenticated_disk_drive_ipl3(ipl, cic);
            let cpu = machine.observe_cpu();
            assert_eq!(cpu.pc, IPL3_ENTRY);
            for (register, expected) in [(19, 1), (20, 1), (21, 0), (22, u64::from(seed)), (23, 1)]
            {
                assert_eq!(
                    cpu.register(register),
                    Some(expected),
                    "{cic:?} r{register}"
                );
            }
            let rsp = machine.rsp.as_ref().unwrap();
            for offset in (IPL3_ROM_START..IPL3_ROM_END).step_by(0x3c4) {
                let word = rsp
                    .read_local_word(PhysicalAddress(
                        IPL3_DMEM_START + (offset - IPL3_ROM_START) as u32,
                    ))
                    .unwrap();
                let expected = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap());
                assert_eq!(word, expected, "{cic:?} IPL3 word at {offset:#x}");
            }
            let pi = machine.pi.as_ref().unwrap();
            let timing: Vec<u32> = (0..4)
                .map(|index| {
                    pi.read_word(PhysicalAddress(0x0460_0014 + 4 * index))
                        .unwrap()
                })
                .collect();
            assert_eq!(timing, [0x40, 0x07, 0x07, 0x02], "{cic:?}");
            assert!(machine.disk_drive.is_some());
            assert!(machine.cartridge.is_none());
        }
    }

    #[test]
    fn each_cic_family_hands_its_seed_to_ipl3() {
        let image = include_bytes!("../tests/fixtures/libdragon-ipl3-compat.z64");
        for (cic, seed, _) in PUBLISHED_CICS {
            for television in [crate::Television::Pal, crate::Television::Ntsc] {
                let machine = Machine::start_ipl3_as(
                    Arc::new(CartridgeImage::from_bytes(image.to_vec()).unwrap()),
                    cic,
                    television,
                    None,
                    EepromMode::Timed,
                )
                .unwrap();
                let cpu = machine.observe_cpu();
                assert_eq!(cpu.pc, IPL3_ENTRY);
                assert_eq!(cpu.time.ticks(), 0);
                for (register, expected) in [
                    (19, 0),
                    (20, television as u64),
                    (21, 0),
                    (22, u64::from(seed)),
                    (23, 1),
                    (29, 0xffff_ffff_a400_1ff0),
                    // mupen64plus bootrom_hle.c at eb40331: t3 and ra after IPL2.
                    (11, 0xffff_ffff_a400_0040),
                    (31, 0xffff_ffff_a400_1550),
                ] {
                    assert_eq!(
                        cpu.register(register),
                        Some(expected),
                        "{cic:?} r{register}"
                    );
                }
                // IPL2's first instructions remain in IMEM (mupen64plus
                // bootrom_hle.c at eb40331). The X105 IPL3 key loop stops at
                // the first word with zero low 12 bits, the eighth.
                let rsp = machine.rsp.as_ref().unwrap();
                let residue: Vec<u32> = (0..9)
                    .map(|index| {
                        rsp.read_local_word(PhysicalAddress(0x0400_1000 + 4 * index))
                            .unwrap()
                    })
                    .collect();
                assert_eq!(
                    residue,
                    [
                        0x3c0d_bfc0, // lui t5, $bfc0
                        0x8da8_07fc, // lw t0, $7fc(t5)
                        0x25ad_07c0, // addiu t5, t5, $7c0
                        0x3108_0080, // andi t0, t0, $80
                        0x5500_fffc, // bnezl t0, back to the lw
                        0x3c0d_bfc0, // lui t5, $bfc0
                        0x8da8_0024, // lw t0, $24(t5)
                        0x3c0b_b000, // lui t3, $b000
                        0,
                    ]
                );
                assert_eq!(residue.iter().position(|word| word & 0xfff == 0), Some(7));
                let mut restored = Machine::new(VirtualAddress(0));
                restored.restore(&machine.snapshot());
                assert_eq!(restored.state_digest(), machine.state_digest());
            }
        }
    }

    // Terminate boot, write a challenge frame with WR64B and read it back
    // with RD64B into RDRAM 0x280.
    const CHALLENGE_EXCHANGE: [u32; 27] = [
        0x3c08_a480, // lui t0, $a480, SI
        0x3c09_bfc0, // lui t1, $bfc0, PIF
        0x340a_0008, // ori t2, zero, 8
        0xad2a_07fc, // sw t2, terminate boot
        0x8d22_07fc, // lw v0, waits for the WR4B
        0xad00_0018, // acknowledge SI
        0x340a_0200, // ori t2, zero, $200
        0xad0a_0000, // sw t2, SI_DRAM_ADDR
        0x3c0b_1fc0, // lui t3, $1fc0
        0x356b_07c0, // ori t3, t3, $07c0
        0xad0b_0010, // sw t3, WR64B
        0x8d0c_0018, // poll: lw t4, SI_STATUS
        0x318c_0001, // andi t4, t4, DMA_BUSY
        0x1580_fffd, // bnez t4, poll
        0,
        0x8d23_07fc, // lw v1, PIF control word after the write
        0xad00_0018, // acknowledge SI
        0x340a_0280, // ori t2, zero, $280
        0xad0a_0000, // sw t2, SI_DRAM_ADDR
        0xad0b_0004, // sw t3, RD64B
        0,
        0,
        0,
        0,
        0,
        0x8d24_07fc, // lw a0, PIF control word after the read
        0,
    ];

    fn x105_probe(cic: CartridgeCic, program: &[u32], challenge: [u8; 15]) -> Machine {
        let image = include_bytes!("../tests/fixtures/libdragon-ipl3-compat.z64");
        let mut machine = Machine::start_ipl3_as(
            Arc::new(CartridgeImage::from_bytes(image.to_vec()).unwrap()),
            cic,
            crate::Television::Ntsc,
            None,
            EepromMode::Timed,
        )
        .unwrap();
        install_probe(&mut machine, program);
        let mut frame = [0; 64];
        frame[0x30..0x3f].copy_from_slice(&challenge);
        frame[63] = 2;
        write_joybus_frame(&mut machine, frame);
        machine
    }

    // Response from a separate transcription of mupen64plus
    // n64_cic_nus_6105.c at eb40331 (X-Scale's algorithm). For an all-zero
    // challenge the first nibbles follow by hand: key $b gives $b and
    // selects the second table, whose $f entry gives 9, and the first
    // table then alternates $9 and $f.
    const X105_CHALLENGE: [u8; 15] = [
        0x5a, 0x3c, 0x96, 0x0f, 0xf0, 0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde, 0xf1, 0x23, 0x45,
    ];
    const X105_RESPONSE: [u8; 15] = [
        0x40, 0x33, 0x4c, 0x69, 0x4e, 0xbf, 0x80, 0xd1, 0xa0, 0x13, 0xe8, 0xd9, 0xad, 0xd2, 0xe5,
    ];

    #[test]
    fn x105_answers_the_pif_challenge_on_the_64_byte_read() {
        let mut machine = x105_probe(CartridgeCic::Nus6105, &CHALLENGE_EXCHANGE, X105_CHALLENGE);
        finish_polling_probe(&mut machine, CHALLENGE_EXCHANGE.len());
        let cpu = machine.observe_cpu();
        assert_eq!(cpu.register(2), Some(0), "boot terminated");
        // The last PIF word holds challenge bytes $3c..$3e and the command.
        assert_eq!(
            cpu.register(3),
            Some(0xffff_ffff_f123_4502),
            "the write keeps the request"
        );
        assert_eq!(
            cpu.register(4),
            Some(0xffff_ffff_add2_e500),
            "the read clears it"
        );
        let read = machine.observe_bytes(PhysicalAddress(0x280), 64).unwrap();
        assert_eq!(read[0x30..0x3f], X105_RESPONSE);
        assert_eq!(read[0x3f], 0);
        assert!(read[..0x30].iter().all(|&byte| byte == 0));
    }

    #[test]
    fn only_x105_handoffs_add_the_challenge_to_the_digest() {
        let image = include_bytes!("../tests/fixtures/libdragon-ipl3-compat.z64");
        let start = |cic| {
            Machine::start_ipl3_as(
                Arc::new(CartridgeImage::from_bytes(image.to_vec()).unwrap()),
                cic,
                crate::Television::Ntsc,
                None,
                EepromMode::Timed,
            )
            .unwrap()
            .state_digest()
        };
        let x105 = start(CartridgeCic::Nus6105);
        assert_ne!(x105, start(CartridgeCic::Nus6102));
        // Seeds only reach s6, so the other families differ from 6102 only
        // there; the challenge tag is X105's alone.
        assert_eq!(start(CartridgeCic::Nus6101), start(CartridgeCic::Nus7102),);
    }

    #[test]
    fn a_challenge_read_needs_a_complete_written_frame() {
        // WR4B terminate, WR4B the challenge bit alone, then RD64B. The
        // earlier PIF RAM words were never written and stay unmodeled.
        let program = [
            0x3c08_a480, // lui t0, $a480, SI
            0x3c09_bfc0, // lui t1, $bfc0, PIF
            0x340a_0008, // ori t2, zero, 8
            0xad2a_07fc, // sw t2, terminate boot
            0x8d22_07fc, // lw v0, waits for the WR4B
            0x340a_0002, // ori t2, zero, 2
            0xad2a_07fc, // sw t2, challenge request
            0x8d23_07fc, // lw v1, waits for the WR4B
            0xad00_0018, // acknowledge SI
            0x340a_0280, // ori t2, zero, $280
            0xad0a_0000, // sw t2, SI_DRAM_ADDR
            0x3c0b_1fc0, // lui t3, $1fc0
            0x356b_07c0, // ori t3, t3, $07c0
            0xad0b_0004, // sw t3, RD64B
            0,
        ];
        let mut machine = x105_probe(CartridgeCic::Nus6105, &program, X105_CHALLENGE);
        let report = run_probe(&mut machine, program.len() as u64);
        assert_ne!(report.exit, ExecutionExit::BudgetExhausted, "{report:?}");
        assert_eq!(machine.observe_cpu().register(3), Some(2));
        assert_eq!(machine.observe_cpu().pc.0, 0xffff_ffff_a400_0074, "RD64B");
    }

    #[test]
    fn terminating_boot_with_a_challenge_drops_the_request() {
        // A WR64B with bits 3 and 1 during boot clears the whole command,
        // as the SM5 termination does, so the read only copies PIF RAM.
        let mut program = CHALLENGE_EXCHANGE;
        program[3] = 0;
        let image = include_bytes!("../tests/fixtures/libdragon-ipl3-compat.z64");
        let mut machine = Machine::start_ipl3_as(
            Arc::new(CartridgeImage::from_bytes(image.to_vec()).unwrap()),
            CartridgeCic::Nus6105,
            crate::Television::Ntsc,
            None,
            EepromMode::Timed,
        )
        .unwrap();
        install_probe(&mut machine, &program);
        let mut frame = [0; 64];
        frame[0x30..0x3f].copy_from_slice(&X105_CHALLENGE);
        frame[63] = 0x0a;
        write_joybus_frame(&mut machine, frame);
        finish_polling_probe(&mut machine, program.len());
        assert_eq!(
            machine.observe_cpu().register(3),
            Some(0xffff_ffff_f123_4500)
        );
        let read = machine.observe_bytes(PhysicalAddress(0x280), 64).unwrap();
        assert_eq!(read[0x30..0x3f], X105_CHALLENGE);
        assert_eq!(read[0x3f], 0);
    }

    #[test]
    fn the_challenge_waits_for_boot_termination() {
        // Skip the terminating store. The SM5 firmware returns PIF RAM
        // unchanged and leaves the request pending.
        let mut program = CHALLENGE_EXCHANGE;
        program[3] = 0;
        let mut machine = x105_probe(CartridgeCic::Nus6105, &program, X105_CHALLENGE);
        finish_polling_probe(&mut machine, program.len());
        assert_eq!(
            machine.observe_cpu().register(4),
            Some(0xffff_ffff_f123_4502)
        );
        let read = machine.observe_bytes(PhysicalAddress(0x280), 64).unwrap();
        assert_eq!(read[0x30..0x3f], X105_CHALLENGE);
        assert_eq!(read[0x3f], 2);
    }

    #[test]
    fn other_cics_refuse_the_challenge_command() {
        for cic in [CartridgeCic::Nus6102, CartridgeCic::Nus6103] {
            let mut machine = x105_probe(cic, &CHALLENGE_EXCHANGE, X105_CHALLENGE);
            let report = run_probe(&mut machine, CHALLENGE_EXCHANGE.len() as u64);
            assert_ne!(report.exit, ExecutionExit::BudgetExhausted, "{cic:?}");
            assert_eq!(
                machine.observe_cpu().pc.0,
                0xffff_ffff_a400_0068,
                "{cic:?} WR64B"
            );
        }
    }
}
