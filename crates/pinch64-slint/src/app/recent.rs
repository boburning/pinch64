// SPDX-License-Identifier: GPL-3.0-or-later

//! Home lists the games that recently started a session. A game that is
//! missing now, say on an unplugged drive, stays listed until forgotten.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;

use pinch64_player::{Pending, Phase, Recent};
use slint::{Model, ModelRc, VecModel};

use crate::RecentGame;

pub(super) fn file_label(game: &Path) -> String {
    game.file_name()
        .unwrap_or(game.as_os_str())
        .to_string_lossy()
        .into_owned()
}

type Probe = Arc<dyn Fn(&Path) -> bool + Send + Sync>;

/// Looks for files without waiting for them. A dead network drive can hold
/// one look for minutes, so each has its own thread and nothing joins it.
/// There is one look at a time for each file.
struct Checks {
    probe: Probe,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// Files being looked for, and whether to look again instead of
    /// believing this answer.
    waiting: Vec<(PathBuf, bool)>,
    answers: mpsc::Receiver<(PathBuf, bool)>,
    answer: mpsc::Sender<(PathBuf, bool)>,
}

impl Checks {
    fn new(probe: Probe, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let (answer, answers) = mpsc::channel();
        Self {
            probe,
            wake,
            waiting: Vec::new(),
            answers,
            answer,
        }
    }

    fn look(&mut self, file: &Path) {
        if self.doubt(file) {
            return;
        }
        let (probe, wake, answer) = (self.probe.clone(), self.wake.clone(), self.answer.clone());
        let path = file.to_owned();
        let started = std::thread::Builder::new()
            .name("file check".into())
            .spawn(move || {
                let found = probe(&path);
                // The player may have closed since.
                if answer.send((path, found)).is_ok() {
                    wake();
                }
            });
        if started.is_ok() {
            self.waiting.push((file.to_owned(), false));
        }
    }

    /// Something newer than a look under way is known, so its answer would
    /// be stale. True when there is such a look.
    fn doubt(&mut self, file: &Path) -> bool {
        let waiting = self.waiting.iter_mut().find(|(waiting, _)| waiting == file);
        waiting.map(|(_, again)| *again = true).is_some()
    }

    /// The next answer, None once there is no other yet. A doubted look has
    /// no result and is worth repeating if the file still matters.
    fn answered(&mut self) -> Option<(PathBuf, Option<bool>)> {
        let (file, found) = self.answers.try_recv().ok()?;
        let index = self
            .waiting
            .iter()
            .position(|(waiting, _)| *waiting == file)?;
        let (_, again) = self.waiting.swap_remove(index);
        Some((file, (!again).then_some(found)))
    }
}

pub(super) struct Recents {
    recent: Recent,
    /// Games whose last check found no file. Others are taken as there.
    missing: Vec<PathBuf>,
    checks: Checks,
    readable: bool,
    /// The game of the last accepted ordinary open, until it plays or ends.
    starting: Option<PathBuf>,
    /// Remembering a game waits for storage, so it runs off the event
    /// thread. One write at a time keeps the order of sessions.
    writing: Option<JoinHandle<()>>,
    rows: Rc<VecModel<RecentGame>>,
}

impl Recents {
    /// `wake` runs on another thread once a file check has an answer.
    pub(super) fn load(profile: &Path, wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self::with_probe(profile, Arc::new(Path::is_file), Arc::new(wake))
    }

    fn with_probe(profile: &Path, probe: Probe, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let (recent, readable) = match Recent::load(profile) {
            Ok(recent) => (recent, true),
            Err(_) => (Recent::default(), false),
        };
        let mut recents = Self {
            recent,
            missing: Vec::new(),
            checks: Checks::new(probe, wake),
            readable,
            starting: None,
            writing: None,
            rows: Rc::default(),
        };
        recents.look();
        recents
    }

    pub(super) fn readable(&self) -> bool {
        self.readable
    }

    pub(super) fn games(&self) -> &[PathBuf] {
        self.recent.games()
    }

    /// Look again for every game, such as after a drive returns. Answers
    /// arrive through `observe`.
    pub(super) fn look(&mut self) {
        for game in self.recent.games() {
            self.checks.look(game);
        }
    }

    /// Take the answers so far. True when a row changed.
    fn answered(&mut self) -> bool {
        let mut changed = false;
        while let Some((game, found)) = self.checks.answered() {
            let listed = self.games().contains(&game);
            let Some(found) = found else {
                if listed {
                    self.checks.look(&game);
                }
                continue;
            };
            let known = self.missing.iter().position(|missing| *missing == game);
            match known {
                Some(index) if found => {
                    self.missing.remove(index);
                    changed = true;
                }
                None if !found && listed => {
                    self.missing.push(game);
                    changed = true;
                }
                _ => {}
            }
        }
        changed
    }

    /// Any accepted open replaces the last one. Only an ordinary open
    /// names its game, which is remembered once its session starts.
    pub(super) fn opening(&mut self, game: Option<PathBuf>) {
        self.starting = game;
    }

    /// Follow one observation. True when the list changed.
    pub(super) fn observe(&mut self, profile: &Path, phase: Phase, pending: Pending) -> bool {
        let answered = self.answered();
        match phase {
            _ if self.starting.is_none() || !self.readable => answered,
            Phase::Playing | Phase::Paused => {
                let game = self.starting.take().expect("checked above");
                self.recent = self.recent.with(&game);
                // It has just been read, whatever an older look still finds.
                self.checks.doubt(&game);
                self.missing.retain(|missing| *missing != game);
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
            Phase::Home if pending != Pending::None => answered,
            // A failed or cancelled open, or a start that never played.
            _ => {
                if let Some(game) = self.starting.take()
                    && self.games().contains(&game)
                {
                    self.checks.look(&game);
                }
                answered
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
        self.checks.doubt(&game);
        self.missing.retain(|missing| *missing != game);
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
        let name = |game: &Path| file_label(game);
        let folder = |game: &Path| {
            game.parent()
                .map(|folder| folder.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let games = self.games();
        games
            .iter()
            .map(|game| {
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
                    found: !self.missing.contains(game),
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::Model;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn load(profile: &Path) -> Recents {
        Recents::load(profile, || {})
    }

    /// Wait for the background checks. True when a row changed.
    fn checked(recents: &mut Recents) -> bool {
        let mut changed = false;
        for _ in 0..1000 {
            changed |= recents.answered();
            if recents.checks.waiting.is_empty() {
                return changed;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("a file check never answered");
    }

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
        let mut recents = load(profile);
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
        assert_eq!(load(profile).games(), [game]);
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
        let mut recents = load(profile);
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
        assert!(!checked(&mut recents));
        std::fs::remove_file(&second).unwrap();
        recents.look();
        assert!(checked(&mut recents));
        assert_eq!(rows(&recents)[0], ("game.z64 (two)".into(), false));
        // It is back, say on a returned drive.
        std::fs::write(&second, b"").unwrap();
        recents.look();
        assert!(checked(&mut recents));
        assert!(rows(&recents)[0].1);
        // An open that failed looks again for its game alone.
        std::fs::remove_file(&second).unwrap();
        recents.opening(Some(second.clone()));
        recents.observe(profile, Phase::Home, Pending::Opening);
        assert!(recents.checks.waiting.is_empty());
        recents.observe(profile, Phase::Home, Pending::None);
        assert_eq!(recents.checks.waiting, [(second, false)]);
        assert!(checked(&mut recents));
        assert!(recents.forget(profile, 0));
        assert_eq!(rows(&recents), [("game.z64".into(), true)]);
        assert_eq!(load(profile).games(), [first]);
        assert!(!recents.forget(profile, 1));
    }

    /// A list whose first game sits on a drive that answers only when told.
    fn stuck(profile: &Path) -> (Recents, mpsc::Sender<bool>, Arc<AtomicUsize>) {
        Recent::add(profile, &profile.join("gone.z64")).unwrap();
        let dead = profile.join("stuck.z64");
        Recent::add(profile, &dead).unwrap();
        let (release, held) = mpsc::channel();
        let held = std::sync::Mutex::new(held);
        let looks = Arc::new(AtomicUsize::new(0));
        let counted = looks.clone();
        let probe = move |file: &Path| {
            file == dead && {
                counted.fetch_add(1, Ordering::SeqCst);
                held.lock().unwrap().recv().unwrap_or(false)
            }
        };
        let mut recents = Recents::with_probe(profile, Arc::new(probe), Arc::new(|| {}));
        for _ in 0..1000 {
            recents.answered();
            if recents.checks.waiting.len() == 1 && looks.load(Ordering::SeqCst) == 1 {
                return (recents, release, looks);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the other game never got its answer");
    }

    #[test]
    fn one_dead_drive_holds_up_nothing_else() {
        let directory = tempfile::tempdir().unwrap();
        let profile = directory.path();
        let (mut recents, release, looks) = stuck(profile);
        // The other game has its answer. The stuck one keeps its row as it
        // was, and looking again starts no second wait for it.
        assert_eq!(
            rows(&recents),
            [("stuck.z64".into(), true), ("gone.z64".into(), false)]
        );
        recents.look();
        recents.look();
        assert_eq!(looks.load(Ordering::SeqCst), 1);
        // The looks asked for since then become one, after this answer.
        release.send(true).unwrap();
        release.send(false).unwrap();
        checked(&mut recents);
        assert_eq!(looks.load(Ordering::SeqCst), 2);
        assert_eq!(rows(&recents)[0], ("stuck.z64".into(), false));
        // Forgetting a game does not wait for its look, whose late answer
        // no longer matters.
        recents.look();
        assert!(recents.forget(profile, 0));
        release.send(false).unwrap();
        checked(&mut recents);
        assert_eq!(looks.load(Ordering::SeqCst), 3);
        assert_eq!(rows(&recents), [("gone.z64".into(), false)]);
        assert_eq!(recents.missing, [profile.join("gone.z64")]);
    }

    #[test]
    fn a_look_older_than_the_last_session_is_not_believed() {
        let directory = tempfile::tempdir().unwrap();
        let profile = directory.path();
        let (mut recents, release, looks) = stuck(profile);
        recents.opening(Some(profile.join("stuck.z64")));
        assert!(recents.observe(profile, Phase::Playing, Pending::None));
        release.send(false).unwrap();
        release.send(true).unwrap();
        checked(&mut recents);
        assert_eq!(looks.load(Ordering::SeqCst), 2);
        assert_eq!(rows(&recents)[0], ("stuck.z64".into(), true));
        recents.finish();
    }

    #[test]
    fn an_unreadable_list_shows_nothing_and_stays_as_it_was() {
        let directory = tempfile::tempdir().unwrap();
        let profile = directory.path();
        let path = profile.join("recent.bin");
        std::fs::write(&path, b"damaged").unwrap();
        let game = profile.join("game.z64");
        std::fs::write(&game, b"").unwrap();
        let mut recents = load(profile);
        assert!(!recents.readable() && recents.games().is_empty());
        recents.opening(Some(game));
        assert!(!recents.observe(profile, Phase::Playing, Pending::None));
        recents.finish();
        assert!(!recents.readable());
        assert_eq!(std::fs::read(&path).unwrap(), b"damaged");
    }
}
