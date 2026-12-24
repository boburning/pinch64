// SPDX-License-Identifier: GPL-3.0-or-later

//! `pinch64 cartridge rollback`: run a controller script as a rollback
//! session would, where some ports' entries arrive late, and report the
//! confirmed timeline in the same replay trace lines as `cartridge run`.
//!
//! A late port's entry for request `j` becomes known at the start of request
//! `j + K`, its lateness. Until then the session predicts the port's last
//! known state. When an entry arrives that differs from the state a request
//! ran with, the session restores the latest checkpoint at or before that
//! request and runs the requests again up to the frontier with what is now
//! known. After the last request every entry is known, and the session
//! repairs the remaining predictions the same way. Each request's reported
//! result is that of its last execution, so a correct session reports the
//! trace of a plain run of the same script. A rendered session waits for
//! no replayed field's picture unless asked to, so those lines lack it.
//!
//! With `--delay`, the session runs as a delay-based one instead: every
//! port's entry for request `j` is applied at request `j + D`, where `D`
//! is the greatest lateness, so every entry is known before it is used.
//! Nothing is predicted, checkpointed or rolled back, and every port has
//! `D` requests of input lag. Its trace is that of a plain run of the
//! script with every entry `D` requests later.
//!
//! The guest's effects are held as a rollback session must hold them: a
//! request's audio, and the save bytes, Rumble Pak motor states and
//! Controller Pak bytes after it, are published once, in request order,
//! when it and every request before it are confirmed, so a prediction never
//! reaches what is published. A published request can only run again when
//! a repair has to start from an older checkpoint; its effects are then
//! checked against what was published, never published again.

use std::collections::VecDeque;
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use pinch64_core::ControllerState;
use pinch64_host::script::{Script, Start};
use pinch64_host::{
    Accessory, CONTROLLER_PAK_BYTES, CartridgeField, CartridgeSession, CartridgeSnapshot,
    LaunchHardware,
};
use sha2::{Digest, Sha256};

use pinch64_host::movie::{Cartridge, Render};
use pinch64_host::session::{Contract, ContractParts, Timeline};

use super::paks;
use crate::result::lower_hex;
use crate::{Format, StartupStage};

/// The most requests a port's entries may arrive late. The session keeps up
/// to one full checkpoint per request in the window, each holding all of
/// RDRAM.
pub const MAX_LATENESS: u32 = 15;

pub struct RollbackOptions<'a> {
    pub image: &'a Path,
    pub fields: u32,
    pub input: &'a Path,
    /// Ports, counted from 0, and how many requests late their entries arrive.
    pub late: &'a [(usize, u32)],
    pub save: Option<&'a Path>,
    /// Write the published save here after the session.
    pub save_out: Option<&'a Path>,
    /// Take a checkpoint only before every this many requests.
    pub checkpoint_every: u32,
    /// Ports, counted from 0, with a Rumble Pak.
    pub rumble_paks: &'a [usize],
    /// Ports, counted from 0, with a copy of this Controller Pak.
    pub controller_paks: &'a [(usize, std::path::PathBuf)],
    /// Write each port's published Controller Pak to its new file.
    pub pak_out: &'a [(usize, std::path::PathBuf)],
    /// Delay every port by the greatest lateness instead of predicting.
    pub delay: bool,
    pub expansion_pak: bool,
    /// Run the native CPU engine, restarted after every restore.
    pub native_cpu: bool,
    /// BPS patches applied in order to the image before boot.
    pub patches: &'a [std::path::PathBuf],
    /// Write this peer's session contract here before the session.
    pub contract_out: Option<&'a Path>,
    /// Refuse to start unless this peer's contract equals the one here.
    pub join: Option<&'a Path>,
    /// End after the last request as a lost connection would: entries after
    /// the frontier never arrive, so predictions stay unrepaired and
    /// unpublished.
    pub interrupt: bool,
    /// After the session, write the machine state as of the last published
    /// request, with the contract, here.
    pub recovery_out: Option<&'a Path>,
    /// Continue the session that wrote this --recovery-out file.
    pub resume: Option<&'a Path>,
    pub render: bool,
    /// Scan out replayed fields as shown ones, so their trace lines carry
    /// pictures too.
    pub replay_pictures: bool,
    pub format: Format,
}

/// Parse `PORT=REQUESTS`: a port from 1 to 4 and a lateness from 1 to
/// [`MAX_LATENESS`]. Returns the port counted from 0.
pub fn parse_late(text: &str) -> Result<(usize, u32), String> {
    let (port, late) = text
        .split_once('=')
        .ok_or_else(|| String::from("expected PORT=REQUESTS"))?;
    let port = match port {
        "1" | "2" | "3" | "4" => port.parse::<usize>().expect("a digit") - 1,
        _ => return Err(format!("invalid port {port:?}: expected 1 to 4")),
    };
    match late.parse::<u32>() {
        Ok(late @ 1..=MAX_LATENESS) => Ok((port, late)),
        _ => Err(format!(
            "invalid lateness {late:?}: expected 1 to {MAX_LATENESS} requests"
        )),
    }
}

/// One request's result in its latest execution.
struct Record {
    outcome: &'static str,
    ticks: u64,
    trace: String,
    /// Whether this execution was a replay.
    replayed: bool,
    /// Effects not yet published.
    held: Option<Effects>,
}

/// A request's effects that a session publishes only once confirmed.
struct Effects {
    /// Big-endian PCM, as `cartridge run` digests it.
    pcm: Vec<u8>,
    /// Whether any audio batch was incomplete.
    incomplete: bool,
    /// The save board's bytes after the request.
    save: Option<Box<[u8]>>,
    /// Each port's Rumble Pak motor after the request, if it has one.
    rumble: [Option<bool>; 4],
    /// Each port's Controller Pak bytes after the request, if it has one.
    cards: [Option<Card>; 4],
}

type Card = Box<[u8; CONTROLLER_PAK_BYTES]>;

/// A port's Controller Pak as the session has published it.
struct PublishedCard {
    /// Its bytes as of the last published request, or at boot.
    bytes: Card,
    /// Published requests after which it differed from the bytes published
    /// before them, and the last of them, counted from 1.
    changes: u32,
    last_change: Option<u32>,
}

/// What the session has published from the confirmed timeline.
struct Published {
    /// Requests published, a prefix of the session's.
    requests: usize,
    pcm: Sha256,
    audio_frames: usize,
    audio_incomplete: bool,
    /// The save board's bytes as of the last published request, or at boot.
    save: Option<Box<[u8]>>,
    /// Published requests after which the save differed from the one
    /// published before them.
    save_changes: u32,
    /// Each port's Rumble Pak motor as of the last published request, and
    /// the published requests that ended with it on.
    rumble: [Option<(bool, paks::MotorRequests)>; 4],
    cards: [Option<PublishedCard>; 4],
    /// Each published request's effects, to check a later execution
    /// against.
    digests: Vec<[u8; 32]>,
    /// Executions of published requests whose effects matched.
    rechecked: u32,
    /// The first execution of a published request whose effects differed.
    mismatch: Option<String>,
}

impl Effects {
    /// With the request's outcome and end time, which a rerun must also
    /// reproduce.
    fn digest(&self, outcome: &str, ticks: u64) -> [u8; 32] {
        let mut digest = Sha256::new();
        digest.update(outcome.as_bytes());
        digest.update(ticks.to_le_bytes());
        digest.update((self.pcm.len() as u64).to_le_bytes());
        digest.update(&self.pcm);
        digest.update([u8::from(self.incomplete), u8::from(self.save.is_some())]);
        digest.update(self.save.as_deref().unwrap_or_default());
        digest.update(self.rumble.map(|motor| motor.map_or(2, u8::from)));
        for card in &self.cards {
            digest.update([u8::from(card.is_some())]);
            digest.update(card.as_deref().map_or(&[][..], |card| &card[..]));
        }
        digest.finalize().into()
    }
}

/// Elapsed host times of one kind of step.
#[derive(Default)]
struct Times(Vec<Duration>);

impl Times {
    fn time<T>(&mut self, step: impl FnOnce() -> T) -> T {
        let start = Instant::now();
        let result = step();
        self.0.push(start.elapsed());
        result
    }

    fn json(&self) -> serde_json::Value {
        let mut ns: Vec<u128> = self.0.iter().map(Duration::as_nanos).collect();
        ns.sort_unstable();
        let at = |fraction: f64| {
            ns.get(((ns.len() - 1) as f64 * fraction).round() as usize)
                .copied()
        };
        if ns.is_empty() {
            return serde_json::json!({"count": 0});
        }
        serde_json::json!({
            "count": ns.len(),
            "p50_ns": at(0.5),
            "p95_ns": at(0.95),
            "max_ns": ns.last(),
        })
    }
}

/// The session: the machine, what it ran with, and its checkpoints.
struct Rollback<'a> {
    session: CartridgeSession,
    script: &'a Script,
    /// Lateness of each port; 0 for a local port.
    late: [u32; 4],
    /// The greatest lateness.
    window: u32,
    /// Each port's occupancy, fixed for the session.
    connected: [bool; 4],
    /// The first request this session runs: 0, or where it resumed.
    first: u32,
    /// The ports each executed request from `first` ran with.
    ran: Vec<[Option<ControllerState>; 4]>,
    records: Vec<Record>,
    /// Checkpoints before requests, oldest first. A boundary where the
    /// session cannot take one has none.
    checkpoints: VecDeque<(u32, CartridgeSnapshot)>,
    /// The halt that stopped the session.
    halt: Option<(String, Option<String>)>,
    /// The frontier whose entries the latest repair or request knew.
    known: u32,
    rollbacks: u32,
    replayed: u32,
    longest: u32,
    unavailable: u32,
    capture: Times,
    restore: Times,
    request: Times,
    replay: Times,
    published: Published,
    checkpoint_every: u32,
    /// Input delay of every port in a delay-based session; 0 for rollback.
    delay: u32,
    /// Whether replayed fields are scanned out as shown ones.
    replay_pictures: bool,
    #[cfg(feature = "native-cpu")]
    native: Option<Native>,
}

/// The native CPU engine and its work over every timeline.
#[cfg(feature = "native-cpu")]
#[derive(Default)]
struct Native {
    cpu: pinch64_core::NativeCpu,
    /// Restarts after restores.
    restarts: u32,
    /// Generated-code retirements on earlier timelines, and those by blocks
    /// kept from before a restart.
    retired: u64,
    reused_retired: u64,
}

#[cfg(feature = "native-cpu")]
impl Native {
    /// A restored state starts a new timeline for the engine.
    fn restart(&mut self) {
        let stats = self.cpu.stats();
        self.retired += stats.retired;
        self.reused_retired += stats.reused_retired;
        self.restarts += 1;
        self.cpu.restart();
    }

    fn json(&self) -> serde_json::Value {
        let stats = self.cpu.stats();
        serde_json::json!({
            "retired": self.retired + stats.retired,
            "reused_retired": self.reused_retired + stats.reused_retired,
            "restarts": self.restarts,
        })
    }
}

impl Rollback<'_> {
    /// The ports for request `request` with entries known at `frontier`.
    /// Known entries come from the script; others repeat the port's last
    /// known state, or rest before any is known.
    fn ports(&self, request: u32, frontier: u32) -> [Option<ControllerState>; 4] {
        if self.delay > 0 {
            return self.agreed(request);
        }
        let script = self.script.ports_at(u64::from(request));
        std::array::from_fn(|port| {
            let late = self.late[port];
            if late == 0 || request + late <= frontier {
                return script[port];
            }
            if !self.connected[port] {
                return None;
            }
            Some(
                frontier
                    .checked_sub(late)
                    .and_then(|known| self.script.ports_at(u64::from(known))[port])
                    .unwrap_or_default(),
            )
        })
    }

    /// Run one request with these port states on the session's engine.
    /// A replayed field has no picture unless `replay_pictures`: nobody
    /// sees it.
    fn field(&mut self, ports: [Option<ControllerState>; 4], replay: bool) -> CartridgeField {
        let times = if replay {
            &mut self.replay
        } else {
            &mut self.request
        };
        let session = &mut self.session;
        session.set_pictures(!replay || self.replay_pictures);
        #[cfg(feature = "native-cpu")]
        if let Some(native) = &mut self.native {
            return times.time(|| session.run_native_field_with_ports(ports, &mut native.cpu));
        }
        times.time(|| session.run_field_with_ports(ports))
    }

    /// The effects of the request that just ran, whose audio is `batches`.
    fn effects(&self, batches: &[pinch64_core::AudioBatch]) -> Effects {
        Effects {
            pcm: batches
                .iter()
                .flat_map(|batch| super::pcm_be(&batch.samples))
                .collect(),
            incomplete: batches.iter().any(|batch| batch.incomplete),
            save: self.session.save().map(Box::from),
            rumble: std::array::from_fn(|port| paks::motor(&self.session, port)),
            cards: std::array::from_fn(|port| {
                paks::card(&self.session, port).map(|card| Box::new(*card))
            }),
        }
    }

    /// Run request `request` with entries known at `frontier`, keeping a
    /// checkpoint before it, and record its result. Returns false on a halt.
    fn run(&mut self, request: u32, frontier: u32, replay: bool) -> bool {
        let index = (request - self.first) as usize;
        // A delay-based session never rolls back. The first request always
        // has a checkpoint, so that every repair has one to start from.
        if self.delay == 0
            && (request == self.first || request.is_multiple_of(self.checkpoint_every))
            && !self.checkpoints.iter().any(|(at, _)| *at == request)
        {
            match self.capture.time(|| self.session.snapshot()) {
                Some(snapshot) => self.checkpoints.push_back((request, snapshot)),
                None => self.unavailable += 1,
            }
        }
        let ports = self.ports(request, frontier);
        self.known = frontier;
        let outcome = self.field(ports, replay);
        let (outcome, image) = match outcome {
            CartridgeField::Field => ("field", super::scanout(&self.session)),
            CartridgeField::NoField => ("no_field", None),
            CartridgeField::Halted(halt) => {
                let (reason, detail) = super::describe_halt(&halt);
                self.halt = Some((reason, detail));
                ("halted", None)
            }
        };
        let batches = self.session.take_audio();
        let effects = self.effects(&batches);
        let ticks = self.session.machine().observe_cpu().time.ticks();
        // A repair from an older checkpoint runs published requests again.
        let held = if let Some(digest) = self.published.digests.get(index) {
            if effects.digest(outcome, ticks) == *digest {
                self.published.rechecked += 1;
            } else {
                self.published.mismatch.get_or_insert_with(|| {
                    format!(
                        "request {request} ran again with another outcome, end time, audio, save, Rumble Pak motor or Controller Pak than it published"
                    )
                });
            }
            None
        } else if self.published.mismatch.is_some() {
            // Nothing more is published.
            None
        } else {
            Some(effects)
        };
        let record = Record {
            outcome,
            ticks,
            trace: super::replay_trace(request, &self.session, image.as_ref(), &batches),
            replayed: replay,
            held,
        };
        self.ran.truncate(index);
        self.ran.push(ports);
        self.records.truncate(index);
        self.records.push(record);
        self.halt.is_none()
    }

    /// Whether request `request` ran with states that entries known at
    /// `frontier` confirm on every port, rather than with a prediction.
    fn confirmed(&self, request: u32, frontier: u32) -> bool {
        let agreed = self.agreed(request);
        let ran = &self.ran[(request - self.first) as usize];
        (0..4).all(|port| {
            let late = self.late[port];
            // An empty port's state is agreed for the whole session, and a
            // delay-based session uses only entries it already has.
            (self.delay > 0 || late == 0 || !self.connected[port] || request + late <= frontier)
                && ran[port] == agreed[port]
        })
    }

    /// The port states request `request` should run with: the script's
    /// entries, or in a delay-based session those `delay` requests
    /// earlier, with connected ports at rest before the first.
    fn agreed(&self, request: u32) -> [Option<ControllerState>; 4] {
        match request.checked_sub(self.delay) {
            Some(entry) => self.script.ports_at(u64::from(entry)),
            None => self
                .connected
                .map(|connected| connected.then(ControllerState::default)),
        }
    }

    /// Whether request `request` ran with a port state that differs from
    /// an entry known at `frontier`.
    fn mispredicted(&self, request: u32, frontier: u32) -> bool {
        let agreed = self.agreed(request);
        let ran = &self.ran[(request - self.first) as usize];
        (0..4).any(|port| {
            let late = self.late[port];
            (self.delay > 0 || late == 0 || request + late <= frontier) && ran[port] != agreed[port]
        })
    }

    /// With the entries known at `frontier`, repair the requests before
    /// `end`: restore the latest checkpoint at or before the first request
    /// that ran with a state a known entry contradicts, and run again up to
    /// `end`. Returns false if a request halts.
    fn repair(&mut self, frontier: u32, end: u32) -> Result<bool, String> {
        self.known = frontier;
        // Earlier requests were repaired when their last entries arrived.
        let first = (end.saturating_sub(self.window).max(self.first)..end)
            .find(|&request| self.mispredicted(request, frontier));
        let Some(first) = first else {
            return Ok(true);
        };
        let Some(position) = self.checkpoints.iter().rposition(|(at, _)| *at <= first) else {
            return Err(format!(
                "request {first} needs a repair, but no checkpoint at or before it remains"
            ));
        };
        let (from, _) = self.checkpoints[position];
        // Later checkpoints describe the timeline being replaced.
        self.checkpoints.truncate(position + 1);
        let snapshot = &self.checkpoints[position].1;
        self.restore
            .time(|| self.session.restore(snapshot))
            .map_err(|error| format!("restoring before request {from}: {error}"))?;
        #[cfg(feature = "native-cpu")]
        if let Some(native) = &mut self.native {
            native.restart();
        }
        self.rollbacks += 1;
        self.replayed += end - from;
        self.longest = self.longest.max(end - from);
        for request in from..end {
            if !self.run(request, frontier, true) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Publish the effects of the requests that are now confirmed together
    /// with every request before them.
    fn publish(&mut self) {
        while self.published.mismatch.is_none()
            && self.published.requests < self.first as usize + self.records.len()
            && self.confirmed(self.published.requests as u32, self.known)
        {
            let published = &mut self.published;
            let record = &mut self.records[published.requests - self.first as usize];
            let effects = record.held.take().expect("held until published");
            published
                .digests
                .push(effects.digest(record.outcome, record.ticks));
            published.pcm.update(&effects.pcm);
            published.audio_frames += effects.pcm.len() / 4;
            published.audio_incomplete |= effects.incomplete;
            let request = published.requests as u32 + 1;
            for (published, motor) in published.rumble.iter_mut().zip(effects.rumble) {
                if let (Some((on, requests)), Some(motor)) = (published, motor) {
                    *on = motor;
                    if motor {
                        requests.on_requests += 1;
                        requests.first_on.get_or_insert(request);
                        requests.last_on = Some(request);
                    }
                }
            }
            for (published, card) in published.cards.iter_mut().zip(effects.cards) {
                if let (Some(published), Some(card)) = (published, card)
                    && card != published.bytes
                {
                    published.bytes = card;
                    published.changes += 1;
                    published.last_change = Some(request);
                }
            }
            if effects.save != published.save {
                published.save = effects.save;
                published.save_changes += 1;
            }
            published.requests += 1;
        }
    }

    /// After repairing at `frontier`, forget checkpoints no later repair
    /// can need: the latest one at or before the oldest request whose
    /// entries may still change is kept.
    fn forget(&mut self, frontier: u32) {
        let oldest = (frontier + 1).saturating_sub(self.window);
        while self.checkpoints.len() > 1 && self.checkpoints[1].0 <= oldest {
            self.checkpoints.pop_front();
        }
    }

    /// The machine state after the last published request. When later
    /// requests ran on predictions, restore the latest checkpoint at or
    /// before it and run the confirmed requests up to it again on the
    /// session's engine, checking each against what it published. The
    /// machine then no longer holds the session's speculative state.
    fn confirmed_state(&mut self) -> Result<CartridgeSnapshot, String> {
        let target = self.published.requests as u32;
        if target < self.first + self.records.len() as u32 {
            let Some((from, snapshot)) =
                self.checkpoints.iter().rev().find(|(at, _)| *at <= target)
            else {
                return Err(format!(
                    "no checkpoint at or before request {target} remains"
                ));
            };
            let from = *from;
            self.restore
                .time(|| self.session.restore(snapshot))
                .map_err(|error| format!("restoring before request {from}: {error}"))?;
            #[cfg(feature = "native-cpu")]
            if let Some(native) = &mut self.native {
                native.restart();
            }
            for request in from..target {
                let outcome = match self.field(self.agreed(request), true) {
                    CartridgeField::Field => "field",
                    CartridgeField::NoField => "no_field",
                    CartridgeField::Halted(_) => "halted",
                };
                let batches = self.session.take_audio();
                let ticks = self.session.machine().observe_cpu().time.ticks();
                let digest = self.effects(&batches).digest(outcome, ticks);
                if self.published.digests[(request - self.first) as usize] != digest {
                    return Err(format!(
                        "request {request} ran again with other effects than it published"
                    ));
                }
                self.published.rechecked += 1;
            }
        }
        self.session
            .snapshot()
            .ok_or_else(|| String::from("the machine stopped between requests"))
    }
}

fn native_json(rollback: &Rollback) -> serde_json::Value {
    #[cfg(feature = "native-cpu")]
    if let Some(native) = &rollback.native {
        return native.json();
    }
    let _ = rollback;
    serde_json::Value::Null
}

/// The first line of a --recovery-out file. Change it with the layout.
const RECOVERY_TAG: &str = "pinch64-session-recovery 1\n";

/// A recovery file holds the machine state, all of RDRAM included.
const RECOVERY_READ_LIMIT: u64 = 64 * 1024 * 1024;

/// A --recovery-out file: the tag, the number of requests the state
/// follows, the contract's length and text, then the encoded snapshot.
fn recovery_file(contract: &Contract, requests: u32, snapshot: &CartridgeSnapshot) -> Vec<u8> {
    let contract = contract.to_text();
    let mut bytes = format!(
        "{RECOVERY_TAG}requests {requests}\ncontract {}\n",
        contract.len()
    )
    .into_bytes();
    bytes.extend_from_slice(contract.as_bytes());
    bytes.extend(snapshot.to_bytes());
    bytes
}

/// Restore the state of the --recovery-out file at `path` into `session`
/// if it was written for the machine `ours` describes, and return how many
/// requests it follows.
fn resume(
    path: &Path,
    ours: &Contract,
    session: &mut CartridgeSession,
    fields: u32,
) -> Result<u32, String> {
    let label = format!("--resume {}", path.display());
    let bytes = crate::case::read_bounded(path, RECOVERY_READ_LIMIT, "--resume")
        .map_err(|error| error.to_string())?;
    let invalid = || format!("{label}: not a Pinch64 session recovery file");
    let rest = bytes
        .strip_prefix(RECOVERY_TAG.as_bytes())
        .ok_or_else(invalid)?;
    let line = |rest: &[u8], name: &str| -> Result<(u64, usize), String> {
        let end = rest
            .iter()
            .position(|&byte| byte == b'\n')
            .ok_or_else(invalid)?;
        let value = std::str::from_utf8(&rest[..end])
            .ok()
            .and_then(|line| line.strip_prefix(name))
            .and_then(|value| value.parse().ok())
            .ok_or_else(invalid)?;
        Ok((value, end + 1))
    };
    let (requests, used) = line(rest, "requests ")?;
    let rest = &rest[used..];
    let (length, used) = line(rest, "contract ")?;
    let rest = &rest[used..];
    let length = usize::try_from(length).map_err(|_| invalid())?;
    if rest.len() < length {
        return Err(invalid());
    }
    let (text, snapshot) = rest.split_at(length);
    let theirs = std::str::from_utf8(text)
        .map_err(|_| invalid())
        .and_then(|text| Contract::parse(text).map_err(|error| format!("{label}: {error}")))?;
    let differences = ours.differences(&theirs);
    if !differences.is_empty() {
        return Err(format!(
            "{label}: the recovery file is for another machine:\n- {}",
            differences.join("\n- ")
        ));
    }
    let requests = u32::try_from(requests).map_err(|_| invalid())?;
    if requests >= fields {
        return Err(format!(
            "{label}: the session already ran {requests} requests, so --fields must be greater"
        ));
    }
    let snapshot = CartridgeSnapshot::from_bytes(snapshot, session)
        .map_err(|error| format!("{label}: {error}"))?;
    session
        .restore(&snapshot)
        .map_err(|error| format!("{label}: {error}"))?;
    Ok(requests)
}

/// A contract's lines are short, but `patches` names every patch.
const CONTRACT_READ_LIMIT: u64 = 64 * 1024;

/// Refuse a session whose peer, as its contract at `path` describes it,
/// would boot anything other than `ours`.
fn join(path: &Path, ours: &Contract) -> Result<(), String> {
    let label = format!("--join {}", path.display());
    let bytes = crate::case::read_bounded(path, CONTRACT_READ_LIMIT, "--join")
        .map_err(|error| error.to_string())?;
    let text = String::from_utf8(bytes).map_err(|_| format!("{label}: not UTF-8 text"))?;
    let theirs = Contract::parse(&text).map_err(|error| format!("{label}: {error}"))?;
    let differences = ours.differences(&theirs);
    if differences.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{label}: the peer would boot another machine, so the session does not start:\n- {}",
        differences.join("\n- ")
    ))
}

pub fn run(options: &RollbackOptions) -> Result<ExitCode, String> {
    let fail = |stage| options.format.startup_failure(stage);
    let bytes = crate::case::read_bounded(
        options.image,
        pinch64_core::CARTRIDGE_ROM_MAX_BYTES as u64,
        "cartridge image",
    )
    .inspect_err(|_| fail(StartupStage::ReadImage))
    .map_err(|error| error.to_string())?;
    let (bytes, patches) = if options.patches.is_empty() {
        (bytes, Vec::new())
    } else {
        let (bytes, patched) = super::apply_patches(options.patches, options.format, bytes)?;
        let patches = patched.patches.into_iter().map(|(sha256, _)| sha256);
        (bytes, patches.collect())
    };
    let save = options
        .save
        .map(|path| {
            crate::case::read_bounded(path, super::SAVE_READ_LIMIT, "save file")
                .map(Vec::into_boxed_slice)
        })
        .transpose()
        .inspect_err(|_| fail(StartupStage::ReadSave))
        .map_err(|error| error.to_string())?;
    let save_id = save.as_deref().map(pinch64_host::sha256_hex);
    let inputs: Vec<_> = [
        Some(("cartridge image", options.image)),
        Some(("--input", options.input)),
        options.save.map(|path| ("--save", path)),
        options.join.map(|path| ("--join", path)),
        options.resume.map(|path| ("--resume", path)),
    ]
    .into_iter()
    .flatten()
    .chain(
        options
            .patches
            .iter()
            .map(|path| ("--patch", path.as_path())),
    )
    .chain(options.controller_paks.iter().map(|(port, path)| {
        let name = if *port == 0 {
            "--controller-pak"
        } else {
            "--port-controller-pak"
        };
        (name, path.as_path())
    }))
    .collect();
    let outputs: Vec<_> = [
        options.save_out.map(|path| ("--save-out", path)),
        options.contract_out.map(|path| ("--contract-out", path)),
        options.recovery_out.map(|path| ("--recovery-out", path)),
    ]
    .into_iter()
    .flatten()
    .chain(
        options
            .pak_out
            .iter()
            .map(|(_, path)| ("--pak-out", path.as_path())),
    )
    .collect();
    pinch64_host::check_output_paths(&inputs, &outputs)
        .inspect_err(|_| fail(StartupStage::OutputPaths))?;
    let hardware = LaunchHardware {
        expansion_pak: options.expansion_pak,
        ..LaunchHardware::default()
    };
    if let Some(port) = (0..4).find(|port| {
        options
            .rumble_paks
            .iter()
            .filter(|&given| given == port)
            .count()
            > 1
    }) {
        fail(StartupStage::Input);
        return Err(format!(
            "--port-rumble-pak: port {} is given twice",
            port + 1
        ));
    }
    let cards = controller_paks(options).inspect_err(|_| fail(StartupStage::Input))?;
    // What the core resolves from the image, for the contract. Boot refuses
    // an image that is no cartridge.
    let cartridge = pinch64_core::CartridgeImage::from_bytes(bytes.clone())
        .ok()
        .map(|image| Cartridge::of(&image));
    let mut accessories: [Option<Accessory>; 4] =
        cards.map(|card| card.map(Accessory::ControllerPak));
    for &port in options.rumble_paks {
        accessories[port] = Some(Accessory::RumblePak);
    }
    let [primary, others @ ..] = accessories;
    let mut session = CartridgeSession::boot_with_accessory(bytes, save, hardware, primary)
        .inspect_err(|_| fail(StartupStage::Boot))
        .map_err(|error| format!("{}: {error}", options.image.display()))?;
    for (port, accessory) in (1..).zip(others) {
        if accessory.is_some() {
            assert!(
                session.set_extra_accessory(port, accessory),
                "a session that just booted takes a Pak in ports 2 to 4"
            );
        }
    }
    if !cfg!(feature = "native-rsp") {
        session.set_native_rsp(false);
    }
    let (script, _) =
        super::load_script(options.input, false).inspect_err(|_| fail(StartupStage::Input))?;
    let mut start = booted(&session, hardware, save_id);
    let label = options.input.display().to_string();
    let (script, clock) = super::check_script(
        &label,
        script,
        &lower_hex(&session.cartridge_sha256()),
        &mut start,
        Some(options.fields),
        hardware,
        &[],
    )
    .inspect_err(|_| fail(StartupStage::Input))?;
    if let Some(clock) = clock {
        assert!(
            session.set_cartridge_clock(clock),
            "a booted session with a clock accepts a whole-second state"
        );
    }
    let mut late = [0; 4];
    for &(port, requests) in options.late {
        if late[port] != 0 {
            fail(StartupStage::Input);
            return Err(format!("--late: port {} is given twice", port + 1));
        }
        late[port] = requests;
    }
    // Occupancy is agreed before the session, so it cannot change on a
    // late port: a prediction could not know of the change.
    let first = script.ports_at(0);
    let connected = first.map(|port| port.is_some());
    for request in 1..options.fields {
        let ports = script.ports_at(u64::from(request));
        if let Some(port) =
            (0..4).find(|&port| late[port] != 0 && ports[port].is_some() != connected[port])
        {
            fail(StartupStage::Input);
            return Err(format!(
                "{label}: port {} is late, so it must stay {} for the session, but request {request} {} it",
                port + 1,
                if connected[port] {
                    "connected"
                } else {
                    "empty"
                },
                if connected[port] {
                    "disconnects"
                } else {
                    "connects"
                },
            ));
        }
    }
    let renderer =
        contract_renderer(options.render).inspect_err(|_| fail(StartupStage::Renderer))?;
    let contract = Contract::new(&ContractParts {
        core: &pinch64_core::snapshot_schema(),
        host: &pinch64_host::session::host_build(),
        render: if options.render {
            Render::Scale(1)
        } else {
            Render::Off
        },
        renderer: renderer.as_ref(),
        native_cpu: options.native_cpu,
        native_rsp: session.native_rsp(),
        cartridge: cartridge.expect("the image booted"),
        program: &lower_hex(&session.cartridge_sha256()),
        patches: &patches,
        cheats: &[],
        start: &start,
        connected,
        timeline: if options.delay {
            Timeline::Delay(late.into_iter().max().unwrap_or(0))
        } else {
            Timeline::Predict
        },
    });
    if let Some(path) = options.contract_out {
        pinch64_host::write_state(path, contract.to_text().as_bytes())
            .inspect_err(|_| fail(StartupStage::Contract))
            .map_err(|error| format!("--contract-out {}: {error}", path.display()))?;
    }
    if let Some(path) = options.join {
        join(path, &contract).inspect_err(|_| fail(StartupStage::Contract))?;
    }
    let renderer = if options.render {
        Some(super::attach_renderer(
            &mut session,
            hardware.expansion_pak,
            1,
            true,
            false,
            options.format,
        )?)
    } else {
        None
    };
    let first = match options.resume {
        Some(path) => resume(path, &contract, &mut session, options.fields)
            .inspect_err(|_| fail(StartupStage::Resume))?,
        None => 0,
    };
    let window = late.into_iter().max().unwrap_or(0);
    // What is published starts from the boot or the resumed state.
    let boot_save = session.save().map(Box::from);
    let boot_rumble: [Option<(bool, paks::MotorRequests)>; 4] = std::array::from_fn(|port| {
        paks::motor(&session, port).map(|on| (on, paks::MotorRequests::default()))
    });
    let boot_cards: [Option<PublishedCard>; 4] = std::array::from_fn(|port| {
        paks::card(&session, port).map(|card| PublishedCard {
            bytes: Box::new(*card),
            changes: 0,
            last_change: None,
        })
    });
    let mut rollback = Rollback {
        session,
        script: &script,
        late,
        window,
        connected,
        first,
        ran: Vec::new(),
        records: Vec::new(),
        checkpoints: VecDeque::new(),
        halt: None,
        known: 0,
        rollbacks: 0,
        replayed: 0,
        longest: 0,
        unavailable: 0,
        capture: Times::default(),
        restore: Times::default(),
        request: Times::default(),
        replay: Times::default(),
        replay_pictures: options.replay_pictures,
        published: Published {
            requests: first as usize,
            pcm: Sha256::new(),
            audio_frames: 0,
            audio_incomplete: false,
            save: boot_save,
            rumble: boot_rumble,
            cards: boot_cards,
            save_changes: 0,
            digests: Vec::new(),
            rechecked: 0,
            mismatch: None,
        },
        checkpoint_every: options.checkpoint_every,
        // `--late` is required, so a delay-based session has a delay.
        delay: if options.delay { window } else { 0 },
        #[cfg(feature = "native-cpu")]
        native: options.native_cpu.then(Native::default),
    };
    let mut problem = None;
    let mut ran = true;
    for frontier in first..options.fields {
        ran = match rollback.repair(frontier, frontier) {
            Ok(ran) => ran,
            Err(error) => {
                problem = Some(error);
                false
            }
        };
        if !ran {
            break;
        }
        rollback.forget(frontier);
        rollback.publish();
        if !rollback.run(frontier, frontier, false) {
            ran = false;
            break;
        }
    }
    // Every entry is known once the inputs stop arriving, unless they never
    // arrive.
    let complete = ran
        && !options.interrupt
        && match rollback.repair(options.fields + window, options.fields) {
            Ok(ran) => ran,
            Err(error) => {
                problem = Some(error);
                false
            }
        };
    // A failed repair leaves a divergence unresolved: nothing after it is
    // published.
    if problem.is_none() {
        rollback.publish();
    }
    let complete = complete && rollback.published.mismatch.is_none();
    if let Some(mismatch) = &rollback.published.mismatch {
        add_problem(&mut problem, mismatch.clone());
    }
    // An interrupted session finishes when every request ran and what it
    // published holds; its predictions stay unrepaired.
    let finished = if options.interrupt {
        ran && rollback.published.mismatch.is_none()
    } else {
        complete
    };
    let last_executed = rollback.first + rollback.records.len() as u32;
    let speculative =
        rollback.halt.is_some() && !rollback.confirmed(last_executed - 1, rollback.known);
    let mut recovery_written = None;
    if let Some(path) = options.recovery_out {
        let written = rollback
            .confirmed_state()
            .and_then(|snapshot| {
                let requests = rollback.published.requests as u32;
                pinch64_host::write_state(path, &recovery_file(&contract, requests, &snapshot))
                    .map_err(|error| error.to_string())
            })
            .map_err(|error| format!("--recovery-out {}: {error}", path.display()));
        recovery_written = Some(written.is_ok());
        if let Err(error) = written {
            add_problem(&mut problem, error);
        }
    }
    let published = &rollback.published;
    let mut save_written = false;
    if let Some(path) = options.save_out {
        match &published.save {
            Some(bytes) => match super::write_save(path, bytes) {
                Ok(()) => save_written = true,
                Err(error) => add_problem(&mut problem, error),
            },
            None => add_problem(
                &mut problem,
                format!(
                    "--save-out: the image has no recognized save board, so {} was not written",
                    path.display()
                ),
            ),
        }
    }
    // Each port's published card goes to its own file only.
    let mut paks_written = [None; 4];
    for (port, path) in options.pak_out {
        let card = published.cards[*port]
            .as_ref()
            .expect("--pak-out was checked against the mounted cards");
        let result = pinch64_host::create_owned_state(path, &card.bytes[..]);
        paks_written[*port] = Some(result.is_ok());
        if let Err(error) = result {
            add_problem(
                &mut problem,
                format!("--pak-out {}={}: {error}", port + 1, path.display()),
            );
        }
    }
    let checkpoint_bytes = rollback
        .checkpoints
        .back()
        .map(|(_, snapshot)| snapshot.to_bytes().len());
    let report = serde_json::json!({
        "format": "pinch64-cartridge-rollback",
        "version": 1,
        "cartridge_sha256": lower_hex(&rollback.session.cartridge_sha256()),
        "renderer": renderer,
        "engine": if options.native_cpu { "native" } else { "reference" },
        "native_cpu": native_json(&rollback),
        "requested_fields": options.fields,
        "mode": if options.delay { "delay" } else { "rollback" },
        "input_delay": rollback.delay,
        "late": options.late.iter().map(|&(port, requests)| serde_json::json!({
            "port": port + 1,
            "requests": requests,
        })).collect::<Vec<_>>(),
        "complete": complete,
        "halt": rollback.halt.as_ref().map(|(reason, detail)| serde_json::json!({
            "kind": reason,
            "detail": detail,
            "speculative": speculative,
        })),
        "problem": problem,
        "resumed_after": options.resume.is_some().then_some(rollback.first),
        "interrupted": options.interrupt,
        "fields": rollback.records.iter().zip(rollback.first..).map(|(record, request)| serde_json::json!({
            "index": request + 1,
            "outcome": record.outcome,
            "ticks": record.ticks,
            "replay_trace": record.trace,
            "replayed": record.replayed,
            "confirmed": rollback.confirmed(request, rollback.known),
        })).collect::<Vec<_>>(),
        "published": {
            "requests": published.requests,
            "audio": {
                "frames": published.audio_frames,
                "pcm_sha256": lower_hex(&published.pcm.clone().finalize()),
                "incomplete": published.audio_incomplete,
            },
            "save": published.save.as_ref().map(|save| serde_json::json!({
                "sha256": pinch64_host::sha256_hex(save),
                "changes": published.save_changes,
            })),
            "rechecked_requests": published.rechecked,
            "controller_paks": published.cards.each_ref().map(|card| card.as_ref().map(|card| serde_json::json!({
                "sha256": pinch64_host::sha256_hex(&card.bytes[..]),
                "changes": card.changes,
                "last_change": card.last_change,
            }))),
            "rumble": published.rumble.map(|motor| motor.map(|(motor_on, requests)| {
                let mut report = serde_json::json!({"motor_on": motor_on});
                report.as_object_mut().expect("an object").extend(
                    serde_json::to_value(requests)
                        .expect("serializable")
                        .as_object()
                        .expect("an object")
                        .clone(),
                );
                report
            })),
        },
        "save_written": save_written,
        "paks_written": paks_written,
        "recovery_written": recovery_written,
        "rollback": {
            "rollbacks": rollback.rollbacks,
            "replayed_requests": rollback.replayed,
            "longest_replay": rollback.longest,
            "checkpoint_every": (rollback.delay == 0).then_some(rollback.checkpoint_every),
            "checkpoints_unavailable": rollback.unavailable,
            "checkpoint_bytes": checkpoint_bytes,
            "capture": rollback.capture.json(),
            "restore": rollback.restore.json(),
            "request": rollback.request.json(),
            "replay_request": rollback.replay.json(),
        },
    });
    if let Some(problem) = &problem {
        eprintln!("incomplete: {problem}");
    }
    match options.format {
        Format::Json => println!("{report}"),
        Format::Text => {
            for record in &rollback.records {
                println!("{}", record.trace);
            }
            if options.resume.is_some() {
                println!("Resumed after {} requests", rollback.first);
            }
            if rollback.delay > 0 {
                println!("Input delay {} requests", rollback.delay);
            }
            println!(
                "Rollbacks {}, requests replayed {}, longest replay {}, checkpoints unavailable {}",
                rollback.rollbacks, rollback.replayed, rollback.longest, rollback.unavailable
            );
            println!(
                "Published {} requests, audio {} frames, save changes {}, rechecked {}",
                published.requests,
                published.audio_frames,
                published.save_changes,
                published.rechecked
            );
            for (port, motor) in published.rumble.iter().enumerate() {
                if let Some((motor_on, requests)) = motor {
                    println!("Port {} Rumble Pak motor on: {motor_on}", port + 1);
                    if let (Some(first), Some(last)) = (requests.first_on, requests.last_on) {
                        println!(
                            "Port {} Rumble Pak motor on at the end of {} published requests (first {first}, last {last})",
                            port + 1,
                            requests.on_requests
                        );
                    }
                }
            }
            for (port, card) in published.cards.iter().enumerate() {
                if let Some(card) = card {
                    print!(
                        "Port {} Controller Pak {}, changed by {} published requests",
                        port + 1,
                        pinch64_host::sha256_hex(&card.bytes[..]),
                        card.changes
                    );
                    match card.last_change {
                        Some(last) => println!(" (last {last})"),
                        None => println!(),
                    }
                }
            }
            if options.interrupt {
                println!("Interrupted: the last predictions were not repaired");
            }
            if recovery_written == Some(true) {
                println!("Recovery point after {} requests", published.requests);
            }
            if let Some((reason, _)) = &rollback.halt {
                println!(
                    "Halted: {reason}{}",
                    if speculative { " on a prediction" } else { "" }
                );
            }
        }
    }
    Ok(if finished && problem.is_none() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// The boot of a session that has not run yet, for its contract.
pub(super) fn booted(
    session: &CartridgeSession,
    hardware: LaunchHardware,
    save: Option<String>,
) -> Start {
    let [pak, second, third, fourth] = paks::identities(session, &Default::default());
    Start::Boot {
        expansion_pak: hardware.expansion_pak,
        eeprom_mode: hardware.eeprom_mode,
        save,
        clock: session
            .cartridge_clock()
            .map(|clock| Start::clock_blocks(&clock)),
        pak,
        ports: [second, third, fourth],
    }
}

/// The renderer a contract names: none unless the session renders.
pub(super) fn contract_renderer(render: bool) -> Result<Option<[u8; 32]>, String> {
    if !render {
        return Ok(None);
    }
    // The renderer is attached by this crate's own `rdp` feature, which
    // pinch64-host's can be enabled without.
    cfg!(feature = "rdp")
        .then(pinch64_host::session::renderer_build)
        .flatten()
        .map(Some)
        .ok_or_else(|| {
            String::from(
                "--render: this build has no renderer; rebuild pinch64-headless with --features rdp",
            )
        })
}

/// Read the Controller Pak of each port, refusing a port with two Paks and
/// a --pak-out for a port without a card or given twice.
fn controller_paks(options: &RollbackOptions) -> Result<[Option<Card>; 4], String> {
    let mut cards: [Option<Card>; 4] = Default::default();
    for (port, path) in options.controller_paks {
        if cards[*port].is_some() || options.rumble_paks.contains(port) {
            return Err(format!("more than one Pak for port {}", port + 1));
        }
        cards[*port] = Some(paks::read_card(path)?);
    }
    let mut requested = [false; 4];
    for (port, _) in options.pak_out {
        if std::mem::replace(&mut requested[*port], true) {
            return Err(format!("more than one --pak-out for port {}", port + 1));
        }
        if cards[*port].is_none() {
            return Err(format!(
                "--pak-out requires a Controller Pak on port {}",
                port + 1
            ));
        }
    }
    Ok(cards)
}

/// Keep every problem, as `cartridge run` does.
fn add_problem(problem: &mut Option<String>, another: String) {
    *problem = Some(match problem.take() {
        Some(first) => format!("{first}; {another}"),
        None => another,
    });
}
