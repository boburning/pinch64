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
    /// The open failed, was cancelled, or the session ended with a
    /// problem. The player stays on Home so the message can be read, and
    /// exits with a failure status when the window closes.
    Failed,
}

#[derive(Default)]
pub(super) struct ExitAfter {
    armed: bool,
    stage: Stage,
    /// The launched game reached a session, not only an open.
    played: bool,
}

impl ExitAfter {
    pub(super) fn new(armed: bool) -> Self {
        Self {
            armed,
            ..Self::default()
        }
    }

    /// Follow one observation. True once, when the launched game has ended
    /// cleanly and the player should exit.
    pub(super) fn observe(
        &mut self,
        phase: Phase,
        pending: Pending,
        problem: Problem,
        save_blocked: bool,
    ) -> bool {
        if !self.armed {
            return false;
        }
        let idle_home = phase == Phase::Home && pending == Pending::None;
        match self.stage {
            Stage::Waiting if !idle_home => self.stage = Stage::Running,
            Stage::Running if idle_home => {
                // Only a session that reached play and returned Home with
                // its progress written counts as ended.
                self.stage = if problem == Problem::None && !save_blocked && self.played {
                    Stage::Ended
                } else {
                    Stage::Failed
                };
                return self.stage == Stage::Ended;
            }
            _ => {}
        }
        if self.stage == Stage::Running && phase != Phase::Home {
            self.played = true;
        }
        false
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

    fn run(armed: bool, steps: &[((Phase, Pending), Problem, bool)]) -> (Vec<bool>, bool) {
        let mut exit = ExitAfter::new(armed);
        let quits = steps
            .iter()
            .map(|&((phase, pending), problem, blocked)| {
                exit.observe(phase, pending, problem, blocked)
            })
            .collect();
        (quits, exit.failed())
    }

    #[test]
    fn a_launched_game_that_ends_cleanly_exits_once_with_success() {
        let ok = Problem::None;
        let (quits, failed) = run(
            true,
            &[
                // Home before the command-line open starts.
                (HOME, ok, false),
                (OPENING, ok, false),
                (PLAYING, ok, false),
                (HOME, ok, false),
                (HOME, ok, false),
            ],
        );
        assert_eq!(quits, [false, false, false, true, false]);
        assert!(!failed);
    }

    #[test]
    fn a_failed_or_cancelled_open_or_a_problem_stays_and_fails() {
        let ok = Problem::None;
        for steps in [
            // The open failed.
            vec![(OPENING, ok, false), (HOME, Problem::ReadGame, false)],
            // The open was cancelled, so no game ran.
            vec![(OPENING, ok, false), (HOME, ok, false)],
            // The game stopped with a problem.
            vec![(PLAYING, ok, false), (HOME, Problem::GameStopped, false)],
            // Its progress could not be written.
            vec![(PLAYING, ok, false), (HOME, ok, true)],
            // The window closed before the open started.
            vec![(HOME, ok, false)],
        ] {
            let (quits, failed) = run(true, &steps);
            assert!(quits.iter().all(|quit| !quit), "{steps:?}");
            assert!(failed, "{steps:?}");
        }
    }

    #[test]
    fn without_the_option_nothing_changes() {
        let ok = Problem::None;
        let (quits, failed) = run(
            false,
            &[
                (OPENING, ok, false),
                (PLAYING, ok, false),
                (HOME, ok, false),
            ],
        );
        assert!(quits.iter().all(|quit| !quit));
        assert!(!failed);
    }
}
