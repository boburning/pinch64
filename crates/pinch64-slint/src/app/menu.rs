// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_player::speed::Hotkey;
use pinch64_player::{MenuCommand, Pending, Phase};
use slint::platform::{Key, WindowEvent};
use slint::winit_030::winit::keyboard::ModifiersState;
use slint::{ComponentHandle, Model, SharedString};

use crate::{AppWindow, ProgressView, SettingsPage, SetupPage};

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

    pub fn project(
        &mut self,
        ui: &AppWindow,
        progress: ProgressView,
        polled: Option<&[MenuCommand]>,
    ) {
        let mut shown = ui.get_progress();
        if shown == progress {
            return;
        }
        // The timer can expire between the press on Cancel and its SDL
        // sample. Dispatch a lone press against the displayed question, with
        // approval still disabled. A worker wake without a poll must wait
        // for that sample too. Any other change or batch uses the guard.
        if self.settled
            && !shown.ready
            && progress.ready
            && shown.question != crate::Question::None
            && !shown.key.is_empty()
            && matches!(
                polled,
                None | Some([MenuCommand::Activate | MenuCommand::TogglePause])
            )
        {
            shown.ready = true;
            if shown == progress {
                return;
            }
        }
        self.invalidate();
        ui.set_progress(progress);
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

/// Go to the next or previous control for an arrow key that nothing else took.
pub(crate) fn move_focus(ui: &AppWindow, forward: bool) {
    let key = if forward { Key::Tab } else { Key::Backtab };
    press(ui, key);
}

/// The text after one more key: a character, or Backspace. Slint names the
/// other keys by control characters or ones for private use.
fn typed(text: &str, key: &str) -> SharedString {
    let mut text = text.to_owned();
    if key == SharedString::from(Key::Backspace).as_str() {
        text.pop();
    } else if !key
        .chars()
        .any(|key| key.is_control() || ('\u{e000}'..='\u{f8ff}').contains(&key))
    {
        text.push_str(key);
    }
    text.into()
}

pub(crate) fn connect_typing(ui: &AppWindow) {
    ui.global::<crate::Typing>()
        .on_typed(|text, key| typed(&text, &key));
    ui.global::<crate::StateSlotText>()
        .on_name_fits(|name| pinch64_player::state_name_fits(&name));
}

fn press(ui: &AppWindow, key: Key) {
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
}

/// Do not hold the desktop borrow while dispatching Slint events. A button's
/// action can synchronously present a different menu. End the batch there.
pub(crate) fn navigate(ui: &AppWindow, phase: Phase, pending: Pending, commands: Vec<MenuCommand>) {
    for command in commands {
        // A room's page stays in use while the room connects.
        let connecting = (phase, pending) == (Phase::Home, Pending::Opening)
            && ui.get_room().step != crate::RoomStep::Closed;
        let pending = if connecting { Pending::None } else { pending };
        // The room menu covers a game that goes on. Home moves the same way.
        let phase = if ui.get_room().menu || (phase, pending) == (Phase::Home, Pending::None) {
            Phase::Paused
        } else {
            phase
        };
        // Up and down can read long text. Left and right keep navigating.
        let reading = || {
            let progress = ui.get_progress();
            ui.get_screen().movie == crate::MovieState::Watching
                || !progress.details.is_empty()
                || progress.showing
                || ui.get_showing_controls()
                || ui.get_settings().showing
                || matches!(
                    progress.settings,
                    SettingsPage::Starting | SettingsPage::Speed | SettingsPage::Picture
                )
                // The list of games takes the arrows, and its page the rest.
                || ui.get_library().showing
                || ui.get_folders().showing
                || ui.get_typing()
                || ui.get_report().step != crate::ReportStep::Closed
                || progress.question != crate::Question::None
                || matches!(
                    ui.get_setup().page,
                    SetupPage::Overview
                        | SetupPage::Memory
                        | SetupPage::SaveChip
                        | SetupPage::Region
                        | SetupPage::Connection
                        | SetupPage::Accessory
                        | SetupPage::Cards
                        | SetupPage::Repair
                )
        };
        let key = match (pending, phase, command) {
            // The keyboard on the screen has rows and columns.
            (Pending::None, Phase::Paused | Phase::Interrupted, MenuCommand::Previous)
                if ui.get_typing() =>
            {
                Key::LeftArrow
            }
            (Pending::None, Phase::Paused | Phase::Interrupted, MenuCommand::Next)
                if ui.get_typing() =>
            {
                Key::RightArrow
            }
            (
                Pending::None,
                Phase::Playing | Phase::Paused | Phase::Interrupted,
                MenuCommand::TogglePause,
            )
            | (
                Pending::Opening | Pending::Choosing | Pending::ConfirmingRecovery,
                _,
                MenuCommand::TogglePause,
            ) => Key::Escape,
            (Pending::ConfirmingRecovery, Phase::Home, MenuCommand::ScrollUp) => Key::UpArrow,
            (Pending::ConfirmingRecovery, Phase::Home, MenuCommand::ScrollDown) => Key::DownArrow,
            (Pending::ConfirmingRecovery, Phase::Home, MenuCommand::Previous) => Key::Backtab,
            (Pending::ConfirmingRecovery, Phase::Home, MenuCommand::Next) => Key::Tab,
            // During key capture the sole action is Cancel. Let the D-pad
            // read the prompt without sending a physical binding to the editor.
            (Pending::None, Phase::Paused, MenuCommand::ScrollUp | MenuCommand::ScrollDown)
                if ui.get_keyboard().capture > 0 =>
            {
                if command == MenuCommand::ScrollUp {
                    Key::PageUp
                } else {
                    Key::PageDown
                }
            }
            // Let the active main list decide whether a direction reads
            // notices or moves focus, using its live layout. Do not read
            // a cached overflow flag before a just-projected frame.
            (
                Pending::None,
                Phase::Paused | Phase::Interrupted,
                MenuCommand::ScrollUp | MenuCommand::ScrollDown,
            ) if ui.get_menu_reads_arrows() => {
                if command == MenuCommand::ScrollUp {
                    Key::UpArrow
                } else {
                    Key::DownArrow
                }
            }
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
            // Send the bound key so gamepad shortcuts follow the same guards.
            (
                Pending::None,
                Phase::Playing | Phase::Paused,
                MenuCommand::QuickSave
                | MenuCommand::QuickLoad
                | MenuCommand::FrameAdvance
                | MenuCommand::NextSlot
                | MenuCommand::Screenshot,
            ) => {
                let hotkey = match command {
                    MenuCommand::QuickSave => Hotkey::QuickSave,
                    MenuCommand::QuickLoad => Hotkey::QuickLoad,
                    MenuCommand::FrameAdvance => Hotkey::FrameAdvance,
                    MenuCommand::NextSlot => Hotkey::NextSlot,
                    _ => Hotkey::Screenshot,
                };
                let Some(text) = ui.get_hotkeys().row_data(hotkey as usize) else {
                    continue;
                };
                for event in [
                    WindowEvent::KeyPressed { text: text.clone() },
                    WindowEvent::KeyReleased { text },
                ] {
                    ui.window().dispatch_event(event);
                }
                continue;
            }
            (Pending::None, Phase::Playing, MenuCommand::PreviousGame) => {
                ui.invoke_request(crate::Intent::PreviousGame);
                break;
            }
            (Pending::Choosing, _, MenuCommand::Previous) => Key::UpArrow,
            (Pending::Choosing, _, MenuCommand::Next) => Key::DownArrow,
            (Pending::Choosing | Pending::ConfirmingRecovery, _, MenuCommand::Activate)
            | (Pending::None, Phase::Paused | Phase::Interrupted, MenuCommand::Activate) => {
                Key::Return
            }
            _ => continue,
        };
        ui.set_by_gamepad(true);
        press(ui, key);
        ui.set_by_gamepad(false);
        if matches!(command, MenuCommand::Activate | MenuCommand::TogglePause) {
            break;
        }
    }
}
