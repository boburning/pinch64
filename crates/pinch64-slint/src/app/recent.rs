// SPDX-License-Identifier: GPL-3.0-or-later

//! Home lists the games that recently started a session. A game that is
//! missing now, say on an unplugged drive, stays listed until forgotten.

use std::path::{Path, PathBuf};

use pinch64_player::{Pending, Phase, Recent};
use slint::{ModelRc, VecModel};

use crate::RecentGame;

pub(super) struct Recents {
    games: Vec<PathBuf>,
    found: Vec<bool>,
    readable: bool,
    /// An accepted open, and whether the worker has shown it pending.
    starting: Option<(PathBuf, bool)>,
}

impl Recents {
    pub(super) fn load(profile: &Path) -> Self {
        let (games, readable) = match Recent::load(profile) {
            Ok(recent) => (recent.games().to_vec(), true),
            Err(_) => (Vec::new(), false),
        };
        let mut recents = Self {
            games,
            found: Vec::new(),
            readable,
            starting: None,
        };
        recents.refresh();
        recents
    }

    pub(super) fn readable(&self) -> bool {
        self.readable
    }

    pub(super) fn games(&self) -> &[PathBuf] {
        &self.games
    }

    /// Check again which games are there, such as after a drive returns.
    /// True when that changed.
    pub(super) fn refresh(&mut self) -> bool {
        let found: Vec<bool> = self.games.iter().map(|game| game.is_file()).collect();
        let changed = found != self.found;
        self.found = found;
        changed
    }

    /// The worker accepted this game. Only a session that starts adds it.
    pub(super) fn opening(&mut self, game: PathBuf) {
        self.starting = Some((game, false));
    }

    /// Follow one observation. True when the list changed.
    pub(super) fn observe(&mut self, profile: &Path, phase: Phase, pending: Pending) -> bool {
        let Some((_, seen)) = &mut self.starting else {
            return false;
        };
        match phase {
            Phase::Playing | Phase::Paused => {
                let (game, _) = self.starting.take().expect("checked above");
                self.store(Recent::add(profile, &game))
            }
            Phase::Home if pending != Pending::None => {
                *seen = true;
                false
            }
            // A command-line open can wait for the window before it shows
            // as pending. Anything else on Home means it failed or was
            // cancelled, and an interrupted start never played.
            Phase::Home if !*seen => false,
            _ => {
                self.starting = None;
                false
            }
        }
    }

    pub(super) fn forget(&mut self, profile: &Path, row: usize) -> bool {
        let Some(game) = self.games.get(row).cloned() else {
            return false;
        };
        self.store(Recent::forget(profile, &game))
    }

    fn store<E>(&mut self, written: Result<Recent, E>) -> bool {
        // The list stays as shown when the profile can't take a change.
        let Ok(recent) = written else {
            return false;
        };
        self.games = recent.games().to_vec();
        self.readable = true;
        self.refresh();
        true
    }

    pub(super) fn project(&self) -> ModelRc<RecentGame> {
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
        let rows = self
            .games
            .iter()
            .zip(&self.found)
            .map(|(game, &found)| {
                let shown = name(game);
                // Name the folder when two games share a file name.
                let shared = self
                    .games
                    .iter()
                    .filter(|other| name(other) == shown)
                    .count()
                    > 1;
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
            .collect::<Vec<_>>();
        ModelRc::new(VecModel::from(rows))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::Model;

    fn rows(recents: &Recents) -> Vec<(String, bool)> {
        let model = recents.project();
        model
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
            recents.opening(game.clone());
            assert!(!recents.observe(profile, Phase::Home, Pending::Opening));
            assert!(!recents.observe(profile, end, Pending::None));
            assert!(!recents.observe(profile, Phase::Playing, Pending::None));
        }
        assert!(!profile.exists());

        // A command-line open can show Home before it shows as pending.
        recents.opening(game.clone());
        assert!(!recents.observe(profile, Phase::Home, Pending::None));
        assert!(recents.observe(profile, Phase::Paused, Pending::None));
        assert_eq!(recents.games(), std::slice::from_ref(&game));
        assert_eq!(rows(&recents), [("game.z64".into(), true)]);
        // A restart in the same session adds nothing new.
        assert!(!recents.observe(profile, Phase::Playing, Pending::None));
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
            recents.project().row_data(1).unwrap().folder,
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
        recents.opening(game);
        assert!(!recents.observe(profile, Phase::Playing, Pending::None));
        assert!(!recents.readable());
        assert_eq!(std::fs::read(&path).unwrap(), b"damaged");
    }
}
