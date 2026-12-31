// SPDX-License-Identifier: GPL-3.0-or-later

//! Private rooms: two to four players in one game, each running the whole
//! machine on their own computer, with only controllers and the terms of the
//! session on the wire. See [the multiplayer
//! contract](../../../docs/MULTIPLAYER.md).
//!
//! One player is the host, and every other one a guest with a link to the
//! host alone. The host passes on what the guests do. A player here is one at
//! a computer, whose controllers can be several people's.
//!
//! 1. A [`Host`] listens at its addresses and gives out one [`Invite`]. It can
//!    also be open to the local network ([`Door::Nearby`]) and announce
//!    itself there.
//! 2. A [`Guest`] joins with the invitation, or finds the host with a
//!    [`Search`] and knocks. Then both players see the same [`Code`] and the
//!    host lets the guest in. Either way the guest reads the host's [`Offer`]:
//!    the session contract and who plays which ports.
//! 3. The guest answers with the contract of what it would boot. Unless both
//!    are equal, neither side gets a [`Room`] by it, and each learns every
//!    difference. No ROM or firmware travels. A cartridge save or Controller
//!    Pak does only if the host added it to the offer
//!    ([`Offer::with_saves`]), and only after the contracts agreed. The room
//!    opens for all once every guest has come so far and loaded them
//!    ([`Guest::accept_unless`]).
//! 4. In the room, each player gives its controllers for every request
//!    ([`Room::submit`]) and gets everybody's for the same request
//!    ([`Room::take`]), which on all sides are the ones given `delay`
//!    requests earlier.
//! 5. After each request, each player says what its machine did
//!    ([`Room::ran`]). When the machines are no longer all the same, everybody
//!    learns it at the same request ([`Room::parted`]).
//! 6. Any player can ask for a pause ([`Room::ask_pause`]). All then stand
//!    still after the same request, until one goes on.
//! 7. Any player can ask for a restart ([`Room::ask_restart`]). All then
//!    start their machine again after the same request.
//! 8. When a guest's link is cut ([`Room::away`]), it tries to come back by
//!    itself. The game waits for everybody, unless the host goes on without
//!    that guest, or the guest alone ([`Room::go_on`]). The host can also go
//!    on without a guest that is there but sends nothing for as long
//!    ([`Room::silent_ports`]).
//! 9. When a guest is gone, its ports stay connected with the controllers at
//!    rest from the same request on for everybody else, who play on
//!    ([`Room::gone_ports`]). When the host is gone, each guest is alone
//!    ([`Room::departed`]).
//!
//! The link is QUIC with TLS 1.3. The invitation names the host's
//! certificate, and its secret admits the guest; the code stands for that
//! certificate when there is no invitation. Nothing here runs the
//! machine, knows a public service, or how a request is paced. A thread of the
//! room's own keeps the link alive whatever the caller does.
//!
//! A peer inside the room is trusted to play its own controllers, not to
//! behave: what it sends is bounded and checked, and a message no player
//! sends ends the link. The comparison of the machines finds faults, not a
//! player who cheats.

#![forbid(unsafe_code)]

mod addresses;
mod invite;
mod knock;
mod ledger;
mod link;
mod nearby;
#[cfg(test)]
mod noise;
#[cfg(test)]
mod tests;
mod tls;
mod witness;

use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pinch64_core::{AudioBatch, ControllerState, CpuObservation};
use pinch64_host::ControllerPak;
use pinch64_host::session::{Contract, Timeline};

pub use addresses::own_addresses;
pub use invite::{Invite, NotAnInvite};
pub use knock::{Code, KNOCKS};
use ledger::Ledger;
pub use ledger::MAX_DELAY;
use link::{Answer, Link, Way};
pub use nearby::{Announcement, Search};
use witness::Witness;

/// Why the other player is gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// It left the room. At a guest, its host can also have gone on without it.
    Left,
    /// Its link was cut or it was silent, and this player went on without
    /// waiting for it.
    Lost,
    /// It sent something no player sends, or said that this player did.
    Broken,
}

/// Which player asked for a pause.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    Here,
    There,
}

/// Why there is no room.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The contract is not one a room can run, with the reason.
    Terms(&'static str),
    /// This computer refused the address or the connection's setup.
    Setup(String),
    /// The host asked for this port, and this computer can't give it: most
    /// often, another program has it.
    Port(u16),
    /// Nothing answered at the host's address.
    NoAnswer,
    /// Another computer or an earlier room answers there.
    OtherHost,
    /// The host runs another version of the room protocol.
    OtherVersion,
    /// The host does not know the invitation.
    NotInvited,
    /// The host takes nobody now: its room has started, it is settling with
    /// another guest, or too many are at its door.
    Busy,
    /// The host's player did not let this one in.
    TurnedAway,
    /// The players did not settle the terms in time.
    TooLate,
    /// The players would boot different machines: every difference, as
    /// [`Contract::differences`] gives them.
    Differs(Vec<String>),
    /// The other player went away before the room started.
    Gone(Reason),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Terms(why) => write!(f, "these settings cannot start a room: {why}"),
            Self::Setup(why) => write!(f, "the room could not be set up: {why}"),
            Self::Port(port) => write!(f, "UDP port {port} is taken on this computer"),
            Self::NoAnswer => f.write_str("nothing answered at the host's address"),
            Self::OtherHost => f.write_str(
                "the computer at the invitation's address is not running that room any more",
            ),
            Self::OtherVersion => f.write_str("the host runs another version of Pinch64"),
            Self::NotInvited => f.write_str("the host did not accept the invitation"),
            Self::Busy => f.write_str("the host is taking nobody else right now"),
            Self::TurnedAway => f.write_str("the host did not let this player in"),
            Self::TooLate => f.write_str("agreeing on the room took too long"),
            Self::Differs(differences) => write!(
                f,
                "the other player would boot another machine, so the room does not start:\n- {}",
                differences.join("\n- ")
            ),
            Self::Gone(Reason::Left) => f.write_str("the other player left"),
            Self::Gone(Reason::Lost) => f.write_str("the link to the other player was lost"),
            Self::Gone(Reason::Broken) => {
                f.write_str("the other player's Pinch64 sent something unexpected")
            }
        }
    }
}

impl std::error::Error for Error {}

/// The most guests in one room.
pub const MAX_GUESTS: usize = 3;

/// What a host proposes: the machine that all players boot, and who plays
/// which of its connected ports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    contract: Contract,
    /// Who plays each port, the host being 0 and the guests from 1 on.
    players: [Option<usize>; 4],
    /// Who reads this offer.
    player: usize,
    delay: u32,
    /// The link to the guest can make the delay longer.
    fitting: bool,
    /// What the contract names, for a guest that agrees.
    saves: Option<Arc<Saves>>,
}

/// What the game kept earlier and the session starts with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Saves {
    /// The cartridge save.
    pub cartridge: Option<Box<[u8]>>,
    /// The Controller Pak in controller 1.
    pub pak: Option<ControllerPak>,
}

fn readable(contract: &Contract) -> Result<[bool; 4], Error> {
    contract
        .connected()
        .ok_or(Error::Terms("the connected controllers are not readable"))
}

impl Offer {
    /// The terms for as many guests as `guests` names the ports of. The host
    /// plays the other connected ones. Guests take their places in the order in
    /// which they come.
    ///
    /// Checks that the contract runs with an input delay of at most
    /// [`MAX_DELAY`] and that every player has a connected port.
    pub fn new(contract: Contract, guests: &[[bool; 4]]) -> Result<Self, Error> {
        let connected = readable(&contract)?;
        let mut players = connected.map(|connected| connected.then_some(0));
        for (guest, ports) in (1..).zip(guests) {
            if !ports.contains(&true) {
                return Err(Error::Terms("a guest has no port"));
            }
            for (player, _) in players.iter_mut().zip(ports).filter(|&(_, &ours)| ours) {
                match player {
                    Some(0) => *player = Some(guest),
                    Some(_) => return Err(Error::Terms("two guests have the same port")),
                    None => return Err(Error::Terms("a port of a guest's has no controller")),
                }
            }
        }
        Self::played(contract, players)
    }

    /// As [`new`](Self::new), with who plays each port.
    fn played(contract: Contract, players: [Option<usize>; 4]) -> Result<Self, Error> {
        let connected = readable(&contract)?;
        let delay = match contract.timeline() {
            Some(Timeline::Delay(delay)) if delay <= MAX_DELAY => delay,
            _ => {
                return Err(Error::Terms(
                    "a room needs an input delay of 0 to 15 requests",
                ));
            }
        };
        if connected != players.map(|player| player.is_some()) {
            return Err(Error::Terms("a connected port has no player"));
        }
        let guests = players.into_iter().flatten().max().unwrap_or(0);
        if guests == 0 {
            return Err(Error::Terms("there is no guest"));
        }
        if !players.contains(&Some(0)) {
            return Err(Error::Terms("the host has no port"));
        }
        if !(1..=guests).all(|guest| players.contains(&Some(guest))) {
            return Err(Error::Terms("a guest has no port"));
        }
        Ok(Self {
            contract,
            players,
            player: 0,
            delay,
            fitting: false,
            saves: None,
        })
    }

    /// The offer as this guest gets it.
    fn to(&self, guest: usize) -> Self {
        Self {
            player: guest,
            ..self.clone()
        }
    }

    /// Give each guest a copy of the cartridge save and Controller Pak that
    /// the contract names, once that one has agreed to everything.
    pub fn with_saves(mut self, saves: Saves) -> Result<Self, Error> {
        if !self.names(&saves) {
            return Err(Error::Terms("the contract names other saves"));
        }
        if link::given(&saves).len() > link::MESSAGE_LIMIT {
            return Err(Error::Terms("the saves are too long"));
        }
        self.saves = (saves != Saves::default()).then(|| Arc::new(saves));
        Ok(self)
    }

    /// Whether the session starts with exactly these.
    fn names(&self, saves: &Saves) -> bool {
        let hex = |bytes: &[u8]| pinch64_host::sha256_hex(bytes);
        let save = saves.cartridge.as_deref().map(hex);
        let pak = saves.pak.as_ref().map(|pak| hex(&pak[..]));
        (self.contract.save(), self.contract.pak()) == (save.as_deref(), pak.as_deref())
    }

    /// Before a guest gets this offer, measure the link to it and offer a
    /// longer delay, up to [`MAX_DELAY`], if entries would come too late
    /// without. The contract's own delay is then the least. The room has the
    /// longest that one of its guests was offered.
    pub fn fitting(mut self) -> Self {
        self.fitting = true;
        self
    }

    fn with_delay(&self, delay: u32) -> Self {
        Self {
            contract: self.contract.clone().with_timeline(Timeline::Delay(delay)),
            delay,
            fitting: false,
            ..self.clone()
        }
    }

    pub fn contract(&self) -> &Contract {
        &self.contract
    }

    /// How many guests the room is for.
    pub fn guests(&self) -> usize {
        self.players.into_iter().flatten().max().unwrap_or(0)
    }

    /// The ports of the player who reads this offer.
    pub fn ports(&self) -> [bool; 4] {
        self.players.map(|player| player == Some(self.player))
    }

    pub fn connected(&self) -> [bool; 4] {
        self.players.map(|player| player.is_some())
    }

    /// How many requests later all machines get a controller's state, unless
    /// another guest's link needs more: see [`Room::delay`].
    pub fn delay(&self) -> u32 {
        self.delay
    }

    /// The record that the reader of this offer keeps in a room with this
    /// delay.
    fn ledger(&self, delay: u32) -> Ledger {
        let ports_of =
            |of: &dyn Fn(usize) -> bool| self.players.map(|player| player.is_some_and(of));
        let peers: Vec<_> = if self.player == 0 {
            (1..=self.guests())
                .map(|guest| ports_of(&|player| player == guest))
                .collect()
        } else {
            vec![ports_of(&|player| player != self.player)]
        };
        Ledger::new(self.connected(), &peers, delay)
    }
}

/// A host waiting for its guests. Dropping it closes the door: the
/// invitation then admits nobody.
pub struct Host {
    link: Option<Link>,
    addresses: Vec<SocketAddr>,
    /// See [`Self::advertise`].
    outside: Option<SocketAddr>,
    pin: [u8; 32],
    secret: [u8; 16],
}

/// Who can come to a host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Door {
    /// Only the bearer of the invitation.
    Invited,
    /// Also whoever knocks and is let in. The first [`KNOCKS`] can knock.
    Nearby,
}

/// What happened while a host waited.
pub enum Arrival {
    Nobody,
    /// Somebody without the invitation asks to be let in: see
    /// [`Host::let_in`]. The bearer of the invitation can still come first.
    Knock(Code),
    /// Whoever knocked is no longer there.
    Withdrawn,
    /// A guest had the invitation or was let in, but no room came of it. The host still
    /// waits, so the guest can change its settings and join again.
    Refused(Error),
    /// So many guests now have their place, and the host waits for the others.
    /// Who has one can also go again.
    Seated(usize),
    /// Every guest is there and the room is open. The host is spent.
    Joined(Room),
}

impl Host {
    /// Listen for a guest who comes to one of these addresses of this
    /// computer, eight at most and the likeliest first. Port 0 takes any
    /// free one. With several addresses, the port is open at every address
    /// of this computer.
    pub fn open(ips: &[IpAddr], port: u16, offer: Offer, door: Door) -> Result<Self, Error> {
        let named = 1..=invite::ADDRESSES;
        if !named.contains(&ips.len()) || ips.iter().any(IpAddr::is_unspecified) {
            return Err(Error::Setup(format!(
                "an invitation must name 1 to 8 addresses of this computer, not {ips:?}"
            )));
        }
        // A guest reads no more, also not with the longest delay.
        if link::proposal(&offer.with_delay(MAX_DELAY)).len() > link::MESSAGE_LIMIT {
            return Err(Error::Terms("too many patches or cheat codes"));
        }
        let secret = tls::random().map_err(Error::Setup)?;
        let at = SocketAddr::new(addresses::listening(ips), port);
        let (link, at, pin) = Link::host(at, offer, secret, door)?;
        Ok(Self {
            link: Some(link),
            addresses: ips.iter().map(|&ip| (ip, at.port()).into()).collect(),
            outside: None,
            pin,
            secret,
        })
    }

    /// Also name this address in the invitation, for guests on another
    /// network: a router there sends what comes to it on to this host. The
    /// port can differ from the host's. Nothing checks that it leads here.
    pub fn advertise(&mut self, outside: SocketAddr) {
        self.outside = Some(outside);
    }

    /// The invitation, with every address and the port that the host got.
    /// An advertised one comes second, and takes the place of the last if
    /// there are too many.
    pub fn invite(&self) -> Invite {
        let mut addresses = self.addresses.clone();
        if let Some(outside) = self.outside.filter(|at| !addresses.contains(at)) {
            addresses.insert(1, outside);
            addresses.truncate(invite::ADDRESSES);
        }
        Invite {
            addresses,
            pin: self.pin,
            secret: self.secret,
        }
    }

    /// Tell the local networks that a room is open here, until the result is
    /// dropped. One of the host's addresses must be on a local IPv4 network.
    pub fn announce(&self) -> Result<Announcement, String> {
        Announcement::start(&self.addresses)
    }

    /// Let in who knocked, if the players agree that both see this code.
    /// Nothing happens if somebody else is at the door by now.
    pub fn let_in(&self, code: Code) {
        self.decide(code, true);
    }

    pub fn turn_away(&self, code: Code) {
        self.decide(code, false);
    }

    fn decide(&self, code: Code, welcome: bool) {
        if let Some(link) = &self.link {
            link.decide(code, welcome);
        }
    }

    /// Wait up to `wait` for a guest. An error means that the host stopped
    /// listening.
    ///
    /// # Panics
    ///
    /// After [`Arrival::Joined`].
    pub fn wait(&mut self, wait: Duration) -> Result<Arrival, Error> {
        let link = self.link.as_ref().expect("the room has not started");
        Ok(match link.answer(wait)? {
            None => Arrival::Nobody,
            Some(Answer::Knock(code)) => Arrival::Knock(code),
            Some(Answer::Withdrawn) => Arrival::Withdrawn,
            Some(Answer::Refused(error)) => Arrival::Refused(error),
            Some(Answer::Seated(guests)) => Arrival::Seated(guests),
            Some(Answer::Open) => {
                Arrival::Joined(Room::new(self.link.take().expect("checked above"), true))
            }
            Some(Answer::Offer(_) | Answer::Saves(_)) => unreachable!("only a guest gets an offer"),
        })
    }
}

/// A guest at the door, with the host's offer in hand. Dropping it leaves.
pub struct Guest {
    link: Link,
    offer: Offer,
}

impl Guest {
    /// Reach the host at any address that the invitation names, trying again
    /// until `wait` has passed while nothing answers.
    pub fn join(invite: &Invite, wait: Duration) -> Result<Self, Error> {
        Ok(Self::join_unless(invite, wait, || false)?.expect("nothing stops this"))
    }

    /// As [`join`](Self::join), but `None` soon after `stop` says so. The
    /// host then takes the next guest.
    pub fn join_unless(
        invite: &Invite,
        wait: Duration,
        stop: impl Fn() -> bool,
    ) -> Result<Option<Self>, Error> {
        Self::enter(Way::Invited(invite.clone()), wait, |_| {}, stop)
    }

    /// Ask the host at `address` to let this player in, without an
    /// invitation. As [`join_unless`](Self::join_unless) until the host
    /// answers. Then `show` gets the code that both players see, and the
    /// host's player has two minutes to decide.
    ///
    /// Knock once each time the player asks for it, and never again by
    /// yourself: every knock is a new chance for a computer between the
    /// players, also one that ends without a code.
    ///
    /// Only the host's player confirms the code here. A host that is not the
    /// one this player means can let it in at once, so keep the code in
    /// sight until the players have compared it.
    pub fn knock_unless(
        address: SocketAddr,
        wait: Duration,
        show: impl FnMut(Code),
        stop: impl Fn() -> bool,
    ) -> Result<Option<Self>, Error> {
        Self::enter(Way::Nearby(address), wait, show, stop)
    }

    fn enter(
        way: Way,
        wait: Duration,
        mut show: impl FnMut(Code),
        stop: impl Fn() -> bool,
    ) -> Result<Option<Self>, Error> {
        let link = Link::guest(way, wait)?;
        // The link gives up by itself.
        while !stop() {
            match link.answer(Duration::from_millis(100))? {
                None => {}
                Some(Answer::Offer(offer)) => {
                    return Ok(Some(Self {
                        link,
                        offer: *offer,
                    }));
                }
                Some(Answer::Knock(code)) => show(code),
                Some(Answer::Refused(error)) => return Err(error),
                Some(Answer::Open | Answer::Saves(_) | Answer::Withdrawn | Answer::Seated(_)) => {
                    unreachable!("a room opens after the guest accepts")
                }
            }
        }
        Ok(None)
    }

    pub fn offer(&self) -> &Offer {
        &self.offer
    }

    /// Answer with the contract of what this player would boot. The room
    /// opens only if it equals the host's. The host waits two minutes for
    /// this, and answers it within seconds. If it still waits for other
    /// guests, the room opens once they are there. A host that also gives its saves
    /// is one for [`accept_unless`](Self::accept_unless).
    pub fn accept(self, ours: &Contract) -> Result<Room, Error> {
        self.accept_unless(ours, |_| false, || {}, || false)?
            .ok_or(Error::Gone(Reason::Broken))
    }

    /// As [`accept`](Self::accept), but `None` soon after `stop` says so,
    /// which leaves the host. If the host gives its saves, `insert` gets
    /// them, checked against the contract, and makes the machine start with them. The
    /// room opens after that. `false` from it leaves as `stop` does.
    /// `seated` hears that this guest has its place. Only other guests can
    /// then be missing.
    pub fn accept_unless(
        self,
        ours: &Contract,
        mut insert: impl FnMut(Saves) -> bool,
        mut seated: impl FnMut(),
        stop: impl Fn() -> bool,
    ) -> Result<Option<Room>, Error> {
        self.link.accept(ours);
        while !stop() {
            match self.link.answer(Duration::from_millis(100))? {
                None => {}
                Some(Answer::Saves(saves)) => match insert(saves) {
                    true => self.link.ready(),
                    false => break,
                },
                Some(Answer::Seated(_)) => seated(),
                Some(Answer::Open) => return Ok(Some(Room::new(self.link, false))),
                Some(Answer::Refused(error)) => return Err(error),
                Some(Answer::Offer(_) | Answer::Knock(_) | Answer::Withdrawn) => {
                    unreachable!("one offer per guest")
                }
            }
        }
        Ok(None)
    }
}

/// A running room, from the first request on.
///
/// For each request, [`submit`](Self::submit) this player's controllers
/// once, [`take`](Self::take) everybody's, and once it ran, say what it did
/// with [`ran`](Self::ran). Dropping the room leaves it
/// at once; [`leave`](Self::leave) first makes sure that the other players
/// have all of this one's entries.
pub struct Room {
    link: Link,
    /// This player hosts.
    hosts: bool,
    witness: Witness,
    /// When this player submitted last.
    submitted: Option<Instant>,
}

impl Room {
    fn new(link: Link, hosts: bool) -> Self {
        Self {
            link,
            hosts,
            witness: Witness::default(),
            submitted: None,
        }
    }

    /// Give this player's controllers for the next request. Ports that are
    /// not its own are ignored.
    ///
    /// # Panics
    ///
    /// Before the last request's controllers were taken.
    pub fn submit(&mut self, ports: [ControllerState; 4]) {
        let check = self.witness.check();
        self.submitted = Some(Instant::now());
        self.link.with(|ledger| ledger.submit(ports, check));
        self.link.wake();
    }

    /// Say what the last request did: the CPU after it, and all the sound the
    /// machine made in it.
    pub fn ran(&mut self, cpu: &CpuObservation, sound: &[AudioBatch]) {
        self.witness.record(cpu, sound);
    }

    /// How many requests later all machines get a controller's state.
    pub fn delay(&self) -> u32 {
        self.link.with(|ledger| ledger.delay)
    }

    /// The first request, counted from 0, before which two of the machines
    /// differed. All players learn it from the same [`take`](Self::take),
    /// `delay` requests later. From then on they play different games.
    pub fn parted(&self) -> Option<u32> {
        self.link.with(|ledger| ledger.parted)
    }

    /// After how many requests all machines were still the same. It is up
    /// to `delay` + 1 behind the requests taken, because the other players
    /// have to say so first. With them gone it is all of them, unless
    /// what one of them last said differs.
    pub fn agreed(&self) -> u32 {
        self.link.with(|ledger| ledger.agreed())
    }

    /// Whether the next [`submit`](Self::submit) asks for a pause, which
    /// comes `delay` requests after that one.
    pub fn ask_pause(&mut self, ask: bool) {
        self.link.with(|ledger| ledger.pause = ask);
    }

    /// Ask in the next [`submit`](Self::submit) that all machines start
    /// again, which comes `delay` requests after that one.
    pub fn ask_restart(&mut self) {
        self.link.with(|ledger| ledger.restart = true);
    }

    /// Who asked for the restart that comes now, between
    /// [`take`](Self::take) and the next [`submit`](Self::submit). Run the
    /// request that was taken, then start the machine again as after a
    /// console reset. The other players do the same.
    pub fn restarting(&self) -> Option<Asked> {
        self.link.with(|ledger| ledger.restarted())
    }

    /// How many pauses came so far, with the one the game may stand in.
    /// One that another player ended before this one got there counts.
    pub fn pauses(&self) -> u32 {
        self.link.with(|ledger| ledger.pauses)
    }

    /// Who asked for the pause the game stands in, between
    /// [`take`](Self::take) and the next [`submit`](Self::submit). To stay
    /// in it, do not submit. Submitting goes on, for all players, and
    /// this gives `None` soon after another one did so.
    pub fn paused(&self) -> Option<Asked> {
        self.link.with(|ledger| ledger.paused())
    }

    /// The controllers to run the next request with, or `None` when another
    /// player's have not arrived within `wait`: ask again, or leave.
    /// Once the others are gone this never waits.
    ///
    /// # Panics
    ///
    /// Before this request's [`submit`](Self::submit).
    pub fn take(&mut self, wait: Duration) -> Option<[Option<ControllerState>; 4]> {
        self.link.wait_for(Instant::now() + wait, Ledger::take)
    }

    /// Why there is no other player left, if so. Their last entries may still
    /// be applied for a few requests after that. With several guests, a
    /// host gets the reason of the last of them in the order of their places.
    pub fn departed(&self) -> Option<Reason> {
        self.link.with(|ledger| ledger.gone())
    }

    /// The ports of players who are gone. At a guest, those of the other
    /// guests are as its host last said.
    pub fn gone_ports(&self) -> [bool; 4] {
        self.link.with(|ledger| ledger.gone_ports())
    }

    /// The ports of players whose link is cut, in the same way.
    pub fn away_ports(&self) -> [bool; 4] {
        self.link.with(|ledger| ledger.away_ports())
    }

    /// The first request, counted from 0, that ran with the controllers of a
    /// player at rest because it was gone. A guest knows it only of its host.
    pub fn rests_from(&self) -> Option<u32> {
        self.link.with(|ledger| ledger.rests_from)
    }

    /// Tell the other players how much of the time that the game has this
    /// computer lately needed to run it, in percent. Above 100 it is too slow.
    pub fn set_load(&mut self, percent: u8) {
        self.link.with(|ledger| ledger.load = percent);
    }

    /// The same of the busiest of the other players' computers, once one said
    /// so.
    pub fn their_load(&self) -> Option<u8> {
        let load = self.link.with(|ledger| ledger.their_load());
        (load != 0).then_some(load)
    }

    /// How many milliseconds before this player's last [`submit`](Self::submit)
    /// the last of the others' controllers for the request taken since then were here, or
    /// less than 0 if they came later. The first `delay` requests need none.
    pub fn margin(&self) -> Option<f64> {
        let needed = self.submitted?;
        let arrival = self.link.with(|ledger| ledger.arrival)?;
        let late = arrival.saturating_duration_since(needed);
        Some((needed.saturating_duration_since(arrival).as_secs_f64() - late.as_secs_f64()) * 1e3)
    }

    /// Tell the other players what [`margin`](Self::margin) lately was in
    /// whole milliseconds, if that is known.
    pub fn set_margin(&mut self, margin: Option<i16>) {
        self.link.with(|ledger| ledger.margin = margin);
    }

    /// The least of the other players', once all of them said so.
    pub fn their_margin(&self) -> Option<i16> {
        self.link.with(|ledger| ledger.their_margin())
    }

    /// Whether every player this one waits for has all of its controllers. Then
    /// that one's computer is behind and not the link. A guest waits only for
    /// its host, which can itself wait for another guest.
    pub fn flushed(&self) -> bool {
        self.link.with(|ledger| ledger.flushed())
    }

    /// About how long a message takes to the other end of this player's link and
    /// back: the least since the last call, if one came from there, and at a host
    /// the longest of its guests'. After the other computer stood still for a
    /// moment, it seems far longer for a while.
    pub fn take_round_trip(&mut self) -> Option<Duration> {
        self.link.take_round_trip()
    }

    /// Whether a link of this player's is cut: nothing was heard of the other
    /// one for some seconds. The game waits, and goes on where it stood when the
    /// link comes back, or when this player [goes on](Self::go_on) without it.
    pub fn away(&self) -> bool {
        self.link.with(|ledger| ledger.away())
    }

    /// At a host, the ports of the guests who are there but have kept the
    /// game waiting for their controllers for as long as it takes to notice
    /// that a link is cut. The game goes on where it stood when they send them,
    /// or when this player [goes on](Self::go_on) without them. A slow computer
    /// or link can look the same, so that is for this player to choose. A guest
    /// gets none: with others in the room, it can't tell whether its host waits
    /// for one of them.
    pub fn silent_ports(&self) -> [bool; 4] {
        self.waits_since()
            .map_or([false; 4], |asked| self.link.silent_ports(asked))
    }

    /// Since when a host may have waited for its guests.
    fn waits_since(&self) -> Option<Instant> {
        self.submitted.filter(|_| self.hosts)
    }

    /// Go on without the players whose link is cut instead of waiting for it to
    /// come back, and without the [silent](Self::silent_ports) ones. They are
    /// gone soon after. For a guest that is everybody else. Does nothing unless
    /// one is [`away`](Self::away) or silent by now.
    pub fn go_on(&mut self) {
        self.link.go_on(self.waits_since());
    }

    /// Stand still until every other player holds each entry that this one can
    /// give, or its link is cut, or for two seconds. Returns what [`agreed`](Self::agreed) is by then.
    /// The room stays open.
    pub fn settle(&self) -> u32 {
        self.link
            .wait_for(Instant::now() + Duration::from_secs(2), |ledger| {
                ledger.settled().then_some(())
            });
        self.agreed()
    }

    /// Leave once it [settled](Self::settle), and return the same.
    pub fn leave(self) -> u32 {
        self.settle()
    }
}
