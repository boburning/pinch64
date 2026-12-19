// SPDX-License-Identifier: GPL-3.0-or-later

#![cfg(feature = "player")]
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

mod audio;
mod player;
mod progress;

use std::ffi::c_void;
use std::path::PathBuf;
use std::slice;
use std::str;

use player::{Action, Player, View};

#[repr(C)]
struct Text {
    data: *const u8,
    size: usize,
}

impl Text {
    // The caller keeps this many UTF-8 bytes alive for the duration of the call.
    unsafe fn path(&self) -> Option<PathBuf> {
        if self.size == 0 {
            return None;
        }
        let bytes = unsafe { slice::from_raw_parts(self.data, self.size) };
        str::from_utf8(bytes).ok().map(PathBuf::from)
    }
}

struct FrameReady {
    context: *mut c_void,
    notify: extern "C" fn(*mut c_void),
}

// The GUI keeps the context alive through destroy, which joins the only
// worker that invokes this callback. The callback can post work to Qt.
unsafe impl Send for FrameReady {}

impl FrameReady {
    fn notify(&self) {
        (self.notify)(self.context);
    }
}

// Safety contract for all exports: one Qt GUI thread owns the opaque handle.
// It is initialized by create and destroyed exactly once via destroy. Only the
// path arguments borrow incoming byte buffers. Names and views borrow data only for the
// synchronous callback, which may copy it and must not reenter this API.
#[unsafe(no_mangle)]
extern "C" fn pinch_player_create(
    context: *mut c_void,
    notify: extern "C" fn(*mut c_void),
) -> *mut Player {
    match Player::new(FrameReady { context, notify }) {
        Ok(player) => Box::into_raw(Box::new(player)),
        Err(error) => {
            report_error!("could not start the session worker: {error}");
            std::ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pinch_player_destroy(player: *mut Player) {
    drop(unsafe { Box::from_raw(player) });
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pinch_player_open(
    player: &mut Player,
    path: Text,
    profile: Text,
    recovery: Text,
    start_paused: bool,
    buffered: bool,
    card_serial: u64,
) -> bool {
    let (Some(path), Some(profile)) = (unsafe { path.path() }, unsafe { profile.path() }) else {
        return false;
    };
    let source = if recovery.size == 0 {
        None
    } else if let Some(source) = unsafe { recovery.path() } {
        Some(source)
    } else {
        return false;
    };
    player.open(path, profile, source, start_paused, buffered, card_serial)
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_select_game(player: &mut Player, row: usize) -> bool {
    player.request(Action::Select(row))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pinch_player_recover_card(
    player: &mut Player,
    profile: Text,
    source: Text,
) -> bool {
    let (Some(profile), Some(source)) = (unsafe { profile.path() }, unsafe { source.path() })
    else {
        return false;
    };
    player.request(Action::RecoverCard { profile, source })
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_confirm_recovery(player: &mut Player) -> bool {
    player.request(Action::ConfirmRecovery)
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_cancel_open(player: &mut Player) -> bool {
    player.cancel_open()
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_archive_labels(
    player: &Player,
    context: *mut c_void,
    receive: extern "C" fn(*mut c_void, Text),
) {
    player.archive_labels(|label| {
        receive(
            context,
            Text {
                data: label.as_ptr(),
                size: label.len(),
            },
        );
    });
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_pause_on_disconnect(player: &mut Player, enabled: bool) {
    player.set_pause_on_disconnect(enabled);
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_memory_mib(player: &mut Player, mib: u32) {
    player.set_expansion_pak(match mib {
        0 => None,
        4 => Some(false),
        8 => Some(true),
        _ => return,
    });
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_presence(player: &mut Player, port: usize, mode: u32) {
    let mode = match mode {
        0 => player::Presence::Auto,
        1 => player::Presence::Connected,
        2 => player::Presence::Empty,
        _ => return,
    };
    player.set_presence(port, mode);
}

fn pak_choice(requested: u32) -> Option<player::PakChoice> {
    match requested {
        0 => Some(player::PakChoice::NoPak),
        1 => Some(player::PakChoice::Controller),
        2 => Some(player::PakChoice::Rumble),
        _ => None,
    }
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_pak(player: &mut Player, port: usize, requested: u32) {
    if let Some(choice) = player::PakPreference::decode(requested) {
        player.set_pak(port, choice);
    }
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_change_pak(
    player: &mut Player,
    port: usize,
    requested: u32,
    card: usize,
) -> bool {
    if requested == player::PakChoice::Controller as u32 && card == pinch64_sdl::gamepad::PORTS {
        return player.request(Action::ChangePak(port, player::PakChoice::GameCard, card));
    }
    pak_choice(requested)
        .is_some_and(|choice| player.request(Action::ChangePak(port, choice, card)))
}

// Display metadata only. The recovery worker validates the owner and bytes.
#[unsafe(no_mangle)]
unsafe extern "C" fn pinch_game_card_title(name: Text) -> Text {
    let title = unsafe { name.path() }
        .as_deref()
        .and_then(progress::game_card_title)
        .unwrap_or_default();
    Text {
        data: title.as_ptr(),
        size: title.len(),
    }
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_gamepad_name(
    player: &Player,
    port: usize,
    context: *mut c_void,
    receive: extern "C" fn(*mut c_void, Text),
) -> bool {
    let Some(name) = player.gamepad_name(port) else {
        return false;
    };
    receive(
        context,
        Text {
            data: name.as_ptr(),
            size: name.len(),
        },
    );
    true
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_center_stick(
    player: &mut Player,
    port: usize,
    revision: u32,
    reset: bool,
) -> bool {
    player.center_stick(port, revision, reset)
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_begin_stick_travel(
    player: &mut Player,
    port: usize,
    revision: u32,
) -> bool {
    player.begin_stick_travel(port, revision)
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_apply_stick_travel(
    player: &mut Player,
    port: usize,
    revision: u32,
) -> u8 {
    player.apply_stick_travel(port, revision)
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_clear_stick_travel(
    player: &mut Player,
    port: usize,
    revision: u32,
) -> bool {
    player.clear_stick_travel(port, revision)
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_cancel_stick_travel(player: &mut Player) {
    player.cancel_stick_travel()
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_has_stick_travel(player: &Player, port: usize) -> bool {
    player.has_stick_travel(port)
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_has_left_stick(player: &Player, port: usize) -> bool {
    player.has_left_stick(port)
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_has_stick_center(player: &Player, port: usize) -> bool {
    player.has_stick_center(port)
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_swap_gamepads(
    player: &mut Player,
    first: usize,
    second: usize,
    revision: u32,
    replace: bool,
) -> bool {
    player.swap_gamepads(first, second, revision, replace)
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_reconnect_gamepad(
    player: &mut Player,
    port: i32,
    revision: u32,
) -> bool {
    player.reconnect_gamepad(usize::try_from(port).ok(), revision)
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_pause(player: &mut Player) -> bool {
    player.request(Action::Pause)
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_resume(player: &mut Player) -> bool {
    player.request(Action::Resume)
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_resume_for_paks(player: &mut Player) -> bool {
    player.request(Action::ResumeForPaks)
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_restart(player: &mut Player) -> bool {
    player.request(Action::Restart)
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_return(player: &mut Player, discard_programming: bool) -> bool {
    player.request(Action::Return {
        discard_programming,
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pinch_player_copy_saves(
    player: &mut Player,
    folder: Text,
    end_after_copy: bool,
) -> bool {
    unsafe { folder.path() }.is_some_and(|parent| {
        player.request(Action::CopySaves {
            parent,
            end_after_copy,
            export: None,
        })
    })
}

/// Export the current saves for `target`: 1 Mupen64Plus, 2 Project64 or
/// 3 RetroArch.
#[unsafe(no_mangle)]
unsafe extern "C" fn pinch_player_export_saves(
    player: &mut Player,
    folder: Text,
    target: u32,
) -> bool {
    use pinch64_host::save_migration::Profile;
    let profile = match target {
        1 => Profile::Mupen64Plus,
        2 => Profile::Project64,
        3 => Profile::Combined,
        _ => return false,
    };
    unsafe { folder.path() }.is_some_and(|parent| {
        player.request(Action::CopySaves {
            parent,
            end_after_copy: false,
            export: Some(profile),
        })
    })
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_capture_state(player: &mut Player) -> bool {
    player.request(Action::CaptureState)
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_load_state(player: &mut Player) -> bool {
    player.request(Action::LoadState)
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_keys(
    player: &mut Player,
    keys: u32,
    active: bool,
    window_focused: bool,
) {
    player.set_keys(keys, active, window_focused);
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_audio_queue(player: &Player) -> audio::QueueHealth {
    player.audio_queue()
}

#[unsafe(no_mangle)]
extern "C" fn pinch_player_poll(
    player: &mut Player,
    service_io: bool,
    context: *mut c_void,
    receive: extern "C" fn(*mut c_void, &View),
) {
    player.poll(service_io, |view| receive(context, view));
}

// The adapter keeps a copy for key events. Rust owns defaults, validation,
// conflicts and profile storage. No Qt enum value enters the profile.
#[repr(C)]
struct Keys {
    codes: [u8; 18],
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pinch_keyboard_load(profile: Text, keys: &mut Keys) -> bool {
    let loaded = unsafe { profile.path() }
        .and_then(|path| pinch64_sdl::keyboard::Bindings::load(&path).ok());
    keys.codes = loaded.unwrap_or_default().0;
    loaded.is_some()
}

#[repr(u32)]
enum KeyChange {
    Saved,
    Invalid,
    Failed,
    Unsynced,
}

/// `edit` is a `PinchKeyEdit`: bind `code` at `index`, or choose a layout.
#[unsafe(no_mangle)]
unsafe extern "C" fn pinch_keyboard_change(
    profile: Text,
    keys: &mut Keys,
    edit: u32,
    index: usize,
    code: u8,
) -> KeyChange {
    use pinch64_host::WriteStateError;
    use pinch64_sdl::keyboard::{Bindings, Layout};

    let Some(path) = (unsafe { profile.path() }) else {
        return KeyChange::Failed;
    };
    let current = Bindings(keys.codes);
    let next = match edit {
        0 => current.bind(index, code),
        1 => Some(Bindings::layout(Layout::Default)),
        2 => Some(Bindings::layout(Layout::LeftHand)),
        3 => Some(Bindings::layout(Layout::RightHand)),
        _ => None,
    };
    let Some(next) = next else {
        return KeyChange::Invalid;
    };
    let result = match next.save(&path, current) {
        Ok(()) => KeyChange::Saved,
        Err(WriteStateError::BeforeReplacement(_)) => return KeyChange::Failed,
        Err(WriteStateError::DirectorySync(_)) => KeyChange::Unsynced,
    };
    keys.codes = next.0;
    result
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pinch_pad_load(player: &mut Player, profile: Text) -> bool {
    let loaded = unsafe { profile.path() }
        .and_then(|path| pinch64_sdl::pad_bindings::Bindings::load(&path).ok());
    player.pad_bindings = loaded.unwrap_or_default();
    loaded.is_some()
}

#[unsafe(no_mangle)]
extern "C" fn pinch_pad_source(player: &Player, port: usize, action: usize) -> i32 {
    player
        .pad_bindings
        .0
        .get(port)
        .and_then(|map| map.get(action))
        .map_or(-1, |source| i32::from(*source))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pinch_pad_change(
    player: &mut Player,
    profile: Text,
    port: usize,
    reset: bool,
    action: usize,
    source: u8,
) -> KeyChange {
    use pinch64_host::WriteStateError;
    if !player.can_edit_pad() {
        return KeyChange::Invalid;
    }
    let Some(path) = (unsafe { profile.path() }) else {
        return KeyChange::Failed;
    };
    let current = player.pad_bindings;
    let next = if reset {
        current.reset(port)
    } else {
        current.bind(port, action, source)
    };
    let Some(next) = next else {
        return KeyChange::Invalid;
    };
    let result = match next.save(&path, current) {
        Ok(()) => KeyChange::Saved,
        Err(WriteStateError::BeforeReplacement(_)) => return KeyChange::Failed,
        Err(WriteStateError::DirectorySync(_)) => KeyChange::Unsynced,
    };
    player.pad_bindings = next;
    result
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pinch_toggle_load(player: &mut Player, profile: Text) -> bool {
    let loaded =
        unsafe { profile.path() }.and_then(|path| pinch64_sdl::toggles::Settings::load(&path).ok());
    player.set_toggles(loaded.unwrap_or_default());
    loaded.is_some()
}

#[unsafe(no_mangle)]
extern "C" fn pinch_toggle_mask(player: &Player, port: usize) -> i32 {
    player
        .toggles()
        .0
        .get(port)
        .map_or(-1, |mask| i32::from(*mask))
}

/// Save one port's toggle buttons. Every latched button is released.
#[unsafe(no_mangle)]
unsafe extern "C" fn pinch_toggle_change(
    player: &mut Player,
    profile: Text,
    port: usize,
    mask: u16,
) -> KeyChange {
    use pinch64_host::WriteStateError;
    if !player.can_edit_pad() {
        return KeyChange::Invalid;
    }
    let Some(path) = (unsafe { profile.path() }) else {
        return KeyChange::Failed;
    };
    let current = player.toggles();
    let Some(next) = current.with(port, mask) else {
        return KeyChange::Invalid;
    };
    let result = match next.save(&path, current) {
        Ok(()) => KeyChange::Saved,
        Err(WriteStateError::BeforeReplacement(_)) => return KeyChange::Failed,
        Err(WriteStateError::DirectorySync(_)) => KeyChange::Unsynced,
    };
    player.set_toggles(next);
    result
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pinch_stick_load(player: &mut Player, profile: Text) -> bool {
    let loaded = unsafe { profile.path() }
        .and_then(|path| pinch64_sdl::stick_settings::Settings::load(&path).ok());
    player.set_sticks(loaded.unwrap_or_default());
    loaded.is_some()
}

#[unsafe(no_mangle)]
extern "C" fn pinch_stick_value(player: &Player, port: usize, full: bool) -> i32 {
    player
        .sticks()
        .get(port)
        .map_or(-1, |values| i32::from(values[usize::from(full)]))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pinch_stick_change(
    player: &mut Player,
    profile: Text,
    port: usize,
    dead: u8,
    full: u8,
) -> KeyChange {
    use pinch64_host::WriteStateError;
    if !player.can_edit_pad() {
        return KeyChange::Invalid;
    }
    let Some(path) = (unsafe { profile.path() }) else {
        return KeyChange::Failed;
    };
    let current = player.sticks();
    let Some(next) = current.with(port, dead, full) else {
        return KeyChange::Invalid;
    };
    let result = match next.save(&path, current) {
        Ok(()) => KeyChange::Saved,
        Err(WriteStateError::BeforeReplacement(_)) => return KeyChange::Failed,
        Err(WriteStateError::DirectorySync(_)) => KeyChange::Unsynced,
    };
    player.set_sticks(next);
    result
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pinch_game_port(
    player: &mut Player,
    profile: Text,
    port: usize,
    value: u32,
    pak: bool,
) -> KeyChange {
    use player::GameChoice;
    let choice = match (pak, value) {
        (true, 3) => GameChoice::Pak(None),
        (true, 6..=9) => GameChoice::MountedCard((value - 6) as usize),
        (true, _) => match player::PakPreference::decode(value) {
            Some(pak) => GameChoice::Pak(Some(pak)),
            None => return KeyChange::Invalid,
        },
        (false, 0) => GameChoice::Connection(Some(player::Presence::Auto)),
        (false, 1) => GameChoice::Connection(Some(player::Presence::Connected)),
        (false, 2) => GameChoice::Connection(Some(player::Presence::Empty)),
        (false, 3) => GameChoice::Connection(None),
        _ => return KeyChange::Invalid,
    };
    unsafe { profile.path() }.map_or(KeyChange::Failed, |path| {
        player.save_game_port(&path, port, choice)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pinch_setup_load(player: &mut Player, profile: Text) -> bool {
    unsafe { profile.path() }.is_some_and(|path| player.load_setup(&path))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pinch_setup_save(player: &mut Player, profile: Text) -> KeyChange {
    unsafe { profile.path() }.map_or(KeyChange::Failed, |path| player.save_setup(&path))
}

#[unsafe(no_mangle)]
extern "C" fn pinch_setup_reset(player: &mut Player) -> bool {
    player.apply_setup(Default::default())
}

#[unsafe(no_mangle)]
extern "C" fn pinch_clear_controller_overrides(player: &mut Player) -> bool {
    player.clear_controller_overrides()
}

#[repr(u32)]
enum CardImport {
    Imported,
    Invalid,
    Full,
    Storage,
    Unconfirmed,
    Cartridge,
    /// Another emulator's file held several cards: `numbers` gives each
    /// controller's new card, or zero.
    Several,
    Empty,
}

/// A 32 KiB card goes to `numbers[0]`. From a file with a card for each
/// controller, `numbers` gives the cards copied by controller, also when
/// a later card fails.
#[unsafe(no_mangle)]
unsafe extern "C" fn pinch_import_card(
    profile: Text,
    source: Text,
    numbers: &mut [u8; 4],
) -> CardImport {
    let (Some(profile), Some(source)) = (unsafe { profile.path() }, unsafe { source.path() })
    else {
        return CardImport::Invalid;
    };
    *numbers = [0; 4];
    let single = std::fs::symlink_metadata(&source)
        .is_ok_and(|m| m.len() == pinch64_core::CONTROLLER_PAK_BYTES as u64);
    if single {
        return card_result(progress::import_card(&profile, &source), &mut numbers[0]);
    }
    let (copied, result) = progress::import_foreign_cards(&profile, &source);
    *numbers = copied.map(|card| card.unwrap_or(0));
    match result {
        Ok(()) => CardImport::Several,
        Err(error) => card_result(Err(error), &mut 0),
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pinch_create_card(profile: Text, serial: u64, number: &mut u8) -> CardImport {
    let Some(profile) = (unsafe { profile.path() }) else {
        return CardImport::Storage;
    };
    card_result(progress::create_card(&profile, serial), number)
}

fn card_result(result: Result<u8, progress::ImportError>, number: &mut u8) -> CardImport {
    use progress::ImportError;
    match result {
        Ok(card) => {
            *number = card;
            CardImport::Imported
        }
        Err(ImportError::Invalid) => CardImport::Invalid,
        Err(ImportError::Cartridge) => CardImport::Cartridge,
        Err(ImportError::Full) => CardImport::Full,
        Err(ImportError::Storage) => CardImport::Storage,
        Err(ImportError::Unconfirmed(card)) => {
            *number = card;
            CardImport::Unconfirmed
        }
        Err(ImportError::Empty) => CardImport::Empty,
    }
}
