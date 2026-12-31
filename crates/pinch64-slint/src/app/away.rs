// SPDX-License-Identifier: GPL-3.0-or-later

//! Pause the game while the player uses another window, where no control
//! reaches it, and go on when they come back. The pause menu stays out of
//! the way, so a click that brings the window back can't hit it.

use std::time::{Duration, Instant};

use pinch64_player::{Action, Observation, Pending, Phase};
use slint::{ComponentHandle, SharedString};

use super::quick::primary_missing;
use crate::{AppWindow, PlayerMessages};

/// Some desktops take the focus for a moment, such as to show a message.
const GONE: Duration = Duration::from_millis(300);

/// The pause that this began, if any.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Stage {
    #[default]
    None,
    /// `primary_missing`: the first gamepad was already gone then.
    Pausing {
        primary_missing: bool,
    },
    Paused {
        primary_missing: bool,
    },
    Resuming,
}

#[derive(Debug, Default)]
pub(super) struct Away {
    /// When another window took the focus. A window that never had it, as
    /// one from a launcher can be, isn't away.
    left: Option<Instant>,
    stage: Stage,
    /// Until when a notice was kept waiting.
    held: Option<Instant>,
}

/// The parts of an observation that matter here.
#[derive(Clone, Copy)]
struct View {
    phase: Phase,
    pending: bool,
    /// Something else decides when this game pauses.
    busy: bool,
    can_resume: bool,
    primary_missing: bool,
}

impl Away {
    pub(super) fn focus(&mut self, focused: bool, now: Instant) {
        self.left = (!focused).then_some(self.left.unwrap_or(now));
    }

    pub(super) fn hides_menu(&self) -> bool {
        self.stage != Stage::None
    }

    /// What to ask the player for now.
    fn next(&mut self, view: View, now: Instant) -> Option<Action> {
        if view.pending {
            return None;
        }
        let gone = self
            .left
            .is_some_and(|left| now.duration_since(left) >= GONE);
        match (self.stage, view.phase) {
            (Stage::Pausing { primary_missing }, Phase::Paused) => {
                self.stage = Stage::Paused { primary_missing };
            }
            (Stage::Paused { .. }, Phase::Paused) => {}
            // The pause was refused, play goes on, or the game ended.
            _ => self.stage = Stage::None,
        }
        match self.stage {
            Stage::Paused { primary_missing } if self.left.is_none() => {
                // A gamepad that went missing meanwhile keeps the pause.
                if view.can_resume && (primary_missing || !view.primary_missing) {
                    self.stage = Stage::Resuming;
                    Some(Action::Resume)
                } else {
                    self.stage = Stage::None;
                    None
                }
            }
            Stage::None if gone && view.phase == Phase::Playing && !view.busy => {
                self.stage = Stage::Pausing {
                    primary_missing: view.primary_missing,
                };
                Some(Action::Pause)
            }
            _ => None,
        }
    }
}

impl super::Desktop {
    pub(super) fn follow_focus(&mut self) {
        // Closing needs the menu. A failed attempt also requires a
        // deliberate choice before leaving the verified movie position.
        if self.closing || self.view.practice_failed {
            self.away.stage = Stage::None;
            self.away.held = None;
            return;
        }
        let busy = self.player.speed().background || self.quick.is_some() || self.picking;
        let view = View {
            busy: busy || directed(&self.view),
            phase: self.view.phase,
            pending: self.view.pending != Pending::None,
            can_resume: self.can_resume(),
            primary_missing: primary_missing(&self.view),
        };
        if let Some(action) = self.away.next(view, Instant::now())
            && !self.player.request(action)
        {
            self.away.stage = Stage::None;
        }
        self.hold_notice(Instant::now());
    }

    /// Nobody is reading: a notice from before waits for the return.
    fn hold_notice(&mut self, now: Instant) {
        let since = self.away.held.take();
        if self.away.hides_menu() {
            if let (Some(since), Some(notice)) = (since, &mut self.notice) {
                notice.until += now.duration_since(since);
            }
            self.away.held = Some(now);
        }
    }

    pub(super) fn away_notice(&self, ui: &AppWindow) -> Option<SharedString> {
        (self.view.phase == Phase::Paused && self.away.hides_menu())
            .then(|| ui.global::<PlayerMessages>().get_away())
    }
}

/// A pause in a room also stops the other player. Frame advance has already
/// stopped the game, and a run toward a Pak change pauses by itself.
fn directed(view: &Observation) -> bool {
    view.room.is_some() || view.hold.is_some() || view.pak_run
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAYING: View = View {
        phase: Phase::Playing,
        pending: false,
        busy: false,
        can_resume: false,
        primary_missing: false,
    };
    const PAUSED: View = View {
        phase: Phase::Paused,
        can_resume: true,
        ..PLAYING
    };
    const PENDING: View = View {
        pending: true,
        ..PLAYING
    };

    fn at(ms: u64) -> Instant {
        use std::sync::LazyLock;
        static START: LazyLock<Instant> = LazyLock::new(Instant::now);
        *START + Duration::from_millis(ms)
    }

    fn pauses(action: Option<Action>) -> bool {
        matches!(action, Some(Action::Pause))
    }

    fn resumes(action: Option<Action>) -> bool {
        matches!(action, Some(Action::Resume))
    }

    /// Paused by leaving at 0.
    fn away() -> Away {
        let mut away = Away::default();
        away.focus(false, at(0));
        assert!(pauses(away.next(PLAYING, at(300))));
        assert!(away.next(PENDING, at(310)).is_none());
        assert!(away.next(PAUSED, at(320)).is_none());
        away
    }

    #[test]
    fn a_game_pauses_in_another_window_and_goes_on_after_it() {
        let mut away = away();
        assert!(away.next(PAUSED, at(60_000)).is_none());
        assert!(away.hides_menu());
        away.focus(true, at(61_000));
        assert!(resumes(away.next(PAUSED, at(61_000))));
        // The menu doesn't flash up before play goes on.
        assert!(away.hides_menu());
        assert!(away.next(PLAYING, at(61_010)).is_none());
        assert!(!away.hides_menu());
        // The next time works the same.
        away.focus(false, at(70_000));
        assert!(pauses(away.next(PLAYING, at(70_300))));
    }

    #[test]
    fn a_short_loss_or_a_window_that_never_had_the_focus_plays_on() {
        let mut away = Away::default();
        assert!(away.next(PLAYING, at(9_000)).is_none());
        away.focus(false, at(10_000));
        // A repeated event doesn't start the wait again.
        away.focus(false, at(10_200));
        assert!(away.next(PLAYING, at(10_299)).is_none());
        away.focus(true, at(10_299));
        assert!(away.next(PLAYING, at(20_000)).is_none());
        assert!(!away.hides_menu());
    }

    #[test]
    fn returning_during_the_pause_waits_for_it_first() {
        let mut away = Away::default();
        away.focus(false, at(0));
        assert!(pauses(away.next(PLAYING, at(300))));
        away.focus(true, at(301));
        assert!(away.next(PENDING, at(301)).is_none());
        assert!(resumes(away.next(PAUSED, at(310))));
    }

    #[test]
    fn a_pause_of_the_players_own_stays() {
        let mut away = Away::default();
        away.focus(false, at(0));
        assert!(away.next(PAUSED, at(9_000)).is_none());
        assert!(!away.hides_menu());
        away.focus(true, at(9_100));
        assert!(away.next(PAUSED, at(9_100)).is_none());
    }

    #[test]
    fn a_new_problem_shows_the_pause_menu_on_return() {
        let lost = View {
            primary_missing: true,
            ..PAUSED
        };
        let risk = View {
            can_resume: false,
            ..PAUSED
        };
        for problem in [lost, risk] {
            let mut away = away();
            away.focus(true, at(9_000));
            assert!(away.next(problem, at(9_000)).is_none());
            assert!(!away.hides_menu());
        }
        // One that was missing before is no news.
        let mut away = Away::default();
        away.focus(false, at(0));
        let playing = View {
            primary_missing: true,
            ..PLAYING
        };
        assert!(pauses(away.next(playing, at(300))));
        assert!(away.next(lost, at(310)).is_none());
        away.focus(true, at(9_000));
        assert!(resumes(away.next(lost, at(9_000))));
    }

    #[test]
    fn a_busy_game_and_a_stopped_game_are_left_alone() {
        let mut away = Away::default();
        away.focus(false, at(0));
        let busy = View {
            busy: true,
            ..PLAYING
        };
        assert!(away.next(busy, at(9_000)).is_none());
        let mut away = self::away();
        let stopped = View {
            phase: Phase::Interrupted,
            ..PAUSED
        };
        assert!(away.next(stopped, at(9_000)).is_none());
        assert!(!away.hides_menu());
    }

    #[test]
    fn the_window_hides_the_pause_menu_and_keeps_a_notice_while_away() {
        use slint::winit_030::winit::event::WindowEvent;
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
        let app = super::super::Desktop::connect(&ui, startup).unwrap();
        {
            let desktop = &mut *app.borrow_mut();
            desktop.event(&ui, &WindowEvent::Focused(false));
            assert!(desktop.away.left.is_some());
            desktop.view.phase = Phase::Playing;
            desktop.tell("State saved".into());
            desktop.view.phase = Phase::Paused;
            desktop.away.stage = Stage::Paused {
                primary_missing: false,
            };
            let left = Instant::now();
            desktop.notice.as_mut().unwrap().until = left + Duration::from_millis(200);
            desktop.hold_notice(left);
            // News waits too.
            desktop.unwritable = Some("Nothing is saved".into());
            desktop.view.state_unkept = 1;
            desktop.warn_unkept(&ui);
            desktop.warn_unwritable(&ui);
            assert_eq!(
                (desktop.state_unkept, desktop.unwritable.is_some()),
                (0, true)
            );
            desktop.project(&ui);
            let screen = ui.get_screen();
            assert!(screen.quick && screen.waiting && screen.paused);
            assert_eq!(screen.notice, "Paused while you are in another window");
            std::thread::sleep(Duration::from_millis(250));
            let back = Instant::now();
            desktop.hold_notice(back);
            let rest = desktop.notice.as_ref().unwrap().until - back;
            assert_eq!(rest, Duration::from_millis(200));
            desktop.notice.as_mut().unwrap().until = back + Duration::from_secs(60);
            desktop.away.stage = Stage::Resuming;
            desktop.view.phase = Phase::Playing;
            desktop.project(&ui);
            assert_eq!(ui.get_screen().notice, "State saved");
            desktop.away.stage = Stage::None;
            desktop.warn_unkept(&ui);
            assert_eq!(desktop.state_unkept, 1);
            desktop.warn_unwritable(&ui);
            assert_eq!(desktop.notice(), "Nothing is saved");
            // Closing asks its questions in the pause menu.
            desktop.view.phase = Phase::Paused;
            desktop.closing = true;
            desktop.follow_focus();
            desktop.project(&ui);
            assert!(!ui.get_screen().quick);
            desktop.closing = false;
            desktop.event(&ui, &WindowEvent::Focused(true));
            assert!(desktop.away.left.is_none());
            // Every look at the player follows up. Here no game is left.
            desktop.away.stage = Stage::Resuming;
            desktop.observe(&ui, false);
            assert!(!desktop.away.hides_menu());
            assert!(desktop.view.phase == Phase::Home);
        }
        super::super::Desktop::finish(app).unwrap();
    }
}
