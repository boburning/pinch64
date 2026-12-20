// SPDX-License-Identifier: GPL-3.0-or-later

//! Drive Pinch64 cartridge sessions with GGRS and compare every field's
//! machine state with a plain run of the same confirmed script.
//!
//! Two modes:
//! - `p2p`: two peers in one process, each with its own session and its own
//!   GGRS `P2PSession`, joined by an in-memory transport that delivers each
//!   packet a fixed number of loop turns later. Each connected port belongs
//!   to one peer, which feeds that port's script entries as local input.
//! - `sync-test`: one `SyncTestSession`, which rolls back and resimulates
//!   every request by the check distance and compares checksums.
//!
//! The expectation is independent of GGRS: one session runs the script with
//! no rollback, and each field's state digest (SHA-256 of the encoded
//! `CartridgeSnapshot`) is recorded. A peer's field digest is the one from
//! the last time it ran that field. With input delay, the plain run applies
//! each entry that many fields late. `--perturb` makes peer 1 diverge, to
//! check that GGRS reports it. See README.md for the options and results.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

use ggrs::{
    Config, DesyncDetection, GgrsEvent, GgrsRequest, Message, NonBlockingSocket, P2PSession,
    PlayerType, PredictRepeatLast, SessionBuilder, SessionState,
};
use pinch64_core::ControllerState;
use pinch64_host::script::Script;
use pinch64_host::{CartridgeField, CartridgeSession, CartridgeSnapshot};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// One controller's state, as GGRS sends it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Pad {
    buttons: u16,
    x: i8,
    y: i8,
}

impl From<ControllerState> for Pad {
    fn from(state: ControllerState) -> Self {
        Self {
            buttons: state.buttons,
            x: state.x,
            y: state.y,
        }
    }
}

impl From<Pad> for ControllerState {
    fn from(pad: Pad) -> Self {
        Self {
            buttons: pad.buttons,
            x: pad.x,
            y: pad.y,
        }
    }
}

struct Trial;

impl Config for Trial {
    type Input = Pad;
    type InputPredictor = PredictRepeatLast;
    type State = CartridgeSnapshot;
    type Address = usize;
}

/// Packets in flight between the two peers, delivered after `latency`
/// loop turns.
struct Network {
    turn: u64,
    latency: u64,
    in_flight: VecDeque<(u64, usize, usize, Message)>,
    sent: u64,
}

struct Socket {
    me: usize,
    network: Rc<RefCell<Network>>,
}

impl NonBlockingSocket<usize> for Socket {
    fn send_to(&mut self, message: &Message, to: &usize) {
        let mut network = self.network.borrow_mut();
        let due = network.turn + network.latency;
        network
            .in_flight
            .push_back((due, self.me, *to, message.clone()));
        network.sent += 1;
    }

    fn receive_all_messages(&mut self) -> Vec<(usize, Message)> {
        let mut network = self.network.borrow_mut();
        let turn = network.turn;
        let mut received = Vec::new();
        network.in_flight.retain(|(due, from, to, message)| {
            let arrived = *due <= turn && *to == self.me;
            if arrived {
                received.push((*from, message.clone()));
            }
            !arrived
        });
        received
    }
}

struct Options {
    image: String,
    script: String,
    fields: u32,
    /// The peer (0 or 1) that owns each port.
    owner: [usize; 4],
    latency: u64,
    max_prediction: usize,
    input_delay: usize,
    sparse: bool,
    /// Fields between GGRS desync checks; 0 turns them and their
    /// checksums off.
    desync_interval: u32,
    /// The field before which peer 1 runs one extra field, to check that
    /// GGRS reports the desync.
    perturb: Option<usize>,
    sync_test: Option<usize>,
}

fn parse() -> Result<Options, String> {
    let mut args = std::env::args().skip(1);
    let mut options = Options {
        image: String::new(),
        script: String::new(),
        fields: 0,
        owner: [0, 1, 1, 1],
        latency: 2,
        max_prediction: 8,
        input_delay: 0,
        sparse: false,
        desync_interval: 1,
        perturb: None,
        sync_test: None,
    };
    let mut positional = Vec::new();
    // Options that only a two-peer run uses.
    let mut peer_option = None;
    while let Some(arg) = args.next() {
        if [
            "--owner",
            "--latency",
            "--sparse",
            "--desync-interval",
            "--perturb",
        ]
        .contains(&arg.as_str())
        {
            peer_option = Some(arg.clone());
        }
        match arg.as_str() {
            "--fields" => options.fields = number(args.next(), &arg)?,
            "--latency" => options.latency = number(args.next(), &arg)?,
            "--max-prediction" => options.max_prediction = number(args.next(), &arg)?,
            "--input-delay" => options.input_delay = number(args.next(), &arg)?,
            "--sparse" => options.sparse = true,
            "--perturb" => options.perturb = Some(number(args.next(), &arg)?),
            "--desync-interval" => options.desync_interval = number(args.next(), &arg)?,
            "--sync-test" => options.sync_test = Some(number(args.next(), &arg)?),
            "--owner" => {
                let value = args.next().ok_or("--owner needs PORT=PEER")?;
                let (port, peer) = value.split_once('=').ok_or("--owner needs PORT=PEER")?;
                let port: usize = port.parse().map_err(|_| "--owner: bad port")?;
                let peer: usize = peer.parse().map_err(|_| "--owner: bad peer")?;
                if !(1..=4).contains(&port) || peer > 1 {
                    return Err("--owner: ports 1 to 4, peers 0 and 1".into());
                }
                options.owner[port - 1] = peer;
            }
            _ if arg.starts_with("--") => return Err(format!("unknown option {arg}")),
            _ => positional.push(arg),
        }
    }
    let [image, script] = <[String; 2]>::try_from(positional)
        .map_err(|_| "usage: pinch64-ggrs-trial IMAGE SCRIPT --fields N [options]")?;
    if options.fields == 0 {
        return Err("--fields must be at least 1".into());
    }
    if let (Some(_), Some(option)) = (options.sync_test, peer_option) {
        return Err(format!("{option} needs two peers, not --sync-test"));
    }
    options.image = image;
    options.script = script;
    Ok(options)
}

fn number<T: std::str::FromStr>(value: Option<String>, what: &str) -> Result<T, String> {
    value
        .ok_or_else(|| format!("{what} needs a value"))?
        .parse()
        .map_err(|_| format!("{what}: not a number in range"))
}

fn digest(session: &CartridgeSession) -> [u8; 32] {
    let snapshot = session
        .snapshot()
        .expect("a request boundary without RDP output");
    Sha256::digest(snapshot.to_bytes()).into()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn boot(bytes: &[u8]) -> CartridgeSession {
    let mut session = CartridgeSession::boot(bytes.to_vec(), None).expect("the image boots");
    session.set_native_rsp(false);
    session
}

fn run(session: &mut CartridgeSession, ports: [Option<ControllerState>; 4]) {
    match session.run_field_with_ports(ports) {
        CartridgeField::Field | CartridgeField::NoField => {}
        CartridgeField::Halted(halt) => panic!("the guest halted: {halt:?}"),
    }
}

/// One peer: its machine and its GGRS session.
struct Peer {
    machine: Machine,
    ggrs: P2PSession<Trial>,
}

/// A machine that fulfils GGRS requests, and what it measured.
struct Machine {
    session: CartridgeSession,
    /// Ports, counted from 0, of each GGRS player handle.
    handles: Vec<usize>,
    /// The field the next advance runs.
    frame: usize,
    /// Each field's digest from its last execution.
    digests: Vec<Option<[u8; 32]>>,
    stats: Stats,
    /// Whether saves carry desync checksums.
    checksums: bool,
    /// The field before which this machine runs one extra field, every
    /// time it runs it, replays included.
    perturb: Option<usize>,
}

#[derive(Default, Serialize)]
struct Stats {
    saves: u64,
    loads: u64,
    advances: u64,
    prediction_stalls: u64,
    desyncs: u64,
    longest_rollback: u64,
    /// Time to capture snapshots for GGRS.
    save_ns: u128,
    /// Time to hash captured snapshots into GGRS desync checksums.
    checksum_ns: u128,
    load_ns: u128,
    advance_ns: u128,
    /// Time the trial spends hashing each field for its own comparison.
    digest_ns: u128,
}

impl Machine {
    fn new(bytes: &[u8], handles: &[usize], checksums: bool, perturb: Option<usize>) -> Self {
        Self {
            session: boot(bytes),
            handles: handles.to_vec(),
            frame: 0,
            digests: Vec::new(),
            stats: Stats::default(),
            checksums,
            perturb,
        }
    }

    /// Apply one batch of GGRS requests.
    fn fulfil(&mut self, requests: Vec<GgrsRequest<Trial>>) {
        let Self {
            session,
            handles,
            frame,
            digests,
            stats,
            checksums,
            perturb,
        } = self;
        let (checksums, perturb) = (*checksums, *perturb);
        let mut since_load: Option<u64> = None;
        for request in requests {
            match request {
                GgrsRequest::SaveGameState { cell, frame: at } => {
                    assert_eq!(at as usize, *frame, "GGRS saves the current frame");
                    let start = Instant::now();
                    let snapshot = session.snapshot().expect("a request boundary");
                    stats.save_ns += start.elapsed().as_nanos();
                    let start = Instant::now();
                    let checksum = checksums.then(|| {
                        let check = Sha256::digest(snapshot.to_bytes());
                        u128::from_le_bytes(check[..16].try_into().unwrap())
                    });
                    stats.checksum_ns += start.elapsed().as_nanos();
                    cell.save(at, Some(snapshot), checksum);
                    stats.saves += 1;
                }
                GgrsRequest::LoadGameState { cell, frame: at } => {
                    let start = Instant::now();
                    // Borrow the stored state rather than clone it with `load`.
                    let snapshot = cell.data().expect("a saved state");
                    session.restore(&snapshot).expect("restore");
                    drop(snapshot);
                    stats.loads += 1;
                    stats.load_ns += start.elapsed().as_nanos();
                    since_load = Some(0);
                    *frame = at as usize;
                }
                GgrsRequest::AdvanceFrame { inputs } => {
                    let start = Instant::now();
                    let mut ports = [None; 4];
                    for (&port, (pad, _status)) in handles.iter().zip(inputs) {
                        ports[port] = Some(ControllerState::from(pad));
                    }
                    // Every run of the field diverges, replays included.
                    if perturb == Some(*frame) {
                        run(
                            session,
                            ports.map(|port| port.map(|_| ControllerState::default())),
                        );
                    }
                    run(session, ports);
                    stats.advances += 1;
                    stats.advance_ns += start.elapsed().as_nanos();
                    if digests.len() <= *frame {
                        digests.resize(*frame + 1, None);
                    }
                    let start = Instant::now();
                    digests[*frame] = Some(digest(session));
                    stats.digest_ns += start.elapsed().as_nanos();
                    *frame += 1;
                    if let Some(count) = &mut since_load {
                        *count += 1;
                        stats.longest_rollback = stats.longest_rollback.max(*count);
                    }
                }
            }
        }
    }
}

/// The per-field digests of a run with no rollback, where every port's
/// entry takes effect `delay` fields late and connected ports rest before
/// the first, as GGRS input delay does.
fn plain(bytes: &[u8], script: &Script, fields: u32, delay: u32) -> Vec<[u8; 32]> {
    let mut session = boot(bytes);
    let at_rest = script
        .ports_at(0)
        .map(|port| port.map(|_| ControllerState::default()));
    (0..fields)
        .map(|field| {
            let ports = match field.checked_sub(delay) {
                Some(entry) => script.ports_at(u64::from(entry)),
                None => at_rest,
            };
            run(&mut session, ports);
            digest(&session)
        })
        .collect()
}

fn main() -> std::process::ExitCode {
    let options = match parse() {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}");
            return std::process::ExitCode::from(2);
        }
    };
    let bytes = std::fs::read(&options.image).expect("read the image");
    let script = Script::parse(&std::fs::read_to_string(&options.script).expect("read the script"))
        .expect("a controller script");
    let connected: Vec<usize> = (0..4)
        .filter(|&port| script.ports_at(0)[port].is_some())
        .collect();
    // A peer with no connected port has no remote endpoint to sync with.
    if options.sync_test.is_none()
        && !(0..2).all(|peer| connected.iter().any(|&port| options.owner[port] == peer))
    {
        eprintln!("each peer must own at least one connected port");
        return std::process::ExitCode::from(2);
    }
    for field in 0..u64::from(options.fields) {
        let now = script.ports_at(field);
        assert!(
            (0..4).all(|port| now[port].is_some() == connected.contains(&port)),
            "connected ports stay connected for the trial"
        );
    }
    let start = Instant::now();
    let expected = plain(&bytes, &script, options.fields, options.input_delay as u32);
    let plain_ns = start.elapsed().as_nanos();
    let start = Instant::now();
    let report = match options.sync_test {
        Some(distance) => sync_test(&options, &bytes, &script, &connected, distance),
        None => p2p(&options, &bytes, &script, &connected),
    };
    let trial_ns = start.elapsed().as_nanos();
    let (peers, extra) = report;
    // A sync-test checksum mismatch fails the run on its own.
    let mut matched = extra.get("error").is_none_or(|error| error.is_null());
    let peers_json: Vec<_> = peers
        .iter()
        .map(|(digests, stats)| {
            let first_divergence = (0..options.fields as usize)
                .find(|&field| digests.get(field).copied().flatten() != Some(expected[field]));
            // A desync report is a failure unless the run made one.
            matched &= first_divergence.is_none()
                && (options
                    .perturb
                    .is_some_and(|field| field < options.fields as usize)
                    || stats.desyncs == 0);
            serde_json::json!({
                "first_divergence": first_divergence,
                "stats": stats,
            })
        })
        .collect();
    let report = serde_json::json!({
        "format": "pinch64-ggrs-trial",
        "mode": if options.sync_test.is_some() { "sync-test" } else { "p2p" },
        "fields": options.fields,
        "connected_ports": connected.iter().map(|port| port + 1).collect::<Vec<_>>(),
        "owner": options.owner,
        "latency_turns": options.latency,
        "max_prediction": options.max_prediction,
        "input_delay": options.input_delay,
        "sparse_saving": options.sparse,
        "desync_interval": options.desync_interval,
        "perturb": options.perturb,
        "matched": matched,
        "last_digest": hex(&expected[options.fields as usize - 1]),
        "plain_ns": plain_ns,
        "trial_ns": trial_ns,
        "peers": peers_json,
        "session": extra,
    });
    println!("{report}");
    if matched {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}

type Outcome = (Vec<(Vec<Option<[u8; 32]>>, Stats)>, serde_json::Value);

fn sync_test(
    options: &Options,
    bytes: &[u8],
    script: &Script,
    connected: &[usize],
    distance: usize,
) -> Outcome {
    let mut ggrs = SessionBuilder::<Trial>::new()
        .with_num_players(connected.len())
        .expect("player count")
        .with_max_prediction_window(options.max_prediction)
        .with_check_distance(distance)
        .with_input_delay(options.input_delay)
        .start_synctest_session()
        .expect("a sync-test session");
    let mut machine = Machine::new(bytes, connected, true, None);
    let mut mismatch = None;
    while machine.frame < options.fields as usize {
        for (handle, &port) in connected.iter().enumerate() {
            let pad = script.ports_at(machine.frame as u64)[port].unwrap_or_default();
            ggrs.add_local_input(handle, Pad::from(pad))
                .expect("local input");
        }
        match ggrs.advance_frame() {
            Ok(requests) => machine.fulfil(requests),
            Err(error) => {
                mismatch = Some(error.to_string());
                break;
            }
        }
    }
    (
        vec![(machine.digests, machine.stats)],
        serde_json::json!({ "check_distance": distance, "error": mismatch }),
    )
}

fn p2p(options: &Options, bytes: &[u8], script: &Script, connected: &[usize]) -> Outcome {
    let network = Rc::new(RefCell::new(Network {
        turn: 0,
        latency: options.latency,
        in_flight: VecDeque::new(),
        sent: 0,
    }));
    let mut peers: Vec<Peer> = (0..2)
        .map(|me| {
            let mut builder = SessionBuilder::<Trial>::new()
                .with_num_players(connected.len())
                .expect("player count")
                .with_max_prediction_window(options.max_prediction)
                .with_input_delay(options.input_delay)
                .with_sparse_saving_mode(options.sparse)
                .with_desync_detection_mode(match options.desync_interval {
                    0 => DesyncDetection::Off,
                    interval => DesyncDetection::On { interval },
                })
                .with_disconnect_timeout(Duration::from_secs(600));
            for (handle, &port) in connected.iter().enumerate() {
                let player = if options.owner[port] == me {
                    PlayerType::Local
                } else {
                    PlayerType::Remote(1 - me)
                };
                builder = builder.add_player(player, handle).expect("a player");
            }
            let socket = Socket {
                me,
                network: Rc::clone(&network),
            };
            Peer {
                machine: Machine::new(
                    bytes,
                    connected,
                    options.desync_interval > 0,
                    options.perturb.filter(|_| me == 1),
                ),
                ggrs: builder.start_p2p_session(socket).expect("a P2P session"),
            }
        })
        .collect();
    // Run past the last compared field until every peer has confirmed it and
    // advanced once more, so that its corrections have been applied.
    let target = options.fields as i32 - 1;
    let mut turns = 0u64;
    let mut done = [false; 2];
    while !done.iter().all(|&done| done) {
        turns += 1;
        assert!(turns < 1_000_000, "the peers stopped making progress");
        for (me, peer) in peers.iter_mut().enumerate() {
            peer.ggrs.poll_remote_clients();
            for event in peer.ggrs.events() {
                if let GgrsEvent::DesyncDetected { .. } = event {
                    peer.machine.stats.desyncs += 1;
                }
            }
            if peer.ggrs.current_state() != SessionState::Running {
                continue;
            }
            let confirmed_before = peer.ggrs.confirmed_frame();
            let frame = peer.ggrs.current_frame().max(0) as u64;
            for handle in peer.ggrs.local_player_handles() {
                let port = connected[handle];
                let pad = script.ports_at(frame)[port].unwrap_or_default();
                peer.ggrs
                    .add_local_input(handle, Pad::from(pad))
                    .expect("local input");
            }
            match peer.ggrs.advance_frame() {
                Ok(requests) => {
                    peer.machine.fulfil(requests);
                    // At the prediction limit GGRS returns `Ok` without
                    // running the next frame, sometimes after a rollback in
                    // the same batch, so a stall is a frame that did not
                    // move.
                    if peer.ggrs.current_frame().max(0) as u64 == frame {
                        peer.machine.stats.prediction_stalls += 1;
                    }
                    // With input delay the confirmed frame can run ahead of
                    // the current one, so the last field must also have run.
                    if confirmed_before >= target && frame as i32 > target {
                        done[me] = true;
                    }
                }
                Err(error) => panic!("peer {me}: {error}"),
            }
        }
        network.borrow_mut().turn += 1;
    }
    let sent = network.borrow().sent;
    (
        peers
            .into_iter()
            .map(|peer| (peer.machine.digests, peer.machine.stats))
            .collect(),
        serde_json::json!({ "turns": turns, "packets": sent }),
    )
}
