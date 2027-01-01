// SPDX-License-Identifier: GPL-3.0-or-later

//! A game played with others through [`pinch64_room`], on the worker
//! thread in place of an ordinary session. All machines start alike and get
//! the same controllers for every request, so nothing here may depend on the
//! profile, the time of day or what this player does outside the game. Only a
//! copy of the host's progress can come in, for all. How a player's gamepad
//! maps to its controllers and how its window draws the picture are kept in
//! its profile, outside the machines.

use std::net::{IpAddr, SocketAddr};

use pinch64_host::movie::{Cartridge, Render};
use pinch64_host::script::{Pak, Start as Boot};
use pinch64_host::session::{Contract, ContractParts, Timeline, host_build, renderer_build};
use pinch64_host::{Accessory, PakActivity};
use pinch64_room::{
    Arrival, Asked, Code, Door, Error, Guest, Host, Invite, KNOCKS, Offer, Reason, Room, Saves,
};

use super::reserve::Reserve;
use super::tempo::{Other, Slow, Tempo};
use super::*;
use crate::progress::together::{self, Together};

/// How long a guest tries to reach its host.
const JOIN_WAIT: Duration = Duration::from_secs(10);
/// How often a wait looks for a request to stop.
const LOOK: Duration = Duration::from_millis(50);
/// How often a paused player looks whether the other one goes on, which
/// that one then waits for.
const PAUSED_LOOK: Duration = Duration::from_millis(5);
/// How often a paused player tries again to write what it could not.
const RETRY: Duration = Duration::from_secs(2);
/// A wait for the other player that is worth telling this one.
const NOTICED_WAIT: Duration = Duration::from_millis(250);

/// Who plays a controller port in a room.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RoomSeat {
    #[default]
    Empty,
    Host,
    /// The guest who comes as the first, second or third, counted from 1.
    Guest(usize),
}

/// This player's side of a room. Each player's own controllers, from the
/// first on, play that player's ports in order.
pub enum RoomPlan {
    Host {
        /// The addresses of this computer that a guest may reach: see
        /// [`own_addresses`](pinch64_room::own_addresses).
        addresses: Vec<IpAddr>,
        /// The room opens once every guest named here has joined.
        ports: [RoomSeat; gamepad::PORTS],
        /// Everybody's controllers apply this many requests late, at most
        /// [`MAX_DELAY`](pinch64_room::MAX_DELAY).
        delay: u32,
        /// Measure the link to the guest, and take a longer delay than that
        /// if it needs one.
        fit_delay: bool,
        /// Tell the local network about the room, and ask about whoever
        /// wants to join from there.
        nearby: bool,
        /// Let a guest on another network in too.
        internet: Option<RoomInternet>,
        /// Without it, the game starts from the beginning and its progress
        /// is lost.
        progress: Option<RoomProgress>,
    },
    Join(Invite),
    /// Ask the host at this address to let this player in. Only ever on this
    /// player's word: see [`Guest::knock_unless`].
    Knock(SocketAddr),
}

/// How a guest on another network comes in: the host's router sends what comes
/// to `outside` on to `port` of this computer. The player sets that up there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomInternet {
    pub port: u16,
    pub outside: SocketAddr,
}

/// What a host's game starts from, and the profile that keeps its progress,
/// apart from that of play alone. The guest gets a copy of what it starts
/// from once both players agree on everything else, and keeps nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomProgress {
    pub profile: PathBuf,
    pub start: RoomStart,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RoomStart {
    /// The progress of the last room with this game, or the beginning if
    /// there is none.
    #[default]
    Together,
    /// The cartridge save of ordinary play alone. What the game saves then
    /// replaces the progress of the last room.
    Save,
    /// The beginning. What the game saves replaces that progress too.
    Beginning,
}

/// Why no room was opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomProblem {
    /// This computer refused the addresses or the connection.
    Setup,
    /// This computer can't use the port that the player chose.
    Port,
    /// So many cheat codes make no room, or these ports or this delay.
    Terms,
    /// None of the cheats to host with is in their file any more.
    NoCheats,
    /// The game has no cartridge save to start from.
    NoSave,
    /// The progress of the last room with this game can't be read.
    Kept,
    /// After the game: some of its progress could not be written.
    NotKept,
    /// Nothing answered at the invitation's addresses.
    NoAnswer,
    /// The invitation is not for a room that is open there now.
    Closed,
    /// The host runs another version of Pinch64.
    OtherVersion,
    /// The host is taking nobody else right now.
    Busy,
    /// The host's player did not let this one in, or takes nobody without an
    /// invitation any more.
    TurnedAway,
    /// The players have different games, patches or Pinch64 builds, or the
    /// guest can't use the host's cheats. The error log names every
    /// difference.
    Differs,
    /// The other player went away, or took too long.
    Gone,
    /// In play: the two machines are no longer the same, so the game stopped
    /// for both players.
    Parted,
}

impl From<&Error> for RoomProblem {
    fn from(error: &Error) -> Self {
        match error {
            Error::Terms(_) => Self::Terms,
            Error::Setup(_) => Self::Setup,
            Error::Port(_) => Self::Port,
            Error::NoAnswer => Self::NoAnswer,
            Error::OtherHost | Error::NotInvited => Self::Closed,
            Error::TurnedAway => Self::TurnedAway,
            Error::OtherVersion => Self::OtherVersion,
            Error::Busy => Self::Busy,
            Error::Differs(_) => Self::Differs,
            Error::TooLate | Error::Gone(_) => Self::Gone,
        }
    }
}

fn problem(error: &Error) -> Problem {
    report_error!("room: {error}");
    Problem::Room(error.into())
}

/// A guest without an invitation, as both players see it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Knock {
    /// The same on both screens, unless somebody is between them.
    pub code: Code,
    /// The host's player let the guest in.
    pub admitted: bool,
}

/// A copy of a game's progress, see [`Action::CopyTogether`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomCopy {
    Copying,
    /// It is in the new folder `Pinch64-together-N` with this number.
    Copied(u32),
    Failed,
}

/// A room as this player sees it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoomView {
    /// The host's invitation, until a guest has joined.
    pub invite: Option<Invite>,
    /// Players on the host's network can find the room.
    pub nearby: bool,
    /// Who waits for the host's player at the door, which is this player
    /// itself at a guest. In play, how the guest got in.
    pub knock: Option<Knock>,
    /// Why the last guest who tried did not get in. The host still waits.
    pub refused: Option<RoomProblem>,
    /// This player's ports.
    pub ports: [bool; gamepad::PORTS],
    /// This player hosts.
    pub hosts: bool,
    /// How many guests the room is for. A guest knows it with the host's terms.
    pub guests: usize,
    /// How many of them have their place, while the host waits. At a guest, 1
    /// once it has its own, and only others can still be missing.
    pub seated: usize,
    /// How many requests late everybody's controllers apply. While the
    /// host waits, the least it can be.
    pub delay: u32,
    /// The game stands still until the others' controllers arrive.
    pub waiting: bool,
    /// What it waits for is another player's computer, which has all it
    /// needs. Otherwise nothing says yet whether that or the link is late. A
    /// guest never knows it in a room with other guests.
    pub behind: bool,
    /// About how many milliseconds a message takes to the other player and
    /// back, once known. At a host, to the one that takes longest.
    pub round_trip: Option<u32>,
    /// The game did not keep its speed lately.
    pub slow: Option<Slow>,
    /// A link of this player's is cut. The game stands still, and goes
    /// on when the link is back or this player goes on without the other one.
    pub away: bool,
    /// The ports of the players whose link is cut. At a guest these can be
    /// others', while its own link is not.
    pub away_ports: [bool; gamepad::PORTS],
    /// At the host, the ports of the players whose link is there while the game
    /// has stood still for them for some seconds. It goes on when they
    /// answer or this player goes on without them.
    pub silent_ports: [bool; gamepad::PORTS],
    /// The ports of the players who are gone. Their controllers rest.
    pub gone_ports: [bool; gamepad::PORTS],
    /// The host's cheats act in the game, for both players. Known once a
    /// guest has the host's terms.
    pub cheats: bool,
    /// The game starts from progress that the host has. Known as early.
    pub save: bool,
    /// In play at the host: progress can't be written. It is tried again.
    pub unkept: bool,
    /// In play: this player's computer keeps the game's progress.
    pub keeps: bool,
    /// The last copy of it that this player asked for.
    pub copy: Option<RoomCopy>,
    /// Nobody else is left. The game goes on.
    pub departed: Option<Reason>,
    /// Who paused the game, while it is paused. Either player can resume it.
    pub paused: Option<Asked>,
    /// How many pauses are over. One can be before this player got to it.
    pub pauses: u32,
    /// How many times the game started again, and who asked the last time.
    pub restarts: u32,
    pub restarted: Option<Asked>,
    /// How many restarts did not come, because the game was writing to its
    /// Controller Pak.
    pub refused_restarts: u32,
    /// How many times this player's end of the game did not come, because
    /// progress can't be written. The game pauses instead, or stays stopped if
    /// the room is closed by then.
    pub refused_ends: u32,
}

pub(super) struct Request {
    pub(super) plan: RoomPlan,
    /// For this player's console, gamepad buttons and picture settings.
    pub(super) profile: PathBuf,
    /// Always, except in tests on computers without Vulkan.
    pub(super) rendered: bool,
}

/// The machine this player brings to a room.
struct Machine {
    session: CartridgeSession,
    engine: EngineChoice,
    cartridge: Cartridge,
    /// The SHA-256 of the patch that made the game.
    patch: Option<[u8; 32]>,
    /// The SHA-256 of the cartridge save and of the Controller Pak in
    /// controller 1 that it starts with, in hex.
    starts: [Option<String>; 2],
    /// Where the host keeps the game's progress on each of the two.
    together: [Option<Together>; 2],
    hardware: LaunchHardware,
    rendered: bool,
}

/// What the game keeps on its cartridge and on the Controller Pak in
/// controller 1.
fn media(session: &CartridgeSession) -> [Option<&[u8]>; 2] {
    [session.save(), session.controller_pak().map(|pak| &pak[..])]
}

/// Name them as the contract does.
fn named(saves: &Saves) -> [Option<String>; 2] {
    let pak = saves.pak.as_ref().map(|pak| &pak[..]);
    [saves.cartridge.as_deref(), pak].map(|bytes| bytes.map(pinch64_host::sha256_hex))
}

/// Whether there is progress in them. A Controller Pak as it was made, which
/// its serial number tells, has none.
fn progressed(saves: &Saves) -> bool {
    let used = |pak: &pinch64_host::ControllerPak| {
        let serial = pak[0x28..0x30].try_into().expect("8 bytes");
        *pak != pinch64_host::new_controller_pak(u64::from_be_bytes(serial))
    };
    saves.cartridge.is_some() || saves.pak.as_ref().is_some_and(used)
}

impl Machine {
    /// The saves it starts with, before the first request.
    fn saves(&self) -> Saves {
        let [save, _] = &self.starts;
        Saves {
            cartridge: save.as_ref().and(self.session.save()).map(Box::from),
            pak: self.session.controller_pak().copied().map(Box::new),
        }
    }

    /// Take over what a host's terms bring to the game. Whatever is not
    /// usable here leaves the contract different from the host's.
    fn take_terms(&mut self, terms: &Contract) {
        self.take_cheats(&terms.cheats());
        self.starts = [terms.save(), terms.pak()].map(|name| name.map(String::from));
    }

    /// Only codes count here. A cheat file can hold far more, and take long to
    /// read.
    fn take_cheats(&mut self, codes: &str) {
        let rdram = if self.hardware.expansion_pak { 8 } else { 4 } << 20;
        let cheats = Cheats::parse_entry(codes, rdram)
            .inspect_err(|error| report_error!("room: the host's cheats: {error}"));
        self.session.set_cheats(cheats.ok());
    }

    fn boot(
        (image, patch): (CartridgeImage, Option<[u8; 32]>),
        cheats: Option<&AddOn>,
        progress: Option<&RoomProgress>,
        rendered: bool,
    ) -> Result<Self, Problem> {
        let cartridge = Cartridge::of(&image);
        let hardware = LaunchHardware::for_play(&image, None, false).hardware;
        let cheats = match cheats {
            Some(AddOn::Cheats { file, on, .. }) => {
                let read = read_cheats(file, on.as_deref(), &image, hardware);
                let read = read.map_err(|problem| match problem {
                    // The usual advice leads to play alone.
                    Problem::NoCheats => Problem::Room(RoomProblem::NoCheats),
                    problem => problem,
                })?;
                Some(read.1)
            }
            _ => None,
        };
        let [save, pak] = match progress {
            Some(progress) => together::open(progress, &image, cheats.is_some())?,
            None => [None, None],
        };
        let (kept_save, save) = save.unzip();
        let (kept_pak, card) = pak.unzip();
        let card = match card {
            None => None,
            Some(Some(kept)) => Some(kept.try_into().expect("a checked length")),
            Some(None) => {
                let serial = crate::new_serial().map_err(|_| Problem::Boot)?;
                Some(pinch64_host::new_controller_pak(serial))
            }
        };
        let saves = Saves {
            cartridge: save.flatten(),
            pak: card,
        };
        let starts = named(&saves);
        let mut session = CartridgeSession::boot_image_to_play(
            image,
            saves.cartridge,
            hardware,
            saves.pak.map(Accessory::ControllerPak),
        )
        .map_err(|error| {
            report_error!("open game: {error}");
            Problem::Boot
        })?;
        let engine = EngineChoice::at_launch();
        session.set_engine(engine.engine());
        session.set_cheats(cheats);
        let mut together = [kept_save, kept_pak];
        for (together, bytes) in together.iter_mut().zip(media(&session)) {
            if let Some((together, bytes)) = together.as_mut().zip(bytes) {
                together.begin(bytes);
            }
        }
        if rendered {
            // Both players name this scale in the contract.
            let renderer =
                Renderer::scaled(RdpDevice::Own, hardware.expansion_pak, RenderScale::Native)
                    .map_err(|error| {
                        report_error!("start renderer: {error}");
                        match error {
                            RdpError::LoaderUnavailable | RdpError::NoDevice => {
                                Problem::NoGraphicsDriver
                            }
                            _ => Problem::Renderer,
                        }
                    })?;
            // As in a game alone, the guest runs on while a picture is drawn.
            session.set_pending_pictures(true);
            session.prepare_pipelines();
            if !session.attach_renderer(renderer) {
                return Err(Problem::Renderer);
            }
        }
        Ok(Self {
            session,
            engine,
            cartridge,
            patch,
            starts,
            together,
            hardware,
            rendered,
        })
    }

    fn contract(&self, connected: [bool; gamepad::PORTS], delay: u32) -> Contract {
        let hex = |digest: [u8; 32]| digest.map(|byte| format!("{byte:02x}")).concat();
        let start = Boot::Boot {
            console: self.hardware.console,
            expansion_pak: self.hardware.expansion_pak,
            eeprom_mode: self.hardware.eeprom_mode,
            save: self.starts[0].clone(),
            clock: self
                .session
                .cartridge_clock()
                .map(|clock| Boot::clock_blocks(&clock)),
            pak: self.starts[1].clone().map(Pak::Controller),
            ports: Default::default(),
        };
        let renderer = renderer_build().filter(|_| self.rendered);
        Contract::new(&ContractParts {
            core: &pinch64_core::snapshot_schema(),
            host: &host_build(),
            render: match renderer {
                Some(_) => Render::Scale(1),
                None => Render::Off,
            },
            renderer: renderer.as_ref(),
            timing: &self.session.requested_engine().timing_profile(),
            native_rsp: self.session.native_rsp(),
            cartridge: self.cartridge,
            program: &hex(self.session.cartridge_sha256()),
            patches: self.patch.map(hex).as_slice(),
            cheats: self.session.cheats().map_or(&[], Cheats::lines),
            start: &start,
            connected,
            timeline: Timeline::Delay(delay),
        })
    }

    /// Start from the host's saves, before the first request.
    fn insert(&mut self, saves: Saves) -> Result<(), Problem> {
        self.session
            .reset_with_media(saves.cartridge, saves.pak.map(Accessory::ControllerPak))
            .map_err(|error| {
                report_error!("room: the host's saves: {error}");
                Problem::Boot
            })?;
        // The renderer's device can go away.
        match self.session.halted() {
            Some(halt) => {
                report_error!("room: start from the host's saves: {halt:?}");
                Err(Problem::Renderer)
            }
            None => Ok(()),
        }
    }

    /// Start again as after a console reset. `false` if it can't go on.
    fn restart(&mut self) -> bool {
        self.session.reset();
        for together in self.together.iter_mut().flatten() {
            together.restarted();
        }
        match self.session.halted() {
            Some(halt) => {
                report_error!("restart game: {halt:?}");
                false
            }
            None => true,
        }
    }

    fn run(&mut self, ports: Ports, agreed: u32) -> CartridgeField {
        self.session.apply_cheats();
        let ran = self.session.run_field_with_ports(ports);
        for (together, bytes) in self.together.iter_mut().zip(media(&self.session)) {
            if let Some((together, bytes)) = together.as_mut().zip(bytes) {
                together.follow(bytes, agreed);
            }
        }
        ran
    }

    fn unkept(&self) -> bool {
        self.together.iter().flatten().any(Together::failed)
    }

    /// Write the progress up to the request that both machines agree on,
    /// if it is not kept yet.
    fn flush(&mut self, agreed: u32) {
        for together in self.together.iter_mut().flatten() {
            together.flush(agreed);
        }
    }
}

impl RoomView {
    /// The game stands still, and this player can go on without those it waits
    /// for.
    pub fn can_go_on(&self) -> bool {
        self.away || self.silent_ports.contains(&true)
    }
}

/// Who is there in play, as a player's view tells it.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Company {
    departed: Option<Reason>,
    away: bool,
    away_ports: [bool; gamepad::PORTS],
    silent_ports: [bool; gamepad::PORTS],
    gone_ports: [bool; gamepad::PORTS],
}

impl Company {
    fn of(room: &Room) -> Self {
        // The end comes last, so that all who left never show without it.
        Self {
            away: room.away(),
            away_ports: room.away_ports(),
            silent_ports: room.silent_ports(),
            gone_ports: room.gone_ports(),
            departed: room.departed(),
        }
    }

    fn shown(view: &RoomView) -> Self {
        Self {
            departed: view.departed,
            away: view.away,
            away_ports: view.away_ports,
            silent_ports: view.silent_ports,
            gone_ports: view.gone_ports,
        }
    }

    /// The game stands still for someone whose link is cut, or who is silent.
    fn stands(&self) -> bool {
        self.away || self.away_ports.contains(&true) || self.silent_ports.contains(&true)
    }

    fn show(self, view: &mut RoomView) {
        view.departed = self.departed;
        view.away = self.away;
        view.away_ports = self.away_ports;
        view.silent_ports = self.silent_ports;
        view.gone_ports = self.gone_ports;
    }

    /// The game has stopped, and nobody is waited for.
    fn forget_cuts(view: &mut RoomView) {
        view.waiting = false;
        view.behind = false;
        view.away = false;
        view.away_ports = [false; gamepad::PORTS];
        view.silent_ports = [false; gamepad::PORTS];
    }
}

/// Meet the others. `Err(Problem::None)` if this one gave up.
fn meet(
    exchange: &Exchange,
    wake: &Wake,
    machine: &mut Machine,
    plan: RoomPlan,
) -> Result<(Room, RoomView), Problem> {
    let stopped = || exchange.cancel_open.load(Ordering::Relaxed);
    let show = |view: &RoomView| {
        exchange.output.lock().unwrap().room = Some(view.clone());
        wake();
    };
    match plan {
        RoomPlan::Host {
            addresses,
            ports,
            delay,
            fit_delay,
            nearby,
            internet,
            progress: _,
        } => {
            let guests = ports.iter().map(|seat| match seat {
                RoomSeat::Guest(guest) => *guest,
                RoomSeat::Empty | RoomSeat::Host => 0,
            });
            let guests: Vec<_> = (1..=guests.max().unwrap_or(0))
                .map(|guest| ports.map(|seat| seat == RoomSeat::Guest(guest)))
                .collect();
            let connected = ports.map(|seat| seat != RoomSeat::Empty);
            let contract = machine.contract(connected, delay);
            let door = if nearby { Door::Nearby } else { Door::Invited };
            let saves = machine.saves();
            let progress = progressed(&saves);
            let mut host = Offer::new(contract, &guests)
                .and_then(|offer| offer.with_saves(saves))
                .map(|offer| if fit_delay { offer.fitting() } else { offer })
                .and_then(|offer| {
                    let port = internet.map_or(0, |internet| internet.port);
                    Host::open(&addresses, port, offer, door)
                })
                .map_err(|error| problem(&error))?;
            if let Some(internet) = internet {
                host.advertise(internet.outside);
            }
            // The invitation works without it.
            let mut announced =
                nearby
                    .then(|| host.announce())
                    .transpose()
                    .unwrap_or_else(|error| {
                        report_error!("room: players nearby can't find it: {error}");
                        None
                    });
            let mut knocks = 0;
            let mut view = RoomView {
                invite: Some(host.invite()),
                ports: ports.map(|seat| seat == RoomSeat::Host),
                hosts: true,
                guests: guests.len(),
                delay,
                nearby: announced.is_some(),
                cheats: machine.session.cheats().is_some(),
                save: progress,
                ..RoomView::default()
            };
            show(&view);
            loop {
                if stopped() {
                    return Err(Problem::None);
                }
                let answer = exchange.knock.lock().unwrap().take();
                if let Some((code, welcome)) = answer
                    && view.knock
                        == Some(Knock {
                            code,
                            admitted: false,
                        })
                {
                    view.knock = welcome.then_some(Knock {
                        code,
                        admitted: true,
                    });
                    if welcome {
                        host.let_in(code);
                    } else {
                        host.turn_away(code);
                    }
                    show(&view);
                }
                // Nobody else can knock.
                if knocks == KNOCKS && view.knock.is_none() && announced.take().is_some() {
                    view.nearby = false;
                    show(&view);
                }
                match host.wait(LOOK).map_err(|error| problem(&error))? {
                    Arrival::Nobody => {}
                    Arrival::Knock(code) => {
                        knocks += 1;
                        view.knock = Some(Knock {
                            code,
                            admitted: false,
                        });
                        show(&view);
                    }
                    Arrival::Withdrawn => {
                        view.knock = None;
                        show(&view);
                    }
                    // One more or, after one went away again, one less. The
                    // next can already ask meanwhile.
                    Arrival::Seated(guests) => {
                        if guests > view.seated {
                            view.refused = None;
                        }
                        view.seated = guests;
                        view.knock.take_if(|knock| knock.admitted);
                        show(&view);
                    }
                    Arrival::Refused(error) => {
                        report_error!("room: {error}");
                        view.knock.take_if(|knock| knock.admitted);
                        view.refused = Some((&error).into());
                        show(&view);
                    }
                    Arrival::Joined(room) => {
                        view.invite = None;
                        view.seated = view.guests;
                        view.delay = room.delay();
                        view.nearby = false;
                        view.refused = None;
                        return Ok((room, view));
                    }
                }
            }
        }
        plan @ (RoomPlan::Join(_) | RoomPlan::Knock(_)) => {
            let mut view = RoomView::default();
            show(&view);
            let guest = match plan {
                RoomPlan::Knock(address) => {
                    let ask = |code| {
                        view.knock = Some(Knock {
                            code,
                            admitted: false,
                        });
                        show(&view);
                    };
                    Guest::knock_unless(address, JOIN_WAIT, ask, stopped)
                }
                RoomPlan::Join(invite) => Guest::join_unless(&invite, JOIN_WAIT, stopped),
                RoomPlan::Host { .. } => unreachable!("matched above"),
            };
            let guest = guest
                .map_err(|error| problem(&error))?
                .ok_or(Problem::None)?;
            let offer = guest.offer();
            view.ports = offer.ports();
            view.guests = offer.guests();
            view.delay = offer.delay();
            machine.take_terms(offer.contract());
            view.cheats = machine.session.cheats().is_some();
            if let Some(knock) = &mut view.knock {
                knock.admitted = true;
            }
            let contract = machine.contract(offer.connected(), offer.delay());
            let mut inserted = None;
            let mut save = false;
            let insert = |saves| {
                save = progressed(&saves);
                let result = machine.insert(saves);
                let ready = result.is_ok();
                inserted = Some(result);
                ready
            };
            let room = guest
                .accept_unless(
                    &contract,
                    insert,
                    || {
                        view.seated = 1;
                        show(&view);
                    },
                    stopped,
                )
                .map_err(|error| problem(&error))?;
            match inserted {
                Some(result) => result?,
                None if machine.starts != [None, None] && room.is_some() => {
                    report_error!("room: the host named saves and gave none");
                    return Err(Problem::Room(RoomProblem::Gone));
                }
                None => {}
            }
            let room = room.ok_or(Problem::None)?;
            view.save = save;
            // Another guest's link can need more than this one's.
            view.delay = room.delay();
            Ok((room, view))
        }
    }
}

/// This player's controllers on its ports, in order.
fn seated(own: Ports, ports: [bool; gamepad::PORTS]) -> [ControllerState; gamepad::PORTS] {
    let mut own = own.into_iter();
    ports.map(|ours| {
        if ours {
            own.next().flatten().unwrap_or_default()
        } else {
            ControllerState::default()
        }
    })
}

/// Set up a room and play in it until this player ends it.
pub(super) fn play(
    exchange: &Exchange,
    requests: &Receiver<Action>,
    wake: &Wake,
    game: (CartridgeImage, Option<[u8; 32]>),
    add_on: Option<&AddOn>,
    request: Request,
) -> Result<(), Problem> {
    if exchange.cancel_open.load(Ordering::Relaxed) {
        return Err(Problem::None);
    }
    // A guest gets the host's cheats, so its own are not even read.
    let (add_on, progress) = match &request.plan {
        RoomPlan::Host { progress, .. } => (add_on, progress.as_ref()),
        RoomPlan::Join(_) | RoomPlan::Knock(_) => (None, None),
    };
    let digest = game.0.sha256();
    let own = Own {
        buttons: GameButtons::load(&request.profile, digest),
        display: GameDisplay::load(&request.profile, digest),
    };
    let mut machine = Machine::boot(game, add_on, progress, request.rendered)?;
    let (room, view) = meet(exchange, wake, &mut machine, request.plan)?;
    play_in(exchange, requests, wake, &mut machine, room, view, own)?;
    if machine.unkept() {
        return Err(Problem::Room(RoomProblem::NotKept));
    }
    Ok(())
}

/// What this player's profile keeps for the game.
struct Own {
    buttons: GameButtons,
    display: GameDisplay,
}

fn play_in(
    exchange: &Exchange,
    requests: &Receiver<Action>,
    wake: &Wake,
    machine: &mut Machine,
    mut room: Room,
    mut view: RoomView,
    own: Own,
) -> Result<(), Problem> {
    let ours = view.ports;
    view.keeps = machine.together.iter().any(Option::is_some);
    {
        let mut output = exchange.output.lock().unwrap();
        if exchange.cancel_open.load(Ordering::Relaxed) {
            return Err(Problem::None);
        }
        let session = &machine.session;
        let seats = ours.iter().filter(|&&ours| ours).count();
        *output = Output {
            phase: Phase::Playing,
            save_digest: session.cartridge_sha256(),
            source_digest: session.cartridge_sha256(),
            vulkan: VulkanDevice::attached(session),
            native_rsp: Some(session.native_rsp()),
            console: session.hardware().console,
            active_console: session.hardware().console,
            television: Some(session.machine().television()),
            expansion_active: session.hardware().expansion_pak,
            changed_boot_code: session.has_changed_boot_code(),
            may_be_cut_off: session.may_be_cut_off() && machine.patch.is_none(),
            // All of them stay connected in the game. Only the first can
            // play without a gamepad.
            active_presence: std::array::from_fn(|controller| {
                if controller >= seats {
                    Presence::Empty
                } else if controller == 0 {
                    Presence::Connected
                } else {
                    Presence::Auto
                }
            }),
            input_digest: wanted_input_digest(),
            engine: Some(EngineUse {
                chosen: machine.engine,
                running: session.engine(),
                last_restore: None,
            }),
            game_buttons: own.buttons,
            game_display: own.display,
            room: Some(view),
            ..Output::default()
        };
        exchange.audio.begin_session();
    }
    wake();
    let mut run = Run {
        // Only now has the guest taken over the host's card.
        pak: machine
            .session
            .controller_pak()
            .and_then(|card| PakActivity::start(machine.session.cartridge_sha256(), card)),
        pacer: Pacer::new(60.0),
        mixer: Mixer::default(),
        repaying: false,
        tempo: Tempo::starting(Instant::now()),
        reserve: Reserve::starting(room.delay()),
        hold: false,
        asks: false,
    };
    let mut deadline = Instant::now();
    loop {
        match run.stand(exchange, requests, wake, machine, &mut room) {
            Stand::No => {}
            Stand::Over => deadline = Instant::now(),
            Stand::Ended => break,
        }
        match requests.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            // The other player resumed the game meanwhile.
            Ok(Action::CopyTogether { parent }) => {
                copy(exchange, wake, machine, room.agreed(), &parent);
            }
            Ok(Action::SaveSettings(write)) => save_settings(exchange, wake, write),
            Ok(action) => {
                if run.asked(&action, &mut room)
                    || !run.ends(exchange, wake, machine, &mut room, &action)
                {
                    continue;
                }
                break;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        let step = run.step(exchange, requests, wake, machine, &mut room, ours);
        let step = match room.restarting() {
            Some(asked) if matches!(step, Step::Next(_)) => {
                run.restart(exchange, wake, machine, &mut room, asked, step)
            }
            _ => step,
        };
        match step {
            Step::Next(at) => deadline = at,
            Step::Ended => break,
            Step::Stopped => {
                keep(exchange, wake, machine, room.agreed());
                let mut agreed = room.agreed();
                let mut room = Some(room);
                // A player whose machine differs stops by itself, and must
                // not hear first that this one left.
                if let Some(room) = room.take_if(|room| room.parted().is_none()) {
                    agreed = room.leave();
                    keep(exchange, wake, machine, agreed);
                }
                stopped(exchange, requests, wake, machine, agreed);
                // Nothing more is agreed on after such a stop.
                if let Some(room) = room {
                    agreed = room.leave();
                }
                machine.flush(agreed);
                return Ok(());
            }
        }
    }
    run.mixer.clear(&exchange.audio);
    #[cfg(test)]
    exchange.closes.store(true, Ordering::Relaxed);
    let agreed = room.leave();
    close(exchange, requests, wake, machine, agreed, run.asks);
    Ok(())
}

/// The room is closed: write what both machines agreed on by then. If that
/// fails and this player `asks` to hear of it, the game stays, stopped, until
/// this player ends it again.
fn close(
    exchange: &Exchange,
    requests: &Receiver<Action>,
    wake: &Wake,
    machine: &mut Machine,
    agreed: u32,
    asks: bool,
) {
    machine.flush(agreed);
    if !asks || !machine.unkept() {
        return;
    }
    {
        let mut output = exchange.output.lock().unwrap();
        output.phase = Phase::Interrupted;
        if let Some(view) = &mut output.room {
            Company::forget_cuts(view);
            view.paused = None;
        }
        refuse(&mut output);
    }
    wake();
    stopped(exchange, requests, wake, machine, agreed);
    machine.flush(agreed);
}

/// Keep the picture of a stopped game until this player ends it or is gone.
fn stopped(
    exchange: &Exchange,
    requests: &Receiver<Action>,
    wake: &Wake,
    machine: &mut Machine,
    agreed: u32,
) {
    loop {
        match requests.recv_timeout(RETRY) {
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if machine.unkept() {
                    keep(exchange, wake, machine, agreed);
                }
            }
            Ok(Action::CopyTogether { parent }) => {
                copy(exchange, wake, machine, agreed, &parent);
            }
            Ok(Action::SaveSettings(write)) => save_settings(exchange, wake, write),
            // A pause can have been asked for before the player saw this.
            Ok(Action::Pause | Action::Resume | Action::Restart | Action::GoOnAlone) => {}
            Ok(action) => {
                if may_end(exchange, wake, machine, &action, || agreed) {
                    return;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Write the progress while nobody waits for this machine, and tell this
/// player when that begins or stops to fail.
fn keep(exchange: &Exchange, wake: &Wake, machine: &mut Machine, agreed: u32) {
    let before = machine.unkept();
    machine.flush(agreed);
    let unkept = machine.unkept();
    if unkept != before {
        if let Some(view) = &mut exchange.output.lock().unwrap().room {
            view.unkept = unkept;
        }
        wake();
    }
}

/// This player ends the game even if progress can't be written.
fn gives_up(action: &Action) -> bool {
    matches!(
        action,
        Action::Return {
            discard_programming: true
        }
    )
}

/// The game stays, because progress can't be written.
fn refuse(output: &mut Output) {
    output.pending = Pending::None;
    if let Some(view) = &mut output.room {
        view.unkept = true;
        view.refused_ends += 1;
    }
}

/// Whether `action` ends the game now. Unless this player gives up the
/// progress, it is first written up to what both machines agree on, and the
/// game stays if that fails.
fn may_end(
    exchange: &Exchange,
    wake: &Wake,
    machine: &mut Machine,
    action: &Action,
    agreed: impl FnOnce() -> u32,
) -> bool {
    // A guest keeps nothing.
    if gives_up(action) || machine.together.iter().all(Option::is_none) {
        return true;
    }
    keep(exchange, wake, machine, agreed());
    if !machine.unkept() {
        return true;
    }
    #[cfg(test)]
    std::thread::sleep(Duration::from_millis(
        exchange.refuses_late.load(Ordering::Relaxed),
    ));
    refuse(&mut exchange.output.lock().unwrap());
    wake();
    false
}

/// Copy the progress for this player, who can have asked for it because the
/// profile can't be written.
fn copy(exchange: &Exchange, wake: &Wake, machine: &mut Machine, agreed: u32, parent: &Path) {
    let image = machine.session.machine().cartridge_image();
    let image = image.expect("a room has a game");
    let copied = together::copy(&mut machine.together, agreed, image, parent);
    let copied = copied.map_err(|error| report_error!("room: copy the progress: {error}"));
    if let Some(view) = &mut exchange.output.lock().unwrap().room {
        view.copy = Some(copied.map_or(RoomCopy::Failed, RoomCopy::Copied));
    }
    wake();
}

/// The other player can have resumed the game since this one asked.
fn save_settings(exchange: &Exchange, wake: &Wake, write: SettingsWrite) {
    let completion = write.save();
    exchange.output.lock().unwrap().settings = Some(completion);
    wake();
}

enum Step {
    Next(Instant),
    /// This player ended the game while the other one was awaited.
    Ended,
    /// The game can't go on.
    Stopped,
}

enum Stand {
    /// The game is not paused.
    No,
    Over,
    /// This player ended the game.
    Ended,
}

struct Run {
    /// Both players follow the live card, independent of what the host
    /// has confirmed or written to disk.
    pak: Option<PakActivity>,
    pacer: Pacer,
    mixer: Mixer,
    /// See `Active::repaying`.
    repaying: bool,
    tempo: Tempo,
    reserve: Reserve,
    /// This player asked for a pause and did not take it back.
    hold: bool,
    /// This player ended the game without giving up what can't be written.
    asks: bool,
}

impl Run {
    /// Do what this player asks for in play. `false` if it ends the game.
    fn asked(&mut self, action: &Action, room: &mut Room) -> bool {
        self.hold = match action {
            Action::Pause => true,
            Action::Resume => false,
            // It also goes on, for both players.
            Action::Restart => {
                room.ask_restart();
                false
            }
            Action::GoOnAlone => {
                room.go_on();
                return true;
            }
            _ => return false,
        };
        // The pause it already stands in is enough.
        room.ask_pause(self.hold && room.paused().is_none());
        true
    }

    /// Whether this player's `action` ends the game now. If its progress can't
    /// be written, the game pauses for both players instead.
    fn ends(
        &mut self,
        exchange: &Exchange,
        wake: &Wake,
        machine: &mut Machine,
        room: &mut Room,
        action: &Action,
    ) -> bool {
        self.mixer.clear(&exchange.audio);
        if may_end(exchange, wake, machine, action, || room.settle()) {
            self.asks = !gives_up(action);
            return true;
        }
        self.hold = true;
        room.ask_pause(room.paused().is_none());
        false
    }

    /// If the game is paused after the last request, stand still until
    /// either player resumes it.
    fn stand(
        &mut self,
        exchange: &Exchange,
        requests: &Receiver<Action>,
        wake: &Wake,
        machine: &mut Machine,
        room: &mut Room,
    ) -> Stand {
        let over = |output: &mut Output, room: &Room| {
            if let Some(view) = &mut output.room {
                view.paused = None;
                view.pauses = room.pauses();
            }
        };
        let asked = match room.paused() {
            None => {
                over(&mut exchange.output.lock().unwrap(), room);
                return Stand::No;
            }
            // Taken back too late, and not over before the next request:
            // this player can still ask for it again.
            Some(Asked::Here) if !self.hold => return Stand::No,
            Some(asked) => asked,
        };
        self.mixer.clear(&exchange.audio);
        let health = self.mixer.health;
        let show = |company: Company| {
            let mut output = exchange.output.lock().unwrap();
            output.phase = Phase::Paused;
            output.audio_health = health;
            if let Some(view) = &mut output.room {
                view.paused = Some(asked);
                company.show(view);
            }
            drop(output);
            wake();
        };
        let mut company = Company::of(room);
        show(company);
        let mut tried = Instant::now();
        // The other player can resume the game while this one's end fails. It
        // stands again then.
        let mut refused = false;
        while room.paused().is_some() {
            // What the other machine did last is heard only now.
            if !machine.unkept() || tried.elapsed() >= RETRY {
                keep(exchange, wake, machine, room.agreed());
                tried = Instant::now();
            }
            match requests.recv_timeout(PAUSED_LOOK) {
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Ok(Action::Resume) => {
                    refused = false;
                    break;
                }
                Ok(Action::Restart) => {
                    refused = false;
                    room.ask_restart();
                    break;
                }
                // Asked for before this player saw the pause.
                Ok(Action::Pause) => {}
                Ok(Action::GoOnAlone) => room.go_on(),
                Ok(Action::CopyTogether { parent }) => {
                    copy(exchange, wake, machine, room.agreed(), &parent);
                }
                Ok(Action::SaveSettings(write)) => save_settings(exchange, wake, write),
                Ok(action) => {
                    if self.ends(exchange, wake, machine, room, &action) {
                        return Stand::Ended;
                    }
                    refused = true;
                    tried = Instant::now();
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return Stand::Ended,
            }
            let now = Company::of(room);
            if now != company {
                company = now;
                show(company);
            }
        }
        {
            let mut output = exchange.output.lock().unwrap();
            output.phase = Phase::Playing;
            output.reset_worker_run();
            over(&mut output, room);
        }
        wake();
        self.hold = refused;
        self.pacer = Pacer::new(60.0);
        self.repaying = false;
        self.tempo = Tempo::new(Instant::now());
        room.set_load(0);
        self.reserve = Reserve::new(room.delay());
        room.set_margin(None);
        Stand::Over
    }

    /// Start the game again, as the other player does after this request, or
    /// go on with the `next` one if both can't now.
    fn restart(
        &mut self,
        exchange: &Exchange,
        wake: &Wake,
        machine: &mut Machine,
        room: &mut Room,
        asked: Asked,
        next: Step,
    ) -> Step {
        let writes = !together::can_restart(&machine.session, self.pak.as_ref());
        #[cfg(test)]
        let writes = writes || exchange.writes_pak.load(Ordering::Relaxed);
        // The two machines are the same, so the other player's also goes on.
        if writes {
            if let Some(view) = &mut exchange.output.lock().unwrap().room {
                view.refused_restarts += 1;
            }
            wake();
            return next;
        }
        // The renderer's device can go away.
        exchange.output.lock().unwrap().vulkan = None;
        self.mixer.clear(&exchange.audio);
        let ready = machine.restart();
        self.pacer = Pacer::new(60.0);
        self.repaying = false;
        self.tempo = Tempo::starting(Instant::now());
        room.set_load(0);
        self.reserve = Reserve::starting(room.delay());
        room.set_margin(None);
        let mut output = exchange.output.lock().unwrap();
        output.vulkan = VulkanDevice::attached(&machine.session);
        output.retire_frame(&machine.session);
        if let Some(view) = &mut output.room {
            view.restarts += 1;
            view.restarted = Some(asked);
            view.slow = None;
        }
        #[cfg(test)]
        {
            let ran = output.room_trace.len();
            output.room_restarts.push(ran);
        }
        if !ready {
            output.phase = Phase::Interrupted;
            output.problem = Problem::Renderer;
        }
        drop(output);
        wake();
        if ready {
            Step::Next(Instant::now())
        } else {
            Step::Stopped
        }
    }

    /// Run one request in real time.
    fn step(
        &mut self,
        exchange: &Exchange,
        requests: &Receiver<Action>,
        wake: &Wake,
        machine: &mut Machine,
        room: &mut Room,
        ours: [bool; gamepad::PORTS],
    ) -> Step {
        self.mixer.health.low_at_step_start += u64::from(exchange.audio.low_reserve());
        let (input, pickup) = exchange.input.lock().unwrap().pickup();
        room.submit(seated(
            input.gameplay([Presence::Connected; gamepad::PORTS]),
            ours,
        ));
        let ports = match room.take(Duration::ZERO) {
            Some(ports) => ports,
            None => match self.await_other(exchange, requests, wake, machine, room) {
                Some(ports) => ports,
                None => return Step::Ended,
            },
        };
        if let Some(request) = room.parted() {
            report_error!("room: the two machines differ since before request {request}");
            self.mixer.clear(&exchange.audio);
            let mut output = exchange.output.lock().unwrap();
            output.phase = Phase::Interrupted;
            output.problem = Problem::Room(RoomProblem::Parted);
            if let Some(view) = &mut output.room {
                Company::forget_cuts(view);
            }
            drop(output);
            wake();
            return Step::Stopped;
        }
        #[cfg(test)]
        let ports = {
            let mut ports = ports;
            if exchange.tamper.load(Ordering::Relaxed) {
                ports[0].as_mut().unwrap().buttons ^= 1;
            }
            ports
        };
        let start = Instant::now();
        exchange.audio.begin_paced_request();
        let before = machine.session.machine().observe_cpu().time.ticks();
        let outcome = machine.run(ports, room.agreed());
        if let Some(pak) = &mut self.pak {
            pak.follow(machine.session.controller_pak().expect("same room card"));
        }
        let ticks = machine.session.machine().observe_cpu().time.ticks();
        let batches = machine.session.take_audio();
        room.ran(&machine.session.machine().observe_cpu(), &batches);
        let halted = matches!(outcome, CartridgeField::Halted(_));
        if halted {
            self.mixer.clear(&exchange.audio);
        } else {
            if std::mem::take(&mut self.repaying) {
                self.mixer.cap_backlog(&exchange.audio);
            }
            self.mixer.deliver(&exchange.audio, &batches);
        }
        #[cfg(test)]
        {
            let drag = exchange.drag.load(Ordering::Relaxed);
            if drag != 0 {
                // Only this counts, however long a debug build takes.
                self.tempo.wait(start.elapsed());
                thread::sleep(Duration::from_millis(drag));
            }
        }
        let field = outcome == CartridgeField::Field;
        let frame = field.then(|| machine.session.take_pending_frame());
        let end = Instant::now();
        let pace = pace_for(ticks - before);
        if room.departed().is_none()
            && let Some(margin) =
                self.reserve
                    .count(room.margin(), room.their_margin(), room.delay())
        {
            room.set_margin(Some(margin));
        }
        let longer = pace + self.reserve.stretch(pace);
        let decision = self.pacer.advance_at(longer, end);
        self.repaying = !decision.late.is_zero() && !decision.rebased;
        let departed = room.departed();
        let other = || match departed {
            Some(_) => Other::default(),
            None => Other {
                load: room.their_load(),
                round_trip: room.take_round_trip(),
                delay: room.delay(),
            },
        };
        let judged = self.tempo.step(pace, decision.delay, other, end);
        if let Some(judged) = &judged {
            room.set_load(judged.load);
        }
        {
            let mut output = exchange.output.lock().unwrap();
            output.observe_engine(&machine.session);
            output.guest_ticks = ticks;
            output.observe_field_length(&machine.session);
            output.audio_health = self.mixer.health;
            output.pacing_health.step(decision, end - start);
            exchange
                .audio
                .finish_paced_request(output.pacing_health.requests);
            output.observe_input(&input, pickup);
            if let Some(digest) = &mut output.input_digest {
                digest.record(&ports);
            }
            #[cfg(test)]
            {
                // Hashing the whole machine takes a debug build far longer
                // than running the request.
                let slowed = exchange.drag.load(Ordering::Relaxed) != 0;
                let due = !slowed && output.room_trace.len() % 16 == 15;
                let state = due.then(|| {
                    machine.session.finish_drawing();
                    machine.session.machine().state_digest()
                });
                output.room_trace.push((ports, state));
            }
            if let Some(view) = &mut output.room {
                view.waiting = false;
                view.behind = false;
                Company::of(room).show(view);
                if let Some(judged) = judged {
                    view.slow = judged.slow;
                    view.round_trip = judged.round_trip.map(|it| it.as_millis() as u32);
                }
                view.unkept = machine.unkept();
            }
            if let CartridgeField::Halted(halt) = &outcome {
                report_error!("session stopped: {halt:?}");
                output.phase = Phase::Interrupted;
                output.problem = Problem::GameStopped;
            }
            if let Some(frame) = frame {
                output.fields += 1;
                output.pictured = true;
                let field = output.fields;
                output.pictures.submit(exchange, field, frame, false);
            } else {
                output.refused = !output.pictured && machine.session.boot_refused();
            }
        }
        if field || halted {
            wake();
        }
        if halted {
            Step::Stopped
        } else {
            Step::Next(end + decision.delay)
        }
    }

    /// Wait for the other player's controllers, or `None` once this player ends
    /// the game. A player who leaves ends the wait, and so does this one when
    /// it goes on without one whose link is cut or who is silent: those
    /// controllers then rest.
    fn await_other(
        &mut self,
        exchange: &Exchange,
        requests: &Receiver<Action>,
        wake: &Wake,
        machine: &mut Machine,
        room: &mut Room,
    ) -> Option<Ports> {
        let since = Instant::now();
        // Whether the other computer is known to be behind.
        let mut told = None;
        // When the progress was last written, or could not be.
        let mut kept: Option<Instant> = None;
        // A pause can have shown a cut already. A guest waits for its host,
        // which can itself wait for another one.
        let (mut company, direct) = {
            let output = exchange.output.lock().unwrap();
            let view = output.room.as_ref().expect("a room is played in");
            (Company::shown(view), view.hosts || view.guests == 1)
        };
        let mut stood = company.stands();
        loop {
            if let Some(ports) = room.take(LOOK) {
                if stood {
                    // That it stood still does not say how fast it runs.
                    self.tempo = Tempo::new(Instant::now());
                    room.set_load(0);
                    // The sound broke off anyway.
                    self.reserve = Reserve::starting(room.delay());
                    room.set_margin(None);
                } else {
                    self.tempo.wait(since.elapsed());
                }
                return Some(ports);
            }
            match requests.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {}
                Ok(Action::CopyTogether { parent }) => {
                    copy(exchange, wake, machine, room.agreed(), &parent);
                }
                Ok(Action::SaveSettings(write)) => save_settings(exchange, wake, write),
                Ok(action) if self.asked(&action, room) => {}
                Ok(action) => {
                    if self.ends(exchange, wake, machine, room, &action) {
                        return None;
                    }
                    kept = Some(Instant::now());
                }
                Err(mpsc::TryRecvError::Disconnected) => return None,
            }
            let behind = direct && room.flushed();
            let noticed = since.elapsed() >= NOTICED_WAIT;
            if noticed && kept.is_none_or(|at| machine.unkept() && at.elapsed() >= RETRY) {
                keep(exchange, wake, machine, room.agreed());
                kept = Some(Instant::now());
            }
            if told != Some(behind) && noticed {
                told = Some(behind);
                if let Some(view) = &mut exchange.output.lock().unwrap().room {
                    view.waiting = true;
                    view.behind = behind;
                }
                wake();
            }
            let now = Company::of(room);
            if now != company {
                stood |= now.stands();
                company = now;
                if let Some(view) = &mut exchange.output.lock().unwrap().room {
                    company.show(view);
                }
                wake();
            }
        }
    }
}

#[cfg(test)]
pub(super) fn check_upgrade(bytes: Vec<u8>) {
    let image = CartridgeImage::from_bytes(bytes).unwrap();
    let mut machine = Machine::boot((image, None), None, None, false).unwrap();
    assert_eq!(
        super::PakChoice::installed(&machine.session),
        [super::PakChoice::NoPak; 4]
    );
    machine.run(Default::default(), 0);
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use super::*;

    #[test]
    fn console_choices_must_match_even_for_identical_game_bytes() {
        let contract = |tv| {
            let mut image =
                CartridgeImage::from_bytes(crate::guest::rom(vec![0x1000_ffff, 0])).unwrap();
            image.set_console(ConsoleChoices {
                save: crate::SaveChip::Sram,
                tv,
            });
            let machine = Machine::boot((image, None), None, None, false).unwrap();
            machine.contract([true; gamepad::PORTS], 0)
        };
        let host = contract(crate::TvChoice::Ntsc);
        let terms = Contract::parse(&host.to_text()).unwrap();
        assert!(host.differences(&terms).is_empty());
        assert!(
            !contract(crate::TvChoice::Auto)
                .differences(&terms)
                .is_empty()
        );
    }

    #[test]
    fn a_guest_takes_only_cheats_that_it_can_use() {
        let image = CartridgeImage::from_bytes(crate::guest::rom(vec![0x1000_ffff, 0])).unwrap();
        let mut machine = Machine::boot((image, None), None, None, false).unwrap();
        let mut taken = |codes: &str| {
            machine.take_cheats(codes);
            machine.contract([true; gamepad::PORTS], 0).cheats()
        };
        let codes = "D0001000 0001\n817FFFFE 0063";
        assert_eq!(taken(codes), codes);
        // Beyond the memory, of no known kind, and nothing.
        for codes in ["81800000 0063", "2A000000 0000", ""] {
            assert_eq!(taken(codes), "");
        }
        // So these still differ from the host's.
        assert_eq!(taken("80001abc 0063"), "80001ABC 0063");
    }

    /// A host's terms are its own words. However they are changed, a guest
    /// soon has a contract of its own to compare, which it can agree to only
    /// if it reads back.
    #[test]
    fn a_guest_soon_answers_whatever_terms_a_host_has() {
        let image = CartridgeImage::from_bytes(crate::guest::rom(vec![0x1000_ffff, 0])).unwrap();
        let mut machine = Machine::boot((image, None), None, None, false).unwrap();
        machine.take_cheats("D0001000 0001\n81001002 0063");
        machine.starts = [Some("ab".repeat(32)), Some("cd".repeat(32))];
        let good = machine.contract([true; gamepad::PORTS], 2).to_text();
        let mut answer = |text: &str| {
            let terms = Contract::parse(text).ok()?;
            machine.take_terms(&terms);
            let ours = machine.contract([true; gamepad::PORTS], 2);
            let agrees = ours.differences(&terms).is_empty();
            assert!(!agrees || Contract::parse(&ours.to_text()).as_ref() == Ok(&terms));
            Some(agrees)
        };
        assert_eq!(answer(&good), Some(true));
        // As much as one message holds.
        let half = 125_000;
        for cheats in [
            format!("[{}{}", " ".repeat(half), "]".repeat(half)),
            "[a], ".repeat(half / 3) + "[a]",
            "cheats = 9, ".repeat(half / 6) + "cheat0_code = 1",
            "50000001 0000, ".repeat(half / 8) + "50000001 0000",
        ] {
            let begun = Instant::now();
            let text = good.replace("D0001000 0001, 81001002 0063", &cheats);
            assert_eq!(answer(&text), Some(false));
            assert!(begun.elapsed() < Duration::from_secs(5), "{cheats:.9}");
        }
        let (mut read, mut state) = (0, 0u64);
        for round in 0..4000 {
            let mut next = |below: usize| {
                state = state.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
                (state >> 33) as usize % below
            };
            let mut text = good.clone().into_bytes();
            for _ in 0..=next(3) {
                let at = next(text.len());
                let end = (at + next(8)).min(text.len());
                let with = [
                    &b" "[..],
                    b"  ",
                    b"",
                    b", ",
                    b"[",
                    b"]",
                    b"#",
                    b"=",
                    b"0",
                    b"F",
                ];
                text.splice(at..end, with[next(with.len())].iter().copied());
            }
            let text = String::from_utf8(text).unwrap();
            // Shown if it fails.
            eprintln!("round {round}");
            read += u32::from(answer(&text).is_some());
        }
        assert!(read > 1000, "{read}");
    }

    #[test]
    fn a_room_takes_a_game_with_changed_boot_code() {
        let mut bytes = crate::guest::rom(vec![0x1000_ffff, 0]);
        // After the end of the IPL3's code.
        bytes[0xf80] ^= 1;
        let image = CartridgeImage::from_bytes(bytes).unwrap();
        let machine = Machine::boot((image, None), None, None, false).unwrap();
        assert!(machine.session.has_changed_boot_code());
    }

    /// Both players must get the same results, so the contract names it.
    #[test]
    fn a_room_runs_on_the_engine_of_a_game_alone() {
        let image = CartridgeImage::from_bytes(crate::guest::rom(vec![0x1000_ffff, 0])).unwrap();
        let mut machine = Machine::boot((image, None), None, None, false).unwrap();
        assert_eq!(machine.engine, EngineChoice::at_launch());
        let chosen = machine.engine.engine();
        for _ in 0..3 {
            machine.run(Default::default(), 0);
        }
        assert_eq!(machine.session.engine(), chosen);
        let contract = machine.contract([true; gamepad::PORTS], 0).to_text();
        let profile = chosen.timing_profile();
        let line = format!("\ntiming {} {}\n", profile.name, profile.version);
        assert!(contract.contains(&line), "{contract}");
    }

    /// The worker gets each picture unfinished, so it never waits for it.
    #[cfg_attr(windows, ignore = "requires a Windows Vulkan device")]
    #[test]
    fn a_drawn_room_does_not_wait_for_its_pictures() {
        let mut code = crate::guest::vi_ntsc(0x10_0000);
        code.extend([0x1000_ffff, 0]);
        let image = CartridgeImage::from_bytes(crate::guest::rom(code)).unwrap();
        let mut machine = Machine::boot((image, None), None, None, true).unwrap();
        let mut fields = 0;
        for _ in 0..60 {
            if machine.run(Default::default(), 0) == CartridgeField::Field {
                fields += 1;
                assert!(machine.session.frame().is_none(), "it waited");
                if let Some(picture) = machine.session.take_pending_frame() {
                    assert!(!picture.finish().unwrap().rgba.is_empty());
                    return;
                }
            }
        }
        panic!("no picture in {fields} fields");
    }

    /// A pause that this player took back too late, and asks for again before
    /// the next request, is not over twice.
    #[test]
    fn a_pause_asked_for_again_is_over_once() {
        let code = vec![0x1000_ffff, 0];
        let image = CartridgeImage::from_bytes(crate::guest::rom(code)).unwrap();
        let mut machine = Machine::boot((image, None), None, None, false).unwrap();
        let contract = machine.contract([true, true, false, false], 0);
        let offer = Offer::new(contract.clone(), &[[false, true, false, false]]).unwrap();
        let here = [Ipv4Addr::LOCALHOST.into()];
        let mut host = Host::open(&here, 0, offer, Door::Invited).unwrap();
        let invite = host.invite();
        let guest = thread::spawn(move || {
            let guest = Guest::join(&invite, JOIN_WAIT).unwrap();
            guest.accept(&contract).unwrap()
        });
        let Arrival::Joined(mut room) = host.wait(JOIN_WAIT).unwrap() else {
            panic!("no guest");
        };
        let mut other = guest.join().unwrap();

        let exchange = Exchange::default();
        exchange.output.lock().unwrap().room = Some(RoomView::default());
        let wake: &Wake = &|| {};
        let (sender, requests) = mpsc::channel();
        let mut run = Run {
            pak: None,
            pacer: Pacer::new(60.0),
            mixer: Mixer::default(),
            repaying: false,
            tempo: Tempo::new(Instant::now()),
            reserve: Reserve::default(),
            hold: false,
            asks: false,
        };
        assert!(run.asked(&Action::Pause, &mut room));
        other.submit(Default::default());
        room.submit(Default::default());
        assert!(run.asked(&Action::Resume, &mut room));
        room.take(JOIN_WAIT).unwrap();
        assert_eq!(room.paused(), Some(Asked::Here));
        let pauses = || {
            exchange
                .output
                .lock()
                .unwrap()
                .room
                .as_ref()
                .unwrap()
                .pauses
        };
        let stood = run.stand(&exchange, &requests, wake, &mut machine, &mut room);
        assert!(matches!(stood, Stand::No));
        assert_eq!(pauses(), 0);
        assert!(run.asked(&Action::Pause, &mut room));
        sender.send(Action::Resume).unwrap();
        let stood = run.stand(&exchange, &requests, wake, &mut machine, &mut room);
        assert!(matches!(stood, Stand::Over));
        assert_eq!(pauses(), 1);
    }
}
