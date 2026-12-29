// SPDX-License-Identifier: GPL-3.0-or-later

//! The settings for every game and the window appearance, on Home.

use pinch64_player::{Observation, Pending, Phase, Problem};

use crate::{AppWindow, Intent, SettingsView};

/// Only what the page shows. The player service has the settings.
#[derive(Default)]
pub(super) struct Settings {
    view: SettingsView,
}

/// Whether the page has a row that asks for this.
pub(super) fn offers(intent: Intent) -> bool {
    matches!(
        intent,
        Intent::Back
            | Intent::Volume
            | Intent::TextSize
            | Intent::Appearance
            | Intent::Background
            | Intent::ResumeGames
            | Intent::ReopenLast
            | Intent::PictureSize
            | Intent::PictureCrop
            | Intent::PictureScaling
            | Intent::PictureLines
            | Intent::PictureFlashing
            | Intent::PictureResolution
            | Intent::FastLimit
            | Intent::SlowSpeed
            | Intent::FastAudio
            | Intent::Rewind
    )
}

impl Settings {
    pub(super) fn showing(&self) -> bool {
        self.view.showing
    }

    pub(super) fn open(&mut self) {
        self.view.showing = true;
    }

    /// Back to Home, on the row that opened the page.
    pub(super) fn back(&mut self) -> bool {
        self.view.return_focus = std::mem::take(&mut self.view.showing);
        self.view.return_focus
    }

    pub(super) fn clear_focus(&mut self) {
        self.view.return_focus = false;
    }

    /// Something else takes the place of Home, which also says why the
    /// session stopped.
    pub(super) fn reconcile(&mut self, view: &Observation, closing: bool) {
        let saving = matches!(view.pending, Pending::None | Pending::SavingSettings);
        if closing || view.phase != Phase::Home || !saving || view.problem == Problem::Worker {
            self.view = SettingsView::default();
        }
    }

    /// True when the window has another page now.
    pub(super) fn project(&self, ui: &AppWindow) -> bool {
        let changed = ui.get_settings() != self.view;
        if changed {
            ui.set_settings(self.view.clone());
        }
        changed
    }
}

#[cfg(slint_inspection)]
#[test]
fn the_settings_for_every_game_change_on_home() {
    use super::setup::folder::tests::{connect, press};
    use i_slint_backend_testing::ElementHandle;
    use slint::ComponentHandle;
    i_slint_backend_testing::init_no_event_loop();
    let folder = tempfile::tempdir().unwrap();
    let profile = folder.path().join("profile");
    let (ui, app) = connect(&profile, false, None);
    let saved = || {
        let begun = std::time::Instant::now();
        while app.borrow().row_saving.is_some() || app.borrow().view.pending != Pending::None {
            assert!(begun.elapsed().as_secs() < 60);
            app.borrow_mut().observe(&ui, false);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    };
    // Only on its page.
    let volume = app.borrow().player.volume();
    ui.invoke_request(Intent::Appearance);
    assert!(app.borrow().row_saving.is_none());
    assert!(!ui.global::<crate::Theme>().get_true_black());
    ui.invoke_request(Intent::Volume);
    assert_eq!(app.borrow().player.volume(), volume);

    press(&ui, "Settings…");
    assert!(ui.get_settings().showing && !app.borrow().idle());
    // Nothing else on Home acts meanwhile.
    ui.invoke_request(Intent::Setup);
    ui.invoke_request(Intent::PictureScope);
    assert!(!app.borrow().setup.showing() && ui.get_settings().showing);
    let scroll = |delta_y| {
        let list = ElementHandle::find_by_element_id(&ui, "SettingsPanel::scroll")
            .next()
            .unwrap();
        let pos = list.absolute_position();
        ui.window()
            .dispatch_event(slint::platform::WindowEvent::PointerScrolled {
                position: slint::LogicalPosition::new(pos.x + 22., pos.y + 20.),
                delta_x: 0.,
                delta_y,
            });
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(380));
    };
    // The desktop's own size until the player chooses another.
    assert_eq!(ui.get_text_size(), 0.);
    for (before, after) in [
        ("Appearance · System", "Appearance · True black"),
        (
            "In another window · Pause",
            "In another window · Keep playing",
        ),
        (
            "When a game opens · Start from the beginning",
            "When a game opens · Continue where you left off",
        ),
        (
            "When Pinch64 starts · Show Home",
            "When Pinch64 starts · Continue in your last game",
        ),
        ("Picture size · Fit", "Picture size · Whole multiple"),
        ("Crop edges · Off", "Crop edges · 2%"),
        ("Picture scaling · Smooth", "Picture scaling · Sharp"),
        ("Television lines · Off", "Television lines · Light"),
        ("Soften flashing · Off", "Soften flashing · On"),
        ("Game resolution · Original", "Game resolution · Double"),
        // Last, because it moves rows out of sight.
        ("Text size · 100%", "Text size · 125%"),
    ] {
        // The warning and text-size row can move picture choices out of sight.
        // Find the real row rather than bypassing its action.
        if ElementHandle::find_by_accessible_label(&ui, before)
            .next()
            .is_none()
        {
            scroll(100_000.);
            for _ in 0..30 {
                if ElementHandle::find_by_accessible_label(&ui, before)
                    .next()
                    .is_some()
                {
                    break;
                }
                scroll(-100.);
            }
        }
        press(&ui, before);
        saved();
        assert!(ui.get_settings().showing, "{before}");
        assert_eq!(ui.get_screen().status, "", "{before}");
        let mut row = ElementHandle::find_by_accessible_label(&ui, after);
        assert!(row.next().is_some(), "{after}");
    }
    assert_eq!(ui.get_text_size(), 15.);
    // The desktop's font changes while the window is open.
    for (desktop, size) in [(Some(20.), 25.), (None, 15.)] {
        let font = desktop.map(slint::private_unstable_api::re_exports::LogicalLength::new);
        i_slint_backend_selector::with_global_context(|context| {
            context.set_platform_default_font_size(font);
        })
        .unwrap();
        assert_eq!(ui.get_text_size(), size);
    }
    // The rows out of sight, which the page's own test presses.
    let speed = app.borrow().player.speed();
    for intent in [
        Intent::FastLimit,
        Intent::SlowSpeed,
        Intent::FastAudio,
        Intent::Rewind,
    ] {
        ui.invoke_request(intent);
        saved();
        assert_eq!(ui.get_screen().status, "", "{intent:?}");
    }
    let speed = speed.next_fast_limit().next_slow_speed();
    let speed = speed.toggle_fast_audio().toggle_rewind();
    assert_eq!(app.borrow().player.speed(), speed);
    scroll(100_000.);
    press(&ui, "Volume · 100%");
    let volume = app.borrow().player.volume();
    let (display, launch) = {
        let app = app.borrow();
        (app.player.display(), app.player.launch_settings())
    };
    assert_ne!(volume.level(), 100);

    // A folder where the file was. The page says what is wrong, and the row
    // keeps its value.
    let file = profile.join("speed.bin");
    let away = folder.path().join("away");
    std::fs::rename(&file, &away).unwrap();
    std::fs::create_dir_all(file.join("in the way")).unwrap();
    ui.invoke_request(Intent::Rewind);
    saved();
    assert!(ui.get_settings().showing);
    let messages = ui.global::<crate::PlayerMessages>();
    assert_eq!(ui.get_screen().status, messages.get_speed_not_saved());
    assert_eq!(app.borrow().player.speed(), speed);
    std::fs::remove_dir_all(&file).unwrap();
    std::fs::rename(&away, &file).unwrap();

    // A different window restored System. A stale change must neither
    // replace its setting nor switch the theme in this window.
    use pinch64_player::Appearance::{self, System, TrueBlack};
    assert!(ui.global::<crate::Theme>().get_true_black());
    System.save(&profile, TrueBlack).unwrap();
    press(&ui, "Appearance · True black");
    saved();
    assert_eq!(ui.get_screen().status, messages.get_appearance_not_saved());
    assert!(ui.global::<crate::Theme>().get_true_black());
    assert_eq!(Appearance::load(&profile).unwrap(), System);
    TrueBlack.save(&profile, System).unwrap();

    press(&ui, "Back");
    assert!(!ui.get_settings().showing && ui.get_settings().return_focus);
    assert!(app.borrow().idle());
    app.borrow_mut().closing = true;
    super::Desktop::finish(app).unwrap();

    // The next start has them all.
    let (ui, app) = connect(&profile, false, None);
    app.borrow_mut().observe(&ui, false);
    assert_eq!(ui.get_text_size(), 15.);
    assert!(ui.global::<crate::Theme>().get_true_black());
    {
        let player = &app.borrow().player;
        assert_eq!(player.volume(), volume);
        assert_eq!(player.speed(), speed);
        assert_eq!(player.display(), display);
        assert_eq!(player.launch_settings(), launch);
    }
    app.borrow_mut().closing = true;
    super::Desktop::finish(app).unwrap();
}

#[cfg(slint_inspection)]
#[test]
fn an_unreadable_appearance_stays_on_system_and_keeps_the_original_file() {
    use super::setup::folder::tests::{connect, press};
    use i_slint_backend_testing::ElementHandle;
    use slint::ComponentHandle;
    i_slint_backend_testing::init_no_event_loop();
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("appearance.bin");
    let original = b"P64THM\x02\x01";
    std::fs::write(&file, original).unwrap();
    let (ui, app) = connect(folder.path(), false, None);
    let warning = ui.get_settings_warning();
    assert!(warning.contains("appearance.bin") && warning.contains("Appearance uses System"));
    assert!(!warning.contains("other settings"));
    assert!(warning.contains("Game setup") && warning.contains("Open profile folder"));
    press(&ui, "Settings…");
    let row =
        ElementHandle::find_by_accessible_label(&ui, "Appearance · System (setting unreadable)")
            .next()
            .unwrap();
    assert_eq!(row.accessible_enabled(), Some(false));
    assert_eq!(
        row.accessible_description().as_deref(),
        Some(warning.as_str())
    );
    ui.invoke_request(Intent::Appearance);
    assert!(app.borrow().row_saving.is_none());
    assert!(!ui.global::<crate::Theme>().get_true_black());
    press(&ui, "Back");
    app.borrow_mut().closing = true;
    super::Desktop::finish(app).unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), original);

    let text = folder.path().join("text.bin");
    std::fs::write(&text, b"?").unwrap();
    let (ui, app) = connect(folder.path(), false, None);
    let warning = ui.get_settings_warning();
    assert!(warning.contains("other settings") && warning.contains("Appearance uses System"));
    assert!(warning.contains("Game setup") && warning.contains("Open profile folder"));
    app.borrow_mut().closing = true;
    super::Desktop::finish(app).unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), original);
    assert_eq!(std::fs::read(&text).unwrap(), b"?");
}

#[test]
fn a_stopped_session_closes_the_page() {
    let folder = tempfile::tempdir().unwrap();
    let (mut player, _) = pinch64_player::Player::connect(folder.path(), || {}).unwrap();
    let mut view = player.observe(false);
    player.finish().unwrap();
    let mut settings = Settings::default();
    settings.open();
    view.pending = Pending::SavingSettings;
    settings.reconcile(&view, false);
    assert!(settings.showing());
    view.pending = Pending::None;
    view.problem = Problem::Worker;
    settings.reconcile(&view, false);
    assert!(!settings.showing());
}
