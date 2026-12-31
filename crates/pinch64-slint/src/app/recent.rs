// SPDX-License-Identifier: GPL-3.0-or-later

//! Home lists the games that recently started a session. A game that is
//! missing now, say on an unplugged drive, stays listed until forgotten.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;

use pinch64_player::{
    AddOn, GameStart as Chosen, Observation, Pending, Phase, Picture, Played, Recent,
    can_resume_recent,
};
use slint::{Model, ModelRc, VecModel};

use super::artwork::{Job, Look, Pictures, Wake};
use crate::{
    AppWindow, GameStart, MissingFile, PictureState, RecentGame, RecentPicture, SwitchGame,
};

pub(super) fn file_label(game: &Path) -> String {
    game.file_name()
        .unwrap_or(game.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// A game's own file, and its patch and cheat file.
fn files(game: &Played) -> impl Iterator<Item = &Path> {
    std::iter::once(&*game.path).chain(game.add_on.iter().flat_map(AddOn::files))
}

/// The player's own picture is for the game without a patch, which can make
/// another game of it.
fn look(game: &Played) -> Look {
    let add_on = game.add_on.as_ref();
    let own = add_on.and_then(AddOn::patch).map_or(game.digest, |_| None);
    Look {
        own,
        played: own.or(game.patched),
        cheats: add_on.and_then(AddOn::cheats).is_some(),
    }
}

/// A picture can be shared across several rows with different cartridges.
/// Retain file choices but avoid copying lists of enabled cheats for this check.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Offer {
    image: Look,
    patch: Option<PathBuf>,
    cheats: Option<PathBuf>,
    transfers: pinch64_player::recent::Transfers,
}

fn offer(game: &Played) -> Offer {
    let add_on = game.add_on.as_ref();
    Offer {
        image: look(game),
        patch: add_on.and_then(AddOn::patch).map(Path::to_owned),
        cheats: add_on.and_then(AddOn::cheats).map(Path::to_owned),
        transfers: game.transfers.clone(),
    }
}

impl From<Chosen> for GameStart {
    fn from(start: Chosen) -> Self {
        match start {
            Chosen::LikeOthers => Self::LikeOthers,
            Chosen::LeftOff => Self::LeftOff,
            Chosen::Beginning => Self::Beginning,
        }
    }
}

/// Rows that stay keep their elements, and with them the keyboard focus.
fn update<T: Clone + PartialEq + 'static>(shown: &VecModel<T>, rows: Vec<T>) {
    if rows.len() != shown.row_count() {
        shown.set_vec(rows);
        return;
    }
    for (index, row) in rows.into_iter().enumerate() {
        if shown.row_data(index).as_ref() != Some(&row) {
            shown.set_row_data(index, row);
        }
    }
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

    fn looking(&self, file: &Path) -> bool {
        self.waiting.iter().any(|(waiting, _)| waiting == file)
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
    /// Whether a missing game is worth one look through the games folder.
    search: bool,
    /// The game of the last accepted ordinary open, until it joins the list or ends,
    /// and whether it was picked from several in an archive. Its digest comes
    /// with its session.
    starting: Option<(Played, bool)>,
    /// The game in play, if it is one to come back to.
    playing: Option<Played>,
    /// The list was empty when this game joined it.
    first: bool,
    /// Remembering a game waits for storage, so it runs off the event
    /// thread. One write at a time keeps the order of sessions.
    writing: Option<JoinHandle<()>>,
    rows: Rc<VecModel<RecentGame>>,
    /// The rows without the game in play.
    others: Rc<VecModel<SwitchGame>>,
    pictures: Pictures,
    /// The game whose picture Home shows, if it is not the latest.
    looked_at: Option<Played>,
    /// The games to offer going on in and where they start when they open, as
    /// of the last look, and the look under way. Opening the game checks again.
    going_on: Vec<(Offer, Chosen)>,
    going_on_look: Option<Job<(), Vec<(Offer, Chosen)>>>,
    profile: PathBuf,
    wake: Wake,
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
        let pictures = Pictures::new(profile, wake.clone());
        let checks = Checks::new(probe, wake.clone());
        let mut recents = Self {
            recent,
            missing: Vec::new(),
            checks,
            readable,
            search: false,
            starting: None,
            playing: None,
            first: false,
            writing: None,
            rows: Rc::default(),
            others: Rc::default(),
            pictures,
            looked_at: None,
            going_on: Vec::new(),
            going_on_look: None,
            profile: profile.to_owned(),
            wake,
        };
        recents.look();
        recents
    }

    pub(super) fn readable(&self) -> bool {
        self.readable
    }

    pub(super) fn games(&self) -> &[Played] {
        self.recent.games()
    }

    fn lists(&self, path: &Path) -> bool {
        self.games()
            .iter()
            .any(|game| files(game).any(|file| file == path))
    }

    /// Look again for every game, such as after a drive returns. Answers
    /// arrive through `observe`.
    pub(super) fn look(&mut self) {
        self.search = true;
        for file in self.recent.games().iter().flat_map(files) {
            self.checks.look(file);
        }
        let games: Vec<_> = self.games().iter().map(offer).collect();
        let profile = self.profile.clone();
        let find = move || {
            let games = games.into_iter().filter_map(|game| {
                let played = game.image.played?;
                // One that can't be used counts as none.
                let start = || Chosen::load(&profile, played).unwrap_or_default();
                can_resume_recent(&profile, &played, game.image.cheats, Some(&game.transfers))
                    .then(|| (game, start()))
            });
            games.collect()
        };
        self.going_on_look = Some(Job::start((), self.wake.clone(), find));
    }

    pub(super) fn going_on_pending(&self) -> bool {
        self.going_on_look.is_some()
    }

    /// This offered point failed a closer check. A new look can offer it
    /// again; for now only a new, explicit choice of Beginning may use it.
    pub(super) fn refuse_left_off(&mut self, game: &Played) {
        let refused = offer(game);
        self.going_on.retain(|(offered, _)| *offered != refused);
        self.project();
    }

    /// The game of a row that offers to go on from where it ended last, and
    /// the digest that it was played with.
    pub(super) fn left_off(&self, row: usize) -> Option<(Played, [u8; 32])> {
        let game = self.games().get(row)?;
        let look = look(game);
        self.offered(game)?;
        look.played.map(|played| (game.clone(), played))
    }

    fn offered(&self, row: &Played) -> Option<Chosen> {
        let look = &offer(row);
        let offered = self.going_on.iter().find(|(game, _)| game == look);
        offered.map(|(_, start)| *start)
    }

    /// The rows of the games that aren't in play.
    pub(super) fn others(&self) -> impl Iterator<Item = usize> {
        let games = self.games().iter().enumerate();
        games
            .filter(|(_, game)| self.playing.as_ref() != Some(*game))
            .map(|(row, _)| row)
    }

    /// The first of them that is there.
    pub(super) fn first_other(&self) -> Option<usize> {
        let games = self.games();
        self.others().find(|&row| {
            !files(&games[row]).any(|file| self.missing.iter().any(|gone| gone == file))
        })
    }

    /// Whether it isn't known yet which of them is the first that is there,
    /// and whether it can go on. The games after it don't matter.
    pub(super) fn looking_at_first_other(&self) -> bool {
        let looking = |row: &usize| {
            let mut files = files(&self.games()[*row]);
            files.any(|file| self.checks.looking(file))
        };
        let first = self.first_other();
        let mut until_first = self
            .others()
            .take_while(|row| first.is_none_or(|first| *row <= first));
        self.going_on_look.is_some() || until_first.any(|row| looking(&row))
    }

    pub(super) fn playing(&self) -> Option<&Played> {
        self.playing.as_ref()
    }

    /// Whether it isn't known yet if the latest game is there and can go on.
    pub(super) fn looking_at_last(&self) -> bool {
        let last = self.games().first();
        last.is_some_and(|game| {
            self.going_on_look.is_some() || files(game).any(|file| self.checks.looking(file))
        })
    }

    /// The latest game, if it is there and offers to go on.
    pub(super) fn last_left_off(&self) -> Option<Played> {
        let (game, _) = self.left_off(0)?;
        let there = files(&game).all(|file| !self.missing.iter().any(|missing| missing == file));
        there.then_some(game)
    }

    /// The missing games that can be told by their content. A newer look
    /// under way can still find one where it was.
    fn gone(&self) -> impl Iterator<Item = (&Played, &[u8; 32])> {
        let looking = |path| self.checks.waiting.iter().any(|(file, _)| file == path);
        self.games()
            .iter()
            .filter(move |game| self.missing.contains(&game.path) && !looking(&game.path))
            .filter_map(|game| Some((game, game.digest.as_ref()?)))
    }

    pub(super) fn any_gone(&self) -> bool {
        self.gone().next().is_some()
    }

    /// True once after each look that left such a game missing.
    pub(super) fn wants_search(&mut self) -> bool {
        self.search && self.any_gone() && std::mem::take(&mut self.search)
    }

    /// List missing games where they are now. True when the list changed.
    pub(super) fn relocate<'a>(
        &mut self,
        profile: &Path,
        find: impl Fn(&[u8; 32]) -> Option<&'a Path>,
    ) -> bool {
        let new_place = |game: &Played| {
            let path = find(game.digest.as_ref()?)?;
            (path != game.path).then(|| (game.clone(), path.to_owned()))
        };
        let mut moves: Vec<_> = self
            .gone()
            .filter_map(|(game, _)| new_place(game))
            .collect();
        // Another game's file can have the name of a listed one, whose own
        // file then has another name in turn.
        let mut next = 0;
        while let Some((game, path)) = moves.get(next) {
            // With and without an add-on, one file can have several entries.
            let replaced: Vec<_> = self
                .games()
                .iter()
                .filter(|other| {
                    other.path == *path
                        && other.digest != game.digest
                        && !moves.iter().any(|(moving, _)| moving == *other)
                })
                .filter_map(new_place)
                .collect();
            moves.extend(replaced);
            next += 1;
        }
        if moves.is_empty() {
            return false;
        }
        self.recent = self.recent.moved(&moves);
        if let Some(chosen) = &mut self.looked_at
            && let Some((_, path)) = moves.iter().find(|(game, _)| game == chosen)
        {
            chosen.path.clone_from(path);
        }
        self.missing.retain(|missing| {
            !moves
                .iter()
                .any(|(game, path)| [&game.path, path].contains(&missing))
        });
        self.write(profile, move |profile| {
            let _ = Recent::relocate(profile, &moves);
        });
        true
    }

    /// History is best effort. Until the player exits, Home can list a game
    /// that storage refused.
    fn write(&mut self, profile: &Path, change: impl FnOnce(&Path) + Send + 'static) {
        let profile = profile.to_owned();
        let previous = self.writing.take();
        self.writing = std::thread::Builder::new()
            .name("recent games".into())
            .spawn(move || {
                if let Some(previous) = previous {
                    let _ = previous.join();
                }
                change(&profile);
            })
            .ok();
    }

    /// Take the answers so far. True when a row changed.
    fn answered(&mut self) -> bool {
        let mut changed = false;
        if let Some(look) = &self.going_on_look
            && let Some(answer) = look.ended()
        {
            let found = answer.unwrap_or_default();
            changed = found != self.going_on;
            self.going_on = found;
            self.going_on_look = None;
        }
        while let Some((game, found)) = self.checks.answered() {
            let listed = self.lists(&game);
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
    /// names its game, which is remembered once [`Self::observe`] sees it start.
    pub(super) fn opening(&mut self, game: Option<Played>) {
        self.starting = game.map(|game| (game, false));
        self.playing = None;
    }

    #[cfg(test)]
    pub(super) fn remember(&mut self, game: Played) {
        self.recent = self.recent.with(&game);
    }

    /// The cheats last turned on from this file, for any game.
    pub(super) fn cheats_on(&self, file: &Path) -> Option<Vec<String>> {
        self.cheats_where(|_, add_on| add_on.cheats() == Some(file))
    }

    /// The cheats last turned on for this game with these files.
    pub(super) fn cheats_of(&self, game: &Path, files: &AddOn) -> Option<Vec<String>> {
        self.cheats_where(|path, add_on| path == game && add_on.same_files(files))
    }

    fn cheats_where(&self, fits: impl Fn(&Path, &AddOn) -> bool) -> Option<Vec<String>> {
        self.games().iter().find_map(|played| match &played.add_on {
            Some(add_on @ AddOn::Cheats { on, .. }) if fits(&played.path, add_on) => on.clone(),
            _ => None,
        })
    }

    /// What the ordinary open under way plays its game with, if anything.
    pub(super) fn opening_add_on(&self) -> Option<&AddOn> {
        self.starting.as_ref()?.0.add_on.as_ref()
    }

    /// A launch consumes the Home choice even when history cannot be written.
    pub(super) fn started(&self, view: &Observation) -> bool {
        self.starting.is_some()
            && matches!(view.phase, Phase::Playing | Phase::Paused)
            && view.picture != Picture::Refused
            && !(view.phase == Phase::Playing && view.picture == Picture::Starting)
    }

    /// Follow one observation. True when the list changed.
    pub(super) fn observe(&mut self, profile: &Path, view: &Observation) -> bool {
        let (phase, pending) = (view.phase, view.pending);
        let answered = self.answered();
        if let Some((_, several)) = &mut self.starting {
            *several |= pending == Pending::Choosing;
        }
        if phase == Phase::Home {
            self.playing = None;
        }
        match phase {
            _ if self.starting.is_none() => answered,
            // Whether it can start shows in its first moments.
            Phase::Playing if view.picture == Picture::Starting => answered,
            Phase::Playing | Phase::Paused if view.picture == Picture::Refused => {
                self.starting = None;
                answered
            }
            Phase::Playing | Phase::Paused => {
                let (mut game, several) = self.starting.take().expect("checked above");
                if !self.readable {
                    return answered;
                }
                game.transfers = view.transfers.clone();
                game.member = (several && game.transfers.iter().any(Option::is_some))
                    .then_some(view.source_digest);
                game.digest = (!several).then_some(view.source_digest);
                let patch = game.add_on.as_ref().and_then(AddOn::patch);
                game.patched = patch.map(|_| view.save_digest);
                self.playing = Some(game.clone());
                self.first = self.games().is_empty();
                self.recent = self.recent.with(&game);
                // It has just been read, whatever an older look still finds.
                for file in files(&game) {
                    self.checks.doubt(file);
                }
                self.missing
                    .retain(|missing| !files(&game).any(|file| file == missing));
                self.write(profile, move |profile| {
                    let _ = Recent::add(profile, &game);
                });
                true
            }
            Phase::Home if pending != Pending::None => answered,
            // A failed or cancelled open, or a start that never played.
            _ => {
                if let Some((game, _)) = self.starting.take() {
                    for file in files(&game)
                        .filter(|file| self.lists(file))
                        .collect::<Vec<_>>()
                    {
                        self.search = true;
                        self.checks.look(file);
                    }
                }
                answered
            }
        }
    }

    /// True once, when a player's first game has started.
    pub(super) fn take_first(&mut self) -> bool {
        std::mem::take(&mut self.first)
    }

    /// Come back to the game in play with these cheats.
    pub(super) fn cheats_changed(&mut self, profile: &Path, now: Vec<String>) {
        let Some(mut game) = self.playing.take() else {
            return;
        };
        if let Some(AddOn::Cheats { on, .. }) = &mut game.add_on {
            *on = Some(now);
            self.recent = self.recent.with(&game);
            let game = game.clone();
            self.write(profile, move |profile| {
                let _ = Recent::add(profile, &game);
            });
        }
        self.playing = Some(game);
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
        // Another entry can still need one of its files.
        for file in files(&game) {
            if !self.lists(file) {
                self.checks.doubt(file);
                self.missing.retain(|missing| missing != file);
            }
        }
        // Rebuild every row, so the one that takes focus is created anew
        // even if another player added a game in the meantime.
        self.rows.set_vec(self.rows());
        // The row that takes this place takes the focus as it is created,
        // which Slint reports as no change.
        self.look_at(row.min(self.games().len().saturating_sub(1)));
        true
    }

    /// One model for the window. Rows that stay the same keep their
    /// elements, so keyboard focus stays on them.
    pub(super) fn model(&self) -> ModelRc<RecentGame> {
        ModelRc::from(self.rows.clone())
    }

    pub(super) fn others_model(&self) -> ModelRc<SwitchGame> {
        ModelRc::from(self.others.clone())
    }

    pub(super) fn project(&self) {
        let rows = self.rows();
        let first = self.first_other();
        let others = self.others().map(|row| SwitchGame {
            row: row as i32,
            first: first == Some(row),
            game: rows[row].clone(),
        });
        update(&self.others, others.collect());
        update(&self.rows, rows);
    }

    /// Show the picture of this game, until Home is left.
    pub(super) fn look_at(&mut self, row: usize) {
        self.looked_at = self.games().get(row).cloned();
    }

    pub(super) fn picture_changed(&mut self) {
        self.pictures.refresh();
    }

    /// Show one game's picture beside a list. Leaving the list forgets it, so
    /// the return reads what play or the games folder changed.
    pub(super) fn project_picture(&mut self, ui: &AppWindow, listed: bool) {
        self.pictures.observe();
        if !listed {
            self.looked_at = None;
        }
        let games = self.recent.games();
        let row = self
            .looked_at
            .as_ref()
            .and_then(|game| games.iter().position(|other| other == game))
            .unwrap_or(0);
        self.pictures
            .want(games.get(row).filter(|_| listed).map(look));
        let state = self.pictures.state();
        if state == PictureState::Loading {
            // The last one stays for a moment, with its own name.
            return;
        }
        let shown = self
            .pictures
            .image()
            .map_or_else(RecentPicture::default, |image| {
                let listed = self.rows.row_data(row).unwrap_or_default();
                RecentPicture {
                    game: listed.label,
                    patch: listed.patch,
                    cheats: listed.cheats,
                    picture: image.clone(),
                    left_off: state == PictureState::LeftOff,
                }
            });
        if ui.get_recent_picture() != shown {
            ui.set_recent_picture(shown);
        }
    }

    fn rows(&self) -> Vec<RecentGame> {
        let folder = |file: &Path| {
            file.parent()
                .map(|folder| folder.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        // Entries that would read the same name the folder of what differs.
        let name = |game: &Played| files(game).map(file_label).collect::<Vec<_>>();
        let label = |file: &Path, shared: bool| {
            let shown = file_label(file);
            if !shared {
                return shown;
            }
            let last = file.parent().and_then(Path::file_name);
            let last = last.map_or_else(|| folder(file), |f| f.to_string_lossy().into_owned());
            format!("{shown} ({last})")
        };
        self.games()
            .iter()
            .enumerate()
            .map(|(row, game)| {
                let alike = || {
                    self.games()
                        .iter()
                        .filter(|other| name(other) == name(game))
                };
                let shared = alike().any(|other| other.path != game.path);
                let add_on = |pick: fn(&AddOn) -> Option<&Path>| {
                    let file =
                        |game: &Played| game.add_on.as_ref().and_then(pick).map(Path::to_owned);
                    let own = file(game);
                    let differs = alike().any(|other| file(other) != own);
                    own.map(|file| label(&file, differs).into())
                        .unwrap_or_default()
                };
                let missing = |file: &Path| self.missing.iter().any(|gone| gone == file);
                let gone = files(game).find(|file| missing(file));
                RecentGame {
                    label: label(&game.path, shared).into(),
                    folder: folder(gone.unwrap_or(&game.path)).into(),
                    patch: add_on(AddOn::patch),
                    cheats: add_on(AddOn::cheats),
                    missing: match (gone, &game.add_on) {
                        (Some(gone), _) if gone == game.path => MissingFile::Game,
                        (Some(gone), Some(add_on)) if add_on.patch() == Some(gone) => {
                            MissingFile::Patch
                        }
                        (Some(_), _) => MissingFile::Cheats,
                        (None, _) => MissingFile::None,
                    },
                    found: gone.is_none(),
                    continues: gone.is_none() && self.left_off(row).is_some(),
                    start: self.offered(game).unwrap_or_default().into(),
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

    const ID: [u8; 32] = [7; 32];
    const PATCHED: [u8; 32] = [9; 32];

    fn at(path: &Path) -> Played {
        Played {
            member: None,
            transfers: Default::default(),
            path: path.to_owned(),
            digest: None,
            patched: None,
            add_on: None,
        }
    }

    /// A real observation, for the fields that do not matter here.
    fn seen(phase: Phase, pending: Pending) -> Observation {
        let directory = tempfile::tempdir().unwrap();
        let (mut player, _) =
            pinch64_player::Player::connect(&directory.path().join("other"), || {}).unwrap();
        let mut view = player.observe(false);
        player.finish().unwrap();
        (view.phase, view.pending) = (phase, pending);
        (view.source_digest, view.save_digest) = (ID, PATCHED);
        view.picture = Picture::Shown;
        view
    }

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
    fn a_row_offers_to_go_on_in_the_game_as_it_was_played() {
        let directory = tempfile::tempdir().unwrap();
        let profile = &directory.path().join("profile");
        let game = directory.path().join("game.z64");
        let patch = directory.path().join("fix.bps");
        for file in [&game, &patch] {
            std::fs::write(file, b"").unwrap();
        }
        let plain = Played {
            digest: Some(ID),
            ..at(&game)
        };
        let patched = Played {
            patched: Some(PATCHED),
            add_on: Some(AddOn::Patch(patch.clone())),
            ..plain.clone()
        };
        let older = Played {
            add_on: Some(AddOn::Patch(game.clone())),
            ..plain.clone()
        };
        for game in [&older, &patched, &plain] {
            Recent::add(profile, game).unwrap();
        }
        let mut recents = load(profile);
        let answer = |recents: &mut Recents, looks: Vec<Played>| {
            let looks = looks.iter().map(|game| (offer(game), Chosen::LeftOff));
            let looks: Vec<_> = looks.collect();
            let look = Job::start((), recents.wake.clone(), move || looks);
            recents.going_on_look = Some(look);
            for _ in 0..1000 {
                recents.answered();
                if recents.going_on_look.is_none() && recents.checks.waiting.is_empty() {
                    recents.project();
                    let rows: Vec<_> = recents.model().iter().map(|row| row.continues).collect();
                    return rows;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            panic!("the look never answered");
        };
        // Nothing ended in this profile, whatever the list says.
        let looks = recents.going_on_look.take().unwrap();
        while looks.ended().is_none() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(answer(&mut recents, Vec::new()), [false; 3]);
        assert!(recents.left_off(0).is_none());
        let offered = vec![patched.clone()];
        assert_eq!(answer(&mut recents, offered), [false, true, false]);
        assert_eq!(recents.left_off(1), Some((patched.clone(), PATCHED)));
        // An older entry has no digest of what its patch made.
        let all = vec![plain.clone(), patched.clone(), older.clone()];
        assert_eq!(answer(&mut recents, all.clone()), [true, true, false]);
        assert_eq!(recents.left_off(0), Some((plain, ID)));
        assert!(recents.left_off(3).is_none());
        // Not while a file is missing.
        std::fs::remove_file(&patch).unwrap();
        recents.look();
        assert_eq!(answer(&mut recents, all), [true, false, false]);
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
            recents.opening(Some(at(&game)));
            assert!(!recents.observe(profile, &seen(Phase::Home, Pending::Opening)));
            assert!(!recents.observe(profile, &seen(end, Pending::None)));
            assert!(!recents.observe(profile, &seen(Phase::Playing, Pending::None)));
        }
        assert!(!profile.exists());

        // An open that failed before the first observation leaves nothing
        // for the next open that is not ordinary, such as Open paused.
        recents.opening(Some(at(&game)));
        assert!(!recents.observe(profile, &seen(Phase::Home, Pending::None)));
        recents.opening(None);
        assert!(!recents.observe(profile, &seen(Phase::Home, Pending::Opening)));
        assert!(!recents.observe(profile, &seen(Phase::Paused, Pending::None)));
        assert!(!profile.exists());

        recents.opening(Some(at(&game)));
        assert!(!recents.observe(profile, &seen(Phase::Home, Pending::Choosing)));
        assert!(recents.observe(profile, &seen(Phase::Paused, Pending::None)));
        // An archive with several games has no single content.
        assert_eq!(recents.games(), [at(&game)]);
        assert_eq!(rows(&recents), [("game.z64".into(), true)]);
        assert!(recents.take_first());
        // A restart in the same session adds nothing new.
        assert!(!recents.observe(profile, &seen(Phase::Playing, Pending::None)));
        assert!(!recents.take_first());
        // The game is written off the event thread.
        recents.finish();
        assert_eq!(load(profile).games(), [at(&game)]);
        recents.opening(Some(at(&game)));
        assert!(recents.observe(profile, &seen(Phase::Playing, Pending::None)));
        assert_eq!(recents.games()[0].digest, Some(ID));
        assert!(!recents.take_first());
        recents.finish();
    }

    #[test]
    fn a_game_joins_once_its_boot_code_let_it_start() {
        let directory = tempfile::tempdir().unwrap();
        let profile = &directory.path().join("profile");
        let game = directory.path().join("game.z64");
        std::fs::write(&game, b"").unwrap();
        let playing = |picture| Observation {
            picture,
            ..seen(Phase::Playing, Pending::None)
        };
        let mut recents = load(profile);
        recents.opening(Some(at(&game)));
        for picture in [Picture::Starting, Picture::Refused, Picture::Refused] {
            assert!(!recents.observe(profile, &playing(picture)));
        }
        // The first look after the refusal can find it paused already.
        recents.opening(Some(at(&game)));
        let paused = |picture| Observation {
            picture,
            ..seen(Phase::Paused, Pending::None)
        };
        assert!(!recents.observe(profile, &paused(Picture::Refused)));
        // Neither a pause nor a restart brings a refused game in later.
        for phase in [Phase::Paused, Phase::Playing] {
            assert!(!recents.observe(profile, &seen(phase, Pending::None)));
        }
        recents.finish();
        assert!(!profile.exists());
        // One that is only slow to show a picture joins.
        for picture in [Picture::Shown, Picture::Missing] {
            recents.opening(Some(at(&game)));
            assert!(!recents.observe(profile, &playing(Picture::Starting)));
            assert!(recents.observe(profile, &playing(picture)));
        }
        // A pause in the first moments does not lose the game.
        recents.opening(Some(at(&game)));
        assert!(!recents.observe(profile, &playing(Picture::Starting)));
        assert!(recents.observe(profile, &paused(Picture::Starting)));
        recents.finish();
    }

    #[test]
    fn cheats_changed_in_play_come_back_with_the_game() {
        let directory = tempfile::tempdir().unwrap();
        let profile = &directory.path().join("profile");
        let game = directory.path().join("game.z64");
        let with = |on: &[&str]| Played {
            digest: Some(ID),
            add_on: Some(AddOn::Cheats {
                file: directory.path().join("cheats.txt"),
                on: Some(on.iter().map(|&name| name.to_owned()).collect()),
                patch: None,
            }),
            ..at(&game)
        };
        let start = |recents: &mut Recents, game| {
            recents.opening(game);
            recents.observe(profile, &seen(Phase::Home, Pending::Opening));
            recents.observe(profile, &seen(Phase::Playing, Pending::None));
        };
        let mut recents = load(profile);
        start(&mut recents, Some(with(&["Lives"])));
        recents.observe(profile, &seen(Phase::Paused, Pending::None));
        for on in [&["Lives", "Health"][..], &["Health"], &[]] {
            recents.cheats_changed(profile, on.iter().map(|&name| name.to_owned()).collect());
            assert_eq!(recents.games(), [with(on)]);
        }
        recents.finish();
        assert_eq!(load(profile).games(), [with(&[])]);

        // Neither a game that has ended, nor one that is not remembered,
        // nor one without cheats changes the list.
        recents.observe(profile, &seen(Phase::Home, Pending::None));
        recents.cheats_changed(profile, vec!["Lives".into()]);
        start(&mut recents, None);
        recents.cheats_changed(profile, vec!["Lives".into()]);
        assert_eq!(recents.games(), [with(&[])]);
        start(&mut recents, Some(at(&game)));
        let before = recents.games().to_vec();
        recents.cheats_changed(profile, vec!["Lives".into()]);
        assert_eq!(recents.games(), before);
        recents.finish();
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
        Recent::add(profile, &at(&first)).unwrap();
        Recent::add(profile, &at(&second)).unwrap();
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
        recents.opening(Some(at(&second)));
        recents.observe(profile, &seen(Phase::Home, Pending::Opening));
        assert!(recents.checks.waiting.is_empty());
        recents.observe(profile, &seen(Phase::Home, Pending::None));
        assert_eq!(recents.checks.waiting, [(second, false)]);
        assert!(checked(&mut recents));
        assert!(recents.forget(profile, 0));
        assert_eq!(rows(&recents), [("game.z64".into(), true)]);
        assert_eq!(load(profile).games(), [at(&first)]);
        assert!(!recents.forget(profile, 1));
    }

    /// A list whose first game sits on a drive that answers only when told.
    fn stuck(profile: &Path) -> (Recents, mpsc::Sender<bool>, Arc<AtomicUsize>) {
        Recent::add(profile, &at(&profile.join("gone.z64"))).unwrap();
        let dead = profile.join("stuck.z64");
        Recent::add(profile, &at(&dead)).unwrap();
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
    fn a_dead_drive_holds_up_a_switch_only_to_its_own_game() {
        let directory = tempfile::tempdir().unwrap();
        let profile = directory.path();
        let (mut recents, _release, _) = stuck(profile);
        recents.going_on_look = None;
        assert!(recents.looking_at_first_other());
        // With the stuck game in play, only the missing one is left.
        recents.playing = Some(recents.games()[0].clone());
        assert!(!recents.looking_at_first_other());
        recents.playing = None;
        // A game before the stuck one is there.
        Recent::add(profile, &at(&profile.join("here.z64"))).unwrap();
        recents.recent = Recent::load(profile).unwrap();
        assert_eq!(recents.first_other(), Some(0));
        assert!(!recents.looking_at_first_other());
    }

    #[test]
    fn a_look_older_than_the_last_session_is_not_believed() {
        let directory = tempfile::tempdir().unwrap();
        let profile = directory.path();
        let (mut recents, release, looks) = stuck(profile);
        recents.opening(Some(at(&profile.join("stuck.z64"))));
        assert!(recents.observe(profile, &seen(Phase::Playing, Pending::None)));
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
        recents.opening(Some(at(&game)));
        let playing = seen(Phase::Playing, Pending::None);
        assert!(recents.started(&playing));
        assert!(!recents.observe(profile, &playing));
        assert!(!recents.started(&playing));
        recents.finish();
        assert!(!recents.readable());
        assert_eq!(std::fs::read(&path).unwrap(), b"damaged");
    }

    #[test]
    fn a_missing_game_is_listed_where_it_is_now() {
        let directory = tempfile::tempdir().unwrap();
        let profile = directory.path();
        let (old, new) = (profile.join("old.z64"), profile.join("new.z64"));
        let known = Played {
            member: None,
            transfers: Default::default(),
            path: old.clone(),
            digest: Some(ID),
            patched: None,
            add_on: None,
        };
        Recent::add(profile, &known).unwrap();
        Recent::add(profile, &at(&profile.join("unknown.z64"))).unwrap();
        std::fs::write(&old, b"").unwrap();
        let mut recents = load(profile);
        let find = |digest: &[u8; 32]| (*digest == ID).then_some(new.as_path());
        // A game that is there stays, even with a copy elsewhere, and one
        // without a digest is not worth a search.
        checked(&mut recents);
        assert!(!recents.wants_search() && !recents.relocate(profile, find));
        std::fs::remove_file(&old).unwrap();
        recents.look();
        // Not before the new look has its answer.
        assert!(!recents.wants_search() && !recents.relocate(profile, find));
        checked(&mut recents);
        assert!(recents.wants_search() && !recents.wants_search());
        assert!(!recents.relocate(profile, |_| None));
        assert!(!recents.relocate(profile, |_| Some(&old)));
        recents.look_at(1);
        assert!(recents.relocate(profile, find));
        // The chosen game stays chosen.
        assert_eq!(recents.looked_at.as_ref(), recents.games().get(1));
        assert!(!recents.relocate(profile, find));
        assert_eq!(
            rows(&recents),
            [("unknown.z64".into(), false), ("new.z64".into(), true)]
        );
        recents.finish();
        assert_eq!(load(profile).games()[1].path, new);
        // Choosing a missing game again is worth another search.
        recents.look();
        checked(&mut recents);
        assert!(recents.wants_search());
        recents.opening(Some(at(&new)));
        recents.observe(profile, &seen(Phase::Home, Pending::None));
        checked(&mut recents);
        assert!(recents.wants_search());
    }

    #[test]
    fn a_game_with_the_name_of_a_listed_one_moves_both() {
        let directory = tempfile::tempdir().unwrap();
        let profile = directory.path();
        let file = |name: &str| profile.join(name);
        let game = |name: &str, digest| Played {
            member: None,
            transfers: Default::default(),
            path: file(name),
            digest: Some([digest; 32]),
            patched: None,
            add_on: None,
        };
        Recent::add(profile, &game("a", 1)).unwrap();
        Recent::add(profile, &game("b", 2)).unwrap();
        // First b became c, then a became b.
        std::fs::write(file("b"), b"").unwrap();
        std::fs::write(file("c"), b"").unwrap();
        let mut recents = load(profile);
        checked(&mut recents);
        let (b, c) = (file("b"), file("c"));
        assert!(recents.relocate(profile, |digest| Some(if digest[0] == 1 { &b } else { &c })));
        assert_eq!(recents.games(), [game("c", 2), game("b", 1)]);
        assert!(!recents.any_gone());
        recents.finish();
        assert_eq!(load(profile).games(), recents.games());
    }

    #[test]
    fn a_patched_game_needs_both_files_and_moves_with_its_own() {
        let directory = tempfile::tempdir().unwrap();
        let profile = directory.path();
        let file = |name: &str| profile.join(name);
        for folder in ["v1", "v2"] {
            std::fs::create_dir(file(folder)).unwrap();
            std::fs::write(file(folder).join("fix.bps"), b"").unwrap();
        }
        std::fs::write(file("game.z64"), b"").unwrap();
        let with = |patch: Option<&str>| Played {
            digest: Some(ID),
            patched: patch.map(|_| PATCHED),
            add_on: patch.map(|patch| AddOn::Patch(file(patch))),
            ..at(&file("game.z64"))
        };
        let mut recents = load(profile);
        for patch in [None, Some("v1/fix.bps"), Some("v2/fix.bps")] {
            recents.opening(Some(Played {
                digest: None,
                patched: None,
                ..with(patch)
            }));
            assert!(recents.observe(profile, &seen(Phase::Playing, Pending::None)));
        }
        let listed = [
            with(Some("v2/fix.bps")),
            with(Some("v1/fix.bps")),
            with(None),
        ];
        assert_eq!(recents.games(), listed);
        // The patched game's pictures are its own.
        let [patched, _, plain] = &listed;
        assert_eq!(
            (look(patched).own, look(patched).played),
            (None, Some(PATCHED))
        );
        assert_eq!(look(plain), ID.into());
        let cheating = Played {
            add_on: Some(AddOn::Cheats {
                file: file("lives.txt"),
                on: None,
                patch: Some(file("v2/fix.bps")),
            }),
            ..patched.clone()
        };
        assert_eq!(
            look(&cheating),
            Look {
                own: None,
                played: Some(PATCHED),
                cheats: true
            }
        );
        let shown = |recents: &Recents| {
            rows(recents);
            let games = recents.model();
            games
                .iter()
                .map(|game| (game.label.into(), game.patch.into(), game.found))
                .collect::<Vec<(String, String, bool)>>()
        };
        let row = |label: &str, patch: &str, found| (label.into(), patch.into(), found);
        // Only what differs names its folder.
        assert_eq!(
            shown(&recents),
            [
                row("game.z64", "fix.bps (v2)", true),
                row("game.z64", "fix.bps (v1)", true),
                row("game.z64", "", true),
            ]
        );
        // Without its patch, that entry alone is missing. The game is there,
        // so there is nothing to search for.
        std::fs::remove_file(file("v1/fix.bps")).unwrap();
        recents.look();
        checked(&mut recents);
        assert!(!recents.wants_search());
        assert_eq!(
            shown(&recents).iter().map(|row| row.2).collect::<Vec<_>>(),
            [true, false, true]
        );
        let missing = recents.model().row_data(1).unwrap();
        assert_eq!(missing.missing, MissingFile::Patch);
        assert_eq!(missing.folder, file("v1").to_string_lossy().as_ref());
        // With cheats as well, whichever file is gone is named.
        let cheats = file("lives.txt");
        std::fs::write(&cheats, b"").unwrap();
        let mut both = load(&file("other"));
        both.remember(Played {
            add_on: Some(AddOn::Cheats {
                file: cheats.clone(),
                on: None,
                patch: Some(file("v2/fix.bps")),
            }),
            ..with(None)
        });
        let gone = |both: &mut Recents| {
            both.look();
            checked(both);
            rows(both);
            let row = both.model().row_data(0).unwrap();
            assert_eq!((&*row.patch, &*row.cheats), ("fix.bps", "lives.txt"));
            (row.missing, row.folder.to_string())
        };
        let place = |folder: &str| file(folder).to_string_lossy().into_owned();
        assert_eq!(gone(&mut both).0, MissingFile::None);
        std::fs::remove_file(&cheats).unwrap();
        assert_eq!(gone(&mut both).0, MissingFile::Cheats);
        std::fs::rename(file("v2"), file("v3")).unwrap();
        assert_eq!(gone(&mut both), (MissingFile::Patch, place("v2")));
        std::fs::rename(file("v3"), file("v2")).unwrap();
        // Forgetting it leaves the others' file alone.
        assert!(recents.forget(profile, 1));
        std::fs::rename(file("game.z64"), file("new.z64")).unwrap();
        recents.look();
        checked(&mut recents);
        assert!(recents.wants_search());
        let new = file("new.z64");
        assert!(recents.relocate(profile, |digest| (*digest == ID).then_some(&*new)));
        assert_eq!(
            shown(&recents),
            [row("new.z64", "fix.bps", true), row("new.z64", "", true)]
        );
        recents.finish();
        assert_eq!(load(profile).games(), recents.games());
    }

    #[test]
    fn only_a_started_game_updates_its_remembered_transfer_paks() {
        use pinch64_player::recent::Transfer;
        let directory = tempfile::tempdir().unwrap();
        let profile = directory.path();
        let game = at(&profile.join("game.z64"));
        let mut recents = load(profile);
        let mut view = seen(Phase::Playing, Pending::None);
        view.transfers = Arc::new([
            Some(Transfer::Cartridge {
                path: profile.join("cart.zip"),
                digest: [9; 32],
                clock: false,
            }),
            None,
            Some(Transfer::Empty),
            None,
        ]);
        recents.opening(Some(game.clone()));
        recents.observe(profile, &seen(Phase::Home, Pending::Choosing));
        recents.observe(profile, &view);
        assert_eq!(recents.games()[0].member, Some(ID));
        assert_eq!(recents.games()[0].digest, None);
        recents.opening(Some(game));
        recents.observe(profile, &seen(Phase::Home, Pending::None));
        recents.finish();
        assert_eq!(load(profile).games()[0].transfers, view.transfers);
    }

    #[test]
    fn continuation_offers_belong_to_the_row_even_with_shared_artwork() {
        let directory = tempfile::tempdir().unwrap();
        let mut recents = load(directory.path());
        let row = |file: &str, port: usize| {
            let mut game = at(&directory.path().join("game.z64"));
            game.digest = Some(ID);
            game.add_on = Some(AddOn::Cheats {
                file: directory.path().join(file),
                on: None,
                patch: None,
            });
            Arc::make_mut(&mut game.transfers)[port] =
                Some(pinch64_player::recent::Transfer::Cartridge {
                    path: directory.path().join("cart.gb"),
                    digest: [5; 32],
                    clock: false,
                });
            game
        };
        let first = row("first.txt", 0);
        let second = row("second.txt", 1);
        recents.remember(second.clone());
        recents.remember(first.clone());
        recents.going_on.push((offer(&first), Chosen::LeftOff));
        assert!(recents.left_off(0).is_some());
        assert!(recents.left_off(1).is_none());
        recents.going_on.push((offer(&second), Chosen::LeftOff));
        recents.refuse_left_off(&first);
        assert!(recents.left_off(0).is_none());
        assert!(recents.left_off(1).is_some());
    }
}
