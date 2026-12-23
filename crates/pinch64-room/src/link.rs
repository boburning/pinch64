// SPDX-License-Identifier: GPL-3.0-or-later

//! A room's connection: the thread that owns it, the messages before the
//! room opens, and the datagrams after.
//!
//! The guest opens one stream for setup. Each message is a little-endian
//! `u32` length and that many bytes:
//!
//! 1. guest: the invitation's 16-byte secret;
//! 2. host: a byte with the guest's ports (bit 0 is port 1), then the
//!    contract's text;
//! 3. guest: the text of its own contract;
//! 4. host: one zero byte, which opens the room.
//!
//! On a difference the host closes the connection instead of the last one.

use std::convert::Infallible;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use pinch64_host::session::Contract;
use quinn::{Connection, ConnectionError, Endpoint, RecvStream, SendStream};
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinSet;

use crate::invite::Invite;
use crate::ledger::Ledger;
use crate::{Error, Offer, Reason, tls};

/// The largest setup message. A contract's lines are short, but one names
/// every patch.
const MESSAGE_LIMIT: usize = 64 * 1024;
/// How long a stranger may take to connect and show the invitation, and how
/// many may try at once. As many as that can keep the invited guest out for
/// as long as they come back. A guest gives the host as long to open the room
/// after it answered.
const ADMISSION: Duration = Duration::from_secs(5);
const STRANGERS: usize = 8;
/// How long a guest may take to compare the offer and answer.
const DECISION: Duration = Duration::from_secs(120);
/// How long after the last datagram an unanswered entry goes out again.
const RESEND: Duration = Duration::from_millis(10);
/// How long a closing link waits for its last packet to leave.
const CLOSING: Duration = Duration::from_millis(500);

// Why a connection was closed, in the QUIC close code. Quinn sends 0 when a
// player drops its connection.
const LEFT: u32 = 0;
const BROKEN: u32 = 1;
const NOT_INVITED: u32 = 2;
const DIFFERS: u32 = 3;
const TOO_LATE: u32 = 4;

/// What the thread tells the player before the room is open.
pub enum Answer {
    Offer(Box<Offer>),
    Refused(Error),
    Open,
}

struct State {
    /// The room's record, once it is open.
    ledger: Option<Ledger>,
    /// The player dropped its handle.
    leaving: bool,
}

struct Shared {
    state: Mutex<State>,
    /// The ledger changed.
    changed: Condvar,
    /// The player did something the thread should see.
    wake: Notify,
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
    async fn left(&self) {
        while !self.lock().leaving {
            self.wake.notified().await;
        }
    }
}

/// A player's handle on the thread that runs its connection. Dropping it
/// closes the connection.
pub struct Link {
    shared: Arc<Shared>,
    answers: mpsc::Receiver<Answer>,
    /// Takes the guest's contract, once.
    accept: Mutex<Option<oneshot::Sender<String>>>,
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
    ) -> Result<(Self, SocketAddr, [u8; 32]), Error> {
        let (config, pin) = tls::server().map_err(Error::Setup)?;
        let (sender, opened) = mpsc::channel();
        let link = Self::spawn(move |shared, answers, _| async move {
            let endpoint = Endpoint::server(config, address)
                .and_then(|endpoint| Ok((endpoint.local_addr()?, endpoint)));
            let (at, endpoint) = match endpoint {
                Ok(open) => open,
                Err(error) => {
                    let _ = sender.send(Err(Error::Setup(format!("{address}: {error}"))));
                    return;
                }
            };
            let _ = sender.send(Ok(at));
            tokio::select! {
                () = shared.left() => {}
                welcomed = welcome(&endpoint, &offer, secret, &answers) => {
                    // Without one the socket failed. Ending says so.
                    let Some((connection, _stream)) = welcomed else {
                        return;
                    };
                    open(&shared, &answers, offer.ledger(true));
                    tokio::select! {
                        () = play(&connection, &shared) => {}
                        never = turn_away(&endpoint) => match never {},
                    }
                }
            }
            farewell(&endpoint).await;
        })?;
        let at = opened.recv().map_err(|_| stopped())??;
        Ok((link, at, pin))
    }

    pub fn guest(invite: &Invite, wait: Duration) -> Result<Self, Error> {
        let (config, other_host) = tls::client(invite.pin).map_err(Error::Setup)?;
        let (address, secret) = (invite.address, invite.secret);
        Self::spawn(move |shared, answers, contract| async move {
            let endpoint = match Endpoint::client(client_address(address)) {
                Ok(endpoint) => endpoint,
                Err(error) => {
                    let _ = answers.send(Answer::Refused(Error::Setup(error.to_string())));
                    return;
                }
            };
            let answered = std::cell::Cell::new(false);
            let joined = async {
                let door = async {
                    let connection = loop {
                        let error = match endpoint
                            .connect_with(config.clone(), address, "pinch64-room")
                            .map_err(|error| Error::Setup(error.to_string()))?
                            .await
                        {
                            Ok(connection) => break connection,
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
                    };
                    answered.set(true);
                    let offered = ask(&connection, secret).await;
                    let (stream, offer) =
                        offered.ok_or(()).or_else(|()| match refused(&connection) {
                            // It opened its room, or closed its door, before it
                            // came to this guest.
                            Err(Error::Gone(Reason::Left)) => Err(Error::Busy),
                            refused => refused,
                        })?;
                    Ok::<_, Error>((connection, stream, offer))
                };
                let (connection, stream, offer) =
                    tokio::time::timeout(wait, door).await.map_err(|_| {
                        match answered.get() {
                            true => Error::Busy,
                            false => Error::NoAnswer,
                        }
                    })??;
                let _ = answers.send(Answer::Offer(Box::new(offer.clone())));
                // The player's answer, unless it leaves, which drops this.
                let Ok(ours) = contract.await else {
                    return std::future::pending().await;
                };
                let settled = settle(&connection, stream, &offer, &ours);
                let stream = tokio::time::timeout(ADMISSION, settled)
                    .await
                    .map_err(|_| Error::TooLate)??;
                Ok::<_, Error>((connection, stream, offer))
            };
            tokio::select! {
                () = shared.left() => {}
                joined = joined => match joined {
                    Ok((connection, _stream, offer)) => {
                        open(&shared, &answers, offer.ledger(false));
                        play(&connection, &shared).await;
                    }
                    Err(error) => {
                        let _ = answers.send(Answer::Refused(error));
                    }
                }
            }
            farewell(&endpoint).await;
        })
    }

    /// Run `task` on a thread of its own.
    fn spawn<F, T>(task: F) -> Result<Self, Error>
    where
        F: FnOnce(Arc<Shared>, mpsc::Sender<Answer>, oneshot::Receiver<String>) -> T
            + Send
            + 'static,
        T: Future<Output = ()>,
    {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                ledger: None,
                leaving: false,
            }),
            changed: Condvar::new(),
            wake: Notify::new(),
            #[cfg(test)]
            loses: crate::tests::LOSES.get(),
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| Error::Setup(error.to_string()))?;
        let (sender, answers) = mpsc::channel();
        let (accept, accepted) = oneshot::channel();
        let theirs = shared.clone();
        let thread = std::thread::Builder::new()
            .name(String::from("room link"))
            .spawn(move || runtime.block_on(task(theirs, sender, accepted)))
            .map_err(|error| Error::Setup(error.to_string()))?;
        Ok(Self {
            shared,
            answers,
            accept: Mutex::new(Some(accept)),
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
        let accept = self
            .accept
            .lock()
            .expect("never held across a panic")
            .take();
        // A thread that ended has said why.
        let _ = accept.expect("one answer per guest").send(ours.to_text());
    }

    pub fn wake(&self) {
        self.shared.wake.notify_one();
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
async fn farewell(endpoint: &Endpoint) {
    // Connections closed for another reason keep it.
    endpoint.close(LEFT.into(), b"");
    let _ = tokio::time::timeout(CLOSING, endpoint.wait_idle()).await;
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

/// Admit guests one at a time until one agrees, or give `None` when the
/// endpoint no longer works.
async fn welcome(
    endpoint: &Endpoint,
    offer: &Offer,
    secret: [u8; 16],
    answers: &mpsc::Sender<Answer>,
) -> Option<(Connection, (SendStream, RecvStream))> {
    // Strangers connect beside each other, so that a few who stall keep
    // nobody out.
    let mut strangers = JoinSet::new();
    loop {
        tokio::select! {
            Some(incoming) = endpoint.accept() => {
                if strangers.len() >= STRANGERS {
                    incoming.refuse();
                    continue;
                }
                strangers.spawn(tokio::time::timeout(ADMISSION, async move {
                    let connection = incoming.await.ok()?;
                    let mut stream = connection.accept_bi().await.ok()?;
                    let shown = read(&mut stream.1).await?;
                    if !same_secret(&secret, &shown) {
                        connection.close(NOT_INVITED.into(), b"");
                        return None;
                    }
                    Some((connection, stream))
                }));
            }
            Some(admitted) = strangers.join_next() => {
                let Ok(Ok(Some((connection, stream)))) = admitted else {
                    continue;
                };
                let settled = tokio::time::timeout(DECISION, propose(&connection, stream, offer));
                let settled = tokio::select! {
                    settled = settled => settled,
                    never = turn_away(endpoint) => match never {},
                };
                match settled {
                    Ok(Ok(stream)) => return Some((connection, stream)),
                    Ok(Err(error)) => {
                        let _ = answers.send(Answer::Refused(error));
                    }
                    Err(_) => {
                        connection.close(TOO_LATE.into(), b"");
                        let _ = answers.send(Answer::Refused(Error::TooLate));
                    }
                }
            }
            else => return None,
        }
    }
}

/// Refuse whoever comes while the host is busy with a guest or a room.
async fn turn_away(endpoint: &Endpoint) -> Infallible {
    while let Some(incoming) = endpoint.accept().await {
        incoming.refuse();
    }
    // The endpoint no longer works, which its connection reports itself.
    std::future::pending().await
}

/// Whether a guest showed the secret, comparing every byte whatever differs.
fn same_secret(secret: &[u8; 16], shown: &[u8]) -> bool {
    shown.len() == secret.len()
        && secret
            .iter()
            .zip(shown)
            .fold(0, |differs, (a, b)| differs | (a ^ b))
            == 0
}

/// The host's side of the terms: send them and compare the guest's.
async fn propose(
    connection: &Connection,
    (mut send, mut receive): (SendStream, RecvStream),
    offer: &Offer,
) -> Result<(SendStream, RecvStream), Error> {
    let mut message = vec![mask(offer.guest_ports())];
    message.extend(offer.contract().to_text().bytes());
    write(&mut send, &message).await;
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
    write(&mut send, &[0]).await;
    Ok((send, receive))
}

/// The guest's first step: show the secret and read the offer. `None` when
/// the connection has closed.
async fn ask(
    connection: &Connection,
    secret: [u8; 16],
) -> Option<((SendStream, RecvStream), Offer)> {
    let (mut send, mut receive) = connection.open_bi().await.ok()?;
    write(&mut send, &secret).await;
    let message = read(&mut receive).await?;
    let offer = message.split_first().and_then(|(&ports, text)| {
        let guest_ports = std::array::from_fn(|port| ports >> port & 1 == 1);
        Offer::new(contract(text)?, guest_ports)
            .ok()
            .filter(|offer| mask(offer.guest_ports()) == ports)
    });
    if offer.is_none() {
        connection.close(BROKEN.into(), b"");
    }
    Some(((send, receive), offer?))
}

/// The guest's side of the terms: answer with its own contract and hear
/// whether the room opens.
async fn settle(
    connection: &Connection,
    (mut send, mut receive): (SendStream, RecvStream),
    offer: &Offer,
    ours: &str,
) -> Result<(SendStream, RecvStream), Error> {
    write(&mut send, ours.as_bytes()).await;
    let opened = read(&mut receive).await;
    let ours = Contract::parse(ours).expect("a contract writes itself");
    let differences = ours.differences(offer.contract());
    if !differences.is_empty() {
        return Err(Error::Differs(differences));
    }
    match opened.as_deref() {
        Some([0]) => Ok((send, receive)),
        Some(_) => {
            connection.close(BROKEN.into(), b"");
            Err(Error::Gone(Reason::Broken))
        }
        None => refused(connection),
    }
}

/// Why a guest's connection closed before the room opened.
fn refused<T>(connection: &Connection) -> Result<T, Error> {
    let closed_with = |code: u32| {
        matches!(
            connection.close_reason(),
            Some(ConnectionError::ApplicationClosed(close)) if close.error_code == code.into()
        )
    };
    Err(if closed_with(NOT_INVITED) {
        Error::NotInvited
    } else if connection
        .close_reason()
        .is_some_and(|error| turned_away(&error))
    {
        Error::Busy
    } else if closed_with(TOO_LATE) {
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

fn mask(ports: [bool; 4]) -> u8 {
    (0..4).map(|port| u8::from(ports[port]) << port).sum()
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
        ConnectionError::ApplicationClosed(close) if close.error_code == LEFT.into() => {
            Reason::Left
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

/// Exchange entries until either player is gone.
async fn play(connection: &Connection, shared: &Shared) {
    let mut sent = tokio::time::Instant::now();
    #[cfg(test)]
    let mut number = 0;
    let gone = loop {
        let outstanding = shared.lock().ledger.as_ref().expect("open").outstanding();
        let due = tokio::select! {
            datagram = connection.read_datagram() => match datagram {
                Ok(datagram) => {
                    let received = ledger(&mut shared.lock()).receive(&datagram);
                    shared.changed.notify_all();
                    if let Err(why) = received {
                        connection.close(BROKEN.into(), why.as_bytes());
                        break Reason::Broken;
                    }
                    false
                }
                Err(error) => break reason(&error),
            },
            () = shared.wake.notified() => {
                if shared.lock().leaving {
                    return;
                }
                true
            }
            () = tokio::time::sleep_until(sent + RESEND), if outstanding => true,
        };
        if due {
            let datagram = ledger(&mut shared.lock()).datagram();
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
    };
    ledger(&mut shared.lock()).part(gone);
    shared.changed.notify_all();
}
