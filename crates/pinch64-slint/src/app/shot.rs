// SPDX-License-Identifier: GPL-3.0-or-later

//! Screenshots from F10 or Back with Y. The last game picture is saved on
//! a worker thread, so a slow disk never holds the window.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::{io, thread};

use pinch64_player::{Phase, screenshot};
use slint::{ComponentHandle, Rgba8Pixel, SharedPixelBuffer};

use crate::{AppWindow, PlayerMessages};

/// A screenshot being written.
pub(super) type Pending = Receiver<io::Result<PathBuf>>;

/// A file name such as `game.z64` names the game without its extension.
fn game_name(label: &str) -> &str {
    const EXTENSIONS: [&str; 5] = [".z64", ".n64", ".v64", ".bin", ".zip"];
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
    /// Keep the latest game picture for a screenshot.
    pub(super) fn keep_picture(&mut self, picture: Option<SharedPixelBuffer<Rgba8Pixel>>) {
        self.picture = picture;
    }

    pub(super) fn take_screenshot(&mut self, ui: &AppWindow) -> bool {
        if !matches!(self.view.phase, Phase::Playing | Phase::Paused) || self.screenshot.is_some() {
            return false;
        }
        let text = ui.global::<PlayerMessages>();
        let Some(picture) = self.picture.clone() else {
            self.tell(text.get_no_picture());
            return true;
        };
        let profile = self.profile.clone();
        let game = game_name(&ui.get_game_name()).to_owned();
        let (send, receive) = mpsc::channel();
        let spawned = thread::Builder::new()
            .name("pinch64-screenshot".into())
            .spawn(move || {
                let bytes = picture.as_bytes();
                let saved =
                    screenshot::save(&profile, &game, picture.width(), picture.height(), bytes);
                let _ = send.send(saved);
            });
        match spawned {
            Ok(_) => self.screenshot = Some(receive),
            Err(_) => self.tell(text.get_screenshot_failed()),
        }
        true
    }

    /// Report a finished screenshot.
    pub(super) fn finish_screenshot(&mut self, ui: &AppWindow) {
        let Some(pending) = &self.screenshot else {
            return;
        };
        let saved = match pending.try_recv() {
            Err(TryRecvError::Empty) => return,
            Ok(saved) => saved.is_ok(),
            Err(TryRecvError::Disconnected) => false,
        };
        self.screenshot = None;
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
        assert_eq!(game_name("é.n64"), "é");
        assert_eq!(game_name(".z64"), "");
    }
}
