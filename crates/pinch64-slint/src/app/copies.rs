// SPDX-License-Identifier: GPL-3.0-or-later

//! The chooser only grants a destination for this stopped game. The worker
//! owns the save bytes, no-clobber publication and the decision to retire it.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use pinch64_player::{Action, Export, Observation, PakChoice, Pending, Phase, Problem, Revision};
use slint::{ComponentHandle, SharedString, winit_030::WinitWindowAccessor};

use super::Desktop;
use super::folders;
use crate::{AppWindow, CopyResult, CopyStatus, Intent, PlayerMessages};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Selection {
    pub intent: Intent,
    pub revision: Revision,
}

pub(super) fn available(view: &Observation) -> bool {
    matches!(view.phase, Phase::Paused | Phase::Interrupted)
        && view.pending == Pending::None
        && (view.save_board.is_some() || view.installed_paks.contains(&PakChoice::Controller))
}

/// A copy holds no Game Boy save, so it cannot stand in for one that is
/// failing. Ending writes the others first.
pub(super) fn can_end(view: &Observation) -> bool {
    available(view)
        && view.problem == Problem::WriteSave
        && view.save_blocked
        && !view.writes.game_boy_failed(view.conflicts)
}

impl Selection {
    pub fn new(intent: Intent, view: &Observation) -> Option<Self> {
        match intent {
            Intent::CopyEnd if can_end(view) => {}
            Intent::Copy | Intent::Mupen | Intent::Project | Intent::Retroarch
                if available(view) => {}
            _ => return None,
        }
        Some(Self {
            intent,
            revision: view.revision,
        })
    }

    fn title(self, ui: &AppWindow) -> SharedString {
        let text = ui.global::<PlayerMessages>();
        match self.intent {
            Intent::CopyEnd => text.get_copy_end_title(),
            Intent::Mupen => text.get_mupen_title(),
            Intent::Project => text.get_project_title(),
            Intent::Retroarch => text.get_retroarch_title(),
            _ => text.get_copy_title(),
        }
    }

    pub fn action(self, view: &Observation, parent: PathBuf) -> Option<Action> {
        if !parent.is_absolute() || Some(self) != Self::new(self.intent, view) {
            return None;
        }
        Some(Action::CopySaves {
            parent,
            end_after_copy: self.intent == Intent::CopyEnd,
            export: match self.intent {
                Intent::Mupen => Some(Export::Mupen64Plus),
                Intent::Project => Some(Export::Project64),
                Intent::Retroarch => Some(Export::Combined),
                _ => None,
            },
        })
    }
}

/// The service retains the previous result while the game stays open.
/// Only show feedback for an accepted request from this panel. A fast
/// worker can complete before the first observation after submission.
#[derive(Default)]
pub(super) enum Receipt {
    #[default]
    Hidden,
    Submitted,
    Request(u64),
    Rejected(u64, CopyStatus),
}

impl Receipt {
    pub fn observe(&mut self, view: &Observation) {
        let request = view.revision.request;
        match *self {
            Self::Submitted => *self = Self::Request(request),
            Self::Request(previous) | Self::Rejected(previous, _) if previous != request => {
                *self = Self::Hidden;
            }
            _ => {}
        }
    }

    pub fn result(&self, view: &Observation) -> CopyResult {
        let mut result = CopyResult::default();
        match *self {
            Self::Request(n) if n == view.revision.request => {}
            Self::Rejected(n, status) if n == view.revision.request => {
                result.status = status;
                return result;
            }
            _ => return result,
        }
        if view.pending == Pending::CopyingSaves {
            result.status = CopyStatus::Copying;
            return result;
        }
        let Some(saved) = view.save_copy else {
            return result;
        };
        if let Some(target) = view.copy_target {
            let name = match target {
                Export::Mupen64Plus => "Mupen64Plus",
                Export::Project64 => "Project64",
                Export::Combined => "RetroArch",
            };
            result.emulator = name.into();
            if let Ok(number) = saved {
                result.status = CopyStatus::Exported;
                result.folder = format!("Pinch64-for-{name}-{number}").into();
            } else {
                result.status = CopyStatus::ExportFailed;
            }
        } else if let Ok(number) = saved {
            result.status = CopyStatus::Copied;
            result.folder = format!("Pinch64-copy-{number}").into();
        } else {
            result.status = CopyStatus::CopyFailed;
        }
        result
    }
}

impl Desktop {
    pub(super) fn reject_copy(&mut self, status: CopyStatus) {
        self.progress.receipt = Receipt::Rejected(self.view.revision.request, status);
    }

    pub(super) fn choose_copy(
        state: &Rc<RefCell<Self>>,
        ui: &AppWindow,
        intent: Intent,
        key: SharedString,
    ) {
        let mut desktop = state.borrow_mut();
        if desktop.picking || desktop.closing {
            return;
        }
        let Some(selection) = Selection::new(intent, &desktop.view) else {
            return;
        };
        if key.is_empty() || key != desktop.progress.copy_key(&desktop.view) {
            return;
        }
        desktop.progress.select(intent);
        desktop.message = SharedString::default();
        drop(desktop);
        let picked =
            Self::pick_folder(state, ui, selection.title(ui), move |desktop, _, folder| {
                desktop.finish_choice(selection, folder);
            });
        if let Err(status) = picked {
            let mut desktop = state.borrow_mut();
            desktop.reject_copy(status);
            desktop.project(ui);
        }
    }

    /// Ask for a folder in the system's chooser. Its answer does not count
    /// once the player asked to close the window.
    pub(super) fn pick_folder(
        state: &Rc<RefCell<Self>>,
        ui: &AppWindow,
        title: SharedString,
        finish: impl FnOnce(&mut Self, &AppWindow, Option<PathBuf>) + 'static,
    ) -> Result<(), CopyStatus> {
        let gamepad = ui.get_by_gamepad();
        if !gamepad && !ui.window().has_winit_window() {
            return Err(CopyStatus::NoPicker);
        }
        let mut desktop = state.borrow_mut();
        desktop.picking = true;
        desktop.menu.invalidate();
        desktop.publish_keys();
        desktop.project(ui);
        drop(desktop);

        // Keep the native parent alive while the portal or system chooser
        // has its raw handle. An accepted Close invalidates any selection.
        let parent = ui.clone_strong();
        let weak = Rc::downgrade(state);
        let task = Self::spawn_asker(state, gamepad, async move {
            let folder =
                folders::pick_folder(&weak, &parent, gamepad, title, folders::Want::Folder).await;
            let Some(state) = weak.upgrade() else { return };
            let mut desktop = state.borrow_mut();
            desktop.picking = false;
            desktop.menu.invalidate();
            desktop.publish_keys();
            // Closing a native picker must never authorize ending the game
            // or a fresh attempt to write conflicting profile saves.
            if !std::mem::take(&mut desktop.closing) {
                finish(&mut desktop, &parent, folder);
            }
            desktop.observe(&parent, false);
        });
        if task.is_err() {
            let mut desktop = state.borrow_mut();
            desktop.picking = false;
            desktop.publish_keys();
            return Err(CopyStatus::PickerFailed);
        }
        Ok(())
    }

    fn finish_choice(&mut self, selection: Selection, folder: Option<PathBuf>) {
        let Some(folder) = folder else { return };
        if self.progress.page != super::progress::Page::Progress || self.progress.confirming() {
            return;
        }
        let Some(action) = selection.action(&self.view, folder) else {
            self.reject_copy(CopyStatus::Unavailable);
            return;
        };
        if self.view.save_programming
            && let Action::CopySaves {
                end_after_copy: true,
                parent,
                ..
            } = action
        {
            if !self.progress.ask_copy_end(parent, &self.view) {
                self.reject_copy(CopyStatus::ReviewFailed);
            }
        } else if self.player.request(action) {
            self.progress.receipt = Receipt::Submitted;
        } else {
            self.reject_copy(CopyStatus::StartFailed);
        }
    }
}
