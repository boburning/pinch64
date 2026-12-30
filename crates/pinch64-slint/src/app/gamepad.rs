// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::Path;

use pinch64_player::speed::Shortcut;
use pinch64_player::{
    ACTION_BUTTONS, Control, EditResult, Heard, Observation, PORTS, Pending, Phase, Player,
    Presence, Problem, Revision, SettingsStatus, SetupStep, Unusable,
};
use slint::{ModelRc, SharedString, VecModel};

use crate::{
    ButtonsProblem, GamepadAction as Action, GamepadCommand, GamepadDevice, GamepadPage as Page,
    GamepadStatus as Status, GamepadView, PressMode,
};

const ACTIONS: usize = ACTION_BUTTONS.len();
const SOURCES: usize = 17;

/// Controller 1's Back shortcuts follow its game controls as bindings
/// from `ACTIONS` on.
fn shortcut(binding: usize) -> Option<Shortcut> {
    Shortcut::ALL.get(binding.checked_sub(ACTIONS)?).copied()
}

// Device names are display strings. Even two identical names can refer to
// different connections. Keep the entire observation scope on the Rust side.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Observed {
    phase: Phase,
    revision: Revision,
    assignments: u32,
    missing: u32,
    reconnect: Option<usize>,
    presence: [Presence; PORTS],
    pause: bool,
    own_buttons: Option<bool>,
    own_buttons_kept: bool,
    buttons_problem: Option<Unusable>,
}

impl Observed {
    fn read(view: &Observation) -> Option<Self> {
        (matches!(view.phase, Phase::Home | Phase::Paused)
            && view.pending == Pending::None
            && view.problem != Problem::Worker)
            .then_some(Self {
                phase: view.phase,
                revision: view.revision,
                assignments: view.gamepad_revision,
                missing: view.missing_gamepads,
                reconnect: view.reconnect_port,
                presence: view.presence,
                pause: view.pause_on_disconnect,
                own_buttons: view.own_buttons,
                own_buttons_kept: view.own_buttons_kept,
                buttons_problem: view.buttons_problem,
            })
    }

    /// Whether the open game has buttons of its own, in use or kept.
    fn has_own_buttons(self) -> bool {
        self.own_buttons == Some(true) || self.own_buttons_kept
    }
}

fn devices(player: &Player, now: Observed) -> [GamepadDevice; PORTS] {
    std::array::from_fn(|index| {
        let name = player.gamepad_name(index);
        GamepadDevice {
            connected: name.is_some(),
            name: name.unwrap_or_default().into(),
            missing: now.missing & (1 << index) != 0,
            empty: now.presence[index] == Presence::Empty,
            forced: now.presence[index] == Presence::Connected,
        }
    })
}

/// The page that lists every controller.
fn overview(phase: Phase) -> Page {
    if phase == Phase::Home {
        Page::Home
    } else {
        Page::Assignments
    }
}

fn assignment(
    devices: &[GamepadDevice; PORTS],
    index: usize,
    selected: Option<usize>,
    reconnect: Option<usize>,
) -> Option<Action> {
    let device = &devices[index];
    if device.missing && (selected.is_none() || device.empty) {
        return Some(if reconnect == Some(index) {
            Action::CancelReconnect
        } else {
            Action::Reconnect
        });
    }
    if let Some(first) = selected {
        return if first == index {
            Some(Action::Deselect)
        } else if device.connected {
            Some(Action::Swap)
        } else if device.empty {
            None
        } else if device.missing {
            Some(Action::Replace)
        } else {
            Some(Action::Move)
        };
    }
    let destination = devices
        .iter()
        .enumerate()
        .any(|(i, other)| i != index && (other.connected || !other.empty));
    (device.connected && destination).then_some(Action::Select)
}

/// What Home offers for each controller.
fn home_rows(devices: &[GamepadDevice; PORTS], selected: Option<usize>) -> Vec<(Action, usize)> {
    (0..PORTS)
        .flat_map(|index| {
            // Controller 1's toggles and repeats also apply to its keys.
            let edit = (index == 0 || devices[index].connected).then_some(Action::Edit);
            let assign = assignment(devices, index, selected, None);
            [edit, assign]
                .into_iter()
                .flatten()
                .map(move |action| (action, index))
        })
        .collect()
}

fn limits(action: Action, [dead, full]: [u8; 2]) -> Option<[u8; 2]> {
    match action {
        Action::DeadZone => Some([
            match dead {
                0 => 12,
                12 => 24,
                24 => 0,
                _ => return None,
            },
            full,
        ]),
        Action::FullTravel => Some([
            dead,
            match full {
                127 => 111,
                111 => 95,
                95 => 127,
                _ => return None,
            },
        ]),
        Action::ResetStick => Some([12, 127]),
        _ => None,
    }
}

/// A port's toggle and repeat buttons after a Toggle command for N64 button
/// `index`, which goes from hold to toggle to repeat, or a ClearToggles
/// command.
fn next_presses([toggles, repeats]: [u16; 2], action: Action, index: usize) -> Option<[u16; 2]> {
    match action {
        Action::Toggle => {
            let bit = *ACTION_BUTTONS.get(index)?;
            Some(match press_mode([toggles, repeats], bit) {
                PressMode::Hold => [toggles | bit, repeats],
                PressMode::Toggle => [toggles & !bit, repeats | bit],
                PressMode::Repeat => [toggles, repeats & !bit],
            })
        }
        Action::ClearToggles => Some([0, 0]),
        _ => None,
    }
}

fn press_mode([toggles, repeats]: [u16; 2], bit: u16) -> PressMode {
    if toggles & bit != 0 {
        PressMode::Toggle
    } else if repeats & bit != 0 {
        PressMode::Repeat
    } else {
        PressMode::Hold
    }
}

/// The toggle and repeat buttons of `port`.
fn presses(player: &Player, port: usize) -> Option<[u16; 2]> {
    Some([player.toggle_mask(port)?, player.repeat_mask(port)?])
}

fn edit_status(result: EditResult, saved: Status) -> Status {
    match result {
        EditResult::Saved => saved,
        EditResult::Unsynced => Status::Unconfirmed,
        EditResult::Invalid => Status::Unavailable,
        EditResult::Failed => Status::Unchanged,
    }
}

pub(super) struct Editor {
    observed: Option<Observed>,
    serial: u64,
    dirty: bool,
    selected: Option<usize>,
    port: usize,
    binding: usize,
    saving: Option<Status>,
    focus: Option<(Action, usize)>,
    // The Slint model is shared with the UI. Keep command authorization private.
    choices: Vec<(Action, usize)>,
    moved: u32,
    unknown: std::sync::Arc<[String]>,
    setup: Option<SetupStep>,
    /// The page already shows a step of it.
    asking: bool,
    view: GamepadView,
}

impl Editor {
    pub fn new(settings: &SettingsStatus) -> Self {
        Self {
            observed: None,
            serial: 0,
            dirty: false,
            selected: None,
            port: 0,
            binding: 0,
            saving: None,
            focus: None,
            choices: Vec::new(),
            moved: 0,
            unknown: Default::default(),
            setup: None,
            asking: false,
            view: GamepadView {
                pad_warning: !settings.pads,
                stick_warning: !settings.sticks,
                speed_warning: !settings.speed,
                toggle_warning: !settings.toggles,
                layout_warning: !settings.layouts,
                order_warning: !settings.pad_order,
                ..GamepadView::default()
            },
        }
    }

    pub fn showing(&self) -> bool {
        self.observed.is_some()
    }

    pub fn clear_focus(&mut self) {
        if self.view.return_focus {
            self.view.return_focus = false;
            self.dirty = true;
        }
    }

    pub fn open(&mut self, view: &Observation) -> bool {
        let Some(observed) = Observed::read(view) else {
            return false;
        };
        if self.showing() {
            return false;
        }
        self.observed = Some(observed);
        self.view.showing = true;
        self.view.page = overview(observed.phase);
        self.dirty = true;
        true
    }

    pub fn close(&mut self, player: &mut Player) {
        let Some(previous) = self.observed.take() else {
            return;
        };
        player.cancel_setup();
        self.setup = None;
        if previous.phase == Phase::Paused {
            player.cancel_stick_travel();
            player.reconnect_gamepad(None, previous.assignments);
        }
        self.selected = None;
        self.focus = None;
        self.choices.clear();
        self.saving = None;
        self.moved = 0;
        self.view = GamepadView {
            pad_warning: self.view.pad_warning,
            stick_warning: self.view.stick_warning,
            speed_warning: self.view.speed_warning,
            toggle_warning: self.view.toggle_warning,
            layout_warning: self.view.layout_warning,
            order_warning: self.view.order_warning,
            ..GamepadView::default()
        };
        self.dirty = true;
    }

    // Only rebuild the small models on an actual transition. The regular
    // input pump can continue sampling a sweep without allocating UI rows.
    pub fn observe(
        &mut self,
        player: &mut Player,
        view: &Observation,
        sampled: bool,
    ) -> Option<GamepadView> {
        if let Some(mut previous) = self.observed {
            // Only this editor can have queued a write. Keep its projection
            // disabled until the worker and the service have both finished.
            if self.saving.is_some() && view.pending == Pending::SavingSettings {
                return std::mem::take(&mut self.dirty).then(|| self.view.clone());
            }
            let completion = self.saving.take().zip(view.edit_result);
            // The move itself changed the assignments before it was saved.
            self.dirty |= completion
                .is_some_and(|(saved, _)| matches!(saved, Status::Moved | Status::Swapped));
            if completion.is_some() {
                previous.revision.request = view.revision.request;
                self.observed = Some(previous);
            }
            if let Some(now) = Observed::read(view)
                && now.phase == previous.phase
                && now.revision == previous.revision
            {
                if now != previous {
                    // Home keeps a setup's result, but not a move's.
                    let moving = self.selected.is_some()
                        || matches!(
                            self.view.status,
                            Status::Moved | Status::Swapped | Status::Changed
                        );
                    if (self.view.page != Page::Home || moving)
                        && self.view.page != Page::Setup
                        && (now.assignments != previous.assignments
                            || now.missing != previous.missing
                            || now.presence != previous.presence)
                    {
                        if self.view.page == Page::Travel {
                            player.cancel_stick_travel();
                        }
                        self.assignments_changed(previous, now);
                    } else if now.assignments != previous.assignments {
                        self.forget_moved();
                    }
                    self.observed = Some(now);
                    self.dirty = true;
                }
                if let Some((saved, result)) = completion {
                    if matches!(result, EditResult::Saved | EditResult::Unsynced) {
                        match saved {
                            Status::RangeSaved => self.view.stick_warning = false,
                            Status::TogglesSaved => self.view.toggle_warning = false,
                            Status::Moved | Status::Swapped => self.view.order_warning = false,
                            Status::ShortcutSaved
                            | Status::OwnButtons
                            | Status::SharedButtons
                            | Status::Repaired
                            | Status::DeletedOwn
                            | Status::SetUp => {}
                            // This says nothing about the shared buttons.
                            _ if view.own_buttons == Some(true) => {}
                            _ => self.view.pad_warning = false,
                        }
                    }
                    // Hotplug can retire a control during the save. Stay
                    // at Assignments in that case, but still report errors.
                    let changed = self.view.page == Page::Assignments
                        || self.view.page == Page::Home && saved != Status::SetUp;
                    // These change in place. A repair or deletion can't be
                    // tried again once the file has its other name or none.
                    if !changed
                        && (result == EditResult::Saved
                            || matches!(saved, Status::Repaired | Status::DeletedOwn)
                                && result == EditResult::Unsynced)
                        && !matches!(
                            saved,
                            Status::SetUp
                                | Status::RangeSaved
                                | Status::TogglesSaved
                                | Status::OwnButtons
                                | Status::SharedButtons
                        )
                    {
                        self.back(player);
                    }
                    if !changed || result != EditResult::Saved {
                        self.view.status = match edit_status(result, saved) {
                            Status::Unchanged if saved == Status::Repaired => Status::NotRepaired,
                            Status::Unchanged
                                if matches!(saved, Status::Moved | Status::Swapped) =>
                            {
                                Status::OrderUnsaved
                            }
                            status => status,
                        };
                    }
                    self.dirty = true;
                }
                self.follow_setup(player);
                // These have no port. A page that is about the ports goes on.
                if self.unknown != view.unknown_controllers {
                    self.unknown = view.unknown_controllers.clone();
                    self.dirty |= matches!(self.view.page, Page::Home | Page::Assignments);
                }
                if self.dirty {
                    self.project(player, now);
                }
                // A command can move a device between service ticks. The
                // assignment revision is current immediately, but only a
                // device poll replaces the cached stick mask.
                if sampled && matches!(self.view.page, Page::Home | Page::Assignments) {
                    self.identify(view.moving_gamepad_sticks);
                }
            } else {
                self.close(player);
            }
        }
        std::mem::take(&mut self.dirty).then(|| self.view.clone())
    }

    /// Show what a controller's setup asks for, and save it at the end.
    fn follow_setup(&mut self, player: &mut Player) {
        if self.view.page != Page::Setup {
            return;
        }
        let step = player.controller_setup();
        if step.as_ref().is_some_and(|step| step.control.is_none()) {
            let learned = player.setup_learned();
            self.setup = None;
            self.view.page = Page::Home;
            self.dirty = true;
            if player.finish_setup() {
                self.submitted(true, Status::SetUp);
            } else {
                self.view.status = if learned {
                    Status::Unchanged
                } else {
                    Status::SetupEmpty
                };
            }
        } else if step.is_none() {
            self.setup = None;
            self.view.page = Page::Home;
            self.view.status = Status::SetupLost;
            self.dirty = true;
        } else if step != self.setup {
            self.setup = step;
            self.dirty = true;
        }
    }

    fn save_warning(&self) -> bool {
        matches!(
            self.view.status,
            Status::Unchanged | Status::NotRepaired | Status::Unconfirmed | Status::OrderUnsaved
        )
    }

    fn forget_moved(&mut self) {
        self.moved = 0;
        self.view.moved_ports = SharedString::default();
        self.view.moved_count = 0;
    }

    fn assignments_changed(&mut self, previous: Observed, now: Observed) {
        self.forget_moved();
        if self.dirty && matches!(self.view.status, Status::Moved | Status::Swapped) {
            // A successful guarded move itself advances the SDL revision.
            return;
        }
        let overview = overview(now.phase);
        let interrupted = self.selected.is_some()
            || self.view.page != overview
            || (self.dirty && self.view.status == Status::Changed);
        self.focus = None;
        self.selected = None;
        self.view.page = overview;
        // A worker wake and an SDL poll can both arrive before one paint.
        // Keep a save warning until the next accepted action.
        if self.save_warning() {
            return;
        }
        self.view.status = if interrupted {
            Status::Changed
        } else {
            Status::Idle
        };
        if let Some(port) = previous.reconnect
            && now.reconnect.is_none()
            && now.missing & (1 << port) == 0
        {
            self.view.destination = port as i32;
            self.view.status = Status::Reconnected;
            self.focus = Some((Action::Edit, port));
        }
    }

    fn identify(&mut self, moving: u32) {
        if moving == 0 || moving == self.moved {
            return;
        }
        self.moved = moving;
        let ports = (0..PORTS)
            .filter(|i| moving & (1 << i) != 0)
            .map(|i| (i + 1).to_string())
            .collect::<Vec<_>>();
        self.view.moved_count = ports.len() as i32;
        self.view.moved_ports = ports.join(", ").into();
        self.dirty = true;
    }

    fn project(&mut self, player: &Player, now: Observed) {
        let ui = &mut self.view;
        // The steps of a setup are one page, so that each press on the
        // controller doesn't move the focus from Cancel back to Skip.
        if self.setup.is_none() || !self.asking {
            self.serial += 1;
        }
        self.asking = self.setup.is_some();
        ui.key = self.serial.to_string().into();
        let unknown = self.unknown.iter().map(SharedString::from);
        ui.unknown = ModelRc::new(VecModel::from(unknown.collect::<Vec<_>>()));
        if let Some(step) = &self.setup {
            let place = |control| Control::ALL.iter().position(|&other| other == control);
            let index = |control| place(control).map_or(-1, |index| index as i32);
            ui.setup_name = step.name.as_str().into();
            ui.setup_control = step.control.map_or(-1, index);
            ui.setup_held = step.held;
            ui.setup_used = match step.heard {
                Heard::Used(control) => index(control),
                _ => -1,
            };
            ui.setup_not_stick = step.heard == Heard::NotStick;
        }
        ui.home = now.phase == Phase::Home;
        ui.pause_on_disconnect = now.pause;
        ui.own_buttons = now.own_buttons == Some(true);
        ui.buttons_problem = match now.buttons_problem {
            None => ButtonsProblem::None,
            Some(Unusable::Damaged) => ButtonsProblem::Damaged,
            Some(Unusable::Newer) => ButtonsProblem::Newer,
            Some(Unusable::Unread) => ButtonsProblem::Unreadable,
        };
        ui.reconnect = now.reconnect.map_or(-1, |i| i as i32);
        ui.selected = self.selected.map_or(-1, |i| i as i32);
        ui.port = self.port as i32;
        ui.binding = self.binding as i32;
        self.choices.clear();
        let mut add = |action, index| self.choices.push((action, index));
        let port = self.port;
        let masks = presses(player, port).unwrap_or_default();
        let modes = ACTION_BUTTONS.map(|bit| press_mode(masks, bit));
        ui.assisted_count = modes
            .iter()
            .filter(|&&mode| mode != PressMode::Hold)
            .count() as i32;
        ui.press_modes = ModelRc::new(VecModel::from(modes.to_vec()));
        match ui.page {
            Page::Home => {
                let devices = devices(player, now);
                let rows = home_rows(&devices, self.selected);
                ui.can_select = rows.iter().any(|&(action, _)| action == Action::Select);
                for (action, index) in rows {
                    add(action, index);
                }
                ui.devices = devices.into();
                if !ui.layout_warning {
                    for index in 0..self.unknown.len() {
                        add(Action::SetUp, index);
                    }
                    for index in (0..PORTS).filter(|&port| player.was_set_up(port)) {
                        add(Action::SetUpAgain, index);
                    }
                }
                add(Action::TogglePause, 0);
            }
            Page::Assignments => {
                let devices = devices(player, now);
                ui.missing = now.missing != 0;
                ui.can_select = false;
                for index in 0..PORTS {
                    add(Action::Edit, index);
                    if let Some(action) = assignment(&devices, index, self.selected, now.reconnect)
                    {
                        ui.can_select |= action == Action::Select;
                        add(action, index);
                    }
                }
                ui.devices = devices.into();
            }
            Page::Controls | Page::Source => {
                // Controller 1 also lists its shortcuts' sources, unless
                // speed.bin is unreadable and they can't change.
                let shortcuts = if port == 0 && !ui.speed_warning {
                    player.speed().shortcuts.to_vec()
                } else {
                    Vec::new()
                };
                let sources = (0..ACTIONS)
                    .map(|action| player.pad_source(port, action).map_or(-1, i32::from))
                    .chain(shortcuts.iter().map(|&source| i32::from(source)))
                    .collect::<Vec<_>>();
                if ui.page == Page::Controls {
                    ui.has_stick = player.has_left_stick(port);
                    ui.centered = player.has_stick_center(port);
                    ui.measured = player.has_stick_travel(port);
                    // These corrections end with the game.
                    if ui.has_stick && now.phase == Phase::Paused {
                        add(Action::CaptureCenter, port);
                        if ui.centered {
                            add(Action::ClearCenter, port);
                        }
                        add(Action::BeginTravel, port);
                        if ui.measured {
                            add(Action::ClearTravel, port);
                        }
                    }
                    if let Some([dead, full]) = player.stick_range(port) {
                        ui.dead_zone = i32::from(dead);
                        ui.full_travel = i32::from(full);
                        add(Action::DeadZone, port);
                        add(Action::FullTravel, port);
                        add(Action::ResetStick, port);
                    }
                    if now.own_buttons.is_some() {
                        add(Action::ButtonScope, port);
                    }
                    if now.has_own_buttons() {
                        add(Action::AskDelete, port);
                    }
                    if matches!(
                        now.buttons_problem,
                        Some(Unusable::Damaged | Unusable::Newer)
                    ) {
                        add(Action::AskRepair, port);
                    }
                    // A button meant for the game must not change in every
                    // other one. The shortcuts are the same in all of them.
                    let kept = now.buttons_problem.is_some();
                    for action in if kept { ACTIONS } else { 0 }..sources.len() {
                        add(Action::Choose, action);
                    }
                    add(Action::OpenToggles, port);
                    if !kept {
                        add(Action::AskReset, port);
                    }
                    ui.sources = ModelRc::new(VecModel::from(sources));
                } else {
                    // A shortcut shows only the other shortcuts' sources.
                    let range = if shortcut(self.binding).is_some() {
                        ACTIONS..sources.len()
                    } else {
                        0..ACTIONS
                    };
                    let mut used = vec![-1; SOURCES];
                    for action in range {
                        if let Some(slot) = used.get_mut(sources[action] as usize) {
                            *slot = action as i32;
                        }
                    }
                    for source in 0..SOURCES {
                        if shortcut(self.binding).is_none() || Shortcut::accepts(source as u8) {
                            add(Action::Bind, source);
                        }
                    }
                    if shortcut(self.binding) == Some(Shortcut::FrameAdvance) {
                        add(Action::Bind, usize::from(Shortcut::UNASSIGNED));
                    }
                    ui.used_by = ModelRc::new(VecModel::from(used));
                }
            }
            Page::Reset => add(Action::ConfirmReset, port),
            Page::Repair => add(Action::ConfirmRepair, port),
            Page::DeleteOwn => add(Action::ConfirmDelete, port),
            Page::Toggles => {
                for action in 0..ACTIONS {
                    add(Action::Toggle, action);
                }
                if masks != [0, 0] {
                    add(Action::ClearToggles, port);
                }
            }
            Page::Travel => add(Action::ApplyTravel, port),
            Page::Setup => add(Action::SkipControl, 0),
        }
        ui.focus_row = self
            .focus
            .and_then(|target| self.choices.iter().position(|&choice| choice == target))
            .map_or(-1, |row| row as i32);
        let commands = self
            .choices
            .iter()
            .map(|&(action, index)| GamepadCommand {
                action,
                index: index as i32,
                key: ui.key.clone(),
            })
            .collect::<Vec<_>>();
        ui.commands = ModelRc::new(VecModel::from(commands));
    }

    fn accepts(&self, now: Observed, cmd: &GamepadCommand) -> bool {
        let Ok(index) = usize::try_from(cmd.index) else {
            return false;
        };
        !self.dirty
            && self.saving.is_none()
            && self.observed == Some(now)
            && cmd.key == self.view.key
            && ((cmd.action == Action::Back && cmd.index == 0)
                || self.choices.contains(&(cmd.action, index)))
    }

    fn submitted(&mut self, accepted: bool, saved: Status) {
        if accepted {
            self.saving = Some(saved);
            self.view.status = Status::Saving;
            self.view.key = SharedString::default();
        } else {
            self.view.status = Status::Unavailable;
        }
    }

    fn back(&mut self, player: &mut Player) {
        let port = self.port;
        match self.view.page {
            Page::Home | Page::Assignments => {
                self.close(player);
                self.view.return_focus = true;
            }
            Page::Controls => {
                self.view.page = self.observed.map_or(Page::Home, |now| overview(now.phase));
                self.focus = Some((Action::Edit, port));
            }
            Page::Setup => {
                player.cancel_setup();
                self.setup = None;
                self.view.page = Page::Home;
                self.view.status = Status::SetupCanceled;
            }
            Page::Travel => {
                player.cancel_stick_travel();
                self.view.page = Page::Controls;
                self.view.status = Status::Canceled;
                self.focus = Some((Action::BeginTravel, port));
            }
            Page::Source => {
                self.view.page = Page::Controls;
                self.focus = Some((Action::Choose, self.binding));
            }
            Page::Reset => {
                self.view.page = Page::Controls;
                self.focus = Some((Action::AskReset, port));
            }
            // Once repaired, the scope row has its place.
            Page::Repair => {
                self.view.page = Page::Controls;
                let repaired = self
                    .observed
                    .is_some_and(|now| now.buttons_problem.is_none());
                let row = if repaired {
                    Action::ButtonScope
                } else {
                    Action::AskRepair
                };
                self.focus = Some((row, port));
            }
            Page::DeleteOwn => {
                self.view.page = Page::Controls;
                let row = if self.observed.is_some_and(Observed::has_own_buttons) {
                    Action::AskDelete
                } else {
                    Action::ButtonScope
                };
                self.focus = Some((row, port));
            }
            Page::Toggles => {
                self.view.page = Page::Controls;
                self.focus = Some((Action::OpenToggles, port));
            }
        }
    }

    /// The desktop pumps pending device events immediately before dispatch.
    /// Every accepted click consumes its key, including a failed profile edit.
    pub fn request(
        &mut self,
        player: &mut Player,
        observation: &Observation,
        profile: &Path,
        cmd: GamepadCommand,
    ) {
        if self.saving.is_some() {
            return;
        }
        let Some(now) = Observed::read(observation) else {
            self.close(player);
            return;
        };
        if !self.accepts(now, &cmd) {
            if self.showing() && !self.dirty && !self.save_warning() {
                self.view.status = Status::Unavailable;
                self.dirty = true;
            }
            return;
        }
        let index = cmd.index as usize;
        let port = self.port;
        self.dirty = true;
        self.view.status = Status::Idle;
        self.focus = Some((cmd.action, index));
        if now.reconnect.is_some() && matches!(cmd.action, Action::Edit | Action::Select) {
            player.reconnect_gamepad(None, now.assignments);
        }
        match cmd.action {
            Action::Back => self.back(player),
            Action::SetUp | Action::SetUpAgain => {
                self.selected = None;
                let started = if cmd.action == Action::SetUp {
                    // The row was drawn for the controllers known then.
                    observation.unknown_controllers == self.unknown
                        && player.set_up_controller(profile, index)
                } else {
                    player.set_up_again(profile, index)
                };
                if started {
                    self.view.page = Page::Setup;
                    self.focus = Some((Action::SkipControl, 0));
                } else {
                    self.view.status = Status::SetupLost;
                }
            }
            Action::SkipControl => player.skip_control(),
            Action::TogglePause => player.set_pause_on_disconnect(!now.pause),
            // A room saves only picture settings in the profile.
            Action::Edit if observation.room.is_some() => {
                self.selected = None;
                self.view.status = Status::NotTogether;
            }
            Action::Edit => {
                self.selected = None;
                self.port = index;
                self.view.page = Page::Controls;
                let first = if now.phase == Phase::Paused && player.has_left_stick(index) {
                    Action::CaptureCenter
                } else {
                    Action::DeadZone
                };
                self.focus = Some((first, index));
            }
            Action::Select => {
                self.selected = Some(index);
                self.focus = Some((Action::Deselect, index));
            }
            Action::Deselect => {
                self.selected = None;
                self.focus = Some((Action::Select, index));
            }
            Action::Move | Action::Swap | Action::Replace => {
                let Some(first) = self.selected.take() else {
                    self.view.status = Status::Unavailable;
                    return;
                };
                self.view.origin = first as i32;
                self.view.destination = index as i32;
                self.view.status = if !player.swap_gamepads(
                    first,
                    index,
                    now.assignments,
                    cmd.action == Action::Replace,
                ) {
                    Status::Changed
                } else if cmd.action == Action::Swap {
                    Status::Swapped
                } else {
                    Status::Moved
                };
                self.focus = Some((Action::Edit, index));
                // A gamepad that takes a missing one's place says nothing
                // about the order, and a room saves only picture settings.
                if matches!(self.view.status, Status::Moved | Status::Swapped)
                    && cmd.action != Action::Replace
                    && observation.room.is_none()
                    && player.keep_pad_order(profile)
                {
                    self.saving = Some(self.view.status);
                    self.view.key = SharedString::default();
                }
            }
            Action::Reconnect | Action::CancelReconnect => {
                self.selected = None;
                let arm = cmd.action == Action::Reconnect;
                if !player.reconnect_gamepad(arm.then_some(index), now.assignments) {
                    self.view.status = Status::Changed;
                }
                self.focus = Some((
                    if arm {
                        Action::CancelReconnect
                    } else {
                        Action::Reconnect
                    },
                    index,
                ));
            }
            Action::Choose => {
                self.binding = index;
                self.view.page = Page::Source;
                self.focus = match shortcut(index) {
                    Some(shortcut) => Some(player.speed().shortcuts[shortcut as usize]),
                    None => player.pad_source(port, index),
                }
                .map(|s| (Action::Bind, usize::from(s)));
            }
            Action::AskReset => {
                self.view.page = Page::Reset;
                self.focus = None;
            }
            Action::AskRepair => {
                self.view.page = Page::Repair;
                // Cancel stands first.
                self.focus = None;
            }
            Action::ConfirmRepair => {
                self.submitted(player.repair_own_buttons(profile), Status::Repaired);
            }
            Action::AskDelete => {
                self.view.page = Page::DeleteOwn;
                // Cancel stands first.
                self.focus = None;
            }
            Action::ConfirmDelete => {
                self.submitted(player.delete_own_buttons(profile), Status::DeletedOwn);
            }
            Action::OpenToggles => {
                self.view.page = Page::Toggles;
                self.focus = Some((Action::Toggle, 0));
            }
            Action::Toggle | Action::ClearToggles => {
                let next =
                    presses(player, port).and_then(|now| next_presses(now, cmd.action, index));
                let accepted = next.is_some_and(|[toggles, repeats]| {
                    player.change_toggles(profile, port, toggles, repeats)
                });
                // Clearing removes its own row.
                if accepted && cmd.action == Action::ClearToggles {
                    self.focus = Some((Action::Toggle, 0));
                }
                self.submitted(accepted, Status::TogglesSaved);
            }
            Action::Bind if let Some(shortcut) = shortcut(self.binding) => {
                let accepted = player
                    .speed()
                    .bind_shortcut(shortcut, index as u8)
                    .is_some_and(|next| player.change_speed(profile, next));
                self.submitted(accepted, Status::ShortcutSaved);
            }
            Action::Bind | Action::ConfirmReset => {
                let binding = (cmd.action == Action::Bind).then_some((self.binding, index as u8));
                let saved = if binding.is_some() {
                    Status::Bound
                } else {
                    Status::Restored
                };
                self.submitted(player.change_pad(profile, port, binding), saved);
            }
            Action::ButtonScope => {
                let saved = if now.own_buttons == Some(true) {
                    Status::SharedButtons
                } else {
                    Status::OwnButtons
                };
                self.submitted(player.toggle_own_buttons(profile), saved);
            }
            Action::DeadZone | Action::FullTravel | Action::ResetStick => {
                let accepted = player
                    .stick_range(port)
                    .and_then(|current| limits(cmd.action, current))
                    .is_some_and(|[dead, full]| player.change_stick(profile, port, dead, full));
                self.submitted(accepted, Status::RangeSaved);
            }
            Action::CaptureCenter | Action::ClearCenter => {
                let reset = cmd.action == Action::ClearCenter;
                self.view.status = match (player.center_stick(port, now.assignments, reset), reset)
                {
                    (true, true) => Status::CenterCleared,
                    (true, false) => Status::Centered,
                    (false, true) => Status::Changed,
                    (false, false) => Status::Release,
                };
                self.focus = Some((Action::CaptureCenter, port));
            }
            Action::BeginTravel => {
                if player.begin_stick_travel(port, now.assignments) {
                    self.view.page = Page::Travel;
                    self.focus = Some((Action::ApplyTravel, port));
                } else {
                    self.view.status = Status::Changed;
                }
            }
            Action::ApplyTravel => match player.apply_stick_travel(port, now.assignments) {
                Some(0) => {
                    self.view.page = Page::Controls;
                    self.view.status = Status::Measured;
                    self.focus = Some((Action::BeginTravel, port));
                }
                Some(mask) => {
                    self.view.directions = i32::from(mask);
                    self.view.status = Status::Incomplete;
                }
                None => {
                    self.back(player);
                    self.view.status = Status::Changed;
                }
            },
            Action::ClearTravel => {
                self.view.status = if player.clear_stick_travel(port, now.assignments) {
                    Status::TravelCleared
                } else {
                    Status::Changed
                };
                self.focus = Some((Action::BeginTravel, port));
            }
        }
    }
}

impl super::Desktop {
    pub(super) fn gamepad_command(&mut self, ui: &crate::AppWindow, cmd: GamepadCommand) {
        if !self.gamepads.showing() || self.closing || self.picking {
            return;
        }
        // Consume hotplug events before validating the displayed key. A
        // replacement with the same name still has a different revision.
        self.observe(ui, true);
        if !self.gamepads.showing() || self.closing {
            return;
        }
        self.gamepads
            .request(&mut self.player, &self.view, &self.profile, cmd);
        self.observe(ui, false);
    }
}

#[cfg(test)]
mod tests;
