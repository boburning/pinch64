// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use pinch64_player::{
    Action, CardRisk, FrameUpdate, MenuCommand, MovieStatus, Observation, Pending, Phase, Picture,
    Player, Problem, Protection, RewindStop, RoomProblem, RoomView, StatePicture, StateResult,
    Unusable,
};
use slint::winit_030::winit::event::{ElementState, MouseButton, WindowEvent};
use slint::winit_030::winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{
    CloseRequestResponse, ComponentHandle, Image, ModelRc, SharedString, Timer, TimerMode, VecModel,
};

use crate::flashing::Limiter;
use crate::input::{Context, Keys, Mods, function_code};
use crate::startup::Startup;
use crate::{
    AppWindow, GameResolution, GameStart, Intent, MovieState, PictureScope, PictureSize, Question,
    Rewinding, Screen, TelevisionLines, WiderView, video,
};

mod artwork;
mod away;
pub(crate) mod brand;
mod cards;
mod copies;
mod diagnostics;
mod drop_site;
mod exit_after;
mod feedback;
#[cfg(test)]
mod flashing_tests;
mod folders;
mod gamepad;
mod keyboard;
mod launch;
mod library;
pub(crate) mod menu;
pub(crate) mod mouse;
mod open_with;
mod pointer;
mod progress;
mod question;
mod quick;
mod recent;
mod recovery;
mod reopen;
mod room;
mod settings;
mod setup;
mod shot;
mod switch;
mod updates;
mod voice;
mod volume;
mod window;
#[cfg(test)]
pub(crate) use artwork::leave_off;
use launch::{GameOpen, Launch};
use progress::Progress;
use quick::QuickRun;

/// The player shares a callback between its session worker and picture
/// reader. File checks use their own. Coalesce each to one wakeup waiting
/// on the event loop. Rearm before the UI pulls so a racing publish cannot
/// be stranded even if the UI is stalled.
fn wakeup(ui: slint::Weak<AppWindow>) -> impl Fn() + Send + Sync + 'static {
    let posted = Arc::new(AtomicBool::new(false));
    move || {
        if posted.swap(true, Ordering::AcqRel) {
            return;
        }
        let pending = Arc::clone(&posted);
        if ui
            .upgrade_in_event_loop(move |ui| {
                // See everything published before a skipped post.
                pending.swap(false, Ordering::AcqRel);
                ui.invoke_observe(false);
            })
            .is_err()
        {
            posted.store(false, Ordering::Release);
        }
    }
}

// Never arm a replacement within the backend's double-click interval.
fn confirmation_delay() -> Option<Duration> {
    let interval = i_slint_backend_selector::with_platform(|p| Ok(p.click_interval())).ok()?;
    Some(interval.max(Duration::from_millis(500)))
}

// The text size that Slint uses in a window without its own. A binding that
// calls this follows later changes of the desktop's font.
fn desktop_text() -> f32 {
    let size = i_slint_backend_selector::with_global_context(|c| c.platform_default_font_size());
    size.ok().flatten().map_or(12., |size| size.get())
}

// Slint 1.19's Fluent controls support a palette override. After the
// override, Palette reports Unknown even as its brushes follow the desktop.
// This binding tracks the same platform property as the stock widgets.
pub(crate) fn connect_appearance(ui: &AppWindow) {
    ui.global::<crate::Theme>().on_desktop_scheme(|| {
        i_slint_backend_selector::with_global_context(|c| c.color_scheme(None)).unwrap_or_default()
    });
}

// Apply on connection and on the worker's answer, outside the frame loop.
// The service keeps the previous preference when replacement failed.
fn apply_appearance(ui: &AppWindow, player: &Player) {
    ui.global::<crate::Theme>()
        .set_true_black(player.appearance() == pinch64_player::Appearance::TrueBlack);
}

pub struct Desktop {
    player: Player,
    view: Observation,
    profile: PathBuf,
    window: window::Placement,
    timer: Timer,
    drop_offer: Option<Rc<drop_site::Generation>>,
    keys: Keys,
    menu: menu::Menu,
    modifiers: ModifiersState,
    focused: bool,
    game_focused: bool,
    awaiting_window: bool,
    /// The gamepads open once Home has been drawn.
    gamepads_due: bool,
    picking: bool,
    #[cfg(target_os = "linux")]
    wayland_dialogs: Arc<std::sync::OnceLock<rfd::WaylandDisplay>>,
    closing: bool,
    ending: bool,
    message: SharedString,
    /// Flips for each setting that could not be saved or confirmed.
    message_odd: bool,
    progress: Progress,
    recovery: Option<recovery::Import>,
    gamepads: gamepad::Editor,
    keyboard: keyboard::Editor,
    /// Speed settings could be read, so they can be edited.
    speed_readable: bool,
    text_size_readable: bool,
    appearance_readable: bool,
    launch_readable: bool,
    reopen: reopen::Reopen,
    /// The game to switch to once the open one has ended.
    next: Option<switch::Next>,
    switch_check: Option<switch::Check>,
    /// Display settings could be read, so they can be edited.
    display_readable: bool,
    /// The pause menu row whose setting is being saved.
    row_saving: Option<Intent>,
    settings: settings::Settings,
    /// A quick save or load in progress.
    quick: Option<QuickRun>,
    /// A short notice over the game and when it ends.
    notice: Option<quick::Notice>,
    /// The player's first game started and has not said its keys yet.
    first_keys: bool,
    /// The player was told why games run slowly without a graphics card.
    told_software: bool,
    /// The player was told that this game's fields are too short.
    told_fields: bool,
    /// The latest hotkey result for screen readers, and which of two
    /// announcers speaks it.
    told: (SharedString, bool),
    /// The game's latest picture as it drew it, for a screenshot.
    picture: Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>,
    /// That picture is shown at 16:9, as the game drew it with a wider view.
    picture_wider: bool,
    movie_choices: Option<Vec<u32>>,
    paused_picture: Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>,
    paused_wider: bool,
    /// The one that Game progress shows for the current state slot.
    state_picture: Option<Arc<StatePicture>>,
    /// Softens fast flashing in the shown pictures, since that time.
    flashing: Option<(Instant, Limiter)>,
    /// A screenshot being written.
    screenshot: Option<shot::Pending>,
    volume: volume::Change,
    awake: crate::awake::Awake,
    away: away::Away,
    pointer: pointer::Pointer,
    mouse: mouse::Capture,
    /// To say in a game that starts before Home was seen: its progress
    /// can't be saved.
    unwritable: Option<SharedString>,
    /// The last failed state write that was reported.
    state_unkept: u32,
    /// The last [`Observation::unkept_ends`] that the player was asked about.
    unkept_ends: u32,
    /// The switch to the previous game under way.
    previous: Option<switch::Previous>,
    /// The hotkeys last given to the window.
    hotkeys: Option<[u8; pinch64_player::speed::HOTKEYS]>,
    setup: setup::Editor,
    diagnostics: diagnostics::Diagnostics,
    exit_after: exit_after::ExitAfter,
    start_fullscreen: launch::StartFullscreen,
    library: library::Library,
    folders: folders::Folders,
    recents: recent::Recents,
    rooms: room::Rooms,
    updates: updates::Updates,
    open_with: open_with::OpenWith,
    /// A listed game is being opened. If it fails, focus goes to Open game.
    listed_open: bool,
    /// The open under way goes on from where its game ended last.
    going_on: bool,
}

pub(super) fn problem_message(ui: &AppWindow, problem: Problem) -> SharedString {
    let text = ui.global::<crate::PlayerMessages>();
    match problem {
        Problem::None => SharedString::default(),
        Problem::ReadGame => text.get_read_game(),
        Problem::Boot => text.get_boot(),
        Problem::Renderer => text.get_renderer(),
        Problem::NoGraphicsDriver => text.get_no_graphics_driver(),
        Problem::GameStopped => text.get_game_stopped(),
        Problem::ReadSave => text.get_read_save(),
        Problem::WriteSave => text.get_write_save(),
        Problem::GameInUse => text.get_game_in_use(),
        Problem::Worker => text.get_worker(),
        Problem::ReadControllerPak => text.get_read_controller_pak(),
        Problem::ControllerPakInUse => text.get_controller_pak_in_use(),
        Problem::ReadArchive => text.get_read_archive(),
        Problem::UnsupportedArchive => text.get_unsupported_archive(),
        Problem::ArchiveLimit => text.get_archive_limit(),
        Problem::ArchiveNoGame => text.get_archive_no_game(),
        Problem::ArchiveChanged => text.get_archive_changed(),
        Problem::SwitchChanged => text.get_switch_changed(),
        Problem::ReadPatch => text.get_read_patch(),
        Problem::OtherPatch => text.get_other_patch(),
        Problem::ReadCheats => text.get_read_cheats(),
        Problem::CheatLine(line) => text.invoke_cheat_line(line as i32),
        Problem::NoCheats => text.get_no_cheats(),
        Problem::OtherCheats => text.get_other_cheats(),
        Problem::CheatCopy => text.get_cheat_copy(),
        Problem::CheatSaves => text.get_cheat_saves(),
        Problem::OptionalExpansionRenderer => text.get_optional_expansion_renderer(),
        Problem::UnmatchedSave => text.get_unmatched_save(),
        Problem::SaveSize => text.get_save_size(),
        Problem::MissingCard => text.get_missing_card(),
        Problem::CardConflict => text.get_card_conflict(),
        Problem::UnreadableCardBinding => text.get_unreadable_card_binding(),
        Problem::BufferedEepromUnavailable => text.get_buffered_eeprom_unavailable(),
        Problem::GameCardUnavailable => text.get_game_card_unavailable(),
        Problem::GameCardDriveFull => text.get_game_card_drive_full(),
        Problem::MissingSaveWithHistory => text.get_missing_save_with_history(),
        Problem::MissingCardWithHistory => text.get_missing_card_with_history(),
        Problem::MissingGameBoy => text.get_missing_game_boy(),
        Problem::ChangedGameBoy => text.get_changed_game_boy(),
        Problem::TransferPortEmpty => text.get_transfer_port_empty(),
        Problem::ReadGameBoy => text.get_read_game_boy(),
        Problem::GameBoyInUse => text.get_game_boy_in_use(),
        Problem::Room(problem) => room::message(ui, problem),
    }
}

/// The resolution that the open game is drawn at, and the choice for its
/// next start if that differs.
fn game_resolution(view: &Observation) -> GameResolution {
    let chosen = view.display.double_resolution;
    let drawn = view
        .vulkan
        .map(|vulkan| vulkan.render_scale)
        .filter(|&scale| scale > 0)
        .map_or(chosen, |scale| scale > 1);
    match (chosen, drawn) {
        (false, false) => GameResolution::Original,
        (true, true) => GameResolution::Double,
        (false, true) => GameResolution::OriginalNext,
        (true, false) if view.double_refused => GameResolution::DoubleRefused,
        (true, false) => GameResolution::DoubleNext,
    }
}

/// Whether the game goes on by itself. `held` is for frame advance, and a
/// room that is `away` waits for its link, maybe with nobody here. A quick
/// load pauses only for a moment.
fn keeps_screen_on(phase: Phase, held: bool, away: bool, loading: bool) -> bool {
    match phase {
        Phase::Playing => !held && !away,
        Phase::Paused => loading,
        _ => false,
    }
}

/// The game as the window shows it, to keep with a state.
fn shown_picture(
    picture: &Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>,
    wider: bool,
) -> Option<StatePicture> {
    let picture = picture.as_ref()?;
    let rgba = picture.as_bytes().to_vec();
    let shown = StatePicture::new(picture.width(), picture.height(), rgba)?;
    Some(if wider { shown.letterboxed() } else { shown })
}

/// Whether the player presses something.
fn acts(event: &WindowEvent) -> bool {
    match event {
        WindowEvent::KeyboardInput {
            event,
            is_synthetic,
            ..
        } => event.state == ElementState::Pressed && !is_synthetic,
        WindowEvent::MouseInput { state, .. } => *state == ElementState::Pressed,
        WindowEvent::Touch(_) => true,
        _ => false,
    }
}

impl Desktop {
    /// Join the worker. True when a game launched with
    /// `--exit-after-game` did not run cleanly.
    pub fn finish(state: Rc<RefCell<Self>>) -> std::io::Result<bool> {
        let mut desktop = Rc::into_inner(state)
            .ok_or_else(|| std::io::Error::other("Player still in use at shutdown."))?
            .into_inner();
        desktop.recents.finish();
        let failed = desktop.exit_after.failed();
        desktop.player.finish()?;
        // A window preference is best-effort. Save once after a real close,
        // never in the resize path or while a guest write can still fail.
        if desktop.closing {
            desktop.window.save(&desktop.profile);
        }
        Ok(failed)
    }

    pub fn connect(ui: &AppWindow, launch: Startup) -> std::io::Result<Rc<RefCell<Self>>> {
        // Opening a game can initialize SDL and pump events. Keep its
        // process-wide state on one test thread at a time. A room test
        // can open both peers on that thread, so lock only once.
        #[cfg(test)]
        {
            static SDL: std::sync::Mutex<()> = std::sync::Mutex::new(());
            thread_local! {
                static DEVICES: std::sync::MutexGuard<'static, ()> = SDL.lock().unwrap();
            }
            DEVICES.with(|_| ());
        }
        ui.on_desktop_text(desktop_text);
        connect_appearance(ui);
        if launch.portable {
            pinch64_player::adopt_portable(&launch.profile);
        }
        let (mut player, settings) = Player::connect(&launch.profile, wakeup(ui.as_weak()))?;
        apply_appearance(ui, &player);
        let view = player.observe(false);
        let window = window::Placement::load(&launch.profile);
        let window_readable = window.readable();
        let library = library::Library::load(&launch.profile, wakeup(ui.as_weak()));
        let recents = recent::Recents::load(&launch.profile, wakeup(ui.as_weak()));
        let open_with = open_with::OpenWith::new(&launch.profile, launch.portable);
        let reopen = if player.launch_settings().reopen {
            // A game that was asked for comes first.
            reopen::Reopen::start(&launch.profile, launch.game.is_none())
        } else {
            reopen::Reopen::default()
        };
        let profile = recovery::display(&launch.profile);
        // The player must not learn it from the first save that is lost.
        let unwritable =
            (launch.portable && !crate::startup::writable(&launch.profile)).then(|| {
                let text = ui.global::<crate::PlayerMessages>();
                text.invoke_portable_unwritable(profile.clone())
            });
        if let Some(warning) = &unwritable {
            ui.set_settings_warning(warning.clone());
        }
        let desktop = Rc::new(RefCell::new(Self {
            player,
            view,
            profile: launch.profile,
            window,
            timer: Timer::default(),
            drop_offer: None,
            keys: Keys::default(),
            menu: menu::Menu::default(),
            modifiers: ModifiersState::empty(),
            focused: false,
            game_focused: false,
            awaiting_window: launch.game.is_some(),
            gamepads_due: true,
            picking: false,
            #[cfg(target_os = "linux")]
            wayland_dialogs: folders::wayland_dialogs(),
            closing: false,
            ending: false,
            message: SharedString::default(),
            message_odd: false,
            progress: Progress::default(),
            recovery: None,
            gamepads: gamepad::Editor::new(&settings),
            keyboard: keyboard::Editor::new(settings.keyboard, settings.speed),
            speed_readable: settings.speed,
            text_size_readable: settings.text_size,
            appearance_readable: settings.appearance,
            launch_readable: settings.launch,
            reopen,
            next: None,
            switch_check: None,
            display_readable: settings.display,
            row_saving: None,
            settings: settings::Settings::default(),
            quick: None,
            notice: None,
            first_keys: false,
            told_software: false,
            told_fields: false,
            told: (SharedString::default(), false),
            picture: None,
            picture_wider: false,
            movie_choices: None,
            paused_picture: None,
            paused_wider: false,
            state_picture: None,
            flashing: None,
            screenshot: None,
            volume: volume::Change::default(),
            awake: crate::awake::Awake::default(),
            away: away::Away::default(),
            pointer: pointer::Pointer::default(),
            mouse: Default::default(),
            unwritable: unwritable.clone().filter(|_| launch.game.is_some()),
            state_unkept: 0,
            unkept_ends: 0,
            previous: None,
            hotkeys: None,
            setup: setup::Editor::new(settings.hardware, profile, launch.portable),
            diagnostics: diagnostics::Diagnostics::default(),
            exit_after: exit_after::ExitAfter::new(launch.exit_after_game),
            start_fullscreen: launch::StartFullscreen::Off,
            library,
            folders: folders::Folders::new(wakeup(ui.as_weak())),
            recents,
            rooms: room::Rooms::default(),
            updates: updates::Updates::default(),
            open_with,
            listed_open: false,
            going_on: false,
        }));

        let other_settings_readable = settings.keyboard
            && settings.pads
            && settings.sticks
            && settings.toggles
            && settings.speed
            && settings.display
            && settings.volume
            && settings.text_size
            && settings.launch
            && settings.layouts
            && settings.pad_order
            && window_readable
            && settings.hardware
            && desktop.borrow().recents.readable()
            && desktop.borrow().library.readable();
        if unwritable.is_none() {
            let messages = ui.global::<crate::PlayerMessages>();
            if !settings.appearance {
                // Keyboard and controller navigation skip the disabled row.
                ui.set_settings_warning(
                    messages.invoke_appearance_unreadable(!other_settings_readable),
                );
            } else if !other_settings_readable {
                ui.set_settings_warning(messages.get_read_settings());
            }
        }
        brand::connect(ui, launch.brand.as_deref());
        ui.on_line_gaps(video::line_gaps);
        let weak = || (Rc::downgrade(&desktop), ui.as_weak());
        let (state, window) = weak();
        ui.on_observe(move |devices| {
            if let (Some(state), Some(ui)) = (state.upgrade(), window.upgrade()) {
                let (phase, pending, commands) = {
                    let mut desktop = state.borrow_mut();
                    desktop.observe(&ui, devices);
                    desktop.reopen_last(&ui);
                    (
                        desktop.view.phase,
                        desktop.view.pending,
                        std::mem::take(&mut desktop.view.menu_commands),
                    )
                };
                menu::navigate(&ui, phase, pending, commands);
            }
        });
        let window = ui.as_weak();
        ui.on_move_focus(move |forward| {
            if let Some(ui) = window.upgrade() {
                menu::move_focus(&ui, forward);
            }
        });
        let (state, window) = weak();
        ui.on_request(move |intent| {
            if let (Some(state), Some(ui)) = (state.upgrade(), window.upgrade()) {
                if intent == Intent::OpenGame {
                    Self::pick(&state, &ui, launch::Pick::Play);
                } else {
                    state.borrow_mut().request(&ui, intent);
                }
            }
        });
        let (state, window) = weak();
        ui.on_check_updates(move || {
            if let (Some(state), Some(ui)) = (state.upgrade(), window.upgrade()) {
                let mut desktop = state.borrow_mut();
                if desktop.idle() {
                    desktop.updates.ask(wakeup(ui.as_weak()));
                    desktop.observe(&ui, false);
                }
            }
        });
        let (state, window) = weak();
        ui.on_change_open_with(move || {
            if let (Some(state), Some(ui)) = (state.upgrade(), window.upgrade()) {
                let mut desktop = state.borrow_mut();
                if desktop.idle() {
                    desktop.open_with.change(wakeup(ui.as_weak()));
                    desktop.observe(&ui, false);
                }
            }
        });
        let (state, window) = weak();
        ui.on_library_action(move |action, row, key| {
            if let (Some(state), Some(ui)) = (state.upgrade(), window.upgrade()) {
                Self::library_action(&state, &ui, action, row, &key);
            }
        });
        let (state, window) = weak();
        menu::connect_typing(ui);
        ui.on_folder_action(move |action, row, key| {
            if let (Some(state), Some(ui)) = (state.upgrade(), window.upgrade()) {
                Self::folder_action(&state, &ui, action, row, &key);
            }
        });
        let (state, window) = weak();
        ui.on_library_search(move |text| {
            if let (Some(state), Some(ui)) = (state.upgrade(), window.upgrade()) {
                state.borrow_mut().library_search(&ui, &text);
            }
        });
        let (state, window) = weak();
        ui.on_cheat_search(move |text| {
            if let (Some(state), Some(ui)) = (state.upgrade(), window.upgrade()) {
                state.borrow_mut().cheat_search(&ui, &text);
            }
        });
        let (state, window) = weak();
        ui.on_library_selected(move |row, key| {
            if let (Some(state), Some(ui)) = (state.upgrade(), window.upgrade())
                && let Ok(mut desktop) = state.try_borrow_mut()
            {
                desktop.library_selected(&ui, row, &key);
            }
        });
        let (state, window) = weak();
        ui.on_open_recent(move |row| {
            if let (Some(state), Some(ui), Ok(row)) =
                (state.upgrade(), window.upgrade(), usize::try_from(row))
            {
                state.borrow_mut().open_recent(&ui, row, GameOpen::Listed);
            }
        });
        let (state, window) = weak();
        ui.on_start_recent(move |row| {
            if let (Some(state), Some(ui), Ok(row)) =
                (state.upgrade(), window.upgrade(), usize::try_from(row))
            {
                state
                    .borrow_mut()
                    .open_recent(&ui, row, GameOpen::Beginning);
            }
        });
        let (state, window) = weak();
        ui.on_continue_recent(move |row| {
            if let (Some(state), Some(ui), Ok(row)) =
                (state.upgrade(), window.upgrade(), usize::try_from(row))
            {
                state.borrow_mut().continue_recent(&ui, row);
            }
        });
        let (state, window) = weak();
        ui.on_switch_game(move |row, continues| {
            if let (Some(state), Some(ui), Ok(row)) =
                (state.upgrade(), window.upgrade(), usize::try_from(row))
            {
                state.borrow_mut().switch_to(&ui, row, continues);
            }
        });
        let (state, window) = weak();
        ui.on_look_at_recent(move |row| {
            if let (Some(state), Some(ui), Ok(row)) =
                (state.upgrade(), window.upgrade(), usize::try_from(row))
                && let Ok(mut desktop) = state.try_borrow_mut()
            {
                desktop.recents.look_at(row);
                desktop.project_recent_picture(&ui);
            }
        });
        let (state, window) = weak();
        ui.on_forget_recent(move |row| {
            if let (Some(state), Some(ui), Ok(row)) =
                (state.upgrade(), window.upgrade(), usize::try_from(row))
            {
                state.borrow_mut().forget_recent(&ui, row);
            }
        });
        let (state, window) = weak();
        ui.on_review_recovery(move |key, replace| {
            if let (Some(state), Some(ui)) = (state.upgrade(), window.upgrade()) {
                state.borrow_mut().review_recovery(&ui, key, replace);
            }
        });
        let (state, window) = weak();
        ui.on_setup_action(move |action, port, value, key| {
            if let (Some(state), Some(ui)) = (state.upgrade(), window.upgrade()) {
                if matches!(
                    action,
                    crate::SetupAction::OpenPatched
                        | crate::SetupAction::OpenCheats
                        | crate::SetupAction::CheatGame
                        | crate::SetupAction::OpenPaused
                        | crate::SetupAction::OpenBuffered
                        | crate::SetupAction::ImportSave
                        | crate::SetupAction::RestoreCard
                        | crate::SetupAction::ImportCards
                        | crate::SetupAction::GameBoy
                ) {
                    Self::pick(&state, &ui, launch::Pick::Setup(action, key));
                } else {
                    state
                        .borrow_mut()
                        .setup_action(&ui, action, port, value, key);
                }
            }
        });
        let (state, window) = weak();
        ui.on_keyboard_action(move |action, row, key| {
            if let (Some(state), Some(ui)) = (state.upgrade(), window.upgrade()) {
                state.borrow_mut().keyboard_action(&ui, action, row, key);
            }
        });
        let (state, window) = weak();
        ui.on_gamepad_command(move |command| {
            if let (Some(state), Some(ui)) = (state.upgrade(), window.upgrade()) {
                state.borrow_mut().gamepad_command(&ui, command);
            }
        });
        let (state, window) = weak();
        ui.on_report_action(move |action, visible| {
            if let (Some(state), Some(ui)) = (state.upgrade(), window.upgrade()) {
                Self::report_action(&state, &ui, action, visible);
            }
        });
        let (state, window) = weak();
        ui.on_room_action(move |action, text| {
            if let (Some(state), Some(ui)) = (state.upgrade(), window.upgrade()) {
                Self::room_action(&state, &ui, action, &text);
            }
        });
        let (state, window) = weak();
        ui.on_copy_saves(move |intent, key| {
            if let (Some(state), Some(ui)) = (state.upgrade(), window.upgrade()) {
                Self::choose_copy(&state, &ui, intent, key);
            }
        });
        let (state, window) = weak();
        ui.on_rename_state(move |name| {
            if let (Some(state), Some(ui)) = (state.upgrade(), window.upgrade()) {
                state.borrow_mut().rename_state(&ui, &name);
            }
        });
        let (state, window) = weak();
        ui.on_confirm(move |token| {
            if let (Some(state), Some(ui), Ok(key)) =
                (state.upgrade(), window.upgrade(), token.parse::<u64>())
            {
                // An expired delay alone cannot approve a still disabled action.
                let shown = ui.get_progress();
                if shown.ready && shown.key == token {
                    state.borrow_mut().confirm(&ui, key);
                }
            }
        });
        let state = Rc::downgrade(&desktop);
        ui.on_game_focus_changed(move |focused| {
            // Showing a new screen can transfer focus synchronously. In that
            // case observe() also reads back the new focus before returning.
            if let Some(state) = state.upgrade()
                && let Ok(mut desktop) = state.try_borrow_mut()
            {
                desktop.game_focused = focused;
                desktop.publish_keys();
            }
        });
        let (state, window) = weak();
        ui.on_choose(move |token, row| {
            if let (Some(state), Some(ui), Ok(request), Ok(index)) = (
                state.upgrade(),
                window.upgrade(),
                token.parse::<u64>(),
                usize::try_from(row),
            ) {
                let mut desktop = state.borrow_mut();
                if desktop.view.pending == Pending::Choosing
                    && !desktop.closing
                    && !desktop.picking
                    && let Some(name) = desktop.view.archive_labels.get(index).cloned()
                    && desktop.player.request(Action::Select { request, index })
                {
                    let add_on = desktop.recents.opening_add_on();
                    ui.set_game_name(launch::game_name(&ui, &name, add_on));
                    desktop.observe(&ui, false);
                }
            }
        });
        let (state, window) = weak();
        ui.window().on_close_requested(move || {
            let (Some(state), Some(ui)) = (state.upgrade(), window.upgrade()) else {
                return CloseRequestResponse::HideWindow;
            };
            let mut desktop = state.borrow_mut();
            desktop.closing = desktop.may_close();
            desktop.observe(&ui, false);
            CloseRequestResponse::KeepWindowShown
        });
        let (state, window) = weak();
        let mut drop_site = drop_site::Site::new(&desktop, ui);
        ui.window().on_winit_window_event(move |native, event| {
            drop_site.attach(native, event);
            if let (Some(state), Some(ui)) = (state.upgrade(), window.upgrade()) {
                let mut desktop = state.borrow_mut();
                // Returning Home during close also leaves fullscreen.
                // Ignore those native transitions once close has begun.
                if !desktop.closing {
                    desktop.window.event(native, event);
                }
                return desktop.event(&ui, event);
            }
            EventResult::Propagate
        });

        desktop.borrow().recents.project();
        ui.set_recent_games(desktop.borrow().recents.model());
        ui.set_switch_games(desktop.borrow().recents.others_model());
        desktop.borrow_mut().project(ui);
        if let Some(game) = launch.game {
            let (state, window) = weak();
            let fullscreen = launch.fullscreen;
            let add_on = launch.add_on;
            Timer::single_shot(Duration::ZERO, move || {
                if let (Some(state), Some(ui)) = (state.upgrade(), window.upgrade()) {
                    let mut desktop = state.borrow_mut();
                    // Ask before the open, which observes its own start.
                    if fullscreen {
                        desktop.start_fullscreen = launch::StartFullscreen::Asked;
                    }
                    if !desktop.open(&ui, game, add_on, GameOpen::CommandLine) {
                        desktop.start_fullscreen = launch::StartFullscreen::Off;
                        desktop.exit_after.refused();
                        // Show the way back at once.
                        desktop.observe(&ui, false);
                    }
                }
            });
        }
        Ok(desktop)
    }

    /// Missing recent games can have moved within the games folder.
    fn find_moved(&mut self) {
        if self.view.phase != Phase::Home {
            self.library.rest();
        } else if self.view.pending == Pending::None && !self.closing {
            let library = &self.library;
            if self
                .recents
                .relocate(&self.profile, |digest| library.locate(digest))
            {
                self.show_recents();
            }
            // Also when the last check was left before it could tell.
            if !self.library.showing()
                && (self.recents.wants_search()
                    || self.recents.any_gone() && self.library.interrupted())
            {
                self.library.search_hidden(&self.profile);
            }
        }
    }

    fn show_recents(&mut self) {
        self.menu.invalidate();
        self.recents.project();
    }

    fn project_recent_picture(&mut self, ui: &AppWindow) {
        let listed = self.view.phase == Phase::Home && !self.library.showing()
            || self.progress.page == progress::Page::Switch;
        if self.library.take_added_picture() {
            self.recents.picture_changed();
        }
        self.recents.project_picture(ui, listed);
    }

    #[cfg(test)]
    pub(crate) fn add_picture(&mut self, game: [u8; 32], source: PathBuf) {
        self.library.add_picture(game, source);
    }

    fn open_recent(&mut self, ui: &AppWindow, row: usize, source: GameOpen) {
        if !self.idle() {
            return;
        }
        let Some(game) = self.recents.games().get(row).cloned() else {
            return;
        };
        // A missing game may be back. The worker finds out, as it does for a
        // picked file, and a failure looks for the file again.
        self.listed_open = true;
        self.open(ui, game.path, game.add_on, source);
    }

    /// Go on from where this game ended last, without playing its beginning.
    fn continue_recent(&mut self, ui: &AppWindow, row: usize) {
        if !self.idle() {
            return;
        }
        let Some((game, played)) = self.recents.left_off(row) else {
            return;
        };
        self.listed_open = true;
        self.open(ui, game.path, game.add_on, GameOpen::LeftOff(played));
    }

    fn forget_recent(&mut self, ui: &AppWindow, row: usize) {
        if !self.idle() || row >= self.recents.games().len() {
            return;
        }
        if self.recents.forget(&self.profile, row) {
            // Keep keyboard focus in the list, on the row that takes this place.
            let rows = self.recents.games().len();
            ui.set_recent_focus(if rows == 0 {
                -2
            } else {
                row.min(rows - 1) as i32
            });
            self.message = SharedString::default();
            self.show_recents();
        } else {
            self.message = ui.global::<crate::PlayerMessages>().get_recent_not_saved();
        }
        self.observe(ui, false);
    }

    fn idle(&self) -> bool {
        self.view.phase == Phase::Home
            && self.view.problem != Problem::Worker
            && self.view.pending == Pending::None
            && !self.picking
            && !self.closing
            && !self.diagnostics.showing()
            && !self.gamepads.showing()
            && !self.keyboard.showing()
            && !self.setup.showing()
            && !self.library.showing()
            && !self.rooms.showing()
            && !self.settings.showing()
    }

    /// Focus no longer returns to the row that opened the last panel.
    fn clear_panel_focus(&mut self) {
        self.library.clear_focus();
        self.settings.clear_focus();
        self.diagnostics.clear_focus();
        self.keyboard.clear_focus();
        self.setup.clear_focus();
        self.gamepads.clear_focus();
        self.rooms.clear_focus();
    }

    fn can_resume(&self) -> bool {
        self.view.phase == Phase::Paused && self.view.card_risk == CardRisk::None
    }

    /// Whether what the player does in this window can still act.
    fn attended(&self) -> bool {
        self.focused
            && !self.native_picker()
            && !self.closing
            && self.view.problem != Problem::Worker
    }

    fn context(&self) -> Context {
        if !self.attended() {
            return Context::Blocked;
        }
        match (self.view.phase, self.view.pending) {
            // A quick save keeps the game and its held keys.
            (Phase::Playing, Pending::None | Pending::CapturingState)
                if self.game_focused && !self.rooms.menu() =>
            {
                Context::Game
            }
            // The panel stays in use while its room opens.
            (Phase::Home, Pending::Opening) if self.rooms.showing() => Context::Menu,
            (_, Pending::None | Pending::Choosing | Pending::ConfirmingRecovery) => Context::Menu,
            _ => Context::Blocked,
        }
    }

    fn publish_keys(&mut self) {
        let context = self.context();
        self.keys.context(context);
        // Keys do nothing while a game opens, but a gamepad can cancel it.
        let opening = self.attended() && self.view.pending == Pending::Opening;
        self.player.set_keys(
            self.keys.mask(),
            context == Context::Game,
            context != Context::Blocked || opening,
        );
        let game = context == Context::Game;
        self.player
            .set_fast_forward(game && self.keys.fast_forward());
        self.player.set_slow_motion(game && self.keys.slow_motion());
        self.player.set_rewind(game && self.keys.rewind());
        self.player.set_gameshark(game && self.keys.gameshark());
    }

    /// Without a native window, as in tests, nothing takes focus from it.
    fn window_active(&self, ui: &AppWindow) -> bool {
        self.focused || !ui.window().has_winit_window()
    }

    fn event(&mut self, ui: &AppWindow, event: &WindowEvent) -> EventResult {
        if self.mouse.running() {
            match event {
                WindowEvent::KeyboardInput { event, .. }
                    if event.state == ElementState::Pressed
                        && event.physical_key == PhysicalKey::Code(KeyCode::Escape) =>
                {
                    self.mouse.escape(&self.player)
                }
                WindowEvent::MouseInput { .. }
                | WindowEvent::MouseWheel { .. }
                | WindowEvent::CursorMoved { .. } => return EventResult::PreventDefault,
                _ => {}
            }
        }
        if let WindowEvent::MouseInput {
            state,
            button: MouseButton::Left,
            ..
        } = event
            && self.capture_click(*state == ElementState::Pressed)
        {
            if *state == ElementState::Released {
                self.follow_mouse(ui);
            }
            return EventResult::PreventDefault;
        }
        self.pointer_event(ui, event);
        if acts(event) {
            self.reopen.give_up();
            self.previous = None;
            self.cancel_automatic_switch();
        }
        if self.gamepads_due && matches!(event, WindowEvent::RedrawRequested) {
            self.ensure_timer(ui);
        }
        match event {
            WindowEvent::RedrawRequested if self.awaiting_window => {
                self.awaiting_window = false;
                self.player.window_ready();
            }
            WindowEvent::Focused(active) => {
                self.menu.invalidate();
                self.focused = *active;
                self.away.focus(*active, Instant::now());
                ui.invoke_window_focus_changed(*active);
                if !active {
                    self.mouse.stop(&self.player);
                    self.keys.clear();
                    if self.keyboard.capturing() {
                        self.keyboard.cancel();
                        self.keyboard.project(ui);
                    }
                    self.modifiers = ModifiersState::empty();
                } else if self.library.untold() {
                    // After Slint has told a screen reader about the window.
                    let window = ui.as_weak();
                    Timer::single_shot(Duration::ZERO, move || {
                        if let Some(ui) = window.upgrade() {
                            ui.invoke_observe(false);
                        }
                    });
                }
                self.publish_keys();
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.menu.invalidate();
                self.modifiers = modifiers.state();
            }
            WindowEvent::MouseInput { .. } => self.menu.invalidate(),
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } => {
                if self.context() == Context::Menu {
                    self.menu.invalidate();
                    if self.keyboard.capturing() && event.state == ElementState::Pressed {
                        if keyboard::capture_page_scroll(
                            event.physical_key,
                            &event.logical_key,
                            self.modifiers,
                            *is_synthetic,
                        ) {
                            // Read the full prompt without assigning a key or ending capture.
                            return EventResult::Propagate;
                        }
                        self.capture_key(ui, event, *is_synthetic);
                        return EventResult::PreventDefault;
                    }
                }
                // Opening blocks gameplay. Send only a fresh Escape to
                // Slint and let the normal release path clear its press.
                if self.focused
                    && !self.picking
                    && !self.closing
                    && self.view.pending == Pending::Opening
                    && event.state == ElementState::Pressed
                    && event.logical_key == slint::winit_030::winit::keyboard::NamedKey::Escape
                {
                    let fresh = match event.physical_key {
                        PhysicalKey::Code(key) => {
                            self.keys.take_press(key, event.repeat, *is_synthetic)
                        }
                        _ => !event.repeat && !*is_synthetic,
                    };
                    return if fresh {
                        EventResult::Propagate
                    } else {
                        EventResult::PreventDefault
                    };
                }
                // Alt+Enter toggles fullscreen in a game, as in Dolphin and
                // PCSX2. Handle it here, before menus treat it as Enter.
                // `request` refuses it while a panel or guide is open.
                if let PhysicalKey::Code(KeyCode::Enter | KeyCode::NumpadEnter) = event.physical_key
                    && event.state == ElementState::Pressed
                    && !event.repeat
                    && !*is_synthetic
                    && self.modifiers == ModifiersState::ALT
                    && self.focused
                    && !self.picking
                    && !self.closing
                    && self.view.phase != Phase::Home
                    && self.view.pending == Pending::None
                    && self.quick.is_none()
                {
                    if self.view.phase == Phase::Playing {
                        ui.invoke_focus_game();
                    }
                    self.request(ui, Intent::Fullscreen);
                    return EventResult::PreventDefault;
                }
                if let PhysicalKey::Code(key) = event.physical_key {
                    if event.state == ElementState::Pressed
                        && self.context() == Context::Game
                        && self.modifiers.is_empty()
                        && function_code(&event.logical_key).is_none()
                        && self.voice_key(key, event.repeat, *is_synthetic)
                    {
                        return EventResult::PreventDefault;
                    }
                    let used = match event.state {
                        ElementState::Pressed => self.keys.press_mapped(
                            (key, &event.logical_key),
                            self.player.speed(),
                            if self.modifiers.is_empty() {
                                Mods::None
                            } else if self.modifiers == ModifiersState::SHIFT {
                                Mods::Shift
                            } else {
                                Mods::Other
                            },
                            event.repeat,
                            *is_synthetic,
                            self.player.keys(),
                        ),
                        ElementState::Released => self.keys.release(key),
                    };
                    if used {
                        self.publish_keys();
                        // Slint can have missed the press of Shift.
                        if self.keys.take_previous_slot()
                            && matches!(self.view.phase, Phase::Playing | Phase::Paused)
                            && self.view.pending == Pending::None
                            && self.quick.is_none()
                            && !self.away.hides_menu()
                        {
                            self.request(ui, Intent::PreviousSlot);
                        }
                        return EventResult::PreventDefault;
                    }
                } else if (*is_synthetic
                    || event.repeat
                    || !self.modifiers.is_empty()
                    || self.context() == Context::Blocked)
                    && function_code(&event.logical_key).is_some()
                {
                    // Winit has no physical key we can track. Still keep
                    // a modified or stale command out of Slint.
                    return EventResult::PreventDefault;
                }
            }
            // Only the native target sees the whole offer and its allowed
            // actions. Never open the first of several per-path events.
            WindowEvent::DroppedFile(_) => return EventResult::PreventDefault,
            _ => {}
        }
        EventResult::Propagate
    }

    fn ensure_timer(&self, ui: &AppWindow) {
        if !self.timer.running() {
            let weak = ui.as_weak();
            self.timer
                .start(TimerMode::Repeated, Duration::from_millis(8), move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.invoke_observe(true);
                    }
                });
        }
    }

    fn text_size_editable(&self) -> bool {
        self.text_size_readable && self.row_saving.is_none()
    }

    fn change_text_size(&mut self) -> bool {
        let next = self.player.text_size().next();
        let accepted = self.player.change_text_size(&self.profile, next);
        self.save_row(Intent::TextSize, accepted)
    }

    /// The menu waits for the save of a setting row. Leave focus on the row
    /// instead of returning it to Resume.
    fn save_row(&mut self, row: Intent, accepted: bool) -> bool {
        if accepted {
            self.row_saving = Some(row);
            self.progress.focus = row;
        }
        accepted
    }

    /// Request an action with what the window shows.
    fn request_shown(&mut self, action: Action) -> bool {
        let capture = matches!(action, Action::CaptureState)
            && self.progress.page == progress::Page::Progress;
        let accepted = self
            .player
            .request_with(action, shown_picture(&self.picture, self.picture_wider));
        if accepted && capture {
            self.progress.save = progress::SaveFeedback::Requested;
        }
        accepted
    }

    /// Ask before the game ends without the point to continue from. A window
    /// that was closing stays for the answer.
    fn ask_unkept_end(&mut self, ui: &AppWindow) {
        let ends = self.view.unkept_ends;
        if std::mem::replace(&mut self.unkept_ends, ends) != ends && ends > 0 {
            self.ending = false;
            let question = if std::mem::take(&mut self.closing) {
                Question::CloseUnkept
            } else {
                Question::EndUnkept
            };
            if !self.progress.ask(question, &self.view) {
                self.message = ui.global::<crate::PlayerMessages>().get_could_not_end();
            }
        }
    }

    /// End the open game, or ask first if that would lose a save.
    fn end_game(&mut self) -> bool {
        self.progress.end(&self.view, |action| {
            self.player
                .request_with(action, shown_picture(&self.picture, self.picture_wider))
        })
    }

    fn request(&mut self, ui: &AppWindow, intent: Intent) {
        if self.picking
            || self.closing
            || self.diagnostics.showing()
            || self.gamepads.showing()
            || self.keyboard.showing()
            || self.setup.showing()
            || self.library.showing()
            // An archive's list of games covers the panel, and can cancel.
            || self.rooms.showing() && intent != Intent::CancelOpen
        {
            return;
        }
        if self.view.movie == MovieStatus::Watching {
            if self.view.pending != Pending::None {
                return;
            }
            if intent == Intent::Fullscreen {
                ui.window().set_fullscreen(!ui.window().is_fullscreen());
                return;
            }
            let action = match intent {
                Intent::Pause => Action::Pause,
                Intent::Back | Intent::Resume => Action::Resume,
                Intent::Practice => Action::Practice,
                Intent::ReturnToMovie => Action::ReturnToMovie,
                Intent::StopMovie => Action::StopMovie,
                Intent::Advance if !self.view.practicing => Action::Advance,
                _ => {
                    let refusal = ui.global::<crate::PlayerMessages>().get_movie_refusal();
                    self.say(refusal.clone());
                    self.show_notice(refusal);
                    return;
                }
            };
            if self.player.request(action) {
                self.observe(ui, false);
            }
            return;
        }
        if let Some(choices) = &mut self.movie_choices {
            self.menu.invalidate();
            match intent {
                Intent::Back => self.movie_choices = None,
                Intent::NextMovie if choices.len() > 1 => choices.rotate_left(1),
                Intent::PlayMovie if !choices.is_empty() => {
                    if self.player.request(Action::WatchMovie(choices[0])) {
                        self.movie_choices = None;
                    }
                }
                _ => return,
            }
            self.observe(ui, false);
            return;
        }
        if intent == Intent::Back {
            self.cancel_switch_check();
        }
        self.clear_panel_focus();
        if let Some(accepted) = self.room_request(ui, intent) {
            if accepted {
                self.observe(ui, false);
            }
            return;
        }
        // A queued shortcut or activation cannot reach another page or
        // approve a destructive action. Confirmation has its own callback.
        if self.settings.showing() {
            if !settings::offers(intent) {
                return;
            }
        } else if (self.progress.confirming() || self.progress.page == progress::Page::SaveDetails)
            && intent != Intent::Back
            || self.progress.page == progress::Page::Progress
                && !matches!(
                    intent,
                    Intent::Back
                        | Intent::StateSlot
                        | Intent::Capture
                        | Intent::Load
                        | Intent::UndoLoad
                        | Intent::UndoSave
                        | Intent::Protect
                        | Intent::Movie
                        | Intent::Watch
                        | Intent::Restart
                )
            || !self.progress.offers_setting(intent)
        {
            return;
        }
        let stopped = matches!(self.view.phase, Phase::Paused | Phase::Interrupted)
            && self.view.pending == Pending::None;
        if stopped && (intent == Intent::Progress || self.progress.page == progress::Page::Progress)
        {
            self.retire_slot_notice();
            self.progress.save = if intent == Intent::Back && self.progress.asks(Question::Replace)
            {
                progress::SaveFeedback::Canceled
            } else {
                progress::SaveFeedback::None
            };
        }
        if intent != Intent::Controls {
            self.message = SharedString::default();
            self.volume.clear_note();
        }
        let accepted = match intent {
            Intent::OpenGame => return,
            Intent::Quit if self.idle() || self.view.problem == Problem::Worker => {
                self.closing = true;
                true
            }
            Intent::Settings if self.idle() => {
                self.settings.open();
                true
            }
            Intent::Back if self.settings.showing() => self.settings.back(),
            Intent::Setup => self.setup.open(&self.view),
            Intent::Paks => self.setup.open_paks(&self.view),
            Intent::Cheats => self.setup.open_cheats(&self.view),
            Intent::Keyboard | Intent::Controls => {
                self.keyboard
                    .open(&self.player, &self.view, intent == Intent::Controls)
            }
            Intent::FastLimit
            | Intent::SlowSpeed
            | Intent::FastAudio
            | Intent::Rewind
            | Intent::Background
                if self.speed_readable && self.row_saving.is_none() =>
            {
                let speed = self.player.speed();
                let next = match intent {
                    Intent::FastLimit => speed.next_fast_limit(),
                    Intent::SlowSpeed => speed.next_slow_speed(),
                    Intent::FastAudio => speed.toggle_fast_audio(),
                    Intent::Rewind => speed.toggle_rewind(),
                    _ => speed.toggle_background(),
                };
                let accepted = self.player.change_speed(&self.profile, next);
                self.save_row(intent, accepted)
            }
            Intent::ResumeGames if self.launch_readable && self.row_saving.is_none() => {
                let next = self.player.launch_settings().toggle_resume();
                let accepted = self.player.change_launch(&self.profile, next);
                self.save_row(intent, accepted)
            }
            Intent::TextSize if self.text_size_editable() => self.change_text_size(),
            Intent::Appearance
                if self.settings.showing()
                    && self.appearance_readable
                    && self.row_saving.is_none() =>
            {
                let next = self.player.appearance().next();
                let accepted = self.player.change_appearance(&self.profile, next);
                self.save_row(intent, accepted)
            }
            Intent::GameStart if self.row_saving.is_none() => {
                let accepted = self.player.change_game_start(&self.profile);
                self.save_row(intent, accepted)
            }
            Intent::ReopenLast if self.launch_readable && self.row_saving.is_none() => {
                let next = self.player.launch_settings().toggle_reopen();
                let accepted = self.player.change_launch(&self.profile, next);
                if accepted && next.reopen {
                    self.reopen.turn_on(&self.profile);
                }
                self.save_row(intent, accepted)
            }
            Intent::PictureScope
                if self.view.own_display.is_some() && self.row_saving.is_none() =>
            {
                let accepted = self.player.toggle_own_display(&self.profile);
                self.save_row(intent, accepted)
            }
            Intent::PictureScope if self.row_saving.is_none() => {
                self.progress.ask_repair(&self.view)
            }
            Intent::PictureDelete if self.row_saving.is_none() => {
                self.progress.ask(Question::PictureDelete, &self.view)
            }
            Intent::PictureSize
            | Intent::PictureCrop
            | Intent::PictureScaling
            | Intent::PictureLines
            | Intent::PictureFlashing
            | Intent::PictureResolution
                if self.display_editable() =>
            {
                let display = self.player.display();
                let next = match intent {
                    Intent::PictureSize => display.next_size(),
                    Intent::PictureCrop => display.next_crop(),
                    Intent::PictureLines => display.next_lines(),
                    Intent::PictureFlashing => display.toggle_soften_flashing(),
                    Intent::PictureResolution => display.toggle_double_resolution(),
                    _ => display.toggle_sharp(),
                };
                let accepted = self.player.change_display(&self.profile, next);
                self.save_row(intent, accepted)
            }
            Intent::PictureFlat if self.row_saving.is_none() => {
                let accepted = self.player.change_flat_shape(&self.profile);
                self.save_row(intent, accepted)
            }
            Intent::PictureWider if self.row_saving.is_none() => {
                let accepted = self.player.change_wider_view(&self.profile);
                self.save_row(intent, accepted)
            }
            Intent::Gamepads if self.gamepads.open(&self.view) => {
                self.ensure_timer(ui);
                true
            }
            Intent::CancelOpen => self.player.cancel_open(),
            Intent::Pause => self.player.request(Action::Pause),
            Intent::Advance => self.player.request(Action::Advance),
            Intent::ReviewCard => self.progress.ask(Question::Card, &self.view),
            Intent::Resume if self.can_resume() => self.player.request(Action::Resume),
            Intent::EndGame if stopped => self.end_game(),
            Intent::SwitchGames if stopped => self.show_switch(),
            Intent::SaveDetails if stopped && self.view.save_failures().next().is_some() => {
                self.progress.page = progress::Page::SaveDetails;
                true
            }
            Intent::Picture | Intent::Speed if stopped => self.progress.open_settings(
                &self.view,
                self.display_readable,
                self.speed_readable,
                intent,
            ),
            Intent::Starting if stopped && self.view.phase == Phase::Paused => {
                let first = progress::first_start_row(
                    self.speed_readable,
                    self.launch_readable,
                    ui.get_screen().game_start_editable,
                );
                self.progress.open_page(progress::Page::Starting, first);
                true
            }
            Intent::Progress if stopped => {
                self.progress.page = progress::Page::Progress;
                self.progress.select(Intent::Back);
                true
            }
            Intent::Back if stopped => {
                self.progress.back() || self.can_resume() && self.player.request(Action::Resume)
            }
            Intent::StateSlot if stopped && self.progress.page == progress::Page::Progress => {
                self.progress.focus = Intent::StateSlot;
                self.player.next_state_slot()
            }
            Intent::Capture if stopped && self.progress.page == progress::Page::Progress => {
                self.progress.focus = Intent::Capture;
                if self.view.protection != Protection::Off {
                    false
                } else if self.view.has_state {
                    self.progress.ask(Question::Replace, &self.view)
                } else {
                    self.request_shown(Action::CaptureState)
                }
            }
            Intent::Load if stopped && self.progress.page == progress::Page::Progress => {
                self.progress.focus = Intent::Load;
                self.request_shown(Action::LoadState)
            }
            Intent::UndoLoad if stopped && self.progress.page == progress::Page::Progress => {
                self.progress.focus = Intent::UndoLoad;
                self.request_shown(Action::UndoLoad)
            }
            Intent::UndoSave if stopped && self.progress.page == progress::Page::Progress => {
                self.progress.focus = Intent::UndoSave;
                self.player.request(Action::UndoSave)
            }
            Intent::Protect if stopped && self.progress.page == progress::Page::Progress => {
                self.progress.focus = Intent::Protect;
                let on = self.view.protection == Protection::Off;
                self.player.request(Action::ProtectState(on))
            }
            Intent::Watch
                if stopped
                    && self.progress.page == progress::Page::Progress
                    && self.view.phase == Phase::Paused
                    && self.view.room.is_none()
                    && self.view.movie != MovieStatus::Recording =>
            {
                self.progress.focus = Intent::Watch;
                self.menu.invalidate();
                self.movie_choices = Some(Player::movie_numbers(&self.profile));
                true
            }
            Intent::Movie
                if stopped
                    && self.progress.page == progress::Page::Progress
                    && self.view.room.is_none() =>
            {
                if self.view.movie == MovieStatus::Recording {
                    self.progress.focus = Intent::Movie;
                    self.player.request(Action::StopMovie)
                } else {
                    self.progress.ask(Question::Record, &self.view)
                }
            }
            Intent::Restart if stopped && self.progress.page == progress::Page::Progress => {
                self.progress.ask(Question::Restart, &self.view)
            }
            Intent::Retry if self.view.state_result == StateResult::RecoverRenderer => {
                self.request_shown(Action::LoadState)
            }
            Intent::QuickSave | Intent::QuickLoad | Intent::ContinueGame => {
                self.start_quick(ui, intent)
            }
            Intent::NextSlot => self.change_slot(ui, false),
            Intent::PreviousGame => self.start_previous(ui),
            Intent::PreviousSlot => self.change_slot(ui, true),
            Intent::Screenshot => self.take_screenshot(ui),
            Intent::Mute | Intent::Quieter | Intent::Louder | Intent::Volume => {
                self.change_volume(ui, intent)
            }
            Intent::Fullscreen if self.view.phase != Phase::Home => {
                ui.window().set_fullscreen(!ui.window().is_fullscreen());
                true
            }
            _ => false,
        };
        if !accepted {
            self.message = ui
                .global::<crate::PlayerMessages>()
                .get_action_unavailable();
        }
        self.observe(ui, false);
    }

    /// The field for the name is only on Game progress, but its press can
    /// come late.
    fn rename_state(&mut self, ui: &AppWindow, name: &str) {
        if self.picking
            || self.closing
            || self.progress.page != progress::Page::Progress
            || self.progress.confirming()
        {
            return;
        }
        self.retire_slot_notice();
        self.progress.save = progress::SaveFeedback::None;
        self.progress.focus = Intent::Rename;
        self.message = SharedString::default();
        if !self.player.request(Action::RenameState(name.to_owned())) {
            let text = ui.global::<crate::PlayerMessages>();
            self.message = text.get_action_unavailable();
        }
        self.observe(ui, false);
    }

    fn confirm(&mut self, ui: &AppWindow, key: u64) {
        if self.picking
            || self.closing
            || self.diagnostics.showing()
            || self.gamepads.showing()
            || self.keyboard.showing()
            || self.setup.showing()
        {
            return;
        }
        let now = Instant::now();
        let change = if self.progress.repair(&self.view, key, now) {
            let accepted = self.player.repair_own_display(&self.profile);
            Some((Intent::PictureScope, accepted))
        } else if self.progress.delete_picture(&self.view, key, now) {
            let accepted = self.player.delete_own_display(&self.profile);
            Some((Intent::PictureDelete, accepted))
        } else {
            None
        };
        if let Some((row, accepted)) = change {
            self.message = SharedString::default();
            if accepted {
                // The question has chosen the row for the focus.
                self.row_saving = Some(row);
            } else {
                self.message = ui
                    .global::<crate::PlayerMessages>()
                    .get_action_unavailable();
            }
            self.observe(ui, false);
            return;
        }
        let closes = self.progress.asks(Question::CloseUnkept);
        if let Some(action) = self.progress.review_action(&self.view, key, now) {
            self.message = SharedString::default();
            if !closes
                && self.next.is_some()
                && matches!(
                    action,
                    Action::Return {
                        discard_programming: true
                    } | Action::End { lose_place: true }
                )
            {
                self.confirm_switch_end(ui, action);
                self.observe(ui, false);
                return;
            }
            let copying = matches!(action, Action::CopySaves { .. });
            if self.request_shown(action) {
                // The window goes on closing once the game has ended.
                self.closing = closes;
                if copying {
                    self.progress.receipt = copies::Receipt::Submitted;
                }
            } else if copying {
                self.reject_copy(crate::CopyStatus::StartFailed);
            } else {
                self.message = ui
                    .global::<crate::PlayerMessages>()
                    .get_action_unavailable();
            }
            self.observe(ui, false);
        }
    }

    fn close(&mut self, ui: &AppWindow) {
        self.cancel_switch_check();
        if self.picking || self.diagnostics.working() {
            return;
        }
        self.movie_choices = None;
        if self.view.movie == MovieStatus::Watching {
            if self.view.pending == Pending::None {
                self.player.request(Action::StopMovie);
            }
            return;
        }
        match self.view.pending {
            Pending::Opening | Pending::Choosing | Pending::ConfirmingRecovery => {
                self.player.cancel_open();
            }
            Pending::None if self.view.phase == Phase::Home => {
                self.timer.stop();
                let _ = slint::quit_event_loop();
            }
            Pending::None if self.ending => {
                // A failed flush or unfinished guest programming leaves the
                // session live. Never issue a second End behind the user's back.
                self.ending = false;
                self.closing = false;
                self.message = ui.global::<crate::PlayerMessages>().get_still_open();
                self.publish_keys();
                self.project(ui);
            }
            Pending::None => {
                self.ending = self.request_shown(if self.view.room.is_some() {
                    Action::Return {
                        discard_programming: self.gives_up(),
                    }
                } else {
                    Action::End { lose_place: false }
                });
                if !self.ending {
                    self.closing = false;
                    self.message = ui.global::<crate::PlayerMessages>().get_could_not_end();
                    self.publish_keys();
                    self.project(ui);
                }
            }
            Pending::Returning => self.ending = true,
            _ => {}
        }
    }

    /// Follow the shown pictures from the choice to soften flashing until it
    /// is taken back or the game ends.
    fn follow_flashing(&mut self, ui: &AppWindow, phase: Phase) {
        if phase != Phase::Home && self.player.display().soften_flashing {
            self.flashing.get_or_insert_with(|| {
                let mut limiter = Limiter::default();
                // Count the first rise from a cleared game image.
                if self.picture.is_none() {
                    limiter.blank(0.);
                }
                (Instant::now(), limiter)
            });
        } else if self.flashing.take().is_some()
            && let Some(picture) = &self.picture
        {
            // The one on screen can be dimmed.
            ui.set_game_image(Image::from_rgba8(picture.clone()));
        }
    }

    fn assign_picture(
        &mut self,
        ui: &AppWindow,
        next: &mut Observation,
        elapsed: impl FnOnce(Instant) -> Duration,
    ) {
        let watching = next.movie == MovieStatus::Watching;
        let was_watching = self.view.movie == MovieStatus::Watching;
        if watching && !was_watching {
            self.paused_picture = self.picture.take();
            self.paused_wider = self.picture_wider;
        } else if was_watching && !watching {
            // Prefer any late readback of the original game. Otherwise
            // restore the suspended picture through the same flash limiter.
            self.away = away::Away::default();
            self.menu.invalidate();
            // The screen reader's last announcement outlives the timed notice.
            let refusal = ui.global::<crate::PlayerMessages>().get_movie_refusal();
            self.notice.take_if(|notice| notice.text == refusal);
            if self.told.0 == refusal {
                self.told.0 = SharedString::default();
            }
            let saved = self.paused_picture.take();
            if next.phase == Phase::Paused
                && matches!(next.frame, FrameUpdate::Unchanged)
                && let Some(image) = saved
            {
                self.picture_wider = self.paused_wider;
                ui.set_game_wider(self.picture_wider);
                self.picture = Some(image.clone());
                let shown = match &mut self.flashing {
                    Some((since, limiter)) => limiter.show(image, elapsed(*since).as_secs_f64()),
                    None => image,
                };
                ui.set_game_image(Image::from_rgba8(shown));
                return;
            }
        }
        let previous = self.view.revision;
        let current = next.revision;
        let retired = next.phase == Phase::Home
            || (current.session, current.timeline) != (previous.session, previous.timeline);
        self.follow_flashing(ui, next.phase);
        let delivery = std::mem::replace(&mut next.frame, FrameUpdate::Unchanged);
        match delivery {
            FrameUpdate::Replace(frame) if next.phase != Phase::Home => {
                let wider = frame.wider;
                if let Some(image) = video::convert(frame) {
                    self.picture_wider = wider;
                    ui.set_game_wider(wider);
                    self.picture = Some(image.clone());
                    let shown = match &mut self.flashing {
                        Some((since, limiter)) => {
                            limiter.show(image, elapsed(*since).as_secs_f64())
                        }
                        None => image,
                    };
                    ui.set_game_image(Image::from_rgba8(shown));
                } else {
                    self.picture = None;
                    ui.set_game_image(Image::default());
                    self.message = ui.global::<crate::PlayerMessages>().get_invalid_picture();
                }
            }
            FrameUpdate::Unchanged if !retired || self.view.phase == Phase::Home => {}
            _ => {
                self.picture = None;
                ui.set_game_image(Image::default());
                // A game can flash by turning its picture off, too.
                if let Some((since, limiter)) = &mut self.flashing {
                    limiter.blank(elapsed(*since).as_secs_f64());
                }
            }
        }
    }

    fn observe(&mut self, ui: &AppWindow, devices: bool) {
        if devices && std::mem::take(&mut self.gamepads_due) {
            self.player.open_gamepads();
        }
        let mut next = self.player.observe(devices);
        if next.problem == Problem::Worker {
            if self.view.problem != Problem::Worker {
                // A failed worker can no longer flush the game. Show the
                // uncertain outcome even when an End or Close was in flight.
                self.closing = false;
                self.ending = false;
                self.message = SharedString::default();
            }
        } else if next.quit_requested {
            self.closing = self.closing || self.may_close();
        }
        // A game with another player ends whether its progress could be written
        // or not. When it could not, say so before the window goes, if the player
        // was not asked.
        let lost = Problem::Room(RoomProblem::NotKept);
        if next.problem == lost && self.view.problem != lost && !self.loses() {
            self.closing = false;
            self.ending = false;
        }
        // A Close racing a copy cannot authorize another profile write or
        // dismiss the result. Copy-and-end retires only on worker success.
        if self.closing && !self.progress.allow_close(self.view.pending, next.pending) {
            self.closing = false;
        }
        if !Arc::ptr_eq(&next.archive_labels, &self.view.archive_labels) {
            let rows = next
                .archive_labels
                .iter()
                .map(|s| slint::StandardListViewItem::from(s.as_str()))
                .collect::<Vec<_>>();
            ui.set_archive_key(next.revision.request.to_string().into());
            ui.set_members(ModelRc::new(VecModel::from(rows)));
        }
        self.assign_picture(ui, &mut next, |since| since.elapsed());
        if next.phase == Phase::Home
            && self.view.phase != Phase::Home
            && ui.window().is_fullscreen()
        {
            ui.window().set_fullscreen(false);
        }
        if self.diagnostics.showing() {
            self.diagnostics
                .observe(ui, &self.player, &next, &mut self.closing);
        } else if next.phase != self.view.phase || next.pending != Pending::None {
            self.diagnostics.clear_focus();
        }
        // Keep the editor around until the matching write completes.
        // Don't dismiss a failure or unconfirmed replacement on a queued close.
        // A failed automatic stop can coincide with End. Keep the report
        // visible before either a queued close or a switch can leave Home.
        if next.movie.failed() && next.movie != self.view.movie {
            self.closing = false;
            self.ending = false;
            self.next = None;
            self.previous = None;
        }
        if self.closing
            && (next.card_install.is_some_and(cards::failed)
                || next
                    .edit_result
                    .is_some_and(|result| result != pinch64_player::EditResult::Saved))
        {
            self.closing = false;
        }
        if self.closing && next.pending != Pending::SavingSettings {
            self.gamepads.close(&mut self.player);
        }
        if next.phase != self.view.phase || next.pending != Pending::None {
            self.gamepads.clear_focus();
            self.setup.clear_focus();
            self.library.clear_focus();
            self.settings.clear_focus();
            self.rooms.clear_focus();
        }
        if let Some(pads) = self.gamepads.observe(&mut self.player, &next, devices) {
            if pads.key != ui.get_gamepads().key {
                self.menu.invalidate();
            }
            ui.set_gamepads(pads);
        }
        if let Some(import) = &mut self.recovery
            && !import.observe(&next, &mut self.closing)
        {
            self.recovery = None;
        }
        if self.setup.observe(ui, &next, self.closing) {
            self.menu.invalidate();
        }
        self.keyboard
            .reconcile(&mut self.player, &self.profile, &next, self.closing);
        if next.movie != MovieStatus::Watching {
            self.progress.reconcile(&next, self.closing);
        }
        self.settings.reconcile(&next, self.closing);
        if next.pending != Pending::SavingSettings
            && let Some(row) = self.row_saving.take()
        {
            let messages = ui.global::<crate::PlayerMessages>();
            let picture = matches!(
                row,
                Intent::PictureScope
                    | Intent::PictureSize
                    | Intent::PictureCrop
                    | Intent::PictureScaling
                    | Intent::PictureLines
                    | Intent::PictureFlashing
                    | Intent::PictureResolution
                    | Intent::PictureWider
                    | Intent::PictureFlat
                    | Intent::PictureDelete
            );
            match next.edit_result {
                Some(pinch64_player::EditResult::Failed | pinch64_player::EditResult::Invalid) => {
                    self.message_odd = !self.message_odd;
                    self.message = if row == Intent::PictureScope && next.display_problem.is_some()
                    {
                        messages.get_display_not_repaired()
                    } else if row == Intent::PictureDelete {
                        messages.get_display_not_deleted()
                    } else if row == Intent::GameStart && next.game_start_problem.is_some()
                        || row == Intent::PictureWider && next.wider_view_problem.is_some()
                    {
                        messages.get_start_not_reset()
                    } else if row == Intent::Appearance {
                        // Another window may already have changed the profile.
                        messages.get_appearance_not_saved()
                    } else if picture {
                        messages.get_display_not_saved()
                    } else {
                        messages.get_speed_not_saved()
                    };
                }
                Some(pinch64_player::EditResult::Unsynced) => {
                    self.message_odd = !self.message_odd;
                    self.message = if picture {
                        messages.get_display_unsynced()
                    } else {
                        messages.get_speed_unsynced()
                    };
                }
                // A worker failure explains itself.
                _ => {}
            }
            if row == Intent::Appearance {
                apply_appearance(ui, &self.player);
            }
            self.progress.row_saved(next.edit_result);
        }
        let started = next.movie != MovieStatus::Watching && self.recents.started(&next);
        let recents =
            next.movie != MovieStatus::Watching && self.recents.observe(&self.profile, &next);
        if started {
            self.player.release_transfer_overrides();
        }
        // A drive may have returned during play.
        if next.phase == Phase::Home && self.view.phase != Phase::Home {
            self.recents.look();
        }
        if recents {
            self.show_recents();
        }
        let enter_game = next.phase == Phase::Playing
            && next.pending == Pending::None
            && (self.view.phase != Phase::Playing || self.view.pending != Pending::None);
        let recorded = next.recorded_layout
            && (!self.view.recorded_layout
                || next.movie == MovieStatus::Watching && self.view.movie != MovieStatus::Watching);
        let voice_changed = next.voice != self.view.voice;
        let before = std::mem::replace(&mut self.view, next).phase;
        if recorded {
            self.tell(ui.global::<crate::PlayerMessages>().get_recorded_layout());
        }
        self.voice_notice(ui, voice_changed, before != Phase::Playing);
        self.offer_continue(ui, before);
        self.warn_refused_resolution(ui, before);
        // Last, since it can explain more. Game setup also shows the resolution.
        self.warn_changed_boot_code(ui, before);
        let enter_game = self.follow_room(ui) || enter_game;
        if self.listed_open
            && (self.view.phase != Phase::Home || self.view.pending == Pending::None)
        {
            self.listed_open = false;
            // A fast failure can end before Home ever showed it opening.
            // Open game carries the reason for screen readers.
            if self.view.phase == Phase::Home {
                ui.set_recent_focus(-2);
            }
        }
        if self.exit_after.observe(exit_after::Seen {
            phase: self.view.phase,
            pending: self.view.pending,
            problem: self.view.problem,
            copied: self.view.save_copy.is_some(),
            movie_failed: self.view.movie.failed(),
        }) {
            // Leave as a window close would, from Home.
            self.closing = true;
        }
        if self
            .start_fullscreen
            .observe(self.view.phase, self.view.pending)
            && !self.closing
        {
            ui.window().set_fullscreen(true);
        }
        self.reopen.observe(&self.view);
        if !self.view.menu_commands.is_empty() {
            self.reopen.give_up();
            self.previous = None;
            self.cancel_automatic_switch();
        }
        self.follow_going_on();
        self.advance_quick(ui);
        self.follow_focus();
        // The last of these to speak is the one that stays.
        self.finish_screenshot(ui);
        self.warn_unkept(ui);
        self.warn_unwritable(ui);
        self.settle_volume(ui, Instant::now());
        self.show_first_keys(ui);
        self.warn_short_fields(ui);
        self.warn_software(ui);
        self.awake.set(keeps_screen_on(
            self.view.phase,
            self.view.hold.is_some(),
            self.view.room.as_ref().is_some_and(RoomView::can_go_on),
            self.quick.is_some_and(QuickRun::hides_menu),
        ));
        self.follow_mouse(ui);
        self.rest_pointer(ui);
        self.updates.observe();
        self.open_with.observe();
        let home = self.view.phase == Phase::Home && self.view.pending == Pending::None;
        let interval = Duration::from_millis(if home && !self.diagnostics.working() {
            // A gamepad moves through Home only while the window has the focus.
            if self.focused
                && (self.player.has_gamepad() || self.player.controller_setup().is_some())
            {
                16
            } else {
                250
            }
        } else {
            8
        });
        if self.timer.running() && self.timer.interval() != interval {
            self.timer.set_interval(interval);
        }
        // A panel opened over Home, such as Gamepads, keeps its own buttons.
        let panel = self.picking
            || self.gamepads.showing()
            || self.keyboard.showing()
            || self.setup.showing()
            || self.library.showing()
            || self.rooms.showing()
            || self.settings.showing()
            || self.diagnostics.showing()
            || ui.get_showing_controls()
            || ui.get_report().step != crate::ReportStep::Closed;
        let leave = self
            .exit_after
            .gamepad_leaves(home, panel, self.view.problem);
        self.player.set_home_activate(leave);
        if leave {
            // A refused open never started the device timer.
            self.ensure_timer(ui);
        }
        self.ask_unkept_end(ui);
        self.project_sample(ui, devices);
        self.menu.sample(
            devices,
            self.focused && !self.native_picker() && !self.closing,
            self.modifiers,
            &mut self.view.menu_commands,
        );
        if !self.view.menu_commands.is_empty() {
            self.awake.gamepad_used();
        }
        // A gamepad leaves a launch failure as a window close would.
        if leave && self.view.menu_commands.contains(&MenuCommand::Activate) {
            self.view.menu_commands.clear();
            self.closing = true;
        }
        if enter_game && !self.closing {
            ui.invoke_focus_game();
        }
        self.game_focused = ui.get_game_focused();
        // A game can open from a context that was already blocked, such as a
        // file window, and then the gamepad has to hear of it.
        if self.keys.context(self.context()) || self.view.pending == Pending::Opening {
            self.publish_keys();
        }
        self.follow_games(ui);
        if self.closing {
            self.close(ui);
        }
    }

    /// Whether the picture rows other than their scope can change: no row is
    /// being saved, and their file could be read. That is the game's own if
    /// it has one, or else the shared one. A game whose own can't be used
    /// changes neither.
    fn display_editable(&self) -> bool {
        (self.display_readable || self.view.own_display == Some(true))
            && self.view.display_problem.is_none()
            && self.row_saving.is_none()
    }

    fn warn_unwritable(&mut self, ui: &AppWindow) {
        if self.view.phase == Phase::Playing
            && !self.away.hides_menu()
            && let Some(warning) = self.unwritable.take()
        {
            let brief = ui.global::<crate::PlayerMessages>().get_brief_portable();
            self.tell_fitting(warning, brief, quick::OFFER);
        }
    }

    fn project(&mut self, ui: &AppWindow) {
        self.project_sample(ui, false);
    }

    fn project_sample(&mut self, ui: &AppWindow, devices: bool) {
        // The list covers a question about lost progress, the game that the
        // other player of a room went on with, and a player that stopped.
        let covers = self.losing()
            || self.view.phase == Phase::Playing
            || self.view.problem == Problem::Worker;
        if self.folders.showing() && (self.closing || covers) {
            self.folders.abandon();
            self.picking = false;
            self.menu.invalidate();
        }
        // A canceled picker or menu can return us to the same Home screen.
        // It cannot make an earlier drag current again.
        if self.drop_offer.is_some() && !self.idle() {
            self.drop_offer = None;
        }
        // A result belongs to its session: leave none for object navigation.
        if !matches!(self.view.phase, Phase::Playing | Phase::Paused) {
            // A room that stopped can still be asked for a copy.
            let stopped = self.view.phase == Phase::Interrupted;
            if !stopped || self.rooms.copying == room::CopyStep::None {
                self.told.0 = SharedString::default();
            }
            self.notice = None;
        }
        let (notice, brief_notice) = if let Some(away) = self.away_notice(ui) {
            (away, SharedString::default())
        } else if let Some(current) = self.current_notice() {
            (current.text.clone(), current.brief.clone())
        } else {
            Default::default()
        };
        let view = &self.view;
        let text = ui.global::<crate::PlayerMessages>();
        let changed = view.save_blocked && feedback::progress_changed(view);
        let status = if !self.message.is_empty() {
            self.message.clone()
        } else if self.settings.showing() {
            // Not why a game didn't open, which Home still says.
            self.volume_status(ui)
        } else if changed {
            text.get_save_conflict()
        } else if view.save_blocked {
            text.get_write_save()
        } else if view.problem == Problem::None
            && view.card_risk != CardRisk::None
            && progress::card_warning(view).is_none()
        {
            text.get_card_risk()
        } else if matches!(view.problem, Problem::Room(problem) if problem != RoomProblem::NotKept)
            && view.phase == Phase::Home
        {
            // The panel that set the room up says it.
            SharedString::default()
        } else if view.problem == Problem::GameStopped && view.changed_boot_code {
            text.get_changed_game_stopped()
        } else if view.problem == Problem::GameStopped && view.may_be_cut_off {
            text.get_cut_off_game_stopped()
        } else if view.problem != Problem::None {
            problem_message(ui, view.problem)
        } else if self
            .switch_check
            .as_ref()
            .is_some_and(switch::Check::active)
        {
            text.get_switch_checking()
        } else {
            self.volume_status(ui)
        };
        let (speed, display) = (self.player.speed(), view.display);
        let screen = Screen {
            home: view.phase == Phase::Home,
            copied_folder: if view.phase == Phase::Home && view.problem == Problem::None {
                self.progress.receipt.result(view).folder
            } else {
                SharedString::default()
            },
            failed: view.problem == Problem::Worker,
            save_blocked: view.save_blocked,
            conflict: changed,
            save_alert: matches!(view.phase, Phase::Paused | Phase::Interrupted)
                && view.save_failures().next().is_some(),
            playing: view.phase == Phase::Playing,
            paused: view.phase == Phase::Paused,
            interrupted: view.phase == Phase::Interrupted,
            waiting: view.pending != Pending::None
                || self.quick.is_some()
                || self.away.hides_menu(),
            quick: self.quick.is_some_and(QuickRun::hides_menu) || self.away.hides_menu(),
            opening: view.pending == Pending::Opening,
            choosing: view.pending == Pending::Choosing,
            modal: self.picking || self.closing,
            full: ui.window().is_fullscreen(),
            no_audio: view.audio_unavailable,
            buffered: view.buffered_eeprom,
            rejected_write: view.eeprom_writes_busy != 0,
            memory_conflict: view.expansion_conflict,
            missing_pak: view.missing_save_card.unwrap_or_default() as i32,
            no_picture: matches!(view.picture, Picture::Missing | Picture::Refused),
            refused: view.picture == Picture::Refused,
            primary_missing: view.missing_gamepads & 1 != 0,
            pad_missing: view.missing_gamepads != 0,
            can_resume: self.can_resume(),
            can_retry: view.phase == Phase::Interrupted
                && view.state_result == StateResult::RecoverRenderer,
            picking_movie: self.movie_choices.is_some(),
            movie_choice: self
                .movie_choices
                .as_ref()
                .and_then(|v| v.first())
                .copied()
                .unwrap_or(0) as i32,
            more_movies: self.movie_choices.as_ref().is_some_and(|v| v.len() > 1),
            movie: match view.movie {
                MovieStatus::Watching => MovieState::Watching,
                MovieStatus::Recording => MovieState::Recording,
                // Watch closes the picker before the worker has replaced the
                // last result. Showing it again would repeat its live notice.
                _ if view.phase == Phase::Paused && view.pending == Pending::Pausing => {
                    MovieState::Off
                }
                MovieStatus::Complete => MovieState::Complete,
                MovieStatus::Differs(_) => MovieState::Differs,
                MovieStatus::Stopped => MovieState::Stopped,
                MovieStatus::WrongGame => MovieState::WrongGame,
                MovieStatus::WrongHardware => MovieState::WrongHardware,
                MovieStatus::WrongEngine => MovieState::WrongEngine,
                MovieStatus::WrongVersion => MovieState::WrongVersion,
                MovieStatus::TooLarge => MovieState::TooLarge,
                MovieStatus::Damaged => MovieState::Damaged,
                MovieStatus::Media => MovieState::Media,
                MovieStatus::Unsupported => MovieState::Unsupported,
                MovieStatus::Renderer => MovieState::Renderer,
                MovieStatus::Unreadable => MovieState::Unreadable,
                MovieStatus::Off => MovieState::Off,
                MovieStatus::Saved(_) => MovieState::Saved,
                MovieStatus::Limit(_) => MovieState::Limit,
                MovieStatus::Empty => MovieState::Empty,
                MovieStatus::Mouse => MovieState::Mouse,
                MovieStatus::UnreadSpeech => MovieState::UnreadSpeech,
                MovieStatus::TransferPak => MovieState::Transfer,
                MovieStatus::Cheats => MovieState::Cheats,
                MovieStatus::Wider => MovieState::Wider,
                MovieStatus::Boot => MovieState::Boot,
                MovieStatus::Full => MovieState::Full,
                MovieStatus::Storage => MovieState::Storage,
                MovieStatus::Failed => MovieState::Failed,
            },
            practicing: view.practicing,
            practice_failed: view.practice_failed,
            movie_matched: view.movie_position.map_or(0, |(n, _)| n as i32),
            movie_total: view.movie_position.map_or(0, |(_, n)| n as i32),
            movie_number: match view.movie {
                MovieStatus::Differs(n) | MovieStatus::Saved(n) | MovieStatus::Limit(n) => n as i32,
                _ => 0,
            },
            holding: view.hold.is_some(),
            held_fields: view
                .hold
                .map_or(0, |hold| hold.fields.min(i32::MAX as u64) as i32),
            held_blank: view.hold.is_some_and(|hold| hold.blank),
            fast_forward: view.fast_forward.is_some(),
            slow_motion: view.slow_motion && view.fast_forward.is_none(),
            fast_limit: i32::from(speed.fast_limit),
            slow_speed: i32::from(speed.slow_speed),
            fast_audio: speed.fast_audio,
            rewind: speed.rewind,
            rewinding: view
                .rewind
                .map_or(Rewinding::No, |rewind| match rewind.stopped {
                    None => Rewinding::Back,
                    Some(RewindStop::Off) => Rewinding::Off,
                    Some(RewindStop::Oldest) => Rewinding::Oldest,
                    Some(RewindStop::Progress) => Rewinding::Progress,
                    Some(RewindStop::Failed) => Rewinding::Failed,
                }),
            rewound: view.rewind.map_or(0, |rewind| rewind.seconds as i32),
            background: speed.background,
            volume: view.volume.level().into(),
            muted: view.volume.muted(),
            text_size: self.player.text_size().percent().into(),
            text_size_editable: self.text_size_editable(),
            appearance_readable: self.appearance_readable,
            notice,
            brief_notice,
            told: self.told.0.clone(),
            told_odd: self.told.1,
            cheats: view
                .cheats
                .as_ref()
                .is_some_and(|cheats| !cheats.list.cheats().is_empty()),
            speed_editable: self.speed_readable && self.row_saving.is_none(),
            resumes: self.player.launch_settings().resume,
            reopens: self.player.launch_settings().reopen,
            game_start: match (view.game_start, view.game_start_problem) {
                (Some(start), _) => start.into(),
                (None, Some(Unusable::Damaged)) => GameStart::Damaged,
                (None, Some(Unusable::Newer)) => GameStart::Newer,
                (None, Some(Unusable::Unread) | None) => GameStart::Unreadable,
            },
            game_start_editable: self.row_saving.is_none()
                && (view.game_start.is_some()
                    || matches!(
                        view.game_start_problem,
                        Some(Unusable::Damaged | Unusable::Newer)
                    )),
            can_switch: self.can_switch(),
            keeps_place: self.keeps_place(),
            launch_editable: self.launch_readable && self.row_saving.is_none(),
            picture_scope: match view.own_display {
                Some(true) => PictureScope::ThisGame,
                Some(false) if view.own_display_kept => PictureScope::OwnKept,
                Some(false) => PictureScope::EveryGame,
                None => match view.display_problem {
                    Some(Unusable::Damaged) => PictureScope::Damaged,
                    Some(Unusable::Newer) => PictureScope::Newer,
                    Some(Unusable::Unread) | None => PictureScope::Unreadable,
                },
            },
            picture_size: match display.size {
                pinch64_player::PictureSize::Fit => PictureSize::Fit,
                pinch64_player::PictureSize::Whole => PictureSize::Whole,
                pinch64_player::PictureSize::Stretch => PictureSize::Stretch,
            },
            crop: display.crop.into(),
            sharp: display.sharp,
            lines: match display.lines {
                pinch64_player::TelevisionLines::Off => TelevisionLines::Off,
                pinch64_player::TelevisionLines::Light => TelevisionLines::Light,
                pinch64_player::TelevisionLines::Strong => TelevisionLines::Strong,
            },
            soften_flashing: display.soften_flashing,
            resolution: game_resolution(view),
            display_editable: self.display_editable(),
            flat_shape: view.wider_view.is_some_and(|v| v.enabled && v.flat_shape),
            wider_view: match (view.wider_view.map(|v| v.enabled), view.wider_view_problem) {
                (Some(false), _) => WiderView::Off,
                (Some(true), _) => WiderView::On,
                (None, Some(Unusable::Damaged)) => WiderView::Damaged,
                (None, Some(Unusable::Newer)) => WiderView::Newer,
                (None, Some(Unusable::Unread) | None) => WiderView::Unreadable,
            },
            wider_view_editable: self.row_saving.is_none()
                && (view.wider_view.is_some()
                    || matches!(
                        view.wider_view_problem,
                        Some(Unusable::Damaged | Unusable::Newer)
                    )),
            speed: view
                .fast_forward
                .and_then(|fast| fast.speed)
                .map_or_else(SharedString::default, |speed| format!("{speed:.1}").into()),
            status,
            status_odd: self.message_odd,
            launch_failed: self.exit_after.gamepad_leaves(
                view.phase == Phase::Home && view.pending == Pending::None,
                // The file picker leaves the Home card in view.
                self.picking,
                view.problem,
            ),
        };
        let recovery = self
            .recovery
            .as_ref()
            .map(|import| import.project(view))
            .unwrap_or_default();
        if ui.get_recovery() != recovery {
            self.menu.invalidate();
            ui.set_recovery(recovery);
        }
        let speed = self.player.speed();
        let fast_pad = speed.shortcuts[pinch64_player::speed::Shortcut::FastForward as usize];
        if ui.get_fast_pad() != i32::from(fast_pad) {
            ui.set_fast_pad(i32::from(fast_pad));
        }
        if self.view.movie == MovieStatus::Watching && self.view.phase == Phase::Paused {
            ui.set_fast_key(crate::input::speed_label(speed.fast_key).into());
        }
        let pad = speed.shortcuts[pinch64_player::speed::Shortcut::FrameAdvance as usize];
        if ui.get_advance_pad() != i32::from(pad) {
            ui.set_advance_pad(i32::from(pad));
        }
        let hotkeys = speed.hotkeys;
        if self.hotkeys != Some(hotkeys) {
            self.hotkeys = Some(hotkeys);
            ui.set_hotkeys(keyboard::hotkey_keys(hotkeys));
            let advance = hotkeys[pinch64_player::speed::Hotkey::FrameAdvance as usize];
            ui.set_advance_key(crate::input::speed_label(advance).into());
        }
        self.updates.project(ui);
        self.open_with.project(ui);
        if self.rooms.project(ui) {
            self.menu.invalidate();
        }
        if self.settings.project(ui) {
            self.menu.invalidate();
        }
        if self.library.project(ui, self.window_active(ui)) {
            self.menu.invalidate();
        }
        if self.folders.project(ui) {
            self.menu.invalidate();
        }
        if self.keyboard.project(ui) {
            self.menu.invalidate();
        }
        if self.diagnostics.project(ui) {
            self.menu.invalidate();
        }
        if screen.paused || screen.interrupted {
            let mut progress = self.progress.project(view);
            if self.progress.page == progress::Page::Switch && self.recents.first_other().is_none()
            {
                // No row can take the focus.
                progress.focus = Intent::Back;
            }
            if self.progress.page == progress::Page::SaveDetails {
                progress.details = feedback::details(ui, &self.profile, view);
            }
            self.menu
                .project(ui, progress, devices.then_some(&view.menu_commands));
            if self.state_picture != view.state_picture {
                self.state_picture.clone_from(&view.state_picture);
                ui.set_state_picture(self.state_picture.as_ref().map_or_else(
                    Image::default,
                    |picture| {
                        let (width, height) = picture.size();
                        Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(
                            picture.rgba(),
                            width,
                            height,
                        ))
                    },
                ));
            }
        }
        if ui.get_screen() != screen {
            ui.set_screen(screen);
        }
        // After the check above has shown what it found.
        self.find_moved();
        self.project_recent_picture(ui);
    }
}

// The Windows package runner has no Vulkan device.
#[cfg(slint_inspection)]
#[cfg_attr(windows, ignore = "requires a Windows Vulkan device")]
#[test]
fn a_game_can_lose_its_own_picture_settings_and_buttons_after_a_question() {
    use crate::guest;
    use i_slint_backend_testing::ElementHandle;
    use setup::folder::tests::{connect, press};
    i_slint_backend_testing::init_no_event_loop();
    let folder = tempfile::tempdir().unwrap();
    let (profile, game) = (folder.path().join("profile"), folder.path().join("a.z64"));
    std::fs::write(&game, guest::rom(guest::vi_ntsc(0x10_0000))).unwrap();
    let (ui, app) = connect(&profile, false, None);
    let until = |done: &dyn Fn() -> bool| {
        let begun = Instant::now();
        while !done() {
            assert!(begun.elapsed().as_secs() < 60);
            app.borrow_mut().observe(&ui, false);
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let opened = app
        .borrow_mut()
        .player
        .open(game, profile.clone(), true, false);
    assert!(opened);
    until(&|| {
        let view = &app.borrow().view;
        view.phase == Phase::Paused || view.problem != Problem::None
    });
    if app.borrow().view.problem == Problem::Renderer && std::env::var_os("CI").is_none() {
        eprintln!("skipped: no Vulkan device");
        app.borrow_mut().closing = true;
        drop(Desktop::finish(app));
        return;
    }
    assert_eq!(app.borrow().view.problem, Problem::None);
    let saved = || {
        until(&|| {
            let app = app.borrow();
            app.view.pending == Pending::None && app.row_saving.is_none()
        })
    };
    let usable = |label: &str| {
        ElementHandle::find_by_accessible_label(&ui, label)
            .any(|row| row.accessible_enabled() == Some(true))
    };
    let record = |kind: &str| {
        let mut files = std::fs::read_dir(&profile).unwrap();
        files.find_map(|file| {
            let path = file.unwrap().path();
            let name = path.file_name()?.to_str()?;
            (name.starts_with(kind) && name.ends_with(".bin")).then_some(path)
        })
    };

    const PICTURE: &str = "Delete this game’s own picture settings";
    // The pause menu shows only its first rows here.
    ui.invoke_request(Intent::Picture);
    press(&ui, "Picture settings · Every game");
    saved();
    press(&ui, &format!("{PICTURE}…"));
    press(&ui, "Cancel");
    let path = record("display-").unwrap();
    // Another window changes them during the question, so they stay.
    let seen = std::fs::read(&path).unwrap();
    let mut other = seen.clone();
    *other.last_mut().unwrap() ^= 1;
    for (bytes, deleted) in [(&other, false), (&seen, true)] {
        press(&ui, &format!("{PICTURE}…"));
        std::fs::write(&path, bytes).unwrap();
        until(&|| usable(PICTURE));
        press(&ui, PICTURE);
        saved();
        assert_eq!(path.exists(), !deleted);
        let told = ui.get_screen().status;
        assert_eq!(told.contains("Couldn’t delete the picture"), !deleted);
        if !deleted {
            assert_eq!(&std::fs::read(&path).unwrap(), bytes);
            ui.invoke_request(Intent::Picture);
        }
    }
    assert!(usable("Picture settings · Every game") && !usable(&format!("{PICTURE}…")));
    press(&ui, "Back to pause menu");

    const BUTTONS: &str = "Delete this game’s own buttons";
    ui.invoke_request(Intent::Gamepads);
    press(&ui, "Controller 3 controls");
    press(&ui, "Buttons · Every game");
    until(&|| usable("Buttons · This game"));
    let path = record("gamepads-").unwrap();
    press(&ui, &format!("{BUTTONS}…"));
    press(&ui, "Cancel");
    assert!(path.exists());
    press(&ui, &format!("{BUTTONS}…"));
    press(&ui, BUTTONS);
    until(&|| usable("Buttons · Every game"));
    assert!(!path.exists() && !usable(&format!("{BUTTONS}…")));
    app.borrow_mut().closing = true;
    drop(Desktop::finish(app));
}

#[cfg(slint_inspection)]
#[test]
fn each_state_that_could_not_be_kept_is_reported_once() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let ui = AppWindow::new().unwrap();
    let startup = crate::startup::Startup {
        profile: root.path().to_owned(),
        brand: None,
        game: None,
        portable: false,
        exit_after_game: false,
        fullscreen: false,
        add_on: None,
    };
    let app = Desktop::connect(&ui, startup).unwrap();
    const UNKEPT: &str = "State saved until you end the game. Check the profile folder.";
    const LOST: &str =
        "Couldn’t keep a state of that game or where it ended. Check the profile folder.";
    for (phase, pending, blocked, failure, told) in [
        (Phase::Playing, Pending::None, false, 0, ""),
        (Phase::Playing, Pending::CapturingState, false, 1, ""),
        (Phase::Playing, Pending::None, false, 1, UNKEPT),
        (Phase::Playing, Pending::None, false, 1, ""),
        (Phase::Paused, Pending::None, false, 2, UNKEPT),
        (Phase::Playing, Pending::None, false, 0, ""),
        // A reason that needs an action is not covered.
        (Phase::Paused, Pending::None, true, 3, ""),
        (Phase::Interrupted, Pending::None, false, 3, ""),
        (Phase::Home, Pending::None, false, 3, LOST),
        (Phase::Home, Pending::None, false, 3, ""),
    ] {
        let desktop = &mut *app.borrow_mut();
        desktop.view.phase = phase;
        desktop.view.pending = pending;
        desktop.view.save_blocked = blocked;
        desktop.view.state_unkept = failure;
        desktop.told.0 = SharedString::default();
        desktop.warn_unkept(&ui);
        assert_eq!(desktop.told.0, told, "{phase:?} {pending:?} {failure}");
    }
    app.borrow_mut().view.phase = Phase::Home;
    Desktop::finish(app).unwrap();
}

#[test]
fn picture_rows_follow_the_file_in_use() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let profile = root.path().to_owned();
    let ui = AppWindow::new().unwrap();
    let startup = crate::startup::Startup {
        profile,
        brand: None,
        game: None,
        portable: false,
        exit_after_game: false,
        fullscreen: false,
        add_on: None,
    };
    let app = Desktop::connect(&ui, startup).unwrap();
    for (own, readable, scope, editable) in [
        (Some(true), true, PictureScope::ThisGame, true),
        (Some(false), true, PictureScope::EveryGame, true),
        (Some(false), true, PictureScope::OwnKept, true),
        // A change meant for the game must not reach every other one.
        (None, true, PictureScope::Damaged, false),
        (None, true, PictureScope::Newer, false),
        (None, true, PictureScope::Unreadable, false),
        // The shared file can't be read, which a game's own doesn't need.
        (Some(true), false, PictureScope::ThisGame, true),
        (Some(false), false, PictureScope::EveryGame, false),
        (None, false, PictureScope::Unreadable, false),
    ] {
        let desktop = &mut *app.borrow_mut();
        desktop.display_readable = readable;
        desktop.view.own_display = own;
        desktop.view.own_display_kept = scope == PictureScope::OwnKept;
        desktop.view.display_problem = match scope {
            PictureScope::Damaged => Some(Unusable::Damaged),
            PictureScope::Newer => Some(Unusable::Newer),
            PictureScope::Unreadable => Some(Unusable::Unread),
            _ => None,
        };
        desktop.view.display = pinch64_player::DisplaySettings::default().next_crop();
        desktop.project(&ui);
        let screen = ui.get_screen();
        assert_eq!((screen.picture_scope, screen.crop), (scope, 2), "{own:?}");
        assert_eq!(screen.display_editable, editable, "{own:?} {readable}");
    }
    for (chosen, scale, refused, shown) in [
        (false, Some(1), false, GameResolution::Original),
        (true, Some(2), false, GameResolution::Double),
        (true, Some(1), false, GameResolution::DoubleNext),
        (false, Some(2), false, GameResolution::OriginalNext),
        (true, Some(1), true, GameResolution::DoubleRefused),
        (false, Some(1), true, GameResolution::Original),
        // Nothing draws the game, so only the choice is known.
        (true, None, false, GameResolution::Double),
        (false, Some(0), false, GameResolution::Original),
    ] {
        let desktop = &mut *app.borrow_mut();
        desktop.view.display.double_resolution = chosen;
        desktop.view.double_refused = refused;
        desktop.view.vulkan = scale.map(|render_scale| pinch64_player::VulkanDevice {
            render_scale,
            ..Default::default()
        });
        desktop.project(&ui);
        let resolution = ui.get_screen().resolution;
        assert_eq!(resolution, shown, "{chosen} {scale:?} {refused}");
    }
    Desktop::finish(app).unwrap();
}

#[test]
fn a_dimmed_picture_gets_its_brightness_back_with_the_choice() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let connect = || {
        let ui = AppWindow::new().unwrap();
        let startup = crate::startup::Startup {
            profile: root.path().to_owned(),
            brand: None,
            game: None,
            portable: false,
            exit_after_game: false,
            fullscreen: false,
            add_on: None,
        };
        let app = Desktop::connect(&ui, startup).unwrap();
        (ui, app)
    };
    let off = pinch64_player::DisplaySettings::default();
    let on = off.toggle_soften_flashing();
    on.save(root.path(), off).unwrap();
    let (ui, app) = connect();
    for (phase, follows) in [(Phase::Paused, true), (Phase::Home, false)] {
        let desktop = &mut *app.borrow_mut();
        desktop.follow_flashing(&ui, phase);
        assert_eq!(desktop.flashing.is_some(), follows, "{phase:?}");
    }
    Desktop::finish(app).unwrap();

    off.save(root.path(), on).unwrap();
    let (ui, app) = connect();
    {
        let desktop = &mut *app.borrow_mut();
        let mut picture = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(2, 2);
        // The one on screen is dimmed to black.
        ui.set_game_image(Image::from_rgba8(picture.clone()));
        picture.make_mut_bytes().fill(255);
        desktop.picture = Some(picture);
        desktop.flashing = Some((Instant::now(), Limiter::default()));
        desktop.follow_flashing(&ui, Phase::Paused);
        assert!(desktop.flashing.is_none());
        let shown = ui.get_game_image().to_rgba8().unwrap();
        assert_eq!(shown.as_bytes(), [255; 16]);
    }
    Desktop::finish(app).unwrap();
}

#[test]
fn a_game_that_opens_says_where_it_can_go_on() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let ui = AppWindow::new().unwrap();
    let startup = crate::startup::Startup {
        profile: root.path().to_owned(),
        brand: None,
        game: None,
        portable: false,
        exit_after_game: false,
        fullscreen: false,
        add_on: None,
    };
    let app = Desktop::connect(&ui, startup).unwrap();
    // The game still opened, at its own resolution. This matters more than
    // the offer to continue, which the pause menu has too.
    for (before, phase, refused, told) in [
        (Phase::Home, Phase::Playing, true, true),
        (Phase::Home, Phase::Paused, true, true),
        (Phase::Home, Phase::Playing, false, false),
        (Phase::Paused, Phase::Playing, true, false),
        (Phase::Playing, Phase::Home, true, false),
    ] {
        let desktop = &mut *app.borrow_mut();
        desktop.message = SharedString::default();
        desktop.told.0 = SharedString::default();
        desktop.view.phase = phase;
        desktop.view.double_refused = refused;
        desktop.warn_refused_resolution(&ui, before);
        let heard = desktop
            .told
            .0
            .starts_with("Double resolution couldn’t start");
        assert_eq!(heard, told, "{before:?} {phase:?} {refused}");
    }
    {
        // The pause menu's status has to say why the game waits.
        let desktop = &mut *app.borrow_mut();
        desktop.message = SharedString::default();
        desktop.view.phase = Phase::Paused;
        desktop.view.card_risk = CardRisk::Format(2);
        desktop.warn_refused_resolution(&ui, Phase::Home);
        assert_eq!(desktop.message, "");
        desktop.view.card_risk = CardRisk::None;
    }
    app.borrow_mut().view.double_refused = false;
    app.borrow_mut().message = SharedString::default();
    for (picture, missing, refused) in [
        (Picture::Missing, true, false),
        (Picture::Refused, true, true),
        (Picture::Shown, false, false),
    ] {
        let desktop = &mut *app.borrow_mut();
        desktop.view.picture = picture;
        desktop.project(&ui);
        let screen = ui.get_screen();
        assert_eq!((screen.no_picture, screen.refused), (missing, refused));
    }
    for (before, phase, changed, point, told) in [
        (Phase::Home, Phase::Playing, true, false, true),
        (Phase::Home, Phase::Playing, false, false, false),
        (Phase::Home, Phase::Paused, true, false, true),
        // It has run here before.
        (Phase::Home, Phase::Playing, true, true, false),
        (Phase::Paused, Phase::Playing, true, false, false),
    ] {
        let desktop = &mut *app.borrow_mut();
        desktop.told.0 = SharedString::default();
        desktop.view.phase = phase;
        desktop.view.changed_boot_code = changed;
        desktop.view.left_off = point.then(|| "2026-12-22 17:05".into());
        desktop.warn_changed_boot_code(&ui, before);
        let heard = desktop
            .told
            .0
            .starts_with("This game’s start-up code is changed or damaged");
        assert_eq!(heard, told, "{before:?} {phase:?} {changed} {point}");
    }
    {
        // As for the resolution.
        let desktop = &mut *app.borrow_mut();
        desktop.message = SharedString::default();
        desktop.view.phase = Phase::Paused;
        desktop.view.changed_boot_code = true;
        desktop.view.card_risk = CardRisk::Format(2);
        desktop.warn_changed_boot_code(&ui, Phase::Home);
        assert_eq!(desktop.message, "");
        desktop.view.card_risk = CardRisk::None;
        desktop.warn_changed_boot_code(&ui, Phase::Home);
        assert!(desktop.message.starts_with("This game’s start-up code"));
        desktop.message = SharedString::default();
    }
    const CHANGED: &str =
        "The game stopped unexpectedly. Its start-up code is changed or damaged, which can be why.";
    for (changed, cut_off, status) in [
        (false, false, "The game stopped unexpectedly."),
        (
            false,
            true,
            "The game stopped unexpectedly. Its file may be incomplete. Try another copy of it.",
        ),
        (true, false, CHANGED),
        (true, true, CHANGED),
    ] {
        let desktop = &mut *app.borrow_mut();
        desktop.message = SharedString::default();
        desktop.view.phase = Phase::Interrupted;
        desktop.view.problem = Problem::GameStopped;
        desktop.view.changed_boot_code = changed;
        desktop.view.may_be_cut_off = cut_off;
        desktop.project(&ui);
        assert_eq!(ui.get_screen().status, status);
    }
    app.borrow_mut().view.problem = Problem::None;
    app.borrow_mut().view.changed_boot_code = false;
    app.borrow_mut().view.may_be_cut_off = false;
    const OFFER: &str = "Pause to continue where you left off";
    for (before, phase, point, notice) in [
        (Phase::Home, Phase::Playing, true, OFFER),
        (Phase::Home, Phase::Playing, false, ""),
        // The pause menu has the row.
        (Phase::Home, Phase::Paused, true, ""),
        (Phase::Paused, Phase::Playing, true, ""),
    ] {
        let desktop = &mut *app.borrow_mut();
        desktop.notice = None;
        desktop.view.phase = phase;
        desktop.view.left_off = point.then(|| "2026-12-22 17:05".into());
        desktop.offer_continue(&ui, before);
        assert_eq!(desktop.notice(), notice, "{before:?} {phase:?} {point}");
    }
    // It does not reach the next game.
    {
        let desktop = &mut *app.borrow_mut();
        desktop.view.phase = Phase::Playing;
        desktop.offer_continue(&ui, Phase::Home);
        desktop.project(&ui);
        assert_eq!(ui.get_screen().notice, OFFER);
        desktop.view.phase = Phase::Home;
        desktop.project(&ui);
        desktop.view.phase = Phase::Playing;
        desktop.project(&ui);
        assert_eq!(ui.get_screen().notice, "");
        desktop.view.phase = Phase::Home;
    }
    Desktop::finish(app).unwrap();
}

#[cfg(all(test, slint_inspection))]
#[test]
fn starting_playback_does_not_announce_the_previous_movie_result() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let (ui, app) = setup::folder::tests::connect(root.path(), false, None);
    let mut desktop = app.borrow_mut();
    desktop.view.phase = Phase::Paused;
    desktop.view.movie = MovieStatus::Saved(1);
    desktop.project(&ui);
    let saved = || {
        i_slint_backend_testing::ElementHandle::find_by_accessible_label(
            &ui,
            "Movie saved in movies/1",
        )
        .next()
        .is_some()
    };
    assert!(saved());
    desktop.movie_choices = Some(vec![1]);
    desktop.project(&ui);
    assert!(!saved());
    desktop.movie_choices = None;
    desktop.view.pending = Pending::Pausing;
    desktop.project(&ui);
    assert!(!saved());
}

#[cfg(all(test, slint_inspection))]
#[test]
fn movie_progress_shortcuts_explain_how_to_return_to_the_game() {
    use i_slint_backend_testing::ElementHandle;

    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let (ui, app) = setup::folder::tests::connect(root.path(), false, None);
    for practicing in [false, true] {
        for phase in [Phase::Playing, Phase::Paused] {
            for command in [
                MenuCommand::QuickLoad,
                MenuCommand::QuickSave,
                MenuCommand::NextSlot,
            ] {
                let previous = {
                    let mut desktop = app.borrow_mut();
                    desktop.view.phase = phase;
                    desktop.view.movie = MovieStatus::Watching;
                    desktop.view.practicing = practicing;
                    desktop.notice = None;
                    desktop.project(&ui);
                    desktop.told.1
                };
                if phase == Phase::Playing {
                    ui.invoke_focus_game();
                }
                i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(320));
                // Controller shortcuts dispatch the player's bound keys to Slint.
                menu::navigate(&ui, phase, Pending::None, vec![command]);
                let mut desktop = app.borrow_mut();
                desktop.project(&ui);
                let message = "Choose Stop movie to return to your game.";
                assert_eq!(
                    desktop.told.0, message,
                    "{phase:?} {practicing} {command:?}"
                );
                assert_ne!(desktop.told.1, previous);
                assert!(desktop.quick.is_none());
                assert_eq!(ui.get_screen().notice, message);
                assert!(
                    ElementHandle::find_by_accessible_label(&ui, message).any(|item| item
                        .size()
                        .width
                        > 0.
                        && item.size().height > 0.)
                );
            }
        }
    }
    // Stop returns to a paused game, even if the visible notice already expired.
    for expired in [false, true] {
        let mut desktop = app.borrow_mut();
        desktop.view.movie = MovieStatus::Watching;
        desktop.request(&ui, Intent::QuickLoad);
        if expired {
            desktop.notice = None;
        }
        let mut stopped = desktop.player.observe(false);
        stopped.phase = Phase::Paused;
        stopped.movie = MovieStatus::Stopped;
        desktop.assign_picture(&ui, &mut stopped, |since| since.elapsed());
        desktop.view = stopped;
        desktop.project(&ui);
        assert!(ui.get_screen().notice.is_empty());
        assert!(ui.get_screen().told.is_empty());
        assert!(
            ElementHandle::find_by_accessible_label(
                &ui,
                "Choose Stop movie to return to your game."
            )
            .next()
            .is_none()
        );
    }
    Desktop::finish(app).unwrap();
}

#[test]
fn a_page_accepts_only_its_rows() {
    i_slint_backend_testing::init_no_event_loop();
    let root = tempfile::tempdir().unwrap();
    let ui = AppWindow::new().unwrap();
    let startup = crate::startup::Startup {
        profile: root.path().to_owned(),
        brand: None,
        game: None,
        portable: false,
        exit_after_game: false,
        fullscreen: false,
        add_on: None,
    };
    let app = Desktop::connect(&ui, startup).unwrap();
    for (page, row, reaches) in [
        (progress::Page::Progress, Intent::StateSlot, true),
        (progress::Page::SaveDetails, Intent::StateSlot, false),
        (progress::Page::Progress, Intent::UndoLoad, true),
        (progress::Page::SaveDetails, Intent::UndoLoad, false),
        (progress::Page::Progress, Intent::UndoSave, true),
        (progress::Page::SaveDetails, Intent::UndoSave, false),
        (progress::Page::Progress, Intent::Protect, true),
        (progress::Page::SaveDetails, Intent::Protect, false),
        (progress::Page::Speed, Intent::Rewind, true),
        (progress::Page::Speed, Intent::PictureCrop, false),
        (progress::Page::Speed, Intent::EndGame, false),
        (progress::Page::Starting, Intent::Background, true),
        (progress::Page::Starting, Intent::Rewind, false),
        (progress::Page::Picture, Intent::PictureCrop, true),
        (progress::Page::Picture, Intent::Rewind, false),
        (progress::Page::Progress, Intent::Rewind, false),
    ] {
        let desktop = &mut *app.borrow_mut();
        desktop.view.phase = Phase::Paused;
        desktop.progress.page = page;
        desktop.progress.focus = Intent::Back;
        desktop.request(&ui, row);
        // Only a request that is taken looks at the player again, which
        // has no game and returns to the first page.
        let taken = desktop.progress.page == progress::Page::Menu;
        assert_eq!(taken, reaches, "{page:?}");
    }
    app.borrow_mut().view.phase = Phase::Home;
    Desktop::finish(app).unwrap();
}

#[test]
fn the_screen_stays_on_only_while_the_game_goes_on_by_itself() {
    use Phase::*;
    assert!(keeps_screen_on(Playing, false, false, false));
    // Frame advance, and a room that asks whether to go on, can wait for hours.
    assert!(!keeps_screen_on(Playing, true, false, false));
    assert!(!keeps_screen_on(Playing, false, true, false));
    assert!(!keeps_screen_on(Paused, false, false, false));
    // A quick load that goes back to play.
    assert!(keeps_screen_on(Paused, false, false, true));
    assert!(!keeps_screen_on(Home, false, false, false));
    assert!(!keeps_screen_on(Interrupted, false, false, true));
}
