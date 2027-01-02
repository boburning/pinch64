// SPDX-License-Identifier: GPL-3.0-or-later

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use crate::{
    ConsoleChoices, EditResult,
    progress::console,
    protection::Protection,
    settings::{Change, SettingsWrite},
    state_picture::{Pictures, StatePicture},
    states::{
        Kept, LeftOff, Mounted, STATE_SLOTS, Saved, State, StateFiles, UndoSave, Unkept, saved_at,
    },
};
use pinch64_core::{
    CartridgeImage, ControllerState, EepromActivity, EepromMode, Engine, GuestTime, SaveBoard,
    SnapshotBuild,
};
pub use pinch64_host::PortPresence as Presence;
use pinch64_host::cheats::{CheatFile, Cheats, LineError};
use pinch64_host::content::{self, ArchiveChoices, Content};
use pinch64_host::save_migration::Profile;
use pinch64_host::{
    AutoPakGame, ButtonLatch, ButtonRepeat, CapabilityFailure, CartridgeField, CartridgeSession,
    DeviceProfile, LaunchHardware, LaunchPlan, PaceDecision, Pacer, PakNote, PakSpace,
    PendingScanout, RdpDevice, RdpError, RenderScale, Renderer, WorkBudget, pace_for,
    pak_directory,
};
use pinch64_room::Code as RoomCode;
use pinch64_sdl::appearance::Appearance;
use pinch64_sdl::display::{GameSettings as GameDisplaySettings, Settings as DisplaySettings};
use pinch64_sdl::game_ports::GamePorts;
use pinch64_sdl::launch::{GameStart, Settings as LaunchSettings};
use pinch64_sdl::pad_order::{Guid, Order};
use pinch64_sdl::recent::{AddOn, CHEATS_LIMIT, Played, Transfer, Transfers};
use pinch64_sdl::setup::Setup;
use pinch64_sdl::speed::{SHORTCUTS, Settings as SpeedSettings, Shortcut};
use pinch64_sdl::stick_settings::Settings as StickSettings;
use pinch64_sdl::text_size::TextSize;
use pinch64_sdl::toggles::Settings as Toggles;
use pinch64_sdl::volume::Volume;
use pinch64_sdl::wider_view::WiderView;
use pinch64_sdl::{
    Unusable, gamepad, input,
    pad_bindings::{Bindings as PadBindings, GameBindings},
};
use sdl3::event::Event;
use sdl3::gamepad::{Axis, Button, Gamepad};
use sdl3::joystick::JoystickId;
use sdl3::keyboard::Scancode;
use sdl3::{EventPump, Sdl};

// Called after releasing the observation lock. Never wait for the UI to
// consume a notification, including during shutdown.
type Wake = dyn Fn() + Send;
struct Completed<'a> {
    exchange: &'a Exchange,
    wake: &'a Wake,
}

impl Drop for Completed<'_> {
    fn drop(&mut self) {
        // The observer can run before this thread exits. In particular,
        // Home may have no device timer to notice a failed worker later.
        if thread::panicking() {
            *self.exchange.observation() = Output::worker_failure();
        }
        (self.wake)();
    }
}

use crate::audio::{AudioBuffer, AudioHealth, DeviceOutput, Mixer, QueueHealth};
use crate::progress::{
    Progress, SaveHome, SyncFailure, WriteStatus, card_bytes, cheats, transfer_pak,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Home,
    Playing,
    Paused,
    Interrupted,
}

/// Frame advance. While a game is [`Phase::Playing`] with a hold, timed play
/// stops and each [`Action::Advance`] runs exactly one guest request: to the
/// next VI field start, or to the request budget while the VI is blank. A
/// field is a guest boundary, not necessarily a newly drawn game frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Hold {
    /// Requests run since the hold began.
    pub steps: u64,
    /// Steps that reached a VI field start.
    pub fields: u64,
    /// Whether the latest step ended without a field start.
    pub blank: bool,
}

/// Fast-forward while [`Player::set_fast_forward`] or the primary gamepad's
/// Back and right trigger chord holds it on. The guest runs exactly as at
/// 1x. The host stops waiting unless the profile sets a limit, mutes audio
/// and produces at most about one picture per 60 Hz host period.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FastForward {
    /// Guest time over host time in the latest complete measurement window.
    /// `None` until the first window completes.
    pub speed: Option<f32>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Pending {
    #[default]
    None,
    Opening,
    Pausing,
    Resuming,
    Returning,
    CapturingState,
    LoadingState,
    Choosing,
    ChangingPak,
    SavingSettings,
    InstallingCards,
    CopyingSaves,
    Recovering,
    Restarting,
    ConfirmingRecovery,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Recovery {
    #[default]
    None,
    Selecting,
    Imported,
    Invalid,
    Occupied,
    Storage,
    Unconfirmed,
    InUse,
    Changed,
    MissingCard,
    Incomplete,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum StateResult {
    #[default]
    Idle,
    Captured,
    Loaded,
    /// Loaded a state that another build of the emulation core saved. The
    /// game may not go on as it did there.
    LoadedOtherVersion,
    /// The game is back where it was before the last load.
    Undone,
    CaptureUnavailable,
    SavePending,
    ProtectProgress,
    LoadFailed,
    RecoverRenderer,
    Recovered,
    ProtectControllerPak,
    DifferentPaks,
    /// The same Paks would do, once controller 1's is out, as it was then.
    TakePakOut,
    /// The kept state is from another version, which saved states differently.
    OtherVersion,
    /// The kept state was saved with other launch hardware.
    OtherMemory,
    /// The kept state's file can't be read, or is damaged.
    Unreadable,
    /// The game or the player stopped soon after it last went on from there
    /// by itself. [`Action::Continue`] tries again.
    WentWrong,
    /// The game didn't go on by itself, because it couldn't be noted that it
    /// did. [`Action::Continue`] goes on without that.
    Unnoted,
    /// The file has another game than the one to go on in.
    OtherGame,
    /// The slot has the state again that its newest one replaced.
    SaveUndone,
    /// The slot has its newest state again.
    SaveRedone,
    /// Another window saved in the slot since this one last looked, so
    /// nothing changed.
    SlotChanged,
    /// The state that the slot's newest one replaced can't be read, or is
    /// damaged.
    EarlierUnreadable,
    /// Another window changed the slot, but this one still has the state that
    /// it shows there. Nothing changed.
    SlotTaken,
    /// The slot's files couldn't change.
    SlotFailed,
    /// Nothing was saved, because the slot has a protected state.
    SlotProtected,
    /// Saving can't replace the slot's state from now on.
    Protected,
    /// Saving can replace the slot's state again.
    Unprotected,
    /// The slot's state has its new name, or none.
    Renamed,
    Restarted,
    /// Still paused so the game can finish writing its Controller Pak on resume.
    RestartPakBusy,
    RestartFailed,
}

impl StateResult {
    /// Whether the game went to another point.
    fn moved(self) -> bool {
        matches!(self, Self::Loaded | Self::LoadedOtherVersion | Self::Undone)
    }

    /// Whether the slot has another state now.
    fn slot_moved(self) -> bool {
        matches!(self, Self::SaveUndone | Self::SaveRedone)
    }
}

/// What [`Action::UndoLoad`] would do.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum UndoLoad {
    #[default]
    Nothing,
    /// Go back to before the last load.
    Undo,
    /// Go back to before the last undo.
    Redo,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum PakResult {
    #[default]
    Idle,
    Removed,
    Inserted,
    Busy,
    Unavailable,
    SavePending,
    Locked,
    Unreadable,
    BusIdle,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Problem {
    #[default]
    None,
    ReadGame,
    Boot,
    Renderer,
    GameStopped,
    ReadSave,
    WriteSave,
    GameInUse,
    Worker,
    ReadControllerPak,
    ControllerPakInUse,
    ReadArchive,
    UnsupportedArchive,
    ArchiveLimit,
    ArchiveNoGame,
    ArchiveChanged,
    /// A destination changed after it was checked for a switch.
    SwitchChanged,
    /// No Vulkan driver was found, or none whose device can be used at all.
    NoGraphicsDriver,
    OptionalExpansionRenderer,
    UnmatchedSave,
    SaveSize,
    MissingCard,
    CardConflict,
    UnreadableCardBinding,
    BufferedEepromUnavailable,
    GameCardUnavailable,
    /// The profile drive ran out of space opening the game's own Controller Pak.
    GameCardDriveFull,
    MissingSaveWithHistory,
    MissingCardWithHistory,
    /// A Transfer Pak's Game Boy ROM or save could not be read, or the
    /// cartridge is not one Pinch64 supports.
    ReadGameBoy,
    MissingGameBoy,
    ChangedGameBoy,
    TransferPortEmpty,
    /// The same Game Boy cartridge was chosen for two Transfer Paks, or
    /// another window is using its save.
    GameBoyInUse,
    /// The patch can't be read, is damaged or makes no game.
    ReadPatch,
    /// The patch was made for another game or revision.
    OtherPatch,
    /// The cheat file can't be read or has no codes.
    ReadCheats,
    /// This line of the cheat file is not a code that this console can use.
    CheatLine(usize),
    /// No cheat in the file is turned on.
    NoCheats,
    /// The cheat file names other games or revisions than this one.
    OtherCheats,
    /// An ordinary save can't be copied for play with cheats.
    CheatCopy,
    /// The game's own saves for play with cheats can't be used.
    CheatSaves,
    /// No room was opened with another player.
    Room(RoomProblem),
}

/// The checked content and selected cheats. A multi-member archive with
/// no chosen member can only open its normal chooser, not resume a point.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SwitchIdentity {
    Image {
        source: [u8; 32],
        played: [u8; 32],
        cheats: Option<[u8; 32]>,
    },
    Archive,
}

/// Read-only checks made before ending a game in order to switch to another.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SwitchRefusal {
    Content(Problem),
    Changed,
    LeftOff,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MenuCommand {
    Voice(VoiceAction),
    #[default]
    None,
    TogglePause,
    Previous,
    Next,
    Activate,
    ScrollUp,
    ScrollDown,
    /// Back with the quick save shortcut, by default the right bumper,
    /// during play.
    QuickSave,
    /// Back with the quick load shortcut, by default the left bumper.
    QuickLoad,
    /// Back with the screenshot shortcut, by default the top face button
    /// (Y on Xbox-style pads).
    Screenshot,
    /// Back with the state slot shortcut, by default the left face button
    /// (X on Xbox-style pads).
    NextSlot,
    /// Back with the previous game shortcut, by default up on the D-pad.
    PreviousGame,
    /// Optional Back shortcut for holding or advancing one field.
    FrameAdvance,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ControllerMenu {
    Game,
    Pause,
    Archive,
    Recovery,
    /// Home while a launch failure waits to be read.
    Home,
    /// A game that opens.
    Opening,
}

/// A direction that the primary gamepad holds in a menu, and when it moves
/// again.
#[derive(Clone, Copy)]
struct MenuRepeat {
    menu: ControllerMenu,
    button: Button,
    due: Instant,
}

impl MenuRepeat {
    /// Long enough that a press meant once moves once.
    const FIRST: Duration = Duration::from_millis(400);
    const NEXT: Duration = Duration::from_millis(80);

    fn start(menu: ControllerMenu, button: Button, now: Instant) -> Option<Self> {
        let direction = matches!(
            button,
            Button::DPadUp | Button::DPadDown | Button::DPadLeft | Button::DPadRight
        );
        direction.then(|| Self {
            menu,
            button,
            due: now + Self::FIRST,
        })
    }

    /// The command that is due now. A late poll makes up for nothing.
    fn poll(&mut self, now: Instant) -> Option<MenuCommand> {
        (now >= self.due).then(|| {
            self.due = now + Self::NEXT;
            menu_command(self.menu, self.button)
        })
    }
}

fn menu_command(menu: ControllerMenu, button: Button) -> MenuCommand {
    // An opening is a menu of its own only so that no press or held direction
    // carries over into the menu after it.
    let menu = match menu {
        ControllerMenu::Opening => ControllerMenu::Pause,
        menu => menu,
    };
    match (menu, button) {
        (_, Button::Back) => MenuCommand::TogglePause,
        // A paused confirmation can have scrollable help above the
        // actions. Preserve both axes until the UI knows which is visible.
        (ControllerMenu::Pause | ControllerMenu::Recovery, Button::DPadUp) => MenuCommand::ScrollUp,
        (ControllerMenu::Pause | ControllerMenu::Recovery, Button::DPadDown) => {
            MenuCommand::ScrollDown
        }
        (ControllerMenu::Pause | ControllerMenu::Recovery, Button::DPadLeft)
        | (ControllerMenu::Archive, Button::DPadUp | Button::DPadLeft) => MenuCommand::Previous,
        (ControllerMenu::Pause | ControllerMenu::Recovery, Button::DPadRight)
        | (ControllerMenu::Archive, Button::DPadDown | Button::DPadRight) => MenuCommand::Next,
        (
            ControllerMenu::Pause
            | ControllerMenu::Archive
            | ControllerMenu::Recovery
            | ControllerMenu::Home,
            Button::South,
        ) => MenuCommand::Activate,
        _ => MenuCommand::None,
    }
}

// Numeric Vulkan properties and bounded renderer labels only. Never publish driver-provided strings.
#[derive(Clone, Copy, Default)]
pub struct VulkanDevice {
    pub api_version: u32,
    pub vendor_id: u32,
    pub device_id: u32,
    pub device_type: u32,
    pub driver_id: u32,
    pub driver_version: u32,
    pub rdram_imported: bool,
    pub profile: DeviceProfile,
    // 0 without a renderer.
    pub render_scale: u32,
}

impl VulkanDevice {
    /// The computer's processor draws the picture, without a graphics card.
    #[must_use]
    pub fn is_software(&self) -> bool {
        // VK_PHYSICAL_DEVICE_TYPE_CPU
        self.device_type == 4
    }

    fn attached(session: &CartridgeSession) -> Option<Self> {
        let device = session.renderer_device()?;
        Some(Self {
            api_version: device.api_version,
            vendor_id: device.vendor_id,
            device_id: device.device_id,
            device_type: device.device_type,
            driver_id: device.driver_id,
            driver_version: device.driver_version,
            rdram_imported: device.rdram_imported,
            profile: device.profile,
            render_scale: session.render_scale().map_or(0, RenderScale::factor),
        })
    }
}

/// Scope of an observation. IDs are local to one Player. A command changes
/// request synchronously on acceptance. The field counts guest progress.
/// A completed picture can follow later, with its own [field](Frame::field)
/// in this session and timeline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Revision {
    pub request: u64,
    pub session: u64,
    pub timeline: u64,
    pub field: u64,
}

/// Owned, bounded handoff. A dark field or retired timeline explicitly clears
/// the last image. No change means the adapter can retain its current image.
#[derive(Default)]
pub enum FrameUpdate {
    #[default]
    Unchanged,
    Clear,
    Replace(Frame),
}

/// A resolved preference for the next launch. No accessory file has
/// been opened or locked by this observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortPlan {
    pub presence: Presence,
    pub pak: PakChoice,
    /// One-based shared card number. A dedicated game card has no number.
    pub card: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GameSettings {
    pub presence: [Option<Presence>; gamepad::PORTS],
    pub paks: [GameChoice; gamepad::PORTS],
}

impl From<GamePorts> for GameSettings {
    fn from(ports: GamePorts) -> Self {
        Self {
            presence: ports.presence,
            paks: ports
                .paks
                .map(|code| match code.and_then(GamePorts::card_index) {
                    Some(index) => GameChoice::MountedCard(index),
                    None => GameChoice::Pak(code.and_then(PakPreference::decode)),
                }),
        }
    }
}

/// The cheat file of an open game, as it was read at the start.
#[derive(Clone, Debug)]
pub struct GameCheats {
    pub file: PathBuf,
    pub list: Arc<CheatFile>,
    /// The names of the cheats that are on.
    pub on: Vec<String>,
    /// How many codes are active, those without a name included.
    pub codes: usize,
}

pub struct Observation {
    /// Requested for the next open of this game.
    pub console: ConsoleChoices,
    /// The running hardware stays fixed through settings edits and Restart.
    pub active_console: ConsoleChoices,
    pub movie: MovieStatus,
    pub practicing: bool,
    pub practice_failed: bool,
    /// Matched requests and total trace rows, including requests with no field.
    pub movie_position: Option<(u32, u32)>,
    pub revision: Revision,
    pub phase: Phase,
    pub pending: Pending,
    /// Delivered once, on the observation which publishes the new setting
    /// or reports a failed write. Until then SavingSettings reserves the player.
    pub edit_result: Option<EditResult>,
    /// Delivered once, including any slots filled before a partial failure.
    pub card_install: Option<crate::CardInstall>,
    pub problem: Problem,
    pub archive_labels: Arc<[String]>,
    pub menu_commands: Vec<MenuCommand>,
    pub quit_requested: bool,
    pub controller_pause_available: bool,
    pub save_blocked: bool,
    pub save_programming: bool,
    pub eeprom_writes_accepted: u64,
    pub eeprom_writes_busy: u64,
    pub eeprom_reads_busy: u64,
    pub buffered_eeprom: bool,
    pub conflicts: u32,
    pub writes: WriteStatus,
    pub save_digest: [u8; 32],
    /// The game's file, which `save_digest` differs from under a patch.
    /// In a room, both name the patched game.
    pub source_digest: [u8; 32],
    /// The cheats of a game opened with a cheat file. It keeps its progress
    /// apart, even with all of them off.
    pub cheats: Option<Arc<GameCheats>>,
    /// How the frontend should draw the picture: the game's own settings, or
    /// else the shared ones. The service reads only the resolution, when a
    /// game opens, and that decides the size of its frames. It uses none of
    /// the others.
    pub display: DisplaySettings,
    /// Whether the open game uses display settings of its own. None without a
    /// game, or if its file can't be used, so it has the shared ones.
    pub own_display: Option<bool>,
    /// The open game uses the shared display settings and keeps its own.
    pub own_display_kept: bool,
    /// Why the game's own display settings can't be used. No display setting
    /// can change then, until [`Player::repair_own_display`].
    pub display_problem: Option<Unusable>,
    /// Where the open game starts when it opens next. None without a game, or
    /// if its file can't be used, so it starts like every other.
    pub game_start: Option<GameStart>,
    /// Why the game's own choice for that can't be used.
    pub game_start_problem: Option<Unusable>,
    /// Whether the open game shows more of its 3D scenes at both sides. None
    /// without a game, in a room, or if the game's file can't be used, and then
    /// it doesn't.
    pub wider_view: Option<WiderView>,
    /// Why the game's own choice for that can't be used.
    pub wider_view_problem: Option<Unusable>,
    /// What runs the open game. None without one.
    pub engine: Option<EngineUse>,
    /// The open game asked for double resolution, but its renderer could
    /// only start at the original one.
    pub double_refused: bool,
    /// Whether the open game uses gamepad buttons of its own. None without a
    /// game, or if its file can't be used, so it has the shared ones.
    pub own_buttons: Option<bool>,
    /// The open game uses the shared gamepad buttons and keeps its own.
    pub own_buttons_kept: bool,
    /// Why the game's own gamepad buttons can't be used. No button can change
    /// then, until [`Player::repair_own_buttons`].
    pub buttons_problem: Option<Unusable>,
    /// How loud the sound is, as set by [`Player::set_volume`].
    pub volume: Volume,
    pub audio_unavailable: bool,
    pub audio_health: AudioHealth,
    pub pacing_health: PacingHealth,
    pub worker_run: WorkerRun,
    pub input_digest: Option<[u8; 32]>,
    pub keyboard_sampling: InputSampling,
    pub gamepad_sampling: InputSampling,
    /// Effective RSP policy in the active machine, including runtime overrides.
    pub native_rsp: Option<bool>,
    pub window_guest_ns: u64,
    pub window_work_ns: u64,
    pub sustained_over_budget: bool,
    pub vulkan: Option<VulkanDevice>,
    pub renderer_refusal: Option<CapabilityFailure>,
    pub pause_on_disconnect: bool,
    pub requested_expansion: Option<bool>,
    pub expansion_active: bool,
    pub television: Option<pinch64_core::Television>,
    pub expansion_conflict: bool,
    /// See [`CartridgeSession::has_changed_boot_code`].
    pub changed_boot_code: bool,
    /// The game has for [`SHORT_FIELD_TICKS`] set fields far shorter than
    /// any television's, so its picture can stay black.
    pub short_fields: bool,
    /// See [`CartridgeSession::may_be_cut_off`]. Never for a patched game.
    pub may_be_cut_off: bool,
    pub save_board: Option<SaveBoard>,
    pub presence: [Presence; gamepad::PORTS],
    pub game_settings: Option<GameSettings>,
    /// Why the game's own connections and Paks can't be used. None of them
    /// can change then, until [`Player::repair_game_ports`].
    pub game_settings_problem: Option<Unusable>,
    /// Available while paused with readable game settings, until a failed
    /// edit makes the next launch uncertain. A card conflict can still
    /// prevent these choices from being used together.
    pub next_ports: Option<[PortPlan; gamepad::PORTS]>,
    pub missing_save_card: Option<u32>,
    pub game_card_available: bool,
    pub card_risk: CardRisk,
    pub auto_paks: [PakChoice; gamepad::PORTS],
    pub session_ports: u32,
    pub session_paks: u32,
    pub requested_paks: [PakPreference; gamepad::PORTS],
    /// Private local paths of the Game Boy ROMs chosen for each
    /// controller's Transfer Pak at the next launch from Home. Exclude
    /// from reports.
    pub requested_game_boys: [Option<PathBuf>; gamepad::PORTS],
    /// The mounted cartridges, including those without battery RAM.
    pub transfers: Transfers,
    /// The active session's Transfer Pak saves, by the ROM's SHA-256.
    pub game_boy_saves: [Option<Arc<str>>; gamepad::PORTS],
    /// One-based card number and two one-based ports.
    pub next_card_conflict: Option<[u8; 3]>,
    pub cards: [u8; gamepad::PORTS],
    pub space: [Option<PakSpace>; gamepad::PORTS],
    pub notes: [[PakNote; 16]; gamepad::PORTS],
    pub voice: Option<VoiceFeedback>,
    /// An automatic device yielded to a recorded setup.
    pub recorded_layout: bool,
    pub installed_paks: [PakChoice; gamepad::PORTS],
    pub gamepad_revision: u32,
    /// A bit for each port whose left stick is tilted at least half way, on
    /// Home or while paused.
    pub moving_gamepad_sticks: u32,
    pub missing_gamepads: u32,
    pub reconnect_port: Option<usize>,
    /// The names of connected controllers that can't be used, because their
    /// buttons aren't known. A name can be empty. They have no port and don't
    /// change `gamepad_revision`.
    pub unknown_controllers: Arc<[String]>,
    /// The slot that saving and loading a state use, from 0.
    pub state_slot: usize,
    /// Whether that slot has a state, from this session or an earlier one.
    pub has_state: bool,
    /// When it was saved, as a local date and time, or empty.
    pub state_saved: Arc<str>,
    /// The name that the player gave that state, or empty.
    pub state_name: Arc<str>,
    /// Not zero when the newest state of a slot could not be written to the
    /// profile, so that it ends with the session, or when a game ended and
    /// that point could not be kept. Each failed write has a
    /// higher number. It stays on Home after a session that ended with a
    /// failure.
    pub state_unkept: u32,
    /// How often [`Action::End`] left this game open because the point where
    /// it would have ended could not be captured or written.
    pub unkept_ends: u32,
    /// Whether that is so for the current slot.
    pub slot_unkept: bool,
    /// What the game looked like when the current slot's state was saved.
    pub state_picture: Option<Arc<StatePicture>>,
    pub undo_load: UndoLoad,
    /// Whether the current slot's last save can be undone or redone.
    pub undo_save: UndoSave,
    /// Whether saving can replace the current slot's state.
    pub protection: Protection,
    /// When the game ended last, if [`Action::Continue`] can go on from
    /// there. Decided at the open and at each pause.
    pub left_off: Option<Arc<str>>,
    pub state_result: StateResult,
    pub pak_result: PakResult,
    pub recovery: Recovery,
    /// Whether the observed recovery concerns a Controller Pak.
    pub card_recovery: bool,
    /// Private local paths, only during ConfirmingRecovery. Exclude from reports.
    pub recovery_paths: Option<Arc<crate::RecoveryPaths>>,
    pub save_copy: Option<Result<u32, ()>>,
    pub copy_target: Option<Profile>,
    pub guest_ticks: u64,
    pub picture: Picture,
    pub frame: FrameUpdate,
    /// Frame advance while playing. See [`Hold`].
    pub hold: Option<Hold>,
    /// Play that pauses itself at a Pak change. See
    /// [`Action::ResumeForPaks`].
    pub pak_run: bool,
    /// Fast-forward while playing. See [`FastForward`].
    pub fast_forward: Option<FastForward>,
    /// Slow motion while playing. See [`Player::set_slow_motion`].
    pub slow_motion: bool,
    /// Going back while playing. See [`Player::set_rewind`].
    pub rewind: Option<Rewinding>,
    /// The room with another player that the game is played in, or that is
    /// being set up. See [`Player::open_room`].
    pub room: Option<RoomView>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PakChoice {
    #[default]
    NoPak,
    Controller,
    Rumble,
    /// Dedicated game binding. The installed guest device is a Controller Pak.
    GameCard,
    /// A Transfer Pak, holding the Game Boy cartridge chosen for the port
    /// with [`Player::set_transfer_pak`], or empty. Recent games remember this
    /// independently of the profile settings.
    Transfer,
    /// Window-only port replacement. The N64 Mouse has no Pak slot.
    Mouse,
    /// Window-only replacement for controller 2, 3 or 4.
    Voice,
}

/// Home and title preferences are resolved before opening any card file.
/// Live swaps and restored topology only use concrete PakChoice values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PakPreference {
    Auto,
    Manual(PakChoice),
}

impl PakPreference {
    fn decode(code: u8) -> Option<Self> {
        if code == Setup::AUTO_PAK {
            Some(Self::Auto)
        } else {
            Some(Self::Manual(match code {
                0 => PakChoice::NoPak,
                1 => PakChoice::Controller,
                2 => PakChoice::Rumble,
                _ => return None,
            }))
        }
    }

    fn code(self) -> u8 {
        match self {
            Self::Auto => Setup::AUTO_PAK,
            Self::Manual(pak) => pak as u8,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameChoice {
    Connection(Option<Presence>),
    Pak(Option<PakPreference>),
    MountedCard(usize),
}

impl PakChoice {
    // Keep the previous Auto device as restore authority. Resolve the fresh
    // slot only after checking saved choices, assignments and overrides.
    fn fresh_auto(self) -> Self {
        match self {
            Self::Transfer => Self::NoPak,
            other => other,
        }
    }

    fn recommendations(game: AutoPakGame, reserved: [bool; 4]) -> [Self; 4] {
        use pinch64_host::{AutoPak, SpecialDevice};
        let mut choices = AutoPak::at_launch(game).map(Self::automatic);
        if let Some((port, device)) = AutoPak::recorded_device(game, [true; 4]) {
            choices[port] = match device {
                SpecialDevice::EmptyTransfer => Self::Transfer,
                // An ordinary controller keeps what Auto gives it.
                _ if reserved[port] => choices[port],
                SpecialDevice::RequiredVoice => Self::Voice,
                SpecialDevice::OptionalMouse => Self::Mouse,
            };
        }
        choices
    }

    fn automatic(recommendation: pinch64_host::AutoPak) -> Self {
        match recommendation {
            pinch64_host::AutoPak::Empty => Self::NoPak,
            pinch64_host::AutoPak::ControllerSave | pinch64_host::AutoPak::PossibleSave => {
                Self::GameCard
            }
            pinch64_host::AutoPak::OptionalRumble => Self::Rumble,
        }
    }

    pub(crate) fn installed(session: &CartridgeSession) -> [Self; gamepad::PORTS] {
        std::array::from_fn(|port| {
            if session.machine().mouse_port() == Some(port) {
                Self::Mouse
            } else if session.machine().voice_unit_port() == Some(port) {
                Self::Voice
            } else if card_bytes(session, port).is_some() {
                Self::Controller
            } else if motor(session, port).is_some() {
                Self::Rumble
            } else if transfer_pak(session, port).is_some() {
                Self::Transfer
            } else {
                Self::NoPak
            }
        })
    }
}

fn motor(session: &CartridgeSession, port: usize) -> Option<bool> {
    if port == 0 {
        session.rumble()
    } else {
        session.extra_rumble(port)
    }
}

pub enum Action {
    Open(OpenGame),
    SaveSettings(SettingsWrite),
    CreateCard {
        profile: PathBuf,
    },
    ImportCards {
        profile: PathBuf,
        source: PathBuf,
    },
    Select {
        request: u64,
        index: usize,
    },
    RecoverCard {
        profile: PathBuf,
        source: PathBuf,
    },
    /// Only the operation whose media comparison the user reviewed.
    ConfirmRecovery {
        request: u64,
    },
    CancelChoice {
        request: u64,
    },
    Pause,
    Resume,
    ResumeForPaks,
    Restart,
    RecordMovie,
    WatchMovie(u32),
    Practice,
    ReturnToMovie,
    StopMovie,
    /// In a room, go on without the players whose link is cut, or who are silent
    /// at the host.
    GoOnAlone,
    /// In a room whose progress this player keeps, copy it into a new folder
    /// in `parent`. [`RoomView::copy`] has the result.
    CopyTogether {
        parent: PathBuf,
    },
    Return {
        /// Also with a write that the game has not finished. In a room, also
        /// with progress that can't be written; without it, the room stays
        /// open then, and [`RoomView::refused_ends`] counts that.
        discard_programming: bool,
    },
    /// End the game like [`Action::Return`], but only once the point where it
    /// ends is captured and written, if it leaves one. Otherwise it stays open, and
    /// [`Observation::unkept_ends`] counts that. An end refused in play
    /// pauses the game.
    End {
        /// Also without that point. The player knows, so Home doesn't say it.
        /// Only for a paused or stopped game.
        lose_place: bool,
    },
    CopySaves {
        parent: PathBuf,
        end_after_copy: bool,
        /// Another emulator's files instead of a Pinch64 copy.
        export: Option<Profile>,
    },
    ChangePak(usize, PakChoice, usize),
    /// From [`Player::change_cheats`]. Applies in order with the requests
    /// after it, such as Resume.
    SetCheats(Cheats),
    CaptureState,
    LoadState,
    /// Return to where the game was before the last load, or before the
    /// last undo. Only this session has that point.
    UndoLoad,
    /// Give the current slot back the state that its newest one replaced, or
    /// the newest one again. The game stays where it is.
    UndoSave,
    /// Name the current slot's state, or take its name away with an empty
    /// text. One that [`crate::state_name_fits`] refuses loses its end.
    RenameState(String),
    /// Protect the current slot's state from replacement, or stop that. The
    /// game stays where it is.
    ProtectState(bool),
    /// Go on from where this game ended last.
    Continue,
    /// While playing, hold timed play, or run one guest request if already
    /// held. Game input stays live, so the step uses the controls held now.
    Advance,
}

enum Start {
    Play,
    Paused,
    AwaitWindow(Receiver<()>),
    /// Paused where the game with this digest ended last. If that can't be,
    /// paused at its beginning, with the reason in
    /// [`Observation::state_result`].
    LeftOff([u8; 32]),
    /// Before boot, revalidate the exact image and selected cheats checked
    /// while the other game was still open. Only then start or continue.
    Switch(Box<SwitchStart>),
    /// Paused where the game ended last, as above, or playing from its
    /// beginning if it never ended. That waits for the window if there is one
    /// to wait for.
    Resume(Option<Receiver<()>>),
    /// As above or from its beginning, whichever the game's own choice is, or
    /// else the one for every game.
    Chosen(LaunchSettings, Option<Receiver<()>>),
}

/// Only switching needs these digests. Keep their storage out of every
/// queued Action, including ordinary input and progress commands.
struct SwitchStart {
    identity: SwitchIdentity,
    left_off: Option<[u8; 32]>,
}

impl Start {
    fn resolved(self, own: Option<GameStart>) -> Self {
        match self {
            Self::Chosen(shared, wait) if own.unwrap_or_default().resumes(shared) => {
                Self::Resume(wait)
            }
            Self::Chosen(_, Some(wait)) => Self::AwaitWindow(wait),
            Self::Chosen(_, None) => Self::Play,
            Self::Switch(checked) => checked.left_off.map_or(Self::Play, Self::LeftOff),
            start => start,
        }
    }
}

/// Which engine a game opens on, and who chose it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EngineChoice {
    /// The player's own.
    Default(Engine),
    /// A developer's, to compare a fault on both. No setting offers this.
    Forced(Engine),
}

impl EngineChoice {
    /// The fast engine where it is qualified (decision D34).
    const DEFAULT: Self = Self::Default(if cfg!(target_arch = "x86_64") {
        Engine::Fast
    } else {
        Engine::Exact
    });

    /// For a game alone and for a room. A room's contract names the engine's
    /// timing, so players with different ones don't start.
    fn at_launch() -> Self {
        let forced = std::env::var_os("PINCH64_ENGINE");
        forced.map_or(Self::DEFAULT, |name| Self::named(&name.to_string_lossy()))
    }

    fn named(name: &str) -> Self {
        match name {
            "accurate" => Self::Forced(Engine::Exact),
            "fast" => Self::Forced(Engine::Fast),
            _ => {
                report_error!("PINCH64_ENGINE is neither accurate nor fast, so it has no effect");
                Self::DEFAULT
            }
        }
    }

    pub fn engine(self) -> Engine {
        let (Self::Default(engine) | Self::Forced(engine)) = self;
        engine
    }
}

/// The engine that was to run the open game, and the one that runs it now. The
/// fast one takes over once the game's code is in RDRAM.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EngineUse {
    pub chosen: EngineChoice,
    pub running: Engine,
    /// Engine in the last state this game successfully loaded, including
    /// Continue, undo and redo. A new game or restart clears it.
    pub last_restore: Option<Engine>,
}

/// The same ordinary starts are available with remembered accessories.
pub enum RecentStart {
    Chosen {
        startup: bool,
    },
    Continue([u8; 32]),
    Beginning,
    Switch {
        identity: SwitchIdentity,
        left_off: Option<[u8; 32]>,
    },
}

pub struct OpenGame {
    reserved_pads: [bool; gamepad::PORTS],
    remembered: Transfers,
    transfer_game: Option<Box<[u8; 32]>>,
    card_serial: u64,
    start: Start,
    eeprom_mode: EepromMode,
    recovery: Option<PathBuf>,
    game: PathBuf,
    /// A patch applies to `game` before anything else looks at it.
    add_on: Option<AddOn>,
    profile: PathBuf,
    /// The settings shared by every game, for one without its own.
    display: DisplaySettings,
    expansion: Option<bool>,
    presence: [Presence; gamepad::PORTS],
    session_ports: u32,
    session_paks: u32,
    requested_paks: [PakPreference; gamepad::PORTS],
    game_boys: [Option<PathBuf>; gamepad::PORTS],
    /// Play with another player, apart from the profile's progress.
    room: Option<Box<room::Request>>,
}

/// Remembered Paks outrank game and profile settings, but an explicit
/// Home choice wins. Preview, switch preflight and launch use the same rule.
fn restore_transfer(
    paks: &mut [PakPreference; gamepad::PORTS],
    overrides: &mut u32,
    port: usize,
) -> bool {
    if *overrides & (1 << port) != 0 {
        return false;
    }
    *overrides |= 1 << port;
    paks[port] = PakPreference::Manual(PakChoice::Transfer);
    true
}

impl OpenGame {
    fn restore_transfers(&mut self) {
        for (port, pak) in self.remembered.iter().enumerate() {
            let Some(pak) = pak else { continue };
            if !restore_transfer(&mut self.requested_paks, &mut self.session_paks, port) {
                continue;
            }
            self.game_boys[port] = match pak {
                Transfer::Empty => None,
                Transfer::Cartridge { path, .. } => Some(path.clone()),
            };
        }
    }

    /// Nothing of this player's or its profile's comes into a room.
    fn for_room(game: PathBuf) -> Self {
        Self {
            reserved_pads: [false; 4],
            remembered: Default::default(),
            transfer_game: None,
            card_serial: 0,
            start: Start::Play,
            eeprom_mode: EepromMode::Timed,
            recovery: None,
            game,
            add_on: None,
            profile: PathBuf::new(),
            display: DisplaySettings::default(),
            expansion: None,
            presence: [Presence::Empty; gamepad::PORTS],
            session_ports: 0,
            session_paks: 0,
            requested_paks: [PakPreference::Manual(PakChoice::NoPak); gamepad::PORTS],
            game_boys: Default::default(),
            room: None,
        }
    }
}

/// The effective next launch in this window. Live swaps and the
/// running session's controller presence do not affect these choices.
struct LaunchPorts {
    auto_device: Option<(usize, PakChoice)>,
    presence: [Presence; gamepad::PORTS],
    paks: [PakChoice; gamepad::PORTS],
    assigned: [Option<usize>; gamepad::PORTS],
}

impl LaunchPorts {
    fn disabled_transfer(&self, requests: [PakPreference; gamepad::PORTS]) -> bool {
        requests.iter().enumerate().any(|(port, pak)| {
            *pak == PakPreference::Manual(PakChoice::Transfer)
                && self.presence[port] == Presence::Empty
        })
    }

    /// A damaged title file can hide a binding to a different card.
    /// Explicit window overrides do not depend on that title setting.
    fn unreadable_binding(&self, game_ports: Option<GamePorts>, session_paks: u32) -> bool {
        game_ports.is_none()
            && self.paks.iter().enumerate().any(|(port, pak)| {
                matches!(pak, PakChoice::Controller | PakChoice::GameCard)
                    && session_paks & (1 << port) == 0
            })
    }

    fn plans(&self) -> [PortPlan; gamepad::PORTS] {
        std::array::from_fn(|port| PortPlan {
            presence: self.presence[port],
            pak: self.paks[port],
            card: (self.paks[port] == PakChoice::Controller)
                .then(|| (self.assigned[port].unwrap_or(port) + 1) as u8),
        })
    }

    fn resolve(
        home_presence: [Presence; gamepad::PORTS],
        session_ports: u32,
        requested_paks: [PakPreference; gamepad::PORTS],
        session_paks: u32,
        game_ports: Option<GamePorts>,
        automatic: [PakChoice; gamepad::PORTS],
    ) -> Self {
        let presence = std::array::from_fn(|port| {
            Presence::resolve(
                (session_ports & (1 << port) != 0).then_some(home_presence[port]),
                game_ports.and_then(|settings| settings.presence[port]),
                home_presence[port],
            )
        });
        let mut auto_device = None;
        let mut assigned = [None; gamepad::PORTS];
        // Retain the setup choice without locking a card for a port
        // explicitly disabled for the whole session.
        let paks = std::array::from_fn(|port| {
            if presence[port] == Presence::Empty {
                return PakChoice::NoPak;
            }
            let home = requested_paks[port];
            let preference = if session_paks & (1 << port) != 0 {
                home
            } else {
                let saved = game_ports.and_then(|settings| settings.paks[port]);
                if let Some(card) = saved.and_then(GamePorts::card_index) {
                    assigned[port] = Some(card);
                    return PakChoice::Controller;
                }
                saved.and_then(PakPreference::decode).unwrap_or(home)
            };
            match preference {
                PakPreference::Auto => {
                    let device = automatic[port];
                    if game_ports.is_none()
                        && matches!(
                            device,
                            PakChoice::Voice | PakChoice::Mouse | PakChoice::Transfer
                        )
                    {
                        // Unreadable settings may conceal a saved assignment.
                        return PakChoice::NoPak;
                    }
                    if matches!(device, PakChoice::Voice | PakChoice::Mouse)
                        && (presence[port] == Presence::Connected
                            || requested_paks.contains(&PakPreference::Manual(device)))
                    {
                        // Auto gives an ordinary controller here a Rumble
                        // Pak if controller 1 gets one.
                        return match automatic[0] {
                            PakChoice::Rumble => PakChoice::Rumble,
                            _ => PakChoice::NoPak,
                        };
                    }
                    if matches!(
                        device,
                        PakChoice::Voice | PakChoice::Mouse | PakChoice::Transfer
                    ) {
                        auto_device = Some((port, device));
                    }
                    device.fresh_auto()
                }
                PakPreference::Manual(choice) => choice,
            }
        });
        Self {
            auto_device,
            presence,
            paks,
            assigned,
        }
    }
}

type Ports = [Option<ControllerState>; gamepad::PORTS];

/// Whether the game's controls, speed chords and rumble follow the host
/// devices. A quick save during play keeps them live. A disconnect
/// pause seen during it waits for it to finish.
fn controls_live(phase: Phase, pending: Pending) -> bool {
    phase == Phase::Playing && matches!(pending, Pending::None | Pending::CapturingState)
}

fn release_controls(ports: &mut Ports) {
    // A focus change releases controls without unplugging their guest ports.
    for controller in ports.iter_mut().flatten() {
        *controller = ControllerState::default();
    }
}

/// Create the game's renderer with `create`, at double resolution if asked.
/// If that cannot start, retry at the original one and return the result of
/// that attempt.
fn start_renderer<R>(
    double: bool,
    create: impl Fn(RenderScale) -> Result<R, RdpError>,
) -> Result<R, RdpError> {
    if double {
        match create(RenderScale::Double) {
            Ok(renderer) => return Ok(renderer),
            Err(error) => report_error!("start 2x renderer, trying 1x: {error}"),
        }
    }
    create(RenderScale::Native)
}

pub struct Frame {
    /// Field that produced these pixels, even if the guest has moved on.
    pub field: u64,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<[u8; 4]>,
    /// The game had a wider view in that field, for a picture of 16:9 instead
    /// of 4:3. It can have drawn this one a few fields before.
    pub wider: bool,
}

#[derive(Default, Clone, Copy)]
pub struct PacingHealth {
    pub requests: u64,
    /// Fast-forward steps. They advance guest time outside `requests`.
    pub uncapped_requests: u64,
    /// Slow-motion steps, also outside `requests`.
    pub slow_requests: u64,
    pub late_requests: u64,
    pub rebases: u64,
    pub max_late_ns: u64,
    pub work_ns: u64,
    pub requested_wait_ns: u64,
    pub elapsed_wait_ns: u64,
}

impl PacingHealth {
    /// Most of this game's fields came late, after enough of them to leave its
    /// start behind.
    #[must_use]
    pub fn runs_slowly(&self) -> bool {
        self.requests >= 300 && self.late_requests > self.requests / 2
    }

    fn step(&mut self, decision: PaceDecision, work: Duration) {
        self.requests += 1;
        self.late_requests += u64::from(!decision.late.is_zero());
        self.rebases += u64::from(decision.rebased);
        self.max_late_ns = self.max_late_ns.max(decision.late.as_nanos() as u64);
        self.work_ns += work.as_nanos() as u64;
    }

    fn wait(&mut self, requested: Duration, elapsed: Duration) {
        self.requested_wait_ns += requested.as_nanos() as u64;
        self.elapsed_wait_ns += elapsed.as_nanos() as u64;
    }
}

/// One uninterrupted run. A short step can still finish late after an
/// earlier delay. Keep request cost separate from the scheduler's lag.
#[derive(Default, Clone, Copy)]
pub struct WorkerRun {
    pub requests: u64,
    /// Guest clock advance in just these paced requests.
    pub guest_ticks: u64,
    pub work_over_period: u64,
    pub work_over_two_periods: u64,
    pub work_over_four_periods: u64,
    pub max_work_ns: u64,
    pub max_work_request: u64,
    pub late_requests: u64,
    pub late_bursts: u64,
    pub consecutive_late: u64,
    pub longest_late_burst: u64,
    pub max_late_ns: u64,
    pub max_late_request: u64,
    /// Total lag by which rebases moved the schedule forward.
    pub rebased_late_ns: u64,
    /// Lag left to repay after the last completion, zero after a rebase.
    pub remaining_late_ns: u64,
}

impl WorkerRun {
    fn observe(
        &mut self,
        request: u64,
        ticks: u64,
        period: Duration,
        work: Duration,
        decision: PaceDecision,
    ) {
        self.requests += 1;
        self.guest_ticks += ticks;
        self.work_over_period += u64::from(work > period);
        self.work_over_two_periods += u64::from(work > period * 2);
        self.work_over_four_periods += u64::from(work > period * 4);
        let work_ns = work.as_nanos() as u64;
        if self.requests == 1 || work_ns > self.max_work_ns {
            self.max_work_ns = work_ns;
            self.max_work_request = request;
        }
        let late_ns = decision.late.as_nanos() as u64;
        self.remaining_late_ns = if decision.rebased {
            self.rebased_late_ns += late_ns;
            0
        } else {
            late_ns
        };
        if decision.late.is_zero() {
            self.consecutive_late = 0;
            return;
        }
        // A rebase moves the next deadline. It doesn't make this or the
        // following request on time.
        self.late_requests += 1;
        self.late_bursts += u64::from(self.consecutive_late == 0);
        self.consecutive_late += 1;
        self.longest_late_burst = self.longest_late_burst.max(self.consecutive_late);
        if late_ns > self.max_late_ns {
            self.max_late_ns = late_ns;
            self.max_late_request = request;
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CardRisk {
    #[default]
    None,
    Format(u32),
    Note(u32),
}

impl CardRisk {
    fn port(self) -> u32 {
        match self {
            Self::None => 0,
            Self::Format(port) | Self::Note(port) => port,
        }
    }
}

#[derive(Default)]
struct Output {
    console_profile: Option<PathBuf>,
    console: ConsoleChoices,
    active_console: ConsoleChoices,
    voice: voice::Picker,
    playback: Option<movie::PlaybackOutput>,
    movie: MovieStatus,
    settings: Option<(EditResult, Change)>,
    card_install: Option<crate::CardInstall>,
    audio_health: AudioHealth,
    pacing_health: PacingHealth,
    worker_run: WorkerRun,
    input_digest: Option<pinch64_host::InputDigest>,
    keyboard_sampling: InputSampling,
    gamepad_sampling: InputSampling,
    native_rsp: Option<bool>,
    work_budget: WorkBudget,
    vulkan: Option<VulkanDevice>,
    renderer_refusal: Option<CapabilityFailure>,
    phase: Phase,
    pending: Pending,
    problem: Problem,
    save_blocked: bool,
    save_programming: bool,
    eeprom_activity: EepromActivity,
    buffered_eeprom: bool,
    conflicts: u32,
    writes: WriteStatus,
    save_digest: [u8; 32],
    source_digest: [u8; 32],
    cheats: Option<Arc<GameCheats>>,
    expansion_active: bool,
    television: Option<pinch64_core::Television>,
    expansion_conflict: bool,
    changed_boot_code: bool,
    may_be_cut_off: bool,
    save_board: Option<SaveBoard>,
    auto_pak_game: AutoPakGame,
    active_presence: [Presence; gamepad::PORTS],
    game_ports: Option<GamePorts>,
    game_ports_problem: Option<Unusable>,
    game_ports_uncertain: bool,
    pub(crate) game_display: GameDisplay,
    game_start: Option<GameStart>,
    game_start_problem: Option<Unusable>,
    wider_view: GameView,
    engine: Option<EngineUse>,
    double_refused: bool,
    game_buttons: GameButtons,
    game_card_available: bool,
    card_risk: CardRisk,
    cards: [u8; gamepad::PORTS],
    space: [Option<PakSpace>; gamepad::PORTS],
    notes: [[PakNote; 16]; gamepad::PORTS],
    recorded_layout: bool,
    installed_paks: [PakChoice; gamepad::PORTS],
    transfers: Transfers,
    game_boy_saves: [Option<Arc<str>>; gamepad::PORTS],
    rumble_motors: [bool; gamepad::PORTS],
    state_slot: usize,
    states: Saved,
    /// Set by the state writer, beside the worker.
    state_unkept: Arc<Unkept>,
    unkept_ends: u32,
    /// Set by the state writer, too.
    state_pictures: Arc<Pictures>,
    states_kept: Arc<Kept>,
    /// What the window shows, for the state about to be saved.
    shown: Option<Arc<StatePicture>>,
    undo_load: UndoLoad,
    left_off: Option<Arc<str>>,
    state_result: StateResult,
    pak_result: PakResult,
    recovery: Recovery,
    card_recovery: bool,
    recovery_paths: Option<Arc<crate::RecoveryPaths>>,
    save_copy: Option<Result<u32, ()>>,
    copy_target: Option<Profile>,
    timeline: u64,
    fields: u64,
    guest_ticks: u64,
    /// Guest time when the current run began: open, restart or state load.
    run_ticks: u64,
    /// Whether a VI field has started since `run_ticks`.
    pictured: bool,
    /// Whether the boot code refused the game in this run.
    refused: bool,
    /// Guest time since when the game's fields are too short.
    short_since: Option<u64>,
    pictures: readback::Pictures,
    archive_labels: Arc<[String]>,
    /// Frame advance, only meaningful while [`Phase::Playing`].
    hold: Option<Hold>,
    /// Fast-forward, only meaningful while [`Phase::Playing`].
    fast_forward: Option<FastForward>,
    /// Slow motion, only meaningful while [`Phase::Playing`].
    slow_motion: bool,
    /// Going back, only meaningful while [`Phase::Playing`].
    rewind: Option<Rewinding>,
    /// Play resumed only to reach a Pak change, which ends in its own pause.
    /// Read only while [`Phase::Playing`]. A halt can leave it set until the
    /// next resume.
    pak_run: bool,
    /// The room this game is played in, or that is being set up.
    room: Option<RoomView>,
    /// Every request a room ran: its controllers and, after every
    /// sixteenth, the machine.
    #[cfg(test)]
    room_trace: Vec<(Ports, Option<[u8; 32]>)>,
    /// The lengths that it had when the game started again.
    #[cfg(test)]
    room_restarts: Vec<usize>,
}

/// Whether the current run has started a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picture {
    /// A VI field started. A dark field still counts: the game owns its picture.
    Shown,
    /// No field yet, within [`NO_PICTURE_TICKS`]. This includes a slow first
    /// step, such as cold compilation, which advances no guest time.
    Starting,
    /// No field after [`NO_PICTURE_TICKS`] of guest time.
    Missing,
    /// The cartridge's boot code refused the game, so none will come. See
    /// [`CartridgeSession::boot_refused`].
    Refused,
}

/// Guest time without a VI field before the player says no picture has
/// started. Retail games measured on December 18, 2026 started their first
/// field within 0.4–1.1 s of boot (#14), so this leaves a wide margin. It
/// is guest time, so a slow host cannot reach it early.
const NO_PICTURE_TICKS: u64 = 10 * pinch64_host::GUEST_TICKS_PER_SECOND;

/// Guest time with too short fields before the player says so. A game can
/// pass through such a mode while it sets the video registers one by one.
const SHORT_FIELD_TICKS: u64 = 2 * pinch64_host::GUEST_TICKS_PER_SECOND;

/// Whether the video output is on with less than half the half-lines of the
/// shortest television field, 525. A height that does not fit the register
/// does this, because the console keeps only its low bits (#2656). The
/// picture may then not even start.
fn has_short_fields(session: &CartridgeSession) -> bool {
    const TELEVISION: u32 = 525;
    session.machine().video_registers().is_some_and(|vi| {
        let (control, v_sync) = (vi[0], vi[6]);
        control & 3 != 0 && (1..TELEVISION / 2).contains(&v_sync)
    })
}

/// Guest time after which a game that ends keeps the point to continue from.
/// One opened for a moment has nothing to come back to.
pub const KEEPS_END_TICKS: u64 = 60 * pinch64_host::GUEST_TICKS_PER_SECOND;

impl Output {
    fn publish_ports(&mut self, session: &CartridgeSession, auto: Option<(usize, PakChoice)>) {
        self.installed_paks = PakChoice::installed(session);
        self.recorded_layout =
            auto.is_some_and(|(p, choice)| self.installed_paks[p] != choice.fresh_auto());
    }

    fn picture(&self) -> Picture {
        if self.pictured {
            Picture::Shown
        } else if self.refused {
            Picture::Refused
        } else if self.guest_ticks.saturating_sub(self.run_ticks) < NO_PICTURE_TICKS {
            Picture::Starting
        } else {
            Picture::Missing
        }
    }

    /// After `guest_ticks` moved, which going back does backward.
    fn observe_field_length(&mut self, session: &CartridgeSession) {
        let now = self.guest_ticks;
        self.short_since =
            has_short_fields(session).then(|| self.short_since.map_or(now, |since| since.min(now)));
    }

    fn short_fields(&self) -> bool {
        self.short_since
            .is_some_and(|since| self.guest_ticks.saturating_sub(since) >= SHORT_FIELD_TICKS)
    }

    fn reset_worker_run(&mut self) {
        self.worker_run = WorkerRun::default();
        self.work_budget = WorkBudget::default();
    }

    // Count the paced request first, but time only up to pickup under the
    // input lock, before any wait for other players.
    fn observe_input(&mut self, input: &InputSample, pickup: Option<Instant>) {
        if let Some(pickup) = pickup {
            let request = self.pacing_health.requests;
            self.keyboard_sampling
                .observe(input.keyboard_change, pickup, request);
            self.gamepad_sampling
                .observe(input.gamepad_change, pickup, request);
        }
    }

    // The guest can first check a card well after the first field.
    // Inspect new media before it runs, never infer a new hazard from
    // an in-progress guest write on a later pause.
    fn card_at_risk(&self, session: &CartridgeSession, inserted: Option<usize>) -> CardRisk {
        let startup = session.machine().observe_cpu().time.ticks() == 0;
        let recommendations = pinch64_host::AutoPak::for_cartridge(self.save_digest);
        for (port, recommendation) in recommendations.into_iter().enumerate() {
            if (startup || inserted == Some(port) || self.card_risk.port() == port as u32 + 1)
                && recommendation == pinch64_host::AutoPak::ControllerSave
                && let Some(card) = card_bytes(session, port)
                && card.iter().any(|&byte| byte != 0)
            {
                if !pinch64_host::AutoPak::can_mount_card(self.save_digest, card) {
                    return CardRisk::Format(port as u32 + 1);
                }
                // Only numbered cards are shared across games.
                if (1..=gamepad::PORTS).contains(&usize::from(self.cards[port]))
                    && pinch64_host::AutoPak::has_save_note_collision(self.save_digest, card)
                {
                    return CardRisk::Note(port as u32 + 1);
                }
            }
        }
        CardRisk::None
    }

    // One-based port for a missing recommended save card. Blank cards are
    // identifiable while paused. Unknown space may be a guest update.
    fn missing_save_card(&self, recommendations: [pinch64_host::AutoPak; gamepad::PORTS]) -> u32 {
        // A room has the card that its game needs.
        if self.room.is_some() || !matches!(self.phase, Phase::Playing | Phase::Paused) {
            return 0;
        }
        recommendations
            .iter()
            .enumerate()
            .find_map(|(port, recommendation)| {
                let missing = self.installed_paks[port] != PakChoice::Controller
                    || (self.phase == Phase::Paused
                        && matches!(self.space[port], Some(PakSpace::Blank)));
                (*recommendation == pinch64_host::AutoPak::ControllerSave && missing)
                    .then_some(port as u32 + 1)
            })
            .unwrap_or(0)
    }

    /// A state that couldn't be written left the slot's files as they were.
    fn undo_save(&self) -> UndoSave {
        if self.state_unkept[self.state_slot].load(Ordering::Relaxed) != 0 {
            return UndoSave::Nothing;
        }
        self.states_kept.undo(self.state_slot)
    }

    fn protection(&self) -> Protection {
        self.states_kept.protection(self.state_slot)
    }

    fn finish_state_action(&mut self, result: StateResult, halted: bool) {
        self.state_result = result;
        if result.moved() || result == StateResult::Recovered {
            self.phase = Phase::Paused;
            self.problem = Problem::None;
        } else if halted {
            self.reset_worker_run();
            self.phase = Phase::Interrupted;
            self.problem = Problem::GameStopped;
        }
        if result.moved() {
            // Keep the restored engine even after play switches to the chosen one.
            if let Some(engine) = &mut self.engine {
                engine.last_restore = Some(engine.running);
            }
            // The restored SI may be at a different point in a transfer.
            self.pak_result = PakResult::Idle;
            self.save_copy = None;
        }
    }

    fn retire_frame(&mut self, session: &CartridgeSession) {
        self.reset_worker_run();
        self.native_rsp = Some(session.native_rsp());
        self.observe_engine(session);
        self.guest_ticks = session.machine().observe_cpu().time.ticks();
        self.run_ticks = self.guest_ticks;
        self.pictured = false;
        self.refused = false;
        self.short_since = None;
        self.eeprom_activity = session.machine().eeprom_activity().unwrap_or_default();
        self.pictures.clear();
        self.voice = Default::default();
        self.timeline += 1;
    }

    /// The session changes engines within a field, and with a loaded state.
    /// The package check reads this line.
    fn observe_engine(&mut self, session: &CartridgeSession) {
        if let Some(engine) = &mut self.engine
            && engine.running != session.engine()
        {
            engine.running = session.engine();
            report_error!("The game now runs on the {:?} engine", engine.running);
        }
    }

    // Only inspect the live bytes at stopped boundaries. The profile can
    // be behind guest progress, especially after a save failure.
    fn inspect_progress(&mut self, session: &CartridgeSession, inserted: Option<usize>) {
        self.card_risk = self.card_at_risk(session, inserted);
        self.save_programming = session.machine().cartridge_save_busy();
        for port in 0..gamepad::PORTS {
            (self.space[port], self.notes[port]) = match card_bytes(session, port) {
                Some(card) => {
                    let (space, notes) = pak_directory(card);
                    (Some(space), notes)
                }
                None => (None, Default::default()),
            };
        }
    }
}

#[derive(Default)]
struct Exchange {
    output: Mutex<Output>,
    readback: Condvar,
    input: Mutex<InputSample>,
    mouse: Mutex<pinch64_host::MouseInput>,
    audio: Arc<AudioBuffer>,
    cancel_open: AtomicBool,
    /// The host's answer to who knocks at its room.
    knock: Mutex<Option<(RoomCode, bool)>>,
    /// Requested by the event thread. Timed steps read both as they start.
    /// Fast-forward takes precedence.
    fast_forward: AtomicBool,
    slow_motion: AtomicBool,
    /// Takes precedence over both, if the profile keeps points to go back to.
    rewind: AtomicBool,
    /// The GameShark button. Every step reads it, timed or not.
    gameshark: AtomicBool,
    /// The profile's fast-forward limit and slow-motion speed.
    speed: Mutex<SpeedSettings>,
    /// Let this player's machine alone see other buttons in a room.
    #[cfg(test)]
    tamper: AtomicBool,
    /// The game writes to its Controller Pak in a room.
    #[cfg(test)]
    writes_pak: AtomicBool,
    /// Milliseconds from a failed last write until the room stays open.
    #[cfg(test)]
    refuses_late: std::sync::atomic::AtomicU64,
    /// The first write at the end of a room is done, and it closes.
    #[cfg(test)]
    closes: AtomicBool,
    /// Milliseconds that each request of a room takes longer. Unless it is 0
    /// the machine is not hashed, which would slow the room down too.
    #[cfg(test)]
    drag: std::sync::atomic::AtomicU64,
}

impl Output {
    fn worker_failure() -> Self {
        Self {
            problem: Problem::Worker,
            pictures: readback::Pictures::cleared(),
            ..Self::default()
        }
    }
}

impl Exchange {
    // A v2 movie holds a signed byte per axis per request. Quantize before
    // applying it: with unread motion, clipping only the recorded copy can
    // change the next READ. Ordinary play keeps the full host range.
    fn apply_mouse(
        &self,
        session: &mut CartridgeSession,
        ports: &mut [Option<ControllerState>; 4],
        recording: bool,
    ) -> Option<(usize, ControllerState)> {
        let port = session.machine().mouse_port()?;
        ports[port] = None;
        let mut pending = self.mouse.lock().unwrap();
        let mut input = *pending;
        if recording {
            input.x = input.x.clamp(-128, 127);
            input.y = input.y.clamp(-128, 127);
        }
        // A partially finished tick can refuse input. Only consume a
        // delta once accepted, and never hold the lock across guest work.
        if !session.move_mouse(input) {
            return None;
        }
        pending.x = 0;
        pending.y = 0;
        recording.then_some((
            port,
            ControllerState {
                buttons: input.buttons,
                x: input.x as i8,
                y: input.y as i8,
            },
        ))
    }

    // Opening and archive selection dispatch before the first SDL pump.
    // The event thread holds output until it has published those pads,
    // including their saved order. Read the sample after that handoff.
    fn reserve_opening_pads(&self, reserved: &mut [bool; gamepad::PORTS]) {
        let _opening = self.output.lock().unwrap();
        let input = self.input.lock().unwrap();
        for (port, pad) in input.gamepads.iter().enumerate() {
            reserved[port] |= pad.is_some() || input.missing_pads & (1 << port) != 0;
        }
    }

    fn observation(&self) -> std::sync::MutexGuard<'_, Output> {
        self.output.lock().unwrap_or_else(|poisoned| {
            // Never expose a partially published result to an observer. The
            // failed worker is terminal, so no guest work may use this value.
            let mut output = poisoned.into_inner();
            *output = Output::worker_failure();
            self.output.clear_poison();
            output
        })
    }
}

/// Only the latest mapped state can reach a worker request. Keep the
/// publication time with that state under the existing input mutex.
#[derive(Clone, Copy, Default)]
struct InputChange {
    latest: Option<Instant>,
    superseded: u64,
}

impl InputChange {
    fn publish(&mut self, now: Instant) {
        if self.latest.replace(now).is_some() {
            self.superseded += 1;
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct InputSampling {
    pub samples: u64,
    pub superseded: u64,
    pub last_request: u64,
    pub last_wait_ns: u64,
    pub max_wait_ns: u64,
    pub total_wait_ns: u64,
}

impl InputSampling {
    fn observe(&mut self, change: InputChange, pickup: Instant, request: u64) {
        let Some(latest) = change.latest else { return };
        let wait = pickup.duration_since(latest).as_nanos() as u64;
        self.samples += 1;
        self.superseded += change.superseded;
        self.last_request = request;
        self.last_wait_ns = wait;
        self.max_wait_ns = self.max_wait_ns.max(wait);
        self.total_wait_ns += wait;
    }
}

#[derive(Clone, Copy, Default)]
struct InputSample {
    sticks: StickSettings,
    latches: [ButtonLatch; gamepad::PORTS],
    /// Buttons that press again and again while held, for each port.
    repeats: [u16; gamepad::PORTS],
    /// Gameplay input stopped since the last guest step, even if the next
    /// sample already has a button held again.
    released: bool,
    /// Ports whose gamepad has published a live sample since input last
    /// became active. Inactive samples carry released buttons.
    live_pads: [bool; gamepad::PORTS],
    /// Ports whose sample stands in for a missing gamepad. They are not live.
    missing_pads: u32,
    keyboard: ControllerState,
    gamepads: Ports,
    keyboard_change: InputChange,
    gamepad_change: InputChange,
}

impl InputSample {
    fn clear_changes(&mut self) {
        self.keyboard_change = InputChange::default();
        self.gamepad_change = InputChange::default();
    }

    fn set_keyboard(&mut self, keyboard: ControllerState, active: bool) {
        if !active {
            self.clear_changes();
            release_controls(&mut self.gamepads);
        } else if keyboard != self.keyboard {
            self.keyboard_change.publish(Instant::now());
        }
        self.keyboard = keyboard;
        self.observe_latches(active, false);
    }

    fn set_gamepads(&mut self, ports: Ports, active: bool) {
        if !active {
            self.clear_changes();
        } else if ports != self.gamepads {
            self.gamepad_change.publish(Instant::now());
        }
        self.gamepads = ports;
        self.observe_latches(active, true);
    }

    fn toggles(&self) -> Toggles {
        Toggles {
            toggles: self.latches.map(ButtonLatch::toggles),
            repeats: self.repeats,
        }
    }

    /// Replace the toggle and repeat buttons. Every port starts with none
    /// latched.
    fn set_toggles(&mut self, toggles: Toggles) {
        self.repeats = toggles.repeats;
        self.latches = toggles
            .toggles
            .map(|mask| ButtonLatch::new(mask).unwrap_or_default());
    }

    // Take toggle presses as each host sample is published, so a tap
    // shorter than a guest step still counts. Releasing gameplay input
    // releases every latched button. A gamepad's first live sample after
    // that, or after it is assigned, is its baseline: a button it already
    // holds toggles only on its next press.
    fn observe_latches(&mut self, active: bool, gamepads_published: bool) {
        self.released |= !active;
        for (port, latch) in self.latches.iter_mut().enumerate() {
            if !active {
                latch.release();
                self.live_pads[port] = false;
                continue;
            }
            let pad = self.gamepads[port];
            if gamepads_published {
                let missing = self.missing_pads & (1 << port) != 0;
                let live = pad.is_some() && !missing;
                // A disconnected gamepad doesn't keep a toggle held.
                if missing && self.live_pads[port] {
                    latch.release();
                }
                if live && !self.live_pads[port] {
                    latch.settle(pad.map_or(0, |pad| pad.buttons));
                }
                self.live_pads[port] = live;
            }
            let pad = match pad {
                Some(pad) if self.live_pads[port] => pad.buttons,
                _ => 0,
            };
            let keyboard = if port == 0 { self.keyboard.buttons } else { 0 };
            latch.observe(pad | keyboard);
        }
    }

    fn pickup(&mut self) -> (Self, Option<Instant>) {
        let changed = self.keyboard_change.latest.is_some() || self.gamepad_change.latest.is_some();
        let snapshot = *self;
        self.released = false;
        self.clear_changes();
        (snapshot, changed.then(Instant::now))
    }

    fn gameplay(self, presence: [Presence; gamepad::PORTS]) -> Ports {
        std::array::from_fn(|port| {
            let pad = self.gamepads[port];
            if !presence[port].present(port == 0 || pad.is_some()) {
                return None;
            }
            let keyboard = if port == 0 {
                self.keyboard
            } else {
                ControllerState::default()
            };
            Some(
                self.latches[port].apply(self.sticks.gameplay(
                    port,
                    pad.unwrap_or_default(),
                    keyboard,
                )),
            )
        })
    }
}

/// The repeating buttons of a session, on every port. A room doesn't use
/// this: its players share a game, and can't see who has help.
#[derive(Default)]
struct Repeats {
    ports: [ButtonRepeat; gamepad::PORTS],
    /// When the guest last read each controller, as of the latest step.
    reads: [Option<GuestTime>; gamepad::PORTS],
}

impl Repeats {
    /// The controllers of the next guest step, with repeating buttons pressed
    /// or between presses. `reads` is when the guest last read each one. A
    /// rewind with live input changes that too, which can end one press or
    /// gap before the guest has read it.
    fn apply(
        &mut self,
        repeats: [u16; gamepad::PORTS],
        reads: [Option<GuestTime>; gamepad::PORTS],
        ports: Ports,
    ) -> Ports {
        let before = std::mem::replace(&mut self.reads, reads);
        std::array::from_fn(|port| {
            let read = reads[port] != before[port];
            let Some(pad) = ports[port] else {
                self.ports[port] = ButtonRepeat::default();
                return None;
            };
            Some(self.ports[port].apply(repeats[port], read, pad))
        })
    }
}

/// The handle stays on the main thread. The emulated machine, renderer and
/// save owner are constructed, used and dropped on the worker thread.
pub struct Player {
    pub(crate) pad_bindings: PadBindings,
    pub(crate) display: DisplaySettings,
    pub(crate) volume: Volume,
    pub(crate) text_size: TextSize,
    pub(crate) appearance: Appearance,
    pub(crate) launch_settings: LaunchSettings,
    /// Buttons of the controllers that the player set up.
    pub(crate) layouts: pinch64_sdl::layouts::Layouts,
    /// The order of gamepads that the profile keeps.
    pub(crate) pad_order: Order,
    pub(crate) key_bindings: pinch64_sdl::keyboard::Bindings,
    session: u64,
    request: u64,
    saved_setup: Option<Setup>,
    pause_on_disconnect: bool,
    /// The primary pad was lost during a quick save; pause once it ends.
    disconnect_pause_due: bool,
    exchange: Arc<Exchange>,
    requests: Option<Sender<Action>>,
    startup: Option<Sender<()>>,
    worker: Option<JoinHandle<std::io::Result<()>>>,
    reader: Option<JoinHandle<()>>,
    sdl: Option<DesktopIo>,
    controller_pause_available: bool,
    moving_gamepad_sticks: u32,
    expansion: Option<bool>,
    session_ports: u32,
    session_paks: u32,
    presence: [Presence; gamepad::PORTS],
    requested_paks: [PakPreference; gamepad::PORTS],
    game_boys: [Option<PathBuf>; gamepad::PORTS],
    input_active: bool,
    keyboard_fast: bool,
    keyboard_slow: bool,
    keyboard_rewind: bool,
    keyboard_gameshark: bool,
    /// Shortcuts held on the primary gamepad at the latest service poll.
    pad_holds: PadHolds,
    window_focused: bool,
    sampled_menu: Option<ControllerMenu>,
    reserve_menu_buttons: bool,
    home_activate: bool,
    /// A menu covers a room's game, which goes on.
    room_menu: bool,
}

impl Player {
    /// Construct on the event thread. The session and picture reader can both
    /// call `wake` to suggest pulling an observation, even after the window closes.
    pub fn connect(
        profile: &std::path::Path,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<(Self, crate::SettingsStatus)> {
        let mut player = Self::new(wake)?;
        let status = player.load_settings(profile);
        Ok((player, status))
    }

    fn new(wake: impl Fn() + Send + Sync + 'static) -> std::io::Result<Self> {
        Self::with_reader(wake, PendingScanout::finish)
    }

    fn spawn(
        task: impl FnOnce(&Exchange, &Receiver<Action>) -> std::io::Result<()> + Send + 'static,
    ) -> std::io::Result<Self> {
        let exchange = Arc::new(Exchange::default());
        let (send, requests) = mpsc::channel();
        let worker_exchange = Arc::clone(&exchange);
        let worker = thread::Builder::new()
            .name("pinch64-session".into())
            .spawn(move || task(&worker_exchange, &requests))?;
        Ok(Self {
            exchange,
            pad_bindings: PadBindings::default(),
            display: DisplaySettings::default(),
            volume: Volume::default(),
            text_size: TextSize::default(),
            appearance: Appearance::default(),
            launch_settings: Default::default(),
            layouts: Default::default(),
            pad_order: Order::default(),
            key_bindings: Default::default(),
            session: 0,
            request: 0,
            saved_setup: None,
            pause_on_disconnect: false,
            disconnect_pause_due: false,
            requests: Some(send),
            startup: None,
            worker: Some(worker),
            reader: None,
            sdl: None,
            controller_pause_available: false,
            moving_gamepad_sticks: 0,
            expansion: None,
            session_ports: 0,
            session_paks: 0,
            presence: [Presence::Auto; gamepad::PORTS],
            requested_paks: [PakPreference::Manual(PakChoice::NoPak); gamepad::PORTS],
            game_boys: Default::default(),
            input_active: false,
            keyboard_fast: false,
            keyboard_slow: false,
            keyboard_rewind: false,
            keyboard_gameshark: false,
            pad_holds: PadHolds::default(),
            window_focused: false,
            sampled_menu: None,
            reserve_menu_buttons: false,
            home_activate: false,
            room_menu: false,
        })
    }

    pub(crate) fn load_setup(&mut self, path: &std::path::Path) -> bool {
        let Ok(setup) = Setup::load(path) else {
            return false;
        };
        if !self.use_profile(setup) {
            return false;
        }
        self.saved_setup = Some(setup);
        true
    }

    pub fn clear_controller_overrides(&mut self) -> bool {
        // Use the same baseline as startup (or the last successful save).
        // An unreadable setup stays protected and keeps all slots empty.
        self.use_profile(Setup {
            expansion: self.expansion,
            pause_on_disconnect: self.pause_on_disconnect,
            ..self.saved_setup.unwrap_or(Setup {
                paks: [0; gamepad::PORTS],
                ..Setup::default()
            })
        })
    }

    fn use_profile(&mut self, setup: Setup) -> bool {
        if !self.apply_setup(setup) {
            return false;
        }
        self.session_ports = 0;
        self.session_paks = 0;
        true
    }

    pub(crate) fn apply_setup(&mut self, setup: Setup) -> bool {
        let output = self.exchange.observation();
        if output.phase != Phase::Home || output.pending != Pending::None {
            return false;
        }
        // Explicitly choosing built-in setup overrides title settings for
        // this window. Using the profile clears both masks again.
        self.session_ports = (1 << gamepad::PORTS) - 1;
        self.session_paks = self.session_ports;
        self.expansion = setup.expansion;
        self.pause_on_disconnect = setup.pause_on_disconnect;
        self.presence = setup.presence.map(|v| match v {
            1 => Presence::Connected,
            2 => Presence::Empty,
            _ => Presence::Auto,
        });
        self.requested_paks = setup
            .paks
            .map(|code| PakPreference::decode(code).expect("validated profile Pak"));
        self.game_boys = Default::default();
        true
    }

    pub fn save_setup(&mut self, path: &std::path::Path) -> bool {
        let Some(previous) = self.saved_setup else {
            return false;
        };
        {
            let output = self.exchange.observation();
            if output.phase != Phase::Home || output.pending != Pending::None {
                return false;
            }
        }
        let setup = Setup {
            pause_on_disconnect: self.pause_on_disconnect,
            expansion: self.expansion,
            presence: self.presence.map(|v| v as u8),
            // Port replacements and Transfer Paks never replace the saved choice.
            paks: std::array::from_fn(|port| match self.requested_paks[port] {
                PakPreference::Manual(
                    PakChoice::Transfer | PakChoice::Mouse | PakChoice::Voice,
                ) => previous.paks[port],
                requested => requested.code(),
            }),
        };
        self.queue_settings(
            path,
            Change::Defaults {
                old: previous,
                next: setup,
            },
        )
    }

    pub(crate) fn sticks(&self) -> StickSettings {
        self.exchange.input.lock().unwrap().sticks
    }

    pub(crate) fn set_sticks(&mut self, settings: StickSettings) {
        self.exchange.input.lock().unwrap().sticks = settings;
    }

    /// The profile's fast-forward limit and slow-motion speed.
    pub fn speed(&self) -> SpeedSettings {
        *self.exchange.speed.lock().unwrap()
    }

    pub(crate) fn set_speed(&mut self, speed: SpeedSettings) {
        *self.exchange.speed.lock().unwrap() = speed;
    }

    pub(crate) fn toggles(&self) -> Toggles {
        self.exchange.input.lock().unwrap().toggles()
    }

    pub(crate) fn set_toggles(&mut self, toggles: Toggles) {
        self.exchange.input.lock().unwrap().set_toggles(toggles);
    }

    /// Where the open game starts, or why its own choice can't be used, and
    /// its digest.
    pub(crate) fn game_start(&self) -> (Option<GameStart>, Option<Unusable>, [u8; 32]) {
        let output = self.exchange.output.lock().unwrap();
        (
            output.game_start,
            output.game_start_problem,
            output.save_digest,
        )
    }

    /// The open game's choice of a wider view, and its digest.
    pub(crate) fn wider_view(&self) -> (GameView, [u8; 32]) {
        let output = self.exchange.observation();
        (output.wider_view, output.save_digest)
    }

    /// How the open game overrides the display settings, and its digest.
    pub(crate) fn game_display(&self) -> (GameDisplay, [u8; 32]) {
        let output = self.exchange.observation();
        (output.game_display, output.save_digest)
    }

    /// The open game's own gamepad buttons, and its digest.
    pub(crate) fn game_buttons(&self) -> (GameButtons, [u8; 32]) {
        let output = self.exchange.observation();
        (output.game_buttons, output.save_digest)
    }

    pub(crate) fn game_ports_problem(&self) -> (Option<Unusable>, [u8; 32]) {
        let output = self.exchange.observation();
        (output.game_ports_problem, output.save_digest)
    }

    /// Choices that belong to the paused game.
    pub(crate) fn can_edit_bindings(&self) -> bool {
        let output = self.exchange.observation();
        output.phase == Phase::Paused && output.pending == Pending::None
    }

    /// Settings for every game can change without one, too.
    pub(crate) fn can_edit_settings(&self) -> bool {
        let output = self.exchange.observation();
        matches!(output.phase, Phase::Home | Phase::Paused) && output.pending == Pending::None
    }

    pub fn open(
        &mut self,
        game: PathBuf,
        profile: PathBuf,
        start_paused: bool,
        buffered: bool,
    ) -> bool {
        let start = if start_paused {
            Start::Paused
        } else {
            Start::Play
        };
        self.launch(Played::new(game, None), profile, None, start, buffered)
    }

    /// Put a copy of a cartridge save in the profile, without playing. With
    /// a patch it becomes the patched game's save, not the game's own.
    pub fn import_save(
        &mut self,
        source: PathBuf,
        game: PathBuf,
        patch: Option<PathBuf>,
        profile: PathBuf,
    ) -> bool {
        let add_on = patch.map(AddOn::Patch);
        self.launch(
            Played::new(game, add_on),
            profile,
            Some(source),
            Start::Play,
            false,
        )
    }

    /// Play what a BPS patch makes of the game, with cheats, or both. Each
    /// has its own progress, and none of the files change.
    pub fn open_with(&mut self, game: PathBuf, add_on: AddOn, profile: PathBuf) -> bool {
        self.launch(
            Played::new(game, Some(add_on)),
            profile,
            None,
            Start::Play,
            false,
        )
    }

    /// A read-only check for a switch, run off the event thread. It neither
    /// boots a second session nor opens progress for writing. The actual
    /// open still checks the files, media and renderer again.
    pub fn switch_preflight(
        &self,
        game: Played,
        profile: PathBuf,
        left_off: Option<[u8; 32]>,
        cancel: Arc<AtomicBool>,
    ) -> impl FnOnce() -> Result<SwitchIdentity, SwitchRefusal> + Send + 'static + use<> {
        let settings = SwitchSettings {
            reserved_pads: self.reserved_pads(),
            expansion: self.expansion,
            presence: self.presence,
            session_ports: self.session_ports,
            requested_paks: self.requested_paks,
            session_paks: self.session_paks,
            game_boys: self.game_boys.each_ref().map(Option::is_some),
        };
        move || check_switch(&game, &profile, left_off, &settings, &cancel)
    }

    /// Open the destination of a switch, rechecking its preflight identity
    /// before opening any progress or renderer, even for Beginning.
    pub fn open_switch(
        &mut self,
        game: PathBuf,
        add_on: Option<AddOn>,
        profile: PathBuf,
        identity: SwitchIdentity,
        left_off: Option<[u8; 32]>,
    ) -> bool {
        self.open_recent(
            Played::new(game, add_on),
            profile,
            RecentStart::Switch { identity, left_off },
        )
    }

    /// Open a game paused where it ended last. No part of it runs first, so
    /// nothing that it writes when it starts can get in the way. `played` is the
    /// digest of its image after any patch, as
    /// [`Observation::save_digest`] had it. If the game can't go on from
    /// there, it stays paused at its beginning, and
    /// [`Observation::state_result`] says why.
    pub fn open_left_off(
        &mut self,
        game: PathBuf,
        add_on: Option<AddOn>,
        profile: PathBuf,
        played: [u8; 32],
    ) -> bool {
        self.open_recent(
            Played::new(game, add_on),
            profile,
            RecentStart::Continue(played),
        )
    }

    /// Open a game as the player chose for it, or for every game: from its
    /// beginning, or where it ended last, as [`Self::open_left_off`] does with
    /// whatever game the file has now. Without such a point it plays from its
    /// beginning. `startup` prepares a positional launch while the desktop is
    /// still coming up: only that waits for [`Self::window_ready`] before
    /// playing.
    ///
    /// If the game or this process stopped soon after it last went on this
    /// way, it stays paused at its beginning with
    /// [`StateResult::WentWrong`], so it can't fail the same way each time.
    pub fn open_as_chosen(
        &mut self,
        game: PathBuf,
        add_on: Option<AddOn>,
        profile: PathBuf,
        startup: bool,
    ) -> bool {
        self.open_recent(
            Played::new(game, add_on),
            profile,
            RecentStart::Chosen { startup },
        )
    }

    /// Let the startup game run when the window requests its first redraw.
    /// Dropping the sender works before or after preparation. Repeated
    /// calls do nothing.
    pub fn window_ready(&mut self) {
        self.startup = None;
    }

    /// Restore the selected recent row for this request only.
    pub fn open_recent(&mut self, game: Played, profile: PathBuf, mode: RecentStart) -> bool {
        let startup = matches!(mode, RecentStart::Chosen { startup: true });
        let (ready, wait) = startup.then(mpsc::channel).unzip();
        let start = match mode {
            RecentStart::Chosen { .. } => Start::Chosen(self.launch_settings, wait),
            RecentStart::Continue(digest) => Start::LeftOff(digest),
            RecentStart::Beginning => Start::Play,
            RecentStart::Switch { identity, left_off } => {
                Start::Switch(Box::new(SwitchStart { identity, left_off }))
            }
        };
        let accepted = self.launch(game, profile, None, start, false);
        if accepted {
            self.startup = ready;
        }
        accepted
    }

    fn launch(
        &mut self,
        game: Played,
        profile: PathBuf,
        recovery: Option<PathBuf>,
        start: Start,
        buffered: bool,
    ) -> bool {
        if buffered && (recovery.is_some() || !matches!(start, Start::Paused)) {
            return false;
        }
        let Ok(card_serial) = crate::new_serial() else {
            return false;
        };
        let mut request = OpenGame {
            reserved_pads: self.reserved_pads(),
            transfer_game: game
                .patched
                .or(game.digest)
                .or(game.member)
                .filter(|_| game.transfers.iter().any(Option::is_some))
                .map(Box::new),
            remembered: game.transfers,
            card_serial,
            start,
            eeprom_mode: if buffered {
                EepromMode::Buffered
            } else {
                EepromMode::Timed
            },
            recovery,
            game: game.path,
            add_on: game.add_on,
            profile,
            display: self.display,
            expansion: self.expansion,
            presence: self.presence,
            session_ports: self.session_ports,
            session_paks: self.session_paks,
            requested_paks: self.requested_paks,
            game_boys: self.game_boys.clone(),
            room: None,
        };
        request.restore_transfers();
        self.request(Action::Open(request))
    }

    /// Host or join a room and play the game with another player. The room
    /// always starts the game without Paks and with the memory that the game
    /// itself asks for. It never writes the progress of play alone, and uses
    /// a profile only as a host asks for with [`RoomProgress`]. Only
    /// [`Action::Return`], [`Action::Pause`], [`Action::Resume`] and
    /// [`Action::Restart`] act on it: whatever else moves a machine would
    /// part it from the other player's.
    ///
    /// Both players need the same patch, if any. Only the host's cheats
    /// count, for both, and a guest needs no file of them. No room has a
    /// GameShark button.
    ///
    /// While the host waits, [`Observation::room`] has the invitation and
    /// the open stays pending. [`Self::cancel_open`] gives up either side.
    ///
    /// This player's gamepad buttons for the game come from `profile`.
    pub fn open_room(
        &mut self,
        profile: &Path,
        game: PathBuf,
        add_on: Option<AddOn>,
        plan: RoomPlan,
    ) -> bool {
        if self.mouse_selected() || self.voice_selected() {
            return false;
        }
        self.request(Action::Open(OpenGame {
            room: Some(Box::new(room::Request {
                plan,
                profile: profile.to_owned(),
                rendered: true,
            })),
            add_on,
            ..OpenGame::for_room(game)
        }))
    }

    /// Let in the guest that [`RoomView::knock`] shows, or turn it away.
    /// Nothing happens if another one waits by now.
    pub fn answer_knock(&mut self, code: RoomCode, welcome: bool) {
        *self.exchange.knock.lock().unwrap() = Some((code, welcome));
    }

    pub fn cancel_open(&mut self) -> bool {
        let output = self.exchange.observation();
        match output.pending {
            Pending::Opening => {
                self.exchange.cancel_open.store(true, Ordering::Relaxed);
                self.startup = None;
                true
            }
            Pending::Choosing | Pending::ConfirmingRecovery => {
                drop(output);
                self.request(Action::CancelChoice {
                    request: self.request,
                })
            }
            _ => false,
        }
    }

    pub fn reset_setup(&mut self) -> bool {
        self.apply_setup(Default::default())
    }

    pub fn set_pause_on_disconnect(&mut self, enabled: bool) {
        let output = self.exchange.observation();
        if output.phase == Phase::Home && output.pending == Pending::None {
            self.pause_on_disconnect = enabled;
        }
    }

    /// Save the paused game's console choices for its next open. Wait for
    /// Observation::edit_result before making another edit.
    pub fn set_console(&mut self, choices: ConsoleChoices) -> bool {
        let output = self.exchange.observation();
        let Some(profile) = output.console_profile.clone() else {
            return false;
        };
        if output.phase != Phase::Paused || output.pending != Pending::None {
            return false;
        }
        let change = Change::Console {
            old: output.console,
            next: choices,
            digest: output.save_digest,
        };
        drop(output);
        self.queue_settings(&profile, change)
    }

    pub fn set_expansion_pak(&mut self, requested: Option<bool>) {
        let output = self.exchange.observation();
        if output.phase == Phase::Home && output.pending == Pending::None {
            self.expansion = requested;
        }
    }

    pub fn set_presence(&mut self, port: usize, mode: Presence) {
        let output = self.exchange.observation();
        if output.phase == Phase::Home
            && output.pending == Pending::None
            && let Some(slot) = self.presence.get_mut(port)
        {
            self.session_ports |= 1 << port;
            *slot = mode;
            if mode == Presence::Empty
                && matches!(
                    self.requested_paks[port],
                    PakPreference::Manual(PakChoice::Mouse | PakChoice::Voice)
                )
            {
                self.requested_paks[port] = self
                    .saved_setup
                    .and_then(|saved| PakPreference::decode(saved.paks[port]))
                    .unwrap_or(PakPreference::Manual(PakChoice::NoPak));
                self.session_paks &= !(1 << port);
            }
        }
    }

    pub fn save_game_port(
        &mut self,
        profile: &std::path::Path,
        port: usize,
        choice: GameChoice,
    ) -> bool {
        let (digest, current) = {
            let output = self.exchange.observation();
            if output.phase != Phase::Paused
                || output.pending != Pending::None
                || port >= gamepad::PORTS
            {
                return false;
            }
            let Some(current) = output.game_ports else {
                return false;
            };
            if let GameChoice::MountedCard(card) = choice
                && (card >= gamepad::PORTS
                    || card == port
                    || usize::from(output.cards[port]) != card + 1)
            {
                return false;
            }
            (output.save_digest, current)
        };
        let mut next = current;
        match choice {
            GameChoice::Pak(Some(PakPreference::Manual(
                PakChoice::GameCard | PakChoice::Transfer | PakChoice::Mouse | PakChoice::Voice,
            ))) => {
                return false;
            }
            GameChoice::Connection(mode) => next.presence[port] = mode,
            GameChoice::Pak(pak) => next.paks[port] = pak.map(PakPreference::code),
            GameChoice::MountedCard(card) => {
                next.paks[port] = GamePorts::card_code(card);
            }
        }
        // The worker is paused. Preserve active topology and the save state.
        let mounted = if let GameChoice::MountedCard(card) = choice {
            Some(card)
        } else {
            None
        };
        self.queue_settings(
            profile,
            Change::Game {
                old: current,
                next,
                digest,
                mounted,
            },
        )
    }

    pub fn mouse_selected(&self) -> bool {
        self.requested_paks
            .contains(&PakPreference::Manual(PakChoice::Mouse))
    }

    /// Like a Transfer Pak, this is a window override. Require an explicit
    /// replacement on the previous port before moving the single mouse.
    pub fn set_mouse(&mut self, port: usize) -> bool {
        self.replace_controller(port, PakChoice::Mouse)
    }

    pub fn voice_selected(&self) -> bool {
        self.requested_paks
            .contains(&PakPreference::Manual(PakChoice::Voice))
    }

    /// Like a Transfer Pak, this is a window override. Require an explicit
    /// replacement on the previous port before moving the single voice unit.
    pub fn set_voice(&mut self, port: usize) -> bool {
        port != 0 && self.replace_controller(port, PakChoice::Voice)
    }

    fn replace_controller(&mut self, port: usize, device: PakChoice) -> bool {
        let requested = PakPreference::Manual(device);
        let output = self.exchange.observation();
        if output.phase != Phase::Home
            || output.pending != Pending::None
            || port >= gamepad::PORTS
            || self.presence[port] == Presence::Empty
            || (self.requested_paks.contains(&requested) && self.requested_paks[port] != requested)
        {
            return false;
        }
        self.requested_paks[port] = requested;
        self.game_boys[port] = None;
        self.session_paks |= 1 << port;
        true
    }

    /// Publish relative host pixels (down positive) and held buttons.
    pub fn mouse_motion(&self, dx: i32, dy: i32, left: bool, right: bool) {
        let mut output = self.exchange.observation();
        if output.rewind.is_some() {
            return;
        }
        let playing = output.phase == Phase::Playing && output.pending == Pending::None;
        if let Some(movie) = &mut output.playback {
            let Some(input) = &mut movie.practice else {
                return;
            };
            if !playing {
                return;
            }
            // Don't turn a menu click into a guest button press.
            input.mouse_ready |= !left && !right;
            if !input.mouse_ready {
                return;
            }
        }
        let mut pending = self.exchange.mouse.lock().unwrap();
        pending.x = pending.x.saturating_add(dx);
        pending.y = pending.y.saturating_sub(dy);
        pending.buttons = (u16::from(left) << 15) | (u16::from(right) << 14);
    }

    pub fn release_mouse(&self) {
        self.release_mouse_with_motion(0, 0);
    }

    /// Keep motion collected before release for the same recording or
    /// practice attempt, even if the worker already processed the pause.
    pub fn release_mouse_with_motion(&self, dx: i32, dy: i32) {
        let mut output = self.exchange.observation();
        let mut pending = self.exchange.mouse.lock().unwrap();
        pending.buttons = 0;
        if let Some(input) = output.playback.as_mut().and_then(|m| m.practice.as_mut()) {
            if !std::mem::take(&mut input.mouse_ready) {
                return;
            }
        } else if output.movie != MovieStatus::Recording {
            *pending = Default::default();
            return;
        }
        pending.x = pending.x.saturating_add(dx);
        pending.y = pending.y.saturating_sub(dy);
    }

    pub fn set_pak(&mut self, port: usize, requested: PakPreference) {
        let output = self.exchange.observation();
        if output.phase == Phase::Home
            && output.pending == Pending::None
            && let Some(slot) = self.requested_paks.get_mut(port)
        {
            if matches!(
                requested,
                PakPreference::Manual(
                    PakChoice::GameCard | PakChoice::Transfer | PakChoice::Mouse | PakChoice::Voice
                )
            ) {
                return;
            }
            *slot = requested;
            self.game_boys[port] = None;
            self.session_paks |= 1 << port;
        }
    }

    /// On Home, put a Transfer Pak in `port` for the next launch in this
    /// window, holding the Game Boy cartridge whose ROM is at `rom`, or
    /// empty. Its save is `gameboy/<ROM SHA-256>.sav` in the profile. The
    /// choice is not saved in the profile's settings; another Pak choice
    /// replaces it.
    pub fn set_transfer_pak(&mut self, port: usize, rom: Option<PathBuf>) -> bool {
        let output = self.exchange.observation();
        if output.phase != Phase::Home || output.pending != Pending::None || port >= gamepad::PORTS
        {
            return false;
        }
        self.requested_paks[port] = PakPreference::Manual(PakChoice::Transfer);
        self.game_boys[port] = rom;
        self.session_paks |= 1 << port;
        true
    }

    /// Once the desktop has remembered this launch, a cartridge should no
    /// longer override the next game's own choice in this window.
    pub fn release_transfer_overrides(&mut self) {
        for port in 0..gamepad::PORTS {
            if self.requested_paks[port] == PakPreference::Manual(PakChoice::Transfer) {
                self.session_paks &= !(1 << port);
                self.game_boys[port] = None;
                self.requested_paks[port] = self
                    .saved_setup
                    .and_then(|setup| PakPreference::decode(setup.paks[port]))
                    .unwrap_or(PakPreference::Manual(PakChoice::NoPak));
            }
        }
    }

    fn reserved_pads(&self) -> [bool; gamepad::PORTS] {
        std::array::from_fn(|port| {
            self.sdl.as_ref().is_some_and(|io| {
                io.missing & (1 << port) != 0
                    || io
                        .gamepads
                        .as_ref()
                        .is_some_and(|pads| pads.pad(port).is_some())
            })
        })
    }

    pub fn gamepad_name(&self, port: usize) -> Option<String> {
        if port >= gamepad::PORTS {
            return None;
        }
        let pad = self.sdl.as_ref()?.gamepads.as_ref()?.pad(port)?;
        pad.connected().then(|| pad.name().unwrap_or_default())
    }

    pub fn swap_gamepads(
        &mut self,
        first: usize,
        second: usize,
        revision: u32,
        replace: bool,
    ) -> bool {
        if !self.can_edit_settings() {
            return false;
        }
        let output = self.exchange.observation();
        let in_session = output.phase != Phase::Home;
        // On Home the next game's ports count.
        let presence = if in_session {
            output.active_presence
        } else {
            self.presence
        };
        drop(output);
        let Some(&destination) = presence.get(second) else {
            return false;
        };
        let Some(io) = self.sdl.as_mut() else {
            return false;
        };
        // A hotplug event can be pending between GUI polls. Reconcile the
        // whole list before acting on the revision shown in the dialog.
        io.pump_events(None, in_session);
        self.sampled_menu = None;
        // Ordinary moves must never consume a reservation. A replacement
        // must still target the missing seat shown when it was chosen.
        if io.gamepad_revision != revision
            || (io.missing & (1 << second) != 0) != replace
            || (replace && !self.window_focused)
        {
            return false;
        }
        let Some(pads) = io.gamepads.as_ref() else {
            return false;
        };
        // Swapping two pads keeps the same seats occupied. Only offer
        // a new assignment where it can actually drive the guest.
        if destination == Presence::Empty && pads.pad(second).is_none() {
            return false;
        }
        if !io.move_pad(first, second, replace) {
            return false;
        }
        // Keep a deliberate move, including leaving controller 1 to the keyboard.
        io.remember_pad_order();
        true
    }

    pub fn reconnect_gamepad(&mut self, port: Option<usize>, revision: u32) -> bool {
        let Some(io) = self.sdl.as_mut() else {
            return false;
        };
        io.reconnect_port = None;
        let Some(port) = port else {
            return true;
        };
        let output = self.exchange.observation();
        if output.phase != Phase::Paused || output.pending != Pending::None || !self.window_focused
        {
            return false;
        }
        drop(output);
        // Ignore edges that were already queued before the player chose a seat.
        io.pump_events(None, true);
        if revision != io.gamepad_revision
            || port >= gamepad::PORTS
            || io.missing & (1 << port) == 0
        {
            return false;
        }
        io.arm_reconnect(port);
        true
    }

    pub fn request(&mut self, action: Action) -> bool {
        let mut output = self.exchange.observation();
        if output.problem == Problem::Worker
            || self.worker.as_ref().is_none_or(JoinHandle::is_finished)
        {
            return false;
        }
        if output.playback.is_some()
            && !matches!(
                action,
                Action::Pause
                    | Action::Resume
                    | Action::Advance
                    | Action::StopMovie
                    | Action::Practice
                    | Action::ReturnToMovie
            )
        {
            return false;
        }
        // A room pauses and goes on when both players can, so nothing is
        // pending until then. Whatever else changes a machine would part it
        // from the other player's, which can't know of it.
        if output.room.is_some() && !matches!(action, Action::Return { .. }) {
            let asked = match action {
                Action::Pause => output.phase == Phase::Playing,
                // Also takes back a pause that has not come yet.
                // A restart comes a moment later, for both.
                Action::Resume | Action::Restart => {
                    matches!(output.phase, Phase::Playing | Phase::Paused)
                }
                Action::GoOnAlone => output.room.as_ref().is_some_and(RoomView::can_go_on),
                Action::CopyTogether { .. } => output
                    .room
                    .as_ref()
                    .is_some_and(|room| room.keeps && room.copy != Some(RoomCopy::Copying)),
                // Only this player's window shows them.
                Action::SaveSettings(ref write) => {
                    output.phase == Phase::Paused && write.is_window()
                }
                _ => false,
            };
            if !asked || output.pending != Pending::None {
                return false;
            }
            if let (Action::CopyTogether { .. }, Some(room)) = (&action, &mut output.room) {
                room.copy = Some(RoomCopy::Copying);
            }
            if matches!(action, Action::SaveSettings(_)) {
                output.pending = Pending::SavingSettings;
            }
            return self.requests.as_ref().unwrap().send(action).is_ok();
        }
        // A delayed click must not target a newer choice, even if the new
        // archive has the same number of rows or the same card is selected.
        match &action {
            Action::Select { request, .. }
            | Action::ConfirmRecovery { request }
            | Action::CancelChoice { request }
                if *request != self.request =>
            {
                return false;
            }
            _ => {}
        }
        if matches!(action, Action::Advance) {
            // Game input stays live and keeps its held controls. No other
            // request is reserved, so a pause still wins over a queued step.
            return output.phase == Phase::Playing
                && output
                    .playback
                    .as_ref()
                    .is_none_or(|m| m.practice.is_none())
                && output.pending == Pending::None
                && !output.pak_run
                && self.requests.as_ref().unwrap().send(action).is_ok();
        }
        let pending = match (&action, output.phase, output.pending) {
            (Action::Open(_), Phase::Home, Pending::None) => {
                self.exchange.cancel_open.store(false, Ordering::Relaxed);
                Pending::Opening
            }
            (Action::Select { index, .. }, Phase::Home, Pending::Choosing)
                if *index < output.archive_labels.len() =>
            {
                self.exchange.cancel_open.store(false, Ordering::Relaxed);
                Pending::Opening
            }
            (Action::RecoverCard { .. }, Phase::Home, Pending::None)
            | (Action::ConfirmRecovery { .. }, Phase::Home, Pending::ConfirmingRecovery) => {
                Pending::Recovering
            }
            (
                Action::CancelChoice { .. },
                Phase::Home,
                Pending::Choosing | Pending::ConfirmingRecovery,
            ) => {
                self.exchange.cancel_open.store(true, Ordering::Relaxed);
                Pending::Opening
            }
            (Action::CreateCard { .. }, Phase::Home | Phase::Paused, Pending::None)
                if !output.save_blocked =>
            {
                Pending::InstallingCards
            }
            (Action::ImportCards { .. }, Phase::Home, Pending::None) => Pending::InstallingCards,
            (Action::SaveSettings(_), Phase::Paused | Phase::Home, Pending::None) => {
                Pending::SavingSettings
            }
            (Action::Pause, Phase::Playing, Pending::None) => Pending::Pausing,
            (Action::Resume, Phase::Paused, Pending::None) => Pending::Resuming,
            (Action::ResumeForPaks, Phase::Paused, Pending::None)
                if output.pak_result == PakResult::Busy
                    && !output.save_blocked
                    && output.card_risk == CardRisk::None =>
            {
                Pending::Resuming
            }
            (
                Action::Return {
                    discard_programming: false,
                },
                Phase::Playing | Phase::Paused | Phase::Interrupted,
                Pending::None,
            ) => Pending::Returning,
            (
                Action::Return {
                    discard_programming: true,
                },
                Phase::Paused | Phase::Interrupted,
                Pending::None,
            ) if output.save_programming => Pending::Returning,
            (
                Action::Return { .. },
                Phase::Playing | Phase::Paused | Phase::Interrupted,
                Pending::None,
            ) if output.room.is_some() => Pending::Returning,
            (Action::End { .. }, Phase::Paused | Phase::Interrupted, Pending::None)
            | (Action::End { lose_place: false }, Phase::Playing, Pending::None) => {
                Pending::Returning
            }
            (
                Action::CopySaves {
                    end_after_copy,
                    export,
                    ..
                },
                Phase::Paused | Phase::Interrupted,
                Pending::None,
            ) if !(*end_after_copy && export.is_some())
                && (!end_after_copy
                    || (output.problem == Problem::WriteSave
                        && output.save_blocked
                        && !output.writes.game_boy_failed(output.conflicts)))
                && (output.save_board.is_some()
                    || output.installed_paks.contains(&PakChoice::Controller)) =>
            {
                output.save_copy = None;
                Pending::CopyingSaves
            }
            (Action::ChangePak(port, choice, _), Phase::Paused, Pending::None)
                if *port < gamepad::PORTS
                    && output.active_presence[*port] != Presence::Empty
                    && *choice != PakChoice::Voice
                    && output.installed_paks[*port] != PakChoice::Voice =>
            {
                Pending::ChangingPak
            }
            (Action::Practice, Phase::Paused, Pending::None)
                if output
                    .playback
                    .as_ref()
                    .is_some_and(movie::PlaybackOutput::can_practice) =>
            {
                Pending::Resuming
            }
            (Action::ReturnToMovie, Phase::Paused, Pending::None)
                if output
                    .playback
                    .as_ref()
                    .is_some_and(|m| m.practice.is_some()) =>
            {
                Pending::Resuming
            }
            (Action::WatchMovie(1..=9999), Phase::Paused, Pending::None)
                if output.movie != MovieStatus::Recording =>
            {
                Pending::Pausing
            }
            (Action::StopMovie, Phase::Playing | Phase::Paused, Pending::None)
                if output.playback.is_some() =>
            {
                Pending::Pausing
            }
            (Action::RecordMovie, Phase::Paused, Pending::None)
                if !output.save_blocked && output.movie != MovieStatus::Recording =>
            {
                Pending::Restarting
            }
            (Action::StopMovie, Phase::Paused, Pending::None)
                if output.movie == MovieStatus::Recording =>
            {
                Pending::Pausing
            }
            (Action::Restart, Phase::Paused, Pending::None) if !output.save_blocked => {
                Pending::Restarting
            }
            (Action::CaptureState, Phase::Paused, Pending::None) => Pending::CapturingState,
            // A quick save keeps playing. Frame advance holds and runs
            // toward a Pak change, which pause themselves, take none.
            (Action::CaptureState, Phase::Playing, Pending::None)
                if output.hold.is_none() && !output.pak_run =>
            {
                Pending::CapturingState
            }
            (Action::LoadState, Phase::Paused, Pending::None)
                if output.states[output.state_slot].is_some() =>
            {
                Pending::LoadingState
            }
            (Action::UndoLoad, Phase::Paused, Pending::None)
                if output.undo_load != UndoLoad::Nothing =>
            {
                Pending::LoadingState
            }
            (Action::UndoSave, Phase::Paused, Pending::None)
                if output.undo_save() != UndoSave::Nothing =>
            {
                Pending::CapturingState
            }
            (Action::ProtectState(_) | Action::RenameState(_), Phase::Paused, Pending::None)
                if output.states[output.state_slot].is_some() =>
            {
                Pending::CapturingState
            }
            (Action::Continue, Phase::Paused, Pending::None) if output.left_off.is_some() => {
                Pending::LoadingState
            }
            (Action::LoadState, Phase::Interrupted, Pending::None)
                if output.state_result == StateResult::RecoverRenderer =>
            {
                Pending::LoadingState
            }
            _ => return false,
        };
        if let Action::Open(request) = &action {
            output.card_recovery = false;
            output.recovery = if request.recovery.is_some() {
                Recovery::Selecting
            } else {
                Recovery::None
            };
        } else if matches!(action, Action::RecoverCard { .. }) {
            output.card_recovery = true;
            output.recovery = Recovery::Selecting;
        }
        let prepare_input = matches!(
            &action,
            Action::Open(_) | Action::Select { .. } | Action::RecoverCard { .. }
        );
        let importing = output.recovery == Recovery::Selecting;
        let entering_game = !importing
            && matches!(
                &action,
                Action::Resume | Action::Practice | Action::ResumeForPaks | Action::Select { .. }
            );
        let starts_session = matches!(action, Action::Open(_));
        if self.requests.as_ref().unwrap().send(action).is_err() {
            *output = Output::worker_failure();
            return false;
        }
        self.request += 1;
        if starts_session {
            *self.exchange.mouse.lock().unwrap() = Default::default();
            #[cfg(test)]
            output.room_trace.clear();
            self.session += 1;
        }
        output.pending = pending;
        output.recovery_paths = None;
        if matches!(pending, Pending::LoadingState | Pending::Restarting) {
            // The worker may retire this device before the next GUI poll.
            output.vulkan = None;
        }
        // The worker can prepare the game concurrently, but needs this lock
        // to publish Playing. Keep it until the first device attempt finishes
        // so a slow open cannot discard the opening fields of guest audio.
        // SDL playback callbacks use only the separate audio buffer.
        if let Some(io) = &mut self.sdl {
            io.reconnect_port = None;
        }
        if prepare_input {
            output.renderer_refusal = None;
            if self.sdl.is_none() {
                self.sdl = DesktopIo::for_profile(&self.layouts, &self.pad_order)
                    .inspect_err(|error| report_error!("desktop input/audio: {error}"))
                    .ok();
            }
            if let Some(io) = &mut self.sdl {
                if matches!(pending, Pending::Opening) {
                    io.end_controller_session();
                }
                io.rumble_tick = None;
                if !importing {
                    io.open_audio(Arc::clone(&self.exchange.audio));
                }
                if matches!(pending, Pending::Opening) && !importing {
                    // The worker can run its first field before the next GUI
                    // poll, and SDL reports pads only through queued events.
                    // Publish them now so Auto ports with a pad are present
                    // from that field.
                    let (mut ports, _, _) = io.pump(None, false, None, false);
                    release_controls(&mut ports);
                    self.exchange
                        .input
                        .lock()
                        .unwrap()
                        .set_gamepads(ports, false);
                }
            }
        }
        let live = controls_live(output.phase, pending);
        drop(output);
        // A quick save keeps every held control and later gamepad input.
        if !live {
            self.sampled_menu = None;
            self.reserve_menu_buttons = entering_game;
            self.set_keys(0, false, self.window_focused);
        }
        true
    }

    pub fn set_keys(&mut self, keys: u32, active: bool, window_focused: bool) {
        if self.input_active && !active {
            // The toolbar can take and return focus between two SDL polls.
            // Treat the first sample back as menu input even in that case.
            self.reserve_menu_buttons = true;
            self.sampled_menu = None;
        }
        self.input_active = active;
        self.window_focused = window_focused;
        if !active {
            self.pad_holds = PadHolds::default();
            self.publish_holds();
        }
        if !window_focused {
            self.sampled_menu = None;
            self.moving_gamepad_sticks = 0;
            if let Some(io) = &mut self.sdl {
                io.reconnect_port = None;
            }
        }
        // The key event already arrived on the GUI thread. Publish it at
        // once, then combine it with SDL's latest sample at the guest step.
        let active = match &mut self.exchange.observation().playback {
            Some(movie) => {
                if !active {
                    movie.keyboard_fast = false;
                    movie.pad_fast = false;
                }
                if let Some(input) = &mut movie.practice {
                    input.set_keys(keys, active);
                }
                false
            }
            None => active,
        };
        let keyboard = Self::keyboard(keys, active);
        self.exchange
            .input
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .set_keyboard(keyboard, active);
        if !active && let Some(io) = &mut self.sdl {
            io.update_rumble(None);
        }
    }

    fn keyboard(keys: u32, active: bool) -> ControllerState {
        if active {
            let mut state = input::controller(|key| {
                KEY_ORDER
                    .iter()
                    .position(|&candidate| candidate == key)
                    .is_some_and(|index| keys & (1 << index) != 0)
            });
            if keys & HALF_TILT != 0 {
                state.x = state.x.signum() * input::HALF_STICK;
                state.y = state.y.signum() * input::HALF_STICK;
            }
            state
        } else {
            ControllerState::default()
        }
    }

    fn sample_menu(&mut self, phase: Phase, pending: Pending) -> (Option<ControllerMenu>, bool) {
        let context = match (phase, pending) {
            // A quick save keeps the game's controls, including a Back chord.
            (Phase::Playing, Pending::None | Pending::CapturingState) if self.input_active => {
                Some(ControllerMenu::Game)
            }
            (Phase::Playing, Pending::None) if self.room_menu => Some(ControllerMenu::Pause),
            (Phase::Paused | Phase::Interrupted, Pending::None) => Some(ControllerMenu::Pause),
            (Phase::Home, Pending::Choosing) => Some(ControllerMenu::Archive),
            (Phase::Home, Pending::ConfirmingRecovery) => Some(ControllerMenu::Recovery),
            (Phase::Home, Pending::None) if self.home_activate => Some(ControllerMenu::Home),
            // Home moves like the pause menu.
            (Phase::Home, Pending::None) => Some(ControllerMenu::Pause),
            // So does a room's page while the room connects. The window takes
            // only Back for another game that opens.
            (Phase::Home, Pending::Opening) => Some(ControllerMenu::Opening),
            _ => None,
        };
        // Edges belong to the same focused menu as the previous service poll.
        // A request can finish before that poll observes the transition.
        let settled = context.filter(|_| self.window_focused);
        let ready = std::mem::replace(&mut self.sampled_menu, settled) == settled;
        let away = phase == Phase::Playing && !self.input_active;
        let reserve_buttons = self.reserve_menu_buttons
            || away
            || matches!(phase, Phase::Paused | Phase::Interrupted)
            // The button that starts a game stays out of it until released.
            || (phase, pending) == (Phase::Home, Pending::None)
            || matches!(
                pending,
                Pending::Opening | Pending::Choosing | Pending::ConfirmingRecovery
            );
        if matches!(phase, Phase::Playing | Phase::Home) && pending == Pending::None {
            self.reserve_menu_buttons = away;
        }
        (settled.filter(|_| ready), reserve_buttons)
    }

    /// Open the gamepads before the first game, so that they work on Home.
    /// Opening a game does it otherwise. The caller chooses the moment,
    /// because it can hold up the event thread.
    pub fn open_gamepads(&mut self) {
        if self.sdl.is_none() {
            self.sdl = DesktopIo::for_profile(&self.layouts, &self.pad_order)
                .inspect_err(|error| report_error!("desktop input: {error}"))
                .ok();
        }
    }

    /// Whether any port has a gamepad, for the frontend's polling rate.
    #[must_use]
    pub fn has_gamepad(&self) -> bool {
        self.sdl
            .as_ref()
            .and_then(|io| io.gamepads.as_ref())
            .is_some_and(|pads| (0..gamepad::PORTS).any(|port| pads.pad(port).is_some()))
    }

    /// Let the bottom face button of any gamepad only activate Home, while
    /// the frontend shows something there that a gamepad must be able to
    /// leave. Otherwise the primary gamepad moves through Home.
    pub fn set_home_activate(&mut self, on: bool) {
        self.home_activate = on;
    }

    /// Let the primary gamepad move through a menu that covers a room's
    /// game, which goes on, once the game no longer has the controls.
    pub fn set_room_menu(&mut self, on: bool) {
        self.room_menu = on;
    }

    /// Fast-forward while `on` from the keyboard, uncapped unless the
    /// profile sets a limit. The event
    /// thread turns this off whenever the game loses its keys, so a release
    /// is never missed. Holding Back and the right trigger on the primary
    /// gamepad also fast-forwards while the game has the controls.
    pub fn set_fast_forward(&mut self, on: bool) {
        if let Some(movie) = &mut self.exchange.observation().playback {
            movie.keyboard_fast = on;
            return;
        }
        self.keyboard_fast = on;
        self.publish_holds();
    }

    /// Run timed play at the profile's slow-motion speed while `on`, with
    /// audio muted. Like
    /// fast-forward, the event thread turns it off whenever the game
    /// loses its keys, and Back with the left trigger also holds it.
    /// Fast-forward takes precedence while both are on.
    pub fn set_slow_motion(&mut self, on: bool) {
        self.keyboard_slow = on && self.exchange.observation().playback.is_none();
        self.publish_holds();
    }

    /// Go back through the last seconds of timed play while `on`, if the
    /// profile's rewind setting keeps them. Play goes on from where it is
    /// let go. Like fast-forward, the event thread turns it off whenever the
    /// game loses its keys, and a Back shortcut also holds it.
    pub fn set_rewind(&mut self, on: bool) {
        self.keyboard_rewind = on && self.exchange.observation().playback.is_none();
        self.publish_holds();
    }

    /// Hold the GameShark button while `on`: some cheats store only then.
    /// Like fast-forward, the event thread lets it go whenever the game
    /// loses its keys, and a Back shortcut also holds it.
    pub fn set_gameshark(&mut self, on: bool) {
        self.keyboard_gameshark = on && self.exchange.observation().playback.is_none();
        self.publish_holds();
    }

    /// Turn the named cheats on and the file's others off, in a paused game
    /// that was opened with a cheat file. What a cheat has already written
    /// stays, and boot-time codes wait for a restart. Nothing changes if
    /// the game can't take them, such as one that can't be used.
    pub fn change_cheats(&mut self, on: Vec<String>) -> bool {
        let mut output = self.exchange.observation();
        if output.phase != Phase::Paused || output.pending != Pending::None {
            return false;
        }
        if output.playback.is_some() {
            return false;
        }
        let Some(cheats) = &output.cheats else {
            return false;
        };
        let Ok(codes) = cheats.list.chosen(Some(&on)) else {
            return false;
        };
        let cheats = GameCheats {
            file: cheats.file.clone(),
            list: cheats.list.clone(),
            on,
            codes: codes.len(),
        };
        let requests = self.requests.as_ref();
        if requests.is_none_or(|requests| requests.send(Action::SetCheats(codes)).is_err()) {
            return false;
        }
        output.cheats = Some(Arc::new(cheats));
        true
    }

    /// Request an action. One that saves or leaves this point takes what the
    /// window shows, to tell a state of it by.
    pub fn request_with(&mut self, action: Action, shown: Option<StatePicture>) -> bool {
        if !matches!(
            action,
            Action::CaptureState
                | Action::LoadState
                | Action::UndoLoad
                | Action::Continue
                | Action::Return { .. }
                | Action::End { .. }
        ) {
            return self.request(action);
        }
        self.exchange.observation().shown = shown.map(Arc::new);
        let accepted = self.request(action);
        if !accepted {
            self.exchange.observation().shown = None;
        }
        accepted
    }

    /// Use the game's next state slot, and the first after the last. The
    /// states themselves stay. Refused while a request is pending, so that
    /// a capture or load keeps its slot.
    pub fn next_state_slot(&mut self) -> bool {
        self.move_state_slot(1)
    }

    /// The same the other way, with the last slot before the first.
    pub fn previous_state_slot(&mut self) -> bool {
        self.move_state_slot(STATE_SLOTS - 1)
    }

    fn move_state_slot(&mut self, by: usize) -> bool {
        let mut output = self.exchange.observation();
        if !matches!(output.phase, Phase::Playing | Phase::Paused)
            || output.pending != Pending::None
            || output.playback.is_some()
            || output.room.is_some()
        {
            return false;
        }
        output.state_slot = (output.state_slot + by) % STATE_SLOTS;
        // The last result was the other slot's.
        output.state_result = StateResult::Idle;
        true
    }

    fn publish_holds(&self) {
        let pad = if self.input_active {
            self.pad_holds
        } else {
            PadHolds::default()
        };
        self.exchange
            .fast_forward
            .store(self.keyboard_fast || pad.fast, Ordering::Relaxed);
        self.exchange
            .slow_motion
            .store(self.keyboard_slow || pad.slow, Ordering::Relaxed);
        self.exchange
            .rewind
            .store(self.keyboard_rewind || pad.rewind, Ordering::Relaxed);
        self.exchange
            .gameshark
            .store(self.keyboard_gameshark || pad.gameshark, Ordering::Relaxed);
    }

    pub(crate) fn audio(&self) -> &AudioBuffer {
        &self.exchange.audio
    }

    pub fn audio_queue(&self) -> QueueHealth {
        self.exchange.audio.snapshot()
    }

    /// Consume at most one completed frame without waiting for the GPU.
    /// Only the event thread services SDL, on a device tick. Worker wakeups
    /// can pull without waiting for that tick.
    pub fn observe(&mut self, service_io: bool) -> Observation {
        let (mut view, rumble_motors) = {
            let mut output = self.exchange.observation();
            if self.worker.as_ref().is_some_and(JoinHandle::is_finished)
                && output.problem != Problem::Worker
            {
                *output = Output::worker_failure();
            }
            // Keep the player reserved until the UI has the complete receipt.
            // A later port can fail after earlier cards have been installed.
            let card_install = output.card_install.take();
            if card_install.is_some() {
                debug_assert_eq!(output.pending, Pending::InstallingCards);
                output.pending = Pending::None;
            }
            // A completed write remains reserved until this event-thread
            // handoff. Never resume against the old bindings after replacement.
            let edit_result = output.settings.take().map(|(result, change)| {
                debug_assert_eq!(output.pending, Pending::SavingSettings);
                output.pending = Pending::None;
                if matches!(change, Change::Game { .. }) {
                    // Keep the old settings for the next checked write.
                    // They may no longer describe the file on disk.
                    output.game_ports_uncertain = !result.replaced();
                }
                if result.replaced() {
                    match change {
                        Change::Console { next, .. } => output.console = next,
                        Change::Defaults { next, .. } => self.saved_setup = Some(next),
                        Change::Game { next, .. } => output.game_ports = Some(next),
                        Change::Keys { next, .. } => self.key_bindings = next,
                        Change::Buttons { next, .. } => self.pad_bindings = next,
                        Change::GameButtons { next, .. } => output.game_buttons.saved = Some(next),
                        Change::Range { next, .. } => {
                            self.exchange.input.lock().unwrap().sticks = next
                        }
                        Change::Toggles { next, .. } => {
                            self.exchange.input.lock().unwrap().set_toggles(next)
                        }
                        Change::Speed { next, .. } => *self.exchange.speed.lock().unwrap() = next,
                        Change::TextSize { next, .. } => self.text_size = next,
                        Change::Appearance { next, .. } => self.appearance = next,
                        Change::Launch { next, .. } => self.launch_settings = next,
                        Change::Layouts { next, .. } => {
                            controller_setup::replace(&mut self.layouts, self.sdl.as_ref(), next);
                        }
                        Change::PadOrder { next, .. } => self.pad_order = next,
                        Change::GameStart { next, .. } => output.game_start = Some(next),
                        Change::RepairStart { .. } => {
                            output.game_start = Some(GameStart::default());
                            output.game_start_problem = None;
                        }
                        Change::WiderView { next, .. } => output.wider_view.saved = Some(next),
                        Change::RepairWiderView { .. } => {
                            output.wider_view = GameView {
                                saved: Some(WiderView::default()),
                                problem: None,
                            }
                        }
                        Change::Display { next, .. } => self.display = next,
                        Change::GameDisplay { next, .. } => output.game_display.saved = Some(next),
                        Change::DeleteButtons { .. } => output.game_buttons.saved = None,
                        Change::DeleteDisplay { .. } => output.game_display.saved = None,
                        Change::RepairPorts { .. } => {
                            output.game_ports = Some(GamePorts::default());
                            output.game_ports_problem = None;
                        }
                        Change::RepairButtons { .. } => {
                            output.game_buttons = GameButtons {
                                readable: true,
                                ..GameButtons::default()
                            }
                        }
                        Change::RepairDisplay { .. } => {
                            output.game_display = GameDisplay {
                                readable: true,
                                ..GameDisplay::default()
                            }
                        }
                    }
                }
                result
            });
            let presence = if output.phase == Phase::Home {
                self.presence
            } else {
                output.active_presence
            };
            let recommendations = pinch64_host::AutoPak::for_cartridge(output.save_digest);
            // Help describes what the game supports even when a reserved
            // controller rules it out for the next launch.
            let automatic = PakChoice::recommendations(output.auto_pak_game, [false; 4]);
            let mut next_paks = self.requested_paks;
            let mut next_overrides = self.session_paks;
            if output.phase == Phase::Paused {
                for (port, pak) in output.transfers.iter().enumerate() {
                    if pak.is_some() {
                        restore_transfer(&mut next_paks, &mut next_overrides, port);
                    }
                }
            }
            let (next_ports, next_card_conflict) = if output.phase == Phase::Paused
                && output.game_ports.is_some()
                && !output.game_ports_uncertain
            {
                let next = LaunchPorts::resolve(
                    self.presence,
                    self.session_ports,
                    next_paks,
                    next_overrides,
                    output.game_ports,
                    PakChoice::recommendations(output.auto_pak_game, self.reserved_pads()),
                );
                (
                    Some(next.plans()),
                    Progress::card_conflict(next.paks, next.assigned),
                )
            } else {
                (None, None)
            };
            let (guest, work) = output.work_budget.last_window().unwrap_or_default();
            (
                Observation {
                    revision: Revision {
                        request: self.request,
                        session: self.session,
                        timeline: output.timeline + u64::from(output.playback.is_some()),
                        field: output
                            .playback
                            .as_ref()
                            .map_or(output.fields, |movie| movie.fields),
                    },
                    phase: output.phase,
                    pending: output.pending,
                    edit_result,
                    card_install,
                    problem: output.problem,
                    archive_labels: Arc::clone(&output.archive_labels),
                    menu_commands: Vec::new(),
                    quit_requested: false,
                    controller_pause_available: self.controller_pause_available,
                    save_blocked: output.save_blocked,
                    save_programming: output.save_programming,
                    eeprom_writes_accepted: output.eeprom_activity.writes_accepted,
                    eeprom_writes_busy: output.eeprom_activity.writes_busy,
                    eeprom_reads_busy: output.eeprom_activity.reads_busy,
                    buffered_eeprom: output.buffered_eeprom,
                    conflicts: output.conflicts,
                    writes: output.writes,
                    console: output.console,
                    active_console: output.active_console,
                    save_digest: output.save_digest,
                    source_digest: output.source_digest,
                    cheats: output.cheats.clone(),
                    volume: self.volume,
                    display: output.game_display.in_use(self.display),
                    own_display: output
                        .game_display
                        .readable
                        .then_some(output.game_display.uses_own()),
                    own_display_kept: output.game_display.saved.is_some_and(|game| !game.in_use),
                    display_problem: output.game_display.problem,
                    game_start: output.game_start,
                    game_start_problem: output.game_start_problem,
                    wider_view: output.wider_view.saved,
                    wider_view_problem: output.wider_view.problem,
                    engine: output.engine,
                    double_refused: output.double_refused,
                    own_buttons: output
                        .game_buttons
                        .readable
                        .then_some(output.game_buttons.saved.is_some_and(|game| game.in_use)),
                    own_buttons_kept: output.game_buttons.saved.is_some_and(|game| !game.in_use),
                    buttons_problem: output.game_buttons.problem,
                    audio_unavailable: false,
                    audio_health: output.audio_health,
                    pacing_health: output.pacing_health,
                    worker_run: output.worker_run,
                    input_digest: output.input_digest.clone().map(|d| d.finish()),
                    keyboard_sampling: output.keyboard_sampling,
                    gamepad_sampling: output.gamepad_sampling,
                    native_rsp: output.native_rsp,
                    window_guest_ns: guest.as_nanos() as u64,
                    window_work_ns: work.as_nanos() as u64,
                    sustained_over_budget: output.work_budget.over_budget(),
                    vulkan: output.vulkan,
                    renderer_refusal: output.renderer_refusal,
                    pause_on_disconnect: self.pause_on_disconnect,
                    requested_expansion: self.expansion,
                    expansion_active: output.expansion_active,
                    television: output.television,
                    expansion_conflict: output.expansion_conflict,
                    changed_boot_code: output.changed_boot_code,
                    short_fields: output.playback.is_none() && output.short_fields(),
                    may_be_cut_off: output.may_be_cut_off,
                    save_board: output.save_board,
                    presence,
                    game_settings: output.game_ports.map(Into::into),
                    game_settings_problem: output.game_ports_problem,
                    next_ports,
                    next_card_conflict,
                    game_card_available: output.game_card_available,
                    card_risk: output.card_risk,
                    missing_save_card: std::num::NonZeroU32::new(
                        output.missing_save_card(recommendations),
                    )
                    .map(|port| port.get()),
                    auto_paks: automatic.map(PakChoice::fresh_auto),
                    session_ports: self.session_ports,
                    session_paks: next_overrides,
                    requested_paks: next_paks,
                    requested_game_boys: self.game_boys.clone(),
                    game_boy_saves: output.game_boy_saves.clone(),
                    transfers: output.transfers.clone(),
                    cards: output.cards,
                    space: output.space,
                    notes: output.notes,
                    recorded_layout: output.recorded_layout,
                    installed_paks: output.installed_paks,
                    voice: output.voice.feedback.clone(),
                    gamepad_revision: 0,
                    moving_gamepad_sticks: 0,
                    missing_gamepads: 0,
                    unknown_controllers: Default::default(),
                    reconnect_port: None,
                    state_slot: output.state_slot,
                    has_state: output.states[output.state_slot].is_some(),
                    undo_load: output.undo_load,
                    left_off: output.left_off.clone(),
                    state_name: output.states_kept.name(output.state_slot),
                    state_saved: output.states[output.state_slot].clone().unwrap_or_default(),
                    state_unkept: output
                        .state_unkept
                        .iter()
                        .map(|failed| failed.load(Ordering::Relaxed))
                        .max()
                        .unwrap_or(0),
                    unkept_ends: output.unkept_ends,
                    slot_unkept: output.state_unkept[output.state_slot].load(Ordering::Relaxed)
                        != 0,
                    undo_save: output.undo_save(),
                    protection: output.protection(),
                    state_picture: output.state_pictures.get(output.state_slot),
                    state_result: output.state_result,
                    pak_result: output.pak_result,
                    recovery: output.recovery,
                    card_recovery: output.card_recovery,
                    recovery_paths: output.recovery_paths.clone(),
                    save_copy: output.save_copy,
                    copy_target: output.copy_target,
                    guest_ticks: output
                        .playback
                        .as_ref()
                        .map_or(output.guest_ticks, |movie| movie.ticks),
                    picture: if output.playback.is_some() {
                        Picture::Shown
                    } else {
                        output.picture()
                    },
                    frame: if let Some(movie) = &mut output.playback {
                        movie.observed = true;
                        movie.pictures.take(&self.exchange)
                    } else {
                        output.pictures.take(&self.exchange)
                    },
                    movie: output.movie,
                    practicing: output
                        .playback
                        .as_ref()
                        .is_some_and(|m| m.practice.is_some()),
                    practice_failed: output.playback.as_ref().is_some_and(|m| m.failed),
                    movie_position: output.playback.as_ref().map(|m| (m.matched, m.total)),
                    hold: output.hold.filter(|_| output.phase == Phase::Playing),
                    pak_run: output.pak_run && output.phase == Phase::Playing,
                    fast_forward: output
                        .fast_forward
                        .filter(|_| output.phase == Phase::Playing),
                    slow_motion: output.slow_motion && output.phase == Phase::Playing,
                    rewind: output.rewind.filter(|_| output.phase == Phase::Playing),
                    room: output.room.clone(),
                },
                output.rumble_motors,
            )
        };
        let (phase, pending, presence) = (view.phase, view.pending, view.presence);
        if phase == Phase::Home
            && pending != Pending::Opening
            && let Some(io) = &mut self.sdl
        {
            io.audio = None;
        }
        let playing = phase == Phase::Playing && pending == Pending::None;
        let live = controls_live(phase, pending);
        let identifying = self.window_focused
            && pending == Pending::None
            && matches!(phase, Phase::Home | Phase::Paused | Phase::Interrupted);
        if service_io {
            let active = live && self.input_active && view.movie != MovieStatus::Watching;
            let rumble_tick = active.then_some((view.guest_ticks, rumble_motors));
            let (menu, reserve_buttons) = self.sample_menu(phase, pending);
            let primary_missing = self.sdl.as_ref().is_some_and(|io| io.missing & 1 != 0);
            let shortcuts = self.speed().shortcuts;
            let (mut ports, commands, can_pause) = self
                .sdl
                .as_mut()
                .map(|io| {
                    io.chords.voice = active && view.installed_paks.contains(&PakChoice::Voice);
                    io.set_shortcuts(shortcuts);
                    // Opening a game has already sampled its seats. Keep them
                    // reserved while the worker loads, even on the Home screen.
                    let in_session = phase != Phase::Home
                        || (pending == Pending::Opening && view.recovery != Recovery::Selecting);
                    io.pump(menu, reserve_buttons, rumble_tick, in_session)
                })
                .unwrap_or_default();
            if let Some(io) = &mut self.sdl {
                io.sample_travel(
                    &ports,
                    phase == Phase::Paused && pending == Pending::None,
                    self.window_focused,
                );
            }
            self.moving_gamepad_sticks = if identifying {
                ports.iter().enumerate().fold(0, |mask, (port, state)| {
                    // A deliberate half-stick tilt distinguishes a device
                    // from ordinary resting stick drift. Gameplay is unchanged.
                    if state.is_some_and(|pad| pad.x.unsigned_abs().max(pad.y.unsigned_abs()) >= 64)
                    {
                        mask | (1 << port)
                    } else {
                        mask
                    }
                })
            } else {
                0
            };
            // Back with a speed or GameShark shortcut on the primary gamepad
            // acts for as long as both are held.
            // Movie shortcuts never arm the ordinary game's held controls.
            if view.practicing
                && let Some(io) = &self.sdl
            {
                io.map_gamepad(&mut ports, &self.buttons());
            }
            if view.movie == MovieStatus::Watching
                && let Some(movie) = &mut self.exchange.observation().playback
            {
                if let Some(input) = &mut movie.practice {
                    input.pads(
                        ports,
                        playing && self.input_active,
                        self.sticks(),
                        self.sdl.as_ref().map_or(0, |io| io.missing),
                    );
                }
                movie.pad_fast = playing
                    && self.input_active
                    && self.sdl.as_ref().is_some_and(|io| io.pad_holds().fast);
            }
            self.pad_holds = match &self.sdl {
                Some(io) if active => io.pad_holds(),
                _ => PadHolds::default(),
            };
            self.publish_holds();
            self.controller_pause_available = can_pause;
            view.controller_pause_available = can_pause;
            view.quit_requested = self
                .sdl
                .as_mut()
                .is_some_and(|io| std::mem::take(&mut io.quit_requested));
            view.menu_commands = commands;
            if view.installed_paks.contains(&PakChoice::Voice) {
                view.menu_commands.retain(|command| {
                    if let MenuCommand::Voice(action) = command {
                        self.voice_action(*action);
                        false
                    } else {
                        true
                    }
                });
            }
            if !active {
                release_controls(&mut ports);
            } else if let Some(io) = &self.sdl {
                io.map_gamepad(&mut ports, &self.buttons());
            }
            {
                let mut input = self.exchange.input.lock().unwrap();
                input.missing_pads = self.sdl.as_ref().map_or(0, |io| io.missing);
                input.set_gamepads(ports, active);
            }

            // Only a new loss can pause. Resume with the keyboard must
            // work while the pad is still missing. A missing second pad
            // remains a reserved multiplayer seat until explicitly reassigned.
            // A loss during a quick save pauses once the capture ends.
            let still_missing = self.sdl.as_ref().is_some_and(|io| io.missing & 1 != 0);
            self.disconnect_pause_due &= live && still_missing;
            if live
                && self.pause_on_disconnect
                && !primary_missing
                && still_missing
                // A mouse in seat one makes the lost pad irrelevant.
                // Anywhere else it makes this a multiplayer setup.
                && !view.installed_paks.contains(&PakChoice::Mouse)
                && presence[0] != Presence::Empty
                && (1..gamepad::PORTS).all(|port| !presence[port].present(ports[port].is_some()))
            {
                self.disconnect_pause_due = true;
            }
            if self.disconnect_pause_due && playing && self.request(Action::Pause) {
                self.disconnect_pause_due = false;
                if view.room.is_none() {
                    view.pending = Pending::Pausing;
                    view.revision.request = self.request;
                }
                view.menu_commands.clear();
            }
        }

        if let Some(io) = &self.sdl {
            view.gamepad_revision = io.gamepad_revision;
            view.missing_gamepads = io.missing;
            view.unknown_controllers = io.unknown.iter().map(|(_, name)| name.clone()).collect();
            view.reconnect_port = io.reconnect_port;
        }
        if identifying {
            view.moving_gamepad_sticks = self.moving_gamepad_sticks;
        }
        // The device stays open and can recover while the game is paused.
        view.audio_unavailable =
            (live || phase == Phase::Paused) && !self.exchange.audio.available();
        view
    }
}

impl Player {
    /// Stop accepting work, wait for persistence and join without requiring
    /// another event-loop turn. Propagate failure to the process exit status.
    pub fn finish(mut self) -> std::io::Result<()> {
        self.stop()
    }

    fn stop(&mut self) -> std::io::Result<()> {
        let Some(worker) = self.worker.take() else {
            return Ok(());
        };
        self.set_keys(0, false, false);
        self.exchange.cancel_open.store(true, Ordering::Relaxed);
        self.startup = None;
        drop(self.requests.take());
        // The worker owns every writer. Even a failed join is terminal and
        // must not be reported as an ordinary return to Home.
        let result = worker.join();
        self.sdl = None;
        let readback = self.stop_reader();
        result.map_err(|_| {
            std::io::Error::other("Session worker failed. Progress may be incomplete.")
        })??;
        readback
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        if let Err(error) = self.stop() {
            report_error!("player shutdown: {error}");
        }
    }
}

// Order agrees with the stored key bindings. SDL keyboard policy (opposing stick
// directions and guest button assignment) stays in the shared Rust mapper.
const KEY_ORDER: [Scancode; 18] = [
    Scancode::Left,
    Scancode::Right,
    Scancode::Down,
    Scancode::Up,
    Scancode::T,
    Scancode::G,
    Scancode::F,
    Scancode::H,
    Scancode::X,
    Scancode::C,
    Scancode::A,
    Scancode::S,
    Scancode::Z,
    Scancode::I,
    Scancode::K,
    Scancode::J,
    Scancode::L,
    Scancode::Return,
];

/// The key after those, which holds the stick keys to half their tilt.
const HALF_TILT: u32 = 1 << KEY_ORDER.len();

mod awake;
mod controller_setup;
mod movie;
mod voice;
pub use voice::{VoiceAction, VoiceFeedback, VoiceResult};
mod pad_order;
pub use movie::MovieStatus;
mod readback;
mod reserve;
mod rewind;
mod room;
mod stick_center;
mod tempo;

pub use controller_setup::SetupStep;
pub use rewind::{RewindStop, Rewinding};
pub use room::{
    Knock as RoomKnock, RoomCopy, RoomInternet, RoomPlan, RoomProblem, RoomProgress, RoomSeat,
    RoomStart, RoomView,
};
pub use tempo::{Slow, SlowCause};

struct DesktopIo {
    calibration: stick_center::Calibration,
    audio: Option<DeviceOutput>,
    gamepads: Option<gamepad::Gamepads>,
    /// Connected controllers whose buttons SDL doesn't know, with their
    /// names. They can't be used as gamepads.
    unknown: Vec<(JoystickId, String)>,
    setup: Option<controller_setup::Setup>,
    events: EventPump,
    quit_requested: bool,
    menu_buttons_held: [u16; gamepad::PORTS],
    gamepad_revision: u32,
    /// Which gamepads come first, also while that isn't saved.
    pad_order: Order,
    /// The assignments last put in order or chosen by the player.
    /// None before SDL reports the gamepads connected at startup.
    ordered_revision: Option<u32>,
    /// SDL forgets the kind on disconnect. A reserved seat still needs it.
    primary_kind: Option<Guid>,
    missing: u32,
    unassigned: Vec<UnassignedPad>,
    reconnect_port: Option<usize>,
    rumble_tick: Option<u64>,
    /// The primary gamepad's shortcuts, started by Back.
    chords: Chords,
    /// The primary gamepad's triggers in event order. SDL's live state can
    /// run ahead of the events still queued in one drain.
    primary_triggers: PrimaryTriggers,
    menu_repeat: Option<MenuRepeat>,
    sdl: Sdl,
}

struct Chords {
    voice: bool,
    back: BackPress,
    /// Gamepad sources completing the shortcuts, in [`Shortcut::ALL`] order.
    sources: [u8; SHORTCUTS],
    /// Sources, by bit and port, that completed a shortcut on the primary
    /// gamepad. They stay hidden from the game until released, even after
    /// Back, and move with the gamepad when it changes ports.
    hidden: [u32; gamepad::PORTS],
}

impl Chords {
    /// Act on a shortcut source pressed while Back is held: a speed,
    /// GameShark or rewind shortcut is held, the others give a command. None if no
    /// shortcut uses the source.
    fn press(&mut self, source: u8) -> Option<Option<MenuCommand>> {
        if self.voice && matches!(source, 5 | 7) && !self.sources.contains(&source) {
            self.back.used = true;
            self.hidden[0] |= 1 << source;
            return Some(Some(MenuCommand::Voice(if source == 5 {
                VoiceAction::Next
            } else {
                VoiceAction::Say
            })));
        }
        let index = self.sources.iter().position(|&used| used == source)?;
        self.back.used = true;
        self.hidden[0] |= 1 << source;
        Some(match Shortcut::ALL[index] {
            Shortcut::FastForward => {
                self.back.holds.fast = true;
                None
            }
            Shortcut::SlowMotion => {
                self.back.holds.slow = true;
                None
            }
            Shortcut::GameShark => {
                self.back.holds.gameshark = true;
                None
            }
            Shortcut::Rewind => {
                self.back.holds.rewind = true;
                None
            }
            Shortcut::QuickSave => Some(MenuCommand::QuickSave),
            Shortcut::QuickLoad => Some(MenuCommand::QuickLoad),
            Shortcut::Screenshot => Some(MenuCommand::Screenshot),
            Shortcut::NextSlot => Some(MenuCommand::NextSlot),
            Shortcut::PreviousGame => Some(MenuCommand::PreviousGame),
            Shortcut::FrameAdvance => Some(MenuCommand::FrameAdvance),
        })
    }

    fn release(&mut self, source: u8) {
        self.hidden[0] &= !(1 << source);
        match self.sources.iter().position(|&used| used == source) {
            Some(index) if Shortcut::ALL[index] == Shortcut::FastForward => {
                self.back.holds.fast = false;
            }
            Some(index) if Shortcut::ALL[index] == Shortcut::SlowMotion => {
                self.back.holds.slow = false;
            }
            Some(index) if Shortcut::ALL[index] == Shortcut::GameShark => {
                self.back.holds.gameshark = false;
            }
            Some(index) if Shortcut::ALL[index] == Shortcut::Rewind => {
                self.back.holds.rewind = false;
            }
            _ => {}
        }
    }
}

/// A Back press on the primary gamepad during play. A shortcut source
/// pressed while it is held acts. Released without one it pauses.
#[derive(Clone, Copy, Default)]
struct BackPress {
    armed: bool,
    used: bool,
    /// Held shortcuts pressed since Back went down. A source already held,
    /// such as Z, stays a game control until released.
    holds: PadHolds,
}

/// Held on the primary gamepad: Back with the fast-forward shortcut, the
/// right trigger by default, the slow-motion one, the left trigger, the
/// GameShark button, the right face button, or rewind, left on the D-pad.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct PadHolds {
    fast: bool,
    slow: bool,
    gameshark: bool,
    rewind: bool,
}

#[derive(Clone, Copy, Default)]
struct PrimaryTriggers {
    right: bool,
    left: bool,
}

/// Trigger travel past which a trigger counts as pressed, as for Z.
const TRIGGER_PRESSED: i16 = 0x4000;

/// Gamepad sources, as in [`PadBindings`], that are buttons. The triggers
/// are sources 2 and 16; sources 10 to 13 are right-stick directions.
const SOURCE_BUTTONS: [(u8, Button); 11] = [
    (0, Button::South),
    (1, Button::West),
    (3, Button::Start),
    (4, Button::DPadUp),
    (5, Button::DPadDown),
    (6, Button::DPadLeft),
    (7, Button::DPadRight),
    (8, Button::LeftShoulder),
    (9, Button::RightShoulder),
    (14, Button::East),
    (15, Button::North),
];

fn button_source(button: Button) -> Option<u8> {
    SOURCE_BUTTONS
        .iter()
        .find_map(|&(source, key)| (key == button).then_some(source))
}

/// Whether a gamepad source that can complete a shortcut is held now.
fn source_held(pad: &Gamepad, source: u8) -> bool {
    match source {
        2 => pad.axis(Axis::TriggerLeft) > TRIGGER_PRESSED,
        16 => pad.axis(Axis::TriggerRight) > TRIGGER_PRESSED,
        _ => SOURCE_BUTTONS
            .iter()
            .any(|&(held, button)| held == source && pad.button(button)),
    }
}

struct UnassignedPad {
    id: JoystickId,
    pad: Gamepad,
    confirm_held: bool,
    // Only a Back press observed while seat 1 is missing can start a claim.
    primary_armed: bool,
}

/// Follow the connected controllers that SDL has no button layout for. SDL
/// reports every controller as a joystick first, then those it knows as
/// gamepads.
fn follow_unknown(sdl: &Sdl, unknown: &mut Vec<(JoystickId, String)>, event: &Event) {
    match *event {
        Event::JoyDeviceAdded { which, .. }
            if !unknown.iter().any(|&(id, _)| id == which)
                && !sdl.gamepad().is_ok_and(|pads| pads.is_gamepad(which)) =>
        {
            // Another program can keep the device from opening. It is still
            // connected, only without a name.
            let name = sdl
                .joystick()
                .ok()
                .and_then(|joysticks| joysticks.open(which).ok())
                .map_or_else(String::new, |device| device.name());
            unknown.push((which, name));
        }
        // SDL can learn a layout while the controller is connected.
        Event::JoyDeviceRemoved { which, .. } | Event::GamepadAdded { which, .. } => {
            unknown.retain(|&(id, _)| id != which);
        }
        _ => {}
    }
}

fn guest_button(button: Button) -> Option<u16> {
    gamepad::BUTTONS
        .iter()
        .find_map(|&(key, bit, _)| (key == button).then_some(bit))
}

impl DesktopIo {
    /// Also use the controllers that the player set up, and the order that
    /// the player gave the gamepads.
    fn for_profile(
        layouts: &pinch64_sdl::layouts::Layouts,
        pad_order: &Order,
    ) -> Result<Self, String> {
        let mut io = Self::new()?;
        io.learn(layouts.iter());
        io.pad_order = pad_order.clone();
        Ok(io)
    }

    fn new() -> Result<Self, String> {
        let sdl = sdl3::init().map_err(|error| error.to_string())?;
        let events = sdl.event_pump().map_err(|error| error.to_string())?;
        let gamepads = sdl
            .gamepad()
            .inspect_err(|error| report_error!("gamepads: {error}"))
            .ok();
        Ok(Self {
            audio: None,
            calibration: Default::default(),
            gamepads: gamepads.map(gamepad::Gamepads::new),
            unknown: Vec::new(),
            setup: None,
            events,
            quit_requested: false,
            menu_buttons_held: [0; gamepad::PORTS],
            gamepad_revision: 0,
            pad_order: Order::default(),
            ordered_revision: None,
            primary_kind: None,
            missing: 0,
            unassigned: Vec::new(),
            reconnect_port: None,
            rumble_tick: None,
            chords: Chords {
                voice: false,
                back: BackPress::default(),
                sources: Shortcut::DEFAULTS,
                hidden: [0; gamepad::PORTS],
            },
            primary_triggers: PrimaryTriggers::default(),
            menu_repeat: None,
            sdl,
        })
    }

    fn open_audio(&mut self, buffer: Arc<AudioBuffer>) {
        // A new request can arrive after Return finished but before the GUI
        // polled Home. Retire that owner before opening against its buffer.
        self.audio = None;
        self.audio = Some(DeviceOutput::new(&self.sdl, buffer));
    }

    fn end_controller_session(&mut self) {
        self.calibration = Default::default();
        if self.missing == 0 && self.unassigned.is_empty() {
            return;
        }
        self.missing = 0;
        self.reconnect_port = None;
        self.gamepad_revision = self.gamepad_revision.wrapping_add(1);
        self.assign_unclaimed();
    }

    fn assign_unclaimed(&mut self) {
        if let Some(gamepads) = &mut self.gamepads {
            for candidate in self.unassigned.drain(..) {
                if let Some(port) = gamepads.attach_first_free(candidate.pad) {
                    self.menu_buttons_held[port] = guest_button(Button::South).unwrap();
                    self.chords.hidden[port] = 0;
                    self.gamepad_revision = self.gamepad_revision.wrapping_add(1);
                }
            }
        }
    }

    fn arm_reconnect(&mut self, port: usize) {
        for candidate in &mut self.unassigned {
            candidate.confirm_held = candidate.pad.button(Button::South);
        }
        self.reconnect_port = Some(port);
    }

    /// Move or swap gamepads between ports, with the buttons they keep
    /// out of the game until released.
    fn move_pad(&mut self, first: usize, second: usize, replace: bool) -> bool {
        let Some(pads) = self.gamepads.as_mut() else {
            return false;
        };
        if replace {
            if first >= gamepad::PORTS || pads.pad(second).is_some() {
                return false;
            }
            mask_menu_buttons(
                &mut self.menu_buttons_held[first],
                true,
                &mut pads.states()[first],
            );
        } else if first == 0 || second == 0 {
            // Reserve buttons against the old ownership before moving its
            // mask. A press can arrive between the last poll and this swap.
            mask_menu_buttons(&mut self.menu_buttons_held[0], true, &mut pads.states()[0]);
        }
        if !pads.move_or_swap(first, second) {
            return false;
        }
        self.gamepad_revision = self.gamepad_revision.wrapping_add(1);
        self.menu_buttons_held.swap(first, second);
        self.chords.hidden.swap(first, second);
        if replace {
            self.missing &= !(1 << second);
            self.reconnect_port = None;
            if self.missing == 0 {
                self.assign_unclaimed();
            }
        }
        true
    }

    fn pump_events(&mut self, menu: Option<ControllerMenu>, in_session: bool) -> Vec<MenuCommand> {
        if !in_session {
            self.end_controller_session();
        }
        let allow_primary = self.missing & 1 != 0
            && self.reconnect_port.is_none()
            && matches!(menu, Some(ControllerMenu::Game | ControllerMenu::Pause));
        if !allow_primary {
            for candidate in &mut self.unassigned {
                candidate.primary_armed = false;
            }
        }
        if menu != Some(ControllerMenu::Game) {
            self.chords.back = BackPress::default();
        }
        let mut commands = Vec::new();
        let mut menu_acted = false;
        let mut recovered_primary = false;
        for event in self.events.poll_iter() {
            // Reassignment can drain events outside the regular GUI poll.
            // Keep quit pending until the GUI can request a normal close.
            if matches!(event, Event::Quit { .. }) {
                self.quit_requested = true;
                continue;
            }
            if let Some(audio) = &mut self.audio {
                audio.event(&event);
            }
            follow_unknown(&self.sdl, &mut self.unknown, &event);
            controller_setup::follow(&mut self.setup, &event);
            if let Some(gamepads) = &mut self.gamepads {
                match event {
                    Event::GamepadAdded { which, .. }
                        if self.missing != 0 || !self.unassigned.is_empty() =>
                    {
                        if !self
                            .unassigned
                            .iter()
                            .any(|candidate| candidate.id == which)
                            && let Some(pad) = gamepads.open(which)
                        {
                            self.unassigned.push(UnassignedPad {
                                id: which,
                                confirm_held: pad.button(Button::South),
                                primary_armed: false,
                                pad,
                            });
                        }
                        continue;
                    }
                    Event::GamepadButtonDown {
                        which,
                        button: Button::Back,
                        ..
                    } if allow_primary
                        && !recovered_primary
                        && let Some(candidate) =
                            self.unassigned.iter_mut().find(|pad| pad.id == which) =>
                    {
                        candidate.primary_armed = true;
                    }
                    Event::GamepadButtonDown {
                        which,
                        button: Button::South,
                        ..
                    } if !menu_acted
                        && let Some(index) = self.unassigned.iter().position(|candidate| {
                            candidate.id == which && !candidate.confirm_held
                        }) =>
                    {
                        let port = match (self.reconnect_port, menu) {
                            (Some(port), Some(ControllerMenu::Pause)) => port,
                            (None, _) if allow_primary && self.unassigned[index].primary_armed => 0,
                            _ => continue,
                        };
                        let pad = self.unassigned.remove(index).pad;
                        if gamepads.attach(port, pad).is_ok() {
                            self.chords.hidden[port] = 0;
                            // Ignore commands queued before the new primary
                            // had a chance to see its assignment.
                            recovered_primary = port == 0;
                            if recovered_primary {
                                self.chords.back = BackPress::default();
                                for candidate in &mut self.unassigned {
                                    candidate.primary_armed = false;
                                }
                            }
                            menu_acted = true;
                            self.missing &= !(1 << port);
                            self.reconnect_port = None;
                            self.gamepad_revision = self.gamepad_revision.wrapping_add(1);
                            self.menu_buttons_held[port] = guest_button(Button::South).unwrap();
                        }
                    }
                    // During play Back pauses on release, unless a shortcut
                    // source pressed while it was held acted.
                    Event::GamepadButtonDown {
                        which,
                        button: Button::Back,
                        ..
                    } if !recovered_primary
                        && menu == Some(ControllerMenu::Game)
                        && gamepads.port_of(which) == Some(0) =>
                    {
                        self.chords.back = BackPress {
                            armed: true,
                            ..BackPress::default()
                        };
                    }
                    // A trigger counts as pressed when it crosses the Z
                    // threshold, so one already held when Back went down
                    // stays a game control.
                    Event::GamepadAxisMotion {
                        which,
                        axis: axis @ (Axis::TriggerLeft | Axis::TriggerRight),
                        value,
                        ..
                    } if let Some(port) = gamepads.port_of(which)
                        && port != 0 =>
                    {
                        // A trigger that moved here with its gamepad returns
                        // to the game once released.
                        if value <= TRIGGER_PRESSED {
                            let source = if axis == Axis::TriggerRight { 16 } else { 2 };
                            self.chords.hidden[port] &= !(1 << source);
                        }
                    }
                    Event::GamepadAxisMotion {
                        which,
                        axis: axis @ (Axis::TriggerLeft | Axis::TriggerRight),
                        value,
                        ..
                    } if gamepads.port_of(which) == Some(0) => {
                        let (held, source) = if axis == Axis::TriggerRight {
                            (&mut self.primary_triggers.right, 16)
                        } else {
                            (&mut self.primary_triggers.left, 2)
                        };
                        let pressed = value > TRIGGER_PRESSED;
                        let was = std::mem::replace(held, pressed);
                        if !pressed {
                            self.chords.release(source);
                        } else if !was
                            && self.chords.back.armed
                            && !recovered_primary
                            && let Some(command) = self.chords.press(source)
                        {
                            menu_acted = true;
                            commands.extend(command);
                        }
                    }
                    // A shortcut source pressed while Back is held acts, and
                    // it stays out of the game until released.
                    Event::GamepadButtonDown { which, button, .. }
                        if self.chords.back.armed
                            && !recovered_primary
                            && gamepads.port_of(which) == Some(0)
                            && let Some(source) = button_source(button)
                            && (self.chords.sources.contains(&source)
                                || (self.chords.voice && matches!(source, 5 | 7))) =>
                    {
                        menu_acted = true;
                        commands.extend(self.chords.press(source).flatten());
                    }
                    Event::GamepadButtonUp {
                        which,
                        button: Button::Back,
                        ..
                    } if self.chords.back.armed && gamepads.port_of(which) == Some(0) => {
                        let back = std::mem::take(&mut self.chords.back);
                        if !back.used && !recovered_primary {
                            menu_acted = true;
                            commands.push(MenuCommand::TogglePause);
                        }
                    }
                    // Any player's gamepad can leave a launch failure.
                    Event::GamepadButtonDown {
                        which,
                        button: Button::South,
                        ..
                    } if menu == Some(ControllerMenu::Home)
                        && gamepads.port_of(which).is_some() =>
                    {
                        menu_acted = true;
                        commands.push(MenuCommand::Activate);
                    }
                    Event::GamepadButtonDown { which, button, .. }
                        if !recovered_primary && gamepads.port_of(which) == Some(0) =>
                    {
                        if let Some(menu) = menu {
                            let command = menu_command(menu, button);
                            if command != MenuCommand::None {
                                menu_acted = true;
                                commands.push(command);
                                self.menu_repeat = MenuRepeat::start(menu, button, Instant::now());
                            }
                        }
                    }
                    Event::GamepadButtonUp { which, button, .. } => {
                        if let Some(port) = gamepads.port_of(which)
                            && let Some(bit) = guest_button(button)
                        {
                            self.menu_buttons_held[port] &= !bit;
                        }
                        if let Some(port) = gamepads.port_of(which)
                            && let Some(source) = button_source(button)
                        {
                            if port == 0 {
                                self.chords.release(source);
                            } else {
                                self.chords.hidden[port] &= !(1 << source);
                            }
                        }
                        if let Some(candidate) = self
                            .unassigned
                            .iter_mut()
                            .find(|candidate| candidate.id == which)
                        {
                            match button {
                                Button::South => candidate.confirm_held = false,
                                Button::Back => candidate.primary_armed = false,
                                _ => {}
                            }
                        }
                    }
                    Event::GamepadRemapped { which, .. } if gamepads.port_of(which).is_some() => {
                        // A different physical axis can now drive the same SDL control.
                        self.calibration.remove(which);
                        self.gamepad_revision = self.gamepad_revision.wrapping_add(1);
                    }
                    Event::GamepadRemoved { which, .. } => {
                        self.calibration.remove(which);
                        self.unassigned.retain(|candidate| candidate.id != which);
                        if let Some(port) = gamepads.port_of(which) {
                            if in_session {
                                self.missing |= 1 << port;
                            }
                            self.menu_buttons_held[port] = 0;
                            self.chords.hidden[port] = 0;
                            if port == 0 {
                                commands.clear();
                                self.chords.back = BackPress::default();
                                self.primary_triggers = PrimaryTriggers::default();
                            }
                        }
                    }
                    _ => {}
                }
                if gamepads.event(&event) {
                    self.gamepad_revision = self.gamepad_revision.wrapping_add(1);
                }
            }
        }
        if let Some(setup) = &mut self.setup {
            setup.settle();
        }
        if self.missing == 0 && !self.unassigned.is_empty() {
            self.assign_unclaimed();
        }
        if self.update_pad_order(in_session) {
            // Don't carry a direction or a press across a change of owner.
            // Any gamepad can still dismiss a launch failure.
            self.menu_repeat = None;
            if menu != Some(ControllerMenu::Home) {
                commands.clear();
            }
        }
        // The queue is drained, so the live state matches the last event.
        // This also follows a pad that was attached or swapped.
        let pads = self.gamepads.as_ref();
        let held = |port, source| {
            pads.and_then(|pads| pads.pad(port))
                .is_some_and(|pad| source_held(pad, source))
        };
        self.primary_triggers = PrimaryTriggers {
            right: held(0, 16),
            left: held(0, 2),
        };
        for (port, hidden) in self.chords.hidden.iter_mut().enumerate() {
            for source in 0..u32::BITS as u8 {
                if *hidden & (1 << source) != 0 && !held(port, source) {
                    *hidden &= !(1 << source);
                }
            }
        }
        if let Some(repeat) = &mut self.menu_repeat {
            let held = menu == Some(repeat.menu)
                && pads
                    .and_then(|pads| pads.pad(0))
                    .is_some_and(|pad| pad.button(repeat.button));
            if held {
                commands.extend(repeat.poll(Instant::now()));
            } else {
                self.menu_repeat = None;
            }
        }
        if let Some(audio) = &mut self.audio {
            audio.poll(&self.sdl, Instant::now());
        }
        commands
    }

    fn update_rumble(&mut self, sample: Option<(u64, [bool; gamepad::PORTS])>) {
        // Completed steps can advance without scanout. Use their guest time
        // so rumble continues with a blank VI but expires on a stalled worker.
        let Some(pads) = &mut self.gamepads else {
            return;
        };
        let Some((tick, motors)) = sample else {
            pads.stop_rumble();
            return;
        };
        if self.rumble_tick.replace(tick) != Some(tick) {
            for (port, on) in motors.into_iter().enumerate() {
                pads.rumble(port, on);
            }
        }
    }

    // Remap only after masking physical menu buttons. Keyboard gameplay,
    // navigation and reconnect identification keep their original meanings.
    fn map_gamepad(&self, ports: &mut Ports, bindings: &PadBindings) {
        let Some(pads) = &self.gamepads else { return };
        use pinch64_sdl::pad_bindings::ACTION_BUTTONS as BITS;
        for (port, state) in ports.iter_mut().enumerate() {
            let (Some(pad), Some(state)) = (pads.pad(port), state) else {
                continue;
            };
            if self.missing & (1 << port) != 0 {
                continue;
            }
            self.calibration.correct(pad, state);
            // Sources that completed a shortcut stay out of the game until
            // released.
            let hidden = self.chords.hidden[port];
            let pressed = |source: u8| match source {
                _ if hidden & (1 << source) != 0 => false,
                14 => pad.button(Button::East),
                15 => pad.button(Button::North),
                16 => pad.axis(Axis::TriggerRight) > TRIGGER_PRESSED,
                _ => state.buttons & BITS[usize::from(source)] != 0,
            };
            state.buttons = bindings.0[port]
                .into_iter()
                .zip(BITS)
                .filter(|(source, _)| pressed(*source))
                .fold(0, |held, (_, bit)| held | bit);
        }
    }

    /// Follow the profile's shortcuts. A change ends any shortcut in use.
    fn set_shortcuts(&mut self, shortcuts: [u8; SHORTCUTS]) {
        if self.chords.sources != shortcuts {
            self.chords.sources = shortcuts;
            self.chords.back.holds = PadHolds::default();
        }
    }

    /// The held shortcuts pressed on the primary gamepad while Back is held.
    fn pad_holds(&self) -> PadHolds {
        let present = self.missing & 1 == 0
            && self
                .gamepads
                .as_ref()
                .is_some_and(|pads| pads.pad(0).is_some());
        if present {
            self.chords.back.holds
        } else {
            PadHolds::default()
        }
    }

    fn pump(
        &mut self,
        menu: Option<ControllerMenu>,
        reserve_buttons: bool,
        rumble_tick: Option<(u64, [bool; gamepad::PORTS])>,
        in_session: bool,
    ) -> (Ports, Vec<MenuCommand>, bool) {
        let mut commands = self.pump_events(menu, in_session);
        if self.sets_up_a_port() {
            // Its buttons answer the setup.
            commands.clear();
        }
        self.update_rumble(rumble_tick);
        let Some(gamepads) = &self.gamepads else {
            return Default::default();
        };
        let mut ports = gamepads.states();
        for (port, state) in ports.iter_mut().enumerate() {
            mask_menu_buttons(
                &mut self.menu_buttons_held[port],
                reserve_buttons && port == 0,
                state,
            );
            if self.missing & (1 << port) != 0 {
                *state = Some(ControllerState::default());
            }
        }
        let can_pause = gamepads
            .pad(0)
            .is_some_and(|pad| pad.has_button(Button::Back));
        (ports, commands, can_pause)
    }
}

// Keep the primary pad's held menu buttons neutral until physically released.
// Other pad controls and keyboard input still use the ordinary shared mapper.
fn mask_menu_buttons(held: &mut u16, reserve_buttons: bool, pad: &mut Option<ControllerState>) {
    let Some(pad) = pad else {
        *held = 0;
        return;
    };
    *held &= pad.buttons;
    if reserve_buttons {
        for (button, bit, _) in gamepad::BUTTONS {
            if menu_command(ControllerMenu::Pause, button) != MenuCommand::None {
                *held |= pad.buttons & bit;
            }
        }
    }
    pad.buttons &= !*held;
}

/// A game ready to play, with what its open publishes.
struct Opened {
    active: Active,
    game_ports: Option<GamePorts>,
    game_ports_problem: Option<Unusable>,
    game_display: GameDisplay,
    game_start: Option<GameStart>,
    game_start_problem: Option<Unusable>,
    wider_view: GameView,
    engine: EngineChoice,
    double_refused: bool,
    game_buttons: GameButtons,
    cheats: Option<Arc<GameCheats>>,
}

/// How long a game has to go on for, in its own time, before going on from
/// where it ended counts as done.
const SETTLED_TICKS: u64 = 10 * pinch64_host::GUEST_TICKS_PER_SECOND;

/// What came of [`Start::LeftOff`] or [`Start::Resume`].
struct WentOn {
    result: StateResult,
    halted: bool,
    undo_load: UndoLoad,
    /// Of the cards in the game before it went on. They are checked when a
    /// game opens, and the game is past that now.
    card_risk: CardRisk,
}

impl WentOn {
    fn publish(self, output: &mut Output) {
        output.finish_state_action(self.result, self.halted);
        output.undo_load = self.undo_load;
        // Each look at the cards from here keeps it for as long as it stands.
        output.card_risk = self.card_risk;
    }
}

impl Opened {
    /// Go on from where the game ended last, if it starts there.
    fn go_on(&mut self, start: &Start) -> Option<WentOn> {
        let active = &mut self.active;
        let played = match start {
            Start::LeftOff(played) => Some(*played),
            Start::Resume(_) if active.state_files.ended() => None,
            _ => return None,
        };
        let new = Output {
            save_digest: active.session.cartridge_sha256(),
            cards: active.progress.cards(),
            ..Output::default()
        };
        let card_risk = new.card_at_risk(&active.session, None);
        Some(WentOn {
            result: match played {
                Some(played) => active.go_on(played),
                None => active.resume(),
            },
            halted: active.session.halted().is_some(),
            undo_load: active.undo_load,
            card_risk,
        })
    }

    /// The player gave up on this game before it ran. A point that it went on
    /// from by itself was not tried then.
    fn cancel(&mut self, start: &Start) {
        if matches!(start, Start::Resume(_)) {
            self.active.settled();
        }
    }

    fn publish(self, output: &mut Output) -> Active {
        output.game_ports = self.game_ports;
        output.game_ports_problem = self.game_ports_problem;
        output.game_ports_uncertain = false;
        output.game_display = self.game_display;
        output.game_start = self.game_start;
        output.game_start_problem = self.game_start_problem;
        output.wider_view = self.wider_view;
        output.engine = Some(EngineUse {
            chosen: self.engine,
            running: self.active.session.engine(),
            last_restore: None,
        });
        output.double_refused = self.double_refused;
        output.changed_boot_code = self.active.session.has_changed_boot_code();
        output.may_be_cut_off = self.active.session.may_be_cut_off();
        output.game_buttons = self.game_buttons;
        output.cheats = self.cheats;
        output.states = self.active.state_files.found.clone();
        output.state_slot = self.active.state_files.newest;
        output.state_unkept = self.active.state_files.failed();
        output.state_pictures = self.active.state_files.pictures();
        output.states_kept = self.active.state_files.kept();
        output.left_off = self.active.continues_from();
        self.active
    }
}

/// How the open game overrides the shared display settings.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct GameDisplay {
    /// False without a game, or if its file can't be used.
    pub(crate) readable: bool,
    /// Why its file can't be used.
    pub(crate) problem: Option<Unusable>,
    pub(crate) saved: Option<GameDisplaySettings>,
}

impl GameDisplay {
    fn load(profile: &Path, digest: [u8; 32]) -> Self {
        match DisplaySettings::load_game(profile, digest) {
            Ok(saved) => Self {
                readable: true,
                problem: None,
                saved,
            },
            Err(error) => {
                report_error!("read the game's display settings: {error}");
                Self {
                    problem: Some(DisplaySettings::unusable_game(profile, digest)),
                    ..Self::default()
                }
            }
        }
    }

    pub(crate) fn uses_own(self) -> bool {
        self.saved.is_some_and(|game| game.in_use)
    }

    /// The game's own settings if it uses them, or else the shared ones.
    pub(crate) fn in_use(self, shared: DisplaySettings) -> DisplaySettings {
        self.saved
            .filter(|game| game.in_use)
            .map_or(shared, |game| game.settings)
    }
}

/// The connections and Paks saved for a game, or why they can't be used.
fn load_game_ports(profile: &Path, digest: [u8; 32]) -> (Option<GamePorts>, Option<Unusable>) {
    match GamePorts::load(profile, digest) {
        Ok(ports) => (Some(ports), None),
        Err(error) => {
            report_error!("read the game's connections and Paks: {error}");
            (None, Some(GamePorts::unusable(profile, digest)))
        }
    }
}

/// Where the player chose for a game to start, or why that can't be used.
fn load_game_start(profile: &Path, digest: [u8; 32]) -> (Option<GameStart>, Option<Unusable>) {
    match GameStart::load(profile, digest) {
        Ok(start) => (Some(start), None),
        Err(error) => {
            report_error!("read where the game starts: {error}");
            (None, Some(GameStart::unusable(profile, digest)))
        }
    }
}

/// Whether the open game has a wider view.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct GameView {
    /// None without a game, or if its file can't be used.
    pub(crate) saved: Option<WiderView>,
    /// Why its file can't be used.
    pub(crate) problem: Option<Unusable>,
}

impl GameView {
    fn load(profile: &Path, digest: [u8; 32]) -> Self {
        match WiderView::load(profile, digest) {
            Ok(view) => Self {
                saved: Some(view),
                problem: None,
            },
            Err(error) => {
                report_error!("read whether the game has a wider view: {error}");
                Self {
                    saved: None,
                    problem: Some(WiderView::unusable(profile, digest)),
                }
            }
        }
    }

    fn wider(self) -> bool {
        self.saved.is_some_and(|view| view.enabled)
    }
}

/// The gamepad buttons the open game has for itself.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct GameButtons {
    /// False without a game, or if its file can't be used.
    pub(crate) readable: bool,
    /// Why its file can't be used.
    pub(crate) problem: Option<Unusable>,
    pub(crate) saved: Option<GameBindings>,
}

impl GameButtons {
    fn load(profile: &Path, digest: [u8; 32]) -> Self {
        match GameBindings::load(profile, digest) {
            Ok(saved) => Self {
                readable: true,
                problem: None,
                saved,
            },
            Err(error) => {
                report_error!("read the game's gamepad buttons: {error}");
                Self {
                    problem: Some(GameBindings::unusable(profile, digest)),
                    ..Self::default()
                }
            }
        }
    }
}

/// A point that a load or its undo left, and its picture.
type Left = (State, Option<Arc<StatePicture>>);

struct Active {
    movies: PathBuf,
    movie: Option<movie::Recording>,
    presence: [Presence; gamepad::PORTS],
    session: CartridgeSession,
    #[cfg(test)]
    refuse_capture: Option<Arc<AtomicBool>>,
    progress: Progress,
    /// Each slot's state of this session, or its kept one once it was read.
    states: [Option<Arc<State>>; STATE_SLOTS],
    /// Where the game was before the last load, or before its undo.
    undo: Option<Left>,
    undo_load: UndoLoad,
    /// Which version saved the state that the game went on from last.
    went_on_from: SnapshotBuild,
    /// The picture of the game at this time. After a load the window has
    /// none until the game runs.
    seen: Option<(u64, Arc<StatePicture>)>,
    /// Where this game ended last, and when, until it goes on from there.
    left_off: Option<LeftOff>,
    /// The game's time by which going on from where it ended has worked.
    settles_at: Option<u64>,
    rewind: rewind::Rewind,
    state_files: StateFiles,
    pacer: Pacer,
    fast: Option<FastRun>,
    slow: bool,
    /// The deadline from the latest timed step is a slow-motion or limited
    /// fast-forward one, so its wait stays out of paced health.
    unpaced_deadline: bool,
    /// The latest 1x step finished late without a rebase, so this step's
    /// PCM arrives ahead of playback.
    repaying: bool,
    awake: awake::Awake,
    /// Where each held repeat button is in its press.
    repeats: Repeats,
    save_blocked: bool,
    conflicts: u32,
    writes: WriteStatus,
    mixer: Mixer,
}

/// What a step does with its guest audio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StepAudio {
    Mute,
    Play,
    /// Fast-forward sound, kept out of audio health, which describes 1x play.
    PlayOutsideHealth,
}

impl StepAudio {
    /// `sound` is the profile's fast-forward sound setting. Slow motion
    /// and other unpaced steps stay muted.
    fn new(halted: bool, paced: bool, fast: bool, sound: bool) -> Self {
        match (halted, paced, fast && sound) {
            (true, ..) => Self::Mute,
            (false, true, _) => Self::Play,
            (false, false, true) => Self::PlayOutsideHealth,
            (false, false, false) => Self::Mute,
        }
    }
}

/// Host side of a fast-forward run. Guest work is never changed by it.
struct FastRun {
    window_start: Instant,
    window_ticks: u64,
    /// When the next picture is due, on a schedule of one per period.
    next_picture: Option<Instant>,
    /// Host time the latest step took.
    step: Duration,
}

impl FastRun {
    /// Host interval between published pictures, about one 60 Hz refresh.
    const PICTURE_PERIOD: Duration = Duration::from_nanos(16_666_667);
    /// Host time over which speed is measured.
    const WINDOW: Duration = Duration::from_millis(250);

    fn new(now: Instant, ticks: u64) -> Self {
        Self {
            window_start: now,
            window_ticks: ticks,
            next_picture: None,
            step: Duration::ZERO,
        }
    }

    /// Whether a step starting at `now` should produce a picture: the one
    /// whose start is nearest the due time, given the latest step's length.
    fn picture_due(&self, now: Instant) -> bool {
        self.next_picture
            .is_none_or(|due| now + self.step / 2 >= due)
    }

    /// Record a step from `start` to `end`. A pictured step moves the
    /// schedule one period on, restarting it from this step when behind.
    fn finish_step(&mut self, start: Instant, end: Instant, pictured: bool) {
        self.step = end.saturating_duration_since(start);
        if pictured {
            let due = match self.next_picture {
                Some(due) if start.saturating_duration_since(due) <= Self::PICTURE_PERIOD => due,
                _ => start,
            };
            self.next_picture = Some(due + Self::PICTURE_PERIOD);
        }
    }

    /// Guest time over host time once a window completes. Leaving
    /// fast-forward, which a pause, halt or frame advance does, ends the
    /// run, so guest time only grows here.
    fn observe(&mut self, now: Instant, ticks: u64) -> Option<f32> {
        let host = now.saturating_duration_since(self.window_start);
        if host < Self::WINDOW {
            return None;
        }
        let guest = ticks.saturating_sub(self.window_ticks) as f64
            / pinch64_host::GUEST_TICKS_PER_SECOND as f64;
        self.window_start = now;
        self.window_ticks = ticks;
        Some((guest / host.as_secs_f64()) as f32)
    }
}

impl Active {
    fn open(
        image: CartridgeImage,
        request: &OpenGame,
        plan: LaunchPlan,
        renderer_refusal: &mut Option<CapabilityFailure>,
    ) -> Result<Opened, Problem> {
        let hardware = plan.hardware;
        // An explicit per-game request must not silently fall back to Timed.
        if hardware.eeprom_mode != request.eeprom_mode {
            return Err(Problem::BufferedEepromUnavailable);
        }
        let (game_ports, game_ports_problem) = load_game_ports(&request.profile, image.sha256());
        let game_display = GameDisplay::load(&request.profile, image.sha256());
        let game_buttons = GameButtons::load(&request.profile, image.sha256());
        let (game_start, game_start_problem) = load_game_start(&request.profile, image.sha256());
        let wider_view = GameView::load(&request.profile, image.sha256());
        let ports = LaunchPorts::resolve(
            request.presence,
            request.session_ports,
            request.requested_paks,
            request.session_paks,
            game_ports,
            PakChoice::recommendations((&image).into(), request.reserved_pads),
        );
        if ports.disabled_transfer(request.requested_paks) {
            return Err(Problem::TransferPortEmpty);
        }
        // A damaged title file can hide a binding to a different card.
        // Never expose the profile card to guest writes by fallback alone.
        if ports.unreadable_binding(game_ports, request.session_paks) {
            return Err(Problem::UnreadableCardBinding);
        }
        if let Start::Switch(checked) = &request.start
            && let Some(expected) = checked.left_off
        {
            let cheats = request.add_on.as_ref().and_then(AddOn::cheats).is_some();
            if !Mounted::for_recent(
                ports.paks,
                ports.assigned,
                request.game_boys.each_ref().map(Option::is_some),
                &request.remembered,
            )
            .is_some_and(|mut mounted| {
                mounted.1 = ports.auto_device;
                crate::states::launch_left_off(
                    &request.profile,
                    &expected,
                    cheats,
                    hardware,
                    mounted,
                )
            }) {
                return Err(Problem::SwitchChanged);
            }
        }
        let LaunchPorts {
            auto_device,
            presence,
            paks,
            assigned,
        } = ports;
        let (mut session, mut progress, cheats) =
            Self::boot(image, request, hardware, paks, assigned)?;
        progress.auto_device = auto_device;
        let engine = EngineChoice::at_launch();
        session.set_engine(engine.engine());
        let double = game_display.in_use(request.display).double_resolution;
        let expansion_pak = session.hardware().expansion_pak;
        let renderer = start_renderer(double, |scale| {
            Renderer::scaled(RdpDevice::Own, expansion_pak, scale)
        });
        let failure = if hardware.expansion_pak && !plan.expansion_use.required() {
            Problem::OptionalExpansionRenderer
        } else {
            Problem::Renderer
        };
        let renderer = renderer.map_err(|error| {
            report_error!("start renderer: {error}");
            // Loader and device discovery precede RDRAM setup. A smaller
            // guest memory setting cannot make Vulkan available.
            match error {
                RdpError::LoaderUnavailable | RdpError::NoDevice => Problem::NoGraphicsDriver,
                RdpError::Capability(reason) => {
                    *renderer_refusal = Some(reason);
                    Problem::Renderer
                }
                _ => failure,
            }
        })?;
        session.set_pending_pictures(true);
        session.prepare_pipelines();
        if !session.attach_renderer(renderer) {
            return Err(failure);
        }
        let double_refused = double && session.render_scale() != Some(RenderScale::Double);
        let state_files = StateFiles::new(&progress, &session);
        let left_off = state_files
            .left_off(&session, Mounted::new(&session, &progress))
            .ok();
        Ok(Opened {
            active: Self {
                movies: request.profile.join("movies"),
                movie: None,
                presence,
                session,
                #[cfg(test)]
                refuse_capture: None,
                progress,
                states: Default::default(),
                undo: None,
                undo_load: UndoLoad::Nothing,
                went_on_from: SnapshotBuild::This,
                seen: None,
                left_off,
                settles_at: None,
                rewind: Default::default(),
                state_files,
                pacer: Pacer::new(60.0),
                fast: None,
                slow: false,
                unpaced_deadline: false,
                repaying: false,
                awake: awake::Awake::new(),
                repeats: Default::default(),
                save_blocked: false,
                conflicts: 0,
                writes: WriteStatus::default(),
                mixer: Mixer::default(),
            },
            game_ports,
            game_ports_problem,
            game_display,
            game_start,
            game_start_problem,
            wider_view,
            engine,
            double_refused,
            game_buttons,
            cheats,
        })
    }

    /// The game with its progress and cheats, ready for a renderer.
    fn boot(
        image: CartridgeImage,
        request: &OpenGame,
        hardware: LaunchHardware,
        paks: [PakChoice; gamepad::PORTS],
        assigned: [Option<usize>; gamepad::PORTS],
    ) -> Result<(CartridgeSession, Progress, Option<Arc<GameCheats>>), Problem> {
        let cheats = match &request.add_on {
            Some(AddOn::Cheats { file, on, .. }) => {
                Some(read_cheats(file, on.as_deref(), &image, hardware)?)
            }
            _ => None,
        };
        if let Start::Switch(checked) = &request.start
            && let SwitchIdentity::Image {
                cheats: expected, ..
            } = checked.identity
            && cheats.as_ref().map(|(_, codes)| codes.sha256()) != expected
        {
            return Err(Problem::SwitchChanged);
        }
        let folder = cheats::folder(&request.profile, image.sha256());
        let home = if cheats.is_some() {
            SaveHome::with_cheats(&folder, &request.profile)
        } else {
            SaveHome::from(&request.profile)
        };
        let (mut session, progress) = Progress::boot(
            image,
            &request.game,
            home,
            hardware,
            paks,
            assigned,
            request.card_serial,
            crate::progress::GameBoyInputs {
                paths: &request.game_boys,
                remembered: Some(&request.remembered),
            },
        )
        .map_err(|problem| match problem {
            // The remedies for these work on the ordinary files, which an
            // ordinary start and the copies have found sound.
            Problem::ReadSave
            | Problem::SaveSize
            | Problem::UnmatchedSave
            | Problem::MissingSaveWithHistory
            | Problem::ReadControllerPak
            | Problem::MissingCardWithHistory
            | Problem::GameCardUnavailable
                if cheats.is_some() =>
            {
                Problem::CheatSaves
            }
            other => other,
        })?;
        let cheats = cheats.map(|(cheats, codes)| {
            session.set_cheats(Some(codes));
            Arc::new(cheats)
        });
        Ok((session, progress, cheats))
    }

    /// Enter or leave fast-forward before a step. Leaving re-anchors the
    /// 1x schedule at the current host time so no catch-up burst follows,
    /// and paced health restarts with an empty audio queue.
    fn set_fast(&mut self, fast: bool, exchange: &Exchange, now: Instant, ticks: u64) {
        if fast == self.fast.is_some() {
            return;
        }
        self.mixer.clear(&exchange.audio);
        let mut output = exchange.output.lock().unwrap();
        output.reset_worker_run();
        if fast {
            self.fast = Some(FastRun::new(now, ticks));
            // A fast-forward limit paces from here.
            self.pacer = Pacer::new(60.0);
            self.repaying = false;
            output.fast_forward = Some(FastForward::default());
        } else {
            self.end_fast(&mut output);
        }
    }

    /// Enter or leave slow motion before a step. Either way the schedule
    /// restarts from now, audio restarts from an empty queue and paced
    /// health restarts.
    fn set_slow(&mut self, slow: bool, exchange: &Exchange) {
        if slow == self.slow {
            return;
        }
        self.mixer.clear(&exchange.audio);
        let mut output = exchange.output.lock().unwrap();
        output.reset_worker_run();
        if slow {
            self.slow = true;
            self.pacer = Pacer::new(60.0);
            self.repaying = false;
            output.slow_motion = true;
        } else {
            self.end_slow(&mut output);
        }
    }

    fn end_slow(&mut self, output: &mut Output) {
        self.slow = false;
        self.pacer = Pacer::new(60.0);
        self.repaying = false;
        output.slow_motion = false;
    }

    fn end_fast(&mut self, output: &mut Output) {
        self.fast = None;
        self.pacer = Pacer::new(60.0);
        self.repaying = false;
        output.fast_forward = None;
    }

    fn restart(&mut self, exchange: &Exchange) {
        *exchange.mouse.lock().unwrap() = Default::default();
        // Restart is a fresh launch. Recording already captured the live ports.
        let restore_auto = self.progress.auto_device.filter(|(p, _)| {
            self.movie.is_none() && PakChoice::installed(&self.session)[*p] == PakChoice::NoPak
        });
        if self.movie.is_none()
            && self.progress.auto_device == Some((0, PakChoice::Transfer))
            && transfer_pak(&self.session, 0) == Some(None)
        {
            self.session.reset_with_accessory(None);
        } else {
            self.session.reset();
            match restore_auto {
                Some((port, PakChoice::Voice)) => {
                    self.session.attach_voice_unit(port);
                }
                Some((port, PakChoice::Mouse)) => {
                    self.session.attach_mouse(port);
                }
                _ => {}
            }
        }
        self.settled();
        self.progress.restarted();
        self.rewind.clear();
        (self.undo, self.undo_load) = (None, UndoLoad::Nothing);
        self.went_on_from = SnapshotBuild::This;
        self.seen = None;
        self.mixer.clear(&exchange.audio);
    }

    /// Finish the last states before Home says whether they were kept.
    fn end(active: Option<Self>) -> Arc<Unkept> {
        active.map_or_else(Arc::default, |mut active| {
            active.state_files.finish();
            active.state_files.failed()
        })
    }

    /// This point of the session, unless it can't be saved here.
    fn point(&mut self) -> Option<State> {
        #[cfg(test)]
        if self
            .refuse_capture
            .as_ref()
            .is_some_and(|refuse| refuse.load(Ordering::Relaxed))
        {
            return None;
        }
        Some(State {
            snapshot: self.session.snapshot()?,
            mounted: Mounted::new(&self.session, &self.progress),
            cheats: self.session.cheats().cloned(),
            earlier: false,
            build: SnapshotBuild::This,
        })
    }

    /// Keep what the window shows now. Without it, what is known stays.
    fn see(&mut self, shown: Option<Arc<StatePicture>>) {
        let now = self.session.machine().observe_cpu().time.ticks();
        if let Some(picture) = shown {
            self.seen = Some((now, picture));
        }
    }

    fn picture_now(&self) -> Option<Arc<StatePicture>> {
        let now = self.session.machine().observe_cpu().time.ticks();
        let (time, picture) = self.seen.as_ref()?;
        (*time == now).then(|| picture.clone())
    }

    fn capture_state(&mut self, slot: usize) -> StateResult {
        if self.state_files.protects(slot) {
            if self.states[slot].is_none() {
                self.state_files.show(slot);
            }
            return StateResult::SlotProtected;
        }
        let Some(state) = self.point() else {
            return StateResult::CaptureUnavailable;
        };
        let state = Arc::new(state);
        self.state_files
            .write(slot, state.clone(), self.picture_now());
        self.states[slot] = Some(state);
        StateResult::Captured
    }

    fn load_state(&mut self, slot: usize) -> StateResult {
        if self.session.renderer_recovery_pending() {
            return match self.session.recover_renderer() {
                Ok(true) => StateResult::Recovered,
                Ok(false) => StateResult::LoadFailed,
                Err(error) => {
                    report_error!("recover current renderer: {error}");
                    StateResult::RecoverRenderer
                }
            };
        }
        if self.save_blocked {
            return StateResult::SavePending;
        }
        let now = Mounted::new(&self.session, &self.progress);
        let state = match &self.states[slot] {
            Some(state) => state.clone(),
            None => match self.state_files.read(slot, &self.session, now) {
                Ok(state) => self.states[slot].insert(Arc::new(state)).clone(),
                Err(refused) => return refused,
            },
        };
        let picture = self.state_files.pictures().get(slot);
        match self.enter(&state, picture) {
            Ok(before) => {
                self.keep_undo(before, UndoLoad::Undo);
                state.loaded()
            }
            Err(refused) => refused,
        }
    }

    /// Go back to before the last load. The point left here takes its place,
    /// so doing it again returns.
    fn undo_load(&mut self) -> StateResult {
        if self.save_blocked {
            return StateResult::SavePending;
        }
        let Some((state, picture)) = self.undo.take() else {
            return StateResult::LoadFailed;
        };
        match (self.enter(&state, picture.clone()), self.undo_load) {
            (Ok(before), UndoLoad::Redo) => {
                self.keep_undo(before, UndoLoad::Undo);
                state.loaded()
            }
            (Ok(before), _) => {
                self.keep_undo(before, UndoLoad::Redo);
                StateResult::Undone
            }
            (Err(refused), _) => {
                self.undo = Some((state, picture));
                refused
            }
        }
    }

    /// Protect the state that the slot shows, or stop that. If another window
    /// changed the slot, it shows that one's state now, which is the second
    /// result, but not while this window has its own in memory. That can be
    /// the only copy.
    fn protect_state(&mut self, slot: usize, on: bool) -> (StateResult, bool) {
        let result = self.state_files.protect(slot, on);
        self.or_show(slot, result)
    }

    /// Name the state that the slot shows, with the same results.
    fn rename_state(&mut self, slot: usize, name: &str) -> (StateResult, bool) {
        let result = self.state_files.rename(slot, name);
        self.or_show(slot, result)
    }

    fn or_show(&self, slot: usize, result: StateResult) -> (StateResult, bool) {
        match result {
            StateResult::SlotChanged if self.states[slot].is_some() => {
                (StateResult::SlotTaken, false)
            }
            StateResult::SlotChanged => {
                self.state_files.show(slot);
                (StateResult::SlotChanged, true)
            }
            result => (result, false),
        }
    }

    /// Put back the state that this slot's newest one replaced, or take that
    /// back. The game stays where it is.
    fn undo_save(&mut self, slot: usize) -> StateResult {
        let result = self.state_files.undo_save(slot);
        if result.slot_moved() {
            // Load what the file has now.
            self.states[slot] = None;
        }
        result
    }

    /// When the game ended last, if it can go on from there now or once
    /// controller 1's Pak is out. Auto may have put one in since.
    fn continues_from(&self) -> Option<Arc<str>> {
        let (at, state, _) = self.left_off.as_ref()?;
        let offered = matches!(self.refusal(state), None | Some(StateResult::TakePakOut));
        (!self.save_blocked && offered).then(|| at.clone())
    }

    /// Go on from where this game ended last, if it is the one that the
    /// player chose, or say why not.
    fn go_on(&mut self, played: [u8; 32]) -> StateResult {
        if self.session.cartridge_sha256() != played {
            return StateResult::OtherGame;
        }
        if let Err(refused) = self.find_left_off() {
            return refused;
        }
        self.continue_game()
    }

    /// Where this game ended last, or why the game can't go on from there.
    fn find_left_off(&mut self) -> Result<(), StateResult> {
        if self.left_off.is_none() {
            let now = Mounted::new(&self.session, &self.progress);
            self.left_off = Some(self.state_files.left_off(&self.session, now)?);
        }
        let left_off = self.left_off.as_ref();
        left_off
            .and_then(|(_, state, _)| self.refusal(state))
            .map_or(Ok(()), Err)
    }

    /// Go on from where this game ended last without being asked, unless that
    /// went wrong the last time.
    fn resume(&mut self) -> StateResult {
        // A point that can't be used now was not tried.
        let tried = self
            .find_left_off()
            .and_then(|()| self.state_files.try_end());
        if let Err(refused) = tried {
            return refused;
        }
        let result = self.continue_game();
        // Losing the graphics card could happen each time too.
        if !result.moved() && result != StateResult::RecoverRenderer {
            self.state_files.end_works();
        }
        result
    }

    /// See whether going on from where the game ended last has worked.
    fn settle(&mut self, ticks: u64) {
        if self.settles_at.is_some_and(|at| ticks >= at) {
            self.settled();
        }
    }

    /// Going on from where the game ended last didn't bring it down, if it
    /// did that. A game that stopped may do so because of the point.
    fn settled(&mut self) {
        if self.session.halted().is_none() && self.settles_at.take().is_some() {
            self.state_files.end_works();
        }
    }

    fn continue_game(&mut self) -> StateResult {
        if self.save_blocked {
            return StateResult::SavePending;
        }
        let Some((at, state, picture)) = self.left_off.take() else {
            return StateResult::LoadFailed;
        };
        match self.enter(&state, picture.clone()) {
            Ok(before) => {
                self.keep_undo(before, UndoLoad::Undo);
                let now = self.session.machine().observe_cpu().time.ticks();
                self.settles_at = Some(now + SETTLED_TICKS);
                state.loaded()
            }
            Err(refused) => {
                self.left_off = Some((at, state, picture));
                refused
            }
        }
    }

    /// Keep where the game ends, once its progress is written. False if
    /// capture or writing failed, which can work later.
    fn keep_left_off(&mut self) -> bool {
        let time = self.session.machine().observe_cpu().time;
        let kept = time.ticks() < KEEPS_END_TICKS || self.keep_end();
        if kept {
            // The player could end it, so it didn't go wrong.
            self.settled();
        }
        kept
    }

    /// A halted game or unfinished save leaves the earlier point. Otherwise
    /// an unavailable capture or failed write must be reported to the caller.
    fn keep_end(&mut self) -> bool {
        if self.session.halted().is_some() || self.session.machine().cartridge_save_busy() {
            return true;
        }
        if let Some(state) = self.point() {
            return self.state_files.keep_left_off(&state, self.picture_now());
        }
        false
    }

    fn keep_undo(&mut self, before: Option<Left>, next: UndoLoad) {
        self.undo_load = before.as_ref().map_or(UndoLoad::Nothing, |_| next);
        self.undo = before;
    }

    /// Why the game can't go on from a state now, if so.
    fn refusal(&self, state: &State) -> Option<StateResult> {
        let State {
            snapshot, mounted, ..
        } = state;
        // A cartridge clock's control and block 1 are progress. Its time
        // goes back with a state of this session, and the file keeps that
        // time when the session ends; libretro's save protection refuses any
        // difference. After an earlier session's state the clock goes on.
        let steady = |clock: Option<pinch64_core::CartridgeClock>| {
            clock.map(|clock| (clock.control, clock.block1))
        };
        if !snapshot.matches_save(&self.session)
            || steady(snapshot.cartridge_clock()) != steady(self.session.cartridge_clock())
        {
            return Some(StateResult::ProtectProgress);
        }
        if let Err(refused) = mounted.fits(Mounted::new(&self.session, &self.progress)) {
            return Some(refused);
        }
        // A Game Boy cartridge's RAM is progress, and so is its timer,
        // which matches only at the same guest tick.
        if !snapshot.matches_transfer_pak_saves(&self.session) {
            return Some(StateResult::ProtectProgress);
        }
        (!snapshot.matches_controller_paks(&self.session))
            .then_some(StateResult::ProtectControllerPak)
    }

    /// Continue from a state with this picture and return where the game was,
    /// if that could be kept. A refused state changes nothing.
    fn enter(
        &mut self,
        state: &State,
        picture: Option<Arc<StatePicture>>,
    ) -> Result<Option<Left>, StateResult> {
        if let Some(refused) = self.refusal(state) {
            return Err(refused);
        }
        let before = self.point().map(|mut before| {
            // Redoing a load says again which version saved the state.
            before.build = self.went_on_from;
            (before, self.picture_now())
        });
        self.go_to(state)?;
        self.settled();
        self.went_on_from = state.build;
        self.rewind.clear();
        self.seen = None;
        self.see(picture);
        Ok(before)
    }

    /// Continue from a state that [`Self::refusal`] has nothing against.
    fn go_to(&mut self, state: &State) -> Result<(), StateResult> {
        let now = Mounted::new(&self.session, &self.progress);
        let change = state.mounted.change(now);
        // A Rumble Pak in ports 2–4 doesn't tie a state to them.
        let other_rumble = state.mounted.with_rumble_paks_of(now) != state.mounted;
        let State {
            snapshot: state,
            cheats,
            earlier,
            ..
        } = state;
        // A state goes back into a session with the cheats it was saved
        // with. Play then goes on with those chosen since, as if they had
        // changed right after the load.
        let clock = self.session.cartridge_clock().filter(|_| *earlier);
        let chosen = self.session.cheats().cloned();
        self.session.set_cheats(cheats.clone());
        let mut state = Cow::Borrowed(state);
        if other_rumble {
            state.to_mut().match_rumble_paks(&self.session);
        }
        let restored = self.session.restore_recorded(&state, change);
        self.session.set_cheats(chosen);
        match restored {
            Ok(()) => {
                if let Some(clock) = clock {
                    self.session.set_cartridge_clock(clock);
                }
                Ok(())
            }
            Err(error) => {
                report_error!("load save state: {error}");
                Err(if self.session.renderer_recovery_pending() {
                    StateResult::RecoverRenderer
                } else {
                    StateResult::LoadFailed
                })
            }
        }
    }

    /// Start playing, or wait on the pause menu if the player asked for that
    /// or has something to see there first.
    fn begin(&mut self, start: &Start, went_on: Option<WentOn>, output: &mut Output) {
        // Publish the mounted media before the worker can run a field.
        // A later pause request could race a save during startup.
        if matches!(start, Start::Paused)
            || went_on.is_some()
            || output.card_at_risk(&self.session, None) != CardRisk::None
        {
            output.inspect_progress(&self.session, None);
            output.retire_frame(&self.session);
            output.phase = Phase::Paused;
        } else {
            // Time spent waiting for the device is not guest lag.
            self.pacer = Pacer::new(60.0);
            self.repaying = false;
            output.phase = Phase::Playing;
        }
        if let Some(went_on) = went_on {
            went_on.publish(output);
        }
    }

    // A close request can arrive mid-field. Check the actual stopped
    // machine, even when the last published view was idle.
    fn prepare_return(&mut self, discard_programming: bool) -> bool {
        self.progress.recheck_published();
        self.sync_closing()
            && (discard_programming || !self.session.machine().cartridge_save_busy())
    }

    fn sync_save(&mut self) -> bool {
        let result = self.progress.sync(&self.session);
        self.record_sync(result)
    }

    /// [`Self::sync_save`] as the session ends, also writing a cartridge
    /// clock's current time.
    fn sync_closing(&mut self) -> bool {
        let result = self.progress.sync_closing(&self.session);
        self.record_sync(result)
    }

    fn record_sync(&mut self, result: Result<(), SyncFailure>) -> bool {
        let blocked = result.as_ref().err().is_some_and(SyncFailure::blocks);
        if let Err(error) = &result
            && blocked
            && !self.save_blocked
        {
            report_error!("write game progress: {error:?}");
        }
        self.conflicts = result.as_ref().err().map_or(0, |failure| failure.conflicts);
        self.writes = result
            .as_ref()
            .err()
            .map_or(WriteStatus::default(), |failure| failure.status);
        self.save_blocked = blocked;
        !self.save_blocked
    }

    /// Run one guest request. An untimed step is a frame-advance step: it
    /// drops the request's audio, leaves rumble off and records no pacing,
    /// sampling or worker-run health, since its wait was the player's.
    fn step(&mut self, exchange: &Exchange, wake: &Wake, timed: bool) -> Instant {
        self.unpaced_deadline = false;
        let start = Instant::now();
        let before = self.session.machine().observe_cpu().time.ticks();
        let fast = timed && exchange.fast_forward.load(Ordering::Relaxed);
        let slow = timed && !fast && exchange.slow_motion.load(Ordering::Relaxed);
        self.set_fast(fast, exchange, start, before);
        self.set_slow(slow, exchange);
        let picture = self.fast.as_ref().is_none_or(|run| run.picture_due(start));
        self.session.set_pictures(picture || self.movie.is_some());
        let paced = timed && !fast && !slow;
        if paced {
            exchange.audio.begin_paced_request();
            self.mixer.health.low_at_step_start += u64::from(exchange.audio.low_reserve());
        }
        let (input, pickup) = exchange.input.lock().unwrap().pickup();
        let machine = self.session.machine();
        let reads = std::array::from_fn(|port| Some(machine.last_cartridge_poll(port)?.0));
        if input.released {
            self.repeats = Repeats::default();
        }
        let mut ports = self
            .repeats
            .apply(input.repeats, reads, input.gameplay(self.presence));
        let gameshark = exchange.gameshark.load(Ordering::Relaxed);
        self.session.set_gameshark_button(gameshark);
        self.session.apply_cheats();
        let view = exchange
            .output
            .lock()
            .unwrap()
            .wider_view
            .saved
            .unwrap_or_default();
        let wider = view.enabled;
        if wider && self.movie.is_some() {
            self.stop_movie(exchange);
        }
        self.session.set_wider_view(wider);
        self.session.set_flat_shape(wider && view.flat_shape);
        let mouse = exchange.apply_mouse(&mut self.session, &mut ports, self.movie.is_some());
        let said = self.session.machine().voice_unit_port().and_then(|port| {
            ports[port] = None;
            exchange.observation().voice.apply(&mut self.session)
        });
        let outcome = self.session.run_field_with_ports(ports);
        if self.movie.is_some() {
            self.session.finish_drawing();
        }
        let ticks = self.session.machine().observe_cpu().time.ticks();
        self.settle(ticks);
        self.progress.follow_game_card(&self.session);
        self.sync_save();
        let batches = self.session.take_audio();
        let halted = matches!(outcome, CartridgeField::Halted(_));
        let speed = *exchange.speed.lock().unwrap();
        if !speed.rewind {
            self.rewind.clear();
        } else if timed && !halted {
            self.keep_point(ticks);
        }
        let sound = speed.fast_audio;
        match StepAudio::new(halted, paced, fast, sound) {
            StepAudio::Mute => self.mixer.clear(&exchange.audio),
            StepAudio::Play => {
                if std::mem::take(&mut self.repaying) {
                    // Trim before this step's field so only real backlog goes.
                    self.mixer.cap_backlog(&exchange.audio);
                }
                self.mixer.deliver(&exchange.audio, &batches);
            }
            StepAudio::PlayOutsideHealth => {
                self.mixer
                    .deliver_uncounted(&exchange.audio, &batches, Instant::now())
            }
        }
        // A field without a picture keeps the previous frame on screen.
        let delivered_field = outcome == CartridgeField::Field && picture;
        let frame = if outcome == CartridgeField::Field && (picture || self.movie.is_some()) {
            self.session.take_pending_frame()
        } else {
            None
        };
        if let Some(movie) = &mut self.movie {
            let mut recorded = ports;
            if let Some((port, sample)) = mouse {
                recorded[port] = Some(sample);
            }
            // Trace every request before presentation can skip or replace a picture.
            let stop = halted
                || self.session.halted().is_some()
                || match frame.clone().map(PendingScanout::finish).transpose() {
                    Ok(image) => {
                        movie.record(&self.session, recorded, image.as_ref(), &batches, said)
                    }
                    Err(_) => true,
                };
            if stop {
                self.stop_movie(exchange);
            }
        }
        // The reader notifies the UI when it has the picture. A field known
        // to be dark never reaches it, so the worker must notify the UI.
        let cleared = delivered_field && frame.is_none();
        let mut output = exchange.output.lock().unwrap();
        output.guest_ticks = ticks;
        output.observe_field_length(&self.session);
        output.observe_engine(&self.session);
        if let Some(digest) = &mut output.input_digest {
            digest.record(&ports);
        }
        output.eeprom_activity = self.session.machine().eeprom_activity().unwrap_or_default();
        output.audio_health = self.mixer.health;
        output.rumble_motors = std::array::from_fn(|port| {
            timed && !halted && motor(&self.session, port) == Some(true)
        });
        output.save_blocked = self.save_blocked;
        output.conflicts = self.conflicts;
        output.writes = self.writes;
        match outcome {
            CartridgeField::Halted(halt) => {
                report_error!("session stopped: {halt:?}");
                output.inspect_progress(&self.session, None);
                if output.phase == Phase::Playing {
                    // A quick save's result belongs to play.
                    output.state_result = StateResult::Idle;
                }
                output.phase = Phase::Interrupted;
                output.problem = Problem::GameStopped;
                output.hold = None;
            }
            CartridgeField::Field => {
                output.fields += 1;
                output.pictured = true;
                if delivered_field {
                    let field = output.fields;
                    output.pictures.submit(exchange, field, frame, wider);
                }
            }
            CartridgeField::NoField => {
                output.refused = !output.pictured && self.session.boot_refused();
            }
        }
        // Publish the final step even if the guest halted. Keep the UI
        // notification outside the lock and charge it against any wait.
        let end = Instant::now();
        if !timed {
            // The action's completion wakes the event thread.
            output.reset_worker_run();
            return end;
        }
        if let Some(run) = &mut self.fast {
            run.finish_step(start, end, delivered_field);
            if let Some(speed) = run.observe(end, ticks) {
                output.fast_forward = Some(FastForward { speed: Some(speed) });
            }
            if halted {
                self.end_fast(&mut output);
            }
            // Paced health describes 1x play only.
            output.pacing_health.uncapped_requests += 1;
            drop(output);
            if cleared || halted {
                wake();
            }
            // An unlimited fast-forward never waits. A limit paces each step
            // at its share of the guest period.
            let limit = exchange.speed.lock().unwrap().fast_limit;
            if limit == 0 || halted {
                return end;
            }
            let period = pace_for(ticks - before) * 100 / u32::from(limit);
            self.unpaced_deadline = true;
            return end + self.pacer.advance_at(period, end).delay;
        }
        if self.slow {
            // The guest period stretched to the chosen speed. Paced health
            // describes 1x play only.
            let speed = exchange.speed.lock().unwrap().slow_speed;
            let period = pace_for(ticks - before) * 100 / u32::from(speed);
            let decision = self.pacer.advance_at(period, end);
            output.pacing_health.slow_requests += 1;
            self.unpaced_deadline = true;
            if halted {
                self.end_slow(&mut output);
            }
            drop(output);
            if cleared || halted {
                wake();
            }
            return end + decision.delay;
        }
        let elapsed = ticks - before;
        let period = pace_for(elapsed);
        let decision = self.pacer.advance_at(period, end);
        // Repaying lag delivers the next fields faster than they play.
        self.repaying = !decision.late.is_zero() && !decision.rebased;
        if !decision.late.is_zero() {
            self.awake.late(end);
        }
        let work = end.duration_since(start);
        output.pacing_health.step(decision, work);
        let request = output.pacing_health.requests;
        exchange.audio.finish_paced_request(request);
        output.observe_input(&input, pickup);
        if ticks == before || halted {
            output.reset_worker_run();
        } else {
            output
                .worker_run
                .observe(request, elapsed, period, work, decision);
            output.work_budget.observe(period, work);
        }
        drop(output);
        if cleared || halted {
            wake();
        }
        end + decision.delay
    }

    /// Whether the wait that begins now, for the next step, is without sleep.
    fn waits_awake(&mut self, now: Instant) -> bool {
        !self.unpaced_deadline && self.awake.holds(now)
    }
}

// Roughly one second of NTSC play. Count steps even when no field arrives.
const PAK_WAIT_STEPS: u8 = 60;

fn pause_for_paks(output: &mut Output, remaining: &mut u8, idle: bool) -> bool {
    // Never consume an explicit pause or return queued during the field.
    if output.phase != Phase::Playing || output.pending != Pending::None {
        return false;
    }
    *remaining -= 1;
    if !idle && *remaining != 0 && !output.save_blocked {
        return false;
    }
    output.pak_result = if output.save_blocked {
        PakResult::SavePending
    } else if idle {
        PakResult::BusIdle
    } else {
        PakResult::Busy
    };
    output.pending = Pending::Pausing;
    true
}

// Never keep a writer or an open game file while waiting for a choice.
enum RecoveryMedia {
    Cartridge {
        request: Box<OpenGame>,
        row: Option<usize>,
    },
    Card {
        profile: PathBuf,
        source: PathBuf,
    },
}

struct RecoveryChoice {
    media: RecoveryMedia,
    digest: [u8; 32],
    replacement: crate::progress::Replacement,
}

impl RecoveryChoice {
    fn commit(self, cancel: &AtomicBool) -> Result<(), crate::progress::RecoveryError> {
        use crate::progress::{RecoveryError, recover_card, recover_cartridge};
        let (request, row) = match self.media {
            RecoveryMedia::Card { profile, source } => {
                return recover_card(&profile, &source, Some(&self.replacement));
            }
            RecoveryMedia::Cartridge { request, row } => (request, row),
        };
        // Reopen the same member, patch it again and bind confirmation to
        // the canonical game.
        let mut image = match (content::open_to_play(&request.game, cancel), row) {
            (Ok(Content::Ready(image)), None) => image,
            (Ok(Content::Choose(archive)), Some(row)) => archive
                .select(row, cancel)
                .map_err(|_| RecoveryError::Changed)?,
            _ => return Err(RecoveryError::Changed),
        };
        if let Some(patch) = request.add_on.as_ref().and_then(AddOn::patch) {
            image = content::patched(&image, patch, cancel)
                .map_err(|_| RecoveryError::Changed)?
                .0;
        }
        if image.sha256() != self.digest {
            return Err(RecoveryError::Changed);
        }
        console::apply(&request.profile, &mut image).map_err(|_| RecoveryError::Changed)?;
        recover_cartridge(
            &request.profile,
            &request.game,
            &image,
            request.recovery.as_deref().expect("selected save"),
            Some(&self.replacement),
        )
    }
}

fn recovery_prompt(
    choice: &mut Option<RecoveryChoice>,
    media: RecoveryMedia,
    digest: [u8; 32],
    result: Result<(), crate::progress::RecoveryError>,
) -> Output {
    let card_recovery = matches!(media, RecoveryMedia::Card { .. });
    let Err(crate::progress::RecoveryError::Confirm(replacement)) = result else {
        return recovery_result(digest, result, card_recovery);
    };
    let recovery = if replacement.missing_card() {
        Recovery::MissingCard
    } else if replacement.incomplete() {
        Recovery::Incomplete
    } else {
        Recovery::Selecting
    };
    let paths = Arc::new(replacement.paths());
    *choice = Some(RecoveryChoice {
        media,
        digest,
        replacement,
    });
    Output {
        pending: Pending::ConfirmingRecovery,
        recovery,
        card_recovery,
        recovery_paths: Some(paths),
        save_digest: digest,
        ..Output::default()
    }
}

fn recovery_result(
    digest: [u8; 32],
    result: Result<(), crate::progress::RecoveryError>,
    card_recovery: bool,
) -> Output {
    use crate::progress::RecoveryError;
    let recovery = match result {
        Ok(()) => Recovery::Imported,
        Err(RecoveryError::Invalid) => Recovery::Invalid,
        Err(RecoveryError::Occupied) => Recovery::Occupied,
        Err(RecoveryError::Changed | RecoveryError::Confirm(_)) => Recovery::Changed,
        Err(RecoveryError::InUse) => Recovery::InUse,
        Err(RecoveryError::Storage) => Recovery::Storage,
        Err(RecoveryError::Unconfirmed) => Recovery::Unconfirmed,
    };
    Output {
        recovery,
        card_recovery,
        save_digest: digest,
        ..Output::default()
    }
}

fn wanted_input_digest() -> Option<pinch64_host::InputDigest> {
    std::env::var_os("PINCH64_INPUT_DIGEST")
        .is_some_and(|value| value == "1")
        .then(pinch64_host::InputDigest::default)
}

fn run(
    exchange: &Exchange,
    requests: &Receiver<Action>,
    wake: &Wake,
    mut active: Option<Active>,
) -> std::io::Result<()> {
    let mut pak_wait = 0;
    let mut choice: Option<(OpenGame, ArchiveChoices)> = None;
    let mut recovery_choice: Option<RecoveryChoice> = None;
    let mut deadline = Instant::now();
    loop {
        let (phase, held) = {
            let output = exchange.output.lock().unwrap();
            (output.phase, output.hold.is_some())
        };
        let action = if phase == Phase::Playing && !held {
            // A control already waiting always takes precedence over stepping.
            let start = Instant::now();
            let wait = deadline.saturating_duration_since(start);
            let awake =
                !wait.is_zero() && active.as_mut().is_some_and(|game| game.waits_awake(start));
            let received = if awake {
                awake::receive(requests, deadline)
            } else {
                // A look at the power source took some of the wait.
                requests.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            };
            // Account the wait by the mode that set its deadline. Paced
            // health describes 1x play only.
            if !wait.is_zero() && !active.as_ref().is_some_and(|game| game.unpaced_deadline) {
                let elapsed = start.elapsed();
                exchange
                    .output
                    .lock()
                    .unwrap()
                    .pacing_health
                    .wait(wait, elapsed);
            }
            match received {
                Ok(action) => Some(action),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match requests.recv() {
                Ok(action) => Some(action),
                Err(_) => break,
            }
        };
        let action = if let Some(action) = action {
            action
        } else {
            let Some(game) = &mut active else { continue };
            // A run toward a Pak change goes forward whatever is held.
            let back = pak_wait == 0 && exchange.rewind.load(Ordering::Relaxed);
            deadline = if back && exchange.speed.lock().unwrap().rewind {
                game.stop_movie(exchange);
                game.step_back(exchange, wake)
            } else {
                {
                    let mut output = exchange.output.lock().unwrap();
                    game.end_rewind(&mut output);
                    output.rewind = back.then_some(Rewinding::OFF);
                }
                game.step(exchange, wake, true)
            };
            if pak_wait == 0
                || !pause_for_paks(
                    &mut exchange.output.lock().unwrap(),
                    &mut pak_wait,
                    game.session.machine().pak_bus_idle(),
                )
            {
                continue;
            }
            Action::Pause
        };
        // A run toward a Pak change ends in its own pause. Never hold it.
        if matches!(action, Action::Advance) && pak_wait != 0 {
            continue;
        }
        // Includes early exits for failed opens and partial operations.
        let _completed = Completed { exchange, wake };
        pak_wait = 0;
        // Finalize before a change of timeline or media. A room can only
        // open from Home, after Return or End releases the solo session.
        if matches!(
            action,
            Action::StopMovie
                | Action::Restart
                | Action::LoadState
                | Action::UndoLoad
                | Action::Continue
                | Action::ChangePak(..)
                | Action::SetCheats(_)
                | Action::Return { .. }
                | Action::End { .. }
                | Action::CopySaves {
                    end_after_copy: true,
                    ..
                }
        ) && let Some(game) = &mut active
        {
            game.stop_movie(exchange);
        }
        match action {
            Action::WatchMovie(number) => {
                let game = active.as_ref().expect("watch requires a paused game");
                movie::watch(
                    &game.session,
                    &game.movies,
                    number,
                    game.progress.auto_device,
                    exchange,
                    requests,
                    wake,
                );
            }
            Action::Practice | Action::ReturnToMovie => unreachable!("movie loop only"),
            Action::StopMovie => {
                exchange.observation().pending = Pending::None;
            }
            Action::CreateCard { profile } => {
                let result = crate::create_card(&profile);
                exchange.observation().card_install = Some(crate::CardInstall::Created(result));
            }
            Action::ImportCards { profile, source } => {
                let result = crate::import_cards(&profile, &source);
                exchange.observation().card_install = Some(result);
            }
            Action::SaveSettings(write) => {
                let (result, change) = write.save();
                let mut output = exchange.observation();
                // Preview the next launch without touching the live ports or board.
                if result.replaced()
                    && let Change::Console { next, .. } = &change
                    && let Some(image) = active
                        .as_ref()
                        .and_then(|game| game.session.machine().cartridge_image())
                {
                    output.auto_pak_game = AutoPakGame::for_chip(image, next.save);
                }
                output.settings = Some((result, change));
            }
            Action::RecoverCard { profile, source } => {
                let result = crate::progress::recover_card(&profile, &source, None);
                let output = recovery_prompt(
                    &mut recovery_choice,
                    RecoveryMedia::Card { profile, source },
                    [0; 32],
                    result,
                );
                *exchange.output.lock().unwrap() = output;
            }
            Action::ConfirmRecovery { .. } => {
                let selected = recovery_choice.take().expect("a replacement is pending");
                let digest = selected.digest;
                let card_recovery = matches!(selected.media, RecoveryMedia::Card { .. });
                let result = selected.commit(&exchange.cancel_open);
                *exchange.output.lock().unwrap() = recovery_result(digest, result, card_recovery);
            }
            action @ (Action::Open(_) | Action::Select { .. } | Action::CancelChoice { .. }) => {
                let mut member = None;
                let prepared = match action {
                    Action::Open(request) => {
                        match content::open_to_play(&request.game, &exchange.cancel_open) {
                            Ok(Content::Ready(image)) => Ok((request, image)),
                            Ok(Content::Choose(_))
                                if matches!(
                                    &request.start,
                                    Start::Switch(checked)
                                        if checked.identity != SwitchIdentity::Archive
                                            || checked.left_off.is_some()
                                ) =>
                            {
                                Err(Problem::SwitchChanged)
                            }
                            Ok(Content::Choose(archive)) => {
                                let mut output = exchange.output.lock().unwrap();
                                *output = Output::default();
                                if !exchange.cancel_open.load(Ordering::Relaxed) {
                                    if request.recovery.is_some() {
                                        output.recovery = Recovery::Selecting;
                                    }
                                    output.pending = Pending::Choosing;
                                    output.archive_labels =
                                        archive.labels().map(str::to_owned).collect();
                                    choice = Some((request, archive));
                                }
                                continue;
                            }
                            Err(err) => Err(content_problem(err)),
                        }
                    }
                    Action::Select { index: row, .. } => {
                        member = Some(row);
                        let (request, archive) =
                            choice.take().expect("an archive choice is pending");
                        archive
                            .select(row, &exchange.cancel_open)
                            .map(|image| (request, image))
                            .map_err(content_problem)
                    }
                    Action::CancelChoice { .. } => {
                        choice = None;
                        recovery_choice = None;
                        Err(Problem::None)
                    }
                    _ => unreachable!(),
                };
                let mut source = [0; 32];
                let mut patch_digest = None;
                let prepared = prepared.and_then(|(request, mut image)| {
                    source = image.sha256();
                    if let Some(patch) = request.add_on.as_ref().and_then(AddOn::patch) {
                        let (patched, digest) =
                            content::patched(&image, patch, &exchange.cancel_open)
                                .map_err(content_problem)?;
                        image = patched;
                        patch_digest = Some(digest);
                    }
                    let profile = request
                        .room
                        .as_ref()
                        .map_or(&request.profile, |room| &room.profile);
                    console::apply(profile, &mut image)?;
                    // A replacement N64 game must not inherit a writable cartridge.
                    if request
                        .transfer_game
                        .as_deref()
                        .is_some_and(|expected| *expected != image.sha256())
                    {
                        return Err(Problem::SwitchChanged);
                    }
                    if let Start::Switch(checked) = &request.start {
                        let unchanged = match checked.identity {
                            SwitchIdentity::Image {
                                source: expected,
                                played,
                                ..
                            } => member.is_none() && source == expected && image.sha256() == played,
                            SwitchIdentity::Archive => {
                                member.is_some() && checked.left_off.is_none()
                            }
                        };
                        if !unchanged
                            || checked
                                .left_off
                                .is_some_and(|expected| image.sha256() != expected)
                        {
                            return Err(Problem::SwitchChanged);
                        }
                    }
                    Ok((request, image))
                });
                if prepared
                    .as_ref()
                    .is_ok_and(|(request, _)| request.recovery.is_some())
                {
                    let (request, image) = prepared.expect("checked recovery request");
                    let source = request.recovery.as_deref().expect("selected save");
                    // Serialize the last cancellable point with cancel_open.
                    // Once committed to importing, never hide the outcome.
                    {
                        let mut output = exchange.output.lock().unwrap();
                        if exchange.cancel_open.load(Ordering::Relaxed) {
                            *output = Output::default();
                            continue;
                        }
                        output.pending = Pending::Recovering;
                    }
                    let result = crate::progress::recover_cartridge(
                        &request.profile,
                        &request.game,
                        &image,
                        source,
                        None,
                    );
                    let output = recovery_prompt(
                        &mut recovery_choice,
                        RecoveryMedia::Cartridge {
                            request: Box::new(request),
                            row: member,
                        },
                        image.sha256(),
                        result,
                    );
                    *exchange.output.lock().unwrap() = output;
                    continue;
                }
                let prepared = match prepared {
                    Ok((
                        OpenGame {
                            room: Some(request),
                            add_on,
                            ..
                        },
                        image,
                    )) => {
                        let game = (image, patch_digest);
                        let ended =
                            room::play(exchange, requests, wake, game, add_on.as_ref(), *request);
                        let mut output = exchange.output.lock().unwrap();
                        *output = Output {
                            // Keep the final requests for replay until the next game.
                            #[cfg(test)]
                            room_trace: std::mem::take(&mut output.room_trace),
                            problem: ended.err().unwrap_or_default(),
                            ..Output::default()
                        };
                        continue;
                    }
                    ordinary => ordinary,
                };
                let mut digest = [0; 32];
                let mut board = None;
                let mut console = ConsoleChoices::default();
                let mut console_profile = None;
                let mut auto_pak_game = AutoPakGame::default();
                let mut explicit_transfers = [false; 4];
                let mut renderer_refusal = None;
                let mut result = prepared.and_then(|(mut request, image)| {
                    if exchange.cancel_open.load(Ordering::Relaxed) {
                        return Err(Problem::None);
                    }
                    digest = image.sha256();
                    console = image.console();
                    console_profile = Some(request.profile.clone());
                    auto_pak_game = AutoPakGame::from(&image);
                    if pinch64_host::AutoPak::special_device(auto_pak_game, [true; 4]).is_some() {
                        exchange.reserve_opening_pads(&mut request.reserved_pads);
                    }
                    explicit_transfers = request
                        .requested_paks
                        .map(|choice| choice == PakPreference::Manual(PakChoice::Transfer));
                    // Resolve the normalized image before opening progress.
                    // Keep the board available even if loading needs recovery.
                    let plan = LaunchHardware::for_play(
                        &image,
                        request.expansion,
                        request.eeprom_mode == EepromMode::Buffered,
                    );
                    board = plan.save_board;
                    Active::open(image, &request, plan, &mut renderer_refusal).map(|opened| {
                        let start = request.start.resolved(opened.game_start);
                        (opened, plan.expansion_use, start)
                    })
                });
                // Before a request runs, and before anyone sees the session.
                let went_on = match &mut result {
                    Ok((opened, _, start)) => opened.go_on(start),
                    Err(_) => None,
                };
                if let Ok((_, _, Start::AwaitWindow(ready) | Start::Resume(Some(ready)))) = &result
                {
                    // Preparation overlaps the first paint. Wait without the
                    // output lock so the UI can still observe and cancel
                    // Opening. A minimized window might never redraw. Bound
                    // this one wait, then use the usual final cancel check.
                    // Live pacing and audio never wait on a redraw.
                    let _ = ready.recv_timeout(Duration::from_secs(3));
                }
                let mut output = exchange.output.lock().unwrap();
                *output = Output::default();
                if exchange.cancel_open.load(Ordering::Relaxed) {
                    if let Ok((opened, _, start)) = &mut result {
                        opened.cancel(start);
                    }
                    continue;
                }
                output.source_digest = source;
                output.console = console;
                output.active_console = console;
                output.console_profile = console_profile;
                match result {
                    Ok((opened, usage, start)) => {
                        let mut session = opened.publish(&mut output);
                        // A patch checks what it makes, so that is complete.
                        output.may_be_cut_off &= patch_digest.is_none();
                        output.input_digest = wanted_input_digest();
                        output.vulkan = VulkanDevice::attached(&session.session);
                        output.native_rsp = Some(session.session.native_rsp());
                        output.active_presence = session.presence;
                        output.television = Some(session.session.machine().television());
                        output.expansion_active = session.session.hardware().expansion_pak;
                        output.buffered_eeprom =
                            session.session.hardware().eeprom_mode == EepromMode::Buffered;
                        output.expansion_conflict = usage.required() && !output.expansion_active;
                        output.save_digest = session.session.cartridge_sha256();
                        output.save_board = board;
                        output.auto_pak_game = auto_pak_game;
                        output.publish_ports(&session.session, session.progress.auto_device);
                        output.game_card_available = session.progress.game_card_available();
                        output.cards = session.progress.cards();
                        output.game_boy_saves = session.progress.game_boy_saves();
                        output.transfers = session.progress.transfers(&session.session);
                        // An automatic empty Pak is not a remembered manual
                        // override. Resolve it anew after a settings change.
                        for (slot, explicit) in Arc::make_mut(&mut output.transfers)
                            .iter_mut()
                            .zip(explicit_transfers)
                        {
                            if !explicit && matches!(slot, Some(Transfer::Empty)) {
                                *slot = None;
                            }
                        }
                        exchange.audio.begin_session();
                        session.begin(&start, went_on, &mut output);
                        active = Some(session);
                        deadline = Instant::now();
                    }
                    Err(problem) => {
                        if matches!(problem, Problem::UnmatchedSave | Problem::SaveSize) {
                            output.save_digest = digest;
                            output.save_board = board;
                            output.auto_pak_game = auto_pak_game;
                        }
                        output.problem = problem;
                        output.renderer_refusal = renderer_refusal;
                    }
                }
            }
            Action::Pause => {
                if let Some(active) = &mut active {
                    let ticks = active.session.machine().observe_cpu().time.ticks();
                    active.set_fast(false, exchange, Instant::now(), ticks);
                    active.set_slow(false, exchange);
                    active.end_rewind(&mut exchange.observation());
                    active.session.set_pictures(true);
                    active.mixer.clear(&exchange.audio);
                }
                let mut output = exchange.output.lock().unwrap();
                if let Some(active) = &active {
                    output.left_off = active.continues_from();
                    output.inspect_progress(&active.session, None);
                    output.audio_health = active.mixer.health;
                }
                output.voice.cancel();
                if output.phase == Phase::Playing {
                    output.phase = Phase::Paused;
                    // A quick save's result belongs to play, as Resume
                    // clears a paused one.
                    output.state_result = StateResult::Idle;
                }
                output.hold = None;
                output.pak_run = false;
                output.rumble_motors.fill(false);
                output.pending = Pending::None;
            }
            Action::Advance => {
                let Some(game) = &mut active else { continue };
                let mut output = exchange.output.lock().unwrap();
                // A pause, return or halt can win the race with a queued step.
                if output.phase != Phase::Playing || output.pending != Pending::None {
                    continue;
                }
                if output.hold.is_none() {
                    output.hold = Some(Hold::default());
                    output.rumble_motors.fill(false);
                    // A held game does no timed work, so the 1x run and its
                    // window end here even if no step follows before Pause.
                    output.reset_worker_run();
                    game.end_rewind(&mut output);
                    // Publish the hold and the end of fast-forward together.
                    if game.fast.is_some() || game.slow {
                        game.end_fast(&mut output);
                        game.end_slow(&mut output);
                    }
                    drop(output);
                    game.mixer.clear(&exchange.audio);
                    continue;
                }
                let fields = output.fields;
                drop(output);
                game.step(exchange, wake, false);
                let mut output = exchange.output.lock().unwrap();
                let field = output.fields != fields;
                if let Some(hold) = &mut output.hold {
                    hold.steps += 1;
                    hold.fields += u64::from(field);
                    hold.blank = !field;
                }
            }
            Action::Resume | Action::ResumeForPaks => {
                if matches!(action, Action::ResumeForPaks) {
                    pak_wait = PAK_WAIT_STEPS;
                }
                if let Some(active) = &mut active {
                    active.pacer = Pacer::new(60.0);
                    active.repaying = false;
                }
                deadline = Instant::now();
                let mut output = exchange.output.lock().unwrap();
                output.reset_worker_run();
                output.card_risk = CardRisk::None;
                output.save_programming = false;
                output.space.fill(None);
                output.notes = Default::default();
                output.phase = Phase::Playing;
                output.hold = None;
                output.pak_run = matches!(action, Action::ResumeForPaks);
                output.problem = Problem::None;
                output.state_result = StateResult::Idle;
                output.pak_result = PakResult::Idle;
                output.save_copy = None;
                output.pending = Pending::None;
            }
            Action::CopySaves {
                parent,
                end_after_copy,
                export,
            } => {
                let game = active.as_mut().expect("open game");
                // A copy holds no Game Boy saves. Write them first, and keep
                // the session if that fails rather than drop their progress.
                let closed = if end_after_copy {
                    game.progress.close_game_boys(&game.session)
                } else {
                    Ok(())
                };
                let result = if let Err(failure) = closed {
                    // Show the failing save, so that the end is not offered again.
                    game.conflicts |= failure.conflicts;
                    game.writes.merge(failure.status);
                    Err(std::io::Error::other(
                        "a copy holds no Game Boy saves, and one could not be written",
                    ))
                } else {
                    match export {
                        None => game.progress.copy_saves(&game.session, &parent),
                        Some(profile) => {
                            game.progress.export_saves(&game.session, &parent, profile)
                        }
                    }
                }
                .map_err(|error| report_error!("copy game progress: {error}"));
                let copy_target = export;
                // Only this request's fresh, complete copy can release the
                // stopped session. Never retry or acknowledge a profile write.
                if end_after_copy && result.is_ok() {
                    game.settled();
                    let state_unkept = Active::end(active.take());
                    let mut output = exchange.observation();
                    *output = Output {
                        movie: output.movie,
                        state_unkept,
                        save_copy: Some(result),
                        copy_target,
                        ..Output::default()
                    };
                    continue;
                }
                let mut output = exchange.output.lock().unwrap();
                output.save_copy = Some(result);
                output.copy_target = copy_target;
                output.conflicts = game.conflicts;
                output.writes = game.writes;
                output.pending = Pending::None;
            }
            Action::ChangePak(port, choice, card) => {
                let active = active.as_mut().expect("paused game");
                let mut result = if active.save_blocked {
                    PakResult::SavePending
                } else {
                    active
                        .progress
                        .change_pak(&mut active.session, port, choice, card)
                };
                if result == PakResult::SavePending && !active.save_blocked && active.sync_save() {
                    result = active
                        .progress
                        .change_pak(&mut active.session, port, choice, card);
                }
                if matches!(result, PakResult::Inserted | PakResult::Removed)
                    && active.progress.auto_device.is_some_and(|(p, _)| p == port)
                {
                    active.progress.auto_device = None;
                }
                let mut output = exchange.output.lock().unwrap();
                output.save_blocked = active.save_blocked;
                output.conflicts = active.conflicts;
                output.writes = active.writes;
                output.publish_ports(&active.session, active.progress.auto_device);
                output.cards = active.progress.cards();
                output.left_off = active.continues_from();
                let inserted = (result == PakResult::Inserted).then_some(port);
                output.inspect_progress(&active.session, inserted);
                if matches!(result, PakResult::Inserted | PakResult::Removed) {
                    output.save_copy = None;
                }
                output.pak_result = result;
                output.pending = Pending::None;
            }
            // Only a room has another player.
            Action::GoOnAlone | Action::CopyTogether { .. } => {}
            Action::SetCheats(codes) => {
                if let Some(active) = &mut active {
                    active.session.set_cheats(Some(codes));
                }
            }
            Action::Restart | Action::RecordMovie => {
                // Keep the mounted image, progress locks and protected temporary
                // slot. The worker is paused and no guest input runs until Resume.
                let active = active.as_mut().expect("restart requires a paused game");
                if let Some(refusal) = active.progress.restart_refusal(&active.session) {
                    let mut output = exchange.output.lock().unwrap();
                    output.vulkan = VulkanDevice::attached(&active.session);
                    output.problem = if refusal == StateResult::RestartPakBusy {
                        Problem::None
                    } else {
                        Problem::GameCardUnavailable
                    };
                    output.state_result = refusal;
                    output.pending = Pending::None;
                    continue;
                }
                if matches!(action, Action::RecordMovie) {
                    let wider = exchange.observation().wider_view.wider();
                    match movie::Recording::prepare(&active.session, &active.movies, wider) {
                        Ok(recording) => active.movie = Some(recording),
                        Err(reason) => {
                            let mut output = exchange.observation();
                            output.movie = reason;
                            output.vulkan = VulkanDevice::attached(&active.session);
                            output.state_result = StateResult::Idle;
                            output.pending = Pending::None;
                            continue;
                        }
                    }
                }
                active.restart(exchange);
                let mut output = exchange.output.lock().unwrap();
                output.publish_ports(&active.session, active.progress.auto_device);
                output.vulkan = VulkanDevice::attached(&active.session);
                if active.movie.is_some() {
                    if active.session.halted().is_some() {
                        active.movie = None;
                        output.movie = MovieStatus::Failed;
                    } else {
                        output.movie = MovieStatus::Recording;
                    }
                }
                output.undo_load = active.undo_load;
                output.retire_frame(&active.session);
                if let Some(engine) = &mut output.engine {
                    engine.last_restore = None;
                }
                output.save_copy = None;
                output.pak_result = PakResult::Idle;
                output.inspect_progress(&active.session, None);
                if let Some(halt) = active.session.halted() {
                    report_error!("restart game: {halt:?}");
                    output.phase = Phase::Interrupted;
                    output.problem = Problem::Renderer;
                    output.state_result = StateResult::RestartFailed;
                } else {
                    output.problem = Problem::None;
                    output.state_result = StateResult::Restarted;
                }
                output.pending = Pending::None;
            }
            Action::UndoSave => {
                if let Some(active) = &mut active {
                    // The slot can't change while the request is pending.
                    let slot = exchange.output.lock().unwrap().state_slot;
                    let result = active.undo_save(slot);
                    let mut output = exchange.output.lock().unwrap();
                    if result.slot_moved() {
                        output.states[slot] = active.state_files.saved(slot);
                    }
                    output.finish_state_action(result, false);
                    output.pending = Pending::None;
                }
            }
            action @ (Action::ProtectState(_) | Action::RenameState(_)) => {
                if let Some(active) = &mut active {
                    // The slot can't change while the request is pending.
                    let slot = exchange.output.lock().unwrap().state_slot;
                    let (result, shows) = match action {
                        Action::RenameState(name) => active.rename_state(slot, &name),
                        action => {
                            let on = matches!(action, Action::ProtectState(true));
                            active.protect_state(slot, on)
                        }
                    };
                    let mut output = exchange.output.lock().unwrap();
                    if shows {
                        output.states[slot] = active.state_files.saved(slot);
                    }
                    output.finish_state_action(result, false);
                    output.pending = Pending::None;
                }
            }
            Action::CaptureState | Action::LoadState | Action::UndoLoad | Action::Continue => {
                if let Some(active) = &mut active {
                    // A step can halt the game after a capture was admitted
                    // in play. Keep the previous state then.
                    // The slot can't change while the request is pending.
                    let (stopped, slot, shown) = {
                        let mut output = exchange.output.lock().unwrap();
                        let live = matches!(output.phase, Phase::Playing | Phase::Paused);
                        (!live, output.state_slot, output.shown.take())
                    };
                    active.see(shown);
                    // Then a refused save and a load show what is in the file.
                    // Another window may have saved there.
                    let empty = active.states[slot].is_none();
                    let result = match action {
                        Action::CaptureState if stopped || active.session.halted().is_some() => {
                            StateResult::CaptureUnavailable
                        }
                        Action::CaptureState => active.capture_state(slot),
                        Action::UndoLoad => active.undo_load(),
                        Action::Continue => active.continue_game(),
                        _ => active.load_state(slot),
                    };
                    if result.moved() {
                        active.mixer.clear(&exchange.audio);
                    }
                    let mut output = exchange.output.lock().unwrap();
                    // A capture during play continues on a fresh schedule,
                    // so the capture time is no catch-up burst, and a
                    // fast-forward speed reading leaves it out too.
                    if output.phase == Phase::Playing {
                        output.reset_worker_run();
                        active.pacer = Pacer::new(60.0);
                        active.repaying = false;
                        deadline = Instant::now();
                        if let Some(fast) = &mut active.fast {
                            *fast = FastRun::new(deadline, output.guest_ticks);
                        }
                    }
                    output.vulkan = VulkanDevice::attached(&active.session);
                    // Saving can only add one. A refused file stays.
                    if result == StateResult::Captured {
                        output.states[slot] = Some(saved_at(SystemTime::now()));
                    } else if empty
                        && (result == StateResult::SlotProtected || active.states[slot].is_some())
                    {
                        output.states[slot] = active.state_files.saved(slot);
                    }
                    if result.moved() {
                        output.publish_ports(&active.session, active.progress.auto_device);
                        // Unread guest motion came from the snapshot. Host
                        // motion queued before the load belongs to the old run.
                        *exchange.mouse.lock().unwrap() = Default::default();
                        // Publish the state's engine before recording the load.
                        output.retire_frame(&active.session);
                        output.inspect_progress(&active.session, None);
                    }
                    output.finish_state_action(result, active.session.halted().is_some());
                    output.undo_load = active.undo_load;
                    output.left_off = active.continues_from();
                    output.pending = Pending::None;
                }
            }
            Action::Return { .. } | Action::End { .. } => {
                let discard_programming = matches!(
                    action,
                    Action::Return {
                        discard_programming: true
                    }
                );
                let shown = exchange.output.lock().unwrap().shown.take();
                let mut unkept = false;
                let finished = active.as_mut().is_none_or(|active| {
                    active.see(shown);
                    active.mixer.clear(&exchange.audio);
                    if !active.prepare_return(discard_programming) {
                        return false;
                    }
                    if active.keep_left_off() {
                        return true;
                    }
                    match action {
                        Action::End { lose_place: false } => {
                            unkept = true;
                            return false;
                        }
                        Action::End { lose_place: true } => {}
                        _ => active.state_files.lost_end(),
                    }
                    active.settled();
                    true
                });
                if finished {
                    let state_unkept = Active::end(active.take());
                    let mut output = exchange.observation();
                    *output = Output {
                        movie: output.movie,
                        state_unkept,
                        ..Output::default()
                    };
                } else {
                    let mut output = exchange.output.lock().unwrap();
                    if output.phase == Phase::Playing {
                        output.phase = Phase::Paused;
                        output.state_result = StateResult::Idle;
                    }
                    output.hold = None;
                    output.unkept_ends += u32::from(unkept);
                    let game = active.as_mut().unwrap();
                    game.end_rewind(&mut output);
                    output.left_off = game.continues_from();
                    if game.fast.is_some() || game.slow {
                        output.reset_worker_run();
                        game.end_fast(&mut output);
                        game.end_slow(&mut output);
                    }
                    game.session.set_pictures(true);
                    output.inspect_progress(&game.session, None);
                    output.audio_health = game.mixer.health;
                    if game.save_blocked {
                        output.problem = Problem::WriteSave;
                    } else if output.problem == Problem::WriteSave {
                        output.problem = Problem::None;
                    }
                    output.rumble_motors.fill(false);
                    output.save_blocked = game.save_blocked;
                    output.conflicts = game.conflicts;
                    output.writes = game.writes;
                    output.pending = Pending::None;
                }
            }
        }
    }
    // A stopped UI can no longer offer a retry. Apply the same published-file
    // and guest-programming checks as End, with no implicit discard.
    if let Some(mut active) = active {
        active.stop_movie(exchange);
        if !active.prepare_return(false) {
            return Err(std::io::Error::other(
                "Game progress may be incomplete after shutdown.",
            ));
        }
        if !active.keep_left_off() {
            active.settled();
        }
    }
    Ok(())
}

/// Read a cheat file for a console with or without the Expansion Pak.
pub fn cheat_file(file: &Path, expansion_pak: bool) -> Result<CheatFile, Problem> {
    let bytes = crate::progress::read_file(file, CHEATS_LIMIT).map_err(|error| {
        report_error!("read cheats: {error}");
        Problem::ReadCheats
    })?;
    // Codes are ASCII. A name or comment can be in any encoding.
    let text = String::from_utf8_lossy(&bytes);
    let rdram = if expansion_pak { 8 } else { 4 } << 20;
    let file = CheatFile::parse(&text, rdram).map_err(cheat_line)?;
    if file.cheats().is_empty() && !file.has_unnamed() {
        return Err(Problem::ReadCheats);
    }
    Ok(file)
}

fn cheat_line(error: LineError) -> Problem {
    report_error!("read cheats: {error}");
    Problem::CheatLine(error.line)
}

/// Take the chosen cheats, whole or not at all, for this game and its memory.
fn read_cheats(
    file: &Path,
    on: Option<&[String]>,
    image: &CartridgeImage,
    hardware: LaunchHardware,
) -> Result<(GameCheats, Cheats), Problem> {
    let list = cheat_file(file, hardware.expansion_pak)?;
    let codes = list.chosen(on).map_err(cheat_line)?;
    // A player can turn every cheat off during a game and come back to it.
    if codes.is_empty() && on != Some(&[]) {
        return Err(Problem::NoCheats);
    }
    codes.check_cartridge(Some(image)).map_err(|error| {
        report_error!("read cheats: {error}");
        Problem::OtherCheats
    })?;
    let as_the_file_has_them = || {
        let on = list.cheats().iter().filter(|cheat| cheat.on);
        on.map(|cheat| cheat.name.clone()).collect()
    };
    let cheats = GameCheats {
        file: file.to_owned(),
        on: on.map_or_else(as_the_file_has_them, <[String]>::to_vec),
        codes: codes.len(),
        list: Arc::new(list),
    };
    Ok((cheats, codes))
}

/// The window's next-launch settings, not the departing session's live
/// accessories. Title settings are read for the destination's played image.
#[derive(Clone)]
struct SwitchSettings {
    reserved_pads: [bool; gamepad::PORTS],
    expansion: Option<bool>,
    presence: [Presence; gamepad::PORTS],
    session_ports: u32,
    requested_paks: [PakPreference; gamepad::PORTS],
    session_paks: u32,
    game_boys: [bool; gamepad::PORTS],
}

fn check_switch(
    game: &Played,
    profile: &Path,
    left_off: Option<[u8; 32]>,
    settings: &SwitchSettings,
    cancel: &AtomicBool,
) -> Result<SwitchIdentity, SwitchRefusal> {
    let mut settings = settings.clone();
    let mut cartridges = std::array::from_fn(|_| None);
    for (port, pak) in game.transfers.iter().enumerate() {
        let Some(pak) = pak else { continue };
        if !restore_transfer(
            &mut settings.requested_paks,
            &mut settings.session_paks,
            port,
        ) {
            continue;
        }
        if let Transfer::Cartridge { path, digest, .. } = pak {
            let rom = crate::progress::read_game_boy(path, Some(digest), cancel)
                .map_err(SwitchRefusal::Content)?;
            cartridges[port] = Some(
                pinch64_host::game_boy_save::mount(rom, None)
                    .map_err(|_| SwitchRefusal::Content(Problem::ReadGameBoy))?,
            );
            settings.game_boys[port] = true;
        }
    }
    let check_ports = |played, automatic| {
        let (game_ports, _) = load_game_ports(profile, played);
        let ports = LaunchPorts::resolve(
            settings.presence,
            settings.session_ports,
            settings.requested_paks,
            settings.session_paks,
            game_ports,
            automatic,
        );
        if ports.disabled_transfer(settings.requested_paks) {
            return Err(SwitchRefusal::Content(Problem::TransferPortEmpty));
        }
        Ok((ports, game_ports))
    };
    let refused = |error| SwitchRefusal::Content(content_problem(error));
    let mut image = match content::open_to_play(&game.path, cancel).map_err(refused)? {
        Content::Ready(image) => image,
        Content::Choose(_) => {
            // Several members have no remembered source digest or usable
            // continuation. The ordinary chooser still decides which to open.
            if game.digest.is_some() {
                return Err(SwitchRefusal::Changed);
            }
            if left_off.is_some() {
                // An older recents entry can remember the patched result
                // of an archive without remembering its chosen member.
                // Withdraw the Continue offer rather than guess a member.
                return Err(SwitchRefusal::LeftOff);
            }
            let regular = |path: &Path| std::fs::metadata(path).is_ok_and(|file| file.is_file());
            if let Some(add_on) = &game.add_on {
                if add_on.patch().is_some_and(|path| !regular(path)) {
                    return Err(SwitchRefusal::Content(Problem::ReadPatch));
                }
                if add_on.cheats().is_some_and(|path| !regular(path)) {
                    return Err(SwitchRefusal::Content(Problem::ReadCheats));
                }
            }
            // The chooser still runs after switching, but a bound archive
            // has just one valid destination. Presence does not depend on Auto.
            if let Some(member) = game.member {
                check_ports(
                    game.patched.unwrap_or(member),
                    [PakChoice::NoPak; gamepad::PORTS],
                )?;
            }
            return Ok(SwitchIdentity::Archive);
        }
    };
    let source = image.sha256();
    if game
        .digest
        .or(game.member)
        .is_some_and(|expected| image.sha256() != expected)
    {
        return Err(SwitchRefusal::Changed);
    }
    if let Some(patch) = game.add_on.as_ref().and_then(AddOn::patch) {
        image = content::patched(&image, patch, cancel).map_err(refused)?.0;
        if game
            .patched
            .is_some_and(|expected| image.sha256() != expected)
        {
            return Err(SwitchRefusal::Changed);
        }
    }
    console::apply(profile, &mut image).map_err(SwitchRefusal::Content)?;
    let hardware = LaunchHardware::for_play(&image, settings.expansion, false).hardware;
    let chosen_cheats = if let Some(AddOn::Cheats { file, on, .. }) = &game.add_on {
        Some(
            read_cheats(file, on.as_deref(), &image, hardware)
                .map_err(SwitchRefusal::Content)?
                .1
                .sha256(),
        )
    } else {
        None
    };
    if cancel.load(Ordering::Relaxed) {
        return Err(SwitchRefusal::Content(Problem::None));
    }
    let played = image.sha256();
    if left_off.is_some()
        || settings
            .requested_paks
            .contains(&PakPreference::Manual(PakChoice::Transfer))
    {
        let (ports, game_ports) = check_ports(
            played,
            PakChoice::recommendations((&image).into(), settings.reserved_pads),
        )?;
        let Some(expected) = left_off else {
            return Ok(SwitchIdentity::Image {
                source,
                played,
                cheats: chosen_cheats,
            });
        };
        let cheats = game.add_on.as_ref().and_then(AddOn::cheats).is_some();
        if played != expected {
            return Err(SwitchRefusal::LeftOff);
        }
        if ports.unreadable_binding(game_ports, settings.session_paks)
            || Progress::card_conflict(ports.paks, ports.assigned).is_some()
        {
            return Err(SwitchRefusal::LeftOff);
        }
        let Some(mut mounted) = Mounted::for_recent(
            ports.paks,
            ports.assigned,
            settings.game_boys,
            &game.transfers,
        ) else {
            return Err(SwitchRefusal::LeftOff);
        };
        mounted.1 = ports.auto_device;
        if !crate::states::preflight_left_off(profile, image, cheats, hardware, mounted, cartridges)
        {
            return Err(SwitchRefusal::LeftOff);
        }
    }
    Ok(SwitchIdentity::Image {
        source,
        played,
        cheats: chosen_cheats,
    })
}

fn content_problem(error: content::Error) -> Problem {
    if !matches!(error, content::Error::Cancelled) {
        report_error!("open game: {error}");
    }
    match error {
        content::Error::Read(_) => Problem::ReadGame,
        content::Error::Image(_) | content::Error::Boot(_) => Problem::Boot,
        content::Error::Archive(_) => Problem::ReadArchive,
        content::Error::Unsupported(_) => Problem::UnsupportedArchive,
        content::Error::Limit(_) => Problem::ArchiveLimit,
        content::Error::NoGame => Problem::ArchiveNoGame,
        content::Error::Changed | content::Error::UnknownSelection => Problem::ArchiveChanged,
        content::Error::Patch(_) => Problem::ReadPatch,
        content::Error::OtherPatch => Problem::OtherPatch,
        content::Error::Cancelled => Problem::None,
    }
}

// Even a storage request can initialize the process-wide SDL event pump
// for navigating its confirmation. Keep all such tests mutually exclusive.
#[cfg(test)]
pub(crate) fn desktop_io_test() -> std::sync::MutexGuard<'static, ()> {
    // The lock only serializes tests. A failed test leaves no data in it.
    static SLOT: Mutex<()> = Mutex::new(());
    SLOT.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod center_tests;
#[cfg(test)]
mod observation_tests;
#[cfg(test)]
mod pad_order_tests;
#[cfg(test)]
mod presence_tests;
#[cfg(test)]
mod progress_tests;
#[cfg(test)]
mod room_tests;
#[cfg(test)]
mod rumble_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_buttons_latch_per_port_until_gameplay_input_is_released() {
        let toggles = |toggles| Toggles {
            toggles,
            ..Toggles::default()
        };
        let mut input = InputSample::default();
        input.set_toggles(toggles([0x8000, 0, 0x4000, 0]));
        let pad = |buttons| {
            Some(ControllerState {
                buttons,
                x: 0,
                y: 0,
            })
        };
        let keys = |buttons| ControllerState {
            buttons,
            x: 0,
            y: 0,
        };
        let buttons = |input: &InputSample| {
            input
                .gameplay([Presence::Connected; 4])
                .map(|port| port.unwrap().buttons)
        };
        input.set_keyboard(keys(0), true);
        input.set_gamepads([None, pad(0), pad(0), None], true);

        // Keyboard A on port 1 and pad B on ports 2 and 3, each tapped
        // between two guest samples. Only the ports that toggle them latch.
        input.set_keyboard(keys(0x8000), true);
        input.set_keyboard(keys(0), true);
        input.set_gamepads([None, pad(0x4000), pad(0x4000), None], true);
        input.set_gamepads([None, pad(0), pad(0), None], true);
        assert_eq!(buttons(&input), [0x8000, 0, 0x4000, 0]);
        // Other buttons are still held only while held.
        input.set_gamepads([pad(0x2000), pad(0x4000), pad(0x2000), None], true);
        assert_eq!(buttons(&input), [0xA000, 0x4000, 0x6000, 0]);
        // The next press releases the latch, here from port 1's gamepad.
        input.set_gamepads([pad(0x8000), pad(0), pad(0), None], true);
        assert_eq!(buttons(&input), [0, 0, 0x4000, 0]);

        // Losing focus or pausing releases every latch. On return the
        // shell publishes the keyboard before the first live pad sample. A
        // button held through the pause becomes the baseline, not a press.
        input.set_keyboard(keys(0), false);
        assert_eq!(buttons(&input), [0; 4]);
        input.set_gamepads([None, pad(0), pad(0), None], false);
        input.set_keyboard(keys(0), true);
        input.set_gamepads([None, pad(0), pad(0x4000), None], true);
        assert_eq!(buttons(&input), [0; 4]);
        input.set_gamepads([None, pad(0), pad(0), None], true);
        input.set_gamepads([None, pad(0), pad(0x4000), None], true);
        assert_eq!(buttons(&input), [0, 0, 0x4000, 0]);
        // An inactive gamepad publication releases latches too.
        input.set_gamepads([None, pad(0), pad(0), None], false);
        assert_eq!(buttons(&input), [0; 4]);
        input.set_keyboard(keys(0), true);
        input.set_gamepads([None, pad(0), pad(0), None], true);
        // A gamepad assigned during play with B down doesn't toggle it.
        input.set_gamepads([None, pad(0), pad(0), pad(0x4000)], true);
        input.set_toggles(toggles([0, 0, 0, 0x4000]));
        input.set_gamepads([None, pad(0), pad(0), None], true);
        input.set_gamepads([None, pad(0), pad(0), pad(0x4000)], true);
        assert_eq!(buttons(&input), [0; 4]);
        input.set_gamepads([None, pad(0), pad(0), pad(0)], true);
        input.set_gamepads([None, pad(0), pad(0), pad(0x4000)], true);
        assert_eq!(buttons(&input), [0, 0, 0, 0x4000]);
        // A gamepad that goes missing releases its toggles, and reclaiming
        // it during play is an assignment too.
        input.missing_pads = 1 << 3;
        input.set_gamepads([None, pad(0), pad(0), pad(0)], true);
        assert_eq!(buttons(&input), [0; 4]);
        input.missing_pads = 0;
        input.set_gamepads([None, pad(0), pad(0), pad(0x4000)], true);
        assert_eq!(buttons(&input), [0; 4]);
        input.set_gamepads([None, pad(0), pad(0), pad(0)], true);
        input.set_gamepads([None, pad(0), pad(0), pad(0x4000)], true);
        assert_eq!(buttons(&input), [0, 0, 0, 0x4000]);
        input.set_gamepads([None, pad(0), pad(0), pad(0)], true);
        input.missing_pads = 1 << 3;
        input.set_gamepads([None, pad(0), pad(0), pad(0)], true);
        input.missing_pads = 0;
        input.set_gamepads([None, pad(0), pad(0), pad(0x4000)], true);
        assert_eq!(buttons(&input), [0; 4]);
        input.set_toggles(toggles([0x8000, 0, 0x4000, 0]));
        input.set_gamepads([None, pad(0), pad(0), None], true);
        input.set_gamepads([None, pad(0), pad(0x4000), None], true);
        assert_eq!(buttons(&input), [0, 0, 0x4000, 0]);
        // Changing the setting releases them too.
        input.set_toggles(toggles([0x8000, 0, 0x4000, 0x0001]));
        assert_eq!(buttons(&input), [0; 4]);
        assert_eq!(input.toggles().toggles, [0x8000, 0, 0x4000, 0x0001]);
    }

    #[test]
    fn repeat_buttons_follow_the_reads_of_their_own_port() {
        const A: u16 = 0x8000;
        let mut repeats = Repeats::default();
        let pad = Some(ControllerState {
            buttons: A,
            x: 0,
            y: 0,
        });
        let mut time = 0;
        let mut step = |masks, ports| {
            time += 1;
            // Only controller 3 is read all the time.
            let reads = [None, None, Some(GuestTime::from_ticks(time)), None];
            let seen = repeats.apply(masks, reads, ports);
            seen.map(|pad| pad.map(|pad| pad.buttons))
        };
        let held = [None, pad, pad, None];
        for third in [A, A, A, 0] {
            assert_eq!(step([A; 4], held), [None, Some(A), Some(third), None]);
        }
        // A changed setting reaches a held button on the next step.
        assert_eq!(step([0; 4], held), [None, Some(A), Some(A), None]);
        // A controller that goes missing in a gap returns with a press.
        for third in [A, A, A, 0] {
            assert_eq!(step([A; 4], held)[2], Some(third));
        }
        assert_eq!(step([A; 4], [None; 4]), [None; 4]);
        assert_eq!(step([A; 4], held)[2], Some(A));
    }

    fn save_card_game() -> [u8; 32] {
        let digest = "0c8036b2176228e8a9fdfced918799b073c755ab5aa76b93dd056245c1c36fbe";
        std::array::from_fn(|i| u8::from_str_radix(&digest[i * 2..i * 2 + 2], 16).unwrap())
    }

    #[test]
    fn ordinary_pauses_do_not_infer_card_damage_from_live_guest_writes() {
        use pinch64_host::Accessory::ControllerPak;

        let mut output = Output::default();
        let mut session = CartridgeSession::boot_with_controller_pak(
            crate::guest::rom(vec![0x1000_ffff, 0]),
            None,
            LaunchHardware::default(),
            Box::new([0x59; pinch64_core::CONTROLLER_PAK_BYTES]),
        )
        .unwrap();
        assert_eq!(output.card_at_risk(&session, None), CardRisk::None);
        output.save_digest = save_card_game();
        assert_eq!(output.card_at_risk(&session, None), CardRisk::Format(1));
        session.run_field(ControllerState::default());
        output.inspect_progress(&session, None);
        assert_eq!(output.card_risk, CardRisk::None);
        session.reset();
        output.inspect_progress(&session, None);
        assert_eq!(output.card_risk, CardRisk::Format(1));
        for replacement in [
            None,
            Some(ControllerPak(Box::new(
                [0; pinch64_core::CONTROLLER_PAK_BYTES],
            ))),
            Some(ControllerPak(pinch64_host::new_controller_pak(42))),
        ] {
            session.reset_with_accessory(replacement);
            output.inspect_progress(&session, None);
            assert_eq!(output.card_risk, CardRisk::None);
        }
    }

    #[test]
    fn conflicting_note_on_a_valid_numbered_card_requires_review() {
        let mut card = pinch64_host::new_controller_pak(42);
        // One block on page 64, with matching allocation tables.
        for table in [0x100, 0x200] {
            card[table + 0x81] = 1;
            card[table + 1] = card[table + 1].wrapping_sub(2);
        }
        card[0x300..0x30a].copy_from_slice(b"P64EE5\0@\x02\x03");
        card[0x310..0x319].copy_from_slice(&[0x1f, 0x2b, 0x1e, 0x1e, 0x1d, 0x28, 0x28, 0x26, 0x31]);
        assert!(pinch64_host::AutoPak::can_mount_card(
            save_card_game(),
            &card
        ));
        let mut session = CartridgeSession::boot_with_controller_pak(
            crate::guest::rom(vec![0x1000_ffff, 0]),
            None,
            LaunchHardware::default(),
            card,
        )
        .unwrap();
        let mut output = Output {
            save_digest: save_card_game(),
            ..Output::default()
        };
        output.cards[0] = 4;
        assert_eq!(output.card_at_risk(&session, None), CardRisk::Note(1));
        session.run_field(ControllerState::default());
        output.inspect_progress(&session, None);
        assert_eq!(output.card_risk, CardRisk::None);
        output.inspect_progress(&session, Some(0));
        assert_eq!(output.card_risk, CardRisk::Note(1));
        output.inspect_progress(&session, None);
        assert_eq!(output.card_risk, CardRisk::Note(1));
        session
            .change_pak(0, pinch64_host::PakChange::Remove)
            .unwrap();
        output.inspect_progress(&session, None);
        assert_eq!(output.card_risk, CardRisk::None);
    }

    #[test]
    fn newly_inserted_card_warning_survives_other_actions_until_removal() {
        use pinch64_host::PakChange;
        let mut session = CartridgeSession::boot_with_controller_pak(
            crate::guest::rom(vec![0x1000_ffff, 0]),
            None,
            LaunchHardware::default(),
            pinch64_host::new_controller_pak(42),
        )
        .unwrap();
        session.run_field(ControllerState::default());
        assert_ne!(session.machine().observe_cpu().time.ticks(), 0);
        session.change_pak(0, PakChange::Remove).unwrap();
        let damaged = [0x59; pinch64_core::CONTROLLER_PAK_BYTES];
        session
            .change_pak(0, PakChange::InsertController(&damaged))
            .unwrap();
        let mut output = Output::default();
        output.inspect_progress(&session, Some(0));
        assert_eq!(output.card_risk, CardRisk::None); // unrelated image
        output.save_digest = save_card_game();
        output.inspect_progress(&session, Some(1));
        assert_eq!(output.card_risk, CardRisk::None); // unrelated insertion
        output.inspect_progress(&session, Some(0));
        assert_eq!(output.card_risk, CardRisk::Format(1));
        for inserted in [None, Some(1)] {
            output.inspect_progress(&session, inserted);
            assert_eq!(output.card_risk, CardRisk::Format(1));
        }
        session.change_pak(0, PakChange::Remove).unwrap();
        output.inspect_progress(&session, None);
        assert_eq!(output.card_risk, CardRisk::None);
    }

    #[test]
    fn a_card_at_risk_is_still_named_after_going_on() {
        let damaged = [0x59; pinch64_core::CONTROLLER_PAK_BYTES];
        let mut session = CartridgeSession::boot_with_controller_pak(
            crate::guest::rom(vec![0x1000_ffff, 0]),
            None,
            LaunchHardware::default(),
            Box::new(damaged),
        )
        .unwrap();
        let mut output = Output {
            save_digest: save_card_game(),
            ..Output::default()
        };
        let card_risk = output.card_at_risk(&session, None);
        assert_eq!(card_risk, CardRisk::Format(1));
        WentOn {
            result: StateResult::Loaded,
            halted: false,
            undo_load: UndoLoad::Undo,
            card_risk,
        }
        .publish(&mut output);
        session.run_field(ControllerState::default());
        output.inspect_progress(&session, None);
        assert_eq!(output.card_risk, CardRisk::Format(1));
    }

    #[test]
    fn opening_pump_reserves_a_new_pad_before_auto_replaces_a_controller() {
        let exchange = Exchange::default();
        let mut reserved = [true, false, false, false];
        std::thread::scope(|scope| {
            let opening = exchange.observation();
            let worker = scope.spawn(|| exchange.reserve_opening_pads(&mut reserved));
            let mut input = exchange.input.lock().unwrap();
            input.gamepads[1] = Some(ControllerState::default());
            input.missing_pads = 1 << 3;
            drop(input);
            drop(opening);
            worker.join().unwrap();
        });
        assert_eq!(reserved, [true, true, false, true]);
    }

    #[test]
    fn automatic_devices_respect_port_ownership_and_leave_the_menu_pad() {
        use PakChoice::*;
        use PakPreference::{Auto, Manual};
        let plan = |presence, paks, requested, automatic| {
            LaunchPorts::resolve(
                presence,
                0,
                requested,
                0,
                Some(GamePorts {
                    presence: [None; 4],
                    paks,
                }),
                automatic,
            )
        };
        let detect = [Presence::Auto; 4];
        let devices = [Transfer, Mouse, NoPak, Voice];
        let chosen = plan(detect, [None; 4], [Auto; 4], devices);
        assert_eq!(chosen.paks, [NoPak, Mouse, NoPak, Voice]);
        assert!(chosen.presence[0].present(true));
        let mut connected = detect;
        connected[1] = Presence::Connected;
        let manual = plan(
            connected,
            [GamePorts::card_code(2), None, None, Some(0)],
            [Auto; 4],
            devices,
        );
        assert_eq!(manual.assigned[0], Some(2));
        assert_eq!(manual.paks, [Controller, NoPak, NoPak, NoPak]);
        let moved = plan(
            detect,
            [None; 4],
            [Manual(NoPak), Auto, Manual(Mouse), Auto],
            devices,
        );
        assert_eq!(moved.paks, [NoPak, NoPak, Mouse, Voice]);
    }

    #[test]
    fn planned_ports_respect_separate_masks_and_identify_shared_cards() {
        use PakChoice::{Controller, GameCard, NoPak, Rumble};
        use PakPreference::{Auto, Manual};
        use Presence::{Auto as Detect, Connected, Empty};

        let title = GamePorts {
            presence: [Some(Empty), Some(Connected), Some(Connected), None],
            paks: [
                Some(GamePorts::AUTO_PAK),
                GamePorts::card_code(3),
                Some(2),
                None,
            ],
        };
        let plan = LaunchPorts::resolve(
            [Connected, Detect, Empty, Detect],
            0b0101,
            [Manual(NoPak), Auto, Auto, Manual(Controller)],
            0,
            Some(title),
            [GameCard, NoPak, Rumble, NoPak],
        )
        .plans();
        assert_eq!(
            plan,
            [
                PortPlan {
                    presence: Connected,
                    pak: GameCard,
                    card: None
                },
                PortPlan {
                    presence: Connected,
                    pak: Controller,
                    card: Some(4)
                },
                PortPlan {
                    presence: Empty,
                    pak: NoPak,
                    card: None
                },
                PortPlan {
                    presence: Detect,
                    pak: Controller,
                    card: Some(4)
                },
            ]
        );
        // A Pak override alone changes the card without changing presence.
        let next = LaunchPorts::resolve(
            [Detect; 4],
            0,
            [Manual(Controller); 4],
            0b0010,
            Some(title),
            [NoPak; 4],
        )
        .plans();
        assert_eq!(
            next[1],
            PortPlan {
                presence: Connected,
                pak: Controller,
                card: Some(2)
            }
        );
        assert_eq!(
            next[0],
            PortPlan {
                presence: Empty,
                pak: NoPak,
                card: None
            }
        );
    }

    #[test]
    fn save_recommendation_does_not_mount_a_shared_profile_card() {
        let sha256 = save_card_game();
        assert_eq!(
            pinch64_host::AutoPak::for_cartridge(sha256)[0],
            pinch64_host::AutoPak::ControllerSave
        );
        let recommendations = pinch64_host::AutoPak::for_cartridge(sha256);
        assert!(
            recommendations.map(PakChoice::automatic)
                == [
                    PakChoice::GameCard,
                    PakChoice::NoPak,
                    PakChoice::NoPak,
                    PakChoice::NoPak
                ]
        );
        // A game without a save gets its own card too. Nobody has verified
        // that it needs one, so an explicit choice of another Pak is no fault.
        assert!(
            pinch64_host::AutoPak::at_launch(AutoPakGame::default()).map(PakChoice::automatic)
                == recommendations.map(PakChoice::automatic)
        );
        let mut output = Output::default();
        assert_eq!(output.missing_save_card(recommendations), 0);
        output.phase = Phase::Playing;
        assert_eq!(
            output.missing_save_card([pinch64_host::AutoPak::Empty; gamepad::PORTS]),
            0
        );
        assert_eq!(output.missing_save_card(recommendations), 1);
        output.room = Some(RoomView::default());
        assert_eq!(output.missing_save_card(recommendations), 0);
        output.room = None;
        output.installed_paks[0] = PakChoice::Rumble;
        assert_eq!(output.missing_save_card(recommendations), 1);
        output.installed_paks[0] = PakChoice::Controller;
        output.space[0] = Some(PakSpace::Blank);
        assert_eq!(output.missing_save_card(recommendations), 0);
        output.phase = Phase::Paused;
        assert_eq!(output.missing_save_card(recommendations), 1);
        output.space[0] = Some(PakSpace::Unknown);
        assert_eq!(output.missing_save_card(recommendations), 0);
        output.space[0] = None;
        assert_eq!(output.missing_save_card(recommendations), 0);
        output.space[0] = Some(PakSpace::Formatted {
            free_pages: 123,
            free_notes: 16,
        });
        assert_eq!(output.missing_save_card(recommendations), 0);
        output.installed_paks[0] = PakChoice::NoPak;
        assert_eq!(output.missing_save_card(recommendations), 1);
    }

    #[test]
    fn clearing_overrides_preserves_unsaved_options_and_an_unreadable_profile() {
        let mut player = Player::new(|| {}).unwrap();
        // No successfully loaded setup. Saving defaults must stay disabled.
        player.set_expansion_pak(Some(true));
        player.set_pause_on_disconnect(true);
        player.set_presence(2, Presence::Connected);
        player.set_pak(0, PakPreference::Manual(PakChoice::Rumble));
        player.exchange.output.lock().unwrap().pending = Pending::Opening;
        assert!(!player.clear_controller_overrides());
        assert_eq!((player.session_ports, player.session_paks), (4, 1));
        player.exchange.output.lock().unwrap().pending = Pending::None;
        assert!(player.clear_controller_overrides());
        assert_eq!((player.session_ports, player.session_paks), (0, 0));
        assert_eq!(player.presence, [Presence::Auto; 4]);
        assert!(player.requested_paks == [PakPreference::Manual(PakChoice::NoPak); 4]);
        assert!(player.saved_setup.is_none());
        assert!(player.pause_on_disconnect && player.expansion == Some(true));
    }

    #[test]
    fn recent_starts_restore_only_their_own_paks() {
        let _devices = desktop_io_test();
        let mut player = Player::new(|| {}).unwrap();
        let (send, requests) = mpsc::channel();
        let worker = player.requests.replace(send);
        let path = PathBuf::from("cart.zip");
        let mut game = Played::new("one.z64".into(), None);
        game.transfers = Arc::new([
            Some(Transfer::Cartridge {
                path: path.clone(),
                digest: [7; 32],
                clock: false,
            }),
            Some(Transfer::Empty),
            None,
            None,
        ]);
        for mode in [
            RecentStart::Chosen { startup: false },
            RecentStart::Beginning,
            RecentStart::Continue([1; 32]),
        ] {
            assert!(player.open_recent(game.clone(), "profile".into(), mode));
            let Action::Open(request) = requests.try_recv().unwrap() else {
                panic!()
            };
            assert_eq!(request.session_paks, 3);
            assert_eq!(request.game_boys, [Some(path.clone()), None, None, None]);
            assert_eq!(request.remembered, game.transfers);
            assert_eq!(
                request.requested_paks[1],
                PakPreference::Manual(PakChoice::Transfer)
            );
            player.exchange.output.lock().unwrap().pending = Pending::None;
        }
        assert!(player.set_transfer_pak(0, Some("new.gb".into())));
        assert!(player.open_recent(game, "profile".into(), RecentStart::Beginning));
        let Action::Open(request) = requests.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(request.game_boys[0], Some("new.gb".into()));
        player.release_transfer_overrides();
        player.exchange.output.lock().unwrap().pending = Pending::None;
        assert!(player.open("other.z64".into(), "profile".into(), false, false));
        let Action::Open(request) = requests.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(request.session_paks, 0);
        assert_eq!(request.game_boys, [None, None, None, None]);
        player.requests = worker;
    }

    #[test]
    fn a_transfer_pak_overrides_the_next_launch_and_keeps_the_saved_accessory() {
        // `open` prepares desktop input, which initializes SDL on this thread.
        let _devices = desktop_io_test();
        let mut player = Player::new(|| {}).unwrap();
        player.saved_setup = Some(Setup {
            paks: [2, 1, Setup::AUTO_PAK, 0],
            ..Setup::default()
        });
        let (send, requests) = mpsc::channel();
        let worker = player.requests.replace(send);
        let cartridge = PathBuf::from("/games/cart.gb");
        assert!(player.set_transfer_pak(1, Some(cartridge.clone())));
        assert!(player.set_transfer_pak(2, None));
        assert!(!player.set_transfer_pak(4, None));
        // Only `set_transfer_pak` chooses one, and only on Home.
        player.set_pak(0, PakPreference::Manual(PakChoice::Transfer));
        assert_eq!(
            player.requested_paks[0],
            PakPreference::Manual(PakChoice::NoPak)
        );
        player.exchange.output.lock().unwrap().phase = Phase::Paused;
        assert!(!player.set_transfer_pak(0, None));
        player.exchange.output.lock().unwrap().phase = Phase::Home;
        let view = player.observe(false);
        assert_eq!(
            view.requested_game_boys,
            [None, Some(cartridge.clone()), None, None]
        );
        assert_eq!(view.session_paks, 0b0110);
        assert_eq!(
            view.requested_paks[1..3],
            [PakPreference::Manual(PakChoice::Transfer); 2]
        );

        assert!(player.set_mouse(0));
        assert!(!player.set_mouse(3));
        assert!(player.set_voice(3));
        assert!(!player.set_voice(1));
        assert!(player.save_setup(std::path::Path::new("/profile/setup.bin")));
        let Ok(Action::SaveSettings(write)) = requests.try_recv() else {
            panic!("expected a settings write");
        };
        let Change::Defaults { next, .. } = write.change else {
            panic!("expected the profile defaults");
        };
        assert_eq!(next.paks, [2, 1, Setup::AUTO_PAK, 0]);

        player.exchange.output.lock().unwrap().pending = Pending::None;
        let game = PathBuf::from("/games/game.z64");
        assert!(player.open(game, PathBuf::from("/profile"), true, false));
        let Ok(Action::Open(open)) = requests.try_recv() else {
            panic!("expected an open request");
        };
        assert_eq!(open.game_boys, [None, Some(cartridge), None, None]);
        player.exchange.output.lock().unwrap().pending = Pending::None;
        // Another Pak choice replaces the Transfer Pak and its cartridge.
        player.set_pak(1, PakPreference::Manual(PakChoice::Rumble));
        assert_eq!(
            player.observe(false).requested_game_boys,
            [None, None, None, None]
        );
        player.requests = worker;
    }

    #[test]
    fn an_auto_table_update_changes_only_ports_that_resolve_to_auto() {
        // An update ships a different AutoPak table for the same exact
        // image. Stored title and profile choices are unchanged inputs.
        use PakChoice::{Controller, GameCard, NoPak, Rumble};
        use PakPreference::{Auto, Manual};
        let resolve = |saved: [Option<u8>; 4], presence, automatic: [PakChoice; 4]| {
            let saved = GamePorts {
                presence,
                paks: saved,
            };
            let home = [Manual(NoPak), Auto, Auto, Auto];
            let ports =
                LaunchPorts::resolve([Presence::Auto; 4], 0, home, 0, Some(saved), automatic);
            (ports.paks.map(|pak| pak as u32), ports.assigned)
        };
        let codes = |paks: [PakChoice; 4]| paks.map(|pak| pak as u32);
        // Port 1 saved Auto, port 2 explicit Rumble, port 3 profile card 2,
        // port 4 inherits the profile's Auto.
        let saved = [
            Some(GamePorts::AUTO_PAK),
            Some(2),
            GamePorts::card_code(1),
            None,
        ];
        let open = [None; 4];
        let card = [None, None, Some(1), None];
        let (old, new) = ([NoPak; 4], [GameCard, GameCard, GameCard, Rumble]);
        assert_eq!(
            resolve(saved, open, old),
            (codes([NoPak, Rumble, Controller, NoPak]), card)
        );
        assert_eq!(
            resolve(saved, open, new),
            (codes([GameCard, Rumble, Controller, Rumble]), card)
        );

        // An explicitly empty port keeps no Pak under either table.
        let empty = [None, None, None, Some(Presence::Empty)];
        assert_eq!(
            resolve(saved, empty, old),
            (codes([NoPak, Rumble, Controller, NoPak]), card)
        );
        assert_eq!(
            resolve(saved, empty, new),
            (codes([GameCard, Rumble, Controller, NoPak]), card)
        );

        // Returning port 2 to Auto, or clearing it to inherit the profile's
        // Auto, takes the new table. Port 1 cleared inherits explicit No Pak.
        let returned = [
            None,
            Some(GamePorts::AUTO_PAK),
            GamePorts::card_code(1),
            None,
        ];
        assert_eq!(
            resolve(returned, open, new),
            (codes([NoPak, GameCard, Controller, Rumble]), card)
        );
        let cleared = [None, None, GamePorts::card_code(1), None];
        assert_eq!(
            resolve(cleared, open, new),
            (codes([NoPak, GameCard, Controller, Rumble]), card)
        );
    }

    #[test]
    fn presence_preserves_sources_and_reserved_seats() {
        use Presence::{Auto, Connected, Empty};
        let neutral = ControllerState::default();
        let held = ControllerState {
            buttons: 0x4000,
            ..neutral
        };
        let sample = InputSample {
            keyboard: ControllerState {
                buttons: 0x8000,
                ..neutral
            },
            gamepads: [Some(held), None, Some(neutral), Some(held)],
            ..InputSample::default()
        };
        let combined = ControllerState {
            buttons: 0xc000,
            ..neutral
        };
        assert_eq!(
            sample.gameplay([Auto; 4]),
            [Some(combined), None, Some(neutral), Some(held)]
        );
        assert_eq!(
            sample.gameplay([Empty, Connected, Auto, Empty]),
            [None, Some(neutral), Some(neutral), None]
        );
        assert_eq!(
            sample.gameplay([Connected; 4]),
            [Some(combined), Some(neutral), Some(neutral), Some(held)]
        );
        assert_eq!(
            InputSample::default().gameplay([Auto; 4]),
            [Some(neutral), None, None, None]
        );
    }

    fn check_disconnect_pause(io: DesktopIo) -> DesktopIo {
        use Presence::{Auto, Connected, Empty};
        use sdl3::joystick::{JoystickType, VirtualJoystickDescription};

        let mut player = Player::new(|| {}).unwrap();
        let joysticks = io.sdl.joystick().unwrap();
        player.sdl = Some(io);
        // A non-servicing view refresh must not consume an earlier quit.
        let events = player.sdl.as_ref().unwrap().sdl.event().unwrap();
        events.push_event(Event::Quit { timestamp: 0 }).unwrap();
        player.sdl.as_mut().unwrap().pump_events(None, true);
        assert!(!player.observe(false).quit_requested);
        assert!(player.observe(true).quit_requested);
        assert!(!player.observe(true).quit_requested);

        // Multiple quit events within a single pump yield one close request.
        for _ in 0..2 {
            events.push_event(Event::Quit { timestamp: 0 }).unwrap();
        }
        assert!(player.observe(true).quit_requested);
        assert!(!player.observe(true).quit_requested);
        drop(events);
        // Inspect the exact requests at the worker boundary.
        let (send, requests) = mpsc::channel();
        let worker = player.requests.replace(send);
        let attach = || {
            joysticks
                .attach_virtual_joystick(
                    VirtualJoystickDescription::new()
                        .name("Pinch64 disconnect test")
                        .joystick_type(JoystickType::Gamepad)
                        .with_buttons([Button::South]),
                )
                .unwrap()
        };
        for (enabled, first, second, pair, pause) in [
            (false, Auto, Auto, false, false),
            (true, Empty, Auto, false, false),
            (true, Auto, Connected, false, false),
            (true, Auto, Auto, true, false),
            (true, Connected, Empty, true, true),
            (true, Auto, Auto, false, true),
        ] {
            player.exchange.output.lock().unwrap().phase = Phase::Home;
            player.observe(true);
            player.set_pause_on_disconnect(enabled);
            let primary = attach();
            let other = pair.then(attach);
            // The worker publishes resolved ports at open. Leave Home at
            // Auto so using its settings here would give the wrong answer.
            {
                let mut output = player.exchange.output.lock().unwrap();
                output.phase = Phase::Playing;
                output.active_presence = [first, second, Auto, Auto];
            }
            player.set_pause_on_disconnect(!enabled);
            assert_eq!(player.observe(true).pause_on_disconnect, enabled);
            assert!(player.gamepad_name(0).is_some());
            drop(primary);
            {
                let view = player.observe(true);
                assert_eq!(view.missing_gamepads, 1);
                assert_eq!(view.pending == Pending::Pausing, pause);
            }
            assert_eq!(matches!(requests.try_recv(), Ok(Action::Pause)), pause);
            // Simulate a completed resume without reconnecting.
            player.exchange.output.lock().unwrap().pending = Pending::None;
            player.observe(true);
            assert!(requests.try_recv().is_err());
            drop(other);
            player.exchange.output.lock().unwrap().phase = Phase::Home;
            player.observe(true);
        }
        for port in [0, 1] {
            let primary = attach();
            {
                let mut output = player.exchange.observation();
                output.phase = Phase::Playing;
                output.active_presence = [Auto; 4];
                output.installed_paks[port] = PakChoice::Mouse;
            }
            assert!(player.observe(true).pause_on_disconnect);
            drop(primary);
            let view = player.observe(true);
            assert_eq!(view.missing_gamepads, 1);
            assert_eq!(view.pending, Pending::None);
            assert!(requests.try_recv().is_err());
            {
                let mut output = player.exchange.observation();
                output.phase = Phase::Home;
                output.installed_paks[port] = PakChoice::NoPak;
            }
            player.observe(true);
        }
        // In a room too, where nothing is pending.
        player.set_pause_on_disconnect(true);
        let primary = attach();
        {
            let mut output = player.exchange.output.lock().unwrap();
            output.phase = Phase::Playing;
            output.active_presence = [Auto, Empty, Empty, Empty];
            output.room = Some(RoomView::default());
        }
        player.observe(true);
        drop(primary);
        assert_eq!(player.observe(true).pending, Pending::None);
        assert!(matches!(requests.try_recv(), Ok(Action::Pause)));
        {
            let mut output = player.exchange.output.lock().unwrap();
            output.phase = Phase::Home;
            output.room = None;
        }
        player.observe(true);
        // A loss during a quick save pauses as soon as the capture ends.
        player.set_pause_on_disconnect(true);
        let primary = attach();
        {
            let mut output = player.exchange.output.lock().unwrap();
            output.phase = Phase::Playing;
            output.active_presence = [Auto, Auto, Auto, Auto];
        }
        player.observe(true);
        player.exchange.output.lock().unwrap().pending = Pending::CapturingState;
        drop(primary);
        assert_eq!(player.observe(true).pending, Pending::CapturingState);
        assert!(requests.try_recv().is_err());
        player.exchange.output.lock().unwrap().pending = Pending::None;
        assert_eq!(player.observe(true).pending, Pending::Pausing);
        assert!(matches!(requests.try_recv(), Ok(Action::Pause)));
        {
            let mut output = player.exchange.output.lock().unwrap();
            output.pending = Pending::None;
            output.phase = Phase::Home;
        }
        player.observe(true);
        player.set_pause_on_disconnect(false);

        // Home names a gamepad and shows which one tilts its stick, but only
        // while the window has the focus.
        let tilting = joysticks
            .attach_virtual_joystick(
                VirtualJoystickDescription::new()
                    .name("Pinch64 tilt test")
                    .joystick_type(JoystickType::Gamepad)
                    .with_buttons([Button::South])
                    .with_axes([Axis::LeftX, Axis::LeftY]),
            )
            .unwrap();
        let stick = joysticks.open(tilting.id()).unwrap();
        player.set_keys(0, false, true);
        assert_eq!(player.observe(true).moving_gamepad_sticks, 0);
        assert!(player.gamepad_name(0).is_some());
        stick.set_virtual_axis(0, i16::MAX).unwrap();
        assert_eq!(player.observe(true).moving_gamepad_sticks, 1);
        player.set_keys(0, false, false);
        assert_eq!(player.observe(true).moving_gamepad_sticks, 0);
        drop((stick, tilting));
        player.observe(true);
        assert!(player.gamepad_name(0).is_none());

        // A keyboard and one pad can play together without a second
        // physical pad to swap with. Keep reserved seats out of the move.
        let pad = attach();
        let buttons = joysticks.open(pad.id()).unwrap();
        let presence = [Auto, Auto, Empty, Connected];
        // It can move on Home already, but not to a port that Game setup
        // empties, and the next game starts with it there.
        player.set_keys(0, false, true);
        player.observe(true);
        let home = player.sdl.as_ref().unwrap().gamepad_revision;
        player.set_presence(3, Empty);
        assert!(!player.swap_gamepads(0, 3, home, false));
        player.set_presence(3, Auto);
        assert!(!player.swap_gamepads(0, 1, home, true));
        assert!(player.swap_gamepads(0, 1, home, false));
        assert!(!player.swap_gamepads(1, 0, home, false));
        player.exchange.output.lock().unwrap().phase = Phase::Playing;
        player.observe(true);
        assert!(player.gamepad_name(0).is_none());
        assert!(player.gamepad_name(1).is_some());
        player.exchange.output.lock().unwrap().phase = Phase::Home;
        player.observe(true);
        let back = player.sdl.as_ref().unwrap().gamepad_revision;
        assert!(player.swap_gamepads(1, 0, back, false));
        {
            let mut output = player.exchange.output.lock().unwrap();
            output.phase = Phase::Paused;
            output.active_presence = presence;
        }
        player.set_keys(0, false, true);
        player.observe(true);
        let revision = player.sdl.as_ref().unwrap().gamepad_revision;
        assert!(!player.swap_gamepads(0, 2, revision, false));
        assert!(!player.swap_gamepads(0, 4, revision, false));
        buttons.set_virtual_button(0, true).unwrap();
        player.observe(true);
        assert!(player.swap_gamepads(0, 1, revision, false));
        assert!(!player.swap_gamepads(1, 0, revision, false));
        assert!(player.gamepad_name(0).is_none());
        assert!(player.gamepad_name(1).is_some());
        player.exchange.output.lock().unwrap().phase = Phase::Playing;
        player.set_keys(0, true, true);
        player.observe(true);
        let sample = || *player.exchange.input.lock().unwrap();
        assert_eq!(sample().gameplay(presence)[1].unwrap().buttons, 0);
        buttons.set_virtual_button(0, false).unwrap();
        player.observe(true);
        buttons.set_virtual_button(0, true).unwrap();
        player.observe(true);
        player.set_keys(1 << 9, true, true); // C maps to the N64 B button.
        let input = *player.exchange.input.lock().unwrap();
        assert_eq!(
            input.gameplay(presence).map(|pad| pad.map(|p| p.buttons)),
            [Some(0x4000), Some(0x8000), None, Some(0)]
        );
        let next = player.sdl.as_ref().unwrap().gamepad_revision;
        assert!(!player.swap_gamepads(1, 0, next, false));
        player.exchange.output.lock().unwrap().phase = Phase::Paused;
        assert!(player.swap_gamepads(1, 0, next, false));
        let other = attach();
        player.observe(true);
        let both = player.sdl.as_ref().unwrap().gamepad_revision;
        assert!(player.swap_gamepads(0, 1, both, false));
        drop(other);
        {
            let view = player.observe(true);
            assert_eq!(view.missing_gamepads, 1);
        }
        let missing = player.sdl.as_ref().unwrap().gamepad_revision;
        assert!(!player.swap_gamepads(1, 0, missing, false));
        assert!(player.swap_gamepads(1, 3, missing, false));
        let moved = player.sdl.as_ref().unwrap().gamepad_revision;
        assert!(!player.swap_gamepads(3, 0, missing, true));
        assert!(!player.swap_gamepads(3, 1, moved, true));
        player.set_keys(0, false, false);
        assert!(!player.swap_gamepads(3, 0, moved, true));
        player.set_keys(0, false, true);
        assert!(player.reconnect_gamepad(Some(0), moved));
        assert!(player.swap_gamepads(3, 0, moved, true));
        let io = player.sdl.as_ref().unwrap();
        assert_eq!(io.missing, 0);
        assert_eq!(io.reconnect_port, None);
        assert!(player.gamepad_name(3).is_none());
        player.exchange.output.lock().unwrap().phase = Phase::Playing;
        player.set_keys(0, true, true);
        let read = |player: &mut Player| {
            player.observe(true);
            player
                .exchange
                .input
                .lock()
                .unwrap()
                .gameplay(presence)
                .map(|pad| pad.map(|p| p.buttons))
        };
        assert_eq!(read(&mut player), [Some(0), None, None, Some(0)]);
        buttons.set_virtual_button(0, false).unwrap();
        read(&mut player);
        buttons.set_virtual_button(0, true).unwrap();
        assert_eq!(read(&mut player), [Some(0x8000), None, None, Some(0)]);
        // The game gets its own buttons while it uses them.
        for (in_use, pressed) in [(true, 0x4000), (false, 0x8000)] {
            player.exchange.output.lock().unwrap().game_buttons = GameButtons {
                readable: true,
                problem: None,
                saved: Some(GameBindings {
                    in_use,
                    map: PadBindings::default().bind(0, 1, 0).unwrap(),
                }),
            };
            assert_eq!(read(&mut player), [Some(pressed), None, None, Some(0)]);
        }
        drop(buttons);
        drop(pad);
        player.exchange.output.lock().unwrap().phase = Phase::Home;
        player.observe(true);
        player.requests = worker;
        player.sdl.take().unwrap()
    }

    fn check_gameplay_stick_range(io: &mut DesktopIo) {
        use sdl3::gamepad::Axis;
        use sdl3::joystick::{JoystickType, VirtualJoystickDescription};

        let joysticks = io.sdl.joystick().unwrap();
        let connections: [_; gamepad::PORTS] = std::array::from_fn(|_| {
            joysticks
                .attach_virtual_joystick(
                    VirtualJoystickDescription::new()
                        // SDL caches a mapping by virtual device identity.
                        // The reconnect fixture uses a different button layout.
                        .name("Pinch64 extended test pad")
                        .joystick_type(JoystickType::Gamepad)
                        .with_buttons([Button::South, Button::East, Button::North, Button::DPadUp])
                        .with_axes([Axis::LeftX, Axis::LeftY, Axis::TriggerRight]),
                )
                .unwrap()
        });
        let pads = connections
            .each_ref()
            .map(|pad| joysticks.open(pad.id()).unwrap());
        let axes = [Axis::LeftX, Axis::LeftY].map(|axis| axis.to_ll().0 as u32);
        let positions = [
            [i16::MAX, 0],
            [0, i16::MAX],
            [i16::MIN, i16::MIN],
            [1000, -1000],
        ];
        for (pad, position) in pads.iter().zip(positions) {
            for (axis, value) in axes.into_iter().zip(position) {
                pad.set_virtual_axis(axis, value).unwrap();
            }
        }
        pads[0].set_virtual_button(0, true).unwrap();
        pads[2].set_virtual_button(0, true).unwrap();

        let state = |x, y, buttons| Some(ControllerState { buttons, x, y });
        let gameplay = |gamepads| {
            InputSample {
                gamepads,
                ..InputSample::default()
            }
            .gameplay([Presence::Auto; 4])
        };
        let (ports, _, _) = io.pump(None, false, None, true);
        assert_eq!(
            ports,
            [
                state(127, 0, 0x8000),
                state(0, -128, 0),
                state(-128, 127, 0x8000),
                state(3, 3, 0),
            ]
        );
        assert_eq!(
            gameplay(ports),
            [
                state(85, 0, 0x8000),
                state(0, -85, 0),
                state(-60, 60, 0x8000),
                state(0, 0, 0),
            ]
        );

        pads[0].set_virtual_axis(0, 20 * 256).unwrap();
        pads[1].set_virtual_axis(1, 0).unwrap();
        pads[1].set_virtual_axis(0, 95 * 256).unwrap();
        let ports = io.pump(None, false, None, true).0;
        assert_eq!(gameplay(ports)[0], state(6, 0, 0x8000));
        assert_eq!(gameplay(ports)[1], state(61, 0, 0));
        let adjusted = InputSample {
            sticks: StickSettings::default()
                .with(0, 24, 127)
                .unwrap()
                .with(1, 12, 95)
                .unwrap(),
            gamepads: ports,
            ..InputSample::default()
        }
        .gameplay([Presence::Auto; 4]);
        assert_eq!(adjusted[0], state(0, 0, 0x8000));
        assert_eq!(adjusted[1], state(85, 0, 0));
        assert_eq!(adjusted[2..], gameplay(ports)[2..]);

        for pad in &pads {
            for axis in axes {
                pad.set_virtual_axis(axis, 0).unwrap();
            }
        }
        assert_eq!(
            gameplay(io.pump(None, false, None, true).0),
            [
                state(0, 0, 0x8000),
                state(0, 0, 0),
                state(0, 0, 0x8000),
                state(0, 0, 0),
            ]
        );

        // Same physical South on seats 1 and 3, but only seat 1 maps it
        // to C-right. East, North and right trigger can fill spare roles.
        let bindings = PadBindings::default()
            .bind(0, 13, 0)
            .unwrap()
            .bind(1, 10, 14)
            .unwrap()
            .bind(2, 11, 15)
            .unwrap()
            .bind(3, 12, 16)
            .unwrap();
        pads[1].set_virtual_button(1, true).unwrap();
        pads[2].set_virtual_button(2, true).unwrap();
        // SDL packs the three selected virtual axes in enumeration order.
        pads[3].set_virtual_axis(2, i16::MAX).unwrap();
        let mut mapped = io.pump(None, false, None, true).0;
        io.map_gamepad(&mut mapped, &bindings);
        assert_eq!(mapped.map(|pad| pad.unwrap().buttons), [1, 8, 0x8004, 2]);
        let mut masked = io.pump(None, true, None, true).0;
        io.map_gamepad(&mut masked, &bindings);
        assert_eq!(masked[0].unwrap().buttons, 0);

        drop(pads);
        drop(connections);
        assert_eq!(io.pump(None, false, None, false).0, [None; gamepad::PORTS]);
    }

    #[test]
    fn a_quick_save_during_play_keeps_the_controls_live() {
        assert!(controls_live(Phase::Playing, Pending::None));
        assert!(controls_live(Phase::Playing, Pending::CapturingState));
        assert!(!controls_live(Phase::Playing, Pending::LoadingState));
        assert!(!controls_live(Phase::Paused, Pending::None));
        assert!(!controls_live(Phase::Paused, Pending::CapturingState));
    }

    #[test]
    fn requesting_a_quick_save_leaves_the_controls_with_the_game() {
        let mut player = Player::new(|| {}).unwrap();
        // Accept requests here instead of in the worker.
        let (send, _requests) = mpsc::channel();
        let worker = player.requests.replace(send);
        player.exchange.output.lock().unwrap().phase = Phase::Playing;
        player.set_keys(1, true, true);
        let keyboard = |player: &Player| player.exchange.input.lock().unwrap().keyboard;
        let held = keyboard(&player);
        assert_ne!(held, ControllerState::default());

        assert!(player.request(Action::CaptureState));
        assert_eq!(keyboard(&player), held);
        // Gamepads reach the game only while its input is active.
        assert!(player.input_active);

        player.exchange.output.lock().unwrap().pending = Pending::None;
        assert!(player.request(Action::Pause));
        assert_eq!(keyboard(&player), ControllerState::default());
        assert!(!player.input_active);
        player.exchange.output.lock().unwrap().phase = Phase::Home;
        player.requests = worker;
    }

    fn check_state_hotkeys(io: &mut DesktopIo) {
        use sdl3::joystick::{JoystickType, VirtualJoystickDescription};

        let joysticks = io.sdl.joystick().unwrap();
        let connection = joysticks
            .attach_virtual_joystick(
                VirtualJoystickDescription::new()
                    .name("Quick state test")
                    .joystick_type(JoystickType::Gamepad)
                    .with_buttons([
                        Button::Back,
                        Button::LeftShoulder,
                        Button::RightShoulder,
                        Button::North,
                        Button::DPadDown,
                        Button::DPadRight,
                    ]),
            )
            .unwrap();
        let pad = joysticks.open(connection.id()).unwrap();
        // Virtual buttons follow SDL's button order, not the list order.
        const Y: u32 = 0;
        const BACK: u32 = 1;
        const LB: u32 = 2;
        const RB: u32 = 3;
        let l = guest_button(Button::LeftShoulder).unwrap();
        let r = guest_button(Button::RightShoulder).unwrap();
        let game = Some(ControllerMenu::Game);
        let bindings = PadBindings::default();
        let play = |io: &mut DesktopIo| {
            let (mut ports, commands, _) = io.pump(game, false, None, true);
            io.map_gamepad(&mut ports, &bindings);
            (ports[0].unwrap().buttons, commands)
        };
        play(io);

        // Back chords leave an already held talk button alone. A saved
        // shortcut takes precedence, and Back never also pauses.
        const DOWN: u32 = 4;
        const RIGHT: u32 = 5;
        io.chords.voice = true;
        pad.set_virtual_button(LB, true).unwrap();
        assert_eq!(play(io), (l, vec![]));
        for (source, command) in [
            (DOWN, MenuCommand::Voice(VoiceAction::Next)),
            (RIGHT, MenuCommand::Voice(VoiceAction::Say)),
            (RIGHT, MenuCommand::QuickSave),
        ] {
            if command == MenuCommand::QuickSave {
                let mut shortcuts = Shortcut::DEFAULTS;
                shortcuts[Shortcut::QuickSave as usize] = 7;
                io.set_shortcuts(shortcuts);
            }
            pad.set_virtual_button(BACK, true).unwrap();
            pad.set_virtual_button(source, true).unwrap();
            assert_eq!(play(io), (l, vec![command]));
            assert_eq!(play(io), (l, vec![]));
            pad.set_virtual_button(BACK, false).unwrap();
            assert_eq!(play(io), (l, vec![]));
            pad.set_virtual_button(source, false).unwrap();
            assert_eq!(play(io), (l, vec![]));
        }
        io.chords.voice = false;
        io.set_shortcuts(Shortcut::DEFAULTS);
        pad.set_virtual_button(LB, false).unwrap();
        assert_eq!(play(io), (0, vec![]));

        // Bumpers alone stay game controls.
        pad.set_virtual_button(RB, true).unwrap();
        assert_eq!(play(io), (r, vec![]));
        pad.set_virtual_button(RB, false).unwrap();
        play(io);

        // Back with the right bumper saves, and the bumper stays out of the
        // game until released, even after Back. Back's release then does
        // not pause.
        pad.set_virtual_button(BACK, true).unwrap();
        play(io);
        pad.set_virtual_button(RB, true).unwrap();
        assert_eq!(play(io), (0, vec![MenuCommand::QuickSave]));
        pad.set_virtual_button(BACK, false).unwrap();
        assert_eq!(play(io), (0, vec![]));
        pad.set_virtual_button(RB, false).unwrap();
        play(io);
        pad.set_virtual_button(RB, true).unwrap();
        assert_eq!(play(io), (r, vec![]));
        pad.set_virtual_button(RB, false).unwrap();
        play(io);

        // Back with the left bumper loads.
        pad.set_virtual_button(BACK, true).unwrap();
        play(io);
        pad.set_virtual_button(LB, true).unwrap();
        assert_eq!(play(io), (0, vec![MenuCommand::QuickLoad]));
        pad.set_virtual_button(LB, false).unwrap();
        pad.set_virtual_button(BACK, false).unwrap();
        assert_eq!(play(io), (0, vec![]));

        // Back with the top face button (Y) takes a screenshot, and Y stays out
        // of the game until released.
        // Y has no default control, so bind it to Z (source 15, Z's slot).
        let y_bound = PadBindings::default().bind(0, 2, 15).unwrap();
        let play_y = |io: &mut DesktopIo| {
            let (mut ports, commands, _) = io.pump(game, false, None, true);
            io.map_gamepad(&mut ports, &y_bound);
            (ports[0].unwrap().buttons & 0x2000, commands)
        };
        pad.set_virtual_button(BACK, true).unwrap();
        play_y(io);
        pad.set_virtual_button(Y, true).unwrap();
        assert_eq!(play_y(io), (0, vec![MenuCommand::Screenshot]));
        pad.set_virtual_button(BACK, false).unwrap();
        assert_eq!(play_y(io), (0, vec![]));
        pad.set_virtual_button(Y, false).unwrap();
        play_y(io);
        pad.set_virtual_button(Y, true).unwrap();
        assert_eq!(play_y(io), (0x2000, vec![]));
        pad.set_virtual_button(Y, false).unwrap();
        play_y(io);

        // A bumper already held when Back goes down stays in the game, and
        // Back still pauses on release.
        pad.set_virtual_button(LB, true).unwrap();
        play(io);
        pad.set_virtual_button(BACK, true).unwrap();
        assert_eq!(play(io), (l, vec![]));
        pad.set_virtual_button(BACK, false).unwrap();
        assert_eq!(play(io), (l, vec![MenuCommand::TogglePause]));
        pad.set_virtual_button(LB, false).unwrap();
        play(io);

        // Rebound shortcuts follow their sources: the top face button saves,
        // the right bumper takes a screenshot and the left bumper holds
        // fast-forward until released.
        io.set_shortcuts([8, 2, 15, 16, 9, 14, 1, 6, 4, 255]);
        pad.set_virtual_button(BACK, true).unwrap();
        play(io);
        pad.set_virtual_button(Y, true).unwrap();
        assert_eq!(play(io), (0, vec![MenuCommand::QuickSave]));
        pad.set_virtual_button(RB, true).unwrap();
        assert_eq!(play(io), (0, vec![MenuCommand::Screenshot]));
        pad.set_virtual_button(LB, true).unwrap();
        assert_eq!(play(io), (0, vec![]));
        assert!(io.pad_holds().fast);
        pad.set_virtual_button(LB, false).unwrap();
        assert_eq!(play(io), (0, vec![]));
        assert_eq!(io.pad_holds(), PadHolds::default());
        pad.set_virtual_button(Y, false).unwrap();
        pad.set_virtual_button(RB, false).unwrap();
        pad.set_virtual_button(BACK, false).unwrap();
        assert_eq!(play(io), (0, vec![]));
        // The left bumper is a game control again once released.
        pad.set_virtual_button(LB, true).unwrap();
        assert_eq!(play(io), (l, vec![]));
        pad.set_virtual_button(LB, false).unwrap();
        play(io);

        // The GameShark button is held like a speed, here on the top face
        // button, and lets go with its own button or with Back.
        io.set_shortcuts([16, 2, 9, 8, 14, 15, 1, 6, 4, 255]);
        let gameshark = PadHolds {
            gameshark: true,
            ..PadHolds::default()
        };
        for first in [Y, BACK] {
            pad.set_virtual_button(BACK, true).unwrap();
            play(io);
            pad.set_virtual_button(Y, true).unwrap();
            for _ in 0..2 {
                assert_eq!(play_y(io), (0, vec![]));
                assert_eq!(io.pad_holds(), gameshark);
            }
            pad.set_virtual_button(first, false).unwrap();
            assert_eq!(play_y(io), (0, vec![]));
            assert_eq!(io.pad_holds(), PadHolds::default());
            pad.set_virtual_button(Y, false).unwrap();
            pad.set_virtual_button(BACK, false).unwrap();
            assert_eq!(play(io), (0, vec![]));
        }
        // So is rewind, here on the same button.
        io.set_shortcuts([16, 2, 9, 8, 14, 6, 1, 15, 4, 255]);
        pad.set_virtual_button(BACK, true).unwrap();
        play(io);
        for held in [true, false] {
            pad.set_virtual_button(Y, held).unwrap();
            assert_eq!(play_y(io), (0, vec![]));
            let rewind = PadHolds {
                rewind: held,
                ..PadHolds::default()
            };
            assert_eq!(io.pad_holds(), rewind);
        }
        pad.set_virtual_button(BACK, false).unwrap();
        assert_eq!(play(io), (0, vec![]));
        // The state slot, previous game and frame advance shortcuts give their command
        // once for each press.
        for (shortcuts, command) in [
            ([16, 2, 9, 8, 14, 1, 4, 6, 5, 15], MenuCommand::FrameAdvance),
            ([16, 2, 9, 8, 14, 1, 15, 6, 4, 255], MenuCommand::NextSlot),
            (
                [16, 2, 9, 8, 14, 1, 4, 6, 15, 255],
                MenuCommand::PreviousGame,
            ),
        ] {
            io.set_shortcuts(shortcuts);
            pad.set_virtual_button(BACK, true).unwrap();
            play(io);
            for _ in 0..2 {
                pad.set_virtual_button(Y, true).unwrap();
                assert_eq!(play_y(io), (0, vec![command]));
                assert_eq!(play_y(io), (0, vec![]));
                pad.set_virtual_button(Y, false).unwrap();
                assert_eq!(play_y(io), (0, vec![]));
            }
            pad.set_virtual_button(BACK, false).unwrap();
            assert_eq!(play(io), (0, vec![]));
        }
        io.set_shortcuts(Shortcut::DEFAULTS);

        // A shortcut's button stays out of the game when its gamepad moves
        // to another port, and the gamepad taking its place is not masked.
        let partner = joysticks
            .attach_virtual_joystick(
                VirtualJoystickDescription::new()
                    .name("Swap partner pad")
                    .joystick_type(JoystickType::Gamepad)
                    .with_buttons([Button::LeftShoulder]),
            )
            .unwrap();
        let other = joysticks.open(partner.id()).unwrap();
        let ports = |io: &mut DesktopIo| {
            let (mut ports, commands, _) = io.pump(game, false, None, true);
            io.map_gamepad(&mut ports, &bindings);
            assert!(commands.is_empty());
            [0, 1].map(|port| ports[port].map(|state| state.buttons))
        };
        assert_eq!(ports(io), [Some(0), Some(0)]);
        pad.set_virtual_button(BACK, true).unwrap();
        play(io);
        pad.set_virtual_button(LB, true).unwrap();
        assert_eq!(play(io), (0, vec![MenuCommand::QuickLoad]));
        pad.set_virtual_button(BACK, false).unwrap();
        other.set_virtual_button(0, true).unwrap();
        assert_eq!(ports(io), [Some(0), Some(l)]);
        assert!(io.move_pad(0, 1, false));
        assert_eq!(ports(io), [Some(l), Some(0)]);
        pad.set_virtual_button(LB, false).unwrap();
        ports(io);
        pad.set_virtual_button(LB, true).unwrap();
        assert_eq!(ports(io), [Some(l), Some(l)]);
        pad.set_virtual_button(LB, false).unwrap();
        other.set_virtual_button(0, false).unwrap();
        assert!(io.move_pad(0, 1, false));
        assert_eq!(ports(io), [Some(0), Some(0)]);
        drop(other);
        drop(partner);
        drop(pad);
        drop(connection);
        io.pump(None, false, None, false);
    }

    fn check_home_activate(io: &mut DesktopIo) {
        use sdl3::joystick::{JoystickType, VirtualJoystickDescription};

        let joysticks = io.sdl.joystick().unwrap();
        let attach = |name| {
            let connection = joysticks
                .attach_virtual_joystick(
                    // SDL keys virtual pad mappings on the first bytes of
                    // the name, so the two names differ at once.
                    VirtualJoystickDescription::new()
                        .name(name)
                        .joystick_type(JoystickType::Gamepad)
                        .with_buttons([Button::South]),
                )
                .unwrap();
            let pad = joysticks.open(connection.id()).unwrap();
            (connection, pad)
        };
        const SOUTH: u32 = 0;
        let press = |io: &mut DesktopIo, pad: &sdl3::joystick::Joystick, menu| {
            pad.set_virtual_button(SOUTH, true).unwrap();
            let commands = io.pump(menu, false, None, false).1;
            pad.set_virtual_button(SOUTH, false).unwrap();
            io.pump(menu, false, None, false);
            commands
        };
        let (first_connection, first) = attach("Home leave first");
        io.pump(None, false, None, false);
        let (second_connection, second) = attach("Second home leave");
        io.pump(None, false, None, false);
        // No menu, no command.
        assert_eq!(press(io, &first, None), vec![]);
        let home = Some(ControllerMenu::Home);
        io.pump(home, false, None, false);
        assert_eq!(press(io, &first, home), vec![MenuCommand::Activate]);
        // The press that starts a game on Home stays out of it, however
        // fast it opens. The next one is the game's.
        let button = |io: &mut DesktopIo, down, menu, reserve| {
            first.set_virtual_button(SOUTH, down).unwrap();
            let (ports, commands, _) = io.pump(menu, reserve, None, false);
            (ports[0].unwrap().buttons, commands)
        };
        let moves = Some(ControllerMenu::Pause);
        let game = Some(ControllerMenu::Game);
        assert_eq!(
            button(io, true, moves, true),
            (0, vec![MenuCommand::Activate])
        );
        assert_eq!(button(io, true, None, false), (0, vec![]));
        assert_eq!(button(io, true, game, false), (0, vec![]));
        assert_eq!(button(io, false, game, false), (0, vec![]));
        let south = guest_button(Button::South).unwrap();
        assert_eq!(button(io, true, game, false), (south, vec![]));
        button(io, false, game, false);
        // The gamepad left on controller 2 can leave too.
        drop(first);
        drop(first_connection);
        io.pump(home, false, None, false);
        assert_eq!(press(io, &second, home), vec![MenuCommand::Activate]);
        drop(second);
        drop(second_connection);
        io.pump(None, false, None, false);
    }

    fn check_unknown_controller(io: &mut DesktopIo) {
        use sdl3::joystick::{JoystickType, VirtualJoystickDescription};

        let names = |io: &DesktopIo| -> Vec<String> {
            io.unknown.iter().map(|(_, name)| name.clone()).collect()
        };
        assert_eq!(names(io), Vec::<String>::new());
        let joysticks = io.sdl.joystick().unwrap();
        let attach = |name, kind| {
            joysticks
                .attach_virtual_joystick(
                    VirtualJoystickDescription::new()
                        .name(name)
                        .joystick_type(kind)
                        .with_buttons([Button::South]),
                )
                .unwrap()
        };
        let revision = io.gamepad_revision;
        let adapter = attach("Plain adapter", JoystickType::Unknown);
        io.pump(None, false, None, false);
        assert_eq!(names(io), ["Plain adapter"]);
        // It takes no port, and nothing about the ports has changed.
        assert_eq!(io.gamepad_revision, revision);
        assert!(io.gamepads.as_ref().unwrap().pad(0).is_none());

        // A gamepad that SDL knows is never listed.
        let pad = attach("Known gamepad", JoystickType::Gamepad);
        io.pump(None, false, None, false);
        assert_eq!(names(io), ["Plain adapter"]);
        assert!(io.gamepads.as_ref().unwrap().pad(0).is_some());

        // A layout learned while it is connected makes it a gamepad.
        let late = attach("Late adapter", JoystickType::Unknown);
        io.pump(None, false, None, false);
        assert_eq!(names(io), ["Plain adapter", "Late adapter"]);
        let guid = joysticks.open(late.id()).unwrap().guid().string();
        let mapping = format!("{guid},Late adapter,a:b0,");
        io.sdl.gamepad().unwrap().add_mapping(&mapping).unwrap();
        io.pump(None, false, None, false);
        assert_eq!(names(io), ["Plain adapter"]);
        assert!(io.gamepads.as_ref().unwrap().pad(1).is_some());
        drop(late);
        io.pump(None, false, None, false);

        let revision = io.gamepad_revision;
        drop(adapter);
        io.pump(None, false, None, false);
        assert_eq!(names(io), Vec::<String>::new());
        assert_eq!(io.gamepad_revision, revision);
        drop(pad);
        io.pump(None, false, None, false);
    }

    fn check_controller_setup(io: &mut DesktopIo) {
        use pinch64_sdl::layouts::{Control, Heard};
        use sdl3::joystick::{JoystickType, VirtualJoystickDescription};

        let joysticks = io.sdl.joystick().unwrap();
        let attach = || {
            joysticks
                .attach_virtual_joystick(
                    VirtualJoystickDescription::new()
                        .name("Set up by hand")
                        .joystick_type(JoystickType::Unknown)
                        .with_buttons([Button::South, Button::East, Button::Back]),
                )
                .unwrap()
        };
        let pump = |io: &mut DesktopIo| io.pump(Some(ControllerMenu::Home), false, None, false);
        let connection = attach();
        let raw = joysticks.open(connection.id()).unwrap();
        pump(io);
        let id = io.unknown[0].0;
        let begin = |io: &mut DesktopIo| {
            io.setup = controller_setup::Setup::open(&io.sdl, id, Path::new(""));
            assert!(io.setup.is_some());
            pump(io);
        };
        // Both edges can wait in one drain.
        let press = |io: &mut DesktopIo, button| {
            for down in [true, false] {
                raw.set_virtual_button(button, down).unwrap();
                joysticks.update();
            }
            assert_eq!(pump(io).1, []);
        };
        // Give A and B, and skip the rest.
        let give = |io: &mut DesktopIo, a, b| {
            press(io, a);
            press(io, a);
            let setup = io.setup.as_ref().unwrap();
            assert_eq!(setup.heard(), Heard::Used(Control::A));
            press(io, b);
            let setup = io.setup.as_mut().unwrap();
            while setup.skip() {}
            let layout = setup.finish().unwrap();
            io.setup = None;
            io.learn([layout].iter());
            pump(io);
        };
        let held = |io: &mut DesktopIo, button| {
            raw.set_virtual_button(button, true).unwrap();
            let buttons = pump(io).0[0].unwrap().buttons;
            raw.set_virtual_button(button, false).unwrap();
            pump(io);
            buttons
        };
        begin(io);
        assert!(!io.sets_up_a_port());
        give(io, 1, 0);
        assert!(io.unknown.is_empty());
        assert_eq!(io.gamepads.as_ref().unwrap().port_of(id), Some(0));
        assert_eq!([held(io, 0), held(io, 1)], [0x4000, 0x8000]);

        // A mistake is corrected in place. Its buttons don't move through
        // Home meanwhile, which `press` checks.
        begin(io);
        assert!(io.sets_up_a_port());
        give(io, 0, 1);
        assert_eq!(io.gamepads.as_ref().unwrap().port_of(id), Some(0));
        assert_eq!([held(io, 0), held(io, 1)], [0x8000, 0x4000]);

        // An axis can tell where it rests only after the setup began. SDL's
        // word for it counts, so the whole travel of this trigger is used.
        let trigger = joysticks
            .attach_virtual_joystick(
                VirtualJoystickDescription::new()
                    .name("Late to tell its rest")
                    .joystick_type(JoystickType::Unknown)
                    .with_axes([sdl3::gamepad::Axis::LeftX]),
            )
            .unwrap();
        pump(io);
        io.setup = controller_setup::Setup::open(&io.sdl, trigger.id(), Path::new(""));
        pump(io);
        let pull = joysticks.open(trigger.id()).unwrap();
        for value in [i16::MIN, i16::MAX, i16::MIN] {
            pull.set_virtual_axis(0, value).unwrap();
            joysticks.update();
        }
        pump(io);
        let setup = io.setup.as_mut().unwrap();
        assert_eq!(setup.control(), Some(Control::B));
        while setup.skip() {}
        let mapping = setup.finish().unwrap().mapping();
        assert!(mapping.contains(",*,a:a0,"), "{mapping}");
        io.setup = None;
        drop(pull);
        drop(trigger);
        pump(io);

        // SDL takes two axes to rest at the center, and doesn't correct an
        // end that they report until their first motion.
        let stick = joysticks
            .attach_virtual_joystick(
                VirtualJoystickDescription::new()
                    .name("Only a stick")
                    .joystick_type(JoystickType::Unknown)
                    .with_buttons([Button::South])
                    .with_axes([sdl3::gamepad::Axis::LeftX, sdl3::gamepad::Axis::LeftY]),
            )
            .unwrap();
        pump(io);
        io.setup = controller_setup::Setup::open(&io.sdl, stick.id(), Path::new(""));
        let raw_stick = joysticks.open(stick.id()).unwrap();
        let both = |x, y| {
            raw_stick.set_virtual_axis(0, x).unwrap();
            raw_stick.set_virtual_axis(1, y).unwrap();
            joysticks.update();
        };
        both(i16::MIN, i16::MIN);
        pump(io);
        both(-32000, -32000);
        pump(io);
        let control = |io: &DesktopIo| io.setup.as_ref().unwrap().control();
        // The first button brings the real center with it.
        raw_stick.set_virtual_button(0, true).unwrap();
        both(128, 128);
        raw_stick.set_virtual_button(0, false).unwrap();
        joysticks.update();
        pump(io);
        assert_eq!(control(io), Some(Control::B));
        while control(io) != Some(Control::StickRight) {
            io.setup.as_mut().unwrap().skip();
        }
        both(i16::MAX, 128);
        both(128, 128);
        both(128, i16::MIN);
        both(128, 128);
        pump(io);
        assert_eq!(control(io), Some(Control::Back));
        let setup = io.setup.as_mut().unwrap();
        while setup.skip() {}
        let mapping = setup.finish().unwrap().mapping();
        assert!(mapping.contains(",*,a:b0,leftx:a0,lefty:a1,"), "{mapping}");
        io.setup = None;
        drop(raw_stick);
        drop(stick);
        pump(io);

        begin(io);
        drop(raw);
        drop(connection);
        pump(io);
        assert!(io.setup.is_none(), "the controller is gone");
        // The same kind is known from now on.
        let again = attach();
        pump(io);
        assert!(io.unknown.is_empty());
        assert!(io.gamepads.as_ref().unwrap().pad(0).is_some());
        drop(again);
        pump(io);
    }

    /// The service writes the layout, uses it, and has it after a restart.
    fn check_setup_is_kept(io: DesktopIo) -> DesktopIo {
        use pinch64_sdl::layouts::Control;
        use sdl3::joystick::{JoystickType, VirtualJoystickDescription};

        let profile =
            std::env::temp_dir().join(format!("pinch64-controller-setup-{}", std::process::id()));
        assert!(!profile.exists());
        let joysticks = io.sdl.joystick().unwrap();
        // Another name makes it another kind than the one above.
        let connection = joysticks
            .attach_virtual_joystick(
                VirtualJoystickDescription::new()
                    .name("Kept by the profile")
                    .joystick_type(JoystickType::Unknown)
                    .with_buttons([Button::South, Button::East]),
            )
            .unwrap();
        let raw = joysticks.open(connection.id()).unwrap();
        let (mut player, settings) = Player::connect(&profile, || {}).unwrap();
        assert!(settings.layouts);
        player.sdl = Some(io);
        let service = |player: &mut Player| {
            player
                .sdl
                .as_mut()
                .unwrap()
                .pump(Some(ControllerMenu::Home), false, None, false);
        };
        service(&mut player);
        assert!(!player.set_up_controller(&profile, 1));
        assert!(player.set_up_controller(&profile, 0));
        // Nothing learned leaves nothing to save.
        assert!(!player.setup_learned());
        player.cancel_setup();
        assert_eq!(player.controller_setup(), None);

        assert!(player.set_up_controller(&profile, 0));
        service(&mut player);
        for down in [true, false] {
            raw.set_virtual_button(1, down).unwrap();
            joysticks.update();
            service(&mut player);
            let step = player.controller_setup().unwrap();
            assert_eq!(step.name, "Kept by the profile");
            assert_eq!(step.held, down);
            let asked = if down { Control::A } else { Control::B };
            assert_eq!(step.control, Some(asked));
        }
        while player.controller_setup().unwrap().control.is_some() {
            player.skip_control();
        }
        assert!(player.setup_learned());
        assert!(player.finish_setup());
        let deadline = Instant::now() + Duration::from_secs(10);
        while player.observe(false).edit_result.is_none() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        service(&mut player);
        assert!(player.was_set_up(0));
        assert!(player.set_up_again(&profile, 0));
        player.cancel_setup();
        let io = player.sdl.take().unwrap();
        player.finish().unwrap();

        let (player, settings) = Player::connect(&profile, || {}).unwrap();
        assert!(settings.layouts);
        let old = player.layouts.clone();
        assert_eq!(old.iter().count(), 1);
        player.finish().unwrap();

        // A game that opens before Home looked for gamepads has it too. SDL
        // knows the one above by now, so this takes another.
        let other = joysticks
            .attach_virtual_joystick(
                VirtualJoystickDescription::new()
                    .name("Only in the profile")
                    .joystick_type(JoystickType::Unknown)
                    .with_buttons([Button::South, Button::East]),
            )
            .unwrap();
        let mut capture = pinch64_sdl::layouts::Capture::new(Vec::new());
        for down in [true, false] {
            capture.hear(pinch64_sdl::layouts::Input::Button(0, down));
        }
        while capture.control().is_some() {
            capture.skip();
        }
        let guid = joysticks.open(other.id()).unwrap().guid().raw().data;
        old.with(capture.finish(guid).unwrap())
            .save(&profile, &old)
            .unwrap();
        drop(io);
        let (mut player, _) = Player::connect(&profile, || {}).unwrap();
        let (send, requests) = std::sync::mpsc::channel();
        let worker = player.requests.replace(send);
        assert!(player.open(PathBuf::from("game.z64"), profile.clone(), false, false));
        assert!(matches!(requests.try_recv(), Ok(Action::Open(_))));
        let io = player.sdl.take().unwrap();
        let port = |id| io.gamepads.as_ref().unwrap().port_of(id);
        assert!(port(connection.id()).is_some());
        assert!(
            port(other.id()).is_some(),
            "the launch didn't use the profile"
        );
        player.requests = worker;
        drop(other);
        drop(player);

        std::fs::write(profile.join("controllers.bin"), b"damaged").unwrap();
        let (player, settings) = Player::connect(&profile, || {}).unwrap();
        assert!(!settings.layouts);
        player.finish().unwrap();
        std::fs::remove_dir_all(profile).unwrap();
        drop(raw);
        drop(connection);
        let mut io = io;
        io.pump(Some(ControllerMenu::Home), false, None, false);
        io
    }

    fn check_menu_repeat(io: &mut DesktopIo) {
        use sdl3::joystick::{JoystickType, VirtualJoystickDescription};

        let joysticks = io.sdl.joystick().unwrap();
        let connection = joysticks
            .attach_virtual_joystick(
                VirtualJoystickDescription::new()
                    .name("Held direction test")
                    .joystick_type(JoystickType::Gamepad)
                    .with_buttons([Button::South, Button::DPadDown]),
            )
            .unwrap();
        let pad = joysticks.open(connection.id()).unwrap();
        const SOUTH: u32 = 0;
        const DOWN: u32 = 1;
        let menu = Some(ControllerMenu::Pause);
        io.pump(menu, true, None, false);
        pad.set_virtual_button(DOWN, true).unwrap();
        let down = vec![MenuCommand::ScrollDown];
        assert_eq!(io.pump(menu, true, None, false).1, down);
        // As if the button had been held long enough.
        let hold = |io: &mut DesktopIo| io.menu_repeat.as_mut().unwrap().due = Instant::now();
        hold(io);
        assert_eq!(io.pump(menu, true, None, false).1, down);
        // Another menu doesn't go on with it.
        hold(io);
        assert_eq!(io.pump(None, true, None, false).1, []);
        assert!(io.menu_repeat.is_none());
        assert_eq!(io.pump(menu, true, None, false).1, []);
        // Nor does a released button.
        pad.set_virtual_button(DOWN, false).unwrap();
        io.pump(menu, true, None, false);
        pad.set_virtual_button(DOWN, true).unwrap();
        assert_eq!(io.pump(menu, true, None, false).1, down);
        hold(io);
        pad.set_virtual_button(DOWN, false).unwrap();
        assert_eq!(io.pump(menu, true, None, false).1, []);
        assert!(io.menu_repeat.is_none());
        // Choosing something ends it, also with the direction still held.
        pad.set_virtual_button(DOWN, true).unwrap();
        io.pump(menu, true, None, false);
        pad.set_virtual_button(SOUTH, true).unwrap();
        let commands = io.pump(menu, true, None, false).1;
        assert_eq!(commands, [MenuCommand::Activate]);
        assert!(io.menu_repeat.is_none());
        // So does unplugging the gamepad.
        pad.set_virtual_button(DOWN, false).unwrap();
        io.pump(menu, true, None, false);
        pad.set_virtual_button(DOWN, true).unwrap();
        io.pump(menu, true, None, false);
        hold(io);
        drop(pad);
        drop(connection);
        assert_eq!(io.pump(menu, true, None, false).1, []);
        assert!(io.menu_repeat.is_none());
    }

    fn check_speed_hotkeys(io: &mut DesktopIo) {
        use sdl3::joystick::{JoystickType, VirtualJoystickDescription};

        let joysticks = io.sdl.joystick().unwrap();
        let connection = joysticks
            .attach_virtual_joystick(
                // SDL keys virtual pad mappings on the first few bytes of
                // the name, so this name must not start as another check's.
                VirtualJoystickDescription::new()
                    .name("Speed hotkey test")
                    .joystick_type(JoystickType::Gamepad)
                    .with_buttons([Button::Back])
                    .with_axes([Axis::TriggerLeft, Axis::TriggerRight]),
            )
            .unwrap();
        let pad = joysticks.open(connection.id()).unwrap();
        // SDL packs the selected virtual buttons and axes in order.
        const BACK: u32 = 0;
        const LEFT: u32 = 0;
        const RIGHT: u32 = 1;
        let game = Some(ControllerMenu::Game);
        let fast = PadHolds {
            fast: true,
            ..PadHolds::default()
        };
        let slow = PadHolds {
            slow: true,
            ..PadHolds::default()
        };
        // The right trigger also drives a remapped C right here.
        let bindings = PadBindings::default().bind(0, 13, 16).unwrap();
        let play = |io: &mut DesktopIo| {
            let (mut ports, commands, _) = io.pump(game, false, None, true);
            io.map_gamepad(&mut ports, &bindings);
            (ports[0].unwrap().buttons, commands, io.pad_holds())
        };
        play(io);

        // Triggers alone stay game controls.
        pad.set_virtual_axis(LEFT, i16::MAX).unwrap();
        pad.set_virtual_axis(RIGHT, i16::MAX).unwrap();
        assert_eq!(play(io), (0x2001, vec![], PadHolds::default()));
        pad.set_virtual_axis(LEFT, i16::MIN).unwrap();
        pad.set_virtual_axis(RIGHT, i16::MIN).unwrap();
        play(io);

        // Back with a trigger changes speed and hides that trigger from the
        // game. Releasing Back afterwards does not pause.
        pad.set_virtual_button(BACK, true).unwrap();
        assert_eq!(play(io), (0, vec![], PadHolds::default()));
        pad.set_virtual_axis(RIGHT, i16::MAX).unwrap();
        assert_eq!(play(io), (0, vec![], fast));
        pad.set_virtual_axis(RIGHT, i16::MIN).unwrap();
        pad.set_virtual_button(BACK, false).unwrap();
        assert_eq!(play(io), (0, vec![], PadHolds::default()));

        // A trigger pressed just after Back, with both events in one drain,
        // still counts. SDL's live state is ahead of the queued Back press.
        pad.set_virtual_button(BACK, true).unwrap();
        io.events.pump_events();
        pad.set_virtual_axis(RIGHT, i16::MAX).unwrap();
        assert_eq!(play(io), (0, vec![], fast));
        // A speed trigger stays out of the game until it is released, even
        // after Back.
        pad.set_virtual_button(BACK, false).unwrap();
        assert_eq!(play(io), (0, vec![], PadHolds::default()));
        pad.set_virtual_axis(RIGHT, i16::MIN).unwrap();
        play(io);
        pad.set_virtual_axis(RIGHT, i16::MAX).unwrap();
        assert_eq!(play(io), (1, vec![], PadHolds::default()));
        pad.set_virtual_axis(RIGHT, i16::MIN).unwrap();
        play(io);

        // A trigger already held when Back goes down, such as Z, stays a
        // game control, and releasing Back still pauses.
        pad.set_virtual_axis(LEFT, i16::MAX).unwrap();
        play(io);
        pad.set_virtual_button(BACK, true).unwrap();
        assert_eq!(play(io), (0x2000, vec![], PadHolds::default()));
        pad.set_virtual_button(BACK, false).unwrap();
        assert_eq!(
            play(io),
            (0x2000, vec![MenuCommand::TogglePause], PadHolds::default())
        );
        // Pressed again while Back is held, it changes speed.
        pad.set_virtual_button(BACK, true).unwrap();
        pad.set_virtual_axis(LEFT, i16::MIN).unwrap();
        play(io);
        pad.set_virtual_axis(LEFT, i16::MAX).unwrap();
        assert_eq!(play(io), (0, vec![], slow));
        pad.set_virtual_button(BACK, false).unwrap();
        pad.set_virtual_axis(LEFT, i16::MIN).unwrap();
        assert_eq!(play(io), (0, vec![], PadHolds::default()));

        // Rebound to commands and to the other trigger, triggers act once
        // per press: a held trigger that moves does not repeat, and one
        // held before Back, even if it moves, stays a game control.
        io.set_shortcuts([2, 9, 16, 8, 15, 14, 1, 6, 4, 255]);
        pad.set_virtual_button(BACK, true).unwrap();
        play(io);
        pad.set_virtual_axis(RIGHT, i16::MAX).unwrap();
        assert_eq!(
            play(io),
            (0, vec![MenuCommand::QuickSave], PadHolds::default())
        );
        pad.set_virtual_axis(RIGHT, 0x6000).unwrap();
        assert_eq!(play(io), (0, vec![], PadHolds::default()));
        pad.set_virtual_axis(LEFT, i16::MAX).unwrap();
        assert_eq!(play(io), (0, vec![], fast));
        // A change of shortcuts ends the speed, but the trigger stays out of
        // the game until released.
        io.set_shortcuts(Shortcut::DEFAULTS);
        assert_eq!(play(io), (0, vec![], PadHolds::default()));
        pad.set_virtual_axis(LEFT, i16::MIN).unwrap();
        pad.set_virtual_axis(RIGHT, i16::MIN).unwrap();
        pad.set_virtual_button(BACK, false).unwrap();
        assert_eq!(play(io), (0, vec![], PadHolds::default()));
        pad.set_virtual_axis(LEFT, i16::MAX).unwrap();
        play(io);
        pad.set_virtual_button(BACK, true).unwrap();
        play(io);
        pad.set_virtual_axis(LEFT, 0x6000).unwrap();
        assert_eq!(play(io), (0x2000, vec![], PadHolds::default()));
        pad.set_virtual_button(BACK, false).unwrap();
        assert_eq!(
            play(io),
            (0x2000, vec![MenuCommand::TogglePause], PadHolds::default())
        );
        pad.set_virtual_axis(LEFT, i16::MIN).unwrap();
        play(io);

        // Back alone pauses when released.
        pad.set_virtual_button(BACK, true).unwrap();
        assert!(play(io).1.is_empty());
        pad.set_virtual_button(BACK, false).unwrap();
        assert_eq!(play(io).1, [MenuCommand::TogglePause]);

        // Back that resumed from the pause menu does not pause again when
        // it is released in play.
        pad.set_virtual_button(BACK, true).unwrap();
        let pause = Some(ControllerMenu::Pause);
        assert_eq!(
            io.pump(pause, true, None, true).1,
            [MenuCommand::TogglePause]
        );
        pad.set_virtual_button(BACK, false).unwrap();
        assert!(play(io).1.is_empty());

        // A speed trigger moved to another port with its gamepad stays out
        // of the game there until released.
        let partner = joysticks
            .attach_virtual_joystick(
                VirtualJoystickDescription::new()
                    .name("Trigger swap partner")
                    .joystick_type(JoystickType::Gamepad)
                    .with_buttons([Button::South]),
            )
            .unwrap();
        let second = |io: &mut DesktopIo| {
            let (mut ports, _, _) = io.pump(game, false, None, true);
            io.map_gamepad(&mut ports, &bindings);
            ports[1].unwrap().buttons
        };
        second(io);
        pad.set_virtual_button(BACK, true).unwrap();
        play(io);
        pad.set_virtual_axis(LEFT, i16::MAX).unwrap();
        assert_eq!(play(io), (0, vec![], slow));
        pad.set_virtual_button(BACK, false).unwrap();
        play(io);
        assert!(io.move_pad(0, 1, false));
        assert_eq!(second(io), 0);
        pad.set_virtual_axis(LEFT, i16::MIN).unwrap();
        second(io);
        pad.set_virtual_axis(LEFT, i16::MAX).unwrap();
        assert_eq!(second(io), 0x2000);
        pad.set_virtual_axis(LEFT, i16::MIN).unwrap();
        second(io);
        assert!(io.move_pad(0, 1, false));
        drop(partner);
        play(io);

        // Removing the pad mid-chord forgets it, so the next primary's
        // Back release cannot pause.
        pad.set_virtual_button(BACK, true).unwrap();
        play(io);
        pad.set_virtual_axis(RIGHT, i16::MAX).unwrap();
        assert_eq!(play(io).2, fast);
        drop(pad);
        drop(connection);
        io.pump(game, false, None, true);
        assert!(!io.chords.back.armed);
        assert_eq!(io.pad_holds(), PadHolds::default());
        io.pump(None, false, None, false);
    }

    fn check_primary_reconnect(io: &mut DesktopIo) {
        use sdl3::joystick::{JoystickType, VirtualJoystickDescription};

        io.pump(None, false, None, false);
        let joysticks = io.sdl.joystick().unwrap();
        let attach = || {
            joysticks
                .attach_virtual_joystick(
                    VirtualJoystickDescription::new()
                        .name("Pinch64 primary recovery")
                        .joystick_type(JoystickType::Gamepad)
                        .with_buttons([Button::South, Button::Back]),
                )
                .unwrap()
        };
        const SOUTH: u32 = 0;
        const BACK: u32 = 1;
        let first = attach();
        let second = attach();
        let game = Some(ControllerMenu::Game);
        io.pump(game, false, None, true);
        drop((first, second));
        io.pump(game, false, None, true);
        assert_eq!(io.missing, 3);

        // Identical pads return in reverse order. Arrival and presses on
        // different devices cannot identify either player.
        let b = attach();
        let a = attach();
        io.pump(game, false, None, true);
        let primary = joysticks.open(a.id()).unwrap();
        let secondary = joysticks.open(b.id()).unwrap();
        primary.set_virtual_button(BACK, true).unwrap();
        secondary.set_virtual_button(SOUTH, true).unwrap();
        io.pump(game, false, None, true);
        assert_eq!(io.missing, 3);
        io.pump(None, false, None, true);
        primary.set_virtual_button(SOUTH, true).unwrap();
        io.pump(game, false, None, true);
        assert_eq!(io.missing, 3, "focus loss cancels a partial gesture");
        primary.set_virtual_button(SOUTH, false).unwrap();
        primary.set_virtual_button(BACK, false).unwrap();
        secondary.set_virtual_button(SOUTH, false).unwrap();
        io.pump(game, false, None, true);

        primary.set_virtual_button(BACK, true).unwrap();
        io.pump(game, false, None, true);
        primary.set_virtual_button(SOUTH, true).unwrap();
        let (ports, commands, _) = io.pump(game, false, None, true);
        assert!(commands.is_empty());
        assert_eq!(io.missing, 2);
        assert_eq!(io.gamepads.as_ref().unwrap().port_of(a.id()), Some(0));
        assert_eq!(ports[..2], [Some(ControllerState::default()); 2]);
        assert_eq!(io.pump(game, false, None, true).0, ports);
        primary.set_virtual_button(SOUTH, false).unwrap();
        primary.set_virtual_button(BACK, false).unwrap();
        io.pump(game, false, None, true);
        primary.set_virtual_button(SOUTH, true).unwrap();
        assert_eq!(
            io.pump(game, false, None, true).0[0].unwrap().buttons,
            0x8000
        );
        // During play Back pauses when released.
        primary.set_virtual_button(BACK, true).unwrap();
        assert!(io.pump(game, false, None, true).1.is_empty());
        primary.set_virtual_button(BACK, false).unwrap();
        assert_eq!(
            io.pump(game, false, None, true).1,
            [MenuCommand::TogglePause]
        );

        drop(primary);
        drop(a);
        let pause = Some(ControllerMenu::Pause);
        io.pump(pause, true, None, true);
        assert_eq!(io.missing, 3);
        io.arm_reconnect(1);
        secondary.set_virtual_button(BACK, true).unwrap();
        io.pump(pause, true, None, true);
        secondary.set_virtual_button(SOUTH, true).unwrap();
        io.pump(pause, true, None, true);
        assert_eq!(io.gamepads.as_ref().unwrap().port_of(b.id()), Some(1));
        assert_eq!(io.missing, 1);
    }

    fn check_reconnect(io: &mut DesktopIo) {
        use sdl3::joystick::{JoystickType, VirtualJoystickDescription};

        // SDL's virtual mapping packs the selected buttons into raw indices.
        const SOUTH: u32 = 0;
        const DPAD_UP: u32 = 1;
        let joysticks = io.sdl.joystick().unwrap();
        let attach = || {
            joysticks
                .attach_virtual_joystick(
                    VirtualJoystickDescription::new()
                        .joystick_type(JoystickType::Gamepad)
                        .with_buttons([Button::South, Button::DPadUp]),
                )
                .unwrap()
        };
        let first = attach();
        let second = attach();
        let neutral = Some(ControllerState::default());
        assert_eq!(io.pump(None, false, None, true).0[1], neutral);

        // A virtual device records the requested motor state, not vibration.
        let requested = |io: &DesktopIo| {
            let pads = io.gamepads.as_ref().unwrap();
            [0, 1].map(|port| pads.rumble_state(port).0)
        };
        io.update_rumble(Some((1, [false, true, false, false])));
        assert_eq!(requested(io), [false, true]);
        io.update_rumble(Some((2, [true, true, false, false])));
        assert_eq!(requested(io), [true, true]);
        io.update_rumble(None);
        assert_eq!(requested(io), [false, false]);
        io.update_rumble(Some((3, [false, true, false, false])));
        drop(second);
        assert_eq!(io.pump(None, false, None, true).0[1], neutral);
        assert_eq!(io.missing, 0b0010);
        assert_eq!(requested(io), [false, false]);

        let returning = attach();
        let spare = attach();
        let joystick = joysticks.open(returning.id()).unwrap();
        joystick.set_virtual_button(SOUTH, true).unwrap();
        assert_eq!(io.pump(None, false, None, true).0[1], neutral);
        assert_eq!(io.missing, 0b0010);
        io.arm_reconnect(1);
        assert_eq!(
            io.pump(Some(ControllerMenu::Pause), true, None, true).0[1],
            neutral
        );
        assert_eq!(
            io.missing, 0b0010,
            "press before arming does not claim a seat"
        );

        joystick.set_virtual_button(SOUTH, false).unwrap();
        io.pump(Some(ControllerMenu::Pause), true, None, true);
        let events = io.sdl.event().unwrap();
        for (which, button) in [(first.id(), Button::Back), (returning.id(), Button::South)] {
            events
                .push_event(Event::GamepadButtonDown {
                    timestamp: 0,
                    which,
                    button,
                })
                .unwrap();
        }
        let (ports, commands, _) = io.pump(Some(ControllerMenu::Pause), true, None, true);
        assert_eq!(commands, [MenuCommand::TogglePause]);
        assert_eq!(ports[1], neutral);
        assert_eq!(
            io.missing, 0b0010,
            "an earlier menu action takes precedence"
        );

        joystick.set_virtual_button(DPAD_UP, true).unwrap();
        joystick.set_virtual_button(SOUTH, true).unwrap();
        let direction = Some(ControllerState {
            buttons: 0x0800,
            ..ControllerState::default()
        });
        assert_eq!(
            io.pump(Some(ControllerMenu::Pause), true, None, true).0[1],
            direction
        );
        assert_eq!(io.missing, 0);
        assert_eq!(
            io.gamepads.as_ref().unwrap().port_of(returning.id()),
            Some(1)
        );
        assert_eq!(io.gamepads.as_ref().unwrap().port_of(spare.id()), Some(2));
        assert_eq!(io.pump(None, false, None, true).0[1], direction);

        joystick.set_virtual_button(DPAD_UP, false).unwrap();
        joystick.set_virtual_button(SOUTH, false).unwrap();
        io.pump(None, false, None, true);
        joystick.set_virtual_button(SOUTH, true).unwrap();
        assert_eq!(
            io.pump(None, false, None, true).0[1].unwrap().buttons,
            0x8000
        );
    }

    #[test]
    fn input_sampling_times_only_the_latest_change_per_request() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut timing = InputSampling::default();
        let mut change = InputChange::default();
        change.publish(at(1));
        change.publish(at(4));
        change.publish(at(6));
        timing.observe(change, at(13), 9);
        timing.observe(InputChange::default(), at(16), 10);
        assert_eq!(timing.samples, 1);
        assert_eq!(timing.superseded, 2);
        assert_eq!(timing.last_request, 9);
        assert_eq!(timing.last_wait_ns, 7_000_000);

        let mut next = InputChange::default();
        next.publish(at(28));
        timing.observe(next, at(30), 13);
        assert_eq!(timing.samples, 2);
        assert_eq!(timing.superseded, 2);
        assert_eq!(timing.last_request, 13);
        assert_eq!(timing.last_wait_ns, 2_000_000);
        assert_eq!(timing.max_wait_ns, 7_000_000);
        assert_eq!(timing.total_wait_ns, 9_000_000);
    }

    #[test]
    fn keyboard_and_gamepads_are_picked_up_once_and_independently() {
        let mut player = Player::new(|| {}).unwrap();
        let neutral = [None, Some(ControllerState::default()), None, None];
        let mut held = neutral;
        held[1].as_mut().unwrap().buttons = 0x8000;
        let exchange = Arc::clone(&player.exchange);
        let publish = |ports, active| exchange.input.lock().unwrap().set_gamepads(ports, active);
        let pickup = || exchange.input.lock().unwrap().pickup();

        publish(neutral, false);
        publish(neutral, true);
        assert!(pickup().1.is_none());
        publish(held, true);
        publish(held, true);
        player.set_keys(1, true, true);
        player.set_keys(1, true, true);
        player.set_keys(0, true, true);
        let (first, time) = pickup();
        assert!(time.is_some());
        assert_eq!(first.gamepads, held);
        assert_eq!(first.keyboard, ControllerState::default());
        assert!(first.keyboard_change.latest.is_some());
        assert_eq!(first.keyboard_change.superseded, 1);
        assert!(first.gamepad_change.latest.is_some());
        assert_eq!(first.gamepad_change.superseded, 0);
        assert!(pickup().1.is_none());

        publish(neutral, true);
        publish([None; 4], true);
        let (second, time) = pickup();
        assert!(time.is_some());
        assert_eq!(second.gamepad_change.superseded, 1);
        assert!(second.keyboard_change.latest.is_none());

        publish(held, true);
        player.set_keys(1, true, true);
        player.set_keys(0, false, false);
        assert!(pickup().1.is_none());
    }

    #[test]
    fn half_tilt_holds_the_stick_keys_back_and_nothing_else() {
        let mut player = Player::new(|| {}).unwrap();
        let mut read = |keys| {
            player.set_keys(keys, true, true);
            let input = *player.exchange.input.lock().unwrap();
            let state = input.gameplay([Presence::Auto; 4])[0].unwrap();
            (state.buttons, state.x, state.y)
        };
        const HALF: u32 = 1 << 18;
        assert_eq!(read(0b0001), (0, -85, 0));
        assert_eq!(read(HALF | 0b0001), (0, -40, 0));
        assert_eq!(read(HALF | 0b1010), (0, 28, 28));
        assert_eq!(read(HALF | 0b1011), (0, 0, 40));
        assert_eq!(read(HALF | 1 << 8), (0x8000, 0, 0));
        assert_eq!(read(HALF), (0, 0, 0));
        // Gamepads keep their own tilt.
        player.exchange.input.lock().unwrap().gamepads[0] = Some(ControllerState {
            buttons: 0,
            x: 127,
            y: 0,
        });
        player.set_keys(HALF, true, true);
        let input = *player.exchange.input.lock().unwrap();
        assert_eq!(input.gameplay([Presence::Auto; 4])[0].unwrap().x, 85);
    }

    #[test]
    fn keys_publish_before_device_poll_and_leave_gamepad_input_intact() {
        let mut player = Player::new(|| {}).unwrap();
        let pad = ControllerState {
            buttons: 0x4000,
            x: 23,
            y: 0,
        };
        player.exchange.input.lock().unwrap().gamepads[0] = Some(pad);
        // The X and Left bits are A and full left on the keyboard stick.
        player.set_keys((1 << 8) | 1, true, true);
        let input = *player.exchange.input.lock().unwrap();
        assert_eq!(input.gamepads[0], Some(pad));
        assert_eq!(
            gamepad::combine(input.keyboard, input.gamepads[0]),
            ControllerState {
                buttons: 0xc000,
                x: -127,
                y: 0
            }
        );

        player.set_keys(0, false, false);
        let input = *player.exchange.input.lock().unwrap();
        assert_eq!(input.keyboard, ControllerState::default());
        assert_eq!(input.gamepads[0], Some(ControllerState::default()));
    }

    #[test]
    fn confirmation_details_scroll_without_selecting_an_action() {
        for (button, command) in [
            (Button::DPadUp, MenuCommand::ScrollUp),
            (Button::DPadDown, MenuCommand::ScrollDown),
            (Button::DPadLeft, MenuCommand::Previous),
            (Button::DPadRight, MenuCommand::Next),
            (Button::South, MenuCommand::Activate),
            (Button::Back, MenuCommand::TogglePause),
        ] {
            assert_eq!(menu_command(ControllerMenu::Recovery, button), command);
            assert_eq!(menu_command(ControllerMenu::Pause, button), command);
        }
    }

    #[test]
    fn a_held_direction_moves_on_and_a_held_choice_does_not() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let menu = ControllerMenu::Pause;
        for button in [Button::South, Button::Back] {
            assert!(MenuRepeat::start(menu, button, start).is_none());
        }
        let mut repeat = MenuRepeat::start(menu, Button::DPadDown, start).unwrap();
        assert_eq!(repeat.poll(at(399)), None);
        assert_eq!(repeat.poll(at(400)), Some(MenuCommand::ScrollDown));
        assert_eq!(repeat.poll(at(479)), None);
        // One move for a long stall, then the usual pace.
        assert_eq!(repeat.poll(at(3000)), Some(MenuCommand::ScrollDown));
        assert_eq!(repeat.poll(at(3079)), None);
        assert_eq!(repeat.poll(at(3080)), Some(MenuCommand::ScrollDown));
    }

    #[test]
    fn a_gamepad_moves_through_home_or_only_leaves_it() {
        let mut player = Player::new(|| {}).unwrap();
        player.set_keys(0, false, true);
        let home = |player: &mut Player, pending| player.sample_menu(Phase::Home, pending);
        // The first sample settles each new menu. The buttons stay out of
        // the game that they start.
        assert_eq!(home(&mut player, Pending::None), (None, true));
        let moves = (Some(ControllerMenu::Pause), true);
        assert_eq!(home(&mut player, Pending::None), moves);
        player.set_home_activate(true);
        assert_eq!(home(&mut player, Pending::None).0, None);
        let menu = home(&mut player, Pending::None).0.unwrap();
        assert_eq!(menu_command(menu, Button::South), MenuCommand::Activate);
        assert_eq!(menu_command(menu, Button::DPadDown), MenuCommand::None);
        // An opening game can be cancelled either way.
        assert_eq!(home(&mut player, Pending::Opening).0, None);
        let opening = (Some(ControllerMenu::Opening), true);
        assert_eq!(home(&mut player, Pending::Opening), opening);
        for button in [
            Button::Back,
            Button::South,
            Button::DPadUp,
            Button::DPadDown,
            Button::DPadLeft,
            Button::DPadRight,
        ] {
            assert_eq!(
                menu_command(ControllerMenu::Opening, button),
                menu_command(ControllerMenu::Pause, button)
            );
        }
        player.set_home_activate(false);
        assert_eq!(home(&mut player, Pending::Opening), opening);
        assert_eq!(home(&mut player, Pending::Recovering).0, None);
        // A press just as it ends reaches neither Home, a launch failure
        // nor a game that starts paused.
        for (phase, activate) in [
            (Phase::Home, false),
            (Phase::Home, true),
            (Phase::Paused, false),
        ] {
            for _ in 0..2 {
                home(&mut player, Pending::Opening);
            }
            assert_eq!(player.sample_menu(phase, Pending::None).0, None);
            // The window tells of a launch failure after that first look.
            player.set_home_activate(activate);
            assert_eq!(
                player.sample_menu(phase, Pending::None).0.is_none(),
                activate
            );
            assert!(player.sample_menu(phase, Pending::None).0.is_some());
        }
        player.set_home_activate(false);
        player.set_keys(0, false, false);
        for _ in 0..2 {
            assert_eq!(home(&mut player, Pending::None).0, None);
        }
        player.set_keys(0, false, true);
        home(&mut player, Pending::None);
        assert_eq!(home(&mut player, Pending::None), moves);
    }

    #[test]
    fn a_gamepad_moves_through_the_menu_over_a_room() {
        let mut player = Player::new(|| {}).unwrap();
        let sample = |player: &mut Player| player.sample_menu(Phase::Playing, Pending::None).0;
        player.set_keys(0, false, true);
        for _ in 0..2 {
            assert!(sample(&mut player).is_none());
        }
        player.set_room_menu(true);
        assert!(sample(&mut player).is_none());
        assert_eq!(sample(&mut player), Some(ControllerMenu::Pause));
        // Back in the game, its buttons are the game's again.
        player.set_room_menu(false);
        player.set_keys(0, true, true);
        sample(&mut player);
        assert_eq!(sample(&mut player), Some(ControllerMenu::Game));
    }

    #[test]
    fn archive_controls_arm_only_in_the_focused_chooser() {
        let mut player = Player::new(|| {}).unwrap();
        player.set_keys(0, false, true);
        assert!(
            player
                .sample_menu(Phase::Home, Pending::Opening)
                .0
                .is_none()
        );
        assert!(
            player
                .sample_menu(Phase::Home, Pending::Choosing)
                .0
                .is_none()
        );
        let (menu, reserve) = player.sample_menu(Phase::Home, Pending::Choosing);
        assert!(reserve);
        assert_eq!(
            menu_command(menu.unwrap(), Button::South),
            MenuCommand::Activate
        );
        player.set_keys(0, false, false);
        assert!(
            player
                .sample_menu(Phase::Home, Pending::Choosing)
                .0
                .is_none()
        );
        player.set_keys(0, false, true);
        assert!(
            player
                .sample_menu(Phase::Home, Pending::Choosing)
                .0
                .is_none()
        );
        assert!(
            player
                .sample_menu(Phase::Home, Pending::Choosing)
                .0
                .is_some()
        );
    }

    #[test]
    fn worker_health_counts_interrupted_wait_separately_from_work() {
        let ns = Duration::from_nanos;
        let mut totals = PacingHealth::default();
        for (late, rebased) in [(0, false), (40, true), (9, false)] {
            totals.step(
                PaceDecision {
                    delay: ns(0),
                    late: ns(late),
                    rebased,
                },
                ns(17),
            );
        }
        totals.wait(ns(12), ns(4));
        totals.wait(ns(10), ns(11));
        assert_eq!(
            (totals.requests, totals.late_requests, totals.rebases),
            (3, 2, 1)
        );
        assert_eq!((totals.max_late_ns, totals.work_ns), (40, 51));
        assert_eq!((totals.requested_wait_ns, totals.elapsed_wait_ns), (22, 15));
    }

    #[test]
    fn worker_run_separates_cost_from_late_bursts_and_session_peaks() {
        let mut output = Output::default();
        let mut pacer = Pacer::new(60.0);
        let ms = Duration::from_millis;
        let ticks = 937_500; // 10 ms at 93.75 MHz
        let origin = Instant::now() + Duration::from_secs(1);
        // A slow start rebases the pacer on a known instant. Preserve the
        // larger session peak, but start the next observation with no debt.
        let startup = pacer.advance_at(ms(10), origin);
        assert!(startup.rebased);
        output.pacing_health.step(startup, ms(500));
        output
            .worker_run
            .observe(1, ticks, ms(10), ms(500), startup);
        output.reset_worker_run();

        // With 10 ms periods the deadlines are 10, 20, 30, then 201 after
        // the rebase at 191, past the 160 ms allowance. A short request at
        // 25 is still late. Finishing on the deadline at 211 splits the two
        // bursts.
        for (end, work, rebased, remaining) in [
            (20, 20, 0, 10),
            (25, 5, 0, 5),
            (191, 166, 161, 0),
            (205, 14, 161, 4),
            (211, 6, 161, 0),
            (221, 10, 161, 0),
            (261, 40, 161, 30),
        ] {
            let decision = pacer.advance_at(ms(10), origin + ms(end));
            output.pacing_health.step(decision, ms(work));
            output.worker_run.observe(
                output.pacing_health.requests,
                ticks,
                ms(10),
                ms(work),
                decision,
            );
            assert_eq!(output.worker_run.rebased_late_ns, rebased * 1_000_000);
            assert_eq!(output.worker_run.remaining_late_ns, remaining * 1_000_000);
        }
        let totals = output.pacing_health;
        assert_eq!(
            (totals.requests, totals.late_requests, totals.rebases),
            (8, 6, 2)
        );
        assert_eq!(totals.max_late_ns, startup.late.as_nanos() as u64);
        let run = output.worker_run;
        assert_eq!((run.requests, run.late_requests), (7, 5));
        assert_eq!(run.guest_ticks, 6_562_500);
        assert_eq!(
            (
                run.late_bursts,
                run.longest_late_burst,
                run.consecutive_late
            ),
            (2, 4, 1)
        );
        assert_eq!((run.max_work_ns, run.max_work_request), (166_000_000, 4));
        assert_eq!((run.max_late_ns, run.max_late_request), (161_000_000, 4));
        assert_eq!(
            (
                run.work_over_period,
                run.work_over_two_periods,
                run.work_over_four_periods
            ),
            (4, 2, 1)
        );
        // At 461 the next deadline of 241 is missed by another 220 ms.
        let decision = pacer.advance_at(ms(10), origin + ms(461));
        output
            .worker_run
            .observe(9, ticks, ms(10), ms(200), decision);
        assert_eq!(output.worker_run.rebased_late_ns, 381_000_000);
        assert_eq!(output.worker_run.remaining_late_ns, 0);
    }

    #[test]
    fn worker_run_uses_each_guest_period_and_keeps_first_peaks() {
        let mut run = WorkerRun::default();
        let ms = Duration::from_millis;
        let decision = |late| PaceDecision {
            delay: Duration::ZERO,
            late: ms(late),
            rebased: false,
        };
        run.observe(60, 1_875_000, ms(20), ms(20), decision(0));
        assert_eq!((run.max_late_ns, run.max_late_request), (0, 0));
        run.observe(61, 468_750, ms(5), ms(20), decision(15));
        run.observe(62, 937_500, ms(10), ms(10), decision(15));
        assert_eq!(run.guest_ticks, 3_281_250);
        assert_eq!((run.max_work_ns, run.max_work_request), (20_000_000, 60));
        assert_eq!((run.max_late_ns, run.max_late_request), (15_000_000, 61));
        assert_eq!(run.work_over_period, 1);
        assert_eq!(run.work_over_two_periods, 1);
        assert_eq!(run.work_over_four_periods, 0);
        assert_eq!(run.consecutive_late, 2);
    }

    #[test]
    fn desktop_io_recovers_pad_assignment_and_playback_ownership() {
        let _devices = desktop_io_test();
        // These checks share SDL's thread-owned initializer and event pump.
        assert!(sdl3::hint::set_with_priority(
            "SDL_AUDIO_DRIVER",
            "pinch64-unavailable",
            &sdl3::hint::Hint::Override,
        ));
        assert!(sdl3::hint::set_with_priority(
            "SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT",
            "0x0000/0x0000",
            &sdl3::hint::Hint::Override,
        ));
        let buffer = Arc::new(AudioBuffer::default());
        let io = center_tests::check_center(DesktopIo::new().unwrap());
        let mut io = check_disconnect_pause(io);
        check_gameplay_stick_range(&mut io);
        check_speed_hotkeys(&mut io);
        check_home_activate(&mut io);
        check_menu_repeat(&mut io);
        check_unknown_controller(&mut io);
        check_controller_setup(&mut io);
        let io = check_setup_is_kept(io);
        let mut io = pad_order_tests::check_pad_order(io);
        check_state_hotkeys(&mut io);
        check_primary_reconnect(&mut io);
        io.pump(None, false, None, false);
        let io = rumble_tests::check_launch_presence(io);
        let mut io = rumble_tests::check_seat_rumble(io);
        check_reconnect(&mut io);
        io.open_audio(Arc::clone(&buffer));
        assert!(!buffer.available());
        #[cfg(target_os = "linux")]
        io.audio.as_mut().unwrap().check_alsa_release(&io.sdl);
        io.audio.as_mut().unwrap().check_init_retry(&io.sdl);
        assert!(buffer.available());
        io.open_audio(Arc::clone(&buffer));
        assert!(buffer.available());
        io.audio.as_mut().unwrap().check_migration_deadline(&io.sdl);
        io.audio.as_mut().unwrap().check_write_failure(&io.sdl);
        io.pump(None, false, None, true);
        assert!(buffer.available());
        io.audio.as_ref().unwrap().check_recovered_write();
        drop(io);
        assert!(!buffer.available());
    }

    #[test]
    fn restart_refuses_busy_running_interrupted_or_unsaved_sessions() {
        let mut player = Player::new(|| {}).unwrap();
        for (phase, pending, save_blocked) in [
            (Phase::Home, Pending::None, false),
            (Phase::Playing, Pending::None, false),
            (Phase::Interrupted, Pending::None, false),
            (Phase::Paused, Pending::LoadingState, false),
            (Phase::Paused, Pending::None, true),
        ] {
            *player.exchange.output.lock().unwrap() = Output {
                phase,
                pending,
                save_blocked,
                ..Output::default()
            };
            assert!(!player.request(Action::Restart));
            assert!(player.exchange.output.lock().unwrap().pending == pending);
        }
    }

    #[test]
    fn a_game_opens_at_its_own_resolution_when_double_cannot_start() {
        use RenderScale::{Double, Native};
        let start = |double, refused: &[RenderScale]| {
            let asked = std::cell::RefCell::new(Vec::new());
            let started = start_renderer(double, |scale| {
                asked.borrow_mut().push(scale);
                if refused.contains(&scale) {
                    Err(match scale {
                        Double => RdpError::AllocationFailed,
                        Native => RdpError::NoDevice,
                    })
                } else {
                    Ok(scale)
                }
            });
            (started, asked.into_inner())
        };
        assert_eq!(start(false, &[]), (Ok(Native), vec![Native]));
        assert_eq!(start(true, &[]), (Ok(Double), vec![Double]));
        assert_eq!(start(true, &[Double]), (Ok(Native), vec![Double, Native]));
        // What stops the game is why its own resolution can't start.
        assert_eq!(
            start(true, &[Double, Native]),
            (Err(RdpError::NoDevice), vec![Double, Native])
        );
    }

    #[test]
    fn picture_waits_on_guest_time_and_any_field_counts() {
        let mut output = Output::default();
        // A cold first step advances no guest time.
        assert_eq!(output.picture(), Picture::Starting);
        output.guest_ticks = NO_PICTURE_TICKS - 1;
        assert_eq!(output.picture(), Picture::Starting);
        output.guest_ticks = NO_PICTURE_TICKS;
        assert_eq!(output.picture(), Picture::Missing);
        // A late first field, even a dark one, ends the wait.
        output.pictured = true;
        assert_eq!(output.picture(), Picture::Shown);
        // A later run measures from its own start, not from boot.
        output.run_ticks = 5 * NO_PICTURE_TICKS;
        output.guest_ticks = output.run_ticks + NO_PICTURE_TICKS - 1;
        output.pictured = false;
        assert_eq!(output.picture(), Picture::Starting);
        output.guest_ticks += 1;
        assert_eq!(output.picture(), Picture::Missing);
        // A restored state can hold an earlier guest time than the last run.
        output.guest_ticks = 0;
        assert_eq!(output.picture(), Picture::Starting);
        // A refusal is final, so nothing waits for it.
        output.refused = true;
        assert_eq!(output.picture(), Picture::Refused);
    }

    #[test]
    fn short_fields_count_only_while_they_last() {
        let mut output = Output {
            guest_ticks: 500,
            short_since: Some(500),
            ..Output::default()
        };
        assert!(!output.short_fields());
        output.guest_ticks += SHORT_FIELD_TICKS - 1;
        assert!(!output.short_fields());
        output.guest_ticks += 1;
        assert!(output.short_fields());
        output.short_since = None;
        assert!(!output.short_fields());
    }

    #[test]
    fn renderer_halt_clears_worker_pressure_without_retiring_the_frame() {
        let mut output = Output {
            phase: Phase::Paused,
            ..Output::default()
        };
        output.pictures.publish(
            1,
            pinch64_host::Scanout {
                width: 1,
                height: 1,
                rgba: vec![[0; 4]],
            },
            false,
        );
        for _ in 0..3 {
            output
                .work_budget
                .observe(Duration::from_secs(1), Duration::from_secs(2));
        }
        output.finish_state_action(StateResult::Captured, false);
        assert!(output.work_budget.over_budget());
        output.finish_state_action(StateResult::RecoverRenderer, true);
        assert!(output.phase == Phase::Interrupted);
        assert!(output.work_budget.last_window().is_none());
        assert!(!output.work_budget.over_budget());
        output.finish_state_action(StateResult::Recovered, false);
        assert!(output.phase == Phase::Paused);
        assert!(output.work_budget.last_window().is_none());
        assert!(matches!(
            output.pictures.take(&Exchange::default()),
            FrameUpdate::Replace(_)
        ));
    }

    #[test]
    fn a_refused_load_and_renderer_recovery_keep_the_last_successful_restore() {
        let mut output = Output {
            engine: Some(EngineUse {
                chosen: EngineChoice::Forced(Engine::Exact),
                running: Engine::Fast,
                last_restore: None,
            }),
            ..Output::default()
        };
        output.finish_state_action(StateResult::LoadedOtherVersion, false);
        output.engine.as_mut().unwrap().running = Engine::Exact;
        for result in [
            StateResult::LoadFailed,
            StateResult::Recovered,
            StateResult::Captured,
        ] {
            output.finish_state_action(result, false);
            assert_eq!(output.engine.unwrap().last_restore, Some(Engine::Fast));
        }
    }

    #[test]
    fn restoring_a_timeline_retires_both_busy_and_idle_pak_feedback() {
        for prior in [PakResult::Busy, PakResult::BusIdle] {
            let mut output = Output {
                phase: Phase::Paused,
                pak_result: prior,
                ..Output::default()
            };
            for unchanged in [
                StateResult::Captured,
                StateResult::LoadFailed,
                StateResult::Recovered,
            ] {
                output.finish_state_action(unchanged, false);
                assert_eq!(output.pak_result, prior);
            }
            output.finish_state_action(StateResult::Loaded, false);
            assert_eq!(output.pak_result, PakResult::Idle);
        }
    }

    #[test]
    fn pak_wait_stops_at_idle_or_limit_and_yields_to_controls() {
        let mut output = Output {
            phase: Phase::Playing,
            ..Output::default()
        };
        let mut remaining = PAK_WAIT_STEPS;
        for _ in 1..PAK_WAIT_STEPS {
            assert!(!pause_for_paks(&mut output, &mut remaining, false));
        }
        assert!(pause_for_paks(&mut output, &mut remaining, false));
        assert_eq!(remaining, 0);
        assert_eq!(output.pak_result, PakResult::Busy);
        assert!(output.pending == Pending::Pausing);
        remaining = PAK_WAIT_STEPS;
        output.pending = Pending::Returning;
        assert!(!pause_for_paks(&mut output, &mut remaining, true));
        assert!(output.pending == Pending::Returning);
        output.pending = Pending::None;
        assert!(pause_for_paks(&mut output, &mut remaining, true));
        assert_eq!(output.pak_result, PakResult::BusIdle);
        output.pending = Pending::None;
        output.save_blocked = true;
        assert!(pause_for_paks(&mut output, &mut remaining, false));
        assert_eq!(output.pak_result, PakResult::SavePending);
    }

    #[test]
    fn fast_resume_discards_queued_menu_edges_and_samples_held_buttons() {
        let mut player = Player::new(|| {}).unwrap();
        player.exchange.output.lock().unwrap().phase = Phase::Paused;
        player.set_keys(0, false, true);
        assert_eq!(
            player.sample_menu(Phase::Paused, Pending::None),
            (None, true)
        );
        assert_eq!(
            player.sample_menu(Phase::Paused, Pending::None),
            (Some(ControllerMenu::Pause), true)
        );

        assert!(player.request(Action::Resume));
        player.set_keys(0, true, true);
        // The worker may complete Resume before the GUI services SDL.
        // Its first Playing sample must still treat held buttons as menu input.
        assert_eq!(
            player.sample_menu(Phase::Playing, Pending::None),
            (None, true)
        );
        assert_eq!(
            player.sample_menu(Phase::Playing, Pending::None),
            (Some(ControllerMenu::Game), false)
        );
    }

    #[test]
    fn toolbar_and_window_focus_require_release_even_between_device_polls() {
        for focus in [false, true] {
            for poll in [false, true] {
                let mut player = Player::new(|| {}).unwrap();
                let mut held = 0;
                let mut sample = |player: &mut Player, buttons| {
                    let (menu, reserve) = player.sample_menu(Phase::Playing, Pending::None);
                    let mut pad = Some(ControllerState {
                        buttons,
                        ..ControllerState::default()
                    });
                    mask_menu_buttons(&mut held, reserve, &mut pad);
                    (menu, pad.unwrap().buttons)
                };
                player.set_keys(0, true, true);
                sample(&mut player, 0);
                assert_eq!(sample(&mut player, 0), (Some(ControllerMenu::Game), 0));
                player.set_keys(0, false, focus);
                if poll {
                    assert_eq!(sample(&mut player, 0x8100), (None, 0));
                }
                player.set_keys(0, true, true);
                // Physical South and D-right were pressed over the menu.
                assert_eq!(sample(&mut player, 0x8100), (None, 0));
                assert_eq!(sample(&mut player, 0x8100), (Some(ControllerMenu::Game), 0));
                assert_eq!(sample(&mut player, 0).1, 0);
                assert_eq!(sample(&mut player, 0x8100).1, 0x8100);
            }
        }
    }

    #[test]
    fn pause_buttons_stay_neutral_in_the_guest_until_released() {
        let mut held = 0;
        let mut sample = |reserve_buttons, buttons| {
            let mut pad = Some(ControllerState {
                buttons,
                x: 0,
                y: 0,
            });
            mask_menu_buttons(&mut held, reserve_buttons, &mut pad);
            pad.unwrap().buttons
        };

        // Guest A and D-right are consumed by Pause, while guest Start
        // has no menu meaning. Resuming must not turn held menu controls
        // into fresh guest presses.
        assert_eq!(sample(true, 0x9100), 0x1000);
        assert_eq!(sample(false, 0x9100), 0x1000);
        assert_eq!(sample(false, 0), 0);
        assert_eq!(sample(false, 0x8100), 0x8100);
    }

    #[test]
    fn releasing_controls_preserves_connected_ports() {
        let held = ControllerState {
            buttons: 0x8000,
            x: 20,
            y: -10,
        };
        let neutral = Some(ControllerState::default());
        let mut ports = [Some(held), None, Some(held), None];

        release_controls(&mut ports);

        assert_eq!(ports, [neutral, None, neutral, None]);
    }
}
