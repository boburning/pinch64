// SPDX-License-Identifier: GPL-3.0-or-later

//! The service compares both files and checks them again on approval.
//! Keep the dialog bound to that request. Retire both paths on dismissal.

use std::{
    path::{Path, PathBuf},
    time::Instant,
};

use pinch64_player::{Action, Observation, Pending, Phase, Problem, Recovery};
use slint::{ComponentHandle, SharedString};

use super::{Desktop, Launch};
use crate::{
    AppWindow, PlayerMessages, RecoveryMedia as Media, RecoveryStatus as Status, RecoveryView,
};

struct Review {
    request: u64,
    ready: Option<Instant>,
}

impl Review {
    fn armed(&self, request: u64, now: Instant) -> bool {
        self.request == request && self.ready.is_some_and(|ready| now >= ready)
    }
}

pub(super) struct Import {
    media: Media,
    review: Option<Review>,
    finished: Option<u64>,
    number: i32,
    title: SharedString,
}

// Preserve ordinary native paths. Show escaped bytes for names that could
// otherwise collapse to the same text or break up the labels on the dialog.
pub(super) fn display(path: &Path) -> SharedString {
    fn needs_escape(ch: char) -> bool {
        ch.is_control()
            || matches!(
                ch,
                '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
            )
    }

    match path.to_str() {
        Some(s) if !s.chars().any(needs_escape) => s.into(),
        _ => format!("{path:?}").into(),
    }
}

impl Import {
    fn new(media: Media) -> Self {
        Self {
            media,
            review: None,
            finished: None,
            number: 0,
            title: SharedString::default(),
        }
    }

    pub(super) fn observe(&mut self, view: &Observation, closing: &mut bool) -> bool {
        let request = view.revision.request;
        if let Some(finished) = self.finished {
            return request == finished;
        }
        if view.pending != Pending::ConfirmingRecovery {
            self.review = None;
        }
        if view.pending == Pending::None {
            // A close request can race the last cancellable instant. Don't
            // hide a storage failure, changed input or uncertain replacement.
            if view.problem != Problem::None
                || !matches!(view.recovery, Recovery::Imported | Recovery::None)
            {
                *closing = false;
            }
            self.finished = Some(request);
            return view.recovery != Recovery::None;
        }
        if view.pending == Pending::ConfirmingRecovery
            && self
                .review
                .as_ref()
                .is_none_or(|old| old.request != request)
        {
            self.review = Some(Review {
                request,
                ready: super::confirmation_delay()
                    .and_then(|delay| Instant::now().checked_add(delay)),
            });
            if self.media == Media::Card
                && let Some(name) = view
                    .recovery_paths
                    .as_ref()
                    .and_then(|paths| paths.destination.file_name())
            {
                self.number = name
                    .to_str()
                    .and_then(|s| s.strip_prefix("controller-"))
                    .and_then(|s| s.strip_suffix(".mpk"))
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
                self.title = pinch64_player::game_card_title(Path::new(name))
                    .unwrap_or_default()
                    .into();
            }
        }
        true
    }

    pub(super) fn project(&self, view: &Observation) -> RecoveryView {
        let mut dialog = RecoveryView {
            media: self.media,
            importing: view.pending == Pending::Choosing && view.recovery == Recovery::Selecting,
            number: self.number,
            title: self.title.clone(),
            ..Default::default()
        };
        if let Some(review) = &self.review {
            dialog.key = review.request.to_string().into();
            dialog.missing = view.recovery == Recovery::MissingCard;
            dialog.incomplete = view.recovery == Recovery::Incomplete;
            if let Some(paths) = &view.recovery_paths {
                dialog.source = display(&paths.source);
                dialog.destination = display(&paths.destination);
                dialog.armed = review.armed(view.revision.request, Instant::now());
            }
        } else if view.pending == Pending::Recovering {
            dialog.status = Status::Working;
        } else if self.finished == Some(view.revision.request) {
            dialog.status = match view.recovery {
                Recovery::Imported => Status::Imported,
                Recovery::Invalid => Status::Invalid,
                Recovery::Occupied => Status::Occupied,
                Recovery::Storage => Status::Storage,
                Recovery::Unconfirmed => Status::Unconfirmed,
                Recovery::InUse => Status::InUse,
                Recovery::Changed => Status::Changed,
                _ => Status::Idle,
            };
        }
        dialog
    }
}

impl Desktop {
    /// Import a cartridge save for a game, or for what a patch makes of it.
    pub(super) fn import_save(
        &mut self,
        ui: &AppWindow,
        source: PathBuf,
        game: PathBuf,
        patch: Option<PathBuf>,
    ) {
        let media = if pinch64_player::foreign_profile(&source).is_some() {
            Media::Foreign
        } else {
            Media::Cartridge
        };
        let file = |path: &Path| display(Path::new(path.file_name().unwrap_or_default()));
        let name = ui.global::<PlayerMessages>().invoke_game_name(
            file(&game),
            patch.as_deref().map(file).unwrap_or_default(),
            SharedString::default(),
        );
        let accepted = self
            .player
            .import_save(source, game, patch, self.profile.clone());
        if accepted {
            self.recents.opening(None);
            ui.set_game_name(name);
        }
        self.recovering(ui, Launch::Import, media, accepted);
    }

    pub(super) fn restore_card(&mut self, ui: &AppWindow, source: PathBuf) {
        let accepted = self.player.request(Action::RecoverCard {
            profile: self.profile.clone(),
            source,
        });
        self.recovering(ui, Launch::Restore, Media::Card, accepted);
    }

    fn recovering(&mut self, ui: &AppWindow, mode: Launch, media: Media, accepted: bool) {
        if accepted {
            self.recovery = Some(Import::new(media));
            self.setup.launched(mode);
            self.ensure_timer(ui);
        } else {
            self.message = ui.global::<PlayerMessages>().get_recovery_failed();
        }
        self.observe(ui, false);
    }

    pub(super) fn review_recovery(&mut self, ui: &AppWindow, key: SharedString, replace: bool) {
        let Ok(request) = key.parse::<u64>() else {
            return;
        };
        if self.closing
            || self.picking
            || self.view.phase != Phase::Home
            || self.view.pending != Pending::ConfirmingRecovery
            || self.view.revision.request != request
        {
            return;
        }
        let command = if replace {
            let Some(review) = self
                .recovery
                .as_ref()
                .and_then(|state| state.review.as_ref())
            else {
                return;
            };
            if !review.armed(request, Instant::now())
                || self.view.recovery_paths.is_none()
                || !ui.get_recovery().armed
            {
                return;
            }
            Action::ConfirmRecovery { request }
        } else {
            Action::CancelChoice { request }
        };
        if self.player.request(command) {
            self.menu.invalidate();
        }
        self.observe(ui, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_each_path_on_one_line_without_direction_overrides() {
        let name = "Récupération/ゲーム/backup.raw";
        assert_eq!(display(Path::new(name)), name);
        for separator in [
            '\n', '\u{061c}', '\u{200f}', '\u{2028}', '\u{2029}', '\u{202e}', '\u{2067}',
        ] {
            let name = format!("folder{separator}other/backup.raw");
            let shown = display(Path::new(&name));
            assert!(!shown.contains(separator));
            assert!(shown.contains(&separator.escape_debug().to_string()));
            assert!(shown.contains("other/backup.raw"));
        }
    }

    #[test]
    fn arm_only_the_reviewed_request_after_the_full_delay() {
        let ready = Instant::now();
        let review = Review {
            request: 71,
            ready: Some(ready),
        };
        assert!(!review.armed(71, ready - std::time::Duration::from_nanos(1)));
        assert!(!review.armed(72, ready));
        assert!(review.armed(71, ready));
        assert!(
            !Review {
                request: 71,
                ready: None
            }
            .armed(71, ready)
        );
    }

    #[cfg(slint_inspection)]
    #[test]
    fn real_import_and_failed_open_return_to_a_visible_home_action() {
        use super::super::{launch::GameOpen, setup::folder::tests::connect};
        use crate::{Intent, SetupPage, guest};
        use i_slint_backend_testing::{ElementHandle, TestingBackend, TestingBackendOptions};
        use pinch64_player::{MenuCommand, Recovery};
        use sha2::{Digest, Sha256};
        use slint::{
            ComponentHandle, LogicalSize,
            platform::{Key, WindowEvent},
        };
        use std::{cell::RefCell, fs, rc::Rc, thread, time::Duration};

        slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        })))
        .unwrap();
        let folder = tempfile::tempdir().unwrap();
        let profile = folder.path().join("profile");
        let game = folder.path().join("game.z64");
        let image = guest::rom(vec![0x1000_ffff, 0]);
        let digest: String = Sha256::digest(&image)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        fs::write(&game, image).unwrap();
        let source = folder.path().join("copy.sra");
        let bytes = vec![0xa5; 32 * 1024];
        fs::write(&source, &bytes).unwrap();
        let saved = profile.join("saves").join(format!("{digest}.sav"));
        let (ui, app) = connect(&profile, false, None);
        ui.window().set_size(LogicalSize::new(420., 400.));
        ui.set_text_size(28.);
        let commands = Rc::new(RefCell::new(Vec::new()));
        let seen = commands.clone();
        let state = Rc::downgrade(&app);
        let window = ui.as_weak();
        // Observe the real Home command without opening a native picker
        // in the semantic/software test backend. Other requests are real.
        ui.on_request(move |intent| {
            if intent == Intent::OpenGame {
                seen.borrow_mut().push(intent);
            } else if let (Some(app), Some(ui)) = (state.upgrade(), window.upgrade()) {
                app.borrow_mut().request(&ui, intent);
            }
        });
        let draw = || {
            ui.window().take_snapshot().unwrap();
        };
        let check = |description: &str| {
            draw();
            let list = ElementHandle::find_by_element_id(&ui, "AppWindow::home")
                .next()
                .unwrap();
            let row = ElementHandle::find_by_accessible_label(&ui, "Open game")
                .find(|e| e.accessible_enabled() == Some(true))
                .unwrap();
            let y = row.absolute_position().y - list.absolute_position().y;
            assert!(
                y >= -1. && y + row.size().height <= list.size().height + 1.,
                "Open game at {y} in {:?}",
                list.size()
            );
            assert_eq!(row.accessible_description().as_deref(), Some(description));
            for event in [
                WindowEvent::KeyPressed {
                    text: Key::Return.into(),
                },
                WindowEvent::KeyReleased {
                    text: Key::Return.into(),
                },
            ] {
                ui.window().dispatch_event(event);
            }
            assert_eq!(commands.take(), [Intent::OpenGame]);
            super::super::menu::navigate(
                &ui,
                Phase::Home,
                Pending::None,
                vec![MenuCommand::Activate],
            );
            assert_eq!(commands.take(), [Intent::OpenGame]);
        };
        let settle = |done: &dyn Fn(&Desktop) -> bool| {
            let started = Instant::now();
            loop {
                app.borrow_mut().observe(&ui, false);
                draw();
                if done(&app.borrow()) {
                    break;
                }
                assert!(
                    started.elapsed() < Duration::from_secs(10),
                    "worker did not settle: {:?}",
                    app.borrow().view.pending
                );
                thread::sleep(Duration::from_millis(5));
            }
        };
        check(crate::surface_tests::OPEN_GAME_DESCRIPTION);
        ui.invoke_request(Intent::Setup);
        assert_eq!(ui.get_setup().page, SetupPage::Overview);
        // Supply the selected source and matching cartridge at the actual
        // picker-to-player boundary; run the real worker and projection.
        app.borrow_mut()
            .import_save(&ui, source.clone(), game.clone(), None);
        settle(&|app| app.idle() && app.view.recovery == Recovery::Imported);
        assert_eq!(fs::read(&saved).unwrap(), bytes);
        assert_eq!(fs::read(&source).unwrap(), bytes);
        check("Cartridge save imported. Open the game to continue. Controller Paks are separate.");
        assert!(app.borrow_mut().open(
            &ui,
            folder.path().join("missing.z64"),
            None,
            GameOpen::Listed
        ));
        settle(&|app| app.idle() && app.view.problem == Problem::ReadGame);
        check(ui.global::<PlayerMessages>().get_read_game().as_str());
        assert_eq!(fs::read(&saved).unwrap(), bytes);
        assert_eq!(fs::read(&source).unwrap(), bytes);
        ui.hide().unwrap();
        Desktop::finish(app).unwrap();
    }

    #[test]
    fn a_close_waiting_for_recovery_must_leave_failures_visible_once() {
        let profile = tempfile::tempdir().unwrap();
        let (mut player, _) = pinch64_player::Player::connect(profile.path(), || {}).unwrap();
        let mut view = player.observe(false);
        for result in [
            Recovery::Storage,
            Recovery::Unconfirmed,
            Recovery::InUse,
            Recovery::Changed,
            Recovery::Invalid,
            Recovery::Occupied,
            Recovery::None,
            Recovery::Imported,
        ] {
            let mut work = Import::new(Media::Card);
            let mut closing = true;
            view.pending = Pending::Recovering;
            view.recovery = Recovery::Selecting;
            assert!(work.observe(&view, &mut closing));
            assert!(closing);
            view.pending = Pending::None;
            view.recovery = result;
            assert_eq!(work.observe(&view, &mut closing), result != Recovery::None);
            assert_eq!(
                closing,
                matches!(result, Recovery::None | Recovery::Imported)
            );
            if result != Recovery::None {
                closing = true;
                assert!(work.observe(&view, &mut closing));
                assert!(closing);
                view.revision.request += 1;
                assert!(!work.observe(&view, &mut closing));
            }
        }
        player.finish().unwrap();
    }
}
