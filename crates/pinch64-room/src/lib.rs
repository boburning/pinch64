// SPDX-License-Identifier: GPL-3.0-or-later

//! Private rooms: two players in one game, each running the whole machine on
//! their own computer, with only controllers and the terms of the session on
//! the wire. See [the multiplayer contract](../../../docs/MULTIPLAYER.md).
//!
//! 1. A [`Host`] listens at an address and gives out one [`Invite`].
//! 2. A [`Guest`] joins with it and reads the host's [`Offer`]: the session
//!    contract and which ports are the guest's.
//! 3. The guest answers with the contract of what it would boot. Unless both
//!    are equal, neither side gets a [`Room`], and each learns every
//!    difference. No ROM, firmware or save travels.
//! 4. In the room, each player gives its controllers for every request
//!    ([`Room::submit`]) and gets everybody's for the same request
//!    ([`Room::take`]), which on both sides are the ones given `delay`
//!    requests earlier.
//! 5. Either player can ask for a pause ([`Room::ask_pause`]). Both then stand
//!    still after the same request, until either goes on.
//! 6. When a player leaves or is lost, its ports stay connected with the
//!    controllers at rest, and the other plays on.
//!
//! The link is QUIC with TLS 1.3. The invitation names the host's
//! certificate, and its secret admits the guest. Nothing here knows the
//! machine, a public service, or how a request is paced. A thread of the
//! room's own keeps the link alive whatever the caller does.
//!
//! A peer inside the room is trusted to play its own controllers, not to
//! behave: what it sends is bounded and checked, and a message no player
//! sends ends the link. Nothing here detects two machines that diverge.

#![forbid(unsafe_code)]

mod invite;
mod ledger;
mod link;
#[cfg(test)]
mod tests;
mod tls;

use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use pinch64_core::ControllerState;
use pinch64_host::session::{Contract, Timeline};

pub use invite::{Invite, NotAnInvite};
use ledger::Ledger;
pub use ledger::MAX_DELAY;
use link::{Answer, Link};

/// Why the other player is gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// It left the room.
    Left,
    /// Nothing was heard of it for some seconds, or its link was cut.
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
    /// Nothing answered at the invitation's address.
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
            Self::NoAnswer => f.write_str("nothing answered at the invitation's address"),
            Self::OtherHost => f.write_str(
                "the computer at the invitation's address is not running that room any more",
            ),
            Self::OtherVersion => f.write_str("the host runs another version of Pinch64"),
            Self::NotInvited => f.write_str("the host did not accept the invitation"),
            Self::Busy => f.write_str("the host is taking nobody else right now"),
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

/// What a host proposes: the machine both players boot, and which of its
/// connected ports the guest plays. The host plays the others.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    contract: Contract,
    guest_ports: [bool; 4],
    connected: [bool; 4],
    delay: u32,
}

impl Offer {
    /// Check that the contract runs with an input delay of at most
    /// [`MAX_DELAY`] and that both players have a connected port.
    pub fn new(contract: Contract, guest_ports: [bool; 4]) -> Result<Self, Error> {
        let connected = contract
            .connected()
            .ok_or(Error::Terms("the connected controllers are not readable"))?;
        let delay = match contract.timeline() {
            Some(Timeline::Delay(delay)) if delay <= MAX_DELAY => delay,
            _ => {
                return Err(Error::Terms(
                    "a room needs an input delay of 0 to 15 requests",
                ));
            }
        };
        let pairs = || connected.into_iter().zip(guest_ports);
        if pairs().any(|(connected, guest)| guest && !connected) {
            return Err(Error::Terms("a port of the guest's has no controller"));
        }
        if !guest_ports.contains(&true) {
            return Err(Error::Terms("the guest has no port"));
        }
        if !pairs().any(|(connected, guest)| connected && !guest) {
            return Err(Error::Terms("the host has no port"));
        }
        Ok(Self {
            contract,
            guest_ports,
            connected,
            delay,
        })
    }

    pub fn contract(&self) -> &Contract {
        &self.contract
    }

    pub fn guest_ports(&self) -> [bool; 4] {
        self.guest_ports
    }

    pub fn connected(&self) -> [bool; 4] {
        self.connected
    }

    /// How many requests later both machines get a controller's state.
    pub fn delay(&self) -> u32 {
        self.delay
    }

    /// The record one side keeps: the host's when `theirs` is the guest's
    /// ports.
    fn ledger(&self, host: bool) -> Ledger {
        let theirs = if host {
            self.guest_ports
        } else {
            std::array::from_fn(|port| self.connected[port] && !self.guest_ports[port])
        };
        Ledger::new(self.connected, theirs, self.delay)
    }
}

/// A host waiting for its guest. Dropping it closes the door: the
/// invitation then admits nobody.
pub struct Host {
    link: Option<Link>,
    address: SocketAddr,
    pin: [u8; 32],
    secret: [u8; 16],
}

/// What happened while a host waited.
pub enum Arrival {
    Nobody,
    /// A guest had the invitation but no room came of it. The host still
    /// waits, so the guest can change its settings and join again.
    Refused(Error),
    /// The room is open, and the host is spent.
    Joined(Room),
}

impl Host {
    /// Listen at `address`, where port 0 takes any free one.
    pub fn open(address: SocketAddr, offer: Offer) -> Result<Self, Error> {
        let secret = tls::random().map_err(Error::Setup)?;
        let (link, address, pin) = Link::host(address, offer, secret)?;
        Ok(Self {
            link: Some(link),
            address,
            pin,
            secret,
        })
    }

    /// Where the host listens, with the port it got.
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// The invitation, naming `ip` as the way to this computer: the address
    /// a host listens at can be one that means every interface.
    pub fn invite(&self, ip: IpAddr) -> Invite {
        Invite {
            address: SocketAddr::new(ip, self.address.port()),
            pin: self.pin,
            secret: self.secret,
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
            Some(Answer::Refused(error)) => Arrival::Refused(error),
            Some(Answer::Open) => Arrival::Joined(Room(self.link.take().expect("checked above"))),
            Some(Answer::Offer(_)) => unreachable!("only a guest gets an offer"),
        })
    }
}

/// A guest at the door, with the host's offer in hand. Dropping it leaves.
pub struct Guest {
    link: Link,
    offer: Offer,
}

impl Guest {
    /// Reach the host an invitation names, trying again until `wait` has
    /// passed while nothing answers.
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
        let link = Link::guest(invite, wait)?;
        // The link gives up by itself after `wait`.
        while !stop() {
            match link.answer(Duration::from_millis(100))? {
                None => {}
                Some(Answer::Offer(offer)) => {
                    return Ok(Some(Self {
                        link,
                        offer: *offer,
                    }));
                }
                Some(Answer::Refused(error)) => return Err(error),
                Some(Answer::Open) => unreachable!("a room opens after the guest accepts"),
            }
        }
        Ok(None)
    }

    pub fn offer(&self) -> &Offer {
        &self.offer
    }

    /// Answer with the contract of what this player would boot. The room
    /// opens only if it equals the host's. The host waits two minutes for
    /// this, and answers it within seconds.
    pub fn accept(self, ours: &Contract) -> Result<Room, Error> {
        Ok(self
            .accept_unless(ours, || false)?
            .expect("nothing stops this"))
    }

    /// As [`accept`](Self::accept), but `None` soon after `stop` says so,
    /// which leaves the host.
    pub fn accept_unless(
        self,
        ours: &Contract,
        stop: impl Fn() -> bool,
    ) -> Result<Option<Room>, Error> {
        self.link.accept(ours);
        while !stop() {
            match self.link.answer(Duration::from_millis(100))? {
                None => {}
                Some(Answer::Open) => return Ok(Some(Room(self.link))),
                Some(Answer::Refused(error)) => return Err(error),
                Some(Answer::Offer(_)) => unreachable!("one offer per guest"),
            }
        }
        Ok(None)
    }
}

/// A running room, from the first request on.
///
/// For each request, [`submit`](Self::submit) this player's controllers
/// once, then [`take`](Self::take) everybody's. Dropping the room leaves it
/// at once; [`leave`](Self::leave) first makes sure that the other player
/// has all of this one's entries.
pub struct Room(Link);

impl Room {
    /// Give this player's controllers for the next request. Ports that are
    /// not its own are ignored.
    ///
    /// # Panics
    ///
    /// Before the last request's controllers were taken.
    pub fn submit(&mut self, ports: [ControllerState; 4]) {
        self.0.with(|ledger| ledger.submit(ports));
        self.0.wake();
    }

    /// Whether the next [`submit`](Self::submit) asks for a pause, which
    /// comes `delay` requests after that one.
    pub fn ask_pause(&mut self, ask: bool) {
        self.0.with(|ledger| ledger.pause = ask);
    }

    /// How many pauses came so far, with the one the game may stand in.
    /// One that the other player ended before this one got there counts.
    pub fn pauses(&self) -> u32 {
        self.0.with(|ledger| ledger.pauses)
    }

    /// Who asked for the pause the game stands in, between
    /// [`take`](Self::take) and the next [`submit`](Self::submit). To stay
    /// in it, do not submit. Submitting goes on, for both players, and
    /// this gives `None` soon after the other one did so.
    pub fn paused(&self) -> Option<Asked> {
        self.0.with(|ledger| ledger.paused())
    }

    /// The controllers to run the next request with, or `None` when the
    /// other player's have not arrived within `wait`: ask again, or leave.
    /// Once the other player is gone this never waits.
    ///
    /// # Panics
    ///
    /// Before this request's [`submit`](Self::submit).
    pub fn take(&mut self, wait: Duration) -> Option<[Option<ControllerState>; 4]> {
        self.0.wait_for(Instant::now() + wait, Ledger::take)
    }

    /// Why the other player is gone, if it is. Its last entries may still
    /// be applied for a few requests after that.
    pub fn departed(&self) -> Option<Reason> {
        self.0.with(|ledger| ledger.gone)
    }

    /// The first request, counted from 0, that ran with the other player's
    /// controllers at rest because that player was gone.
    pub fn rests_from(&self) -> Option<u32> {
        self.0.with(|ledger| ledger.rests_from)
    }

    /// Leave once the other player holds every entry of this one's, or
    /// after two seconds.
    pub fn leave(self) {
        self.0
            .wait_for(Instant::now() + Duration::from_secs(2), |ledger| {
                ledger.flushed().then_some(())
            });
    }
}
