// SPDX-License-Identifier: GPL-3.0-or-later

//! Screenshots from the bound key (F10 by default) or Back with the top
//! face button. The last game picture is saved on a worker thread, so a
//! slow disk never holds the window. Closing waits for a write in progress, so no partial file stays.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::{io, thread};

use pinch64_player::{Phase, screenshot};
use slint::ComponentHandle;

use crate::{AppWindow, PlayerMessages};

/// A screenshot being written. Dropping it, however the window ends, lets
/// the write finish first.
pub(super) struct Pending {
    result: Receiver<io::Result<PathBuf>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// A file name such as `game.z64` names the game without its extension.
fn game_name(label: &str) -> &str {
    const EXTENSIONS: [&str; 6] = [".z64", ".n64", ".v64", ".bin", ".zip", ".7z"];
    EXTENSIONS
        .iter()
        .find_map(|extension| {
            let split = label.len().checked_sub(extension.len())?;
            let (stem, tail) = (label.get(..split)?, label.get(split..)?);
            tail.eq_ignore_ascii_case(extension).then_some(stem)
        })
        .unwrap_or(label)
}

impl super::Desktop {
    pub(super) fn take_screenshot(&mut self, ui: &AppWindow) -> bool {
        if !matches!(self.view.phase, Phase::Playing | Phase::Paused) {
            return false;
        }
        // One write at a time. A quick second press is taken, not refused.
        if self.screenshot.is_some() {
            return true;
        }
        let text = ui.global::<PlayerMessages>();
        let Some(picture) = self.picture.clone() else {
            self.tell(text.get_no_picture());
            return true;
        };
        let wider = self.picture_wider;
        let profile = self.profile.clone();
        let game = game_name(&ui.get_game_name()).to_owned();
        let (send, receive) = mpsc::channel();
        let spawned = thread::Builder::new()
            .name("pinch64-screenshot".into())
            .spawn(move || {
                let bytes = picture.as_bytes();
                let size = (picture.width(), picture.height());
                let saved = screenshot::save(&profile, &game, size, wider, bytes);
                let _ = send.send(saved);
            });
        match spawned {
            Ok(worker) => {
                self.screenshot = Some(Pending {
                    result: receive,
                    worker: Some(worker),
                })
            }
            Err(_) => self.tell(text.get_screenshot_failed()),
        }
        true
    }

    /// Report a finished screenshot.
    pub(super) fn finish_screenshot(&mut self, ui: &AppWindow) {
        // Its result can wait for the player's return.
        if self.away.hides_menu() {
            return;
        }
        let Some(pending) = &self.screenshot else {
            return;
        };
        let saved = match pending.result.try_recv() {
            Err(TryRecvError::Empty) => return,
            Ok(saved) => saved.is_ok(),
            Err(TryRecvError::Disconnected) => false,
        };
        self.screenshot = None;
        // A write that ends after the game has nothing left to report to.
        if !matches!(self.view.phase, Phase::Playing | Phase::Paused) {
            return;
        }
        let text = ui.global::<PlayerMessages>();
        self.tell(if saved {
            text.get_screenshot_saved()
        } else {
            text.get_screenshot_failed()
        });
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn game_names_drop_only_cartridge_extensions() {
        use super::game_name;
        assert_eq!(game_name("crash.z64"), "crash");
        assert_eq!(game_name("Game (USA).Z64"), "Game (USA)");
        assert_eq!(game_name("Game (E) [v1.1]"), "Game (E) [v1.1]");
        assert_eq!(game_name("Game.zip"), "Game");
        assert_eq!(game_name("Game (USA).7z"), "Game (USA)");
        assert_eq!(game_name("é.n64"), "é");
        assert_eq!(game_name(".z64"), "");
    }
}
