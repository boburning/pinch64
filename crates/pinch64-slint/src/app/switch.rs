// SPDX-License-Identifier: GPL-3.0-or-later

//! Switch games: end the open game as End game does, then open another one
//! of the recent games.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Instant;

use pinch64_player::{
    Action, KEEPS_END_TICKS, Pending, Phase, Played, Problem, Revision, SwitchIdentity,
    SwitchRefusal,
};
use slint::ComponentHandle;

use super::Desktop;
use super::artwork::Job;
use super::launch::{GameOpen, StartFullscreen};
use super::progress::{self, Page};
use super::reopen::PATIENCE;
use crate::{AppWindow, CardWarning, Intent, PlayerMessages, Question};

/// The game to open once the open one has ended.
pub(super) struct Next {
    game: Played,
    /// Content actually checked before retiring the departing game.
    identity: Option<SwitchIdentity>,
    /// The digest it was played with, if it goes on where it ended.
    left_off: Option<[u8; 32]>,
    /// Whether the window leaves fullscreen only for the moment between them.
    fullscreen: bool,
}

/// One in-flight read-only check, even if its choice has been canceled.
/// A dead drive cannot queue more checks or block the event thread.
pub(super) struct Check {
    selected: Option<Next>,
    approved_end: Option<ApprovedEnd>,
    revision: Revision,
    automatic_until: Option<Instant>,
    cancel: Arc<AtomicBool>,
    job: Job<(), Result<SwitchIdentity, SwitchRefusal>>,
}

struct ApprovedEnd {
    action: Action,
    question: Question,
    warning: Option<CardWarning>,
}

impl Check {
    pub(super) fn active(&self) -> bool {
        self.selected.is_some()
    }

    fn cancel(&mut self) {
        self.selected = None;
        self.cancel.store(true, Ordering::Relaxed);
    }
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
    /// [`pinch64_player::can_resume_recent`] decides. The lists don't offer it for one
    /// of several games in an archive, but its pause menu does.
    pub(super) fn keeps_place(&self) -> bool {
        self.view.guest_ticks >= KEEPS_END_TICKS
            && !self.view.save_programming
            && !self.view.transfers.iter().any(|pak| {
                matches!(
                    pak,
                    Some(pinch64_player::recent::Transfer::Cartridge { clock: true, .. })
                )
            })
    }

    pub(super) fn show_switch(&mut self) -> bool {
        if !self.can_switch() {
            return false;
        }
        self.cancel_switch_check();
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

    pub(super) fn switch_to(&mut self, ui: &AppWindow, row: usize, continues: bool) {
        if self.view.pending != Pending::None
            || self.picking
            || self.closing
            || self.next.is_some()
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
        self.begin_switch(ui, row, game, continues, None);
        self.observe(ui, false);
    }

    fn begin_switch(
        &mut self,
        ui: &AppWindow,
        row: usize,
        game: Played,
        continues: bool,
        automatic_until: Option<Instant>,
    ) {
        let messages = ui.global::<PlayerMessages>();
        if self.switch_check.is_some() {
            // A second choice never lets the first one switch behind it.
            self.cancel_switch_check();
            self.message = messages.get_switch_wait();
            return;
        }
        let left_off = self.recents.left_off(row).map(|(_, played)| played);
        if self.recents.going_on_pending() || left_off.is_some() != continues {
            self.message = messages.get_switch_choice_changed();
            return;
        }
        self.start_switch_check(
            ui,
            Next {
                game,
                identity: None,
                left_off,
                fullscreen: ui.window().is_fullscreen(),
            },
            automatic_until,
            None,
        );
    }

    fn start_switch_check(
        &mut self,
        ui: &AppWindow,
        next: Next,
        automatic_until: Option<Instant>,
        approved_end: Option<ApprovedEnd>,
    ) {
        let cancel = Arc::new(AtomicBool::new(false));
        let work = self.player.switch_preflight(
            next.game.clone(),
            self.profile.clone(),
            next.left_off,
            cancel.clone(),
        );
        self.message = slint::SharedString::default();
        self.switch_check = Some(Check {
            selected: Some(next),
            approved_end,
            revision: self.view.revision,
            automatic_until,
            cancel,
            job: Job::start((), Arc::new(super::wakeup(ui.as_weak())), work),
        });
    }

    /// A confirmation may have waited long after the first check. Retain
    /// the selected intent and recheck before acting on consent.
    pub(super) fn confirm_switch_end(&mut self, ui: &AppWindow, action: Action) -> bool {
        let Some(next) = self.next.take() else {
            return false;
        };
        if self.switch_check.is_some() {
            self.cancel_switch_check();
            self.message = ui.global::<PlayerMessages>().get_switch_wait();
        } else {
            let question = if matches!(action, Action::End { lose_place: true }) {
                Question::EndUnkept
            } else {
                Question::End
            };
            let approved = ApprovedEnd {
                action,
                question,
                warning: progress::card_warning(&self.view),
            };
            self.start_switch_check(ui, next, None, Some(approved));
        }
        true
    }

    pub(super) fn cancel_switch_check(&mut self) {
        if let Some(check) = &mut self.switch_check {
            check.cancel();
        }
    }

    pub(super) fn cancel_automatic_switch(&mut self) {
        if self
            .switch_check
            .as_ref()
            .is_some_and(|check| check.automatic_until.is_some())
        {
            self.cancel_switch_check();
        }
    }

    fn follow_preflight(&mut self, ui: &AppWindow) {
        let Some(check) = &self.switch_check else {
            return;
        };
        let current = check.selected.as_ref().is_some_and(|next| {
            !self.closing
                && !self.picking
                && self.can_switch()
                && self.view.pending == Pending::None
                && self.progress.page == Page::Switch
                && !self.progress.confirming()
                && self.view.revision == check.revision
                && check.approved_end.as_ref().is_none_or(|approved| {
                    progress::available(approved.question, &self.view)
                        && approved.warning == progress::card_warning(&self.view)
                })
                && check
                    .automatic_until
                    .is_none_or(|until| Instant::now() <= until)
                && self
                    .recents
                    .others()
                    .any(|row| self.recents.games()[row] == next.game)
        });
        if !current {
            self.cancel_switch_check();
        }
        let Some(answer) = self
            .switch_check
            .as_ref()
            .and_then(|check| check.job.ended())
        else {
            return;
        };
        let Some(Check {
            selected: Some(mut next),
            approved_end,
            ..
        }) = self.switch_check.take()
        else {
            return;
        };
        let messages = ui.global::<PlayerMessages>();
        match answer {
            Some(Ok(identity)) if next.identity.is_some_and(|prior| prior != identity) => {
                self.message = messages.get_switch_changed();
            }
            Some(Ok(identity)) => {
                next.identity = Some(identity);
                let accepted = match approved_end {
                    Some(approved) => self.request_shown(approved.action),
                    None => self.end_game(),
                };
                if accepted {
                    self.next = Some(next);
                } else if !self.progress.confirming() {
                    self.message = messages.get_action_unavailable();
                }
            }
            Some(Err(SwitchRefusal::Changed)) => self.message = messages.get_switch_changed(),
            Some(Err(SwitchRefusal::LeftOff)) => {
                self.recents.refuse_left_off(&next.game);
                self.message = messages.get_switch_point();
            }
            Some(Err(SwitchRefusal::Content(problem))) if problem != Problem::None => {
                self.message = super::problem_message(ui, problem);
            }
            _ => self.message = messages.get_action_unavailable(),
        }
        self.project(ui);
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
        self.follow_preflight(ui);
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
            Previous::Looking(since) => {
                if since.elapsed() <= PATIENCE
                    && self.keeps_place()
                    && let Some(row) = self.recents.first_other()
                {
                    let game = self.recents.games()[row].clone();
                    let continues = self.recents.left_off(row).is_some();
                    self.begin_switch(ui, row, game, continues, Some(since + PATIENCE));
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
            identity: Some(identity),
            left_off,
            fullscreen,
        }) = next
            && self.view.problem == Problem::None
            && self.message.is_empty()
            && self.idle()
        {
            let source = GameOpen::Switch { identity, left_off };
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
    let choose = |row, continues| {
        until(&|app| !app.recents.going_on_pending());
        ui.invoke_switch_game(row, continues);
    };
    // Only on its page, and never the open game.
    ui.invoke_switch_game(1, false);
    assert!(app.borrow().next.is_none());
    ui.invoke_request(Intent::SwitchGames);
    assert_eq!(ui.get_progress().settings, SettingsPage::Switch);
    assert_eq!(listed(), [(1, "a.z64".into(), false)]);
    for row in [0, 2, -1] {
        ui.invoke_switch_game(row, false);
        assert!(app.borrow().next.is_none(), "{row}");
    }
    // Back changes nothing.
    ui.invoke_request(Intent::Back);
    assert_eq!(ui.get_progress().settings, SettingsPage::None);
    assert_eq!(ui.get_progress().focus, Intent::SwitchGames);
    assert!(still(&app.borrow(), Phase::Paused));

    // The game stays open if the question about its save gets no yes.
    ui.invoke_request(Intent::SwitchGames);
    until(&|app| !app.recents.going_on_pending());
    {
        let app = &mut *app.borrow_mut();
        app.view.save_programming = true;
        let game = app.recents.games()[1].clone();
        app.begin_switch(&ui, 1, game, false, None);
        let begun = Instant::now();
        while app.switch_check.is_some() {
            assert!(begun.elapsed().as_secs() < 60);
            app.follow_preflight(&ui);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        app.observe(&ui, false);
    }
    assert!(app.borrow().next.is_none());
    assert!(still(&app.borrow(), Phase::Paused));
    assert_eq!(ui.get_progress().settings, SettingsPage::None);
    assert_eq!(ui.get_progress().focus, Intent::SwitchGames);

    ui.invoke_request(Intent::SwitchGames);
    until(&|app| !app.recents.going_on_pending() && app.recents.first_other() == Some(1));
    let held_ticks = app.borrow().view.guest_ticks;
    let held = || {
        let app = app.borrow();
        assert!(still(&app, Phase::Paused));
        assert_eq!(app.view.guest_ticks, held_ticks);
        assert!(app.next.is_none());
        assert_eq!(ui.get_game_name(), "b.z64");
    };
    // A choice was shown as available but its files are now absent or
    // belong to another image. Neither check may retire the paused game.
    let away = a.with_extension("away");
    std::fs::rename(&a, &away).unwrap();
    choose(1, false);
    until(&|app| app.switch_check.is_none() && !app.message.is_empty());
    held();
    std::fs::rename(&away, &a).unwrap();
    let original_a = std::fs::read(&a).unwrap();
    std::fs::copy(&b, &a).unwrap();
    choose(1, false);
    until(&|app| app.switch_check.is_none() && !app.message.is_empty());
    assert_eq!(
        app.borrow().message,
        ui.global::<PlayerMessages>().get_switch_changed()
    );
    held();
    std::fs::write(&a, &original_a).unwrap();

    // A blocked worker cannot accumulate replacement checks. Back and
    // reopening the same page invalidate even a later successful answer.
    let (release, blocked) = std::sync::mpsc::channel();
    {
        let app = &mut *app.borrow_mut();
        app.switch_check = Some(Check {
            selected: Some(Next {
                game: app.recents.games()[1].clone(),
                identity: None,
                left_off: None,
                fullscreen: false,
            }),
            approved_end: None,
            revision: app.view.revision,
            automatic_until: None,
            cancel: Arc::new(AtomicBool::new(false)),
            job: Job::start((), Arc::new(|| {}), move || {
                blocked.recv().unwrap();
                Ok(SwitchIdentity::Archive)
            }),
        });
    }
    ui.invoke_request(Intent::Back);
    ui.invoke_request(Intent::SwitchGames);
    choose(1, false);
    {
        let app = app.borrow();
        let stale = app.switch_check.as_ref().unwrap();
        assert!(stale.selected.is_none() && stale.cancel.load(Ordering::Relaxed));
    }
    release.send(()).unwrap();
    until(&|app| app.switch_check.is_none());
    held();

    // The previous-game shortcut also stops if preflight exceeds the
    // original five-second look, even if a drive later answers successfully.
    let (release, blocked) = std::sync::mpsc::channel();
    {
        let app = &mut *app.borrow_mut();
        app.switch_check = Some(Check {
            selected: Some(Next {
                game: app.recents.games()[1].clone(),
                identity: None,
                left_off: None,
                fullscreen: false,
            }),
            approved_end: None,
            revision: app.view.revision,
            automatic_until: Some(Instant::now() - PATIENCE),
            cancel: Arc::new(AtomicBool::new(false)),
            job: Job::start((), Arc::new(|| {}), move || {
                blocked.recv().unwrap();
                Ok(SwitchIdentity::Archive)
            }),
        });
        app.follow_preflight(&ui);
        let stale = app.switch_check.as_ref().unwrap();
        assert!(stale.selected.is_none() && stale.cancel.load(Ordering::Relaxed));
    }
    release.send(()).unwrap();
    until(&|app| app.switch_check.is_none());
    held();

    choose(1, false);
    until(&|app| app.view.phase != Phase::Home && app.next.is_none() && app.switch_check.is_none());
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
    choose(1, false);
    until(&|app| app.view.phase != Phase::Home && app.next.is_none() && app.switch_check.is_none());
    assert_eq!(ui.get_game_name(), "b.z64");
    let end = state.with_file_name(name);
    std::fs::copy(&state, &end).unwrap();
    pause();
    ui.invoke_request(Intent::SwitchGames);
    until(&|app| app.recents.left_off(1).is_some() && !app.recents.going_on_pending());
    assert_eq!(listed(), [(1, "a.z64".into(), true)]);
    let good = std::fs::read(&end).unwrap();
    let mut damaged = good.clone();
    *damaged.last_mut().unwrap() ^= 1;
    std::fs::write(&end, &damaged).unwrap();
    let ticks = app.borrow().view.guest_ticks;
    choose(1, true);
    until(&|app| app.switch_check.is_none() && !app.message.is_empty());
    assert_eq!(
        app.borrow().message,
        ui.global::<PlayerMessages>().get_switch_point()
    );
    assert_eq!(listed(), [(1, "a.z64".into(), false)]);
    assert_eq!(std::fs::read(&end).unwrap(), damaged);
    assert!(still(&app.borrow(), Phase::Paused) && app.borrow().next.is_none());
    assert_eq!(app.borrow().view.guest_ticks, ticks);
    // A stale Continue callback cannot silently request the new Beginning.
    ui.invoke_switch_game(1, true);
    assert!(app.borrow().switch_check.is_none() && app.borrow().next.is_none());
    assert_eq!(
        app.borrow().message,
        ui.global::<PlayerMessages>().get_switch_choice_changed()
    );
    std::fs::write(&end, &good).unwrap();
    ui.invoke_request(Intent::Back);
    ui.invoke_request(Intent::SwitchGames);
    until(&|app| app.recents.left_off(1).is_some() && !app.recents.going_on_pending());

    // The list offered the point before another window changed this
    // game's title binding. An independently authored V2 port record
    // selects a Rumble Pak, unlike the point's empty port one.
    let digest = app.borrow().recents.games()[1].digest.unwrap();
    let name: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    let title = profile.join(format!("ports-{name}.bin"));
    assert!(!title.exists());
    let mut new_ports = b"P64PRT\x02".to_vec();
    new_ports.extend(digest);
    new_ports.extend([3, 3, 3, 3, 2, 3, 3, 3]);
    std::fs::write(&title, &new_ports).unwrap();
    choose(1, true);
    until(&|app| app.switch_check.is_none() && !app.message.is_empty());
    assert_eq!(
        app.borrow().message,
        ui.global::<PlayerMessages>().get_switch_point()
    );
    assert_eq!(listed(), [(1, "a.z64".into(), false)]);
    assert!(still(&app.borrow(), Phase::Paused) && app.borrow().next.is_none());
    assert_eq!(app.borrow().view.guest_ticks, ticks);
    assert_eq!(ui.get_game_name(), "b.z64");
    assert_eq!(std::fs::read(&title).unwrap(), new_ports);
    assert_eq!(std::fs::read(&end).unwrap(), good);
    std::fs::remove_file(title).unwrap();
    ui.invoke_request(Intent::Back);
    ui.invoke_request(Intent::SwitchGames);
    until(&|app| app.recents.left_off(1).is_some() && !app.recents.going_on_pending());
    choose(1, true);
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
    for clock in [true, false] {
        Arc::make_mut(&mut app.borrow_mut().view.transfers)[1] =
            Some(pinch64_player::recent::Transfer::Cartridge {
                path: "cart.gb".into(),
                digest: [1; 32],
                clock,
            });
        assert_eq!(app.borrow().keeps_place(), !clock);
    }
    app.borrow_mut().view.transfers = Default::default();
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
        app.switch_check.is_some()
    };
    assert!(!shortcut(KEEPS_END_TICKS - 1));
    until(&|app| !app.recents.going_on_pending());
    assert!(shortcut(KEEPS_END_TICKS));
    until(&|app| app.view.phase != Phase::Home && app.next.is_none() && app.switch_check.is_none());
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
            identity: None,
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

    // A long confirmation can outlive the first check. Use the same
    // review-and-action transition with the injected refusal observation
    // above, keeping that observation while the worker checks the target.
    let consent = |missing| {
        pause();
        ui.invoke_request(Intent::SwitchGames);
        until(&|app| !app.recents.going_on_pending());
        {
            let app = &mut *app.borrow_mut();
            let game = app.recents.games()[1].clone();
            let digest = game.digest.unwrap();
            app.next = Some(Next {
                game,
                identity: Some(SwitchIdentity::Image {
                    source: digest,
                    played: digest,
                    cheats: None,
                }),
                left_off: None,
                fullscreen: false,
            });
            app.view.unkept_ends += 1;
            app.ask_unkept_end(&ui);
            app.project(&ui);
            assert!(app.progress.asks(Question::EndUnkept));
        }
        let away = a.with_extension("away");
        if missing {
            std::fs::rename(&a, &away).unwrap();
        }
        let key = ui.get_progress().key.parse::<u64>().unwrap();
        std::thread::sleep(confirmation_delay().unwrap());
        let app = &mut *app.borrow_mut();
        let approved = app
            .progress
            .review_action(&app.view, key, Instant::now())
            .unwrap();
        assert!(matches!(approved, Action::End { lose_place: true }));
        assert!(app.confirm_switch_end(&ui, approved));
        let begun = Instant::now();
        while app.switch_check.is_some() {
            assert!(begun.elapsed().as_secs() < 60);
            app.follow_preflight(&ui);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        if missing {
            assert!(still(app, Phase::Paused) && app.next.is_none());
            assert_eq!(app.message, ui.global::<PlayerMessages>().get_read_game());
            assert_eq!(ui.get_game_name(), "b.z64");
            std::fs::rename(&away, &a).unwrap();
        } else {
            assert!(app.next.is_some());
        }
    };
    consent(true);
    ui.invoke_request(Intent::Back);

    // A valid recheck applies consent. What Home has to say is not lost
    // behind the next game.
    consent(false);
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

// This deliberately runs real guest time, unlike the short transition test.
// Run explicitly with PINCH64_ENGINE=accurate or PINCH64_ENGINE=fast,
// --ignored --exact app::switch::switch_games_retains_actual_moments_and_recovers_late_failure.
// Without an override, qualify the observed default on a supported host.
#[cfg(slint_inspection)]
#[test]
#[ignore = "actual retained-moment journey; requires Vulkan and sustained guest execution"]
fn switch_games_retains_actual_moments_and_recovers_late_failure() {
    use super::setup::folder::tests::connect;
    use crate::{SettingsPage, guest};
    use pinch64_player::{Engine, EngineChoice, PakChoice, StateResult, can_go_on};
    use sha2::{Digest, Sha256};
    use slint::Model;
    use std::{
        cell::RefCell,
        fs,
        path::{Path, PathBuf},
        rc::Rc,
        thread,
        time::Duration,
    };

    struct Journey {
        ui: AppWindow,
        app: Rc<RefCell<Desktop>>,
    }
    impl Journey {
        fn connect(profile: &Path) -> Self {
            let (ui, app) = connect(profile, false, None);
            Self { ui, app }
        }
        fn until(&self, label: &str, limit: u64, done: impl Fn(&Desktop) -> bool) {
            let begun = Instant::now();
            while !done(&self.app.borrow()) {
                {
                    let app = self.app.borrow();
                    let view = &app.view;
                    assert!(
                        begun.elapsed().as_secs() < limit,
                        "{label}: {:?}/{:?}, {:?}, {} ticks",
                        view.phase,
                        view.pending,
                        view.problem,
                        view.guest_ticks
                    );
                }
                self.app.borrow_mut().observe(&self.ui, false);
                thread::sleep(Duration::from_millis(5));
            }
        }
        fn still(&self, phase: Phase) {
            self.until("settled phase", 90, |app| {
                app.view.phase == phase && app.view.pending == Pending::None
            });
            assert_eq!(self.app.borrow().view.problem, Problem::None);
        }
        fn begin(&self, game: &Path) {
            assert!(
                self.app
                    .borrow_mut()
                    .open(&self.ui, game.to_owned(), None, GameOpen::Listed)
            );
            self.until("fresh game", 90, |app| {
                app.view.phase == Phase::Playing || app.view.problem != Problem::None
            });
            assert_eq!(self.app.borrow().view.problem, Problem::None);
            self.still(Phase::Playing);
            assert!(self.app.borrow().view.vulkan.is_some());
        }
        fn earn(&self, ticks: u64) {
            self.still(Phase::Playing);
            let begun = Instant::now();
            while self.app.borrow().view.guest_ticks < ticks {
                {
                    let mut app = self.app.borrow_mut();
                    assert_eq!(app.view.phase, Phase::Playing);
                    assert_eq!(app.view.problem, Problem::None);
                    assert!(
                        begun.elapsed().as_secs() < 600,
                        "guest did not reach {ticks}: {}",
                        app.view.guest_ticks
                    );
                    app.player.set_fast_forward(true);
                    app.observe(&self.ui, false);
                }
                thread::sleep(Duration::from_millis(5));
            }
            self.app.borrow_mut().player.set_fast_forward(false);
            eprintln!(
                "Guest reached {ticks} after {:.2?} wall time with fast-forward requested",
                begun.elapsed()
            );
        }
        fn assert_retained_engine(&self) {
            // The chosen developer force and the engine that really runs
            // can differ during startup. At a retained moment, a supported
            // authored cartridge must be running the requested engine.
            let engine = self
                .app
                .borrow()
                .view
                .engine
                .expect("retained moment has an engine");
            match std::env::var("PINCH64_ENGINE").as_deref() {
                Ok("accurate") => assert_eq!(engine.chosen, EngineChoice::Forced(Engine::Exact)),
                Ok("fast") => assert_eq!(engine.chosen, EngineChoice::Forced(Engine::Fast)),
                Err(std::env::VarError::NotPresent) => {
                    assert!(matches!(engine.chosen, EngineChoice::Default(_)))
                }
                _ => panic!("use PINCH64_ENGINE=accurate or fast for this qualification"),
            }
            assert_eq!(engine.running, engine.chosen.engine());
            eprintln!(
                "{} retained engine: chosen {:?}, actually running {:?}",
                self.ui.get_game_name(),
                engine.chosen,
                engine.running
            );
        }
        fn pause(&self) -> u64 {
            self.until("remembered playing", 90, |app| {
                app.recents.playing().is_some() && app.view.pending == Pending::None
            });
            assert!(self.app.borrow_mut().player.request(Action::Pause));
            self.still(Phase::Paused);
            assert!(self.ui.get_screen().keeps_place);
            let ticks = self.app.borrow().view.guest_ticks;
            assert!(ticks >= KEEPS_END_TICKS);
            self.assert_retained_engine();
            eprintln!("{} paused at {ticks}", self.ui.get_game_name());
            ticks
        }
        fn end(&self) {
            self.ui.invoke_request(Intent::EndGame);
            self.still(Phase::Home);
            assert_eq!(self.app.borrow().view.unkept_ends, 0);
        }
        fn other(&self, game: &Path) -> i32 {
            self.ui.invoke_request(Intent::SwitchGames);
            assert_eq!(self.ui.get_progress().settings, SettingsPage::Switch);
            self.until("other retained point", 90, |app| {
                !app.recents.going_on_pending()
                    && app.recents.others().any(|row| {
                        app.recents.games()[row].path == game && app.recents.left_off(row).is_some()
                    })
            });
            let app = self.app.borrow();
            let row = app
                .recents
                .others()
                .find(|&row| app.recents.games()[row].path == game)
                .unwrap() as i32;
            assert!(
                self.ui
                    .get_switch_games()
                    .iter()
                    .any(|other| other.row == row && other.game.continues)
            );
            row
        }
        fn loaded(&self, digest: [u8; 32], ticks: u64, pak: PakChoice) {
            self.until("actual loaded moment", 90, |app| {
                app.view.save_digest == digest
                    && app.view.state_result == StateResult::Loaded
                    && app.next.is_none()
            });
            {
                let app = self.app.borrow();
                assert_eq!(app.view.save_digest, digest);
                assert_eq!(app.view.guest_ticks, ticks);
                assert_eq!(app.view.installed_paks[0], pak);
                assert!(app.view.vulkan.is_some());
            }
            self.assert_retained_engine();
            eprintln!("{} actually restored at {ticks}", self.ui.get_game_name());
            self.still(Phase::Playing);
        }
        fn continue_home(&self, game: &Path) {
            self.until("Home retained point", 90, |app| {
                !app.recents.going_on_pending()
                    && app.recents.games().iter().enumerate().any(|(row, entry)| {
                        entry.path == game && app.recents.left_off(row).is_some()
                    })
            });
            let row = self
                .app
                .borrow()
                .recents
                .games()
                .iter()
                .position(|entry| entry.path == game)
                .unwrap();
            assert!(self.ui.get_recent_games().row_data(row).unwrap().continues);
            self.ui.invoke_continue_recent(row as i32);
        }
        fn finish(self) {
            self.app.borrow_mut().closing = true;
            Desktop::finish(self.app).unwrap();
        }
    }
    fn fixture(profile: &Path, path: &Path, count: usize, pak: u8) -> ([u8; 32], PathBuf, PathBuf) {
        let mut code = Vec::new();
        for _ in 0..count {
            code.extend(guest::count_sram(0xc00));
        }
        code.extend(guest::vi_ntsc(0x10_0000));
        code.extend([0x1000_ffff, 0]);
        assert!(0x400 + 4 * code.len() < 0xc00);
        let rom = guest::rom(code);
        let digest: [u8; 32] = Sha256::digest(&rom).into();
        let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        fs::write(path, rom).unwrap();
        let mut ports = b"P64PRT\x02".to_vec();
        ports.extend(digest);
        ports.extend([1, 3, 3, 3, pak, 3, 3, 3]);
        fs::write(profile.join(format!("ports-{hex}.bin")), ports).unwrap();
        (
            digest,
            profile.join("saves").join(format!("{hex}.sav")),
            profile.join("states").join(format!("{hex}-end.state")),
        )
    }
    fn expected(counter: u32) -> Vec<u8> {
        let mut save = vec![0xff; 32 * 1024];
        save[..4].copy_from_slice(&counter.to_be_bytes());
        save
    }
    i_slint_backend_testing::init_no_event_loop();
    let folder = tempfile::tempdir().unwrap();
    let profile = folder.path().join("profile");
    fs::create_dir(&profile).unwrap();
    let [a, b] = ["a.z64", "b.z64"].map(|name| folder.path().join(name));
    let (ad, asave, aend) = fixture(&profile, &a, 1, 0);
    let (bd, bsave, bend) = fixture(&profile, &b, 2, 2);
    let preserved = || {
        assert_eq!(fs::read(&asave).unwrap(), expected(0));
        assert_eq!(fs::read(&bsave).unwrap(), expected(1));
    };
    let kept = |digest, end: &Path| {
        assert!(end.is_file());
        assert!(can_go_on(&profile, &digest, false));
    };

    let journey = Journey::connect(&profile);
    journey.begin(&a);
    journey.earn(KEEPS_END_TICKS + KEEPS_END_TICKS / 60);
    let mut at = journey.pause();
    assert_eq!(
        journey.app.borrow().view.installed_paks[0],
        PakChoice::NoPak
    );
    assert!(!aend.exists());
    journey.end();
    kept(ad, &aend);
    assert_eq!(fs::read(&asave).unwrap(), expected(0));

    journey.begin(&b);
    journey.earn(KEEPS_END_TICKS + KEEPS_END_TICKS / 10);
    let mut bt = journey.pause();
    assert_ne!(at, bt);
    assert_eq!(
        journey.app.borrow().view.installed_paks[0],
        PakChoice::Rumble
    );
    assert!(!bend.exists());
    let row = journey.other(&a);
    journey.ui.invoke_switch_game(row, true);
    journey.loaded(ad, at, PakChoice::NoPak);
    kept(bd, &bend);
    preserved();

    // A -> B -> A; each departure really ends and retains its moment.
    at = journey.pause();
    let row = journey.other(&b);
    journey.ui.invoke_switch_game(row, true);
    journey.loaded(bd, bt, PakChoice::Rumble);
    kept(ad, &aend);
    preserved();
    bt = journey.pause();
    let row = journey.other(&a);
    journey.ui.invoke_switch_game(row, true);
    journey.loaded(ad, at, PakChoice::NoPak);
    kept(bd, &bend);
    preserved();

    // Advance A beyond the earlier moment before making B disappear.
    journey.earn(at + KEEPS_END_TICKS / 60);
    at = journey.pause();
    let b_point_before_failure = fs::read(&bend).unwrap();
    let row = journey.other(&b);
    journey.ui.invoke_switch_game(row, true);
    journey.until("accepted real preflight and End", 90, |app| {
        app.next
            .as_ref()
            .is_some_and(|next| next.game.path == b && next.identity.is_some())
    });
    let away = b.with_extension("away");
    fs::rename(&b, &away).unwrap();
    journey.until("late open failure at Home", 90, |app| {
        app.view.phase == Phase::Home
            && app.view.pending == Pending::None
            && app.next.is_none()
            && matches!(app.view.problem, Problem::ReadGame | Problem::SwitchChanged)
    });
    kept(ad, &aend);
    assert_eq!(fs::read(&bend).unwrap(), b_point_before_failure);
    preserved();
    journey.continue_home(&a);
    journey.loaded(ad, at, PakChoice::NoPak);
    fs::rename(&away, &b).unwrap();
    kept(bd, &bend);
    preserved();
    at = journey.pause();
    journey.end();
    kept(ad, &aend);
    journey.finish();

    // New Desktop, new worker and only the same ordinary saves and states.
    let cold = Journey::connect(&profile);
    cold.continue_home(&a);
    cold.loaded(ad, at, PakChoice::NoPak);
    preserved();
    cold.pause();
    let row = cold.other(&b);
    cold.ui.invoke_switch_game(row, true);
    cold.loaded(bd, bt, PakChoice::Rumble);
    preserved();
    cold.pause();
    cold.end();
    cold.finish();
    preserved();
}
