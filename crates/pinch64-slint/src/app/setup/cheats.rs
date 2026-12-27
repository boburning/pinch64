// SPDX-License-Identifier: GPL-3.0-or-later

//! The page of Game setup that lists a file's cheats. A file can hold
//! thousands, so only the first that the search finds have a row.

use super::{Action, Editor, Page, Status};
use crate::SetupCheat;
use pinch64_player::{CheatFile, Observation, Phase};
use slint::{Model, VecModel};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    rc::Rc,
};

const ROWS: usize = 50;

#[derive(Default)]
pub(super) struct Choice {
    file: PathBuf,
    cheats: Vec<SetupCheat>,
    /// The search, as lowercase words.
    words: Vec<String>,
    /// The cheat in each row.
    shown: Vec<usize>,
    /// These change in place, so the one in use keeps its focus.
    rows: Rc<VecModel<SetupCheat>>,
    /// The file came from Home and not from Game setup, so Back leads there.
    pub(super) from_home: bool,
}

impl Choice {
    /// Make the rows again. A row that has the focus loses it.
    fn arrange(&mut self) -> usize {
        let found = |cheat: &SetupCheat| {
            let name = cheat.name.to_lowercase();
            self.words.iter().all(|word| name.contains(word))
        };
        let mut found: Vec<_> = (0..self.cheats.len())
            .filter(|&cheat| found(&self.cheats[cheat]))
            .collect();
        let count = found.len();
        // Those that are on would be hard to find again further down, and a
        // real file can start with a page of those that can't be used.
        found.sort_by_key(|&cheat| {
            let cheat = &self.cheats[cheat];
            (cheat.broken > 0, !cheat.on)
        });
        found.truncate(ROWS);
        let rows: Vec<_> = found
            .iter()
            .map(|&cheat| self.cheats[cheat].clone())
            .collect();
        self.rows = Rc::new(VecModel::from(rows));
        self.shown = found;
        count
    }
}

impl Editor {
    /// List a file's cheats as this window last left them, or else with those
    /// that were `played` turned on.
    pub fn choose_cheats(
        &mut self,
        view: &Observation,
        file: PathBuf,
        cheats: &CheatFile,
        played: Option<Vec<String>>,
    ) {
        if !self.open(view) {
            return;
        }
        let played: Option<HashSet<String>> = played.map(|played| played.into_iter().collect());
        // Kept even if no game started. One that could not be used was not
        // turned off, so it may come back once it can.
        let mut left = HashMap::new();
        if self.cheats.file == file {
            let usable = self.cheats.cheats.iter().filter(|cheat| cheat.broken == 0);
            left.extend(usable.map(|cheat| (cheat.name.to_string(), cheat.on)));
        }
        let on = |cheat: &pinch64_player::Cheat| {
            cheat.error().is_none()
                && left.get(&cheat.name).copied().unwrap_or_else(|| {
                    let played = played.as_ref();
                    played.map_or(cheat.on, |played| played.contains(&cheat.name))
                })
        };
        self.cheats = Choice {
            cheats: cheats
                .cheats()
                .iter()
                .map(|cheat| SetupCheat {
                    name: cheat.name.as_str().into(),
                    on: on(cheat),
                    broken: cheat.error().map_or(0, |error| error.line as i32),
                    boot: cheat.has_boot_codes(),
                })
                .collect(),
            file,
            ..Choice::default()
        };
        let name = self.cheats.file.file_name().unwrap_or_default();
        self.view.cheat_file = name.to_string_lossy().as_ref().into();
        self.view.page = Page::Cheats;
        self.view.unnamed = cheats.has_unnamed();
        self.view.cheats_total = self.cheats.cheats.len() as i32;
        self.show_cheats();
        if self.view.unnamed || self.view.cheats_on > 0 {
            self.view.focus = Action::CheatGame;
        } else {
            self.focus_first_cheat();
        }
    }

    /// The same for a file chosen in Open game or dropped on Home.
    pub fn choose_home_cheats(
        &mut self,
        view: &Observation,
        file: PathBuf,
        cheats: &CheatFile,
        played: Option<Vec<String>>,
    ) {
        self.choose_cheats(view, file, cheats, played);
        self.cheats.from_home = true;
    }

    /// The same for a game that this player hosts. The room panel is open, and
    /// gets them from [`Self::take_room_cheats`].
    pub fn choose_room_cheats(
        &mut self,
        view: &Observation,
        file: PathBuf,
        cheats: &CheatFile,
        played: Option<Vec<String>>,
    ) {
        self.choose_cheats(view, file, cheats, played);
        self.view.room = self.view.page == Page::Cheats;
    }

    pub fn for_room(&self) -> bool {
        self.view.room
    }

    pub fn take_room_cheats(&mut self, key: &str) -> Option<(PathBuf, Vec<String>)> {
        if !self.view.room || self.view.key != key {
            return None;
        }
        let chosen = self.chosen_cheats()?;
        self.close();
        Some(chosen)
    }

    /// The cheats of the game in play, from its pause menu. They change at
    /// once, so there is no next step.
    pub(in crate::app) fn open_cheats(&mut self, view: &Observation) -> bool {
        let Some(cheats) = &view.cheats else {
            return false;
        };
        if view.phase != Phase::Paused || cheats.list.cheats().is_empty() || !self.open(view) {
            return false;
        }
        // The game has them as they are now, whatever this list last had.
        self.cheats = Choice::default();
        let on = Some(cheats.on.clone());
        self.choose_cheats(view, cheats.file.clone(), &cheats.list, on);
        self.view.live = true;
        self.focus_first_cheat();
        true
    }

    fn show_cheats(&mut self) {
        self.view.cheats_found = self.cheats.arrange() as i32;
        self.view.searching = !self.cheats.words.is_empty();
        self.view.cheats = self.cheats.rows.clone().into();
        self.count_cheats();
    }

    fn count_cheats(&mut self) {
        let on = self.cheats.cheats.iter().filter(|cheat| cheat.on);
        self.view.cheats_on = on.count() as i32;
        self.view.status = Status::Ready;
        self.dirty = true;
    }

    fn focus_first_cheat(&mut self) {
        let first = self.first_cheat();
        self.view.port = first.unwrap_or_default() as i32;
        self.view.focus = if first.is_some() {
            Action::Cheat
        } else {
            Action::Back
        };
    }

    fn first_cheat(&self) -> Option<usize> {
        self.cheats.rows.iter().position(|cheat| cheat.broken == 0)
    }

    pub fn search_cheats(&mut self, text: &str) {
        let words: Vec<_> = text
            .to_lowercase()
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        if self.view.page == Page::Cheats
            && self.view.status != Status::Choosing
            && words != self.cheats.words
        {
            self.cheats.words = words;
            // New rows must not take the focus from the search.
            self.view.focus = Action::CheatList;
            self.show_cheats();
        }
    }

    /// Act on a row or the list. False if that changes nothing.
    pub(super) fn cheat_action(&mut self, action: Action, row: i32) -> bool {
        match action {
            // From the search to its first result.
            Action::CheatList if self.first_cheat().is_some() => {
                self.show_cheats();
                self.focus_first_cheat();
                true
            }
            Action::Cheat => {
                let Some((row, &cheat)) = usize::try_from(row)
                    .ok()
                    .and_then(|row| Some((row, self.cheats.shown.get(row)?)))
                    .filter(|(_, cheat)| self.cheats.cheats[**cheat].broken == 0)
                else {
                    return false;
                };
                let cheat = &mut self.cheats.cheats[cheat];
                cheat.on = !cheat.on;
                self.cheats.rows.set_row_data(row, cheat.clone());
                self.view.port = row as i32;
                self.view.focus = Action::Cheat;
                self.count_cheats();
                true
            }
            _ => false,
        }
    }

    /// The names of what is turned on.
    pub(super) fn cheats_on(&self) -> Vec<String> {
        let on = self.cheats.cheats.iter().filter(|cheat| cheat.on);
        on.map(|cheat| cheat.name.to_string()).collect()
    }

    pub(super) fn can_start_cheats(&self) -> bool {
        self.view.page == Page::Cheats && (self.view.unnamed || self.view.cheats_on > 0)
    }

    /// The file on this page with what is turned on.
    pub fn chosen_cheats(&self) -> Option<(PathBuf, Vec<String>)> {
        self.can_start_cheats()
            .then(|| (self.cheats.file.clone(), self.cheats_on()))
    }
}

#[cfg(all(test, slint_inspection))]
#[test]
fn a_paused_game_lists_its_cheats_as_they_are_now() {
    use crate::AppWindow;
    use i_slint_backend_testing::ElementHandle;
    use pinch64_player::{GameCheats, Pending, Player};
    use slint::ComponentHandle;
    use std::sync::Arc;

    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    ui.show().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let (mut service, _) = Player::connect(directory.path(), || {}).unwrap();
    let mut view = service.observe(false);
    let mut editor = Editor::new(true, "".into(), false);
    view.phase = Phase::Paused;
    view.pending = Pending::None;
    assert!(!editor.open_cheats(&view), "opened without a cheat file");
    let playing = |text: &str, on: &[&str]| {
        Some(Arc::new(GameCheats {
            file: "cheats.txt".into(),
            list: Arc::new(CheatFile::parse(text, 8 << 20).unwrap()),
            on: on.iter().map(|&name| name.to_owned()).collect(),
            codes: on.len(),
        }))
    };
    view.cheats = playing("80001000 0063", &[]);
    assert!(!editor.open_cheats(&view), "nothing to turn on");

    // More rows than there are controllers.
    let text: String = (0..12)
        .map(|n| {
            format!(
                "[Item {n}]\n{}000100{n:X} 0001\n",
                if n == 0 { "F" } else { "8" }
            )
        })
        .collect();
    view.cheats = playing(&text, &["Item 7"]);
    assert!(editor.open_cheats(&view));
    editor.observe(&ui, &view, false);
    let shown = ui.get_setup();
    assert!(shown.live && shown.page == Page::Cheats);
    // The one that is on comes first and has the focus.
    assert_eq!((shown.focus, shown.port), (Action::Cheat, 0));
    let first = shown.cheats.row_data(0).unwrap();
    assert_eq!((first.name.as_str(), first.on), ("Item 7", true));
    let label = |label: &str| ElementHandle::find_by_accessible_label(&ui, label).count();
    assert_eq!(label("Item 7 · On"), 1);
    let waits = |label: &str| {
        let row = ElementHandle::find_by_accessible_label(&ui, label).next();
        let note = row.unwrap().accessible_description().unwrap_or_default();
        note.contains("restart")
    };
    assert!(waits("Item 0 · Off") && !waits("Item 1 · Off"));
    // Neither is a step here.
    assert!(shown.game);
    assert_eq!((label("Choose the game…"), label("Use profile")), (0, 0));
    assert!(editor.cheat_action(Action::Cheat, 8));
    editor.observe(&ui, &view, false);
    assert_eq!(editor.cheats_on(), ["Item 7", "Item 8"]);

    // The game did not take that change, so its own state returns.
    assert!(editor.open_cheats(&view));
    assert_eq!(editor.cheats_on(), ["Item 7"]);
    // The list closes with the game.
    view.phase = Phase::Home;
    editor.observe(&ui, &view, false);
    assert_eq!(ui.get_setup().page, Page::Closed);
    service.finish().unwrap();
}
