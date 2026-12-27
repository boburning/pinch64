// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use pinch64_player::{Observation, Pending, Phase, Player};
use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, SharedString};

use super::{Desktop, folders};
use crate::report::{self, SaveError, Snapshot};
use crate::{AppWindow, ReportAction, ReportStep, ReportView};

mod graphics;
use graphics::Graphics;

enum Finished {
    Preview(String),
    /// With the name of the file, unless the player gave it.
    Save(Result<Option<String>, SaveError>),
}

/// Where a report goes.
enum Destination {
    File(PathBuf),
    /// A gamepad can't type a name.
    Folder(PathBuf),
}

#[derive(Default)]
pub(super) struct Diagnostics {
    graphics: Graphics,
    requested: Option<Instant>,
    job: Option<JoinHandle<Finished>>,
    panel: ReportView,
}

impl Drop for Diagnostics {
    fn drop(&mut self) {
        // Event-loop failure can abandon callbacks. Neither operation
        // needs the UI thread or the session worker to finish.
        if let Some(job) = self.job.take() {
            let _ = job.join();
        }
    }
}

impl Diagnostics {
    pub(super) fn showing(&self) -> bool {
        self.panel.step != ReportStep::Closed
    }

    pub(super) fn working(&self) -> bool {
        self.requested.is_some() || self.job.is_some()
    }

    pub(super) fn project(&self, ui: &AppWindow) -> bool {
        if ui.get_report() != self.panel {
            ui.set_report(self.panel.clone());
            return true;
        }
        false
    }

    pub(super) fn clear_focus(&mut self) {
        self.panel.return_focus = false;
    }

    fn dismiss(&mut self, focus: bool) {
        self.panel = ReportView {
            return_focus: focus,
            ..ReportView::default()
        };
    }

    fn begin(&mut self, ui: &AppWindow) {
        self.graphics.request(ui.window());
        self.requested = Some(Instant::now());
        self.panel = ReportView {
            step: ReportStep::Preparing,
            ..ReportView::default()
        };
    }

    fn can_save(&self, visible: &str) -> bool {
        !self.working() && !visible.is_empty() && self.panel.content.as_str() == visible
    }

    fn destination(&mut self, visible: &str, to: Option<Destination>) {
        if self.panel.step != ReportStep::Choosing || !self.can_save(visible) {
            return;
        }
        // RFD returns None both for cancellation and when a native chooser
        // fails. Neither is a successful save or a confirmed user decision.
        match to {
            Some(to) => self.write(to),
            None => self.panel.step = ReportStep::NoSelection,
        }
    }

    fn write(&mut self, to: Destination) {
        let content = self.panel.content.to_string();
        self.panel.step = ReportStep::Writing;
        let save = move || {
            Finished::Save(match to {
                Destination::File(path) => report::save(&path, &content).map(|()| None),
                Destination::Folder(folder) => report::save_in(&folder, &content).map(Some),
            })
        };
        match thread::Builder::new().spawn(save) {
            Ok(job) => self.job = Some(job),
            Err(_) => self.panel.step = ReportStep::WriteError,
        }
    }

    /// Keep an accepted write alive on close. A failed write deserves
    /// a visible result even if the user clicked Close during the write.
    pub(super) fn observe(
        &mut self,
        ui: &AppWindow,
        player: &Player,
        view: &Observation,
        closing: &mut bool,
    ) {
        if let Some(start) = self.requested {
            // The window can be minimized while waiting for the first
            // renderer callback. Never depend on another redraw to finish.
            if self.graphics.observed() || start.elapsed() >= Duration::from_secs(1) || *closing {
                self.requested = None;
                let sample =
                    Snapshot::capture(view, player.audio_queue(), self.graphics.read(ui.window()));
                match thread::Builder::new().spawn(move || Finished::Preview(sample.render())) {
                    Ok(job) => self.job = Some(job),
                    Err(_) => self.panel.step = ReportStep::Failed,
                }
            }
        }
        if self.job.as_ref().is_some_and(JoinHandle::is_finished) {
            let writing = self.panel.step == ReportStep::Writing;
            self.panel.step = match self.job.take().unwrap().join() {
                Ok(Finished::Preview(text)) => {
                    self.panel.content = text.into();
                    ReportStep::Preview
                }
                Ok(Finished::Save(Ok(name))) => {
                    self.panel.name = name.unwrap_or_default().into();
                    ReportStep::Saved
                }
                Ok(Finished::Save(Err(SaveError::AlreadyExists))) => ReportStep::Exists,
                Ok(Finished::Save(Err(SaveError::NeedsJson))) => ReportStep::NeedsJson,
                Ok(Finished::Save(Err(SaveError::WriteError))) => ReportStep::WriteError,
                Err(_) if writing => ReportStep::WriteError,
                Err(_) => ReportStep::Failed,
            };
            if writing && self.panel.step != ReportStep::Saved {
                *closing = false;
            }
        }
        if (*closing || view.phase == Phase::Playing) && !self.working() {
            self.dismiss(false);
        }
    }
}

/// Ask where to save the report.
async fn destination(
    state: &Weak<RefCell<Desktop>>,
    ui: &AppWindow,
    gamepad: bool,
) -> Option<Destination> {
    let text = ui.global::<crate::PlayerMessages>();
    if gamepad {
        let title = text.get_report_folder_title();
        return folders::pick_folder(state, ui, gamepad, title, folders::Want::Folder)
            .await
            .map(Destination::Folder);
    }
    let file = rfd::AsyncFileDialog::new()
        .set_parent(&ui.window().window_handle())
        .set_title(text.get_report_title().as_str())
        .add_filter(text.get_report_filter().as_str(), &["json"])
        .set_file_name("Pinch64-report.json")
        .save_file()
        .await?;
    Some(Destination::File(file.path().to_owned()))
}

impl Desktop {
    pub(super) fn report_action(
        state: &Rc<RefCell<Self>>,
        ui: &AppWindow,
        action: ReportAction,
        visible: SharedString,
    ) {
        let mut desktop = state.borrow_mut();
        if desktop.closing || desktop.picking || desktop.diagnostics.working() {
            return;
        }
        match action {
            ReportAction::Show
                if desktop.view.pending == Pending::None
                    && desktop.view.phase != Phase::Playing
                    && !desktop.diagnostics.showing()
                    && !desktop.gamepads.showing()
                    && !desktop.keyboard.showing()
                    && !desktop.setup.showing()
                    && !desktop.library.showing()
                    && !desktop.settings.showing()
                    && !desktop.rooms.showing()
                    && !desktop.rooms.menu()
                    && desktop.progress.page == super::progress::Page::Menu
                    && !desktop.progress.confirming() =>
            {
                desktop.clear_panel_focus();
                desktop.diagnostics.begin(ui);
                desktop.ensure_timer(ui);
            }
            ReportAction::Back if desktop.diagnostics.showing() => {
                desktop.diagnostics.dismiss(true)
            }
            ReportAction::Save if desktop.diagnostics.can_save(&visible) => {
                let gamepad = ui.get_by_gamepad();
                if !gamepad && !ui.window().has_winit_window() {
                    desktop.diagnostics.panel.step = ReportStep::NoDialog;
                    desktop.observe(ui, false);
                    return;
                }
                desktop.diagnostics.panel.step = ReportStep::Choosing;
                desktop.picking = true;
                desktop.publish_keys();
                drop(desktop);
                let parent = ui.clone_strong();
                let weak = Rc::downgrade(state);
                let task = Self::spawn_asker(state, gamepad, async move {
                    let to = destination(&weak, &parent, gamepad).await;
                    let Some(state) = weak.upgrade() else { return };
                    let mut desktop = state.borrow_mut();
                    desktop.picking = false;
                    if !desktop.closing {
                        desktop.diagnostics.destination(&visible, to);
                    }
                    desktop.observe(&parent, false);
                });
                desktop = state.borrow_mut();
                if task.is_err() {
                    desktop.picking = false;
                    desktop.diagnostics.panel.step = ReportStep::NoDialog;
                }
            }
            _ => return,
        }
        desktop.observe(ui, false);
    }
}
