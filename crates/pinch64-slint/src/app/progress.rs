// SPDX-License-Identifier: GPL-3.0-or-later

use std::time::{Duration, Instant};

use pinch64_player::{
    Action, CardRisk, EditResult, Observation, PORTS, PakChoice, Pending, Phase, Protection,
    Revision, StateResult, UndoLoad, UndoSave, Unusable,
};

use super::copies;
use crate::{CardWarning, Intent, PointStatus, ProgressView, Question, SettingsPage};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Page {
    Menu,
    Progress,
    Picture,
    Speed,
    /// What another window, an opened game and the start of Pinch64 do.
    Starting,
    /// The other recent games.
    Switch,
    SaveDetails,
}

impl Page {
    /// Whether only its own rows and Back act there, during a pause.
    fn has_choices(self) -> bool {
        matches!(
            self,
            Self::Picture | Self::Speed | Self::Starting | Self::Switch
        )
    }
}

/// Where [`Page::Starting`] opens: the first of its rows that can change. The
/// shared choices are in two files, and the open game has its own.
pub(super) fn first_start_row(speed: bool, launch: bool, own: bool) -> Intent {
    if speed {
        Intent::Background
    } else if launch {
        Intent::ResumeGames
    } else if own {
        Intent::GameStart
    } else {
        Intent::Back
    }
}

/// Which local action the worker's result can describe on this visit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SaveFeedback {
    None,
    Requested,
    Canceled,
}

/// Local navigation never owns the guest, its save state or the outcome
/// of an operation. A confirmation applies only to the observed paused point.
pub(super) struct Progress {
    pub page: Page,
    pub focus: Intent,
    pub receipt: copies::Receipt,
    pub save: SaveFeedback,
    serial: u64,
    review: Option<Review>,
}

impl Default for Progress {
    fn default() -> Self {
        Self {
            page: Page::Menu,
            focus: Intent::Resume,
            receipt: copies::Receipt::Hidden,
            save: SaveFeedback::None,
            serial: 0,
            review: None,
        }
    }
}

// A live swap can change the warning on a paused timeline. Bind consent
// to the exact port, card and kind of loss, as well as the session revision.
pub(super) fn card_warning(view: &Observation) -> Option<CardWarning> {
    let (port, note) = match view.card_risk {
        CardRisk::None => return None,
        CardRisk::Format(port) => (port, false),
        CardRisk::Note(port) => (port, true),
    };
    let index = port.checked_sub(1)? as usize;
    let card = usize::from(*view.cards.get(index)?);
    let game_card = card == PORTS + 1;
    if view.phase != Phase::Paused
        || view.installed_paks[index] != PakChoice::Controller
        || !((1..=PORTS).contains(&card) || game_card && !note)
    {
        return None;
    }
    Some(CardWarning {
        port: port as i32,
        card: card as i32,
        game_card,
        note,
    })
}

struct Review {
    warning: Option<CardWarning>,
    slot: usize,
    unkept: bool,
    question: Question,
    revision: Revision,
    issued: Instant,
    delay: Duration,
    destination: Option<std::path::PathBuf>,
}

impl Review {
    fn applies(&self, view: &Observation) -> bool {
        self.revision == view.revision
            && available(self.question, view)
            && self.warning == card_warning(view)
            // Cycling slots and a failed background write need not
            // change the game revision. Either can change what is lost.
            && (self.question != Question::Replace
                || (self.slot == view.state_slot && self.unkept == view.slot_unkept))
    }

    fn ready(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.issued) >= self.delay
    }
}

/// The question before the game's own display settings are repaired. A room's
/// menu asks none.
fn repair_question(view: &Observation) -> Option<Question> {
    if view.phase != Phase::Paused || view.room.is_some() {
        return None;
    }
    match view.display_problem? {
        Unusable::Damaged => Some(Question::PictureDamaged),
        Unusable::Newer => Some(Question::PictureNewer),
        Unusable::Unread => None,
    }
}

/// Whether the paused game has display settings of its own to delete, in use
/// or kept. A room's menu asks no questions.
fn can_delete_picture(view: &Observation) -> bool {
    view.phase == Phase::Paused
        && view.room.is_none()
        && (view.own_display == Some(true) || view.own_display_kept)
}

pub(super) fn available(question: Question, view: &Observation) -> bool {
    view.pending == Pending::None
        && match question {
            Question::None => false,
            Question::Card => card_warning(view).is_some(),
            Question::CopyEnd => copies::can_end(view) && view.save_programming,
            Question::Replace => view.phase == Phase::Paused && view.has_state,
            Question::Record => {
                view.phase == Phase::Paused
                    && !view.save_blocked
                    && view.room.is_none()
                    && view.movie != pinch64_player::MovieStatus::Recording
            }
            Question::Restart => view.phase == Phase::Paused && !view.save_blocked,
            Question::PictureDamaged | Question::PictureNewer => {
                repair_question(view) == Some(question)
            }
            Question::PictureDelete => can_delete_picture(view),
            Question::EndUnkept | Question::CloseUnkept => {
                view.phase == Phase::Paused && view.unkept_ends > 0 && !view.save_blocked
            }
            Question::End => {
                matches!(view.phase, Phase::Paused | Phase::Interrupted) && view.save_programming
            }
        }
}

impl Progress {
    pub fn confirming(&self) -> bool {
        self.review.is_some()
    }

    pub fn allow_close(&mut self, previous: Pending, current: Pending) -> bool {
        // A folder has already been chosen. Treat Close as Cancel until
        // the user approves the copy, never as permission to retry a save.
        if self
            .review
            .as_ref()
            .is_some_and(|r| r.question == Question::CopyEnd)
        {
            self.back();
            return false;
        }
        previous != Pending::CopyingSaves && current != Pending::CopyingSaves
    }

    /// Opens the page of a row in a paused game's menu, on the first setting
    /// that can change.
    pub fn open_settings(
        &mut self,
        view: &Observation,
        display_readable: bool,
        speed_readable: bool,
        row: Intent,
    ) -> bool {
        if view.phase != Phase::Paused {
            return false;
        }
        let (page, first) = match row {
            Intent::Picture if view.own_display.is_some() || repair_question(view).is_some() => {
                (Page::Picture, Intent::PictureScope)
            }
            Intent::Picture if display_readable && view.display_problem.is_none() => {
                (Page::Picture, Intent::PictureSize)
            }
            Intent::Picture
                if view.wider_view.is_some()
                    || matches!(
                        view.wider_view_problem,
                        Some(Unusable::Damaged | Unusable::Newer)
                    ) =>
            {
                (Page::Picture, Intent::PictureWider)
            }
            Intent::Picture => (Page::Picture, Intent::Back),
            Intent::Speed if speed_readable => (Page::Speed, Intent::FastLimit),
            Intent::Speed => (Page::Speed, Intent::Back),
            _ => return false,
        };
        self.open_page(page, first);
        true
    }

    pub fn open_page(&mut self, page: Page, first: Intent) {
        self.page = page;
        self.select(first);
    }

    /// The game stays open after all. [`Self::end`] has chosen the row for a
    /// save problem.
    pub fn leave_switch(&mut self, view: &Observation) {
        self.page = Page::Menu;
        if !view.save_blocked {
            self.focus = Intent::SwitchGames;
        }
    }

    /// Whether this page can take the intent. The rows of a page with
    /// settings act only there, and nothing but them and Back does.
    pub fn offers_setting(&self, intent: Intent) -> bool {
        let page = match intent {
            Intent::PictureScope
            | Intent::PictureSize
            | Intent::PictureCrop
            | Intent::PictureScaling
            | Intent::PictureLines
            | Intent::PictureFlashing
            | Intent::PictureResolution
            | Intent::PictureWider
            | Intent::PictureFlat
            | Intent::PictureDelete => Page::Picture,
            Intent::FastLimit | Intent::SlowSpeed | Intent::FastAudio | Intent::Rewind => {
                Page::Speed
            }
            Intent::Background | Intent::ResumeGames | Intent::GameStart | Intent::ReopenLast => {
                Page::Starting
            }
            Intent::Back => return true,
            _ => return !self.page.has_choices(),
        };
        self.page == page
    }

    pub fn select(&mut self, intent: Intent) {
        self.serial += 1;
        self.focus = intent;
        self.save = SaveFeedback::None;
        self.receipt = copies::Receipt::Hidden;
    }

    pub fn copy_key(&self, view: &Observation) -> slint::SharedString {
        if self.page == Page::Progress && !self.confirming() && copies::available(view) {
            format!("{}-{}", self.serial, view.revision.request).into()
        } else {
            slint::SharedString::default()
        }
    }

    pub fn end(&mut self, view: &Observation, submit: impl FnOnce(Action) -> bool) -> bool {
        if view.save_programming {
            return self.ask(Question::End, view);
        }
        let accepted = submit(Action::End { lose_place: false });
        // Keep Retry selected if saving fails again. A fast refusal
        // can finish between observations of the worker. A first failure
        // selects its details, whichever row an earlier action kept.
        if accepted {
            self.focus = if view.save_blocked {
                Intent::EndGame
            } else {
                Intent::Resume
            };
        }
        accepted
    }

    /// Something else needs the menu that a page with settings covers.
    pub fn leave_settings(&mut self) {
        if self.page.has_choices() {
            self.page = Page::Menu;
            self.focus = Intent::Resume;
        }
    }

    /// A saved setting keeps its row. Any other result is explained at the
    /// top of the menu, so return there and show it.
    pub fn row_saved(&mut self, result: Option<EditResult>) {
        if result != Some(EditResult::Saved) {
            self.page = Page::Menu;
            self.focus = Intent::Resume;
        }
    }

    pub fn ask(&mut self, question: Question, view: &Observation) -> bool {
        self.review(question, view, None)
    }

    /// Ask before the game's own display settings are repaired.
    pub fn ask_repair(&mut self, view: &Observation) -> bool {
        repair_question(view).is_some_and(|question| self.ask(question, view))
    }

    /// Whether the player has just confirmed this question about the game's own
    /// display settings. The row that is there in any case gets the focus.
    fn confirmed(
        &mut self,
        view: &Observation,
        question: Question,
        key: u64,
        now: Instant,
    ) -> bool {
        let confirmed = self.review.as_ref().is_some_and(|review| {
            review.question == question
                && key == self.serial
                && review.applies(view)
                && review.ready(now)
        });
        if confirmed {
            self.back();
            self.focus = Intent::PictureScope;
        }
        confirmed
    }

    /// Whether the player has just confirmed the repair.
    pub fn repair(&mut self, view: &Observation, key: u64, now: Instant) -> bool {
        repair_question(view).is_some_and(|question| self.confirmed(view, question, key, now))
    }

    /// Whether the player has just confirmed the deletion.
    pub fn delete_picture(&mut self, view: &Observation, key: u64, now: Instant) -> bool {
        self.confirmed(view, Question::PictureDelete, key, now)
    }

    pub fn ask_copy_end(&mut self, folder: std::path::PathBuf, view: &Observation) -> bool {
        folder.is_absolute()
            && self.page == Page::Progress
            && self.review(Question::CopyEnd, view, Some(folder))
    }

    fn review(
        &mut self,
        question: Question,
        view: &Observation,
        destination: Option<std::path::PathBuf>,
    ) -> bool {
        if self.confirming()
            || self.page == Page::SaveDetails
            || !available(question, view)
            || (question == Question::CopyEnd) != destination.is_some()
        {
            return false;
        }
        let Some(delay) = super::confirmation_delay() else {
            return false;
        };
        self.serial += 1;
        self.review = Some(Review {
            question,
            warning: card_warning(view),
            slot: view.state_slot,
            unkept: view.slot_unkept,
            revision: view.revision,
            issued: Instant::now(),
            delay,
            destination,
        });
        true
    }

    pub fn back(&mut self) -> bool {
        if let Some(review) = self.review.take() {
            self.focus = match review.question {
                Question::Card => Intent::Resume,
                Question::End | Question::EndUnkept => Intent::EndGame,
                Question::CloseUnkept => Intent::Resume,
                Question::CopyEnd => Intent::CopyEnd,
                Question::Replace => Intent::Capture,
                Question::Record => Intent::Movie,
                Question::Restart => Intent::Restart,
                Question::PictureDamaged | Question::PictureNewer => Intent::PictureScope,
                Question::PictureDelete => Intent::PictureDelete,
                Question::None => unreachable!(),
            };
        } else if self.page != Page::Menu {
            self.focus = match self.page {
                Page::SaveDetails => Intent::SaveDetails,
                Page::Picture => Intent::Picture,
                Page::Speed => Intent::Speed,
                Page::Starting => Intent::Starting,
                Page::Switch => Intent::SwitchGames,
                Page::Menu | Page::Progress => Intent::Progress,
            };
            self.page = Page::Menu;
        } else {
            return false;
        }
        true
    }

    pub fn asks(&self, question: Question) -> bool {
        self.review
            .as_ref()
            .is_some_and(|review| review.question == question)
    }

    pub fn review_action(&mut self, view: &Observation, key: u64, now: Instant) -> Option<Action> {
        let review = self.review.as_mut()?;
        if key != self.serial || !review.applies(view) || !review.ready(now) {
            return None;
        }
        let action = match review.question {
            Question::End => Action::Return {
                discard_programming: true,
            },
            Question::EndUnkept | Question::CloseUnkept => Action::End { lose_place: true },
            Question::CopyEnd => Action::CopySaves {
                parent: review.destination.take()?,
                end_after_copy: true,
                export: None,
            },
            Question::Replace => Action::CaptureState,
            Question::Record => Action::RecordMovie,
            Question::Restart => Action::Restart,
            Question::Card => Action::Resume,
            // See `Self::confirmed`.
            Question::PictureDamaged
            | Question::PictureNewer
            | Question::PictureDelete
            | Question::None => return None,
        };
        self.back();
        Some(action)
    }

    pub fn reconcile(&mut self, view: &Observation, closing: bool) {
        self.receipt.observe(view);
        if closing || !matches!(view.phase, Phase::Paused | Phase::Interrupted) {
            // Retain the serial across cancellation, End and a new game.
            self.page = Page::Menu;
            self.save = SaveFeedback::None;
            self.focus = Intent::Resume;
            self.review = None;
        } else if view.phase == Phase::Interrupted && self.page.has_choices() {
            // The first page says why the game stopped.
            self.leave_settings();
        } else if self.review.as_ref().is_some_and(|r| !r.applies(view)) {
            self.back();
        }
    }

    pub fn project(&self, view: &Observation) -> ProgressView {
        let review = self.review.as_ref();
        let focus = match self.focus {
            Intent::SaveDetails if view.save_failures().next().is_none() => Intent::Progress,
            Intent::Resume if view.save_failures().next().is_some() => Intent::SaveDetails,
            // A hotkey keeps focus on its row, and so does the row of a page,
            // even beside a save problem the player already passed. Only a
            // stopped game, which removes Resume, moves it.
            Intent::QuickSave
            | Intent::QuickLoad
            | Intent::Picture
            | Intent::Speed
            | Intent::Starting
            | Intent::SwitchGames
                if view.phase == Phase::Interrupted && view.save_failures().next().is_some() =>
            {
                Intent::SaveDetails
            }
            Intent::Resume
            | Intent::QuickSave
            | Intent::QuickLoad
            | Intent::Picture
            | Intent::Speed
            | Intent::Starting
            | Intent::SwitchGames
                if view.phase == Phase::Interrupted =>
            {
                Intent::Progress
            }
            Intent::Resume if view.card_risk != CardRisk::None && card_warning(view).is_none() => {
                Intent::Progress
            }
            // Both results direct the player to Resume. Focusing Restart
            // would scroll the instruction out of view in a small window.
            Intent::Restart | Intent::Movie
                if view.phase != Phase::Paused
                    || view.save_blocked
                    || matches!(
                        view.state_result,
                        StateResult::RestartPakBusy | StateResult::Restarted
                    ) =>
            {
                Intent::Back
            }
            Intent::UndoSave
                if view.phase != Phase::Paused || view.undo_save == UndoSave::Nothing =>
            {
                Intent::Back
            }
            Intent::Rename | Intent::Protect
                if view.phase != Phase::Paused || !view.has_state || view.slot_unkept =>
            {
                Intent::Back
            }
            Intent::Capture if view.protection != Protection::Off => Intent::Back,
            Intent::Capture | Intent::StateSlot if view.phase != Phase::Paused => Intent::Back,
            Intent::Load
                if (view.phase != Phase::Paused || !view.has_state)
                    && view.state_result != StateResult::RecoverRenderer =>
            {
                Intent::Back
            }
            // That row now recovers the game.
            Intent::UndoLoad if view.state_result == StateResult::RecoverRenderer => Intent::Load,
            Intent::UndoLoad
                if view.phase != Phase::Paused || view.undo_load == UndoLoad::Nothing =>
            {
                Intent::Back
            }
            other => other,
        };
        ProgressView {
            showing: self.page == Page::Progress,
            settings: match self.page {
                Page::Picture => SettingsPage::Picture,
                Page::Speed => SettingsPage::Speed,
                Page::Starting => SettingsPage::Starting,
                Page::Switch => SettingsPage::Switch,
                _ => SettingsPage::None,
            },
            details: Default::default(),
            warning: card_warning(view).unwrap_or_default(),
            focus,
            has_state: view.has_state,
            replacement_canceled: self.save == SaveFeedback::Canceled,
            left_off: view.left_off.as_deref().unwrap_or_default().into(),
            undo: view.undo_load != UndoLoad::Nothing,
            redo: view.undo_load == UndoLoad::Redo,
            // Finishing a write can enable Undo while the next question
            // is open. Its hidden row must not interrupt a press on Cancel.
            undo_save: review.is_none() && view.undo_save != UndoSave::Nothing,
            redo_save: review.is_none() && view.undo_save == UndoSave::Redo,
            protected: view.protection != Protection::Off,
            protection_unknown: view.protection == Protection::Unknown,
            unkept: view.slot_unkept,
            slot: view.state_slot as i32 + 1,
            slots: pinch64_player::STATE_SLOTS as i32,
            saved: view.state_saved.as_ref().into(),
            name: view.state_name.as_ref().into(),
            programming: view.save_programming,
            copies: self.page == Page::Progress
                && (copies::available(view) || view.pending == Pending::CopyingSaves),
            copy_end: copies::can_end(view),
            copy_key: self.copy_key(view),
            copy_result: self.receipt.result(view),
            question: review.map_or(Question::None, |r| r.question),
            key: review
                .map(|_| self.serial.to_string().into())
                .unwrap_or_default(),
            ready: review.is_some_and(|r| r.ready(Instant::now())),
            status: match view.pending {
                Pending::Restarting => PointStatus::Restarting,
                Pending::CapturingState => PointStatus::Capturing,
                Pending::LoadingState => PointStatus::Loading,
                Pending::None => match view.state_result {
                    StateResult::Idle => PointStatus::Idle,
                    StateResult::Captured if view.slot_unkept => PointStatus::CapturedUnkept,
                    StateResult::Captured if self.save == SaveFeedback::Requested => {
                        PointStatus::Captured
                    }
                    StateResult::Captured => PointStatus::Idle,
                    StateResult::Loaded => PointStatus::Loaded,
                    StateResult::LoadedOtherVersion => PointStatus::LoadedOtherVersion,
                    StateResult::Undone => PointStatus::Undone,
                    StateResult::CaptureUnavailable => PointStatus::Unavailable,
                    StateResult::SavePending => PointStatus::SavePending,
                    StateResult::ProtectProgress => PointStatus::ProtectProgress,
                    StateResult::LoadFailed => PointStatus::Failed,
                    StateResult::RecoverRenderer => PointStatus::Recover,
                    StateResult::Recovered => PointStatus::Recovered,
                    StateResult::ProtectControllerPak => PointStatus::ProtectPak,
                    StateResult::DifferentPaks => PointStatus::DifferentPaks,
                    StateResult::TakePakOut => PointStatus::TakePakOut,
                    StateResult::OtherVersion => PointStatus::OtherVersion,
                    StateResult::OtherMemory => PointStatus::OtherMemory,
                    StateResult::WentWrong => PointStatus::WentWrong,
                    StateResult::Unnoted => PointStatus::Unnoted,
                    StateResult::Unreadable => PointStatus::Unreadable,
                    StateResult::SaveUndone => PointStatus::SaveUndone,
                    StateResult::SaveRedone => PointStatus::SaveRedone,
                    StateResult::SlotChanged => PointStatus::SlotChanged,
                    StateResult::EarlierUnreadable => PointStatus::EarlierUnreadable,
                    StateResult::SlotTaken => PointStatus::SlotTaken,
                    StateResult::SlotFailed => PointStatus::SlotFailed,
                    StateResult::SlotProtected => PointStatus::SlotProtected,
                    StateResult::Protected => PointStatus::Protected,
                    StateResult::Unprotected => PointStatus::Unprotected,
                    StateResult::Renamed => PointStatus::Renamed,
                    StateResult::OtherGame => PointStatus::OtherGame,
                    StateResult::Restarted => PointStatus::Restarted,
                    StateResult::RestartPakBusy => PointStatus::RestartPakBusy,
                    StateResult::RestartFailed if view.phase == Phase::Interrupted => {
                        PointStatus::RestartStopped
                    }
                    StateResult::RestartFailed => PointStatus::RestartFailed,
                },
                _ => PointStatus::Idle,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pinch64_player::Player;

    // Use a real blank observation for the unrelated fields. Only the
    // confirmation policy is under test here, not the live worker.
    fn paused() -> Observation {
        let dir = std::env::temp_dir().join(format!("pinch64-policy-{}", std::process::id()));
        assert!(!dir.exists());
        let (mut player, _) = Player::connect(&dir, || {}).unwrap();
        let mut view = player.observe(false);
        player.finish().unwrap();
        view.phase = Phase::Paused;
        view.revision.request = 1 << 48;
        view.has_state = true;
        view.save_programming = true;
        view
    }

    #[test]
    fn retry_focus_survives_a_failed_return_even_if_the_busy_state_is_missed() {
        use crate::{AppWindow, Screen, app::menu};
        use pinch64_player::MenuCommand;
        use slint::ComponentHandle;

        i_slint_backend_testing::init_no_event_loop();
        let ui = AppWindow::new().unwrap();
        let mut progress = Progress::default();
        let mut view = paused();
        view.save_programming = false;
        view.save_blocked = true;
        view.conflicts = 1;
        let present = |progress: &mut Progress, view: &Observation| {
            progress.reconcile(view, false);
            ui.set_progress(progress.project(view));
            ui.set_screen(Screen {
                paused: true,
                save_alert: true,
                save_blocked: true,
                can_resume: true,
                waiting: view.pending != Pending::None,
                ..Default::default()
            });
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(350));
        };
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let requests = seen.clone();
        ui.on_request(move |intent| requests.borrow_mut().push(intent));
        present(&mut progress, &view);
        ui.show().unwrap();
        assert_eq!(ui.get_progress().focus, Intent::SaveDetails);
        assert!(!progress.end(&view, |_| false));
        assert_eq!(progress.project(&view).focus, Intent::SaveDetails);
        for _ in 0..3 {
            menu::navigate(&ui, view.phase, view.pending, vec![MenuCommand::Next]);
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(350));
        }
        for busy in [true, false, true] {
            menu::navigate(&ui, view.phase, view.pending, vec![MenuCommand::Activate]);
            assert_eq!(seen.take(), [Intent::EndGame]);
            assert!(progress.end(&view, |action| matches!(
                action,
                Action::End { lose_place: false }
            )));
            if busy {
                view.pending = Pending::Returning;
                present(&mut progress, &view);
            }
            view.pending = Pending::None;
            present(&mut progress, &view);
            assert_eq!(ui.get_progress().focus, Intent::EndGame);
        }
        ui.hide().unwrap();
    }

    #[test]
    fn a_state_that_could_not_be_kept_says_so_where_it_was_saved() {
        let mut view = paused();
        let mut progress = Progress {
            page: Page::Progress,
            save: SaveFeedback::Requested,
            ..Progress::default()
        };
        view.state_result = StateResult::Captured;
        assert_eq!(progress.project(&view).status, PointStatus::Captured);
        progress.save = SaveFeedback::Canceled;
        let canceled = progress.project(&view);
        assert!(canceled.replacement_canceled);
        assert_eq!(canceled.status, PointStatus::Idle);
        view.slot_unkept = true;
        assert_eq!(progress.project(&view).status, PointStatus::CapturedUnkept);
        progress.select(Intent::Back);
        assert!(!progress.project(&view).replacement_canceled);
        assert_eq!(progress.project(&view).status, PointStatus::CapturedUnkept);
        view.slot_unkept = false;
        assert_eq!(progress.project(&view).status, PointStatus::Idle);
        view.slot_unkept = true;
        view.state_result = StateResult::Loaded;
        assert_eq!(progress.project(&view).status, PointStatus::Loaded);
    }

    #[test]
    fn restart_refusal_and_interruption_leave_distinct_actions() {
        let mut view = paused();
        let progress = Progress {
            page: Page::Progress,
            focus: Intent::Restart,
            ..Progress::default()
        };
        view.state_result = StateResult::RestartPakBusy;
        let saving = progress.project(&view);
        assert_eq!(
            (saving.status, saving.focus),
            (PointStatus::RestartPakBusy, Intent::Back)
        );
        view.state_result = StateResult::Restarted;
        let restarted = progress.project(&view);
        assert_eq!(
            (restarted.status, restarted.focus),
            (PointStatus::Restarted, Intent::Back)
        );
        view.state_result = StateResult::RestartFailed;
        view.problem = pinch64_player::Problem::GameCardUnavailable;
        let card = progress.project(&view);
        assert_eq!(
            (card.status, card.focus),
            (PointStatus::RestartFailed, Intent::Restart)
        );
        view.phase = Phase::Interrupted;
        view.problem = pinch64_player::Problem::Renderer;
        let stopped = progress.project(&view);
        assert_eq!(
            (stopped.status, stopped.focus),
            (PointStatus::RestartStopped, Intent::Back)
        );
    }

    #[test]
    fn a_hotkey_or_setting_change_keeps_its_row_unless_the_game_stops() {
        let mut view = paused();
        for intent in [
            Intent::QuickSave,
            Intent::QuickLoad,
            Intent::Picture,
            Intent::Speed,
            Intent::Starting,
        ] {
            let progress = Progress {
                focus: intent,
                ..Progress::default()
            };
            view.phase = Phase::Paused;
            view.conflicts = 0;
            assert_eq!(progress.project(&view).focus, intent);
            view.conflicts = 1;
            assert_eq!(progress.project(&view).focus, intent);
            view.phase = Phase::Interrupted;
            assert_eq!(progress.project(&view).focus, Intent::SaveDetails);
            view.conflicts = 0;
            assert_eq!(progress.project(&view).focus, Intent::Progress);
        }
    }

    #[test]
    fn the_undo_row_keeps_focus_while_it_is_there() {
        let mut view = paused();
        let progress = Progress {
            page: Page::Progress,
            focus: Intent::UndoLoad,
            ..Progress::default()
        };
        for (undo_load, result, shown) in [
            (UndoLoad::Undo, StateResult::Loaded, PointStatus::Loaded),
            (
                UndoLoad::Undo,
                StateResult::LoadedOtherVersion,
                PointStatus::LoadedOtherVersion,
            ),
            (UndoLoad::Redo, StateResult::Undone, PointStatus::Undone),
        ] {
            (view.undo_load, view.state_result) = (undo_load, result);
            let row = progress.project(&view);
            assert_eq!((row.focus, row.status), (Intent::UndoLoad, shown));
            assert_eq!((row.undo, row.redo), (true, undo_load == UndoLoad::Redo));
        }
        view.undo_load = UndoLoad::Nothing;
        let row = progress.project(&view);
        assert_eq!(
            (row.focus, row.undo, row.redo),
            (Intent::Back, false, false)
        );
        view.phase = Phase::Interrupted;
        view.state_result = StateResult::RecoverRenderer;
        assert_eq!(progress.project(&view).focus, Intent::Load);
    }

    #[test]
    fn the_slot_row_keeps_focus_until_the_game_stops() {
        let mut view = paused();
        view.slot_unkept = true;
        let progress = Progress {
            focus: Intent::StateSlot,
            page: Page::Progress,
            ..Progress::default()
        };
        let shown = progress.project(&view);
        assert_eq!(shown.focus, Intent::StateSlot);
        assert!(shown.unkept);
        assert_eq!((shown.slot, shown.slots), (1, 5));
        view.phase = Phase::Interrupted;
        assert_eq!(progress.project(&view).focus, Intent::Back);
    }

    #[test]
    fn a_setting_that_was_not_saved_returns_to_its_message() {
        for (result, page, focus) in [
            (Some(EditResult::Saved), Page::Speed, Intent::SlowSpeed),
            (Some(EditResult::Failed), Page::Menu, Intent::Resume),
            (Some(EditResult::Invalid), Page::Menu, Intent::Resume),
            (Some(EditResult::Unsynced), Page::Menu, Intent::Resume),
            (None, Page::Menu, Intent::Resume),
        ] {
            let mut progress = Progress {
                page: Page::Speed,
                focus: Intent::SlowSpeed,
                ..Progress::default()
            };
            progress.row_saved(result);
            assert_eq!((progress.page, progress.focus), (page, focus), "{result:?}");
        }
    }

    #[test]
    fn a_page_of_settings_opens_on_the_first_usable_row() {
        use Intent::{Back, FastLimit, Picture, PictureScope, Speed};
        for (row, own, display, speed, page, first) in [
            (
                Picture,
                Some(false),
                true,
                true,
                Page::Picture,
                PictureScope,
            ),
            (
                Picture,
                Some(true),
                false,
                true,
                Page::Picture,
                PictureScope,
            ),
            (Picture, None, true, true, Page::Picture, Back),
            (Picture, None, false, true, Page::Picture, Back),
            (Speed, None, false, true, Page::Speed, FastLimit),
            (Speed, Some(false), true, false, Page::Speed, Back),
        ] {
            let mut view = paused();
            view.own_display = own;
            if own.is_none() {
                view.display_problem = Some(Unusable::Unread);
            }
            let mut progress = Progress::default();
            assert!(progress.open_settings(&view, display, speed, row));
            assert_eq!((progress.page, progress.focus), (page, first), "{row:?}");

            // A stopped game has no such row.
            view.phase = Phase::Interrupted;
            let mut progress = Progress::default();
            assert!(!progress.open_settings(&view, display, speed, row));
            assert_eq!(progress.page, Page::Menu);
        }
    }

    #[test]
    fn the_picture_page_opens_on_the_wider_view_when_nothing_else_can_change() {
        for (saved, problem, first) in [
            (Some(false), None, Intent::PictureWider),
            (Some(true), None, Intent::PictureWider),
            (None, Some(Unusable::Damaged), Intent::PictureWider),
            (None, Some(Unusable::Newer), Intent::PictureWider),
            (None, Some(Unusable::Unread), Intent::Back),
        ] {
            let mut view = paused();
            view.own_display = None;
            view.display_problem = Some(Unusable::Unread);
            view.wider_view = saved.map(|enabled| pinch64_player::WiderView {
                enabled,
                flat_shape: false,
            });
            view.wider_view_problem = problem;
            let mut progress = Progress::default();
            assert!(progress.open_settings(&view, true, true, Intent::Picture));
            assert_eq!((progress.page, progress.focus), (Page::Picture, first));
        }
    }

    #[test]
    fn the_page_about_starting_opens_on_the_first_usable_row() {
        for (speed, launch, own, first) in [
            (true, true, true, Intent::Background),
            (false, true, true, Intent::ResumeGames),
            (false, false, true, Intent::GameStart),
            (false, false, false, Intent::Back),
        ] {
            assert_eq!(first_start_row(speed, launch, own), first);
        }
    }

    #[test]
    fn a_game_that_could_not_end_for_another_one_shows_why() {
        let mut view = paused();
        view.save_programming = false;
        let mut progress = Progress::default();
        progress.open_page(Page::Switch, Intent::SwitchGames);
        assert!(!progress.offers_setting(Intent::EndGame));
        assert!(progress.end(&view, |_| true));
        view.save_blocked = true;
        progress.leave_switch(&view);
        assert_eq!(progress.page, Page::Menu);
        assert_eq!(progress.focus, Intent::Resume);
        // A second refusal stays on Retry.
        progress.open_page(Page::Switch, Intent::SwitchGames);
        assert!(progress.end(&view, |_| true));
        progress.leave_switch(&view);
        assert_eq!(progress.focus, Intent::EndGame);
        // Without a save problem the player cancelled.
        view.save_blocked = false;
        progress.open_page(Page::Switch, Intent::SwitchGames);
        progress.leave_switch(&view);
        assert_eq!(progress.focus, Intent::SwitchGames);

        // A game that stops has no such page.
        progress.open_page(Page::Switch, Intent::SwitchGames);
        view.phase = Phase::Interrupted;
        progress.reconcile(&view, false);
        assert_eq!(progress.page, Page::Menu);
    }

    #[test]
    fn a_page_of_settings_takes_only_its_rows_and_returns_to_its_own() {
        let view = paused();
        let mut stopped = paused();
        stopped.phase = Phase::Interrupted;
        for (page, settings, row, other, opener) in [
            (
                Page::Picture,
                SettingsPage::Picture,
                Intent::PictureCrop,
                Intent::Rewind,
                Intent::Picture,
            ),
            (
                Page::Speed,
                SettingsPage::Speed,
                Intent::Rewind,
                Intent::PictureCrop,
                Intent::Speed,
            ),
            (
                Page::Starting,
                SettingsPage::Starting,
                Intent::GameStart,
                Intent::Rewind,
                Intent::Starting,
            ),
        ] {
            let mut progress = Progress {
                page,
                focus: row,
                ..Progress::default()
            };
            progress.reconcile(&view, false);
            let shown = progress.project(&view);
            assert_eq!((shown.settings, shown.focus), (settings, row));
            assert!(!shown.showing);
            for (intent, taken) in [
                (row, true),
                (Intent::Back, true),
                (other, false),
                (Intent::Resume, false),
                (Intent::EndGame, false),
                (Intent::QuickLoad, false),
            ] {
                assert_eq!(progress.offers_setting(intent), taken, "{intent:?}");
            }
            assert!(progress.back());
            let shown = progress.project(&view);
            assert_eq!((shown.settings, shown.focus), (SettingsPage::None, opener));
            // A queued press for a row that is gone.
            assert!(!progress.offers_setting(row));
            assert!(progress.offers_setting(Intent::Resume));

            // A game that stops says why on the first page.
            (progress.page, progress.focus) = (page, row);
            progress.reconcile(&stopped, false);
            let shown = progress.project(&stopped);
            assert_eq!(
                (shown.settings, shown.focus),
                (SettingsPage::None, Intent::Progress)
            );
        }
    }

    #[test]
    fn a_first_failed_save_on_ending_shows_its_details_after_a_speed_change() {
        let mut view = paused();
        view.save_programming = false;
        let mut progress = Progress {
            focus: Intent::FastLimit,
            ..Progress::default()
        };
        assert!(progress.end(&view, |_| true));
        view.problem = pinch64_player::Problem::WriteSave;
        view.save_blocked = true;
        view.conflicts = 1;
        assert_eq!(progress.project(&view).focus, Intent::SaveDetails);
        // Retrying from there keeps Retry selected.
        assert!(progress.end(&view, |_| true));
        assert_eq!(progress.project(&view).focus, Intent::EndGame);
    }

    fn reviewing(view: &Observation, question: Question, at: Instant) -> Progress {
        Progress {
            page: if matches!(question, Question::End | Question::Card) {
                Page::Menu
            } else {
                Page::Progress
            },
            serial: (1 << 53) + 7,
            review: Some(Review {
                question,
                warning: card_warning(view),
                slot: view.state_slot,
                unkept: view.slot_unkept,
                revision: view.revision,
                issued: at,
                delay: Duration::from_millis(760),
                destination: None,
            }),
            ..Progress::default()
        }
    }

    #[test]
    fn consent_is_for_this_card_and_warning_only() {
        let mut view = paused();
        let now = Instant::now();
        let ready = now + Duration::from_millis(760);
        assert!(!available(Question::Card, &view));
        view.card_risk = CardRisk::Format(2);
        assert!(!available(Question::Card, &view));
        view.installed_paks[1] = PakChoice::Controller;
        view.cards[1] = 3;
        let mut progress = reviewing(&view, Question::Card, now);
        let key = progress.serial;
        assert_eq!(
            progress.project(&view).warning,
            CardWarning {
                port: 2,
                card: 3,
                game_card: false,
                note: false
            }
        );
        assert!(progress.review_action(&view, key, now).is_none());
        assert!(progress.review_action(&view, key - 1, ready).is_none());
        view.cards[1] = 1;
        assert!(progress.review_action(&view, key, ready).is_none());
        view.cards[1] = 3;
        view.card_risk = CardRisk::Note(2);
        assert!(progress.review_action(&view, key, ready).is_none());
        progress.reconcile(&view, false);
        assert!(!progress.confirming());
        assert!(progress.project(&view).warning.note);
        assert_eq!(progress.project(&view).focus, Intent::Resume);

        let mut consent = reviewing(&view, Question::Card, now);
        assert!(matches!(
            consent.review_action(&view, key, ready),
            Some(Action::Resume)
        ));
        assert!(consent.review_action(&view, key, ready).is_none());
        view.cards[1] = 5;
        assert!(!available(Question::Card, &view));
        view.card_risk = CardRisk::Format(2);
        assert!(progress.project(&view).warning.game_card);
        view.pending = Pending::ChangingPak;
        assert!(!available(Question::Card, &view));
        view.pending = Pending::None;
        view.phase = Phase::Interrupted;
        assert!(!available(Question::Card, &view));
    }

    #[test]
    fn copies_belong_to_a_stopped_session_with_media() {
        use copies::Selection;
        use pinch64_player::{Export, PakChoice, Problem};

        let mut view = paused();
        let mut progress = Progress {
            page: Page::Progress,
            ..Progress::default()
        };
        let folder = std::env::temp_dir();
        assert!(Selection::new(Intent::Copy, &view).is_none());
        assert!(progress.copy_key(&view).is_empty());
        view.installed_paks[3] = PakChoice::Controller;
        let old_key = progress.copy_key(&view);
        assert!(!old_key.is_empty());
        progress.select(Intent::Copy);
        assert_ne!(old_key, progress.copy_key(&view));
        assert!(Selection::new(Intent::CopyEnd, &view).is_none());
        for (intent, target) in [
            (Intent::Copy, None),
            (Intent::Mupen, Some(Export::Mupen64Plus)),
            (Intent::Project, Some(Export::Project64)),
            (Intent::Retroarch, Some(Export::Combined)),
        ] {
            let pick = Selection::new(intent, &view).unwrap();
            assert!(pick.action(&view, "relative".into()).is_none());
            assert!(matches!(
                pick.action(&view, folder.clone()),
                Some(Action::CopySaves { parent, export, end_after_copy: false })
                    if parent == folder && export == target
            ));
            view.revision.field += 1;
            assert!(pick.action(&view, folder.clone()).is_none());
        }
        let pick = Selection::new(Intent::Copy, &view).unwrap();
        view.pending = Pending::CopyingSaves;
        assert!(pick.action(&view, folder.clone()).is_none());
        assert!(progress.copy_key(&view).is_empty());
        view.pending = Pending::None;
        view.phase = Phase::Playing;
        assert!(pick.action(&view, folder.clone()).is_none());
        view.phase = Phase::Interrupted;
        view.save_blocked = true;
        assert!(Selection::new(Intent::CopyEnd, &view).is_none());
        view.problem = Problem::WriteSave;
        let pick = Selection::new(Intent::CopyEnd, &view).unwrap();
        view.save_blocked = false;
        assert!(pick.action(&view, folder).is_none());
        assert!(Selection::new(Intent::EndGame, &view).is_none());
    }

    #[test]
    fn close_cancels_the_chosen_destination_without_retrying_profile_writes() {
        let mut view = paused();
        view.problem = pinch64_player::Problem::WriteSave;
        view.save_blocked = true;
        view.installed_paks[0] = pinch64_player::PakChoice::Controller;
        let now = Instant::now();
        let mut progress = reviewing(&view, Question::CopyEnd, now);
        let key = progress.serial;
        progress.review.as_mut().unwrap().destination = Some(std::env::temp_dir());
        // Desktop only calls close (which issues an ordinary Return)
        // when this guard permits it. An ordinary Return can flush saves.
        let close = progress.allow_close(Pending::None, Pending::None);
        assert!(!close);
        progress.reconcile(&view, close);
        assert!(progress.page == Page::Progress && !progress.confirming());
        assert_eq!(progress.focus, Intent::CopyEnd);
        assert!(
            progress
                .review_action(&view, key, now + Duration::from_secs(2))
                .is_none()
        );
        assert!(progress.allow_close(Pending::None, Pending::None));
        for (before, after) in [
            (Pending::CopyingSaves, Pending::None),
            (Pending::CopyingSaves, Pending::CopyingSaves),
            (Pending::None, Pending::CopyingSaves),
        ] {
            assert!(!progress.allow_close(before, after));
        }
    }

    #[test]
    fn copy_end_approval_and_feedback_cannot_reuse_an_earlier_success() {
        use pinch64_player::{Export, PakChoice, Problem};
        let mut view = paused();
        view.problem = Problem::WriteSave;
        view.save_blocked = true;
        view.installed_paks[0] = PakChoice::Controller;
        view.save_copy = Some(Ok(7));
        let mut receipt = copies::Receipt::Submitted;
        receipt.observe(&view);
        assert_eq!(receipt.result(&view).folder.as_str(), "Pinch64-copy-7");
        let now = Instant::now();
        let later = now + Duration::from_millis(760);
        let mut progress = reviewing(&view, Question::CopyEnd, now);
        let folder = std::env::temp_dir();
        progress.review.as_mut().unwrap().destination = Some(folder.clone());
        let key = progress.serial;
        assert!(progress.review_action(&view, key, now).is_none());
        assert!(progress.review_action(&view, key - 1, later).is_none());
        assert!(matches!(
            progress.review_action(&view, key, later),
            Some(Action::CopySaves { parent, export: None, end_after_copy: true })
                if parent == folder
        ));
        assert!(progress.review_action(&view, key, later).is_none());
        let mut canceled = reviewing(&view, Question::CopyEnd, now);
        canceled.review.as_mut().unwrap().destination = Some(folder);
        view.save_programming = false;
        canceled.reconcile(&view, false);
        assert!(!canceled.confirming());
        assert!(canceled.review_action(&view, key, later).is_none());
        view.pending = Pending::CopyingSaves;
        let mut receipt = copies::Receipt::Submitted;
        receipt.observe(&view);
        assert!(receipt.result(&view).folder.is_empty());
        assert_eq!(receipt.result(&view).status, crate::CopyStatus::Copying);
        view.pending = Pending::None;
        view.save_copy = Some(Err(()));
        assert_eq!(receipt.result(&view).status, crate::CopyStatus::CopyFailed);
        view.copy_target = Some(Export::Combined);
        assert_eq!(
            receipt.result(&view).status,
            crate::CopyStatus::ExportFailed
        );
        assert_eq!(receipt.result(&view).emulator.as_str(), "RetroArch");
        view.save_copy = Some(Ok(19));
        assert_eq!(
            receipt.result(&view).folder.as_str(),
            "Pinch64-for-RetroArch-19"
        );
        // A stale service result on the next request cannot be reused.
        view.revision.request += 1;
        receipt.observe(&view);
        assert_eq!(receipt.result(&view), crate::CopyResult::default());
        // A copy and end can finish before the first observation.
        view.copy_target = None;
        view.phase = Phase::Home;
        let mut fast = copies::Receipt::Submitted;
        fast.observe(&view);
        assert_eq!(fast.result(&view).folder.as_str(), "Pinch64-copy-19");
    }

    #[test]
    fn choosing_again_and_canceling_cannot_claim_an_old_copy() {
        let mut view = paused();
        view.installed_paks[0] = pinch64_player::PakChoice::Controller;
        view.save_copy = Some(Ok(7));
        let mut progress = Progress {
            page: Page::Progress,
            ..Progress::default()
        };
        progress.receipt = copies::Receipt::Submitted;
        progress.reconcile(&view, false);
        assert_eq!(
            progress.project(&view).copy_result.folder.as_str(),
            "Pinch64-copy-7"
        );
        progress.select(Intent::Retroarch);
        progress.receipt =
            copies::Receipt::Rejected(view.revision.request, crate::CopyStatus::NoPicker);
        progress.reconcile(&view, false);
        assert_eq!(
            progress.project(&view).copy_result.status,
            crate::CopyStatus::NoPicker
        );
        assert!(progress.project(&view).copy_result.folder.is_empty());
        // The previous result is still in the service. This new chooser
        // returned no folder, so there is no new worker result.
        progress.select(Intent::Copy);
        progress.reconcile(&view, false);
        assert_eq!(
            progress.project(&view).copy_result,
            crate::CopyResult::default()
        );
    }

    #[test]
    fn approval_is_delayed_scoped_and_single_use() {
        let mut view = paused();
        let now = Instant::now();
        let after = now + Duration::from_millis(760);
        let mut progress = reviewing(&view, Question::End, now);
        let key = progress.serial;
        assert_eq!(progress.project(&view).key.as_str(), "9007199254740999");
        assert!(
            progress
                .review_action(&view, key, after - Duration::from_nanos(1))
                .is_none()
        );
        assert!(progress.review_action(&view, key - 1, after).is_none());
        for stale in ["request", "session", "timeline", "field"] {
            let mut changed = view.revision;
            match stale {
                "request" => changed.request += 1,
                "session" => changed.session += 1,
                "timeline" => changed.timeline += 1,
                _ => changed.field += 1,
            }
            std::mem::swap(&mut changed, &mut view.revision);
            assert!(
                progress.review_action(&view, key, after).is_none(),
                "{stale}"
            );
            view.revision = changed;
        }
        view.pending = Pending::Returning;
        assert!(progress.review_action(&view, key, after).is_none());
        view.pending = Pending::None;
        assert!(matches!(
            progress.review_action(&view, key, after),
            Some(Action::Return {
                discard_programming: true
            })
        ));
        assert!(progress.review_action(&view, key, after).is_none());
        assert_eq!(progress.focus, Intent::EndGame);
    }

    #[test]
    fn a_write_enables_undo_without_interrupting_cancel() {
        use crate::{AppWindow, app::menu::Menu};
        use pinch64_player::MenuCommand::{Activate, TogglePause};
        use slint::winit_030::winit::keyboard::ModifiersState;

        i_slint_backend_testing::init_no_event_loop();
        let ui = AppWindow::new().unwrap();
        let mut view = paused();
        for (wake, command) in [(false, Activate), (true, TogglePause)] {
            let mut menu = Menu::default();
            let mut progress = reviewing(&view, Question::Replace, Instant::now());
            progress.review.as_mut().unwrap().delay = Duration::MAX;
            view.undo_save = UndoSave::Nothing;
            menu.project(&ui, progress.project(&view), Some(&[]));
            menu.sample(true, true, ModifiersState::empty(), &mut vec![]);
            // The previous write finishes as this question becomes ready.
            view.undo_save = UndoSave::Undo;
            progress.reconcile(&view, false);
            progress.review.as_mut().unwrap().delay = Duration::ZERO;
            if wake {
                menu.project(&ui, progress.project(&view), None);
            }
            let mut batch = vec![command];
            menu.project(&ui, progress.project(&view), Some(&batch));
            menu.sample(true, true, ModifiersState::empty(), &mut batch);
            assert_eq!(batch, [command]);
            assert!(!ui.get_progress().ready);
            assert!(progress.back());
            assert!(progress.project(&view).undo_save);
        }
    }

    #[test]
    fn replacement_needs_the_same_slot_and_ability_to_undo() {
        let now = Instant::now();
        let ready = now + Duration::from_secs(1);
        for failed_write in [true, false] {
            let mut view = paused();
            let mut progress = reviewing(&view, Question::Replace, now);
            let key = progress.serial;
            if failed_write {
                view.slot_unkept = true;
            } else {
                view.state_slot += 1;
            }
            assert!(progress.review_action(&view, key, ready).is_none());
            progress.reconcile(&view, false);
            assert!(!progress.confirming());
            assert_eq!(progress.project(&view).focus, Intent::Capture);
        }
    }

    #[test]
    fn back_and_lost_preconditions_cannot_confirm() {
        let mut view = paused();
        let now = Instant::now();
        let after = now + Duration::from_secs(1);
        let mut progress = reviewing(&view, Question::Replace, now);
        let key = progress.serial;
        assert!(progress.back());
        assert_eq!(progress.page, Page::Progress);
        assert_eq!(progress.focus, Intent::Capture);
        assert!(progress.review_action(&view, key, after).is_none());
        assert!(progress.back());
        assert_eq!(progress.page, Page::Menu);
        assert_eq!(progress.focus, Intent::Progress);

        for question in [Question::Restart, Question::Replace, Question::End] {
            let mut review = reviewing(&view, question, now);
            review.reconcile(&view, true);
            assert!(review.review_action(&view, key, after).is_none());
            assert_eq!(review.page, Page::Menu);
        }
        view.save_blocked = true;
        assert!(!available(Question::Restart, &view));
        assert!(available(Question::Replace, &view));
        let mut review = reviewing(&view, Question::Replace, now);
        assert!(matches!(
            review.review_action(&view, key, after),
            Some(Action::CaptureState)
        ));
        view.has_state = false;
        assert!(!available(Question::Replace, &view));
        view.save_blocked = false;
        let mut review = reviewing(&view, Question::Restart, now);
        assert!(matches!(
            review.review_action(&view, key, after),
            Some(Action::Restart)
        ));
        view.phase = Phase::Interrupted;
        assert!(!available(Question::Restart, &view));
        assert!(available(Question::End, &view));
        view.save_programming = false;
        assert!(!available(Question::End, &view));
    }

    #[test]
    fn a_repair_asks_first_and_only_for_what_it_told_the_player() {
        let mut view = paused();
        assert_eq!(repair_question(&view), None);
        for (problem, question) in [
            (Unusable::Damaged, Question::PictureDamaged),
            (Unusable::Newer, Question::PictureNewer),
        ] {
            view.display_problem = Some(problem);
            let mut progress = Progress::default();
            assert!(progress.open_settings(&view, true, true, Intent::Picture));
            assert_eq!(progress.focus, Intent::PictureScope);
            assert_eq!(repair_question(&view), Some(question));

            let now = Instant::now();
            let after = now + Duration::from_millis(760);
            // Cancel changes nothing and returns to the row.
            let mut progress = reviewing(&view, question, now);
            progress.page = Page::Picture;
            let key = progress.serial;
            assert_eq!(progress.project(&view).question, question);
            assert!(progress.back());
            assert_eq!(
                (progress.page, progress.focus),
                (Page::Picture, Intent::PictureScope)
            );
            assert!(!progress.repair(&view, key, after));

            let mut progress = reviewing(&view, question, now);
            assert!(progress.review_action(&view, key, after).is_none());
            assert!(!progress.repair(&view, key, now), "too soon");
            assert!(!progress.repair(&view, key - 1, after), "an older press");
            view.display_problem = None;
            assert!(!progress.repair(&view, key, after));
            view.display_problem = Some(problem);
            assert!(progress.repair(&view, key, after));
            assert!(!progress.repair(&view, key, after), "only once");
            assert_eq!(progress.focus, Intent::PictureScope);
        }
        view.display_problem = Some(Unusable::Unread);
        assert_eq!(repair_question(&view), None);
        view.display_problem = Some(Unusable::Damaged);
        view.phase = Phase::Interrupted;
        assert_eq!(repair_question(&view), None);
    }

    #[test]
    fn ending_without_the_point_to_continue_from_asks_first() {
        let now = Instant::now();
        let after = now + Duration::from_millis(760);
        for (question, stays) in [
            (Question::EndUnkept, Intent::EndGame),
            (Question::CloseUnkept, Intent::Resume),
        ] {
            let mut view = paused();
            view.save_programming = false;
            assert!(!Progress::default().ask(question, &view), "nothing failed");
            view.unkept_ends = 1;
            let mut progress = reviewing(&view, question, now);
            let key = progress.serial;
            assert_eq!(progress.project(&view).question, question);
            assert!(progress.review_action(&view, key, now).is_none(), "early");
            assert!(matches!(
                progress.review_action(&view, key, after),
                Some(Action::End { lose_place: true })
            ));
            // Cancel stays in the game.
            let mut progress = reviewing(&view, question, now);
            let key = progress.serial;
            assert!(progress.back());
            assert_eq!(progress.focus, stays);
            assert!(progress.review_action(&view, key, after).is_none());
            // A save problem comes first.
            view.save_blocked = true;
            assert!(!available(question, &view));
        }
    }

    #[test]
    fn deleting_picture_settings_asks_first() {
        let now = Instant::now();
        let after = now + Duration::from_millis(760);
        let question = Question::PictureDelete;
        let mut view = paused();
        assert!(!Progress::default().ask(question, &view), "none to delete");
        for (own, kept) in [(Some(true), false), (Some(false), true)] {
            view.own_display = own;
            view.own_display_kept = kept;
            // Cancel changes nothing and returns to the row.
            let mut progress = reviewing(&view, question, now);
            progress.page = Page::Picture;
            let key = progress.serial;
            assert_eq!(progress.project(&view).question, question);
            assert!(progress.back());
            assert_eq!(
                (progress.page, progress.focus),
                (Page::Picture, Intent::PictureDelete)
            );
            assert!(!progress.delete_picture(&view, key, after));

            let mut progress = reviewing(&view, question, now);
            assert!(progress.review_action(&view, key, after).is_none());
            assert!(!progress.repair(&view, key, after));
            assert!(!progress.delete_picture(&view, key, now), "too soon");
            assert!(!progress.delete_picture(&view, key - 1, after));
            assert!(progress.delete_picture(&view, key, after));
            assert!(!progress.delete_picture(&view, key, after), "only once");
            // Its own row goes away.
            assert_eq!(progress.focus, Intent::PictureScope);
        }
        view.phase = Phase::Interrupted;
        assert!(!available(question, &view));
    }
}
