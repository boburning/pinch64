// SPDX-License-Identifier: GPL-3.0-or-later

//! `--exit-after-game`: an external launcher starts the player with one
//! game and gets control back when that game ends.

use pinch64_player::{Pending, Phase, Problem};

/// What the launched game has done so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Stage {
    /// Not armed, or the command-line open has not started yet.
    #[default]
    Waiting,
    /// The open, or the session, is under way.
    Running,
    /// The session ended with nothing wrong: the player exits now.
    Ended,
    /// The open was refused, failed or cancelled, the game stopped with a
    /// problem, or its saves were copied elsewhere instead of written. The
    /// player exits with a failure status.
    Failed,
}

/// The facts of one observation that decide the launched game's outcome.
#[derive(Clone, Copy, Debug)]
pub(super) struct Seen {
    pub phase: Phase,
    pub pending: Pending,
    pub problem: Problem,
    /// The worker reported a save copy, made instead of writing the
    /// profile's saves.
    pub copied: bool,
    pub movie_failed: bool,
}

#[derive(Default)]
pub(super) struct ExitAfter {
    armed: bool,
    stage: Stage,
    /// The launched game reached a session, not only an open.
    played: bool,
    /// The session stopped with a problem, and no retry has run cleanly
    /// since.
    stopped: bool,
}

impl ExitAfter {
    pub(super) fn new(armed: bool) -> Self {
        Self {
            armed,
            ..Self::default()
        }
    }

    pub(super) fn armed(&self) -> bool {
        self.armed
    }

    /// The command-line open was refused, for example because a dropped
    /// game was already opening. Whatever happens next is not the
    /// launched game.
    pub(super) fn refused(&mut self) {
        if self.armed {
            self.stage = Stage::Failed;
        }
    }

    /// The command-line open was accepted, before its first observation.
    pub(super) fn accepted(&mut self) {
        if self.stage == Stage::Waiting {
            self.stage = Stage::Running;
        }
    }

    /// Follow one observation. True once, when the player should exit now:
    /// after a clean end, or after the end of a game that had stopped with
    /// a problem, which the player already showed. A failed open, and a
    /// save copy, stay on Home with their message until the window closes.
    pub(super) fn observe(&mut self, seen: Seen) -> bool {
        if !self.armed {
            return false;
        }
        let home = seen.phase == Phase::Home;
        let idle_home = home && seen.pending == Pending::None;
        match self.stage {
            Stage::Waiting if !idle_home => self.stage = Stage::Running,
            Stage::Running if idle_home => {
                // A save copy keeps its receipt on Home until the window
                // closes; a game that stopped already showed its problem.
                let ended = self.played && !seen.copied && !seen.movie_failed;
                let clean = ended && !self.stopped && seen.problem == Problem::None;
                self.stage = if clean { Stage::Ended } else { Stage::Failed };
                // A worker failure stays on Home to show the uncertain outcome.
                return clean || (ended && self.stopped && seen.problem == Problem::None);
            }
            _ => {}
        }
        if self.stage == Stage::Running && !home {
            self.played = true;
            match (seen.phase, seen.problem) {
                (Phase::Interrupted, problem) if problem != Problem::None => self.stopped = true,
                (Phase::Playing | Phase::Paused, Problem::None) => self.stopped = false,
                _ => {}
            }
        }
        false
    }

    /// A failure waits on Home for the player to read it and leave.
    pub(super) fn waiting_to_leave(&self) -> bool {
        self.armed && self.stage == Stage::Failed
    }

    /// Whether a gamepad can leave now, from an idle Home with no panel
    /// open. A worker failure blocks every control, so only a window close
    /// leaves it.
    pub(super) fn gamepad_leaves(&self, idle_home: bool, panel: bool, problem: Problem) -> bool {
        self.waiting_to_leave() && idle_home && !panel && problem != Problem::Worker
    }

    /// Whether the process should report a failure when it exits.
    pub(super) fn failed(&self) -> bool {
        self.armed && self.stage != Stage::Ended
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: (Phase, Pending) = (Phase::Home, Pending::None);
    const OPENING: (Phase, Pending) = (Phase::Home, Pending::Opening);
    const PLAYING: (Phase, Pending) = (Phase::Playing, Pending::None);
    const PAUSED: (Phase, Pending) = (Phase::Paused, Pending::None);
    const STOPPED: (Phase, Pending) = (Phase::Interrupted, Pending::None);
    const OK: Problem = Problem::None;

    fn run(armed: bool, steps: &[((Phase, Pending), Problem, bool)]) -> (Vec<bool>, bool) {
        let mut exit = ExitAfter::new(armed);
        let quits = steps
            .iter()
            .map(|&((phase, pending), problem, copied)| {
                exit.observe(Seen {
                    phase,
                    pending,
                    problem,
                    copied,
                    movie_failed: false,
                })
            })
            .collect();
        (quits, exit.failed())
    }

    #[test]
    fn a_movie_write_failure_stays_on_home_before_automatic_exit() {
        let mut exit = ExitAfter::new(true);
        for (phase, movie_failed) in [
            (Phase::Playing, false),
            (Phase::Home, true),
            (Phase::Home, true),
        ] {
            assert!(!exit.observe(Seen {
                phase,
                pending: Pending::None,
                problem: OK,
                copied: false,
                movie_failed
            }));
        }
        assert!(exit.waiting_to_leave());
        assert!(exit.failed());
    }

    #[test]
    fn a_launched_game_that_ends_cleanly_exits_once_with_success() {
        let (quits, failed) = run(
            true,
            &[
                // Home before the command-line open starts.
                (HOME, OK, false),
                (OPENING, OK, false),
                (PLAYING, OK, false),
                (PAUSED, OK, false),
                (HOME, OK, false),
                (HOME, OK, false),
            ],
        );
        assert_eq!(quits, [false, false, false, false, true, false]);
        assert!(!failed);
        // A stop that a retry cleared.
        let (quits, failed) = run(
            true,
            &[
                (OPENING, OK, false),
                (PLAYING, OK, false),
                (STOPPED, Problem::GameStopped, false),
                (PLAYING, OK, false),
                (HOME, OK, false),
            ],
        );
        assert_eq!(quits, [false, false, false, false, true]);
        assert!(!failed);
    }

    #[test]
    fn a_game_that_stopped_and_was_ended_exits_with_failure() {
        // Ending a stopped game returns Home with no problem left to show.
        let (quits, failed) = run(
            true,
            &[
                (OPENING, OK, false),
                (PLAYING, OK, false),
                (STOPPED, Problem::GameStopped, false),
                (HOME, OK, false),
            ],
        );
        assert_eq!(quits, [false, false, false, true]);
        assert!(failed);
    }

    #[test]
    fn a_failed_open_or_a_save_copy_stays_on_home_and_fails() {
        for steps in [
            // The open failed.
            vec![(OPENING, OK, false), (HOME, Problem::ReadGame, false)],
            // The open was cancelled, so no game ran.
            vec![(OPENING, OK, false), (HOME, OK, false)],
            // The saves were copied elsewhere and the game ended.
            vec![(PAUSED, Problem::WriteSave, false), (HOME, OK, true)],
            // The worker failed.
            vec![(PLAYING, OK, false), (HOME, Problem::Worker, false)],
            // The worker failed after the game stopped.
            vec![
                (PLAYING, OK, false),
                (STOPPED, Problem::GameStopped, false),
                (HOME, Problem::Worker, false),
            ],
            // The window closed before the open started.
            vec![(HOME, OK, false)],
        ] {
            let (quits, failed) = run(true, &steps);
            assert!(quits.iter().all(|quit| !quit), "{steps:?}");
            assert!(failed, "{steps:?}");
        }
    }

    #[test]
    fn a_refused_command_line_open_fails_even_if_another_game_ends_cleanly() {
        let seen = |(phase, pending): (Phase, Pending)| Seen {
            phase,
            pending,
            problem: OK,
            copied: false,
            movie_failed: false,
        };
        // Refused before any observation.
        let mut exit = ExitAfter::new(true);
        exit.refused();
        for step in [OPENING, PLAYING, HOME] {
            assert!(!exit.observe(seen(step)));
        }
        assert!(exit.failed());
        // Refused because a dropped game was already opening.
        let mut exit = ExitAfter::new(true);
        assert!(!exit.observe(seen(OPENING)));
        exit.refused();
        for step in [PLAYING, HOME] {
            assert!(!exit.observe(seen(step)));
        }
        assert!(exit.failed());
    }

    #[test]
    fn an_accepted_open_that_failed_before_it_was_seen_fails() {
        let seen = |(phase, pending): (Phase, Pending), problem| Seen {
            phase,
            pending,
            problem,
            copied: false,
            movie_failed: false,
        };
        let mut exit = ExitAfter::new(true);
        exit.accepted();
        assert!(!exit.observe(seen(HOME, Problem::ReadGame)));
        // A dropped game that ends cleanly does not count.
        for step in [OPENING, PLAYING, HOME] {
            assert!(!exit.observe(seen(step, OK)));
        }
        assert!(exit.failed());
    }

    #[test]
    fn only_a_failure_waits_to_be_left() {
        let seen = |(phase, pending): (Phase, Pending)| Seen {
            phase,
            pending,
            problem: OK,
            copied: false,
            movie_failed: false,
        };
        let mut exit = ExitAfter::new(true);
        assert!(!exit.waiting_to_leave());
        exit.accepted();
        exit.observe(seen(PLAYING));
        assert!(!exit.waiting_to_leave());
        exit.observe(seen(HOME));
        assert!(!exit.waiting_to_leave(), "a clean end exits instead");
        let mut exit = ExitAfter::new(true);
        exit.refused();
        assert!(exit.waiting_to_leave());
        // It stays after another game, as the exit status does.
        for step in [OPENING, PLAYING, HOME] {
            exit.observe(seen(step));
        }
        assert!(exit.waiting_to_leave());
        let mut exit = ExitAfter::new(false);
        exit.refused();
        assert!(!exit.waiting_to_leave());
    }

    #[test]
    fn a_gamepad_leaves_only_a_plain_home() {
        let mut exit = ExitAfter::new(true);
        assert!(!exit.gamepad_leaves(true, false, Problem::ReadGame));
        exit.refused();
        assert!(exit.gamepad_leaves(true, false, Problem::ReadGame));
        assert!(exit.gamepad_leaves(true, false, OK));
        assert!(
            !exit.gamepad_leaves(false, false, OK),
            "opening another game"
        );
        assert!(
            !exit.gamepad_leaves(true, true, OK),
            "a panel such as Gamepads"
        );
        assert!(!exit.gamepad_leaves(true, false, Problem::Worker));
    }

    #[test]
    fn without_the_option_nothing_changes() {
        let (quits, failed) = run(
            false,
            &[
                (OPENING, OK, false),
                (STOPPED, Problem::GameStopped, false),
                (HOME, OK, false),
            ],
        );
        assert!(quits.iter().all(|quit| !quit));
        assert!(!failed);
        let mut exit = ExitAfter::new(false);
        exit.refused();
        assert!(!exit.failed());
    }
}
