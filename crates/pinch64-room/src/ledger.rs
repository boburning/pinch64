// SPDX-License-Identifier: GPL-3.0-or-later

//! One player's record of both players' controllers, and the datagrams that
//! keep it filled. It knows nothing of sockets, and reads no clock.
//!
//! Entry `e` is what a player's controllers held when request `e` was about
//! to run. It applies at request `e + delay`, on both sides, so a request
//! waits only for an entry the other player took `delay` requests earlier.
//! The first `delay` requests run with every controller at rest.
//!
//! ```text
//! 0..4  held (u32): the sender holds every entry of the receiver's before this
//! 4..8  first (u32): index of the first entry carried
//! 8     load (u8): how much of the time that its game has the sender's
//!       computer lately needed to run it, in percent, or 0 if it can't say
//! 9..11 margin (i16): how many ms the receiver's entries lately arrived
//!       before the sender needed them, negative if it waited, or the least
//!       value if it can't say
//! then, per entry:
//!       asks (u8): 1 if the sender asks for a pause here, plus 2 if it asks
//!             for a restart
//!       check (u32): what the sender's machine did before this request
//!       for each of the sender's ports in order:
//!             buttons (u16), stick x (i8), stick y (i8)
//! ```
//!
//! # Pauses
//!
//! A pause travels in an entry, so both sides meet it at the same request
//! without another message: after the request that entry applies at, neither
//! takes the next one. A player resumes by submitting its next entry, and
//! that entry tells the other to go on. Entries up to the paused request
//! were taken before their player could know of the pause, so a pause asked
//! for in one of them is the same pause, and is not made again.
//!
//! # Restarts
//!
//! A restart travels and counts in the same way. After the request that its
//! entry applies at, both sides start their machine again and go on with the
//! next request. The entries on the way then are for the new start.
//!
//! # Checks
//!
//! Each entry says in short what its player's machine did up to then. Both
//! sides apply the same two entries at the same request, so both notice
//! there that their machines differ.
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
const WINDOW: u32 = 2 * MAX_DELAY + 2;
const HEADER: usize = 11;
/// The margin of a player that can't say.
const NO_MARGIN: i16 = i16::MIN;
const PAD: usize = 4;
/// What an entry has before its ports.
const HEAD: usize = 1 + 4;

type Pads = [ControllerState; 4];

#[derive(Clone, Copy)]
struct Entry {
    pads: Pads,
    pause: bool,
    restart: bool,
    check: u32,
}

pub struct Ledger {
    connected: [bool; 4],
    /// The other player's ports; the other connected ones are this player's.
    theirs: [bool; 4],
    pub delay: u32,
    /// Entries this player took.
    submitted: u32,
    /// Requests whose controllers were handed out.
    taken: u32,
    /// This player's entries not yet applied, up to the last submitted.
    local: VecDeque<Entry>,
    /// This player's entries the other is not known to hold, up to the last
    /// submitted.
    unacked: VecDeque<Entry>,
    /// The other player's entries from the first not yet applied.
    remote: VecDeque<Entry>,
    /// When each of `remote` arrived.
    arrivals: VecDeque<Instant>,
    /// When the other player's entry of the last taken request arrived.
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
    /// Entries arrived since the last datagram told what is held.
    pub ack_owed: bool,
    /// How busy each player's computer said it is. See the datagram.
    pub load: u8,
    pub their_load: u8,
    /// How early each player gets the other's entries. See the datagram.
    pub margin: Option<i16>,
    pub their_margin: Option<i16>,
    /// The link is cut, and can come back until this player goes on alone.
    pub away: bool,
    /// Why the other player is gone.
    pub gone: Option<Reason>,
    /// The first request that ran without the other player's controllers.
    pub rests_from: Option<u32>,
    /// The first request before which the two machines differed.
    pub parted: Option<u32>,
}

impl Ledger {
    pub fn new(connected: [bool; 4], theirs: [bool; 4], delay: u32) -> Self {
        assert!(delay <= MAX_DELAY, "a delay a datagram can cover");
        Self {
            connected,
            theirs,
            delay,
            submitted: 0,
            taken: 0,
            local: VecDeque::new(),
            unacked: VecDeque::new(),
            remote: VecDeque::new(),
            arrivals: VecDeque::new(),
            arrival: None,
            pause: false,
            paused: None,
            restart: false,
            restarted: None,
            pauses: 0,
            ack_owed: false,
            load: 0,
            their_load: 0,
            margin: None,
            their_margin: None,
            away: false,
            gone: None,
            rests_from: None,
            parted: None,
        }
    }

    fn ours(&self, port: usize) -> bool {
        self.connected[port] && !self.theirs[port]
    }

    /// The first entry not yet applied.
    fn needed(&self) -> u32 {
        self.taken.saturating_sub(self.delay)
    }

    /// Every entry of the other player's before this has arrived.
    fn held(&self) -> u32 {
        self.needed() + self.remote.len() as u32
    }

    /// Record this player's controllers for the next request, and what its
    /// machine did before.
    pub fn submit(&mut self, pads: Pads, check: u32) {
        assert_eq!(
            self.submitted, self.taken,
            "one entry per request, before its controllers are taken"
        );
        self.submitted += 1;
        let entry = Entry {
            pads,
            pause: std::mem::take(&mut self.pause),
            restart: std::mem::take(&mut self.restart),
            check,
        };
        self.local.push_back(entry);
        if self.gone.is_none() {
            self.unacked.push_back(entry);
        }
    }

    /// Who asked for the pause the players stand in, until either submits
    /// its next entry.
    pub fn paused(&self) -> Option<Asked> {
        let (request, asked) = self.paused?;
        let next = request + 1;
        (self.taken == next && self.submitted == next && self.held() <= next).then_some(asked)
    }

    /// Who asked for the machines to start again after the last request that
    /// was taken, if anybody.
    pub fn restarted(&self) -> Option<Asked> {
        let (request, asked) = self.restarted?;
        (self.taken == request + 1).then_some(asked)
    }

    /// The controllers of the next request, or `None` until the other
    /// player's entry arrives. Without that player its ports rest once its
    /// entries run out.
    pub fn take(&mut self) -> Option<[Option<ControllerState>; 4]> {
        assert_eq!(
            self.submitted,
            self.taken + 1,
            "this request's own entry comes first"
        );
        let mut ports = self.connected.map(|on| on.then(ControllerState::default));
        if self.taken >= self.delay {
            let remote = self.remote.pop_front();
            self.arrival = self.arrivals.pop_front();
            if remote.is_none() {
                self.gone?;
                self.rests_from.get_or_insert(self.taken);
            }
            let local = self.local.pop_front().expect("submitted before");
            for (port, state) in ports.iter_mut().enumerate() {
                if self.ours(port) {
                    *state = Some(local.pads[port]);
                } else if let Some(remote) = remote.filter(|_| self.theirs[port]) {
                    *state = Some(remote.pads[port]);
                }
            }
            let entry = self.taken - self.delay;
            if remote.is_some_and(|remote| remote.check != local.check) {
                self.parted.get_or_insert(entry);
            }
            // An entry up to the last time one came asked for that one.
            let comes = |asks: fn(&Entry) -> bool, last: Option<(u32, Asked)>| {
                let asked = if asks(&local) {
                    Asked::Here
                } else if remote.as_ref().is_some_and(asks) {
                    Asked::There
                } else {
                    return None;
                };
                last.is_none_or(|(request, _)| entry > request)
                    .then_some((self.taken, asked))
            };
            let pause = comes(|entry| entry.pause, self.paused);
            let restart = comes(|entry| entry.restart, self.restarted);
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

    /// After how many requests, counted from the start, both machines were
    /// still the same as far as this one knows. Each has said so. Once the
    /// other player is gone, this machine is the only one that goes on.
    pub fn agreed(&self) -> u32 {
        // An entry that matches speaks for the requests before its own.
        if let Some(entry) = self.parted {
            return entry.saturating_sub(1);
        }
        let mut both = self.local.iter().zip(&self.remote);
        match both.position(|(local, remote)| local.check != remote.check) {
            Some(same) => (self.needed() + same as u32).saturating_sub(1),
            // It was ahead, and its next entry still has to be compared.
            None if self.gone.is_some() && self.remote.len() <= self.local.len() => self.taken,
            None => {
                let same = self.local.len().min(self.remote.len()) as u32;
                (self.needed() + same).saturating_sub(1)
            }
        }
    }

    /// Whether the other player may lack an entry or an answer.
    pub fn outstanding(&self) -> bool {
        self.ack_owed || !self.unacked.is_empty()
    }

    pub fn flushed(&self) -> bool {
        self.unacked.is_empty()
    }

    /// What the other player needs to know now.
    pub fn datagram(&mut self) -> Vec<u8> {
        self.ack_owed = false;
        let mut datagram = Vec::with_capacity(HEADER + self.unacked.len() * (HEAD + PAD * 4));
        datagram.extend(self.held().to_le_bytes());
        datagram.extend((self.submitted - self.unacked.len() as u32).to_le_bytes());
        datagram.push(self.load);
        datagram.extend(self.margin.unwrap_or(NO_MARGIN).to_le_bytes());
        for entry in &self.unacked {
            datagram.push(u8::from(entry.pause) | u8::from(entry.restart) << 1);
            datagram.extend(entry.check.to_le_bytes());
            for (port, pad) in entry.pads.iter().enumerate() {
                if self.ours(port) {
                    datagram.extend(pad.buttons.to_le_bytes());
                    datagram.extend([pad.x as u8, pad.y as u8]);
                }
            }
        }
        datagram
    }

    /// Read what the other player sent, which arrived at `now`. An error is
    /// something no player running this protocol sends, and changes nothing.
    pub fn receive(&mut self, datagram: &[u8], now: Instant) -> Result<(), &'static str> {
        let word = |at: usize| {
            let bytes = datagram.get(at..at + 4).ok_or("a short datagram")?;
            Ok::<_, &'static str>(u32::from_le_bytes(bytes.try_into().expect("4 bytes")))
        };
        let (acknowledged, first) = (word(0)?, word(4)?);
        let entry = HEAD + PAD * self.theirs.iter().filter(|&&theirs| theirs).count();
        let &[load, low, high] = datagram
            .get(8..HEADER)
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
        if acknowledged > self.submitted {
            return Err("an answer to entries that were never sent");
        }
        let held = self.held();
        if first > held {
            return Err("a gap between entries");
        }
        if entries.iter().step_by(entry).any(|&asks| asks > 3) {
            return Err("an entry that asks for something unknown");
        }
        // `first` is at most `held` and `count` at most `WINDOW`.
        let end = first.saturating_add(count as u32);
        if end > self.needed() + WINDOW {
            return Err("entries further ahead than a room can run");
        }
        // An older datagram that arrives late acknowledges less.
        while self.submitted - (self.unacked.len() as u32) < acknowledged {
            self.unacked.pop_front();
        }
        self.their_load = load;
        self.their_margin = Some(i16::from_le_bytes([low, high])).filter(|&it| it != NO_MARGIN);
        self.ack_owed |= count > 0;
        for index in held.max(first)..end {
            let at = (index - first) as usize * entry;
            let mut words = entries[at + 1..at + entry].as_chunks::<4>().0.iter();
            let check = words.next().expect("the head of an entry");
            let pads = std::array::from_fn(|port| match self.theirs[port] {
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
            self.remote.push_back(Entry {
                pads,
                pause: entries[at] & 1 != 0,
                restart: entries[at] & 2 != 0,
                check: u32::from_le_bytes(*check),
            });
            self.arrivals.push_back(now);
        }
        Ok(())
    }

    /// The other player is gone. The entries that arrived still apply.
    pub fn part(&mut self, reason: Reason) {
        self.away = false;
        self.gone.get_or_insert(reason);
        self.unacked.clear();
        self.ack_owed = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [bool; 4] = [true; 4];
    const SECOND_AND_FOURTH: [bool; 4] = [false, true, false, true];
    const FIRST_AND_THIRD: [bool; 4] = [true, false, true, false];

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
            Ledger::new(ALL, SECOND_AND_FOURTH, delay),
            Ledger::new(ALL, FIRST_AND_THIRD, delay),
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
                            let datagram = players[me].datagram();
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
                            players[me].receive(&datagram, Instant::now()).unwrap();
                        }
                    }
                    assert!(step & 0xffff_ffff < 1_000_000, "stuck at {ran:?}");
                }
                assert!(players.iter().all(|player| player.rests_from.is_none()));
                assert!(players.iter().all(|player| player.parted.is_none()));
            }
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
                            let datagram = player.datagram();
                            if (choice >> 16) % 5 > 1 {
                                way[1 - me].push(datagram);
                            }
                        }
                        _ if way[me].is_empty() => {}
                        _ => {
                            let at = (choice >> 8) as usize % way[me].len();
                            let datagram = way[me].swap_remove(at);
                            player.receive(&datagram, Instant::now()).unwrap();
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
                    let datagram = players[me].datagram();
                    players[1 - me].receive(&datagram, Instant::now()).unwrap();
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
                    leaves.receive(&stays.datagram(), Instant::now()).unwrap();
                    stays.receive(&leaves.datagram(), Instant::now()).unwrap();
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
                stays.receive(&leaves.datagram(), Instant::now()).unwrap();
                stays.part(Reason::Left);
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
                        let datagram = players[me].datagram();
                        players[1 - me].receive(&datagram, Instant::now()).unwrap();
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
                    let datagram = players[me].datagram();
                    players[1 - me].receive(&datagram, Instant::now()).unwrap();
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
                let datagram = players[me].datagram();
                players[1 - me].receive(&datagram, Instant::now()).unwrap();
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
        guest.receive(&host.datagram(), Instant::now()).unwrap();
        run(&mut guest, 1);
        // The host now holds the guest's entries, and gets as far as it can
        // while the guest hears nothing.
        host.receive(&guest.datagram(), Instant::now()).unwrap();
        run(&mut host, 0);
        let datagram = host.datagram();
        assert_eq!(guest.taken, 2 * MAX_DELAY + 1);
        guest.receive(&datagram, Instant::now()).unwrap();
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
        host.receive(&guest.datagram(), Instant::now()).unwrap();
        host.part(Reason::Left);
        assert!(!host.outstanding());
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
        assert!(!host.outstanding());
    }

    #[test]
    fn an_empty_port_stays_empty() {
        let connected = [true, true, false, false];
        let mut host = Ledger::new(connected, [false, true, false, false], 1);
        host.submit(pads(0, 0), 0);
        let ports = host.take().unwrap();
        assert_eq!(ports.map(|port| port.is_some()), connected);
        // One port per entry travels each way.
        assert_eq!(host.datagram().len(), HEADER + HEAD + PAD);
        host.receive(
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
        let good = guest.datagram();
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
            (with(HEADER, 4), "something unknown"),
            (with(HEADER + HEAD + 2 * PAD, 0xff), "something unknown"),
            (with(0, 2), "never sent"),
            (with(0, u32::MAX), "never sent"),
            (with(4, 1), "a gap"),
            (with(4, u32::MAX), "a gap"),
            (entries(0, WINDOW as usize + 1), "more entries"),
        ] {
            let error = host.receive(&bad, Instant::now()).unwrap_err();
            assert!(error.contains(why), "{error}: expected {why}");
            assert_eq!((host.held(), host.unacked.len()), (0, 1));
            assert!(!host.ack_owed);
        }
        host.receive(&good, Instant::now()).unwrap();
        assert_eq!(host.held(), 2);
        let error = host
            .receive(&entries(2, WINDOW as usize), Instant::now())
            .unwrap_err();
        assert!(error.contains("further ahead"), "{error}");
        assert_eq!(host.held(), 2);
        // The same entries again only ask for the answer again.
        host.ack_owed = false;
        host.receive(&good, Instant::now()).unwrap();
        assert!(host.ack_owed);
        assert_eq!(host.held(), 2);
    }
}
