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
pub(super) struct QuickRun {
    save: bool,
    /// Resume after a load that started from play.
    resume: bool,
    /// The capture or load is queued. Before that, the pause is.
    requested: bool,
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
    Loaded {
        resume: bool,
    },
    /// A save during play was refused; play goes on.
    NotSaved,
    /// Stopped after a refusal: the progress page says why.
    Explain,
    /// The game stopped before the load.
    Stop,
}

impl QuickRun {
    fn next(self, view: View) -> Next {
        if view.pending != Pending::None {
            return Next::Wait;
        }
        if !self.requested {
            return if view.phase == Phase::Paused {
                Next::Load
            } else {
                Next::Stop
            };
        }
        match (view.state_result, view.phase) {
            (StateResult::Captured, _) if self.save => Next::Saved,
            (StateResult::Loaded, _) if !self.save => Next::Loaded {
                resume: self.resume,
            },
            (_, Phase::Playing) => Next::NotSaved,
            (_, Phase::Paused | Phase::Interrupted) => Next::Explain,
            _ => Next::Stop,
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
        if !save && !self.view.has_state {
            self.tell(text.get_no_state());
            return false;
        }
        let (action, resume, requested) = match self.view.phase {
            Phase::Playing if save => (Action::CaptureState, false, true),
            Phase::Playing => (Action::Pause, true, false),
            Phase::Paused if save => (Action::CaptureState, false, true),
            Phase::Paused => (Action::LoadState, false, true),
            _ => return false,
        };
        if !self.player.request(action) {
            if save {
                self.tell(text.get_state_not_saved());
            }
            return false;
        }
        self.quick = Some(QuickRun {
            save,
            resume,
            requested,
        });
        true
    }

    /// Follow a quick action once the worker finishes each step.
    pub(super) fn advance_quick(&mut self, ui: &AppWindow) {
        let Some(run) = self.quick else { return };
        let text = ui.global::<PlayerMessages>();
        self.quick = None;
        match run.next(View::from(&self.view)) {
            Next::Wait => self.quick = Some(run),
            Next::Load => {
                self.quick = self.player.request(Action::LoadState).then_some(QuickRun {
                    requested: true,
                    ..run
                });
            }
            Next::Saved => self.tell(text.get_state_saved()),
            Next::Loaded { resume } => {
                self.tell(text.get_state_loaded());
                if resume && self.can_resume() {
                    self.player.request(Action::Resume);
                }
            }
            Next::NotSaved => self.tell(text.get_state_not_saved()),
            Next::Explain => {
                self.progress.page = progress::Page::Progress;
                self.progress.select(Intent::Back);
            }
            Next::Stop => {}
        }
    }

    /// Show a short notice over the game, or in the pause menu's status.
    fn tell(&mut self, text: SharedString) {
        if self.view.phase == Phase::Paused && self.quick.is_none() {
            self.message = text;
        } else {
            self.notice = Some((text, Instant::now() + NOTICE));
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

    const SAVE: QuickRun = QuickRun {
        save: true,
        resume: false,
        requested: true,
    };
    const LOAD_FROM_PLAY: QuickRun = QuickRun {
        save: false,
        resume: true,
        requested: false,
    };

    #[test]
    fn a_save_reports_its_result_where_the_game_is() {
        use {Pending::*, Phase::*, StateResult::*};
        assert_eq!(SAVE.next(view(Playing, CapturingState, Idle)), Next::Wait);
        assert_eq!(SAVE.next(view(Playing, None, Captured)), Next::Saved);
        assert_eq!(SAVE.next(view(Paused, None, Captured)), Next::Saved);
        assert_eq!(
            SAVE.next(view(Playing, None, CaptureUnavailable)),
            Next::NotSaved
        );
        assert_eq!(
            SAVE.next(view(Paused, None, CaptureUnavailable)),
            Next::Explain
        );
    }

    #[test]
    fn a_load_from_play_pauses_loads_then_resumes() {
        use {Pending::*, Phase::*, StateResult::*};
        assert_eq!(
            LOAD_FROM_PLAY.next(view(Playing, Pausing, Idle)),
            Next::Wait
        );
        assert_eq!(LOAD_FROM_PLAY.next(view(Paused, None, Idle)), Next::Load);
        // The game stopped instead of pausing.
        assert_eq!(
            LOAD_FROM_PLAY.next(view(Interrupted, None, Idle)),
            Next::Stop
        );
        let loading = QuickRun {
            requested: true,
            ..LOAD_FROM_PLAY
        };
        assert_eq!(loading.next(view(Paused, LoadingState, Idle)), Next::Wait);
        assert_eq!(
            loading.next(view(Paused, None, Loaded)),
            Next::Loaded { resume: true }
        );
        // A refused load stays paused and explains itself, as from the menu.
        for refused in [ProtectProgress, DifferentPaks, SavePending, LoadFailed] {
            assert_eq!(loading.next(view(Paused, None, refused)), Next::Explain);
        }
        let from_menu = QuickRun {
            resume: false,
            ..loading
        };
        assert_eq!(
            from_menu.next(view(Paused, None, Loaded)),
            Next::Loaded { resume: false }
        );
    }
}
