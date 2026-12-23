// SPDX-License-Identifier: GPL-3.0-or-later

//! Quick save and load of the game's state, from the bound
//! keys (F2 and F1 by default) or Back with a bumper, and the next slot,
//! from F3 or Back with the left face button. A save during play
//! keeps playing. A load from play pauses, loads and resumes, with the
//! pause menu hidden meanwhile.

use std::time::{Duration, Instant};

use pinch64_player::{Action, Observation, Pending, Phase, STATE_SLOTS, StateResult};
use slint::{ComponentHandle, SharedString};

use super::progress;
use crate::{AppWindow, Intent, PlayerMessages, StateSlotText};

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
    /// The primary pad was already missing, with pause on disconnect on.
    primary_missing: bool,
    stage: Stage,
}

impl QuickRun {
    /// The pause menu stays hidden for a load from play.
    pub(super) fn hides_menu(self) -> bool {
        self.from_play
    }

    /// The request that starts the run.
    fn first_action(self) -> Action {
        match (self.save, self.stage) {
            (true, _) => Action::CaptureState,
            (false, Stage::Pausing) => Action::Pause,
            (false, _) => Action::LoadState,
        }
    }
}

/// The parts of an observation a quick action follows.
#[derive(Clone, Copy)]
struct View {
    phase: Phase,
    pending: Pending,
    state_result: StateResult,
    /// The primary pad is missing, with pause on disconnect on.
    primary_missing: bool,
}

fn primary_missing(view: &Observation) -> bool {
    view.pause_on_disconnect && view.missing_gamepads & 1 != 0
}

impl From<&Observation> for View {
    fn from(view: &Observation) -> Self {
        Self {
            phase: view.phase,
            pending: view.pending,
            state_result: view.state_result,
            primary_missing: primary_missing(view),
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
    /// A load from play during which the primary pad went missing stays
    /// paused, as the disconnect pause would have.
    LoadedPadLost,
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
                (StateResult::Loaded, _) if !self.save => {
                    if self.from_play && view.primary_missing && !self.primary_missing {
                        Next::LoadedPadLost
                    } else {
                        Next::Loaded
                    }
                }
                // A pause between the result and this observation cleared
                // it, so the outcome is unknown: say nothing.
                (StateResult::Idle, _) => Next::Stop,
                (_, Phase::Playing) => Next::NotSaved,
                (_, Phase::Paused | Phase::Interrupted) => Next::Explain,
                _ => Next::Stop,
            },
        }
    }
}

/// The parts of an observation that decide whether a quick action starts.
#[derive(Clone, Copy)]
struct Start {
    phase: Phase,
    has_state: bool,
    /// Frame advance or a run toward a Pak change owns the next pause.
    held: bool,
    primary_missing: bool,
}

impl From<&Observation> for Start {
    fn from(view: &Observation) -> Self {
        Self {
            phase: view.phase,
            has_state: view.has_state,
            held: view.hold.is_some() || view.pak_run,
            primary_missing: primary_missing(view),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Plan {
    /// No game is playing or paused.
    Ignore,
    /// Frame advance or a Pak run is in progress: pause first.
    Refuse,
    NoState,
    Request(QuickRun),
}

impl Start {
    fn plan(self, save: bool) -> Plan {
        let playing = match self.phase {
            Phase::Playing => true,
            Phase::Paused => false,
            _ => return Plan::Ignore,
        };
        if playing && self.held {
            return Plan::Refuse;
        }
        if !save && !self.has_state {
            return Plan::NoState;
        }
        let from_play = playing && !save;
        let stage = if from_play {
            Stage::Pausing
        } else {
            Stage::Acting
        };
        Plan::Request(QuickRun {
            save,
            from_play,
            primary_missing: self.primary_missing,
            stage,
        })
    }
}

impl super::Desktop {
    pub(super) fn start_quick(&mut self, ui: &AppWindow, intent: Intent) -> bool {
        if self.quick.is_some() || self.view.pending != Pending::None {
            return false;
        }
        let save = intent == Intent::QuickSave;
        let text = ui.global::<PlayerMessages>();
        let (action, run) = match Start::from(&self.view).plan(save) {
            Plan::Ignore => return false,
            // A refusal explains itself, so the request counts as handled.
            Plan::Refuse => {
                self.tell(if save {
                    text.get_state_not_saved()
                } else {
                    text.get_state_not_loaded()
                });
                return true;
            }
            Plan::NoState => {
                self.tell(text.invoke_no_state(self.state_slot()));
                return true;
            }
            Plan::Request(run) => (run.first_action(), run),
        };
        if !self.player.request(action) {
            if save {
                self.tell(text.get_state_not_saved());
                return true;
            }
            return false;
        }
        self.quick = Some(run);
        // The menu rows wait while paused. Leave focus on the row it was on
        // instead of returning it to Resume, so the result is heard.
        if self.view.phase == Phase::Paused {
            self.progress.focus = intent;
        }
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
            Next::Saved => self.tell(text.invoke_state_saved(self.state_slot())),
            Next::Loaded if run.from_play && self.can_resume() => {
                if self.player.request(Action::Resume) {
                    self.quick = stage(Stage::Resuming);
                } else {
                    self.tell(text.invoke_state_loaded(self.state_slot()));
                }
            }
            Next::Loaded | Next::LoadedPadLost | Next::Resumed => {
                self.tell(text.invoke_state_loaded(self.state_slot()))
            }
            Next::NotSaved => self.tell(text.get_state_not_saved()),
            Next::Explain => {
                self.progress.page = progress::Page::Progress;
                self.progress.select(Intent::Back);
            }
            Next::Stop => {}
        }
    }

    /// Go on to the next state slot and name it. A quick load under way
    /// keeps its slot between its steps.
    pub(super) fn next_slot(&mut self, ui: &AppWindow) -> bool {
        if self.quick.is_some() || !self.player.next_state_slot() {
            return false;
        }
        // This look can bring news, such as a state that was not written,
        // which goes first.
        let told = self.told.1;
        self.observe(ui, false);
        if self.told.1 != told {
            return true;
        }
        let label = ui.global::<StateSlotText>().invoke_label(
            self.state_slot(),
            STATE_SLOTS as i32,
            self.view.state_saved.as_ref().into(),
            self.view.slot_unkept,
        );
        self.tell(label);
        true
    }

    /// The current state slot as the player shows it.
    fn state_slot(&self) -> i32 {
        self.view.state_slot as i32 + 1
    }

    /// Say once for each state that it could not be written, after its
    /// "State saved". Blocked progress and a stopped game come first.
    pub(super) fn warn_unkept(&mut self, ui: &AppWindow) {
        if self.quick.is_some()
            || self.view.pending != Pending::None
            || self.view.save_blocked
            || self.view.phase == Phase::Interrupted
        {
            return;
        }
        // Later failures have higher numbers. A slot that works again can
        // leave another slot's earlier one, which was already told.
        if self.view.state_unkept > self.state_unkept {
            self.state_unkept = self.view.state_unkept;
            let text = ui.global::<PlayerMessages>();
            self.tell(if self.view.phase == Phase::Home {
                text.get_state_lost()
            } else {
                text.get_state_unkept()
            });
        }
    }

    /// A notice over the game during play, or the pause menu's status.
    pub(super) fn tell(&mut self, text: SharedString) {
        self.told = (text.clone(), !self.told.1);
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
            primary_missing: false,
        }
    }

    fn run(save: bool, from_play: bool, stage: Stage) -> QuickRun {
        QuickRun {
            save,
            from_play,
            primary_missing: false,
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
        // A pause, such as a pad disconnect, cleared the result first.
        assert_eq!(save.next(view(Paused, None, Idle)), Next::Stop);
    }

    #[test]
    fn frame_advance_and_pak_runs_refuse_quick_actions_until_paused() {
        let start = |phase, has_state, held| Start {
            phase,
            has_state,
            held,
            primary_missing: false,
        };
        for save in [true, false] {
            assert_eq!(start(Phase::Playing, true, true).plan(save), Plan::Refuse);
            assert_eq!(start(Phase::Home, true, false).plan(save), Plan::Ignore);
            assert_eq!(
                start(Phase::Interrupted, true, false).plan(save),
                Plan::Ignore
            );
        }
        assert_eq!(
            start(Phase::Playing, true, false).plan(true),
            Plan::Request(run(true, false, Stage::Acting))
        );
        assert_eq!(
            start(Phase::Playing, true, false).plan(false),
            Plan::Request(run(false, true, Stage::Pausing))
        );
        assert_eq!(
            start(Phase::Playing, false, false).plan(false),
            Plan::NoState
        );
        assert!(matches!(
            run(false, true, Stage::Pausing).first_action(),
            Action::Pause
        ));
        assert!(matches!(
            run(true, false, Stage::Acting).first_action(),
            Action::CaptureState
        ));
        // Once paused, the hold is gone and the menu's load applies.
        assert_eq!(
            start(Phase::Paused, true, false).plan(false),
            Plan::Request(run(false, false, Stage::Acting))
        );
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
        // A primary pad lost meanwhile keeps the game paused, as the
        // disconnect pause would. One already missing does not.
        let lost = View {
            primary_missing: true,
            ..view(Paused, None, Loaded)
        };
        assert_eq!(loading.next(lost), Next::LoadedPadLost);
        let already = QuickRun {
            primary_missing: true,
            ..loading
        };
        assert_eq!(already.next(lost), Next::Loaded);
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
