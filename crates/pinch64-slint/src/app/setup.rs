// SPDX-License-Identifier: GPL-3.0-or-later

//! Window defaults and the next launch of this exact game are separate
//! editing contexts. The service owns saved settings and the active ports.
mod cheats;
pub(super) mod folder;
mod paks;

use pinch64_player::{
    ConsoleChoices, EditResult, GameChoice, Observation, PORTS, PakChoice, PakPreference, Pending,
    Phase, Presence, Problem, SaveChip, SaveDevice, SaveSource, TvChoice, Unusable,
};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::{
    AppWindow, SetupAction as Action, SetupChoice as Choice, SetupFault, SetupPage as Page,
    SetupPort, SetupStatus as Status, SetupView, Storage,
};

fn connection(mode: Option<Presence>) -> Choice {
    match mode {
        None => Choice::Inherit,
        Some(Presence::Auto) => Choice::Auto,
        Some(Presence::Connected) => Choice::Connected,
        Some(Presence::Empty) => Choice::Empty,
    }
}

fn accessory(pak: PakChoice) -> Choice {
    match pak {
        PakChoice::NoPak => Choice::NoPak,
        PakChoice::Controller => Choice::Controller,
        PakChoice::Rumble => Choice::Rumble,
        PakChoice::GameCard => Choice::GameCard,
        PakChoice::Transfer => Choice::Transfer,
        PakChoice::Mouse => Choice::Mouse,
        PakChoice::Voice => Choice::Voice,
    }
}

fn preference(pak: PakPreference) -> Choice {
    match pak {
        PakPreference::Auto => Choice::Auto,
        PakPreference::Manual(pak) => accessory(pak),
    }
}

fn row(view: &Observation, port: usize) -> SetupPort {
    let game = view.phase == Phase::Paused;
    let (mode, pak, number) = if game {
        let settings = view.game_settings;
        let mode = connection(settings.and_then(|ports| ports.presence[port]));
        let (pak, number) = match settings.map(|ports| ports.paks[port]) {
            Some(GameChoice::MountedCard(card)) => (Choice::Numbered, (card + 1) as i32),
            Some(GameChoice::Pak(Some(value))) => (preference(value), 0),
            _ => (Choice::Inherit, 0),
        };
        (mode, pak, number)
    } else {
        let mode = connection(Some(view.presence[port]));
        let pak = if mode == Choice::Empty {
            Choice::NoPak
        } else {
            preference(view.requested_paks[port])
        };
        (mode, pak, 0)
    };
    let plan = view.next_ports.map(|ports| ports[port]);
    SetupPort {
        next_mode: connection(plan.map(|port| port.presence)),
        next_pak: match plan {
            Some(port) if port.card.is_some() => Choice::Numbered,
            Some(port) => accessory(port.pak),
            None => Choice::Inherit,
        },
        next_card: plan.and_then(|port| port.card).map_or(0, i32::from),
        mode,
        pak,
        number,
        active_mode: connection(Some(view.presence[port])),
        // The fifth slot is the game's own card. It presents the same
        // Controller Pak to the guest as any of the four shared cards.
        active_pak: if view.installed_paks[port] == PakChoice::Controller
            && usize::from(view.cards[port]) == PORTS + 1
        {
            Choice::GameCard
        } else {
            accessory(view.installed_paks[port])
        },
        active_card: i32::from(view.cards[port]),
        automatic: accessory(view.auto_paks[port]),
        override_mode: view.session_ports & (1 << port) != 0,
        remembered_transfer: view.transfers[port].is_some(),
        override_pak: view.session_paks & (1 << port) != 0,
        cartridge: if game || pak != Choice::Transfer {
            SharedString::default()
        } else {
            view.requested_game_boys[port]
                .as_deref()
                .and_then(std::path::Path::file_name)
                .map_or_else(SharedString::default, |name| {
                    name.to_string_lossy().as_ref().into()
                })
        },
    }
}

fn chip(value: SaveChip) -> Choice {
    match value {
        SaveChip::Auto => Choice::Auto,
        SaveChip::Eeprom4k => Choice::Eeprom4k,
        SaveChip::Eeprom16k => Choice::Eeprom16k,
        SaveChip::Sram => Choice::Sram,
        SaveChip::BankedSram => Choice::BankedSram,
        SaveChip::LinearSram => Choice::LinearSram,
        SaveChip::FlashRam => Choice::FlashRam,
        SaveChip::FlashMx => Choice::FlashMx,
    }
}

fn region(value: TvChoice) -> Choice {
    match value {
        TvChoice::Auto => Choice::Auto,
        TvChoice::Ntsc => Choice::Ntsc,
        TvChoice::Pal => Choice::Pal,
        TvChoice::Mpal => Choice::Mpal,
    }
}

fn console_choice(
    mut console: ConsoleChoices,
    page: Page,
    value: Choice,
) -> Option<ConsoleChoices> {
    match page {
        Page::SaveChip => {
            console.save = SaveChip::ALL
                .iter()
                .copied()
                .find(|&item| chip(item) == value)?
        }
        Page::Region => {
            console.tv = TvChoice::ALL
                .iter()
                .copied()
                .find(|&item| region(item) == value)?
        }
        _ => return None,
    }
    Some(console)
}

fn choice(page: Page, value: Choice) -> Option<GameChoice> {
    Some(match (page, value) {
        (Page::Connection, Choice::Inherit) => GameChoice::Connection(None),
        (Page::Connection, Choice::Auto) => GameChoice::Connection(Some(Presence::Auto)),
        (Page::Connection, Choice::Connected) => GameChoice::Connection(Some(Presence::Connected)),
        (Page::Connection, Choice::Empty) => GameChoice::Connection(Some(Presence::Empty)),
        (Page::Accessory, Choice::Inherit) => GameChoice::Pak(None),
        (Page::Accessory, Choice::Auto) => GameChoice::Pak(Some(PakPreference::Auto)),
        (Page::Accessory, Choice::NoPak) => {
            GameChoice::Pak(Some(PakPreference::Manual(PakChoice::NoPak)))
        }
        (Page::Accessory, Choice::Controller) => {
            GameChoice::Pak(Some(PakPreference::Manual(PakChoice::Controller)))
        }
        (Page::Accessory, Choice::Rumble) => {
            GameChoice::Pak(Some(PakPreference::Manual(PakChoice::Rumble)))
        }
        _ => return None,
    })
}

fn outcome(result: EditResult, success: Status) -> Status {
    match result {
        EditResult::Saved => success,
        EditResult::Failed if success == Status::Repaired => Status::NotRepaired,
        EditResult::Unsynced if success == Status::Repaired => Status::RepairUnconfirmed,
        EditResult::Failed => Status::Failed,
        EditResult::Unsynced => Status::Unsynced,
        EditResult::Invalid => Status::Unavailable,
    }
}

fn scope(view: &Observation) -> Option<(Phase, u64)> {
    (matches!(view.phase, Phase::Home | Phase::Paused)
        && view.pending == Pending::None
        && view.problem != Problem::Worker)
        .then_some((view.phase, view.revision.session))
}

pub(super) struct Editor {
    scope: Option<(Phase, u64)>,
    serial: u64,
    launch_focus: Option<Action>,
    saving: Option<Status>,
    view: SetupView,
    cheats: cheats::Choice,
    folder: folder::Opener,
    dirty: bool,
}

impl Editor {
    pub fn new(readable: bool, profile: SharedString, portable: bool) -> Self {
        Self {
            scope: None,
            serial: 0,
            launch_focus: None,
            saving: None,
            view: SetupView {
                readable,
                profile,
                portable,
                ..Default::default()
            },
            cheats: cheats::Choice::default(),
            folder: folder::Opener::default(),
            dirty: false,
        }
    }

    /// Return the focus to Game setup on Home, whose message says why.
    pub fn return_home(&mut self) {
        self.view.return_focus = true;
        self.dirty = true;
    }

    pub fn showing(&self) -> bool {
        self.scope.is_some()
    }

    pub fn begin_launch(
        &mut self,
        view: &Observation,
        action: Action,
        key: SharedString,
    ) -> Option<super::Launch> {
        if self.scope.is_none()
            || self.scope != scope(view)
            || view.phase != Phase::Home
            || self.view.key != key
            || self.saving.is_some()
        {
            return None;
        }
        let mode = match action {
            Action::ImportCards
                if self.view.page == Page::Cards
                    && self.view.receipt.status == crate::CardStatus::Idle =>
            {
                super::Launch::Cards
            }
            Action::GameBoy if self.view.page == Page::Accessory && !self.view.game => {
                super::Launch::GameBoy(self.view.port as usize)
            }
            Action::CheatGame if self.can_start_cheats() => super::Launch::CheatGame,
            _ if self.view.page != Page::Overview => return None,
            Action::OpenPatched => super::Launch::Patched,
            Action::OpenCheats => super::Launch::Cheats,
            Action::OpenPaused => super::Launch::Paused,
            Action::OpenBuffered => super::Launch::Buffered,
            Action::ImportSave => super::Launch::Import,
            Action::RestoreCard => super::Launch::Restore,
            _ => return None,
        };
        self.view.focus = action;
        self.view.status = Status::Choosing;
        self.dirty = true;
        Some(mode)
    }

    pub fn finish_launch<T>(&mut self, view: &Observation, file: &Result<Option<T>, ()>) -> bool {
        if self.scope.is_none() || self.scope != scope(view) || self.view.status != Status::Choosing
        {
            return false;
        }
        self.dirty = true;
        self.view.status = match file {
            Err(()) => Status::PickerFailed,
            Ok(None) => Status::Ready,
            Ok(Some(_)) if self.view.page == Page::Cards => Status::Ready,
            // The chosen cartridge applies to the port being edited.
            Ok(Some(_)) if self.view.page == Page::Accessory => {
                self.view.page = Page::Overview;
                self.view.focus = Action::Accessory;
                Status::Ready
            }
            Ok(Some(_)) => {
                self.view.page = Page::Closed;
                self.scope = None;
                Status::Ready
            }
        };
        true
    }

    pub fn launched(&mut self, launch: super::Launch) {
        self.launch_focus = match launch {
            super::Launch::Patched => Some(Action::OpenPatched),
            super::Launch::CheatGame if self.cheats.from_home => None,
            super::Launch::Cheats | super::Launch::CheatGame => Some(Action::OpenCheats),
            super::Launch::Paused => Some(Action::OpenPaused),
            super::Launch::Buffered => Some(Action::OpenBuffered),
            super::Launch::Play
            | super::Launch::Cards
            | super::Launch::GameBoy(_)
            | super::Launch::HostRoom
            | super::Launch::JoinRoom
            | super::Launch::RoomCheats => None,
            super::Launch::Import => Some(Action::ImportSave),
            super::Launch::Restore => Some(Action::RestoreCard),
        };
    }

    // After cancelling a ZIP choice, retrying with Space must not run the
    // guest before Pause. Keep only the focus target until the worker reports
    // whether cancellation won. Opening a fresh panel retires the old key.
    fn restore_launch_focus(&mut self, next: &Observation, closing: bool) {
        if !closing
            && next.phase == Phase::Home
            && matches!(
                next.pending,
                Pending::Opening
                    | Pending::Choosing
                    | Pending::Recovering
                    | Pending::ConfirmingRecovery
            )
        {
            return;
        }
        if let Some(focus) = self.launch_focus.take()
            && !closing
            && next.phase == Phase::Home
            && next.problem == Problem::None
            && next.recovery == pinch64_player::Recovery::None
            && self.open(next)
        {
            self.view.focus = focus;
        }
    }

    pub(super) fn close(&mut self) {
        self.view.page = Page::Closed;
        self.view.room = false;
        self.view.return_focus = false;
        self.scope = None;
        self.dirty = true;
    }

    fn submitted(&mut self, accepted: bool, success: Status) -> Status {
        if !accepted {
            return Status::Unavailable;
        }
        self.saving = Some(success);
        Status::Saving
    }

    pub fn clear_focus(&mut self) {
        if self.view.return_focus {
            self.view.return_focus = false;
            self.dirty = true;
        }
    }

    pub fn open(&mut self, view: &Observation) -> bool {
        let Some(scope) = scope(view) else {
            return false;
        };
        self.scope = Some(scope);
        self.view.page = Page::Overview;
        self.view.live = false;
        self.view.room = false;
        self.view.focus = Action::Back;
        self.view.folder_failed = false;
        self.view.port = 0;
        self.view.return_focus = false;
        self.view.status = Status::Ready;
        self.dirty = true;
        true
    }

    pub fn observe(&mut self, ui: &AppWindow, next: &Observation, closing: bool) -> bool {
        self.restore_launch_focus(next, closing);
        let waiting = (self.saving.is_some() && next.pending == Pending::SavingSettings)
            || (self.view.page == Page::Cards && next.pending == Pending::InstallingCards)
            || (self.view.status == Status::Changing && next.pending == Pending::ChangingPak);
        if !waiting && self.view.status == Status::Changing {
            // The service retains its last result until the next command.
            // Leaving this slot retires the feedback about this particular card.
            self.view.status = Status::PakResult;
            self.dirty = true;
        }
        if self.scope.is_some() && !waiting && (closing || self.scope != scope(next)) {
            self.saving = None;
            self.scope = None;
            self.view.return_focus = false;
            self.view.page = Page::Closed;
            self.dirty = true;
        }
        if !waiting && let Some(success) = self.saving.take() {
            self.view.status = outcome(next.edit_result.unwrap_or(EditResult::Invalid), success);
            self.dirty = true;
        }
        if self.view.page == Page::Cards
            && let Some(result) = next.card_install
        {
            self.view.status = Status::Ready;
            self.view.receipt = super::cards::receipt(result);
            self.dirty = true;
        }
        // It can come much later, so it must not replace another status.
        // Nor does it retire a control: a new key would move the focus to an
        // older receipt that still shows.
        let folder_failed = self.folder.failed();
        self.view.folder_failed |= folder_failed;
        if !std::mem::take(&mut self.dirty) {
            if folder_failed {
                ui.set_setup(self.view.clone());
            }
            return folder_failed;
        }
        // A new key retires every control on the previous projection,
        // including a picker for the same port in another session.
        self.serial += 1;
        let panel = &mut self.view;
        panel.key = self.serial.to_string().into();
        if self.scope.is_some() {
            panel.game = next.phase == Phase::Paused;
            panel.blocked = next.save_blocked;
            panel.available = !panel.game || next.game_settings.is_some();
            panel.fault = match next.game_settings_problem.filter(|_| panel.game) {
                Some(Unusable::Damaged) => SetupFault::Damaged,
                Some(Unusable::Newer) => SetupFault::Newer,
                Some(Unusable::Unread) | None => SetupFault::None,
            };
            panel.uncertain = panel.game && panel.available && next.next_ports.is_none();
            panel.pause_on_disconnect = next.pause_on_disconnect;
            panel.memory = match next.requested_expansion {
                None => Choice::Auto,
                Some(false) => Choice::Standard,
                Some(true) => Choice::Expansion,
            };
            panel.save_chip = chip(next.console.save);
            panel.region = region(next.console.tv);
            panel.active_chip = chip(next.active_console.save);
            panel.manual_region = next.active_console.tv != TvChoice::Auto;
            panel.expanded = next.expansion_active;
            panel.television = next.television.map_or("", |tv| tv.label()).into();
            panel.memory_conflict = next.expansion_conflict;
            panel.missing = next.missing_save_card.unwrap_or_default() as i32;
            if panel.live && panel.page != Page::Cheats {
                panel.pak = paks::describe(next, panel.port as usize, panel.pak.index);
            }
            panel.storage = next
                .save_board
                .map_or(Storage::Unknown, |board| match board.device {
                    SaveDevice::Eeprom => Storage::Eeprom,
                    SaveDevice::Sram => Storage::Sram,
                    SaveDevice::FlashRam(_) => Storage::Flash,
                });
            panel.bytes = next.save_board.map_or(0, |board| board.bytes as i32);
            panel.manual = next
                .save_board
                .is_some_and(|board| board.source == SaveSource::Manual);
            panel.hint = next
                .save_board
                .is_some_and(|board| board.source == SaveSource::HeaderHint);
            let [card, a, b] = next.next_card_conflict.unwrap_or_default();
            panel.conflict = i32::from(card);
            panel.first = i32::from(a);
            panel.second = i32::from(b);
            panel.ports = ModelRc::new(VecModel::from(
                (0..PORTS).map(|port| row(next, port)).collect::<Vec<_>>(),
            ));
        }
        ui.set_setup(panel.clone());
        true
    }
}

impl super::Desktop {
    pub(super) fn import_cards(&mut self, source: std::path::PathBuf) {
        self.install_cards(pinch64_player::Action::ImportCards {
            profile: self.profile.clone(),
            source,
        });
    }

    fn install_cards(&mut self, request: pinch64_player::Action) {
        let panel = &mut self.setup.view;
        if panel.page != Page::Cards || panel.receipt.status != crate::CardStatus::Idle {
            return;
        }
        panel.focus = Action::Back;
        panel.status = if self.player.request(request) {
            Status::Saving
        } else {
            Status::Unavailable
        };
        self.setup.dirty = true;
    }

    /// Put a Transfer Pak holding the Game Boy ROM at `rom` in the port
    /// whose accessory the panel was editing, for this window.
    pub(super) fn insert_game_boy(&mut self, rom: std::path::PathBuf) {
        let port = self.setup.view.port as usize;
        self.setup.view.status = if self.view.presence.get(port) != Some(&Presence::Empty)
            && self.player.set_transfer_pak(port, Some(rom))
        {
            Status::Changed
        } else {
            Status::Unavailable
        };
        self.setup.view.focus = Action::Accessory;
        self.setup.dirty = true;
    }

    pub(super) fn cheat_search(&mut self, ui: &AppWindow, text: &str) {
        if self.setup.scope == scope(&self.view) && !self.closing && !self.picking {
            self.setup.search_cheats(text);
            self.observe(ui, false);
        }
    }

    fn apply_choice(&mut self, value: Choice) -> Status {
        let panel = &self.setup.view;
        if panel.page == Page::Memory && !panel.game {
            let requested = match value {
                Choice::Auto => None,
                Choice::Standard => Some(false),
                Choice::Expansion => Some(true),
                _ => return Status::Unavailable,
            };
            self.player.set_expansion_pak(requested);
            return Status::Changed;
        }
        let port = panel.port as usize;
        if !panel.game && panel.page == Page::Accessory && value == Choice::Voice {
            return if self.player.set_voice(port) {
                Status::Changed
            } else {
                Status::Unavailable
            };
        }
        if !panel.game && panel.page == Page::Accessory && value == Choice::Mouse {
            return if self.player.set_mouse(port) {
                Status::Changed
            } else {
                Status::Unavailable
            };
        }
        if !panel.game && panel.page == Page::Accessory && value == Choice::Transfer {
            if self.view.presence[port] == Presence::Empty
                || !self.player.set_transfer_pak(port, None)
            {
                return Status::Unavailable;
            }
            return Status::Changed;
        }
        let Some(next) = choice(panel.page, value) else {
            return Status::Unavailable;
        };
        if panel.game {
            // A title edit queues a stale-checked profile write.
            // It must leave the active session and saved state alone.
            let overrides = if panel.page == Page::Connection {
                self.view.session_ports
            } else {
                self.view.session_paks
            };
            let saved = if overrides & (1 << port) != 0 {
                Status::Overridden
            } else {
                Status::SavedGame
            };
            let accepted = self.player.save_game_port(&self.profile, port, next);
            return self.setup.submitted(accepted, saved);
        }
        match next {
            GameChoice::Connection(Some(mode)) => self.player.set_presence(port, mode),
            GameChoice::Pak(Some(pak)) if self.view.presence[port] != Presence::Empty => {
                self.player.set_pak(port, pak)
            }
            _ => return Status::Unavailable,
        }
        Status::Changed
    }

    pub(super) fn setup_action(
        &mut self,
        ui: &AppWindow,
        action: Action,
        port: i32,
        value: Choice,
        key: SharedString,
    ) {
        if !self.setup.showing()
            || self.setup.view.key != key
            || self.setup.saving.is_some()
            || self.closing
            || self.picking
            || self.setup.scope != scope(&self.view)
        {
            return;
        }
        let panel = &mut self.setup.view;
        if matches!(panel.page, Page::Paks | Page::Slot) {
            if self.pak_action(action, port, value) {
                self.setup.dirty = true;
                self.observe(ui, false);
            }
            return;
        }
        let home = !panel.game;
        let overview = panel.page == Page::Overview;
        match action {
            // To the room panel, which is still open behind it.
            Action::Back if panel.room => self.setup.close(),
            Action::Back
                if panel.page == Page::Cheats && !panel.live && self.setup.cheats.from_home =>
            {
                self.setup.close();
            }
            Action::Back if overview || panel.live && panel.page == Page::Cheats => {
                if panel.live {
                    // Which row of the pause menu to return to.
                    panel.focus = Action::OpenCheats;
                }
                panel.page = Page::Closed;
                panel.return_focus = true;
                self.setup.scope = None;
            }
            Action::Back => {
                // A cancelled or failed Game Boy chooser returns focus to its Pak row.
                if panel.focus == Action::GameBoy {
                    panel.focus = Action::Accessory;
                }
                if panel.page == Page::Cheats {
                    panel.focus = Action::OpenCheats;
                    panel.port = 0;
                }
                if panel.page == Page::Cards {
                    panel.focus = Action::Cards;
                    panel.receipt = Default::default();
                }
                panel.page = if panel.live {
                    Page::Paks
                } else {
                    Page::Overview
                };
                panel.status = Status::Ready;
            }
            Action::CreateCard if panel.page == Page::Cards && !panel.blocked => {
                self.install_cards(pinch64_player::Action::CreateCard {
                    profile: self.profile.clone(),
                });
            }
            _ if panel.page == Page::Cards => return,
            _ if panel.page == Page::Cheats => {
                if !self.setup.cheat_action(action, port) {
                    return;
                }
                if self.setup.view.live && action == Action::Cheat {
                    let on = self.setup.cheats_on();
                    if self.player.change_cheats(on.clone()) {
                        self.recents.cheats_changed(&self.profile, on);
                    } else {
                        self.setup.cheat_action(action, port);
                        self.setup.view.status = Status::Unavailable;
                    }
                }
            }
            Action::Cards if overview => {
                panel.page = Page::Cards;
                panel.status = Status::Ready;
                panel.receipt = Default::default();
            }
            // Console settings have their own file, independent of port repairs.
            Action::Choose
                if panel.game
                    && port == 0
                    && matches!(panel.page, Page::SaveChip | Page::Region) =>
            {
                let Some(console) = console_choice(self.view.console, panel.page, value) else {
                    return;
                };
                let accepted = self.player.set_console(console);
                panel.page = Page::Overview;
                self.setup.view.status = self.setup.submitted(accepted, Status::SavedGame);
            }
            Action::Choose if !overview && panel.available && panel.port == port => {
                if panel.focus == Action::GameBoy {
                    panel.focus = Action::Accessory;
                }
                let result = self.apply_choice(value);
                self.setup.view.voice_conflict = self.voice_conflict(ui);
                self.setup.view.status = result;
                self.setup.view.page = Page::Overview;
            }
            Action::ConfirmRepair if panel.page == Page::Repair => {
                let accepted = self.player.repair_game_ports(&self.profile);
                self.setup.view.status = self.setup.submitted(accepted, Status::Repaired);
                self.setup.view.page = Page::Overview;
            }
            _ if !overview => return,
            Action::AskRepair if panel.fault != SetupFault::None => {
                panel.page = Page::Repair;
                panel.status = Status::Ready;
            }
            Action::SaveChip | Action::Region if !home => {
                panel.page = if action == Action::SaveChip {
                    Page::SaveChip
                } else {
                    Page::Region
                };
                panel.port = 0;
                panel.status = Status::Ready;
            }
            Action::Memory if home => {
                panel.page = Page::Memory;
                panel.port = 0;
            }
            Action::Connection | Action::Accessory
                if panel.available && (0..PORTS as i32).contains(&port) =>
            {
                if action == Action::Accessory
                    && home
                    && self.view.presence[port as usize] == Presence::Empty
                {
                    return;
                }
                panel.page = if action == Action::Connection {
                    Page::Connection
                } else {
                    Page::Accessory
                };
                panel.port = port;
            }
            Action::Pause if home => {
                self.player
                    .set_pause_on_disconnect(!self.view.pause_on_disconnect);
                panel.status = Status::Changed;
            }
            Action::OpenProfile if home => {
                panel.status = Status::Ready;
                panel.folder_failed = false;
                self.setup
                    .folder
                    .open(&self.profile, super::wakeup(ui.as_weak()));
            }
            Action::Save if home && panel.readable => {
                let accepted = self.player.save_setup(&self.profile);
                self.setup.view.status = self.setup.submitted(accepted, Status::SavedDefaults);
            }
            Action::Defaults if home && self.player.reset_setup() => panel.status = Status::Reset,
            Action::Clear if home && self.player.clear_controller_overrides() => {
                panel.status = Status::Cleared
            }
            _ => return,
        }
        if overview {
            // A refreshed overview can reconstruct the port controls. Keep
            // a previous choice from stealing focus after an unrelated edit.
            self.setup.view.focus = action;
        }
        self.setup.dirty = true;
        self.observe(ui, false);
    }
}

#[test]
fn console_choices_change_only_the_selected_setting() {
    let old = ConsoleChoices {
        save: SaveChip::BankedSram,
        tv: TvChoice::Pal,
    };
    for (value, save) in [
        (Choice::Auto, SaveChip::Auto),
        (Choice::Eeprom4k, SaveChip::Eeprom4k),
        (Choice::Eeprom16k, SaveChip::Eeprom16k),
        (Choice::Sram, SaveChip::Sram),
        (Choice::BankedSram, SaveChip::BankedSram),
        (Choice::LinearSram, SaveChip::LinearSram),
        (Choice::FlashRam, SaveChip::FlashRam),
        (Choice::FlashMx, SaveChip::FlashMx),
    ] {
        assert_eq!(
            console_choice(old, Page::SaveChip, value),
            Some(ConsoleChoices { save, ..old })
        );
    }
    for (value, tv) in [
        (Choice::Auto, TvChoice::Auto),
        (Choice::Ntsc, TvChoice::Ntsc),
        (Choice::Pal, TvChoice::Pal),
        (Choice::Mpal, TvChoice::Mpal),
    ] {
        assert_eq!(
            console_choice(old, Page::Region, value),
            Some(ConsoleChoices { tv, ..old })
        );
    }
    assert_eq!(console_choice(old, Page::Region, Choice::Sram), None);
    assert_eq!(console_choice(old, Page::SaveChip, Choice::Pal), None);
    assert_eq!(console_choice(old, Page::Connection, Choice::Auto), None);
}

#[test]
fn zip_retry_restores_only_the_cancelled_setup_launch() {
    use super::Launch;
    let profile = tempfile::tempdir().unwrap();
    let (mut player, settings) = pinch64_player::Player::connect(profile.path(), || {}).unwrap();
    let mut view = player.observe(false);
    for (mode, focus) in [
        (Launch::Patched, Action::OpenPatched),
        (Launch::Cheats, Action::OpenCheats),
        (Launch::CheatGame, Action::OpenCheats),
        (Launch::Paused, Action::OpenPaused),
        (Launch::Buffered, Action::OpenBuffered),
    ] {
        for (phase, problem, closing, retry) in [
            (Phase::Home, Problem::None, false, true),
            (Phase::Paused, Problem::None, false, false),
            (Phase::Home, Problem::ArchiveChanged, false, false),
            (Phase::Home, Problem::None, true, false),
        ] {
            let mut editor = Editor::new(settings.hardware, SharedString::default(), false);
            editor.launched(mode);
            for pending in [Pending::Opening, Pending::Choosing, Pending::Opening] {
                view.pending = pending;
                editor.restore_launch_focus(&view, false);
                assert!(!editor.showing());
            }
            view.pending = Pending::None;
            view.phase = phase;
            view.problem = problem;
            editor.restore_launch_focus(&view, closing);
            assert_eq!(editor.showing(), retry);
            if retry {
                assert_eq!(editor.view.focus, focus);
                assert_eq!(editor.view.page, Page::Overview);
                assert!(editor.dirty);
            }
            assert!(editor.launch_focus.is_none());
            view.phase = Phase::Home;
            view.problem = Problem::None;
            if !retry {
                // A later return Home cannot revive an earlier mode.
                editor.restore_launch_focus(&view, false);
                assert!(!editor.showing());
            }
        }
    }
    let mut ordinary = Editor::new(settings.hardware, SharedString::default(), false);
    ordinary.launched(Launch::Play);
    ordinary.restore_launch_focus(&view, false);
    assert!(!ordinary.showing());
    // The list of a cheat file from Home came from there.
    ordinary.cheats.from_home = true;
    ordinary.launched(Launch::CheatGame);
    ordinary.restore_launch_focus(&view, false);
    assert!(!ordinary.showing());
    player.finish().unwrap();
}

// The Windows package runner has no Vulkan device.
#[cfg(slint_inspection)]
#[cfg_attr(windows, ignore = "requires a Windows Vulkan device")]
#[test]
fn a_repair_asks_and_then_lets_the_game_have_its_own_setup_again() {
    use crate::guest;
    use folder::tests::{connect, press};
    use sha2::{Digest, Sha256};
    i_slint_backend_testing::init_no_event_loop();
    let folder = tempfile::tempdir().unwrap();
    let (profile, game) = (folder.path().join("profile"), folder.path().join("a.z64"));
    let mut rom = guest::rom(guest::vi_ntsc(0x10_0000));
    // Report the console even when the guest programs an NTSC raster.
    rom[0x3e] = b'B';
    let digest = Sha256::digest(&rom);
    let name: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    std::fs::write(&game, rom).unwrap();
    std::fs::create_dir(&profile).unwrap();
    let path = profile.join(format!("ports-{name}.bin"));
    std::fs::write(&path, b"damaged").unwrap();
    let (ui, app) = connect(&profile, false, None);
    let until = |done: &dyn Fn() -> bool| {
        let begun = std::time::Instant::now();
        while !done() {
            assert!(begun.elapsed().as_secs() < 60, "{:?}", ui.get_setup());
            app.borrow_mut().observe(&ui, false);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    {
        // Without this choice the launch could mount the wrong card.
        let player = &mut app.borrow_mut().player;
        player.set_pak(0, PakPreference::Manual(PakChoice::NoPak));
        assert!(player.open(game.clone(), profile.clone(), true, false));
    }
    until(&|| {
        let view = &app.borrow().view;
        view.phase == Phase::Paused || view.problem != Problem::None
    });
    if app.borrow().view.problem == Problem::NoGraphicsDriver && std::env::var_os("CI").is_none() {
        eprintln!("skipped: no Vulkan device");
        app.borrow_mut().closing = true;
        drop(super::Desktop::finish(app));
        return;
    }
    assert_eq!(app.borrow().view.problem, Problem::None);

    let page = || (ui.get_setup().page, ui.get_setup().focus);
    press(&ui, "Game setup…");
    assert_eq!(ui.get_setup().television.as_str(), "PAL-M");

    // Even damaged port settings leave the independent console file editable.
    // These choices must also survive the port repair below.
    press(&ui, "Save chip · Auto");
    let stale = ui.get_setup().key;
    press(&ui, "EEPROM (4 Kbit)");
    until(&|| ui.get_setup().status != Status::Saving);
    assert_eq!(ui.get_setup().status, Status::SavedGame);
    press(&ui, "Console region · Auto");
    ui.invoke_setup_action(Action::Choose, 0, Choice::Auto, stale);
    assert_eq!(ui.get_setup().page, Page::Region);
    press(&ui, "NTSC");
    until(&|| ui.get_setup().status != Status::Saving);
    assert_eq!(ui.get_setup().status, Status::SavedGame);
    let choices = ConsoleChoices {
        save: SaveChip::Eeprom4k,
        tv: TvChoice::Ntsc,
    };
    assert_eq!(app.borrow().view.console, choices);
    assert_eq!(app.borrow().view.active_console, ConsoleChoices::default());
    assert_eq!(ui.get_setup().television.as_str(), "PAL-M");
    assert_eq!(ui.get_setup().storage, Storage::Sram);
    assert!(!ui.get_setup().manual);

    press(&ui, "Repair this game’s setup…");
    assert_eq!(page(), (Page::Repair, Action::AskRepair));
    press(&ui, "Cancel");
    assert_eq!(page(), (Page::Overview, Action::AskRepair));
    assert_eq!(std::fs::read(&path).unwrap(), b"damaged");

    press(&ui, "Repair this game’s setup…");
    press(&ui, "Use the profile’s setup");
    until(&|| ui.get_setup().status != Status::Saving);
    assert_eq!(ui.get_setup().status, Status::Repaired);
    assert_eq!(ui.get_setup().page, Page::Overview);
    assert!(ui.get_setup().available);
    let kept = path.with_extension("unusable");
    assert_eq!(std::fs::read(kept).unwrap(), b"damaged");
    // The card that matches the controller, which Auto would not mount.
    press(&ui, "Pak 1 · Use profile");
    press(&ui, "Controller Pak (Card 1)");
    until(&|| ui.get_setup().status != Status::Saving);
    assert!(path.is_file());
    press(&ui, "Done");
    press(&ui, "End game");
    until(&|| app.borrow().view.phase == Phase::Home);

    assert!(app.borrow_mut().player.open(game, profile, true, false));
    until(&|| {
        app.borrow().view.phase == Phase::Paused || app.borrow().view.problem != Problem::None
    });
    assert_eq!(app.borrow().view.problem, Problem::None);
    assert_eq!(app.borrow().view.active_console, choices);
    press(&ui, "Game setup…");
    let active = ui.get_setup();
    assert_eq!(active.television.as_str(), "NTSC");
    assert!(active.manual_region && active.manual);
    assert_eq!(active.storage, Storage::Eeprom);
    assert_eq!(active.bytes, 512);
    press(&ui, "Save chip · EEPROM (4 Kbit)");
    press(&ui, "Back");
    press(&ui, "Done");
    press(&ui, "End game");
    until(&|| app.borrow().view.phase == Phase::Home);
    app.borrow_mut().closing = true;
    drop(super::Desktop::finish(app));
}

#[test]
fn a_repair_is_offered_for_a_known_fault_of_the_paused_game_alone() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().unwrap();
    let profile = tempfile::tempdir().unwrap();
    let (mut player, _) = pinch64_player::Player::connect(profile.path(), || {}).unwrap();
    let mut view = player.observe(false);
    for (phase, problem, fault) in [
        (Phase::Paused, Unusable::Damaged, SetupFault::Damaged),
        (Phase::Paused, Unusable::Newer, SetupFault::Newer),
        (Phase::Paused, Unusable::Unread, SetupFault::None),
        (Phase::Home, Unusable::Damaged, SetupFault::None),
    ] {
        view.phase = phase;
        view.game_settings_problem = Some(problem);
        let mut editor = Editor::new(true, SharedString::default(), false);
        assert!(editor.open(&view));
        assert!(editor.observe(&ui, &view, false));
        assert_eq!(ui.get_setup().fault, fault);
        assert_eq!(ui.get_setup().available, phase == Phase::Home);
    }

    // A failure says that nothing changed, not that a save failed.
    for (result, status) in [
        (EditResult::Saved, Status::Repaired),
        (EditResult::Failed, Status::NotRepaired),
        (EditResult::Unsynced, Status::RepairUnconfirmed),
    ] {
        assert_eq!(outcome(result, Status::Repaired), status);
    }
    assert_eq!(
        outcome(EditResult::Failed, Status::SavedGame),
        Status::Failed
    );
    player.finish().unwrap();
}

#[test]
fn automatic_transfer_is_not_a_remembered_override() {
    use pinch64_player::{PortPlan, recent::Transfer};
    let profile = tempfile::tempdir().unwrap();
    let (mut player, _) = pinch64_player::Player::connect(profile.path(), || {}).unwrap();
    let mut view = player.observe(false);
    view.phase = Phase::Paused;
    view.session_paks = 1;
    view.auto_paks[0] = PakChoice::Transfer;
    view.auto_paks[3] = PakChoice::Voice;
    let mut plans = [PortPlan {
        presence: Presence::Auto,
        pak: PakChoice::NoPak,
        card: None,
    }; 4];
    plans[0].pak = PakChoice::Transfer;
    view.next_ports = Some(plans);
    assert_eq!(row(&view, 3).automatic, Choice::Voice);
    assert_eq!(row(&view, 3).next_pak, Choice::NoPak);
    assert_eq!(row(&view, 0).next_pak, Choice::Transfer);
    assert!(row(&view, 0).override_pak);
    assert!(!row(&view, 0).remembered_transfer);
    std::sync::Arc::make_mut(&mut view.transfers)[0] = Some(Transfer::Empty);
    assert!(row(&view, 0).remembered_transfer);
    player.finish().unwrap();
}
