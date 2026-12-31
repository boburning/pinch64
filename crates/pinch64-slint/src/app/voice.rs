// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use pinch64_player::{PakChoice, VoiceAction, VoiceFeedback, VoiceResult};

impl Desktop {
    pub(super) fn voice_key(&mut self, key: KeyCode, repeat: bool, synthetic: bool) -> bool {
        let (code, action) = match key {
            KeyCode::BracketLeft => (b'[', VoiceAction::Next),
            KeyCode::BracketRight => (b']', VoiceAction::Say),
            _ => return false,
        };
        if !self.view.installed_paks.contains(&PakChoice::Voice)
            || self.view.movie == MovieStatus::Watching
            || self.voice_key_taken(code)
        {
            return false;
        }
        if self.keys.take_press(key, repeat, synthetic) {
            self.player.voice_action(action);
        }
        true
    }

    fn voice_key_taken(&self, key: u8) -> bool {
        let speed = self.player.speed();
        [speed.fast_key, speed.slow_key, speed.rewind_key].contains(&key)
    }

    pub(super) fn voice_conflict(&self, ui: &AppWindow) -> SharedString {
        let shortcuts = self.player.speed().shortcuts;
        let used = [
            (self.voice_key_taken(b'['), "["),
            (self.voice_key_taken(b']'), "]"),
            (shortcuts.contains(&5), "Back + ↓"),
            (shortcuts.contains(&7), "Back + →"),
        ]
        .into_iter()
        .filter_map(|(taken, name)| taken.then_some(name))
        .collect::<Vec<_>>();
        if used.is_empty() {
            return SharedString::default();
        }
        ui.global::<crate::PlayerMessages>()
            .invoke_voice_conflict(used.join(", ").into())
    }

    pub(super) fn voice_notice(&mut self, ui: &AppWindow, changed: bool, enter: bool) {
        if changed || self.view.rewind.is_some() {
            self.notice.take_if(|notice| notice.voice);
        }
        if self.view.phase != Phase::Playing
            || self.view.movie == MovieStatus::Watching
            || !self.view.installed_paks.contains(&PakChoice::Voice)
        {
            return;
        }
        if changed && let Some(feedback) = &self.view.voice {
            let (full, brief) = describe(ui, feedback);
            self.tell_fitting(full, brief, Duration::from_secs(4));
            if let Some(notice) = &mut self.notice {
                notice.voice = true;
            }
        } else if enter && self.current_notice().is_none() {
            let conflict = self.voice_conflict(ui);
            if !conflict.is_empty() {
                self.tell(conflict);
            }
        }
    }
}

fn describe(ui: &AppWindow, feedback: &VoiceFeedback) -> (SharedString, SharedString) {
    let text = ui.global::<crate::PlayerMessages>();
    let word = match feedback.number {
        Some(number) => text.invoke_voice_word(number as i32, feedback.count as i32),
        None if feedback.count == 0 => text.get_voice_empty(),
        None => text.get_voice_none(),
    };
    let full = match &feedback.name {
        Some(name) => text.invoke_voice_named(word.clone(), name.as_str().into()),
        None if feedback.number.is_some() => text.invoke_voice_code(word.clone()),
        None => word.clone(),
    };
    let brief = if feedback.name.is_some() {
        full.clone()
    } else {
        word
    };
    match feedback.result {
        VoiceResult::Selected => (full, brief),
        VoiceResult::Heard => (
            text.invoke_voice_heard(full),
            text.invoke_voice_heard(brief),
        ),
        VoiceResult::NotListening => (
            text.invoke_voice_missed(full),
            text.invoke_voice_missed_short(brief),
        ),
        VoiceResult::Changed => (text.get_voice_changed(), SharedString::default()),
    }
}

#[test]
fn voice_notice_is_readable_and_announced_at_double_text() {
    use i_slint_backend_testing::ElementHandle;
    i_slint_backend_testing::init_no_event_loop();
    let profile = tempfile::tempdir().unwrap();
    let (ui, app) = super::setup::folder::tests::connect(profile.path(), false, None);
    ui.window().set_size(slint::LogicalSize::new(420., 400.));
    ui.set_text_size(32.);
    let mut desktop = app.borrow_mut();
    desktop.view.phase = Phase::Playing;
    desktop.view.picture = Picture::Shown;
    assert!(!desktop.voice_key(KeyCode::BracketLeft, false, false));
    desktop.view.installed_paks[3] = PakChoice::Voice;
    assert!(desktop.voice_conflict(&ui).is_empty());
    for (result, expected) in [
        (VoiceResult::Selected, "Word 2 of 2"),
        (VoiceResult::Heard, "Heard"),
        (VoiceResult::NotListening, "Not listening"),
    ] {
        desktop.view.voice = Some(VoiceFeedback {
            sequence: 1,
            result,
            number: Some(2),
            count: 2,
            name: Some("あいア".into()),
        });
        desktop.voice_notice(&ui, true, false);
        let notice = desktop.notice();
        assert!(notice.contains(expected) && notice.contains("あいア"));
        assert_eq!(desktop.told.0, notice);
        desktop.project(&ui);
        let element = ElementHandle::find_by_accessible_label(&ui, &notice)
            .next()
            .unwrap();
        let origin = element.absolute_position();
        let size = element.size();
        assert!(origin.y >= 0. && size.height > 0. && origin.y + size.height <= 401.);
        assert!(origin.x >= 0. && size.width > 0. && origin.x + size.width <= 421.);
    }
    desktop.view.voice = None;
    desktop.voice_notice(&ui, true, false);
    assert!(desktop.notice().is_empty());
}

#[test]
fn voice_conflicts_leave_existing_controls_in_place() {
    use pinch64_player::speed::{Settings, Shortcut};
    i_slint_backend_testing::init_no_event_loop();
    let profile = tempfile::tempdir().unwrap();
    let mut speed = Settings {
        fast_key: b'[',
        ..Settings::default()
    };
    speed.shortcuts[Shortcut::QuickSave as usize] = 7;
    speed.save(profile.path(), Settings::default()).unwrap();
    let (ui, app) = super::setup::folder::tests::connect(profile.path(), false, None);
    let mut desktop = app.borrow_mut();
    desktop.view.installed_paks[3] = PakChoice::Voice;
    let warning = desktop.voice_conflict(&ui);
    assert!(warning.contains('[') && warning.contains("Back + →"));
    assert!(!desktop.voice_key(KeyCode::BracketLeft, false, false));
    assert!(desktop.voice_key(KeyCode::BracketRight, false, false));
    assert_eq!(desktop.player.speed(), speed);
    desktop.view.phase = Phase::Playing;
    desktop.tell("Slot protected".into());
    desktop.voice_notice(&ui, false, true);
    assert_eq!(desktop.notice(), "Slot protected");
}
