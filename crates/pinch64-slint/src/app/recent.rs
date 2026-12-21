// SPDX-License-Identifier: GPL-3.0-or-later

//! Home lists the games that recently started a session. A game that is
//! missing now, say on an unplugged drive, stays listed until forgotten.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::thread::JoinHandle;

use pinch64_player::{Pending, Phase, Recent};
use slint::{Model, ModelRc, VecModel};

use crate::RecentGame;

pub(super) struct Recents {
    recent: Recent,
    found: Vec<bool>,
    readable: bool,
    /// The game of the last accepted ordinary open, until it plays or ends.
    starting: Option<PathBuf>,
    /// Remembering a game waits for storage, so it runs off the event
    /// thread. One write at a time keeps the order of sessions.
    writing: Option<JoinHandle<()>>,
    rows: Rc<VecModel<RecentGame>>,
}

impl Recents {
    pub(super) fn load(profile: &Path) -> Self {
        let (recent, readable) = match Recent::load(profile) {
            Ok(recent) => (recent, true),
            Err(_) => (Recent::default(), false),
        };
        let mut recents = Self {
            recent,
            found: Vec::new(),
            readable,
            starting: None,
            writing: None,
            rows: Rc::default(),
        };
        recents.refresh();
        recents
    }

    pub(super) fn readable(&self) -> bool {
        self.readable
    }

    pub(super) fn games(&self) -> &[PathBuf] {
        self.recent.games()
    }

    /// As of the last check.
    pub(super) fn found(&self, row: usize) -> bool {
        self.found.get(row) == Some(&true)
    }

    /// Check again which games are there, such as after a drive returns.
    /// True when that changed. Each check can wait on a slow drive, so this
    /// runs only at startup, on returning Home and when a row is chosen.
    pub(super) fn refresh(&mut self) -> bool {
        let found: Vec<bool> = self.games().iter().map(|game| game.is_file()).collect();
        let changed = found != self.found;
        self.found = found;
        changed
    }

    /// Any accepted open replaces the last one. Only an ordinary open
    /// names its game, which is remembered once its session starts.
    pub(super) fn opening(&mut self, game: Option<PathBuf>) {
        self.starting = game;
    }

    /// Follow one observation. True when the list changed.
    pub(super) fn observe(&mut self, profile: &Path, phase: Phase, pending: Pending) -> bool {
        match phase {
            _ if self.starting.is_none() || !self.readable => false,
            Phase::Playing | Phase::Paused => {
                let game = self.starting.take().expect("checked above");
                self.recent = self.recent.with(&game);
                self.refresh();
                let profile = profile.to_owned();
                let previous = self.writing.take();
                self.writing = std::thread::Builder::new()
                    .name("recent games".into())
                    .spawn(move || {
                        if let Some(previous) = previous {
                            let _ = previous.join();
                        }
                        // History is best effort. Until the player exits, Home
                        // can list a game that storage refused.
                        let _ = Recent::add(&profile, &game);
                    })
                    .ok();
                true
            }
            Phase::Home if pending != Pending::None => false,
            // A failed or cancelled open, or a start that never played.
            _ => {
                self.starting = None;
                false
            }
        }
    }

    /// Finish remembering the last game before the player exits.
    pub(super) fn finish(&mut self) {
        if let Some(writing) = self.writing.take() {
            let _ = writing.join();
        }
    }

    pub(super) fn forget(&mut self, profile: &Path, row: usize) -> bool {
        let Some(game) = self.games().get(row).cloned() else {
            return false;
        };
        self.finish();
        // The list stays as shown when the profile can't take a change.
        let Ok(recent) = Recent::forget(profile, &game) else {
            return false;
        };
        self.recent = recent;
        self.refresh();
        // Rebuild every row, so the one that takes focus is created anew
        // even if another player added a game in the meantime.
        self.rows.set_vec(self.rows());
        true
    }

    /// One model for the window. Rows that stay the same keep their
    /// elements, so keyboard focus stays on them.
    pub(super) fn model(&self) -> ModelRc<RecentGame> {
        ModelRc::from(self.rows.clone())
    }

    pub(super) fn project(&self) {
        let rows = self.rows();
        if rows.len() == self.rows.row_count() {
            for (index, row) in rows.into_iter().enumerate() {
                if self.rows.row_data(index).as_ref() != Some(&row) {
                    self.rows.set_row_data(index, row);
                }
            }
        } else {
            self.rows.set_vec(rows);
        }
    }

    fn rows(&self) -> Vec<RecentGame> {
        let name = |game: &Path| {
            game.file_name()
                .unwrap_or(game.as_os_str())
                .to_string_lossy()
                .into_owned()
        };
        let folder = |game: &Path| {
            game.parent()
                .map(|folder| folder.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let games = self.games();
        games
            .iter()
            .zip(&self.found)
            .map(|(game, &found)| {
                let shown = name(game);
                // Name the folder when two games share a file name.
                let shared = games.iter().filter(|other| name(other) == shown).count() > 1;
                let place = folder(game);
                let label = if shared {
                    let last = game
                        .parent()
                        .and_then(Path::file_name)
                        .map(|f| f.to_string_lossy().into_owned())
                        .unwrap_or_else(|| place.clone());
                    format!("{shown} ({last})")
                } else {
                    shown
                };
                RecentGame {
                    label: label.into(),
                    folder: place.into(),
                    found,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::Model;

    fn rows(recents: &Recents) -> Vec<(String, bool)> {
        recents.project();
        recents
            .model()
            .iter()
            .map(|game| (game.label.to_string(), game.found))
            .collect()
    }

    #[test]
    fn only_a_started_session_is_remembered() {
        let directory = tempfile::tempdir().unwrap();
        let profile = &directory.path().join("profile");
        let game = directory.path().join("game.z64");
        std::fs::write(&game, b"").unwrap();
        let mut recents = Recents::load(profile);
        assert!(recents.readable() && recents.games().is_empty());

        // A failed or cancelled open leaves the list alone, and so does a
        // start that stopped before any play.
        for end in [Phase::Home, Phase::Interrupted] {
            recents.opening(Some(game.clone()));
            assert!(!recents.observe(profile, Phase::Home, Pending::Opening));
            assert!(!recents.observe(profile, end, Pending::None));
            assert!(!recents.observe(profile, Phase::Playing, Pending::None));
        }
        assert!(!profile.exists());

        // An open that failed before the first observation leaves nothing
        // for the next open that is not ordinary, such as Open paused.
        recents.opening(Some(game.clone()));
        assert!(!recents.observe(profile, Phase::Home, Pending::None));
        recents.opening(None);
        assert!(!recents.observe(profile, Phase::Home, Pending::Opening));
        assert!(!recents.observe(profile, Phase::Paused, Pending::None));
        assert!(!profile.exists());

        recents.opening(Some(game.clone()));
        assert!(!recents.observe(profile, Phase::Home, Pending::Choosing));
        assert!(recents.observe(profile, Phase::Paused, Pending::None));
        assert_eq!(recents.games(), std::slice::from_ref(&game));
        assert_eq!(rows(&recents), [("game.z64".into(), true)]);
        // A restart in the same session adds nothing new.
        assert!(!recents.observe(profile, Phase::Playing, Pending::None));
        // The game is written off the event thread.
        recents.finish();
        assert_eq!(Recents::load(profile).games(), [game]);
    }

    #[test]
    fn a_missing_game_stays_listed_until_forgotten() {
        let directory = tempfile::tempdir().unwrap();
        let profile = &directory.path().join("profile");
        let one = directory.path().join("one");
        let two = directory.path().join("two");
        std::fs::create_dir_all(&one).unwrap();
        std::fs::create_dir_all(&two).unwrap();
        let (first, second) = (one.join("game.z64"), two.join("game.z64"));
        std::fs::write(&first, b"").unwrap();
        std::fs::write(&second, b"").unwrap();
        Recent::add(profile, &first).unwrap();
        Recent::add(profile, &second).unwrap();
        let mut recents = Recents::load(profile);
        // Two games with one file name show their folders.
        assert_eq!(
            rows(&recents),
            [
                ("game.z64 (two)".into(), true),
                ("game.z64 (one)".into(), true)
            ]
        );
        assert_eq!(
            recents.model().row_data(1).unwrap().folder,
            one.to_string_lossy().as_ref()
        );
        assert!(!recents.refresh());
        std::fs::remove_file(&second).unwrap();
        assert!(recents.refresh());
        assert_eq!(rows(&recents)[0], ("game.z64 (two)".into(), false));
        // It is back, say on a returned drive.
        std::fs::write(&second, b"").unwrap();
        assert!(recents.refresh());
        assert!(rows(&recents)[0].1);
        assert!(recents.forget(profile, 0));
        assert_eq!(rows(&recents), [("game.z64".into(), true)]);
        assert_eq!(Recents::load(profile).games(), [first]);
        assert!(!recents.forget(profile, 1));
    }

    #[test]
    fn an_unreadable_list_shows_nothing_and_stays_as_it_was() {
        let directory = tempfile::tempdir().unwrap();
        let profile = directory.path();
        let path = profile.join("recent.bin");
        std::fs::write(&path, b"damaged").unwrap();
        let game = profile.join("game.z64");
        std::fs::write(&game, b"").unwrap();
        let mut recents = Recents::load(profile);
        assert!(!recents.readable() && recents.games().is_empty());
        recents.opening(Some(game));
        assert!(!recents.observe(profile, Phase::Playing, Pending::None));
        recents.finish();
        assert!(!recents.readable());
        assert_eq!(std::fs::read(&path).unwrap(), b"damaged");
    }
}
