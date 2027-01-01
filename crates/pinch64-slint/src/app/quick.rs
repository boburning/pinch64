// SPDX-License-Identifier: GPL-3.0-or-later

//! Quick save and load of the game's state, from the bound
//! keys (F2 and F1 by default) or Back with a bumper, and the next slot,
//! from F3 (Shift+F3 for the one before) or Back with the left face button. A save during play
//! keeps playing. A load from play pauses, loads and resumes, with the
//! pause menu hidden meanwhile. Continuing from where the game ended last
//! is such a load that starts on the pause menu, or on Home as part of opening
//! the game.

use std::time::{Duration, Instant};

use pinch64_player::{
    Action, CardRisk, Observation, Pending, Phase, Picture, Protection, STATE_SLOTS, StateResult,
};
use slint::{ComponentHandle, SharedString};

use super::progress;
use crate::{AppWindow, Intent, PlayerMessages, StateSlotText};

/// How long a notice stays over the game.
pub(super) const NOTICE: Duration = Duration::from_secs(2);
/// The same for one that offers something to do.
pub(super) const OFFER: Duration = Duration::from_secs(6);
/// The same for the first keys, which take a while to find.
const FIRST_KEYS: Duration = Duration::from_secs(10);
/// The same for what to do about slow games.
const SOFTWARE: Duration = Duration::from_secs(10);

pub(super) struct Notice {
    pub(super) text: SharedString,
    // Optional short version for a crowded game picture. Keep it with
    // the full text so they always appear and expire together.
    pub(super) brief: SharedString,
    pub(super) until: Instant,
    slot: bool,
    pub(super) voice: bool,
}

impl Notice {
    pub(super) fn new(text: SharedString, brief: SharedString, time: Duration) -> Self {
        Self {
            text,
            brief,
            until: Instant::now() + time,
            slot: false,
            voice: false,
        }
    }
}

/// Where these two are among the keyboard's controls.
const A: usize = 8;
const START: usize = 17;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Save,
    Load,
    /// Go on from where the game ended last.
    Continue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// The pause before a load from play.
    Pausing,
    /// The capture or load is queued.
    Acting,
    /// The resume after a load.
    Resuming,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct QuickRun {
    kind: Kind,
    /// A load from play or a continue: play follows, with the menu hidden
    /// until then.
    resumes: bool,
    /// The game was opened to go on, so it has not run yet.
    opened: bool,
    /// The primary pad was already missing, with pause on disconnect on.
    primary_missing: bool,
    /// The state came from another version, noted before a resume clears it.
    other_version: bool,
    stage: Stage,
}

impl QuickRun {
    #[cfg(test)]
    pub(super) fn loading() -> Self {
        Self {
            kind: Kind::Load,
            resumes: true,
            opened: false,
            primary_missing: false,
            other_version: false,
            stage: Stage::Acting,
        }
    }

    /// The pause menu stays hidden for a load that ends in play.
    pub(super) fn hides_menu(self) -> bool {
        self.resumes
    }

    /// The request that starts the run.
    fn first_action(self) -> Action {
        match (self.kind, self.stage) {
            (Kind::Save, _) => Action::CaptureState,
            (_, Stage::Pausing) => Action::Pause,
            (Kind::Load, _) => Action::LoadState,
            (Kind::Continue, _) => Action::Continue,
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

pub(super) fn primary_missing(view: &Observation) -> bool {
    view.pause_on_disconnect
        && !view
            .installed_paks
            .contains(&pinch64_player::PakChoice::Mouse)
        && view.missing_gamepads & 1 != 0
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
    /// A load that ends in play during which the primary pad went missing stays
    /// paused, as the disconnect pause would have.
    LoadedPadLost,
    /// Play goes on after a load.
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
                (StateResult::Captured, Phase::Playing | Phase::Paused)
                    if self.kind == Kind::Save =>
                {
                    Next::Saved
                }
                (StateResult::Loaded | StateResult::LoadedOtherVersion, _)
                    if self.kind != Kind::Save =>
                {
                    if self.resumes && view.primary_missing && !self.primary_missing {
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
    fn plan(self, kind: Kind) -> Plan {
        let playing = match self.phase {
            Phase::Playing => true,
            Phase::Paused => false,
            _ => return Plan::Ignore,
        };
        // Only the pause menu offers it.
        if playing && kind == Kind::Continue {
            return Plan::Ignore;
        }
        if playing && self.held {
            return Plan::Refuse;
        }
        if kind == Kind::Load && !self.has_state {
            return Plan::NoState;
        }
        let load = kind != Kind::Save;
        let stage = if playing && load {
            Stage::Pausing
        } else {
            Stage::Acting
        };
        Plan::Request(QuickRun {
            kind,
            resumes: load && (playing || kind == Kind::Continue),
            opened: false,
            primary_missing: self.primary_missing,
            other_version: false,
            stage,
        })
    }
}

/// Why a game that was opened to go on is at its beginning instead.
fn not_continued(text: &PlayerMessages, result: StateResult) -> SharedString {
    match result {
        StateResult::ProtectProgress | StateResult::ProtectControllerPak => {
            text.get_left_off_older()
        }
        StateResult::TakePakOut => text.get_left_off_take_pak(),
        StateResult::DifferentPaks => text.get_left_off_paks(),
        StateResult::OtherVersion => text.get_left_off_version(),
        StateResult::OtherMemory => text.get_left_off_memory(),
        StateResult::OtherGame => text.get_left_off_other_game(),
        StateResult::WentWrong => text.get_left_off_went_wrong(),
        StateResult::Unnoted => text.get_left_off_unnoted(),
        _ => text.get_left_off_unusable(),
    }
}

impl super::Desktop {
    pub(super) fn start_quick(&mut self, ui: &AppWindow, intent: Intent) -> bool {
        if self.quick.is_some() || self.view.pending != Pending::None {
            return false;
        }
        let kind = match intent {
            Intent::QuickSave => Kind::Save,
            Intent::ContinueGame => Kind::Continue,
            _ => Kind::Load,
        };
        let save = kind == Kind::Save;
        let text = ui.global::<PlayerMessages>();
        let (action, run) = match Start::from(&self.view).plan(kind) {
            Plan::Ignore => return false,
            // A refusal explains itself, so the request counts as handled.
            Plan::Refuse => {
                if save {
                    self.tell_fitting(text.get_state_not_saved(), text.get_refused_save(), NOTICE);
                } else {
                    self.tell_fitting(text.get_state_not_loaded(), text.get_refused_load(), NOTICE);
                }
                return true;
            }
            Plan::NoState => {
                self.tell_slot(
                    text.invoke_no_state(self.state_slot()),
                    SharedString::default(),
                );
                return true;
            }
            Plan::Request(run) => (run.first_action(), run),
        };
        if !self.request_shown(action) {
            if save {
                self.tell_fitting(text.get_state_not_saved(), text.get_refused_save(), NOTICE);
                return true;
            }
            return false;
        }
        self.quick = Some(run);
        // The menu rows wait while paused. Leave focus on the row it was on
        // instead of returning it to Resume, so the result is heard. A
        // continued game has no such row to come back to.
        if self.view.phase == Phase::Paused && kind != Kind::Continue {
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
        // An earlier load's result can still show until this one starts.
        let other_version = run.other_version
            || run.stage == Stage::Acting
                && self.view.pending == Pending::None
                && self.view.state_result == StateResult::LoadedOtherVersion;
        let stage = |stage| {
            Some(QuickRun {
                stage,
                other_version,
                ..run
            })
        };
        let loaded = match run.kind {
            Kind::Continue => text.invoke_continued(other_version),
            _ => text.invoke_state_loaded(self.state_slot(), other_version),
        };
        let loaded = if self.view.recorded_layout {
            format!("{loaded} {}", text.get_recorded_layout()).into()
        } else {
            loaded
        };
        match run.next(View::from(&self.view)) {
            Next::Wait => self.quick = Some(run),
            Next::Load => {
                if self.request_shown(Action::LoadState) {
                    self.quick = stage(Stage::Acting);
                }
            }
            Next::Saved => self.tell_slot(
                text.invoke_state_saved(self.state_slot()),
                SharedString::default(),
            ),
            Next::Loaded if run.resumes && self.can_resume() => {
                if self.player.request(Action::Resume) {
                    self.quick = stage(Stage::Resuming);
                } else {
                    self.tell(loaded);
                }
            }
            // Held back until play, where it shows over the game.
            Next::Resumed if run.opened && self.view.double_refused => {
                self.tell_fitting(
                    text.get_double_refused(),
                    text.get_brief_resolution(),
                    OFFER,
                );
            }
            Next::Loaded | Next::LoadedPadLost | Next::Resumed => self.tell(loaded),
            Next::NotSaved if self.view.state_result == StateResult::SlotProtected => {
                let slot = self.state_slot();
                self.tell_slot(
                    text.invoke_state_protected(slot),
                    text.invoke_brief_protected(slot),
                );
            }
            Next::NotSaved => {
                self.tell_fitting(text.get_state_not_saved(), text.get_refused_save(), NOTICE)
            }
            // Playing from the beginning is up to the player.
            Next::Explain
                if run.opened
                    && self.view.phase == Phase::Paused
                    && self.view.state_result != StateResult::RecoverRenderer =>
            {
                self.tell(not_continued(&text, self.view.state_result));
            }
            Next::Explain => {
                self.retire_slot_notice();
                self.progress.page = progress::Page::Progress;
                self.progress.select(Intent::Back);
            }
            Next::Stop => {}
        }
    }

    /// Once a game that was opened to go on from where it ended last is there,
    /// play it, or say why it isn't.
    pub(super) fn follow_going_on(&mut self) {
        if !self.going_on || self.view.phase == Phase::Home && self.view.pending != Pending::None {
            return;
        }
        self.going_on = false;
        // It never ended or was not to go on, so it plays from its beginning.
        if matches!(self.view.phase, Phase::Home | Phase::Playing)
            || self.view.state_result == StateResult::Idle
        {
            return;
        }
        // The worker did the first step while it opened the game.
        self.quick = Some(QuickRun {
            kind: Kind::Continue,
            resumes: true,
            opened: true,
            primary_missing: primary_missing(&self.view),
            other_version: false,
            stage: Stage::Acting,
        });
    }

    /// Go to the next state slot, or back to the one before, and name it. A
    /// quick load under way keeps its slot between its steps.
    pub(super) fn change_slot(&mut self, ui: &AppWindow, back: bool) -> bool {
        if self.quick.is_some() {
            return false;
        }
        let changed = if back {
            self.player.previous_state_slot()
        } else {
            self.player.next_state_slot()
        };
        if !changed {
            return false;
        }
        // This look can bring news, such as a state that was not written,
        // which goes first.
        let told = self.told.1;
        self.observe(ui, false);
        if self.told.1 != told {
            return true;
        }
        let text = ui.global::<StateSlotText>();
        let label = text.invoke_label(
            self.state_slot(),
            STATE_SLOTS as i32,
            self.view.state_saved.as_ref().into(),
            self.view.state_name.as_ref().into(),
            self.view.slot_unkept,
            self.view.protection != Protection::Off,
        );
        let brief = text.invoke_brief(
            self.state_slot(),
            self.view.state_saved.is_empty(),
            self.view.slot_unkept,
            self.view.protection != Protection::Off,
        );
        self.tell_slot(label, brief);
        true
    }

    fn tell_slot(&mut self, text: SharedString, brief: SharedString) {
        self.tell_fitting(text, brief, NOTICE);
        if let Some(notice) = &mut self.notice {
            notice.slot = true;
        }
    }

    /// Game progress names the slot itself. Clear the old announcement
    /// before observing a possible write failure. A quick return to play
    /// must not bring an obsolete slot label back over the game either.
    pub(super) fn retire_slot_notice(&mut self) {
        self.told.0 = SharedString::default();
        self.notice.take_if(|notice| notice.slot);
    }

    /// The current state slot as the player shows it.
    fn state_slot(&self) -> i32 {
        self.view.state_slot as i32 + 1
    }

    /// Say once for each state that it could not be written, after its
    /// "State saved". Blocked progress and a stopped game come first.
    pub(super) fn warn_unkept(&mut self, ui: &AppWindow) {
        if self.quick.is_some()
            || self.away.hides_menu()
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
            if self.view.phase == Phase::Home {
                self.tell(text.get_state_lost());
            } else {
                self.tell_fitting(text.get_state_unkept(), text.get_brief_unkept(), NOTICE);
            }
        }
    }

    /// Say that a game that just opened can go on from where it ended last.
    pub(super) fn offer_continue(&mut self, ui: &AppWindow, before: Phase) {
        let opened = before == Phase::Home && self.view.phase == Phase::Playing;
        if opened && self.view.left_off.is_some() {
            self.tell_for(ui.global::<PlayerMessages>().get_left_off(), OFFER);
        }
    }

    /// Whether a game just opened, and a message about it has its turn. A
    /// memory card that a paused game could damage comes first.
    fn may_warn_of_opened(&self, before: Phase) -> bool {
        before == Phase::Home
            && match self.view.phase {
                Phase::Playing => true,
                Phase::Paused => !self.going_on && self.view.card_risk == CardRisk::None,
                _ => false,
            }
    }

    /// Say that a game that just opened is not drawn at double resolution,
    /// although the player chose that.
    pub(super) fn warn_refused_resolution(&mut self, ui: &AppWindow, before: Phase) {
        if self.may_warn_of_opened(before) && self.view.double_refused {
            let text = ui.global::<PlayerMessages>();
            self.tell_fitting(
                text.get_double_refused(),
                text.get_brief_resolution(),
                OFFER,
            );
        }
    }

    /// Say that no console knows the boot code of a game that just opened,
    /// since that can be why it goes wrong. Not once it has a point to
    /// continue from: it has run for a while here before. A game that stops
    /// says it again. In a room, it follows who plays here.
    pub(super) fn warn_changed_boot_code(&mut self, ui: &AppWindow, before: Phase) {
        let warned = self.view.left_off.is_some() || self.view.room.is_some();
        if self.may_warn_of_opened(before) && self.view.changed_boot_code && !warned {
            let text = ui.global::<PlayerMessages>();
            self.tell_fitting(text.get_changed_boot(), text.get_brief_boot(), OFFER);
        }
    }

    /// Tell a new player how to start the first game and find the menu. After
    /// any other notice, and not to someone who has found the menu.
    pub(super) fn show_first_keys(&mut self, ui: &AppWindow) {
        self.first_keys |= self.recents.take_first();
        // Neither pause is the player's.
        let hidden = self.away.hides_menu() || self.quick.is_some_and(QuickRun::hides_menu);
        if !self.first_keys || hidden {
            return;
        }
        if self.view.phase != Phase::Playing {
            self.first_keys = false;
        } else if self.view.picture == Picture::Shown && self.notice().is_empty() {
            self.first_keys = false;
            let text = ui.global::<PlayerMessages>();
            let (detail, brief) = if self.player.gamepad_name(0).is_some() {
                (text.get_first_buttons(), text.get_brief_buttons())
            } else {
                let key = |row: usize| char::from(self.player.keys()[row]).to_string().into();
                (
                    text.invoke_first_keys(key(START), key(A)),
                    text.invoke_brief_keys(key(START), key(A)),
                )
            };
            self.tell_fitting(detail, brief, FIRST_KEYS);
        }
    }

    /// Say once per game that its picture can stay black because of a height
    /// it sets itself, after any other notice.
    pub(super) fn warn_short_fields(&mut self, ui: &AppWindow) {
        if self.view.phase == Phase::Home {
            self.told_fields = false;
        }
        let short = self.view.phase == Phase::Playing && self.view.short_fields;
        // The first keys wait for a picture, which may never come here.
        let keys_first = self.first_keys && self.view.picture == Picture::Shown;
        if short && !self.told_fields && !keys_first && self.notice().is_empty() {
            self.told_fields = true;
            let text = ui.global::<PlayerMessages>();
            self.tell_fitting(text.get_short_fields(), text.get_brief_fields(), OFFER);
        }
    }

    /// Say once why games run slowly on a computer without a working graphics
    /// driver, after any other notice. A room says itself who is slow.
    pub(super) fn warn_software(&mut self, ui: &AppWindow) {
        let slow = self.view.phase == Phase::Playing
            && self.view.room.is_none()
            && self.view.pacing_health.runs_slowly()
            && self.view.vulkan.is_some_and(|device| device.is_software());
        if slow && !self.told_software && !self.first_keys && self.notice().is_empty() {
            self.told_software = true;
            let text = ui.global::<PlayerMessages>();
            self.tell_fitting(text.get_software(), text.get_brief_software(), SOFTWARE);
        }
    }

    /// A notice over the game during play and in a room's menu, or the
    /// pause menu's status.
    pub(super) fn tell(&mut self, text: SharedString) {
        self.tell_for(text, NOTICE);
    }

    /// Only for a screen reader.
    pub(super) fn say(&mut self, text: SharedString) {
        self.told = (text, !self.told.1);
    }

    /// Only on the screen, over the game or in a room's menu.
    pub(super) fn show_notice(&mut self, text: SharedString) {
        self.notice = Some(Notice::new(text, SharedString::default(), NOTICE));
    }

    pub(super) fn tell_for(&mut self, text: SharedString, time: Duration) {
        self.tell_fitting(text, SharedString::default(), time);
    }

    pub(super) fn tell_fitting(&mut self, text: SharedString, brief: SharedString, time: Duration) {
        self.say(text.clone());
        let room = self.view.phase == Phase::Paused && self.view.room.is_some();
        if self.view.phase == Phase::Playing || room {
            self.notice = Some(Notice::new(text, brief, time));
        } else {
            self.notice = None;
            self.message = text;
        }
    }

    /// Drop expired notices. A guest’s code to compare comes back after any other.
    pub(super) fn current_notice(&mut self) -> Option<&Notice> {
        self.notice.take_if(|notice| Instant::now() >= notice.until);
        self.notice.as_ref().or_else(|| self.rooms.to_compare())
    }

    pub(super) fn notice(&mut self) -> SharedString {
        self.current_notice()
            .map(|notice| notice.text.clone())
            .unwrap_or_default()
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

    fn run(kind: Kind, resumes: bool, stage: Stage) -> QuickRun {
        QuickRun {
            kind,
            resumes,
            opened: false,
            primary_missing: false,
            other_version: false,
            stage,
        }
    }

    #[test]
    fn a_save_reports_its_result_only_while_the_game_runs_or_pauses() {
        use {Pending::*, Phase::*, StateResult::*};
        let save = run(Kind::Save, false, Stage::Acting);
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
        for kind in [Kind::Save, Kind::Load] {
            assert_eq!(start(Phase::Playing, true, true).plan(kind), Plan::Refuse);
            assert_eq!(start(Phase::Home, true, false).plan(kind), Plan::Ignore);
            assert_eq!(
                start(Phase::Interrupted, true, false).plan(kind),
                Plan::Ignore
            );
        }
        assert_eq!(
            start(Phase::Playing, true, false).plan(Kind::Save),
            Plan::Request(run(Kind::Save, false, Stage::Acting))
        );
        assert_eq!(
            start(Phase::Playing, true, false).plan(Kind::Load),
            Plan::Request(run(Kind::Load, true, Stage::Pausing))
        );
        assert_eq!(
            start(Phase::Playing, false, false).plan(Kind::Load),
            Plan::NoState
        );
        assert!(matches!(
            run(Kind::Load, true, Stage::Pausing).first_action(),
            Action::Pause
        ));
        assert!(matches!(
            run(Kind::Save, false, Stage::Acting).first_action(),
            Action::CaptureState
        ));
        // Once paused, the hold is gone and the menu's load applies.
        assert_eq!(
            start(Phase::Paused, true, false).plan(Kind::Load),
            Plan::Request(run(Kind::Load, false, Stage::Acting))
        );
    }

    #[test]
    fn a_continue_starts_on_the_pause_menu_and_ends_in_play() {
        use {Pending::*, Phase::*, StateResult::*};
        let plan = |phase| {
            let start = Start {
                phase,
                has_state: false,
                held: false,
                primary_missing: false,
            };
            start.plan(Kind::Continue)
        };
        for phase in [Playing, Home, Interrupted] {
            assert_eq!(plan(phase), Plan::Ignore);
        }
        let loading = run(Kind::Continue, true, Stage::Acting);
        assert_eq!(plan(Paused), Plan::Request(loading));
        assert!(matches!(loading.first_action(), Action::Continue));
        assert!(loading.hides_menu());
        assert_eq!(loading.next(view(Paused, None, Loaded)), Next::Loaded);
        let other = view(Paused, None, StateResult::LoadedOtherVersion);
        assert_eq!(loading.next(other), Next::Loaded);
        let refused = view(Paused, None, ProtectProgress);
        assert_eq!(loading.next(refused), Next::Explain);
        let resuming = run(Kind::Continue, true, Stage::Resuming);
        assert_eq!(resuming.next(view(Playing, None, Idle)), Next::Resumed);
    }

    #[test]
    fn a_game_opened_to_go_on_plays_or_says_why_not() {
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
            // While it opens nothing is known, and a failed open has its
            // own message.
            desktop.going_on = true;
            desktop.view.pending = Pending::Choosing;
            desktop.follow_going_on();
            assert!(desktop.going_on && desktop.quick.is_none());
            desktop.view.pending = Pending::None;
            desktop.follow_going_on();
            assert!(!desktop.going_on && desktop.quick.is_none());

            for (result, told) in [
                (StateResult::ProtectProgress, "Your save has changed"),
                (StateResult::ProtectControllerPak, "Your save has changed"),
                (StateResult::TakePakOut, "remove its Pak"),
                (StateResult::DifferentPaks, "needs the same cards"),
                (StateResult::OtherVersion, "Another version"),
                (StateResult::OtherMemory, "console memory"),
                (StateResult::OtherGame, "another game"),
                (StateResult::Unreadable, "couldn’t be used"),
                (StateResult::WentWrong, "stopped soon after"),
                (StateResult::Unnoted, "couldn’t write"),
            ] {
                desktop.message = SharedString::default();
                desktop.going_on = true;
                (desktop.view.phase, desktop.view.state_result) = (Phase::Paused, result);
                desktop.follow_going_on();
                assert!(desktop.quick.unwrap().hides_menu());
                desktop.advance_quick(&ui);
                // The pause menu says it, and Resume is what plays the game.
                assert!(desktop.message.contains(told), "{}", desktop.message);
                assert_eq!(desktop.told.0, desktop.message);
                assert_eq!(desktop.progress.page, progress::Page::Menu);
                assert!(desktop.quick.is_none());
            }
            // A game that never ended plays from its beginning.
            desktop.going_on = true;
            desktop.view.phase = Phase::Playing;
            desktop.follow_going_on();
            assert!(!desktop.going_on && desktop.quick.is_none());
            desktop.view.phase = Phase::Paused;

            // Graphics that stopped need the page that recovers them.
            desktop.going_on = true;
            desktop.view.state_result = StateResult::RecoverRenderer;
            desktop.follow_going_on();
            desktop.advance_quick(&ui);
            assert_eq!(desktop.progress.page, progress::Page::Progress);

            // A game with a card at risk waits for the player.
            desktop.going_on = true;
            desktop.view.state_result = StateResult::Loaded;
            desktop.follow_going_on();
            desktop.view.card_risk = CardRisk::Format(1);
            desktop.advance_quick(&ui);
            assert_eq!(desktop.message, "Back where you left off");
            assert!(desktop.quick.is_none());
            desktop.view.card_risk = CardRisk::None;

            // What the graphics card refused is said once play goes on.
            desktop.going_on = true;
            desktop.view.double_refused = true;
            desktop.message = SharedString::default();
            desktop.warn_refused_resolution(&ui, Phase::Home);
            assert_eq!(desktop.message, "");
            desktop.follow_going_on();
            desktop.quick.as_mut().unwrap().stage = Stage::Resuming;
            desktop.view.phase = Phase::Playing;
            desktop.advance_quick(&ui);
            assert!(desktop.notice().contains("Double resolution"));
            desktop.view.phase = Phase::Home;
        }
        super::super::Desktop::finish(app).unwrap();
    }

    #[test]
    fn progress_retires_the_slot_even_on_a_quick_return_to_play() {
        i_slint_backend_testing::init_no_event_loop();
        let root = tempfile::tempdir().unwrap();
        let profile = root.path().join("profile");
        let (ui, app) = super::super::setup::folder::tests::connect(&profile, false, None);
        {
            let desktop = &mut *app.borrow_mut();
            desktop.view.phase = Phase::Playing;
            assert!(desktop.start_quick(&ui, Intent::QuickLoad));
            assert_eq!(desktop.notice(), "No state in slot 1");
            desktop.retire_slot_notice();
            assert!(desktop.told.0.is_empty() && desktop.notice().is_empty());

            // A later warning or volume notice has its own lifetime.
            assert!(desktop.start_quick(&ui, Intent::QuickLoad));
            desktop.tell(ui.global::<PlayerMessages>().get_state_unkept());
            desktop.retire_slot_notice();
            assert!(desktop.notice().contains("Check the profile folder"));
            assert!(desktop.start_quick(&ui, Intent::QuickLoad));
            desktop.show_notice("Volume 90%".into());
            desktop.retire_slot_notice();
            assert_eq!(desktop.notice(), "Volume 90%");
            desktop.view.phase = Phase::Home;
        }
        super::super::Desktop::finish(app).unwrap();
    }

    #[test]
    fn the_first_game_says_its_keys_once_after_other_notices() {
        i_slint_backend_testing::init_no_event_loop();
        let root = tempfile::tempdir().unwrap();
        let profile = root.path().join("profile");
        let (ui, app) = super::super::setup::folder::tests::connect(&profile, false, None);
        {
            let desktop = &mut *app.borrow_mut();
            let play = |desktop: &mut super::super::Desktop, picture| {
                let path = root.path().join("game.z64");
                desktop.recents.opening(Some(pinch64_player::Played {
                    member: None,
                    transfers: Default::default(),
                    path,
                    digest: None,
                    patched: None,
                    add_on: None,
                }));
                (desktop.view.phase, desktop.view.picture) = (Phase::Playing, picture);
                assert!(desktop.recents.observe(&profile, &desktop.view));
            };
            // A game joins the list after a while without a picture.
            play(desktop, Picture::Missing);
            desktop.show_first_keys(&ui);
            assert_eq!(desktop.notice(), "");

            desktop.view.picture = Picture::Shown;
            desktop.tell("Something else".into());
            desktop.show_first_keys(&ui);
            assert_eq!(desktop.notice(), "Something else");
            desktop.notice = None;
            desktop.show_first_keys(&ui);
            let told = "Enter is Start and X is A. Press Esc for the menu, \
                        where Controls… lists the rest.";
            assert_eq!(desktop.notice(), told);
            assert_eq!(desktop.told.0, told);
            desktop.project(&ui);
            assert_eq!(ui.get_screen().notice, told);
            assert_eq!(
                ui.get_screen().brief_notice,
                "Start = Enter\nA = X · Menu = Esc"
            );
            // The expiry applies to both forms, including on the next game.
            desktop.notice.as_mut().unwrap().until = Instant::now();
            desktop.project(&ui);
            assert!(ui.get_screen().notice.is_empty());
            assert!(ui.get_screen().brief_notice.is_empty());
            play(desktop, Picture::Shown);
            desktop.show_first_keys(&ui);
            assert_eq!(desktop.notice(), "", "for a second game");

            // Someone who paused has found the menu.
            desktop.first_keys = true;
            desktop.view.phase = Phase::Paused;
            desktop.show_first_keys(&ui);
            desktop.view.phase = Phase::Playing;
            desktop.show_first_keys(&ui);
            assert_eq!(desktop.notice(), "");
            desktop.view.phase = Phase::Home;
        }
        super::super::Desktop::finish(app).unwrap();
    }

    #[test]
    fn a_game_with_an_impossible_picture_height_says_so_once() {
        i_slint_backend_testing::init_no_event_loop();
        let root = tempfile::tempdir().unwrap();
        let (ui, app) =
            super::super::setup::folder::tests::connect(&root.path().join("profile"), false, None);
        {
            let desktop = &mut *app.borrow_mut();
            let told = "This game sets a picture height that the N64 can’t show. \
                        It may stay black or play wrong.";
            let mut see = |phase, short, first_keys, expected: &str| {
                desktop.notice = None;
                desktop.view.phase = phase;
                desktop.view.short_fields = short;
                desktop.view.picture = Picture::Shown;
                desktop.first_keys = first_keys;
                desktop.warn_short_fields(&ui);
                assert_eq!(desktop.notice(), expected, "{phase:?} {short} {first_keys}");
            };
            for _ in 0..2 {
                see(Phase::Playing, false, false, "");
                see(Phase::Paused, true, false, "");
                see(Phase::Playing, true, true, "");
                see(Phase::Playing, true, false, told);
                see(Phase::Playing, true, false, "");
                // A later game says it again.
                see(Phase::Home, false, false, "");
            }
            // Other notices come first. The keys don't without a picture.
            desktop.view.phase = Phase::Playing;
            desktop.view.short_fields = true;
            desktop.view.picture = Picture::Missing;
            desktop.first_keys = true;
            desktop.tell("Something else".into());
            desktop.warn_short_fields(&ui);
            assert_eq!(desktop.notice(), "Something else");
            desktop.notice = None;
            desktop.warn_short_fields(&ui);
            assert_eq!(desktop.notice(), told);
            desktop.view.phase = Phase::Home;
        }
        super::super::Desktop::finish(app).unwrap();
    }

    #[test]
    fn a_slow_game_without_a_graphics_card_says_why_once() {
        i_slint_backend_testing::init_no_event_loop();
        let root = tempfile::tempdir().unwrap();
        let (ui, app) =
            super::super::setup::folder::tests::connect(&root.path().join("profile"), false, None);
        {
            let desktop = &mut *app.borrow_mut();
            let device = |device_type| {
                Some(pinch64_player::VulkanDevice {
                    device_type,
                    ..Default::default()
                })
            };
            let mut see = |device_type, requests, late_requests| {
                desktop.view.phase = Phase::Playing;
                desktop.view.vulkan = device(device_type);
                desktop.view.pacing_health.requests = requests;
                desktop.view.pacing_health.late_requests = late_requests;
                desktop.warn_software(&ui);
                desktop.notice()
            };
            assert_eq!(see(4, 299, 299), "", "still starting");
            assert_eq!(see(4, 1000, 500), "", "fast enough");
            assert_eq!(see(2, 1000, 1000), "", "a graphics card");
            let told = "The game runs slowly because your graphics card isn’t in use. \
                        Install or update its driver.";
            desktop.view.vulkan = device(4);
            desktop.first_keys = true;
            desktop.warn_software(&ui);
            assert_eq!(desktop.notice(), "", "after the first keys");
            desktop.first_keys = false;
            desktop.view.room = Some(pinch64_player::RoomView::default());
            desktop.warn_software(&ui);
            assert_eq!(desktop.notice(), "", "with another player");
            desktop.view.room = None;
            desktop.view.phase = Phase::Paused;
            desktop.warn_software(&ui);
            assert_eq!(desktop.notice(), "", "on the pause menu");
            assert!(!desktop.told_software);
            desktop.view.phase = Phase::Playing;
            desktop.tell("Something else".into());
            desktop.warn_software(&ui);
            assert_eq!(desktop.notice(), "Something else");
            desktop.notice = None;
            desktop.warn_software(&ui);
            assert_eq!(desktop.notice(), told);
            assert_eq!(desktop.told.0, told);
            desktop.notice = None;
            desktop.warn_software(&ui);
            assert_eq!(desktop.notice(), "", "only once");
            desktop.view.phase = Phase::Home;
        }
        super::super::Desktop::finish(app).unwrap();
    }

    #[test]
    fn a_load_from_play_pauses_loads_then_resumes() {
        use {Pending::*, Phase::*, StateResult::*};
        let pausing = run(Kind::Load, true, Stage::Pausing);
        assert!(pausing.hides_menu());
        assert_eq!(pausing.next(view(Playing, Pausing, Idle)), Next::Wait);
        assert_eq!(pausing.next(view(Paused, None, Idle)), Next::Load);
        // The game stopped instead of pausing.
        assert_eq!(pausing.next(view(Interrupted, None, Idle)), Next::Stop);
        let loading = run(Kind::Load, true, Stage::Acting);
        assert_eq!(loading.next(view(Paused, LoadingState, Idle)), Next::Wait);
        assert_eq!(loading.next(view(Paused, None, Loaded)), Next::Loaded);
        // A refused load stays paused and explains itself, as from the menu.
        for refused in [
            ProtectProgress,
            DifferentPaks,
            TakePakOut,
            SavePending,
            LoadFailed,
        ] {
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
        let resuming = run(Kind::Load, true, Stage::Resuming);
        assert_eq!(resuming.next(view(Paused, Resuming, Loaded)), Next::Wait);
        assert_eq!(resuming.next(view(Playing, None, Idle)), Next::Resumed);
        assert_eq!(resuming.next(view(Paused, None, Loaded)), Next::Stop);
        // From the pause menu, the menu stays and the game stays paused.
        let from_menu = run(Kind::Load, false, Stage::Acting);
        assert!(!from_menu.hides_menu());
        assert_eq!(from_menu.next(view(Paused, None, Loaded)), Next::Loaded);
    }
}
