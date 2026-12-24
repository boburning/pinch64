// SPDX-License-Identifier: GPL-3.0-or-later

//! The volume keys and the pause menu's row. A change is heard at once. The
//! level is saved a moment after the last change, and never during play, so
//! no disk holds up the picture.

use std::time::{Duration, Instant};

use pinch64_player::{Phase, WriteStateError};
use slint::ComponentHandle;

use crate::{AppWindow, Intent, PlayerMessages};

/// Holding a key changes the level many times.
const SETTLED: Duration = Duration::from_millis(500);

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
        if next.level() != before.level() {
            self.volume_due = Some(Instant::now() + SETTLED);
        }
        // The row itself reads the new level.
        if intent != Intent::Volume {
            let text = ui.global::<PlayerMessages>();
            self.tell(text.invoke_volume(next.level().into(), next.muted()));
        }
        true
    }

    pub(super) fn save_volume(&mut self, ui: &AppWindow, now: Instant) {
        let ready = match self.view.phase {
            Phase::Playing => false,
            Phase::Home => true,
            _ => self.volume_due.is_some_and(|due| now >= due),
        };
        if !ready || self.volume_due.take().is_none() {
            return;
        }
        let saved = self.player.volume().save(&self.profile);
        // Any other message matters more.
        if matches!(saved, Err(WriteStateError::BeforeReplacement(_))) && self.message.is_empty() {
            self.message = ui.global::<PlayerMessages>().get_volume_not_saved();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Desktop;

    #[test]
    fn the_level_is_heard_at_once_and_saved_after_play() {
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
            let ask = |desktop: &mut Desktop, intent| {
                desktop.told.0 = Default::default();
                let taken = desktop.change_volume(&ui, intent);
                let volume = desktop.player.volume();
                let told = desktop.told.0.to_string();
                (taken, volume.level(), volume.muted(), told)
            };
            assert!(!ask(desktop, Intent::Quieter).0, "no game on Home");

            desktop.view.phase = Phase::Playing;
            for (intent, level, muted, told) in [
                (Intent::Louder, 100, false, "Volume 100%"),
                (Intent::Quieter, 90, false, "Volume 90%"),
                (Intent::Mute, 90, true, "Muted"),
                (Intent::Mute, 90, false, "Volume 90%"),
                (Intent::Volume, 80, false, ""),
            ] {
                let expected = (true, level, muted, told.to_owned());
                assert_eq!(ask(desktop, intent), expected);
            }
            let later = Instant::now() + 2 * SETTLED;
            desktop.save_volume(&ui, later);
            assert!(!file.exists(), "never during play");

            // Paused, it waits for the last of several changes.
            desktop.view.phase = Phase::Paused;
            desktop.save_volume(&ui, Instant::now());
            assert!(!file.exists());
            desktop.save_volume(&ui, later);
            assert_eq!(std::fs::read(&file).unwrap(), b"P64VOL\x01\x50");

            // A mute alone has nothing to save.
            std::fs::remove_file(&file).unwrap();
            ask(desktop, Intent::Mute);
            desktop.view.phase = Phase::Home;
            desktop.save_volume(&ui, later);
            assert!(!file.exists());

            // Home doesn't wait, because the player may close.
            desktop.view.phase = Phase::Playing;
            ask(desktop, Intent::Quieter);
            desktop.view.phase = Phase::Home;
            desktop.save_volume(&ui, Instant::now());
            assert_eq!(std::fs::read(&file).unwrap(), b"P64VOL\x01\x46");

            // A file from another version is kept, and said once.
            std::fs::write(&file, b"P64VOL\x02").unwrap();
            desktop.view.phase = Phase::Paused;
            ask(desktop, Intent::Louder);
            desktop.message = Default::default();
            desktop.save_volume(&ui, Instant::now() + SETTLED);
            assert!(desktop.message.starts_with("Couldn’t save the volume"));
            assert_eq!(std::fs::read(&file).unwrap(), b"P64VOL\x02");
            desktop.message = Default::default();
            desktop.save_volume(&ui, later + SETTLED);
            assert!(desktop.message.is_empty());
            desktop.view.phase = Phase::Home;
        }
        Desktop::finish(app).unwrap();
    }
}
