// SPDX-License-Identifier: GPL-3.0-or-later

//! Switch games: end the open game as End game does, then open another one
//! of the recent games.

use std::time::Instant;

use pinch64_player::{Action, KEEPS_END_TICKS, Pending, Phase, Played, Problem};
use slint::ComponentHandle;

use super::Desktop;
use super::launch::{GameOpen, StartFullscreen};
use super::progress::Page;
use super::reopen::PATIENCE;
use crate::{AppWindow, Intent, PlayerMessages};

/// The game to open once the open one has ended.
pub(super) struct Next {
    game: Played,
    /// The digest it was played with, if it goes on where it ended.
    left_off: Option<[u8; 32]>,
    /// Whether the window leaves fullscreen only for the moment between them.
    fullscreen: bool,
}

/// A step toward the previous game from play.
#[derive(Clone, Copy)]
pub(super) enum Previous {
    Pausing,
    /// Switch games is open while Pinch64 looks which game is there. This is
    /// since when.
    Looking(Instant),
}

impl Desktop {
    /// Whether there is another game to switch to. A launcher that waits for
    /// its game to end gets control back then, so it has no other. Nor does
    /// a game that isn't remembered, such as after Open paused.
    pub(super) fn can_switch(&self) -> bool {
        self.view.phase == Phase::Paused && self.has_other()
    }

    fn has_other(&self) -> bool {
        self.view.room.is_none()
            && !self.exit_after.armed()
            && self.recents.playing().is_some()
            && self.recents.others().next().is_some()
    }

    /// Whether the player can go on from here later if the game ends now, as
    /// [`pinch64_player::can_go_on`] decides. The lists don't offer it for one
    /// of several games in an archive, but its pause menu does.
    pub(super) fn keeps_place(&self) -> bool {
        self.view.guest_ticks >= KEEPS_END_TICKS
            && !self.view.save_programming
            && self.view.game_boy_saves.iter().all(Option::is_none)
    }

    pub(super) fn show_switch(&mut self) -> bool {
        if !self.can_switch() {
            return false;
        }
        self.recents.look();
        self.recents.project();
        let first = self.recents.first_other();
        if let Some(row) = first.or_else(|| self.recents.others().next()) {
            self.recents.look_at(row);
        }
        let focus = first.map_or(Intent::Back, |_| Intent::SwitchGames);
        self.progress.open_page(Page::Switch, focus);
        true
    }

    pub(super) fn switch_to(&mut self, ui: &AppWindow, row: usize) {
        if self.view.pending != Pending::None
            || self.picking
            || self.closing
            || self.progress.page != Page::Switch
            || self.progress.confirming()
            || !self.can_switch()
            || !self.recents.others().any(|other| other == row)
        {
            return;
        }
        let Some(game) = self.recents.games().get(row).cloned() else {
            return;
        };
        self.previous = None;
        self.begin_switch(ui, row, game);
        self.observe(ui, false);
    }

    fn begin_switch(&mut self, ui: &AppWindow, row: usize, game: Played) {
        let left_off = self.recents.left_off(row).map(|(_, played)| played);
        let fullscreen = ui.window().is_fullscreen();
        self.message = slint::SharedString::default();
        if self.end_game() {
            self.next = Some(Next {
                game,
                left_off,
                fullscreen,
            });
        } else if !self.progress.confirming() {
            self.message = ui.global::<PlayerMessages>().get_action_unavailable();
        }
    }

    /// Switch from play to the game played before this one.
    pub(super) fn start_previous(&mut self, ui: &AppWindow) -> bool {
        if self.view.phase != Phase::Playing
            || self.view.pending != Pending::None
            || self.quick.is_some()
        {
            return false;
        }
        if !self.has_other() {
            let messages = ui.global::<PlayerMessages>();
            self.tell(if self.recents.others().next().is_none() {
                messages.get_no_other_game()
            } else {
                messages.get_no_switch()
            });
            return true;
        }
        if !self.player.request(Action::Pause) {
            return false;
        }
        self.previous = Some(Previous::Pausing);
        true
    }

    /// Follow a switch, and then the steps from play to one. A switch that
    /// begins here isn't in the view yet, and would look over at once.
    pub(super) fn follow_games(&mut self, ui: &AppWindow) {
        self.follow_switch(ui);
        if self.previous.is_some() {
            self.follow_previous(ui);
            self.project(ui);
        }
    }

    /// Follow the steps to the previous game. They end on Switch games if
    /// the open game couldn't be continued later, no other one is there or
    /// the look takes long, so that the player decides. Any key, click or
    /// gamepad command ends them, too.
    fn follow_previous(&mut self, ui: &AppWindow) {
        let Some(step) = self.previous.take() else {
            return;
        };
        if self.closing {
            return;
        }
        if self.view.pending != Pending::None {
            self.previous = Some(step);
            return;
        }
        match step {
            Previous::Pausing => {
                if self.show_switch() {
                    self.previous = Some(Previous::Looking(Instant::now()));
                }
            }
            Previous::Looking(_) if self.progress.page != Page::Switch => {}
            Previous::Looking(since) if self.recents.looking_at_first_other() => {
                self.previous = (since.elapsed() <= PATIENCE).then_some(step);
            }
            Previous::Looking(_) => {
                if self.keeps_place()
                    && let Some(row) = self.recents.first_other()
                {
                    let game = self.recents.games()[row].clone();
                    self.begin_switch(ui, row, game);
                }
            }
        }
    }

    /// Open the game once the other one has ended. The switch is over if that
    /// one stays open, because the player cancelled or its progress couldn't
    /// be written, or if Home has something to say about it.
    fn follow_switch(&mut self, ui: &AppWindow) {
        if self.next.is_none() || self.view.pending != Pending::None && !self.closing {
            return;
        }
        let home = self.view.phase == Phase::Home;
        if !self.closing && !home && self.progress.confirming() {
            return;
        }
        let next = self.next.take();
        if self.closing {
            return;
        }
        if !home {
            self.progress.leave_switch(&self.view);
            self.project(ui);
        } else if let Some(Next {
            game,
            left_off,
            fullscreen,
        }) = next
            && self.view.problem == Problem::None
            && self.message.is_empty()
            && self.idle()
        {
            let source = left_off.map_or(GameOpen::Beginning, GameOpen::LeftOff);
            self.listed_open = true;
            if self.open(ui, game.path, game.add_on, source) && fullscreen {
                self.start_fullscreen = StartFullscreen::Opening;
            }
        }
    }
}

// The Windows package runner has no Vulkan device.
#[cfg(slint_inspection)]
#[cfg_attr(windows, ignore = "requires a Windows Vulkan device")]
#[test]
fn another_recent_game_takes_the_place_of_the_open_one() {
    use super::{confirmation_delay, setup::folder::tests::connect};
    use crate::{Question, SettingsPage, guest};
    use pinch64_player::{MenuCommand, StateResult};
    use slint::Model;
    use slint::winit_030::winit::event::{DeviceId, ElementState, MouseButton, WindowEvent};
    i_slint_backend_testing::init_no_event_loop();
    let folder = tempfile::tempdir().unwrap();
    let profile = folder.path().join("profile");
    let [a, b] = ["a.z64", "b.z64"].map(|name| folder.path().join(name));
    let mut code = guest::vi_ntsc(0x10_0000);
    code.extend([0x1000_ffff, 0]);
    std::fs::write(&a, guest::rom(code.clone())).unwrap();
    code.push(0);
    code.push(1);
    std::fs::write(&b, guest::rom(code)).unwrap();
    let (ui, app) = connect(&profile, false, None);
    let until = |done: &dyn Fn(&Desktop) -> bool| {
        let begun = std::time::Instant::now();
        while !done(&app.borrow()) {
            assert!(begun.elapsed().as_secs() < 60, "{:?}", ui.get_screen());
            app.borrow_mut().observe(&ui, false);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    let still = |app: &Desktop, phase| app.view.phase == phase && app.view.pending == Pending::None;
    let pause = || {
        until(&|app| app.recents.playing().is_some() && app.view.pending == Pending::None);
        if app.borrow().view.phase != Phase::Paused {
            assert!(app.borrow_mut().player.request(Action::Pause));
        }
        until(&|app| still(app, Phase::Paused));
    };
    let open = |game: &std::path::Path| {
        let game = game.to_owned();
        assert!(app.borrow_mut().open(&ui, game, None, GameOpen::Listed));
        until(&|app| app.view.phase != Phase::Home || app.view.problem != Problem::None);
    };

    open(&a);
    if app.borrow().view.problem == Problem::NoGraphicsDriver && std::env::var_os("CI").is_none() {
        eprintln!("skipped: no Vulkan device");
        app.borrow_mut().closing = true;
        drop(Desktop::finish(app));
        return;
    }
    // There is no other game yet.
    pause();
    assert!(!ui.get_screen().can_switch);
    ui.invoke_request(Intent::SwitchGames);
    assert_eq!(ui.get_progress().settings, SettingsPage::None);
    assert!(app.borrow_mut().player.request(Action::CaptureState));
    until(&|app| app.view.state_result == StateResult::Captured);
    ui.invoke_request(Intent::EndGame);
    until(&|app| still(app, Phase::Home));

    open(&b);
    pause();
    assert!(ui.get_screen().can_switch && !ui.get_screen().keeps_place);
    let listed = || {
        let games = ui.get_switch_games();
        games
            .iter()
            .map(|other| {
                (
                    other.row,
                    other.game.label.to_string(),
                    other.game.continues,
                )
            })
            .collect::<Vec<_>>()
    };
    // Only on its page, and never the open game.
    ui.invoke_switch_game(1);
    assert!(app.borrow().next.is_none());
    ui.invoke_request(Intent::SwitchGames);
    assert_eq!(ui.get_progress().settings, SettingsPage::Switch);
    assert_eq!(listed(), [(1, "a.z64".into(), false)]);
    for row in [0, 2, -1] {
        ui.invoke_switch_game(row);
        assert!(app.borrow().next.is_none(), "{row}");
    }
    // Back changes nothing.
    ui.invoke_request(Intent::Back);
    assert_eq!(ui.get_progress().settings, SettingsPage::None);
    assert_eq!(ui.get_progress().focus, Intent::SwitchGames);
    assert!(still(&app.borrow(), Phase::Paused));

    // The game stays open if the question about its save gets no yes.
    ui.invoke_request(Intent::SwitchGames);
    app.borrow_mut().view.save_programming = true;
    ui.invoke_switch_game(1);
    assert!(app.borrow().next.is_none());
    assert!(still(&app.borrow(), Phase::Paused));
    assert_eq!(ui.get_progress().settings, SettingsPage::None);
    assert_eq!(ui.get_progress().focus, Intent::SwitchGames);

    ui.invoke_request(Intent::SwitchGames);
    ui.invoke_switch_game(1);
    until(&|app| app.view.phase != Phase::Home && app.next.is_none());
    assert_eq!(ui.get_game_name(), "a.z64");
    assert_eq!(app.borrow().view.state_result, StateResult::Idle);

    // Now that game has the point that a minute of play would leave.
    let state = std::fs::read_dir(profile.join("states"))
        .unwrap()
        .map(|file| file.unwrap().path())
        .find(|path| path.extension().is_some_and(|end| end == "state"))
        .unwrap();
    let name = format!("{}-end.state", state.file_stem().unwrap().display());
    pause();
    ui.invoke_request(Intent::SwitchGames);
    assert_eq!(listed(), [(1, "b.z64".into(), false)]);
    ui.invoke_switch_game(1);
    until(&|app| app.view.phase != Phase::Home && app.next.is_none());
    assert_eq!(ui.get_game_name(), "b.z64");
    std::fs::copy(&state, state.with_file_name(name)).unwrap();
    pause();
    ui.invoke_request(Intent::SwitchGames);
    until(&|app| app.recents.left_off(1).is_some());
    assert_eq!(listed(), [(1, "a.z64".into(), true)]);
    ui.invoke_switch_game(1);
    until(&|app| app.view.state_result == StateResult::Loaded);
    // It plays on by itself.
    until(&|app| still(app, Phase::Playing));
    assert_eq!(ui.get_game_name(), "a.z64");

    // The first other game is gone, so the next thing to do is go back.
    pause();
    std::fs::rename(&b, b.with_extension("away")).unwrap();
    ui.invoke_request(Intent::SwitchGames);
    until(&|app| app.recents.first_other().is_none());
    assert!(!ui.get_switch_games().row_data(0).unwrap().first);
    ui.invoke_request(Intent::Back);
    ui.invoke_request(Intent::SwitchGames);
    assert_eq!(ui.get_progress().focus, Intent::Back);
    std::fs::rename(b.with_extension("away"), &b).unwrap();
    ui.invoke_request(Intent::Back);
    ui.invoke_request(Intent::SwitchGames);
    until(&|app| app.recents.first_other() == Some(1));
    ui.invoke_request(Intent::Back);
    // Nothing on Home could give these points back to the player.
    assert!(!app.borrow().keeps_place());
    app.borrow_mut().view.guest_ticks = KEEPS_END_TICKS;
    assert!(app.borrow().keeps_place());
    app.borrow_mut().view.save_programming = true;
    assert!(!app.borrow().keeps_place());
    app.borrow_mut().view.save_programming = false;
    app.borrow_mut().view.game_boy_saves[1] = Some("".into());
    assert!(!app.borrow().keeps_place());
    app.borrow_mut().view.game_boy_saves[1] = None;
    // Or if every other game goes missing just then.
    std::fs::rename(&b, b.with_extension("away")).unwrap();
    app.borrow_mut().show_switch();
    until(&|app| app.recents.first_other().is_none());
    assert_eq!(ui.get_progress().focus, Intent::Back);
    std::fs::rename(b.with_extension("away"), &b).unwrap();
    ui.invoke_request(Intent::Back);

    // The shortcut leaves the choice to the player after a moment's play,
    // which couldn't be continued.
    assert!(app.borrow_mut().player.request(Action::Resume));
    until(&|app| still(app, Phase::Playing));
    super::menu::navigate(
        &ui,
        Phase::Playing,
        Pending::None,
        vec![MenuCommand::PreviousGame],
    );
    assert!(app.borrow().previous.is_some());
    until(&|app| app.previous.is_none());
    assert!(still(&app.borrow(), Phase::Paused) && app.borrow().next.is_none());
    assert_eq!(ui.get_progress().settings, SettingsPage::Switch);
    let shortcut = |played| {
        let app = &mut *app.borrow_mut();
        app.view.guest_ticks = played;
        app.previous = Some(Previous::Looking(Instant::now()));
        app.follow_games(&ui);
        app.next.is_some()
    };
    assert!(!shortcut(KEEPS_END_TICKS - 1));
    assert!(shortcut(KEEPS_END_TICKS));
    until(&|app| app.view.phase != Phase::Home && app.next.is_none());
    assert_eq!(ui.get_game_name(), "b.z64");
    // Leaving the page takes the shortcut back.
    pause();
    assert!(!shortcut(KEEPS_END_TICKS));
    // So does anything else that the player does, or a long look.
    ui.invoke_request(Intent::SwitchGames);
    {
        let app = &mut *app.borrow_mut();
        let looking = Some(Previous::Looking(Instant::now()));
        app.previous = looking;
        app.recents.look();
        app.follow_games(&ui);
        assert!(app.previous.is_some() && app.next.is_none());
        let click = WindowEvent::MouseInput {
            device_id: DeviceId::dummy(),
            state: ElementState::Pressed,
            button: MouseButton::Left,
        };
        app.event(&ui, &click);
        assert!(app.previous.is_none());
        app.previous = looking.map(|_| Previous::Looking(Instant::now() - PATIENCE * 2));
        app.follow_games(&ui);
        assert!(app.previous.is_none() && app.next.is_none());
        assert_eq!(app.progress.page, Page::Switch);
    }
    ui.invoke_request(Intent::Back);

    // A switch waits for the answer if the point couldn't be written. That
    // takes a minute of play, so the player's refusal is only set here.
    ui.invoke_request(Intent::SwitchGames);
    {
        let app = &mut *app.borrow_mut();
        app.next = Some(Next {
            game: app.recents.games()[1].clone(),
            left_off: None,
            fullscreen: false,
        });
        for _ in 0..2 {
            app.view.unkept_ends = 1;
            app.ask_unkept_end(&ui);
            app.follow_switch(&ui);
            assert!(app.next.is_some() && app.progress.confirming());
        }
        // Each refusal is asked about once.
        app.progress.back();
        app.ask_unkept_end(&ui);
        app.follow_switch(&ui);
        assert!(app.next.is_none() && !app.progress.confirming());
        assert_eq!(app.progress.focus, Intent::SwitchGames);
    }

    // What Home has to say is not lost behind the next game.
    pause();
    ui.invoke_request(Intent::SwitchGames);
    ui.invoke_switch_game(1);
    assert!(app.borrow().next.is_some());
    app.borrow_mut().message = "Something to read".into();
    until(&|app| still(app, Phase::Home));
    assert!(app.borrow().next.is_none());
    assert_eq!(app.borrow().message, "Something to read");

    // A window that closes stays for the same question, and Close anyway
    // goes on closing it.
    open(&a);
    pause();
    let close_unkept = |ends| {
        let app = &mut *app.borrow_mut();
        app.view.unkept_ends = ends;
        app.closing = true;
        app.ending = true;
        app.ask_unkept_end(&ui);
        assert!(!app.closing && !app.ending && app.progress.asks(Question::CloseUnkept));
        app.project(&ui);
    };
    close_unkept(1);
    ui.invoke_request(Intent::Back);
    assert!(!app.borrow().closing && !app.borrow().progress.confirming());
    close_unkept(2);
    let key = ui.get_progress().key;
    std::thread::sleep(confirmation_delay().unwrap());
    // Time alone cannot approve the still disabled Close anyway button.
    ui.invoke_confirm(key.clone());
    assert!(!app.borrow().closing && app.borrow().progress.confirming());
    app.borrow_mut().project_sample(&ui, true);
    assert!(ui.get_progress().ready);
    ui.invoke_confirm(key);
    assert!(app.borrow().closing);
    until(&|app| still(app, Phase::Home));
    assert!(app.borrow().closing);
    Desktop::finish(app).unwrap();
}
