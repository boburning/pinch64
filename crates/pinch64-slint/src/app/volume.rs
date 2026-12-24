// SPDX-License-Identifier: GPL-3.0-or-later

//! The volume keys and the pause menu's row. A change is heard at once. The
//! level is saved a moment after the last change, and never during play, so
//! no disk holds up the picture.

use std::time::{Duration, Instant};

use pinch64_player::{Phase, WriteStateError};
use slint::{ComponentHandle, SharedString};

use crate::{AppWindow, Intent, PlayerMessages};

/// Holding a key changes the level many times. Keys closer together than
/// this are one change, said and saved once.
const SETTLED: Duration = Duration::from_millis(500);
/// Another window may be saving, or the disk may be back.
const RETRY: Duration = Duration::from_secs(5);

/// What is left to do after a key or the row changed the volume.
#[derive(Default)]
pub(super) struct Change {
    save_at: Option<Instant>,
    last_key: Option<Instant>,
    /// The last key came too soon to say its result then.
    untold: bool,
    /// For the pause menu and Home, where everything else matters more.
    note: SharedString,
}

impl Change {
    pub(super) fn note(&self) -> SharedString {
        self.note.clone()
    }

    pub(super) fn clear_note(&mut self) {
        self.note = SharedString::default();
    }
}

impl super::Desktop {
    pub(super) fn change_volume(&mut self, ui: &AppWindow, intent: Intent) -> bool {
        if !matches!(self.view.phase, Phase::Playing | Phase::Paused) {
            return false;
        }
        let before = self.player.volume();
        let next = match intent {
            Intent::Mute => before.toggle_mute(),
            Intent::Quieter => before.quieter(),
            Intent::Louder => before.louder(),
            _ => before.next(),
        };
        self.player.set_volume(next);
        let now = Instant::now();
        if next.level() != before.level() {
            self.volume.save_at = Some(now + SETTLED);
        }
        // The row itself reads the new level.
        if intent != Intent::Volume {
            let text = self.volume_text(ui);
            if self.view.phase == Phase::Playing || self.view.room.is_some() {
                self.show_notice(text.clone());
            } else {
                self.volume.note = text.clone();
            }
            let last = self.volume.last_key.replace(now);
            self.volume.untold = last.is_some_and(|last| now < last + SETTLED);
            if !self.volume.untold {
                self.say(text);
            }
        }
        true
    }

    fn volume_text(&self, ui: &AppWindow) -> SharedString {
        let volume = self.player.volume();
        ui.global::<PlayerMessages>()
            .invoke_volume(volume.level().into(), volume.muted())
    }

    /// Say and save a change once no other followed for a moment.
    pub(super) fn settle_volume(&mut self, ui: &AppWindow, now: Instant) {
        if self.volume.untold
            && self
                .volume
                .last_key
                .is_some_and(|last| now >= last + SETTLED)
        {
            self.volume.untold = false;
            if matches!(self.view.phase, Phase::Playing | Phase::Paused) {
                self.say(self.volume_text(ui));
            }
        }
        let Some(due) = self.volume.save_at else {
            return;
        };
        // Home doesn't wait, because the player may close.
        let home = self.view.phase == Phase::Home;
        // A quick load pauses for a moment, which is still play.
        if self.view.phase == Phase::Playing || self.quick.is_some() || (!home && now < due) {
            return;
        }
        let failed = matches!(
            self.player.volume().save(&self.profile),
            Err(WriteStateError::BeforeReplacement(_))
        );
        self.volume.save_at = (failed && !home).then(|| now + RETRY);
        let text = ui.global::<PlayerMessages>().get_volume_not_saved();
        if failed {
            self.volume.note = text;
        } else if self.volume.note == text {
            self.volume.clear_note();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Desktop;
    use pinch64_player::Problem;

    #[test]
    fn the_level_is_heard_at_once_and_said_and_saved_after_the_last_change() {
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
        let app = Desktop::connect(&ui, startup).unwrap();
        let file = root.path().join("volume.bin");
        {
            let desktop = &mut *app.borrow_mut();
            let status = |desktop: &mut Desktop| {
                desktop.project(&ui);
                ui.get_screen().status.to_string()
            };
            assert!(!desktop.change_volume(&ui, Intent::Quieter), "on Home");

            desktop.view.phase = Phase::Playing;
            for (intent, level, muted, told) in [
                (Intent::Louder, 100, false, "Volume 100%"),
                (Intent::Quieter, 90, false, "Volume 90%"),
                (Intent::Mute, 90, true, "Muted"),
                (Intent::Mute, 90, false, "Volume 90%"),
                (Intent::Volume, 80, false, ""),
            ] {
                desktop.told.0 = SharedString::default();
                desktop.volume.last_key = None;
                assert!(desktop.change_volume(&ui, intent));
                let volume = desktop.player.volume();
                assert_eq!((volume.level(), volume.muted()), (level, muted));
                assert_eq!(desktop.told.0, told);
            }
            // A held key shows every step and says the first and the last.
            desktop.volume.last_key = None;
            for (shown, said) in [("70%", "70%"), ("60%", "70%"), ("50%", "70%")] {
                desktop.change_volume(&ui, Intent::Quieter);
                assert_eq!(desktop.notice(), format!("Volume {shown}"));
                assert_eq!(desktop.told.0, format!("Volume {said}"));
            }
            desktop.settle_volume(&ui, Instant::now());
            assert_eq!(desktop.told.0, "Volume 70%");
            let later = Instant::now() + 2 * SETTLED;
            let told = desktop.told.1;
            desktop.settle_volume(&ui, later);
            desktop.settle_volume(&ui, later);
            assert_eq!((&*desktop.told.0, desktop.told.1), ("Volume 50%", !told));
            assert!(!file.exists(), "never during play");

            // Not in the pause of a quick load either.
            desktop.view.phase = Phase::Paused;
            desktop.quick = Some(crate::app::QuickRun::loading());
            desktop.settle_volume(&ui, later);
            assert!(!file.exists());
            desktop.quick = None;
            desktop.settle_volume(&ui, Instant::now());
            assert!(!file.exists(), "not before the last change settled");
            desktop.settle_volume(&ui, later);
            assert_eq!(std::fs::read(&file).unwrap(), b"P64VOL\x01\x32");

            // A mute alone has nothing to save.
            std::fs::remove_file(&file).unwrap();
            desktop.change_volume(&ui, Intent::Mute);
            assert_eq!(status(desktop), "Muted");
            desktop.settle_volume(&ui, later);
            assert!(!file.exists());

            // A file from another version is kept. The player learns that,
            // but not instead of something worse. It is tried again.
            std::fs::write(&file, b"P64VOL\x02").unwrap();
            desktop.change_volume(&ui, Intent::Louder);
            assert_eq!(status(desktop), "Volume 60%");
            let failed = Instant::now() + SETTLED;
            desktop.settle_volume(&ui, failed);
            assert_eq!(std::fs::read(&file).unwrap(), b"P64VOL\x02");
            assert!(status(desktop).starts_with("Couldn’t save the volume"));
            desktop.view.problem = Problem::WriteSave;
            assert!(!status(desktop).contains("volume"));
            desktop.view.problem = Problem::None;
            desktop.view.save_blocked = true;
            assert!(!status(desktop).contains("volume"));
            desktop.view.save_blocked = false;
            std::fs::remove_file(&file).unwrap();
            desktop.settle_volume(&ui, failed + RETRY);
            assert_eq!(std::fs::read(&file).unwrap(), b"P64VOL\x01\x3c");
            assert_eq!(status(desktop), "");

            // The end of a game saves at once.
            desktop.view.phase = Phase::Playing;
            desktop.change_volume(&ui, Intent::Quieter);
            desktop.observe(&ui, false);
            assert_eq!(desktop.view.phase, Phase::Home);
            assert_eq!(std::fs::read(&file).unwrap(), b"P64VOL\x01\x32");
            assert_eq!(ui.get_screen().volume, 50);
        }
        Desktop::finish(app).unwrap();
    }
}
