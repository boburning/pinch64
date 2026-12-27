// SPDX-License-Identifier: GPL-3.0-or-later

//! Go on in the last game when the player starts, for those who set that.

use std::path::Path;
use std::time::{Duration, Instant};

use pinch64_player::{Observation, Pending, Phase, Problem, ReopenMark, StateResult};
use slint::ComponentHandle;

use super::launch::{file_name, game_name};
use crate::{AppWindow, PlayerMessages};

/// How long a look at the last game may take, such as on a slow drive. The
/// player may be about to do something else by then.
const PATIENCE: Duration = Duration::from_secs(5);

/// A game that played this long has shown that it works.
const WORKS: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct Reopen {
    /// None if the setting is off, or if another window has it.
    mark: Option<ReopenMark>,
    /// The mark can't be kept, so nothing would stop a second failure.
    unnoted: bool,
    /// Since when to wait for the look at the last game.
    waiting: Option<Instant>,
    /// The mark notes an attempt, now or by an earlier process.
    trying: bool,
    /// That attempt is this window's.
    mine: bool,
    /// The game stopped, so its end doesn't show that it works.
    stopped: bool,
    playing: Option<Instant>,
}

impl Reopen {
    /// Get ready to open the last game, if nothing else was asked for.
    pub(super) fn start(profile: &Path, last: bool) -> Self {
        let mut reopen = Self::default();
        reopen.hold(profile);
        reopen.waiting = last.then(Instant::now);
        reopen
    }

    /// Keep other windows from opening the game that this one may have open.
    pub(super) fn hold(&mut self, profile: &Path) {
        if self.mark.is_some() {
            return;
        }
        match ReopenMark::hold(profile) {
            Ok(mark) => self.mark = mark,
            Err(_) => self.unnoted = true,
        }
        self.trying = self.mark.as_mut().is_some_and(ReopenMark::failed);
    }

    /// Whether the game may open, which is an attempt from now on.
    fn attempt(&mut self) -> bool {
        let Some(mark) = &mut self.mark else {
            return false;
        };
        // What it left of a failed note is not an attempt.
        self.trying = mark.attempt().is_ok();
        self.unnoted = !self.trying;
        if self.unnoted {
            mark.settle();
        }
        self.mine = self.trying;
        self.trying
    }

    #[cfg(test)]
    pub(super) fn waits(&self) -> bool {
        self.waiting.is_some()
    }

    /// The player does something, so no game may open by itself now.
    pub(super) fn give_up(&mut self) {
        self.waiting = None;
    }

    pub(super) fn observe(&mut self, view: &Observation) {
        // These could happen each time too.
        let failed =
            view.problem == Problem::Worker || view.state_result == StateResult::RecoverRenderer;
        self.stopped |= self.mine && failed;
        self.follow(view.phase, view.pending, Instant::now());
    }

    fn follow(&mut self, phase: Phase, pending: Pending, now: Instant) {
        if !self.trying {
            return;
        }
        match phase {
            Phase::Playing => {
                let since = *self.playing.get_or_insert(now);
                if now.duration_since(since) >= WORKS {
                    self.settle();
                }
                return;
            }
            Phase::Interrupted => self.stopped = true,
            Phase::Home if pending == Pending::None => self.ended(),
            _ => {}
        }
        self.playing = None;
    }

    /// The player could leave the game, or it never opened.
    pub(super) fn ended(&mut self) {
        if self.mine && !self.stopped {
            self.settle();
        }
    }

    fn settle(&mut self) {
        if let Some(mark) = &mut self.mark {
            mark.settle();
        }
        (self.trying, self.mine) = (false, false);
    }
}

impl super::Desktop {
    /// Go on in the last game once it is known whether that can be.
    pub(super) fn reopen_last(&mut self, ui: &AppWindow) {
        let Some(since) = self.reopen.waiting else {
            return;
        };
        if !self.idle() || since.elapsed() > PATIENCE {
            self.reopen.give_up();
            return;
        }
        if self.recents.looking_at_last() {
            return;
        }
        self.reopen.give_up();
        let Some(game) = self.recents.last_left_off() else {
            return;
        };
        let text = ui.global::<PlayerMessages>();
        self.message = if self.reopen.trying {
            let name = game_name(ui, &file_name(&game.path), game.add_on.as_ref());
            text.invoke_last_went_wrong(name)
        } else if self.reopen.attempt() {
            self.continue_recent(ui, 0);
            return;
        } else if self.reopen.unnoted {
            text.get_last_unnoted()
        } else {
            // Another window may have it open.
            return;
        };
        self.observe(ui, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_attempt_works_once_the_game_plays_a_while_or_the_player_leaves_it() {
        let folder = tempfile::tempdir().unwrap();
        let now = Instant::now();
        let attempt = || {
            let mut reopen = Reopen::start(folder.path(), true);
            assert!(reopen.attempt());
            reopen
        };
        let failed = || Reopen::start(folder.path(), true).trying;
        let none = Pending::None;

        let mut reopen = attempt();
        reopen.follow(Phase::Home, Pending::Opening, now);
        reopen.follow(Phase::Playing, none, now);
        reopen.follow(Phase::Playing, none, now + WORKS / 2);
        // Only play counts.
        reopen.follow(Phase::Paused, none, now + WORKS / 2);
        reopen.follow(Phase::Playing, none, now + WORKS);
        assert!(reopen.trying);
        drop(reopen);
        assert!(failed());

        let mut reopen = attempt();
        reopen.follow(Phase::Playing, none, now);
        reopen.follow(Phase::Playing, none, now + WORKS);
        drop(reopen);
        assert!(!failed());

        // Cancelled, refused, or ended soon.
        let mut reopen = attempt();
        reopen.follow(Phase::Home, none, now);
        drop(reopen);
        assert!(!failed());

        // A game that stopped may do so each time.
        let mut reopen = attempt();
        reopen.follow(Phase::Interrupted, none, now);
        reopen.follow(Phase::Home, none, now);
        reopen.ended();
        drop(reopen);
        assert!(failed());

        // Home says nothing about an earlier process, but a game that plays
        // does.
        let mut reopen = Reopen::start(folder.path(), true);
        reopen.follow(Phase::Home, none, now);
        reopen.ended();
        assert!(reopen.trying);
        reopen.follow(Phase::Playing, none, now);
        reopen.follow(Phase::Playing, none, now + WORKS);
        drop(reopen);
        assert!(!failed());
    }
}
