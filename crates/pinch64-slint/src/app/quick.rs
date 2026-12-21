// SPDX-License-Identifier: GPL-3.0-or-later

//! Quick save and load of the session's temporary state, from F2 and F1
//! or Back with a bumper. A save during play keeps playing. A load from
//! play pauses, loads and resumes, with the pause menu hidden meanwhile.

use std::time::{Duration, Instant};

use pinch64_player::{Action, Observation, Pending, Phase, StateResult};
use slint::{ComponentHandle, SharedString};

use super::progress;
use crate::{AppWindow, Intent, PlayerMessages};

/// How long a notice stays over the game.
const NOTICE: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// The pause before a load from play.
    Pausing,
    /// The capture or load is queued.
    Acting,
    /// The resume after a load from play.
    Resuming,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct QuickRun {
    save: bool,
    /// A load from play: pause, load, then resume with the menu hidden.
    from_play: bool,
    stage: Stage,
}

impl QuickRun {
    /// The pause menu stays hidden for a load from play.
    pub(super) fn hides_menu(self) -> bool {
        self.from_play
    }
}

/// The parts of an observation a quick action follows.
#[derive(Clone, Copy)]
struct View {
    phase: Phase,
    pending: Pending,
    state_result: StateResult,
}

impl From<&Observation> for View {
    fn from(view: &Observation) -> Self {
        Self {
            phase: view.phase,
            pending: view.pending,
            state_result: view.state_result,
        }
    }
}

/// What follows a quick action after an observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    /// The worker is still busy.
    Wait,
    /// The pause before a load finished: load now.
    Load,
    Saved,
    Loaded,
    /// Play continues after a load from play.
    Resumed,
    /// A save during play was refused; play goes on.
    NotSaved,
    /// Stopped after a refusal: the progress page says why.
    Explain,
    /// The game stopped, or a resume was refused.
    Stop,
}

impl QuickRun {
    fn next(self, view: View) -> Next {
        if view.pending != Pending::None {
            return Next::Wait;
        }
        match self.stage {
            Stage::Pausing if view.phase == Phase::Paused => Next::Load,
            Stage::Resuming if view.phase == Phase::Playing => Next::Resumed,
            Stage::Pausing | Stage::Resuming => Next::Stop,
            Stage::Acting => match (view.state_result, view.phase) {
                (StateResult::Captured, Phase::Playing | Phase::Paused) if self.save => Next::Saved,
                (StateResult::Loaded, _) if !self.save => Next::Loaded,
                (_, Phase::Playing) => Next::NotSaved,
                (_, Phase::Paused | Phase::Interrupted) => Next::Explain,
                _ => Next::Stop,
            },
        }
    }
}

impl super::Desktop {
    pub(super) fn start_quick(&mut self, ui: &AppWindow, intent: Intent) -> bool {
        if self.quick.is_some() || self.view.pending != Pending::None {
            return false;
        }
        let save = intent == Intent::QuickSave;
        let text = ui.global::<PlayerMessages>();
        let playing = self.view.phase == Phase::Playing;
        if !matches!(self.view.phase, Phase::Playing | Phase::Paused) {
            return false;
        }
        // A refusal explains itself, so the request counts as handled.
        if !save && !self.view.has_state {
            self.tell(text.get_no_state());
            return true;
        }
        let from_play = playing && !save;
        let (action, stage) = match (save, from_play) {
            (true, _) => (Action::CaptureState, Stage::Acting),
            (false, true) => (Action::Pause, Stage::Pausing),
            (false, false) => (Action::LoadState, Stage::Acting),
        };
        if !self.player.request(action) {
            if save {
                self.tell(text.get_state_not_saved());
                return true;
            }
            return false;
        }
        self.quick = Some(QuickRun {
            save,
            from_play,
            stage,
        });
        true
    }

    /// Follow a quick action once the worker finishes each step.
    pub(super) fn advance_quick(&mut self, ui: &AppWindow) {
        let Some(run) = self.quick.take() else { return };
        // Closing takes over: leave the game paused for it.
        if self.closing {
            return;
        }
        let text = ui.global::<PlayerMessages>();
        let stage = |stage| Some(QuickRun { stage, ..run });
        match run.next(View::from(&self.view)) {
            Next::Wait => self.quick = Some(run),
            Next::Load => {
                if self.player.request(Action::LoadState) {
                    self.quick = stage(Stage::Acting);
                }
            }
            Next::Saved => self.tell(text.get_state_saved()),
            Next::Loaded if run.from_play && self.can_resume() => {
                if self.player.request(Action::Resume) {
                    self.quick = stage(Stage::Resuming);
                } else {
                    self.tell(text.get_state_loaded());
                }
            }
            Next::Loaded | Next::Resumed => self.tell(text.get_state_loaded()),
            Next::NotSaved => self.tell(text.get_state_not_saved()),
            Next::Explain => {
                self.progress.page = progress::Page::Progress;
                self.progress.select(Intent::Back);
            }
            Next::Stop => {}
        }
    }

    /// A notice over the game during play, or the pause menu's status.
    fn tell(&mut self, text: SharedString) {
        if self.view.phase == Phase::Playing {
            self.notice = Some((text, Instant::now() + NOTICE));
        } else {
            self.message = text;
        }
    }

    /// The current notice, dropping it once it has expired.
    pub(super) fn notice(&mut self) -> SharedString {
        match &self.notice {
            Some((text, until)) if Instant::now() < *until => text.clone(),
            _ => {
                self.notice = None;
                SharedString::default()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(phase: Phase, pending: Pending, state_result: StateResult) -> View {
        View {
            phase,
            pending,
            state_result,
        }
    }

    fn run(save: bool, from_play: bool, stage: Stage) -> QuickRun {
        QuickRun {
            save,
            from_play,
            stage,
        }
    }

    #[test]
    fn a_save_reports_its_result_only_while_the_game_runs_or_pauses() {
        use {Pending::*, Phase::*, StateResult::*};
        let save = run(true, false, Stage::Acting);
        assert!(!save.hides_menu());
        assert_eq!(save.next(view(Playing, CapturingState, Idle)), Next::Wait);
        assert_eq!(save.next(view(Playing, None, Captured)), Next::Saved);
        assert_eq!(save.next(view(Paused, None, Captured)), Next::Saved);
        assert_eq!(
            save.next(view(Playing, None, CaptureUnavailable)),
            Next::NotSaved
        );
        assert_eq!(
            save.next(view(Paused, None, CaptureUnavailable)),
            Next::Explain
        );
        // A halt that won the race is no saved state.
        assert_eq!(save.next(view(Interrupted, None, Captured)), Next::Explain);
    }

    #[test]
    fn a_load_from_play_pauses_loads_then_resumes() {
        use {Pending::*, Phase::*, StateResult::*};
        let pausing = run(false, true, Stage::Pausing);
        assert!(pausing.hides_menu());
        assert_eq!(pausing.next(view(Playing, Pausing, Idle)), Next::Wait);
        assert_eq!(pausing.next(view(Paused, None, Idle)), Next::Load);
        // The game stopped instead of pausing.
        assert_eq!(pausing.next(view(Interrupted, None, Idle)), Next::Stop);
        let loading = run(false, true, Stage::Acting);
        assert_eq!(loading.next(view(Paused, LoadingState, Idle)), Next::Wait);
        assert_eq!(loading.next(view(Paused, None, Loaded)), Next::Loaded);
        // A refused load stays paused and explains itself, as from the menu.
        for refused in [ProtectProgress, DifferentPaks, SavePending, LoadFailed] {
            assert_eq!(loading.next(view(Paused, None, refused)), Next::Explain);
        }
        let resuming = run(false, true, Stage::Resuming);
        assert_eq!(resuming.next(view(Paused, Resuming, Loaded)), Next::Wait);
        assert_eq!(resuming.next(view(Playing, None, Idle)), Next::Resumed);
        assert_eq!(resuming.next(view(Paused, None, Loaded)), Next::Stop);
        // From the pause menu, the menu stays and the game stays paused.
        let from_menu = run(false, false, Stage::Acting);
        assert!(!from_menu.hides_menu());
        assert_eq!(from_menu.next(view(Paused, None, Loaded)), Next::Loaded);
    }
}
