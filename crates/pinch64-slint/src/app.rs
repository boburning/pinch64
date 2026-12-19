// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use pinch64_player::{
    Action, CardRisk, FrameUpdate, MenuCommand, Observation, Pending, Phase, Picture, Player,
    Problem, StateResult,
};
use slint::winit_030::winit::event::{ElementState, WindowEvent};
use slint::winit_030::winit::keyboard::{ModifiersState, PhysicalKey};
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{
    CloseRequestResponse, ComponentHandle, Image, ModelRc, SharedString, Timer, TimerMode, VecModel,
};

use crate::input::{Context, Keys};
use crate::startup::Startup;
use crate::{AppWindow, Intent, Screen, video};

/// The callback runs on the session worker. Only one wakeup may be waiting
/// on the event loop. Rearm before the UI pulls, so a racing publish cannot
/// be stranded even if the UI is stalled.
fn wakeup(ui: slint::Weak<AppWindow>) -> impl Fn() + Send + 'static {
    let posted = Arc::new(AtomicBool::new(false));
    move || {
        if posted.swap(true, Ordering::AcqRel) {
            return;
        }
        let pending = Arc::clone(&posted);
        if ui
            .upgrade_in_event_loop(move |ui| {
                pending.store(false, Ordering::Release);
                ui.invoke_observe(false);
            })
            .is_err()
        {
            posted.store(false, Ordering::Release);
        }
    }
}

pub struct Desktop {
    player: Player,
    view: Observation,
    profile: PathBuf,
    timer: Timer,
    keys: Keys,
    modifiers: ModifiersState,
    focused: bool,
    game_focused: bool,
    picking: bool,
    closing: bool,
    ending: bool,
    message: SharedString,
}

impl Desktop {
    pub fn finish(state: Rc<RefCell<Self>>) -> std::io::Result<()> {
        let desktop = Rc::into_inner(state)
            .ok_or_else(|| std::io::Error::other("Player still in use at shutdown."))?
            .into_inner();
        desktop.player.finish()
    }

    pub fn connect(ui: &AppWindow, launch: Startup) -> std::io::Result<Rc<RefCell<Self>>> {
        let (mut player, settings) = Player::connect(&launch.profile, wakeup(ui.as_weak()))?;
        let view = player.observe(false);
        let desktop = Rc::new(RefCell::new(Self {
            player,
            view,
            profile: launch.profile,
            timer: Timer::default(),
            keys: Keys::default(),
            modifiers: ModifiersState::empty(),
            focused: false,
            game_focused: false,
            picking: false,
            closing: false,
            ending: false,
            message: SharedString::default(),
        }));

        if !(settings.keyboard && settings.pads && settings.sticks && settings.hardware) {
            ui.set_settings_warning(
                "Some settings could not be read. Check the profile folder.".into(),
            );
        }
        if let Some(dir) = launch.brand {
            let image = |name: &str| Image::load_from_path(&dir.join(name)).unwrap_or_default();
            ui.set_app_icon(image("icons/pinch64-256.png"));
            ui.set_light_wordmark(image("wordmarks/pinch64-flat.svg"));
            ui.set_dark_wordmark(image("wordmarks/pinch64-flat-dark.svg"));
        }
        let weak = || (Rc::downgrade(&desktop), ui.as_weak());
        let (state, window) = weak();
        ui.on_observe(move |devices| {
            if let (Some(state), Some(ui)) = (state.upgrade(), window.upgrade()) {
                state.borrow_mut().observe(&ui, devices);
            }
        });
        let (state, window) = weak();
        ui.on_request(move |intent| {
            if let (Some(state), Some(ui)) = (state.upgrade(), window.upgrade()) {
                if intent == Intent::OpenGame {
                    Self::pick(&state, &ui);
                } else {
                    state.borrow_mut().request(&ui, intent);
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
                    ui.set_game_name(name.into());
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
            desktop.closing = true;
            desktop.observe(&ui, false);
            CloseRequestResponse::KeepWindowShown
        });
        let (state, window) = weak();
        ui.window().on_winit_window_event(move |_, event| {
            if let (Some(state), Some(ui)) = (state.upgrade(), window.upgrade()) {
                return state.borrow_mut().event(&ui, event);
            }
            EventResult::Propagate
        });

        desktop.borrow().project(ui);
        if let Some(game) = launch.game {
            let (state, window) = weak();
            Timer::single_shot(Duration::ZERO, move || {
                if let (Some(state), Some(ui)) = (state.upgrade(), window.upgrade()) {
                    state.borrow_mut().open(&ui, game);
                }
            });
        }
        Ok(desktop)
    }

    fn idle(&self) -> bool {
        self.view.phase == Phase::Home
            && self.view.problem != Problem::Worker
            && self.view.pending == Pending::None
            && !self.picking
            && !self.closing
    }

    fn can_resume(&self) -> bool {
        self.view.phase == Phase::Paused && self.view.card_risk == CardRisk::None
    }

    fn context(&self) -> Context {
        if !self.focused || self.picking || self.closing || self.view.problem == Problem::Worker {
            return Context::Blocked;
        }
        match (self.view.phase, self.view.pending) {
            (Phase::Playing, Pending::None) if self.game_focused => Context::Game,
            (_, Pending::None | Pending::Choosing | Pending::ConfirmingRecovery) => Context::Menu,
            _ => Context::Blocked,
        }
    }

    fn publish_keys(&mut self) {
        let context = self.context();
        self.keys.context(context);
        self.player.set_keys(
            self.keys.mask(),
            context == Context::Game,
            context != Context::Blocked,
        );
    }

    fn event(&mut self, ui: &AppWindow, event: &WindowEvent) -> EventResult {
        match event {
            WindowEvent::Focused(active) => {
                self.focused = *active;
                if !active {
                    self.keys.clear();
                    self.modifiers = ModifiersState::empty();
                }
                self.publish_keys();
            }
            WindowEvent::ModifiersChanged(modifiers) => self.modifiers = modifiers.state(),
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } => {
                // Opening blocks gameplay, but its Cancel shortcut still
                // belongs to Slint. Never turn a repeated or synthetic
                // press into a fresh activation.
                if self.focused
                    && !self.picking
                    && !self.closing
                    && self.view.pending == Pending::Opening
                    && !*is_synthetic
                    && event.logical_key == slint::winit_030::winit::keyboard::NamedKey::Escape
                {
                    return EventResult::Propagate;
                }
                if let PhysicalKey::Code(key) = event.physical_key {
                    let used = match event.state {
                        ElementState::Pressed => self.keys.press(
                            key,
                            !self.modifiers.is_empty(),
                            event.repeat,
                            *is_synthetic,
                            self.player.keys(),
                        ),
                        ElementState::Released => self.keys.release(key),
                    };
                    if used {
                        self.publish_keys();
                        return EventResult::PreventDefault;
                    }
                }
            }
            WindowEvent::DroppedFile(path) if self.idle() => {
                self.open(ui, path.to_owned());
                return EventResult::PreventDefault;
            }
            _ => {}
        }
        EventResult::Propagate
    }

    fn open(&mut self, ui: &AppWindow, path: PathBuf) {
        if !self.idle() {
            return;
        }
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        self.message = SharedString::default();
        if self
            .player
            .open(path, self.profile.clone(), None, false, false)
        {
            ui.set_game_name(name.into());
            if !self.timer.running() {
                let weak = ui.as_weak();
                self.timer
                    .start(TimerMode::Repeated, Duration::from_millis(8), move || {
                        if let Some(ui) = weak.upgrade() {
                            ui.invoke_observe(true);
                        }
                    });
            }
        } else {
            self.message = "Couldn’t start opening this game.".into();
        }
        self.observe(ui, false);
    }

    fn pick(state: &Rc<RefCell<Self>>, ui: &AppWindow) {
        let mut desktop = state.borrow_mut();
        if !desktop.idle() {
            return;
        }
        if !ui.window().has_winit_window() {
            desktop.message =
                "The native file chooser is unavailable. Open a game from the command line.".into();
            desktop.project(ui);
            return;
        }
        desktop.picking = true;
        desktop.message = SharedString::default();
        desktop.publish_keys();
        desktop.project(ui);
        // rfd copies the raw handles. Retain the actual owner until the dialog
        // resolves. Closing the window during a pick invalidates the selection.
        let parent = ui.clone_strong();
        let weak = Rc::downgrade(state);
        let task = slint::spawn_local(async move {
            let file = rfd::AsyncFileDialog::new()
                .set_parent(&parent.window().window_handle())
                .set_title("Open game")
                .add_filter(
                    "Cartridge images and ZIP files",
                    &["z64", "n64", "v64", "zip"],
                )
                .add_filter("All files", &["*"])
                .pick_file()
                .await;
            let Some(state) = weak.upgrade() else { return };
            let mut desktop = state.borrow_mut();
            desktop.picking = false;
            if let Some(file) = file
                && desktop.idle()
            {
                desktop.open(&parent, file.path().to_owned());
            } else {
                desktop.observe(&parent, false);
            }
        });
        if task.is_err() {
            desktop.picking = false;
            desktop.message = "Couldn’t start the file chooser.".into();
            desktop.observe(ui, false);
        }
    }

    fn request(&mut self, ui: &AppWindow, intent: Intent) {
        if self.picking || self.closing {
            return;
        }
        self.message = SharedString::default();
        let accepted = match intent {
            Intent::OpenGame => return,
            Intent::Quit if self.idle() || self.view.problem == Problem::Worker => {
                self.closing = true;
                true
            }
            Intent::CancelOpen => self.player.cancel_open(),
            Intent::Pause => self.player.request(Action::Pause),
            Intent::Resume if self.can_resume() => self.player.request(Action::Resume),
            Intent::EndGame => self.player.request(Action::Return {
                discard_programming: false,
            }),
            Intent::Retry if self.view.state_result == StateResult::RecoverRenderer => {
                self.player.request(Action::LoadState)
            }
            Intent::Fullscreen if self.view.phase != Phase::Home => {
                ui.window().set_fullscreen(!ui.window().is_fullscreen());
                true
            }
            _ => false,
        };
        if !accepted {
            self.message = "That action is no longer available.".into();
        }
        self.observe(ui, false);
    }

    fn close(&mut self, ui: &AppWindow) {
        if self.picking {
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
                self.message = "Progress still needs attention. The game is open.".into();
                self.publish_keys();
                self.project(ui);
            }
            Pending::None => {
                self.ending = self.player.request(Action::Return {
                    discard_programming: false,
                });
                if !self.ending {
                    self.closing = false;
                    self.message = "Couldn’t end the game.".into();
                    self.publish_keys();
                    self.project(ui);
                }
            }
            Pending::Returning => self.ending = true,
            _ => {}
        }
    }

    fn observe(&mut self, ui: &AppWindow, devices: bool) {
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
            self.closing = true;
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
        let previous = self.view.revision;
        let current = next.revision;
        let retired = next.phase == Phase::Home
            || (current.session, current.timeline) != (previous.session, previous.timeline);
        let delivery = std::mem::replace(&mut next.frame, FrameUpdate::Unchanged);
        match delivery {
            FrameUpdate::Replace(frame) if next.phase != Phase::Home => {
                if let Some(image) = video::convert(frame) {
                    ui.set_game_image(Image::from_rgba8(image));
                } else {
                    ui.set_game_image(Image::default());
                    self.message = "The game returned an invalid picture.".into();
                }
            }
            FrameUpdate::Unchanged if !retired || self.view.phase == Phase::Home => {}
            _ => ui.set_game_image(Image::default()),
        }
        if next.phase == Phase::Home
            && self.view.phase != Phase::Home
            && ui.window().is_fullscreen()
        {
            ui.window().set_fullscreen(false);
        }
        let menu = std::mem::take(&mut next.menu_commands);
        let enter_game = next.phase == Phase::Playing
            && next.pending == Pending::None
            && (self.view.phase != Phase::Playing || self.view.pending != Pending::None);
        self.view = next;
        let home = self.view.phase == Phase::Home && self.view.pending == Pending::None;
        let interval = Duration::from_millis(if home { 250 } else { 8 });
        if self.timer.running() && self.timer.interval() != interval {
            self.timer.set_interval(interval);
        }
        self.project(ui);
        if enter_game && !self.closing {
            ui.invoke_focus_game();
        }
        self.game_focused = ui.get_game_focused();
        if self.keys.context(self.context()) {
            self.publish_keys();
        }
        if self.closing {
            self.close(ui);
            return;
        }
        if self.focused && !self.picking {
            for command in menu {
                if command == MenuCommand::TogglePause {
                    match self.view.phase {
                        Phase::Playing => self.request(ui, Intent::Pause),
                        Phase::Paused if self.can_resume() => self.request(ui, Intent::Resume),
                        _ => {}
                    }
                    break;
                }
            }
        }
    }

    fn project(&self, ui: &AppWindow) {
        let view = &self.view;
        let status = if !self.message.is_empty() {
            self.message.clone()
        } else {
            match view.problem {
                _ if view.save_blocked && view.conflicts != 0 => "Progress changed outside Pinch64. Your game is still open.",
                _ if view.save_blocked => "Couldn’t save progress. Check the profile folder and try again.",
                Problem::None if view.save_programming => "The game is still writing progress.",
                Problem::None if view.card_risk != CardRisk::None => "Check the Controller Pak before resuming.",
                Problem::None => "",
                Problem::ReadGame => "Couldn’t read this game. Check the file and try again.",
                Problem::ReadArchive | Problem::ArchiveNoGame | Problem::ArchiveChanged
                | Problem::UnsupportedArchive | Problem::ArchiveLimit => "Couldn’t open this ZIP. Check the archive and try again.",
                Problem::Renderer | Problem::OptionalExpansionRenderer =>
                    "The game renderer could not start. Check Vulkan support and your graphics driver.",
                Problem::GameInUse => "This game is open in another window.",
                Problem::WriteSave => "Couldn’t save progress. Check the profile folder and try again.",
                Problem::Worker => "The session stopped unexpectedly. Progress may be incomplete. Close Pinch64 and check your saves before starting again.",
                _ => "Couldn’t continue the game. Check the game and its progress files.",
            }.into()
        };
        let screen = Screen {
            home: view.phase == Phase::Home,
            failed: view.problem == Problem::Worker,
            save_blocked: view.save_blocked,
            conflict: view.conflicts != 0,
            playing: view.phase == Phase::Playing,
            paused: view.phase == Phase::Paused,
            interrupted: view.phase == Phase::Interrupted,
            waiting: view.pending != Pending::None,
            opening: view.pending == Pending::Opening,
            choosing: view.pending == Pending::Choosing,
            modal: self.picking || self.closing,
            full: ui.window().is_fullscreen(),
            no_audio: view.audio_unavailable,
            no_picture: view.picture == Picture::Missing,
            can_resume: self.can_resume(),
            can_retry: view.phase == Phase::Interrupted
                && view.state_result == StateResult::RecoverRenderer,
            status,
        };
        if ui.get_screen() != screen {
            ui.set_screen(screen);
        }
    }
}
