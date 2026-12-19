// SPDX-License-Identifier: GPL-3.0-or-later

//! Each picker owns one launch request. Neither the next picker, a dropped
//! file nor a command-line game can inherit its save timing or startup state.

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use slint::{ComponentHandle, SharedString, winit_030::WinitWindowAccessor};

use super::Desktop;
use crate::{AppWindow, PlayerMessages, SetupAction};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Launch {
    Play,
    Paused,
    Buffered,
}

impl Desktop {
    pub(super) fn open(&mut self, ui: &AppWindow, path: PathBuf, launch: Launch) {
        if !self.idle() {
            return;
        }
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        self.message = SharedString::default();
        if self.player.open(
            path,
            self.profile.clone(),
            None,
            launch != Launch::Play,
            launch == Launch::Buffered,
        ) {
            self.setup.launched(launch);
            ui.set_game_name(name.into());
            self.ensure_timer(ui);
        } else {
            self.message = ui.global::<PlayerMessages>().get_open_failed();
        }
        self.observe(ui, false);
    }

    pub(super) fn pick(
        state: &Rc<RefCell<Self>>,
        ui: &AppWindow,
        setup: Option<(SetupAction, SharedString)>,
    ) {
        let mut desktop = state.borrow_mut();
        if desktop.closing || desktop.picking {
            return;
        }
        let mode = if let Some((action, key)) = setup {
            let desktop = &mut *desktop;
            let Some(mode) = desktop.setup.begin_launch(&desktop.view, action, key) else {
                return;
            };
            mode
        } else if desktop.idle() {
            Launch::Play
        } else {
            return;
        };
        desktop.picking = true;
        desktop.message = SharedString::default();
        desktop.menu.invalidate();
        desktop.publish_keys();
        desktop.observe(ui, false);
        if !ui.window().has_winit_window() {
            desktop.finish_pick(ui, mode, Err(()));
            return;
        }
        let messages = ui.global::<PlayerMessages>();
        let title = match mode {
            Launch::Play => messages.get_open_title(),
            Launch::Paused => messages.get_paused_title(),
            Launch::Buffered => messages.get_buffered_title(),
        };
        let games = messages.get_game_filter();
        let all = messages.get_all_files();
        // rfd copies the raw handles. Retain the actual owner until the dialog
        // resolves. Closing the window during a pick invalidates the selection.
        let parent = ui.clone_strong();
        let weak = Rc::downgrade(state);
        let task = slint::spawn_local(async move {
            let file = rfd::AsyncFileDialog::new()
                .set_parent(&parent.window().window_handle())
                .set_title(title.as_str())
                .add_filter(games.as_str(), &["z64", "n64", "v64", "zip"])
                .add_filter(all.as_str(), &["*"])
                .pick_file()
                .await;
            if let Some(state) = weak.upgrade() {
                state.borrow_mut().finish_pick(
                    &parent,
                    mode,
                    Ok(file.map(|f| f.path().to_owned())),
                );
            }
        });
        if task.is_err() {
            desktop.finish_pick(ui, mode, Err(()));
        }
    }

    fn finish_pick(&mut self, ui: &AppWindow, mode: Launch, file: Result<Option<PathBuf>, ()>) {
        self.picking = false;
        self.menu.invalidate();
        if !self.closing && (mode == Launch::Play || self.setup.finish_launch(&self.view, &file)) {
            match file {
                Ok(Some(path)) if self.idle() => {
                    self.open(ui, path, mode);
                    return;
                }
                Err(()) if mode == Launch::Play => {
                    self.message = ui.global::<PlayerMessages>().get_picker_failed()
                }
                _ => {}
            }
        }
        self.observe(ui, false);
    }
}
