// SPDX-License-Identifier: GPL-3.0-or-later

use crate::cartridge::{EEPROM_16K_BYTES, ParallelSave, SRAM_BYTES, SaveConfiguration};
use crate::flash::{FLASH_BYTES, Flash};
use crate::m1::{Ai, CONTROLLER_PAK_BYTES, Si, SnapshotError};
use crate::machine::{HiLo, PIF_ROM_BYTES};
use crate::mi::MipsInterface;
use crate::pi::Pi;
use crate::ri::RdramInterface;
use crate::rsp::{Rsp, RspRunReport};
use crate::snapshot::SnapshotBuild;
use crate::{CartridgeImage, CpuObservation, GuestTime, Machine, PhysicalAddress, VirtualAddress};
use sha2::{Digest, Sha256};
use std::fmt;
use std::sync::Arc;

const BOOTSTRAP_ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_bfc0_0000);

/// EEPROM commands observed at Joybus exchange, before SI reply publication.
/// Counts saturate and include retries. They do not establish save integrity.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct EepromActivity {
    /// Writes that started programming, including any still pending.
    pub writes_accepted: u64,
    /// Writes rejected because a previous write was still programming.
    pub writes_busy: u64,
    /// Reads answered with erased bytes during programming.
    pub reads_busy: u64,
}

/// Why a direct-load test program was not loaded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TestLoadError {
    /// The program is empty, not whole aligned words, or the wrong size.
    InvalidProgram,
    /// The program does not fit in the modeled RAM at its load address.
    OutsideRam,
    /// The entry is not an aligned word inside the loaded program.
    InvalidEntry,
}

impl fmt::Display for TestLoadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidProgram => {
                "the program is empty, not whole aligned words, or the wrong size"
            }
            Self::OutsideRam => "the program does not fit in the modeled RAM",
            Self::InvalidEntry => "the entry is not an aligned word inside the program",
        })
    }
}

impl std::error::Error for TestLoadError {}

/// An externally supplied test RAM byte, applied before the instruction at `at`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TestWrite {
    pub at: GuestTime,
    pub address: PhysicalAddress,
    pub value: u8,
}

/// Why an externally supplied test RAM byte was not applied.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TestWriteError {
    /// The machine is not at the write's instruction boundary.
    WrongTime,
    /// The address is outside the modeled RAM.
    OutsideRam,
    /// The boundary is inside a tick whose host-rendered RDP submission has not
    /// finished; the tick's device and DMA progress is still to run. Also
    /// while deferred RDP output is unpublished.
    UnfinishedTick,
}

impl fmt::Display for TestWriteError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::WrongTime => "the machine is not at the write's instruction boundary",
            Self::OutsideRam => "the address is outside the modeled RAM",
            Self::UnfinishedTick => "an RDP submission in this tick has not finished",
        })
    }
}

impl std::error::Error for TestWriteError {}

/// In-memory subset snapshot, valid for this core build's test environment.
#[derive(Clone)]
pub struct Snapshot {
    state: SnapshotState<Box<[u8]>>,
}

// Owned checkpoints and immediate encoding share the same field list.
// Only the two large RAM buffers differ. Keep the serde type private so
// decoding must go through Snapshot::from_any_build and its validation.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(bound(
    serialize = "Ram: crate::snapshot::bytes::Bytes",
    deserialize = "Ram: TryFrom<Vec<u8>>"
))]
struct SnapshotState<Ram> {
    cpu: CpuObservation,
    hi_lo: HiLo,
    cop1: crate::cop1::Cop1,
    cop2_latch: u64,
    #[serde(with = "crate::snapshot::bytes")]
    ram: Ram,
    devices: Option<crate::m1::Devices>,
    cop0: Option<crate::cop0::Cop0>,
    icache: Option<Box<crate::icache::InstructionCache>>,
    dcache: Option<Box<crate::dcache::DataCache>>,
    // Content and firmware are named by digest in the header and supplied
    // again by the restoring machine.
    #[serde(skip)]
    cartridge: Option<Arc<CartridgeImage>>,
    cartridge_save: Option<ParallelSave>,
    #[serde(with = "crate::snapshot::option_bytes")]
    is_viewer_ram: Option<Box<[u8]>>,
    sc64: Option<crate::sc64::Sc64>,
    disk_drive: Option<crate::disk_drive::DiskDrive>,
    #[serde(skip)]
    pif_rom: Option<Arc<[u8; PIF_ROM_BYTES]>>,
    rsp: Option<Rsp>,
    pi: Option<Pi>,
    cartridge_si: Option<Si>,
    cartridge_ai: Option<Ai>,
    vi: Option<crate::vi::Vi>,
    mi: Option<MipsInterface>,
    dp: Option<crate::dp::Dpc>,
    #[serde(with = "crate::snapshot::option_bytes")]
    hidden_rdram: Option<Ram>,
    ri: Option<RdramInterface>,
    cpu_stall: Option<crate::cpu_stall::CpuStall>,
    store_buffer: [u8; 4],
    dirty_refill: u8,
    index_writeback: u8,
    sp_status_write: u8,
    fast: Option<Box<crate::reference::fast::FastState>>,
}

impl<Ram: crate::snapshot::bytes::Bytes> SnapshotState<Ram> {
    fn encode(&self) -> Vec<u8> {
        let identity = crate::snapshot::Identity {
            cartridge: self.cartridge.as_ref().map(|image| image.sha256()),
            pif_rom: self
                .pif_rom
                .as_ref()
                .map(|rom| Sha256::digest(&rom[..]).into()),
        };
        // RDRAM and its hidden bits dominate; the rest is far below 1 MiB.
        let len = self.ram.bytes().len();
        let hint = len + len / 2 + (1 << 20);
        crate::snapshot::encode(&identity, self, hint)
    }
}

impl Snapshot {
    /// Persistent bytes for this checkpoint (see `crate::snapshot` for the format).
    ///
    /// The cartridge image and PIF ROM are recorded by SHA-256 only: restoring
    /// needs a machine that holds the same content.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.state.encode()
    }

    /// Decode bytes from [`Snapshot::to_bytes`] for `machine`, which must hold
    /// the same television, cartridge image, PIF ROM, Transfer Pak Game Boy ROMs, RDRAM
    /// size, EEPROM mode and SummerCart64 board, with the same SD card image,
    /// and the same 64DD IPL.
    /// Bytes from another build of the core's sources are
    /// [`SnapshotError::Incompatible`]. Restore the result with
    /// [`Machine::restore`]; a failed decode changes nothing.
    ///
    /// The machine's parts, buffer sizes and save board are checked against
    /// `machine`. Values inside them are trusted to come from this build's
    /// encoder: the CRC-32 trailer detects damage, not crafted bytes.
    pub fn from_bytes(bytes: &[u8], machine: &Machine) -> Result<Self, SnapshotError> {
        match crate::snapshot::build(bytes)? {
            SnapshotBuild::This => Ok(Self::from_any_build(bytes, machine)?.0),
            SnapshotBuild::Other => Err(SnapshotError::Incompatible),
        }
    }

    /// Which build wrote bytes that start like these, if this one can read
    /// their layout. The first [`Snapshot::HEAD_BYTES`] are enough. Neither
    /// the machine they are for nor their integrity is checked.
    pub fn build(head: &[u8]) -> Result<SnapshotBuild, SnapshotError> {
        crate::snapshot::build(head)
    }

    /// The bytes that [`Snapshot::build`] looks at.
    pub const HEAD_BYTES: usize = crate::snapshot::BUILD_BYTES;

    /// Like [`Snapshot::from_bytes`], but also accept bytes from another
    /// build of the core whose snapshots have the same layout, and say which
    /// it was.
    ///
    /// This is for a person's own save states after an update, and promises
    /// nothing about them: a later build may refuse them, and the machine may
    /// go on with other timing than the one that wrote them.
    pub fn from_any_build(
        bytes: &[u8],
        machine: &Machine,
    ) -> Result<(Self, SnapshotBuild), SnapshotError> {
        let (build, identity, mut snapshot) =
            crate::snapshot::decode::<SnapshotState<Box<[u8]>>>(bytes)?;
        let current = crate::snapshot::Identity {
            cartridge: machine.cartridge.as_ref().map(|image| image.sha256()),
            pif_rom: machine
                .pif_rom
                .as_ref()
                .map(|rom| Sha256::digest(&rom[..]).into()),
        };
        if identity != current
            || snapshot.ram.len() != machine.ram.len()
            || snapshot.vi.as_ref().map(|vi| vi.clock_hz)
                != machine.vi.as_ref().map(|vi| vi.clock_hz)
            || snapshot.cartridge_ai.as_ref().and_then(Ai::cartridge_clock)
                != machine.cartridge_ai.as_ref().and_then(Ai::cartridge_clock)
        {
            return Err(SnapshotError::Incompatible);
        }
        if !snapshot.fast.as_mut().is_none_or(|fast| fast.adopt()) {
            return Err(SnapshotError::OtherTiming);
        }
        // Rebuild the RI's derived decode before anything reads it; this
        // also refuses chains no machine has.
        if let Some(ri) = &mut snapshot.ri
            && !ri.finish_decode()
        {
            return Err(SnapshotError::InvalidState);
        }
        if !snapshot.shaped_like(machine) {
            return Err(SnapshotError::InvalidState);
        }
        if let (Some(saved), Some(live)) = (&mut snapshot.cartridge_si, &machine.cartridge_si)
            && (saved.eeprom_mode() != live.eeprom_mode() || !saved.adopt_game_boy_roms(live))
        {
            return Err(SnapshotError::Incompatible);
        }
        if let (Some(saved), Some(live)) = (&mut snapshot.sc64, &machine.sc64) {
            saved.adopt_image(live);
        }
        if let (Some(saved), Some(live)) = (&mut snapshot.disk_drive, &machine.disk_drive) {
            saved.adopt_media(live);
        }
        snapshot.cartridge = machine.cartridge.clone();
        snapshot.pif_rom = machine.pif_rom.clone();
        Ok((Self { state: snapshot }, build))
    }
}

impl SnapshotState<Box<[u8]>> {
    /// Whether decoded state has the parts, buffer sizes and save board of
    /// `machine`, which the rest of the core assumes of restored state. The
    /// caches, created at their first use, may differ.
    fn shaped_like(&self, machine: &Machine) -> bool {
        // The fast engine keeps no guest caches. Within its slices, the RSP
        // and the devices can be behind the CPU.
        let now = self.cpu.time.ticks();
        let (mut dp_time, mut dp_since, mut vi_time) = (now, now, now);
        let rsp_active = self
            .rsp
            .as_ref()
            .is_some_and(crate::rsp::Rsp::cpu_clock_active);
        if let Some(fast) = &self.fast {
            // The DPC advances with the RSP's moves and at the slice's end,
            // which a drawing pause can precede.
            dp_time = fast.dpc_time(self.cpu.time).ticks();
            dp_since = dp_time.saturating_sub(crate::reference::fast::MOST_BEHIND);
            vi_time = now.saturating_sub(crate::reference::fast::MOST_BEHIND);
        }
        if self.fast.as_ref().is_some_and(|fast| {
            !fast.valid(self.cpu.time, rsp_active)
                || self.hidden_rdram.is_none()
                || self.icache.is_some()
                || self.dcache.is_some()
        }) {
            return false;
        }
        if !crate::cpu_stall::StoreBuffer::valid(self.store_buffer, self.cpu_stall)
            || !crate::cpu_stall::DirtyRefill::valid(self.dirty_refill, self.cpu_stall)
            || !crate::cpu_stall::IndexWriteback::valid(self.index_writeback, self.cpu_stall)
            || !crate::cpu_stall::SpStatusWrite::valid(
                self.sp_status_write,
                self.cpu.time.ticks(),
                self.cpu_stall.is_some() && self.rsp.is_some(),
            )
            || self
                .dp
                .as_ref()
                .is_some_and(|dp| !dp.valid_completion_since(dp_since, dp_time))
            || self
                .vi
                .as_ref()
                .is_some_and(|vi| !vi.valid_reads(vi_time, self.cpu_stall.is_some()))
        {
            return false;
        }
        if let Some(stall) = self.cpu_stall
            && (stall.cop1_result.is_some_and(|fd| fd >= 32)
                || stall
                    .dmem_read
                    .is_some_and(|read| stall.pending != 0 || self.rsp.is_none() || !read.valid())
                || (stall.interrupt_delay
                    && (self.cpu.delay_slot.is_some()
                        || stall.cop1_result.is_some()
                        || stall.count_writeback.is_some()
                        || stall.invalidated_fetch
                        // A device can withdraw IP2 before the next issue.
                        || !self.cop0.as_ref().is_some_and(|c| c.interrupt_ready(self.mi.is_some()))))
                || (stall.invalidated_fetch
                    && (self.cpu.delay_slot.is_some()
                        || stall.cop1_result.is_some()
                        || stall.count_writeback.is_some()
                        || !self
                            .cop0
                            .as_ref()
                            .is_some_and(crate::cop0::Cop0::cached_kseg0)
                        || self
                            .icache
                            .as_ref()
                            .and_then(|cache| cache.invalidated_word(self.cpu.pc))
                            .is_none()))
                || stall
                    .count_writeback
                    .is_some_and(|r| r == 0 || r >= 32 || stall.cop1_result.is_some()))
        {
            return false;
        }
        // A Count write retires one tick before the new divider origin.
        // Only the cold cartridge clock can be in that hold.
        if let Some(cop0) = &self.cop0
            && cop0.count_origin != 0
            && (self.cpu_stall.is_none()
                || cop0.count_origin > self.cpu.time.ticks().saturating_add(1))
        {
            return false;
        }
        let parts = [
            (self.devices.is_some(), machine.devices.is_some()),
            (self.cop0.is_some(), machine.cop0.is_some()),
            (self.rsp.is_some(), machine.rsp.is_some()),
            (self.pi.is_some(), machine.pi.is_some()),
            (self.cartridge_si.is_some(), machine.cartridge_si.is_some()),
            (self.cartridge_ai.is_some(), machine.cartridge_ai.is_some()),
            (self.vi.is_some(), machine.vi.is_some()),
            (self.mi.is_some(), machine.mi.is_some()),
            (self.dp.is_some(), machine.dp.is_some()),
            (self.hidden_rdram.is_some(), machine.hidden_rdram.is_some()),
            (self.is_viewer_ram.is_some(), machine.is_viewer.is_some()),
            (self.sc64.is_some(), machine.sc64.is_some()),
            (self.disk_drive.is_some(), machine.disk_drive.is_some()),
            (self.ri.is_some(), machine.ri.is_some()),
            (self.cpu_stall.is_some(), machine.cpu_stall.is_some()),
        ];
        let save = |si: Option<&Si>, parallel: Option<&ParallelSave>| {
            (
                parallel.map(|save| match save {
                    ParallelSave::Sram(bytes) => Ok(bytes.len()),
                    ParallelSave::Flash(flash) => Err(flash.model()),
                }),
                si.and_then(Si::eeprom_contents).map(<[u8]>::len),
            )
        };
        parts.iter().all(|(saved, live)| saved == live)
            && save(self.cartridge_si.as_ref(), self.cartridge_save.as_ref())
                == save(
                    machine.cartridge_si.as_ref(),
                    machine.cartridge_save.as_ref(),
                )
            // The RI chain must match RDRAM; its size alone was checked
            // while finishing the decode.
            && match (&self.ri, &machine.ri) {
                (Some(saved), Some(live)) => saved.installed_bytes() == live.installed_bytes(),
                _ => true,
            }
            && self
                .hidden_rdram
                .as_ref()
                .is_none_or(|hidden| hidden.len() == self.ram.len() / 2)
            && self
                .is_viewer_ram
                .as_ref()
                .is_none_or(|ram| ram.len() == crate::is_viewer::WINDOW_BYTES)
            // The restoring machine supplies the same SD card image.
            && match (&self.sc64, &machine.sc64) {
                (Some(saved), Some(live)) => live.same_media(saved),
                _ => true,
            }
            // The restoring machine supplies the same 64DD IPL and disk.
            && match (&self.disk_drive, &machine.disk_drive) {
                (Some(saved), Some(live)) => {
                    live.same_ipl(saved) && live.same_disk(saved) && live.fits_writes(saved)
                        && live.accepts_transfer(saved)
                }
                _ => true,
            }
    }
}

impl Snapshot {
    /// The checkpoint's ordinary cartridge save bytes at this boundary.
    pub fn cartridge_save_bytes(&self) -> Option<&[u8]> {
        cartridge_save_bytes(
            self.state.cartridge_si.as_ref(),
            self.state.cartridge_save.as_ref(),
        )
    }

    /// Compare committed cartridge bytes and programming or erase operations
    /// already accepted by the save device, including their completion ticks.
    /// Bus transfers and command setup are guest execution state. This does
    /// not establish image identity or compare controller accessories.
    pub fn matches_cartridge_save(&self, machine: &Machine) -> bool {
        match (&self.state.cartridge_save, &machine.cartridge_save) {
            (Some(ParallelSave::Sram(saved)), Some(ParallelSave::Sram(live))) => saved == live,
            (Some(ParallelSave::Flash(saved)), Some(ParallelSave::Flash(live))) => {
                saved.same_progress(live)
            }
            (None, None) => matches!((&self.state.cartridge_si, &machine.cartridge_si),
                (Some(saved), Some(live)) if saved.same_eeprom_progress(live)),
            _ => false,
        }
    }

    /// Whether both cartridge machines have matching Pak hardware and
    /// Game Boy ROMs on every port, and a Voice Recognition Unit in the same
    /// port or none. Storage bindings belong to the adapter.
    pub fn matches_cartridge_paks(&self, machine: &Machine) -> bool {
        matches!((&self.state.cartridge_si, &machine.cartridge_si),
            (Some(saved), Some(live)) if saved.same_cartridge_paks(live))
    }

    /// Insert or remove Rumble Paks in ports 2–4 so that the same of them
    /// hold one as in `machine`. Every other accessory and device stays. A
    /// Rumble Pak holds no data, so this can't change any progress.
    pub fn match_rumble_paks(&mut self, machine: &Machine) {
        if let (Some(saved), Some(live)) = (&mut self.state.cartridge_si, &machine.cartridge_si) {
            saved.match_rumble_paks(live, self.state.cpu.time);
        }
    }

    /// Whether both machines agree on an attached SummerCart64 board and
    /// the SD card image in it, by digest. Written sectors are guest state.
    pub fn matches_sd_card(&self, machine: &Machine) -> bool {
        let card = |board: Option<&crate::sc64::Sc64>| board.map(crate::sc64::Sc64::card_sha256);
        card(self.state.sc64.as_ref()) == card(machine.sc64.as_ref())
    }

    /// Whether the checkpoint's SD card holds the sectors the guest wrote
    /// to `machine`'s, so restoring it keeps the card's progress. A missing
    /// board or card counts as no writes: whether the boards match is
    /// [`Self::matches_sd_card`]'s question.
    pub fn matches_sd_card_writes(&self, machine: &Machine) -> bool {
        self.state
            .sc64
            .iter()
            .flat_map(crate::sc64::Sc64::written_sectors)
            .eq(machine.sd_card_written_sectors())
    }

    /// Whether both machines agree on an attached 64DD, its IPL and the
    /// disk in it, by digest. Written blocks are guest state.
    pub fn matches_disk_drive(&self, machine: &Machine) -> bool {
        match (&self.state.disk_drive, &machine.disk_drive) {
            (Some(saved), Some(live)) => live.same_ipl(saved) && live.same_disk(saved),
            (None, None) => true,
            _ => false,
        }
    }

    /// Compare Transfer Pak battery RAM and timers on all ports, including
    /// disconnected controllers. Hardware and ROM identity are separate checks.
    pub fn matches_transfer_pak_saves(&self, machine: &Machine) -> bool {
        let (Some(saved), Some(live)) = (&self.state.cartridge_si, &machine.cartridge_si) else {
            return false;
        };
        let same_tick = self.state.cpu.time == machine.cpu.time;
        let first = (saved.transfer_pak(), live.transfer_pak());
        let others = (1..4).map(|port| {
            (
                saved.extra_transfer_pak(port),
                live.extra_transfer_pak(port),
            )
        });
        std::iter::once(first)
            .chain(others)
            .all(|(a, b)| match (a.flatten(), b.flatten()) {
                (Some(a), Some(b)) => a.same_progress(b, same_tick),
                (None, None) => true,
                _ => false,
            })
    }

    /// The checkpoint's cartridge clock state, or `None` without one.
    pub fn cartridge_clock(&self) -> Option<crate::CartridgeClock> {
        self.state
            .cartridge_si
            .as_ref()
            .and_then(|si| si.clock_at(self.state.cpu.time))
    }

    /// Compare the cartridge Joybus clock: both without one, or the same
    /// clock state at the same tick, as for Transfer Pak timers. Two clocks
    /// can differ by a fraction of a second even with identical files.
    pub fn matches_cartridge_clock(&self, machine: &Machine) -> bool {
        let saved = self.cartridge_clock();
        saved == machine.cartridge_clock()
            && (saved.is_none() || self.state.cpu.time == machine.cpu.time)
    }

    /// Compare what the guest wrote to the 64DD's disk: both without a
    /// disk, or the same writes. [`Self::matches_disk_drive`] checks that
    /// the disk is the same.
    pub fn matches_disk_writes(&self, machine: &Machine) -> bool {
        let saved = self
            .state
            .disk_drive
            .as_ref()
            .and_then(crate::disk_drive::DiskDrive::writes);
        saved == machine.disk_writes()
    }

    /// The checkpoint's controller 1 memory Pak bytes.
    pub fn cartridge_controller_pak(&self) -> Option<&[u8; CONTROLLER_PAK_BYTES]> {
        self.state.cartridge_si.as_ref()?.controller_pak_contents()
    }

    /// The checkpoint's Controller Pak bytes in port 2, 3 or 4 (`port` 1–3),
    /// or `None` without one.
    pub fn extra_controller_pak(&self, port: usize) -> Option<&[u8; CONTROLLER_PAK_BYTES]> {
        self.state
            .cartridge_si
            .as_ref()?
            .extra_controller_pak_contents(port)
    }

    /// RDP state to rebuild a renderer for this checkpoint, when the snapshot
    /// has a command interface and no submission awaiting host output.
    pub fn rdp_state(&self) -> Option<crate::RdpStateRecord<'_>> {
        self.state.dp.as_ref()?.restoration_record()
    }
}

fn cartridge_save_bytes<'a>(
    si: Option<&'a Si>,
    parallel: Option<&'a ParallelSave>,
) -> Option<&'a [u8]> {
    si.and_then(Si::eeprom_contents)
        .or_else(|| match parallel? {
            ParallelSave::Sram(bytes) => Some(bytes.as_ref()),
            ParallelSave::Flash(flash) => Some(flash.contents().as_slice()),
        })
}

impl Machine {
    /// The current ordinary cartridge save bytes without advancing the guest.
    pub fn cartridge_save_bytes(&self) -> Option<&[u8]> {
        cartridge_save_bytes(self.cartridge_si.as_ref(), self.cartridge_save.as_ref())
    }

    /// Host counters for this machine, or None without EEPROM. Restoring a
    /// snapshot neither rewinds these counts nor imports the source's counts.
    pub fn eeprom_activity(&self) -> Option<EepromActivity> {
        self.cartridge_si
            .as_ref()?
            .eeprom_contents()
            .map(|_| self.eeprom_activity)
    }

    /// Whether an accepted EEPROM write or FlashRAM program or erase is still
    /// pending. Only operations accepted by the save device count.
    /// This observes the current boundary without advancing the guest.
    pub fn cartridge_save_busy(&self) -> bool {
        self.cartridge_si
            .as_ref()
            .is_some_and(Si::eeprom_programming)
            || matches!(&self.cartridge_save,
                Some(ParallelSave::Flash(flash)) if flash.next_due().is_some())
    }

    /// Load big-endian words into the zeroed direct-test environment.
    /// The aligned, sign-extended KSEG1 entry must point into those words.
    pub fn load_test_program(
        load_at: PhysicalAddress,
        entry: VirtualAddress,
        program: &[u8],
    ) -> Result<Self, TestLoadError> {
        Self::load_words(Self::M0_RAM_BYTES, None, load_at, entry, program)
    }

    /// Direct-load the portable diagnostic with the N64 base 4 MiB RDRAM window.
    pub fn load_m1_program(
        load_at: PhysicalAddress,
        entry: VirtualAddress,
        program: &[u8],
    ) -> Result<Self, TestLoadError> {
        let mut machine = Self::load_words(Self::BASE_RDRAM_BYTES, None, load_at, entry, program)?;
        machine.devices = Some(crate::m1::Devices::default());
        Ok(machine)
    }

    /// Direct-load a 32-bit kernel test with uncached KSEG0 and BEV clear.
    /// Put the general exception handler at physical 0x180 in the test image.
    pub fn load_kernel_test_program(
        load_at: PhysicalAddress,
        entry: VirtualAddress,
        program: &[u8],
    ) -> Result<Self, TestLoadError> {
        Self::load_words(
            Self::M0_RAM_BYTES,
            Some(crate::cop0::Cop0::default()),
            load_at,
            entry,
            program,
        )
    }

    /// Start a bootstrap CPU test with a supplied 0x7c0-byte PIF ROM image.
    ///
    /// The entry is the reset vector and the test starts with BEV and ERL set.
    /// The image supplies execution bytes only. Live PIF and CIC behavior is absent.
    pub fn load_bootstrap_test_program(program: &[u8]) -> Result<Self, TestLoadError> {
        let rom: [u8; PIF_ROM_BYTES] = program
            .try_into()
            .map_err(|_| TestLoadError::InvalidProgram)?;
        let mut machine = Self::with_ram(BOOTSTRAP_ENTRY, Self::M0_RAM_BYTES);
        machine.cop0 = Some(crate::cop0::Cop0 {
            status: crate::cop0::Cop0::BOOTSTRAP_STATUS,
            ..crate::cop0::Cop0::default()
        });
        machine.pif_rom = Some(Arc::new(rom));
        Ok(machine)
    }

    /// Deliver a VR4300 NMI at the current instruction boundary in the supplied-ROM test.
    /// Returns whether the supplied-ROM exception was delivered.
    pub fn deliver_bootstrap_nmi(&mut self) -> bool {
        if self.pif_rom.is_none() {
            return false;
        }
        let restart = self
            .cpu
            .delay_slot
            .take()
            .map_or(self.cpu.pc, |slot| slot.branch_pc);
        self.cop0
            .as_mut()
            .expect("bootstrap COP0")
            .enter_nmi(restart);
        self.cpu.pc = BOOTSTRAP_ENTRY;
        true
    }

    /// Start an uncached kernel test directly in an attached cartridge image.
    /// The entry must select an aligned word in the ROM via KSEG0 or KSEG1.
    /// Supported homebrew save declarations enable blank EEPROM or SRAM.
    pub fn load_cartridge_test_program(
        cartridge: CartridgeImage,
        entry: VirtualAddress,
    ) -> Result<Self, TestLoadError> {
        let physical = entry
            .direct_physical(true)
            .ok_or(TestLoadError::InvalidEntry)?;
        if !physical.0.is_multiple_of(4) || cartridge.read_word(physical).is_none() {
            return Err(TestLoadError::InvalidEntry);
        }
        Ok(Self::cartridge_profile(
            Arc::new(cartridge),
            entry,
            crate::Television::Ntsc,
            None,
        ))
    }

    /// Start a kernel test in RDRAM on a console with a 64DD attached, no
    /// disk and no cartridge. The entry must select an aligned RDRAM word via
    /// KSEG0 or KSEG1; write the program with [`Self::record_test_write`].
    pub fn load_disk_drive_test_program(
        ipl: crate::DiskDriveIpl,
        entry: VirtualAddress,
    ) -> Result<Self, TestLoadError> {
        let physical = entry
            .direct_physical(true)
            .ok_or(TestLoadError::InvalidEntry)?;
        let mut machine = Self::console_profile(None, entry, crate::Television::Ntsc, None);
        if !physical.0.is_multiple_of(4) || machine.observe_word(physical).is_none() {
            return Err(TestLoadError::InvalidEntry);
        }
        machine.disk_drive = Some(crate::disk_drive::DiskDrive::new(ipl));
        Ok(machine)
    }

    /// Start a cartridge test with caller-owned contents for a port-1 Controller Pak.
    pub fn load_cartridge_test_program_with_controller_pak(
        cartridge: CartridgeImage,
        entry: VirtualAddress,
        contents: Box<[u8; CONTROLLER_PAK_BYTES]>,
    ) -> Result<Self, TestLoadError> {
        let mut machine = Self::load_cartridge_test_program(cartridge, entry)?;
        machine
            .cartridge_si
            .as_mut()
            .expect("cartridge SI")
            .attach_controller_pak(contents);
        Ok(machine)
    }

    /// Observe committed port-1 Controller Pak contents without advancing the guest.
    pub fn cartridge_controller_pak(&self) -> Option<&[u8; CONTROLLER_PAK_BYTES]> {
        self.cartridge_si.as_ref()?.controller_pak_contents()
    }

    /// Start a cartridge test with a Rumble Pak in port 1, its motor stopped.
    pub fn load_cartridge_test_program_with_rumble_pak(
        cartridge: CartridgeImage,
        entry: VirtualAddress,
    ) -> Result<Self, TestLoadError> {
        let mut machine = Self::load_cartridge_test_program(cartridge, entry)?;
        machine
            .cartridge_si
            .as_mut()
            .expect("cartridge SI")
            .attach_rumble_pak();
        Ok(machine)
    }

    /// Start a cartridge test with a Transfer Pak in port 1, holding
    /// `game_boy` if any, unpowered.
    pub fn load_cartridge_test_program_with_transfer_pak(
        cartridge: CartridgeImage,
        entry: VirtualAddress,
        game_boy: Option<crate::GameBoyCartridge>,
    ) -> Result<Self, TestLoadError> {
        let mut machine = Self::load_cartridge_test_program(cartridge, entry)?;
        let time = machine.cpu.time;
        machine
            .cartridge_si
            .as_mut()
            .expect("cartridge SI")
            .attach_transfer_pak(game_boy, time);
        Ok(machine)
    }

    /// The Transfer Pak in port 1: `Some(None)` when it is empty,
    /// `Some(Some(cartridge))` with the Game Boy cartridge in it, and `None`
    /// without a Transfer Pak. The cartridge's
    /// [`GameBoyCartridge::save`](crate::GameBoyCartridge::save) holds its
    /// committed battery-backed RAM.
    pub fn cartridge_transfer_pak(&self) -> Option<Option<&crate::GameBoyCartridge>> {
        self.cartridge_si.as_ref()?.transfer_pak()
    }

    /// The cartridge's Joybus clock as of the current guest time, or `None`
    /// without one. It counts guest time from boot, starting at
    /// [`CartridgeClock::default`](crate::CartridgeClock::default) unless
    /// the host sets it.
    pub fn cartridge_clock(&self) -> Option<crate::CartridgeClock> {
        self.cartridge_si.as_ref()?.clock_at(self.cpu.time)
    }

    /// Replace the cartridge clock's state at the current guest time, for
    /// example with a host's saved clock corrected for time that passed
    /// outside the guest. It counts on from there. Returns `false`, changing
    /// nothing, without a clock, for a subsecond count of one second or
    /// more, or inside a tick whose host-rendered RDP submission has not
    /// finished: like other host input, it is accepted only at finished
    /// tick boundaries.
    pub fn set_cartridge_clock(&mut self, state: crate::CartridgeClock) -> bool {
        let time = self.cpu.time;
        !self.input_closed()
            && state.is_representable()
            && self
                .cartridge_si
                .as_mut()
                .is_some_and(|si| si.set_clock(state, time))
    }

    /// Whether the port-1 Rumble Pak's motor runs, or `None` without a Rumble
    /// Pak. The guest sets it with each motor write.
    pub fn cartridge_rumble_motor(&self) -> Option<bool> {
        self.cartridge_si.as_ref()?.rumble_motor()
    }

    /// Start a cartridge test with a 4-Kibit EEPROM restored from caller-owned bytes.
    pub fn load_cartridge_test_program_with_eeprom(
        cartridge: CartridgeImage,
        entry: VirtualAddress,
        eeprom: [u8; 512],
    ) -> Result<Self, TestLoadError> {
        Self::load_cartridge_eeprom(cartridge, entry, Box::new(eeprom))
    }

    /// Start a cartridge test with a 16-Kibit EEPROM restored from caller-owned bytes.
    pub fn load_cartridge_test_program_with_eeprom_16k(
        cartridge: CartridgeImage,
        entry: VirtualAddress,
        eeprom: [u8; EEPROM_16K_BYTES],
    ) -> Result<Self, TestLoadError> {
        Self::load_cartridge_eeprom(cartridge, entry, Box::new(eeprom))
    }

    fn load_cartridge_eeprom(
        cartridge: CartridgeImage,
        entry: VirtualAddress,
        eeprom: Box<[u8]>,
    ) -> Result<Self, TestLoadError> {
        let mut machine = Self::load_cartridge_test_program(cartridge, entry)?;
        machine.cartridge_save = None;
        machine.cartridge_si = Some(Si::cartridge(Some(eeprom)));
        Ok(machine)
    }

    /// Observe the committed 4-Kibit cartridge EEPROM without advancing the guest.
    pub fn cartridge_eeprom(&self) -> Option<&[u8; 512]> {
        self.cartridge_eeprom_bytes()?.try_into().ok()
    }

    /// Observe the committed cartridge EEPROM in block order at either capacity.
    pub fn cartridge_eeprom_bytes(&self) -> Option<&[u8]> {
        self.cartridge_si.as_ref()?.eeprom_contents()
    }

    /// Start a cartridge test with caller-owned contents for a 32-KiB SRAM board.
    pub fn load_cartridge_test_program_with_sram(
        cartridge: CartridgeImage,
        entry: VirtualAddress,
        sram: Box<[u8; SRAM_BYTES]>,
    ) -> Result<Self, TestLoadError> {
        let mut machine = Self::load_cartridge_test_program(cartridge, entry)?;
        machine.cartridge_si = Some(Si::cartridge(None));
        machine.cartridge_save = Some(ParallelSave::Sram(sram));
        Ok(machine)
    }

    /// Whether PI still has a DMA buffer or a programmed store to write to SRAM.
    /// Earlier buffers may already be visible in [Self::cartridge_sram_bytes].
    /// This observes bus work separately from [Self::cartridge_save_busy].
    pub fn cartridge_sram_write_pending(&self) -> bool {
        self.pi.as_ref().is_some_and(Pi::sram_write_pending)
    }

    /// Observe the committed 32-KiB SRAM without advancing the guest.
    pub fn cartridge_sram(&self) -> Option<&[u8; SRAM_BYTES]> {
        self.cartridge_sram_bytes()?.try_into().ok()
    }

    /// Observe committed SRAM bytes for a later launch.
    ///
    /// Contents use address order, with the three banked windows packed in order.
    pub fn cartridge_sram_bytes(&self) -> Option<&[u8]> {
        match self.cartridge_save.as_ref()? {
            ParallelSave::Sram(bytes) => Some(bytes),
            ParallelSave::Flash(_) => None,
        }
    }

    /// Start a cartridge test with byte-addressed Matsushita FlashRAM.
    pub fn load_cartridge_test_program_with_flashram(
        cartridge: CartridgeImage,
        entry: VirtualAddress,
        contents: Box<[u8; FLASH_BYTES]>,
    ) -> Result<Self, TestLoadError> {
        let mut machine = Self::load_cartridge_test_program(cartridge, entry)?;
        machine.cartridge_si = Some(Si::cartridge(None));
        machine.cartridge_save = Some(ParallelSave::Flash(Box::new(Flash::new(
            crate::flash::Model::Matsushita,
            contents,
        ))));
        Ok(machine)
    }

    /// Observe committed FlashRAM bytes without advancing the guest.
    pub fn cartridge_flashram(&self) -> Option<&[u8; FLASH_BYTES]> {
        match self.cartridge_save.as_ref()? {
            ParallelSave::Flash(flash) => Some(flash.contents()),
            ParallelSave::Sram(_) => None,
        }
    }

    pub(crate) fn cartridge_profile(
        cartridge: Arc<CartridgeImage>,
        entry: VirtualAddress,
        tv: crate::Television,
        save_contents: Option<Box<[u8]>>,
    ) -> Self {
        Self::console_profile(Some(cartridge), entry, tv, save_contents)
    }

    /// The console with its cartridge slot holding `cartridge`, or empty.
    pub(crate) fn console_profile(
        cartridge: Option<Arc<CartridgeImage>>,
        entry: VirtualAddress,
        tv: crate::Television,
        save_contents: Option<Box<[u8]>>,
    ) -> Self {
        let mut machine = Self::with_ram(entry, Self::BASE_RDRAM_BYTES);
        machine.cop0 = Some(crate::cop0::Cop0::default());
        let mut eeprom = None;
        if let Some(save) = cartridge
            .as_deref()
            .and_then(CartridgeImage::configured_save)
        {
            let contents =
                save_contents.unwrap_or_else(|| vec![0xff; save.byte_count()].into_boxed_slice());
            match save {
                SaveConfiguration::Eeprom(_) => eeprom = Some(contents),
                SaveConfiguration::Sram(_) => {
                    machine.cartridge_save = Some(ParallelSave::Sram(contents));
                }
                SaveConfiguration::Flash(model) => {
                    let data = contents.try_into().expect("validated FlashRAM capacity");
                    machine.cartridge_save =
                        Some(ParallelSave::Flash(Box::new(Flash::new(model, data))));
                }
            }
        }
        let mut si = Si::cartridge(eeprom);
        if cartridge
            .as_deref()
            .is_some_and(CartridgeImage::has_joybus_clock)
        {
            si.attach_clock(crate::CartridgeClock::default(), machine.cpu.time);
        }
        machine.cartridge_si = Some(si);
        machine.cartridge_ai = Some(Ai::cartridge(tv));
        machine.vi = Some(crate::vi::Vi::cartridge(tv));
        machine.cartridge = cartridge;
        machine.rsp = Some(Rsp::default());
        machine.pi = Some(Pi::default());
        machine.mi = Some(MipsInterface::default());
        machine.dp = Some(crate::dp::Dpc::default());
        machine.hidden_rdram = Some(crate::hidden_rdram::HiddenRdram::new(
            crate::dp::power_on_hidden_rdram(machine.ram.len()),
        ));
        machine.ri = Some(RdramInterface::default());
        machine
    }

    /// Run the cartridge test's RSP for at most this many retirements.
    /// Other profiles do not expose an RSP test execution entry point, and none
    /// is available inside a tick whose host-rendered RDP submission has not
    /// finished, since that tick's SP DMA progress is still to run.
    pub fn run_rsp(&mut self, instruction_budget: u64) -> Option<RspRunReport> {
        // The manual RSP does not check deferred RDP output.
        if self
            .dp
            .as_ref()
            .is_some_and(|dp| dp.tick_unfinished() || dp.output_deferred())
        {
            return None;
        }
        let (rsp, mut dpc) = self.rsp_with_dpc()?;
        rsp.manually_clocked()
            .then(|| rsp.run(instruction_budget, &mut dpc))
    }

    fn load_words(
        ram_bytes: usize,
        cop0: Option<crate::cop0::Cop0>,
        load_at: PhysicalAddress,
        entry: VirtualAddress,
        program: &[u8],
    ) -> Result<Self, TestLoadError> {
        if program.is_empty() || !program.len().is_multiple_of(4) || !load_at.0.is_multiple_of(4) {
            return Err(TestLoadError::InvalidProgram);
        }
        let range =
            Self::ram_range(ram_bytes, load_at, program.len()).ok_or(TestLoadError::OutsideRam)?;
        let entry_address = entry
            .direct_physical(cop0.is_some())
            .ok_or(TestLoadError::InvalidEntry)?;
        let entry_offset =
            usize::try_from(entry_address.0).map_err(|_| TestLoadError::InvalidEntry)?;
        if !entry_offset.is_multiple_of(4) || !range.contains(&entry_offset) {
            return Err(TestLoadError::InvalidEntry);
        }
        let mut machine = Self::with_ram(entry, ram_bytes);
        machine.cop0 = cop0;
        machine.ram[range].copy_from_slice(program);
        Ok(machine)
    }

    /// Apply and return a byte input record with the actual guest time.
    pub fn record_test_write(
        &mut self,
        address: PhysicalAddress,
        value: u8,
    ) -> Result<TestWrite, TestWriteError> {
        let record = TestWrite {
            at: self.cpu.time,
            address,
            value,
        };
        self.replay_test_write(record)?;
        Ok(record)
    }

    /// Reapply a caller-recorded input at its original guest boundary.
    /// The caller preserves observation order for records at the same time.
    pub fn replay_test_write(&mut self, record: TestWrite) -> Result<(), TestWriteError> {
        if record.at != self.cpu.time {
            return Err(TestWriteError::WrongTime);
        }
        // A direct RDRAM write does not check deferred RDP output, and an
        // RSP move owed for publication still belongs to this tick.
        if self
            .dp
            .as_ref()
            .is_some_and(|dp| dp.tick_unfinished() || dp.output_deferred())
            || self
                .rsp
                .as_ref()
                .is_some_and(crate::rsp::Rsp::publication_owed)
        {
            return Err(TestWriteError::UnfinishedTick);
        }
        let range = self
            .rdram_range(record.address, 1)
            .ok_or(TestWriteError::OutsideRam)?;
        self.ram[range.start] = record.value;
        // A replayed observation is no bus transfer and leaves the ninth bits,
        // but an RDP host still has to see the byte.
        if let Some(hidden) = self.hidden_rdram.as_mut() {
            hidden.record(range.start..range.start + 1);
        }
        Ok(())
    }

    pub fn snapshot(&self) -> Snapshot {
        debug_assert!(!self.rdp_output_sent(), "a snapshot would lose the drawing");
        Snapshot {
            state: self.capture_state(),
        }
    }

    /// Encode the same bytes as `self.snapshot().to_bytes()` without
    /// making an intermediate copy of RDRAM or its hidden bits.
    pub fn snapshot_bytes(&self) -> Vec<u8> {
        debug_assert!(!self.rdp_output_sent(), "a snapshot would lose the drawing");
        self.capture_state::<&[u8]>().encode()
    }

    /// When the guest can next observe the DPC.
    fn dpc_time(&self) -> crate::GuestTime {
        match &self.fast {
            Some(fast) => fast.dpc_time(self.cpu.time),
            None => self.cpu.time,
        }
    }

    fn capture_state<'a, Ram: From<&'a [u8]>>(&'a self) -> SnapshotState<Ram> {
        SnapshotState {
            cpu: self.cpu,
            hi_lo: self.hi_lo,
            cop1: self.cop1,
            cop2_latch: self.cop2_latch,
            ram: Ram::from(self.ram.as_ref()),
            devices: self.devices.clone(),
            cop0: self.cop0,
            icache: self.icache.clone(),
            dcache: self.dcache.clone(),
            cartridge: self.cartridge.clone(),
            cartridge_save: self.cartridge_save.clone(),
            is_viewer_ram: self.is_viewer.as_ref().map(|viewer| viewer.ram().into()),
            sc64: self.sc64.as_ref().map(crate::sc64::Sc64::snapshot),
            disk_drive: self.disk_drive.clone(),
            pif_rom: self.pif_rom.clone(),
            rsp: self.rsp.clone(),
            pi: self.pi,
            cartridge_si: self.cartridge_si.as_ref().map(Si::snapshot),
            cartridge_ai: self.cartridge_ai.clone(),
            vi: self.vi.clone(),
            mi: self.mi,
            dp: self.dp.as_ref().map(|dp| dp.snapshot(self.dpc_time())),
            hidden_rdram: self
                .hidden_rdram
                .as_ref()
                .map(|hidden| Ram::from(hidden.values())),
            ri: self.ri,
            cpu_stall: self.cpu_stall,
            store_buffer: self.store_buffer.remaining(self.cpu.time.ticks()),
            dirty_refill: self.dirty_refill.remaining(self.cpu.time.ticks()),
            index_writeback: self.index_writeback.remaining(self.cpu.time.ticks()),
            sp_status_write: self.sp_status_write.remaining(self.cpu.time.ticks()),
            fast: self.fast.clone(),
        }
    }

    pub fn restore(&mut self, snapshot: &Snapshot) {
        self.restore_except_rdram(snapshot);
        self.ram.clone_from(&snapshot.state.ram);
        self.replace_hidden_rdram(snapshot.state.hidden_rdram.clone());
    }

    /// Restore a one-use checkpoint, taking over both RDRAM buffers.
    pub fn restore_owned(&mut self, snapshot: Snapshot) {
        self.restore_except_rdram(&snapshot);
        self.ram = snapshot.state.ram;
        self.replace_hidden_rdram(snapshot.state.hidden_rdram);
    }

    fn replace_hidden_rdram(&mut self, bytes: Option<Box<[u8]>>) {
        // All pages need publication to the RDP host after either restore.
        self.hidden_rdram = bytes.map(crate::hidden_rdram::HiddenRdram::new);
    }

    fn restore_except_rdram(&mut self, snapshot: &Snapshot) {
        let snapshot = &snapshot.state;
        self.cpu = snapshot.cpu;
        self.hi_lo = snapshot.hi_lo;
        self.cop1 = snapshot.cop1;
        self.cop2_latch = snapshot.cop2_latch;
        self.devices.clone_from(&snapshot.devices);
        self.cop0 = snapshot.cop0;
        self.icache.clone_from(&snapshot.icache);
        self.dcache.clone_from(&snapshot.dcache);
        if let Some(observer) = self.code_observer.as_mut() {
            let same_image = self.cartridge.as_deref().map(CartridgeImage::sha256)
                == snapshot.cartridge.as_deref().map(CartridgeImage::sha256);
            observer.rebase(snapshot.ram.len(), same_image);
        }
        self.cartridge.clone_from(&snapshot.cartridge);
        self.cartridge_save.clone_from(&snapshot.cartridge_save);
        // Only the board's RAM is guest state. Restore leaves the emitted
        // text stream as it is, drained or not; a snapshot without the
        // board detaches it together with its stream.
        match &snapshot.is_viewer_ram {
            None => self.is_viewer = None,
            Some(ram) => self
                .is_viewer
                .get_or_insert_with(crate::is_viewer::IsViewer::new)
                .restore_ram(ram),
        }
        // Snapshots carry the whole board, card image included, like the
        // cartridge image above. Undrained USB packets stay, like IS-Viewer
        // text.
        match (&mut self.sc64, &snapshot.sc64) {
            (Some(live), Some(saved)) => live.restore_from(saved),
            (live, saved) => live.clone_from(saved),
        }
        self.disk_drive.clone_from(&snapshot.disk_drive);
        self.pif_rom.clone_from(&snapshot.pif_rom);
        let wider_view = self.wider_view();
        let flat = self.flat_shape();
        self.rsp.clone_from(&snapshot.rsp);
        self.set_wider_view(wider_view);
        self.pi = snapshot.pi;
        self.cartridge_si.clone_from(&snapshot.cartridge_si);
        self.cartridge_ai.clone_from(&snapshot.cartridge_ai);
        if let Some(observer) = self.ai_observer.as_mut() {
            observer.rebase(self.cartridge_ai.as_ref());
        }
        self.vi.clone_from(&snapshot.vi);
        self.mi = snapshot.mi;
        self.dp.clone_from(&snapshot.dp);
        self.set_flat_shape(flat);
        self.ri = snapshot.ri;
        self.cpu_stall = snapshot.cpu_stall;
        self.store_buffer =
            crate::cpu_stall::StoreBuffer::restore(self.cpu.time.ticks(), snapshot.store_buffer);
        self.dirty_refill =
            crate::cpu_stall::DirtyRefill::restore(self.cpu.time.ticks(), snapshot.dirty_refill);
        self.index_writeback = crate::cpu_stall::IndexWriteback::restore(
            self.cpu.time.ticks(),
            snapshot.index_writeback,
        );
        self.sp_status_write = crate::cpu_stall::SpStatusWrite::restore(
            self.cpu.time.ticks(),
            snapshot.sp_status_write,
        );
        self.fast.clone_from(&snapshot.fast);
        self.fast_restored(snapshot.ram.len());
        #[cfg(feature = "graphics-tasks")]
        self.graphics_tasks_restored();
    }

    /// SHA-256 of the declared diagnostic canonical encoding in the architecture guide.
    pub fn state_digest(&self) -> [u8; 32] {
        let mut hash = Sha256::new();
        let tag: &[u8] = if self.pif_rom.is_some() {
            b"pinch64/bootstrap-test-state/v6\0"
        } else if self.has_cartridge_bus_media() {
            b"pinch64/cartridge-test-state/v56\0"
        } else if self.cop0.is_some() {
            b"pinch64/kernel-test-state/v20\0"
        } else if self.ram.len() == Self::M0_RAM_BYTES {
            b"pinch64/m0-state/v1\0"
        } else {
            b"pinch64/m1-state/v2\0"
        };
        hash.update(tag);
        hash.update(self.cpu.pc.0.to_be_bytes());
        hash.update(self.cpu.time.ticks().to_be_bytes());
        for value in self.cpu.registers() {
            hash.update(value.to_be_bytes());
        }
        match self.cpu.delay_slot {
            Some(slot) => {
                hash.update([1]);
                hash.update(slot.branch_pc.0.to_be_bytes());
                hash.update(slot.resume_pc.0.to_be_bytes());
            }
            None => hash.update([0]),
        }
        hash.update(self.ram.as_ref());
        if let Some(devices) = self.devices.as_ref() {
            let mut bytes = Vec::new();
            devices.encode(&mut bytes);
            hash.update(bytes);
        }
        if let Some(cop0) = &self.cop0 {
            hash.update(cop0.bad_vaddr.0.to_be_bytes());
            hash.update(cop0.status.to_be_bytes());
            hash.update(cop0.cause.to_be_bytes());
            hash.update(cop0.epc.0.to_be_bytes());
            hash.update(cop0.error_epc.0.to_be_bytes());
            hash.update(cop0.count_offset.to_be_bytes());
            if self.has_cartridge_bus_media() {
                hash.update(cop0.count_origin.to_be_bytes());
            }
            hash.update(cop0.compare.to_be_bytes());
            hash.update(cop0.watch_lo.to_be_bytes());
            hash.update([cop0.watch_hi]);
            hash.update([match cop0.watch_pending {
                None => 0,
                Some(watch) => 1 + u8::from(watch.store),
            }]);
            if let Some(watch) = cop0.watch_pending {
                hash.update(watch.address.0.to_be_bytes());
            }
            hash.update([cop0.parity_error]);
            hash.update(cop0.write_latch.to_be_bytes());
            hash.update(self.hi_lo.hi.to_be_bytes());
            hash.update(self.hi_lo.lo.to_be_bytes());
            cop0.tlb.hash_state(&mut hash);
            hash.update(cop0.context.to_be_bytes());
            hash.update(cop0.xcontext.to_be_bytes());
            for register in self.cop1.registers() {
                hash.update(register.to_be_bytes());
            }
            hash.update(self.cop1.fcsr().to_be_bytes());
            hash.update(self.cop2_latch.to_be_bytes());
            hash.update(cop0.config.to_be_bytes());
            hash.update(cop0.ll_addr.to_be_bytes());
            hash.update([u8::from(cop0.ll_bit)]);
            hash.update(cop0.tag_lo.to_be_bytes());
            crate::icache::InstructionCache::hash_state(self.icache.as_deref(), &mut hash);
            crate::dcache::DataCache::hash_state(self.dcache.as_deref(), &mut hash);
        }
        if let Some(fast) = &self.fast {
            fast.hash_state(self.cpu.time, &mut hash);
        }
        if let Some(cartridge) = &self.cartridge {
            hash.update(cartridge.sha256());
        }
        if let Some(rsp) = &self.rsp {
            rsp.hash_state(&mut hash);
        }
        if let Some(pi) = &self.pi {
            pi.hash_state(&mut hash);
        }
        if let Some(mi) = &self.mi {
            hash.update(mi.state_bytes());
            if mi.upper() {
                hash.update(b"MIUP\0");
            }
        }
        if let Some(ri) = &self.ri {
            ri.hash_state(&mut hash);
        }
        if let Some(dp) = &self.dp {
            dp.hash_state(&mut hash, self.dpc_time());
        }
        if let Some(hidden) = &self.hidden_rdram {
            hash.update(b"HRDR\0");
            hash.update(hidden.values());
        }
        if self.has_cartridge_bus_media() {
            hash.update([u8::from(self.cartridge_si.is_some())]);
            if let Some(si) = &self.cartridge_si {
                let mut bytes = Vec::new();
                si.encode_cartridge(&mut bytes);
                hash.update(bytes);
            }
            hash.update([u8::from(self.cartridge_ai.is_some())]);
            if let Some(ai) = &self.cartridge_ai {
                let mut bytes = Vec::new();
                ai.encode_cartridge(&mut bytes);
                hash.update(bytes);
            }
            hash.update([u8::from(self.vi.is_some())]);
            if let Some(vi) = &self.vi {
                vi.hash_state(&mut hash);
            }
            match &self.cartridge_save {
                None => hash.update([0]),
                Some(ParallelSave::Sram(sram)) => {
                    hash.update([match sram.len() {
                        SRAM_BYTES => 1,
                        crate::cartridge::BANKED_SRAM_BYTES => 3,
                        crate::cartridge::LINEAR_SRAM_BYTES => 4,
                        _ => unreachable!("validated SRAM capacity"),
                    }]);
                    hash.update(sram.as_ref());
                }
                Some(ParallelSave::Flash(flash)) => {
                    flash.hash_state(&mut hash);
                }
            }
            if let Some(viewer) = &self.is_viewer {
                viewer.hash_state(&mut hash);
            }
            if let Some(board) = &self.sc64 {
                board.hash_state(&mut hash);
            }
            if let Some(drive) = &self.disk_drive {
                drive.hash_state(&mut hash);
            }
        }
        if let Some(stall) = &self.cpu_stall {
            hash.update(b"CPST\0");
            hash.update(stall.pending.to_be_bytes());
            hash.update([stall.cop1_result.unwrap_or(0xff)]);
            if let Some(register) = stall.count_writeback {
                hash.update(b"CTWB\0");
                hash.update([register]);
            }
            if stall.invalidated_fetch {
                hash.update(b"IFWD\0");
            }
            if stall.interrupt_delay {
                hash.update(b"INTD\0");
            }
            if let Some(read) = stall.dmem_read {
                hash.update(b"DMRD\0");
                hash.update(read.instruction.to_be_bytes());
                hash.update(read.fetch_cost.to_be_bytes());
            }
            let stores = self.store_buffer.remaining(self.cpu.time.ticks());
            if stores != [0; 4] {
                hash.update(b"STBF\0");
                hash.update(stores);
            }
            let dirty = self.dirty_refill.remaining(self.cpu.time.ticks());
            if dirty != 0 {
                hash.update(b"DRFL\0");
                hash.update([dirty]);
            }
            let indexed = self.index_writeback.remaining(self.cpu.time.ticks());
            if indexed != 0 {
                hash.update(b"IXWB\0");
                hash.update([indexed]);
            }
            let readback = self.sp_status_write.remaining(self.cpu.time.ticks());
            if readback != 0 {
                hash.update(b"SPWR\0");
                hash.update([readback]);
            }
        }
        if let Some(rom) = &self.pif_rom {
            hash.update(rom.as_slice());
        }
        hash.finalize().into()
    }
}
