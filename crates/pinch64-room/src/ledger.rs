// SPDX-License-Identifier: GPL-3.0-or-later

//! One player's record of everybody's controllers, and the datagrams that
//! keep it filled. It knows nothing of sockets, and reads no clock.
//!
//! Entry `e` is what a player's controllers held when request `e` was about
//! to run. It applies at request `e + delay`, on every side, so a request
//! waits only for entries the other players took `delay` requests earlier.
//! The first `delay` requests run with every controller at rest.
//!
//! A guest has a link to the host alone. The host puts entry `e` of all the
//! others into one for each guest, once it has them all. So to a guest the
//! host is one other player with everybody else's ports, and all of them
//! meet what an entry asks or tells at the same request.
//!
//! ```text
//! 0..4  held (u32): the sender holds every entry of the receiver's before this
//! 4..8  first (u32): index of the first entry carried
//! 8     load (u8): how much of the time that its game has the sender's
//!       computer lately needed to run it, in percent, or 0 if it can't say.
//!       A host gives the most of its own and the other guests'
//! 9..11 margin (i16): how many ms the receiver's entries lately arrived
//!       before the sender needed them, negative if it waited, or the least
//!       value if it can't say. A host gives the least of its own and the
//!       other guests', if all can say
//! 11    others (u8): which ports are of guests whose link to the host is
//!       cut (bit 0 is port 1), and in the higher four bits of guests who
//!       are gone. A guest sends 0
//! 12..16 begun (u32): the most entries that the sender knows a player to have
//!       taken, itself included
//! then, per entry:
//!       asks (u8): 1 if the sender asks for a pause here, plus 2 if it asks
//!             for a restart, plus 4 if the host knows here that another
//!             guest's machine did something else than its own
//!       check (u32): what the sender's machine did before this request
//!       for each of the sender's ports in order:
//!             buttons (u16), stick x (i8), stick y (i8)
//! ```
//!
//! # Pauses
//!
//! A pause travels in an entry, so all sides meet it at the same request
//! without another message: after the request that entry applies at, nobody
//! takes the next one. A player resumes by submitting its next entry, and
//! which tells the others to go on. The host can pass that entry on only with
//! those of all the others, who may still stand still. So a datagram also
//! says how far the first player has got. Entries up to the paused request
//! were taken before their player could know of the pause, so a pause asked
//! for in one of them is the same pause, and is not made again.
//!
//! # Restarts
//!
//! A restart travels and counts in the same way. After the request that its
//! entry applies at, all sides start their machine again and go on with the
//! next request. The entries on the way then are for the new start.
//!
//! # Checks
//!
//! Each entry says in short what its player's machine did up to then. All
//! sides apply the same entries at the same request, so all notice there
//! that their machines differ.
//!
//! # A guest that is gone
//!
//! From the first entry that the host does not have of it, the host puts its
//! controllers at rest into the others' entries, and does so itself.
//!
//! Integers are little-endian. Every datagram carries all entries the
//! receiver is not known to hold, so a later one makes up for a lost one,
//! and none leaves a gap.

use std::collections::VecDeque;
use std::time::Instant;

use pinch64_core::ControllerState;

use crate::{Asked, Reason};

/// The longest input delay a room runs with.
pub const MAX_DELAY: u32 = 15;

/// The most entries one datagram carries, and how far past the receiver's
/// first needed entry it can reach. A player that submitted entry `e` had
/// taken request `e - 1`, so it held the other's entry `e - 1 - delay`. The
/// other had then taken request `e - 2 - delay`, so the first entry it still
/// needed was at least `e - 1 - 2 * delay`: up to `e`, `2 * delay + 2` of them.
/// What a host puts together for a guest is never ahead of its own entries.
const WINDOW: u32 = 2 * MAX_DELAY + 2;
const HEADER: usize = 16;
/// The margin of a player that can't say.
const NO_MARGIN: i16 = i16::MIN;
const PAD: usize = 4;
/// What an entry has before its ports.
const HEAD: usize = 1 + 4;

type Pads = [ControllerState; 4];
type Ports = [bool; 4];

#[derive(Clone, Copy)]
struct Entry {
    pads: Pads,
    pause: bool,
    restart: bool,
    check: u32,
    /// From a host: another guest's check is not the host's.
    differs: bool,
}

/// The player at the other end of a link. For a guest that is the host, with
/// everybody else behind it.
pub struct Peer {
    /// The ports whose controllers come from there.
    ports: Ports,
    /// Entries put together for it.
    given: u32,
    /// Those it is not known to hold, up to the last.
    unacked: VecDeque<Entry>,
    /// Its entries from the first not yet applied.
    remote: VecDeque<Entry>,
    /// When each of `remote` arrived.
    arrivals: VecDeque<Instant>,
    /// Entries arrived since the last datagram told what is held.
    ack_owed: bool,
    /// Entries were put together since the last datagram.
    fresh: bool,
    /// How busy its computer said it is, and how early it gets entries. See
    /// the datagram.
    load: u8,
    margin: Option<i16>,
    /// What a host said of the other guests' ports.
    others_away: Ports,
    others_gone: Ports,
    /// The most entries that it knows a player to have taken.
    begun: u32,
    /// The link is cut, and can come back until this player goes on without it.
    pub away: bool,
    /// Why it is gone.
    pub gone: Option<Reason>,
}

impl Peer {
    /// Its entry for a request can still come.
    fn owes(&self) -> bool {
        self.remote.is_empty() && self.gone.is_none()
    }
}

pub struct Ledger {
    connected: Ports,
    pub peers: Vec<Peer>,
    pub delay: u32,
    /// Entries this player took.
    submitted: u32,
    /// Requests whose controllers were handed out.
    taken: u32,
    /// This player's entries not yet applied, up to the last submitted.
    local: VecDeque<Entry>,
    /// When the last of the others' entries of the last taken request arrived.
    pub arrival: Option<Instant>,
    /// The next entry asks for a pause.
    pub pause: bool,
    /// The last request the players paused after, and who asked.
    paused: Option<(u32, Asked)>,
    /// The next entry asks for a restart.
    pub restart: bool,
    /// The last request the machines started again after, and who asked.
    restarted: Option<(u32, Asked)>,
    /// How many requests they paused after.
    pub pauses: u32,
    /// How busy this player's computer is, and how early it gets the others'
    /// entries. See the datagram.
    pub load: u8,
    pub margin: Option<i16>,
    /// The first request that ran without the controllers of a player at the
    /// other end of a link.
    pub rests_from: Option<u32>,
    /// The first request before which two machines differed.
    pub parted: Option<u32>,
}

impl Ledger {
    /// The record of a player with a link to each of `peers`, given by the
    /// ports that come from there. The other connected ports are its own.
    /// Only a host has more than one.
    pub fn new(connected: Ports, peers: &[Ports], delay: u32) -> Self {
        assert!(delay <= MAX_DELAY, "a delay a datagram can cover");
        let peer = |&ports: &Ports| Peer {
            ports,
            given: 0,
            unacked: VecDeque::new(),
            remote: VecDeque::new(),
            arrivals: VecDeque::new(),
            ack_owed: false,
            fresh: false,
            load: 0,
            margin: None,
            others_away: [false; 4],
            others_gone: [false; 4],
            begun: 0,
            away: false,
            gone: None,
        };
        Self {
            connected,
            peers: peers.iter().map(peer).collect(),
            delay,
            submitted: 0,
            taken: 0,
            local: VecDeque::new(),
            arrival: None,
            pause: false,
            paused: None,
            restart: false,
            restarted: None,
            pauses: 0,
            load: 0,
            margin: None,
            rests_from: None,
            parted: None,
        }
    }

    fn ours(&self, port: usize) -> bool {
        self.connected[port] && !self.peers.iter().any(|peer| peer.ports[port])
    }

    /// The first entry not yet applied.
    fn needed(&self) -> u32 {
        self.taken.saturating_sub(self.delay)
    }

    /// Every entry of this peer's before this has arrived.
    fn held(&self, peer: usize) -> u32 {
        self.needed() + self.peers[peer].remote.len() as u32
    }

    /// Record this player's controllers for the next request, and what its
    /// machine did before.
    pub fn submit(&mut self, pads: Pads, check: u32) {
        assert_eq!(
            self.submitted, self.taken,
            "one entry per request, before its controllers are taken"
        );
        let stood = self.paused().is_some();
        self.submitted += 1;
        self.local.push_back(Entry {
            pads,
            pause: std::mem::take(&mut self.pause),
            restart: std::mem::take(&mut self.restart),
            check,
            differs: false,
        });
        self.give();
        self.resumed(stood);
    }

    /// Let the others know at once if a pause is over that this player `stood`
    /// in.
    fn resumed(&mut self, stood: bool) {
        if stood && self.paused().is_none() {
            for peer in self.peers.iter_mut().filter(|peer| peer.gone.is_none()) {
                peer.fresh = true;
            }
        }
    }

    /// The most entries that a player is known to have taken.
    fn begun(&self) -> u32 {
        let known = |peer: usize| self.held(peer).max(self.peers[peer].begun);
        let others = (0..self.peers.len()).map(known).max();
        others.unwrap_or(0).max(self.submitted)
    }

    /// Put together every entry for the others that is complete by now. All
    /// of them are before this player applies them itself.
    fn give(&mut self) {
        let needed = self.needed();
        for to in 0..self.peers.len() {
            while self.peers[to].gone.is_none() && self.peers[to].given < self.submitted {
                let at = (self.peers[to].given - needed) as usize;
                let mut entry = self.local[at];
                let mut others = self
                    .peers
                    .iter()
                    .enumerate()
                    .filter(|&(from, _)| from != to);
                let complete = others.all(|(_, from)| match from.remote.get(at) {
                    Some(theirs) => {
                        for (pad, port) in entry.pads.iter_mut().zip(0..) {
                            if from.ports[port] {
                                *pad = theirs.pads[port];
                            }
                        }
                        entry.pause |= theirs.pause;
                        entry.restart |= theirs.restart;
                        entry.differs |= theirs.check != entry.check;
                        true
                    }
                    None => {
                        for (pad, port) in entry.pads.iter_mut().zip(0..) {
                            if from.ports[port] {
                                *pad = ControllerState::default();
                            }
                        }
                        from.gone.is_some()
                    }
                });
                if !complete {
                    break;
                }
                let to = &mut self.peers[to];
                to.unacked.push_back(entry);
                to.given += 1;
                to.fresh = true;
            }
        }
    }

    /// Who asked for the pause the players stand in, until one submits its
    /// next entry.
    pub fn paused(&self) -> Option<Asked> {
        let (request, asked) = self.paused?;
        let next = request + 1;
        (self.taken == next && self.begun() <= next).then_some(asked)
    }

    /// Who asked for the machines to start again after the last request that
    /// was taken, if anybody.
    pub fn restarted(&self) -> Option<Asked> {
        let (request, asked) = self.restarted?;
        (self.taken == request + 1).then_some(asked)
    }

    /// The controllers of the next request, or `None` until the entry of
    /// every other player arrives. The ports of one who is gone rest once its
    /// entries run out.
    pub fn take(&mut self) -> Option<[Option<ControllerState>; 4]> {
        assert_eq!(
            self.submitted,
            self.taken + 1,
            "this request's own entry comes first"
        );
        let mut ports = self.connected.map(|on| on.then(ControllerState::default));
        if self.taken >= self.delay {
            if self.peers.iter().any(Peer::owes) {
                return None;
            }
            let local = self.local.pop_front().expect("submitted before");
            for (port, state) in ports.iter_mut().enumerate() {
                if self.ours(port) {
                    *state = Some(local.pads[port]);
                }
            }
            let entry = self.taken - self.delay;
            let (mut pause, mut restart) = (false, false);
            self.arrival = None;
            for peer in &mut self.peers {
                self.arrival = self.arrival.max(peer.arrivals.pop_front());
                let Some(remote) = peer.remote.pop_front() else {
                    self.rests_from.get_or_insert(self.taken);
                    continue;
                };
                for (port, state) in ports.iter_mut().enumerate() {
                    if peer.ports[port] {
                        *state = Some(remote.pads[port]);
                    }
                }
                if remote.check != local.check || remote.differs {
                    self.parted.get_or_insert(entry);
                }
                pause |= remote.pause;
                restart |= remote.restart;
            }
            // An entry up to the last time one came asked for that one.
            let comes = |here: bool, there: bool, last: Option<(u32, Asked)>| {
                let asked = match (here, there) {
                    (true, _) => Asked::Here,
                    (false, true) => Asked::There,
                    (false, false) => return None,
                };
                last.is_none_or(|(request, _)| entry > request)
                    .then_some((self.taken, asked))
            };
            let pause = comes(local.pause, pause, self.paused);
            let restart = comes(local.restart, restart, self.restarted);
            // Each is also the one that was still to be asked for.
            if pause.is_some() {
                self.paused = pause;
                self.pauses += 1;
                self.pause = false;
            }
            if restart.is_some() {
                self.restarted = restart;
                self.restart = false;
            }
        }
        self.taken += 1;
        Some(ports)
    }

    /// After how many requests, counted from the start, all machines were
    /// still the same as far as this one knows. Each has said so. Once the
    /// other players are gone, this machine is the only one that goes on.
    pub fn agreed(&self) -> u32 {
        // An entry that matches speaks for the requests before its own.
        if let Some(entry) = self.parted {
            return entry.saturating_sub(1);
        }
        let with = |peer: &Peer| {
            let mut both = self.local.iter().zip(&peer.remote);
            match both.position(|(local, remote)| local.check != remote.check || remote.differs) {
                Some(same) => (self.needed() + same as u32).saturating_sub(1),
                // It was ahead, and its next entry still has to be compared.
                None if peer.gone.is_some() && peer.remote.len() <= self.local.len() => self.taken,
                None => {
                    let same = self.local.len().min(peer.remote.len()) as u32;
                    (self.needed() + same).saturating_sub(1)
                }
            }
        };
        self.peers.iter().map(with).min().unwrap_or(self.taken)
    }

    /// Whether this peer may lack an entry or an answer.
    pub fn outstanding(&self, peer: usize) -> bool {
        // It can still stand in the last pause, and not know that it is over.
        let stands = self.paused.is_some_and(|(request, _)| {
            self.held(peer) <= request + 1 && self.begun() > request + 1
        });
        let peer = &self.peers[peer];
        peer.gone.is_none() && (stands || peer.ack_owed || !peer.unacked.is_empty())
    }

    /// Whether this peer has not been sent an entry yet, or that a pause is
    /// over.
    pub fn fresh(&self, peer: usize) -> bool {
        self.peers[peer].fresh
    }

    /// Whether every player whose entry the next request still lacks has all
    /// that this one can give it. The way to it is then not what is late.
    pub fn flushed(&self) -> bool {
        let late = |peer: &&Peer| peer.owes() || self.peers.len() == 1;
        self.peers
            .iter()
            .filter(late)
            .all(|peer| peer.unacked.is_empty())
    }

    /// Whether nobody waits for something that this player still can give it.
    pub fn settled(&self) -> bool {
        // Without the entries of one whose link is cut, the others' stay
        // incomplete.
        let cut = self.away();
        self.peers.iter().all(|peer| {
            peer.away
                || peer.gone.is_some()
                || peer.unacked.is_empty() && (cut || peer.given == self.submitted)
        })
    }

    /// Whether this peer's link is there and the next request still lacks its
    /// entry. It was long given all that it needs to send that, so no other
    /// peer keeps it.
    pub fn lacks(&self, peer: usize) -> bool {
        let peer = &self.peers[peer];
        self.submitted > self.taken && self.taken >= self.delay && peer.owes() && !peer.away
    }

    /// Whether this player's link to another one is cut.
    pub fn away(&self) -> bool {
        self.peers.iter().any(|peer| peer.away)
    }

    /// Why the other players are gone, once nobody is left.
    pub fn gone(&self) -> Option<Reason> {
        let mut reasons = self.peers.iter().map(|peer| peer.gone);
        let last = reasons.clone().next_back()?;
        reasons.all(|reason| reason.is_some()).then_some(last?)
    }

    /// The ports of every player for whom `own` holds at this end of its link,
    /// and what the host says of the `others`.
    fn ports_where(&self, own: fn(&Peer) -> bool, others: fn(&Peer) -> &Ports) -> Ports {
        std::array::from_fn(|port| {
            self.peers
                .iter()
                .any(|peer| own(peer) && peer.ports[port] || others(peer)[port])
        })
    }

    /// The ports of the players at the other ends of the links that `are` so.
    pub fn ports_of(&self, are: impl Fn(usize) -> bool) -> Ports {
        std::array::from_fn(|port| {
            (0..self.peers.len()).any(|at| self.peers[at].ports[port] && are(at))
        })
    }

    /// The ports of the players whose link is cut.
    pub fn away_ports(&self) -> Ports {
        self.ports_where(|peer| peer.away, |peer| &peer.others_away)
    }

    /// The ports of the players who are gone.
    pub fn gone_ports(&self) -> Ports {
        self.ports_where(|peer| peer.gone.is_some(), |peer| &peer.others_gone)
    }

    /// The players at the other ends who are not gone, without `but`.
    fn present(&self, but: Option<usize>) -> impl Iterator<Item = &Peer> {
        self.peers
            .iter()
            .enumerate()
            .filter(move |&(at, peer)| Some(at) != but && peer.gone.is_none())
            .map(|(_, peer)| peer)
    }

    /// How busy the busiest of the other computers is, or 0 if none can say.
    pub fn their_load(&self) -> u8 {
        self.present(None).map(|peer| peer.load).max().unwrap_or(0)
    }

    /// How early the others get the entries they wait for longest: the least of
    /// them, if all can say.
    pub fn their_margin(&self) -> Option<i16> {
        self.present(None).map(|peer| peer.margin).min().flatten()
    }

    /// What this peer needs to know now.
    pub fn datagram(&mut self, to: usize) -> Vec<u8> {
        let load = self.present(Some(to)).map(|peer| peer.load);
        let load = load.fold(self.load, u8::max);
        // `None` is the least.
        let margin = self.present(Some(to)).map(|peer| peer.margin);
        let margin = margin.fold(self.margin, Option::min);
        let mask = |ports: Ports| (0..4).map(|port| u8::from(ports[port]) << port).sum::<u8>();
        let others = if self.peers.len() > 1 {
            mask(self.away_ports()) | mask(self.gone_ports()) << 4
        } else {
            0
        };
        let (held, begun) = (self.held(to), self.begun());
        let sent: [bool; 4] =
            std::array::from_fn(|port| self.connected[port] && !self.peers[to].ports[port]);
        let peer = &mut self.peers[to];
        peer.ack_owed = false;
        peer.fresh = false;
        let mut datagram = Vec::with_capacity(HEADER + peer.unacked.len() * (HEAD + PAD * 4));
        datagram.extend(held.to_le_bytes());
        datagram.extend((peer.given - peer.unacked.len() as u32).to_le_bytes());
        datagram.push(load);
        datagram.extend(margin.unwrap_or(NO_MARGIN).to_le_bytes());
        datagram.push(others);
        datagram.extend(begun.to_le_bytes());
        for entry in &peer.unacked {
            datagram.push(
                u8::from(entry.pause) | u8::from(entry.restart) << 1 | u8::from(entry.differs) << 2,
            );
            datagram.extend(entry.check.to_le_bytes());
            for (pad, _) in entry.pads.iter().zip(sent).filter(|&(_, sent)| sent) {
                datagram.extend(pad.buttons.to_le_bytes());
                datagram.extend([pad.x as u8, pad.y as u8]);
            }
        }
        datagram
    }

    /// Read what this peer sent, which arrived at `now`. An error is
    /// something no player running this protocol sends, and changes nothing.
    pub fn receive(
        &mut self,
        from: usize,
        datagram: &[u8],
        now: Instant,
    ) -> Result<(), &'static str> {
        let word = |at: usize| {
            let bytes = datagram.get(at..at + 4).ok_or("a short datagram")?;
            Ok::<_, &'static str>(u32::from_le_bytes(bytes.try_into().expect("4 bytes")))
        };
        let (acknowledged, first) = (word(0)?, word(4)?);
        let theirs = self.peers[from].ports;
        let entry = HEAD + PAD * theirs.iter().filter(|&&theirs| theirs).count();
        let begun = word(12)?;
        let &[load, low, high, others] = datagram
            .get(8..12)
            .and_then(|bytes| bytes.as_array())
            .ok_or("a short datagram")?;
        let entries = &datagram[HEADER..];
        if !entries.len().is_multiple_of(entry) {
            return Err("a datagram that ends within an entry");
        }
        let count = entries.len() / entry;
        if count > WINDOW as usize {
            return Err("more entries than a room can owe");
        }
        if acknowledged > self.peers[from].given {
            return Err("an answer to entries that were never sent");
        }
        let held = self.held(from);
        if first > held {
            return Err("a gap between entries");
        }
        // Only a host has news of others.
        let relays = self.peers.len() > 1;
        let known = if relays { 3 } else { 7 };
        if entries.iter().step_by(entry).any(|&asks| asks > known) {
            return Err("an entry that asks for something unknown");
        }
        let of = |bits: u8| std::array::from_fn(|port| bits >> port & 1 == 1);
        let (away, gone): (Ports, Ports) = (of(others), of(others >> 4));
        if (0..4).any(|port| (away[port] || gone[port]) && (relays || !theirs[port])) {
            return Err("news of a port that is not the sender's");
        }
        // `first` is at most `held` and `count` at most `WINDOW`.
        let end = first.saturating_add(count as u32);
        if end.max(begun) > self.needed() + WINDOW {
            return Err("entries further ahead than a room can run");
        }
        // Whoever submits an entry had taken the request before it, so it held
        // this player's entry `delay` before that one. This also bounds what a
        // host tells the others, and what it keeps for this peer.
        if end > acknowledged + self.delay + 1 {
            return Err("entries that were taken without this player's");
        }
        // A guest knows of the others only what this host told it.
        if relays && begun > end.max(self.begun()) {
            return Err("news of an entry that nobody took");
        }
        let stood = self.paused().is_some();
        let peer = &mut self.peers[from];
        peer.begun = peer.begun.max(begun);
        // An older datagram that arrives late acknowledges less.
        while peer.given - (peer.unacked.len() as u32) < acknowledged {
            peer.unacked.pop_front();
        }
        peer.load = load;
        peer.margin = Some(i16::from_le_bytes([low, high])).filter(|&it| it != NO_MARGIN);
        peer.others_away = away;
        // Nobody who is gone comes back, but an older datagram can.
        for (known, gone) in peer.others_gone.iter_mut().zip(gone) {
            *known |= gone;
        }
        peer.ack_owed |= count > 0;
        for index in held.max(first)..end {
            let at = (index - first) as usize * entry;
            let mut words = entries[at + 1..at + entry].as_chunks::<4>().0.iter();
            let check = words.next().expect("the head of an entry");
            let pads = std::array::from_fn(|port| match theirs[port] {
                true => {
                    let pad = words.next().expect("one state per port");
                    ControllerState {
                        buttons: u16::from_le_bytes([pad[0], pad[1]]),
                        x: pad[2] as i8,
                        y: pad[3] as i8,
                    }
                }
                false => ControllerState::default(),
            });
            peer.remote.push_back(Entry {
                pads,
                pause: entries[at] & 1 != 0,
                restart: entries[at] & 2 != 0,
                check: u32::from_le_bytes(*check),
                differs: entries[at] & 4 != 0,
            });
            peer.arrivals.push_back(now);
        }
        self.give();
        self.resumed(stood);
        Ok(())
    }

    /// This peer is gone. The entries that arrived still apply.
    pub fn part(&mut self, peer: usize, reason: Reason) {
        let gone = &mut self.peers[peer];
        gone.away = false;
        // Nobody is left to say that they are back.
        gone.others_away = [false; 4];
        gone.gone.get_or_insert(reason);
        gone.unacked.clear();
        gone.ack_owed = false;
        gone.fresh = false;
        self.give();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::noise::Noise;

    const ALL: [bool; 4] = [true; 4];
    const SECOND_AND_FOURTH: [bool; 4] = [false, true, false, true];
    const FIRST_AND_THIRD: [bool; 4] = [true, false, true, false];

    /// The controllers of a request, whether a pause or a restart follows it,
    /// and from where on two machines are known to differ.
    type Seen = ([Option<ControllerState>; 4], bool, bool, Option<u32>);

    /// A state that names its player, port and entry.
    fn pads(player: u16, entry: u32) -> Pads {
        std::array::from_fn(|port| ControllerState {
            buttons: player << 12 | (port as u16) << 8 | entry as u16 & 0xff,
            x: entry as i8,
            y: port as i8,
        })
    }

    fn pair(delay: u32) -> [Ledger; 2] {
        [
            Ledger::new(ALL, &[SECOND_AND_FOURTH], delay),
            Ledger::new(ALL, &[FIRST_AND_THIRD], delay),
        ]
    }

    /// What request `request` must run with, worked out from the rule.
    fn expected(request: u32, delay: u32) -> [Option<ControllerState>; 4] {
        std::array::from_fn(|port| {
            Some(match request.checked_sub(delay) {
                Some(entry) => pads(port as u16 % 2, entry)[port],
                None => ControllerState::default(),
            })
        })
    }

    /// SplitMix64: a fixed, spread-out choice per step.
    fn mix(step: u64) -> u64 {
        let mut z = step.wrapping_add(0x9e37_79b9_7f4a_7c15);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    #[test]
    fn both_players_run_the_same_controllers_over_a_bad_link() {
        for delay in [0, 1, 2, 7, MAX_DELAY] {
            for seed in 0..40 {
                let mut players = pair(delay);
                let mut ran = [0u32; 2];
                // Datagrams on the way to each player, in any order.
                let mut way: [Vec<Vec<u8>>; 2] = Default::default();
                let mut step = seed << 32;
                while ran.iter().any(|&ran| ran < 200) {
                    step += 1;
                    let choice = mix(step);
                    let me = (choice & 1) as usize;
                    match (choice >> 1) % 4 {
                        // Runs of one player, so that it gets as far ahead
                        // as it can.
                        0 | 1 => {
                            for _ in 0..(choice >> 8) % 40 {
                                if players[me].submitted == players[me].taken {
                                    let entry = players[me].submitted;
                                    players[me].submit(pads(me as u16, entry), entry);
                                }
                                let Some(ports) = players[me].take() else {
                                    break;
                                };
                                assert_eq!(ports, expected(ran[me], delay));
                                ran[me] += 1;
                            }
                            let datagram = players[me].datagram(0);
                            // Two of five are lost.
                            if (choice >> 16) % 5 > 1 {
                                way[1 - me].push(datagram);
                            }
                        }
                        _ if way[me].is_empty() => {}
                        _ => {
                            let at = (choice >> 8) as usize % way[me].len();
                            // Some arrive twice.
                            let datagram = if (choice >> 40).is_multiple_of(4) {
                                way[me][at].clone()
                            } else {
                                way[me].swap_remove(at)
                            };
                            players[me].receive(0, &datagram, Instant::now()).unwrap();
                        }
                    }
                    assert!(step & 0xffff_ffff < 1_000_000, "stuck at {ran:?}");
                }
                assert!(players.iter().all(|player| player.rests_from.is_none()));
                assert!(players.iter().all(|player| player.parted.is_none()));
            }
        }
    }

    /// Only a player who has asked for its next request waits for another one.
    #[test]
    fn a_player_lacks_an_entry_once_it_waits_for_it() {
        for delay in [0, 2] {
            let [mut ours, mut theirs] = pair(delay);
            for request in 0..delay {
                ours.submit(pads(0, request), 0);
                assert!(!ours.lacks(0));
                assert!(ours.take().is_some());
            }
            assert!(!ours.lacks(0));
            ours.submit(pads(0, delay), 0);
            assert!(ours.lacks(0) && ours.take().is_none());
            ours.peers[0].away = true;
            assert!(!ours.lacks(0));
            ours.peers[0].away = false;
            theirs.submit(pads(1, 0), 0);
            ours.receive(0, &theirs.datagram(0), Instant::now())
                .unwrap();
            assert!(!ours.lacks(0));
            assert!(ours.take().is_some() && !ours.lacks(0));
            ours.submit(pads(0, delay + 1), 0);
            assert!(ours.lacks(0));
            ours.part(0, Reason::Lost);
            assert!(!ours.lacks(0));
        }
    }

    #[test]
    fn both_players_pause_after_the_same_requests_over_a_bad_link() {
        for delay in [0, 1, 2, 7, MAX_DELAY] {
            for seed in 0..60 {
                let mut players = pair(delay);
                // The requests each player stood still after.
                let mut stops: [Vec<u32>; 2] = Default::default();
                // The entries that asked for a pause.
                let mut asked: [Vec<u32>; 2] = Default::default();
                let mut way: [Vec<Vec<u8>>; 2] = Default::default();
                let mut step = seed << 32 | 1 << 31;
                while players.iter().any(|player| player.taken < 200) {
                    step += 1;
                    let choice = mix(step);
                    let me = (choice & 1) as usize;
                    let player = &mut players[me];
                    match (choice >> 1) % 4 {
                        0 | 1 => {
                            for _ in 0..(choice >> 8) % 40 {
                                // Whoever finds the game paused resumes it
                                // sooner or later.
                                if player.paused().is_some() && !(choice >> 20).is_multiple_of(4) {
                                    break;
                                }
                                if player.submitted == player.taken {
                                    let entry = player.submitted;
                                    if mix(step ^ u64::from(entry) << 40).is_multiple_of(16) {
                                        player.pause = true;
                                        asked[me].push(entry);
                                    }
                                    player.submit(pads(me as u16, entry), entry);
                                }
                                let Some(ports) = player.take() else {
                                    break;
                                };
                                let request = player.taken - 1;
                                assert_eq!(ports, expected(request, delay));
                                if player.paused.is_some_and(|(at, _)| at == request) {
                                    stops[me].push(request);
                                }
                            }
                            let datagram = player.datagram(0);
                            if (choice >> 16) % 5 > 1 {
                                way[1 - me].push(datagram);
                            }
                        }
                        _ if way[me].is_empty() => {}
                        _ => {
                            let at = (choice >> 8) as usize % way[me].len();
                            let datagram = way[me].swap_remove(at);
                            player.receive(0, &datagram, Instant::now()).unwrap();
                        }
                    }
                    assert!(step & 0x7fff_ffff < 1_000_000, "stuck");
                }
                let [ours, theirs] = &stops;
                // Worked out from who asked when: an entry up to the last
                // stop asks for that one.
                let mut stops: Vec<u32> = Vec::new();
                for entry in 0..200 - delay {
                    if asked.iter().any(|asked| asked.contains(&entry))
                        && stops.last().is_none_or(|&stop| entry > stop)
                    {
                        stops.push(entry + delay);
                    }
                }
                assert!(stops.len() > 2);
                for run in [ours, theirs] {
                    assert_eq!(run[..stops.len()], stops, "delay {delay}");
                }
            }
        }
    }

    #[test]
    fn both_players_notice_at_the_same_request_that_their_machines_differ() {
        for delay in [0, 2, MAX_DELAY] {
            let mut players = pair(delay);
            for request in 0..40 {
                for (me, player) in players.iter_mut().enumerate() {
                    // Something else happened to one of them, for once.
                    let did = if (me, request) == (1, 7) {
                        100
                    } else {
                        request
                    };
                    player.submit(pads(me as u16, request), did);
                    // Nothing says yet what the last request did.
                    let known = if request > 7 {
                        6
                    } else {
                        request.saturating_sub(1)
                    };
                    assert_eq!(player.agreed(), known);
                }
                for me in 0..2 {
                    let datagram = players[me].datagram(0);
                    players[1 - me]
                        .receive(0, &datagram, Instant::now())
                        .unwrap();
                }
                for player in &mut players {
                    assert_eq!(player.take(), Some(expected(request, delay)));
                    assert_eq!(player.parted, (request >= 7 + delay).then_some(7));
                    // The entries tell it before they apply.
                    assert_eq!(player.agreed(), request.min(6));
                }
            }
        }
    }

    #[test]
    fn what_a_player_said_before_it_left_still_counts() {
        for delay in [0, 1, 2, MAX_DELAY] {
            // The second player gets as far ahead as it can, from request 20
            // on, and leaves. It differs after `differs` requests, if at all.
            for differs in [None]
                .into_iter()
                .chain((0..=delay).map(|past| Some(20 + past)))
            {
                let [mut stays, mut leaves] = pair(delay);
                for request in 0..20 {
                    stays.submit(pads(0, request), request);
                    leaves.submit(pads(1, request), request);
                    leaves
                        .receive(0, &stays.datagram(0), Instant::now())
                        .unwrap();
                    stays
                        .receive(0, &leaves.datagram(0), Instant::now())
                        .unwrap();
                    stays.take().unwrap();
                    leaves.take().unwrap();
                }
                for request in 20.. {
                    let did = request
                        + if differs.is_some_and(|at| request >= at) {
                            1000
                        } else {
                            0
                        };
                    leaves.submit(pads(1, request), did);
                    if leaves.take().is_none() {
                        assert_eq!(request, 20 + delay);
                        break;
                    }
                }
                stays
                    .receive(0, &leaves.datagram(0), Instant::now())
                    .unwrap();
                stays.part(0, Reason::Left);
                let mut before = 0;
                for request in 20..60 {
                    stays.submit(pads(0, request), request);
                    stays.take().unwrap();
                    let agreed = stays.agreed();
                    assert!(before <= agreed, "never taken back");
                    before = agreed;
                    match differs {
                        Some(at) => assert!(agreed < at),
                        None if request >= 20 + delay => assert_eq!(agreed, request + 1),
                        None => assert!(agreed >= request),
                    }
                }
                assert_eq!(stays.parted, differs);
                if let Some(at) = differs {
                    assert_eq!(before, at - 1);
                }
            }
        }
    }

    #[test]
    fn a_pause_holds_both_until_either_goes_on() {
        for delay in [0, 2] {
            for (asks, resumes) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                let mut players = pair(delay);
                let exchange = |players: &mut [Ledger; 2]| {
                    for me in 0..2 {
                        let datagram = players[me].datagram(0);
                        players[1 - me]
                            .receive(0, &datagram, Instant::now())
                            .unwrap();
                    }
                };
                let submit = |players: &mut [Ledger; 2], me: usize| {
                    let entry = players[me].submitted;
                    players[me].submit(pads(me as u16, entry), entry);
                };
                players[asks].pause = true;
                for request in 0..=delay {
                    for me in 0..2 {
                        assert_eq!(players[me].paused(), None);
                        submit(&mut players, me);
                    }
                    exchange(&mut players);
                    // The other one asks too, just before the pause lands.
                    players[1 - asks].pause = request == delay;
                    for player in &mut players {
                        assert_eq!(player.take(), Some(expected(request, delay)));
                    }
                }
                assert!(!players[1 - asks].pause);
                exchange(&mut players);
                assert_eq!(players[asks].paused(), Some(Asked::Here));
                assert_eq!(players[1 - asks].paused(), Some(Asked::There));
                submit(&mut players, resumes);
                assert_eq!(players[resumes].paused(), None);
                assert!(players[1 - resumes].paused().is_some());
                exchange(&mut players);
                assert_eq!(players[1 - resumes].paused(), None);
                submit(&mut players, 1 - resumes);
                exchange(&mut players);
                for player in &mut players {
                    assert_eq!(player.take(), Some(expected(delay + 1, delay)));
                    assert_eq!(player.paused(), None);
                }
            }
        }
    }

    /// Both ask often and out of step. Each player's restarts come after the
    /// requests worked out from the entries that asked.
    #[test]
    fn both_players_restart_after_the_same_requests() {
        for delay in [0, 2, MAX_DELAY] {
            let asks = |me: usize, entry: u32| {
                mix(u64::from(entry) << 8 | me as u64).is_multiple_of([7, 11][me])
            };
            let mut comes: Vec<(u32, [Asked; 2])> = Vec::new();
            for entry in 0..200 {
                let asked = match (asks(0, entry), asks(1, entry)) {
                    (true, true) => [Asked::Here; 2],
                    (true, false) => [Asked::Here, Asked::There],
                    (false, true) => [Asked::There, Asked::Here],
                    (false, false) => continue,
                };
                if comes.last().is_none_or(|&(last, _)| entry > last) {
                    comes.push((entry + delay, asked));
                }
            }
            assert!(comes.len() > 5);
            let mut players = pair(delay);
            for request in 0..200 {
                for (me, player) in players.iter_mut().enumerate() {
                    // A pause goes its own way.
                    player.pause = request == 50;
                    player.restart = asks(me, request);
                    player.submit(pads(me as u16, request), request);
                }
                for me in 0..2 {
                    let datagram = players[me].datagram(0);
                    players[1 - me]
                        .receive(0, &datagram, Instant::now())
                        .unwrap();
                }
                let now = comes.iter().find(|&&(at, _)| at == request);
                for (me, player) in players.iter_mut().enumerate() {
                    assert_eq!(player.take(), Some(expected(request, delay)));
                    assert_eq!(player.restarted(), now.map(|(_, asked)| asked[me]));
                    let paused = (request == 50 + delay).then_some(Asked::Here);
                    assert_eq!(player.paused(), paused);
                }
            }
        }
    }

    #[test]
    fn a_restart_asked_for_as_one_comes_is_that_one() {
        let mut players = pair(1);
        for request in 0..6 {
            for me in 0..2 {
                players[me].restart |= (me, request) == (0, 1);
                players[me].submit(pads(me as u16, request), request);
                let datagram = players[me].datagram(0);
                players[1 - me]
                    .receive(0, &datagram, Instant::now())
                    .unwrap();
            }
            // Not sent yet, and before this player can see the one that comes.
            players[1].restart |= request == 2;
            for (me, player) in players.iter_mut().enumerate() {
                player.take().unwrap();
                let asked = [Asked::Here, Asked::There][me];
                assert_eq!(player.restarted(), (request == 2).then_some(asked));
            }
        }
    }

    #[test]
    fn a_player_can_get_a_whole_window_ahead() {
        // The bound the receiver enforces is one an honest player reaches.
        let [mut host, mut guest] = pair(MAX_DELAY);
        let run = |player: &mut Ledger, me: u16| {
            loop {
                if player.submitted == player.taken {
                    player.submit(pads(me, player.submitted), player.submitted);
                }
                if player.take().is_none() {
                    break;
                }
            }
        };
        run(&mut host, 0);
        guest.receive(0, &host.datagram(0), Instant::now()).unwrap();
        run(&mut guest, 1);
        // The host now holds the guest's entries, and gets as far as it can
        // while the guest hears nothing.
        host.receive(0, &guest.datagram(0), Instant::now()).unwrap();
        run(&mut host, 0);
        let datagram = host.datagram(0);
        assert_eq!(guest.taken, 2 * MAX_DELAY + 1);
        guest.receive(0, &datagram, Instant::now()).unwrap();
        run(&mut guest, 1);
        assert!(guest.taken > 2 * MAX_DELAY + 1);
    }

    #[test]
    fn a_player_who_left_rests_after_its_last_entry() {
        let [mut host, mut guest] = pair(2);
        for entry in 0..3 {
            guest.submit(pads(1, entry), entry);
            host.submit(pads(0, entry), entry);
            if entry < 2 {
                assert!(guest.take().is_some());
                assert_eq!(host.take(), Some(expected(entry, 2)));
            }
        }
        host.receive(0, &guest.datagram(0), Instant::now()).unwrap();
        host.part(0, Reason::Left);
        assert!(!host.outstanding(0));
        // The guest's entries 0 to 2 apply at requests 2 to 4.
        for request in 2..8 {
            if request > 2 {
                host.submit(pads(0, request), request);
            }
            let mut ports = expected(request, 2);
            if request > 4 {
                ports[1] = Some(ControllerState::default());
                ports[3] = ports[1];
            }
            assert_eq!(host.take(), Some(ports), "{request}");
            assert_eq!(host.rests_from, (request > 4).then_some(5));
        }
        assert!(!host.outstanding(0));
    }

    #[test]
    fn an_empty_port_stays_empty() {
        let connected = [true, true, false, false];
        let mut host = Ledger::new(connected, &[[false, true, false, false]], 1);
        host.submit(pads(0, 0), 0);
        let ports = host.take().unwrap();
        assert_eq!(ports.map(|port| port.is_some()), connected);
        // One port per entry travels each way.
        assert_eq!(host.datagram(0).len(), HEADER + HEAD + PAD);
        host.receive(
            0,
            &[&[0; HEADER][..], &[0, 9, 0, 0, 0, 1, 0, 2, 3]].concat(),
            Instant::now(),
        )
        .unwrap();
        host.submit(pads(0, 1), 1);
        let ports = host.take().unwrap();
        assert_eq!(ports.map(|port| port.is_some()), connected);
        assert_eq!(ports[0], Some(pads(0, 0)[0]));
        let theirs = ControllerState {
            buttons: 1,
            x: 2,
            y: 3,
        };
        assert_eq!(ports[1], Some(theirs));
        assert_eq!(host.parted, Some(0));
    }

    #[test]
    fn what_no_player_sends_is_refused_and_changes_nothing() {
        let [mut host, mut guest] = pair(2);
        host.submit(pads(0, 0), 0);
        for entry in 0..2 {
            guest.submit(pads(1, entry), entry);
            guest.take().unwrap();
        }
        guest.load = 70;
        let good = guest.datagram(0);
        let with = |at: usize, value: u32| {
            let mut bytes = good.clone();
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
            bytes
        };
        let entries = |first: u32, count: usize| {
            let mut bytes = vec![0; HEADER + count * (HEAD + 2 * PAD)];
            bytes[4..8].copy_from_slice(&first.to_le_bytes());
            bytes
        };
        for (bad, why) in [
            (vec![], "short"),
            (good[..7].to_vec(), "short"),
            (good[..HEADER - 1].to_vec(), "short"),
            (good[..good.len() - 1].to_vec(), "within an entry"),
            // One port's state where the guest has two ports.
            (good[..HEADER + HEAD + PAD].to_vec(), "within an entry"),
            (with(HEADER, 8), "something unknown"),
            (with(HEADER + HEAD + 2 * PAD, 0xff), "something unknown"),
            (with(0, 2), "never sent"),
            (with(0, u32::MAX), "never sent"),
            (with(4, 1), "a gap"),
            (with(4, u32::MAX), "a gap"),
            (entries(0, WINDOW as usize + 1), "more entries"),
            // The first port is the host's.
            (with(8, 1 << 24), "not the sender's"),
            (with(8, 1 << 28), "not the sender's"),
        ] {
            let error = host.receive(0, &bad, Instant::now()).unwrap_err();
            assert!(error.contains(why), "{error}: expected {why}");
            assert_eq!((host.held(0), host.peers[0].unacked.len()), (0, 1));
            assert!(!host.peers[0].ack_owed);
        }
        host.receive(0, &good, Instant::now()).unwrap();
        assert_eq!(host.held(0), 2);
        let error = host
            .receive(0, &entries(2, WINDOW as usize), Instant::now())
            .unwrap_err();
        assert!(error.contains("further ahead"), "{error}");
        assert_eq!(host.held(0), 2);
        // The same entries again only ask for the answer again.
        host.peers[0].ack_owed = false;
        host.receive(0, &good, Instant::now()).unwrap();
        assert!(host.peers[0].ack_owed);
        assert_eq!(host.held(0), 2);
    }

    /// What a guest says of its entries and of others is bounded by what the
    /// host gave it.
    #[test]
    fn a_host_refuses_what_a_guest_cannot_know() {
        let mut host = star(2, 1).remove(0);
        host.submit(pads(0, 0), 0);
        let says = |held: u32, begun: u32, entries: usize| {
            let mut bytes = vec![0; HEADER + entries * (HEAD + PAD)];
            bytes[..4].copy_from_slice(&held.to_le_bytes());
            bytes[12..16].copy_from_slice(&begun.to_le_bytes());
            bytes
        };
        // With a delay of one, two entries need nothing from the host.
        for (bad, why) in [
            (says(0, 0, 3), "without this player's"),
            (says(0, 3, 2), "nobody took"),
            (says(0, 2, 0), "nobody took"),
        ] {
            let error = host.receive(0, &bad, Instant::now()).unwrap_err();
            assert!(error.contains(why), "{error}: expected {why}");
            assert_eq!((host.held(0), host.begun()), (0, 1));
        }
        host.receive(0, &says(0, 2, 2), Instant::now()).unwrap();
        assert_eq!((host.held(0), host.begun()), (2, 2));
    }

    /// A guest whose host is gone hears no more of the others' links.
    #[test]
    fn nobody_is_away_once_the_host_is_gone() {
        let [mut host, mut guest, _] = <[Ledger; 3]>::try_from(star(2, 1)).ok().unwrap();
        host.peers[1].away = true;
        let news = host.datagram(0);
        guest.receive(0, &news, Instant::now()).unwrap();
        assert_eq!(guest.away_ports(), [false, false, true, false]);
        guest.part(0, Reason::Left);
        assert_eq!(guest.away_ports(), [false; 4]);
        assert_eq!(guest.gone_ports(), [true, false, true, false]);
    }

    /// A host with this many guests and one port each. The host comes first.
    fn star(guests: usize, delay: u32) -> Vec<Ledger> {
        let connected = std::array::from_fn(|port| port <= guests);
        let only = |of: usize| std::array::from_fn(|port| port == of);
        let but = |of: usize| std::array::from_fn(|port| connected[port] && port != of);
        let peers: Vec<_> = (1..=guests).map(only).collect();
        let guest = |of| Ledger::new(connected, &[but(of)], delay);
        std::iter::once(Ledger::new(connected, &peers, delay))
            .chain((1..=guests).map(guest))
            .collect()
    }

    /// One guest is behind, and another lies about how far it or anybody is.
    /// The host does not pass on what the honest one would refuse.
    #[test]
    fn a_guest_that_lies_does_not_part_another() {
        for (delay, lies_with_entries) in [2, MAX_DELAY]
            .into_iter()
            .flat_map(|delay| [(delay, false), (delay, true)])
        {
            let mut players = star(2, delay);
            let mut round = |behind: bool| {
                for (me, player) in players.iter_mut().enumerate() {
                    if me == 2 && behind {
                        continue;
                    }
                    if player.submitted == player.taken {
                        player.submit(pads(me as u16, player.submitted), player.submitted);
                    }
                }
                for guest in 1..3 {
                    let to_host = players[guest].datagram(0);
                    players[0]
                        .receive(guest - 1, &to_host, Instant::now())
                        .unwrap();
                }
                for guest in 1..3 {
                    let from_host = players[0].datagram(guest - 1);
                    players[guest]
                        .receive(0, &from_host, Instant::now())
                        .unwrap();
                }
                for player in &mut players {
                    if player.submitted > player.taken {
                        player.take();
                    }
                }
            };
            for _ in 0..40 {
                round(false);
            }
            for _ in 0..40 {
                round(true);
            }
            let held = players[1].held(0);
            let end = players[0].needed() + WINDOW;
            let first = players[0].held(0);
            let mut accepted = 0;
            for to in (first..=end).rev() {
                let mut lie = players[1].datagram(0);
                lie.truncate(HEADER);
                lie[..4].copy_from_slice(&held.to_le_bytes());
                lie[4..8].copy_from_slice(&first.to_le_bytes());
                if lies_with_entries {
                    lie.resize(HEADER + (to - first) as usize * (HEAD + PAD), 0);
                }
                lie[12..16].copy_from_slice(&to.to_le_bytes());
                accepted += u32::from(players[0].receive(0, &lie, Instant::now()).is_ok());
                let news = players[0].datagram(1);
                players[2].receive(0, &news, Instant::now()).unwrap();
            }
            assert!(accepted > 0, "the bound itself is allowed, delay {delay}");
        }
    }

    /// Players run ahead as far as they can, over links that lose, repeat and
    /// reorder. One guest can leave on the way. Whoever stays runs the same
    /// controllers, pauses and restarts, and hears of the first difference
    /// at the same request.
    #[test]
    fn everybody_who_stays_plays_the_same_game() {
        const LAST: u32 = 150;
        for (guests, delay, seed) in (1..=3)
            .flat_map(|guests| [0, 1, 4, MAX_DELAY].map(|delay| (guests, delay)))
            .flat_map(|(guests, delay)| (0..24).map(move |seed| (guests, delay, seed)))
        {
            let what = format!("{guests} guests, delay {delay}, seed {seed}");
            let mut players = star(guests, delay);
            let leaver = (seed % 3 == 1).then(|| 1 + seed as usize % guests);
            // From this request on one machine did something else.
            let odd = (seed % 4 == 3).then(|| (seed as usize % (guests + 1), 90));
            let mut gone = false;
            // How many requests the host had taken when that guest left.
            let mut left_at = 0;
            // What each player saw of each request.
            let mut seen: Vec<Vec<Seen>> = vec![Vec::new(); guests + 1];
            // Datagrams on the way, from and to whom.
            let mut way: Vec<(usize, usize, Vec<u8>)> = Vec::new();
            let mut step = seed << 40 | (guests as u64) << 38 | u64::from(delay) << 32;
            let begun = step;
            let stays = |me: usize| Some(me) != leaver;
            while (0..=guests).any(|me| stays(me) && players[me].taken < LAST) {
                step += 1;
                assert!(step - begun < 2_000_000, "stuck: {what}");
                let choice = mix(step);
                let me = (choice >> 8) as usize % (guests + 1);
                if gone && !stays(me) {
                    continue;
                }
                match choice % 4 {
                    0 | 1 => {
                        let player = &mut players[me];
                        for _ in 0..(choice >> 16) % 12 {
                            if player.paused().is_some() && !(choice >> 20).is_multiple_of(3) {
                                break;
                            }
                            if player.submitted == player.taken {
                                let entry = player.submitted;
                                let asks = mix(u64::from(entry) << 8 | me as u64);
                                player.pause |= asks.is_multiple_of(31);
                                player.restart |= asks.is_multiple_of(43);
                                let differs =
                                    odd.is_some_and(|(at, from)| at == me && entry >= from);
                                player.submit(
                                    pads(me as u16, entry),
                                    entry + u32::from(differs) * 1000,
                                );
                            }
                            let Some(ports) = player.take() else {
                                break;
                            };
                            let request = player.taken - 1;
                            let stops = player.paused.is_some_and(|(at, _)| at == request);
                            seen[me].push((
                                ports,
                                stops,
                                player.restarted().is_some(),
                                player.parted,
                            ));
                            if let Some((_, from)) = odd.filter(|&(at, _)| stays(at)) {
                                assert!(player.agreed() < from, "{what}");
                            }
                        }
                        for peer in 0..players[me].peers.len() {
                            let to = if me == 0 { peer + 1 } else { 0 };
                            // As the link does.
                            if !players[me].fresh(peer) && !players[me].outstanding(peer) {
                                continue;
                            }
                            let datagram = players[me].datagram(peer);
                            if !(choice >> 24 >> peer).is_multiple_of(3) {
                                way.push((me, to, datagram));
                            }
                        }
                    }
                    _ if way.is_empty() => {}
                    _ => {
                        let at = (choice >> 16) as usize % way.len();
                        let (from, to, datagram) = if (choice >> 40).is_multiple_of(5) {
                            way[at].clone()
                        } else {
                            way.swap_remove(at)
                        };
                        if gone && !(stays(from) && stays(to)) {
                            continue;
                        }
                        let peer = if to == 0 { from - 1 } else { 0 };
                        players[to]
                            .receive(peer, &datagram, Instant::now())
                            .unwrap();
                    }
                }
                if let Some(leaver) = leaver
                    && !gone
                    && players[leaver].taken > 60
                {
                    gone = true;
                    left_at = players[0].taken;
                    players[0].part(leaver - 1, Reason::Left);
                }
            }
            for me in (1..=guests).filter(|&me| stays(me)) {
                for (request, (ours, host)) in seen[me].iter().zip(&seen[0]).enumerate() {
                    assert_eq!(ours, host, "player {me}, request {request}: {what}");
                }
            }
            // Nobody rests while everybody is there. After that the leaver
            // does, from one request on.
            let rests_from = leaver.map(|leaver| {
                let own = |(request, seen): (u32, &Seen)| {
                    let entry = request.checked_sub(delay)?;
                    (seen.0[leaver] != Some(pads(leaver as u16, entry)[leaver])).then_some(request)
                };
                let from = (0u32..).zip(&seen[0]).find_map(own).expect("it left");
                assert!(from >= left_at, "{what}");
                from
            });
            let there = |player: usize, request: u32| {
                Some(player) != leaver || rests_from.is_none_or(|from| request < from)
            };
            // An entry asks for a pause or restart, unless one came since it
            // was taken.
            let plan = |every: u64| {
                let mut last = None;
                (0..seen[0].len() as u32).map(move |request| {
                    let entry = request.checked_sub(delay);
                    let comes = entry.is_some_and(|entry| {
                        last.is_none_or(|last| entry > last)
                            && (0..=guests).any(|player| {
                                let asks = mix(u64::from(entry) << 8 | player as u64);
                                there(player, request) && asks.is_multiple_of(every)
                            })
                    });
                    if comes {
                        last = Some(request);
                    }
                    comes
                })
            };
            let pauses = seen[0].iter().map(|seen| seen.1);
            assert!(pauses.eq(plan(31)), "{what}");
            let restarts = seen[0].iter().map(|seen| seen.2);
            assert!(restarts.eq(plan(43)), "{what}");
            for (request, (ports, ..)) in (0u32..).zip(&seen[0]) {
                for (port, state) in ports.iter().enumerate() {
                    let given = request
                        .checked_sub(delay)
                        .map(|entry| pads(port as u16, entry)[port]);
                    let rests = Some(ControllerState::default());
                    let is = (port <= guests).then(|| given.or(rests).unwrap());
                    let is = if there(port, request) { is } else { rests };
                    assert_eq!(*state, is, "port {port}, request {request}: {what}");
                }
            }
            let parts = odd.filter(|&(at, _)| stays(at)).map(|(_, from)| from);
            if parts.is_some() {
                assert_eq!(players[0].parted, parts, "{what}");
            }
            assert!(seen[0].iter().filter(|seen| seen.1).count() > 2, "{what}");
        }
    }

    /// One player's datagrams get changed at random. The others never owe or
    /// keep more than a window, never refuse each other and play on once that one
    /// is gone. If it is a guest, they run alike.
    #[test]
    fn noise_from_one_player_leaves_the_others_a_game() {
        let (mut accepted, mut refused) = (0, 0);
        for seed in 0..400u64 {
            let mut noise = Noise::new(seed);
            let guests = noise.within(1..4);
            let delay = [0, 1, 3, MAX_DELAY][noise.within(0..4)];
            let noisy = noise.within(0..guests + 1);
            let what = format!("seed {seed}: player {noisy} of {guests} guests, delay {delay}");
            eprintln!("{what}");
            let mut players = star(guests, delay);
            let mut seen: Vec<Vec<_>> = vec![Vec::new(); guests + 1];
            // Who each player's peers are.
            let ends = |me: usize| if me == 0 { 1..guests + 1 } else { 0..1 };
            let mut play = |player: &mut Ledger, me: usize, noise: &mut Noise| {
                if player.submitted == player.taken {
                    player.pause = noise.one_in(20);
                    player.restart = noise.one_in(20);
                    player.submit(pads(me as u16, player.submitted), player.submitted);
                }
                if let Some(ports) = player.take() {
                    let paused = player.paused.is_some_and(|(at, _)| at + 1 == player.taken);
                    seen[me].push((ports, paused, player.restarted().is_some()));
                }
            };
            // Some of that one's datagrams, to come again later.
            let mut kept: Vec<Vec<u8>> = Vec::new();
            for _ in 0..600 {
                let me = noise.within(0..guests + 1);
                for _ in 0..noise.within(0..4) {
                    play(&mut players[me], me, &mut noise);
                }
                for (peer, to) in ends(me).enumerate() {
                    let mut datagram = players[me].datagram(peer);
                    let back = if me == 0 { 0 } else { me - 1 };
                    if me == noisy {
                        kept.push(datagram.clone());
                        if noise.one_in(4) {
                            datagram.clone_from(&kept[noise.within(0..kept.len())]);
                        }
                        if noise.one_in(2) {
                            noise.change(&mut datagram);
                        }
                    }
                    let receiver = &mut players[to];
                    let state = |it: &Ledger| {
                        let peer = &it.peers[back];
                        let queues = (peer.unacked.len(), peer.remote.len(), peer.arrivals.len());
                        let says = (peer.load, peer.margin, peer.begun, peer.ack_owed);
                        (queues, says, peer.given, peer.others_away, peer.others_gone)
                    };
                    let before = state(receiver);
                    match receiver.receive(back, &datagram, Instant::now()) {
                        Ok(()) => {
                            // The head, then whole entries.
                            let ports = receiver.peers[back].ports;
                            let entry = 5 + 4 * ports.iter().filter(|&&on| on).count();
                            let entries = datagram.len().checked_sub(16).expect(&what);
                            assert!(entries.is_multiple_of(entry), "{what}");
                            accepted += u32::from(me == noisy);
                        }
                        Err(why) => {
                            // That one can also hear of what it never gave.
                            assert!(me == noisy || to == noisy, "{why}: {what}");
                            assert_eq!(state(receiver), before, "{why}: {what}");
                            refused += u32::from(me == noisy);
                        }
                    }
                    for peer in &receiver.peers {
                        let most = peer.unacked.len().max(peer.remote.len());
                        assert!(most <= WINDOW as usize, "{most} entries: {what}");
                    }
                }
            }
            for (me, player) in players.iter_mut().enumerate() {
                for (peer, to) in ends(me).enumerate() {
                    if to == noisy {
                        player.part(peer, Reason::Broken);
                    }
                }
            }
            let stays = |me: &usize| *me != noisy;
            let goal = players.iter().map(|it| it.taken).max().unwrap() + 60;
            for _ in 0..200 {
                for me in (0..=guests).filter(stays) {
                    play(&mut players[me], me, &mut noise);
                    for (peer, to) in ends(me).enumerate().filter(|(_, to)| stays(to)) {
                        let datagram = players[me].datagram(peer);
                        let back = if me == 0 { 0 } else { me - 1 };
                        let received = players[to].receive(back, &datagram, Instant::now());
                        received.unwrap_or_else(|why| panic!("{why}: {what}"));
                    }
                }
            }
            for me in (0..=guests).filter(stays) {
                assert!(players[me].taken >= goal, "player {me} is stuck: {what}");
                if noisy != 0 {
                    for (request, (ours, host)) in seen[me].iter().zip(&seen[0]).enumerate() {
                        assert_eq!(ours, host, "player {me}, request {request}: {what}");
                    }
                }
            }
        }
        assert!(
            accepted > 10_000 && refused > 10_000,
            "{accepted} {refused}"
        );
    }
}
