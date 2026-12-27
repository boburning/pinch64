// SPDX-License-Identifier: GPL-3.0-or-later

//! The games folder panel. All reading of the folder happens on a thread
//! that nothing joins, because a dead network drive can hold it for
//! minutes. It checks files while the panel is open, and on Home when a
//! recent game is missing.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use pinch64_player::Favorites;
use pinch64_player::artwork::ArtworkError;
use pinch64_player::library::{Game, Index, Kind, ScanError};
use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, ModelRc, SharedString, StandardListViewItem, VecModel};

use super::Desktop;
use super::artwork::Pictures;
use super::folders::{self, Want};
use super::launch::GameOpen;
use crate::{AppWindow, LibraryAction, LibraryStatus, LibraryView, PictureState, PlayerMessages};

type Wake = Arc<dyn Fn() + Send + Sync>;

/// How often a running check shows its progress, and stores it. New rows
/// cancel a key press that is under way, so they must not be too frequent.
const SHOW: Duration = Duration::from_secs(1);
const STORE: Duration = Duration::from_secs(10);
/// Checks that may be under way at once. A cancelled one can hang on its
/// drive, and only one runs for each folder.
const WORKERS: usize = 4;

/// What a check has to show. Games are absent when they did not change.
#[derive(Default)]
struct News {
    games: Option<Vec<Game>>,
    status: LibraryStatus,
    done: usize,
    total: usize,
}

struct Check {
    /// Gone once the thread has ended.
    alive: Weak<()>,
    cancel: Arc<AtomicBool>,
    news: Arc<Mutex<Option<News>>>,
}

impl Drop for Check {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Check {
    fn start(profile: PathBuf, folder: PathBuf, wake: Wake) -> Option<Self> {
        let alive = Arc::new(());
        let check = Self {
            alive: Arc::downgrade(&alive),
            cancel: Arc::default(),
            news: Arc::default(),
        };
        let (cancel, news) = (check.cancel.clone(), check.news.clone());
        std::thread::Builder::new()
            .name("games folder".into())
            .spawn(move || {
                run(&profile, &folder, &cancel, &news, &*wake);
                // Another check may wait for this one to end.
                drop(alive);
                wake();
            })
            .ok()?;
        Some(check)
    }
}

fn run(
    profile: &Path,
    folder: &Path,
    cancel: &AtomicBool,
    news: &Mutex<Option<News>>,
    wake: &(dyn Fn() + Send + Sync),
) {
    let mut shown = None;
    let mut show = |index: &Index, status, done, total| {
        let games = Some(index.games());
        // The first news always has rows. The panel may still hold old ones.
        let changed = games != shown;
        let mut slot = news.lock().unwrap_or_else(PoisonError::into_inner);
        let waiting = slot.take().and_then(|news| news.games);
        *slot = Some(News {
            games: if changed { games.clone() } else { waiting },
            status,
            done,
            total,
        });
        drop(slot);
        shown = games;
        wake();
    };
    // A cancelled check stores nothing, so it can't replace the index of
    // the one that followed it.
    let store = |index: &Index| {
        if !cancel.load(Ordering::Relaxed) {
            // Only a cache. Without it the next check reads the files again.
            let _ = index.save(profile);
        }
    };
    let mut index = Index::load(profile, folder);
    show(&index, LibraryStatus::Checking, 0, 0);
    let (mut last_shown, mut last_stored) = (None, Instant::now());
    let result = index.scan(cancel, |index, done, total| {
        if last_shown.is_none_or(|at: Instant| at.elapsed() >= SHOW) {
            show(index, LibraryStatus::Checking, done, total);
            last_shown = Some(Instant::now());
        }
        if last_stored.elapsed() >= STORE {
            store(index);
            last_stored = Instant::now();
        }
    });
    let status = match result {
        Ok(summary) => {
            store(&index);
            if summary.absent {
                LibraryStatus::EmptyDrive
            } else if summary.partial {
                LibraryStatus::Partial
            } else {
                LibraryStatus::Ready
            }
        }
        Err(ScanError::Folder(_)) => {
            index.set_missing();
            LibraryStatus::Unreachable
        }
        Err(ScanError::Cancelled) => return,
    };
    show(&index, status, 0, 0);
}

/// `LibraryView::told` while a message waits. The status text does not
/// speak for it meanwhile.
const HELD: i32 = -1;

/// Why something the player just chose was not done.
fn refused(status: LibraryStatus) -> bool {
    matches!(
        status,
        LibraryStatus::NotSaved
            | LibraryStatus::NoPicker
            | LibraryStatus::FavoriteNotSaved
            | LibraryStatus::PictureNotRead
            | LibraryStatus::PictureNotSaved
            | LibraryStatus::PictureBusy
    )
}

fn digest(game: &Game) -> Option<[u8; 32]> {
    match game.kind {
        Kind::Game { digest, .. } => Some(digest),
        _ => None,
    }
}

/// Whether each word is somewhere in the path below the folder. Every
/// listed file has an ending such as `.z64`. A word that is only inside it,
/// such as "64", would find nearly every game, so that takes the dot too.
fn matches(game: &Game, folder: &Path, words: &[String]) -> bool {
    let path = game.path.strip_prefix(folder).unwrap_or(&game.path);
    let path = path.to_string_lossy().to_lowercase();
    let dot = path.rfind('.').unwrap_or(path.len());
    let found = |word: &String| path.find(word).is_some_and(|start| start <= dot);
    words.iter().all(found)
}

pub(super) struct Library {
    folder: Option<PathBuf>,
    readable: bool,
    wake: Wake,
    check: Option<Check>,
    /// The checks that have not ended, cancelled ones too.
    workers: Vec<(PathBuf, Weak<()>)>,
    /// The profile of a check that waits for an earlier one to end.
    waiting: Option<PathBuf>,
    games: Vec<Game>,
    /// The games that have a row, in order: favorites first, less what the
    /// search leaves out.
    rows: Vec<usize>,
    /// The search, as lowercase words.
    words: Vec<String>,
    favorites: Favorites,
    pictures: Pictures,
    selected: Option<Game>,
    revision: u64,
    status: LibraryStatus,
    /// A check has ended since Home was last left, so its games are there.
    fresh: bool,
    /// The panel was left before its check ended.
    interrupted: bool,
    /// The player asked for a check, and its end was not announced yet.
    asked: bool,
    /// The status is about to show a new failure, maybe the same as before.
    failed: bool,
    /// The failure that the status shows was not announced yet.
    untold: bool,
    told_second: bool,
    /// Why the last choice failed. It hides the status until the next try.
    trouble: Option<LibraryStatus>,
    /// Why the pictures of these games were not changed. Each stays until its
    /// game was selected with it, and then no longer is.
    picture_troubles: BTreeMap<[u8; 32], LibraryStatus>,
    picture_trouble_shown: Option<[u8; 32]>,
    view: LibraryView,
}

impl Library {
    pub(super) fn load(profile: &Path, wake: impl Fn() + Send + Sync + 'static) -> Self {
        let folder = pinch64_player::load_folder(profile);
        let favorites = Favorites::load(profile);
        let wake: Wake = Arc::new(wake);
        Self {
            readable: folder.is_ok() && favorites.is_ok(),
            folder: folder.unwrap_or_default(),
            pictures: Pictures::new(profile, wake.clone()),
            wake,
            check: None,
            workers: Vec::new(),
            waiting: None,
            games: Vec::new(),
            rows: Vec::new(),
            words: Vec::new(),
            favorites: favorites.unwrap_or_default(),
            selected: None,
            revision: 0,
            status: LibraryStatus::default(),
            fresh: false,
            interrupted: false,
            asked: false,
            failed: false,
            untold: false,
            told_second: false,
            trouble: None,
            picture_troubles: BTreeMap::new(),
            picture_trouble_shown: None,
            view: LibraryView::default(),
        }
    }

    pub(super) fn readable(&self) -> bool {
        self.readable
    }

    pub(super) fn folder(&self) -> Option<&Path> {
        self.folder.as_deref()
    }

    pub(super) fn showing(&self) -> bool {
        self.view.showing
    }

    /// An announcement waits for the window to be active.
    pub(super) fn untold(&self) -> bool {
        self.untold || self.ended()
    }

    pub(super) fn clear_focus(&mut self) {
        self.view.return_focus = false;
    }

    fn show(&mut self, profile: &Path) {
        self.view = LibraryView {
            showing: true,
            ..LibraryView::default()
        };
        self.begin(profile);
    }

    /// Check the folder without the panel, unless it is open.
    pub(super) fn search_hidden(&mut self, profile: &Path) {
        if !self.showing() && self.folder.is_some() {
            self.begin(profile);
        }
    }

    /// A game plays. Leave the drive to it.
    pub(super) fn rest(&mut self) {
        self.fresh = false;
        self.interrupted = false;
        if !self.showing() {
            self.check = None;
            self.waiting = None;
        }
    }

    pub(super) fn interrupted(&self) -> bool {
        self.interrupted
    }

    /// Where the last check found this game.
    pub(super) fn locate(&self, wanted: &[u8; 32]) -> Option<&Path> {
        self.games
            .iter()
            .find(|game| self.fresh && !game.missing && digest(game).as_ref() == Some(wanted))
            .map(|game| &*game.path)
    }

    fn begin(&mut self, profile: &Path) {
        // Cancel the last one before a new one can store its index.
        self.check = None;
        self.waiting = None;
        self.view.folder = SharedString::default();
        self.trouble = None;
        self.drop_shown_trouble();
        self.fresh = false;
        self.interrupted = false;
        (self.asked, self.untold, self.view.told) = (false, false, 0);
        self.status = LibraryStatus::Ready;
        self.arrange();
        let Some(folder) = &self.folder else { return };
        self.view.folder = folder.to_string_lossy().as_ref().into();
        self.status = LibraryStatus::Checking;
        (self.view.done, self.view.total) = (0, 0);
        self.waiting = Some(profile.to_owned());
        self.start();
    }

    /// Start the check that is wanted, unless one for its folder has not
    /// ended. The end of any check comes back here.
    fn start(&mut self) {
        self.workers.retain(|(_, alive)| alive.strong_count() > 0);
        let Some(folder) = self.folder.clone().filter(|_| self.waiting.is_some()) else {
            return;
        };
        if self.workers.len() >= WORKERS || self.workers.iter().any(|(busy, _)| *busy == folder) {
            return;
        }
        let Some(profile) = self.waiting.take() else {
            return;
        };
        self.check = Check::start(profile, folder.clone(), self.wake.clone());
        match &self.check {
            Some(check) => self.workers.push((folder, check.alive.clone())),
            None => self.status = LibraryStatus::Partial,
        }
    }

    /// Closing the panel stops its check. The next one goes on from the last
    /// index that was stored.
    pub(super) fn close(&mut self, focus: bool) {
        self.interrupted = self.status == LibraryStatus::Checking;
        self.check = None;
        self.waiting = None;
        self.words.clear();
        self.view = LibraryView {
            return_focus: focus,
            ..LibraryView::default()
        };
        self.arrange();
    }

    fn choose(&mut self, profile: &Path, folder: PathBuf) {
        let folder = pinch64_player::settle(profile, &folder);
        match pinch64_player::save_folder(profile, &folder, self.folder.as_deref()) {
            // Replaced, though storage did not confirm it. A lost choice only
            // means to choose again.
            Ok(()) | Err(pinch64_player::WriteStateError::DirectorySync(_)) => {}
            Err(_) => {
                self.refuse(LibraryStatus::NotSaved);
                return;
            }
        }
        self.folder = Some(folder);
        self.games.clear();
        self.selected = None;
        self.begin_asked(profile);
    }

    fn begin_asked(&mut self, profile: &Path) {
        self.begin(profile);
        self.asked = true;
        self.view.told = HELD;
    }

    /// Work out the rows again, under a new key.
    fn arrange(&mut self) {
        let folder = self.folder.as_deref().unwrap_or(Path::new(""));
        let mut rows: Vec<_> = (0..self.games.len())
            .filter(|&row| self.words.is_empty() || matches(&self.games[row], folder, &self.words))
            .collect();
        // Stable, so each part stays in the order of the index.
        rows.sort_by_key(|&row| !self.is_favorite(&self.games[row]));
        self.rows = rows;
        self.view.searching = !self.words.is_empty();
        self.revision += 1;
        self.view.key = self.revision.to_string().into();
    }

    fn game(&self, row: usize) -> Option<&Game> {
        self.rows.get(row).map(|&game| &self.games[game])
    }

    /// The row that shows the same game, or else the same file.
    fn find(&self, wanted: &Game) -> Option<usize> {
        let row = |same: &dyn Fn(&Game) -> bool| {
            self.rows.iter().position(|&game| same(&self.games[game]))
        };
        let known = digest(wanted);
        row(&|game| known.is_some() && digest(game) == known)
            .or_else(|| row(&|game| game.path == wanted.path))
    }

    fn is_favorite(&self, game: &Game) -> bool {
        digest(game).is_some_and(|game| self.favorites.contains(&game))
    }

    fn search(&mut self, text: &str) {
        let words: Vec<_> = text
            .to_lowercase()
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        if words != self.words {
            self.words = words;
            self.drop_shown_trouble();
            // The panel announces what this search finds.
            (self.untold, self.view.told) = (false, 0);
            self.arrange();
        }
    }

    fn toggle_favorite(&mut self, profile: &Path, row: usize) {
        let Some((id, favorite)) = self
            .game(row)
            .and_then(|game| Some((digest(game)?, self.is_favorite(game))))
        else {
            return;
        };
        // Never do the opposite of what the button said.
        if favorite != self.view.favorite {
            return;
        }
        match Favorites::set(profile, id, !favorite) {
            Ok(favorites) => {
                self.favorites = favorites;
                self.trouble = None;
                self.select(row);
                self.arrange();
            }
            Err(_) => self.refuse(LibraryStatus::FavoriteNotSaved),
        }
    }

    /// Take what the check has to show. True when the rows changed.
    fn observe(&mut self) -> bool {
        self.start();
        let news = self.check.as_ref().and_then(|check| {
            check
                .news
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
        });
        let Some(news) = news else { return false };
        self.status = news.status;
        self.fresh = matches!(news.status, LibraryStatus::Ready | LibraryStatus::Partial);
        self.view.done = news.done as i32;
        self.view.total = news.total as i32;
        let Some(games) = news.games else {
            return false;
        };
        self.games = games;
        self.arrange();
        true
    }

    fn select(&mut self, row: usize) {
        self.selected = self.game(row).cloned();
    }

    /// Whether the selected game can get a picture. The caller then asks for
    /// the file. Each action is refused when the button said something else.
    fn can_add_picture(&mut self, row: usize) -> Option<[u8; 32]> {
        let id = self.game(row).and_then(digest)?;
        if self.selected.as_ref().and_then(digest) != Some(id)
            || !matches!(
                self.pictures.state(),
                PictureState::None | PictureState::LeftOff
            )
        {
            return None;
        }
        if !self.pictures.can_add() {
            self.refuse_picture(id, LibraryStatus::PictureBusy);
            return None;
        }
        Some(id)
    }

    fn remove_picture(&mut self, row: usize) {
        if let Some(id) = self.game(row).and_then(digest)
            && self.selected.as_ref().and_then(digest) == Some(id)
            && self.pictures.state() == PictureState::Shown
        {
            self.picture_troubles.remove(&id);
            if !self.pictures.remove(id) {
                self.refuse_picture(id, LibraryStatus::PictureNotSaved);
            }
        }
    }

    fn refuse(&mut self, trouble: LibraryStatus) {
        self.trouble = Some(trouble);
        self.failed = true;
    }

    /// Why a press just now changed no picture. It replaces older troubles.
    fn refuse_picture(&mut self, game: [u8; 32], trouble: LibraryStatus) {
        self.trouble = None;
        self.add_picture_trouble(game, trouble);
    }

    /// A new one was not seen yet, even if the last one of this game was.
    fn add_picture_trouble(&mut self, game: [u8; 32], trouble: LibraryStatus) {
        self.picture_troubles.insert(game, trouble);
        self.picture_trouble_shown.take_if(|shown| *shown == game);
    }

    fn drop_shown_trouble(&mut self) {
        if let Some(game) = self.picture_trouble_shown.take() {
            self.picture_troubles.remove(&game);
        }
    }

    fn observe_picture(&mut self, id: Option<[u8; 32]>) {
        // Before a new failure of that game arrives.
        if self.picture_trouble_shown != id {
            self.drop_shown_trouble();
        }
        for (game, error) in self.pictures.observe() {
            let trouble = match error {
                ArtworkError::Source => LibraryStatus::PictureNotRead,
                ArtworkError::Profile => LibraryStatus::PictureNotSaved,
            };
            self.add_picture_trouble(game, trouble);
        }
        self.pictures.want(id.map(Into::into));
        self.view.picture = self.pictures.state();
        // Its game alone shows a failure, also over what a search found.
        if let Some(id) = id
            && let Some(trouble) = self.picture_troubles.get(&id)
            && self.trouble.is_none()
        {
            self.view.status = *trouble;
            self.failed |= self.picture_trouble_shown.replace(id) != Some(id);
        }
    }

    /// Announce how a check that the player asked for ended, and every new
    /// failure. Focus stays on a button that can't say either. A screen
    /// reader breaks off a message when the window becomes active again,
    /// so wait for that after a file chooser.
    fn tell(&mut self, previous: LibraryStatus, active: bool) {
        if self.view.status != previous {
            self.untold = false;
            if !self.asked {
                self.view.told = 0;
            } else if self.view.told != 0 {
                // Not the progress of a check, but still what a search finds.
                self.view.told = HELD;
            }
        }
        if std::mem::take(&mut self.failed) && self.view.refused {
            self.untold = true;
        }
        // The end of a check waits while the status shows a failure instead.
        let ended = self.ended() && !self.view.refused;
        if !self.untold && !ended {
            return;
        }
        if !active {
            self.view.told = HELD;
            return;
        }
        self.view.told = if self.told_second { 2 } else { 1 };
        self.told_second = !self.told_second;
        self.untold = false;
        if ended {
            self.asked = false;
        }
    }

    /// A check that the player asked for has ended.
    fn ended(&self) -> bool {
        self.asked && self.status != LibraryStatus::Checking
    }

    /// Settle the status, for the selected game's picture too, and what to
    /// announce about it.
    fn observe_status(&mut self, previous: LibraryStatus, game: Option<[u8; 32]>, active: bool) {
        self.view.status = self.shown_status();
        self.observe_picture(game);
        self.view.refused = refused(self.view.status);
        self.tell(previous, active);
    }

    /// Whether the list on Home should read its picture again. An add can
    /// end long after the panel was left.
    pub(super) fn take_added_picture(&mut self) -> bool {
        self.pictures.take_added()
    }

    #[cfg(test)]
    pub(super) fn add_picture(&mut self, game: [u8; 32], source: PathBuf) {
        self.pictures.add(game, source);
    }

    fn project_picture(&self, ui: &AppWindow) {
        let image = self.pictures.image().cloned().unwrap_or_default();
        if ui.get_library_picture() != image {
            ui.set_library_picture(image);
        }
    }

    fn shown_status(&self) -> LibraryStatus {
        self.trouble.unwrap_or(self.status)
    }

    pub(super) fn project(&mut self, ui: &AppWindow, active: bool) -> bool {
        let mut rows = self.observe();
        if !self.showing() && !ui.get_library().showing {
            // Nothing shows a check for a recent game, and its rows must not
            // cancel a key press on Home.
            self.view.key = ui.get_library().key;
            rows = false;
        }
        let selected = self.selected.as_ref().and_then(|game| self.find(game));
        self.view.selected = selected.map_or(-1, |row| row as i32);
        let game = selected.and_then(|row| self.game(row));
        let id = game.and_then(digest).filter(|_| self.showing());
        self.observe_status(ui.get_library().status, id, active);
        self.project_picture(ui);
        let game = selected.and_then(|row| self.game(row));
        let several = game.is_some_and(|game| game.kind == Kind::Several);
        let favorite = game.is_some_and(|game| self.is_favorite(game));
        (self.view.several, self.view.favorite) = (several, favorite);
        let previous = ui.get_library();
        if previous == self.view {
            return false;
        }
        rows |= previous.key != self.view.key;
        if rows {
            let text = ui.global::<PlayerMessages>();
            let labels = labels(&self.games);
            let rows = self
                .rows
                .iter()
                .map(|&row| {
                    let (label, game) = (labels[row].as_str(), &self.games[row]);
                    let label = if game.kind == Kind::Several {
                        text.invoke_several_games(label.into())
                    } else {
                        label.into()
                    };
                    let label = if self.is_favorite(game) {
                        text.invoke_favorite_game(label)
                    } else {
                        label
                    };
                    StandardListViewItem::from(if game.missing {
                        text.invoke_missing_game(label)
                    } else {
                        label
                    })
                })
                .collect::<Vec<_>>();
            ui.set_library_games(ModelRc::new(VecModel::from(rows)));
        }
        ui.set_library(self.view.clone());
        rows || previous.showing != self.view.showing
    }
}

/// File names, with their folder where a name comes up again.
fn labels(games: &[Game]) -> Vec<String> {
    let name = |game: &Game| super::recent::file_label(&game.path);
    let mut count = std::collections::HashMap::new();
    for game in games {
        *count.entry(name(game)).or_insert(0) += 1;
    }
    games
        .iter()
        .map(|game| {
            let shown = name(game);
            let folder = game.path.parent().and_then(Path::file_name);
            match folder {
                Some(folder) if count[&shown] > 1 => {
                    format!("{shown} ({})", folder.to_string_lossy())
                }
                _ => shown,
            }
        })
        .collect()
}

impl Desktop {
    pub(super) fn library_selected(&mut self, ui: &AppWindow, row: i32, key: &str) {
        if self.library.view.key == key
            && let Ok(row) = usize::try_from(row)
        {
            self.library.select(row);
            // The favorite button is about this game now.
            if self.library.project(ui, self.window_active(ui)) {
                self.menu.invalidate();
            }
        }
    }

    pub(super) fn library_search(&mut self, ui: &AppWindow, text: &str) {
        if self.library.showing() && !self.closing {
            self.library.search(text);
            self.observe(ui, false);
        }
    }

    pub(super) fn library_action(
        state: &Rc<RefCell<Self>>,
        ui: &AppWindow,
        action: LibraryAction,
        row: i32,
        key: &str,
    ) {
        let mut borrowed = state.borrow_mut();
        let desktop = &mut *borrowed;
        if desktop.closing || desktop.picking {
            return;
        }
        if action == LibraryAction::Show {
            if !desktop.idle() {
                return;
            }
            desktop.clear_panel_focus();
            desktop.message = SharedString::default();
            desktop.library.show(&desktop.profile);
            desktop.observe(ui, false);
            return;
        }
        if !desktop.library.showing() {
            return;
        }
        match action {
            LibraryAction::Show => {}
            LibraryAction::Back => desktop.library.close(true),
            LibraryAction::Check => desktop.library.begin_asked(&desktop.profile),
            LibraryAction::Favorite => {
                if let Ok(row) = usize::try_from(row)
                    && desktop.library.view.key == key
                {
                    desktop.library.toggle_favorite(&desktop.profile, row);
                }
            }
            LibraryAction::AddPicture | LibraryAction::RemovePicture => {
                let row = usize::try_from(row)
                    .ok()
                    .filter(|_| desktop.library.view.key == key);
                match row {
                    None => {}
                    Some(row) if action == LibraryAction::RemovePicture => {
                        desktop.library.remove_picture(row);
                    }
                    Some(row) => {
                        if let Some(game) = desktop.library.can_add_picture(row) {
                            drop(borrowed);
                            Self::choose_picture(state, ui, game);
                            return;
                        }
                    }
                }
            }
            LibraryAction::Open => {
                // Rows can change between a key press and its action.
                let game = usize::try_from(row)
                    .ok()
                    .filter(|_| desktop.library.view.key == key)
                    .and_then(|row| desktop.library.game(row).cloned());
                if let Some(game) = game {
                    desktop.library.selected = Some(game.clone());
                    // Home shows a failure, on Open game.
                    desktop.library.close(false);
                    desktop.listed_open = true;
                    desktop.open(ui, game.path, None, GameOpen::Listed);
                }
            }
            LibraryAction::ChooseFolder => {
                drop(borrowed);
                Self::choose_folder(state, ui);
                return;
            }
        }
        desktop.observe(ui, false);
    }

    /// List the games in a dropped folder, unless another folder is in use.
    pub(super) fn drop_folder(&mut self, ui: &AppWindow, folder: PathBuf) -> bool {
        if !self.idle() {
            return false;
        }
        self.message = SharedString::default();
        let settled = pinch64_player::settle(&self.profile, &folder);
        let current = self.library.folder();
        let (first, other) = (current.is_none(), current.is_some_and(|now| now != settled));
        if other {
            self.message = ui.global::<PlayerMessages>().get_other_folder();
        } else {
            self.clear_panel_focus();
            self.library.show(&self.profile);
            if first {
                self.library.choose(&self.profile, folder);
            }
        }
        self.observe(ui, false);
        !other
    }

    fn choose_picture(state: &Rc<RefCell<Self>>, ui: &AppWindow, game: [u8; 32]) {
        let refuse =
            move |library: &mut Library| library.refuse_picture(game, LibraryStatus::NoPicker);
        let Some(gamepad) = Self::start_picking(state, ui, refuse) else {
            return;
        };
        let parent = ui.clone_strong();
        let weak = Rc::downgrade(state);
        let text = ui.global::<PlayerMessages>();
        let (title, kind) = (text.get_picture_title(), text.get_picture_files());
        let task = Self::spawn_asker(state, gamepad, async move {
            let file = if gamepad {
                let formats = vec!["png", "jpg", "jpeg"];
                folders::ask(&weak, &parent, title, Want::File(formats)).await
            } else {
                rfd::AsyncFileDialog::new()
                    .set_parent(&parent.window().window_handle())
                    .set_title(title.as_str())
                    .add_filter(kind.as_str(), &["png", "jpg", "jpeg", "PNG", "JPG", "JPEG"])
                    .pick_file()
                    .await
                    .map(|file| file.path().to_owned())
            };
            Self::finish_picking(&weak, &parent, |desktop| {
                if let Some(file) = file {
                    desktop.library.trouble = None;
                    desktop.library.picture_troubles.remove(&game);
                    desktop.library.pictures.add(game, file);
                }
            });
        });
        if task.is_err() {
            Self::refuse_picking(state, ui, refuse);
        }
    }

    fn choose_folder(state: &Rc<RefCell<Self>>, ui: &AppWindow) {
        let refuse = |library: &mut Library| library.refuse(LibraryStatus::NoPicker);
        let Some(gamepad) = Self::start_picking(state, ui, refuse) else {
            return;
        };
        let parent = ui.clone_strong();
        let weak = Rc::downgrade(state);
        let title = ui.global::<PlayerMessages>().get_library_title();
        let task = Self::spawn_asker(state, gamepad, async move {
            let folder =
                folders::pick_folder(&weak, &parent, gamepad, title, folders::Want::GamesFolder)
                    .await;
            Self::finish_picking(&weak, &parent, |desktop| {
                if let Some(folder) = folder {
                    desktop.library.choose(&desktop.profile, folder);
                }
            });
        });
        if task.is_err() {
            Self::refuse_picking(state, ui, refuse);
        }
    }

    /// Whether a gamepad asked, unless there is no window to choose in.
    fn start_picking(
        state: &Rc<RefCell<Self>>,
        ui: &AppWindow,
        refuse: impl Fn(&mut Library),
    ) -> Option<bool> {
        let gamepad = ui.get_by_gamepad();
        if !gamepad && !ui.window().has_winit_window() {
            Self::refuse_picking(state, ui, refuse);
            return None;
        }
        let mut desktop = state.borrow_mut();
        desktop.picking = true;
        desktop.publish_keys();
        desktop.observe(ui, false);
        Some(gamepad)
    }

    fn refuse_picking(state: &Rc<RefCell<Self>>, ui: &AppWindow, refuse: impl Fn(&mut Library)) {
        let mut desktop = state.borrow_mut();
        desktop.picking = false;
        refuse(&mut desktop.library);
        desktop.publish_keys();
        desktop.observe(ui, false);
    }

    /// Use the choice, unless the player left meanwhile.
    fn finish_picking(
        state: &std::rc::Weak<RefCell<Self>>,
        ui: &AppWindow,
        choose: impl FnOnce(&mut Self),
    ) {
        let Some(state) = state.upgrade() else { return };
        let mut desktop = state.borrow_mut();
        desktop.picking = false;
        if !desktop.closing && desktop.library.showing() {
            choose(&mut desktop);
        }
        desktop.publish_keys();
        desktop.observe(ui, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver, Sender, channel};

    const ROM: &[u8] =
        include_bytes!("../../../pinch64-headless/tests/fixtures/libdragon-overlay/overlay.z64");

    struct Fixture {
        _directory: tempfile::TempDir,
        profile: PathBuf,
        folder: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let directory = tempfile::tempdir().unwrap();
            let profile = directory.path().join("profile");
            let folder = directory.path().join("games");
            std::fs::create_dir_all(&profile).unwrap();
            std::fs::create_dir(&folder).unwrap();
            std::fs::write(folder.join("One.z64"), ROM).unwrap();
            pinch64_player::save_folder(&profile, &folder, None).unwrap();
            Self {
                _directory: directory,
                profile,
                folder,
            }
        }

        fn stored(&self) -> bool {
            self.profile.join("library.bin").exists()
        }
    }

    /// Every check stops at each of its news until it gets a turn, as it
    /// would on a drive that does not answer.
    fn held(profile: &Path) -> (Library, Receiver<()>, Sender<()>) {
        let (stopped, stops) = channel();
        let (turn, turns) = channel();
        let turns = Mutex::new(turns);
        let library = Library::load(profile, move || {
            let _ = stopped.send(());
            let _ = turns.lock().unwrap().recv();
        });
        (library, stops, turn)
    }

    fn finish(library: &mut Library) {
        for _ in 0..2000 {
            library.observe();
            if library.status != LibraryStatus::Checking {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the check never ended");
    }

    #[test]
    fn what_a_player_asked_for_is_told_once_the_window_is_active() {
        use LibraryStatus::{Checking, NoPicker, PictureNotRead, Ready};
        let fixture = Fixture::new();
        let mut library = Library::load(&fixture.profile, || {});
        let mut previous = Ready;
        let mut look = |library: &mut Library, game: Option<[u8; 32]>, active| {
            library.observe_status(previous, game, active);
            previous = library.view.status;
            library.view.told
        };
        let (a, b) = (Some([1; 32]), Some([2; 32]));
        library.status = Ready;
        assert_eq!(look(&mut library, a, true), 0);

        // A failure waits for the window, and is told once.
        library.add_picture_trouble([1; 32], PictureNotRead);
        assert_eq!(look(&mut library, a, false), HELD);
        assert!(library.untold());
        assert_eq!(look(&mut library, a, true), 1);
        assert!(!library.untold());
        assert_eq!(look(&mut library, a, true), 1);
        // The same one again is new. Another game's waits for that game.
        library.add_picture_trouble([1; 32], PictureNotRead);
        assert_eq!(look(&mut library, a, true), 2);
        library.add_picture_trouble([2; 32], PictureNotRead);
        assert_eq!(look(&mut library, a, true), 2);
        assert_eq!(look(&mut library, b, true), 1);
        assert_eq!(look(&mut library, a, true), 0);

        // Neither a failure nor a search during a check loses its end, and
        // what the search finds is not held back.
        library.asked = true;
        library.status = Checking;
        library.add_picture_trouble([1; 32], PictureNotRead);
        assert_eq!(look(&mut library, a, true), 2);
        assert_eq!(look(&mut library, b, true), HELD);
        library.add_picture_trouble([2; 32], PictureNotRead);
        assert_eq!(look(&mut library, b, true), 1);
        library.search("one");
        assert_eq!(look(&mut library, b, true), 0);
        library.search("");
        assert_eq!(look(&mut library, b, true), 0);
        library.status = Ready;
        assert_eq!(look(&mut library, b, false), HELD);
        assert!(library.untold());
        assert_eq!(look(&mut library, b, true), 2);
        assert!(!library.untold());

        // An end behind a failure is told once the failure is gone.
        library.asked = true;
        library.status = Checking;
        library.refuse(NoPicker);
        assert_eq!(look(&mut library, b, true), 1);
        library.status = Ready;
        assert_eq!(look(&mut library, b, true), 1);
        library.trouble = None;
        assert_eq!(look(&mut library, b, true), 2);
        assert_eq!(look(&mut library, b, true), 2);

        // Both wait for the window: the failure first, then the end.
        library.asked = true;
        assert_eq!(look(&mut library, a, false), HELD);
        library.add_picture_trouble([1; 32], PictureNotRead);
        assert_eq!(look(&mut library, a, false), HELD);
        assert_eq!(look(&mut library, a, true), 1);
        assert_eq!(look(&mut library, b, true), 2);
    }

    #[test]
    fn leaving_does_not_wait_for_a_stuck_check_and_it_stores_nothing() {
        let fixture = Fixture::new();
        let (mut library, stops, turn) = held(&fixture.profile);
        library.show(&fixture.profile);
        stops.recv().unwrap();
        let news = Arc::downgrade(&library.check.as_ref().unwrap().news);
        // This would hang if it waited for the thread.
        library.close(true);
        assert!(!library.showing());
        assert!(news.upgrade().is_some(), "the check is still stuck");
        // It ends by itself once the drive answers.
        drop(turn);
        for _ in 0..2000 {
            if news.upgrade().is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(news.upgrade().is_none());
        assert!(!fixture.stored());

        // One that may finish does store its index.
        library.show(&fixture.profile);
        finish(&mut library);
        assert_eq!(library.games.len(), 1);
        assert!(fixture.stored());
    }

    #[test]
    fn a_stuck_check_leaves_the_next_one_alone() {
        let fixture = Fixture::new();
        let (mut library, stops, turn) = held(&fixture.profile);
        library.show(&fixture.profile);
        stops.recv().unwrap();
        library.close(true);
        library.show(&fixture.profile);
        assert_eq!(library.status, LibraryStatus::Checking);
        drop(turn);
        finish(&mut library);
        assert_eq!(library.status, LibraryStatus::Ready);
        assert_eq!(library.games.len(), 1);
    }

    #[test]
    fn reopening_on_a_dead_drive_starts_no_further_check() {
        let fixture = Fixture::new();
        let (mut library, stops, turn) = held(&fixture.profile);
        for _ in 0..10 {
            library.show(&fixture.profile);
            library.observe();
            assert_eq!(library.status, LibraryStatus::Checking);
            assert_eq!(library.workers.len(), 1);
            library.close(true);
        }
        stops.recv().unwrap();
        assert!(stops.try_recv().is_err(), "a second check started");

        // Another folder does not wait for that drive, up to a limit.
        library.show(&fixture.profile);
        for count in 2..=WORKERS + 2 {
            let folder = fixture.profile.join(count.to_string());
            std::fs::create_dir(&folder).unwrap();
            library.choose(&fixture.profile, folder);
            library.observe();
            assert_eq!(library.workers.len(), count.min(WORKERS));
        }
        assert!(library.check.is_none());
        // The last choice gets its check once an earlier one ends.
        drop(turn);
        finish(&mut library);
        assert_eq!(library.status, LibraryStatus::Ready);
        assert!(library.check.is_some());
    }

    #[cfg(unix)]
    #[test]
    fn a_portable_games_folder_can_be_chosen_under_a_link() {
        let root = tempfile::tempdir().unwrap();
        let app = root.path().join("disk/app");
        std::fs::create_dir_all(app.join("roms")).unwrap();
        std::os::unix::fs::symlink(root.path().join("disk"), root.path().join("link")).unwrap();
        let profile = app.join(pinch64_player::PORTABLE_PROFILE);
        let linked = root.path().join("link/app/roms");
        let mut library = Library::load(&profile, || {});
        library.choose(&profile, linked.clone());
        assert_eq!(library.folder, Some(app.join("roms")));
        // A check still running could write to the old place.
        finish(&mut library);
        std::fs::rename(&app, root.path().join("moved")).unwrap();
        let profile = root.path().join("moved/Pinch64-profile");
        let moved = Some(root.path().join("moved/roms"));
        assert_eq!(pinch64_player::load_folder(&profile).unwrap(), moved);

        // A choice stored under the other name can be replaced.
        std::fs::rename(root.path().join("moved"), &app).unwrap();
        let ordinary = app.join("ordinary");
        pinch64_player::save_folder(&ordinary, &linked, None).unwrap();
        let profile = app.join(pinch64_player::PORTABLE_PROFILE);
        std::fs::copy(
            ordinary.join("library-folder.bin"),
            profile.join("library-folder.bin"),
        )
        .unwrap();
        let mut library = Library::load(&profile, || {});
        library.choose(&profile, app.clone());
        assert_eq!(library.trouble, None);
        assert_eq!(pinch64_player::load_folder(&profile).unwrap(), Some(app));
    }

    #[test]
    fn a_running_check_does_not_hide_why_a_choice_failed() {
        let fixture = Fixture::new();
        let (mut library, stops, turn) = held(&fixture.profile);
        library.show(&fixture.profile);
        stops.recv().unwrap();
        let choice = fixture.profile.join("library-folder.bin");
        std::fs::write(&choice, b"damaged").unwrap();
        library.choose(&fixture.profile, fixture.profile.clone());
        drop(turn);
        finish(&mut library);
        assert_eq!(library.shown_status(), LibraryStatus::NotSaved);
        assert_eq!(library.folder.as_ref(), Some(&fixture.folder));
        library.begin(&fixture.profile);
        finish(&mut library);
        assert_eq!(library.shown_status(), LibraryStatus::Ready);
    }

    #[test]
    fn rows_from_before_do_not_outlive_their_files() {
        let fixture = Fixture::new();
        let mut library = Library::load(&fixture.profile, || {});
        library.show(&fixture.profile);
        finish(&mut library);
        assert_eq!(library.games.len(), 1);
        library.close(true);
        // As after a check that was left before it stored anything.
        std::fs::remove_file(fixture.profile.join("library.bin")).unwrap();
        std::fs::remove_file(fixture.folder.join("One.z64")).unwrap();
        library.show(&fixture.profile);
        finish(&mut library);
        assert_eq!(library.status, LibraryStatus::Ready);
        assert_eq!(library.games, []);
    }

    #[test]
    fn only_a_finished_check_since_the_last_game_tells_where_a_game_is() {
        let fixture = Fixture::new();
        let game = fixture.folder.join("One.z64");
        let mut library = Library::load(&fixture.profile, || {});
        library.search_hidden(&fixture.profile);
        finish(&mut library);
        let id = digest(&library.games[0]).unwrap();
        assert!(!library.showing());
        assert_eq!(library.locate(&id), Some(&*game));
        assert_eq!(library.locate(&[0; 32]), None);
        library.rest();
        assert_eq!(library.locate(&id), None);

        // Neither the stored list nor a file that is gone says where it is.
        let (mut library, stops, turn) = held(&fixture.profile);
        library.search_hidden(&fixture.profile);
        stops.recv().unwrap();
        library.observe();
        assert_eq!((library.games.len(), library.locate(&id)), (1, None));
        std::fs::rename(&fixture.folder, fixture.profile.join("away")).unwrap();
        drop(turn);
        finish(&mut library);
        assert_eq!(library.status, LibraryStatus::Unreachable);
        assert_eq!((library.games.len(), library.locate(&id)), (1, None));
    }

    #[test]
    fn a_game_stops_a_hidden_check_but_not_one_in_the_panel() {
        let fixture = Fixture::new();
        let (mut library, stops, turn) = held(&fixture.profile);
        library.search_hidden(&fixture.profile);
        stops.recv().unwrap();
        let cancel = library.check.as_ref().unwrap().cancel.clone();
        library.rest();
        assert!(cancel.load(Ordering::Relaxed) && !library.interrupted());
        library.show(&fixture.profile);
        // The panel has its own check, which this does not replace.
        library.search_hidden(&fixture.profile);
        library.rest();
        assert!(library.showing() && library.waiting.is_some());
        library.close(true);
        assert!(library.interrupted());
        drop(turn);
        library.search_hidden(&fixture.profile);
        assert!(!library.interrupted());
        finish(&mut library);
        library.close(true);
        assert!(!library.interrupted());
    }

    #[test]
    fn a_search_leaves_out_the_file_ending_unless_it_has_the_dot() {
        let game = |path: &str| Game {
            path: Path::new("/games.n64").join(path),
            kind: Kind::Several,
            missing: false,
        };
        let games = [
            game("Mario 64.z64"),
            game("Banjo.Z64"),
            game("n64 demos/Overlay v1.1.v64"),
            game("Pack.zip"),
        ];
        for (search, found) in [
            ("64", &[0, 2][..]),
            ("z", &[]),
            ("n64", &[2]),
            ("mario z64", &[]),
            (".z64", &[0, 1]),
            ("banjo.z64", &[1]),
            ("v1.1", &[2]),
            (".v", &[2]),
            ("zip", &[]),
        ] {
            let words: Vec<_> = search.split_whitespace().map(str::to_owned).collect();
            let rows: Vec<_> = (0..games.len())
                .filter(|&row| matches(&games[row], Path::new("/games.n64"), &words))
                .collect();
            assert_eq!(rows, found, "{search}");
        }
    }

    #[test]
    fn each_game_shows_why_its_own_picture_failed() {
        let fixture = Fixture::new();
        let mut library = Library::load(&fixture.profile, || {});
        let games = [[1; 32], [2; 32], [3; 32]];
        let status = |id: Option<[u8; 32]>, library: &mut Library| {
            library.view.status = LibraryStatus::Ready;
            library.observe_picture(id);
            library.view.status
        };
        for game in games {
            library.pictures.add(game, fixture.folder.join("gone.png"));
        }
        // They all fail while the panel is closed, and it opens after that.
        for _ in 0..2000 {
            status(None, &mut library);
            if library.picture_troubles.len() == games.len() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        library.begin(&fixture.profile);
        for game in &games[..2] {
            for _ in 0..2 {
                let seen = status(Some(*game), &mut library);
                assert_eq!(seen, LibraryStatus::PictureNotRead);
            }
        }
        // It was seen, so it is gone once its game is left or on a search.
        assert_eq!(status(Some(games[0]), &mut library), LibraryStatus::Ready);
        let seen = status(Some(games[2]), &mut library);
        assert_eq!(seen, LibraryStatus::PictureNotRead);
        library.search("one");
        assert_eq!(status(Some(games[2]), &mut library), LibraryStatus::Ready);

        // A press shows its failure over an older trouble of the panel.
        library.refuse(LibraryStatus::FavoriteNotSaved);
        library.refuse_picture(games[0], LibraryStatus::PictureBusy);
        let seen = status(Some(games[0]), &mut library);
        assert_eq!(seen, LibraryStatus::PictureBusy);
        // The next failure waits for its game while a trouble hides it.
        library.refuse(LibraryStatus::FavoriteNotSaved);
        library.add_picture_trouble(games[0], LibraryStatus::PictureNotRead);
        for id in [Some(games[0]), Some(games[1])] {
            let seen = status(id, &mut library);
            assert_ne!(seen, LibraryStatus::PictureNotRead);
        }
        library.trouble = None;
        let seen = status(Some(games[0]), &mut library);
        assert_eq!(seen, LibraryStatus::PictureNotRead);
    }
}
