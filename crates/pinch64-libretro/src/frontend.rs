// SPDX-License-Identifier: GPL-3.0-or-later

//! The libretro C ABI. Every `unsafe` block here relies on the frontend keeping
//! the libretro API contract (libretro.h, `RETRO_API_VERSION` 1):
//!
//! - entry points are called from one thread, in the documented order;
//! - callback pointers stay valid until replaced or until `retro_deinit`;
//! - `retro_get_system_info`/`retro_get_system_av_info` receive writable structs;
//! - `retro_load_game` content data is readable for `size` bytes during the
//!   call, and so is each of `retro_load_game_special`'s `count` entries;
//!   a non-null content path is a NUL-terminated string readable during the
//!   call;
//! - `retro_serialize`/`retro_unserialize` buffers are valid for `size` bytes;
//! - the frontend accesses `RETRO_MEMORY_SAVE_RAM` only between entry points
//!   or from its own threads while no `retro_run` is running (RetroArch's
//!   autosave locks around `retro_run`), and not after unload. Rust code reaches
//!   that memory only through its raw pointer, under the frontend lock
//!   ([`SaveMemory`]), and writes it only in `retro_load_game`,
//!   `retro_load_game_special` and `retro_run`.
//!   The Transfer Pak subsystems' Game Boy save memories
//!   ([`GAME_BOY_SAVE_MEMORY`] onward) and a cartridge clock's `RETRO_MEMORY_RTC`
//!   ([`ClockMemory`]) follow the same rules.
//! - the frontend accesses `RETRO_MEMORY_SYSTEM_RAM` ([`SystemMemory`]) only
//!   between entry points, as rcheevos does after each `retro_run`: Rust code
//!   rewrites it in `retro_run`, `retro_reset`, `retro_unserialize` and the
//!   first `retro_get_memory_data` that asks for it.
//!
//! Frontends re-enter the core from inside callbacks: RetroArch 1.18 calls
//! `retro_set_environment` and `retro_get_system_av_info` from inside
//! `RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO` while it reinitialises its drivers.
//! So no lock is held while a frontend callback runs. The callbacks live in
//! [`CALLBACKS`]. Copy each replaceable callback out under a brief lock
//! immediately before use, even between reads or batches in a single run.
//! The session and its buffers live in [`FRONTEND`], released before any
//! callback. The announced AV parameters use atomics so driver
//! reinitialisation can query them.
//!
//! A panic that reaches any entry point aborts the host process, because
//! unwinding out of an `extern "C"` function aborts. Core invariant failures
//! are therefore process-fatal here; this adapter does not catch them. The
//! poison recovery in [`frontend`] and [`callbacks`] only matters to tests.

mod debug_log;
mod disk;
mod pacing;
mod save_file;
mod sd_card;
mod voice;

use core::ffi::{CStr, c_char, c_uint, c_void};
use core::mem::MaybeUninit;
use std::ffi::CString;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use pinch64_core::{
    AudioBatch, CartridgeClock, CartridgeImage, Engine, SnapshotBuild, VideoError, VideoFrame,
};

use crate::retro::{self, RetroPad};
use crate::save::{self, FrontendMemory, SaveMemory};
use crate::sys;
use pinch64_host::{
    self as host, Accessory, CartridgeField, CartridgeSession, FieldOutcome, LaunchHardware,
    Session,
};

struct Callbacks {
    pacing: Option<pacing::Audio>,
    environment: sys::retro_environment_t,
    registration: EnvironmentRegistration,
    video: sys::retro_video_refresh_t,
    audio_batch: sys::retro_audio_sample_batch_t,
    input_poll: sys::retro_input_poll_t,
    input_state: sys::retro_input_state_t,
    /// From `RETRO_ENVIRONMENT_GET_LOG_INTERFACE`, when the frontend offers one.
    log: sys::retro_log_printf_t,
    /// From `RETRO_ENVIRONMENT_GET_RUMBLE_INTERFACE`, when the frontend offers one.
    rumble: sys::retro_set_rumble_state_t,
}

const NO_CALLBACKS: Callbacks = Callbacks {
    pacing: None,
    environment: None,
    registration: EnvironmentRegistration(0),
    video: None,
    audio_batch: None,
    input_poll: None,
    input_state: None,
    log: None,
    rumble: None,
};

const EXPANSION_PAK: &CStr = c"pinch64_expansion_pak";

const PROTECT_SAVES: &CStr = c"pinch64_protect_saves";

const HOMEBREW_EEPROM: &CStr = c"pinch64_homebrew_eeprom";

const STICK_DEADZONE: &CStr = c"pinch64_stick_deadzone";

const VOICE_UNIT: &CStr = c"pinch64_voice_unit";

const MOUSE: &CStr = c"pinch64_mouse";

const BIO_SENSOR: &CStr = c"pinch64_bio_sensor";

const DEBUG_BOARDS: &CStr = c"pinch64_debug_boards";

const GAMESHARK_BUTTON: &CStr = c"pinch64_gameshark_button";

const ENGINE: &CStr = c"pinch64_engine";

/// The fast engine is qualified on x86-64 only (decision D34), where it is the
/// default. Other hosts run the accurate one and don't offer the choice.
const FAST_ENGINE: bool = cfg!(target_arch = "x86_64");

/// The core options for controller Paks, console memory, saves and input, with
/// their descriptions and values, the first being the default, in the
/// `RETRO_ENVIRONMENT_SET_VARIABLES` format. Auto is first for every Pak slot.
const OPTIONS: [(&CStr, &CStr); PORTS + 9 + FAST_ENGINE as usize] = [
    (
        c"pinch64_pak1",
        c"Controller 1 Pak (auto on reset, remove via none); auto|memory|rumble|none|transfer",
    ),
    (
        c"pinch64_pak2",
        c"Controller 2 Pak (auto on reset, remove via none); auto|memory|rumble|none|transfer",
    ),
    (
        c"pinch64_pak3",
        c"Controller 3 Pak (auto on reset, remove via none); auto|memory|rumble|none|transfer",
    ),
    (
        c"pinch64_pak4",
        c"Controller 4 Pak (auto on reset, remove via none); auto|memory|rumble|none|transfer",
    ),
    (
        EXPANSION_PAK,
        c"Expansion Pak (reload game); auto|disabled|enabled",
    ),
    (
        PROTECT_SAVES,
        c"Protect saves from state loads (reload game); enabled|allow rollback",
    ),
    (
        HOMEBREW_EEPROM,
        c"Homebrew EEPROM writes (reload game); timed|buffered",
    ),
    (STICK_DEADZONE, c"Left stick dead zone; standard|frontend"),
    (
        VOICE_UNIT,
        c"Voice Recognition Unit (reload game, controller 1 Select picks a word, L3 says it); auto|off|controller 4|controller 3|controller 2",
    ),
    (
        MOUSE,
        c"N64 Mouse (reload game, reads the frontend's mouse for that port); auto|off|controller 1|controller 2|controller 3|controller 4",
    ),
    (
        BIO_SENSOR,
        c"Bio Sensor in controller 1 (reload game, replaces its Pak); off|40 bpm|50 bpm|60 bpm|70 bpm|80 bpm|90 bpm|100 bpm|110 bpm|120 bpm|130 bpm|140 bpm|150 bpm",
    ),
    (
        DEBUG_BOARDS,
        c"Homebrew debug boards (reload game, IS-Viewer 64 and SummerCart64 USB text go to the log); off|on",
    ),
    (
        GAMESHARK_BUTTON,
        c"GameShark button for 88, 89, A8 and A9 cheats (reload game, controller 1 Select, not with a Voice Recognition Unit); off|on",
    ),
    #[cfg(target_arch = "x86_64")]
    (
        ENGINE,
        c"Engine (reload game, fast needs less CPU but times games less exactly); fast|accurate",
    ),
];

/// The timing that the log names: the chosen engine's, and the running one's
/// where that is another, as before the fast engine takes over.
fn timing_report(chosen: Engine, running: Engine) -> String {
    let label = |engine: Engine| {
        let timing = engine.timing_profile();
        format!("{} v{}", timing.name, timing.version)
    };
    if chosen == running {
        label(chosen)
    } else {
        format!("{} requested, {} active", label(chosen), label(running))
    }
}

/// Rewind can issue an ordinary load before every field. Report the first
/// and any change of timing. Track run-ahead and netplay separately so
/// their repeated restores neither flood the log nor hide a player's load.
#[derive(Default)]
struct RestoreLog {
    ordinary: Option<Engine>,
    since_run: bool,
    background: Option<Engine>,
}

impl RestoreLog {
    fn loaded(&mut self, ordinary: bool, running: Engine) -> bool {
        let last = if ordinary {
            self.since_run = true;
            &mut self.ordinary
        } else {
            &mut self.background
        };
        last.replace(running) != Some(running)
    }

    fn ran(&mut self) {
        if !std::mem::take(&mut self.since_run) {
            self.ordinary = None;
        }
    }
}

/// The engine that the option asks for, read at load. Where the choice is
/// offered, only an explicit `accurate` leaves the fast one.
fn engine() -> Engine {
    if FAST_ENGINE && option(ENGINE, |value| value != b"accurate").unwrap_or(true) {
        Engine::Fast
    } else {
        Engine::Exact
    }
}

/// Whether the debug boards option is on, read at load.
fn debug_boards() -> bool {
    option(DEBUG_BOARDS, |value| value == b"on").unwrap_or(false)
}

/// Whether the GameShark button option is on, read at load.
fn gameshark_button() -> bool {
    option(GAMESHARK_BUTTON, |value| value == b"on").unwrap_or(false)
}

/// The port, counted from 0, that the voice unit option names, read at load.
fn voice_unit_port() -> Option<usize> {
    option(VOICE_UNIT, |value| match value {
        b"controller 2" => Some(1),
        b"controller 3" => Some(2),
        b"controller 4" => Some(3),
        _ => None,
    })
    .flatten()
}

/// The port, counted from 0, that the mouse option names, read at load.
fn mouse_port() -> Option<usize> {
    option(MOUSE, |value| match value {
        b"controller 1" => Some(0),
        b"controller 2" => Some(1),
        b"controller 3" => Some(2),
        b"controller 4" => Some(3),
        _ => None,
    })
    .flatten()
}

/// The beats per minute of the Bio Sensor option, read at load, or `None`
/// when it is off, missing or not one of the offered rates.
fn bio_sensor_rate() -> Option<u16> {
    option(BIO_SENSOR, |value| {
        (40..=150)
            .step_by(10)
            .find(|rate| value == format!("{rate} bpm").as_bytes())
    })
    .flatten()
}

/// `retro_load_game_special`'s game type for the Transfer Pak subsystem.
const TRANSFER_PAK_SUBSYSTEM: c_uint = 1;
/// `retro_load_game_special`'s game type for a cartridge with a 64DD disk.
const DISK_DRIVE_SUBSYSTEM: c_uint = 2;
/// `retro_load_game_special`'s game type for a cartridge in a SummerCart64
/// with an SD card.
const SD_CARD_SUBSYSTEM: c_uint = 3;
/// `retro_load_game_special`'s game types for Transfer Paks in controllers
/// 1–2, 1–3 and 1–4: [`TRANSFER_PAKS_BASE`] + the number of Paks, so 4 to 6.
const TRANSFER_PAKS_BASE: c_uint = 2;
/// The Game Boy save of the cartridge in controller *n*'s Transfer Pak is
/// memory type `GAME_BOY_SAVE_MEMORY + n - 1`, which the frontend persists as
/// `<Game Boy ROM name>.sav` (see [`host::game_boy_save`]): its RAM and, for
/// an MBC3 timer, the 48-byte clock footer that BGB, VBA-M and SameBoy share.
/// Subsystem memory types start at 0x100 (libretro.h).
const GAME_BOY_SAVE_MEMORY: c_uint = 0x100;

/// The Transfer Pak port whose Game Boy save is memory type `id`.
fn game_boy_save_port(id: c_uint) -> Option<usize> {
    id.checked_sub(GAME_BOY_SAVE_MEMORY)
        .map(|port| port as usize)
        .filter(|&port| port < PORTS)
}

/// `RETRO_ENVIRONMENT_SET_SUBSYSTEM_INFO` data, which the frontend keeps.
struct SubsystemInfo([sys::retro_subsystem_info; 7]);
// SAFETY: every pointer is to immutable static data.
unsafe impl Sync for SubsystemInfo {}

struct SubsystemRoms<const N: usize>([sys::retro_subsystem_rom_info; N]);
// SAFETY: as above.
unsafe impl<const N: usize> Sync for SubsystemRoms<N> {}

struct SubsystemMemory<const N: usize>([sys::retro_subsystem_memory_info; N]);
// SAFETY: as above.
unsafe impl<const N: usize> Sync for SubsystemMemory<N> {}

/// The N64 cartridge's save memory keeps its usual `.srm` file, and a
/// cartridge clock its `.rtc` file. A cartridge without a clock exposes no
/// clock memory, so the frontend keeps no file for it.
static N64_SAVE: SubsystemMemory<2> = SubsystemMemory([
    sys::retro_subsystem_memory_info {
        extension: c"srm".as_ptr(),
        type_: sys::RETRO_MEMORY_SAVE_RAM,
    },
    sys::retro_subsystem_memory_info {
        extension: c"rtc".as_ptr(),
        type_: sys::RETRO_MEMORY_RTC,
    },
]);

/// Each Transfer Pak's Game Boy save, by port.
static GAME_BOY_SAVES: [SubsystemMemory<1>; PORTS] = {
    let mut saves = [const {
        SubsystemMemory([sys::retro_subsystem_memory_info {
            extension: c"sav".as_ptr(),
            type_: GAME_BOY_SAVE_MEMORY,
        }])
    }; PORTS];
    let mut port = 0;
    while port < PORTS {
        saves[port].0[0].type_ = GAME_BOY_SAVE_MEMORY + port as c_uint;
        port += 1;
    }
    saves
};

const N64_ROM: sys::retro_subsystem_rom_info = sys::retro_subsystem_rom_info {
    desc: c"N64 Cartridge".as_ptr(),
    valid_extensions: c"n64|v64|z64".as_ptr(),
    need_fullpath: false,
    block_extract: false,
    required: true,
    memory: N64_SAVE.0.as_ptr(),
    num_memory: N64_SAVE.0.len() as c_uint,
};

/// The N64 cartridge, then the Game Boy cartridges for controllers 1 to
/// `N - 1`.
const fn transfer_pak_roms<const N: usize>(descriptions: [&'static CStr; N]) -> SubsystemRoms<N> {
    let mut roms = [N64_ROM; N];
    let mut index = 1;
    while index < N {
        roms[index] = sys::retro_subsystem_rom_info {
            desc: descriptions[index].as_ptr(),
            valid_extensions: c"gb|gbc".as_ptr(),
            need_fullpath: false,
            block_extract: false,
            required: true,
            memory: GAME_BOY_SAVES[index - 1].0.as_ptr(),
            num_memory: 1,
        };
        index += 1;
    }
    SubsystemRoms(roms)
}

static TRANSFER_PAK_ROMS: SubsystemRoms<2> =
    transfer_pak_roms([c"N64 Cartridge", c"Game Boy Cartridge"]);
static TRANSFER_PAKS_2_ROMS: SubsystemRoms<3> = transfer_pak_roms([
    c"N64 Cartridge",
    c"Game Boy Cartridge (Controller 1)",
    c"Game Boy Cartridge (Controller 2)",
]);
static TRANSFER_PAKS_3_ROMS: SubsystemRoms<4> = transfer_pak_roms([
    c"N64 Cartridge",
    c"Game Boy Cartridge (Controller 1)",
    c"Game Boy Cartridge (Controller 2)",
    c"Game Boy Cartridge (Controller 3)",
]);
static TRANSFER_PAKS_4_ROMS: SubsystemRoms<5> = transfer_pak_roms([
    c"N64 Cartridge",
    c"Game Boy Cartridge (Controller 1)",
    c"Game Boy Cartridge (Controller 2)",
    c"Game Boy Cartridge (Controller 3)",
    c"Game Boy Cartridge (Controller 4)",
]);

/// The cartridge keeps its own saves. The core keeps the disk's writes in
/// the save directory itself, so the disk has no memory for the frontend.
/// The disk may be an M3U playlist of disks.
static DISK_DRIVE_ROMS: SubsystemRoms<2> = SubsystemRoms([
    sys::retro_subsystem_rom_info {
        desc: c"N64 Cartridge".as_ptr(),
        valid_extensions: c"n64|v64|z64".as_ptr(),
        need_fullpath: false,
        block_extract: false,
        required: true,
        memory: N64_SAVE.0.as_ptr(),
        num_memory: N64_SAVE.0.len() as c_uint,
    },
    sys::retro_subsystem_rom_info {
        desc: c"64DD Disk".as_ptr(),
        valid_extensions: c"ndd|d64|m3u".as_ptr(),
        need_fullpath: false,
        block_extract: false,
        required: true,
        memory: core::ptr::null(),
        num_memory: 0,
    },
]);

/// The cartridge keeps its own saves. The core keeps the card's writes in
/// the save directory itself, so the card has no memory for the frontend.
static SD_CARD_ROMS: SubsystemRoms<2> = SubsystemRoms([
    sys::retro_subsystem_rom_info {
        desc: c"N64 Cartridge".as_ptr(),
        valid_extensions: c"n64|v64|z64".as_ptr(),
        need_fullpath: false,
        block_extract: false,
        required: true,
        memory: N64_SAVE.0.as_ptr(),
        num_memory: N64_SAVE.0.len() as c_uint,
    },
    sys::retro_subsystem_rom_info {
        desc: c"SD Card Image".as_ptr(),
        valid_extensions: c"img".as_ptr(),
        need_fullpath: false,
        block_extract: false,
        required: true,
        memory: core::ptr::null(),
        num_memory: 0,
    },
]);

static SUBSYSTEMS: SubsystemInfo = SubsystemInfo([
    sys::retro_subsystem_info {
        desc: c"N64 Transfer Pak".as_ptr(),
        ident: c"transferpak".as_ptr(),
        roms: TRANSFER_PAK_ROMS.0.as_ptr(),
        num_roms: TRANSFER_PAK_ROMS.0.len() as c_uint,
        id: TRANSFER_PAK_SUBSYSTEM,
    },
    sys::retro_subsystem_info {
        desc: c"N64 Cartridge and 64DD Disk".as_ptr(),
        ident: c"ndd".as_ptr(),
        roms: DISK_DRIVE_ROMS.0.as_ptr(),
        num_roms: DISK_DRIVE_ROMS.0.len() as c_uint,
        id: DISK_DRIVE_SUBSYSTEM,
    },
    sys::retro_subsystem_info {
        desc: c"N64 Cartridge and SD Card (SummerCart64)".as_ptr(),
        ident: c"sc64".as_ptr(),
        roms: SD_CARD_ROMS.0.as_ptr(),
        num_roms: SD_CARD_ROMS.0.len() as c_uint,
        id: SD_CARD_SUBSYSTEM,
    },
    sys::retro_subsystem_info {
        desc: c"N64 Transfer Paks (Controllers 1-2)".as_ptr(),
        ident: c"transferpak2".as_ptr(),
        roms: TRANSFER_PAKS_2_ROMS.0.as_ptr(),
        num_roms: TRANSFER_PAKS_2_ROMS.0.len() as c_uint,
        id: TRANSFER_PAKS_BASE + 2,
    },
    sys::retro_subsystem_info {
        desc: c"N64 Transfer Paks (Controllers 1-3)".as_ptr(),
        ident: c"transferpak3".as_ptr(),
        roms: TRANSFER_PAKS_3_ROMS.0.as_ptr(),
        num_roms: TRANSFER_PAKS_3_ROMS.0.len() as c_uint,
        id: TRANSFER_PAKS_BASE + 3,
    },
    sys::retro_subsystem_info {
        desc: c"N64 Transfer Paks (Controllers 1-4)".as_ptr(),
        ident: c"transferpak4".as_ptr(),
        roms: TRANSFER_PAKS_4_ROMS.0.as_ptr(),
        num_roms: TRANSFER_PAKS_4_ROMS.0.len() as c_uint,
        id: TRANSFER_PAKS_BASE + 4,
    },
    sys::retro_subsystem_info {
        desc: core::ptr::null(),
        ident: core::ptr::null(),
        roms: core::ptr::null(),
        num_roms: 0,
        id: 0,
    },
]);

/// A Transfer Pak subsystem's Game Boy cartridge and its save memory, which
/// the frontend writes the loaded file into after `retro_load_game_special`
/// and persists.
struct GameBoyMemory {
    rom: Arc<[u8]>,
    /// The save file's bytes; empty for a cartridge that keeps no save. Its
    /// address and size stay fixed until unload.
    memory: FrontendMemory,
}

impl GameBoyMemory {
    fn new(bytes: &[u8]) -> Result<Self, host::game_boy_save::GameBoySaveError> {
        host::GameBoyCartridge::check_rom(bytes)?;
        let rom: Arc<[u8]> = bytes.into();
        let blank = host::game_boy_save::mount(rom.clone(), None)?;
        // A new save until the frontend loads its file into this memory.
        let memory = FrontendMemory::new(
            host::game_boy_save::file(&blank, Default::default(), unix_now())
                .unwrap_or_default()
                .into_boxed_slice(),
        );
        Ok(Self { rom, memory })
    }

    /// The cartridge with what save memory holds. A frontend's file shorter
    /// than the memory (RAM alone, or a 44-byte clock footer) leaves the
    /// rest as the new cartridge's, a clock at day 0.
    ///
    /// The memory always has the full file's length, and reading masks the
    /// clock registers to their widths, so mounting does not fail; if it
    /// did, the cartridge would start new and its next publish would replace
    /// the loaded save.
    fn mount(&self) -> host::GameBoyCartridge {
        let file = (!self.memory.is_empty()).then(|| self.memory.read(0..self.memory.len()));
        host::game_boy_save::mount(self.rom.clone(), file.as_deref()).unwrap_or_else(|error| {
            warn_text(&format!(
                "Pinch64: the Game Boy save was not loaded ({error}); the cartridge starts new\n"
            ));
            host::game_boy_save::mount(self.rom.clone(), None)
                .expect("the cartridge mounted at load")
        })
    }
}

/// A cartridge clock's file as `RETRO_MEMORY_RTC`, which the frontend
/// persists as `<content>.rtc` and writes the loaded file into after
/// `retro_load_game`: the 32-byte layout of
/// [`host::cartridge_clock`]. Its address and size stay fixed until unload.
struct ClockMemory(FrontendMemory);

/// RDRAM as `RETRO_MEMORY_SYSTEM_RAM`, for frontend tools such as
/// RetroAchievements (rcheevos) and memory viewers. It follows
/// mupen64plus-libretro's layout, which N64 achievement sets are written
/// against: 8 MiB whatever is installed, with each 32-bit word in host byte
/// order, so on a little-endian host N64 byte `a` sits at offset `a ^ 3`.
/// Unanswered addresses read as zero, including the upper half with the
/// usual 4 MiB mapping. The core copies the CPU view, including the data
/// cache, on the first pointer request and then after every run, reset
/// and successful restore. The next copy replaces any frontend writes.
/// The address stays fixed until unload.
struct SystemMemory(FrontendMemory);

impl SystemMemory {
    const BYTES: usize = 8 << 20;

    fn new(machine: &pinch64_core::Machine) -> Self {
        let mut memory = Self(FrontendMemory::new(vec![0; Self::BYTES].into_boxed_slice()));
        memory.refresh(machine);
        memory
    }

    fn refresh(&mut self, machine: &pinch64_core::Machine) {
        self.0
            .fill(|bytes| machine.read_rdram_words_for_host(bytes.as_chunks_mut::<4>().0));
    }
}

impl ClockMemory {
    /// An unwritten file, so a frontend without one starts the clock at
    /// local time.
    fn new() -> Self {
        Self(FrontendMemory::new(Box::new(host::cartridge_clock::file(
            &Default::default(),
            u64::MAX,
        ))))
    }

    /// The clock this memory holds now, counting the wall time since its
    /// write (see [`host::cartridge_clock`]). The memory always has the
    /// file's length, so mounting does not fail.
    fn mount(&self) -> CartridgeClock {
        let file = self.0.read(0..self.0.len());
        host::cartridge_clock::mount(Some(&file), Some(host::cartridge_clock::WallClock::now()))
            .expect("clock memory holds a whole clock file")
    }
}

/// Unix seconds now, for a Game Boy clock footer's write time.
fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// A query can replace the environment. Look it up for each option and
/// read the frontend-owned value before another callback can invalidate it.
fn option<T>(key: &CStr, parse: impl FnOnce(&[u8]) -> T) -> Option<T> {
    let environment = environment()?;
    let mut variable = sys::retro_variable {
        key: key.as_ptr(),
        value: core::ptr::null(),
    };
    // SAFETY: the key lives through the call. A successful non-null reply
    // points to a NUL-terminated value valid until the next environment call.
    unsafe {
        if !environment(
            sys::RETRO_ENVIRONMENT_GET_VARIABLE,
            (&raw mut variable).cast(),
        ) || variable.value.is_null()
        {
            return None;
        }
        Some(parse(CStr::from_ptr(variable.value).to_bytes()))
    }
}

/// Query once per run because a frontend can clear its update flag on read.
fn options_changed() -> bool {
    let Some(query) = environment() else {
        return false;
    };
    let mut changed = false;
    // SAFETY: writable bool per libretro.h. No locks held across callbacks.
    let supported = unsafe {
        query(
            sys::RETRO_ENVIRONMENT_GET_VARIABLE_UPDATE,
            (&raw mut changed).cast(),
        )
    };
    supported && changed
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum StickDeadZone {
    #[default]
    Standard,
    Frontend,
}

impl StickDeadZone {
    fn current() -> Self {
        option(STICK_DEADZONE, |value| match value {
            b"frontend" => Self::Frontend,
            _ => Self::Standard,
        })
        .unwrap_or_default()
    }

    fn current_for_loaded_cartridge() -> Option<Self> {
        let cartridge_loaded = matches!(frontend().content, Some(Content::Cartridge(_)));
        cartridge_loaded.then(Self::current)
    }

    fn travel(self) -> host::StickTravel {
        match self {
            Self::Standard => host::StickTravel::default(),
            Self::Frontend => host::StickTravel::new(0, 127).expect("supported stick travel"),
        }
    }

    fn report(self) {
        let message = match self {
            Self::Standard => c"Pinch64: left stick dead zone standard (12)\n",
            Self::Frontend => c"Pinch64: left stick dead zone frontend (0)\n",
        };
        let log = callbacks().log;
        log_line(log, sys::retro_log_level::RETRO_LOG_INFO, message);
    }
}

/// What a controller's Pak slot holds, as its core option chooses, or for a
/// controller that a Transfer Pak subsystem gives a Game Boy cartridge, its
/// Transfer Pak.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PakChoice {
    Memory,
    Rumble,
    Empty,
    /// The Transfer Pak with the subsystem's Game Boy cartridge for this
    /// controller. No option chooses it.
    Transfer,
    /// A Transfer Pak with no cartridge, which the Pak option chooses at
    /// load or reset.
    EmptyTransfer,
    /// A Bio Sensor at this many beats per minute, which only the Bio
    /// Sensor option chooses, for controller 1 at load.
    Bio(u16),
}

/// Only a boot or reset resolves Auto. Live swaps require an explicit
/// accessory or explicit removal, even on an unrecognized image.
#[derive(Clone, Copy)]
enum PakRequest {
    Auto,
    /// Port 1 when the frontend supplies no usable option. The legacy
    /// card is implicit, so it cannot override a known risk to saves.
    LegacyMemory,
    Manual(PakChoice),
}

impl PakRequest {
    fn resolve(requests: [Self; PORTS], game: host::AutoPakGame) -> [PakChoice; PORTS] {
        let automatic = host::AutoPak::at_launch(game);
        std::array::from_fn(|port| match requests[port] {
            Self::Manual(choice) => choice,
            Self::LegacyMemory => PakChoice::Memory,
            Self::Auto => match automatic[port] {
                host::AutoPak::Empty => PakChoice::Empty,
                host::AutoPak::ControllerSave | host::AutoPak::PossibleSave => PakChoice::Memory,
                host::AutoPak::OptionalRumble => PakChoice::Rumble,
            },
        })
    }

    fn protects_card(self, digest: [u8; 32]) -> bool {
        match self {
            Self::Auto => true,
            Self::LegacyMemory => {
                host::AutoPak::for_cartridge(digest)[0] == host::AutoPak::ControllerSave
            }
            Self::Manual(_) => false,
        }
    }

    fn report(requests: [Self; PORTS], choices: [PakChoice; PORTS], auto_cards: [bool; PORTS]) {
        for (port, request) in requests.into_iter().enumerate() {
            if !matches!(request, Self::Auto) {
                continue;
            }
            let reason = match choices[port] {
                PakChoice::Rumble => "the game can use a Rumble Pak",
                PakChoice::Empty if auto_cards[port] => {
                    "unverified Controller Pak, leaving slot empty"
                }
                PakChoice::Empty => "no recommendation, leaving slot empty",
                // At load the frontend has not supplied the save file yet.
                PakChoice::Memory => "Controller Pak recommended for this game",
                PakChoice::EmptyTransfer => {
                    "the game can use a Transfer Pak, no Game Boy cartridge selected"
                }
                PakChoice::Transfer | PakChoice::Bio(_) => continue,
            };
            let message = std::ffi::CString::new(format!(
                "Pinch64: controller {} Pak auto, {reason}\n",
                port + 1
            ))
            .expect("static reason has no NUL");
            let log = callbacks().log;
            log_line(log, sys::retro_log_level::RETRO_LOG_INFO, &message);
        }
    }

    /// Option-aware frontends supply the advertised Auto default or a
    /// saved choice. Keep the historical layout on hosts that cannot
    /// supply a valid value, subject to the same save checks as Auto.
    fn current(port: usize) -> Self {
        Self::requested(port).unwrap_or(if port == 0 {
            Self::LegacyMemory
        } else {
            Self::Manual(PakChoice::Empty)
        })
    }

    // Missing or malformed replies cannot authorize live removal.
    fn requested(port: usize) -> Option<Self> {
        option(OPTIONS[port].0, |value| match value {
            b"auto" => Some(Self::Auto),
            b"memory" => Some(Self::Manual(PakChoice::Memory)),
            b"rumble" => Some(Self::Manual(PakChoice::Rumble)),
            b"none" => Some(Self::Manual(PakChoice::Empty)),
            b"transfer" => Some(Self::Manual(PakChoice::EmptyTransfer)),
            _ => None,
        })
        .flatten()
    }

    fn live_choices() -> [Option<PakChoice>; PORTS] {
        std::array::from_fn(|port| match Self::requested(port) {
            Some(Self::Manual(choice)) => Some(choice),
            Some(Self::Auto | Self::LegacyMemory) | None => None,
        })
    }
}

/// Last frontend motor state, independent of the guest's Rumble Pak.
#[derive(Clone, Copy)]
enum Motor {
    Off,
    // Queued or inside the start callback. Disconnect clears this marker.
    PendingStart,
    On,
    // Unsupported pads can refuse every start. Wait for the next rising edge.
    RefusedStart,
}

#[derive(Clone, Copy)]
enum MotorCommand {
    Start,
    Stop,
    // A frontend can report failure after actually starting its device.
    // Balance that attempt once, even on pads that reject every call.
    StopOnce,
}

impl Motor {
    fn request(&mut self, on: bool) -> Option<MotorCommand> {
        match (*self, on) {
            (Self::Off, true) => {
                *self = Self::PendingStart;
                Some(MotorCommand::Start)
            }
            (motor, false) => {
                *self = Self::Off;
                match motor {
                    Self::On => Some(MotorCommand::Stop),
                    Self::RefusedStart => Some(MotorCommand::StopOnce),
                    Self::Off | Self::PendingStart => None,
                }
            }
            _ => None,
        }
    }
}

static CALLBACKS: Mutex<Callbacks> = Mutex::new(NO_CALLBACKS);

/// Controller ports the core offers.
const PORTS: usize = 4;
// Each port's Controller Pak has a region in save memory.
const _: () = assert!(PORTS == save::PAKS);

/// Apply the requested vibration commands. Call the frontend
/// with no lock held.
fn set_rumbles(rumble: sys::retro_set_rumble_state_t, changes: [Option<MotorCommand>; PORTS]) {
    let Some(set) = rumble else { return };
    for (port, change) in changes.into_iter().enumerate() {
        let Some(command) = change else { continue };
        let send = |strength| {
            // SAFETY: the frontend supplied this interface for the loaded content.
            // Even retro_deinit delivers final stops before returning.
            unsafe {
                set(
                    port as c_uint,
                    sys::retro_rumble_effect::RETRO_RUMBLE_STRONG,
                    strength,
                )
            }
        };
        let retry_stop = match command {
            MotorCommand::Start => {
                // A callback for an earlier port can cancel a queued start.
                {
                    let state = frontend();
                    let Some(Content::Cartridge(cartridge)) = state.content.as_ref() else {
                        continue;
                    };
                    if !matches!(cartridge.motors[port], Motor::PendingStart) {
                        continue;
                    }
                }
                // Keep the marker until the callback returns. A disconnect
                // inside it must not send a stop ahead of the device start.
                let honored = send(u16::MAX);
                let mut state = frontend();
                let Some(Content::Cartridge(cartridge)) = state.content.as_mut() else {
                    continue;
                };
                let motor = &mut cartridge.motors[port];
                if matches!(motor, Motor::PendingStart) {
                    *motor = if honored {
                        Motor::On
                    } else {
                        Motor::RefusedStart
                    };
                    continue;
                }
                // Disconnected during dispatch. Stop now, even if reconnected.
                honored
            }
            MotorCommand::Stop => true,
            MotorCommand::StopOnce => false,
        };
        if !send(0)
            && retry_stop
            && let Some(Content::Cartridge(cartridge)) = frontend().content.as_mut()
        {
            cartridge.motors[port] = Motor::On;
        }
    }
}

/// Whether the frontend has a controller in each of ports 1–4. libretro
/// assumes a joypad in every port until `retro_set_controller_port_device`
/// says otherwise, and `retro_init` returns to that.
static CONNECTED: [AtomicBool; PORTS] = [const { AtomicBool::new(true) }; PORTS];

// A controller or None explicitly selected before loading content owns
// that port. The implicit libretro joypad default does not reserve it.
static ASSIGNED: [AtomicBool; PORTS] = [const { AtomicBool::new(false) }; PORTS];

/// libretro.h `RETRO_DEVICE_MASK`: a device id without its subclass.
const DEVICE_MASK: c_uint = (1 << 8) - 1;

/// `RETRO_ENVIRONMENT_SET_CONTROLLER_INFO` data, which the frontend may keep.
struct ControllerInfo([sys::retro_controller_info; PORTS + 1]);
// SAFETY: every pointer is to immutable static data.
unsafe impl Sync for ControllerInfo {}

struct ControllerTypes([sys::retro_controller_description; 2]);
// SAFETY: as above.
unsafe impl Sync for ControllerTypes {}

static CONTROLLER_TYPES: ControllerTypes = ControllerTypes([
    sys::retro_controller_description {
        desc: c"N64 Controller".as_ptr(),
        id: sys::RETRO_DEVICE_JOYPAD,
    },
    sys::retro_controller_description {
        desc: c"None".as_ptr(),
        id: sys::RETRO_DEVICE_NONE,
    },
]);

const STANDARD_PORT: sys::retro_controller_info = sys::retro_controller_info {
    types: CONTROLLER_TYPES.0.as_ptr(),
    num_types: CONTROLLER_TYPES.0.len() as c_uint,
};

static CONTROLLER_INFO: ControllerInfo = ControllerInfo([
    STANDARD_PORT,
    STANDARD_PORT,
    STANDARD_PORT,
    STANDARD_PORT,
    sys::retro_controller_info {
        types: core::ptr::null(),
        num_types: 0,
    },
]);

/// The loaded content: a direct-load diagnostic program or a cartridge image.
enum Content {
    // Both hold a whole machine; boxed so `Frontend` stays small.
    Program(Box<Session>),
    Cartridge(Box<Cartridge>),
}

/// Changing AV timing can restart frontend drivers. Wait for a complete
/// VI pattern at a stable rate and offer it only once, even on refusal.
#[derive(Default)]
struct Cadence {
    candidate: Option<f64>,
    fields: u8,
}

impl Cadence {
    fn observe(&mut self, rate: Option<(u32, u32)>) -> Option<f64> {
        let fps = rate
            .map(|(fields, clocks)| f64::from(fields) / f64::from(clocks))
            .filter(|fps| (45.0..=65.0).contains(fps));
        if self.candidate != fps {
            self.candidate = fps;
            self.fields = 0;
        }
        let fps = fps?;
        self.fields = self.fields.saturating_add(1);
        // The common progressive NTSC mode differs from the initial M1
        // estimate by one clock per field. Avoid restarting the drivers for
        // less than one field of drift in 1,000 seconds.
        (self.fields == 10 && (fps - announced_fps()).abs() >= 0.001).then_some(fps)
    }
}

type Card = Box<[u8; pinch64_core::CONTROLLER_PAK_BYTES]>;

fn auto_card_warning(
    digest: [u8; 32],
    card: &[u8; pinch64_core::CONTROLLER_PAK_BYTES],
) -> Option<&'static CStr> {
    // Plain RetroArch messages can clip below line one. At 320x240 the
    // two spaces keep the next sentence off the right edge on Windows.
    if !host::AutoPak::can_mount_card(digest, card) {
        Some(c"Pak slot empty.  Back up your save.\nAuto skipped an unverified Controller Pak. The game may erase saves or format the card.")
    } else if host::AutoPak::has_save_note_collision(digest, card) {
        Some(c"Pak slot empty.  Back up your save.\nAuto skipped controller 1's card. Saving with memory selected could replace another FREEDOOM note.")
    } else {
        None
    }
}

// A cartridge snapshot alone predates frontend audio continuation.
// Keep the optional prefix outside the guest and the Auto Pak marker.
const AUDIO_STATE: &[u8] = b"pinch64/libretro/audio/v1\0";

// With an unfinished note, the same card bytes can occur at cold startup
// and in the middle of a save. Only a checked mount can rule out startup
// with an already damaged card. Keep this distinction local to libretro.
// As with the enclosing state, trust captures from Pinch64's encoders. Other
// builds read and write this marker, so change its version with its meaning.
const AUTO_WRITE: &[u8] = b"pinch64/libretro/auto-pak-write/v1\0";

fn auto_write_prefix(
    checked_mount: bool,
    digest: [u8; 32],
    card: Option<&[u8; pinch64_core::CONTROLLER_PAK_BYTES]>,
) -> &'static [u8] {
    if checked_mount
        && let Some(card) = card
        && host::AutoPak::check_state_card(digest, card) == host::PakStateCheck::RequireCheckedMount
    {
        AUTO_WRITE
    } else {
        &[]
    }
}

fn check_auto_state_card(
    digest: [u8; 32],
    card: &[u8; pinch64_core::CONTROLLER_PAK_BYTES],
    checked_mount: bool,
) -> Result<(), StateRefusal> {
    let usable = match host::AutoPak::check_state_card(digest, card) {
        host::PakStateCheck::Allow => true,
        host::PakStateCheck::RequireCheckedMount => checked_mount,
        host::PakStateCheck::Refuse => false,
    };
    if !usable {
        return Err(StateRefusal {
            detail: "Auto blocked a state with an unverified Controller Pak ID, allocation or game note".into(),
            notice: c"No load (Pak)\nThe game could erase saves or format this Controller Pak. Back up your save before choosing memory and resetting.",
        });
    }
    if host::AutoPak::has_save_note_collision(digest, card) {
        return Err(StateRefusal {
            detail: "Auto blocked a state whose Controller Pak contains a conflicting FREEDOOM note".into(),
            notice: c"No load (Pak)\nSaving could replace another FREEDOOM note. Back up your save before choosing memory and resetting.",
        });
    }
    Ok(())
}

/// A booted cartridge and the save memory the frontend persists.
pub(crate) struct Cartridge {
    cadence: Cadence,
    restore_log: RestoreLog,
    session: CartridgeSession,
    /// Host counters survive state restore. Ignore activity from the
    /// previous timeline, including any hidden fields the frontend undid.
    busy_at_restore: (u64, u64),
    /// Created at load, or at the frontend's context reset. No machine has
    /// submitted work to this device yet.
    #[cfg(feature = "rdp")]
    initial_renderer: Option<host::Renderer>,
    /// The frontend accepted its Vulkan context for this content (#33).
    #[cfg(feature = "rdp")]
    hardware_context: bool,
    /// While the renderer runs on the frontend's Vulkan device: how images
    /// reach the frontend.
    #[cfg(feature = "rdp")]
    presentation: Option<crate::vulkan::Presentation>,
    /// `RETRO_MEMORY_SAVE_RAM` (see [`save`]): the frontend writes the save
    /// file it loaded into it after `retro_load_game`, and it holds the
    /// committed save after every run.
    save_memory: SaveMemory,
    /// Between restore and the next run, keep any cards removed by reset
    /// here. Mounted cards stay authoritative in the machine.
    removed_after_restore: Option<[Option<Card>; PORTS]>,
    protect_saves: bool,
    /// The first executing run or successful restore has settled the initial media.
    started: bool,
    // Keep the boot recommendation separate from effective slots. The
    // frontend can finish loading SRAM after a pre-run reset or snapshot.
    auto_cards: [bool; PORTS],
    /// What Auto chooses from, at load and at every reset.
    auto_pak_game: host::AutoPakGame,
    card_warning: Option<(usize, &'static CStr)>,
    /// Effective slots, independent of requested options during a swap.
    pak: [PakChoice; PORTS],
    pending_paks: [Option<PakChoice>; PORTS],
    /// The next run logs the effective Paks. Load, reset and restore set it,
    /// because they choose slots without the log line that a change emits.
    report_paks: bool,
    stick_deadzone: StickDeadZone,
    motors: [Motor; PORTS],
    /// Converts guest PCM to [`CARTRIDGE_SAMPLE_RATE`] (see [`Self::audio`]).
    resampler: host::Resampler,
    /// Under a Transfer Pak subsystem, each controller's Game Boy cartridge.
    game_boy: [Option<GameBoyMemory>; PORTS],
    /// For a cartridge with a Joybus clock, its file.
    clock: Option<ClockMemory>,
    /// `retro_serialize_size`, fixed from load to unload (see [`STATE_MARGIN`]).
    state_size: usize,
    /// A Voice Recognition Unit plugged in at load, and its word picker.
    voice: Option<voice::VoicePicker>,
    /// The port of an N64 Mouse plugged in at load.
    mouse: Option<usize>,
    /// Whether controller 1's [`retro::GAMESHARK`] button is the GameShark
    /// button, set at load.
    gameshark: bool,
    /// The rate of the Bio Sensor the option put in controller 1 at load.
    bio_sensor: Option<u16>,
    /// With a 64DD attached, the frontend's disk list and the tray.
    disks: Option<disk::Disks>,
    /// Created when the frontend first asks for it.
    system_memory: Option<SystemMemory>,
    /// With the debug boards attached at load, their text in progress.
    debug_log: Option<debug_log::DebugLog>,
    /// Under the SummerCart64 subsystem, its SD card and save file.
    sd_card: Option<sd_card::SdCard>,
}

/// Room above the state measured at load for what can grow later in the
/// same session: Controller Paks chosen at run time (32 KiB each), an attached
/// renderer's continuation, captured RDP commands and growing counters. It is
/// a best effort, not a proven bound: a state that outgrows it is refused.
const STATE_MARGIN: usize = 1 << 20;

/// More room with a 64DD, whose written blocks are guest state: about 400
/// blocks of the largest zone. Also a best effort.
const DISK_STATE_MARGIN: usize = 8 << 20;

// SAFETY: with `rdp`, the paraLLEl-RDP renderer is held first by Cartridge
// and then by its session. Its Vulkan state is not Send.
// Vulkan objects need only external synchronization, which
// the frontend lock provides: the renderer is reached only through
// `FRONTEND`, never concurrently. paraLLEl's only per-thread state in use
// here is its thread index (its logging and trace thread-locals are never
// set): the device uses one index, every thread that registers takes
// index 0, and an unregistered thread falls back to 0 with a log line, so use
// from another thread stays memory-safe. Libretro calls entry points from one
// thread (module contract), so no such log is expected.
// Dropping the renderer idles and joins its
// own threads from any thread. On the frontend's device, the renderer, the
// session and `vulkan.rs`'s negotiated context share an `Rc<FrontendContext>`
// whose count is changed only on the libretro thread (the module contract),
// and the queue lock's handle is the frontend's, valid on any thread.
// The rest of a `Cartridge` is `Send` (`FrontendMemory` states why).
unsafe impl Send for Cartridge {}

// Each player gets a distinct serial. Fixed defaults keep fresh boots
// reproducible across peers. The frontend can replace every byte at load.
fn fresh_card(port: usize) -> host::ControllerPak {
    host::new_controller_pak((port + 1) as u64)
}

/// Keep detailed diagnostics in the log. Only fixed player-facing text
/// crosses the frontend message interface.
struct StateRefusal {
    detail: String,
    notice: &'static CStr,
}

impl StateRefusal {
    fn other(detail: impl ToString) -> Self {
        Self {
            detail: detail.to_string(),
            notice: c"No load (state)\nCheck the log for the reason.",
        }
    }
}

impl Cartridge {
    /// A booted session with controller 1's accessory for `pak[0]`; the other
    /// controllers' accessories are inserted here, before anything runs.
    fn new(
        session: CartridgeSession,
        pak: [PakChoice; PORTS],
        game_boy: [Option<GameBoyMemory>; PORTS],
        protect_saves: bool,
    ) -> Self {
        let mut save_memory = SaveMemory::new(save::layout_of(session.machine()));
        let clock = session.cartridge_clock().map(|_| ClockMemory::new());
        // Erased boards read all ones, as `SaveMemory::new` starts; publishing
        // keeps save memory equal to the core's blank board whatever it holds.
        if let Some(blank) = session.save() {
            save_memory.publish(blank);
        }
        // Every Pak region holds a new Pak whatever the slot holds now, so a
        // later choice of a Controller Pak starts from one.
        for port in 0..PORTS {
            save_memory.publish_pak(port, &fresh_card(port));
        }
        let mut cartridge = Self {
            cadence: Cadence::default(),
            restore_log: RestoreLog::default(),
            session,
            #[cfg(feature = "rdp")]
            initial_renderer: None,
            #[cfg(feature = "rdp")]
            hardware_context: false,
            #[cfg(feature = "rdp")]
            presentation: None,
            save_memory,
            protect_saves,
            started: false,
            auto_cards: [false; PORTS],
            auto_pak_game: Default::default(),
            card_warning: None,
            busy_at_restore: (0, 0),
            pak,
            pending_paks: [None; PORTS],
            report_paks: true,
            stick_deadzone: StickDeadZone::Standard,
            removed_after_restore: None,
            motors: [Motor::Off; PORTS],
            resampler: host::Resampler::new(CARTRIDGE_SAMPLE_RATE.0),
            clock,
            game_boy,
            state_size: 0,
            voice: None,
            mouse: None,
            gameshark: false,
            bio_sensor: None,
            disks: None,
            system_memory: None,
            debug_log: None,
            sd_card: None,
        };
        // Applies to each renderer this session gets. On an Adreno 640, closing
        // would wait for the prepared rasterizer, so Android builds go without.
        #[cfg(all(feature = "rdp", not(target_os = "android")))]
        cartridge.session.prepare_pipelines();
        for (port, choice) in pak.into_iter().enumerate().skip(1) {
            cartridge.insert_extra(port, choice);
        }
        cartridge.measure_state();
        cartridge
    }

    /// Fix `retro_serialize_size` from the machine as it is now, before
    /// anything runs. A booted machine that has not run offers a state;
    /// without one the content offers none.
    fn measure_state(&mut self) {
        self.state_size = self
            .session
            .encoded_snapshot_parts()
            .map_or(0, |(header, machine)| {
                // Another listed disk can bring its earlier writes.
                let disk = self
                    .disks
                    .as_ref()
                    .map_or(0, |disks| DISK_STATE_MARGIN + disks.largest_writes());
                header.len() + machine.len() + STATE_MARGIN + disk
            });
    }

    /// Plug a Voice Recognition Unit into controller `port + 1` (2–4) before
    /// anything runs. The load left that port's Pak slot empty.
    fn attach_voice(&mut self, port: usize) -> bool {
        let attached = self.session.attach_voice_unit(port);
        if attached {
            self.voice = Some(voice::VoicePicker::new(port));
            self.measure_state();
        }
        attached
    }

    /// Plug an N64 Mouse into controller `port + 1` before anything runs.
    /// The load left that port's Pak slot empty.
    fn attach_mouse(&mut self, port: usize) -> bool {
        let attached = self.session.attach_mouse(port);
        if attached {
            self.mouse = Some(port);
            self.measure_state();
        }
        attached
    }

    /// For a port that holds an accessory without a Pak slot, the notice a
    /// Pak change there gets.
    fn slotless(&self, port: usize) -> Option<&'static CStr> {
        if self.voice.as_ref().is_some_and(|voice| voice.port == port) {
            Some(c"That controller holds the Voice Recognition Unit, which has no Pak slot.")
        } else if self.mouse == Some(port) {
            Some(c"That port holds the N64 Mouse, which has no Pak slot.")
        } else {
            None
        }
    }

    fn update_stick_deadzone(&mut self, choice: StickDeadZone) -> Option<StickDeadZone> {
        (std::mem::replace(&mut self.stick_deadzone, choice) != choice).then_some(choice)
    }

    /// Write the session's state, zero-padded, into a buffer of at least
    /// [`Self::state_size`] bytes, or say why not.
    fn save_state(&mut self, out: &mut [MaybeUninit<u8>]) -> Result<(), &'static str> {
        if out.len() < self.state_size {
            return Err("the state buffer is smaller than the reported size");
        }
        // A frontend may serialize before it finishes loading SRAM. Capture
        // the current bytes, but let the first run adopt them again.
        if !self.started {
            self.adopt_memory(None);
        }
        #[cfg(feature = "rdp")]
        if !self.attach_initial_renderer()
            || (self.hardware_context && !self.session.renderer_attached())
        {
            return Err("the renderer is not ready");
        }
        let (header, machine) = self
            .session
            .encoded_snapshot_parts()
            .ok_or("the renderer stopped or still has unfinished work")?;
        let marker = auto_write_prefix(
            self.auto_cards[0],
            self.session.cartridge_sha256(),
            self.session.controller_pak(),
        );
        // The reported size stays binding even if the frontend supplies more.
        let audio = self.resampler.checkpoint();
        let silent = host::Resampler::new(CARTRIDGE_SAMPLE_RATE.0).checkpoint();
        let (tag, data): (&[u8], &[u8]) = if audio == silent {
            (&[], &[])
        } else {
            (AUDIO_STATE, &audio)
        };
        if tag.len() + data.len() + marker.len() + header.len() + machine.len() > self.state_size {
            return Err("the state outgrew the size reported at load");
        }
        let (prefix, out) = out.split_at_mut(tag.len());
        prefix.write_copy_of_slice(tag);
        let (payload, out) = out.split_at_mut(data.len());
        payload.write_copy_of_slice(data);
        let (tag, out) = out.split_at_mut(marker.len());
        tag.write_copy_of_slice(marker);
        let (prefix, rest) = out.split_at_mut(header.len());
        prefix.write_copy_of_slice(&header);
        write_and_pad(rest, &machine);
        Ok(())
    }

    /// Prepare the current media and renderer for a pre-run restore.
    /// On refusal the frontend may still finish loading its save files.
    /// A state from another build with the same layout needs `any_build`.
    fn load_state(&mut self, input: &[u8], any_build: bool) -> Result<SnapshotBuild, StateRefusal> {
        if !self.started {
            self.adopt_memory(None);
        }
        #[cfg(feature = "rdp")]
        if !self.attach_initial_renderer() {
            return Err(StateRefusal::other("the renderer is not ready"));
        }
        let (resampler, input) = if let Some(rest) = input.strip_prefix(AUDIO_STATE) {
            let (audio, input) = rest
                .split_first_chunk()
                .ok_or_else(|| StateRefusal::other("truncated audio checkpoint"))?;
            let resampler = host::Resampler::from_checkpoint(CARTRIDGE_SAMPLE_RATE.0, audio)
                .ok_or_else(|| StateRefusal::other("invalid audio checkpoint"))?;
            (resampler, input)
        } else {
            (host::Resampler::new(CARTRIDGE_SAMPLE_RATE.0), input)
        };
        let marked = input.strip_prefix(AUTO_WRITE);
        let input = marked.unwrap_or(input);
        let (mut state, build) = if any_build {
            host::CartridgeSnapshot::from_any_build(input, &self.session)
        } else {
            host::CartridgeSnapshot::from_bytes(input, &self.session)
                .map(|state| (state, SnapshotBuild::This))
        }
        .map_err(StateRefusal::other)?;
        // A state binds the cheats it was saved with, so a rewind cannot
        // cross a change of cheats either.
        if let Err(refusal) = state.check_cheats(&self.session) {
            return Err(StateRefusal {
                detail: refusal.to_string(),
                notice: c"No load (cheats)\nApply the state's cheats.",
            });
        }
        if self.protect_saves {
            // The frontend may copy its SRAM backup back immediately after
            // unserialize. We publish at retro_run, so refuse conflicts here.
            // A plain RetroArch overlay may show only the first line.
            // Include both the refusal and the affected save there.
            if !state.matches_save(&self.session) {
                return Err(StateRefusal {
                    detail: "save protection blocked a change to cartridge progress".into(),
                    notice: c"No load (save)\nProgress protected.",
                });
            }
            if !state.matches_controller_paks(&self.session) {
                return Err(StateRefusal {
                    detail: "save protection blocked a change to Controller Pak progress".into(),
                    notice: c"No load (Pak)\nProgress protected.",
                });
            }
            if !state.matches_transfer_pak_saves(&self.session) {
                return Err(StateRefusal {
                    detail: "save protection blocked a change to Game Boy progress".into(),
                    notice: c"No load (GB save)\nProgress protected.",
                });
            }
            if !state.matches_cartridge_clock(&self.session) {
                return Err(StateRefusal {
                    detail: "save protection blocked a change to the cartridge clock".into(),
                    notice: c"No load (clock)\nProgress protected.",
                });
            }
            if !state.matches_disk_writes(&self.session) {
                return Err(StateRefusal {
                    detail: "save protection blocked a change to 64DD disk progress".into(),
                    notice: c"No load (disk)\nProgress protected.",
                });
            }
            if !state.matches_sd_card_writes(&self.session) {
                return Err(StateRefusal {
                    detail: "save protection blocked a change to SD card progress".into(),
                    notice: c"No load (SD card)\nProgress protected.",
                });
            }
        }
        // A state from an explicit Memory session can carry a different
        // card even when the accessory type and the game match.
        if self.auto_cards[0]
            && let Some(card) = state.controller_pak()
        {
            check_auto_state_card(self.session.cartridge_sha256(), card, marked.is_some())?;
        }
        // A Rumble Pak in ports 2–4 doesn't tie a player's state to them.
        // Run-ahead and netplay go on with the same machine.
        if any_build {
            state.match_rumble_paks(&self.session);
        }
        self.session
            .restore_owned(state)
            .map_err(StateRefusal::other)?;
        self.busy_at_restore = self.busy_accesses();
        // Only a completed restore supersedes later pre-run memory writes.
        self.started = true;
        self.pending_paks = [None; PORTS];
        self.report_paks = true;
        self.cadence = Cadence::default();
        self.resampler = resampler;
        // The restore rebuilt an attached renderer and its images.
        #[cfg(feature = "rdp")]
        if let Some(presentation) = self.presentation.as_mut() {
            presentation.invalidate();
        }
        // Save memory keeps the old save until the next run publishes the
        // restored one: frontends read it between runs (module contract).
        // A later restore with empty slots leaves removed cards alone.
        self.removed_after_restore.get_or_insert_default();
        self.refresh_system_memory();
        Ok(build)
    }

    /// The field's guest PCM at the fixed [`CARTRIDGE_SAMPLE_RATE`]. Games
    /// change the AI rate at run time; announcing each new rate with
    /// `SET_SYSTEM_AV_INFO` makes frontends such as RetroArch reinitialise
    /// their audio (and restart recordings). The ratio stays 1: the frontend
    /// owns rate control and buffering.
    /// A field in which the guest changed its rate yields one batch per
    /// rate; they are resampled in order into one continuous stream. A field
    /// without guest PCM resets the resampler, so the input it still holds
    /// from before a guest gap is not played after it. It delivers silence
    /// of a field's length, because frontends pace runs by their audio.
    fn audio(&mut self) -> AudioBatch {
        let batches = self.session.take_audio();
        let mut samples = Vec::new();
        if batches.is_empty() {
            self.resampler.reset();
            let field = f64::from(CARTRIDGE_SAMPLE_RATE.0)
                / f64::from(CARTRIDGE_SAMPLE_RATE.1)
                / announced_fps();
            samples.resize(field.round() as usize, [0; 2]);
        }
        for batch in &batches {
            self.resampler.process(batch, 1.0, &mut samples);
        }
        let (clock_hz, clocks_per_sample) = CARTRIDGE_SAMPLE_RATE;
        AudioBatch {
            clock_hz,
            clocks_per_sample,
            samples,
            incomplete: batches.iter().any(|batch| batch.incomplete),
        }
    }

    /// The accessory for `choice` in controller `port + 1`; a Controller Pak
    /// reinserted before publication takes its restored bytes back.
    fn accessory(&mut self, port: usize, choice: PakChoice) -> Option<Accessory> {
        match choice {
            PakChoice::Memory => Some(Accessory::ControllerPak(
                self.removed_after_restore
                    .as_mut()
                    .and_then(|removed| removed[port].take())
                    .unwrap_or_else(|| self.save_memory.pak(port)),
            )),
            PakChoice::Rumble => Some(Accessory::RumblePak),
            PakChoice::Empty => None,
            PakChoice::Transfer => self.game_boy[port]
                .as_ref()
                .map(|game_boy| Accessory::TransferPak(Some(game_boy.mount()))),
            PakChoice::EmptyTransfer => Some(Accessory::TransferPak(None)),
            PakChoice::Bio(beats_per_minute) => Some(Accessory::BioSensor { beats_per_minute }),
        }
    }

    /// Put `choice` in the Pak slot of controller `port + 1` (2–4). Only
    /// before anything runs or right after a cold boot: a halted session can
    /// stop inside an unfinished tick, where the host refuses the change.
    fn insert_extra(&mut self, port: usize, choice: PakChoice) {
        let accessory = self.accessory(port, choice);
        assert!(
            self.session.set_extra_accessory(port, accessory),
            "a booted machine that has not run is at a finished tick"
        );
        self.pak[port] = choice;
    }

    fn busy_accesses(&self) -> (u64, u64) {
        self.session
            .machine()
            .eeprom_activity()
            .map_or((0, 0), |counts| (counts.writes_busy, counts.reads_busy))
    }

    fn select_auto_cards(&mut self, requests: [PakRequest; PORTS], choices: [PakChoice; PORTS]) {
        self.auto_cards = std::array::from_fn(|port| {
            self.game_boy[port].is_none()
                && !(port == 0 && self.bio_sensor.is_some())
                && self.slotless(port).is_none()
                && choices[port] == PakChoice::Memory
                && requests[port].protects_card(self.session.cartridge_sha256())
        });
    }

    // Both games can change a damaged card before the first player input.
    // Free64Doom can also replace another note during Save Game.
    // Validate the bytes that would actually be mounted, never just the
    // fresh placeholders published at retro_load_game.
    fn validate_auto_cards(&mut self, choices: &mut [PakChoice; PORTS]) {
        self.card_warning = None;
        for (port, choice) in choices.iter_mut().enumerate() {
            if !self.auto_cards[port] {
                continue;
            }
            let mounted = if !self.started {
                None
            } else if port == 0 {
                self.session.controller_pak()
            } else {
                self.session.extra_controller_pak(port)
            };
            let restored = self
                .removed_after_restore
                .as_ref()
                .and_then(|cards| cards[port].as_deref());
            let loaded;
            let bytes = match mounted.or(restored) {
                Some(bytes) => bytes,
                None => {
                    loaded = self.save_memory.pak(port);
                    loaded.as_ref()
                }
            };
            *choice =
                if let Some(reason) = auto_card_warning(self.session.cartridge_sha256(), bytes) {
                    self.card_warning = Some((port, reason));
                    PakChoice::Empty
                } else {
                    PakChoice::Memory
                };
        }
        // The Voice Recognition Unit's and the mouse's ports have no Pak slot.
        for (port, choice) in choices.iter_mut().enumerate() {
            if self.slotless(port).is_some() {
                *choice = PakChoice::Empty;
            }
        }
    }

    /// Cold-boot again with the committed save, as `retro_reset` does, with
    /// `choices` in the controllers' Pak slots. A slot whose choice is
    /// unchanged keeps its accessory and contents.
    fn reset(&mut self, mut choices: [PakChoice; PORTS]) {
        self.restore_log = RestoreLog::default();
        // Text from before the reset does not join text after it.
        if let Some(log) = self.debug_log.as_mut() {
            log.end_lines();
        }
        // The subsystem's Transfer Paks stay in their controllers.
        for (choice, game_boy) in choices.iter_mut().zip(&self.game_boy) {
            if game_boy.is_some() {
                *choice = PakChoice::Transfer;
            }
        }
        // So does the option's Bio Sensor.
        if let Some(rate) = self.bio_sensor {
            choices[0] = PakChoice::Bio(rate);
        }
        self.pending_paks = [None; PORTS];
        self.report_paks = true;
        self.cadence = Cadence::default();
        // The new boot's audio starts from silence, not the old timeline's tail.
        self.resampler.reset();
        // A reset replaces an attached renderer and its images.
        #[cfg(feature = "rdp")]
        if let Some(presentation) = self.presentation.as_mut() {
            presentation.invalidate();
        }
        if !self.started {
            // Reset selects accessories now, but the frontend may still
            // finish loading its files before the first executing run.
            self.adopt_memory(Some(choices));
            return;
        }
        self.validate_auto_cards(&mut choices);
        if let Some(removed) = &mut self.removed_after_restore {
            for (port, choice) in choices.iter().enumerate() {
                if self.pak[port] == PakChoice::Memory && *choice != PakChoice::Memory {
                    let card = if port == 0 {
                        self.session.controller_pak()
                    } else {
                        self.session.extra_controller_pak(port)
                    };
                    removed[port] = card.map(|bytes| Box::new(*bytes));
                }
            }
        }
        self.busy_at_restore = (0, 0);
        // Cold-boot first: a halted session may have stopped inside an
        // unfinished tick, and the new machine has not run. The boot keeps
        // the old extras; a changed choice then replaces them before anything
        // runs, as at power-on.
        if choices[0] == self.pak[0] {
            self.session.reset();
        } else {
            let accessory = self.accessory(0, choices[0]);
            self.session.reset_with_accessory(accessory);
            self.pak[0] = choices[0];
        }
        for port in 1..PORTS {
            if choices[port] != self.pak[port] {
                self.insert_extra(port, choices[port]);
            }
        }
    }

    #[cfg(feature = "rdp")]
    fn attach_initial_renderer(&mut self) -> bool {
        self.initial_renderer
            .take()
            .is_none_or(|renderer| self.session.attach_renderer(renderer))
    }

    /// Adopt frontend memory before the first field. A reset before that
    /// field also selects the final accessories. An early snapshot can
    /// already have attached the renderer when the frontend finishes loading.
    fn adopt_memory(&mut self, reset: Option<[PakChoice; PORTS]>) {
        let mut choices = reset.unwrap_or(self.pak);
        self.validate_auto_cards(&mut choices);
        let board = self.save_memory.board();
        let first = self.accessory(0, choices[0]);
        // Compare mounted media, excluding file-only metadata such as the
        // Game Boy clock footer's write time. No guest clock has run yet.
        let changed_pak = match &first {
            Some(Accessory::ControllerPak(bytes)) => {
                self.session.controller_pak() != Some(bytes.as_ref())
            }
            Some(Accessory::TransferPak(game)) => {
                self.session.transfer_pak() != Some(game.as_ref())
            }
            _ => false,
        };
        if reset.is_some()
            || self.pak[0] != choices[0]
            || self.session.save() != board.as_deref()
            || changed_pak
        {
            self.session
                .reset_with_media(board.map(Vec::into_boxed_slice), first)
                .expect("save memory holds the declared board's size");
            self.pak[0] = choices[0];
        }
        // A booted machine that has not run takes any clock.
        if let Some(clock) = &self.clock {
            assert!(
                self.session.set_cartridge_clock(clock.mount()),
                "a booted machine that has not run accepts its cartridge clock"
            );
        }
        // The fresh machine is at a finished tick, even on a reset before
        // the first run. No later boot needs to copy these Paks again.
        for port in 1..PORTS {
            // Cards and Game Boy saves come from the frontend's memory,
            // which it may have written since the last boot.
            if choices[port] != self.pak[port]
                || matches!(choices[port], PakChoice::Memory | PakChoice::Transfer)
            {
                self.insert_extra(port, choices[port]);
            }
        }
    }

    /// A new frontend update supersedes any choice waiting for SI. Each
    /// occupied slot must be explicitly emptied before a live insertion.
    fn change_paks(&mut self, update: Option<[Option<PakChoice>; PORTS]>) -> Option<&'static CStr> {
        // Only retro_run may write loaded save memory. Publish before
        // a live insertion can read an outdated card from it.
        if let Some(removed) = self.removed_after_restore.take() {
            for (port, card) in removed.iter().enumerate() {
                if let Some(bytes) = card {
                    self.save_memory.publish_pak(port, bytes);
                }
            }
        }
        if let Some(requested) = update {
            self.pending_paks = requested;
        }
        let mut notice = None;
        for port in 0..PORTS {
            let Some(next) = self.pending_paks[port].take() else {
                continue;
            };
            let current = self.pak[port];
            // Transfer Paks and the Bio Sensor stay until the game is
            // loaded again or reset, so the Pak option is ignored while
            // they are in.
            if current == next || matches!(current, PakChoice::Transfer | PakChoice::Bio(_)) {
                continue;
            }
            // The Pak option put this one in, so say how to take it out.
            if current == PakChoice::EmptyTransfer {
                notice = Some(c"Reset to remove the Transfer Pak.");
                continue;
            }
            if let Some(slotless) = self.slotless(port) {
                notice = Some(slotless);
                continue;
            }
            if current != PakChoice::Empty && next != PakChoice::Empty {
                notice = Some(c"Pak still inserted. Select none and resume the game before inserting another Pak, or reset.");
                continue;
            }
            let card;
            let change = match next {
                PakChoice::Empty => host::PakChange::Remove,
                PakChoice::Memory => {
                    card = self.save_memory.pak(port);
                    host::PakChange::InsertController(&card)
                }
                PakChoice::Rumble => host::PakChange::InsertRumble,
                // A Transfer Pak goes in only at load or reset.
                PakChoice::EmptyTransfer => {
                    notice = Some(c"Reset to insert the Transfer Pak.");
                    continue;
                }
                PakChoice::Transfer | PakChoice::Bio(_) => continue,
            };
            match self.session.change_pak(port, change) {
                Ok(removed) => {
                    if let Some(bytes) = removed {
                        self.save_memory.publish_pak(port, &bytes);
                    }
                    // A successful live swap is always manual. Reset
                    // resolves the frontend options again.
                    self.auto_cards[port] = false;
                    self.pak[port] = next;
                }
                Err(host::PakChangeError::Busy) => self.pending_paks[port] = Some(next),
                Err(_) => notice = Some(c"Pak unchanged. Reset to apply the selected Pak."),
            }
        }
        // A frontend may override Auto between boot/reset and this run.
        // Report the slot after applying its updates, including any queued
        // insertion that can still take effect on a later SI boundary.
        if let Some((port, warning)) = self.card_warning.take() {
            match (self.pak[port], self.pending_paks[port]) {
                (PakChoice::Empty, None) => return Some(warning),
                (PakChoice::Memory, _) => {
                    return Some(
                        c"Saves at risk\nController Pak inserted manually. The game may erase saves on this card.",
                    );
                }
                _ => {}
            }
        }
        notice
    }

    /// Bring `RETRO_MEMORY_SYSTEM_RAM` up to date, if the frontend uses it.
    fn refresh_system_memory(&mut self) {
        if let Some(memory) = self.system_memory.as_mut() {
            #[cfg(feature = "rdp")]
            self.session.finish_drawing();
            memory.refresh(self.session.machine());
        }
    }

    /// Store the committed save and Controller Paks in save memory, for the
    /// frontend to persist.
    fn publish_save(&mut self) {
        if let Some(save) = self.session.save() {
            self.save_memory.publish(save);
        }
        // Leave unmounted cards as last loaded or published at removal.
        if let Some(pak) = self.session.controller_pak() {
            self.save_memory.publish_pak(0, pak);
        }
        for port in 1..PORTS {
            if let Some(pak) = self.session.extra_controller_pak(port) {
                self.save_memory.publish_pak(port, pak);
            }
        }
        let now = unix_now();
        for (port, game_boy) in self.game_boy.iter_mut().enumerate() {
            if let Some(game_boy) = game_boy
                && let Some(file) = self.session.game_boy_save_file(port, now)
            {
                // The same ROM's save file always has the same length.
                debug_assert_eq!(file.len(), game_boy.memory.len());
                game_boy.memory.write(0, &file);
            }
        }
        if let Some(clock) = &mut self.clock
            && let Some(file) = self.session.cartridge_clock_file(unix_now())
        {
            clock.0.write(0, &file);
        }
    }

    /// Request each motor transition and retry any outstanding stops.
    /// A halted guest asks every motor to stop.
    fn rumble_change(&mut self, halted: bool) -> [Option<MotorCommand>; PORTS] {
        std::array::from_fn(|port| {
            let motor = if port == 0 {
                self.session.rumble()
            } else {
                self.session.extra_rumble(port)
            };
            // A restored guest can still have a motor running on a port
            // the frontend has since disconnected, even before retro_run.
            let motor =
                !halted && motor.unwrap_or(false) && CONNECTED[port].load(Ordering::Relaxed);
            self.motors[port].request(motor)
        })
    }
}

/// Whether content is a cartridge image: its path names a dump (.z64, .v64,
/// .n64), or its first word is the cartridge header's PI timing word
/// `0x80371240` in one of those three byte orders, which `pinch64-core`
/// accepts. Other content is a direct-load diagnostic program.
fn is_cartridge(path: Option<&CStr>, bytes: &[u8]) -> bool {
    let dump_extension = path
        .and_then(|path| path.to_bytes().rsplit(|&byte| byte == b'.').next())
        .is_some_and(|extension| {
            [b"z64".as_slice(), b"v64", b"n64"]
                .iter()
                .any(|dump| extension.eq_ignore_ascii_case(dump))
        });
    dump_extension
        || matches!(
            bytes.get(..4),
            Some([0x80, 0x37, 0x12, 0x40] | [0x37, 0x80, 0x40, 0x12] | [0x40, 0x12, 0x37, 0x80])
        )
}

struct Frontend {
    content: Option<Content>,
    /// The latest scanout, converted; it becomes `shown` once presented.
    pending: Vec<u32>,
    /// Keep accepted but declined pixels separate from both the last delivered
    /// frame (which the frontend may redraw) and a possibly refused next one.
    deferred: Vec<u32>,
    deferred_size: Option<(u16, u16)>,
    /// The frame passed to the frontend on enabled runs, replaced only when a new
    /// frame is presented. `retro_run` moves it out (not its heap buffer)
    /// while the frontend reads it.
    shown: Vec<u32>,
    /// Size of `shown` when it can be replayed on this timeline.
    presented: Option<(u16, u16)>,
    /// Allocations a later scanout outgrew, kept until load, unload or deinit.
    ///
    /// Frontends may keep a frame pointer after the call: RetroArch redraws
    /// the frame of its last call made with video active
    /// (`video_driver_cached_frame`), with that call's geometry. Run-ahead and
    /// preemptive frames run the core with video suspended, so the core cannot
    /// tell which frame the frontend kept; `pending` may be it. An allocation
    /// that was passed is therefore never freed before the frontend drops its
    /// cache (RetroArch clears it on load, unload and reset), and every call
    /// passes a frame with its own geometry, never a dupe whose geometry could
    /// belong to a frame the frontend did not keep.
    ///
    /// A kept frame that is `pending` can still be converted into again in
    /// place, when the next scanout fits its allocation. A redraw then shows
    /// newer pixels with the kept geometry, which reads only within the
    /// allocation. RetroArch 1.18 does not redraw it then: each run-ahead or
    /// preemptive-frames iteration that runs the core more than once ends with
    /// a call made with video active. (Its error paths return without one
    /// when a state cannot be saved, which this core's fixed-size state does
    /// not cause, or when run-ahead's second instance cannot be loaded; a
    /// redraw then still reads only within the allocation.)
    retired: Vec<Vec<u32>>,
    /// An incomplete guest audio capture was already reported for this content.
    reported_audio_gap: bool,
    /// One advisory per loaded game, including resets and state loads.
    reported_eeprom_busy: bool,
    /// A guest halt was reported; cleared when reset or a state load resumes.
    reported_halt: bool,
    /// Show the last ordinary refusal on the next video-enabled run
    /// unless an ordinary load succeeds first.
    state_notice: Option<&'static CStr>,
    /// The ordinary refusal last reported while a load has been refused
    /// before every run since, as while a frontend's rewind is held against
    /// protected progress. The same refusal again is not reported.
    refusal_streak: Option<&'static CStr>,
    /// A state load was refused since the last run.
    refused_since_run: bool,
    /// The frontend's cheat entries by index, applied in index order.
    cheats: std::collections::BTreeMap<c_uint, CheatEntry>,
    /// Whether `cheats` was checked against the loaded cartridge's RDRAM
    /// and installed in its session since the entries or the cartridge
    /// last changed.
    cheats_checked: bool,
    /// The latest check's refused entries, reported by the next run.
    cheat_refusals: Vec<String>,
}

/// One `retro_cheat_set` entry.
struct CheatEntry {
    enabled: bool,
    code: String,
    /// The entry's codes once checked; `None` while disabled or refused.
    checked: Option<host::cheats::Cheats>,
}

static FRONTEND: Mutex<Frontend> = Mutex::new(Frontend {
    content: None,
    pending: Vec::new(),
    deferred: Vec::new(),
    deferred_size: None,
    shown: Vec::new(),
    presented: None,
    retired: Vec::new(),
    reported_audio_gap: false,
    reported_eeprom_busy: false,
    reported_halt: false,
    state_notice: None,
    refusal_streak: None,
    refused_since_run: false,
    cheats: std::collections::BTreeMap::new(),
    cheats_checked: false,
    cheat_refusals: Vec::new(),
});

/// Keep region queries and every AV announcement on the same boot profile.
static ANNOUNCED_PAL: AtomicBool = AtomicBool::new(false);

/// Negotiated cadence or the initial estimate (zero uses the regional default).
static ANNOUNCED_FPS: AtomicU64 = AtomicU64::new(0);

fn announced_fps() -> f64 {
    match ANNOUNCED_FPS.load(Ordering::Relaxed) {
        0 if ANNOUNCED_PAL.load(Ordering::Relaxed) => 50.0,
        0 => host::field_rate(),
        bits => f64::from_bits(bits),
    }
}

/// Audio rate announced to the frontend, packed as
/// `clock_hz << 16 | clocks_per_sample`: a direct-load program's guest rate
/// (0 until its audio first arrives), or [`CARTRIDGE_SAMPLE_RATE`] from a
/// cartridge's load.
static ANNOUNCED_RATE: AtomicU64 = AtomicU64::new(0);

fn announced_rate() -> Option<(u32, u16)> {
    let packed = ANNOUNCED_RATE.load(Ordering::Relaxed);
    (packed != 0).then_some(((packed >> 16) as u32, packed as u16))
}

fn announce_rate(rate: Option<(u32, u16)>) {
    let packed = rate.map_or(0, |(clock, per_sample)| {
        (u64::from(clock) << 16) | u64::from(per_sample)
    });
    ANNOUNCED_RATE.store(packed, Ordering::Relaxed);
}

/// Maximum frame size announced to the frontend, packed as `width << 16 |
/// height`; 0 means the initial [`MAX_WIDTH`] × [`MAX_HEIGHT`].
static ANNOUNCED_MAX: AtomicU32 = AtomicU32::new(0);

fn announced_max() -> (u16, u16) {
    match ANNOUNCED_MAX.load(Ordering::Relaxed) {
        0 => (MAX_WIDTH as u16, MAX_HEIGHT as u16),
        packed => ((packed >> 16) as u16, packed as u16),
    }
}

fn announce_max(max: Option<(u16, u16)>) {
    let packed = max.map_or(0, |(width, height)| {
        (u32::from(width) << 16) | u32::from(height)
    });
    ANNOUNCED_MAX.store(packed, Ordering::Relaxed);
}

/// A frame larger than the announced maximum was refused by the frontend and
/// reported; reset with the content.
static REPORTED_SIZE_REFUSAL: AtomicBool = AtomicBool::new(false);

/// The maximum to announce before presenting a `size` frame, if `max` is too
/// small in either dimension. It only grows, so frames that fitted still fit.
fn larger_max(max: (u16, u16), size: (u16, u16)) -> Option<(u16, u16)> {
    (size.0 > max.0 || size.1 > max.1).then(|| (max.0.max(size.0), max.1.max(size.1)))
}

/// Tell the frontend the proposed timing and maximum frame size with
/// `RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO`. They are recorded first, so a
/// re-entrant `retro_get_system_av_info` during the frontend's driver
/// reinitialisation already reports them, and restored if the frontend refuses.
fn announce_av(cadence: Option<f64>, rate: Option<(u32, u16)>, max: (u16, u16)) -> bool {
    let Some(environment) = environment() else {
        return false;
    };
    let previous = (announced_rate(), ANNOUNCED_MAX.load(Ordering::Relaxed));
    let old_fps = cadence.map(|fps| ANNOUNCED_FPS.swap(fps.to_bits(), Ordering::Relaxed));
    announce_rate(rate);
    announce_max(Some(max));
    let mut info = av_info();
    // SAFETY: frontend callback with a valid `retro_system_av_info`.
    let accepted = unsafe {
        environment(
            sys::RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO,
            (&raw mut info).cast(),
        )
    };
    if !accepted {
        if let Some(old) = old_fps {
            ANNOUNCED_FPS.store(old, Ordering::Relaxed);
        }
        announce_rate(previous.0);
        ANNOUNCED_MAX.store(previous.1, Ordering::Relaxed);
    }
    accepted
}

/// The frontend's environment callback, copied out of its lock.
pub(crate) fn environment() -> sys::retro_environment_t {
    callbacks().environment
}

pub(crate) fn video_refresh() -> sys::retro_video_refresh_t {
    callbacks().video
}

/// A multi-command exchange belongs to one registration. A frontend can
/// replace it during a command, even with the same function address.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct EnvironmentRegistration(u64);

impl EnvironmentRegistration {
    fn install(callback: sys::retro_environment_t) -> Self {
        let mut current = callbacks();
        current.environment = callback;
        // Only registrations made during a synchronous call need to differ.
        current.registration = Self(current.registration.0.wrapping_add(1));
        current.registration
    }

    #[cfg(feature = "rdp")]
    pub(crate) fn current() -> Self {
        callbacks().registration
    }

    pub(crate) fn callback(self) -> sys::retro_environment_t {
        let current = callbacks();
        if current.registration == self {
            current.environment
        } else {
            None
        }
    }
}

/// Run `f` on the loaded cartridge under the frontend lock; `f` must not
/// call the frontend.
#[cfg(feature = "rdp")]
pub(crate) fn with_cartridge<R>(f: impl FnOnce(&mut Cartridge) -> R) -> Option<R> {
    match frontend().content.as_mut() {
        Some(Content::Cartridge(cartridge)) => Some(f(cartridge)),
        _ => None,
    }
}

/// [`Cartridge::gain_renderer`] at the frontend's context reset. A halt it
/// lifts, such as a failed rebuild that now succeeded, may be reported again.
#[cfg(feature = "rdp")]
pub(crate) fn gain_renderer(
    device: Option<(host::RdpDevice, crate::vulkan::Presentation)>,
) -> Option<Result<String, String>> {
    let mut state = frontend();
    let Some(Content::Cartridge(cartridge)) = state.content.as_mut() else {
        return None;
    };
    let was_halted = cartridge.session.halted().is_some();
    let report = cartridge.gain_renderer(device);
    if was_halted && cartridge.session.halted().is_none() {
        state.reported_halt = false;
    }
    Some(report)
}

fn frontend() -> std::sync::MutexGuard<'static, Frontend> {
    FRONTEND
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn callbacks() -> std::sync::MutexGuard<'static, Callbacks> {
    CALLBACKS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Nominal M1 field geometry, the initial maximum frame size, and the audio
/// rate reported before the guest has programmed the AI. The frontend is told
/// the guest rate once audio arrives, and a larger maximum before presenting a
/// frame that exceeds it.
const BASE_WIDTH: c_uint = 320;
const BASE_HEIGHT: c_uint = 240;
const MAX_WIDTH: c_uint = 640;
const MAX_HEIGHT: c_uint = 480;
/// The native VI canvas can reach PAL height regardless of ROM region.
const CARTRIDGE_MAX_HEIGHT: u16 = 576;
const PROVISIONAL_SAMPLE_RATE: f64 = 32_000.0;
/// Cartridge audio is resampled to this fixed rate, announced from load.
/// The frontend still owns device resampling and rate control.
const CARTRIDGE_SAMPLE_RATE: (u32, u16) = (host::OUTPUT_RATE, 1);
const LIBRARY_NAME: &CStr = c"Pinch64";
/// The package version, and the start of the commit that the package tool
/// (`cargo xtask package libretro`) built. Previews share one package version.
static LIBRARY_VERSION: LazyLock<CString> = LazyLock::new(|| {
    let mut version = env!("CARGO_PKG_VERSION").to_owned();
    if let Some(commit) = option_env!("PINCH64_COMMIT") {
        version.push(' ');
        version.extend(commit.chars().take(12));
    }
    CString::new(version).expect("neither part contains a NUL")
});
const EXTENSIONS: &CStr = c"z64|n64|v64|bin|ndd|d64|m3u";

// The exported signatures must match the declarations generated from the pinned
// header. Building this array fails to compile if any of them differ.
const _: () = {
    let _ = [sys::retro_init as unsafe extern "C" fn(), retro_init];
    let _ = [sys::retro_deinit as unsafe extern "C" fn(), retro_deinit];
    let _ = [sys::retro_reset as unsafe extern "C" fn(), retro_reset];
    let _ = [sys::retro_run as unsafe extern "C" fn(), retro_run];
    let _ = [
        sys::retro_cheat_reset as unsafe extern "C" fn(),
        retro_cheat_reset,
    ];
    let _ = [
        sys::retro_unload_game as unsafe extern "C" fn(),
        retro_unload_game,
    ];
    let _ = [
        sys::retro_api_version as unsafe extern "C" fn() -> c_uint,
        retro_api_version,
    ];
    let _ = [
        sys::retro_get_region as unsafe extern "C" fn() -> c_uint,
        retro_get_region,
    ];
    let _ = [
        sys::retro_serialize_size as unsafe extern "C" fn() -> usize,
        retro_serialize_size,
    ];
    let _ = [
        sys::retro_set_environment as unsafe extern "C" fn(sys::retro_environment_t),
        retro_set_environment,
    ];
    let _ = [
        sys::retro_set_video_refresh as unsafe extern "C" fn(sys::retro_video_refresh_t),
        retro_set_video_refresh,
    ];
    let _ = [
        sys::retro_set_audio_sample as unsafe extern "C" fn(sys::retro_audio_sample_t),
        retro_set_audio_sample,
    ];
    let _ = [
        sys::retro_set_audio_sample_batch as unsafe extern "C" fn(sys::retro_audio_sample_batch_t),
        retro_set_audio_sample_batch,
    ];
    let _ = [
        sys::retro_set_input_poll as unsafe extern "C" fn(sys::retro_input_poll_t),
        retro_set_input_poll,
    ];
    let _ = [
        sys::retro_set_input_state as unsafe extern "C" fn(sys::retro_input_state_t),
        retro_set_input_state,
    ];
    let _ = [
        sys::retro_get_system_info as unsafe extern "C" fn(*mut sys::retro_system_info),
        retro_get_system_info,
    ];
    let _ = [
        sys::retro_get_system_av_info as unsafe extern "C" fn(*mut sys::retro_system_av_info),
        retro_get_system_av_info,
    ];
    let _ = [
        sys::retro_set_controller_port_device as unsafe extern "C" fn(c_uint, c_uint),
        retro_set_controller_port_device,
    ];
    let _ = [
        sys::retro_serialize as unsafe extern "C" fn(*mut c_void, usize) -> bool,
        retro_serialize,
    ];
    let _ = [
        sys::retro_unserialize as unsafe extern "C" fn(*const c_void, usize) -> bool,
        retro_unserialize,
    ];
    let _ = [
        sys::retro_cheat_set as unsafe extern "C" fn(c_uint, bool, *const c_char),
        retro_cheat_set,
    ];
    let _ = [
        sys::retro_load_game as unsafe extern "C" fn(*const sys::retro_game_info) -> bool,
        retro_load_game,
    ];
    let _ = [
        sys::retro_load_game_special
            as unsafe extern "C" fn(c_uint, *const sys::retro_game_info, usize) -> bool,
        retro_load_game_special,
    ];
    let _ = [
        sys::retro_get_memory_data as unsafe extern "C" fn(c_uint) -> *mut c_void,
        retro_get_memory_data,
    ];
    let _ = [
        sys::retro_get_memory_size as unsafe extern "C" fn(c_uint) -> usize,
        retro_get_memory_size,
    ];
};

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_set_environment(callback: sys::retro_environment_t) {
    let registration = EnvironmentRegistration::install(callback);
    let Some(environment) = callback else {
        return;
    };
    // The options, then the null terminator.
    let mut variables: [sys::retro_variable; OPTIONS.len() + 1] = std::array::from_fn(|i| {
        OPTIONS.get(i).map_or(
            sys::retro_variable {
                key: core::ptr::null(),
                value: core::ptr::null(),
            },
            |(key, value)| sys::retro_variable {
                key: key.as_ptr(),
                value: value.as_ptr(),
            },
        )
    });
    // SAFETY: frontend callback with a null-terminated `retro_variable` array
    // of static strings, then a terminated `retro_controller_info` array of
    // static data, which the frontend only reads. No lock is held, as the
    // frontend may re-enter.
    unsafe {
        environment(
            sys::RETRO_ENVIRONMENT_SET_VARIABLES,
            variables.as_mut_ptr().cast(),
        );
        // A nested setter handles its own registrations from the beginning.
        let Some(environment) = registration.callback() else {
            return;
        };
        environment(
            sys::RETRO_ENVIRONMENT_SET_CONTROLLER_INFO,
            CONTROLLER_INFO.0.as_ptr().cast_mut().cast(),
        );
        let Some(environment) = registration.callback() else {
            return;
        };
        environment(
            sys::RETRO_ENVIRONMENT_SET_SUBSYSTEM_INFO,
            SUBSYSTEMS.0.as_ptr().cast_mut().cast(),
        );
    }
    // Before any content, so the frontend can choose a playlist's first
    // disk. A frontend can call this again with content loaded, which keeps
    // whether that content offers it.
    let offer = match &frontend().content {
        Some(Content::Cartridge(cartridge)) => cartridge.disks.is_some(),
        Some(Content::Program(_)) => false,
        None => true,
    };
    if let Some(environment) = registration.callback() {
        offer_disk_control(environment, offer);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_set_video_refresh(callback: sys::retro_video_refresh_t) {
    callbacks().video = callback;
}

/// Unused: audio is always delivered in batches.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_set_audio_sample(_callback: sys::retro_audio_sample_t) {}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_set_audio_sample_batch(callback: sys::retro_audio_sample_batch_t) {
    callbacks().audio_batch = callback;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_set_input_poll(callback: sys::retro_input_poll_t) {
    callbacks().input_poll = callback;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_set_input_state(callback: sys::retro_input_state_t) {
    callbacks().input_state = callback;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_init() {
    for port in &ASSIGNED {
        port.store(false, Ordering::Relaxed);
    }
    for port in &CONNECTED {
        port.store(true, Ordering::Relaxed);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_deinit() {
    pacing::stop();
    save_disk_writes(false);
    let rumble = std::mem::replace(&mut *callbacks(), NO_CALLBACKS).rumble;
    let vibrating = {
        let mut state = frontend();
        state.release_frames();
        unload(&mut state)
    };
    set_rumbles(rumble, vibrating);
}

/// Save new writes to the 64DD disk in the drive to its file: after a run,
/// every [`disk::SAVE_RUNS`] runs, else at once. A failure is logged once
/// the frontend lock is released.
fn save_disk_writes(after_run: bool) {
    let (disk_warning, card_warning) = {
        let mut state = frontend();
        match state.content.as_mut() {
            Some(Content::Cartridge(cartridge)) => (
                cartridge.disks.as_mut().and_then(|disks| {
                    if after_run {
                        disks.after_run(&cartridge.session)
                    } else {
                        disks.save(&cartridge.session)
                    }
                }),
                cartridge.sd_card.as_mut().and_then(|card| {
                    if after_run {
                        card.after_run(&cartridge.session)
                    } else {
                        card.save(&cartridge.session)
                    }
                }),
            ),
            _ => (None, None),
        }
    };
    if let Some(warning) = disk_warning {
        disk::report(&warning);
    }
    if let Some(warning) = card_warning {
        sd_card::report(&warning);
    }
}

/// Drop the content; a stop for each controller it left vibrating.
fn unload(state: &mut Frontend) -> [Option<MotorCommand>; PORTS] {
    ANNOUNCED_FPS.store(0, Ordering::Relaxed);
    ANNOUNCED_PAL.store(false, Ordering::Relaxed);
    state.state_notice = None;
    state.refusal_streak = None;
    state.refused_since_run = false;
    // The frontend sets each game's cheats again after loading it.
    state.cheats.clear();
    state.cheats_checked = false;
    state.cheat_refusals.clear();
    match state.content.take() {
        Some(Content::Cartridge(cartridge)) => {
            cartridge.motors.map(|mut motor| motor.request(false))
        }
        _ => [None; PORTS],
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_api_version() -> c_uint {
    sys::RETRO_API_VERSION
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_get_system_info(info: *mut sys::retro_system_info) {
    // SAFETY: the frontend passes a writable `retro_system_info` (module contract).
    let Some(info) = (unsafe { info.as_mut() }) else {
        return;
    };
    *info = sys::retro_system_info {
        library_name: LIBRARY_NAME.as_ptr(),
        library_version: LIBRARY_VERSION.as_ptr(),
        valid_extensions: EXTENSIONS.as_ptr(),
        need_fullpath: false,
        block_extract: false,
    };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_get_system_av_info(info: *mut sys::retro_system_av_info) {
    // SAFETY: the frontend passes a writable `retro_system_av_info` (module contract).
    let Some(info) = (unsafe { info.as_mut() }) else {
        return;
    };
    *info = av_info();
}

/// The announced timing and geometry.
fn av_info() -> sys::retro_system_av_info {
    let audio_rate = announced_rate();
    let (max_width, max_height) = announced_max();
    sys::retro_system_av_info {
        geometry: sys::retro_game_geometry {
            base_width: BASE_WIDTH,
            base_height: BASE_HEIGHT,
            max_width: c_uint::from(max_width),
            max_height: c_uint::from(max_height),
            aspect_ratio: 4.0 / 3.0,
        },
        timing: sys::retro_system_timing {
            fps: announced_fps(),
            sample_rate: audio_rate.map_or(PROVISIONAL_SAMPLE_RATE, |(clock, per_sample)| {
                f64::from(clock) / f64::from(per_sample)
            }),
        },
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_set_controller_port_device(port: c_uint, device: c_uint) {
    // Any device but none, subclassed or not, is a standard controller.
    let Ok(port) = usize::try_from(port) else {
        return;
    };
    let Some(connected) = CONNECTED.get(port) else {
        return;
    };
    ASSIGNED[port].store(true, Ordering::Relaxed);
    let present = device & DEVICE_MASK != sys::RETRO_DEVICE_NONE;
    if !connected.swap(present, Ordering::Relaxed) || present {
        return;
    }

    // A paused frontend may never run another field. Stop only the host
    // motor here. The guest samples the port on its next run as usual.
    let mut changes = [None; PORTS];
    if let Some(Content::Cartridge(cartridge)) = frontend().content.as_mut() {
        changes[port] = cartridge.motors[port].request(false);
    }
    let rumble = callbacks().rumble;
    set_rumbles(rumble, changes);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_reset() {
    // Option reads and motor stops can replace the environment. Copy
    // it out of its lock afresh for each query and the later warning.
    let requests = std::array::from_fn(PakRequest::current);
    let stick_deadzone = StickDeadZone::current_for_loaded_cartridge();
    let mut resolved = None;
    let mut stick_report = None;
    let (rumble, interrupted) = {
        let mut state = frontend();
        // A halt already warned about losing the pending operation.
        // A running cartridge can also be reset during programming.
        let interrupted = !state.reported_halt
            && matches!(state.content.as_ref(), Some(Content::Cartridge(c)) if c.session.machine().cartridge_save_busy());
        let rumble = match state.content.as_mut() {
            Some(Content::Program(session)) => {
                session.reset();
                [None; PORTS]
            }
            Some(Content::Cartridge(cartridge)) => {
                stick_report =
                    stick_deadzone.and_then(|choice| cartridge.update_stick_deadzone(choice));
                // A console reset keeps the cartridge's committed save.
                // Autosave may read frontend memory here. Any restored
                // progress still awaiting publication must wait for retro_run.
                // A new Pak choice applies here, as with the console off.
                let choices = PakRequest::resolve(requests, cartridge.auto_pak_game);
                cartridge.select_auto_cards(requests, choices);
                cartridge.reset(choices);
                cartridge.refresh_system_memory();
                resolved = Some((cartridge.pak, cartridge.auto_cards));
                cartridge.rumble_change(false)
            }
            None => return,
        };
        state.invalidate_frames();
        state.reported_halt = false;
        (rumble, interrupted)
    };
    let set_rumble = callbacks().rumble;
    set_rumbles(set_rumble, rumble);
    if let Some((choices, auto_cards)) = resolved {
        PakRequest::report(requests, choices, auto_cards);
    }
    if let Some(choice) = stick_report {
        choice.report();
    }
    if interrupted && let Some(environment) = environment() {
        notify_warning(
            environment,
            c"Reset interrupted an unfinished save. The last committed data was kept.",
        );
    }
}

const VIDEO: sys::retro_av_enable_flags = sys::retro_av_enable_flags_RETRO_AV_ENABLE_VIDEO;
const AUDIO: sys::retro_av_enable_flags = sys::retro_av_enable_flags_RETRO_AV_ENABLE_AUDIO;

fn requested_outputs(environment: sys::retro_environment_t) -> sys::retro_av_enable_flags {
    let mut flags = VIDEO | AUDIO;
    // SAFETY: no locks held. The pinned command writes a retro_av_enable_flags
    // for this run only. Ignore any output from an unsupported query.
    if let Some(query) = environment
        && unsafe {
            query(
                sys::RETRO_ENVIRONMENT_GET_AUDIO_VIDEO_ENABLE,
                (&raw mut flags).cast(),
            )
        }
    {
        flags
    } else {
        VIDEO | AUDIO
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_run() {
    pacing::observe();
    let outputs = requested_outputs(environment());
    let changed = options_changed();
    let updated_paks = changed.then(PakRequest::live_choices);
    let updated_deadzone = changed
        .then(StickDeadZone::current_for_loaded_cartridge)
        .flatten();
    #[cfg(feature = "rdp")]
    let mut renderer_refused = false;
    let mut pak_notice = None;
    let mut eeprom_notice = false;
    let mut cheat_refusals = Vec::new();
    let mut pak_report = None;
    let mut stick_report = None;
    let pads = read_pads();
    let mouse = read_mouse();
    let ports = pads.map(|pad| pad.map(retro::controller));
    let mut voice_message = None;
    let mut debug_lines = Vec::new();
    // These interfaces are acquired at load and have no per-run setters.
    let Callbacks {
        log,
        rumble: set_rumble,
        ..
    } = *callbacks();
    let mut cadence = None;
    // Whether frames go to the frontend's Vulkan device (#33).
    #[cfg_attr(not(feature = "rdp"), allow(unused_mut))]
    let mut hardware = false;
    let (audio, audio_gap, halted, fresh, rumble, notice) = {
        let mut guard = frontend();
        let state = &mut *guard;
        // Keep option changes even while the renderer is between contexts.
        if let Some(Content::Cartridge(cartridge)) = state.content.as_mut()
            && let Some(choice) = updated_deadzone
        {
            stick_report = cartridge.update_stick_deadzone(choice);
        }
        // A halted guest keeps presenting its last frame until reset (or, for
        // a program, a state load) resumes it.
        let mut rumble = [None; PORTS];
        let (halt, audio, fresh) = match state.content.as_mut() {
            None => return,
            Some(Content::Program(session)) => {
                let outcome = session.run_field(ports[0].unwrap_or_default());
                let halt = (!state.reported_halt && matches!(outcome, FieldOutcome::Halted(_))).then(|| {
                    ("Pinch64: the guest stopped (a fault, or a field that did not finish); reset to restart or load a state\n".to_owned(), None)
                });
                let audio = session.take_audio();
                // A new scanout, converted into `pending` and checked to hold
                // width × height pixels rather than trusted from its producer.
                let fresh = match session.video() {
                    Ok(Some(frame)) => {
                        convert(frame, &mut state.pending, &mut state.retired);
                        let whole = state.pending.len()
                            == usize::from(frame.width) * usize::from(frame.height);
                        whole.then_some((frame.width, frame.height))
                    }
                    Ok(None) | Err(VideoError::UnsupportedMode | VideoError::OutsideRam) => None,
                };
                (halt, audio, fresh)
            }
            #[cfg(feature = "rdp")]
            Some(Content::Cartridge(cartridge)) if cartridge.awaiting_context() => {
                // GET_VARIABLE_UPDATE may only report this change once. Keep
                // the latest request for the usual slot and SI checks before
                // the next guest field, without touching the paused machine.
                if let Some(requested) = updated_paks {
                    cartridge.pending_paks = requested;
                    cartridge.report_paks = true;
                }
                // The renderer waits for the frontend's next Vulkan context;
                // the frontend gets dupes, never software frames.
                hardware = cartridge.hardware_context;
                (None, None, None)
            }
            Some(Content::Cartridge(cartridge)) => {
                if !cartridge.started {
                    cartridge.adopt_memory(None);
                    cartridge.started = true;
                }
                #[cfg(feature = "rdp")]
                {
                    renderer_refused = !cartridge.attach_initial_renderer();
                }
                cartridge.restore_log.ran();
                let before = cartridge.pak;
                let requested = updated_paks.unwrap_or(cartridge.pending_paks);
                pak_notice = cartridge.change_paks(updated_paks);
                // After load, reset or restore, report the effective Paks,
                // including manual ones that those paths do not log.
                let settled = std::mem::take(&mut cartridge.report_paks);
                if log.is_some()
                    && (settled
                        || updated_paks.is_some()
                        || before != cartridge.pak
                        || pak_notice.is_some())
                {
                    // A request can predate this run if the frontend sent it
                    // while rebuilding its Vulkan context.
                    let requested = (!settled
                        || updated_paks.is_some()
                        || requested.iter().any(Option::is_some))
                    .then_some(requested);
                    pak_report = Some((requested, cartridge.pak, cartridge.pending_paks));
                }
                // RetroPad already combines the frontend's input devices.
                // Direct-load diagnostic programs retain raw signed bytes.
                let travel = cartridge.stick_deadzone.travel();
                let mut ports =
                    ports.map(|port| port.map(|pad| travel.gameplay(pad, Default::default())));
                // The unit's port has no controller. Controller 1's free
                // buttons pick and say its words, between runs.
                if let Some(picker) = cartridge.voice.as_mut() {
                    ports[picker.port] = None;
                    let buttons = pads[0].map_or(0, |pad| pad.buttons);
                    voice_message = picker.update(&mut cartridge.session, buttons);
                }
                // The mouse's port has no controller either.
                if let Some(port) = cartridge.mouse {
                    ports[port] = None;
                    if let Some(input) = mouse {
                        cartridge.session.move_mouse(input);
                    }
                }
                cheat_refusals = std::mem::take(&mut state.cheat_refusals);
                cheat_refusals.extend(Frontend::install_cheats(
                    &mut state.cheats,
                    &mut state.cheats_checked,
                    &mut cartridge.session,
                ));
                // Button codes store only while the GameShark button is held.
                let held = pads[0].is_some_and(|pad| pad.buttons & (1 << retro::GAMESHARK) != 0);
                cartridge
                    .session
                    .set_gameshark_button(cartridge.gameshark && held);
                cartridge.session.apply_cheats();
                let outcome = cartridge.session.run_field_with_ports(ports);
                let started = matches!(outcome, CartridgeField::Field);
                // Give halts, state refusals, Pak and cheat warnings priority.
                if started
                    && !state.reported_eeprom_busy
                    && outputs & VIDEO != 0
                    && state.state_notice.is_none()
                    && pak_notice.is_none()
                    && cheat_refusals.is_empty()
                    && cartridge.busy_accesses() != cartridge.busy_at_restore
                {
                    state.reported_eeprom_busy = true;
                    eeprom_notice = true;
                }
                cadence = cartridge.cadence.observe(if started {
                    cartridge.session.machine().cartridge_field_rate()
                } else {
                    None
                });
                cartridge.publish_save();
                cartridge.refresh_system_memory();
                if let Some(log) = cartridge.debug_log.as_mut() {
                    // A halted guest sends nothing more to end its line.
                    if matches!(outcome, CartridgeField::Halted(_)) {
                        log.take_output(&mut cartridge.session);
                        log.end_lines();
                    }
                    debug_lines = log.drain(&mut cartridge.session);
                }
                rumble = cartridge.rumble_change(matches!(outcome, CartridgeField::Halted(_)));
                let halt = match outcome {
                    CartridgeField::Halted(halt) if !state.reported_halt => {
                        let notice = if cartridge.session.machine().cartridge_save_busy() {
                            c"Game stopped. Reset restarts the game and discards an unfinished save."
                        } else {
                            c"Game stopped. Use Reset to restart the game."
                        };
                        let reason = format!(
                            "Pinch64: the guest stopped ({halt:?}). {}\n",
                            notice.to_string_lossy()
                        );
                        Some((reason, Some(notice)))
                    }
                    _ => None,
                };
                // Only a request that reached a field start has a new image.
                // On the frontend's device an image waits until delivered.
                #[cfg(feature = "rdp")]
                {
                    hardware = cartridge.hardware_context;
                }
                let fresh = if hardware {
                    undelivered_size(&cartridge.session)
                } else {
                    started
                        .then(|| {
                            cartridge_frame(
                                &cartridge.session,
                                &mut state.pending,
                                &mut state.retired,
                            )
                        })
                        .flatten()
                };
                (halt, Some(cartridge.audio()), fresh)
            }
        };
        state.reported_halt |= halt.is_some();
        let audio_gap = audio.as_ref().is_some_and(|batch| batch.incomplete)
            && !std::mem::replace(&mut state.reported_audio_gap, true);
        // A run with no refusal before it ends a streak of refusals.
        if !std::mem::take(&mut state.refused_since_run) {
            state.refusal_streak = None;
        }
        let notice = if outputs & VIDEO != 0 {
            state.state_notice.take()
        } else {
            None
        };
        (audio, audio_gap, halt, fresh, rumble, notice)
    };

    set_rumbles(set_rumble, rumble);
    for line in &debug_lines {
        info_text(line);
    }
    #[cfg(feature = "rdp")]
    if renderer_refused {
        warn(
            log,
            c"Pinch64: the session refused the RDP renderer; a guest that draws will stop\n",
        );
    }
    if let Some((requested, active, pending)) = pak_report
        && let Ok(line) = std::ffi::CString::new(pak_line(requested, active, pending))
    {
        log_line(log, sys::retro_log_level::RETRO_LOG_INFO, &line);
    }
    if let Some(choice) = stick_report {
        choice.report();
    }
    if let Some(message) = pak_notice
        && let Some(environment) = environment()
    {
        notify_warning(environment, message);
    }
    if let Some(message) = voice_message
        && let Ok(text) = std::ffi::CString::new(message)
        && let Some(environment) = environment()
    {
        display(
            environment,
            &text,
            sys::retro_message_target::RETRO_MESSAGE_TARGET_OSD,
            sys::retro_log_level::RETRO_LOG_INFO,
            3,
        );
    }
    for refusal in &cheat_refusals {
        warn_text(refusal);
    }
    if !cheat_refusals.is_empty()
        && let Some(environment) = environment()
    {
        notify_warning(
            environment,
            c"A cheat uses an unsupported code and was not applied. The log names it.",
        );
    }
    if let Some((message, notice)) = halted {
        warn_text(&message);
        if let Some(notice) = notice
            && let Some(environment) = environment()
        {
            // The detailed reason already went to the log.
            display_warning(
                environment,
                notice,
                sys::retro_message_target::RETRO_MESSAGE_TARGET_OSD,
            );
        }
    }
    if audio_gap {
        warn(
            log,
            c"Pinch64: guest audio capture was incomplete; delivering the captured samples\n",
        );
    }
    save_disk_writes(true);
    let rate = audio
        .as_ref()
        .filter(|batch| !batch.samples.is_empty() && batch.clocks_per_sample != 0)
        .map(|batch| (batch.clock_hz, batch.clocks_per_sample))
        .filter(|&rate| announced_rate() != Some(rate));
    let growth = fresh.and_then(|size| larger_max(announced_max(), size));
    let new = if cadence.is_some() || rate.is_some() || growth.is_some() {
        negotiate_output(cadence, rate, growth);
        fresh.filter(|&size| larger_max(announced_max(), size).is_none())
    } else {
        fresh
    };
    if let Some(batch) = audio.filter(|_| outputs & AUDIO != 0) {
        submit_audio(&batch);
    }
    // A frontend can announce a successful file read before asking the
    // core to load it. Request the correction outside the load callback
    // and after any driver restart.
    if (notice.is_some() || eeprom_notice)
        && let Some(environment) = environment()
    {
        if let Some(text) = notice {
            display_warning(
                environment,
                text,
                sys::retro_message_target::RETRO_MESSAGE_TARGET_OSD,
            );
        } else {
            notify_warning(
                environment,
                c"Game accessed busy EEPROM. Saves may be incomplete.",
            );
        }
    }
    // On the frontend's device, an image stays undelivered while video is
    // declined; the latest is passed at the next enabled run, else the image
    // passed last. Before the first, the frontend gets a dupe, as libretro
    // allows no software frame with a hardware context.
    #[cfg(feature = "rdp")]
    if hardware {
        if outputs & VIDEO == 0 {
            return;
        }
        let shown = with_cartridge(|c| c.presentation.as_ref().map(|p| p.sync_index()))
            .flatten()
            .and_then(crate::vulkan::SyncIndex::wait)
            .and_then(|completed| frontend().hardware_frame(new, completed));
        match shown {
            Some(shown) => crate::vulkan::show(&shown),
            None => crate::vulkan::show_nothing((BASE_WIDTH as u16, BASE_HEIGHT as u16)),
        }
        return;
    }
    // Every video-enabled run passes a frame: the new one, else the frame passed last, or
    // black of the nominal size before the first, as libretro expects a frame
    // from every `retro_run`. No dupes: see `Frontend::retired`.
    let (shown, (width, height)) = {
        let mut state = frontend();
        let state = &mut *state;
        if outputs & VIDEO == 0 {
            if let Some(size) = new {
                std::mem::swap(&mut state.pending, &mut state.deferred);
                state.deferred_size = Some(size);
            }
            return;
        }
        let deferred = state.deferred_size.take();
        let frame = new.or_else(|| {
            if let Some(size) = deferred {
                std::mem::swap(&mut state.pending, &mut state.deferred);
                return Some(size);
            }
            if state.presented.is_some() {
                return None;
            }
            // No accepted scanout since load, reset or restore. Publish black
            // through the usual buffers: a frontend may still hold a pointer
            // from the previous timeline, even across a successful restore.
            Some(black_frame(&mut state.pending, &mut state.retired))
        });
        if let Some(size) = frame {
            std::mem::swap(&mut state.pending, &mut state.shown);
            state.presented = Some(size);
        }
        let size = state.presented.expect("set above");
        (std::mem::take(&mut state.shown), size)
    };
    debug_assert_eq!(shown.len(), usize::from(width) * usize::from(height));
    if let Some(video) = video_refresh() {
        // SAFETY: `shown` holds width × height XRGB8888 pixels (checked when
        // converted, or the black frame) with row pitch width × 4, alive for
        // the call. Its allocation is not freed before load, unload or deinit,
        // so a frontend may keep the pointer (see `Frontend::retired`).
        unsafe {
            video(
                shown.as_ptr().cast(),
                c_uint::from(width),
                c_uint::from(height),
                usize::from(width) * 4,
            )
        };
    }
    frontend().shown = shown;
}

fn black_frame(pending: &mut Vec<u32>, retired: &mut Vec<Vec<u32>>) -> (u16, u16) {
    let pixels = (BASE_WIDTH * BASE_HEIGHT) as usize;
    reserve(pixels, pending, retired);
    pending.clear();
    pending.resize(pixels, 0);
    (BASE_WIDTH as u16, BASE_HEIGHT as u16)
}

/// Convert a scanout into `pending`. An allocation too small for it is moved
/// to `retired` rather than freed (see `Frontend::retired`), and the new one
/// at least doubles. Followed through swaps, each of the three frame buffers
/// retires allocations totalling at most its current one, so `retired`
/// totals at most `pending`, `shown` and `deferred` together.
fn convert(frame: &VideoFrame, pending: &mut Vec<u32>, retired: &mut Vec<Vec<u32>>) {
    reserve(frame.rgba5551_be.len() / 2, pending, retired);
    host::to_xrgb8888(frame, pending);
}

/// Make room for `pixels` in `pending` without reallocating a buffer the
/// frontend may still hold: an outgrown buffer is retired, not freed.
fn reserve(pixels: usize, pending: &mut Vec<u32>, retired: &mut Vec<Vec<u32>>) {
    if pixels > pending.capacity() {
        let grown = Vec::with_capacity(pixels.max(2 * pending.capacity()));
        let outgrown = std::mem::replace(pending, grown);
        if outgrown.capacity() > 0 {
            retired.push(outgrown);
        }
    }
}

/// The renderer's scanout of the field start a cartridge request just
/// reached, converted into `pending` as XRGB8888, and its size.
///
/// On the software path a completed dark field replaces the previous
/// picture. Only a missing scanout leaves the previous picture in place.
#[cfg(feature = "rdp")]
fn cartridge_frame(
    session: &CartridgeSession,
    pending: &mut Vec<u32>,
    retired: &mut Vec<Vec<u32>>,
) -> Option<(u16, u16)> {
    let frame = session.frame()?;
    if frame.width == 0 {
        return Some(black_frame(pending, retired));
    }
    let size = (
        u16::try_from(frame.width).ok()?,
        u16::try_from(frame.height).ok()?,
    );
    reserve(frame.rgba.len(), pending, retired);
    pending.clear();
    pending.extend(
        frame
            .rgba
            .iter()
            .map(|&[r, g, b, _]| u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)),
    );
    (pending.len() == usize::from(size.0) * usize::from(size.1)).then_some(size)
}

/// The size of the latest image on the frontend's device that the frontend
/// has not yet received.
#[cfg(feature = "rdp")]
fn undelivered_size(session: &CartridgeSession) -> Option<(u16, u16)> {
    let image = session.undelivered_image()?;
    Some((
        u16::try_from(image.width).ok()?,
        u16::try_from(image.height).ok()?,
    ))
}

#[cfg(not(feature = "rdp"))]
fn undelivered_size(_: &CartridgeSession) -> Option<(u16, u16)> {
    None
}

#[cfg(not(feature = "rdp"))]
fn cartridge_frame(
    _: &CartridgeSession,
    _: &mut Vec<u32>,
    _: &mut Vec<Vec<u32>>,
) -> Option<(u16, u16)> {
    None
}

/// The renderer's lifetime on the frontend's Vulkan context (see `vulkan.rs`).
#[cfg(feature = "rdp")]
impl Cartridge {
    /// At the frontend's context reset: build the renderer on `device`, or
    /// rebuild one detached at a context loss. Without a negotiated device the
    /// renderer runs on the core's own device, and with a hardware context its
    /// video cannot be shown. Returns a line for the log, or a warning.
    pub(crate) fn gain_renderer(
        &mut self,
        device: Option<(host::RdpDevice, crate::vulkan::Presentation)>,
    ) -> Result<String, String> {
        let (device, presentation) = match device {
            Some((device, presentation)) => (device, Some(presentation)),
            None => (host::RdpDevice::Own, None),
        };
        // A renderer on another device, such as a context the frontend reset
        // without destroying it, must not outlive that device.
        if self
            .initial_renderer
            .as_ref()
            .is_some_and(|renderer| !renderer.device().same_as(&device))
        {
            self.initial_renderer = None;
        }
        if self.session.renderer_attached()
            && self
                .session
                .rendering_device()
                .is_some_and(|current| !current.same_as(&device))
        {
            self.session.detach_renderer();
        }
        let frontend = presentation.is_some();
        match (&mut self.presentation, presentation) {
            // An unpaired reset on the same device changes callbacks, but
            // is no proof of completion for any outstanding image.
            (Some(current), Some(next)) => current.replace_interface(next),
            (slot, next) => *slot = next,
        }
        let place = if frontend {
            "the frontend's Vulkan device"
        } else {
            "a private Vulkan device, whose video the frontend cannot show"
        };
        let rsp = if self.session.native_rsp() {
            "native"
        } else {
            "reference"
        };
        let engine = self.session.requested_engine();
        let cpu = if engine == Engine::Fast && host::COMPILES_CPU {
            "native"
        } else {
            "reference"
        };
        let timing = timing_report(engine, self.session.engine());
        let describe = |action: &str, info: &host::RdpDeviceInfo| {
            format!(
                "Pinch64: {action} on {place} ({info}), {}, timing {timing}, CPU {cpu}, RSP {rsp}\n",
                info.profile
            )
        };
        if let Some(info) = self
            .session
            .renderer_device()
            .or(self.initial_renderer.as_ref().map(|r| r.rdp().device()))
        {
            return Ok(describe("rendering", info));
        }
        if self.session.renderer_attached() {
            // A context loss detached the renderer the first run attached.
            return match self.session.reattach_renderer(device) {
                Ok(true) => Ok(describe(
                    "rebuilt the renderer",
                    self.session.renderer_device().expect("reattached"),
                )),
                Ok(false) => Err(format!(
                    "Pinch64: the renderer could not be rebuilt on {place}; reset to restart\n"
                )),
                Err(error) => Err(format!(
                    "Pinch64: the renderer could not be rebuilt on {place} ({error}); reset to restart\n"
                )),
            };
        }
        let expansion_pak = self.session.hardware().expansion_pak;
        match host::Renderer::on_device(device, expansion_pak) {
            Ok(renderer) => {
                let line = describe("rendering", renderer.rdp().device());
                self.initial_renderer = Some(renderer);
                Ok(line)
            }
            Err(error) => {
                self.presentation = None;
                Err(format!(
                    "Pinch64: no RDP renderer on {place} ({error}); a guest that draws will stop\n"
                ))
            }
        }
    }

    /// Unpaired device creation invalidates the old queue and callbacks.
    /// Do not release even a retained image, which can own the last device.
    pub(crate) fn abandon_context(&mut self) {
        std::mem::forget(self.presentation.take());
        if let Some(renderer) = self
            .initial_renderer
            .take_if(|renderer| renderer.device().is_frontend())
        {
            renderer.abandon();
        }
        self.session.abandon_frontend_renderer();
    }

    /// Before the frontend's Vulkan context goes away: stop using it. The
    /// session keeps what it needs to rebuild the renderer at the next
    /// context reset, and requests wait for it.
    pub(crate) fn lose_renderer(&mut self) {
        if self.presentation.take().is_none() {
            return;
        }
        self.initial_renderer = None;
        self.session.detach_renderer();
    }

    /// Whether requests must wait for the frontend's next context.
    fn awaiting_context(&self) -> bool {
        self.presentation.is_none() && self.session.renderer_recovery_pending()
    }
}

/// Prepare the fallback renderer (see [`cartridge_frame`]) at load;
/// a report when there is none, so a guest that draws will stop.
#[cfg(feature = "rdp")]
fn prepare_renderer(cartridge: &mut Cartridge) -> Option<String> {
    let renderer = if cartridge.session.hardware().expansion_pak {
        host::Renderer::with_expansion_pak()
    } else {
        host::Renderer::new()
    };
    match renderer {
        Ok(renderer) => {
            cartridge.initial_renderer = Some(renderer);
            None
        }
        Err(error) => Some(format!(
            "Pinch64: no RDP renderer ({error}); a guest that draws will stop\n"
        )),
    }
}

#[cfg(feature = "rdp")]
fn request_hardware_context(cartridge: &mut Cartridge) -> bool {
    cartridge.hardware_context = crate::vulkan::request();
    cartridge.hardware_context
}

#[cfg(not(feature = "rdp"))]
fn request_hardware_context(_: &mut Cartridge) -> bool {
    false
}

#[cfg(not(feature = "rdp"))]
fn prepare_renderer(_: &mut Cartridge) -> Option<String> {
    Some("Pinch64: built without the rdp feature; a guest that draws will stop\n".to_owned())
}

impl Frontend {
    /// Deliver the latest image on the frontend's device when `new` gives its
    /// accepted size, and describe the image to pass: that one, else the one
    /// passed last on this timeline.
    #[cfg(feature = "rdp")]
    fn hardware_frame(
        &mut self,
        new: Option<(u16, u16)>,
        completed: crate::vulkan::Completed,
    ) -> Option<crate::vulkan::Shown> {
        let Some(Content::Cartridge(cartridge)) = self.content.as_mut() else {
            return None;
        };
        let presentation = cartridge.presentation.as_mut()?;
        if !presentation.current(&completed) {
            return None;
        }
        if let Some(size) = new
            && let Some(image) = cartridge.session.deliver_image()
            && let Some(held) = cartridge.session.retain_delivered_image()
        {
            presentation.adopt(image, held, size);
        }
        presentation.frame(completed)
    }

    fn invalidate_frames(&mut self) {
        self.presented = None;
        self.deferred_size = None;
    }

    /// Free every frame allocation; only where frontends drop the frames
    /// they keep (load, unload, deinit).
    fn release_frames(&mut self) {
        self.pending = Vec::new();
        self.shown = Vec::new();
        self.retired = Vec::new();
        self.deferred = Vec::new();
        self.invalidate_frames();
    }
}

const SIZE_REFUSED: &CStr =
    c"Pinch64: the frontend refused a larger maximum frame size; larger frames are not presented\n";

/// Log at info level with both locks released, as in [`warn_text`].
pub(crate) fn info_text(message: &str) {
    let log = callbacks().log;
    if let Ok(message) = std::ffi::CString::new(message) {
        log_line(log, sys::retro_log_level::RETRO_LOG_INFO, &message);
    }
}

/// The log line for the effective Paks. Without `requested`, it reports the
/// slots chosen at load, reset or restore.
fn pak_line(
    requested: Option<[Option<PakChoice>; PORTS]>,
    active: [PakChoice; PORTS],
    pending: [Option<PakChoice>; PORTS],
) -> String {
    match requested {
        Some(requested) => format!(
            "Pinch64: Paks 1-4 requested {requested:?}, active {active:?}, waiting for SI {pending:?}\n"
        ),
        None => format!("Pinch64: Paks 1-4 active {active:?}, waiting for SI {pending:?}\n"),
    }
}

/// Copy the log callback out before invoking it with a warning.
pub(crate) fn warn_text(message: &str) {
    let log = callbacks().log;
    if let Ok(message) = std::ffi::CString::new(message) {
        warn(log, &message);
    }
}

/// Send a single notice so an Expansion Pak conflict cannot displace a
/// warning about saves that other cores can truncate.
fn warn_launch(
    environment: unsafe extern "C" fn(c_uint, *mut c_void) -> bool,
    extended_sram: bool,
    missing_expansion: bool,
) {
    let text = match (extended_sram, missing_expansion) {
        (false, false) => return,
        (true, false) => c"Large SRAM save. Use separate save folders for each core to avoid losing progress.",
        (false, true) => c"This game requires the Expansion Pak. Set it to Auto and reload the game.",
        (true, true) => c"Large SRAM save. Use separate save folders for each core. Expansion Pak required. Set it to Auto and reload.",
    };
    notify_warning(environment, text);
}

fn notify_warning(
    environment: unsafe extern "C" fn(c_uint, *mut c_void) -> bool,
    text: &'static CStr,
) {
    display_warning(
        environment,
        text,
        sys::retro_message_target::RETRO_MESSAGE_TARGET_ALL,
    );
}

fn display_warning(
    query: unsafe extern "C" fn(c_uint, *mut c_void) -> bool,
    text: &'static CStr,
    target: sys::retro_message_target,
) {
    display(query, text, target, sys::retro_log_level::RETRO_LOG_WARN, 8);
}

/// Show `text` for `seconds`. libretro.h has the frontend copy the message
/// and its string during the call.
fn display(
    query: unsafe extern "C" fn(c_uint, *mut c_void) -> bool,
    text: &CStr,
    target: sys::retro_message_target,
    level: sys::retro_log_level,
    seconds: c_uint,
) {
    let mut version: c_uint = 0;
    // SAFETY: the frontend writes an unsigned interface version during the call.
    if unsafe {
        query(
            sys::RETRO_ENVIRONMENT_GET_MESSAGE_INTERFACE_VERSION,
            (&raw mut version).cast(),
        )
    } && version >= 1
    {
        // Even the version query can install a different callback.
        let Some(send) = environment() else { return };
        let mut message = sys::retro_message_ext {
            msg: text.as_ptr(),
            duration: seconds * 1000,
            priority: 1,
            level,
            target,
            type_: sys::retro_message_type::RETRO_MESSAGE_TYPE_NOTIFICATION,
            progress: -1,
        };
        // SAFETY: the v1 message and its text live through the callback.
        if unsafe {
            send(
                sys::RETRO_ENVIRONMENT_SET_MESSAGE_EXT,
                (&raw mut message).cast(),
            )
        } {
            return;
        }
    }
    let Some(send) = environment() else { return };
    let mut message = sys::retro_message {
        msg: text.as_ptr(),
        frames: seconds * 60,
    };
    // SAFETY: the legacy message and its text live through the callback.
    unsafe {
        send(
            sys::RETRO_ENVIRONMENT_SET_MESSAGE,
            (&raw mut message).cast(),
        )
    };
    if target == sys::retro_message_target::RETRO_MESSAGE_TARGET_ALL {
        warn_text(&format!("Pinch64: {}\n", text.to_string_lossy()));
    }
}

/// One line through the frontend's log interface, if it offered one.
fn warn(log: sys::retro_log_printf_t, message: &CStr) {
    log_line(log, sys::retro_log_level::RETRO_LOG_WARN, message);
}

fn log_line(log: sys::retro_log_printf_t, level: sys::retro_log_level, message: &CStr) {
    if let Some(log) = log {
        // SAFETY: frontend log callback (module contract), given a "%s" format
        // and one NUL-terminated string argument.
        unsafe { log(level, c"%s".as_ptr(), message.as_ptr()) };
    }
}

/// Poll once and sample each port that has a controller.
fn read_pads() -> [Option<RetroPad>; PORTS] {
    let poll = callbacks().input_poll;
    if let Some(poll) = poll {
        // SAFETY: frontend callback (module contract).
        unsafe { poll() };
    }
    std::array::from_fn(|port| {
        CONNECTED[port]
            .load(Ordering::Relaxed)
            .then(|| poll.map_or_else(RetroPad::default, |_| read_pad(port)))
    })
}

/// The mouse's left and right buttons, as the controller's A and B.
const MOUSE_LEFT: u16 = 0x8000;
const MOUSE_RIGHT: u16 = 0x4000;
const _: () = assert!(MOUSE_LEFT | MOUSE_RIGHT == host::MOUSE_BUTTONS);

/// The loaded cartridge's mouse input since the last run, from the
/// frontend's mouse for that port, after this run's poll. libretro's motion
/// is positive downward; the guest's is positive upward.
fn read_mouse() -> Option<host::MouseInput> {
    let port = match frontend().content.as_ref() {
        Some(Content::Cartridge(cartridge)) => cartridge.mouse?,
        _ => return None,
    };
    let input = callbacks().input_state?;
    let read = |id| {
        // SAFETY: frontend callback (module contract), after this run's poll.
        unsafe { input(port as c_uint, sys::RETRO_DEVICE_MOUSE, 0, id) }
    };
    let held = |id, bit| if read(id) != 0 { bit } else { 0 };
    Some(host::MouseInput {
        // The left button is A and the right B.
        buttons: held(sys::RETRO_DEVICE_ID_MOUSE_LEFT, MOUSE_LEFT)
            | held(sys::RETRO_DEVICE_ID_MOUSE_RIGHT, MOUSE_RIGHT),
        x: i32::from(read(sys::RETRO_DEVICE_ID_MOUSE_X)),
        y: -i32::from(read(sys::RETRO_DEVICE_ID_MOUSE_Y)),
    })
}

fn read_pad(port: usize) -> RetroPad {
    let port = port as c_uint;
    let read = |device, index, id| {
        let Some(input) = callbacks().input_state else {
            return 0;
        };
        // SAFETY: frontend callback (module contract), after this run's poll.
        unsafe { input(port, device, index, id) }
    };
    // The voice buttons map to no N64 button; the word picker reads them.
    let buttons = retro::BUTTON_MAP
        .iter()
        .map(|&(id, _, _)| id)
        .chain([retro::VOICE_NEXT, retro::VOICE_SAY])
        .filter(|&id| read(sys::RETRO_DEVICE_JOYPAD, 0, id) != 0)
        .fold(0_u16, |bits, id| bits | (1 << id));
    let analog = |index, id| read(sys::RETRO_DEVICE_ANALOG, index, id);
    RetroPad {
        buttons,
        left_x: analog(
            sys::RETRO_DEVICE_INDEX_ANALOG_LEFT,
            sys::RETRO_DEVICE_ID_ANALOG_X,
        ),
        left_y: analog(
            sys::RETRO_DEVICE_INDEX_ANALOG_LEFT,
            sys::RETRO_DEVICE_ID_ANALOG_Y,
        ),
        right_x: analog(
            sys::RETRO_DEVICE_INDEX_ANALOG_RIGHT,
            sys::RETRO_DEVICE_ID_ANALOG_X,
        ),
        right_y: analog(
            sys::RETRO_DEVICE_INDEX_ANALOG_RIGHT,
            sys::RETRO_DEVICE_ID_ANALOG_Y,
        ),
    }
}

fn negotiate_output(cadence: Option<f64>, rate: Option<(u32, u16)>, growth: Option<(u16, u16)>) {
    // SET_SYSTEM_AV_INFO can tear down both drivers, including queued
    // audio. Finish negotiation before either callback. Cartridges change
    // cadence and direct-load programs change sample rate.
    let timing = cadence.is_some() || rate.is_some();
    let target_rate = rate.or_else(announced_rate);
    if timing
        && let Some(max) = growth
        && announce_av(cadence, target_rate, max)
    {
        return;
    }

    // If the combined proposal failed, retain the previous priority:
    // offer timing alone, then grow at the accepted timing if possible.
    let accepted_timing = timing && announce_av(cadence, target_rate, announced_max());
    let log = callbacks().log;
    if cadence.is_some() && !accepted_timing {
        warn(
            log,
            c"Pinch64: frontend declined the VI field rate change; retaining previous timing\n",
        );
    }
    if let Some(max) = growth {
        // With timing alone accepted, the larger proposal at that timing
        // was already refused. A later oversized frame can retry it.
        if (accepted_timing || !announce_av(None, announced_rate(), max))
            && !REPORTED_SIZE_REFUSAL.swap(true, Ordering::Relaxed)
        {
            warn(log, SIZE_REFUSED);
        }
    }
}

fn submit_audio(batch: &AudioBatch) {
    let mut frames = batch.samples.as_flattened();
    while !frames.is_empty() {
        let Some(audio_batch) = callbacks().audio_batch else {
            break;
        };
        // SAFETY: frontend callback; `frames` holds interleaved stereo i16 pairs.
        let taken = unsafe { audio_batch(frames.as_ptr(), frames.len() / 2) };
        if taken == 0 {
            break;
        }
        // A misbehaving frontend may report more frames than it was given.
        frames = &frames[taken.saturating_mul(2).min(frames.len())..];
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_serialize_size() -> usize {
    match frontend().content.as_ref() {
        Some(Content::Program(session)) => retro::state_size(session),
        Some(Content::Cartridge(cartridge)) => cartridge.state_size,
        None => 0,
    }
}

fn write_and_pad(out: &mut [MaybeUninit<u8>], state: &[u8]) {
    let (used, padding) = out.split_at_mut(state.len());
    used.write_copy_of_slice(state);
    padding.fill(MaybeUninit::new(0));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_serialize(data: *mut c_void, size: usize) -> bool {
    if data.is_null() {
        return false;
    }
    // SAFETY: the frontend passes a writable buffer of `size` bytes (module contract).
    // Writable C storage need not contain initialized bytes on entry.
    let out = unsafe { core::slice::from_raw_parts_mut(data.cast::<MaybeUninit<u8>>(), size) };
    let mut state = frontend();
    let refusal = match state.content.as_mut() {
        Some(Content::Program(session)) => {
            if out.len() < retro::state_size(session) {
                return false;
            }
            write_and_pad(out, &session.save_state());
            return true;
        }
        Some(Content::Cartridge(cartridge)) => match cartridge.save_state(out) {
            Ok(()) => return true,
            Err(refusal) => refusal,
        },
        None => return false,
    };
    drop(state);
    warn_text(&format!("Pinch64: the state was not saved: {refusal}\n"));
    false
}

/// The notice after loading a state from another build. A small RetroArch
/// window can show only the first line.
const OTHER_VERSION: &CStr = c"State from another version\nIf the game goes wrong, reset it.";

/// What the frontend says it loads a state for. Older frontends may decline.
fn state_context(query: unsafe extern "C" fn(c_uint, *mut c_void) -> bool) -> Option<c_uint> {
    let mut context = sys::retro_savestate_context_RETRO_SAVESTATE_CONTEXT_UNKNOWN;
    // SAFETY: no locks held. The frontend can write one context
    // for this call.
    let known = unsafe {
        query(
            sys::RETRO_ENVIRONMENT_GET_SAVESTATE_CONTEXT,
            (&raw mut context).cast(),
        )
    };
    known.then_some(context)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_unserialize(data: *const c_void, size: usize) -> bool {
    if data.is_null() {
        return false;
    }
    // SAFETY: the frontend passes a readable buffer of `size` bytes (module contract).
    let input = unsafe { core::slice::from_raw_parts(data.cast::<u8>(), size) };
    const NORMAL: c_uint = sys::retro_savestate_context_RETRO_SAVESTATE_CONTEXT_NORMAL;
    let environment = environment();
    let context = environment.and_then(state_context);
    // Only ordinary loads affect the player's pending on-screen warning.
    let ordinary = context.is_none_or(|context| context == NORMAL);
    // Netplay and run-ahead need the same machine on both sides, so a load
    // that could be theirs needs this exact build.
    let any_build = context == Some(NORMAL);
    let mut restore_timing = None;
    let result = {
        let mut state = frontend();
        let result = match state.content.as_mut() {
            Some(Content::Program(session)) => session
                .restore_state(input)
                .map(|()| ([None; PORTS], SnapshotBuild::This))
                .map_err(StateRefusal::other),
            Some(Content::Cartridge(cartridge)) => {
                let result = cartridge.load_state(input, any_build);
                if result.is_ok() {
                    if let Some(log) = cartridge.debug_log.as_mut() {
                        log.end_lines();
                    }
                    // The next field may already use the chosen engine again.
                    let running = cartridge.session.engine();
                    if cartridge.restore_log.loaded(ordinary, running) {
                        restore_timing = Some((cartridge.session.requested_engine(), running));
                    }
                } else if ordinary {
                    cartridge.restore_log.ordinary = None;
                }
                result.map(|build| (cartridge.rumble_change(false), build))
            }
            None => return false,
        };
        if let Ok((_, build)) = &result {
            state.invalidate_frames();
            state.reported_halt = false;
            state.refusal_streak = None;
            if ordinary {
                state.state_notice = (*build == SnapshotBuild::Other).then_some(OTHER_VERSION);
            }
        } else {
            state.refused_since_run = true;
        }
        result
    };
    match result {
        Ok((changes, build)) => {
            if build == SnapshotBuild::Other {
                info_text("Pinch64: another version of Pinch64 saved the loaded state\n");
            }
            if let Some((chosen, running)) = restore_timing {
                let action = if ordinary {
                    "loaded state"
                } else {
                    "restored background state"
                };
                info_text(&format!(
                    "Pinch64: {action}, timing {}\n",
                    timing_report(chosen, running)
                ));
            }
            // Copied out: no lock is held while the frontend runs it.
            let rumble = callbacks().rumble;
            set_rumbles(rumble, changes);
            true
        }
        Err(error) => {
            if environment.is_some() && ordinary {
                // A frontend's rewind loads a state before every run
                // while it is held, as an ordinary load. Report a
                // refusal it repeats once, not every frame.
                let mut state = frontend();
                if state.refusal_streak == Some(error.notice) {
                    return false;
                }
                state.refusal_streak = Some(error.notice);
                state.state_notice = Some(error.notice);
            }
            warn_text(&format!(
                "Pinch64: the state was not loaded: {}\n",
                error.detail
            ));
            false
        }
    }
}

/// Remove every cheat entry. Earlier stores stay in guest memory.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_cheat_reset() {
    let mut state = frontend();
    state.cheats.clear();
    state.cheats_checked = false;
    state.install_loaded_cheats();
}

/// Set entry `index` to the GameShark codes in `code`, enabled or not. The
/// codes are checked against the loaded cartridge at once, so the next
/// state saved or loaded binds them; an entry with any unsupported code
/// applies none of them.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_cheat_set(index: c_uint, enabled: bool, code: *const c_char) {
    let code = if code.is_null() {
        String::new()
    } else {
        // SAFETY: a non-null `code` is a NUL-terminated string for this
        // call (libretro API).
        unsafe { CStr::from_ptr(code) }
            .to_string_lossy()
            .into_owned()
    };
    let mut state = frontend();
    state.cheats.insert(
        index,
        CheatEntry {
            enabled,
            code,
            checked: None,
        },
    );
    state.cheats_checked = false;
    state.install_loaded_cheats();
}

impl Frontend {
    /// Install the entries in the loaded cartridge's session, if any, and
    /// keep the refusals of every entry for the next run to report.
    fn install_loaded_cheats(&mut self) {
        if let Some(Content::Cartridge(cartridge)) = self.content.as_mut() {
            let refusals = Self::install_cheats(
                &mut self.cheats,
                &mut self.cheats_checked,
                &mut cartridge.session,
            );
            // Each install checks every entry again, so its refusals
            // replace the earlier ones: a refused entry is reported once
            // per batch the frontend sends.
            self.cheat_refusals = refusals;
        }
    }

    /// Check entries changed since they were last installed against the
    /// cartridge's installed RDRAM, install every enabled entry in index
    /// order as the session's cheats, and return the refusals to report.
    fn install_cheats(
        cheats: &mut std::collections::BTreeMap<c_uint, CheatEntry>,
        checked: &mut bool,
        session: &mut CartridgeSession,
    ) -> Vec<String> {
        let mut refusals = Vec::new();
        if std::mem::replace(checked, true) {
            return refusals;
        }
        {
            let rdram_bytes = if session.hardware().expansion_pak {
                8 << 20
            } else {
                4 << 20
            };
            for (index, entry) in cheats.iter_mut() {
                entry.checked = None;
                if !entry.enabled {
                    continue;
                }
                match host::cheats::Cheats::parse_entry(&entry.code, rdram_bytes) {
                    Ok(codes) => entry.checked = Some(codes),
                    Err(reason) => {
                        // Frontends number only the cheats they send, so
                        // name the code as well.
                        let mut code: String = entry.code.chars().take(60).collect();
                        if code.len() < entry.code.len() {
                            code.push('…');
                        }
                        refusals.push(format!(
                            "Pinch64: cheat {index} ({code:?}) was not applied: {reason}\n"
                        ));
                    }
                }
            }
        }
        let mut active: Option<host::cheats::Cheats> = None;
        for codes in cheats.values().filter_map(|entry| entry.checked.as_ref()) {
            match &mut active {
                Some(active) => active.append(codes),
                None => active = Some(codes.clone()),
            }
        }
        session.set_cheats(active);
        refusals
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_load_game(game: *const sys::retro_game_info) -> bool {
    // SAFETY: a non-null `game` is readable, and its `data` is readable for
    // `size` bytes during this call (module contract).
    let Some(game) = (unsafe { game.as_ref() }) else {
        return false;
    };
    if game.data.is_null() {
        return false;
    }
    // SAFETY: as above.
    let program = unsafe { core::slice::from_raw_parts(game.data.cast::<u8>(), game.size) };
    // SAFETY: a non-null path is a NUL-terminated string readable during this
    // call (module contract).
    let path = (!game.path.is_null()).then(|| unsafe { CStr::from_ptr(game.path) });
    load(program, path, &[], None, None)
}

fn save_board_line(plan: host::LaunchPlan) -> String {
    format!(
        "Pinch64: cartridge save board {}\n",
        plan.save_board_description()
    )
}

/// Load `program`, a cartridge image, a 64DD disk image or a direct-load
/// program, with `game_boys` in the Transfer Paks of controllers 1 onward, or a 64DD with
/// `disk` (its bytes and path) beside the cartridge, or in a SummerCart64
/// with `sd_card` (its bytes and path), for the subsystems, which need a
/// cartridge.
fn load(
    program: &[u8],
    path: Option<&CStr>,
    game_boys: &[&[u8]],
    disk: Option<(&[u8], Option<&CStr>)>,
    sd_card: Option<(&[u8], Option<&CStr>)>,
) -> bool {
    let Some(set_format) = environment() else {
        return false;
    };
    let mut format = sys::retro_pixel_format::RETRO_PIXEL_FORMAT_XRGB8888;
    // SAFETY: frontend callback with a valid `retro_pixel_format`.
    if !unsafe {
        set_format(
            sys::RETRO_ENVIRONMENT_SET_PIXEL_FORMAT,
            (&raw mut format).cast(),
        )
    } {
        return false;
    }
    // Read the option first: the query can replace the environment.
    // The subsystem's Transfer Paks hold their controllers.
    let auto_voice = option(VOICE_UNIT, |v| v == b"auto").unwrap_or(false);
    let auto_mouse = option(MOUSE, |v| v == b"auto").unwrap_or(false);
    let requested_voice_port = voice_unit_port();
    let voice_port = requested_voice_port.filter(|&port| port >= game_boys.len());
    let mouse_port = mouse_port();
    let bio_sensor = bio_sensor_rate();
    let debug_boards = debug_boards();
    // The unit's word picker already uses controller 1's free buttons.
    let gameshark_option = gameshark_button();
    let gameshark = gameshark_option && voice_port.is_none();
    if let Some(current) = environment() {
        describe_inputs(current, voice_port.is_some(), gameshark);
    }
    let mut log = sys::retro_log_callback { log: None };
    let has_log = environment().is_some_and(|current| {
        // SAFETY: frontend callback with a writable `retro_log_callback`.
        unsafe {
            current(
                sys::RETRO_ENVIRONMENT_GET_LOG_INTERFACE,
                (&raw mut log).cast(),
            )
        }
    });
    let logger = log.log.filter(|_| has_log);
    callbacks().log = logger;
    if let Some(port) = requested_voice_port.filter(|_| voice_port.is_none()) {
        warn_text(&format!(
            "Pinch64: controller {} holds a Transfer Pak, so the Voice Recognition Unit is not plugged in\n",
            port + 1
        ));
    }
    if gameshark_option && !gameshark {
        warn_text(
            "Pinch64: the Voice Recognition Unit uses controller 1 Select, so it is not the GameShark button\n",
        );
    }
    // The frontend still owns both buffers. Check their layouts before
    // copying either ROM, even when a dump extension selected this path.
    let cartridge = is_cartridge(path, program);
    let disk_only =
        !cartridge && game_boys.is_empty() && disk.is_none() && disk::is_disk(path, program);
    if cartridge {
        let signature = program.first_chunk().copied().unwrap_or_default();
        if let Err(error) = CartridgeImage::check_layout(signature, program.len()) {
            warn_text(&format!(
                "Pinch64: the cartridge was not loaded: cartridge image: {error}\n"
            ));
            return false;
        }
    } else if !game_boys.is_empty() {
        warn_text("Pinch64: the Transfer Pak needs an N64 cartridge image\n");
        return false;
    } else if disk.is_some() {
        warn_text("Pinch64: a 64DD disk beside a cartridge needs an N64 cartridge image\n");
        return false;
    } else if sd_card.is_some() {
        warn_text("Pinch64: a SummerCart64 SD card needs an N64 cartridge image\n");
        return false;
    }
    let media = match (disk_only, disk) {
        (true, _) => Some((program, path)),
        (false, disk) => disk,
    };
    let saves = media.as_ref().and_then(|_| save_directory());
    let drive = match media
        .map(|(bytes, disk_path)| {
            let media = disk::Media::read(bytes, disk_path, saves.as_deref())?;
            let system = system_directory();
            disk::read_ipl(system.as_deref(), media.first().image())
                .map(|(ipl, ipl_path)| (ipl, ipl_path, media))
        })
        .transpose()
    {
        Ok(drive) => drive,
        Err(error) => {
            warn_text(&format!("Pinch64: the disk was not loaded: {error}\n"));
            return false;
        }
    };
    for warning in drive.iter().flat_map(|(_, _, media)| &media.warnings) {
        disk::report(warning);
    }
    let sd_card = match sd_card
        .map(|(bytes, card_path)| {
            sd_card::SdCard::read(bytes, card_path, save_directory().as_deref())
        })
        .transpose()
    {
        Ok(card) => card.map(|(card, warning)| {
            if let Some(warning) = warning {
                sd_card::report(&warning);
            }
            card
        }),
        Err(error) => {
            warn_text(&format!("Pinch64: the SD card was not loaded: {error}\n"));
            return false;
        }
    };
    let mut game_boy: [Option<GameBoyMemory>; PORTS] = Default::default();
    for (port, bytes) in game_boys.iter().enumerate() {
        match GameBoyMemory::new(bytes) {
            Ok(memory) => game_boy[port] = Some(memory),
            Err(error) => {
                warn_text(&format!(
                    "Pinch64: the Game Boy cartridge for controller {} was not loaded: {error}\n",
                    port + 1
                ));
                return false;
            }
        }
    }
    let mut rumble = sys::retro_rumble_interface {
        set_rumble_state: None,
    };
    let offered = environment().is_some_and(|current| {
        // SAFETY: frontend callback with a writable `retro_rumble_interface`.
        unsafe {
            current(
                sys::RETRO_ENVIRONMENT_GET_RUMBLE_INTERFACE,
                (&raw mut rumble).cast(),
            )
        }
    });
    callbacks().rumble = rumble.set_rumble_state.filter(|_| offered);
    let mut resolved_paks = None;
    let missing_expansion;
    let mut save_board_report = None;
    let content = if cartridge || disk_only {
        let requests = std::array::from_fn(PakRequest::current);
        let requested = option(EXPANSION_PAK, |value| match value {
            b"enabled" => Some(true),
            b"disabled" => Some(false),
            _ => None,
        })
        .flatten();
        let image = if cartridge {
            match CartridgeImage::from_bytes(program.to_vec()) {
                Ok(image) => Some(image),
                Err(error) => {
                    warn_text(&format!(
                        "Pinch64: the cartridge was not loaded: cartridge image: {error}\n"
                    ));
                    return false;
                }
            }
        } else {
            None
        };
        // The cartridge names the game, or else the disk.
        let identity = match (&image, &drive) {
            (Some(image), _) => image.sha256(),
            (None, Some((_, _, media))) => media.names().image().sha256(),
            (None, None) => unreachable!("a disk-only load has a disk"),
        };
        let mut auto_pak_game = image
            .as_ref()
            .map_or_else(Default::default, host::AutoPakGame::from);
        auto_pak_game.sha256 = identity;
        // A 64DD game can save on its disk.
        auto_pak_game.has_save |= drive.is_some();
        let mut choice = PakRequest::resolve(requests, auto_pak_game);
        for (choice, game_boy) in choice.iter_mut().zip(&game_boy) {
            if game_boy.is_some() {
                *choice = PakChoice::Transfer;
            }
        }
        // The Bio Sensor takes controller 1's Pak slot, unless the
        // Transfer Pak subsystem holds it.
        let bio_sensor = bio_sensor.filter(|_| {
            if game_boy[0].is_some() {
                warn_text("Pinch64: controller 1 holds the Transfer Pak, so the Bio Sensor is not inserted\n");
            }
            game_boy[0].is_none()
        });
        if let Some(rate) = bio_sensor {
            choice[0] = PakChoice::Bio(rate);
        }
        // Explicit device and Pak options, mounted media and the GameShark
        // button retain ownership. Missing options retain legacy behavior.
        let mut voice_port = voice_port;
        let mut mouse_port = mouse_port;
        let available = std::array::from_fn(|p| {
            !ASSIGNED[p].load(Ordering::Relaxed)
                && matches!(requests[p], PakRequest::Auto)
                && (choice[p] == PakChoice::Empty || p != 0 && choice[p] == PakChoice::Rumble)
                && voice_port != Some(p)
                && mouse_port != Some(p)
        });
        if drive.is_none() {
            match host::AutoPak::special_device(auto_pak_game, available) {
                Some((port, host::SpecialDevice::RequiredVoice)) if auto_voice && !gameshark => {
                    voice_port = Some(port);
                    if let Some(current) = environment() {
                        describe_inputs(current, true, false);
                    }
                }
                Some((port, host::SpecialDevice::OptionalMouse)) if auto_mouse => {
                    mouse_port = Some(port);
                }
                _ => {}
            }
        }
        // The Voice Recognition Unit takes its port's controller and Pak.
        if let Some(port) = voice_port {
            choice[port] = PakChoice::Empty;
        }
        // So does the mouse, unless the unit or the Transfer Pak is there.
        let mouse_port = mouse_port.filter(|&port| {
            let taken = if voice_port == Some(port) {
                Some("the Voice Recognition Unit")
            } else if game_boy[port].is_some() {
                Some("the Transfer Pak")
            } else if port == 0 && bio_sensor.is_some() {
                Some("the Bio Sensor")
            } else {
                None
            };
            if let Some(taken) = taken {
                warn_text(&format!(
                    "Pinch64: controller {} holds {taken}, so the N64 Mouse is not plugged in\n",
                    port + 1
                ));
            }
            taken.is_none()
        });
        if let Some(port) = mouse_port {
            choice[port] = PakChoice::Empty;
        }
        resolved_paks = Some((requests, choice));
        // Match the initial save RAM so a new card needs no second boot.
        let accessory = match choice[0] {
            PakChoice::Memory => Some(Accessory::ControllerPak(fresh_card(0))),
            PakChoice::Rumble => Some(Accessory::RumblePak),
            PakChoice::Empty => None,
            // A new cartridge until the frontend loads its save.
            PakChoice::Transfer => game_boy[0]
                .as_ref()
                .map(|game_boy| Accessory::TransferPak(Some(game_boy.mount()))),
            PakChoice::EmptyTransfer => Some(Accessory::TransferPak(None)),
            PakChoice::Bio(beats_per_minute) => Some(Accessory::BioSensor { beats_per_minute }),
        };
        let buffer_homebrew_eeprom = option(HOMEBREW_EEPROM, |v| v == b"buffered").unwrap_or(false);
        let plan = image
            .as_ref()
            .map(|image| LaunchHardware::for_play(image, requested, buffer_homebrew_eeprom));
        // Defer the board report and conflict notice until the frontend
        // can query the loaded content from the callback.
        missing_expansion =
            plan.is_some_and(|plan| plan.expansion_use.required() && !plan.hardware.expansion_pak);
        if logger.is_some() {
            if let Some(plan) = plan {
                info_text(&format!(
                    "Pinch64: {}, television {}\n",
                    plan.memory_description(),
                    plan.television_description()
                ));
                save_board_report = Some(save_board_line(plan));
            }
            if let Some((ipl, ipl_path, media)) = &drive {
                let disk = media.first();
                info_text(&format!(
                    "Pinch64: 64DD IPL {} ({}), disk {} of type {}, {} written blocks restored\n",
                    ipl_path.display(),
                    String::from_utf8_lossy(&ipl.game_code()),
                    disk.label(),
                    disk.image().disk_type(),
                    disk.writes().len()
                ));
            }
        }
        // Retail 64DD consoles shipped with the Expansion Pak.
        let mut hardware = plan.map_or(
            LaunchHardware {
                console: Default::default(),
                expansion_pak: requested.unwrap_or(true),
                is_viewer: false,
                eeprom_mode: pinch64_core::EepromMode::Timed,
            },
            |plan| plan.hardware,
        );
        // The debug boards need a cartridge, and the IS-Viewer a free window.
        if debug_boards && image.is_none() {
            info_text("Pinch64: no debug boards for a disk loaded alone, which has no cartridge\n");
        }
        let debug_boards = debug_boards && image.is_some();
        hardware.is_viewer = debug_boards
            && image
                .as_ref()
                .is_some_and(CartridgeImage::leaves_is_viewer_window);
        let (drive_ipl, media) = drive.map(|(ipl, _, media)| (ipl, media)).unzip();
        let inserted = media.as_ref().map(|media| media.first().image().clone());
        let booted = match (image, drive_ipl) {
            (Some(image), None) => CartridgeSession::boot_image(image, None, hardware, accessory),
            (Some(image), Some(ipl)) => CartridgeSession::boot_image_with_disk_drive(
                image, None, hardware, accessory, ipl, inserted,
            ),
            (None, Some(ipl)) => {
                CartridgeSession::boot_disk_drive(ipl, inserted, hardware, accessory)
            }
            (None, None) => unreachable!("a disk-only load has a disk"),
        };
        let what = if cartridge { "cartridge" } else { "disk" };
        booted
            .map(|mut session| {
                if debug_boards || sd_card.is_some() {
                    session
                        .attach_sd_card(sd_card.as_ref().map(|card| card.image().clone()))
                        .expect("a cartridge session that has not run takes one board");
                }
                if let Some(card) = &sd_card {
                    assert!(
                        session.resume_sd_card_writes(card.saved().clone()),
                        "a booted board holds the card its saved writes were read for"
                    );
                    info_text(&format!(
                        "Pinch64: SummerCart64 with an SD card of {} sectors, {} written sectors restored{}\n",
                        card.image().sectors(),
                        card.saved().len(),
                        if card.saves() {
                            ""
                        } else {
                            "; its writes are not saved"
                        }
                    ));
                }
                if debug_boards {
                    let slot = if sd_card.is_some() { "SD card" } else { "empty SD slot" };
                    info_text(&if hardware.is_viewer {
                        format!("Pinch64: IS-Viewer 64 and SummerCart64 ({slot}) attached; their text goes to the log\n")
                    } else {
                        format!("Pinch64: SummerCart64 ({slot}) attached; its USB text goes to the log. The ROM covers the IS-Viewer 64 window\n")
                    });
                }
                // The disk goes in as the guest left it in an earlier session.
                if let Some(media) = &media {
                    assert!(
                        session.resume_disk_writes(media.first().writes().clone()),
                        "a booted drive holds the disk its saved writes were read for"
                    );
                }
                session.set_engine(engine());
                // A frontend can persist the old default of "disabled" without
                // the player ever choosing it. Require an explicit opt-in before
                // a state load can replace progress, even on an upgrade.
                let protect_saves =
                    option(PROTECT_SAVES, |v| v != b"allow rollback").unwrap_or(true);
                let mut cartridge =
                    Box::new(Cartridge::new(session, choice, game_boy, protect_saves));
                if debug_boards {
                    cartridge.debug_log = Some(debug_log::DebugLog::new());
                }
                cartridge.sd_card = sd_card;
                if let Some(rate) = bio_sensor {
                    cartridge.bio_sensor = Some(rate);
                    info_text(&format!(
                        "Pinch64: Bio Sensor in controller 1 at {rate} beats per minute\n"
                    ));
                }
                if let Some(media) = media {
                    cartridge.disks = Some(disk::Disks::new(media, saves));
                    cartridge.measure_state();
                }
                if let Some(port) = voice_port {
                    assert!(
                        cartridge.attach_voice(port),
                        "a booted cartridge that has not run takes the unit in an empty port"
                    );
                    info_text(&format!(
                        "Pinch64: Voice Recognition Unit in controller {}\n",
                        port + 1
                    ));
                }
                if let Some(port) = mouse_port {
                    assert!(
                        cartridge.attach_mouse(port),
                        "a booted cartridge that has not run takes the mouse in an empty port"
                    );
                    info_text(&format!("Pinch64: N64 Mouse in controller {}\n", port + 1));
                }
                cartridge.gameshark = gameshark;
                cartridge.stick_deadzone = StickDeadZone::current();
                cartridge.auto_pak_game = auto_pak_game;
                cartridge.select_auto_cards(requests, choice);
                // With the frontend's Vulkan context, the renderer arrives
                // at its context reset.
                if !request_hardware_context(&mut cartridge)
                    && let Some(report) = prepare_renderer(&mut cartridge)
                {
                    warn_text(&report);
                }
                Content::Cartridge(cartridge)
            })
            .map_err(|error| format!("the {what} was not loaded: {error}"))
    } else {
        missing_expansion = false;
        Session::load(program)
            .map(|session| Content::Program(Box::new(session)))
            .map_err(|error| format!("the program was not loaded: {error}"))
    };
    match content {
        Ok(content) => {
            // Direct-load programs pass guest PCM unresampled, announcing its
            // rate once audio arrives; cartridges use one fixed rate.
            let drive_attached =
                matches!(&content, Content::Cartridge(cart) if cart.disks.is_some());
            let (television, rate, extended_sram, cartridge_options) = match &content {
                Content::Cartridge(cart) => (
                    cart.session.machine().television(),
                    Some(CARTRIDGE_SAMPLE_RATE),
                    cart.save_memory.has_extended_sram(),
                    Some((
                        cart.stick_deadzone,
                        cart.protect_saves,
                        cart.session.requested_engine(),
                        cart.session.engine(),
                    )),
                ),
                Content::Program(_) => (pinch64_core::Television::Ntsc, None, false, None),
            };
            let mut state = frontend();
            // Libretro has only two region classes. PAL-M belongs to
            // the 60 Hz class. Estimate with SDK MPAL LAN1 until the
            // guest supplies ten steady fields (one leap per field).
            let initial = if television == pinch64_core::Television::Mpal {
                (5.0 * f64::from(television.clock_hz())
                    / (5.0 * 262.0 * 3090.0 + 3097.0 + 4.0 * 3098.0))
                    .to_bits()
            } else {
                0
            };
            ANNOUNCED_FPS.store(initial, Ordering::Relaxed);
            ANNOUNCED_PAL.store(
                television == pinch64_core::Television::Pal,
                Ordering::Relaxed,
            );
            // Avoid a driver restart just to accommodate the first interlaced
            // PAL field. Direct-load programs keep their original envelope.
            let max = (cfg!(feature = "rdp") && matches!(content, Content::Cartridge(_)))
                .then_some((MAX_WIDTH as u16, CARTRIDGE_MAX_HEIGHT));
            state.content = Some(content);
            state.cheats_checked = false;
            state.install_loaded_cheats();
            state.state_notice = None;
            state.refusal_streak = None;
            state.refused_since_run = false;
            state.reported_audio_gap = false;
            state.reported_eeprom_busy = false;
            state.reported_halt = false;
            state.release_frames();
            announce_rate(rate);
            announce_max(max);
            REPORTED_SIZE_REFUSAL.store(false, Ordering::Relaxed);
            drop(state);
            if let Some((requests, choices)) = resolved_paks {
                PakRequest::report(requests, choices, [false; PORTS]);
            }
            if let Some(report) = save_board_report {
                info_text(&report);
            }
            if let Some((stick_deadzone, protect_saves, engine, running)) = cartridge_options {
                stick_deadzone.report();
                info_text(if protect_saves {
                    "Pinch64: state loads protect saves\n"
                } else {
                    "Pinch64: state loads can roll back saves\n"
                });
                let description = match engine {
                    Engine::Exact => "accurate engine",
                    Engine::Fast => "fast engine, which takes over once the game's code runs",
                };
                info_text(&format!(
                    "Pinch64: {description}. Timing {}\n",
                    timing_report(engine, running)
                ));
            }
            // Both the launch logs and the warning can replace or clear
            // the environment. Never call a retired frontend callback.
            if let Some(current) = environment() {
                offer_disk_control(current, drive_attached);
            }
            if let Some(current) = environment() {
                warn_launch(current, extended_sram, missing_expansion);
            }
            if logger.is_some()
                && let Some(current) = environment()
            {
                pacing::start(current);
            }
            true
        }
        Err(error) => {
            warn_text(&format!("Pinch64: {error}\n"));
            false
        }
    }
}

/// The frontend's system directory, where the player keeps firmware.
fn system_directory() -> Option<std::path::PathBuf> {
    frontend_directory(sys::RETRO_ENVIRONMENT_GET_SYSTEM_DIRECTORY)
}

/// The frontend's save directory, where the player's saves are kept.
fn save_directory() -> Option<std::path::PathBuf> {
    frontend_directory(sys::RETRO_ENVIRONMENT_GET_SAVE_DIRECTORY)
}

/// The directory a `GET_*_DIRECTORY` environment `command` returns.
fn frontend_directory(command: c_uint) -> Option<std::path::PathBuf> {
    let current = environment()?;
    let mut directory: *const c_char = core::ptr::null();
    // SAFETY: frontend callback with writable `const char *` storage; a
    // non-null result is a NUL-terminated path readable during this call.
    unsafe {
        if !current(command, (&raw mut directory).cast()) || directory.is_null() {
            return None;
        }
        Some(disk::path_of(CStr::from_ptr(directory)))
    }
}

/// Offer disk control, or withdraw it so a frontend shows no disk list for
/// content without a 64DD. The core offers it before any content, for a
/// playlist's first disk, and again after loading content with a drive.
fn offer_disk_control(environment: unsafe extern "C" fn(c_uint, *mut c_void) -> bool, offer: bool) {
    let interface = if offer {
        (&raw const disk::DISK_CONTROL).cast_mut().cast()
    } else {
        core::ptr::null_mut()
    };
    // SAFETY: frontend callback with a static `retro_disk_control_ext_callback`
    // the frontend only reads, or null to deregister. No lock is held.
    unsafe {
        environment(
            sys::RETRO_ENVIRONMENT_SET_DISK_CONTROL_EXT_INTERFACE,
            interface,
        )
    };
}

/// `voice`: whether controller 1's free buttons drive the word picker.
fn describe_inputs(
    environment: unsafe extern "C" fn(c_uint, *mut c_void) -> bool,
    voice: bool,
    gameshark: bool,
) {
    let joypad = retro::BUTTON_MAP
        .into_iter()
        .map(|(id, _, name)| (sys::RETRO_DEVICE_JOYPAD, 0, id, name));
    let analog = [
        (
            sys::RETRO_DEVICE_INDEX_ANALOG_LEFT,
            sys::RETRO_DEVICE_ID_ANALOG_X,
            c"Stick X",
        ),
        (
            sys::RETRO_DEVICE_INDEX_ANALOG_LEFT,
            sys::RETRO_DEVICE_ID_ANALOG_Y,
            c"Stick Y",
        ),
        (
            sys::RETRO_DEVICE_INDEX_ANALOG_RIGHT,
            sys::RETRO_DEVICE_ID_ANALOG_X,
            c"C Buttons X",
        ),
        (
            sys::RETRO_DEVICE_INDEX_ANALOG_RIGHT,
            sys::RETRO_DEVICE_ID_ANALOG_Y,
            c"C Buttons Y",
        ),
    ]
    .map(|(index, id, name)| (sys::RETRO_DEVICE_ANALOG, index, id, name));
    let inputs: Vec<_> = joypad.chain(analog).collect();
    // With a Voice Recognition Unit, controller 1's free buttons drive the
    // word picker.
    let voice = voice.then_some([
        (retro::VOICE_NEXT, c"Voice word: next"),
        (retro::VOICE_SAY, c"Voice word: say"),
    ]);
    let gameshark = gameshark.then_some((retro::GAMESHARK, c"GameShark button"));
    let mut descriptors: Vec<sys::retro_input_descriptor> = (0..PORTS as c_uint)
        .flat_map(|port| {
            inputs.iter().map(
                move |&(device, index, id, name)| sys::retro_input_descriptor {
                    port,
                    device,
                    index,
                    id,
                    description: name.as_ptr(),
                },
            )
        })
        .chain(
            voice
                .into_iter()
                .flatten()
                .chain(gameshark)
                .map(|(id, name)| sys::retro_input_descriptor {
                    port: 0,
                    device: sys::RETRO_DEVICE_JOYPAD,
                    index: 0,
                    id,
                    description: name.as_ptr(),
                }),
        )
        .collect();
    descriptors.push(sys::retro_input_descriptor {
        port: 0,
        device: 0,
        index: 0,
        id: 0,
        description: core::ptr::null(),
    });
    // SAFETY: frontend callback with a null-terminated descriptor array whose
    // strings are static. The frontend copies the array during the call.
    unsafe {
        environment(
            sys::RETRO_ENVIRONMENT_SET_INPUT_DESCRIPTORS,
            descriptors.as_mut_ptr().cast(),
        )
    };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_load_game_special(
    kind: c_uint,
    info: *const sys::retro_game_info,
    count: usize,
) -> bool {
    let expected = match kind {
        TRANSFER_PAK_SUBSYSTEM | DISK_DRIVE_SUBSYSTEM | SD_CARD_SUBSYSTEM => 2,
        _ => match kind.checked_sub(TRANSFER_PAKS_BASE) {
            Some(paks @ 2..=4) => paks as usize + 1,
            _ => return false,
        },
    };
    if count != expected || info.is_null() {
        return false;
    }
    // SAFETY: `info` holds `count` readable entries during this call, each
    // `data` readable for `size` bytes and each non-null path NUL-terminated
    // (module contract).
    let entries = unsafe { core::slice::from_raw_parts(info, count) };
    if entries.iter().any(|entry| entry.data.is_null()) {
        return false;
    }
    // SAFETY: as above.
    let contents: Vec<(&[u8], Option<&CStr>)> = entries
        .iter()
        .map(|entry| unsafe {
            (
                core::slice::from_raw_parts(entry.data.cast::<u8>(), entry.size),
                (!entry.path.is_null()).then(|| CStr::from_ptr(entry.path)),
            )
        })
        .collect();
    let [(program, path), (bytes, second_path), ..] = contents[..] else {
        return false;
    };
    // Frontends name each Game Boy save after its ROM's file name, so two
    // cartridges with one name would overwrite each other's save.
    if kind != DISK_DRIVE_SUBSYSTEM && kind != SD_CARD_SUBSYSTEM {
        let mut names = Vec::new();
        for (_, path) in &contents[1..] {
            // RetroArch's save name: the part after the last folder or
            // archive separator, without its last extension.
            let Some(path) = path else { continue };
            let bytes = path.to_bytes();
            let base = bytes
                .rsplit(|&byte| matches!(byte, b'/' | b'\\' | b'#'))
                .next()
                .unwrap_or(bytes);
            let name = match base.iter().rposition(|&byte| byte == b'.') {
                Some(dot) if dot > 0 => &base[..dot],
                _ => base,
            };
            if name.is_empty() {
                continue;
            }
            if names.contains(&name) {
                warn_text(
                    "Pinch64: two Game Boy cartridges share a file name, so their saves would overwrite each other\n",
                );
                return false;
            }
            names.push(name);
        }
    }
    match kind {
        DISK_DRIVE_SUBSYSTEM => load(program, path, &[], Some((bytes, second_path)), None),
        SD_CARD_SUBSYSTEM => load(program, path, &[], None, Some((bytes, second_path))),
        _ => {
            let game_boys: Vec<&[u8]> = contents[1..].iter().map(|(bytes, _)| *bytes).collect();
            load(program, path, &game_boys, None, None)
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_unload_game() {
    pacing::stop();
    save_disk_writes(false);
    let vibrating = {
        let mut state = frontend();
        let vibrating = unload(&mut state);
        announce_rate(None);
        announce_max(None);
        state.release_frames();
        vibrating
    };
    // Copied out first: the guard must not live across the callback.
    let rumble = callbacks().rumble;
    set_rumbles(rumble, vibrating);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_get_region() -> c_uint {
    if ANNOUNCED_PAL.load(Ordering::Relaxed) {
        sys::RETRO_REGION_PAL
    } else {
        sys::RETRO_REGION_NTSC
    }
}

/// A cartridge's save memory as `RETRO_MEMORY_SAVE_RAM`, a cartridge clock's
/// file as `RETRO_MEMORY_RTC` and under the Transfer Pak subsystem the Game
/// Boy save as [`GAME_BOY_SAVE_MEMORY`], which the frontend persists, and
/// RDRAM as `RETRO_MEMORY_SYSTEM_RAM` (see [`SystemMemory`]); no other
/// memory is exposed. Each address stays fixed until the content is unloaded
/// (see [`SaveMemory`]).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_get_memory_data(id: c_uint) -> *mut c_void {
    match frontend().content.as_mut() {
        Some(Content::Cartridge(cartridge)) if id == sys::RETRO_MEMORY_SAVE_RAM => {
            cartridge.save_memory.as_ptr().cast()
        }
        Some(Content::Cartridge(cartridge)) if id == sys::RETRO_MEMORY_RTC => cartridge
            .clock
            .as_mut()
            .map_or(core::ptr::null_mut(), |clock| clock.0.as_ptr().cast()),
        Some(Content::Cartridge(cartridge)) if id == sys::RETRO_MEMORY_SYSTEM_RAM => {
            let Cartridge {
                system_memory,
                session,
                ..
            } = &mut **cartridge;
            system_memory
                .get_or_insert_with(|| {
                    #[cfg(feature = "rdp")]
                    session.finish_drawing();
                    SystemMemory::new(session.machine())
                })
                .0
                .as_ptr()
                .cast()
        }
        Some(Content::Cartridge(cartridge)) if let Some(port) = game_boy_save_port(id) => cartridge
            .game_boy[port]
            .as_mut()
            .filter(|game_boy| !game_boy.memory.is_empty())
            .map_or(core::ptr::null_mut(), |game_boy| {
                game_boy.memory.as_ptr().cast()
            }),
        _ => core::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn retro_get_memory_size(id: c_uint) -> usize {
    match frontend().content.as_ref() {
        Some(Content::Cartridge(cartridge)) if id == sys::RETRO_MEMORY_SAVE_RAM => {
            cartridge.save_memory.len()
        }
        Some(Content::Cartridge(cartridge)) if id == sys::RETRO_MEMORY_RTC => {
            cartridge.clock.as_ref().map_or(0, |clock| clock.0.len())
        }
        Some(Content::Cartridge(_)) if id == sys::RETRO_MEMORY_SYSTEM_RAM => SystemMemory::BYTES,
        Some(Content::Cartridge(cartridge)) if let Some(port) = game_boy_save_port(id) => cartridge
            .game_boy[port]
            .as_ref()
            .map_or(0, |game_boy| game_boy.memory.len()),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {

    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc;
    use std::time::Duration;

    /// What `engine_environment` answers for the engine option.
    static ENGINE_VALUE: Mutex<Option<&'static CStr>> = Mutex::new(None);

    unsafe extern "C" fn engine_environment(command: c_uint, data: *mut c_void) -> bool {
        if command != sys::RETRO_ENVIRONMENT_GET_VARIABLE {
            return false;
        }
        // SAFETY: the core passes a `retro_variable` with a valid key.
        let variable = unsafe { &mut *data.cast::<sys::retro_variable>() };
        // SAFETY: as above.
        assert_eq!(unsafe { CStr::from_ptr(variable.key) }, ENGINE);
        let value = *ENGINE_VALUE.lock().unwrap();
        variable.value = value.map_or(core::ptr::null(), CStr::as_ptr);
        value.is_some()
    }

    #[test]
    fn only_accurate_leaves_the_fast_engine_where_it_is_offered() {
        use pinch64_core::Engine::{Exact, Fast};
        let _instance = INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: the instance lock serializes access to the frontend.
        unsafe { retro_set_environment(Some(engine_environment)) };
        let default = if FAST_ENGINE { Fast } else { Exact };
        for (value, expected) in [
            (None, default),
            (Some(c""), default),
            (Some(c"Accurate"), default),
            (Some(c"fast"), default),
            (Some(c"accurate"), Exact),
        ] {
            *ENGINE_VALUE.lock().unwrap() = value;
            assert_eq!(engine(), expected, "{value:?}");
        }
        // SAFETY: as above.
        unsafe { retro_set_environment(Some(plain_environment)) };
    }

    #[test]
    fn the_log_names_the_timing_that_runs_the_game() {
        use pinch64_core::Engine::{Exact, Fast};
        assert_eq!(timing_report(Exact, Exact), "exact v1");
        assert_eq!(
            timing_report(Fast, Exact),
            "fast v8 requested, exact v1 active"
        );
        assert_eq!(timing_report(Fast, Fast), "fast v8");
        // A state of the other engine, before the next run.
        assert_eq!(
            timing_report(Exact, Fast),
            "exact v1 requested, fast v8 active"
        );
    }

    #[test]
    fn rewind_and_background_restores_report_timing_changes_separately() {
        use Engine::{Exact, Fast};
        let mut log = RestoreLog::default();
        assert!(log.loaded(false, Fast));
        assert!(log.loaded(true, Fast));
        log.ran();
        assert!(!log.loaded(true, Fast));
        assert!(log.loaded(false, Exact));
        assert!(!log.loaded(true, Fast));
        assert!(log.loaded(true, Exact));
        assert!(log.loaded(true, Fast));
        log.ran();
        log.ran();
        assert!(!log.loaded(false, Exact));
        assert!(log.loaded(true, Fast));
    }

    #[test]
    fn the_frontend_log_reports_states_saved_before_and_after_boot() {
        static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

        unsafe extern "C" fn record(
            level: sys::retro_log_level,
            fmt: *const c_char,
            mut args: ...
        ) {
            // SAFETY: the logger receives a live format string. For "%s"
            // the first argument is a NUL-terminated string for this call.
            if level == sys::retro_log_level::RETRO_LOG_INFO
                && unsafe { CStr::from_ptr(fmt) } == c"%s"
            {
                // SAFETY: log_line passes the message pointer for "%s".
                let line = unsafe { CStr::from_ptr(args.next_arg::<*const c_char>()) };
                // A re-entrant frontend needs both locks available.
                if FRONTEND.try_lock().is_ok() && CALLBACKS.try_lock().is_ok() {
                    LINES
                        .lock()
                        .unwrap()
                        .push(line.to_string_lossy().into_owned());
                }
            }
        }

        unsafe extern "C" fn with_log(cmd: c_uint, data: *mut c_void) -> bool {
            if cmd == sys::RETRO_ENVIRONMENT_GET_LOG_INTERFACE {
                // SAFETY: the query supplies a writable callback struct.
                unsafe { (*data.cast::<sys::retro_log_callback>()).log = Some(record) };
                return true;
            }
            // SAFETY: forward the same libretro query.
            unsafe { plain_environment(cmd, data) }
        }

        let _instance = INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
        let mut image =
            include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
        // A two-word loop reaches the point where Fast can take over.
        image[0x10..0x14].copy_from_slice(&8u32.to_be_bytes());
        image.extend([0x1000_ffff, 0].into_iter().flat_map(u32::to_be_bytes));
        let game = sys::retro_game_info {
            path: c"probe.z64".as_ptr(),
            data: image.as_ptr().cast(),
            size: image.len(),
            meta: core::ptr::null(),
        };
        LINES.lock().unwrap().clear();
        let mut counts = Vec::new();
        // SAFETY: one frontend, live callbacks and buffers, calls in ABI order.
        unsafe {
            retro_set_environment(Some(with_log));
            retro_init();
            assert!(retro_load_game(&raw const game));
            let mut state = vec![0; retro_serialize_size()];
            assert!(retro_serialize(state.as_mut_ptr().cast(), state.len()));
            let mut load = |size| {
                let ok = retro_unserialize(state.as_ptr().cast(), size);
                let lines = LINES.lock().unwrap();
                counts.push(lines.iter().filter(|s| s.contains("loaded state")).count());
                ok
            };
            assert!(load(state.len()));
            assert!(load(state.len()));
            assert!(!load(1));
            assert!(load(state.len()));
            retro_reset();
            assert!(load(state.len()));

            // Load the state of the running game into a freshly reset machine.
            retro_run();
            assert!(retro_serialize(state.as_mut_ptr().cast(), state.len()));
            retro_reset();
            assert!(retro_unserialize(state.as_ptr().cast(), state.len()));
            retro_unload_game();
            retro_deinit();
        }
        // The first restore, retry and load after reset must each report.
        // The repeat and refusal add no success message.
        let expected = if FAST_ENGINE {
            "fast v8 requested, exact v1 active"
        } else {
            "exact v1"
        };
        let lines = std::mem::take(&mut *LINES.lock().unwrap());
        assert!(
            lines
                .iter()
                .any(|s| s.contains("engine") && s.contains(expected)),
            "{lines:?}"
        );
        let loads: Vec<_> = lines
            .iter()
            .filter(|s| s.contains("loaded state"))
            .collect();
        assert_eq!(counts, [1, 1, 1, 2, 3], "{lines:?}");
        let before = format!("Pinch64: loaded state, timing {expected}\n");
        let running = if FAST_ENGINE { "fast v8" } else { "exact v1" };
        let after = format!("Pinch64: loaded state, timing {running}\n");
        assert_eq!(loads, [&before, &before, &before, &after]);
    }

    fn saving_game(sha256: [u8; 32]) -> host::AutoPakGame {
        host::AutoPakGame {
            sha256,
            has_save: true,
            uses_rumble: false,
            pak_extras: false,
        }
    }

    #[test]
    fn auto_resolves_each_port_without_replacing_manual_choices() {
        use PakChoice::{Empty, Memory, Rumble};
        use PakRequest::{Auto, Manual};
        let digest = "b1b8475b0b3d7ee0f9f554f1818305d347ebb0e5453918c0801d7788bf7b1185";
        let sha256 =
            std::array::from_fn(|i| u8::from_str_radix(&digest[i * 2..i * 2 + 2], 16).unwrap());
        let requests = [Manual(Memory), Auto, Manual(Empty), Auto];
        assert_eq!(
            PakRequest::resolve(requests, saving_game(sha256)),
            [Memory, Rumble, Empty, Rumble]
        );
        assert_eq!(
            PakRequest::resolve(requests, saving_game([0; 32])),
            [Memory, Empty, Empty, Empty]
        );
    }

    #[test]
    fn auto_gives_an_unlisted_game_the_paks_it_can_use() {
        use PakChoice::{Empty, Memory, Rumble};
        use PakRequest::{Auto, Manual};
        let rumble = host::AutoPakGame {
            uses_rumble: true,
            ..saving_game([0; 32])
        };
        let extras = host::AutoPakGame {
            pak_extras: true,
            ..saving_game([0; 32])
        };
        let games = [
            (host::AutoPakGame::default(), Memory, Empty),
            (saving_game([0; 32]), Empty, Empty),
            (extras, Memory, Empty),
            (rumble, Rumble, Rumble),
        ];
        for (game, automatic, others) in games {
            assert_eq!(
                PakRequest::resolve([Auto; PORTS], game),
                [automatic, others, others, others]
            );
            for choice in [Empty, Memory, Rumble] {
                assert_eq!(
                    PakRequest::resolve([Manual(choice), Auto, Auto, Auto], game),
                    [choice, others, others, others]
                );
            }
        }
    }

    #[test]
    fn freedoom_save_card_only_uses_auto_port_one() {
        use PakChoice::{Empty, Memory, Rumble};
        use PakRequest::{Auto, Manual};
        let digest = "0c8036b2176228e8a9fdfced918799b073c755ab5aa76b93dd056245c1c36fbe";
        let mut sha256 =
            std::array::from_fn(|i| u8::from_str_radix(&digest[i * 2..i * 2 + 2], 16).unwrap());
        assert_eq!(
            PakRequest::resolve([Auto; PORTS], saving_game(sha256)),
            [Memory, Empty, Empty, Empty]
        );
        for choice in [Empty, Rumble] {
            assert_eq!(
                PakRequest::resolve(
                    [Manual(choice), Auto, Manual(Memory), Auto],
                    saving_game(sha256)
                ),
                [choice, Empty, Memory, Empty]
            );
        }
        sha256[31] ^= 1;
        assert_eq!(
            PakRequest::resolve([Auto; PORTS], saving_game(sha256)),
            [Empty; PORTS]
        );
    }

    #[test]
    fn the_legacy_card_only_inherits_verified_save_card_guards() {
        use PakChoice::{Empty, Memory};
        use PakRequest::Manual;
        let digest = "0c8036b2176228e8a9fdfced918799b073c755ab5aa76b93dd056245c1c36fbe";
        let mut sha256 =
            std::array::from_fn(|i| u8::from_str_radix(&digest[i * 2..i * 2 + 2], 16).unwrap());
        let _instance = INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: the instance lock serializes access to the frontend.
        unsafe { retro_set_environment(Some(plain_environment)) };
        let legacy = std::array::from_fn(PakRequest::current);
        assert_eq!(
            PakRequest::resolve(legacy, saving_game(sha256)),
            [Memory, Empty, Empty, Empty]
        );
        assert!(legacy[0].protects_card(sha256));
        assert!(!Manual(Memory).protects_card(sha256));
        sha256[31] ^= 1;
        assert_eq!(
            PakRequest::resolve(legacy, saving_game(sha256)),
            [Memory, Empty, Empty, Empty]
        );
        assert!(!legacy[0].protects_card(sha256));
    }

    #[test]
    fn doom_64_guards_a_malformed_note_on_boot_and_restore() {
        use PakChoice::{Empty, Memory, Rumble};
        use PakRequest::{Auto, LegacyMemory, Manual};
        let hex = "d3404a7e8ca9d20ba034651932e67aa90c6c475c5f4738f222cd1e3056df935f";
        let digest =
            std::array::from_fn(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap());
        for request in [Auto, LegacyMemory] {
            assert_eq!(
                PakRequest::resolve(
                    [request, Auto, Auto, Auto],
                    host::AutoPakGame {
                        sha256: digest,
                        ..Default::default()
                    }
                ),
                [Memory, Empty, Empty, Empty]
            );
            assert!(request.protects_card(digest));
        }
        for choice in [Memory, Empty, Rumble] {
            let manual = Manual(choice);
            assert_eq!(
                PakRequest::resolve(
                    [manual, Auto, Auto, Auto],
                    host::AutoPakGame {
                        sha256: digest,
                        ..Default::default()
                    }
                ),
                [choice, Empty, Empty, Empty]
            );
            assert!(!manual.protects_card(digest));
        }

        let mut card = fresh_card(0);
        assert_eq!(auto_card_warning(digest, &card), None);
        assert!(check_auto_state_card(digest, &card, false).is_ok());
        // A well-formed directory with only one page under the game's key.
        for table in [0x100, 0x200] {
            card[table + 11] = 1;
            card[table + 1] -= 2;
        }
        card[0x300..0x309].copy_from_slice(b"NDME5D\0\x05\x02");
        card[0x310..0x317].copy_from_slice(&[0x1d, 0x28, 0x28, 0x26, 0x0f, 0x16, 0x14]);
        assert!(auto_card_warning(digest, &card).is_some());
        assert!(check_auto_state_card(digest, &card, false).is_err());
        assert!(check_auto_state_card(digest, &card, true).is_err());
        card[0x305] = b'X'; // Unrelated company.
        assert_eq!(auto_card_warning(digest, &card), None);
        assert!(check_auto_state_card(digest, &card, false).is_ok());

        // A manual Memory state can start at boot with exactly the same
        // card as a real checkpoint between allocation and first write.
        card[0x305] = b'D';
        card[0x308] = 0;
        for table in [0x100, 0x200] {
            card[table + 11] = 6;
            card[table + 13] = 1;
            card[table + 1] += 3;
        }
        assert!(auto_card_warning(digest, &card).is_some());
        assert!(check_auto_state_card(digest, &card, false).is_err());
        assert!(auto_write_prefix(false, digest, Some(&card)).is_empty());
        assert_eq!(auto_write_prefix(true, digest, Some(&card)), AUTO_WRITE);
        assert!(check_auto_state_card(digest, &card, true).is_ok());

        card[0x308] = 2;
        assert!(auto_write_prefix(true, digest, Some(&card)).is_empty());
        assert!(check_auto_state_card(digest, &card, false).is_ok());
        card[0x201] ^= 1;
        assert!(check_auto_state_card(digest, &card, false).is_err());
        assert!(check_auto_state_card(digest, &card, true).is_ok());
    }

    #[test]
    fn auto_distinguishes_a_note_collision_from_a_format_risk() {
        let digest = "0c8036b2176228e8a9fdfced918799b073c755ab5aa76b93dd056245c1c36fbe";
        let sha256 =
            std::array::from_fn(|i| u8::from_str_radix(&digest[i * 2..i * 2 + 2], 16).unwrap());
        let mut card = fresh_card(0);
        // One block on page 64 with a different note named FREEDOOMX.
        for table in [0x100, 0x200] {
            card[table + 0x81] = 1;
            card[table + 1] = card[table + 1].wrapping_sub(2);
        }
        card[0x300..0x30a].copy_from_slice(b"P64EE5\0@\x02\x03");
        card[0x310..0x319].copy_from_slice(&[0x1f, 0x2b, 0x1e, 0x1e, 0x1d, 0x28, 0x28, 0x26, 0x31]);
        assert_eq!(auto_card_warning([0; 32], &card), None);
        let warning = |card: &[u8; pinch64_core::CONTROLLER_PAK_BYTES]| {
            auto_card_warning(sha256, card).unwrap().to_str().unwrap()
        };
        assert!(warning(&card).starts_with("Pak slot empty.  Back up your save."));
        assert!(warning(&card).contains("FREEDOOM"));
        assert!(check_auto_state_card([0; 32], &card, false).is_ok());
        let refusal = check_auto_state_card(sha256, &card, false).unwrap_err();
        let text = refusal.notice.to_str().unwrap();
        assert_eq!(text.lines().next(), Some("No load (Pak)"));
        assert!(text.contains("FREEDOOM") && text.contains("Back up"));
        card[0x318] = 0;
        card[0x300..0x304].copy_from_slice(b"\0\0\0A");
        assert_eq!(auto_card_warning(sha256, &card), None);
        assert!(check_auto_state_card(sha256, &card, false).is_ok());
        card[0x101] ^= 1; // intermediate allocation table
        assert!(check_auto_state_card(sha256, &card, false).is_ok());
        card[0x318] = 0x31;
        assert!(check_auto_state_card(sha256, &card, false).is_err());
        assert!(warning(&card).contains("format"));
        card[0x318] = 0;
        card[0x201] ^= 1;
        assert!(check_auto_state_card([0; 32], &card, false).is_ok());
        let refusal = check_auto_state_card(sha256, &card, false).unwrap_err();
        let text = refusal.notice.to_str().unwrap();
        assert_eq!(text.lines().next(), Some("No load (Pak)"));
        assert!(text.contains("format") && text.contains("Back up"));
    }

    #[test]
    fn a_manual_override_before_the_first_run_supersedes_the_auto_warning() {
        use PakChoice::{Empty, Memory, Rumble};
        let raw = include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
        for choice in [Memory, Rumble] {
            let session = CartridgeSession::boot(raw.to_vec(), None).unwrap();
            let mut cart = Cartridge::new(session, [Empty; PORTS], Default::default(), false);
            let choices = [Memory, Empty, Empty, Empty];
            cart.select_auto_cards([PakRequest::Auto; PORTS], choices);
            let mut damaged = fresh_card(0);
            damaged[..256].fill(0);
            cart.save_memory.publish_pak(0, &damaged);
            cart.adopt_memory(Some(choices));
            assert_eq!(cart.pak[0], Empty);
            assert!(cart.card_warning.is_some());
            cart.started = true;
            let notice = cart.change_paks(Some([Some(choice), None, None, None]));
            assert_eq!(cart.pak[0], choice);
            assert!(!cart.auto_cards[0]);
            if choice == Memory {
                let warning = notice.unwrap().to_str().unwrap();
                assert_eq!(warning.lines().next(), Some("Saves at risk"));
                assert!(warning.contains("inserted manually"));
                assert_eq!(cart.session.controller_pak(), Some(damaged.as_ref()));
            } else {
                assert_eq!(notice, None);
            }
            assert_eq!(cart.change_paks(None), None);
        }
    }

    #[test]
    fn rumble_paks_of_controllers_2_to_4_never_refuse_a_state_the_player_loads() {
        use PakChoice::{Empty, Memory, Rumble};
        let raw = include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
        let cart = |paks: [PakChoice; PORTS]| {
            let session = CartridgeSession::boot(raw.to_vec(), None).unwrap();
            let mut cart = Cartridge::new(session, [Empty; PORTS], Default::default(), true);
            cart.started = true;
            cart.reset(paks);
            cart
        };
        let old = cart([Empty; PORTS]).session.snapshot().unwrap().to_bytes();
        let mut with_paks = cart([Empty, Rumble, Rumble, Rumble]);
        assert!(with_paks.load_state(&old, true).is_ok());
        for port in 1..PORTS {
            assert!(with_paks.session.extra_rumble(port).is_some());
        }
        // What is saved from here has the Paks, and loads without them too.
        // Other Paks still have to match.
        let new = with_paks.session.snapshot().unwrap().to_bytes();
        assert!(with_paks.load_state(&new, true).is_ok());
        let mut without = cart([Empty; PORTS]);
        assert!(without.load_state(&new, false).is_err());
        assert!(without.load_state(&new, true).is_ok());
        assert!((1..PORTS).all(|port| without.session.extra_rumble(port).is_none()));
        let mut mouse = cart([Empty; PORTS]);
        assert!(mouse.attach_mouse(1));
        assert!(mouse.load_state(&new, true).is_err());
        // A reset keeps the mouse when Auto would give its port a Pak.
        mouse.reset([Empty, Rumble, Rumble, Empty]);
        assert_eq!(mouse.pak, [Empty, Empty, Rumble, Empty]);
        assert_eq!(mouse.session.machine().mouse_port(), Some(1));
        for paks in [[Rumble, Empty, Empty, Empty], [Empty, Memory, Empty, Empty]] {
            assert!(cart(paks).load_state(&old, true).is_err());
        }
    }

    #[test]
    fn the_voice_units_port_never_takes_a_card() {
        use PakChoice::{Empty, Memory};
        let raw = include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
        let session = CartridgeSession::boot(raw.to_vec(), None).unwrap();
        let mut cart = Cartridge::new(session, [Empty; PORTS], Default::default(), false);
        assert!(cart.attach_voice(3));
        // Even an automatic card recommendation for its port is dropped, at
        // the first run and at a later reset.
        let choices = [Memory, Empty, Empty, Memory];
        for started in [false, true] {
            cart.started = started;
            cart.select_auto_cards([PakRequest::Auto; PORTS], choices);
            assert!(!cart.auto_cards[3]);
            cart.auto_cards[3] = true;
            if started {
                cart.reset(choices);
            } else {
                cart.adopt_memory(Some(choices));
            }
            assert_eq!(cart.pak, [Memory, Empty, Empty, Empty]);
            assert!(cart.session.extra_controller_pak(3).is_none());
            assert_eq!(cart.session.machine().voice_unit_port(), Some(3));
        }
    }

    #[test]
    fn the_mouses_port_never_takes_a_card() {
        use PakChoice::{Empty, Memory};
        let raw = include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
        let session = CartridgeSession::boot(raw.to_vec(), None).unwrap();
        let mut cart = Cartridge::new(session, [Empty; PORTS], Default::default(), false);
        assert!(cart.attach_mouse(0));
        // An automatic card for controller 1 is dropped at the first run and
        // at a later reset, and the mouse stays.
        let choices = [Memory, Empty, Memory, Empty];
        for started in [false, true] {
            cart.started = started;
            cart.select_auto_cards([PakRequest::Auto; PORTS], choices);
            assert!(!cart.auto_cards[0]);
            cart.auto_cards[0] = true;
            if started {
                cart.reset(choices);
            } else {
                cart.adopt_memory(Some(choices));
            }
            assert_eq!(cart.pak, [Empty, Empty, Memory, Empty]);
            assert!(cart.session.controller_pak().is_none());
            assert_eq!(cart.session.machine().mouse_port(), Some(0));
        }
        // A live Pak change cannot reach it.
        cart.pending_paks[0] = Some(Memory);
        assert_eq!(
            cart.change_paks(None),
            Some(c"That port holds the N64 Mouse, which has no Pak slot.")
        );
        assert_eq!(cart.pak[0], Empty);
    }

    #[test]
    fn the_bio_sensor_keeps_controller_1s_slot() {
        use PakChoice::{Bio, Empty, Memory};
        let raw = include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
        let session = CartridgeSession::boot_image(
            CartridgeImage::from_bytes(raw.to_vec()).unwrap(),
            None,
            LaunchHardware::default(),
            Some(Accessory::BioSensor {
                beats_per_minute: 60,
            }),
        )
        .unwrap();
        let mut cart = Cartridge::new(
            session,
            [Bio(60), Empty, Empty, Empty],
            Default::default(),
            false,
        );
        cart.bio_sensor = Some(60);
        // An automatic card for controller 1 is dropped at the first run and
        // at a later reset, and the sensor stays.
        let choices = [Memory, Empty, Memory, Empty];
        for started in [false, true] {
            cart.started = started;
            cart.select_auto_cards([PakRequest::Auto; PORTS], choices);
            assert!(!cart.auto_cards[0]);
            // Before the first run, reset adopts the memory itself.
            cart.reset(choices);
            assert_eq!(cart.pak, [Bio(60), Empty, Memory, Empty]);
            assert_eq!(cart.session.machine().bio_sensor(0), Some(60));
        }
        // A live Pak change cannot replace it, and is ignored without a
        // notice, as for the Transfer Pak.
        cart.pending_paks[0] = Some(Empty);
        assert_eq!(cart.change_paks(None), None);
        assert_eq!(cart.pak[0], Bio(60));
        assert_eq!(cart.session.machine().bio_sensor(0), Some(60));
    }

    #[test]
    fn auto_rechecks_loaded_cards_before_boot_and_reset() {
        use PakChoice::{Empty, Memory};
        let raw = include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
        let session = CartridgeSession::boot(raw.to_vec(), None).unwrap();
        let mut cart = Cartridge::new(session, [Empty; PORTS], Default::default(), false);
        let choices = [Memory, Empty, Empty, Empty];
        cart.select_auto_cards([PakRequest::Auto; PORTS], choices);
        cart.adopt_memory(Some(choices));
        assert_eq!(cart.pak, choices);
        let mut damaged = fresh_card(0);
        damaged[..256].fill(0);
        damaged[0x600] = 0x59;
        cart.save_memory.publish_pak(0, &damaged);
        cart.adopt_memory(None);
        assert!(cart.card_warning.is_some());
        assert!(cart.session.controller_pak().is_none());
        cart.publish_save();
        assert_eq!(cart.save_memory.pak(0), damaged);

        // Standard inverse wraps at this boundary. Free64Doom formats it.
        let mut wrapped = fresh_card(0);
        for offset in [0x20, 0x60, 0x80, 0xc0] {
            let id = &mut wrapped[offset..offset + 32];
            id[14..16].copy_from_slice(&0xfef2u16.to_be_bytes());
            id[28..32].copy_from_slice(&[0xff, 0xf3, 0xff, 0xff]);
        }
        assert!(matches!(
            host::pak_directory(&wrapped).0,
            host::PakSpace::Formatted { .. }
        ));
        cart.save_memory.publish_pak(0, &wrapped);
        cart.adopt_memory(None);
        assert!(cart.session.controller_pak().is_none());
        assert_eq!(cart.save_memory.pak(0), wrapped);

        // A later frontend load must still be able to supply a valid card.
        let valid = fresh_card(2);
        cart.save_memory.publish_pak(0, &valid);
        cart.adopt_memory(None);
        assert!(cart.card_warning.is_none());
        assert_eq!(cart.session.controller_pak(), Some(valid.as_ref()));
        cart.started = true;
        cart.select_auto_cards([PakRequest::Manual(Empty); PORTS], [Empty; PORTS]);
        cart.reset([Empty; PORTS]);
        cart.save_memory.publish_pak(0, &damaged);
        cart.select_auto_cards([PakRequest::Auto; PORTS], choices);
        cart.reset(choices);
        assert!(cart.session.controller_pak().is_none());
        cart.select_auto_cards([PakRequest::Manual(Memory); PORTS], choices);
        cart.reset(choices);
        assert_eq!(cart.session.controller_pak(), Some(damaged.as_ref()));
    }

    #[test]
    fn load_and_reset_report_the_effective_paks_once() {
        use PakChoice::{Empty, Rumble};
        let raw = include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
        let session = CartridgeSession::boot(raw.to_vec(), None).unwrap();
        let choices = [Rumble, Rumble, Empty, Empty];
        let mut cart = Cartridge::new(session, choices, Default::default(), false);
        assert!(std::mem::take(&mut cart.report_paks));
        assert!(!cart.report_paks);
        cart.reset(choices);
        assert!(std::mem::take(&mut cart.report_paks));
        cart.started = true;
        cart.reset([Empty; PORTS]);
        assert!(cart.report_paks);
        assert_eq!(
            pak_line(None, choices, [None; PORTS]),
            "Pinch64: Paks 1-4 active [Rumble, Rumble, Empty, Empty], waiting for SI [None, None, None, None]\n"
        );
        assert_eq!(
            pak_line(
                Some([None, Some(Empty), None, None]),
                [Rumble, Empty, Empty, Empty],
                [None; PORTS]
            ),
            "Pinch64: Paks 1-4 requested [None, Some(Empty), None, None], active [Rumble, Empty, Empty, Empty], waiting for SI [None, None, None, None]\n"
        );
    }

    #[test]
    fn an_empty_transfer_pak_goes_in_at_reset_and_stays_until_the_next() {
        use PakChoice::{Empty, EmptyTransfer, Rumble};
        let raw = include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
        let session = CartridgeSession::boot(raw.to_vec(), None).unwrap();
        let mut cart = Cartridge::new(session, [Empty; PORTS], Default::default(), false);
        let choices = [EmptyTransfer, EmptyTransfer, Empty, Empty];
        cart.reset(choices);
        assert_eq!(cart.pak, choices);
        assert_eq!(cart.session.transfer_pak(), Some(None));
        assert_eq!(cart.session.extra_transfer_pak(1), Some(None));
        // A live option change neither removes it nor inserts another.
        let notice = cart.change_paks(Some([Some(Empty), Some(Rumble), None, None]));
        assert_eq!(notice, Some(c"Reset to remove the Transfer Pak."));
        let notice = cart.change_paks(Some([None, None, Some(EmptyTransfer), None]));
        assert_eq!(notice, Some(c"Reset to insert the Transfer Pak."));
        assert_eq!(cart.pak, choices);
        assert_eq!(cart.session.extra_transfer_pak(1), Some(None));
        assert_eq!(cart.session.extra_transfer_pak(2), None);
        cart.started = true;
        cart.reset([Empty, Empty, EmptyTransfer, Empty]);
        assert_eq!(cart.session.transfer_pak(), None);
        assert_eq!(cart.session.extra_transfer_pak(1), None);
        assert_eq!(cart.session.extra_transfer_pak(2), Some(None));
    }

    #[test]
    fn reset_keeps_each_subsystem_transfer_pak_in_its_controller() {
        let raw = include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
        let session = CartridgeSession::boot(raw.to_vec(), None).unwrap();
        let game = || Some(GameBoyMemory::new(&[0; 0x8000]).unwrap());
        let transfer = [
            PakChoice::Empty,
            PakChoice::Transfer,
            PakChoice::Empty,
            PakChoice::Transfer,
        ];
        let mut cart = Cartridge::new(session, transfer, [None, game(), None, game()], false);
        cart.started = true;
        cart.reset([PakChoice::Rumble; PORTS]);
        assert_eq!(
            cart.pak,
            [
                PakChoice::Rumble,
                PakChoice::Transfer,
                PakChoice::Rumble,
                PakChoice::Transfer
            ]
        );
        assert!(cart.session.extra_transfer_pak(1).flatten().is_some());
        assert!(cart.session.extra_transfer_pak(3).flatten().is_some());
    }

    #[test]
    fn reset_keeps_the_transfer_pak_ahead_of_an_auto_save_card() {
        let raw = include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");
        let session = CartridgeSession::boot(raw.to_vec(), None).unwrap();
        let game = GameBoyMemory::new(&[0; 0x8000]).unwrap();
        let mut cart = Cartridge::new(
            session,
            [PakChoice::Empty; PORTS],
            [Some(game), None, None, None],
            false,
        );
        let mut choices = [PakChoice::Empty; PORTS];
        choices[0] = PakChoice::Memory;
        for started in [false, true] {
            cart.started = started;
            cart.select_auto_cards([PakRequest::Auto; PORTS], choices);
            cart.reset(choices);
            assert_eq!(cart.pak[0], PakChoice::Transfer);
            assert!(cart.session.transfer_pak().is_some());
            assert!(cart.card_warning.is_none());
        }
    }

    /// The M1 diagnostic: it programs the AI, so a run announces the guest
    /// audio rate through `RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO`.
    const FIXTURE: &[u8] = include_bytes!("../../../cases/m1-input-video-audio/program.bin");

    /// The core is one process-wide libretro instance: tests take turns.
    pub(super) static INSTANCE: Mutex<()> = Mutex::new(());

    static ANNOUNCED_SAMPLE_RATE: AtomicU64 = AtomicU64::new(0);
    static SERIALIZE_SIZE: AtomicUsize = AtomicUsize::new(0);
    static VIDEO_FRAMES: AtomicUsize = AtomicUsize::new(0);
    static AUDIO_FRAMES: AtomicUsize = AtomicUsize::new(0);
    static INITIAL_AUDIO_FRAMES: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn initial_audio(_: *const i16, frames: usize) -> usize {
        INITIAL_AUDIO_FRAMES.fetch_add(frames, Ordering::SeqCst);
        frames
    }

    /// Re-enters the core from inside `SET_SYSTEM_AV_INFO`, as RetroArch 1.18
    /// does while reinitialising its drivers.
    unsafe extern "C" fn environment(command: c_uint, _data: *mut c_void) -> bool {
        match command {
            sys::RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO => {
                // SAFETY: test frontend; a writable struct is passed.
                unsafe {
                    retro_set_environment(Some(environment));
                    retro_set_audio_sample_batch(Some(audio));
                    let mut info = av_info();
                    retro_get_system_av_info(&raw mut info);
                    ANNOUNCED_SAMPLE_RATE
                        .store(info.timing.sample_rate.to_bits(), Ordering::SeqCst);
                }
                true
            }
            sys::RETRO_ENVIRONMENT_SET_PIXEL_FORMAT
            | sys::RETRO_ENVIRONMENT_SET_INPUT_DESCRIPTORS => true,
            _ => false,
        }
    }

    /// Re-enters an entry point that needs the session.
    unsafe extern "C" fn video(
        _data: *const c_void,
        _width: c_uint,
        _height: c_uint,
        _pitch: usize,
    ) {
        // SAFETY: test frontend.
        SERIALIZE_SIZE.store(unsafe { retro_serialize_size() }, Ordering::SeqCst);
        VIDEO_FRAMES.fetch_add(1, Ordering::SeqCst);
    }

    unsafe extern "C" fn audio(_data: *const i16, frames: usize) -> usize {
        AUDIO_FRAMES.fetch_add(frames, Ordering::SeqCst);
        frames
    }

    unsafe extern "C" fn poll() {}

    unsafe extern "C" fn input(_port: c_uint, _device: c_uint, _index: c_uint, _id: c_uint) -> i16 {
        0
    }

    #[test]
    fn the_save_board_report_distinguishes_equal_sized_boards_and_their_sources() {
        for (header, expected) in [
            (
                *b"NEDE\x50",
                "Pinch64: cartridge save board FlashRAM, 131072 bytes (homebrew declaration), Matsushita fallback\n",
            ),
            (
                *b"NMQE\0",
                "Pinch64: cartridge save board FlashRAM, 131072 bytes (header hint), Matsushita fallback\n",
            ),
            (
                *b"NZSJ\0",
                "Pinch64: cartridge save board FlashRAM, 131072 bytes (header hint), MX29L1100\n",
            ),
            (
                *b"NEDE\x60",
                "Pinch64: cartridge save board SRAM, 131072 bytes (homebrew declaration)\n",
            ),
            (
                *b"NSME\x00",
                "Pinch64: cartridge save board EEPROM, 512 bytes (header hint), timed writes\n",
            ),
            (
                *b"NEDE\x20",
                "Pinch64: cartridge save board EEPROM, 2048 bytes (homebrew declaration), buffered writes\n",
            ),
            (*b"NQQE\x00", "Pinch64: cartridge save board unresolved\n"),
        ] {
            let mut bytes = vec![0; pinch64_core::CARTRIDGE_ROM_MIN_BYTES];
            bytes[..4].copy_from_slice(&CartridgeImage::Z64_SIGNATURE);
            bytes[0x3b..0x40].copy_from_slice(&header);
            let image = CartridgeImage::from_bytes(bytes).unwrap();
            let plan = LaunchHardware::for_play(&image, None, true);
            assert_eq!(save_board_line(plan), expected);
        }
    }

    #[test]
    fn the_announced_maximum_grows_to_fit_each_frame() {
        let initial = (MAX_WIDTH as u16, MAX_HEIGHT as u16);
        assert_eq!(larger_max(initial, (320, 240)), None);
        assert_eq!(larger_max(initial, (640, 480)), None);
        // An 800-pixel-wide field, as a direct-load program may configure.
        assert_eq!(larger_max(initial, (800, 240)), Some((800, 480)));
        assert_eq!(larger_max((800, 480), (640, 511)), Some((800, 511)));
    }

    /// Sets up an 800×240 scanout and idles. Assembled from this source with
    /// `llvm-mc -triple=mips64-unknown-none -mcpu=mips3` and `llvm-objcopy -O
    /// binary --only-section=.text` (LLVM 18.1.3):
    ///
    /// ```text
    /// lui $17, 0xA440                                   # VI registers
    /// lui $8, 0x0080; ori $8, $8, 0x03A0; sw $8, 0x24($17)  # H_VIDEO 0x80..0x3A0: 800 pixels
    /// lui $8, 0x0025; ori $8, $8, 0x0205; sw $8, 0x28($17)  # V_VIDEO 0x25..0x205: 240 lines
    /// lui $8, 0x0010; sw $8, 0x04($17)                  # ORIGIN 0x00100000
    /// addiu $8, $0, 800; sw $8, 0x08($17)               # WIDTH 800
    /// addiu $8, $0, 0x400; sw $8, 0x30($17); sw $8, 0x34($17)  # 1:1 scales
    /// addiu $8, $0, 0x302; sw $8, 0x00($17)             # CTRL: RGBA5551
    /// idle: beq $0, $0, idle; nop
    /// ```
    const WIDE_FIELD: [u32; 18] = [
        0x3c11_a440,
        0x3c08_0080,
        0x3508_03a0,
        0xae28_0024,
        0x3c08_0025,
        0x3508_0205,
        0xae28_0028,
        0x3c08_0010,
        0xae28_0004,
        0x2408_0320,
        0xae28_0008,
        0x2408_0400,
        0xae28_0030,
        0xae28_0034,
        0x2408_0302,
        0xae28_0000,
        0x1000_ffff,
        0x0000_0000,
    ];

    static ACCEPT_SIZE: AtomicBool = AtomicBool::new(true);
    static ACCEPT_RATE: AtomicBool = AtomicBool::new(true);
    // Reentrant maximum width, sample rate and audio frames already sent.
    static PROPOSALS: Mutex<Vec<(u32, f64, usize)>> = Mutex::new(Vec::new());
    /// How many `SET_SYSTEM_AV_INFO` calls the frontend refused.
    static REFUSED_AV_INFO: AtomicUsize = AtomicUsize::new(0);
    /// The largest maximum width the frontend accepted.
    static ACCEPTED_MAX_WIDTH: AtomicU32 = AtomicU32::new(0);
    /// Per video call: whether the frame was null, its width and pitch, and the
    /// accepted maximum width at the time.
    static PRESENTED: Mutex<Vec<(bool, c_uint, usize, c_uint)>> = Mutex::new(Vec::new());
    /// Video calls from this one on are made with video suspended, as
    /// RetroArch's run-ahead does: it neither caches nor draws their frames.
    static SUSPEND_FROM_CALL: AtomicUsize = AtomicUsize::new(usize::MAX);
    /// The frame of the last call made with video active, and its height and
    /// pitch, kept as RetroArch's video driver keeps them to redraw later.
    static CACHED_FRAME: Mutex<(usize, c_uint, usize)> = Mutex::new((0, 0, 0));
    /// Per video call: a hash of what a redraw of the cached frame shows.
    static REDRAWN: Mutex<Vec<u64>> = Mutex::new(Vec::new());

    unsafe extern "C" fn negotiating_environment(command: c_uint, data: *mut c_void) -> bool {
        match command {
            sys::RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO => {
                let mut proposal = av_info();
                // SAFETY: writable local storage for the reentrant query.
                unsafe { retro_get_system_av_info(&raw mut proposal) };
                PROPOSALS.lock().unwrap().push((
                    proposal.geometry.max_width,
                    proposal.timing.sample_rate,
                    AUDIO_FRAMES.load(Ordering::SeqCst),
                ));
                let accept = (proposal.geometry.max_width <= MAX_WIDTH
                    || ACCEPT_SIZE.load(Ordering::SeqCst))
                    && (proposal.timing.sample_rate == PROVISIONAL_SAMPLE_RATE
                        || ACCEPT_RATE.load(Ordering::SeqCst));
                if accept {
                    // SAFETY: the core passes a `retro_system_av_info`.
                    let info = unsafe { &*data.cast::<sys::retro_system_av_info>() };
                    ACCEPTED_MAX_WIDTH.store(info.geometry.max_width, Ordering::SeqCst);
                    // SAFETY: the new driver accepts the negotiated width.
                    unsafe { retro_set_video_refresh(Some(checked_video)) };
                } else {
                    REFUSED_AV_INFO.fetch_add(1, Ordering::SeqCst);
                }
                accept
            }
            sys::RETRO_ENVIRONMENT_SET_PIXEL_FORMAT
            | sys::RETRO_ENVIRONMENT_SET_INPUT_DESCRIPTORS => true,
            _ => false,
        }
    }

    unsafe extern "C" fn initial_video(
        data: *const c_void,
        width: c_uint,
        height: c_uint,
        pitch: usize,
    ) {
        // Only the replacement driver can display a wider frame.
        if width <= MAX_WIDTH {
            // SAFETY: forward the original frontend callback arguments.
            unsafe { checked_video(data, width, height, pitch) };
        }
    }

    unsafe extern "C" fn checked_video(
        data: *const c_void,
        width: c_uint,
        height: c_uint,
        pitch: usize,
    ) {
        use std::hash::{DefaultHasher, Hasher};
        let mut presented = PRESENTED.lock().unwrap();
        let active = presented.len() < SUSPEND_FROM_CALL.load(Ordering::SeqCst);
        presented.push((
            data.is_null(),
            width,
            pitch,
            ACCEPTED_MAX_WIDTH.load(Ordering::SeqCst),
        ));
        let mut cached = CACHED_FRAME.lock().unwrap();
        if active {
            *cached = (data as usize, height, pitch);
        }
        let (frame, height, pitch) = *cached;
        let mut hash = DefaultHasher::new();
        // SAFETY: what this checks: a frame the core passed on an active call
        // stays allocated, with at least that call's `height * pitch` bytes,
        // so a frontend may redraw it until it is given another.
        hash.write(unsafe {
            core::slice::from_raw_parts(frame as *const u8, height as usize * pitch)
        });
        REDRAWN.lock().unwrap().push(hash.finish());
    }

    /// Run a program for `fields` fields with a frontend that accepts or
    /// refuses `SET_SYSTEM_AV_INFO`; the video calls.
    fn run_negotiating(
        words: &[u32],
        fields: usize,
        accept_size: bool,
        accept_rate: bool,
    ) -> (Vec<(bool, c_uint, usize, c_uint)>, c_uint) {
        /// Restores the frontend's cache and video state on return or a
        /// failed assertion, so one failing test does not affect the next.
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                // The frontend drops its cached frame on unload, as RetroArch
                // does.
                *CACHED_FRAME.lock().unwrap_or_else(|e| e.into_inner()) = (0, 0, 0);
                SUSPEND_FROM_CALL.store(usize::MAX, Ordering::SeqCst);
            }
        }
        let _reset = Reset;
        let program: Vec<u8> = words.iter().flat_map(|w| w.to_be_bytes()).collect();
        ACCEPT_SIZE.store(accept_size, Ordering::SeqCst);
        ACCEPT_RATE.store(accept_rate, Ordering::SeqCst);
        PROPOSALS.lock().unwrap().clear();
        AUDIO_FRAMES.store(0, Ordering::SeqCst);
        REFUSED_AV_INFO.store(0, Ordering::SeqCst);
        ACCEPTED_MAX_WIDTH.store(MAX_WIDTH, Ordering::SeqCst);
        PRESENTED.lock().unwrap().clear();
        REDRAWN.lock().unwrap().clear();
        // SAFETY: a single-threaded test frontend calling the entry points in
        // the documented order with valid arguments.
        let announced = unsafe {
            retro_set_environment(Some(negotiating_environment));
            retro_set_video_refresh(Some(initial_video));
            retro_set_audio_sample_batch(Some(audio));
            retro_set_input_poll(Some(poll));
            retro_set_input_state(Some(input));
            retro_init();
            let game = sys::retro_game_info {
                path: core::ptr::null(),
                data: program.as_ptr().cast(),
                size: program.len(),
                meta: core::ptr::null(),
            };
            assert!(retro_load_game(&raw const game));
            for _ in 0..fields {
                retro_run();
            }
            let mut info = av_info();
            retro_get_system_av_info(&raw mut info);
            retro_unload_game();
            retro_deinit();
            info.geometry.max_width
        };
        (PRESENTED.lock().unwrap().clone(), announced)
    }

    #[test]
    fn timing_and_growth_negotiate_before_pcm_even_when_only_one_is_accepted() {
        let _instance = INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
        // M1 diagnostic with H_VIDEO ending at 0x3a0 and WIDTH 800.
        let mut words: Vec<_> = FIXTURE
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .map(u32::from_be_bytes)
            .collect();
        assert_eq!(words[0x9c / 4], 0x3508_01c0);
        assert_eq!(words[0xc4 / 4], 0x2408_0140);
        words[0x9c / 4] = 0x3508_03a0;
        words[0xc4 / 4] = 0x2408_0320;
        let rate = 48_681_818.0 / 1_521.0;
        for (size_ok, rate_ok) in [(true, true), (false, true), (true, false), (false, false)] {
            let (presented, width) = run_negotiating(&words, 1, size_ok, rate_ok);
            let mut expected = vec![(800, rate, 0)];
            if !size_ok || !rate_ok {
                expected.push((640, rate, 0));
            }
            if !rate_ok {
                expected.push((800, 32_000.0, 0));
            }
            let proposals = PROPOSALS.lock().unwrap().clone();
            assert_eq!(proposals, expected);
            assert_eq!(AUDIO_FRAMES.load(Ordering::SeqCst), 481);
            assert_eq!(width, if size_ok { 800 } else { 640 });
            assert_eq!(
                presented,
                [(
                    false,
                    if size_ok { 800 } else { 320 },
                    if size_ok { 3200 } else { 1280 },
                    width
                )]
            );
        }
    }

    #[test]
    fn a_frame_wider_than_announced_is_presented_only_after_the_frontend_accepts() {
        let _instance = INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
        let (presented, announced) = run_negotiating(&WIDE_FIELD, 2, true, true);
        assert_eq!(presented, [(false, 800, 3200, 800); 2]);
        assert_eq!(announced, 800);

        // Refused: the frame the frontend last got is passed again (here
        // nothing yet, so black of the nominal size), never a dupe.
        let (presented, announced) = run_negotiating(&WIDE_FIELD, 2, false, true);
        assert_eq!(
            presented,
            [(false, BASE_WIDTH, BASE_WIDTH as usize * 4, MAX_WIDTH); 2]
        );
        assert_eq!(announced, MAX_WIDTH);
    }

    /// Scans out 320×240 from the program's own words at 0x1000, spins for
    /// about a million loop iterations (some fields), then scans out 800×240
    /// from 0x800 and idles. The program at 0x1000 makes the two pictures
    /// differ. Assembled as `WIDE_FIELD` is:
    ///
    /// ```text
    /// lui $17, 0xA440
    /// lui $8, 0x0080; ori $8, $8, 0x01C0; sw $8, 0x24($17)  # H_VIDEO: 320 pixels
    /// lui $8, 0x0025; ori $8, $8, 0x0205; sw $8, 0x28($17)  # V_VIDEO: 240 lines
    /// addiu $8, $0, 0x1000; sw $8, 0x04($17)            # ORIGIN 0x1000
    /// addiu $8, $0, 320; sw $8, 0x08($17)               # WIDTH 320
    /// addiu $8, $0, 0x400; sw $8, 0x30($17); sw $8, 0x34($17)  # 1:1 scales
    /// addiu $8, $0, 0x302; sw $8, 0x00($17)             # CTRL: RGBA5551
    /// lui $9, 0x0010
    /// spin: addiu $9, $9, -1; bne $9, $0, spin; nop
    /// lui $8, 0x0080; ori $8, $8, 0x03A0; sw $8, 0x24($17)  # H_VIDEO: 800 pixels
    /// addiu $8, $0, 0x0800; sw $8, 0x04($17)            # ORIGIN 0x800
    /// addiu $8, $0, 800; sw $8, 0x08($17)               # WIDTH 800
    /// idle: beq $0, $0, idle; nop
    /// ```
    const NARROW_THEN_WIDE: [u32; 29] = [
        0x3c11_a440,
        0x3c08_0080,
        0x3508_01c0,
        0xae28_0024,
        0x3c08_0025,
        0x3508_0205,
        0xae28_0028,
        0x2408_1000,
        0xae28_0004,
        0x2408_0140,
        0xae28_0008,
        0x2408_0400,
        0xae28_0030,
        0xae28_0034,
        0x2408_0302,
        0xae28_0000,
        0x3c09_0010,
        0x2529_ffff,
        0x1520_fffe,
        0x0000_0000,
        0x3c08_0080,
        0x3508_03a0,
        0xae28_0024,
        0x2408_0800,
        0xae28_0004,
        0x2408_0320,
        0xae28_0008,
        0x1000_ffff,
        0x0000_0000,
    ];

    #[test]
    fn a_refused_frame_leaves_the_last_presented_frame_intact_for_redraws() {
        let _instance = INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
        let (presented, _) = run_negotiating(&NARROW_THEN_WIDE, 12, false, true);
        let redrawn = REDRAWN.lock().unwrap().clone();
        assert!(
            REFUSED_AV_INFO.load(Ordering::SeqCst) > 0,
            "the program should reach its 800-wide scanout"
        );
        // Every call passes the last 320-wide frame again, unchanged.
        assert_eq!(presented, [(false, 320, 1280, MAX_WIDTH); 12]);
        assert!(
            redrawn.iter().all(|&h| h == redrawn[0]),
            "a refused frame replaced the presented one"
        );
    }

    #[test]
    fn a_frame_kept_by_the_frontend_outlives_runs_with_video_suspended() {
        let _instance = INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
        // The frontend keeps the first frame and then, as run-ahead does, runs
        // the core with video suspended while it presents larger frames into
        // both of its buffers.
        SUSPEND_FROM_CALL.store(1, Ordering::SeqCst);
        let (presented, _) = run_negotiating(&NARROW_THEN_WIDE, 12, true, true);
        let redrawn = REDRAWN.lock().unwrap().clone();
        assert_eq!(presented[0], (false, 320, 1280, MAX_WIDTH));
        assert!(
            presented.iter().filter(|p| p.1 == 800).count() >= 2,
            "the program should present several 800-wide frames: {presented:?}"
        );
        assert!(
            redrawn.iter().all(|&h| h == redrawn[0]),
            "the frame the frontend kept changed under suspended runs"
        );
    }

    /// Per video call: whether the frame was null, its size, and whether
    /// every pixel was black.
    static FRAMES: Mutex<Vec<(bool, c_uint, c_uint, bool)>> = Mutex::new(Vec::new());

    unsafe extern "C" fn plain_environment(command: c_uint, _data: *mut c_void) -> bool {
        matches!(
            command,
            sys::RETRO_ENVIRONMENT_SET_PIXEL_FORMAT | sys::RETRO_ENVIRONMENT_SET_INPUT_DESCRIPTORS
        )
    }

    unsafe extern "C" fn recorded_video(
        data: *const c_void,
        width: c_uint,
        height: c_uint,
        pitch: usize,
    ) {
        let black = !data.is_null() && {
            // SAFETY: a non-null frame holds `height` rows of `pitch` bytes.
            let bytes =
                unsafe { core::slice::from_raw_parts(data.cast::<u8>(), pitch * height as usize) };
            bytes.iter().all(|&byte| byte == 0)
        };
        FRAMES
            .lock()
            .unwrap()
            .push((data.is_null(), width, height, black));
    }

    fn delayed_scanouts() -> Vec<u8> {
        // Run the spin loop before enabling VI. After the blank first field,
        // the guest scans its own nonzero program words from 0x1000.
        let mut scanouts = NARROW_THEN_WIDE;
        // H_VIDEO 128..288, narrower than the nominal black fallback.
        scanouts[2] = 0x3508_0120;
        scanouts[16..20]
            .iter()
            .chain(&scanouts)
            .flat_map(|word| word.to_be_bytes())
            .collect()
    }

    static VIDEO_ENABLED: AtomicBool = AtomicBool::new(false);
    unsafe extern "C" fn selective_video(command: c_uint, data: *mut c_void) -> bool {
        if command == sys::RETRO_ENVIRONMENT_GET_AUDIO_VIDEO_ENABLE {
            // SAFETY: per-run writable flags, re-enter without a held core lock.
            unsafe {
                let _ = retro_serialize_size();
                data.cast::<sys::retro_av_enable_flags>().write(
                    if VIDEO_ENABLED.load(Ordering::SeqCst) {
                        VIDEO
                    } else {
                        0
                    },
                );
            }
            return true;
        }
        // SAFETY: forwarding the same frontend request and buffer.
        unsafe { plain_environment(command, data) }
    }

    #[test]
    fn declined_scanouts_survive_a_refusal_but_not_a_timeline_change() {
        let _instance = INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
        let program = delayed_scanouts();
        FRAMES.lock().unwrap().clear();
        // SAFETY: one frontend thread, live image and state buffers for each call.
        unsafe {
            retro_set_environment(Some(selective_video));
            retro_set_video_refresh(Some(recorded_video));
            retro_init();
            let game = sys::retro_game_info {
                path: core::ptr::null(),
                data: program.as_ptr().cast(),
                size: program.len(),
                meta: core::ptr::null(),
            };
            assert!(retro_load_game(&raw const game));
            let mut state = vec![0; retro_serialize_size()];
            assert!(retro_serialize(state.as_mut_ptr().cast(), state.len()));
            for action in 0..3 {
                VIDEO_ENABLED.store(false, Ordering::SeqCst);
                for _ in 0..12 {
                    retro_run();
                }
                assert!(FRAMES.lock().unwrap().is_empty());
                match action {
                    0 => assert!(!retro_unserialize(state.as_ptr().cast(), 1)),
                    1 => retro_reset(),
                    _ => assert!(retro_unserialize(state.as_ptr().cast(), state.len())),
                }
                VIDEO_ENABLED.store(true, Ordering::SeqCst);
                retro_run();
                let expected = if action == 0 {
                    // The current 800-wide image is refused. Replay the hidden 160-wide one.
                    (false, 160, 240, false)
                } else {
                    (false, BASE_WIDTH, BASE_HEIGHT, true)
                };
                assert_eq!(std::mem::take(&mut *FRAMES.lock().unwrap()), [expected]);
                retro_reset();
            }
            retro_unload_game();
            retro_deinit();
        }
    }

    #[test]
    fn reset_and_restore_cannot_replay_scanouts_from_a_later_field() {
        let _instance = INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
        let program = delayed_scanouts();
        FRAMES.lock().unwrap().clear();
        // SAFETY: single-threaded frontend, live program and correctly sized
        // snapshot buffers. No frontend callback retains a borrowed slice.
        unsafe {
            retro_set_environment(Some(plain_environment));
            retro_set_video_refresh(Some(recorded_video));
            retro_init();
            let game = sys::retro_game_info {
                path: core::ptr::null(),
                data: program.as_ptr().cast(),
                size: program.len(),
                meta: core::ptr::null(),
            };
            assert!(retro_load_game(&raw const game));
            let mut state = vec![0; retro_serialize_size()];
            assert!(retro_serialize(state.as_mut_ptr().cast(), state.len()));
            for _ in 0..12 {
                retro_run();
            }
            // By now the frontend refuses 800-wide frames. A failed restore
            // must keep replaying the accepted image of this same timeline.
            assert!(!retro_unserialize(state.as_ptr().cast(), 1));
            retro_run();
            retro_reset();
            for _ in 0..12 {
                retro_run();
            }
            assert!(retro_unserialize(state.as_ptr().cast(), state.len()));
            retro_run();
            retro_unload_game();
            retro_deinit();
        }
        let frames = FRAMES.lock().unwrap().clone();
        let black = (false, BASE_WIDTH, BASE_HEIGHT, true);
        let visible = (false, 160, 240, false);
        assert_eq!(frames.len(), 26);
        assert_eq!(frames[0], black);
        assert_eq!(frames[11], visible);
        assert_eq!(frames[12], visible);
        assert_eq!(frames[24], visible);
        assert_eq!([frames[13], frames[25]], [black; 2]);
    }

    #[test]
    fn a_field_without_a_scanout_still_passes_a_frame() {
        let _instance = INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
        // idle: beq $0, $0, idle; nop (the VI is never enabled)
        let program: Vec<u8> = [0x1000_ffff_u32, 0]
            .iter()
            .flat_map(|w| w.to_be_bytes())
            .collect();
        FRAMES.lock().unwrap().clear();
        // SAFETY: a single-threaded test frontend calling the entry points in
        // the documented order with valid arguments.
        unsafe {
            retro_set_environment(Some(plain_environment));
            retro_set_video_refresh(Some(recorded_video));
            retro_set_audio_sample_batch(Some(audio));
            retro_set_input_poll(Some(poll));
            retro_set_input_state(Some(input));
            retro_init();
            let game = sys::retro_game_info {
                path: core::ptr::null(),
                data: program.as_ptr().cast(),
                size: program.len(),
                meta: core::ptr::null(),
            };
            assert!(retro_load_game(&raw const game));
            retro_run();
            retro_run();
            retro_unload_game();
            retro_deinit();
        }
        // libretro gets a frame each run: black, of the nominal size.
        assert_eq!(
            *FRAMES.lock().unwrap(),
            [(false, BASE_WIDTH, BASE_HEIGHT, true); 2]
        );
    }

    /// The RetroPad buttons held (bit `1 << id`).
    static HELD: Mutex<u16> = Mutex::new(0);
    /// Per video call: whether the frame was null, its size, and its top-left
    /// pixel's RGB.
    static TOP_LEFT: Mutex<Vec<(bool, c_uint, c_uint, u32)>> = Mutex::new(Vec::new());

    unsafe extern "C" fn held_input(
        _port: c_uint,
        device: c_uint,
        _index: c_uint,
        id: c_uint,
    ) -> i16 {
        let buttons = *HELD.lock().unwrap();
        i16::from(device == sys::RETRO_DEVICE_JOYPAD && buttons & (1 << id) != 0)
    }

    /// Takes the audio without counting it: `AUDIO_FRAMES` belongs to the test
    /// that checks it.
    unsafe extern "C" fn discarded_audio(_data: *const i16, frames: usize) -> usize {
        frames
    }

    unsafe extern "C" fn top_left_video(
        data: *const c_void,
        width: c_uint,
        height: c_uint,
        _pitch: usize,
    ) {
        // Recorded rather than asserted: a panic here would abort the binary.
        let pixel = if data.is_null() {
            0
        } else {
            // SAFETY: a non-null XRGB8888 frame holds at least one pixel.
            unsafe { data.cast::<u32>().read_unaligned() }
        };
        TOP_LEFT
            .lock()
            .unwrap()
            .push((data.is_null(), width, height, pixel & 0x00FF_FFFF));
    }

    #[test]
    fn a_new_scanout_of_the_same_size_replaces_the_presented_frame() {
        let _instance = INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
        TOP_LEFT.lock().unwrap().clear();
        VIDEO_ENABLED.store(true, Ordering::SeqCst);
        let bit = |id: c_uint| 1_u16 << id;
        let run = |held: u16, fields: usize| {
            *HELD.lock().unwrap() = held;
            for _ in 0..fields {
                // SAFETY: test frontend, content loaded.
                unsafe { retro_run() };
            }
            *TOP_LEFT.lock().unwrap().last().unwrap()
        };
        // SAFETY: a single-threaded test frontend calling the entry points in
        // the documented order with valid arguments.
        unsafe {
            retro_set_environment(Some(selective_video));
            retro_set_video_refresh(Some(top_left_video));
            retro_set_audio_sample_batch(Some(discarded_audio));
            retro_set_input_poll(Some(poll));
            retro_set_input_state(Some(held_input));
            retro_init();
            let game = sys::retro_game_info {
                path: core::ptr::null(),
                data: FIXTURE.as_ptr().cast(),
                size: FIXTURE.len(),
                meta: core::ptr::null(),
            };
            assert!(retro_load_game(&raw const game));
        }
        // The fixture's README: the top-left quadrant shows the buttons | 1 as
        // RGBA5551. RetroPad B and Up are N64 A and D-Up: 0x8801, (140, 0, 0).
        let first = run(
            bit(sys::RETRO_DEVICE_ID_JOYPAD_B) | bit(sys::RETRO_DEVICE_ID_JOYPAD_UP),
            8,
        );
        assert_eq!(first, (false, 320, 240, 0x8C_00_00));
        // RetroPad Y and L are N64 B and L: 0x4020 | 1 = 0x4021, (66, 0, 132).
        // Same size, new pixels. (Bit 0, C-Right, is always set by the `| 1`,
        // so it is not observable here.)
        let second = run(
            bit(sys::RETRO_DEVICE_ID_JOYPAD_Y) | bit(sys::RETRO_DEVICE_ID_JOYPAD_L),
            8,
        );
        assert_eq!(second, (false, 320, 240, 0x42_00_84));

        // Repeated hidden frames fit the same allocation. The frontend can
        // still redraw the delivered pixels until the next enabled callback.
        let delivered = frontend().shown.as_ptr();
        let calls = TOP_LEFT.lock().unwrap().len();
        VIDEO_ENABLED.store(false, Ordering::SeqCst);
        run(0, 8);
        assert_eq!(TOP_LEFT.lock().unwrap().len(), calls);
        {
            let state = frontend();
            assert_eq!(state.shown.as_ptr(), delivered);
            assert_eq!(state.shown[0] & 0x00ff_ffff, second.3);
            assert_eq!(state.deferred[0] & 0x00ff_ffff, 0);
        }
        // SAFETY: as above.
        unsafe {
            retro_unload_game();
            retro_deinit();
        }
    }

    /// Per run: a hash of the presented pixels and of the PCM delivered.
    static OBSERVED: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());
    static RUN_PCM: Mutex<Vec<i16>> = Mutex::new(Vec::new());

    fn hash<T: std::hash::Hash>(value: &T) -> u64 {
        use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
        BuildHasherDefault::<DefaultHasher>::default().hash_one(value)
    }

    unsafe extern "C" fn hashing_video(
        data: *const c_void,
        width: c_uint,
        height: c_uint,
        pitch: usize,
    ) {
        if data.is_null() {
            // The core never sends a null frame: recorded as a frame no field
            // can match, so the comparison fails instead of aborting.
            OBSERVED.lock().unwrap().push((0, 0));
            return;
        }
        // SAFETY: the core passes `height` rows of `pitch` bytes.
        let bytes =
            unsafe { core::slice::from_raw_parts(data.cast::<u8>(), pitch * height as usize) };
        let pcm = std::mem::take(&mut *RUN_PCM.lock().unwrap());
        OBSERVED
            .lock()
            .unwrap()
            .push((hash(&(width, height, bytes)), hash(&pcm)));
    }

    unsafe extern "C" fn collecting_audio(data: *const i16, frames: usize) -> usize {
        // SAFETY: the core passes `frames` interleaved stereo frames.
        let samples = unsafe { core::slice::from_raw_parts(data, frames * 2) };
        RUN_PCM.lock().unwrap().extend_from_slice(samples);
        frames
    }

    /// Run the core `fields` times; what each run presented and delivered.
    fn observe(fields: usize) -> Vec<(u64, u64)> {
        OBSERVED.lock().unwrap().clear();
        for _ in 0..fields {
            // SAFETY: test frontend, content loaded.
            unsafe { retro_run() };
        }
        OBSERVED.lock().unwrap().clone()
    }

    #[test]
    fn reset_and_state_load_through_the_entry_points_repeat_the_same_fields() {
        let _instance = INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
        RUN_PCM.lock().unwrap().clear();
        // SAFETY: a single-threaded test frontend calling the entry points in
        // the documented order with valid arguments.
        unsafe {
            retro_set_environment(Some(plain_environment));
            retro_set_video_refresh(Some(hashing_video));
            retro_set_audio_sample_batch(Some(collecting_audio));
            retro_set_input_poll(Some(poll));
            retro_set_input_state(Some(input));
            retro_init();
            let game = sys::retro_game_info {
                path: core::ptr::null(),
                data: FIXTURE.as_ptr().cast(),
                size: FIXTURE.len(),
                meta: core::ptr::null(),
            };
            assert!(retro_load_game(&raw const game));
        }
        let fresh = observe(4);
        // Not vacuous: the fixture delivers PCM, a different stretch of its
        // square wave each field. (Its picture changes only with input.)
        assert!(
            fresh
                .iter()
                .all(|(_, pcm)| *pcm != hash(&Vec::<i16>::new()))
        );
        assert_ne!(fresh[0].1, fresh[1].1);

        // SAFETY: as above.
        unsafe { retro_reset() };
        assert_eq!(observe(4), fresh, "after retro_reset");

        // SAFETY: as above.
        let mut state = vec![0; unsafe { retro_serialize_size() }];
        // SAFETY: as above.
        unsafe { retro_reset() };
        observe(1);
        // SAFETY: as above; `state` is a writable buffer of the size the core
        // asks for.
        assert!(unsafe { retro_serialize(state.as_mut_ptr().cast(), state.len()) });
        let continuation = observe(3);
        assert_eq!(continuation, fresh[1..], "the continuation of a reset run");
        // SAFETY: as above; `state` holds what the core serialized.
        assert!(unsafe { retro_unserialize(state.as_ptr().cast(), state.len()) });
        assert_eq!(observe(3), continuation, "after retro_unserialize");
        // SAFETY: as above.
        unsafe {
            retro_unload_game();
            retro_deinit();
        }
    }

    #[test]
    fn frontend_callbacks_may_reenter_the_core() {
        let _instance = INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
        // This test's own counts, whatever ran before it.
        for counter in [
            &SERIALIZE_SIZE,
            &VIDEO_FRAMES,
            &AUDIO_FRAMES,
            &INITIAL_AUDIO_FRAMES,
        ] {
            counter.store(0, Ordering::SeqCst);
        }
        ANNOUNCED_SAMPLE_RATE.store(0, Ordering::SeqCst);
        let (done, finished) = mpsc::channel();
        std::thread::spawn(move || {
            // SAFETY: a single-threaded test frontend calling the entry points
            // in the documented order with valid arguments.
            unsafe {
                retro_set_environment(Some(environment));
                retro_set_video_refresh(Some(video));
                retro_set_audio_sample_batch(Some(initial_audio));
                retro_set_input_poll(Some(poll));
                retro_set_input_state(Some(input));
                retro_init();
                let game = sys::retro_game_info {
                    path: core::ptr::null(),
                    data: FIXTURE.as_ptr().cast(),
                    size: FIXTURE.len(),
                    meta: core::ptr::null(),
                };
                assert!(retro_load_game(&raw const game));
                for _ in 0..4 {
                    retro_run();
                }
                retro_unload_game();
                retro_deinit();
            }
            done.send(()).unwrap();
        });
        finished
            .recv_timeout(Duration::from_secs(60))
            .expect("four runs complete: no lock is held across a frontend callback");
        assert_eq!(VIDEO_FRAMES.load(Ordering::SeqCst), 4);
        assert_eq!(INITIAL_AUDIO_FRAMES.load(Ordering::SeqCst), 0);
        assert!(AUDIO_FRAMES.load(Ordering::SeqCst) > 0);
        assert!(SERIALIZE_SIZE.load(Ordering::SeqCst) > 0);
        // cases/m1-input-video-audio: clock_hz 48,681,818 and 1,521 clocks per sample.
        assert_eq!(
            f64::from_bits(ANNOUNCED_SAMPLE_RATE.load(Ordering::SeqCst)),
            48_681_818.0 / 1_521.0
        );
    }
}
