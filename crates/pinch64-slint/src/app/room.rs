// SPDX-License-Identifier: GPL-3.0-or-later

//! Host or join a game with others, and the menu over that game.
//! The player service owns the room. This keeps what its panel shows.

use std::cell::RefCell;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use pinch64_player::{
    Action, AddOn, Asked, Departure, Pending, Phase, Problem, RoomCode, RoomCopy, RoomInternet,
    RoomPlan, RoomProblem, RoomProgress, RoomSearch, RoomSeat, RoomStart, RoomView, SlowCause,
    internet, own_addresses,
};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use super::launch::{self, Launch, Selection};
use super::quick::Notice;
use super::{Desktop, problem_message};
use crate::{
    AppWindow, Intent, PlayerMessages, RoomAction, RoomBegin, RoomMessages, RoomPanelView,
    RoomSlow, RoomStep,
};

/// Requests between a button and its effect, for everybody. Two leave
/// 33 ms for a trip through a home network.
const DELAY: u32 = 2;
/// An N64 has this many controllers.
const PORTS: usize = 4;
/// How long a guest without an invitation has its code in sight in the game.
/// The players compare it by talking.
const COMPARE: Duration = Duration::from_secs(20);
/// As long as the buttons of a question wait, too.
const SETTLED: Duration = Duration::from_millis(700);

/// What this player knows of the copy they asked for.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum CopyStep {
    #[default]
    None,
    Asked,
    /// They were told how it went.
    Told,
}

/// Who plays where in a room, each besides the first: people on this computer,
/// other computers, and people on the other one if there is only one. With
/// several, one plays on each.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Seats {
    here: usize,
    computers: usize,
    there: usize,
}

impl Seats {
    /// All of them together, besides one on each of two computers.
    const MOST: usize = PORTS - 2;

    /// Another number on this computer, and the others make room.
    fn change_here(&mut self) {
        self.here = (self.here + 1) % (Self::MOST + 1);
        self.computers = self.computers.min(Self::MOST - self.here);
        self.there = self.there.min(Self::MOST - self.here);
    }

    fn change_computers(&mut self) {
        self.computers = (self.computers + 1) % (Self::MOST + 1);
        self.there = 0;
        self.here = self.here.min(Self::MOST - self.computers);
    }

    /// Only with one other computer.
    fn change_there(&mut self) {
        if self.computers == 0 {
            self.there = (self.there + 1) % (Self::MOST + 1);
            self.here = self.here.min(Self::MOST - self.there);
        }
    }

    /// Who plays which port. This computer's come first.
    fn ports(self) -> [RoomSeat; PORTS] {
        std::array::from_fn(|port| match port.checked_sub(self.here + 1) {
            None => RoomSeat::Host,
            Some(other) if other <= self.computers => RoomSeat::Guest(other + 1),
            Some(other) if other <= self.computers + self.there => RoomSeat::Guest(1),
            Some(_) => RoomSeat::Empty,
        })
    }
}

#[derive(Default)]
pub(super) struct Rooms {
    view: RoomPanelView,
    /// Who plays where in the next room that this player hosts.
    seats: Seats,
    /// The cheats to host with: a file, and what is on in it, or all of it.
    cheats: Option<(PathBuf, Option<Vec<String>>)>,
    /// How a player on another network gets into the next room that this
    /// player hosts.
    internet: Option<RoomInternet>,
    /// What the next room that this player hosts starts from.
    start: RoomStart,
    /// The room to open once its game is chosen.
    plan: Option<RoomPlan>,
    /// Runs while its results are on the panel.
    search: Option<RoomSearch>,
    /// What it found, as the panel shows it.
    found: Rc<VecModel<SharedString>>,
    /// When this player was last asked whether to, or tried to close the window
    /// just after.
    asked: Option<Instant>,
    /// This player ends the game although its progress can't be written.
    lose: bool,
    /// The menu opened because the game asked whether to go on without somebody,
    /// and closes once it does not any more.
    cut: bool,
    /// The phase of the game at the last look, or Home without one.
    phase: Phase,
    /// The pauses that were over when the menu opened.
    pauses: u32,
    /// The ports of players that this one knows to be gone.
    gone: [bool; PORTS],
    /// The restarts that this player knows of.
    restarts: u32,
    refused_restarts: u32,
    refused_ends: u32,
    /// The copy that this player asked for.
    pub(super) copying: CopyStep,
    /// The code that this guest joined with, as the game shows it, and until
    /// when.
    compare: Option<Notice>,
}

impl Rooms {
    /// The panel that sets a room up is open.
    pub(super) fn showing(&self) -> bool {
        self.view.step != RoomStep::Closed
    }

    pub(super) fn menu(&self) -> bool {
        self.view.menu
    }

    /// The code to compare, over the game. The menu has it for longer.
    pub(super) fn to_compare(&self) -> Option<&Notice> {
        self.compare
            .as_ref()
            .filter(|notice| !self.view.menu && Instant::now() < notice.until)
    }

    pub(super) fn clear_focus(&mut self) {
        self.view.return_focus = false;
    }

    fn change_seats(&mut self, change: fn(&mut Seats)) {
        change(&mut self.seats);
        self.show_seats();
    }

    fn show_seats(&mut self) {
        let Seats {
            here,
            computers,
            there,
        } = self.seats;
        [self.view.here, self.view.computers, self.view.there] =
            [here, computers, there].map(|more| 1 + more as i32);
    }

    /// Host with these cheats, or without.
    fn use_cheats(&mut self, cheats: Option<(PathBuf, Option<Vec<String>>)>) {
        let name = cheats.as_ref().map(|(file, _)| launch::file_name(file));
        self.view.cheats = name.unwrap_or_default().into();
        // With them, hosting comes next.
        self.view.cheats_focus = cheats.is_none();
        self.cheats = cheats;
    }

    /// Let a player on another network into the next room, or not, and go
    /// back to the panel's first page.
    fn use_internet(&mut self, internet: Option<RoomInternet>) {
        self.internet = internet;
        self.view.internet =
            internet.map_or_else(Default::default, |it| internet::shown(it).into());
        self.view.port = internet.map_or_else(Default::default, |it| it.port.to_string().into());
        self.view.internet_focus = true;
        self.retry(SharedString::default());
    }

    /// What comes with the game of the next room.
    fn add_on(&self, hosts: bool, patch: Option<PathBuf>) -> Option<AddOn> {
        match self.cheats.clone().filter(|_| hosts) {
            Some((file, on)) => Some(AddOn::Cheats { file, on, patch }),
            None => patch.map(AddOn::Patch),
        }
    }

    /// How this player hosts the next room.
    fn host_plan(&self, addresses: Vec<IpAddr>, profile: &Path) -> RoomPlan {
        let progress = RoomProgress {
            profile: profile.to_owned(),
            start: self.start,
        };
        host_plan(addresses, self.seats, self.internet, Some(progress))
    }

    fn opening(&self) -> bool {
        matches!(self.view.step, RoomStep::Hosting | RoomStep::Joining)
    }

    fn close(&mut self, focus: bool) {
        self.plan = None;
        self.search = None;
        self.cheats = None;
        self.internet = None;
        self.start = RoomStart::default();
        self.view = RoomPanelView {
            return_focus: focus,
            ..RoomPanelView::default()
        };
    }

    /// True if it changed what the window shows.
    pub(super) fn project(&self, ui: &AppWindow) -> bool {
        let changed = ui.get_room() != self.view;
        if changed {
            ui.set_room(self.view.clone());
        }
        changed
    }

    /// Show the rooms that players nearby host, or say that it can't.
    fn look(&mut self) -> Result<(), String> {
        let Some(search) = &mut self.search else {
            return Ok(());
        };
        let found = search.hosts()?;
        let found: Vec<_> = found.iter().map(|at| at.to_string().into()).collect();
        self.view.gone = update(&self.found, &found);
        Ok(())
    }

    /// Back to the choice between hosting and joining, saying why.
    fn retry(&mut self, note: SharedString) {
        self.search = None;
        self.view.code = SharedString::default();
        self.view.admitted = false;
        (self.view.guests, self.view.seated) = (0, 0);
        self.view.nearby = false;
        if self.view.step == RoomStep::Hosting {
            self.view.invitation = SharedString::default();
        }
        self.view.step = RoomStep::Choose;
        self.view.note = note;
    }
}

/// Change only the rows that differ, so that another one keeps the focus.
/// Take away one at most and give it, so that the panel can tell whether that
/// one had the focus. Both lists are sorted alike and hold a row once.
fn update(rows: &VecModel<SharedString>, now: &[SharedString]) -> SharedString {
    let mut gone = rows.iter().enumerate();
    if let Some((index, row)) = gone.find(|(_, row)| !now.contains(row)) {
        rows.remove(index);
        return row;
    }
    for (index, row) in now.iter().enumerate() {
        if rows.row_data(index).as_ref() != Some(row) {
            rows.insert(index, row.clone());
        }
    }
    SharedString::default()
}

/// The digits in two groups, as people read them to each other.
fn spoken(code: RoomCode) -> SharedString {
    let mut code = code.to_string();
    // Keeps the groups together and, in a sentence from right to left, in order.
    code.insert(code.len() / 2, '\u{a0}');
    code.into()
}

/// How this player hosts a game at these addresses. Without a `progress`,
/// nothing of the game is kept. Whoever can come from the internet needs the
/// invitation, so nobody is asked about then.
fn host_plan(
    addresses: Vec<IpAddr>,
    seats: Seats,
    internet: Option<RoomInternet>,
    progress: Option<RoomProgress>,
) -> RoomPlan {
    RoomPlan::Host {
        addresses,
        ports: seats.ports(),
        delay: DELAY,
        fit_delay: true,
        nearby: internet.is_none(),
        internet,
        progress,
    }
}

/// How many of these ports there are, and the players' numbers, from 1 on.
/// Never all four, because this or another player is not among them.
fn numbers(ports: [bool; PORTS]) -> (i32, [i32; 3]) {
    let mut own = (1..)
        .zip(ports)
        .filter_map(|(port, ours)| ours.then_some(port));
    let numbers = std::array::from_fn(|_| own.next().unwrap_or_default());
    (ports.iter().filter(|&&ours| ours).count() as i32, numbers)
}

/// Whose link is cut in a room with several others, and at the host, who does
/// not answer. Without its host, a guest has nobody to tell apart.
fn cut_off(ui: &AppWindow, room: &RoomView) -> SharedString {
    if room.guests < 2 || room.away && !room.hosts {
        return SharedString::default();
    }
    let text = ui.global::<RoomMessages>();
    let cut = match numbers(room.away_ports) {
        (0, _) => SharedString::default(),
        (count, [first, second, third]) => text.invoke_cut_off(count, first, second, third),
    };
    let silent = match numbers(room.silent_ports) {
        (0, _) => return cut,
        (count, [first, second, third]) => text.invoke_silent(count, first, second, third),
    };
    if cut.is_empty() {
        return silent;
    }
    text.invoke_both(cut, silent)
}

/// Who plays on this computer, and what the host brought to the game.
fn players(ui: &AppWindow, room: &RoomView, changed_boot_code: bool) -> SharedString {
    let (count, [first, second, third]) = numbers(room.ports);
    if count == 0 {
        return SharedString::default();
    }
    let text = ui.global::<RoomMessages>();
    let mut told = text.invoke_players(count, first, second, third);
    if room.save {
        told = text.invoke_both(told, text.get_from_save());
    }
    if room.cheats {
        told = text.invoke_both(told, text.get_cheats_on());
    }
    if changed_boot_code {
        let changed = ui.global::<PlayerMessages>().get_changed_boot();
        told = text.invoke_both(told, changed);
    }
    told
}

/// The same facts over a small game. Put any code to compare first.
fn brief_start(
    ui: &AppWindow,
    room: &RoomView,
    code: SharedString,
    changed_boot_code: bool,
) -> SharedString {
    let text = ui.global::<RoomMessages>();
    let (count, [first, second, third]) = numbers(room.ports);
    let local = if count > 0 {
        text.invoke_brief_players(count, first, second, third)
    } else {
        SharedString::default()
    };
    let warning = if changed_boot_code {
        ui.global::<PlayerMessages>().get_brief_boot()
    } else {
        SharedString::default()
    };
    text.invoke_brief_start(code, local, room.save, room.cheats, warning)
}

/// [`players`] for a guest who `joined` with a code. The code comes before the
/// longer warning, which could push it out of a small window.
fn with_code(
    ui: &AppWindow,
    room: &RoomView,
    joined: SharedString,
    changed_boot_code: bool,
) -> SharedString {
    let text = ui.global::<RoomMessages>();
    let both = text.invoke_both(players(ui, room, false), joined);
    if !changed_boot_code {
        return both;
    }
    text.invoke_both(both, ui.global::<PlayerMessages>().get_changed_boot())
}

/// Why this player has no room.
pub(super) fn message(ui: &AppWindow, problem: RoomProblem) -> SharedString {
    let text = ui.global::<RoomMessages>();
    match problem {
        RoomProblem::Setup => text.get_setup(),
        RoomProblem::Port => text.get_port_taken(),
        RoomProblem::Terms => text.get_too_many(),
        RoomProblem::NoCheats => text.get_no_cheats(),
        RoomProblem::NoSave => text.get_no_save(),
        RoomProblem::Kept => text.get_kept(),
        RoomProblem::NotKept => text.get_not_kept(),
        RoomProblem::NoAnswer => text.get_no_answer(),
        RoomProblem::Closed => text.get_closed(),
        RoomProblem::OtherVersion => text.get_other_version(),
        RoomProblem::Busy => text.get_busy(),
        RoomProblem::Differs => text.get_differs(),
        RoomProblem::Gone => text.get_gone(),
        RoomProblem::TurnedAway => text.get_turned_away(),
        RoomProblem::Parted => text.get_parted(),
    }
}

/// Why the last guest did not get into this player's room.
fn refusal(ui: &AppWindow, problem: RoomProblem) -> SharedString {
    let text = ui.global::<RoomMessages>();
    match problem {
        RoomProblem::OtherVersion => text.get_refused_version(),
        RoomProblem::Differs => text.get_refused_differs(),
        _ => text.get_refused(),
    }
}

impl Desktop {
    pub(super) fn room_action(
        state: &Rc<RefCell<Self>>,
        ui: &AppWindow,
        action: RoomAction,
        text: &str,
    ) {
        let mut desktop = state.borrow_mut();
        if desktop.closing || desktop.picking {
            return;
        }
        let choosing = desktop.rooms.view.step == RoomStep::Choose && !desktop.setup.showing();
        if choosing {
            desktop.rooms.view.cheats_focus = false;
            desktop.rooms.view.internet_focus = false;
        }
        match action {
            RoomAction::Show if desktop.idle() => {
                desktop.clear_panel_focus();
                desktop.message = SharedString::default();
                desktop.rooms.view = RoomPanelView {
                    step: RoomStep::Choose,
                    ..RoomPanelView::default()
                };
                desktop.rooms.show_seats();
            }
            RoomAction::Here if choosing => desktop.rooms.change_seats(Seats::change_here),
            RoomAction::Computers if choosing => {
                desktop.rooms.change_seats(Seats::change_computers);
            }
            RoomAction::There if choosing => desktop.rooms.change_seats(Seats::change_there),
            RoomAction::Start if choosing => {
                desktop.rooms.view.note = SharedString::default();
                (desktop.rooms.start, desktop.rooms.view.begin) = match desktop.rooms.start {
                    RoomStart::Together => (RoomStart::Save, RoomBegin::Save),
                    RoomStart::Save => (RoomStart::Beginning, RoomBegin::Beginning),
                    RoomStart::Beginning => (RoomStart::Together, RoomBegin::Together),
                };
            }
            RoomAction::Cheats if choosing => {
                desktop.rooms.view.note = SharedString::default();
                desktop.rooms.view.invitation = text.into();
                desktop.rooms.view.cheats_focus = true;
                desktop.rooms.view.internet_focus = false;
                desktop.rooms.view.join_focus = false;
                if desktop.rooms.cheats.is_none() {
                    drop(desktop);
                    Self::pick(state, ui, launch::Pick::Room(Launch::RoomCheats));
                    return;
                }
                desktop.rooms.use_cheats(None);
            }
            RoomAction::Internet if choosing => {
                let last = desktop.rooms.internet;
                let last = last.or_else(|| internet::load(&desktop.profile));
                let view = &mut desktop.rooms.view;
                view.note = SharedString::default();
                view.invitation = text.into();
                view.join_focus = false;
                let port = last.map_or(internet::PORT, |last| last.port);
                view.outside =
                    last.map_or_else(Default::default, |last| internet::shown(last).into());
                view.port = port.to_string().into();
                // With a VPN, for one, nobody knows which one the router sees.
                let inside: Vec<_> = own_addresses()
                    .into_iter()
                    .filter(IpAddr::is_ipv4)
                    .collect();
                view.inside = match inside[..] {
                    [inside] => inside.to_string().into(),
                    _ => SharedString::default(),
                };
                view.step = RoomStep::Internet;
            }
            RoomAction::UseInternet if desktop.rooms.view.step == RoomStep::Internet => {
                let (outside, port) = text.split_once('\u{1f}').unwrap_or((text, ""));
                desktop.rooms.view.outside = outside.into();
                desktop.rooms.view.port = port.into();
                match internet::read(outside, port) {
                    Ok(internet) => {
                        internet::save(&desktop.profile, internet);
                        desktop.rooms.use_internet(Some(internet));
                    }
                    Err(wrong) => {
                        let text = ui.global::<RoomMessages>();
                        desktop.rooms.view.note = match wrong {
                            internet::Wrong::Address => text.get_not_an_address(),
                            internet::Wrong::Shared => text.get_shared(),
                            internet::Wrong::Private => text.get_not_public(),
                            internet::Wrong::Port => text.get_not_a_port(),
                        };
                    }
                }
            }
            RoomAction::NoInternet if desktop.rooms.view.step == RoomStep::Internet => {
                desktop.rooms.use_internet(None);
            }
            RoomAction::Back if desktop.rooms.view.step == RoomStep::Internet => {
                let internet = desktop.rooms.internet;
                desktop.rooms.use_internet(internet);
            }
            RoomAction::Back if choosing => desktop.rooms.close(true),
            RoomAction::Back if desktop.rooms.view.step == RoomStep::Finding => {
                desktop.rooms.retry(SharedString::default());
            }
            RoomAction::Find if choosing => match RoomSearch::start() {
                Ok(search) => {
                    desktop.rooms.found.set_vec(Vec::new());
                    ui.set_rooms_found(ModelRc::from(desktop.rooms.found.clone()));
                    desktop.rooms.search = Some(search);
                    desktop.rooms.view.note = SharedString::default();
                    desktop.rooms.view.step = RoomStep::Finding;
                    desktop.ensure_timer(ui);
                }
                Err(error) => desktop.no_search(ui, &error),
            },
            RoomAction::Knock if desktop.rooms.view.step == RoomStep::Finding => {
                if let Ok(address) = text.parse() {
                    desktop.rooms.plan = Some(RoomPlan::Knock(address));
                    drop(desktop);
                    Self::pick(state, ui, launch::Pick::Room(Launch::JoinRoom));
                    return;
                }
            }
            RoomAction::LetIn | RoomAction::TurnAway => {
                // The answer is to the code that the player read.
                let knock = desktop.view.room.as_ref().and_then(|room| room.knock);
                if let Some(knock) = knock.filter(|knock| spoken(knock.code) == text) {
                    let welcome = action == RoomAction::LetIn;
                    desktop.player.answer_knock(knock.code, welcome);
                }
            }
            RoomAction::Back if desktop.rooms.opening() => {
                desktop.player.cancel_open();
            }
            RoomAction::Host if choosing => {
                desktop.rooms.view.note = SharedString::default();
                desktop.rooms.view.invitation = SharedString::default();
                desktop.rooms.view.join_focus = false;
                let addresses = own_addresses();
                if !addresses.is_empty() {
                    let plan = desktop.rooms.host_plan(addresses, &desktop.profile);
                    desktop.rooms.plan = Some(plan);
                    drop(desktop);
                    Self::pick(state, ui, launch::Pick::Room(Launch::HostRoom));
                    return;
                }
                desktop.rooms.view.note = ui.global::<RoomMessages>().get_no_network();
            }
            RoomAction::Join if choosing => {
                desktop.rooms.view.note = SharedString::default();
                desktop.rooms.view.invitation = text.into();
                desktop.rooms.view.join_focus = true;
                if let Ok(invite) = text.parse() {
                    desktop.rooms.plan = Some(RoomPlan::Join(invite));
                    drop(desktop);
                    Self::pick(state, ui, launch::Pick::Room(Launch::JoinRoom));
                    return;
                }
                desktop.rooms.view.note = ui.global::<RoomMessages>().get_not_an_invitation();
            }
            RoomAction::Resume | RoomAction::Restart if desktop.rooms.menu() => {
                desktop.player.request(match action {
                    RoomAction::Restart => Action::Restart,
                    _ => Action::Resume,
                });
                // A paused game closes it when it goes on.
                if desktop.view.phase == Phase::Playing {
                    desktop.show_room_menu(false);
                    desktop.observe(ui, false);
                    ui.invoke_focus_game();
                }
            }
            RoomAction::Alone if desktop.rooms.menu() => {
                // It also ends a pause, so that this player does go on.
                desktop.player.request(Action::GoOnAlone);
                desktop.player.request(Action::Resume);
                if desktop.view.phase == Phase::Playing {
                    desktop.show_room_menu(false);
                    desktop.observe(ui, false);
                    ui.invoke_focus_game();
                }
            }
            RoomAction::Gamepads if desktop.rooms.menu() => {
                desktop.clear_panel_focus();
                desktop.progress.select(Intent::Resume);
                let desktop = &mut *desktop;
                if desktop.view.phase != Phase::Paused || !desktop.gamepads.open(&desktop.view) {
                    return;
                }
                desktop.ensure_timer(ui);
            }
            RoomAction::Picture if desktop.rooms.menu() => {
                desktop.clear_panel_focus();
                desktop.message = SharedString::default();
                let desktop = &mut *desktop;
                desktop.progress.open_settings(
                    &desktop.view,
                    desktop.display_readable,
                    desktop.speed_readable,
                    Intent::Picture,
                );
            }
            RoomAction::Volume if desktop.rooms.menu() => {
                desktop.change_volume(ui, Intent::Volume);
            }
            RoomAction::TextSize if desktop.rooms.menu() && desktop.text_size_editable() => {
                desktop.message = SharedString::default();
                desktop.change_text_size();
            }
            RoomAction::Copy if desktop.rooms.menu() && desktop.rooms.view.keeps => {
                // One at a time: the menu shows the one that runs.
                let room = desktop.view.room.as_ref();
                if room.is_some_and(|room| room.copy == Some(RoomCopy::Copying)) {
                    return;
                }
                desktop.message = SharedString::default();
                drop(desktop);
                Self::copy_together(state, ui);
                return;
            }
            RoomAction::Stay => {
                desktop.rooms.view.losing = false;
                desktop.project(ui);
                return;
            }
            RoomAction::End if desktop.rooms.menu() => {
                if desktop.ask_to_lose() {
                    desktop.project(ui);
                    return;
                }
                let discard_programming = desktop.rooms.lose;
                desktop.player.request(Action::Return {
                    discard_programming,
                });
            }
            _ => return,
        }
        desktop.observe(ui, false);
    }

    /// Copy the progress of the game into a folder that this player chooses.
    fn copy_together(state: &Rc<RefCell<Self>>, ui: &AppWindow) {
        let session = state.borrow().view.revision.session;
        state.borrow_mut().rooms.copying = CopyStep::None;
        let title = ui.global::<RoomMessages>().get_copy_title();
        let picked = Self::pick_folder(state, ui, title, move |desktop, ui, folder| {
            if let Some(parent) = folder {
                desktop.finish_copy(ui, session, parent);
            }
        });
        let mut desktop = state.borrow_mut();
        if picked.is_err() {
            let text = ui.global::<RoomMessages>();
            desktop.tell_for(text.get_no_picker(), super::quick::OFFER);
        }
        desktop.observe(ui, false);
    }

    /// The other player can have resumed the game meanwhile, which changes
    /// nothing, or this one have lost it.
    fn finish_copy(&mut self, ui: &AppWindow, session: u64, parent: PathBuf) {
        let live = self.view.phase != Phase::Home && self.view.revision.session == session;
        if live && self.player.request(Action::CopyTogether { parent }) {
            self.rooms.copying = CopyStep::Asked;
            self.rooms.view.copied = SharedString::default();
        } else {
            let text = ui.global::<RoomMessages>();
            self.tell_for(text.get_not_copied(), super::quick::OFFER);
        }
    }

    /// Show how the copy goes, and say it once it is over.
    fn follow_copy(&mut self, ui: &AppWindow) {
        let room = self.view.room.as_ref();
        self.rooms.view.keeps = room.is_some_and(|room| room.keeps);
        if room.is_none() {
            self.rooms.copying = CopyStep::None;
        }
        let copy = room
            .and_then(|room| room.copy)
            .filter(|_| self.rooms.copying != CopyStep::None);
        let text = ui.global::<RoomMessages>();
        let told = match copy {
            None => SharedString::default(),
            Some(RoomCopy::Copying) => text.get_copying(),
            Some(RoomCopy::Copied(number)) => {
                text.invoke_copied(format!("Pinch64-together-{number}").into())
            }
            Some(RoomCopy::Failed) => text.get_not_copied(),
        };
        self.rooms.view.copy_failed = copy == Some(RoomCopy::Failed);
        let over = !matches!(copy, None | Some(RoomCopy::Copying));
        if over && self.rooms.copying == CopyStep::Asked {
            self.rooms.copying = CopyStep::Told;
            if self.rooms.menu() {
                // The menu shows it. Only say it.
                self.told = (told.clone(), !self.told.1);
            } else {
                self.tell_for(told.clone(), super::quick::OFFER);
            }
        }
        self.rooms.view.copied = told;
    }

    /// Before the game ends: ask first if its progress can't be written now.
    /// `false` if there is nothing to ask, or this player was asked.
    pub(super) fn ask_to_lose(&mut self) -> bool {
        self.rooms.lose = false;
        let live = self.view.phase != Phase::Home && self.view.pending == Pending::None;
        if !live || !self.view.room.as_ref().is_some_and(|room| room.unkept) {
            return false;
        }
        if self.rooms.view.losing {
            self.rooms.lose = true;
            return false;
        }
        // It covers the menu.
        self.gamepads.close(&mut self.player);
        self.progress.leave_settings();
        if !self.rooms.menu() {
            self.show_room_menu(true);
        }
        if self.view.phase == Phase::Playing {
            self.player.request(Action::Pause);
        }
        // The link coming back does not answer it.
        self.rooms.cut = false;
        self.rooms.view.losing = true;
        self.rooms.asked = Some(Instant::now());
        true
    }

    /// Whether the window can close now, or this player is asked first. A
    /// second click or a held key is not an answer yet.
    pub(super) fn may_close(&mut self) -> bool {
        let now = Instant::now();
        let early = |at: Instant| now.duration_since(at) < SETTLED;
        if self.rooms.view.losing && self.rooms.asked.is_some_and(early) {
            self.rooms.asked = Some(now);
            return false;
        }
        !self.ask_to_lose()
    }

    /// The menu asks about progress that can't be written.
    pub(super) fn losing(&self) -> bool {
        self.rooms.view.losing
    }

    /// The player was asked and ends the game without its progress.
    pub(super) fn gives_up(&self) -> bool {
        self.rooms.lose
    }

    /// The player knows that progress is lost, and need not be told.
    pub(super) fn loses(&mut self) -> bool {
        std::mem::take(&mut self.rooms.lose)
    }

    fn no_search(&mut self, ui: &AppWindow, error: &str) {
        eprintln!("room: can't look for games nearby: {error}");
        let note = ui.global::<RoomMessages>().get_no_search();
        self.rooms.retry(note);
    }

    fn show_room_menu(&mut self, open: bool) {
        self.rooms.view.menu = open;
        self.rooms.cut &= open;
        // What was copied before is not all of the progress any more.
        if open && self.rooms.copying == CopyStep::Told {
            self.rooms.copying = CopyStep::None;
        }
        // The menu has this line itself.
        let players = &self.rooms.view.players;
        if open {
            self.notice.take_if(|notice| notice.text == players);
        }
        self.rooms.pauses = self.view.room.as_ref().map_or(0, |room| room.pauses);
        self.menu.invalidate();
        self.player.set_room_menu(open);
    }

    /// The game for a room was chosen, or not.
    pub(super) fn finish_room_pick(
        &mut self,
        ui: &AppWindow,
        game: Result<Option<(PathBuf, Option<PathBuf>)>, ()>,
    ) {
        let plan = self.rooms.plan.take();
        match (game, plan) {
            (Ok(Some((game, patch))), Some(plan)) => self.open_room(ui, game, patch, plan),
            (Err(()), _) => {
                self.rooms.view.note = ui.global::<RoomMessages>().get_no_picker();
            }
            _ => {}
        }
    }

    /// The cheats to host with come from this file, or not.
    pub(super) fn finish_room_cheats(
        &mut self,
        ui: &AppWindow,
        file: Result<Option<Selection>, ()>,
    ) {
        match file {
            Ok(Some(Selection::AllCheats(file))) => self.rooms.use_cheats(Some((file, None))),
            Ok(Some(Selection::Cheats(file, cheats))) => {
                let file = pinch64_player::settle(&self.profile, &file);
                let on = self.recents.cheats_on(&file);
                self.setup.choose_room_cheats(&self.view, file, &cheats, on);
            }
            Ok(Some(Selection::Unusable(problem))) => {
                self.rooms.view.note = problem_message(ui, problem);
            }
            Err(()) => self.rooms.view.note = ui.global::<RoomMessages>().get_no_picker(),
            _ => {}
        }
    }

    /// The player chose them from the file's list.
    pub(super) fn use_room_cheats(&mut self, ui: &AppWindow, key: &str) {
        if let Some((file, on)) = self.setup.take_room_cheats(key) {
            self.rooms.use_cheats(Some((file, Some(on))));
        }
        self.observe(ui, false);
    }

    fn open_room(&mut self, ui: &AppWindow, game: PathBuf, patch: Option<PathBuf>, plan: RoomPlan) {
        let (step, launch) = match plan {
            RoomPlan::Host { .. } => (RoomStep::Hosting, Launch::HostRoom),
            RoomPlan::Join(_) | RoomPlan::Knock(_) => (RoomStep::Joining, Launch::JoinRoom),
        };
        let add_on = self.rooms.add_on(step == RoomStep::Hosting, patch);
        let name = launch::game_name(ui, &launch::file_name(&game), add_on.as_ref());
        if self.player.voice_selected() {
            self.rooms.view.note = ui.global::<PlayerMessages>().get_voice_room();
        } else if self.player.mouse_selected() {
            self.rooms.view.note = ui.global::<PlayerMessages>().get_mouse_room();
        } else if self.player.open_room(&self.profile, game, add_on, plan) {
            // A game played this way is not one to come back to alone.
            self.recents.opening(None);
            self.recovery = None;
            self.setup.launched(launch);
            self.rooms.search = None;
            self.rooms.view.step = step;
            ui.set_game_name(name);
            self.ensure_timer(ui);
        } else {
            self.rooms.view.note = ui.global::<PlayerMessages>().get_open_failed();
        }
    }

    /// What a request does while a game is played with another player.
    /// `None` if it does what it always does.
    pub(super) fn room_request(&mut self, ui: &AppWindow, intent: Intent) -> Option<bool> {
        if self.view.phase == Phase::Home || self.view.room.is_none() {
            return None;
        }
        match intent {
            Intent::Screenshot
            | Intent::Fullscreen
            | Intent::Mute
            | Intent::Quieter
            | Intent::Louder => return None,
            // The menu's page with them. Such a game has only one resolution.
            Intent::Back
            | Intent::PictureScope
            | Intent::PictureSize
            | Intent::PictureCrop
            | Intent::PictureScaling
            | Intent::PictureLines
            | Intent::PictureFlashing
                if self.progress.page == super::progress::Page::Picture =>
            {
                return None;
            }
            Intent::Pause if self.view.phase == Phase::Playing => {
                self.show_room_menu(true);
                self.player.request(Action::Pause);
            }
            Intent::Resume if self.view.phase == Phase::Paused => {
                self.player.request(Action::Resume);
            }
            Intent::QuickSave
            | Intent::QuickLoad
            | Intent::NextSlot
            | Intent::PreviousSlot
            | Intent::PreviousGame
            | Intent::Advance => {
                let text = ui.global::<RoomMessages>();
                self.tell_fitting(
                    text.get_not_together(),
                    text.get_brief_solo(),
                    super::quick::NOTICE,
                );
            }
            _ => return Some(false),
        }
        Some(true)
    }

    /// Follow the player's room after an observation. True if the game gets
    /// the keys back from its menu.
    pub(super) fn follow_room(&mut self, ui: &AppWindow) -> bool {
        let home = self.view.phase == Phase::Home;
        if let Err(error) = self.rooms.look() {
            self.no_search(ui, &error);
        }
        let mut joined_with = None;
        if self.rooms.showing() {
            let knock = self.view.room.as_ref().and_then(|room| room.knock);
            self.rooms.view.code = knock.map_or_else(SharedString::default, |it| spoken(it.code));
            self.rooms.view.admitted = knock.is_some_and(|knock| knock.admitted);
            let places = self.view.room.as_ref();
            let places = places.map_or((0, 0), |room| (room.guests as i32, room.seated as i32));
            (self.rooms.view.guests, self.rooms.view.seated) = places;
            if !home || self.view.problem == Problem::Worker {
                let guest = self.rooms.view.step == RoomStep::Joining;
                joined_with = knock.filter(|_| guest && !home).map(|knock| knock.code);
                self.rooms.close(false);
            } else if self.rooms.opening() && self.view.pending == Pending::None {
                // It failed, or this player gave up.
                self.rooms.retry(problem_message(ui, self.view.problem));
            } else if self.rooms.view.step == RoomStep::Hosting {
                let room = self.view.room.as_ref();
                let invite = room.and_then(|room| room.invite.as_ref());
                self.rooms.view.invitation =
                    invite.map_or_else(SharedString::default, |invite| invite.to_string().into());
                self.rooms.view.nearby = room.is_some_and(|room| room.nearby);
                self.rooms.view.note = room
                    .and_then(|room| room.refused)
                    .map_or_else(SharedString::default, |problem| refusal(ui, problem));
            }
        }
        let room = self.view.room.as_ref().filter(|_| !home);
        let (playing, waiting) = (room.is_some(), room.is_some_and(|room| room.waiting));
        let departed = room.is_some_and(|room| room.departed.is_some());
        let unkept = room.is_some_and(|room| room.unkept);
        let left = room
            .and_then(|room| room.departed)
            .filter(|_| !self.rooms.view.departed);
        let begins = playing && !self.rooms.view.playing;
        let more = room.is_some_and(|room| room.guests > 1);
        self.rooms.view.more = more;
        self.rooms.view.hosts = room.is_some_and(|room| room.hosts);
        // Who went since the last look, while somebody is left.
        let gone = room.map_or([false; PORTS], |room| room.gone_ports);
        let before = std::mem::replace(&mut self.rooms.gone, gone);
        let went = std::array::from_fn(|port| gone[port] && !before[port]);
        let went = numbers(if departed || !more {
            [false; PORTS]
        } else {
            went
        });
        self.rooms.view.gone_players = match room.map(|room| numbers(room.gone_ports)) {
            Some((count, [first, second, third])) if more && count > 0 && !departed => {
                let text = ui.global::<RoomMessages>();
                text.invoke_absent(count, first, second, third)
            }
            _ => SharedString::default(),
        };
        let cut_off = room.map_or_else(SharedString::default, |room| cut_off(ui, room));
        let newly_cut = cut_off != self.rooms.view.cut_off && !cut_off.is_empty();
        self.rooms.view.cut_off = cut_off;
        self.rooms.lose &= !begins;
        let changed = self.view.changed_boot_code;
        self.rooms.view.players =
            room.map_or_else(SharedString::default, |room| players(ui, room, changed));
        self.rooms.view.playing = playing;
        // Nobody is left to compare it with.
        if !playing || departed {
            self.rooms.view.joined = SharedString::default();
            self.rooms.compare = None;
        }
        self.rooms.view.waiting = waiting;
        self.rooms.view.behind = room.is_some_and(|room| room.behind);
        // The game asks whether to go on without somebody, or does not any more.
        let asks = room.is_some_and(RoomView::can_go_on);
        let asked = self.rooms.view.away || self.rooms.view.silent;
        let (cut, back) = (asks && !asked, !asks && std::mem::take(&mut self.rooms.cut));
        self.rooms.view.away = room.is_some_and(|room| room.away);
        self.rooms.view.silent = asks && !self.rooms.view.away;
        self.rooms.cut |= cut && !self.rooms.menu();
        // The delay stays when the other player leaves.
        self.rooms.view.late = room.map_or(0, |room| (room.delay * 1000 / 60) as i32);
        self.rooms.view.stretched = room.is_some_and(|room| room.delay > DELAY);
        self.rooms.view.round_trip = room
            .and_then(|room| room.round_trip)
            .map_or(-1, |it| it.min(i32::MAX as u32) as i32);
        let slow = room.and_then(|room| room.slow);
        // Even a game that hardly moves is not at its speed.
        self.rooms.view.speed = slow.map_or(0, |slow| i32::from(slow.percent.max(1)));
        self.rooms.view.slow = match slow.map(|slow| slow.cause) {
            Some(SlowCause::Here) => RoomSlow::Here,
            Some(SlowCause::There) => RoomSlow::There,
            Some(SlowCause::Both) => RoomSlow::Both,
            Some(SlowCause::Link) => RoomSlow::Link,
            Some(SlowCause::Unknown) | None => RoomSlow::Unknown,
        };
        self.rooms.view.departed = departed;
        self.rooms.view.theirs = room.is_some_and(|room| room.paused == Some(Asked::There));
        let paused = room.is_some() && self.view.phase == Phase::Paused;
        self.rooms.view.paused = paused;
        // Either player's pause opens the menu for both, and going on closes
        // it, also when the other player went on before this one got to the
        // pause. A stopped game has nothing behind its menu.
        let resumed = room.is_some_and(|room| room.pauses != self.rooms.pauses);
        let restarts = room.map_or(0, |room| room.restarts);
        let restarted = room
            .filter(|_| restarts != self.rooms.restarts)
            .and_then(|room| room.restarted);
        self.rooms.restarts = restarts;
        let refused = room.map_or(0, |room| room.refused_restarts);
        let refused = std::mem::replace(&mut self.rooms.refused_restarts, refused) < refused;
        let ends = room.map_or(0, |room| room.refused_ends);
        let stays = std::mem::replace(&mut self.rooms.refused_ends, ends) < ends;
        let menu = playing
            && (paused
                || self.view.phase == Phase::Interrupted
                || cut
                || self.rooms.menu() && !resumed && !back);
        let back = self.rooms.menu() && !menu && self.view.phase == Phase::Playing;
        let opens = menu && !self.rooms.menu();
        // The menu says it. The page with the picture covers that, and what
        // this player was told before stands in its place.
        let unkept_now = unkept && !self.rooms.view.unkept;
        let news = cut || newly_cut || left.is_some() || went.0 > 0 || unkept_now;
        if news {
            self.progress.leave_settings();
        }
        let now = if playing {
            self.view.phase
        } else {
            Phase::Home
        };
        let before = std::mem::replace(&mut self.rooms.phase, now);
        if news || before != Phase::Home && before != now {
            self.message = SharedString::default();
        }
        if menu != self.rooms.menu() {
            self.show_room_menu(menu);
        }
        if newly_cut && !menu {
            // It shows in place of the wait. Only say it.
            self.told = (self.rooms.view.cut_off.clone(), !self.told.1);
        }
        // A game that stopped says why instead.
        let live = matches!(self.view.phase, Phase::Playing | Phase::Paused);
        if restarted == Some(Asked::There) && live {
            let text = ui.global::<RoomMessages>();
            let told = if more {
                text.get_another_restarted()
            } else {
                text.get_other_restarted()
            };
            self.tell_for(told, super::quick::OFFER);
        }
        if refused && live {
            let told = ui.global::<RoomMessages>().get_no_restart();
            self.tell_for(told, super::quick::OFFER);
        }
        if let (Some(code), Some(room)) = (joined_with, &self.view.room) {
            let code = spoken(code);
            let joined = ui.global::<RoomMessages>().invoke_joined_with(code.clone());
            let both = with_code(ui, room, joined.clone(), changed);
            let brief = brief_start(ui, room, code, changed);
            self.told = (both.clone(), !self.told.1);
            self.rooms.view.joined = joined;
            self.rooms.compare = Some(Notice::new(both, brief, COMPARE));
        } else if begins
            && self.view.phase == Phase::Playing
            && !self.rooms.view.players.is_empty()
            && let Some(room) = &self.view.room
        {
            let brief = brief_start(ui, room, SharedString::default(), changed);
            self.tell_fitting(self.rooms.view.players.clone(), brief, super::quick::OFFER);
        }
        if unkept {
            let text = ui.global::<RoomMessages>();
            let told = text.get_unkept();
            let begins = !self.rooms.view.unkept && live;
            if !self.rooms.menu() {
                if begins {
                    self.tell_fitting(told, text.get_brief_unkept(), super::quick::OFFER);
                }
            } else {
                // The menu shows it. Only say it, unless the menu does too,
                // with why the game stands still.
                self.notice.take_if(|notice| notice.text == told);
                if begins && !opens {
                    self.told = (told, !self.told.1);
                }
            }
        }
        self.follow_copy(ui);
        self.rooms.view.unkept = unkept;
        self.rooms.view.losing &= unkept && self.rooms.menu();
        // The last try was the first to fail, so this player was not asked.
        if stays && unkept {
            self.closing = false;
            self.ending = false;
            self.rooms.view.losing = false;
            self.ask_to_lose();
        }
        let text = ui.global::<RoomMessages>();
        let told = match (left, went) {
            (Some(_), _) if more => Some(text.get_nobody_left()),
            (Some(Departure::Left), _) => Some(text.get_other_left()),
            (Some(Departure::Lost | Departure::Broken), _) => Some(text.get_other_lost()),
            (None, (0, _)) => None,
            (None, (count, [first, second, third])) => {
                let absent = text.invoke_absent(count, first, second, third);
                Some(text.invoke_both(absent, text.get_others_play()))
            }
        };
        if let Some(told) = told {
            match self.view.phase {
                Phase::Playing => self.tell_for(told, super::quick::OFFER),
                // The menu shows it. Only say it.
                Phase::Paused => self.told = (told, !self.told.1),
                _ => {}
            }
        }
        back
    }
}

#[cfg(all(test, slint_inspection))]
mod tests {
    use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use i_slint_backend_testing::{AccessibleRole, ElementHandle};
    use pinch64_player::MenuCommand;
    use sha2::{Digest, Sha256};
    use slint::platform::{Key, PointerEventButton, WindowEvent};

    use super::*;
    use crate::guest;

    const INVITE: &str = concat!(
        "pinch64-room/2/192.168.1.20:50000,[2001:db8::7]:50000/",
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef/",
        "00112233445566778899aabbccddeeff"
    );

    struct Rig {
        ui: AppWindow,
        app: Rc<RefCell<Desktop>>,
        root: tempfile::TempDir,
    }

    impl Rig {
        fn new() -> Self {
            i_slint_backend_testing::init_no_event_loop();
            Self::open()
        }

        fn open() -> Self {
            let root = tempfile::tempdir().unwrap();
            let ui = AppWindow::new().unwrap();
            let startup = crate::startup::Startup {
                profile: root.path().join("profile"),
                brand: None,
                game: None,
                portable: false,
                exit_after_game: false,
                fullscreen: false,
                add_on: None,
            };
            let app = Desktop::connect(&ui, startup).unwrap();
            ui.window().set_size(slint::LogicalSize::new(700., 720.));
            ui.show().unwrap();
            settle();
            Self { ui, app, root }
        }

        fn find(&self, label: &str) -> Option<ElementHandle> {
            ElementHandle::find_by_accessible_label(&self.ui, label).next()
        }

        /// How often a screen reader is told this by itself.
        fn announced(&self, text: &str) -> usize {
            ElementHandle::find_by_element_type_name(&self.ui, "Announcement")
                .filter(|it| it.accessible_label().is_some_and(|label| label == text))
                .count()
        }

        fn description(&self, label: &str) -> SharedString {
            self.find(label).unwrap().accessible_description().unwrap()
        }

        #[track_caller]
        fn press(&self, label: &str) {
            self.press_now(label);
            settle();
        }

        /// Without the timers, which look for the player service's answer.
        #[track_caller]
        fn press_now(&self, label: &str) {
            let Some(found) = self.find(label) else {
                panic!("no {label}");
            };
            found.invoke_accessible_default_action();
        }

        fn tap(&self, key: impl Into<SharedString>) {
            self.tap_now(key);
            settle();
        }

        /// Without the timers, which look for the player service's answer.
        fn tap_now(&self, key: impl Into<SharedString>) {
            let text = key.into();
            for event in [
                WindowEvent::KeyPressed { text: text.clone() },
                WindowEvent::KeyReleased { text },
            ] {
                self.ui.window().dispatch_event(event);
            }
        }

        /// Stand in for the player service.
        /// True if the game gets the keys back.
        fn see(
            &self,
            phase: Phase,
            pending: Pending,
            problem: Problem,
            room: Option<RoomView>,
        ) -> bool {
            let desktop = &mut *self.app.borrow_mut();
            desktop.view.phase = phase;
            desktop.view.pending = pending;
            desktop.view.problem = problem;
            desktop.view.room = room;
            let back = desktop.follow_room(&self.ui);
            desktop.project(&self.ui);
            back
        }

        fn finish(self) {
            self.see(Phase::Home, Pending::None, Problem::None, None);
            Desktop::finish(self.app).unwrap();
        }
    }

    fn settle() {
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(320));
    }

    #[test]
    fn a_room_starts_from_its_panel() {
        let rig = Rig::new();
        let steps = || rig.ui.get_room().step;
        // With a note, every row still fits.
        rig.ui
            .window()
            .set_size(slint::LogicalSize::new(700., 860.));
        rig.press("Play with another player…");
        assert_eq!(steps(), RoomStep::Choose);
        assert!(!rig.app.borrow().idle(), "a dropped file would open");
        rig.app.borrow_mut().request(&rig.ui, Intent::Gamepads);
        assert!(!rig.app.borrow().gamepads.showing());
        // Escape goes back to the row it came from.
        rig.tap(Key::Escape);
        assert_eq!(steps(), RoomStep::Closed);
        // Another panel takes that over.
        rig.press("Games folder…");
        assert!(!rig.ui.get_room().return_focus);
        rig.tap(Key::Escape);
        rig.tap(Key::Return);
        assert!(rig.ui.get_library().showing);
        rig.tap(Key::Escape);
        rig.press("Play with another player…");
        assert_eq!(steps(), RoomStep::Choose);

        // There is nothing to join before an invitation.
        let join = rig.find("Join a game…").unwrap();
        assert_eq!(join.accessible_enabled(), Some(false));
        let field = rig.find("Invitation").unwrap();
        field.set_accessible_value("pinch64-room/2/half");
        settle();
        let told = || {
            let note = rig.ui.get_room().note;
            note.starts_with("That isn’t a complete invitation.")
        };
        // Return in the field joins.
        for _ in 0..8 {
            rig.tap(Key::Tab);
        }
        rig.tap(Key::Return);
        assert!(told());
        assert_eq!(steps(), RoomStep::Choose);
        // Down only moves on, here to the button. In the field, a space is
        // only typed.
        rig.press("Back to Home");
        rig.press("Play with another player…");
        let field = rig.find("Invitation").unwrap();
        field.set_accessible_value("pinch64-room/2/half");
        settle();
        for _ in 0..8 {
            rig.tap(Key::Tab);
        }
        rig.tap(Key::DownArrow);
        assert!(!told());
        rig.tap(" ");
        assert!(told());
        assert_eq!(steps(), RoomStep::Choose);
        // In a small window the note moves the button, which stays in sight.
        rig.press("Back to Home");
        rig.press("Play with another player…");
        let field = rig.find("Invitation").unwrap();
        field.set_accessible_value("pinch64-room/2/half");
        rig.ui
            .window()
            .set_size(slint::LogicalSize::new(420., 400.));
        settle();
        for _ in 0..8 {
            rig.tap(Key::Tab);
        }
        rig.tap(Key::DownArrow);
        rig.tap(" ");
        assert!(told());
        settle();
        let join = rig.find("Join a game…").unwrap();
        let bottom = join.absolute_position().y + join.size().height;
        assert!(bottom <= 400., "{bottom}");
        rig.ui
            .window()
            .set_size(slint::LogicalSize::new(700., 860.));
        settle();
        // A complete one asks for the game, which this backend can't.
        field.set_accessible_value(format!(" {INVITE}\n"));
        settle();
        rig.press("Join a game…");
        let failed = rig.ui.global::<RoomMessages>().get_no_picker();
        assert_eq!(rig.ui.get_room().note, failed);
        assert!(rig.app.borrow().rooms.plan.is_none());
        rig.press("Back to Home");
        assert_eq!(steps(), RoomStep::Closed);
        assert!(rig.ui.get_room().return_focus);
        rig.finish();
    }

    #[test]
    fn a_host_gets_an_invitation_and_hears_who_was_refused() {
        let rig = Rig::new();
        rig.press("Play with another player…");
        rig.app.borrow_mut().rooms.view.step = RoomStep::Hosting;
        let opening = |room| rig.see(Phase::Home, Pending::Opening, Problem::None, room);
        opening(None);
        settle();
        assert!(rig.find("Preparing the game…").is_some());
        assert!(rig.find("Copy invitation").is_none());
        let mut room = RoomView {
            invite: Some(INVITE.parse().unwrap()),
            ..RoomView::default()
        };
        opening(Some(room.clone()));
        settle();
        assert_eq!(rig.ui.get_room().invitation, INVITE);
        assert!(rig.find("Waiting for the other player…").is_some());
        // The keyboard reaches the panel, as no ordinary opening lets it.
        {
            let desktop = &mut *rig.app.borrow_mut();
            desktop.focused = true;
            assert!(desktop.context() == crate::input::Context::Menu);
            desktop.focused = false;
        }
        // So does the first gamepad, down to the last row and back.
        let pad = |command| {
            let commands = vec![command];
            super::super::menu::navigate(&rig.ui, Phase::Home, Pending::Opening, commands);
            settle();
        };
        pad(MenuCommand::ScrollDown);
        pad(MenuCommand::ScrollUp);
        // Copying is the next thing to do, and says that it is done.
        pad(MenuCommand::Activate);
        assert!(rig.find("Invitation copied").is_some());
        room.refused = Some(RoomProblem::Differs);
        opening(Some(room));
        assert!(rig.ui.get_room().note.contains("a different game file"));
        assert_eq!(rig.ui.get_room().step, RoomStep::Hosting);
        settle();

        // The game gets the keys, and the panel that goes away keeps none.
        let started = Some(RoomView::default());
        rig.see(Phase::Playing, Pending::None, Problem::None, started);
        rig.ui.invoke_focus_game();
        settle();
        assert!(rig.ui.get_game_focused());
        rig.see(Phase::Home, Pending::None, Problem::None, None);
        settle();
        rig.press("Play with another player…");
        rig.app.borrow_mut().rooms.view.step = RoomStep::Hosting;

        // A room that ends before the game says why on its own panel only.
        rig.see(
            Phase::Home,
            Pending::None,
            Problem::Room(RoomProblem::Setup),
            None,
        );
        let view = rig.ui.get_room();
        assert_eq!(
            (view.step, view.invitation.as_str()),
            (RoomStep::Choose, "")
        );
        assert!(view.note.starts_with("Couldn’t open a connection"));
        assert_eq!(rig.ui.get_screen().status, "");
        rig.finish();
    }

    /// With more than one other computer, one plays on each.
    #[test]
    fn the_host_chooses_how_many_computers_play() {
        use RoomSeat::{Empty, Guest, Host};
        let rig = Rig::new();
        rig.press("Play with another player…");
        // What is announced reads like a row.
        let press = |label: &str| {
            ElementHandle::find_by_accessible_label(&rig.ui, label)
                .find(|it| it.accessible_role() == Some(AccessibleRole::Button))
                .unwrap()
                .invoke_accessible_default_action();
            settle();
        };
        let there = |rig: &Rig| rig.find("Players on the other computer: 1").is_some();
        let ports = || rig.app.borrow().rooms.seats.ports();
        assert!(there(&rig));
        press("Other computers: 1");
        assert_eq!(ports(), [Host, Guest(1), Guest(2), Empty]);
        assert!(!there(&rig));
        press("Players on this computer: 1");
        assert_eq!(ports(), [Host, Host, Guest(1), Guest(2)]);
        assert_eq!(rig.announced("Other computers: 2"), 0);
        // Each number makes room for the one that was pressed, and says so.
        press("Other computers: 2");
        assert_eq!(ports(), [Host, Guest(1), Guest(2), Guest(3)]);
        assert_eq!(rig.announced("Players on this computer: 1"), 1);
        press("Players on this computer: 1");
        assert_eq!(ports(), [Host, Host, Guest(1), Guest(2)]);
        assert_eq!(rig.announced("Other computers: 2"), 1);
        press("Players on this computer: 2");
        assert_eq!(ports(), [Host, Host, Host, Guest(1)]);
        assert!(there(&rig));
        press("Other computers: 1");
        press("Other computers: 2");
        press("Other computers: 3");
        assert_eq!(ports(), [Host, Guest(1), Empty, Empty]);
        rig.finish();
    }

    #[test]
    fn everybody_sees_who_is_missing_before_the_game() {
        let rig = Rig::new();
        rig.press("Play with another player…");
        rig.app.borrow_mut().rooms.view.step = RoomStep::Hosting;
        let opening = |room: &RoomView| {
            rig.see(
                Phase::Home,
                Pending::Opening,
                Problem::None,
                Some(room.clone()),
            );
            settle();
        };
        let mut room = RoomView {
            invite: Some(INVITE.parse().unwrap()),
            hosts: true,
            guests: 3,
            ..RoomView::default()
        };
        let waits = |seated| format!("Waiting for the other players… {seated} of 3 are here.");
        opening(&room);
        assert!(rig.find(&waits(0)).is_some());
        assert_eq!(rig.announced(&waits(0)), 0);
        let copy = rig.description("Copy invitation");
        assert!(copy.contains("lets 3 computers join"), "{copy}");
        for seated in [1, 2, 1] {
            room.seated = seated;
            opening(&room);
            assert_eq!(rig.announced(&waits(seated)), 1);
        }
        rig.see(Phase::Home, Pending::None, Problem::None, None);

        rig.app.borrow_mut().rooms.view.step = RoomStep::Joining;
        let mut room = RoomView {
            guests: 3,
            ..RoomView::default()
        };
        opening(&room);
        assert!(rig.find("Joining the game…").is_some());
        room.seated = 1;
        opening(&room);
        let placed = "You’re in. Waiting for the other players…";
        assert_eq!(rig.announced(placed), 1);

        // Whoever has no invitation can compare the code until the game
        // starts, because a false host can let it in at once.
        for guests in [1, 3] {
            for seated in [0, 1] {
                rig.ui.set_room(RoomPanelView {
                    step: RoomStep::Joining,
                    guests,
                    seated,
                    code: "123 456".into(),
                    admitted: seated > 0,
                    ..RoomPanelView::default()
                });
                settle();
                let placed = guests > 1 && seated > 0;
                assert!(rig.find("123 456").is_some());
                let asks =
                    "Ask the other player to let you in. Their screen must show the same code:";
                assert_eq!(rig.find(asks).is_some(), !placed);
                let warns = "If the host’s screen didn’t show this code, choose Cancel:";
                assert_eq!(rig.find(warns).is_some(), placed);
            }
        }
        rig.finish();
    }

    #[test]
    fn the_row_that_goes_away_leaves_its_focus() {
        let rig = Rig::new();
        rig.press("Play with another player…");
        let closed = || rig.ui.get_room().step == RoomStep::Closed;
        // From Host a game… past the first two numbers.
        for _ in 0..3 {
            rig.tap(Key::Tab);
        }
        rig.tap(Key::Return);
        assert_eq!(rig.ui.get_room().there, 2);
        rig.press("Other computers: 1");
        rig.tap(Key::Escape);
        assert!(closed());
        rig.finish();
    }

    #[test]
    fn a_second_lost_connection_is_seen_before_anyone_is_given_up() {
        let rig = Rig::new();
        let mut room = RoomView {
            ports: [true, false, false, false],
            guests: 3,
            hosts: true,
            away: true,
            waiting: true,
            away_ports: [false, false, true, false],
            ..RoomView::default()
        };
        let see = |phase, room: &RoomView| {
            rig.see(phase, Pending::None, Problem::None, Some(room.clone()));
            settle();
        };
        let armed = || {
            rig.find("Play on without them")
                .unwrap()
                .accessible_enabled()
        };
        see(Phase::Playing, &room);
        assert_eq!(armed(), Some(false));
        for _ in 0..3 {
            settle();
        }
        assert_eq!(armed(), Some(true));
        rig.tap(Key::Tab);
        let asked = Rc::new(RefCell::new(Vec::new()));
        let log = asked.clone();
        rig.ui
            .on_room_action(move |action, _| log.borrow_mut().push(action));
        rig.tap(Key::Return);
        assert_eq!(asked.take(), [RoomAction::Alone]);
        room.away_ports[3] = true;
        see(Phase::Playing, &room);
        assert_eq!(armed(), Some(false));
        for _ in 0..3 {
            settle();
        }
        assert_eq!(armed(), Some(true));
        // The focus went back to where nothing is given up.
        rig.tap(Key::Return);
        assert_eq!(asked.take(), [RoomAction::Resume]);

        // Once this player chose to wait, it is only told.
        room.away_ports[3] = false;
        see(Phase::Playing, &room);
        rig.app.borrow_mut().show_room_menu(false);
        see(Phase::Playing, &room);
        assert!(!rig.ui.get_room().menu);
        room.away_ports[3] = true;
        see(Phase::Playing, &room);
        assert!(!rig.ui.get_room().menu);
        let lost = "The connection to players 3 and 4 is lost.";
        assert_eq!(rig.announced(lost), 1);

        // In a pause, the menu tells everyone else too.
        let guest = RoomView {
            ports: [false, true, false, false],
            hosts: false,
            away: false,
            waiting: false,
            ..room
        };
        see(Phase::Paused, &guest);
        let why = format!(
            "{lost} The game is paused. It can go on when they are back, or when the host goes on without them."
        );
        assert!(rig.find(&why).is_some());
        settle();
        assert_eq!(rig.announced(&why), 1);
        rig.finish();
    }

    #[test]
    fn a_game_of_several_computers_tells_who_is_away_or_gone() {
        let rig = Rig::new();
        let play = |room: &RoomView| {
            rig.see(
                Phase::Playing,
                Pending::None,
                Problem::None,
                Some(room.clone()),
            );
            settle();
        };
        let port = |port: usize| std::array::from_fn(|at| at == port);
        let notice = || rig.ui.get_screen().notice;
        for hosts in [false, true] {
            let mut room = RoomView {
                ports: port(if hosts { 0 } else { 1 }),
                guests: 3,
                hosts,
                ..RoomView::default()
            };
            play(&room);
            // Another player's link is cut. Only the host can end the wait.
            let lost = "The connection to player 3 is lost.";
            room.away_ports = port(2);
            room.away = hosts;
            room.waiting = true;
            play(&room);
            assert_eq!(rig.ui.get_room().cut_off, lost);
            assert_eq!(
                rig.ui
                    .global::<RoomMessages>()
                    .invoke_brief_wait(rig.ui.get_room()),
                lost
            );
            assert_eq!(rig.ui.get_room().menu, hosts);
            assert_eq!(rig.find("Play on without them").is_some(), hosts);
            if hosts {
                let why = format!(
                    "{lost} The game stands still until they are back. It then goes on where it stopped."
                );
                assert!(rig.find(&why).is_some());
            } else {
                assert_eq!(rig.announced(lost), 1);
            }
            room.away_ports = [false; 4];
            (room.away, room.waiting) = (false, false);
            room.gone_ports = port(2);
            play(&room);
            assert_eq!(rig.ui.get_room().cut_off, "");
            let gone = "Player 3 is gone.";
            let told = format!("{gone} Everyone else can keep playing.");
            assert_eq!(notice(), told);
            // The menu shows it for as long as the game lasts.
            rig.see(
                Phase::Paused,
                Pending::None,
                Problem::None,
                Some(room.clone()),
            );
            settle();
            assert!(rig.find(gone).is_some());
            let leaves = if hosts {
                "Everyone else can then only play on alone."
            } else {
                "The others can keep playing without you."
            };
            assert_eq!(rig.description("End game"), leaves);
            play(&room);
            room.gone_ports = std::array::from_fn(|port| !room.ports[port]);
            room.departed = Some(Departure::Left);
            play(&room);
            let nobody = rig.ui.global::<RoomMessages>().get_nobody_left();
            assert_eq!(notice(), nobody);
            assert_eq!(rig.ui.get_room().gone_players, "");
            rig.see(Phase::Home, Pending::None, Problem::None, None);
            rig.app.borrow_mut().notice = None;
        }
        rig.finish();
    }

    #[test]
    fn games_nearby_are_listed_while_the_panel_looks_for_them() {
        let rig = Rig::new();
        rig.press("Play with another player…");
        let show = |found: &[&str]| {
            let found: Vec<_> = found.iter().map(|&at| at.into()).collect();
            // As every look does, until nothing changes.
            for _ in 0..3 {
                let rooms = &mut rig.app.borrow_mut().rooms;
                rooms.view.gone = update(&rooms.found, &found);
                rooms.project(&rig.ui);
                settle();
            }
        };
        {
            let rooms = &mut rig.app.borrow_mut().rooms;
            rooms.view.step = RoomStep::Finding;
            rig.ui.set_rooms_found(ModelRc::from(rooms.found.clone()));
            rooms.project(&rig.ui);
        }
        settle();
        let row = |at: &str| rig.find(&format!("Join the game at {at}…"));
        let (first, second) = ("192.168.1.20:4100", "192.168.1.9:4100");
        assert!(rig.find("Looking for games on this network…").is_some());
        show(&[first]);
        assert!(rig.find("1 game nearby").is_some() && row(first).is_some());
        // One that appears before it leaves it the focus.
        rig.tap(Key::Backtab);
        show(&[second, first]);
        assert!(rig.find("2 games nearby").is_some() && row(second).is_some());
        let asked = Rc::new(RefCell::new(Vec::new()));
        let log = asked.clone();
        rig.ui
            .on_room_action(move |action, at| log.borrow_mut().push((action, at.to_string())));
        rig.tap(Key::Return);
        assert_eq!(asked.take(), [(RoomAction::Knock, first.to_owned())]);
        // One that goes away gives the focus to Back.
        show(&[second]);
        assert!(row(first).is_none() && row(second).is_some());
        rig.tap(Key::Return);
        assert_eq!(asked.take(), [(RoomAction::Back, String::new())]);
        show(&[]);
        show(&[second]);
        // The row takes the focus along as the game opens, and Cancel gets it.
        rig.tap(Key::Backtab);
        rig.tap(Key::Return);
        assert_eq!(asked.take(), [(RoomAction::Knock, second.to_owned())]);
        let step = |step| {
            let rooms = &mut rig.app.borrow_mut().rooms;
            rooms.view.step = step;
            rooms.project(&rig.ui);
        };
        step(RoomStep::Joining);
        settle();
        rig.tap(Key::Return);
        assert_eq!(asked.take(), [(RoomAction::Back, String::new())]);
        step(RoomStep::Finding);
        settle();
        // Back is one step, not two.
        let state = Rc::downgrade(&rig.app);
        let ui = rig.ui.as_weak();
        rig.ui.on_room_action(move |action, text| {
            let state = state.upgrade().unwrap();
            Desktop::room_action(&state, &ui.unwrap(), action, &text);
        });
        // A gamepad gets the list, and Back returns to the row that asked.
        rig.ui.set_by_gamepad(true);
        rig.press("Join the game at 192.168.1.9:4100…");
        for _ in 0..2 {
            settle();
            assert!(rig.ui.get_folders().showing);
            let title = rig.ui.global::<RoomMessages>().get_join_title();
            assert_eq!(rig.ui.get_folders().title, title);
            rig.tap(Key::Escape);
            settle();
            assert!(!rig.ui.get_folders().showing);
            assert_eq!(rig.ui.get_room().step, RoomStep::Finding);
            rig.tap(Key::Return);
        }
        settle();
        rig.tap(Key::Escape);
        settle();
        rig.ui.set_by_gamepad(false);
        rig.press("Join the game at 192.168.1.9:4100…");
        let failed = rig.ui.global::<RoomMessages>().get_no_picker();
        assert_eq!(rig.ui.get_room().note, failed);
        rig.tap(Key::Escape);
        assert_eq!(rig.ui.get_room().step, RoomStep::Choose);
        rig.finish();
    }

    #[test]
    fn the_host_can_let_a_player_from_the_internet_in() {
        let rig = Rig::new();
        let plan = || {
            let desktop = rig.app.borrow();
            let here = vec![Ipv4Addr::LOCALHOST.into()];
            match desktop.rooms.host_plan(here, &desktop.profile) {
                RoomPlan::Host {
                    nearby, internet, ..
                } => (nearby, internet),
                _ => unreachable!(),
            }
        };
        // Not the caption above it, which only the eye needs.
        let field = |label: &str| {
            ElementHandle::find_by_accessible_label(&rig.ui, label)
                .find(|it| it.accessible_role() == Some(AccessibleRole::TextInput))
                .unwrap()
        };
        let typed = |label: &str, text: &str| {
            field(label).set_accessible_value(text);
            settle();
        };
        let address = "Address on the internet";
        let port = "Port on this computer";
        let note = || rig.ui.get_room().note;
        rig.press("Play with another player…");
        typed("Invitation", "what was typed");
        rig.press("Host over the internet…");
        let last = |label: &str| field(label).accessible_value().unwrap();
        assert_eq!((&*last(address), &*last(port)), ("", "26464"));
        // Nothing changes without a complete address.
        rig.press("Use for the next game");
        let text = rig.ui.global::<RoomMessages>();
        assert_eq!(note(), text.get_not_an_address());
        typed(address, "192.168.1.20");
        rig.press("Use for the next game");
        assert_eq!(note(), text.get_not_public());
        typed(address, "100.64.0.9");
        rig.press("Use for the next game");
        assert_eq!(note(), text.get_shared());
        typed(address, "203.0.113.7:40000");
        typed(port, "80");
        rig.press("Use for the next game");
        assert_eq!(note(), text.get_not_a_port());
        assert_eq!(rig.ui.get_room().step, RoomStep::Internet);
        assert_eq!(plan(), (true, None));
        // The keyboard is enough: from the address over the port on.
        typed(port, "5000");
        rig.tap(Key::Escape);
        assert_eq!(rig.ui.get_room().step, RoomStep::Choose);
        assert_eq!(last("Invitation"), "what was typed");
        rig.tap(Key::Return);
        assert_eq!(rig.ui.get_room().step, RoomStep::Internet);
        for key in "203.0.113.7:40000".chars() {
            rig.tap(key);
        }
        rig.tap(Key::DownArrow);
        for key in "5000".chars() {
            rig.tap(key);
        }
        rig.tap(Key::Return);
        assert_eq!(rig.ui.get_room().step, RoomStep::Choose);
        let internet = RoomInternet {
            port: 5000,
            outside: "203.0.113.7:40000".parse().unwrap(),
        };
        // Strangers there can't knock.
        assert_eq!(plan(), (false, Some(internet)));
        let row = "Over the internet at 203.0.113.7:40000…";
        assert!(rig.find(row).is_some());
        // The invitation says what it needs.
        rig.app.borrow_mut().rooms.view.step = RoomStep::Hosting;
        let room = RoomView {
            invite: Some(INVITE.parse().unwrap()),
            ..RoomView::default()
        };
        rig.see(Phase::Home, Pending::Opening, Problem::None, Some(room));
        settle();
        let needs = "From another network, it works if your router forwards UDP port 5000 to this computer.";
        assert!(rig.find(needs).is_some());
        let taken = Problem::Room(RoomProblem::Port);
        rig.see(Phase::Home, Pending::None, taken, None);
        settle();
        assert_eq!(note(), text.get_port_taken());
        // It is there until the player takes it back.
        rig.press(row);
        assert_eq!(
            (&*last(address), &*last(port)),
            ("203.0.113.7:40000", "5000")
        );
        rig.press("Back");
        assert_eq!(plan().1, Some(internet));
        rig.press(row);
        rig.press("Play on this network only");
        assert_eq!(plan(), (true, None));
        rig.press("Host over the internet…");
        assert_eq!(
            (&*last(address), &*last(port)),
            ("203.0.113.7:40000", "5000")
        );
        rig.press("Use for the next game");
        // It is for one visit only, but remembered.
        rig.tap(Key::Escape);
        rig.press("Play with another player…");
        assert_eq!(plan(), (true, None));
        rig.press("Host over the internet…");
        assert_eq!(last(address), "203.0.113.7:40000");
        // Spaces around a pasted number don't matter, nor what is kept.
        typed(port, "5000 ");
        std::fs::remove_file(rig.app.borrow().profile.join("internet.txt")).unwrap();
        rig.press("Use for the next game");
        assert_eq!(plan(), (false, Some(internet)));
        std::fs::remove_file(rig.app.borrow().profile.join("internet.txt")).unwrap();
        rig.press(row);
        assert_eq!(
            (&*last(address), &*last(port)),
            ("203.0.113.7:40000", "5000")
        );
        rig.press("Play on this network only");
        // In a small window, the keyboard brings everything into sight.
        rig.ui
            .window()
            .set_size(slint::LogicalSize::new(420., 400.));
        settle();
        let in_sight = |it: ElementHandle| {
            let top = it.absolute_position().y;
            let bottom = top + it.size().height;
            assert!(top >= 0. && bottom <= 400., "{top} to {bottom}");
        };
        rig.tap(Key::Return);
        in_sight(field(address));
        for _ in 0..12 {
            rig.tap(Key::Backspace);
        }
        rig.tap(Key::Return);
        // The page for the internet has the reason beside the button.
        let reason = || {
            ElementHandle::find_by_accessible_label(&rig.ui, &text.get_not_an_address())
                // Not the one that is only announced.
                .find(|it| it.size().height > 10.)
                .unwrap()
        };
        in_sight(reason());
        rig.tap(Key::Tab);
        in_sight(field(port));
        rig.tap(Key::DownArrow);
        in_sight(rig.find("Use for the next game").unwrap());
        rig.tap(Key::Return);
        in_sight(reason());
        rig.tap(Key::Tab);
        in_sight(rig.find("Back").unwrap());
        rig.tap(Key::Escape);
        in_sight(rig.find("Host over the internet…").unwrap());
        rig.finish();
    }

    #[test]
    fn a_room_that_fails_at_once_leaves_the_focus_on_its_button() {
        let rig = Rig::new();
        let note = "Couldn’t read this game’s save.";
        // The failure can come before the page with Cancel was drawn, after
        // only the interface's own events.
        let step = |step| {
            rig.app.borrow_mut().rooms.view.step = step;
            rig.app.borrow_mut().project(&rig.ui);
            slint::platform::update_timers_and_animations();
        };
        for (width, height) in [(700, 720), (700, 400), (360, 400), (700, 320)] {
            rig.press("Play with another player…");
            for (joins, button) in [(false, "Host a game…"), (true, "Join a game…")] {
                rig.ui
                    .window()
                    .set_size(slint::LogicalSize::new(700., 720.));
                settle();
                if joins {
                    let field = rig.find("Invitation").unwrap();
                    field.set_accessible_value("pinch64-room/2/half");
                    settle();
                    rig.press(button);
                    settle();
                }
                let size = slint::LogicalSize::new(width as f32, height as f32);
                rig.ui.window().set_size(size);
                settle();
                // The game is chosen, and the button gets the focus back.
                rig.app.borrow_mut().picking = true;
                step(RoomStep::Choose);
                settle();
                rig.app.borrow_mut().picking = false;
                step(if joins {
                    RoomStep::Joining
                } else {
                    RoomStep::Hosting
                });
                rig.app.borrow_mut().rooms.retry(note.into());
                step(RoomStep::Choose);
                settle();
                // The reason is said once. The button with the focus does not
                // change its description, which only some screen readers tell.
                assert_eq!(rig.announced(note), 1, "{button}");
                assert_eq!(rig.description(button), "", "{button}");
                // It is in sight right above the button.
                let list = ElementHandle::find_by_element_id(&rig.ui, "RoomPanel::scroll");
                let list = list.last().unwrap();
                let (first, last) = (list.absolute_position().y, list.size().height);
                let it = rig.find(button).unwrap();
                let top = it.absolute_position().y;
                assert!(top + it.size().height <= first + last, "{button}");
                let reason = ElementHandle::find_by_element_type_name(&rig.ui, "Line")
                    .find(|line| line.accessible_label().is_some_and(|text| text == note));
                let reason = reason.unwrap_or_else(|| panic!("{button} {width}x{height}"));
                let above = reason.absolute_position().y;
                assert!(above >= first, "{button} {width}x{height}: {above} {first}");
                let gap = top - above - reason.size().height;
                assert!((0. ..=20.).contains(&gap), "{button}: {gap}");
                // Whoever comes back to the button hears it there.
                rig.tap(Key::Tab);
                settle();
                assert_eq!(rig.description(button), note);
                rig.tap(Key::Backtab);
                settle();
                assert_eq!(rig.description(button), note);
                // The keyboard is on it again: there is no chooser here, or the
                // invitation is no good. The other page's button would leave.
                rig.tap(Key::Return);
                let room = rig.ui.get_room();
                let text = rig.ui.global::<RoomMessages>();
                let why = if joins {
                    text.get_not_an_invitation()
                } else {
                    text.get_no_picker()
                };
                let chosen = (RoomStep::Choose, why.clone());
                assert_eq!((room.step, room.note), chosen, "{button}");
                // Also with the focus there all along, and never an older one.
                settle();
                assert_eq!((rig.announced(&why), rig.announced(note)), (1, 0));
                assert_eq!(rig.description(button), "");
                // Another press for the same reason is answered too.
                rig.tap_now(Key::Return);
                slint::platform::update_timers_and_animations();
                assert_eq!(rig.announced(&why), 0, "{button}");
                settle();
                settle();
                assert_eq!(rig.announced(&why), 1, "{button}");
            }
            rig.ui
                .window()
                .set_size(slint::LogicalSize::new(700., 800.));
            settle();
            rig.press("Back to Home");
        }
        rig.finish();
    }

    #[test]
    fn the_host_copies_the_progress_from_the_menu() {
        let rig = Rig::new();
        let row = "Copy progress…";
        let pauses = std::cell::Cell::new(0);
        let see = |phase: Phase, keeps: bool, copy: Option<RoomCopy>| {
            if phase == Phase::Playing {
                pauses.update(|over| over + 1);
            }
            let room = RoomView {
                pauses: pauses.get(),
                keeps,
                copy,
                paused: (phase == Phase::Paused).then_some(Asked::Here),
                ..RoomView::default()
            };
            rig.see(phase, Pending::None, Problem::None, Some(room));
            settle();
        };
        let told = || rig.ui.get_screen().told;
        let text = rig.ui.global::<RoomMessages>();
        see(Phase::Playing, false, None);
        see(Phase::Paused, false, None);
        assert!(rig.find("End game").is_some() && rig.find(row).is_none());
        see(Phase::Paused, true, None);
        assert_eq!(
            rig.find(row).unwrap().accessible_enabled(),
            Some(true),
            "it is there for the host"
        );
        // Without a window of the system there is no chooser.
        rig.press(row);
        assert!(!rig.app.borrow().picking);

        // How it went stays in the menu, and is said once.
        see(Phase::Paused, true, None);
        rig.app.borrow_mut().rooms.copying = CopyStep::Asked;
        see(Phase::Paused, true, Some(RoomCopy::Copying));
        assert_eq!(rig.ui.get_room().copied, text.get_copying());
        see(Phase::Paused, true, Some(RoomCopy::Copied(7)));
        let done = text.invoke_copied("Pinch64-together-7".into());
        assert_eq!(rig.ui.get_room().copied, done);
        assert!(told().contains(&*done));
        assert!(rig.ui.get_screen().notice.is_empty());
        see(Phase::Paused, true, Some(RoomCopy::Failed));
        assert!(rig.ui.get_room().copy_failed);
        // A later pause has other progress.
        see(Phase::Playing, true, Some(RoomCopy::Failed));
        see(Phase::Paused, true, Some(RoomCopy::Failed));
        assert_eq!(rig.ui.get_room().copied, "");
        // The other player can go on first.
        see(Phase::Playing, true, None);
        rig.app.borrow_mut().rooms.copying = CopyStep::Asked;
        see(Phase::Playing, true, Some(RoomCopy::Copied(8)));
        assert!(rig.ui.get_screen().notice.contains("Pinch64-together-8"));

        // A pause, also one that comes with the result, does not hide it.
        for early in [true, false] {
            see(Phase::Playing, true, None);
            rig.app.borrow_mut().rooms.copying = CopyStep::Asked;
            see(Phase::Playing, true, Some(RoomCopy::Copying));
            if early {
                see(Phase::Paused, true, Some(RoomCopy::Copying));
                assert_eq!(rig.ui.get_room().copied, text.get_copying());
            }
            if early {
                // Asking again changes nothing while one runs.
                rig.press(row);
                assert_eq!(rig.ui.get_room().copied, text.get_copying());
            }
            see(Phase::Paused, true, Some(RoomCopy::Failed));
            assert_eq!(rig.ui.get_room().copied, text.get_not_copied());
            assert_eq!(told(), text.get_not_copied());
        }
        // After a stop it is said too.
        see(Phase::Interrupted, true, None);
        rig.app.borrow_mut().rooms.copying = CopyStep::Asked;
        see(Phase::Interrupted, true, Some(RoomCopy::Copied(9)));
        assert!(rig.ui.get_room().copied.contains("Pinch64-together-9"));
        assert!(told().contains("Pinch64-together-9"));
        // Nothing of it is left for a game alone.
        rig.see(Phase::Home, Pending::None, Problem::None, None);
        assert!(rig.app.borrow().rooms.copying == CopyStep::None);
        rig.app.borrow_mut().told.0 = "State saved".into();
        rig.see(Phase::Interrupted, Pending::None, Problem::None, None);
        assert!(told().is_empty());
        // A folder that was chosen for a game that is over: that is told.
        see(Phase::Playing, true, None);
        let folder = tempfile::tempdir().unwrap();
        {
            let mut desktop = rig.app.borrow_mut();
            let session = desktop.view.revision.session;
            desktop.finish_copy(&rig.ui, session + 1, folder.path().to_owned());
            assert!(desktop.rooms.copying != CopyStep::Asked);
            assert_eq!(desktop.told.0, text.get_not_copied());
        }
        assert_eq!(folder.path().read_dir().unwrap().count(), 0);
        rig.finish();
    }

    #[test]
    fn the_folder_list_gives_way_to_the_room() {
        let rig = Rig::new();
        let pauses = std::cell::Cell::new(0);
        let see = |phase: Phase| {
            if phase == Phase::Playing {
                pauses.update(|over| over + 1);
            }
            let room = RoomView {
                pauses: pauses.get(),
                keeps: true,
                unkept: true,
                paused: (phase == Phase::Paused).then_some(Asked::Here),
                ..RoomView::default()
            };
            rig.see(phase, Pending::None, Problem::None, Some(room));
            settle();
        };
        let ask = || {
            rig.ui.set_by_gamepad(true);
            rig.press("Copy progress…");
            rig.ui.set_by_gamepad(false);
            // Asking took the state of the real player, which has no room.
            see(Phase::Paused);
            assert!(rig.ui.get_folders().showing && rig.app.borrow().picking);
        };
        let pad = |command| {
            crate::app::menu::navigate(&rig.ui, Phase::Paused, Pending::None, vec![command]);
            settle();
        };
        let closed = || !rig.ui.get_folders().showing && !rig.app.borrow().picking;
        see(Phase::Playing);
        see(Phase::Paused);
        ask();
        // The other player goes on, and the game gets the keys.
        see(Phase::Playing);
        assert!(closed() && !rig.ui.get_room().menu);
        rig.ui.invoke_focus_game();
        assert!(rig.ui.get_game_focused());

        // Closing the window asks about the progress, where it can be seen
        // and answered.
        see(Phase::Paused);
        ask();
        {
            let mut desktop = rig.app.borrow_mut();
            assert!(!desktop.may_close());
            desktop.project(&rig.ui);
        }
        settle();
        assert!(closed() && rig.ui.get_room().losing);
        pad(MenuCommand::Activate);
        assert!(!rig.ui.get_room().losing);
        rig.finish();
    }

    #[test]
    fn the_host_answers_only_the_code_it_had_time_to_read() {
        let rig = Rig::new();
        let answers = Rc::new(RefCell::new(Vec::new()));
        let log = answers.clone();
        rig.ui
            .on_room_action(move |action, code| log.borrow_mut().push((action, code.to_string())));
        let show = |code: &str, admitted: bool| {
            rig.ui.set_room(RoomPanelView {
                step: RoomStep::Hosting,
                invitation: INVITE.into(),
                nearby: true,
                code: code.into(),
                admitted,
                ..RoomPanelView::default()
            });
            settle();
        };
        let enabled = || rig.find("Let them in").unwrap().accessible_enabled();
        show("", false);
        assert!(rig.find("Let them in").is_none());
        // The question leaves the focus where it was.
        show("123 456", false);
        assert!(rig.find("123 456").is_some());
        assert_eq!(enabled(), Some(false));
        rig.tap(Key::Return);
        assert!(rig.find("Invitation copied").is_some() && answers.borrow().is_empty());
        settle();
        settle();
        assert_eq!(enabled(), Some(true));
        // Another one starts over, also before the last one had its time.
        show("654 322", false);
        settle();
        show("654 321", false);
        settle();
        assert_eq!(enabled(), Some(false));
        for _ in 0..3 {
            settle();
        }
        // Past the invitation's text.
        rig.tap(Key::Backtab);
        for _ in 0..2 {
            rig.tap(Key::Backtab);
            rig.tap(Key::Return);
        }
        let code = String::from("654 321");
        assert_eq!(
            answers.take(),
            [
                (RoomAction::TurnAway, code.clone()),
                (RoomAction::LetIn, code)
            ]
        );
        // The focus goes back to where it came from.
        show("654 321", true);
        // The heading, and once more for a screen reader.
        let said = ElementHandle::find_by_accessible_label(&rig.ui, "The other player is joining…");
        assert_eq!(said.count(), 2);
        assert!(rig.find("Let them in").is_none());
        rig.tap(Key::Tab);
        rig.tap(Key::Return);
        assert_eq!(answers.take(), [(RoomAction::Back, String::new())]);
        rig.finish();
    }

    #[test]
    fn every_question_has_its_own_time_to_read_the_code() {
        let rig = Rig::new();
        let ask = |code: &str| {
            rig.ui.set_room(RoomPanelView {
                step: RoomStep::Hosting,
                invitation: INVITE.into(),
                nearby: true,
                code: code.into(),
                ..RoomPanelView::default()
            });
        };
        let wait = |time| i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(time));
        let enabled = || rig.find("Let them in").unwrap().accessible_enabled();
        rig.ui
            .window()
            .set_size(slint::LogicalSize::new(420., 300.));
        ask("");
        settle();
        // The second code comes as the time of the first one ends.
        ask("123 456");
        wait(1);
        wait(690);
        ask("654 321");
        wait(16);
        assert_eq!(enabled(), Some(false));
        wait(600);
        assert_eq!(enabled(), Some(false));
        wait(700);
        wait(700);
        assert_eq!(enabled(), Some(true));
        // The same code after a while is a new question.
        ask("");
        wait(16);
        ask("654 321");
        wait(16);
        assert_eq!(enabled(), Some(false));
        // Scrolling holds it up only once.
        let scroll = |delta_y| {
            rig.ui
                .window()
                .dispatch_event(WindowEvent::PointerScrolled {
                    position: slint::LogicalPosition::new(200., 150.),
                    delta_x: 0.,
                    delta_y,
                });
        };
        let place = || rig.find("654 321").map(|it| it.absolute_position().y);
        let top = place();
        for _ in 0..15 {
            scroll(-20.);
            wait(100);
        }
        assert_ne!(place(), top);
        assert_eq!(enabled(), Some(true));
        rig.finish();
    }

    #[test]
    fn a_guest_can_try_the_same_invitation_again() {
        let rig = Rig::new();
        rig.press("Play with another player…");
        {
            let view = &mut rig.app.borrow_mut().rooms.view;
            view.step = RoomStep::Joining;
            view.invitation = INVITE.into();
        }
        let room = Some(RoomView::default());
        rig.see(Phase::Home, Pending::Opening, Problem::None, room);
        settle();
        assert!(rig.find("Joining the game…").is_some());
        for (problem, note) in [
            (RoomProblem::NoAnswer, "didn’t answer"),
            (RoomProblem::Closed, "no longer open"),
            (RoomProblem::OtherVersion, "different version"),
            (RoomProblem::Busy, "already joining"),
            (RoomProblem::Differs, "same game file"),
            (RoomProblem::Gone, "went away"),
            (RoomProblem::TurnedAway, "didn’t let you in"),
        ] {
            rig.app.borrow_mut().rooms.view.step = RoomStep::Joining;
            rig.see(Phase::Home, Pending::None, Problem::Room(problem), None);
            let view = rig.ui.get_room();
            assert!(view.note.contains(note), "{problem:?}: {}", view.note);
            assert_eq!(view.step, RoomStep::Choose);
            assert_eq!(view.invitation, INVITE);
        }
        rig.finish();
    }

    /// A way to `inside` that nothing passes while the switch is on.
    fn switched(inside: SocketAddr) -> (SocketAddr, Arc<AtomicBool>) {
        let relay = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let front = relay.local_addr().unwrap();
        let cut = Arc::new(AtomicBool::new(false));
        let is_cut = cut.clone();
        // It ends with the test's process.
        std::thread::spawn(move || {
            let mut outside = None;
            let mut bytes = [0; 2048];
            loop {
                // A socket that is gone gives an error, once.
                let Ok((length, from)) = relay.recv_from(&mut bytes) else {
                    continue;
                };
                if from != inside {
                    outside = Some(from);
                }
                let to = if from == inside {
                    outside
                } else {
                    Some(inside)
                };
                if let Some(to) = to.filter(|_| !is_cut.load(Ordering::Relaxed)) {
                    let _ = relay.send_to(&bytes[..length], to);
                }
            }
        });
        (front, cut)
    }

    /// What the menu says must not stay behind its page with the picture.
    #[test]
    fn the_menu_with_news_takes_the_place_of_the_picture() {
        let rig = Rig::new();
        let calm = RoomView {
            paused: Some(Asked::There),
            guests: 3,
            ..RoomView::default()
        };
        let see = |room: &RoomView| {
            rig.see(
                Phase::Paused,
                Pending::None,
                Problem::None,
                Some(room.clone()),
            );
            settle();
        };
        let page = || rig.find("Back to pause menu").is_some();
        type Change = fn(&mut RoomView);
        let news: [(Change, &str); 6] = [
            (|room| room.silent_ports[1] = true, "No answer"),
            (|room| room.away = true, "Connection lost"),
            (|room| room.away_ports[1] = true, "Paused"),
            (|room| room.departed = Some(Departure::Left), "Paused"),
            (|room| room.gone_ports[1] = true, "Paused"),
            (|room| room.unkept = true, "Paused"),
        ];
        for (change, title) in news {
            see(&calm);
            let open = |app: &mut Desktop| {
                let view = &app.view;
                app.progress
                    .open_settings(view, true, true, Intent::Picture)
            };
            assert!(open(&mut rig.app.borrow_mut()));
            see(&calm);
            assert!(page() && rig.find(title).is_none());
            let mut room = calm.clone();
            change(&mut room);
            see(&room);
            assert!(!page() && rig.find(title).is_some(), "{title}");
            // It stays open after that.
            assert!(open(&mut rig.app.borrow_mut()) && !page());
            see(&room);
            assert!(page());
            rig.see(Phase::Home, Pending::None, Problem::None, None);
            rig.app.borrow_mut().progress.leave_settings();
            // Nor may what this player was told before stand in its place.
            let old = "An earlier message";
            see(&calm);
            rig.app.borrow_mut().message = old.into();
            see(&calm);
            assert!(rig.find(old).is_some());
            see(&room);
            assert!(rig.find(old).is_none(), "{title}");
            rig.app.borrow_mut().message = old.into();
            let parted = Problem::Room(RoomProblem::Parted);
            rig.see(Phase::Interrupted, Pending::None, parted, Some(room));
            settle();
            assert!(rig.find("Game stopped").is_some() && rig.find(old).is_none());
            rig.see(Phase::Home, Pending::None, Problem::None, None);
            rig.app.borrow_mut().progress.leave_settings();
        }
        // Nor does the page of an earlier pause cover a menu that opens later.
        let seen = Rc::new(RefCell::new(Vec::new()));
        let log = seen.clone();
        rig.ui
            .on_room_action(move |action, _| log.borrow_mut().push(action));
        for back in [false, true] {
            see(&calm);
            {
                let app = &mut *rig.app.borrow_mut();
                let view = &app.view;
                assert!(
                    app.progress
                        .open_settings(view, true, true, Intent::Picture)
                );
                assert!(!back || app.progress.back());
            }
            see(&calm);
            assert_eq!(page(), !back);
            rig.app.borrow_mut().progress.leave_settings();
            let mut room = calm.clone();
            (room.paused, room.away, room.pauses) = (None, true, 1);
            rig.see(Phase::Playing, Pending::None, Problem::None, Some(room));
            settle();
            assert!(!page() && rig.find("Connection lost").is_some());
            rig.tap(Key::Return);
            assert_eq!(seen.take(), [RoomAction::Resume]);
            rig.see(Phase::Home, Pending::None, Problem::None, None);
        }
        // Its row has the focus after the page, but not when it comes back
        // with the link.
        see(&calm);
        {
            let app = &mut *rig.app.borrow_mut();
            let view = &app.view;
            assert!(
                app.progress
                    .open_settings(view, true, true, Intent::Picture)
            );
        }
        see(&calm);
        assert!(rig.app.borrow_mut().progress.back());
        see(&calm);
        rig.tap(Key::Return);
        assert_eq!(seen.take(), [RoomAction::Picture]);
        for away in [true, false] {
            let mut room = calm.clone();
            room.away = away;
            see(&room);
        }
        rig.tap(Key::Return);
        assert_eq!(seen.take(), [RoomAction::Resume]);
        // The question before unsaved progress is lost covers it too.
        let mut room = calm;
        room.unkept = true;
        see(&room);
        {
            let app = &mut *rig.app.borrow_mut();
            let view = &app.view;
            assert!(
                app.progress
                    .open_settings(view, true, true, Intent::Picture)
            );
            assert!(app.ask_to_lose());
        }
        see(&room);
        assert!(!page() && rig.find("End game without saving?").is_some());
        rig.finish();
    }

    /// A guest whose computer is connected but sends nothing brings up the same
    /// choice at the host as a cut link.
    #[test]
    fn a_silent_guest_asks_the_host_whether_to_wait() {
        let rig = Rig::new();
        let see = |room: &RoomView| {
            rig.see(
                Phase::Playing,
                Pending::None,
                Problem::None,
                Some(room.clone()),
            );
            settle();
        };
        let seen = Rc::new(RefCell::new(Vec::new()));
        let log = seen.clone();
        rig.ui
            .on_room_action(move |action, _| log.borrow_mut().push(action));
        let enabled = |label: &str| rig.find(label).unwrap().accessible_enabled();
        let ports = |ports: &[usize]| std::array::from_fn(|port| ports.contains(&(port + 1)));
        let wait = |ms| {
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(ms));
            settle();
        };
        let brief = || {
            let text = rig.ui.global::<RoomMessages>();
            text.invoke_brief_wait(rig.ui.get_room())
        };
        let mut room = RoomView {
            ports: ports(&[1]),
            hosts: true,
            guests: 1,
            waiting: true,
            behind: true,
            ..RoomView::default()
        };
        see(&room);
        assert!(!rig.ui.get_room().menu);
        room.silent_ports = ports(&[2]);
        see(&room);
        assert!(rig.ui.get_room().menu);
        assert!(rig.find("No answer").is_some() && rig.find("Connection lost").is_none());
        let why = "The other player’s computer is connected but doesn’t answer. The game stands still until it does. It then goes on where it stopped.";
        assert!(rig.find(why).is_some());
        // A key meant for the game keeps waiting.
        rig.tap(Key::Return);
        assert_eq!(seen.take(), [RoomAction::Resume]);
        assert_eq!(enabled("Play on without them"), Some(false));
        wait(800);
        assert_eq!(rig.announced(why), 1);
        rig.press("Play on without them");
        assert_eq!(seen.take(), [RoomAction::Alone]);
        // It answers.
        (room.silent_ports, room.waiting) = (ports(&[]), false);
        see(&room);
        assert!(!rig.ui.get_room().menu);
        // This player chose to wait, and is not asked again about the same wait.
        (room.silent_ports, room.waiting) = (ports(&[2]), true);
        see(&room);
        rig.app.borrow_mut().show_room_menu(false);
        see(&room);
        assert!(!rig.ui.get_room().menu);
        assert_eq!(brief(), "The other computer doesn’t answer.");
        let long =
            "The other player’s computer doesn’t answer. In the menu, you can go on without them.";
        assert!(rig.find(long).is_some());
        (room.silent_ports, room.away) = (ports(&[]), true);
        see(&room);
        assert!(!rig.ui.get_room().menu);
        assert_eq!(brief(), "Connection lost.");
        rig.see(Phase::Home, Pending::None, Problem::None, None);

        // With more guests, it says whose computer that is.
        room.guests = 3;
        (room.away, room.silent_ports) = (false, ports(&[3]));
        see(&room);
        let silent = "The computer of player 3 doesn’t answer.";
        assert!(rig.find("No answer").is_some());
        let stands = "The game stands still until they are back. It then goes on where it stopped.";
        assert!(rig.find(&format!("{silent} {stands}")).is_some());
        assert_eq!(brief(), silent);
        wait(800);
        assert_eq!(enabled("Play on without them"), Some(true));
        // Someone else's link is cut too, which this player has to see first.
        (room.away, room.away_ports) = (true, ports(&[2]));
        see(&room);
        assert!(rig.find("Connection lost").is_some());
        let both = format!("The connection to player 2 is lost. {silent}");
        assert!(rig.find(&format!("{both} {stands}")).is_some());
        assert_eq!(enabled("Play on without them"), Some(false));
        wait(800);
        assert_eq!(enabled("Play on without them"), Some(true));
        // That one is back. The other one still does not answer.
        (room.away, room.away_ports) = (false, ports(&[]));
        see(&room);
        assert!(rig.ui.get_room().menu && rig.find("No answer").is_some());
        room.silent_ports = ports(&[3, 4]);
        see(&room);
        let two = "The computers of players 3 and 4 don’t answer.";
        assert!(rig.find(&format!("{two} {stands}")).is_some());
        room.silent_ports = ports(&[]);
        see(&room);
        assert!(!rig.ui.get_room().menu);
        rig.finish();
    }

    /// The menu comes up by itself in the middle of play, so a press meant
    /// for the game or for another button must not give up on the other
    /// player.
    #[test]
    fn a_cut_link_asks_whether_to_wait() {
        let rig = Rig::new();
        let play = |room: &RoomView| {
            let phase = match room.paused {
                Some(_) => Phase::Paused,
                None => Phase::Playing,
            };
            rig.see(phase, Pending::None, Problem::None, Some(room.clone()));
            settle();
        };
        let enabled = |label: &str| rig.find(label).unwrap().accessible_enabled();
        let seen = Rc::new(RefCell::new(Vec::new()));
        let log = seen.clone();
        rig.ui
            .on_room_action(move |action, _| log.borrow_mut().push(action));
        let mut room = RoomView::default();
        play(&room);
        room.waiting = true;
        play(&room);
        assert!(!rig.ui.get_room().menu);
        room.away = true;
        play(&room);
        assert!(rig.ui.get_room().menu);
        assert!(rig.find("Connection lost").is_some());
        assert!(rig.find("Restart game…").is_none());
        // Whatever this player held or pressed just then keeps waiting.
        rig.tap(Key::Return);
        assert_eq!(seen.take(), [RoomAction::Resume]);
        assert_eq!(enabled("Play on without them"), Some(false));
        assert_eq!(enabled("End game"), Some(false));
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(800));
        settle();
        assert_eq!(enabled("End game"), Some(true));
        rig.press("Play on without them");
        assert_eq!(seen.take(), [RoomAction::Alone]);
        // It closes when the link is back.
        room.away = false;
        play(&room);
        assert!(!rig.ui.get_room().menu);

        // Closed by the player, it stays so until the link is cut again.
        room.away = true;
        play(&room);
        rig.app.borrow_mut().show_room_menu(false);
        play(&room);
        assert!(!rig.ui.get_room().menu);
        let text = rig.ui.global::<RoomMessages>();
        assert_eq!(
            text.invoke_brief_wait(rig.ui.get_room()),
            "Connection lost."
        );
        assert!(rig.find("Connection lost. Waiting to reconnect…").is_some());
        room.away = false;
        play(&room);
        room.away = true;
        play(&room);
        assert!(rig.ui.get_room().menu);
        room.away = false;
        play(&room);
        assert!(!rig.ui.get_room().menu);

        // A menu that was open before stays open.
        rig.app.borrow_mut().show_room_menu(true);
        for away in [true, false] {
            room.away = away;
            play(&room);
            assert!(rig.ui.get_room().menu);
        }
        rig.app.borrow_mut().show_room_menu(false);
        // And so does a pause.
        room.paused = Some(Asked::There);
        play(&room);
        assert!(rig.find("Gamepads…").is_some());
        room.away = true;
        play(&room);
        assert_eq!(enabled("Play on without them"), Some(false));
        assert!(rig.find("Resume").is_some());
        room.away = false;
        play(&room);
        assert!(rig.ui.get_room().menu);
        assert!(rig.find("Restart game…").is_some());
        rig.press("Volume · 100%");
        assert_eq!(seen.take(), [RoomAction::Volume]);
        rig.press("Text size · 100%");
        assert_eq!(seen.take(), [RoomAction::TextSize]);

        // Rows go away with the link and come with it, also the one with
        // the focus. The keys still work.
        let mut rows = |away: bool, steps: usize| {
            room.away = away;
            play(&room);
            for _ in 0..steps {
                rig.tap(Key::Tab);
            }
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(800));
            settle();
            room.away = !away;
            play(&room);
            rig.tap(Key::Return);
            assert_eq!(seen.take(), [RoomAction::Resume], "{away} {steps}");
        };
        for steps in 0..4 {
            rows(false, steps);
        }
        for steps in 0..3 {
            rows(true, steps);
        }
        // The question goes away too: there is nobody to restart it for.
        room.away = false;
        play(&room);
        rig.press("Restart game…");
        assert!(rig.find("Restart game?").is_some());
        room.away = true;
        play(&room);
        assert!(rig.find("Connection lost").is_some());
        rig.tap(Key::Return);
        assert_eq!(seen.take(), [RoomAction::Resume]);
        // Also after a visit to the gamepads, whose row is not there now.
        room.away = false;
        play(&room);
        let visited = |visited| {
            let mut pads = rig.ui.get_gamepads();
            pads.return_focus = visited;
            rig.ui.set_gamepads(pads);
        };
        visited(true);
        rig.press("Restart game…");
        room.away = true;
        play(&room);
        rig.tap(Key::Return);
        assert_eq!(seen.take(), [RoomAction::Resume]);
        visited(false);

        // The games can turn out to differ just as the link comes back. Only
        // one row is left then.
        for (steps, away) in [(0, false), (1, false), (2, false), (0, true), (1, true)] {
            room.away = false;
            play(&room);
            room.away = true;
            play(&room);
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(800));
            settle();
            for _ in 0..steps {
                rig.tap(Key::Tab);
            }
            room.away = away;
            let problem = Problem::Room(RoomProblem::Parted);
            let stopped = Some(room.clone());
            rig.see(Phase::Interrupted, Pending::None, problem, stopped);
            settle();
            rig.tap(Key::Return);
            assert_eq!(seen.take(), [RoomAction::End], "{steps} {away}");
        }
        rig.finish();
    }

    #[test]
    fn a_setting_that_fails_again_is_said_again() {
        let rig = Rig::new();
        let room = RoomView {
            paused: Some(Asked::Here),
            ..RoomView::default()
        };
        let show = || {
            rig.see(
                Phase::Paused,
                Pending::None,
                Problem::None,
                Some(room.clone()),
            );
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(1));
        };
        // It fails before the menu could see the last message go.
        let fail = || {
            let desktop = &mut *rig.app.borrow_mut();
            desktop.message = "Not saved.".into();
            desktop.message_odd ^= true;
        };
        let said = || rig.announced("Not saved.");
        rig.ui
            .window()
            .set_size(slint::LogicalSize::new(420., 400.));
        rig.app.borrow_mut().show_room_menu(true);
        show();
        settle();
        fail();
        show();
        settle();
        assert_eq!(said(), 1);

        let row = || rig.find("Picture…").unwrap().absolute_position().y;
        let top = row();
        rig.ui
            .window()
            .dispatch_event(WindowEvent::PointerScrolled {
                position: slint::LogicalPosition::new(210., 300.),
                delta_x: 0.,
                delta_y: -400.,
            });
        settle();
        assert!(row() < top);
        fail();
        show();
        assert_eq!(said(), 0);
        settle();
        // The list goes back to it.
        assert_eq!((said(), row()), (1, top));

        // Back from another page it was said before, however often it failed.
        for _ in 0..2 {
            for showing in [true, false] {
                let mut pads = rig.ui.get_gamepads();
                (pads.showing, pads.return_focus) = (showing, true);
                rig.ui.set_gamepads(pads);
                settle();
                assert_eq!(said(), 0);
            }
            fail();
            show();
            settle();
            assert_eq!(said(), 1);
        }
        rig.finish();
    }

    #[test]
    fn the_menu_of_a_room_leaves_the_game_running() {
        let rig = Rig::new();
        let play = |room: &RoomView| {
            let back = rig.see(
                Phase::Playing,
                Pending::None,
                Problem::None,
                Some(room.clone()),
            );
            settle();
            back
        };
        let mut room = RoomView::default();
        rig.app.borrow_mut().rooms.view.step = RoomStep::Joining;
        play(&room);
        assert_eq!(rig.ui.get_room().step, RoomStep::Closed);
        assert!(rig.find("Pause").is_none());

        let ask = |intent| {
            let desktop = &mut *rig.app.borrow_mut();
            let answer = desktop.room_request(&rig.ui, intent);
            desktop.project(&rig.ui);
            (answer, desktop.rooms.menu())
        };
        // A wait does not hide the code to compare.
        room.waiting = true;
        {
            let rooms = &mut rig.app.borrow_mut().rooms;
            rooms.view.joined = "You joined with 1".into();
            rooms.compare = Some(Notice::new(
                "You joined with 1".into(),
                "Compare 1".into(),
                COMPARE,
            ));
        }
        play(&room);
        let both = "You joined with 1\nWaiting for the other player…";
        assert!(rig.find(both).is_some());
        assert_eq!(rig.ui.get_screen().brief_notice, "Compare 1");
        rig.app.borrow_mut().rooms.compare = None;
        play(&room);
        assert!(rig.ui.get_screen().brief_notice.is_empty());
        assert!(rig.find("Waiting for the other player…").is_some());
        room.behind = true;
        play(&room);
        let behind = "Waiting for the other player’s computer, which is behind…";
        assert!(rig.find(behind).is_some());
        assert_eq!(
            rig.ui
                .global::<RoomMessages>()
                .invoke_brief_wait(rig.ui.get_room()),
            "Another computer is behind."
        );
        (room.waiting, room.behind) = (false, false);
        room.delay = DELAY;
        play(&room);
        assert_eq!(rig.ui.get_room().late, 33);
        assert_eq!(rig.ui.get_room().round_trip, -1);
        room.delay = 6;
        room.round_trip = Some(70);
        play(&room);

        // These would part the two machines.
        for intent in [
            Intent::QuickSave,
            Intent::QuickLoad,
            Intent::NextSlot,
            Intent::PreviousSlot,
            Intent::PreviousGame,
            Intent::Advance,
        ] {
            assert_eq!(ask(intent), (Some(true), false), "{intent:?}");
            assert!(rig.ui.get_screen().told.starts_with("Not available"));
        }
        assert_eq!(ask(Intent::Resume), (Some(false), false));
        assert_eq!(ask(Intent::Screenshot), (None, false));
        for intent in [Intent::Mute, Intent::Quieter, Intent::Louder] {
            assert_eq!(ask(intent), (None, false), "{intent:?}");
        }
        assert_eq!(ask(Intent::Pause), (Some(true), true));
        settle();
        assert!(rig.find("Pausing for everyone…").is_some());
        let late = "The connection was slow at the start, so everyone’s controls answer about 100 ms late.";
        let way = "The connection takes about 70 ms to the other player and back.";
        assert!(rig.find(late).is_some() && rig.find(way).is_some());
        for (cause, says) in [
            (SlowCause::Here, "this computer is too slow"),
            (SlowCause::There, "the other player’s computer is too slow"),
            (SlowCause::Both, "both computers are too slow"),
            (SlowCause::Link, "the connection is too slow"),
            (SlowCause::Unknown, "Pinch64 can’t tell whether"),
        ] {
            room.slow = Some(pinch64_player::Slow { percent: 70, cause });
            play(&room);
            let view = rig.ui.get_room();
            let text = rig.ui.global::<RoomMessages>();
            let told = text.invoke_slow(view.speed, view.slow, false);
            assert!(told.contains("70%") && told.contains(says), "{told}");
            assert!(rig.find(&told).is_some());
        }
        // Neither is about a player who is gone.
        room.departed = Some(Departure::Left);
        play(&room);
        assert!(rig.find(late).is_some() && rig.find(way).is_none());
        let view = rig.ui.get_room();
        let text = rig.ui.global::<RoomMessages>();
        assert!(
            rig.find(&text.invoke_slow(view.speed, view.slow, false))
                .is_none()
        );
        room.slow = None;
        room.departed = None;
        play(&room);
        // The other player can be the one who pauses, and who goes on.
        let mut pauses = 0;
        for (asked, says) in [
            (Asked::Here, "The game is paused for everyone."),
            (Asked::There, "The other player paused the game."),
        ] {
            let room = RoomView {
                paused: Some(asked),
                pauses,
                ..RoomView::default()
            };
            rig.see(Phase::Paused, Pending::None, Problem::None, Some(room));
            settle();
            // What a paused room is told passes, and is not its status.
            rig.app.borrow_mut().tell("A moment".into());
            rig.app.borrow_mut().project(&rig.ui);
            settle();
            assert!(rig.find("A moment").is_some());
            assert_eq!(rig.ui.get_screen().status, "");
            rig.app.borrow_mut().notice = None;
            rig.app.borrow_mut().view.missing_gamepads = 1;
            rig.app.borrow_mut().project(&rig.ui);
            settle();
            let hint = |element: &ElementHandle| {
                let label = element.accessible_label();
                label.is_some_and(|label| label.contains("reconnect gamepad 1"))
            };
            let hints = ElementHandle::find_by_element_type_name(&rig.ui, "Line");
            assert!(hints.into_iter().any(|line| hint(&line)));
            rig.app.borrow_mut().view.missing_gamepads = 0;
            assert!(rig.ui.get_room().menu);
            let says = format!("{says} Anyone can resume it.");
            assert!(rig.find(&says).is_some(), "{says}");
            pauses += 1;
            play(&RoomView {
                pauses,
                ..RoomView::default()
            });
            assert!(!rig.ui.get_room().menu);
        }
        // One that the other player ended before this one got to it. The
        // game gets the keys back.
        ask(Intent::Pause);
        room.pauses = pauses;
        assert!(!play(&room));
        assert!(rig.ui.get_room().menu);
        room.pauses += 1;
        assert!(play(&room));
        assert!(!rig.ui.get_room().menu);
        ask(Intent::Pause);
        settle();
        assert!(rig.find("Resume").is_some());

        // A gamepad moves through it, although nothing is paused.
        let seen = Rc::new(RefCell::new(Vec::new()));
        let log = seen.clone();
        rig.ui
            .on_room_action(move |action, _| log.borrow_mut().push(action));
        for commands in [
            vec![MenuCommand::Activate],
            // The question comes first, on its way back.
            vec![MenuCommand::Next, MenuCommand::Activate],
            vec![MenuCommand::Activate],
            vec![MenuCommand::Next, MenuCommand::Activate],
            vec![MenuCommand::Next, MenuCommand::Activate],
            // Back out of the question first, then out of the menu.
            vec![MenuCommand::TogglePause],
            vec![MenuCommand::TogglePause],
        ] {
            super::super::menu::navigate(&rig.ui, Phase::Playing, Pending::None, commands);
            // The question waits before it takes an answer.
            for _ in 0..3 {
                settle();
            }
        }
        assert_eq!(
            seen.take(),
            [RoomAction::Resume, RoomAction::Restart, RoomAction::Resume]
        );
        // The second half of a double click never answers the question,
        // wherever on the button it is.
        for part in [0.2, 0.5, 0.8] {
            let button = rig.find("Restart game…").unwrap();
            let (corner, size) = (button.absolute_position(), button.size());
            let position = slint::LogicalPosition::new(
                corner.x + size.width / 2.,
                corner.y + size.height * part,
            );
            let button = PointerEventButton::Left;
            for _ in 0..2 {
                for event in [
                    WindowEvent::PointerPressed { position, button },
                    WindowEvent::PointerReleased { position, button },
                ] {
                    rig.ui.window().dispatch_event(event);
                }
                i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(100));
            }
            assert_eq!(seen.take(), []);
            if rig.find("Restart game?").is_some() {
                assert!(rig.find("End game").is_none());
                rig.press("Back");
            }
            assert!(rig.find("Resume").is_some());
        }
        // One player learns that the other restarted. The other one knows.
        for (asked, says) in [
            (Asked::Here, ""),
            (Asked::There, "The other player restarted the game."),
        ] {
            rig.app.borrow_mut().told.0 = SharedString::default();
            room.restarts += 1;
            room.restarted = Some(asked);
            play(&room);
            assert_eq!(rig.ui.get_screen().told, says);
        }
        // Neither did, whoever asked.
        room.refused_restarts += 1;
        play(&room);
        let told = rig.ui.get_screen().told;
        assert!(told.starts_with("The game is saving to its Controller Pak"));
        rig.app.borrow_mut().told.0 = SharedString::default();
        play(&room);
        assert_eq!(rig.ui.get_screen().told, "");

        room.waiting = true;
        play(&room);
        assert!(rig.ui.get_room().waiting);
        room.waiting = false;
        room.departed = Some(Departure::Left);
        play(&room);
        let told = rig.ui.get_screen().told;
        assert_eq!(told, "The other player left. You can keep playing.");
        // Said once.
        rig.app.borrow_mut().told.0 = SharedString::default();
        play(&room);
        assert_eq!(rig.ui.get_screen().told, "");
        // Also while the game is paused, where the menu shows it.
        let mut stood = room.clone();
        for departed in [None, room.departed] {
            rig.app.borrow_mut().told.0 = SharedString::default();
            stood.departed = departed;
            let room = Some(stood.clone());
            rig.see(Phase::Paused, Pending::None, Problem::None, room.clone());
            if departed.is_none() {
                // Nor when a failure goes away for it.
                settle();
                rig.app.borrow_mut().message = "Not saved.".into();
                rig.see(Phase::Paused, Pending::None, Problem::None, room);
                assert!(rig.find("Not saved.").is_some());
            }
            // The menu is there, and what it says by itself is said.
            settle();
            settle();
        }
        assert_eq!(rig.ui.get_screen().told, told);
        // The menu shows it in other words, and does not say those too.
        let gone = "The other player is gone. You can keep playing without them.";
        assert!(rig.find(gone).is_some());
        assert_eq!((rig.announced(&told), rig.announced(gone)), (1, 0));
        play(&room);
        ask(Intent::Pause);
        settle();

        // The menu keeps the keys from the game before it is drawn.
        {
            let desktop = &mut *rig.app.borrow_mut();
            assert!(desktop.rooms.menu());
            (desktop.focused, desktop.game_focused) = (true, true);
            assert!(desktop.context() == crate::input::Context::Menu);
            (desktop.focused, desktop.game_focused) = (false, false);
        }

        // A stopped game can only end, and that control takes the focus from
        // the one that goes.
        rig.app.borrow_mut().rooms.view.menu = false;
        play(&room);
        ask(Intent::Pause);
        settle();
        rig.tap(Key::Return);
        assert_eq!(seen.take(), [RoomAction::Resume]);
        rig.see(
            Phase::Interrupted,
            Pending::None,
            Problem::Room(RoomProblem::Parted),
            Some(room.clone()),
        );
        settle();
        assert!(rig.find("Game stopped").is_some());
        // Also when the other player's restart is what this computer can't do.
        let mut failed = room.clone();
        failed.restarts += 1;
        failed.restarted = Some(Asked::There);
        let phase = Phase::Interrupted;
        rig.see(phase, Pending::None, Problem::Renderer, Some(failed));
        let why = rig.ui.global::<PlayerMessages>().get_renderer();
        assert_eq!(rig.ui.get_screen().status, why);
        rig.see(
            phase,
            Pending::None,
            Problem::Room(RoomProblem::Parted),
            Some(room),
        );
        settle();
        let why = rig.ui.global::<RoomMessages>().get_parted();
        assert!(rig.find(&why).is_some());
        assert!(rig.find("End game").is_some());
        assert!(rig.find("Resume").is_none());
        rig.tap(Key::Return);
        assert_eq!(seen.take(), [RoomAction::End]);
        rig.see(Phase::Home, Pending::None, Problem::None, None);
        let view = rig.ui.get_room();
        assert!(!view.playing && !view.menu && !view.departed);
        rig.finish();
    }

    #[test]
    fn the_host_chooses_how_many_play_on_each_computer() {
        let rig = Rig::new();
        rig.press("Play with another player…");
        let row = |computer: &str, count: i32| format!("Players on {computer}: {count}");
        let press = |computer: &str| {
            let before = rig.ui.get_room();
            let count = if computer == "this computer" {
                before.here
            } else {
                before.there
            };
            rig.press(&row(computer, count));
            let room = rig.ui.get_room();
            assert!(rig.find(&row("this computer", room.here)).is_some());
            assert!(rig.find(&row("the other computer", room.there)).is_some());
            // The button says its own number. If the other one changed too,
            // that is announced.
            let named =
                |label: &str| ElementHandle::find_by_accessible_label(&rig.ui, label).count();
            let ours = computer == "this computer";
            let here = usize::from(!ours && room.here != before.here);
            let there = usize::from(ours && room.there != before.there);
            assert_eq!(named(&row("this computer", room.here)), 1 + here);
            assert_eq!(named(&row("the other computer", room.there)), 1 + there);
            (room.here, room.there)
        };
        let seats = |rig: &Rig| {
            let seats = rig.app.borrow().rooms.seats;
            let RoomPlan::Host { ports, .. } =
                host_plan(vec![Ipv4Addr::LOCALHOST.into()], seats, None, None)
            else {
                panic!("not a host");
            };
            ports
        };
        use RoomSeat::{Empty, Guest, Host};
        assert_eq!(seats(&rig), [Host, Guest(1), Empty, Empty]);
        // Four in all: one computer makes room for the other.
        assert_eq!(press("this computer"), (2, 1));
        assert_eq!(seats(&rig), [Host, Host, Guest(1), Empty]);
        assert_eq!(press("the other computer"), (2, 2));
        assert_eq!(seats(&rig), [Host, Host, Guest(1), Guest(1)]);
        assert_eq!(press("the other computer"), (1, 3));
        assert_eq!(seats(&rig), [Host, Guest(1), Guest(1), Guest(1)]);
        assert_eq!(press("the other computer"), (1, 1));
        assert_eq!(press("this computer"), (2, 1));
        assert_eq!(press("this computer"), (3, 1));
        assert_eq!(seats(&rig), [Host, Host, Host, Guest(1)]);
        // The choice stays for the next game.
        rig.tap(Key::Escape);
        rig.press("Play with another player…");
        assert_eq!((rig.ui.get_room().here, rig.ui.get_room().there), (3, 1));
        assert_eq!(press("this computer"), (1, 1));
        assert_eq!(press("the other computer"), (1, 2));
        assert_eq!(press("the other computer"), (1, 3));
        assert_eq!(press("this computer"), (2, 2));

        // The game says at its start who plays here, and the menu does too.
        for (ports, says) in [
            ([false, true, false, false], "You are player 2."),
            (
                [false, false, true, true],
                "On this computer, you are players 3 and 4.",
            ),
            (
                [true, true, true, false],
                "On this computer, you are players 1, 2 and 3.",
            ),
        ] {
            let room = RoomView {
                ports,
                ..RoomView::default()
            };
            rig.app.borrow_mut().rooms.view.step = RoomStep::Joining;
            let see = |phase| rig.see(phase, Pending::None, Problem::None, Some(room.clone()));
            see(Phase::Playing);
            assert_eq!(rig.ui.get_screen().notice, says);
            // The menu has it in place of the notice.
            see(Phase::Paused);
            assert_eq!(rig.ui.get_screen().notice, "");
            rig.app.borrow_mut().told.0 = SharedString::default();
            see(Phase::Paused);
            settle();
            assert!(rig.find(says).is_some());
            rig.see(Phase::Home, Pending::None, Problem::None, None);
            assert_eq!(rig.ui.get_room().players, "");
        }
        // What the host brought comes after that.
        let room = RoomView {
            ports: [true, false, false, false],
            save: true,
            cheats: true,
            ..RoomView::default()
        };
        rig.see(Phase::Playing, Pending::None, Problem::None, Some(room));
        assert_eq!(
            rig.ui.get_screen().notice,
            "You are player 1. The game started from the host’s saved progress. Cheats are on for everyone."
        );
        assert_eq!(
            rig.ui.get_screen().brief_notice,
            "Local player 1. From the host’s save. Cheats\u{a0}on."
        );
        rig.see(Phase::Home, Pending::None, Problem::None, None);
        // So does what may keep the game from working.
        rig.app.borrow_mut().view.changed_boot_code = true;
        let room = RoomView {
            ports: [true, false, false, false],
            ..RoomView::default()
        };
        rig.see(Phase::Playing, Pending::None, Problem::None, Some(room));
        assert_eq!(
            rig.ui.get_screen().notice,
            "You are player 1. This game’s start-up code is changed or damaged, so it may not start or play correctly."
        );
        assert_eq!(
            rig.ui.get_screen().brief_notice,
            "Local player 1. Start-up code changed or damaged."
        );
        rig.app.borrow_mut().view.changed_boot_code = false;
        // A guest sees the code to compare first.
        let room = RoomView {
            ports: [false, true, false, false],
            ..RoomView::default()
        };
        assert_eq!(
            with_code(&rig.ui, &room, "The code.".into(), true),
            "You are player 2. The code. This game’s start-up code is changed or damaged, so it may not start or play correctly."
        );
        assert_eq!(
            with_code(&rig.ui, &room, "The code.".into(), false),
            "You are player 2. The code."
        );
        rig.see(Phase::Home, Pending::None, Problem::None, None);
        // A game that stopped before it was seen says why.
        let room = RoomView {
            ports: [true, false, false, false],
            ..RoomView::default()
        };
        let parted = Problem::Room(RoomProblem::Parted);
        rig.see(Phase::Interrupted, Pending::None, parted, Some(room));
        let why = rig.ui.global::<RoomMessages>().get_parted();
        assert_eq!(rig.ui.get_screen().status, why);
        rig.finish();
    }

    #[test]
    fn the_host_chooses_what_the_game_starts_from() {
        let rig = Rig::new();
        rig.press("Play with another player…");
        let start = || {
            let desktop = rig.app.borrow();
            match desktop.rooms.host_plan(Vec::new(), &desktop.profile) {
                RoomPlan::Host {
                    progress: Some(progress),
                    ..
                } => {
                    assert_eq!(progress.profile, rig.root.path().join("profile"));
                    progress.start
                }
                _ => panic!("nothing is kept"),
            }
        };
        assert_eq!(start(), RoomStart::Together);
        // Each choice says what it means for the progress so far.
        assert!(
            rig.find(
                "The first game together starts from the beginning. Every other computer gets a copy of the progress. Your own save stays as it is."
            )
            .is_some()
        );
        rig.press("Start from · Your last game together");
        assert_eq!(start(), RoomStart::Save);
        assert!(rig.find("Every other computer gets a copy of your save. New progress replaces your last game together, not your save.").is_some());
        rig.press("Start from · Your save");
        assert_eq!(start(), RoomStart::Beginning);
        assert!(
            rig.find("New progress replaces your last game together, not your save.")
                .is_some()
        );
        // The row keeps the focus.
        for _ in 0..4 {
            rig.tap(Key::Tab);
        }
        for next in [RoomStart::Together, RoomStart::Save] {
            rig.tap(Key::Return);
            assert_eq!(start(), next);
        }
        // It stays where a room that failed leads back to.
        for (problem, note) in [
            (RoomProblem::Kept, "Couldn’t read the progress"),
            (RoomProblem::NoSave, "no save on this computer"),
        ] {
            rig.app.borrow_mut().rooms.view.step = RoomStep::Hosting;
            rig.see(Phase::Home, Pending::None, Problem::Room(problem), None);
            assert!(rig.ui.get_room().note.contains(note));
            assert_eq!(rig.ui.get_screen().status, "");
            assert_eq!(start(), RoomStart::Save);
        }
        // The advice goes once it is followed.
        rig.press("Start from · Your save");
        assert_eq!(rig.ui.get_room().note, "");
        // Whoever opens the panel again goes on from the last game.
        rig.tap(Key::Escape);
        rig.press("Play with another player…");
        assert!(rig.find("Start from · Your last game together").is_some());
        assert_eq!(start(), RoomStart::Together);
        rig.tap(Key::Escape);

        // Progress that can't be written is told once, stays in the menu, and
        // is still told after the game.
        let room = |unkept| {
            Some(RoomView {
                ports: [true, false, false, false],
                unkept,
                ..RoomView::default()
            })
        };
        let see = |phase, unkept| rig.see(phase, Pending::None, Problem::None, room(unkept));
        let told = rig.ui.global::<RoomMessages>().get_unkept();
        see(Phase::Playing, false);
        see(Phase::Playing, true);
        assert_eq!(rig.ui.get_screen().notice, told);
        assert_eq!(
            rig.ui.get_screen().brief_notice,
            "Can’t save progress. Esc for help."
        );
        rig.app.borrow_mut().told.0 = SharedString::default();
        see(Phase::Playing, true);
        assert_eq!(rig.ui.get_screen().told, "");
        see(Phase::Paused, true);
        settle();
        assert!(rig.ui.get_room().menu && rig.find(&told).is_some());
        assert_eq!(rig.ui.get_screen().notice, "");
        assert_eq!(rig.ui.get_screen().brief_notice, "");
        // Why the game stands still is said once the menu is there, with
        // this. Resume says it to whoever comes back to it.
        settle();
        let reason = "The game is paused for everyone. Anyone can resume it.";
        let both = format!("{reason} {told}");
        assert_eq!((rig.announced(&both), rig.announced(reason)), (1, 0));
        assert_eq!(rig.description("Resume"), "");
        rig.tap(Key::Tab);
        settle();
        rig.tap(Key::Backtab);
        settle();
        assert_eq!(rig.description("Resume"), both);
        assert_eq!(rig.announced(&both), 1);
        // One that begins there is only said, once, also if it was gone
        // for a moment or begins right after the menu came.
        let once = || {
            // The time only starts once the change is noticed.
            settle();
            settle();
            assert_eq!((rig.announced(&both), rig.announced(reason)), (0, 1));
            assert_eq!(rig.description("Resume"), "");
        };
        see(Phase::Paused, false);
        once();
        see(Phase::Paused, true);
        once();
        see(Phase::Paused, false);
        rig.press("Resume");
        see(Phase::Playing, false);
        settle();
        see(Phase::Paused, false);
        assert!(rig.find("Resume").is_some());
        see(Phase::Paused, true);
        once();
        let screen = rig.ui.get_screen();
        assert_eq!((screen.told, screen.notice), (told.clone(), "".into()));
        // The menu says one that begins just as it opens.
        see(Phase::Paused, false);
        rig.press("Resume");
        see(Phase::Playing, false);
        settle();
        rig.app.borrow_mut().told.0 = SharedString::default();
        see(Phase::Paused, true);
        settle();
        settle();
        assert_eq!(rig.ui.get_screen().told, "");
        assert_eq!((rig.announced(&both), rig.announced(&told)), (1, 0));
        // The question says what it is about, also if it takes the place of
        // another one that had the focus.
        rig.press("Restart game…");
        settle();
        settle();
        let restarts = "The game starts again from the beginning for everyone.";
        assert_eq!(rig.announced(restarts), 1);
        rig.app.borrow_mut().rooms.view.losing = true;
        rig.app.borrow_mut().project(&rig.ui);
        settle();
        settle();
        let losing = rig.ui.global::<RoomMessages>().get_losing();
        assert_eq!((rig.announced(&losing), rig.announced(restarts)), (1, 0));
        assert_eq!(rig.description("Back"), "");
        // The other button takes a moment before it can be used.
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(800));
        settle();
        rig.tap(Key::Tab);
        rig.tap(Key::Backtab);
        assert_eq!(rig.description("Back"), losing);
        rig.tap(Key::Return);
        // Back in the menu, its reason is said once too.
        settle();
        settle();
        assert_eq!((rig.announced(&both), rig.announced(&losing)), (1, 0));
        assert_eq!(rig.description("Resume"), "");
        // A room that stops with the focus on the button that stays says why.
        rig.tap(Key::Backtab);
        assert!(
            rig.description("End game")
                .starts_with("The other player can")
        );
        see(Phase::Interrupted, false);
        settle();
        settle();
        let stopped = "The room is closed, and the progress of your game is saved.";
        assert_eq!(rig.announced(stopped), 1);
        assert_eq!(rig.description("End game"), "");

        // Ending the game asks first. It is the same in one that stopped.
        let asks = || rig.find("End game without saving?").is_some();
        let wait = || {
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(800));
            settle();
        };
        for phase in [Phase::Paused, Phase::Interrupted] {
            // This player goes back, with either key.
            for key in [Key::Return, Key::Escape] {
                see(phase, true);
                settle();
                rig.press("End game");
                assert!(asks() && rig.find("End game").is_none());
                let end = rig.find("End game without saving").unwrap();
                assert_eq!(end.accessible_enabled(), Some(false));
                rig.tap(key);
                settle();
                assert!(!asks() && rig.find("End game").is_some());
                assert_eq!(rig.app.borrow().view.phase, phase);
            }
            // Saved meanwhile, there is nothing to ask, and the keys work.
            rig.press("End game");
            assert!(asks());
            see(phase, false);
            settle();
            assert!(!asks());
            let first = match phase {
                Phase::Paused => "Resume",
                _ => "End game",
            };
            let first = rig.find(first).unwrap();
            assert_eq!(first.accessible_enabled(), Some(true));
            see(phase, true);
            settle();
            rig.press("End game");
            wait();
            assert!(!rig.app.borrow().rooms.lose);
            rig.press("End game without saving");
            assert!(rig.app.borrow().rooms.lose);
        }
        let lost = Problem::Room(RoomProblem::NotKept);
        rig.see(Phase::Home, Pending::None, lost, None);
        let why = rig.ui.global::<RoomMessages>().get_not_kept();
        assert_eq!(rig.ui.get_screen().status, why);
        rig.finish();
    }

    #[test]
    fn closing_a_room_waits_for_a_save_or_confirmation() {
        let rig = Rig::new();
        let see = |phase, unkept| {
            let room = RoomView {
                ports: [true, false, false, false],
                unkept,
                ..RoomView::default()
            };
            rig.see(phase, Pending::None, Problem::None, Some(room));
        };
        // Use the window's decision with observations supplied by the rig.
        let close = || rig.app.borrow_mut().may_close();
        let asks = || rig.find("End game without saving?").is_some();
        see(Phase::Playing, true);
        assert!(!close());
        assert!(!close()); // A double click is not an answer.
        see(Phase::Paused, true);
        settle();
        assert!(asks() && !rig.app.borrow().rooms.lose);
        rig.tap(Key::Escape);
        assert!(!asks() && !rig.app.borrow().rooms.lose);

        // A successful retry removes the question without discarding anything.
        assert!(!close());
        see(Phase::Paused, true);
        settle();
        assert!(asks());
        see(Phase::Paused, false);
        settle();
        assert!(!asks() && close() && !rig.app.borrow().rooms.lose);

        // A later failure needs its own answer.
        see(Phase::Paused, true);
        assert!(!close());
        rig.app.borrow_mut().rooms.asked = Some(Instant::now() - 2 * SETTLED);
        assert!(close() && rig.app.borrow().rooms.lose);
        rig.finish();
    }

    #[test]
    fn a_write_that_fails_as_the_room_closes_asks_over_the_stopped_game() {
        let rig = Rig::new();
        let see = |phase, pending, unkept, refused_ends| {
            let room = RoomView {
                ports: [true, false, false, false],
                keeps: true,
                unkept,
                refused_ends,
                ..RoomView::default()
            };
            rig.see(phase, pending, Problem::None, Some(room));
            settle();
        };
        let asks = || rig.find("End game without saving?").is_some();
        see(Phase::Playing, Pending::None, false, 0);
        // The window closes, and the first write went well.
        rig.app.borrow_mut().closing = true;
        see(Phase::Playing, Pending::Returning, false, 0);
        assert!(!asks());
        see(Phase::Interrupted, Pending::None, true, 1);
        assert!(asks() && !rig.app.borrow().closing);
        rig.press("Back");
        assert!(!asks() && rig.find("Resume").is_none());
        assert!(rig.find("Copy progress…").is_some());
        let closed = "The room is closed, so the game can’t go on.";
        assert!(rig.find(closed).is_some());
        // Each refusal asks again, until it is saved.
        see(Phase::Interrupted, Pending::None, true, 2);
        assert!(asks() && !rig.app.borrow().rooms.lose);
        see(Phase::Interrupted, Pending::None, false, 2);
        assert!(!asks() && rig.find("End game").is_some());
        let saved = "The room is closed, and the progress of your game is saved.";
        assert!(rig.find(saved).is_some() && rig.find(closed).is_none());
        rig.finish();
    }

    // The Windows package runner has no Vulkan device. Keep the real
    // two-player test available there for an explicit run on a Vulkan host.
    #[cfg_attr(windows, ignore = "requires a Windows Vulkan device")]
    #[test]
    fn closing_the_window_asks_or_tells_before_progress_is_lost() {
        i_slint_backend_testing::init_no_event_loop();
        for (known, asked) in [(true, true), (true, false), (false, true)] {
            close_with_unkept_progress(known, asked, false);
        }
    }

    #[cfg_attr(windows, ignore = "requires a Windows Vulkan device")]
    #[test]
    fn ending_the_game_from_its_menu_asks_if_the_last_write_fails() {
        i_slint_backend_testing::init_no_event_loop();
        close_with_unkept_progress(false, true, true);
    }

    /// `known` if a write failed before the window closes. Otherwise the one
    /// at the end is the first. `menu` if **End game** is what tries it.
    fn close_with_unkept_progress(known: bool, asked: bool, menu: bool) {
        let (host, guest) = (Rig::open(), Rig::open());
        let game = host.root.path().join("saves.z64");
        let mut code = guest::vi_ntsc(0x10_0000);
        let top = code.len();
        code.extend(guest::count_sram(0x3000));
        // Once, or for ever, so that there always is some to write.
        let back = match known {
            true => -1,
            false => top as i32 - code.len() as i32 - 1,
        };
        code.extend([0x1000_0000 | (back as u32 & 0xffff), 0]);
        std::fs::write(&game, guest::rom(code)).unwrap();
        let until = |done: &dyn Fn() -> bool| {
            let begun = Instant::now();
            while !done() {
                assert!(begun.elapsed().as_secs() < 60, "{:?}", host.ui.get_room());
                for rig in [&host, &guest] {
                    rig.app.borrow_mut().observe(&rig.ui, false);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let choose = |rig: &Rig, plan: RoomPlan| {
            rig.press("Play with another player…");
            let desktop = &mut *rig.app.borrow_mut();
            desktop.rooms.plan = Some(plan);
            desktop.finish_room_pick(&rig.ui, Ok(Some((game.clone(), None))));
            desktop.observe(&rig.ui, false);
        };
        let profile = host.root.path().join("profile");
        let progress = RoomProgress {
            profile: profile.clone(),
            start: RoomStart::Together,
        };
        choose(
            &host,
            host_plan(
                vec![Ipv4Addr::LOCALHOST.into()],
                Seats::default(),
                None,
                Some(progress),
            ),
        );
        until(&|| {
            let room = host.ui.get_room();
            room.step != RoomStep::Hosting || !room.invitation.is_empty()
        });
        if !cfg!(windows)
            && host.app.borrow().view.problem == Problem::NoGraphicsDriver
            && std::env::var_os("CI").is_none()
        {
            eprintln!("skipped: no Vulkan device");
            host.finish();
            guest.finish();
            return;
        }
        let room = host.ui.get_room();
        assert_eq!(room.step, RoomStep::Hosting, "{}", room.note);
        let invite = room.invitation.parse().unwrap();
        // Someone else's file is not replaced.
        let digest = Sha256::digest(std::fs::read(&game).unwrap());
        let name = digest.iter().map(|byte| format!("{byte:02x}"));
        let kept = profile.join("together").join(name.collect::<String>());
        let block = || std::fs::write(kept.with_extension("sav"), "someone else's").unwrap();
        if known {
            block();
        }
        choose(&guest, RoomPlan::Join(invite));
        let close = || host.ui.window().dispatch_event(WindowEvent::CloseRequested);
        let asks = || host.ui.get_room().losing;
        if known {
            until(&|| {
                host.ui
                    .get_screen()
                    .notice
                    .contains("can’t be saved right now")
            });
            close();
        } else {
            // Both agree on some of it by then, also when they run slowly.
            until(&|| host.app.borrow().view.revision.field >= 10);
            // Also if a wait for the other player already wrote some.
            block();
            assert!(!host.ui.get_room().unkept);
            // Nothing is known yet, so it tries, and then asks.
            if menu {
                // At once. The pause that comes with the menu also writes.
                host.tap_now(Key::Escape);
                let room = host.ui.get_room();
                assert!(room.menu && !room.losing);
                host.press_now("End game");
                // On a slow machine the try can already have failed by now.
                let failed = host.app.borrow().view.room.as_ref().unwrap().refused_ends > 0;
                assert_eq!(asks(), room.unkept || failed);
            } else {
                close();
                // It looks for news first, and only then tries.
                assert!(!asks() && host.app.borrow().closing);
            }
            until(&asks);
            let still_open = host.ui.global::<crate::PlayerMessages>().get_still_open();
            assert_ne!(host.app.borrow().message, still_open);
        }
        assert!(asks() && !host.app.borrow().closing);
        until(&|| host.app.borrow().view.phase == Phase::Paused);
        assert!(asks());
        host.tap(Key::Escape);
        let room = host.ui.get_room();
        let phase = host.app.borrow().view.phase;
        assert!(!asks() && room.menu, "{phase:?} {room:?}");
        close();
        assert!(asks() && !host.app.borrow().closing);
        // Not by a double click.
        host.app.borrow_mut().rooms.asked = Some(Instant::now());
        close();
        assert!(asks() && !host.app.borrow().closing);
        let before = Instant::now() - 2 * SETTLED;
        host.app.borrow_mut().rooms.asked = Some(before);
        close();
        assert!(host.app.borrow().closing);
        // As if what failed had been agreed on only as the room closed.
        host.app.borrow_mut().rooms.lose = asked;
        until(&|| host.app.borrow().view.phase == Phase::Home);
        let why = host.ui.global::<RoomMessages>().get_not_kept();
        assert_eq!(host.ui.get_screen().status, why);
        assert_eq!(host.app.borrow().closing, asked);
        // Now it goes.
        close();
        assert!(host.app.borrow().closing);
        host.app.borrow_mut().closing = false;
        for rig in [host, guest] {
            Desktop::finish(rig.app).unwrap();
        }
    }

    #[test]
    fn the_host_adds_cheats_from_a_file() {
        let rig = Rig::new();
        // Every row is in sight, however tall the system's font is. A test
        // can't find the others.
        rig.ui
            .window()
            .set_size(slint::LogicalSize::new(700., 900.));
        settle();
        rig.press("Play with another player…");
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("codes.cht");
        std::fs::write(
            &file,
            "[Coins]\n80001000 0063\n[Lives]\n80001001 0063\n[Bad]\n2A000000 0000\n",
        )
        .unwrap();
        let pick = || {
            let list = pinch64_player::cheat_file(&file, true).unwrap();
            let desktop = &mut *rig.app.borrow_mut();
            let picked = Selection::Cheats(file.clone(), list);
            desktop.finish_room_cheats(&rig.ui, Ok(Some(picked)));
            desktop.observe(&rig.ui, false);
        };
        let chosen = || rig.app.borrow().rooms.cheats.clone();
        let steps = || (rig.ui.get_room().step, rig.ui.get_setup().page);
        use crate::SetupPage;

        // Without a window system there is no chooser. The row keeps the
        // focus, so the key that follows asks again.
        rig.press("Add cheats…");
        let note = rig.ui.global::<RoomMessages>().get_no_picker();
        assert_eq!(rig.ui.get_room().note, note);
        rig.app.borrow_mut().rooms.view.note = SharedString::default();
        rig.app.borrow_mut().observe(&rig.ui, false);
        rig.tap(Key::Return);
        assert_eq!(rig.ui.get_room().note, note);

        // The list covers the panel, and Escape goes back to it without them.
        pick();
        settle();
        assert_eq!(steps(), (RoomStep::Choose, SetupPage::Cheats));
        assert!(rig.find("Add cheats…").is_none());
        assert!(rig.find("Choose the game…").is_none());
        rig.ui.invoke_room_action(RoomAction::Back, "".into());
        rig.press("Coins · On");
        rig.tap(Key::Escape);
        assert_eq!(steps(), (RoomStep::Choose, SetupPage::Closed));
        assert_eq!(chosen(), None);
        assert!(rig.find("Add cheats…").is_some());

        // As it was left.
        pick();
        settle();
        let old = rig.ui.get_setup().key;
        rig.press("Coins · Off");
        rig.app.borrow_mut().use_room_cheats(&rig.ui, &old);
        assert_eq!(chosen(), None);
        rig.press("Use these cheats");
        assert_eq!(steps(), (RoomStep::Choose, SetupPage::Closed));
        let on = vec!["Coins".into(), "Lives".into()];
        assert_eq!(chosen(), Some((file.clone(), Some(on))));
        // They come with a game that is hosted, also a patched one.
        {
            let rooms = &rig.app.borrow().rooms;
            let patch = || Some(PathBuf::from("a.bps"));
            for patch in [None, patch()] {
                let Some(AddOn::Cheats {
                    file: it,
                    patch: with,
                    ..
                }) = rooms.add_on(true, patch.clone())
                else {
                    panic!("no cheats");
                };
                assert_eq!((it, with), (file.clone(), patch));
            }
            assert_eq!(rooms.add_on(false, None), None);
            let joined = rooms.add_on(false, patch());
            assert_eq!(joined, patch().map(AddOn::Patch));
        }
        let remove = "Remove cheats from codes.cht";
        assert!(rig.find(remove).is_some());
        // Hosting comes next, which has no chooser here either.
        rig.tap(Key::Return);
        assert!(chosen().is_some());
        assert_eq!(rig.ui.get_room().note, note);

        // The button goes on to say what it does now.
        rig.app.borrow_mut().rooms.view.note = SharedString::default();
        rig.app.borrow_mut().project(&rig.ui);
        settle();
        for _ in 0..5 {
            rig.tap(Key::Tab);
        }
        assert!(rig.description(remove).starts_with("They act for everyone"));
        rig.tap(Key::Return);
        assert_eq!(chosen(), None);
        let add = "Add cheats…";
        assert!(
            rig.description(add)
                .starts_with("For a game that you host.")
        );
        // Each press that finds no chooser is answered.
        for _ in 0..2 {
            rig.tap_now(Key::Return);
            slint::platform::update_timers_and_animations();
            assert_eq!(rig.ui.get_room().note, note);
            assert_eq!(rig.announced(&note), 0);
            settle();
            settle();
            assert_eq!(rig.announced(&note), 1);
            assert!(
                rig.description(add)
                    .starts_with("For a game that you host.")
            );
        }

        // One that can't be used says why.
        let desktop = |file| {
            let desktop = &mut *rig.app.borrow_mut();
            desktop.finish_room_cheats(&rig.ui, Ok(Some(file)));
            desktop.observe(&rig.ui, false);
        };
        desktop(Selection::Unusable(Problem::ReadCheats));
        let note = rig.ui.global::<PlayerMessages>().get_read_cheats();
        assert_eq!(rig.ui.get_room().note, note);
        // Hosting also comes next with an invitation in the field, and after
        // a try to join.
        let field = rig.find("Invitation").unwrap();
        field.set_accessible_value("half");
        settle();
        rig.press("Join a game…");
        let half = rig.ui.global::<RoomMessages>().get_not_an_invitation();
        assert_eq!(rig.ui.get_room().note, half);
        let busy = |busy| {
            rig.app.borrow_mut().picking = busy;
            rig.app.borrow_mut().observe(&rig.ui, false);
            settle();
        };
        let hosts = || {
            rig.app.borrow_mut().rooms.view.note = SharedString::default();
            rig.app.borrow_mut().observe(&rig.ui, false);
            rig.tap(Key::Return);
            // Joining would ask for a complete invitation again.
            let note = rig.ui.global::<RoomMessages>().get_no_picker();
            rig.ui.get_room().note == note && chosen().is_some()
        };
        rig.press("Add cheats…");
        pick();
        settle();
        rig.press("Use these cheats");
        assert!(hosts());
        rig.press(remove);
        rig.find("Invitation").unwrap().set_accessible_value("half");
        settle();
        rig.press("Join a game…");
        rig.press("Add cheats…");
        busy(true);
        desktop(Selection::AllCheats(file.clone()));
        busy(false);
        assert!(hosts());
        // A try to join comes back to joining, also with cheats to host with
        // and when the panel gave way to the games in an archive.
        rig.press("Join a game…");
        assert_eq!(rig.ui.get_room().note, half);
        rig.app.borrow_mut().rooms.view.step = RoomStep::Closed;
        rig.app.borrow_mut().observe(&rig.ui, false);
        settle();
        rig.app.borrow_mut().rooms.view.step = RoomStep::Choose;
        rig.app.borrow_mut().rooms.view.note = SharedString::default();
        rig.app.borrow_mut().observe(&rig.ui, false);
        settle();
        rig.tap(Key::Return);
        assert_eq!(rig.ui.get_room().note, half);
        rig.press(remove);

        // Its advice fits this panel.
        for (problem, note) in [
            (Problem::Room(RoomProblem::NoCheats), "add them again"),
            (Problem::Room(RoomProblem::Terms), "too many cheat codes"),
        ] {
            rig.app.borrow_mut().rooms.view.step = RoomStep::Hosting;
            rig.see(Phase::Home, Pending::None, problem, None);
            assert!(rig.ui.get_room().note.contains(note), "{problem:?}");
        }
        rig.see(Phase::Home, Pending::None, Problem::None, None);
        // Without names there is nothing to choose. Leaving forgets them.
        desktop(Selection::AllCheats(file.clone()));
        assert_eq!(chosen(), Some((file.clone(), None)));
        rig.tap(Key::Escape);
        assert_eq!((steps().0, chosen()), (RoomStep::Closed, None));

        // The same page from Game setup still leads to its own next step.
        rig.press("Game setup…");
        assert!(!rig.ui.get_setup().room);
        rig.tap(Key::Escape);
        rig.finish();
    }

    #[cfg(target_os = "linux")]
    struct Pair<'a>(&'a Rig, &'a Rig);

    #[cfg(target_os = "linux")]
    impl Pair<'_> {
        /// Let both players go on until this is so.
        #[track_caller]
        fn until(&self, done: &dyn Fn() -> bool) {
            let begun = Instant::now();
            while !done() {
                assert!(
                    begun.elapsed().as_secs() < 60,
                    "{:?} {:?}",
                    self.0.ui.get_room(),
                    self.1.ui.get_room()
                );
                for rig in [self.0, self.1] {
                    rig.app.borrow_mut().observe(&rig.ui, false);
                }
                // Elements that the change makes again exist only from here on.
                i_slint_backend_testing::mock_elapsed_time(Duration::ZERO);
                std::thread::sleep(Duration::from_millis(5));
            }
            settle();
        }
    }

    /// Two whole players with a renderer. CI has a Vulkan device on Linux.
    #[cfg(target_os = "linux")]
    #[test]
    fn two_players_meet_play_and_part() {
        let game = |name: &str| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../pinch64-headless/tests/fixtures")
                .join(name)
        };
        let scene = game("libdragon-rdp-scene/rdpscene.z64");
        let other = game("libdragon-overlay/overlay.z64");
        let (host, guest) = (Rig::new(), Rig::open());
        let pair = Pair(&host, &guest);
        // The chooser that both actions open needs a window system.
        let choose = |rig: &Rig, plan: RoomPlan, game: Option<PathBuf>| {
            let desktop = &mut *rig.app.borrow_mut();
            desktop.rooms.plan = Some(plan);
            desktop.finish_room_pick(&rig.ui, Ok(game.map(|game| (game, None))));
            assert!(desktop.rooms.plan.is_none());
            desktop.observe(&rig.ui, false);
        };
        let step = |rig: &Rig| rig.ui.get_room().step;
        let offer = |game| {
            choose(
                &host,
                host_plan(
                    vec![Ipv4Addr::LOCALHOST.into(); 2],
                    Seats {
                        there: 1,
                        ..Seats::default()
                    },
                    None,
                    None,
                ),
                game,
            );
        };
        let invited =
            || step(&host) != RoomStep::Hosting || !host.ui.get_room().invitation.is_empty();

        // Loopback is too quick to show it.
        assert!(matches!(
            host_plan(
                vec![Ipv4Addr::LOCALHOST.into()],
                Seats::default(),
                None,
                None
            ),
            RoomPlan::Host {
                fit_delay: true,
                ..
            }
        ));
        host.press("Play with another player…");
        offer(None);
        assert_eq!(step(&host), RoomStep::Choose);
        // A patch comes along, here one that is none.
        {
            let desktop = &mut *host.app.borrow_mut();
            desktop.rooms.plan = Some(host_plan(
                vec![Ipv4Addr::LOCALHOST.into()],
                Seats::default(),
                None,
                None,
            ));
            let game = (scene.clone(), Some(scene.clone()));
            desktop.finish_room_pick(&host.ui, Ok(Some(game)));
            desktop.observe(&host.ui, false);
        }
        assert!(host.ui.get_game_name().contains(" with "));
        pair.until(&|| step(&host) == RoomStep::Choose);
        let note = host.ui.global::<PlayerMessages>().get_read_patch();
        assert_eq!(host.ui.get_room().note, note);
        // Cheats come along too. The guest names none.
        let codes = host.root.path().join("codes.txt");
        std::fs::write(&codes, "802FFFF0 0001").unwrap();
        host.app.borrow_mut().rooms.use_cheats(Some((codes, None)));
        offer(Some(scene.clone()));
        pair.until(&invited);
        if host.app.borrow().view.problem == Problem::NoGraphicsDriver
            && std::env::var_os("CI").is_none()
        {
            eprintln!("skipped: no Vulkan device");
            host.finish();
            guest.finish();
            return;
        }
        assert_eq!(step(&host), RoomStep::Hosting);
        // Giving up withdraws the invitation.
        host.press("Cancel");
        pair.until(&|| step(&host) == RoomStep::Choose);
        assert_eq!(host.ui.get_room().invitation, "");

        offer(Some(scene.clone()));
        pair.until(&invited);
        let invitation = host.ui.get_room().invitation;
        guest.press("Play with another player…");
        let join = |game| {
            choose(
                &guest,
                RoomPlan::Join(invitation.parse().unwrap()),
                Some(game),
            )
        };
        join(other);
        assert_eq!(step(&guest), RoomStep::Joining);
        pair.until(&|| step(&guest) == RoomStep::Choose && !host.ui.get_room().note.is_empty());
        assert!(guest.ui.get_room().note.contains("same game file"));
        assert!(host.ui.get_room().note.contains("a different game file"));
        assert_eq!(host.ui.get_room().invitation, invitation);

        // Now without the invitation. Both see the same code, and the host's
        // player answers.
        let at = invitation.parse::<pinch64_player::Invite>().unwrap();
        let knock = || {
            choose(
                &guest,
                RoomPlan::Knock(at.addresses[0]),
                Some(scene.clone()),
            )
        };
        let answer = |label: &str| {
            pair.until(&|| {
                !host.ui.get_room().code.is_empty() && !guest.ui.get_room().code.is_empty()
            });
            // An answer to an earlier code does nothing.
            for action in [RoomAction::LetIn, RoomAction::TurnAway] {
                host.ui.invoke_room_action(action, "000 000".into());
            }
            let begun = Instant::now();
            pair.until(&|| begun.elapsed() > Duration::from_millis(200));
            assert!(!host.ui.get_room().code.is_empty() && !host.ui.get_room().admitted);
            assert_eq!(host.ui.get_room().code, guest.ui.get_room().code);
            assert!(host.find("Someone nearby wants to join").is_some());
            for _ in 0..3 {
                settle();
            }
            let shown_code = guest.ui.get_room().code;
            host.press(label);
            shown_code
        };
        knock();
        answer("Turn them away");
        pair.until(&|| step(&guest) == RoomStep::Choose && host.ui.get_room().code.is_empty());
        assert!(guest.ui.get_room().note.contains("didn’t let you in"));
        assert_eq!(guest.ui.get_room().code, "");
        assert_eq!(step(&host), RoomStep::Hosting);
        knock();
        let shown_code = answer("Let them in");
        let playing = |rig: &Rig| rig.app.borrow().view.phase == Phase::Playing;
        pair.until(&|| playing(&host) && playing(&guest));
        for rig in [&host, &guest] {
            assert!(rig.ui.get_room().playing);
            assert_eq!(step(rig), RoomStep::Closed);
        }
        for (rig, players) in [
            (&host, "You are player 1."),
            (&guest, "On this computer, you are players 2 and 3."),
        ] {
            let told = format!("{players} Cheats are on for everyone.");
            let said = rig.ui.get_screen().told;
            assert!(said.starts_with(&told), "{said}");
            assert_eq!(rig.ui.get_room().players, told);
        }
        let own = "On this computer, you are players 2 and 3. Cheats are on for everyone.";
        assert_eq!(guest.ui.get_room().players, own);
        let told = |rig: &Rig| {
            let told = rig.ui.get_screen().told;
            told.contains("You joined with the code") && told.starts_with(own)
        };
        assert!(told(&guest) && !told(&host));
        assert_eq!(
            host.ui.get_screen().brief_notice,
            "Local player 1. Cheats\u{a0}on."
        );
        // It comes back after another notice, and the menu has it too.
        let shown = |rig: &Rig| rig.ui.get_screen().notice.contains("You joined with");
        assert!(shown(&guest) && !shown(&host));
        assert!(guest.ui.get_screen().notice.starts_with(own));
        // Compare what a guest can see over a small game against the
        // code they already read on the way in.
        let brief = guest.ui.get_screen().brief_notice;
        assert_eq!(
            brief,
            format!("{shown_code} · End unless codes match.\nLocal players 2, 3. Cheats\u{a0}on.")
        );
        let quick = Intent::QuickSave;
        guest.app.borrow_mut().room_request(&guest.ui, quick);
        pair.until(&|| !shown(&guest));
        assert_eq!(guest.ui.get_screen().brief_notice, "Unavailable in rooms.");
        pair.until(&|| shown(&guest));
        assert_eq!(guest.ui.get_screen().brief_notice, brief);
        let joined = guest.ui.get_room().joined;
        assert!(joined.contains("You joined with"));
        assert_eq!(host.ui.get_room().joined, "");

        // A Back shortcut must reach the same refusal as the keyboard.
        crate::app::menu::navigate(
            &host.ui,
            Phase::Playing,
            Pending::None,
            vec![pinch64_player::MenuCommand::FrameAdvance],
        );
        assert_eq!(host.ui.get_screen().brief_notice, "Unavailable in rooms.");
        assert!(host.app.borrow().view.hold.is_none());

        // Either player pauses and resumes the game for both.
        let paused = |rig: &Rig| rig.app.borrow().view.phase == Phase::Paused;
        for (asks, resumes) in [(&host, &guest), (&guest, &host), (&host, &host)] {
            asks.app.borrow_mut().request(&asks.ui, Intent::Pause);
            assert!(asks.ui.get_room().menu);
            pair.until(&|| paused(&host) && paused(&guest));
            for rig in [&host, &guest] {
                assert!(rig.ui.get_room().menu && !rig.ui.get_game_focused());
                assert_eq!(rig.ui.get_room().theirs, !std::ptr::eq(rig, asks));
            }
            settle();
            assert!(guest.find(&joined).is_some() && !shown(&guest));
            resumes.press("Resume");
            pair.until(&|| playing(&host) && playing(&guest));
            for rig in [&host, &guest] {
                assert!(!rig.ui.get_room().menu && rig.ui.get_game_focused());
            }
        }
        // Gamepads can move from here, until either player goes on.
        guest.app.borrow_mut().request(&guest.ui, Intent::Pause);
        pair.until(&|| paused(&host) && paused(&guest));
        for closes in ["Close", "Resume"] {
            guest.press("Gamepads…");
            assert!(guest.ui.get_gamepads().showing);
            settle();
            assert!(guest.find("Restart game…").is_none());
            // Controls are a matter of the profile.
            guest.press("Controller 2 on this computer");
            let gamepads = guest.ui.get_gamepads();
            assert!(gamepads.status == crate::GamepadStatus::NotTogether);
            assert!(gamepads.page == crate::GamepadPage::Assignments);
            let presses = if closes == "Close" { &guest } else { &host };
            presses.press(closes);
            assert!(!guest.ui.get_gamepads().showing || closes == "Resume");
            if closes == "Close" {
                // Back where it was opened.
                settle();
                assert!(paused(&guest) && guest.ui.get_room().menu);
                guest.tap(Key::Return);
                assert!(guest.ui.get_gamepads().showing);
                guest.tap(Key::Escape);
                settle();
            }
        }
        pair.until(&|| playing(&host) && playing(&guest));
        assert!(!guest.ui.get_gamepads().showing && !guest.ui.get_room().menu);
        assert!(guest.ui.get_game_focused());

        // So can the picture change, for one player alone.
        host.app.borrow_mut().request(&host.ui, Intent::Pause);
        pair.until(&|| paused(&host) && paused(&guest));
        guest.press("Picture…");
        let page = |rig: &Rig| rig.find("Back to pause menu").is_some();
        assert!(page(&guest) && !page(&host));
        assert!(guest.find("Restart game…").is_none());
        assert!(guest.find("Game resolution · Original").is_none());
        let labels = i_slint_backend_testing::ElementQuery::from_root(&guest.ui)
            .match_descendants()
            .find_all()
            .into_iter()
            .filter_map(|row| row.accessible_label())
            .collect::<Vec<_>>();
        assert!(
            labels
                .iter()
                .any(|name| name.starts_with("Soften flashing"))
        );
        assert!(!labels.iter().any(|name| name.starts_with("Wider 3D view")));
        assert!(!labels.iter().any(|name| name.starts_with("Keep scores")));
        // The first row has the focus, and keeps it.
        guest.tap(Key::Return);
        pair.until(&|| guest.find("Picture settings · This game").is_some());
        guest.tap(Key::Return);
        pair.until(&|| guest.find("Picture settings · Every game").is_some());
        for (row, next) in [
            ("Picture size · Fit", "Picture size · Whole multiple"),
            ("Crop edges · Off", "Crop edges · 2%"),
            ("Picture scaling · Smooth", "Picture scaling · Sharp"),
            ("Television lines · Off", "Television lines · Light"),
            ("Soften flashing · Off", "Soften flashing · On"),
        ] {
            guest.press(row);
            pair.until(&|| guest.find(next).is_some());
        }
        assert!(host.app.borrow().view.display == pinch64_player::DisplaySettings::default());
        // The keys that act elsewhere don't here.
        for intent in [Intent::PictureResolution, Intent::Speed] {
            guest.app.borrow_mut().request(&guest.ui, intent);
        }
        assert!(paused(&guest) && page(&guest));
        // Back to its row, and from there to the page again.
        guest.tap(Key::Escape);
        assert!(paused(&guest) && guest.ui.get_room().menu && !page(&guest));
        guest.tap(Key::Return);
        assert!(page(&guest));
        // One that can't be saved leaves the page, and says so until the game
        // goes on.
        let profile = guest.root.path().join("profile");
        let ours = guest.app.borrow().view.display;
        let theirs = ours.next_crop();
        theirs.save(&profile, ours).unwrap();
        guest.press("Picture size · Whole multiple");
        let failed = guest.ui.global::<PlayerMessages>().get_display_not_saved();
        pair.until(&|| guest.find(&failed).is_some());
        assert!(!page(&guest) && guest.ui.get_room().menu);
        host.press("Resume");
        pair.until(&|| playing(&host) && playing(&guest));
        host.app.borrow_mut().request(&host.ui, Intent::Pause);
        pair.until(&|| paused(&host) && paused(&guest));
        let theirs_now = "The other player paused the game. Anyone can resume it.";
        assert!(guest.find(theirs_now).is_some() && guest.find(&failed).is_none());
        ours.save(&profile, theirs).unwrap();
        // The text size is this computer's own too, and the menu stays.
        guest
            .ui
            .window()
            .set_size(slint::LogicalSize::new(420., 400.));
        settle();
        let position = slint::LogicalPosition::new(210., 300.);
        let shown = |label: &str| {
            guest
                .find(label)
                .is_some_and(|row| row.absolute_position().y + row.size().height <= 400.)
        };
        for _ in 0..50 {
            if shown("Text size · 100%") {
                break;
            }
            guest
                .ui
                .window()
                .dispatch_event(WindowEvent::PointerScrolled {
                    position,
                    delta_x: 0.,
                    delta_y: -40.,
                });
            settle();
        }
        let row = guest.find("Text size · 100%").unwrap();
        let (corner, size) = (row.absolute_position(), row.size());
        let position =
            slint::LogicalPosition::new(corner.x + size.width / 2., corner.y + size.height / 2.);
        let button = PointerEventButton::Left;
        for event in [
            WindowEvent::PointerMoved { position },
            WindowEvent::PointerPressed { position, button },
            WindowEvent::PointerReleased { position, button },
        ] {
            guest.ui.window().dispatch_event(event);
        }
        // It stays in view, and has the focus.
        pair.until(&|| guest.find("Text size · 125%").is_some());
        assert_eq!(guest.ui.get_text_size(), 15.);
        assert_eq!(host.ui.get_text_size(), 0.);
        settle();
        guest.tap(Key::Return);
        pair.until(&|| guest.find("Text size · 150%").is_some());
        assert!(paused(&guest) && guest.ui.get_room().menu);
        // One that can't be saved is said at the top, every time.
        let ours = guest.app.borrow().player.text_size();
        ours.next().save(&profile, ours).unwrap();
        let failed = guest.ui.global::<PlayerMessages>().get_speed_not_saved();
        for _ in 0..2 {
            guest
                .ui
                .invoke_room_action(RoomAction::TextSize, SharedString::default());
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(1));
            assert_eq!(guest.announced(&failed), 0);
            // It comes back sooner than a message takes to be announced.
            let begun = std::time::Instant::now();
            while guest.ui.get_screen().status != failed {
                assert!(begun.elapsed().as_secs() < 60);
                guest.app.borrow_mut().observe(&guest.ui, false);
                std::thread::sleep(Duration::from_millis(5));
            }
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(1));
            assert_eq!(guest.announced(&failed), 0);
            settle();
            assert!(guest.find("Paused").is_some());
            assert_eq!(guest.announced(&failed), 1);
        }
        ours.save(&profile, ours.next()).unwrap();
        guest
            .ui
            .window()
            .set_size(slint::LogicalSize::new(700., 720.));
        settle();
        guest.press("Picture…");
        host.press("Resume");
        pair.until(&|| playing(&host) && playing(&guest));
        assert!(!page(&guest) && !guest.ui.get_room().menu && guest.ui.get_game_focused());
        assert!(guest.ui.get_screen().soften_flashing);
        assert!(!host.ui.get_screen().soften_flashing);

        guest.app.borrow_mut().request(&guest.ui, Intent::Pause);
        pair.until(&|| paused(&host) && paused(&guest));
        guest.press("Restart game…");
        settle();
        assert!(paused(&host) && paused(&guest));
        for _ in 0..3 {
            settle();
        }
        guest.press("Restart game");
        let restarts = |rig: &Rig| rig.app.borrow().rooms.restarts;
        pair.until(&|| {
            playing(&host) && playing(&guest) && restarts(&host) + restarts(&guest) == 2
        });
        let told = |rig: &Rig| rig.ui.get_screen().notice.contains("restarted the game");
        pair.until(&|| told(&host));
        assert!(!told(&guest));
        // Both draw again.
        pair.until(&|| {
            [&host, &guest]
                .iter()
                .all(|rig| rig.app.borrow().view.picture == pinch64_player::Picture::Shown)
        });

        host.app.borrow_mut().request(&host.ui, Intent::Pause);
        pair.until(&|| paused(&host) && paused(&guest));
        host.press("End game");
        pair.until(&|| guest.ui.get_room().departed && !host.ui.get_room().playing);
        // The game stays paused for the one who is left.
        assert!(paused(&guest) && guest.ui.get_room().menu);
        let gone = "The other player is gone. You can keep playing without them.";
        assert!(guest.find(gone).is_some());
        assert!(guest.find(&joined).is_none() && guest.ui.get_room().joined.is_empty());
        guest.press("Resume");
        pair.until(&|| playing(&guest));
        guest.app.borrow_mut().request(&guest.ui, Intent::Pause);
        pair.until(&|| paused(&guest));
        guest.press("End game");
        pair.until(&|| !guest.ui.get_room().playing);

        // Another room, over a link that is cut.
        host.press("Play with another player…");
        offer(Some(scene.clone()));
        pair.until(&invited);
        let mut invite: pinch64_player::Invite = host.ui.get_room().invitation.parse().unwrap();
        let (way, cut) = switched(invite.addresses[0]);
        invite.addresses = vec![way];
        guest.press("Play with another player…");
        choose(&guest, RoomPlan::Join(invite), Some(scene.clone()));
        pair.until(&|| playing(&host) && playing(&guest));
        let away = |rig: &Rig| rig.ui.get_room().away && rig.ui.get_room().menu;
        cut.store(true, Ordering::Relaxed);
        pair.until(&|| away(&host) && away(&guest));
        for rig in [&host, &guest] {
            assert!(!rig.ui.get_game_focused());
            assert!(rig.find("Connection lost").is_some());
        }
        cut.store(false, Ordering::Relaxed);
        pair.until(&|| !host.ui.get_room().away && !guest.ui.get_room().away);
        for rig in [&host, &guest] {
            assert!(playing(rig));
            assert!(!rig.ui.get_room().menu);
            assert!(rig.ui.get_game_focused());
        }
        // Going on alone also ends a pause.
        host.app.borrow_mut().request(&host.ui, Intent::Pause);
        pair.until(&|| paused(&host) && paused(&guest));
        guest.press("Gamepads…");
        cut.store(true, Ordering::Relaxed);
        pair.until(&|| away(&host) && away(&guest));
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(800));
        settle();
        host.press("Play on without them");
        pair.until(&|| playing(&host) && host.ui.get_room().departed);
        assert!(!host.ui.get_room().menu && host.ui.get_game_focused());
        assert!(paused(&guest) && !guest.ui.get_room().departed);
        // The panel over the menu closes first, and then the keys work there.
        assert!(guest.ui.get_gamepads().showing);
        guest.tap(Key::Escape);
        settle();
        assert!(!guest.ui.get_gamepads().showing);
        assert!(guest.find("Connection lost").is_some());
        guest.tap(Key::Return);
        pair.until(&|| playing(&guest));
        assert!(guest.ui.get_room().away && !guest.ui.get_room().menu);
        for rig in [&host, &guest] {
            // One that waits cannot pause, but the menu opens.
            rig.app.borrow_mut().request(&rig.ui, Intent::Pause);
            pair.until(&|| paused(rig) || away(rig));
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(800));
            settle();
            rig.press("End game");
            pair.until(&|| !rig.ui.get_room().playing);
        }
        for (rig, chose) in [(host, false), (guest, true)] {
            assert!(!rig.ui.get_room().menu);
            Desktop::finish(rig.app).unwrap();
            // No save, state or recent game, and no setting but these.
            let kept = std::fs::read_dir(rig.root.path().join("profile"));
            let kept: Vec<_> = kept.map_or(Vec::new(), |kept| {
                let name = |file: std::io::Result<std::fs::DirEntry>| file.unwrap().file_name();
                kept.map(name).collect()
            });
            assert_eq!(!kept.is_empty(), chose);
            let setting = |name: &std::ffi::OsString| {
                let name = name.to_string_lossy();
                name.contains("display") || name.contains("text")
            };
            assert!(kept.iter().all(setting), "{kept:?}");
        }
    }
}
