// SPDX-License-Identifier: GPL-3.0-or-later

//! The page of Game setup that lists a file's cheats. A file can hold
//! thousands, so only the first that the search finds have a row.

use super::{Action, Editor, Page, Status};
use crate::SetupCheat;
use pinch64_player::{AddOn, CheatFile, Observation};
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

    pub(super) fn can_start_cheats(&self) -> bool {
        self.view.page == Page::Cheats && (self.view.unnamed || self.view.cheats_on > 0)
    }

    /// The file on this page with what is turned on.
    pub fn chosen_cheats(&self) -> Option<AddOn> {
        let on = self.cheats.cheats.iter().filter(|cheat| cheat.on);
        self.can_start_cheats().then(|| AddOn::Cheats {
            file: self.cheats.file.clone(),
            on: Some(on.map(|cheat| cheat.name.to_string()).collect()),
        })
    }
}
