// SPDX-License-Identifier: GPL-3.0-or-later

//! Live changes affect the paused session. Only an explicit request to
//! remember the mounted card writes the next launch's settings.

use pinch64_player::{
    Action as Request, CardRisk, GameChoice, Observation, PORTS, PakChoice, PakResult, PakSpace,
    Pending, Phase, Presence,
};
use slint::{ModelRc, VecModel};

use super::{Action, Choice, Editor, Page, Status};
use crate::{Directory, PakFeedback as Feedback, PakView};

// Latin subset of the Controller Pak alphabet, as in libdragon mempak.c
// (98154dafd5ac50e74ee09a5de1035d24a53f54f0). Directory text is plain data.
fn letters(bytes: &[u8]) -> String {
    const TABLE: &[u8] = b" 0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ!\"#`*+,-./:=?@";
    bytes
        .iter()
        .take_while(|&&b| b != 0)
        .map(|&b| match b {
            0x0f..=0x41 => char::from(TABLE[usize::from(b - 0x0f)]),
            _ => char::REPLACEMENT_CHARACTER,
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

fn code(game: [u8; 4]) -> String {
    if game
        .iter()
        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    {
        game.into_iter().map(char::from).collect()
    } else {
        format!("{:08X}", u32::from_be_bytes(game))
    }
}

fn can_wait(view: &Observation) -> bool {
    view.phase == Phase::Paused
        && view.pending == Pending::None
        && view.pak_result == PakResult::Busy
        && !view.save_blocked
        && view.card_risk == CardRisk::None
}

pub(super) fn describe(view: &Observation, port: usize, index: i32) -> PakView {
    let mut info = PakView {
        feedback: match view.pak_result {
            PakResult::Idle => Feedback::Idle,
            PakResult::Inserted => Feedback::Inserted,
            PakResult::Removed => Feedback::Removed,
            PakResult::Busy => Feedback::Busy,
            PakResult::Unavailable => Feedback::Unavailable,
            PakResult::SavePending => Feedback::SavePending,
            PakResult::Locked => Feedback::Locked,
            PakResult::Unreadable => Feedback::Unreadable,
            PakResult::BusIdle => Feedback::BusIdle,
        },
        startup: view.guest_ticks == 0,
        risk: view.card_risk != CardRisk::None,
        can_wait: can_wait(view),
        game_card: port == 0 && view.game_card_available,
        free_cards: ModelRc::new(VecModel::from(
            (1..=PORTS as u8)
                .filter(|n| !view.cards.contains(n))
                .map(i32::from)
                .collect::<Vec<_>>(),
        )),
        ..Default::default()
    };
    if view.installed_paks[port] != PakChoice::Controller {
        return info;
    }
    info.directory = match view.space[port] {
        Some(PakSpace::Blank) => Directory::Blank,
        Some(PakSpace::Formatted {
            free_pages,
            free_notes,
        }) => {
            info.free_blocks = free_pages.into();
            info.free_notes = free_notes.into();
            Directory::Formatted
        }
        _ => Directory::Unknown,
    };
    let mut notes = view.notes[port].iter().filter(|n| n.blocks != 0);
    info.count = notes.clone().count() as i32;
    if info.count > 0 {
        info.index = index.rem_euclid(info.count);
        let note = notes.nth(info.index as usize).expect("counted note");
        info.note = letters(&note.name).into();
        info.extension = letters(&note.extension).into();
        info.game = code(note.game).into();
        info.blocks = note.blocks.into();
    }
    info
}

fn swap(view: &Observation, port: usize, choice: Choice, number: i32) -> Option<Request> {
    if view.phase != Phase::Paused
        || view.pending != Pending::None
        || view.save_blocked
        // Port replacements and Transfer Paks stay until the game ends.
        || view.installed_paks.get(port).is_some_and(|pak| {
            matches!(pak, PakChoice::Transfer | PakChoice::Mouse | PakChoice::Voice)
        })
        || view
            .presence
            .get(port)
            .is_none_or(|p| *p == Presence::Empty)
    {
        return None;
    }
    let empty = view.installed_paks[port] == PakChoice::NoPak;
    let (pak, card) = match choice {
        Choice::NoPak if !empty => (PakChoice::NoPak, port),
        Choice::Rumble if empty => (PakChoice::Rumble, port),
        Choice::Controller
            if empty
                && (1..=PORTS as i32).contains(&number)
                && !view.cards.contains(&(number as u8)) =>
        {
            (PakChoice::Controller, (number - 1) as usize)
        }
        Choice::GameCard if empty && port == 0 && view.game_card_available => {
            (PakChoice::GameCard, PORTS)
        }
        _ => return None,
    };
    Some(Request::ChangePak(port, pak, card))
}

impl Editor {
    pub(in crate::app) fn open_paks(&mut self, view: &Observation) -> bool {
        if view.phase != Phase::Paused || !self.open(view) {
            return false;
        }
        self.view.live = true;
        self.view.page = Page::Paks;
        true
    }
}

impl crate::app::Desktop {
    pub(super) fn pak_action(&mut self, action: Action, number: i32, choice: Choice) -> bool {
        let panel = &mut self.setup.view;
        let port = panel.port as usize;
        let detail = panel.page == Page::Slot;
        match action {
            Action::Back if detail => {
                panel.page = Page::Paks;
                panel.focus = Action::Inspect;
                panel.status = Status::Ready;
            }
            Action::Back => {
                panel.page = Page::Closed;
                panel.return_focus = true;
                self.setup.scope = None;
            }
            Action::Inspect
                if !detail
                    && (0..PORTS as i32).contains(&number)
                    && self.view.presence[number as usize] != Presence::Empty =>
            {
                panel.port = number;
                panel.page = Page::Slot;
                panel.focus = Action::Back;
                panel.pak.index = 0;
            }
            Action::Cards if !detail => {
                panel.page = Page::Cards;
                panel.focus = Action::Back;
                panel.receipt = Default::default();
            }
            Action::NextNote if detail && panel.pak.count > 1 => {
                panel.focus = Action::NextNote;
                panel.pak.index += 1;
            }
            Action::WaitIdle if can_wait(&self.view) => {
                if self.player.request(Request::ResumeForPaks) {
                    self.setup.scope = None;
                    panel.page = Page::Closed;
                } else {
                    panel.status = Status::Unavailable;
                }
            }
            Action::ChangePak if detail => {
                let Some(request) = swap(&self.view, port, choice, number) else {
                    return false;
                };
                panel.focus = Action::Back;
                panel.pak.index = 0;
                panel.status = if self.player.request(request) {
                    Status::Changing
                } else {
                    Status::Unavailable
                };
            }
            Action::Remember if detail && !self.view.save_blocked => {
                let Some(settings) = self.view.game_settings else {
                    return false;
                };
                let card = usize::from(self.view.cards[port]);
                if !(1..=PORTS).contains(&card)
                    || card == port + 1
                    || self.view.installed_paks[port] != PakChoice::Controller
                    || settings.paks[port] == GameChoice::MountedCard(card - 1)
                {
                    return false;
                }
                panel.focus = Action::Back;
                let result = if self.view.session_paks & (1 << port) != 0 {
                    Status::Overridden
                } else {
                    Status::SavedGame
                };
                let accepted = self.player.save_game_port(
                    &self.profile,
                    port,
                    GameChoice::MountedCard(card - 1),
                );
                self.setup.view.status = self.setup.submitted(accepted, result);
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pinch64_player::{PakNote, Player};

    #[test]
    fn contents_use_physical_note_order_and_literal_identifiers() {
        let dir = tempfile::tempdir().unwrap();
        let (mut service, _) = Player::connect(dir.path(), || {}).unwrap();
        let mut view = service.observe(false);
        service.finish().unwrap();
        view.installed_paks[1] = PakChoice::Controller;
        view.cards[1] = 4;
        view.space[1] = Some(PakSpace::Formatted {
            free_pages: 0,
            free_notes: 14,
        });
        let mut first = PakNote {
            game: *b"N4ZZ",
            blocks: 1,
            ..Default::default()
        };
        first.name[..9].copy_from_slice(&[15, 26, 51, 16, 25, 65, 15, 0, 28]);
        first.extension[0] = 52;
        view.notes[1][4] = first;
        view.notes[1][15] = PakNote {
            game: [0, 255, 65, 48],
            blocks: 122,
            ..Default::default()
        };
        let data = describe(&view, 1, 0);
        assert_eq!(data.directory, Directory::Formatted);
        assert_eq!((data.free_blocks, data.free_notes), (0, 14));
        assert_eq!((data.count, data.index, data.blocks), (2, 0, 1));
        assert_eq!(data.game, "N4ZZ");
        assert_eq!(data.note, "AZ09@");
        assert_eq!(data.extension, "!");
        let next = describe(&view, 1, 1);
        assert_eq!(next.index, 1);
        assert!(next.note.is_empty());
        assert_eq!(next.game, "00FF4130");
        assert_eq!(describe(&view, 1, 2).index, 0);
        assert_eq!(letters(&[14, 66, 0, 27]), "��");
        view.installed_paks[1] = PakChoice::Rumble;
        assert_eq!(describe(&view, 1, 0).count, 0);
    }

    #[test]
    fn swaps_require_paused_connected_ports_and_never_resume_through_a_warning() {
        let dir = tempfile::tempdir().unwrap();
        let (mut service, _) = Player::connect(dir.path(), || {}).unwrap();
        let mut view = service.observe(false);
        service.finish().unwrap();
        view.phase = Phase::Paused;
        view.presence = [Presence::Connected; PORTS];
        view.presence[3] = Presence::Empty;
        view.installed_paks[1] = PakChoice::Controller;
        view.cards[1] = 3;
        assert!(matches!(
            swap(&view, 0, Choice::Controller, 4),
            Some(Request::ChangePak(0, PakChoice::Controller, 3))
        ));
        for card in [-1, 0, 3, 5, i32::MAX] {
            assert!(swap(&view, 0, Choice::Controller, card).is_none());
        }
        assert!(swap(&view, 1, Choice::Rumble, 0).is_none());
        assert!(matches!(
            swap(&view, 1, Choice::NoPak, 0),
            Some(Request::ChangePak(1, PakChoice::NoPak, _))
        ));
        assert!(swap(&view, 3, Choice::Controller, 1).is_none());
        assert!(swap(&view, 4, Choice::Rumble, 0).is_none());
        assert!(swap(&view, 0, Choice::GameCard, 0).is_none());
        view.game_card_available = true;
        assert!(swap(&view, 2, Choice::GameCard, 0).is_none());
        assert!(matches!(
            swap(&view, 0, Choice::GameCard, 0),
            Some(Request::ChangePak(0, PakChoice::GameCard, 4))
        ));
        assert!(!can_wait(&view));
        view.pak_result = PakResult::Busy;
        assert!(can_wait(&view));
        view.card_risk = CardRisk::Note(2);
        assert!(!can_wait(&view));
        assert!(swap(&view, 1, Choice::NoPak, 0).is_some());
        view.card_risk = CardRisk::None;
        view.save_blocked = true;
        assert!(!can_wait(&view));
        assert!(swap(&view, 1, Choice::NoPak, 0).is_none());
        view.save_blocked = false;
        view.pending = Pending::ChangingPak;
        assert!(!can_wait(&view));
        assert!(swap(&view, 1, Choice::NoPak, 0).is_none());
        view.pending = Pending::None;
        view.phase = Phase::Playing;
        assert!(!can_wait(&view));
        assert!(swap(&view, 1, Choice::NoPak, 0).is_none());
    }
}
