// SPDX-License-Identifier: GPL-3.0-or-later

//! Home's row that asks for a newer release.

use std::time::Duration;

use super::question::{self, Question};
use crate::updates::{self, Found};
use crate::{AppWindow, UpdateStep, UpdateView};

/// The answer to the last request.
#[derive(Default)]
pub(super) struct Updates {
    asked: Question<Option<Found>>,
    view: UpdateView,
}

impl Updates {
    pub(super) fn ask(&mut self, wake: impl Fn() + Send + 'static) {
        self.ask_with(question::least(), wake, || {
            let program = std::env::current_exe().ok();
            updates::check(program.as_deref().and_then(updates::commit).as_deref())
        });
    }

    fn ask_with(
        &mut self,
        least: Duration,
        wake: impl Fn() + Send + 'static,
        check: impl FnOnce() -> Option<Found> + Send + 'static,
    ) {
        if self.asked.ask(least, wake, check) {
            self.view = UpdateView {
                step: UpdateStep::Asking,
                ..UpdateView::default()
            };
        }
    }

    pub(super) fn observe(&mut self) {
        if let Some(answer) = self.asked.answer() {
            self.view = view(answer.flatten());
        }
    }

    pub(super) fn project(&self, ui: &AppWindow) {
        if ui.get_updates() != self.view {
            ui.set_updates(self.view.clone());
        }
    }
}

fn view(found: Option<Found>) -> UpdateView {
    let Some(Found { newest, own }) = found else {
        return UpdateView {
            step: UpdateStep::Failed,
            ..UpdateView::default()
        };
    };
    let step = match own {
        None => UpdateStep::Unpublished,
        Some(own) if own < newest => UpdateStep::Newer,
        // A tag comes just before its release.
        Some(_) => UpdateStep::Newest,
    };
    let current = step == UpdateStep::Newest;
    UpdateView {
        step,
        newest: own.filter(|_| current).unwrap_or(newest).name().into(),
        own: own.map(|own| own.name()).unwrap_or_default().into(),
        page: if current {
            String::new()
        } else {
            newest.page()
        }
        .into(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Instant;

    use super::*;

    fn found(newest: &str, own: Option<&str>) -> Option<Found> {
        let named = |name: &str| updates::Release::from_tag(name).unwrap();
        Some(Found {
            newest: named(newest),
            own: own.map(named),
        })
    }

    #[test]
    fn each_answer_names_the_right_release() {
        const NEW: &str = "v0.1.0-preview.15";
        const PAGE: &str = "https://github.com/boburning/pinch64/releases/tag/v0.1.0-preview.15";
        for (found, step, newest, page) in [
            (
                found(NEW, Some("v0.1.0-preview.14")),
                UpdateStep::Newer,
                "0.1.0-preview.15",
                PAGE,
            ),
            (
                found(NEW, Some(NEW)),
                UpdateStep::Newest,
                "0.1.0-preview.15",
                "",
            ),
            // Its own release isn't listed yet.
            (
                found(NEW, Some("v0.1.0-preview.16")),
                UpdateStep::Newest,
                "0.1.0-preview.16",
                "",
            ),
            (
                found(NEW, None),
                UpdateStep::Unpublished,
                "0.1.0-preview.15",
                PAGE,
            ),
            (None, UpdateStep::Failed, "", ""),
        ] {
            let view = view(found);
            assert_eq!(view.step, step);
            assert_eq!((view.newest.as_str(), view.page.as_str()), (newest, page));
        }
    }

    #[test]
    fn one_question_at_a_time_and_no_answer_within_a_double_click() {
        let mut updates = Updates::default();
        let (wake, woken) = mpsc::channel();
        let least = Duration::from_millis(300);
        let begun = Instant::now();
        updates.ask_with(least, move || wake.send(()).unwrap(), || None);
        updates.ask_with(least, || (), || unreachable!("asked twice"));
        updates.observe();
        assert_eq!(updates.view.step, UpdateStep::Asking);
        woken.recv().unwrap();
        assert!(begun.elapsed() >= least);
        updates.observe();
        assert_eq!(updates.view.step, UpdateStep::Failed);
        // It can be asked again, also after a check that broke, which wakes
        // the window too.
        let (wake, woken) = mpsc::channel();
        let woke = move || wake.send(()).unwrap();
        updates.ask_with(Duration::ZERO, woke, || panic!("a broken check"));
        assert_eq!(updates.view.step, UpdateStep::Asking);
        woken.recv().unwrap();
        updates.observe();
        assert_eq!(updates.view.step, UpdateStep::Failed);
    }
}
