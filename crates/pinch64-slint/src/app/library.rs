// SPDX-License-Identifier: GPL-3.0-or-later

//! The games folder panel. All reading of the folder happens on a thread
//! that nothing joins, because a dead network drive can hold it for
//! minutes. It checks files only while the panel is open.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use pinch64_player::library::{Game, Index, Kind, ScanError};
use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, ModelRc, SharedString, StandardListViewItem, VecModel};

use super::Desktop;
use super::launch::GameOpen;
use crate::{AppWindow, LibraryAction, LibraryStatus, LibraryView, PlayerMessages};

type Wake = Arc<dyn Fn() + Send + Sync>;

/// How often a running check shows its progress, and stores it. New rows
/// cancel a key press that is under way, so they must not be too frequent.
const SHOW: Duration = Duration::from_secs(1);
const STORE: Duration = Duration::from_secs(10);

/// What a check has to show. Games are absent when they did not change.
#[derive(Default)]
struct News {
    games: Option<Vec<Game>>,
    status: LibraryStatus,
    done: usize,
    total: usize,
}

struct Check {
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
        let check = Self {
            cancel: Arc::default(),
            news: Arc::default(),
        };
        let (cancel, news) = (check.cancel.clone(), check.news.clone());
        std::thread::Builder::new()
            .name("games folder".into())
            .spawn(move || run(&profile, &folder, &cancel, &news, &*wake))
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
    let mut shown = Vec::new();
    let mut show = |index: &Index, status, done, total| {
        let games = index.games();
        let changed = games != shown;
        let mut slot = news.lock().unwrap_or_else(PoisonError::into_inner);
        let waiting = slot.take().and_then(|news| news.games);
        *slot = Some(News {
            games: changed.then(|| games.clone()).or(waiting),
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

/// The row that shows the same game, or else the same file.
fn find(games: &[Game], wanted: &Game) -> Option<usize> {
    games
        .iter()
        .position(|game| match (game.kind, wanted.kind) {
            (Kind::Game { digest, .. }, Kind::Game { digest: known, .. }) => digest == known,
            _ => false,
        })
        .or_else(|| games.iter().position(|game| game.path == wanted.path))
}

pub(super) struct Library {
    folder: Option<PathBuf>,
    readable: bool,
    wake: Wake,
    check: Option<Check>,
    games: Vec<Game>,
    selected: Option<Game>,
    revision: u64,
    view: LibraryView,
}

impl Library {
    pub(super) fn load(profile: &Path, wake: impl Fn() + Send + Sync + 'static) -> Self {
        let folder = pinch64_player::load_folder(profile);
        Self {
            readable: folder.is_ok(),
            folder: folder.unwrap_or_default(),
            wake: Arc::new(wake),
            check: None,
            games: Vec::new(),
            selected: None,
            revision: 0,
            view: LibraryView::default(),
        }
    }

    pub(super) fn readable(&self) -> bool {
        self.readable
    }

    pub(super) fn showing(&self) -> bool {
        self.view.showing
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

    fn begin(&mut self, profile: &Path) {
        // Cancel the last one before a new one can store its index.
        self.check = None;
        self.view.folder = SharedString::default();
        self.view.status = LibraryStatus::Ready;
        self.new_key();
        let Some(folder) = &self.folder else { return };
        self.view.folder = folder.to_string_lossy().as_ref().into();
        self.view.status = LibraryStatus::Checking;
        (self.view.done, self.view.total) = (0, 0);
        self.check = Check::start(profile.to_owned(), folder.clone(), self.wake.clone());
        if self.check.is_none() {
            self.view.status = LibraryStatus::Partial;
        }
    }

    /// Closing the panel stops its check. The next one goes on from there.
    pub(super) fn close(&mut self, focus: bool) {
        self.check = None;
        self.view = LibraryView {
            return_focus: focus,
            ..LibraryView::default()
        };
        self.new_key();
    }

    fn choose(&mut self, profile: &Path, folder: PathBuf) {
        if pinch64_player::save_folder(profile, &folder, self.folder.as_deref()).is_err() {
            self.view.status = LibraryStatus::NotSaved;
            return;
        }
        self.folder = Some(folder);
        self.games.clear();
        self.selected = None;
        self.begin(profile);
    }

    fn new_key(&mut self) {
        self.revision += 1;
        self.view.key = self.revision.to_string().into();
    }

    /// Take what the check has to show. True when the rows changed.
    fn observe(&mut self) -> bool {
        let news = self.check.as_ref().and_then(|check| {
            check
                .news
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
        });
        let Some(news) = news else { return false };
        self.view.status = news.status;
        self.view.done = news.done as i32;
        self.view.total = news.total as i32;
        let Some(games) = news.games else {
            return false;
        };
        self.games = games;
        self.new_key();
        true
    }

    fn select(&mut self, row: usize) {
        self.selected = self.games.get(row).cloned();
    }

    pub(super) fn project(&mut self, ui: &AppWindow) -> bool {
        let mut rows = self.observe();
        self.view.selected = self
            .selected
            .as_ref()
            .and_then(|game| find(&self.games, game))
            .map_or(-1, |row| row as i32);
        let previous = ui.get_library();
        if previous == self.view {
            return false;
        }
        rows |= previous.key != self.view.key;
        if rows {
            let text = ui.global::<PlayerMessages>();
            let rows = labels(&self.games)
                .into_iter()
                .zip(&self.games)
                .map(|(label, game)| {
                    let label = if game.kind == Kind::Several {
                        text.invoke_several_games(label.into())
                    } else {
                        label.into()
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
    pub(super) fn library_selected(&mut self, row: i32, key: &str) {
        if self.library.view.key == key
            && let Ok(row) = usize::try_from(row)
        {
            self.library.select(row);
        }
    }

    pub(super) fn library_action(
        state: &Rc<RefCell<Self>>,
        ui: &AppWindow,
        action: LibraryAction,
        row: i32,
        key: &str,
    ) {
        let mut desktop = state.borrow_mut();
        let desktop = &mut *desktop;
        if desktop.closing || desktop.picking {
            return;
        }
        if action == LibraryAction::Show {
            if !desktop.idle() {
                return;
            }
            desktop.diagnostics.clear_focus();
            desktop.keyboard.clear_focus();
            desktop.setup.clear_focus();
            desktop.gamepads.clear_focus();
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
            LibraryAction::Check => desktop.library.begin(&desktop.profile),
            LibraryAction::Open => {
                // Rows can change between a key press and its action.
                let game = usize::try_from(row)
                    .ok()
                    .filter(|_| desktop.library.view.key == key)
                    .and_then(|row| desktop.library.games.get(row).cloned());
                if let Some(game) = game {
                    desktop.library.selected = Some(game.clone());
                    // Home shows a failure, on Open game.
                    desktop.library.close(false);
                    desktop.listed_open = true;
                    desktop.open(ui, game.path, GameOpen::Listed);
                    return;
                }
            }
            LibraryAction::ChooseFolder => {
                Self::choose_folder(state, desktop, ui);
                desktop.publish_keys();
            }
        }
        desktop.observe(ui, false);
    }

    fn choose_folder(state: &Rc<RefCell<Self>>, desktop: &mut Self, ui: &AppWindow) {
        if !ui.window().has_winit_window() {
            desktop.library.view.status = LibraryStatus::NoPicker;
            return;
        }
        desktop.picking = true;
        let parent = ui.clone_strong();
        let weak = Rc::downgrade(state);
        let title = ui.global::<PlayerMessages>().get_library_title();
        let task = slint::spawn_local(async move {
            let folder = rfd::AsyncFileDialog::new()
                .set_parent(&parent.window().window_handle())
                .set_title(title.as_str())
                .pick_folder()
                .await;
            let Some(state) = weak.upgrade() else { return };
            let mut desktop = state.borrow_mut();
            let desktop = &mut *desktop;
            desktop.picking = false;
            if let Some(folder) = folder
                && !desktop.closing
                && desktop.library.showing()
            {
                desktop
                    .library
                    .choose(&desktop.profile, folder.path().to_owned());
            }
            desktop.publish_keys();
            desktop.observe(&parent, false);
        });
        if task.is_err() {
            desktop.picking = false;
            desktop.library.view.status = LibraryStatus::NoPicker;
        }
    }
}
