// SPDX-License-Identifier: GPL-3.0-or-later

//! Home's row that lists this player for N64 files in the file manager.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use super::question::{self, Question};
use crate::open_with::{Done, Failure, Listed, Registration};
use crate::{AppWindow, OpenWithState, OpenWithStep, OpenWithView};

#[derive(Default)]
pub(super) struct OpenWith {
    registration: Option<Arc<Registration>>,
    asked: Question<(Result<Done, Failure>, Listed)>,
    /// What the row goes by. Another window can have changed it since.
    listed: Listed,
    view: OpenWithView,
}

impl OpenWith {
    pub(super) fn new(profile: &Path, portable: bool) -> Self {
        let registration = Registration::new(profile, portable).map(Arc::new);
        let listed = registration.as_deref().map(Registration::listed);
        let listed = listed.unwrap_or_default();
        let view = registration
            .as_deref()
            .map_or_else(OpenWithView::default, |it| OpenWithView {
                state: state(listed),
                step: OpenWithStep::Idle,
                folder: super::recovery::display(it.folder()),
            });
        Self {
            registration,
            asked: Question::default(),
            listed,
            view,
        }
    }

    /// Do what the row offers now.
    pub(super) fn change(&mut self, wake: impl Fn() + Send + 'static) {
        let Some(registration) = self.registration.clone() else {
            return;
        };
        let seen = self.listed;
        self.change_with(question::least(), wake, move || registration.change(seen));
    }

    fn change_with(
        &mut self,
        least: Duration,
        wake: impl Fn() + Send + 'static,
        work: impl FnOnce() -> (Result<Done, Failure>, Listed) + Send + 'static,
    ) {
        if self.asked.ask(least, wake, work) {
            self.view.step = OpenWithStep::Working;
        }
    }

    pub(super) fn observe(&mut self) {
        let Some(answer) = self.asked.answer() else {
            return;
        };
        let (done, listed) = answer.unwrap_or_else(|| {
            let listed = self.registration.as_deref().map(Registration::listed);
            (Err(Failure::Storage), listed.unwrap_or_default())
        });
        self.listed = listed;
        self.view.state = state(listed);
        self.view.step = match done {
            Ok(Done::Opens) => OpenWithStep::Opens,
            // Windows lets the person choose again when an application is new.
            Ok(Done::Offered) if cfg!(windows) => OpenWithStep::OfferedAnew,
            Ok(Done::Offered) => OpenWithStep::Offered,
            Ok(Done::Unchosen) => OpenWithStep::Unchosen,
            Ok(Done::Removed) => OpenWithStep::Removed,
            Err(Failure::Tools) => OpenWithStep::NoTools,
            Err(Failure::Default) => OpenWithStep::DefaultNotKept,
            Err(Failure::Refused) => OpenWithStep::Refused,
            Err(Failure::Changed) => OpenWithStep::Changed,
            Err(Failure::Storage) => OpenWithStep::Failed,
        };
    }

    pub(super) fn project(&self, ui: &AppWindow) {
        if ui.get_open_with() != self.view {
            ui.set_open_with(self.view.clone());
        }
    }
}

fn state(listed: Listed) -> OpenWithState {
    match listed {
        Listed::Nowhere => OpenWithState::Nowhere,
        Listed::This => OpenWithState::This,
        Listed::Other => OpenWithState::Other,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn the_row_follows_each_answer_and_ignores_a_second_press() {
        let mut row = OpenWith::default();
        for (answer, step, state) in [
            (
                (Ok(Done::Opens), Listed::This),
                OpenWithStep::Opens,
                OpenWithState::This,
            ),
            (
                (Ok(Done::Offered), Listed::This),
                if cfg!(windows) {
                    OpenWithStep::OfferedAnew
                } else {
                    OpenWithStep::Offered
                },
                OpenWithState::This,
            ),
            (
                (Ok(Done::Unchosen), Listed::This),
                OpenWithStep::Unchosen,
                OpenWithState::This,
            ),
            (
                (Ok(Done::Removed), Listed::Nowhere),
                OpenWithStep::Removed,
                OpenWithState::Nowhere,
            ),
            (
                (Err(Failure::Tools), Listed::Nowhere),
                OpenWithStep::NoTools,
                OpenWithState::Nowhere,
            ),
            (
                (Err(Failure::Default), Listed::Nowhere),
                OpenWithStep::DefaultNotKept,
                OpenWithState::Nowhere,
            ),
            (
                (Err(Failure::Refused), Listed::Nowhere),
                OpenWithStep::Refused,
                OpenWithState::Nowhere,
            ),
            (
                (Err(Failure::Changed), Listed::Other),
                OpenWithStep::Changed,
                OpenWithState::Other,
            ),
            (
                (Err(Failure::Storage), Listed::Other),
                OpenWithStep::Failed,
                OpenWithState::Other,
            ),
        ] {
            let (wake, woken) = mpsc::channel();
            let woke = move || wake.send(()).unwrap();
            row.change_with(Duration::from_millis(50), woke, move || answer);
            row.change_with(Duration::ZERO, || (), || unreachable!("pressed twice"));
            row.observe();
            assert_eq!(row.view.step, OpenWithStep::Working);
            woken.recv().unwrap();
            row.observe();
            assert_eq!((row.view.step, row.view.state), (step, state));
            assert_eq!(row.listed, answer.1);
        }
        // An answer that never comes.
        let (wake, woken) = mpsc::channel();
        let woke = move || wake.send(()).unwrap();
        row.change_with(Duration::ZERO, woke, || panic!("broken"));
        woken.recv().unwrap();
        row.observe();
        assert_eq!(row.view.step, OpenWithStep::Failed);
        // Where the system has nothing to offer, there is no work to do.
        row.view.step = OpenWithStep::Idle;
        row.change(|| ());
        assert_eq!(row.view.step, OpenWithStep::Idle);
    }
}
