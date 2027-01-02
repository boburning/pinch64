// SPDX-License-Identifier: GPL-3.0-or-later

//! Main-thread desktop services and worker-owned cartridge sessions.
//! An accepted request only reserves work. Observe its result before acting
//! on another selection or closing the player.

#![deny(unsafe_op_in_unsafe_fn)]

#[cfg(test)]
#[path = "../../pinch64-desktop/tests/support/mod.rs"]
mod guest;

// stderr can share a full volume with the profile. Reporting an error
// must never unwind the worker and drop the only live save.
macro_rules! report_error {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($arg)*);
    }};
}

pub mod artwork;
mod audio;
pub mod internet;
mod names;
mod player;
mod progress;
mod protection;
mod reopen;
pub mod screenshot;
mod settings;
mod state_picture;
mod states;

use std::path::Path;

pub use audio::{AudioHealth, PullHealth, QueueHealth, ShortPull};
pub use names::state_name_fits;
pub use pinch64_core::{
    ConsoleChoices, Engine, SaveBoard, SaveChip, SaveDevice, SaveSource, TvChoice,
};
pub use pinch64_host::cheats::{Cheat, CheatFile};
pub use pinch64_host::{COMPILES_CPU, CapabilityFailure, DeviceProfile, WriteStateError, library};
pub use pinch64_host::{PakNote, PakSpace, save_migration::Profile as Export};
pub use pinch64_room::{
    Asked, Code as RoomCode, Invite, MAX_DELAY, NotAnInvite, Reason as Departure,
    Search as RoomSearch, own_addresses,
};
pub use pinch64_sdl::appearance::Appearance;
pub use pinch64_sdl::display::{
    Lines as TelevisionLines, Settings as DisplaySettings, Size as PictureSize,
};
pub use pinch64_sdl::favorites::Favorites;
pub use pinch64_sdl::gamepad::PORTS;
pub use pinch64_sdl::keyboard::{KEY_COUNT, Layout as KeyLayout};
pub use pinch64_sdl::launch::{GameStart, Settings as LaunchSettings};
pub use pinch64_sdl::layouts::{Control, Heard};
pub use pinch64_sdl::library::{load_folder, save_folder};
pub use pinch64_sdl::pad_bindings::ACTION_BUTTONS;
pub use pinch64_sdl::recent::{self, AddOn, Played, Recent};
pub use pinch64_sdl::speed::{self, Settings as SpeedSettings};
pub use pinch64_sdl::text_size::TextSize;
pub use pinch64_sdl::volume::Volume;
pub use pinch64_sdl::wider_view::WiderView;
pub use pinch64_sdl::window::Settings as WindowSettings;
pub use pinch64_sdl::{PORTABLE_PROFILE, Unusable, adopt as adopt_portable, settle};
pub use player::{
    Action, CardRisk, EngineChoice, EngineUse, FastForward, Frame, FrameUpdate, GameCheats,
    GameChoice, GameSettings, InputSampling, KEEPS_END_TICKS, MenuCommand, MovieStatus,
    Observation, PacingHealth, PakChoice, PakPreference, PakResult, Pending, Phase, Picture,
    Player, PortPlan, Presence, Problem, RecentStart, Recovery, Revision, RewindStop, Rewinding,
    RoomCopy, RoomInternet, RoomKnock, RoomPlan, RoomProblem, RoomProgress, RoomSeat, RoomStart,
    RoomView, SetupStep, Slow, SlowCause, StateResult, SwitchIdentity, SwitchRefusal, UndoLoad,
    VoiceAction, VoiceFeedback, VoiceResult, VulkanDevice, WorkerRun, cheat_file,
};
pub use progress::{
    CopiedCards, ImportError, RecoveryPaths, SaveFault, SaveMedium, WriteStatus, foreign_profile,
    game_card_title,
};
pub use protection::Protection;
pub use reopen::ReopenMark;
pub use settings::{EditResult, SettingsStatus};
pub use state_picture::StatePicture;
pub use states::{STATE_SLOTS, UndoSave, can_go_on, can_resume_recent, left_off_picture};

// Card identifiers identify newly formatted media, independently of the guest.
fn new_serial() -> Result<u64, ImportError> {
    loop {
        let value = getrandom::u64().map_err(|_| ImportError::Storage)?;
        if value != 0 {
            return Ok(value);
        }
    }
}

fn create_card(profile: &Path) -> Result<u8, ImportError> {
    progress::create_card(profile, new_serial()?)
}

/// One worker completion. The slot after the four numbered cards
/// represents an import back into a missing game card's own history.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CardInstall {
    Created(Result<u8, ImportError>),
    Imported(Result<u8, ImportError>),
    /// Preserve the copied port assignments even if a later port failed.
    Several(CopiedCards, Result<(), ImportError>),
}

fn import_cards(profile: &Path, source: &Path) -> CardInstall {
    if std::fs::symlink_metadata(source)
        .is_ok_and(|m| m.len() == pinch64_core::CONTROLLER_PAK_BYTES as u64)
    {
        CardInstall::Imported(progress::import_card(profile, source))
    } else {
        let (cards, result) = progress::import_foreign_cards(profile, source);
        CardInstall::Several(cards, result)
    }
}

#[cfg(test)]
#[path = "../../pinch64-core/tests/support/reader_cases.rs"]
mod reader_cases;
