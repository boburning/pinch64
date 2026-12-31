// SPDX-License-Identifier: GPL-3.0-or-later

//! A room's connection: the thread that owns it, the messages before the
//! room opens, and the datagrams after.
//!
//! The guest opens one stream for setup. Each message is a little-endian
//! `u32` length and that many bytes:
//!
//! 1. guest: the invitation's 16-byte secret. Without one, nothing (an empty
//!    message); then the host's 32-byte commitment to a number, the guest's
//!    own 16-byte number, and the host's, and the host's player decides
//!    ([`crate::knock`]);
//! 2. host: if its offer fits the delay to the link, ten times nothing, each
//!    of which the guest sends back; then a byte with the guest's number, a
//!    byte for each port with the number of the guest who plays it, 0 for the
//!    host or 255 for no controller, then the contract's text;
//! 3. guest: the text of its own contract;
//! 4. host, if it gives the guest its saves: a byte of one, then the
//!    cartridge save and the Controller Pak, as far as the contract names
//!    them; and the guest nothing, once its machine is ready to start with
//!    them;
//! 5. host: a byte of two, which says that this guest has its place;
//! 6. host, once every guest has one: a zero byte and one with the delay,
//!    which opens the room. The delay is the longest that any of the guests
//!    was offered.
//!
//! On a difference the host closes the connection in place of its next
//! message. A guest who goes before the room opens leaves its place to the
//! next.
//!
//! A guest whose link was cut opens a new connection with one stream. It sends
//! the 32-byte [`Key`], and the host answers with an empty message, which goes
//! on with the room. A host that went on alone closes the connection with
//! [`OVER`] instead, and a guest that did not hear the answer in time with
//! [`AGAIN`]. A guest that goes on alone just as it is let in leaves. A host
//! that goes on without a guest whose link is there also closes it with
//! [`OVER`].

use std::cell::RefCell;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use pinch64_host::session::Contract;
use quinn::{Connection, ConnectionError, Endpoint, RecvStream, SendStream};
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::JoinSet;

use crate::invite::Invite;
use crate::knock::{self, Code, KNOCKS, Nonce};
use crate::ledger::{Ledger, MAX_DELAY};
use crate::{Door, Error, Offer, Reason, Saves, tls};

/// The largest setup message. A contract's lines are short, but one names
/// every patch and one every cheat code, of which this holds about 16,000.
pub const MESSAGE_LIMIT: usize = 256 * 1024;
/// How long a stranger may take to connect and show the invitation, and how
/// many may try at once. As many as that can keep the invited guest out for
/// as long as they come back. A guest gives the host as long to open the room
/// after it answered or got ready.
const ADMISSION: Duration = Duration::from_secs(5);
const STRANGERS: usize = 8;
/// How long a guest waits for one address of its host before it also tries
/// the next, and for the others once one was no way in.
const HEAD_START: Duration = Duration::from_millis(250);
const SECOND_OPINION: Duration = Duration::from_secs(3);
/// How long a guest may take to compare the offer, answer and get ready, a
/// host that began to measure to send it, and the host's player to let one in
/// who knocked.
const DECISION: Duration = Duration::from_secs(120);
/// How long after the last datagram an unanswered entry goes out again.
const RESEND: Duration = Duration::from_millis(10);
/// How often a host with several guests tells each how the others are while
/// there is nothing else to say.
const NEWS: Duration = Duration::from_millis(250);
/// How often a host measures the way to its guest and back, how many of the
/// longest times it leaves out, and how long it waits after each time, so
/// that a short disturbance does not touch them all. A lost packet takes far
/// longer here than in play, where an entry goes out again after `RESEND`.
const PROBES: usize = 10;
const DISTURBED: usize = 3;
const PROBE_GAP: Duration = Duration::from_millis(20);
/// The shortest time between two requests.
const REQUEST: Duration = Duration::from_nanos(1_000_000_000 / 60);
/// How long a guest whose link was cut tries to reach its host again before
/// it starts over, and how long it waits before that. QUIC tries less and
/// less often, so a new try finds a link that is back sooner than an old one.
const RETURN: Duration = Duration::from_secs(2);
const RETURN_GAP: Duration = Duration::from_millis(250);
/// How long a closing link waits for its last packet to leave.
const CLOSING: Duration = Duration::from_millis(500);

// Why a connection was closed, in the QUIC close code. Quinn sends 0 when a
// player drops its connection.
const LEFT: u32 = 0;
const BROKEN: u32 = 1;
const NOT_INVITED: u32 = 2;
const DIFFERS: u32 = 3;
const TOO_LATE: u32 = 4;
const BUSY: u32 = 5;
const TURNED_AWAY: u32 = 6;
/// The host went on without this guest.
const OVER: u32 = 7;
/// The guest gave up a try to come back, and makes another one.
const AGAIN: u32 = 8;

type Stream = (SendStream, RecvStream);

/// What a guest whose link was cut shows to come back. Both players work it
/// out from their first connection, so nobody else can know it.
type Key = [u8; 32];

/// How a guest comes to a host.
pub enum Way {
    Invited(Invite),
    /// To a host at an address, to knock there.
    Nearby(SocketAddr),
}

/// What the thread tells the player before the room is open.
pub enum Answer {
    /// The code of a guest who knocks, for both players.
    Knock(Code),
    /// Whoever knocked is gone.
    Withdrawn,
    Offer(Box<Offer>),
    /// The host's saves, for the guest to get ready with.
    Saves(Saves),
    Refused(Error),
    /// At a host, how many guests have their place, while others are missing.
    /// At a guest, that it has one, and the number is 0.
    Seated(usize),
    Open,
}

/// What a guest tells the thread, each once and in this order.
enum Say {
    Contract(Box<Contract>),
    /// Its machine has the host's saves.
    Ready,
}

struct State {
    /// The room's record, once it is open. Its peers are the players at the
    /// other ends of `lines`.
    ledger: Option<Ledger>,
    /// The player dropped its handle.
    leaving: bool,
    lines: Vec<Line>,
}

/// The connection to one other player.
#[derive(Clone, Default)]
struct Line {
    /// The player does not wait for this other one any more. That stands,
    /// whatever its link does.
    alone: bool,
    /// When the link last came back.
    back: Option<Instant>,
    /// The least one measured since the player last asked.
    round_trip: Option<Duration>,
}

impl State {
    /// Whether the player at the other end of `line` is there but keeps this
    /// one waiting, who `asked` for the next request then, as long as a silent
    /// link lives. Either way nothing came for that time.
    fn silent(&self, line: usize, asked: Instant) -> bool {
        let Line { alone, back, .. } = self.lines[line];
        let since = back.map_or(asked, |back| back.max(asked));
        let ledger = self.ledger.as_ref().expect("the room is open");
        !alone && ledger.lacks(line) && since.elapsed() >= tls::SILENCE
    }
}

struct Shared {
    state: Mutex<State>,
    /// The ledger changed.
    changed: Condvar,
    /// For each line: the player did something the thread should see, or
    /// something came for that line from another one.
    wakes: Vec<Notify>,
    /// Loses datagrams instead of sending them, by their number.
    #[cfg(test)]
    loses: fn(u64) -> bool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        // Neither side leaves the state half changed when it panics.
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Resolves once the player dropped its handle.
    async fn left(&self, line: usize) {
        while !self.lock().leaving {
            self.wakes[line].notified().await;
        }
    }

    /// Resolves once the player does not wait for this other one any more.
    async fn given_up(&self, line: usize) {
        let given_up = || {
            let state = self.lock();
            state.leaving || state.lines[line].alone
        };
        while !given_up() {
            self.wakes[line].notified().await;
        }
    }

    fn wake(&self) {
        for wake in &self.wakes {
            wake.notify_one();
        }
    }

    /// Tell the player and the other lines that `line` changed the record.
    fn changed(&self, line: usize) {
        self.changed.notify_all();
        for (at, wake) in self.wakes.iter().enumerate() {
            if at != line {
                wake.notify_one();
            }
        }
    }

    fn away(&self, line: usize) {
        let mut state = self.lock();
        if state.lines[line].alone {
            return;
        }
        ledger(&mut state).peers[line].away = true;
        drop(state);
        self.changed(line);
    }

    /// The link is back, unless the player gave the other one up before.
    #[must_use]
    fn back(&self, line: usize) -> bool {
        let mut state = self.lock();
        if state.leaving || state.lines[line].alone {
            return false;
        }
        state.lines[line].back = Some(Instant::now());
        ledger(&mut state).peers[line].away = false;
        drop(state);
        self.changed(line);
        true
    }

    fn part(&self, line: usize, reason: Reason) {
        ledger(&mut self.lock()).part(line, reason);
        self.changed(line);
    }
}

/// A player's handle on the thread that runs its connection. Dropping it
/// closes the connection.
pub struct Link {
    shared: Arc<Shared>,
    answers: mpsc::Receiver<Answer>,
    /// Takes what a guest says.
    say: UnboundedSender<Say>,
    /// Takes the host's answer to a knock.
    decide: UnboundedSender<(Code, bool)>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Link {
    fn drop(&mut self) {
        self.shared.lock().leaving = true;
        self.wake();
        if let Some(thread) = self.thread.take() {
            // The thread bounds its own farewell. A panic there was
            // reported when it happened.
            let _ = thread.join();
        }
    }
}

impl Link {
    pub fn host(
        address: SocketAddr,
        offer: Offer,
        secret: [u8; 16],
        door: Door,
    ) -> Result<(Self, SocketAddr, [u8; 32]), Error> {
        let (config, pin) = tls::server().map_err(Error::Setup)?;
        #[cfg(not(test))]
        let near = crate::nearby::is_near;
        #[cfg(test)]
        let near = crate::tests::NEAR.get();
        let (sender, opened) = mpsc::channel();
        let guests = offer.guests();
        let link = Self::spawn(guests, move |shared, answers, _, mut decided| async move {
            // Unlike a server, a client at every IPv6 address is also at
            // every IPv4 address on all systems.
            let endpoint = Endpoint::client(address)
                .and_then(|endpoint| Ok((endpoint.local_addr()?, endpoint)));
            let (at, endpoint) = match endpoint {
                Ok((at, endpoint)) => {
                    endpoint.set_server_config(Some(config));
                    (at, endpoint)
                }
                Err(error) => {
                    // Windows keeps some ports for itself.
                    let taken = matches!(
                        error.kind(),
                        std::io::ErrorKind::AddrInUse | std::io::ErrorKind::PermissionDenied
                    );
                    let _ = sender.send(Err(if taken && address.port() != 0 {
                        Error::Port(address.port())
                    } else {
                        Error::Setup(format!("{address}: {error}"))
                    }));
                    return;
                }
            };
            let _ = sender.send(Ok(at));
            let post = Post {
                offer: &offer,
                secret,
                door,
                near,
                pin,
                answers: &answers,
            };
            tokio::select! {
                () = shared.left(0) => {}
                welcomed = post.welcome(&endpoint, &mut decided) => {
                    // Without them the socket failed. Ending says so.
                    let Some((guests, delay)) = welcomed else {
                        return;
                    };
                    // The guests read from the streams until the room is over.
                    let (guests, _streams): (Vec<_>, Vec<_>) = guests.into_iter().unzip();
                    open(&shared, &answers, offer.ledger(delay));
                    entertain(&endpoint, guests, &shared).await;
                }
            }
            farewell(&[endpoint]).await;
        })?;
        let at = opened.recv().map_err(|_| stopped())??;
        Ok((link, at, pin))
    }

    pub fn guest(way: Way, wait: Duration) -> Result<Self, Error> {
        let (addresses, pin) = match &way {
            Way::Invited(invite) => (invite.addresses.clone(), Some(invite.pin)),
            Way::Nearby(address) => (vec![*address], None),
        };
        let nonce = tls::random().map_err(Error::Setup)?;
        Self::spawn(1, move |shared, answers, mut said, _| async move {
            let deadline = tokio::time::Instant::now() + wait;
            // Each address is tried from a socket of its own.
            let endpoints = RefCell::new(Vec::new());
            let joined = async {
                let connection = reach(&addresses, pin, &endpoints, deadline).await?;
                let door = async {
                    let greeted = match &way {
                        Way::Invited(invite) => {
                            show(&connection, invite.secret).await.map(|it| (it, None))
                        }
                        Way::Nearby(_) => {
                            let knocked = knock(&connection, nonce).await;
                            knocked.map(|(stream, code)| (stream, Some(code)))
                        }
                    };
                    not_reached(&connection, greeted)
                };
                let (stream, code) = tokio::time::timeout_at(deadline, door)
                    .await
                    .map_err(|_| Error::Busy)??;
                let (deadline, late) = match code {
                    None => (deadline, Error::Busy),
                    Some(code) => {
                        let _ = answers.send(Answer::Knock(code));
                        let decision = DECISION + ADMISSION;
                        (tokio::time::Instant::now() + decision, Error::TooLate)
                    }
                };
                let mut stream = stream;
                let first = tokio::time::timeout_at(deadline, read(&mut stream.1));
                let first = first.await.map_err(|_| late)?;
                let first = match code {
                    None => not_reached(&connection, first)?,
                    Some(_) => first.map_or_else(|| refused(&connection), Ok)?,
                };
                // From here on the host is busy with this guest.
                let offered = offered(&connection, stream, first);
                let (stream, offer) = tokio::time::timeout(DECISION, offered)
                    .await
                    .map_err(|_| Error::TooLate)?
                    .map_or_else(|| refused(&connection), Ok)?;
                let _ = answers.send(Answer::Offer(Box::new(offer.clone())));
                // The player's answer, unless it leaves, which drops this.
                let Some(Say::Contract(ours)) = said.recv().await else {
                    return std::future::pending().await;
                };
                let settled = settle(&connection, stream, &offer, &ours);
                let (mut stream, saves) = tokio::time::timeout(ADMISSION, settled)
                    .await
                    .map_err(|_| Error::TooLate)??;
                if let Some(saves) = saves {
                    let _ = answers.send(Answer::Saves(saves));
                    let Some(Say::Ready) = said.recv().await else {
                        return std::future::pending().await;
                    };
                    tokio::time::timeout(ADMISSION, ready(&connection, &mut stream))
                        .await
                        .map_err(|_| Error::TooLate)??;
                }
                let _ = answers.send(Answer::Seated(0));
                // For as long as the host waits for the others.
                let delay = opened(&connection, &mut stream, &offer).await?;
                Ok::<_, Error>((connection, stream, offer.ledger(delay)))
            };
            tokio::select! {
                () = shared.left(0) => {}
                joined = joined => match joined {
                    Ok((connection, _stream, ledger)) => {
                        open(&shared, &answers, ledger);
                        visit(connection, &shared, &endpoints).await;
                    }
                    Err(error) => {
                        let _ = answers.send(Answer::Refused(error));
                    }
                }
            }
            farewell(&endpoints.into_inner()).await;
        })
    }

    /// Run `task` on a thread of its own, for this many other players.
    fn spawn<F, T>(lines: usize, task: F) -> Result<Self, Error>
    where
        F: FnOnce(
                Arc<Shared>,
                mpsc::Sender<Answer>,
                UnboundedReceiver<Say>,
                UnboundedReceiver<(Code, bool)>,
            ) -> T
            + Send
            + 'static,
        T: Future<Output = ()>,
    {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                ledger: None,
                leaving: false,
                lines: vec![Line::default(); lines],
            }),
            changed: Condvar::new(),
            wakes: (0..lines).map(|_| Notify::new()).collect(),
            #[cfg(test)]
            loses: crate::tests::LOSES.get(),
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| Error::Setup(error.to_string()))?;
        let (sender, answers) = mpsc::channel();
        let (say, said) = unbounded_channel();
        let (decide, decided) = unbounded_channel();
        let theirs = shared.clone();
        let thread = std::thread::Builder::new()
            .name(String::from("room link"))
            .spawn(move || runtime.block_on(task(theirs, sender, said, decided)))
            .map_err(|error| Error::Setup(error.to_string()))?;
        Ok(Self {
            shared,
            answers,
            say,
            decide,
            thread: Some(thread),
        })
    }

    /// What the thread has to say within `wait`.
    pub fn answer(&self, wait: Duration) -> Result<Option<Answer>, Error> {
        match self.answers.recv_timeout(wait) {
            Ok(answer) => Ok(Some(answer)),
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(stopped()),
        }
    }

    pub fn accept(&self, ours: &Contract) {
        // A thread that ended has said why.
        let _ = self.say.send(Say::Contract(Box::new(ours.clone())));
    }

    /// This guest's machine has the host's saves.
    pub fn ready(&self) {
        let _ = self.say.send(Say::Ready);
    }

    pub fn decide(&self, code: Code, welcome: bool) {
        // A thread that ended has said why.
        let _ = self.decide.send((code, welcome));
    }

    /// The ports of the [silent](State::silent) players.
    pub fn silent_ports(&self, asked: Instant) -> [bool; 4] {
        let state = self.shared.lock();
        let ledger = state.ledger.as_ref().expect("the room is open");
        ledger.ports_of(|line| state.silent(line, asked))
    }

    /// Do not wait for the links that are cut to come back, nor for the
    /// [silent](State::silent) players of a host who `asked` for a request.
    pub fn go_on(&self, asked: Option<Instant>) {
        let mut state = self.shared.lock();
        for line in 0..state.lines.len() {
            let away = ledger(&mut state).peers[line].away;
            let silent = asked.is_some_and(|asked| state.silent(line, asked));
            state.lines[line].alone |= away || silent;
        }
        drop(state);
        self.wake();
    }

    /// The longest of the links' ones.
    pub fn take_round_trip(&self) -> Option<Duration> {
        let lines = &mut self.shared.lock().lines;
        let taken = lines.iter_mut().map(|line| line.round_trip.take());
        taken.max().flatten()
    }

    pub fn wake(&self) {
        self.shared.wake();
    }

    /// Look at the open room's record.
    pub fn with<T>(&self, look: impl FnOnce(&mut Ledger) -> T) -> T {
        look(ledger(&mut self.shared.lock()))
    }

    /// Look at the record whenever it changes, until `look` gives something
    /// or `deadline` passes.
    pub fn wait_for<T>(
        &self,
        deadline: Instant,
        mut look: impl FnMut(&mut Ledger) -> Option<T>,
    ) -> Option<T> {
        let mut state = self.shared.lock();
        loop {
            if let Some(found) = look(ledger(&mut state)) {
                return Some(found);
            }
            let left = deadline.checked_duration_since(Instant::now())?;
            state = self
                .shared
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
    }
}

fn ledger(state: &mut State) -> &mut Ledger {
    state.ledger.as_mut().expect("the room is open")
}

fn stopped() -> Error {
    Error::Setup(String::from("the connection's thread stopped"))
}

/// The record exists before the player can ask for it.
fn open(shared: &Shared, answers: &mpsc::Sender<Answer>, ledger: Ledger) {
    shared.lock().ledger = Some(ledger);
    let _ = answers.send(Answer::Open);
}

/// Say goodbye, for a bounded time.
async fn farewell(endpoints: &[Endpoint]) {
    for endpoint in endpoints {
        // Connections closed for another reason keep it.
        endpoint.close(LEFT.into(), b"");
    }
    let idle = async {
        for endpoint in endpoints {
            endpoint.wait_idle().await;
        }
    };
    let _ = tokio::time::timeout(CLOSING, idle).await;
}

/// Connect to a host at whichever of its addresses answers first. They get
/// their turns shortly after each other, so that the host seldom sees more
/// than one connection.
async fn reach(
    addresses: &[SocketAddr],
    pin: Option<[u8; 32]>,
    endpoints: &RefCell<Vec<Endpoint>>,
    mut deadline: tokio::time::Instant,
) -> Result<Connection, Error> {
    let mut rest = addresses.iter();
    let mut turn = tokio::time::Instant::now();
    let mut tries = JoinSet::new();
    let mut refused = None;
    // An address that this computer has no way to.
    let mut unusable = None;
    while rest.len() > 0 || !tries.is_empty() {
        let tried = tokio::select! {
            () = tokio::time::sleep_until(deadline) => break,
            () = tokio::time::sleep_until(turn), if rest.len() > 0 => {
                let address = *rest.next().expect("the condition");
                turn = tokio::time::Instant::now() + HEAD_START;
                // A socket can take long to make, so none for an address that
                // can't be one.
                let endpoint = if address.port() == 0 || address.ip().is_unspecified() {
                    Err(std::io::ErrorKind::AddrNotAvailable.into())
                } else {
                    Endpoint::client(client_address(address))
                };
                match endpoint {
                    Ok(endpoint) => {
                        endpoints.borrow_mut().push(endpoint.clone());
                        tries.spawn(connect(endpoint, address, pin));
                        continue;
                    }
                    Err(error) => Err(Error::Setup(error.to_string())),
                }
            }
            Some(tried) = tries.join_next() => {
                tried.unwrap_or_else(|error| Err(Error::Setup(error.to_string())))
            }
        };
        match tried {
            Ok(connection) => return Ok(connection),
            Err(Error::NoAnswer) => {}
            Err(error @ Error::Setup(_)) => unusable = Some(error),
            // Another network can have another computer at the same address,
            // so this is no answer yet for the other addresses.
            Err(error) => {
                deadline = deadline.min(tokio::time::Instant::now() + SECOND_OPINION);
                if refused.is_none() || refused == Some(Error::OtherHost) {
                    refused = Some(error);
                }
            }
        }
        turn = tokio::time::Instant::now();
    }
    // That the others did not answer says more than one that can't be used.
    let unusable = unusable.filter(|_| endpoints.borrow().is_empty() || addresses.len() == 1);
    Err(refused.or(unusable).unwrap_or(Error::NoAnswer))
}

/// Connect to a host at one address, for as long as nothing answers there.
async fn connect(
    endpoint: Endpoint,
    address: SocketAddr,
    pin: Option<[u8; 32]>,
) -> Result<Connection, Error> {
    let (config, other_host) = tls::client(pin).map_err(Error::Setup)?;
    loop {
        let error = match endpoint
            .connect_with(config.clone(), address, "pinch64-room")
            .map_err(|error| Error::Setup(error.to_string()))?
            .await
        {
            Ok(connection) => return Ok(connection),
            Err(error) => error,
        };
        if other_host.load(Ordering::Relaxed) {
            return Err(Error::OtherHost);
        } else if no_common_version(&error) {
            return Err(Error::OtherVersion);
        } else if turned_away(&error) {
            return Err(Error::Busy);
        } else if error != ConnectionError::TimedOut {
            return Err(Error::NoAnswer);
        }
    }
}

/// Where a guest sends from: any interface, unless the host is on this
/// computer.
fn client_address(host: SocketAddr) -> SocketAddr {
    let ip: IpAddr = match host.ip() {
        IpAddr::V4(ip) if ip.is_loopback() => Ipv4Addr::LOCALHOST.into(),
        IpAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        IpAddr::V6(ip) if ip.is_loopback() => Ipv6Addr::LOCALHOST.into(),
        IpAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    };
    SocketAddr::new(ip, 0)
}

/// A guest who was let in without an invitation, or waits to be.
struct Knock {
    code: Code,
    connection: Connection,
    stream: Stream,
    until: tokio::time::Instant,
}

/// How a host admits its guest.
struct Post<'a> {
    offer: &'a Offer,
    secret: [u8; 16],
    door: Door,
    /// Whether a guest from there can knock. The port can also be open to
    /// the internet.
    near: fn(SocketAddr) -> bool,
    pin: [u8; 32],
    answers: &'a mpsc::Sender<Answer>,
}

/// A guest's place in the room.
enum Seat {
    Free,
    /// The host settles the terms with somebody.
    Taken,
    /// With the delay that the link to this guest needs.
    Ready(Connection, Stream, u32),
}

impl Seat {
    /// It has a guest who is still connected.
    fn here(&self) -> bool {
        matches!(self, Self::Ready(connection, ..) if connection.close_reason().is_none())
    }
}

impl Post<'_> {
    /// Admit guests until every place has one, then open the room for all of
    /// them. Give them and the delay, or `None` when the endpoint no longer
    /// works.
    async fn welcome(
        &self,
        endpoint: &Endpoint,
        decided: &mut UnboundedReceiver<(Code, bool)>,
    ) -> Option<(Vec<(Connection, Stream)>, u32)> {
        // Strangers connect beside each other, so that a few who stall keep
        // nobody out.
        let mut strangers = JoinSet::new();
        // Whoever waits for this player to decide keeps no invited guest out.
        let mut waiting: Option<Knock> = None;
        let mut knocks = 0;
        let mut seats: Vec<Seat> = (0..self.offer.guests()).map(|_| Seat::Free).collect();
        // The places whose terms are being settled.
        let mut settling = JoinSet::new();
        loop {
            let free = seats.iter().position(|seat| matches!(seat, Seat::Free));
            let (connection, stream) = tokio::select! {
                incoming = endpoint.accept() => {
                    let incoming = incoming?;
                    if free.is_none() || strangers.len() >= STRANGERS {
                        incoming.refuse();
                        continue;
                    }
                    let greeted = greet(incoming, self.secret, self.door, self.near);
                    strangers.spawn(tokio::time::timeout(ADMISSION, greeted));
                    continue;
                }
                Some(greeted) = strangers.join_next() => {
                    let Ok(Ok(Some((connection, mut stream, numbers)))) = greeted else {
                        continue;
                    };
                    match (numbers, &waiting) {
                        _ if free.is_none() => {
                            connection.close(BUSY.into(), b"");
                            continue;
                        }
                        (None, _) => (connection, stream),
                        (Some(_), Some(_)) => {
                            connection.close(BUSY.into(), b"");
                            continue;
                        }
                        (Some(_), None) if knocks == KNOCKS => {
                            connection.close(TURNED_AWAY.into(), b"");
                            continue;
                        }
                        (Some((ours, theirs)), None) => {
                            // From here on the guest knows the code, so this
                            // counts, and this player sees it.
                            knocks += 1;
                            let shown = write(&mut stream.0, &ours);
                            if tokio::time::timeout(CLOSING, shown).await.is_err() {
                                connection.close(BROKEN.into(), b"");
                            }
                            let code = Code::new(&self.pin, &theirs, &ours);
                            waiting = Some(Knock {
                                code,
                                connection,
                                stream,
                                until: tokio::time::Instant::now() + DECISION,
                            });
                            let _ = self.answers.send(Answer::Knock(code));
                            continue;
                        }
                    }
                }
                Some((code, welcome)) = decided.recv() => {
                    // The answer can be to somebody who is gone.
                    let Some(knock) = waiting.take_if(|knock| knock.code == code) else {
                        continue;
                    };
                    if !welcome {
                        knock.connection.close(TURNED_AWAY.into(), b"");
                        continue;
                    }
                    (knock.connection, knock.stream)
                }
                () = async {
                    let knock = waiting.as_ref().expect("the condition");
                    let gone = knock.connection.closed();
                    let _ = tokio::time::timeout_at(knock.until, gone).await;
                }, if waiting.is_some() => {
                    if let Some(knock) = waiting.take() {
                        knock.connection.close(TOO_LATE.into(), b"");
                    }
                    let _ = self.answers.send(Answer::Withdrawn);
                    continue;
                }
                Some(settled) = settling.join_next() => {
                    let (seat, connection, settled): (usize, Connection, _) =
                        settled.expect("settling the terms does not panic");
                    seats[seat] = match settled {
                        Ok(Ok((stream, delay))) => Seat::Ready(connection, stream, delay),
                        Ok(Err(error)) => {
                            let _ = self.answers.send(Answer::Refused(error));
                            Seat::Free
                        }
                        Err(_) => {
                            connection.close(TOO_LATE.into(), b"");
                            let _ = self.answers.send(Answer::Refused(Error::TooLate));
                            Seat::Free
                        }
                    };
                    let ready = seats.iter().filter(|seat| matches!(seat, Seat::Ready(..)));
                    match ready.count() {
                        // One that went just now leaves its place below.
                        all if all == seats.len() => {
                            if seats.iter().all(Seat::here) {
                                return Some(start(seats).await);
                            }
                        }
                        0 => {}
                        some => {
                            let _ = self.answers.send(Answer::Seated(some));
                        }
                    }
                    continue;
                }
                seat = vacated(&seats) => {
                    seats[seat] = Seat::Free;
                    let ready = seats.iter().filter(|seat| matches!(seat, Seat::Ready(..)));
                    let _ = self.answers.send(Answer::Seated(ready.count()));
                    continue;
                }
            };
            let seat = free.expect("nobody else gets this far");
            seats[seat] = Seat::Taken;
            if seats.iter().all(|seat| !matches!(seat, Seat::Free))
                && let Some(knock) = waiting.take()
            {
                knock.connection.close(BUSY.into(), b"");
                let _ = self.answers.send(Answer::Withdrawn);
            }
            let offer = self.offer.to(seat + 1);
            settling.spawn(async move {
                let settled = propose(&connection, stream, &offer);
                let settled = tokio::time::timeout(DECISION, settled).await;
                (seat, connection, settled)
            });
        }
    }
}

/// The first place whose guest went away while it waited for the others.
async fn vacated(seats: &[Seat]) -> usize {
    let mut gone: Vec<_> = seats
        .iter()
        .enumerate()
        .filter_map(|(at, seat)| match seat {
            Seat::Ready(connection, ..) => Some((at, Box::pin(connection.closed()))),
            _ => None,
        })
        .collect();
    std::future::poll_fn(|context| {
        for (at, closed) in &mut gone {
            if closed.as_mut().poll(context).is_ready() {
                return std::task::Poll::Ready(*at);
            }
        }
        std::task::Poll::Pending
    })
    .await
}

/// Open the room for the guests of all these places, with the longest delay
/// that one of them needs.
async fn start(seats: Vec<Seat>) -> (Vec<(Connection, Stream)>, u32) {
    let mut guests = Vec::new();
    let mut delay = 0;
    for seat in seats {
        if let Seat::Ready(connection, stream, needs) = seat {
            guests.push((connection, stream));
            delay = delay.max(needs);
        }
    }
    let message = [0, u8::try_from(delay).expect("at most MAX_DELAY")];
    for (_, stream) in &mut guests {
        // A guest that takes no answer can't hold the others up.
        let _ = tokio::time::timeout(CLOSING, write(&mut stream.0, &message)).await;
    }
    (guests, delay)
}

/// Let a stranger connect and show the invitation. Without one, give the
/// number the host committed to and the guest's.
async fn greet(
    incoming: quinn::Incoming,
    secret: [u8; 16],
    door: Door,
    near: fn(SocketAddr) -> bool,
) -> Option<(Connection, Stream, Option<(Nonce, Nonce)>)> {
    // The handshake proves this address. Later the guest can say that it has
    // moved to another one, and is believed before it proves that.
    let near = near(incoming.remote_address());
    let connection = incoming.await.ok()?;
    let mut stream = connection.accept_bi().await.ok()?;
    let shown = read(&mut stream.1).await?;
    if same_secret(&secret, &shown) {
        return Some((connection, stream, None));
    }
    if door != Door::Nearby || !near || !shown.is_empty() {
        connection.close(NOT_INVITED.into(), b"");
        return None;
    }
    let ours: Nonce = tls::random().ok()?;
    write(&mut stream.0, &knock::commit(&ours)).await;
    let Ok(theirs) = Nonce::try_from(read(&mut stream.1).await?) else {
        connection.close(BROKEN.into(), b"");
        return None;
    };
    Some((connection, stream, Some((ours, theirs))))
}

/// Whether a guest showed the secret, comparing every byte whatever differs.
fn same_secret(secret: &[u8], shown: &[u8]) -> bool {
    shown.len() == secret.len()
        && secret
            .iter()
            .zip(shown)
            .fold(0, |differs, (a, b)| differs | (a ^ b))
            == 0
}

/// The delay that a link with these round trips needs. The guest starts when
/// it hears that the room is open, and what it does then takes as long
/// again to come back, so an entry of its is a round trip late. One request
/// more is for the time both players need besides, and for an entry that is
/// lost once. The longest round trips are left out.
fn fitting(mut round_trips: [Duration; PROBES], least: u32) -> u32 {
    round_trips.sort_unstable();
    let requests = round_trips[PROBES - 1 - DISTURBED]
        .as_nanos()
        .div_ceil(REQUEST.as_nanos());
    let needed = u32::try_from(requests).unwrap_or(MAX_DELAY).min(MAX_DELAY) + 1;
    needed.clamp(least, MAX_DELAY)
}

/// Measure the way to the guest and back, or give `None` if it doesn't
/// play along.
async fn probe((send, receive): &mut Stream) -> Option<[Duration; PROBES]> {
    let mut round_trips = [Duration::ZERO; PROBES];
    for round_trip in &mut round_trips {
        let asked = Instant::now();
        write(send, &[]).await;
        if !read(receive).await?.is_empty() {
            return None;
        }
        *round_trip = asked.elapsed();
        tokio::time::sleep(PROBE_GAP).await;
    }
    Some(round_trips)
}

/// Stands for a port without a controller.
const NOBODY: u8 = u8::MAX;

fn number(player: usize) -> u8 {
    u8::try_from(player).expect("at most four players")
}

/// The message with a host's terms.
pub fn proposal(offer: &Offer) -> Vec<u8> {
    let mut message = vec![number(offer.player)];
    message.extend(offer.players.map(|player| player.map_or(NOBODY, number)));
    message.extend(offer.contract().to_text().bytes());
    message
}

/// The host's side of the terms: send them, compare the guest's and give it
/// its place. Gives the delay that the link needs.
async fn propose(
    connection: &Connection,
    mut stream: Stream,
    offer: &Offer,
) -> Result<(Stream, u32), Error> {
    let mut offer = offer.clone();
    if offer.fitting {
        let Some(round_trips) = probe(&mut stream).await else {
            return Err(Error::Gone(broken_or_gone(connection)));
        };
        offer = offer.with_delay(fitting(round_trips, offer.delay));
    }
    let (mut send, mut receive) = stream;
    write(&mut send, &proposal(&offer)).await;
    let Some(theirs) = read(&mut receive).await else {
        return Err(Error::Gone(gone(connection)));
    };
    let Some(theirs) = contract(&theirs) else {
        connection.close(BROKEN.into(), b"");
        return Err(Error::Gone(Reason::Broken));
    };
    let differences = offer.contract().differences(&theirs);
    if !differences.is_empty() {
        connection.close(DIFFERS.into(), b"");
        return Err(Error::Differs(differences));
    }
    if let Some(saves) = &offer.saves {
        // Both start to play when the room opens, so not before the guest
        // can: the delay leaves no time for more than that.
        write(&mut send, &given(saves)).await;
        if read(&mut receive)
            .await
            .is_none_or(|ready| !ready.is_empty())
        {
            return Err(Error::Gone(broken_or_gone(connection)));
        }
    }
    write(&mut send, &[2]).await;
    Ok(((send, receive), offer.delay))
}

/// The host's message with its saves.
pub fn given(saves: &Saves) -> Vec<u8> {
    let save = saves.cartridge.as_deref().unwrap_or_default();
    let pak = saves.pak.as_ref().map_or(&[][..], |pak| &pak[..]);
    [&[1], save, pak].concat()
}

/// The saves in such a message, if they are the ones the contract names.
fn taken(offer: &Offer, mut bytes: &[u8]) -> Option<Saves> {
    let pak = if offer.contract().pak().is_some() {
        let (rest, pak) = bytes.split_last_chunk()?;
        bytes = rest;
        Some(Box::new(*pak))
    } else {
        None
    };
    let named = offer.contract().save().is_some();
    let saves = Saves {
        cartridge: named.then(|| bytes.into()),
        pak,
    };
    ((named || bytes.is_empty()) && offer.names(&saves)).then_some(saves)
}

/// Why the guest did not answer as every guest does. One that is still there
/// is sent away.
fn broken_or_gone(connection: &Connection) -> Reason {
    if connection.close_reason().is_none() {
        connection.close(BROKEN.into(), b"");
        return Reason::Broken;
    }
    gone(connection)
}

/// The guest's first step with an invitation. `None` here and in the next
/// two when the connection has closed.
async fn show(connection: &Connection, secret: [u8; 16]) -> Option<Stream> {
    let mut stream = connection.open_bi().await.ok()?;
    write(&mut stream.0, &secret).await;
    Some(stream)
}

/// The pin of the host that a guest is connected to.
fn pin(connection: &Connection) -> Option<[u8; 32]> {
    let certificate = connection.peer_identity()?;
    let certificate: Box<Vec<rustls::pki_types::CertificateDer>> = certificate.downcast().ok()?;
    Some(tls::pin_of(certificate.first()?))
}

/// The guest's first steps without an invitation, up to the code.
async fn knock(connection: &Connection, ours: Nonce) -> Option<(Stream, Code)> {
    let pin = pin(connection)?;
    let mut stream = connection.open_bi().await.ok()?;
    write(&mut stream.0, &[]).await;
    let commitment = read(&mut stream.1).await?;
    write(&mut stream.0, &ours).await;
    let theirs: Option<Nonce> = read(&mut stream.1).await?.try_into().ok();
    let Some(theirs) = theirs.filter(|theirs| knock::commit(theirs)[..] == commitment) else {
        connection.close(BROKEN.into(), b"");
        return None;
    };
    Some((stream, Code::new(&pin, &ours, &theirs)))
}

/// Read the offer, given the first message after the host let the guest in.
async fn offered(
    connection: &Connection,
    mut stream: Stream,
    mut message: Vec<u8>,
) -> Option<(Stream, Offer)> {
    // The host measures how long this takes.
    for _ in 0..PROBES {
        if message.is_empty() {
            write(&mut stream.0, &[]).await;
            message = read(&mut stream.1).await?;
        }
    }
    let offer = message.split_first_chunk().and_then(|(head, text)| {
        let &[player, ref players @ ..]: &[u8; 5] = head;
        let players = players.map(|player| (player != NOBODY).then_some(player.into()));
        Offer::played(contract(text)?, players)
            .ok()
            .filter(|offer| (1..=offer.guests()).contains(&player.into()))
            .map(|offer| offer.to(player.into()))
    });
    if offer.is_none() {
        connection.close(BROKEN.into(), b"");
    }
    Some((stream, offer?))
}

/// What a guest `got` from a host that may not have come to it.
fn not_reached<T>(connection: &Connection, got: Option<T>) -> Result<T, Error> {
    got.ok_or(()).or_else(|()| match refused(connection) {
        // It opened its room, or closed its door, before it came to this guest.
        Err(Error::Gone(Reason::Left)) => Err(Error::Busy),
        refused => refused,
    })
}

/// The guest's side of the terms: answer with its own contract, and hear
/// that it has its place or get the saves that the room will open with.
async fn settle(
    connection: &Connection,
    (mut send, mut receive): Stream,
    offer: &Offer,
    ours: &Contract,
) -> Result<(Stream, Option<Saves>), Error> {
    write(&mut send, ours.to_text().as_bytes()).await;
    let opened = read(&mut receive).await;
    let differences = ours.differences(offer.contract());
    if !differences.is_empty() {
        return Err(Error::Differs(differences));
    }
    match opened.as_deref() {
        Some([2]) => Ok(((send, receive), None)),
        Some(message) => {
            let saves = match message {
                [1, saves @ ..] => taken(offer, saves),
                _ => None,
            };
            if saves.is_none() {
                connection.close(BROKEN.into(), b"");
                return Err(Error::Gone(Reason::Broken));
            }
            Ok(((send, receive), saves))
        }
        None => refused(connection),
    }
}

/// The guest is ready with the saves. Hear that it has its place.
async fn ready(connection: &Connection, (send, receive): &mut Stream) -> Result<(), Error> {
    write(send, &[]).await;
    match read(receive).await.as_deref() {
        Some([2]) => Ok(()),
        Some(_) => {
            connection.close(BROKEN.into(), b"");
            Err(Error::Gone(Reason::Broken))
        }
        None => refused(connection),
    }
}

/// Hear that every guest has its place and the room opens, and with which
/// delay.
async fn opened(
    connection: &Connection,
    (_, receive): &mut Stream,
    offer: &Offer,
) -> Result<u32, Error> {
    match read(receive).await.as_deref() {
        Some(&[0, delay]) if (offer.delay..=MAX_DELAY).contains(&delay.into()) => Ok(delay.into()),
        Some(_) => {
            connection.close(BROKEN.into(), b"");
            Err(Error::Gone(Reason::Broken))
        }
        None => refused(connection),
    }
}

/// Whether the other side closed a connection, and for this reason.
fn closed_with(connection: &Connection, code: u32) -> bool {
    matches!(
        connection.close_reason(),
        Some(ConnectionError::ApplicationClosed(close)) if close.error_code == code.into()
    )
}

/// Why a guest's connection closed before the room opened.
fn refused<T>(connection: &Connection) -> Result<T, Error> {
    Err(if closed_with(connection, NOT_INVITED) {
        Error::NotInvited
    } else if closed_with(connection, TURNED_AWAY) {
        Error::TurnedAway
    } else if closed_with(connection, BUSY)
        || connection
            .close_reason()
            .is_some_and(|error| turned_away(&error))
    {
        Error::Busy
    } else if closed_with(connection, TOO_LATE) {
        Error::TooLate
    } else {
        Error::Gone(gone(connection))
    })
}

fn no_common_version(error: &ConnectionError) -> bool {
    // TLS alert 120: no common application protocol.
    let refused = |code| code == quinn::TransportErrorCode::crypto(120);
    match error {
        ConnectionError::TransportError(error) => refused(error.code),
        ConnectionError::ConnectionClosed(close) => refused(close.error_code),
        ConnectionError::VersionMismatch => true,
        _ => false,
    }
}

/// Whether the host refused the connection, or dropped it before the
/// handshake was over, when QUIC cannot say more: its room is taken, or too
/// many are at the door.
fn turned_away(error: &ConnectionError) -> bool {
    matches!(error, ConnectionError::ConnectionClosed(close)
    if matches!(
        close.error_code,
        quinn::TransportErrorCode::CONNECTION_REFUSED
            | quinn::TransportErrorCode::APPLICATION_ERROR
    ))
}

/// The other player's contract. Its lines can end up in a message to this
/// player, so only plain text is taken.
fn contract(text: &[u8]) -> Option<Contract> {
    if !text.iter().all(|byte| matches!(byte, b'\n' | b' '..=b'~')) {
        return None;
    }
    Contract::parse(std::str::from_utf8(text).ok()?).ok()
}

/// Send one setup message. If the connection closed, the next read says so.
async fn write(stream: &mut SendStream, message: &[u8]) {
    let length = u32::try_from(message.len()).expect("a short message");
    if stream.write_all(&length.to_le_bytes()).await.is_ok() {
        let _ = stream.write_all(message).await;
    }
}

/// Read one setup message, or `None` if the connection closed or the
/// message is longer than any this protocol has.
async fn read(stream: &mut RecvStream) -> Option<Vec<u8>> {
    let mut length = [0; 4];
    stream.read_exact(&mut length).await.ok()?;
    let length = u32::from_le_bytes(length) as usize;
    if length > MESSAGE_LIMIT {
        return None;
    }
    let mut message = vec![0; length];
    stream.read_exact(&mut message).await.ok()?;
    Some(message)
}

fn reason(error: &ConnectionError) -> Reason {
    match error {
        ConnectionError::ApplicationClosed(close)
            if [LEFT, OVER].map(Into::into).contains(&close.error_code) =>
        {
            Reason::Left
        }
        // The guest did not hear that it was back, and tries again.
        ConnectionError::ApplicationClosed(close) if close.error_code == AGAIN.into() => {
            Reason::Lost
        }
        ConnectionError::TimedOut
        | ConnectionError::Reset
        | ConnectionError::ConnectionClosed(_)
        | ConnectionError::CidsExhausted => Reason::Lost,
        _ => Reason::Broken,
    }
}

/// Why a connection whose stream ended is gone. A peer that ended only the
/// stream broke the protocol.
fn gone(connection: &Connection) -> Reason {
    connection
        .close_reason()
        .map_or(Reason::Broken, |error| reason(&error))
}

/// The key to come back with, from the first connection of a room.
fn key(connection: &Connection) -> Option<Key> {
    let mut key = Key::default();
    connection
        .export_keying_material(&mut key, b"pinch64-room return", b"")
        .ok()?;
    Some(key)
}

/// The host's side of a room, until every guest is gone or this player leaves.
/// A guest whose link was cut can come back until this player goes on without
/// it, which it can also do without a silent one.
async fn entertain(endpoint: &Endpoint, guests: Vec<Connection>, shared: &Arc<Shared>) {
    let mut keys = Vec::new();
    let mut doors = Vec::new();
    let mut tables = JoinSet::new();
    for (line, connection) in guests.into_iter().enumerate() {
        let (door, returned) = unbounded_channel();
        // Without a key nobody can show it.
        let key = key(&connection);
        keys.push(key);
        doors.push(door);
        let shared = shared.clone();
        tables.spawn(async move {
            if key.is_none() {
                return shared.part(line, Reason::Broken);
            }
            sit(line, connection, returned, &shared).await;
        });
    }
    let keys: Arc<[Option<Key>]> = keys.into();
    let mut strangers = JoinSet::new();
    loop {
        // Whether this guest is waited for, or is to hear that it is not any
        // more.
        let expected = |line: usize| {
            let mut state = shared.lock();
            let peer = &ledger(&mut state).peers[line];
            peer.away || peer.gone == Some(Reason::Lost)
        };
        tokio::select! {
            Some(incoming) = endpoint.accept() => {
                if strangers.len() >= STRANGERS || !(0..doors.len()).any(expected) {
                    incoming.refuse();
                    continue;
                }
                let recognized = recognize(incoming, keys.clone());
                strangers.spawn(tokio::time::timeout(ADMISSION, recognized));
            }
            Some(recognized) = strangers.join_next() => {
                let Ok(Ok(Some((line, connection, stream)))) = recognized else {
                    continue;
                };
                if expected(line) {
                    let _ = doors[line].send((connection, stream));
                } else {
                    // Before the break was noticed here. It tries again.
                    connection.close(BUSY.into(), b"");
                }
            }
            table = tables.join_next() => match table {
                Some(table) => table.expect("a guest's task does not panic"),
                None => return,
            }
        }
    }
}

/// The host's side of the link to one guest.
async fn sit(
    line: usize,
    mut connection: Connection,
    mut returned: UnboundedReceiver<(Connection, Stream)>,
    shared: &Shared,
) {
    loop {
        match play(&connection, shared, line).await {
            None => return,
            Some(Reason::Lost) => {}
            Some(gone) => return shared.part(line, gone),
        }
        // Those who came while an earlier one of the same guest got in.
        while returned.try_recv().is_ok() {}
        shared.away(line);
        let guest = tokio::select! {
            guest = returned.recv() => guest,
            () = shared.given_up(line) => None,
        };
        if let Some((guest, mut stream)) = guest {
            // Only a guest that is back hears so.
            if shared.back(line) {
                tokio::select! {
                    () = write(&mut stream.0, &[]) => {
                        connection = guest;
                        continue;
                    }
                    // The guest can hold the answer up.
                    () = shared.given_up(line) => {}
                }
            }
            guest.close(OVER.into(), b"");
        }
        shared.part(line, Reason::Lost);
        // A guest who still waits hears that the room is over, each time it
        // comes: it may not get the first answer.
        let tell = async {
            while let Some((guest, _stream)) = returned.recv().await {
                guest.close(OVER.into(), b"");
            }
        };
        tokio::select! {
            () = shared.left(line) => {}
            () = tell => {}
        }
        return;
    }
}

/// Let a stranger connect and show the key of one of the guests. Gives which.
async fn recognize(
    incoming: quinn::Incoming,
    keys: Arc<[Option<Key>]>,
) -> Option<(usize, Connection, Stream)> {
    let connection = incoming.await.ok()?;
    let mut stream = connection.accept_bi().await.ok()?;
    let shown = read(&mut stream.1).await?;
    let known = |key: &Option<Key>| key.is_some_and(|key| same_secret(&key, &shown));
    let Some(line) = keys.iter().position(known) else {
        connection.close(NOT_INVITED.into(), b"");
        return None;
    };
    Some((line, connection, stream))
}

/// The guest's side of a room. It comes back when its link was cut, until
/// this player goes on alone or leaves.
async fn visit(mut connection: Connection, shared: &Shared, endpoints: &RefCell<Vec<Endpoint>>) {
    let host = connection.remote_address();
    let Some((pin, key)) = pin(&connection).zip(key(&connection)) else {
        return shared.part(0, Reason::Broken);
    };
    loop {
        match play(&connection, shared, 0).await {
            None => return,
            Some(Reason::Lost) => shared.away(0),
            Some(gone) => return shared.part(0, gone),
        }
        tokio::select! {
            back = go_back(host, pin, &key) => match back {
                Ok((endpoint, again)) => {
                    connection = again;
                    *endpoints.borrow_mut() = vec![endpoint];
                    if !shared.back(0) {
                        connection.close(LEFT.into(), b"");
                        return shared.part(0, Reason::Lost);
                    }
                }
                Err(gone) => return shared.part(0, gone),
            },
            () = shared.given_up(0) => return shared.part(0, Reason::Lost),
        }
    }
}

/// Reach the host again, from a new socket each time: this computer can have
/// another address by now. Fails only if the host says that the room is over.
async fn go_back(
    host: SocketAddr,
    pin: [u8; 32],
    key: &Key,
) -> Result<(Endpoint, Connection), Reason> {
    loop {
        let tried = RefCell::new(None);
        let attempt = async {
            let endpoint = Endpoint::client(client_address(host)).ok()?;
            let connection = connect(endpoint.clone(), host, Some(pin)).await.ok()?;
            *tried.borrow_mut() = Some(connection.clone());
            let mut stream = connection.open_bi().await.ok()?;
            write(&mut stream.0, key).await;
            match read(&mut stream.1).await {
                Some(message) if message.is_empty() => Some(Ok((endpoint, connection))),
                Some(_) => Some(Err(Reason::Broken)),
                None => closed_with(&connection, OVER).then_some(Err(Reason::Left)),
            }
        };
        if let Ok(Some(back)) = tokio::time::timeout(RETURN, attempt).await {
            return back;
        }
        if let Some(connection) = tried.into_inner() {
            connection.close(AGAIN.into(), b"");
        }
        tokio::time::sleep(RETURN_GAP).await;
    }
}

/// Exchange entries with the player at the other end of `line` until it is
/// gone, and give why, or until this one leaves. If this one goes on without
/// it, that closes the link.
async fn play(connection: &Connection, shared: &Shared, line: usize) -> Option<Reason> {
    let mut sent = tokio::time::Instant::now();
    #[cfg(test)]
    let mut number = 0;
    loop {
        let quiet = {
            let mut state = shared.lock();
            let ledger = ledger(&mut state);
            match ledger.outstanding(line) {
                true => Some(RESEND),
                false => (ledger.peers.len() > 1).then_some(NEWS),
            }
        };
        let due = tokio::select! {
            datagram = connection.read_datagram() => match datagram {
                Ok(datagram) => {
                    let received = {
                        let mut state = shared.lock();
                        let round_trip = &mut state.lines[line].round_trip;
                        let last = round_trip.unwrap_or(Duration::MAX);
                        *round_trip = Some(last.min(connection.rtt()));
                        ledger(&mut state).receive(line, &datagram, Instant::now())
                    };
                    shared.changed(line);
                    if let Err(why) = received {
                        connection.close(BROKEN.into(), why.as_bytes());
                        return Some(Reason::Broken);
                    }
                    false
                }
                Err(error) => return Some(reason(&error)),
            },
            () = shared.wakes[line].notified() => {
                let mut state = shared.lock();
                if state.leaving {
                    return None;
                }
                if state.lines[line].alone {
                    connection.close(OVER.into(), b"");
                    return Some(Reason::Lost);
                }
                ledger(&mut state).fresh(line)
            }
            () = tokio::time::sleep_until(sent + quiet.unwrap_or_default()), if quiet.is_some() => {
                true
            }
        };
        if due {
            let datagram = ledger(&mut shared.lock()).datagram(line);
            sent = tokio::time::Instant::now();
            #[cfg(test)]
            {
                number += 1;
                if (shared.loses)(number) {
                    continue;
                }
            }
            // The link keeps only the newest it cannot send yet, and a
            // closed one says so on the next read.
            let _ = connection.send_datagram(datagram.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{cabled, until_away};

    #[test]
    fn the_delay_covers_the_round_trip_and_one_request_more() {
        // Tenths of a millisecond. A request takes 166.7 of them.
        for (round_trip, least, delay) in [
            (2, 2, 2),
            (2, 0, 2),
            (166, 2, 2),
            (167, 2, 3),
            (167, 7, 7),
            (990, 2, 7),
            (2333, 2, MAX_DELAY),
            (60_000, 2, MAX_DELAY),
        ] {
            let mut round_trips = [Duration::from_micros(round_trip * 100); PROBES];
            // A few disturbances do not count.
            for disturbed in [0, 3, 8] {
                round_trips[disturbed] = Duration::from_secs(3);
            }
            assert_eq!(fitting(round_trips, least), delay, "{round_trip}");
            round_trips[5] = Duration::from_secs(3);
            assert_eq!(fitting(round_trips, least), MAX_DELAY);
        }
    }

    #[test]
    fn a_host_whose_socket_failed_stops_waiting() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (config, pin) = tls::server().unwrap();
            let endpoint = Endpoint::server(config, (Ipv4Addr::LOCALHOST, 0).into()).unwrap();
            endpoint.close(LEFT.into(), b"");
            let (answers, _answered) = mpsc::channel();
            let (_decide, mut decided) = unbounded_channel();
            let post = Post {
                offer: &crate::tests::offer(),
                secret: [0; 16],
                door: Door::Nearby,
                near: |_| true,
                pin,
                answers: &answers,
            };
            let welcomed = post.welcome(&endpoint, &mut decided);
            let ended = tokio::time::timeout(ADMISSION, welcomed).await;
            assert!(ended.expect("it ends").is_none());
        });
    }

    /// A player chooses to go on alone just as the link comes back, before
    /// its thread says so. The choice stands and the other one hears it.
    #[test]
    fn a_choice_to_go_on_alone_stands_when_the_link_comes_back() {
        for host_chooses in [true, false] {
            let (cable, ours, theirs) = cabled();
            cable.cut(true);
            until_away(&ours, true);
            until_away(&theirs, true);
            // Both threads wait for the link and their player by then.
            std::thread::sleep(Duration::from_secs(1));
            let (chooses, other) = if host_chooses {
                (&ours, &theirs)
            } else {
                (&theirs, &ours)
            };
            {
                // The thread stops here once the other one is there. That
                // takes a try.
                let mut state = chooses.link.shared.lock();
                cable.cut(false);
                std::thread::sleep(RETURN + Duration::from_secs(1));
                state.lines[0].alone = true;
            }
            let begun = std::time::Instant::now();
            while chooses.departed().is_none() || other.departed().is_none() {
                assert!(
                    begun.elapsed() < Duration::from_secs(10),
                    "{host_chooses}: {:?} {:?}",
                    chooses.departed(),
                    other.departed()
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(chooses.departed(), Some(Reason::Lost));
            assert_eq!(other.departed(), Some(Reason::Left));
        }
    }

    /// A guest that takes no answer cannot keep the host's player there, nor
    /// in a room that waits for it.
    #[test]
    fn a_host_leaves_or_goes_on_while_its_guest_holds_the_answer_up() {
        hold_the_answer_up(false);
        hold_the_answer_up(true);
    }

    fn hold_the_answer_up(goes_on: bool) {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                ledger: Some(crate::tests::offer().ledger(2)),
                leaving: false,
                lines: vec![Line::default()],
            }),
            changed: Condvar::new(),
            wakes: vec![Notify::new()],
            loses: |_| false,
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let away = async |away| {
            while shared.lock().ledger.as_ref().unwrap().away() != away {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let bounded = async {
            let (config, pin) = tls::server().unwrap();
            let host = Endpoint::server(config, (Ipv4Addr::LOCALHOST, 0).into()).unwrap();
            let address = host.local_addr().unwrap();
            let guest = Endpoint::client(client_address(address)).unwrap();
            let (first, theirs) = tokio::join!(connect(guest.clone(), address, Some(pin)), async {
                host.accept().await.unwrap().await.unwrap()
            });
            let first = first.unwrap();
            let shown = key(&first).unwrap();
            let plays = async {
                first.close(AGAIN.into(), b"");
                away(true).await;
                let (mut config, _) = tls::client(Some(pin)).unwrap();
                let mut transport = quinn::TransportConfig::default();
                transport
                    .stream_receive_window(0u8.into())
                    .keep_alive_interval(Some(Duration::from_secs(1)));
                config.transport_config(std::sync::Arc::new(transport));
                let again = guest.connect_with(config, address, "pinch64-room");
                let again = again.unwrap().await.unwrap();
                let mut stream = again.open_bi().await.unwrap();
                write(&mut stream.0, &shown).await;
                away(false).await;
                if goes_on {
                    shared.lock().lines[0].alone = true;
                    shared.wake();
                    let closed = again.closed().await;
                    let ConnectionError::ApplicationClosed(closed) = closed else {
                        panic!("{closed}");
                    };
                    assert_eq!(closed.error_code, OVER.into());
                    let gone = shared.lock().ledger.as_ref().unwrap().gone();
                    assert_eq!(gone, Some(Reason::Lost));
                }
                shared.lock().leaving = true;
                shared.wake();
                // Its connection stays.
                (again, stream)
            };
            tokio::join!(entertain(&host, vec![theirs], &shared), plays)
        };
        runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(10), bounded)
                .await
                .expect("the host leaves");
        });
    }
}
