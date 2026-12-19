// SPDX-License-Identifier: GPL-3.0-or-later

use std::time::{Duration, Instant};

use pinch64_player::{Action, Observation, Pending, Phase, Revision, StateResult};

use crate::{Intent, PointStatus, ProgressView, Question};

/// Local navigation never owns the guest, its temporary state or the outcome
/// of an operation. A confirmation applies only to the observed paused point.
pub(super) struct Progress {
    pub open: bool,
    pub focus: Intent,
    serial: u64,
    review: Option<Review>,
}

impl Default for Progress {
    fn default() -> Self {
        Self {
            open: false,
            focus: Intent::Resume,
            serial: 0,
            review: None,
        }
    }
}

struct Review {
    question: Question,
    revision: Revision,
    issued: Instant,
    delay: Duration,
}

impl Review {
    fn ready(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.issued) >= self.delay
    }
}

fn available(question: Question, view: &Observation) -> bool {
    view.pending == Pending::None
        && match question {
            Question::None => false,
            Question::Replace => view.phase == Phase::Paused && view.has_state,
            Question::Restart => view.phase == Phase::Paused && !view.save_blocked,
            Question::End => {
                matches!(view.phase, Phase::Paused | Phase::Interrupted) && view.save_programming
            }
        }
}

impl Progress {
    pub fn confirming(&self) -> bool {
        self.review.is_some()
    }

    pub fn ask(&mut self, question: Question, view: &Observation) -> bool {
        if self.confirming() || !available(question, view) {
            return false;
        }
        // Read the already active backend's interval when opening the
        // confirmation. Its exact-version API is confined to this call.
        let Ok(interval) = i_slint_backend_selector::with_platform(|p| Ok(p.click_interval()))
        else {
            return false;
        };
        self.serial += 1;
        self.review = Some(Review {
            question,
            revision: view.revision,
            issued: Instant::now(),
            delay: interval.max(Duration::from_millis(500)),
        });
        true
    }

    pub fn back(&mut self) -> bool {
        if let Some(review) = self.review.take() {
            self.focus = match review.question {
                Question::End => Intent::EndGame,
                Question::Replace => Intent::Capture,
                Question::Restart => Intent::Restart,
                Question::None => unreachable!(),
            };
        } else if self.open {
            self.open = false;
            self.focus = Intent::Progress;
        } else {
            return false;
        }
        true
    }

    pub fn review_action(&mut self, view: &Observation, key: u64, now: Instant) -> Option<Action> {
        let review = self.review.as_ref()?;
        if key != self.serial
            || review.revision != view.revision
            || !available(review.question, view)
            || !review.ready(now)
        {
            return None;
        }
        let action = match review.question {
            Question::End => Action::Return {
                discard_programming: true,
            },
            Question::Replace => Action::CaptureState,
            Question::Restart => Action::Restart,
            Question::None => return None,
        };
        self.back();
        Some(action)
    }

    pub fn reconcile(&mut self, view: &Observation, closing: bool) {
        if closing || !matches!(view.phase, Phase::Paused | Phase::Interrupted) {
            // Retain the serial across cancellation, End and a new game.
            self.open = false;
            self.focus = Intent::Resume;
            self.review = None;
        } else if self
            .review
            .as_ref()
            .is_some_and(|r| r.revision != view.revision || !available(r.question, view))
        {
            self.back();
        }
    }

    pub fn project(&self, view: &Observation) -> ProgressView {
        let review = self.review.as_ref();
        let focus = match self.focus {
            Intent::Resume
                if view.phase == Phase::Interrupted
                    || view.card_risk != pinch64_player::CardRisk::None =>
            {
                Intent::Progress
            }
            Intent::Restart if view.phase != Phase::Paused || view.save_blocked => Intent::Back,
            Intent::Capture if view.phase != Phase::Paused => Intent::Back,
            Intent::Load
                if (view.phase != Phase::Paused || !view.has_state)
                    && view.state_result != StateResult::RecoverRenderer =>
            {
                Intent::Back
            }
            other => other,
        };
        ProgressView {
            showing: self.open,
            focus,
            has_state: view.has_state,
            programming: view.save_programming,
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
                    StateResult::Captured => PointStatus::Captured,
                    StateResult::Loaded => PointStatus::Loaded,
                    StateResult::CaptureUnavailable => PointStatus::Unavailable,
                    StateResult::SavePending => PointStatus::SavePending,
                    StateResult::ProtectProgress => PointStatus::ProtectProgress,
                    StateResult::LoadFailed => PointStatus::Failed,
                    StateResult::RecoverRenderer => PointStatus::Recover,
                    StateResult::Recovered => PointStatus::Recovered,
                    StateResult::ProtectControllerPak => PointStatus::ProtectPak,
                    StateResult::DifferentPaks => PointStatus::DifferentPaks,
                    StateResult::Restarted => PointStatus::Restarted,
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
    fn restart_refusal_and_interruption_leave_distinct_actions() {
        let mut view = paused();
        let progress = Progress {
            open: true,
            focus: Intent::Restart,
            ..Progress::default()
        };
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

    fn reviewing(view: &Observation, question: Question, at: Instant) -> Progress {
        Progress {
            open: question != Question::End,
            serial: (1 << 53) + 7,
            review: Some(Review {
                question,
                revision: view.revision,
                issued: at,
                delay: Duration::from_millis(760),
            }),
            ..Progress::default()
        }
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
    fn back_and_lost_preconditions_cannot_confirm() {
        let mut view = paused();
        let now = Instant::now();
        let after = now + Duration::from_secs(1);
        let mut progress = reviewing(&view, Question::Replace, now);
        let key = progress.serial;
        assert!(progress.back());
        assert!(progress.open);
        assert_eq!(progress.focus, Intent::Capture);
        assert!(progress.review_action(&view, key, after).is_none());
        assert!(progress.back());
        assert!(!progress.open);
        assert_eq!(progress.focus, Intent::Progress);

        for question in [Question::Restart, Question::Replace, Question::End] {
            let mut review = reviewing(&view, question, now);
            review.reconcile(&view, true);
            assert!(review.review_action(&view, key, after).is_none());
            assert!(!review.open);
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
}
