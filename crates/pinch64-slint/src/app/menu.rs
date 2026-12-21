// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_player::{MenuCommand, Pending, Phase};
use slint::ComponentHandle;
use slint::platform::{Key, WindowEvent};
use slint::winit_030::winit::keyboard::ModifiersState;

use crate::{AppWindow, ProgressView, SetupPage};

/// SDL queues button edges between service ticks. The player guards changes
/// of session and phase. A local page or keyboard focus change can happen
/// without changing either. Consume the first sample across such a boundary.
#[derive(Default)]
pub(crate) struct Menu {
    settled: bool,
}

impl Menu {
    pub fn invalidate(&mut self) {
        self.settled = false;
    }

    pub fn project(&mut self, ui: &AppWindow, progress: ProgressView) {
        if ui.get_progress() != progress {
            self.invalidate();
            ui.set_progress(progress);
        }
    }

    pub fn sample(
        &mut self,
        devices: bool,
        active: bool,
        modifiers: ModifiersState,
        commands: &mut Vec<MenuCommand>,
    ) {
        // Slint applies held keyboard modifiers even to a synthesized Tab.
        // Never activate a target after a reversed or suppressed move.
        if !active || !modifiers.is_empty() {
            self.invalidate();
        } else if devices && std::mem::replace(&mut self.settled, true) {
            return;
        }
        commands.clear();
    }
}

/// Do not hold the desktop borrow while dispatching Slint events. A button's
/// action can synchronously present a different menu. End the batch there.
pub(crate) fn navigate(ui: &AppWindow, phase: Phase, pending: Pending, commands: Vec<MenuCommand>) {
    for command in commands {
        // Up and down read a long warning. Left and right keep navigating.
        let reading = || {
            let progress = ui.get_progress();
            !progress.details.is_empty()
                || ui.get_showing_controls()
                || ui.get_report().step != crate::ReportStep::Closed
                || progress.question != crate::Question::None
                || matches!(
                    ui.get_setup().page,
                    SetupPage::Overview
                        | SetupPage::Memory
                        | SetupPage::Connection
                        | SetupPage::Accessory
                        | SetupPage::Cards
                )
        };
        let key = match (pending, phase, command) {
            (
                Pending::None,
                Phase::Playing | Phase::Paused | Phase::Interrupted,
                MenuCommand::TogglePause,
            )
            | (Pending::Choosing | Pending::ConfirmingRecovery, _, MenuCommand::TogglePause) => {
                Key::Escape
            }
            (Pending::ConfirmingRecovery, Phase::Home, MenuCommand::ScrollUp) => Key::UpArrow,
            (Pending::ConfirmingRecovery, Phase::Home, MenuCommand::ScrollDown) => Key::DownArrow,
            (Pending::ConfirmingRecovery, Phase::Home, MenuCommand::Previous) => Key::Backtab,
            (Pending::ConfirmingRecovery, Phase::Home, MenuCommand::Next) => Key::Tab,
            (Pending::None, Phase::Paused | Phase::Interrupted, MenuCommand::ScrollUp)
                if reading() =>
            {
                Key::UpArrow
            }
            (Pending::None, Phase::Paused | Phase::Interrupted, MenuCommand::ScrollDown)
                if reading() =>
            {
                Key::DownArrow
            }
            (
                Pending::None,
                Phase::Paused | Phase::Interrupted,
                MenuCommand::Previous | MenuCommand::ScrollUp,
            ) => Key::Backtab,
            (
                Pending::None,
                Phase::Paused | Phase::Interrupted,
                MenuCommand::Next | MenuCommand::ScrollDown,
            ) => Key::Tab,
            // Back with a bumper: the quick save and load keys.
            (Pending::None, Phase::Playing | Phase::Paused, MenuCommand::QuickSave) => Key::F2,
            (Pending::None, Phase::Playing | Phase::Paused, MenuCommand::QuickLoad) => Key::F1,
            // Back with the top face button: the screenshot key.
            (Pending::None, Phase::Playing | Phase::Paused, MenuCommand::Screenshot) => Key::F10,
            (Pending::Choosing, _, MenuCommand::Previous) => Key::UpArrow,
            (Pending::Choosing, _, MenuCommand::Next) => Key::DownArrow,
            (Pending::Choosing | Pending::ConfirmingRecovery, _, MenuCommand::Activate)
            | (Pending::None, Phase::Paused | Phase::Interrupted, MenuCommand::Activate) => {
                Key::Return
            }
            _ => continue,
        };
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
        if matches!(command, MenuCommand::Activate | MenuCommand::TogglePause) {
            break;
        }
    }
}
