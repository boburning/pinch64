// SPDX-License-Identifier: GPL-3.0-or-later

//! Each picker owns one launch request. Neither the next picker, a dropped
//! file nor a command-line game can inherit its save timing or startup state.

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
};

use slint::{ComponentHandle, SharedString, winit_030::WinitWindowAccessor};

use pinch64_player::{AddOn, Pending, Phase, Played};

use super::Desktop;
use crate::{AppWindow, PlayerMessages, SetupAction};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Launch {
    Play,
    Patched,
    Cheats,
    Paused,
    Buffered,
    Import,
    Restore,
    Cards,
    // The controller whose Transfer Pak receives the cartridge, from 0.
    GameBoy(usize),
}

impl Launch {
    /// Starts playing, and Home lists the game after that.
    fn ordinary(self) -> bool {
        matches!(self, Self::Play | Self::Patched | Self::Cheats)
    }
}

/// `--fullscreen`: the command-line game enters fullscreen when its
/// session starts. Fullscreen needs a session, so the window waits for one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum StartFullscreen {
    #[default]
    Off,
    /// The command-line open is about to start.
    Asked,
    /// The command-line open is under way.
    Opening,
}

impl StartFullscreen {
    /// The command-line open was accepted, before its first observation.
    pub(super) fn accepted(&mut self) {
        if *self == Self::Asked {
            *self = Self::Opening;
        }
    }

    /// Follow one observation. True once, when the session starts.
    pub(super) fn observe(&mut self, phase: Phase, pending: Pending) -> bool {
        match (*self, phase) {
            (Self::Off, _) => return false,
            (_, Phase::Playing | Phase::Paused) => {
                *self = Self::Off;
                return true;
            }
            // A game that stopped at once shows its problem in a window.
            (_, Phase::Interrupted) => *self = Self::Off,
            (_, Phase::Home) if pending != Pending::None => *self = Self::Opening,
            // The open failed or was cancelled.
            (Self::Opening, Phase::Home) => *self = Self::Off,
            (Self::Asked, Phase::Home) => {}
        }
        false
    }
}

// A drop can precede the startup timer, or follow a failed command-line
// open before the first redraw. Only the command-line request may wait.
pub(super) enum GameOpen {
    CommandLine,
    Drop,
    /// Chosen from the recent games or the games folder.
    Listed,
    Picker(Launch),
}

impl GameOpen {
    fn plan(self, awaiting_window: bool) -> (Launch, bool) {
        match self {
            Self::CommandLine => (Launch::Play, awaiting_window),
            Self::Drop | Self::Listed => (Launch::Play, false),
            Self::Picker(mode) => (mode, false),
        }
    }
}

// Hold paths only until the one picker transaction ends. Import never asks
// the worker to open the game if either selection was cancelled.
enum Selection {
    Game(PathBuf),
    With { game: PathBuf, add_on: AddOn },
    Import { game: PathBuf, source: PathBuf },
    Restore(PathBuf),
    Cards(PathBuf),
    GameBoy(PathBuf),
}

async fn choose(
    ui: &AppWindow,
    desktop: &std::rc::Weak<RefCell<Desktop>>,
    mode: Launch,
) -> Option<Selection> {
    let text = ui.global::<PlayerMessages>();
    let dialog = |title: SharedString, filter: SharedString, formats: &[&str]| {
        rfd::AsyncFileDialog::new()
            .set_parent(&ui.window().window_handle())
            .set_title(title.as_str())
            .add_filter(filter.as_str(), formats)
            .add_filter(text.get_all_files().as_str(), &["*"])
    };
    let mut source = None;
    let title = match mode {
        Launch::Play => text.get_open_title(),
        Launch::Paused => text.get_paused_title(),
        Launch::Buffered => text.get_buffered_title(),
        Launch::Cards => {
            let file = dialog(
                text.get_cards_title(),
                text.get_cards_filter(),
                &["mpk", "raw", "srm"],
            )
            .pick_file()
            .await?;
            return Some(Selection::Cards(file.path().to_owned()));
        }
        Launch::GameBoy(port) => {
            let rom = dialog(
                text.invoke_game_boy_title(port as i32 + 1),
                text.get_game_boy_filter(),
                &["gb", "gbc", "cgb", "sgb", "zip"],
            )
            .pick_file()
            .await?;
            return Some(Selection::GameBoy(rom.path().to_owned()));
        }
        Launch::Restore => {
            let card = dialog(
                text.get_restore_title(),
                text.get_card_filter(),
                &["mpk", "raw"],
            )
            .pick_file()
            .await?;
            return Some(Selection::Restore(card.path().to_owned()));
        }
        Launch::Patched => {
            let patch = dialog(
                text.get_patch_title(),
                text.get_patch_filter(),
                &["bps", "BPS"],
            )
            .pick_file()
            .await?;
            if desktop.upgrade()?.borrow().closing {
                return None;
            }
            source = Some(patch.path().to_owned());
            text.get_patch_game_title()
        }
        Launch::Cheats => {
            let cheats = dialog(
                text.get_cheats_title(),
                text.get_cheats_filter(),
                &["txt", "TXT"],
            )
            .pick_file()
            .await?;
            if desktop.upgrade()?.borrow().closing {
                return None;
            }
            source = Some(cheats.path().to_owned());
            text.get_cheats_game_title()
        }
        Launch::Import => {
            let save = dialog(
                text.get_import_title(),
                text.get_save_filter(),
                &["sav", "raw", "eep", "sra", "fla", "srm"],
            )
            .pick_file()
            .await?;
            if desktop.upgrade()?.borrow().closing {
                return None;
            }
            source = Some(save.path().to_owned());
            text.get_match_title()
        }
    };
    let game = dialog(title, text.get_game_filter(), &["z64", "n64", "v64", "zip"])
        .pick_file()
        .await?
        .path()
        .to_owned();
    Some(match source {
        None => Selection::Game(game),
        Some(patch) if mode == Launch::Patched => Selection::With {
            game,
            add_on: AddOn::Patch(patch),
        },
        Some(cheats) if mode == Launch::Cheats => Selection::With {
            game,
            add_on: AddOn::Cheats(cheats),
        },
        Some(source) => Selection::Import { game, source },
    })
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// What the window calls a game, which also names its patch or cheat file.
pub(super) fn game_name(ui: &AppWindow, game: &str, add_on: Option<&AddOn>) -> SharedString {
    let add_on = add_on.map(|add_on| file_name(add_on.path()));
    ui.global::<PlayerMessages>()
        .invoke_game_name(game.into(), add_on.unwrap_or_default().into())
}

impl Desktop {
    /// Open a game, with a patch or cheats if it has any.
    pub(super) fn open(
        &mut self,
        ui: &AppWindow,
        path: PathBuf,
        add_on: Option<AddOn>,
        source: GameOpen,
    ) -> bool {
        if !self.idle() {
            return false;
        }
        let name = game_name(ui, &file_name(&path), add_on.as_ref());
        self.message = SharedString::default();
        let command_line = matches!(source, GameOpen::CommandLine);
        let (launch, wait) = source.plan(self.awaiting_window);
        let game = Played {
            path: path.clone(),
            digest: None,
            add_on: add_on.clone(),
        };
        let accepted = if wait {
            self.player
                .open_during_startup(path, add_on, self.profile.clone())
        } else if let Some(add_on) = add_on {
            self.player.open_with(path, add_on, self.profile.clone())
        } else {
            self.player.open(
                path,
                self.profile.clone(),
                None,
                !launch.ordinary(),
                launch == Launch::Buffered,
            )
        };
        if accepted {
            // Only an ordinary start is a game to come back to.
            self.recents.opening(launch.ordinary().then_some(game));
            self.recovery = None;
            self.setup.launched(launch);
            ui.set_game_name(name);
            self.ensure_timer(ui);
            // Its failure can be published before the observation below.
            if command_line {
                self.start_fullscreen.accepted();
                self.exit_after.accepted();
            }
        } else {
            self.message = ui.global::<PlayerMessages>().get_open_failed();
        }
        self.observe(ui, false);
        accepted
    }

    pub(super) fn pick(
        state: &Rc<RefCell<Self>>,
        ui: &AppWindow,
        setup: Option<(SetupAction, SharedString)>,
    ) {
        let mut desktop = state.borrow_mut();
        if desktop.closing || desktop.picking {
            return;
        }
        let mode = if let Some((action, key)) = setup {
            let desktop = &mut *desktop;
            let Some(mode) = desktop.setup.begin_launch(&desktop.view, action, key) else {
                return;
            };
            mode
        } else if desktop.idle() {
            Launch::Play
        } else {
            return;
        };
        desktop.picking = true;
        // A canceled chooser must not dismiss a storage warning. Replace
        // the previous result only when the worker accepts a new request.
        desktop.message = SharedString::default();
        desktop.menu.invalidate();
        desktop.publish_keys();
        desktop.observe(ui, false);
        if !ui.window().has_winit_window() {
            desktop.finish_pick(ui, mode, Err(()));
            return;
        }
        // rfd copies the raw handles. Retain the actual owner until the dialog
        // resolves. Closing the window during a pick invalidates the selection.
        let parent = ui.clone_strong();
        let weak = Rc::downgrade(state);
        let task = slint::spawn_local(async move {
            let file = choose(&parent, &weak, mode).await;
            if let Some(state) = weak.upgrade() {
                state.borrow_mut().finish_pick(&parent, mode, Ok(file));
            }
        });
        if task.is_err() {
            desktop.finish_pick(ui, mode, Err(()));
        }
    }

    fn finish_pick(&mut self, ui: &AppWindow, mode: Launch, file: Result<Option<Selection>, ()>) {
        self.picking = false;
        self.menu.invalidate();
        if !self.closing && (mode == Launch::Play || self.setup.finish_launch(&self.view, &file)) {
            match file {
                Ok(Some(Selection::Cards(source))) => self.import_cards(source),
                Ok(Some(Selection::GameBoy(rom))) => self.insert_game_boy(rom),
                Ok(Some(Selection::Game(path))) if self.idle() => {
                    self.open(ui, path, None, GameOpen::Picker(mode));
                    return;
                }
                Ok(Some(Selection::With { game, add_on })) if self.idle() => {
                    self.open(ui, game, Some(add_on), GameOpen::Picker(mode));
                    return;
                }
                Ok(Some(Selection::Import { game, source })) if self.idle() => {
                    self.recover(ui, source, Some(game));
                    return;
                }
                Ok(Some(Selection::Restore(source))) if self.idle() => {
                    self.recover(ui, source, None);
                    return;
                }
                Err(()) if mode == Launch::Play => {
                    self.message = ui.global::<PlayerMessages>().get_picker_failed()
                }
                _ => {}
            }
        }
        self.observe(ui, false);
    }
}

#[test]
fn a_retry_before_the_first_redraw_does_not_inherit_the_startup_wait() {
    assert!(matches!(
        GameOpen::CommandLine.plan(true),
        (Launch::Play, true)
    ));
    assert!(matches!(GameOpen::Drop.plan(true), (Launch::Play, false)));
    for mode in [Launch::Play, Launch::Paused, Launch::Buffered] {
        let (launch, wait) = GameOpen::Picker(mode).plan(true);
        assert!(launch == mode && !wait);
    }
    assert!(matches!(
        GameOpen::CommandLine.plan(false),
        (Launch::Play, false)
    ));
}

#[test]
fn a_fullscreen_start_waits_for_the_command_line_session() {
    use Phase::{Home, Interrupted, Paused, Playing};
    let run = |start: StartFullscreen, steps: &[(Phase, Pending)]| {
        let mut state = start;
        let entered: Vec<bool> = steps
            .iter()
            .map(|&(phase, pending)| state.observe(phase, pending))
            .collect();
        (entered, state)
    };
    // The open was accepted, but failed before its first observation, and
    // a dropped game follows.
    let mut state = StartFullscreen::Asked;
    state.accepted();
    assert!(!state.observe(Home, Pending::None));
    assert!(!state.observe(Home, Pending::Opening));
    assert!(!state.observe(Playing, Pending::None));
    let mut state = StartFullscreen::Off;
    state.accepted();
    assert_eq!(state, StartFullscreen::Off);
    let idle = (Home, Pending::None);
    let opening = (Home, Pending::Opening);
    let choosing = (Home, Pending::Choosing);
    // The session starts, through a ZIP choice, once.
    let (entered, state) = run(
        StartFullscreen::Asked,
        &[
            idle,
            opening,
            choosing,
            opening,
            (Playing, Pending::None),
            idle,
            opening,
            (Playing, Pending::None),
        ],
    );
    assert_eq!(
        entered,
        [false, false, false, false, true, false, false, false]
    );
    assert_eq!(state, StartFullscreen::Off);
    // A paused start enters too.
    assert_eq!(
        run(StartFullscreen::Asked, &[opening, (Paused, Pending::None)]).0,
        [false, true]
    );
    // A failed or cancelled open, or a game that stopped at once, leaves
    // the next game windowed.
    for first in [idle, (Interrupted, Pending::None)] {
        let (entered, state) = run(
            StartFullscreen::Asked,
            &[opening, first, opening, (Playing, Pending::None)],
        );
        assert!(entered.iter().all(|entered| !entered), "{first:?}");
        assert_eq!(state, StartFullscreen::Off);
    }
    // Without the option nothing changes.
    assert!(
        run(StartFullscreen::Off, &[opening, (Playing, Pending::None)])
            .0
            .iter()
            .all(|entered| !entered)
    );
}
