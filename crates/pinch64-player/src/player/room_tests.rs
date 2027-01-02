// SPDX-License-Identifier: GPL-3.0-or-later

//! Two whole players in rooms over loopback, each on its own worker and in
//! real time. All but one play without a renderer.

use std::collections::VecDeque;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};

use pinch64_room::{Asked, Invite, KNOCKS, Reason};

use super::room::{Knock, Request};
use super::*;
use crate::guest;

const ONE_EACH: [RoomSeat; 4] = [
    RoomSeat::Host,
    RoomSeat::Guest(1),
    RoomSeat::Empty,
    RoomSeat::Empty,
];
const A: u32 = 1 << 8;
const START: u32 = 1 << 17;

/// Poll all four ports for ever, folding the replies into a sum in RDRAM,
/// so that the machine depends on every controller of every request.
/// `variant` makes another game of it.
fn history_game(variant: u32) -> Vec<u8> {
    game_with(variant, &[])
}

/// The same game with 32 KiB of SRAM, to which it writes the sum in every
/// round.
fn saving_game() -> Vec<u8> {
    let mut rom = game_with(
        0,
        &[
            0x3c0f_a460, // t7 = the PI
            0x3418_3100, // t8 = the sum's address
            0xadf8_0000, // PI_DRAM_ADDR
            0x3c18_0800, // t8 = the start of SRAM
            0xadf8_0004, // PI_CART_ADDR
            0x3418_0007, // t8 = 8 bytes
            0xadf8_0008, // PI_RD_LEN
        ],
    );
    rom[0x3c..0x40].copy_from_slice(b"ED\0\x30");
    rom
}

fn game_with(variant: u32, then: &[u32]) -> Vec<u8> {
    const REPLY: u32 = 0x3000;
    const SUM: u32 = 0x3100;
    let build = |frame: u32| {
        let mut code = guest::vi_ntsc(0x10_0000);
        let top = code.len();
        code.extend(guest::pif_exchange(frame, REPLY));
        code.extend([
            0x3c0c_a000,       // t4 = uncached RDRAM
            0x8d8d_0000 | SUM, // t5 = the sum
        ]);
        for word in 0..8 {
            code.extend([
                0x8d8e_0000 | (REPLY + 4 * word), // t6 = a reply word
                0x000d_7840,                      // t7 = t5 << 1
                0x000d_c7c2,                      // t8 = t5 >> 31
                0x01f8_6825,                      // t5 = t7 | t8
                0x01ae_6821,                      // t5 += t6
            ]);
        }
        code.push(0xad8d_0000 | SUM);
        code.extend(then);
        let back = top as i32 - code.len() as i32 - 1;
        code.extend([0x1000_0000 | (back as u32 & 0xffff), 0, variant]);
        if code.len() % 2 == 1 {
            code.push(0);
        }
        code
    };
    let mut code = build(0);
    code = build(0x400 + 4 * code.len() as u32);
    for _ in 0..4 {
        // Read this channel's controller.
        code.extend([0xff01_0401, 0xffff_ffff]);
    }
    code.extend([0xfe00_0000, 0, 0, 0, 0, 0, 0, 1]);
    guest::rom(code)
}

// Each room holds the desktop lock while its players share SDL. Let a few
// long loopback cases use a second process with its own SDL state. Limit
// that lane to one child. Hold the same lock while testing a chosen port
// so the child cannot claim it between the test's close and rebind.
static ROOM_PROCESS: Mutex<()> = Mutex::new(());

fn ran_in_child() -> bool {
    const PARALLEL: &str = "PINCH64_PARALLEL_ROOM_TESTS";
    if std::env::var(PARALLEL).as_deref() != Ok("1") {
        return false;
    }
    let thread = thread::current();
    let name = thread.name().unwrap();
    let child = {
        let _slot = ROOM_PROCESS.lock().unwrap();
        std::process::Command::new(std::env::current_exe().unwrap())
            .env_remove(PARALLEL)
            .args(["--exact", name, "--format", "pretty", "--color", "never"])
            .output()
            .unwrap()
    };
    // A filter matching nothing, or only an ignored case, also exits zero.
    let passed = format!("test {name} ... ok");
    let stdout = String::from_utf8_lossy(&child.stdout);
    assert!(
        child.status.success() && stdout.lines().filter(|line| *line == passed).count() == 1,
        "{name} in child ({})\n{stdout}\n{}",
        child.status,
        String::from_utf8_lossy(&child.stderr)
    );
    true
}

struct Table {
    _devices: std::sync::MutexGuard<'static, ()>,
    folder: tempfile::TempDir,
}

impl Table {
    fn new() -> Self {
        Self {
            _devices: desktop_io_test(),
            folder: tempfile::tempdir().unwrap(),
        }
    }

    fn game(&self, variant: u32) -> PathBuf {
        let path = self.folder.path().join(format!("{variant}.z64"));
        std::fs::write(&path, history_game(variant)).unwrap();
        path
    }
}

fn open(game: &Path, plan: RoomPlan) -> Player {
    let mut player = Player::new(|| {}).unwrap();
    assert!(enter(&mut player, game, plan));
    player
}

/// As [`Player::open_room`], without a renderer.
fn enter(player: &mut Player, game: &Path, plan: RoomPlan) -> bool {
    enter_with(player, game, None, plan)
}

fn enter_patched(player: &mut Player, game: &Path, patch: Option<&Path>, plan: RoomPlan) -> bool {
    let add_on = patch.map(|patch| AddOn::Patch(patch.to_owned()));
    enter_with(player, game, add_on, plan)
}

fn enter_with(player: &mut Player, game: &Path, add_on: Option<AddOn>, plan: RoomPlan) -> bool {
    player.request(Action::Open(OpenGame {
        room: Some(Box::new(Request {
            plan,
            profile: game.parent().unwrap().to_owned(),
            rendered: false,
        })),
        add_on,
        ..OpenGame::for_room(game.to_owned())
    }))
}

fn until(player: &mut Player, done: impl Fn(&Observation) -> bool) -> Observation {
    let begun = Instant::now();
    loop {
        let view = player.observe(false);
        if done(&view) {
            return view;
        }
        assert!(
            begun.elapsed() < Duration::from_secs(60),
            "{:?} {:?} {:?} {:?}",
            view.phase,
            view.pending,
            view.problem,
            view.room
        );
        thread::sleep(Duration::from_millis(2));
    }
}

fn host(game: &Path, ports: [RoomSeat; 4], delay: u32) -> (Player, Invite) {
    let mut player = open(
        game,
        RoomPlan::Host {
            addresses: vec![Ipv4Addr::LOCALHOST.into()],
            ports,
            delay,
            fit_delay: false,
            nearby: false,
            internet: None,
            progress: None,
        },
    );
    let invite = invitation(&mut player);
    (player, invite)
}

fn invitation(player: &mut Player) -> Invite {
    let view = until(player, |view| {
        view.room.as_ref().is_some_and(|room| room.invite.is_some())
    });
    assert_eq!((view.phase, view.pending), (Phase::Home, Pending::Opening));
    view.room.unwrap().invite.unwrap()
}

fn requests(player: &Player) -> usize {
    player.exchange.output.lock().unwrap().room_trace.len()
}

/// Hold `keys` until the player ran `more` further requests.
fn hold(player: &mut Player, keys: u32, more: usize) {
    player.set_keys(keys, true, true);
    let target = requests(player) + more;
    until_ran(player, target);
}

fn until_ran(player: &Player, target: usize) {
    let begun = Instant::now();
    while requests(player) < target {
        assert!(begun.elapsed() < Duration::from_secs(60), "the game stands");
        thread::sleep(Duration::from_millis(1));
    }
}

/// Wait for what the player does by itself before it ran `more` requests,
/// however long a busy computer takes for them.
fn until_due(player: &mut Player, more: usize, due: impl Fn(&Observation) -> bool) -> Observation {
    let last = requests(player) + more;
    let mut ran = (Instant::now(), requests(player));
    loop {
        // Count first, so that the last request's effect is still looked at.
        let now = requests(player);
        let view = player.observe(false);
        if due(&view) {
            return view;
        }
        assert!(
            now < last,
            "not within {more} requests: {:?} {:?} {:?} {:?}",
            view.phase,
            view.pending,
            view.problem,
            view.room
        );
        if now != ran.1 {
            ran = (Instant::now(), now);
        }
        assert!(
            ran.0.elapsed() < Duration::from_secs(60),
            "the game stands: {:?} {:?} {:?} {:?}",
            view.phase,
            view.pending,
            view.problem,
            view.room
        );
        thread::sleep(Duration::from_millis(2));
    }
}

fn trace(player: &Player) -> Vec<(Ports, Option<[u8; 32]>)> {
    player.exchange.output.lock().unwrap().room_trace.clone()
}

fn restarts(player: &Player) -> Vec<usize> {
    let output = player.exchange.output.lock().unwrap();
    output.room_restarts.clone()
}

/// Run a machine of its own with the traced controllers.
fn assert_plain_run_matches(game: &Path, trace: &[(Ports, Option<[u8; 32]>)]) {
    assert_plain_runs_match(game, trace, &[], "", None);
}

/// The same with a new machine for each run that `restarts` begins, and with
/// cheats and a save. Gives what the last machine has saved.
fn assert_plain_runs_match(
    game: &Path,
    trace: &[(Ports, Option<[u8; 32]>)],
    restarts: &[usize],
    cheats: &str,
    save: Option<&[u8]>,
) -> Option<Vec<u8>> {
    let hardware = LaunchHardware {
        expansion_pak: true, // What an unlisted game gets.
        ..LaunchHardware::default()
    };
    let bytes = std::fs::read(game).unwrap();
    let boot = || {
        let bytes = bytes.clone();
        let save = save.map(Box::from);
        let mut plain = CartridgeSession::boot_with_accessory(bytes, save, hardware, None).unwrap();
        plain.set_cheats(Some(Cheats::parse(cheats, 8 << 20).unwrap()));
        plain.set_engine(EngineChoice::at_launch().engine());
        plain
    };
    let mut plain = boot();
    for (request, (ports, state)) in trace.iter().enumerate() {
        if restarts.contains(&request) {
            plain = boot();
        }
        plain.apply_cheats();
        plain.run_field_with_ports(*ports);
        if let Some(state) = state {
            assert_eq!(
                plain.machine().state_digest(),
                *state,
                "request {request} with {ports:?}"
            );
        }
    }
    plain.save().map(<[u8]>::to_vec)
}

/// The save once exactly these requests ran.
fn plain_save(game: &Path, trace: &[(Ports, Option<[u8; 32]>)], save: Option<&[u8]>) -> Vec<u8> {
    assert_plain_runs_match(game, trace, &[], "", save).unwrap()
}

fn until_kept(file: &Path, save: &[u8]) {
    let begun = Instant::now();
    while std::fs::read(file).ok().as_deref() != Some(save) {
        assert!(begun.elapsed() < Duration::from_secs(10), "it is not kept");
        thread::sleep(Duration::from_millis(5));
    }
}

fn end(player: &mut Player) {
    assert!(player.request(Action::Return {
        discard_programming: false
    }));
    let view = until(player, |view| view.pending == Pending::None);
    assert_eq!((view.phase, view.problem), (Phase::Home, Problem::None));
    assert_eq!(view.room, None);
}

#[test]
fn two_players_play_one_game_in_real_time() {
    let table = Table::new();
    let game = table.game(0);
    let (mut host, invite) = host(&game, ONE_EACH, 3);
    let mut guest = open(&game, RoomPlan::Join(invite));
    for (player, port) in [(&mut host, 0), (&mut guest, 1)] {
        let view = until(player, |view| view.phase == Phase::Playing);
        let room = view.room.unwrap();
        assert_eq!(room.ports, std::array::from_fn(|own| own == port));
        assert_eq!((room.delay, room.invite), (3, None));
        assert_eq!(view.presence[0], Presence::Connected);
        assert_eq!(view.presence[1], Presence::Empty);
    }
    let begun = (Instant::now(), requests(&host));
    hold(&mut host, A, 20);
    hold(&mut guest, START, 20);
    hold(&mut host, 0, 20);
    hold(&mut guest, 0, 40);
    until_ran(&host, 90);
    until_ran(&guest, 90);
    let rate = (requests(&host) - begun.1) as f64 / begun.0.elapsed().as_secs_f64();
    // Neither may run ahead of real time. A busy computer can be slower.
    assert!(rate < 66.0, "{rate} requests per second");

    let [ours, theirs] = [trace(&host), trace(&guest)];
    let both = ours.len().min(theirs.len());
    assert!(both >= 90);
    assert_eq!(ours[..both], theirs[..both]);
    let pressed = |port: usize, buttons: u16| {
        ours.iter()
            .filter(|(ports, _)| ports[port].unwrap().buttons == buttons)
            .count()
    };
    // Each player has only its own port, whatever keys the other holds.
    assert!(pressed(0, 0x8000) >= 15 && pressed(0, 0x1000) == 0);
    assert!(pressed(1, 0x1000) >= 15 && pressed(1, 0x8000) == 0);
    assert!(ours.iter().all(|(ports, _)| ports[2..] == [None, None]));

    // Each worker picked up its own press and release. The shared trace
    // shows the release three requests later, on the request after last_held.
    for (player, port) in [(&mut host, 0), (&mut guest, 1)] {
        let sample = player.observe(false).keyboard_sampling;
        assert_eq!((sample.samples, sample.superseded), (2, 0));
        let last_held = ours
            .iter()
            .rposition(|(ports, _)| ports[port].unwrap().buttons != 0)
            .unwrap();
        let released = last_held as u64 + 2; // Requests count from one.
        assert_eq!(sample.last_request + 3, released);
    }

    // The guest leaves. The host goes on with that controller at rest.
    guest.set_keys(START, true, true);
    end(&mut guest);
    let view = until(&mut host, |view| {
        view.room.as_ref().unwrap().departed.is_some()
    });
    assert_eq!(view.room.unwrap().departed, Some(Reason::Left));
    hold(&mut host, A, 20);
    let alone = trace(&host);
    assert_eq!(alone.last().unwrap().0[1], Some(ControllerState::default()));
    assert_plain_run_matches(&game, &alone);
    end(&mut host);
}

#[test]
fn room_input_wait_ends_at_local_pickup() {
    let table = Table::new();
    let game = table.game(0);
    let (mut host, invite) = host(&game, ONE_EACH, 0);
    // Control this guest's submissions to bracket pickup at the host.
    let guest = pinch64_room::Guest::join(&invite, Duration::from_secs(10)).unwrap();
    let contract = guest.offer().contract().clone();
    let mut guest = guest.accept(&contract).unwrap();
    let waiting = |v: &Observation| v.room.as_ref().is_some_and(|r| r.waiting);
    let first = until(&mut host, waiting);
    assert_eq!(first.pacing_health.requests, 0);

    // Connect and press while request one waits for the guest.
    let pad = ControllerState {
        buttons: 0x4000,
        ..Default::default()
    };
    let published = {
        let mut input = host.exchange.input.lock().unwrap();
        input.set_gamepads([None; 4], false);
        input.set_gamepads([Some(ControllerState::default()), None, None, None], true);
        let held = [Some(pad), None, None, None];
        input.set_gamepads(held, true);
        input.set_gamepads(held, true);
        input.gamepad_change.latest.unwrap()
    };
    // The host can only pick up the press after we let request one run
    // and before it waits for us again. Report it when request two runs.
    let earliest = published.elapsed();
    guest.submit(Default::default());
    let ports = guest.take(Duration::from_secs(10)).unwrap();
    assert_eq!(ports[0], Some(ControllerState::default()));
    let second = until(&mut host, |v| v.pacing_health.requests == 1 && waiting(v));
    let latest = published.elapsed();
    assert_eq!(second.gamepad_sampling.samples, 0);
    guest.leave();
    until_ran(&host, 4);
    assert_eq!(trace(&host)[1].0[0], Some(pad));
    let view = host.observe(false);
    assert_eq!(view.keyboard_sampling.samples, 0);
    let sample = view.gamepad_sampling;
    assert_eq!(
        (sample.samples, sample.superseded, sample.last_request),
        (1, 1, 2)
    );
    let wait = Duration::from_nanos(sample.last_wait_ns);
    assert!(
        (earliest..=latest).contains(&wait),
        "{wait:?} outside {earliest:?}..={latest:?}"
    );
    end(&mut host);
}

/// A link needs a request for the way and one more, also on loopback, so a
/// host that asks for no delay shows whether it was fitted.
#[test]
fn both_players_see_the_delay_that_was_fitted_to_the_link() {
    let table = Table::new();
    let game = table.game(0);
    let mut host = open(
        &game,
        RoomPlan::Host {
            addresses: vec![Ipv4Addr::LOCALHOST.into()],
            ports: ONE_EACH,
            delay: 0,
            fit_delay: true,
            nearby: false,
            internet: None,
            progress: None,
        },
    );
    let invite = invitation(&mut host);
    let mut guest = open(&game, RoomPlan::Join(invite));
    let [ours, theirs] = [&mut host, &mut guest].map(|player| {
        let view = until(player, |view| view.phase == Phase::Playing);
        view.room.unwrap().delay
    });
    assert!(ours >= 2, "{ours}");
    assert_eq!(theirs, ours);
    end(&mut guest);
    end(&mut host);
}

#[test]
fn each_player_uses_its_own_buttons_for_the_game() {
    let table = Table::new();
    let game = table.game(0);
    let folder = table.folder.path().join("guest");
    std::fs::create_dir(&folder).unwrap();
    let copy = folder.join("0.z64");
    std::fs::copy(&game, &copy).unwrap();
    let bytes = std::fs::read(&game).unwrap();
    let digest = CartridgeImage::from_bytes(bytes).unwrap().sha256();
    let own = GameBindings {
        in_use: true,
        map: PadBindings::default().bind(0, 0, 15).unwrap(),
    };
    own.save(&folder, digest, None).unwrap();

    let (mut host, invite) = host(&game, ONE_EACH, 2);
    let mut guest = open(&copy, RoomPlan::Join(invite));
    until_ran(&host, 5);
    until_ran(&guest, 5);
    for (player, own, source) in [(&mut host, false, 0), (&mut guest, true, 15)] {
        assert_eq!(player.observe(false).own_buttons, Some(own));
        assert_eq!(player.pad_source(0, 0), Some(source));
    }
    end(&mut host);
    end(&mut guest);
    assert_eq!(guest.pad_source(0, 0), Some(0));
}

// The Windows runner has no Vulkan device, as for the rooms in the player's window.
#[cfg_attr(windows, ignore = "requires a Windows Vulkan device")]
#[test]
fn a_room_goes_on_while_a_picture_is_drawn() {
    let table = Table::new();
    let game = table.game(0);
    let (reading, started) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let mut host = Player::with_reader(
        || {},
        move |frame| {
            let _ = reading.send(());
            // Until the test lets go, and never for ever if it fails.
            let _ = released.recv_timeout(Duration::from_secs(60));
            frame.finish()
        },
    )
    .unwrap();
    let drawn = |player: &mut Player, plan| {
        player.request(Action::Open(OpenGame {
            room: Some(Box::new(Request {
                plan,
                profile: game.parent().unwrap().to_owned(),
                rendered: true,
            })),
            ..OpenGame::for_room(game.clone())
        }))
    };
    let plan = RoomPlan::Host {
        addresses: vec![Ipv4Addr::LOCALHOST.into()],
        ports: ONE_EACH,
        delay: 2,
        fit_delay: false,
        nearby: false,
        internet: None,
        progress: None,
    };
    assert!(drawn(&mut host, plan));
    let invite = invitation(&mut host);
    let mut guest = Player::new(|| {}).unwrap();
    assert!(drawn(&mut guest, RoomPlan::Join(invite)));
    started.recv_timeout(Duration::from_secs(60)).unwrap();
    // The host's first picture is not finished, and both play on.
    let ran = requests(&host);
    until_ran(&host, ran + 20);
    until_ran(&guest, ran + 20);
    let pictured = |view: &Observation| matches!(view.frame, FrameUpdate::Replace(_));
    until(&mut guest, pictured);
    drop(release);
    until(&mut host, pictured);
    let [ours, theirs] = [trace(&host), trace(&guest)];
    let both = ours.len().min(theirs.len());
    assert!(both >= 20);
    assert_eq!(ours[..both], theirs[..both]);
    end(&mut guest);
    end(&mut host);
}

#[test]
fn each_player_draws_the_game_with_its_own_settings() {
    let table = Table::new();
    let game = table.game(0);
    let folder = table.folder.path().join("guest");
    std::fs::create_dir(&folder).unwrap();
    let copy = folder.join("0.z64");
    std::fs::copy(&game, &copy).unwrap();
    let bytes = std::fs::read(&game).unwrap();
    let digest = CartridgeImage::from_bytes(bytes).unwrap().sha256();
    let shared = DisplaySettings::default();
    let own = shared.next_crop();
    let record = pinch64_sdl::display::GameSettings {
        in_use: true,
        settings: own,
    };
    DisplaySettings::save_game(record, &folder, digest, None).unwrap();
    // A wider view changes the game, so nobody has it here.
    let wide = WiderView {
        enabled: true,
        flat_shape: true,
    };
    wide.save(&folder, digest, WiderView::default()).unwrap();

    let (mut host, invite) = host(&game, ONE_EACH, 2);
    let mut guest = open(&copy, RoomPlan::Join(invite));
    let paused = |view: &Observation| view.phase == Phase::Paused;
    let playing = |view: &Observation| view.phase == Phase::Playing;
    until(&mut host, playing);
    let view = until(&mut guest, playing);
    assert_eq!((view.display, view.own_display), (own, Some(true)));
    let next = own.toggle_soften_flashing();
    assert!(
        !guest.change_display(&folder, next),
        "not while it is played"
    );

    assert!(host.request(Action::Pause));
    until(&mut host, paused);
    until(&mut guest, paused);
    assert!(!guest.change_wider_view(&folder));
    assert!(!guest.change_flat_shape(&folder));
    let view = guest.observe(false);
    assert_eq!((view.wider_view, view.wider_view_problem), (None, None));
    // The other player may go on at once.
    assert!(guest.change_display(&folder, next));
    assert!(!guest.request(Action::Resume), "one at a time");
    assert!(host.request(Action::Resume));
    let saved = |view: &Observation| view.edit_result.is_some();
    let view = until(&mut guest, saved);
    assert_eq!(view.edit_result, Some(EditResult::Saved));
    assert_eq!((view.display, view.pending), (next, Pending::None));
    for player in [&mut host, &mut guest] {
        until(player, playing);
    }
    // So is the size of this player's text.
    let larger = guest.text_size().next();
    assert!(!guest.change_text_size(&folder, larger));
    let appearance = guest.appearance().next();
    assert!(!guest.change_appearance(&folder, appearance));
    assert!(host.request(Action::Pause));
    until(&mut host, paused);
    until(&mut guest, paused);
    assert!(guest.change_text_size(&folder, larger));
    let view = until(&mut guest, saved);
    assert_eq!(view.edit_result, Some(EditResult::Saved));
    assert_eq!(guest.text_size(), larger);
    assert_ne!(host.text_size(), larger);
    assert!(guest.change_appearance(&folder, appearance));
    assert_eq!(
        until(&mut guest, saved).edit_result,
        Some(EditResult::Saved)
    );
    assert_eq!(guest.appearance(), appearance);
    assert_ne!(host.appearance(), appearance);
    assert!(host.request(Action::Resume));
    for player in [&mut host, &mut guest] {
        until(player, playing);
    }
    let view = host.observe(false);
    assert_eq!((view.display, view.own_display), (shared, Some(false)));
    // The report names the engine.
    let chosen = EngineChoice::at_launch();
    let engine = view.engine.map(|engine| (engine.chosen, engine.running));
    assert_eq!(engine, Some((chosen, chosen.engine())));

    // One that comes once the game goes on, or has stopped, ends nothing.
    let late = |player: &mut Player, phase| {
        player.exchange.observation().phase = Phase::Paused;
        assert!(player.toggle_own_display(&folder));
        player.exchange.observation().phase = phase;
        let view = until(player, saved);
        assert_eq!(view.edit_result, Some(EditResult::Saved));
        assert_eq!(view.phase, phase);
        view.display
    };
    assert_eq!(late(&mut guest, Phase::Playing), shared);
    let ran = requests(&guest);
    until_ran(&guest, ran + 10);
    host.exchange.tamper.store(true, Ordering::Relaxed);
    until(&mut guest, |view| view.phase == Phase::Interrupted);
    late(&mut guest, Phase::Interrupted);
    // Only what this player's window shows.
    guest.exchange.observation().phase = Phase::Paused;
    let speed = guest.speed().toggle_background();
    assert!(!guest.change_speed(&folder, speed));
    end(&mut guest);
    end(&mut host);
    assert!(
        DisplaySettings::load_game(&folder, digest)
            .unwrap()
            .is_some_and(|game| game.in_use && game.settings == next)
    );
}

#[test]
fn both_players_stop_when_their_machines_differ() {
    let table = Table::new();
    let game = table.game(0);
    let (mut host, invite) = host(&game, ONE_EACH, 2);
    let mut guest = open(&game, RoomPlan::Join(invite));
    until_ran(&host, 20);
    until_ran(&guest, 20);
    guest.exchange.tamper.store(true, Ordering::Relaxed);
    for player in [&mut host, &mut guest] {
        let view = until(player, |view| view.phase == Phase::Interrupted);
        assert_eq!(view.problem, Problem::Room(RoomProblem::Parted));
        assert_eq!(view.room.unwrap().departed, None);
    }
    let [ours, theirs] = [trace(&host), trace(&guest)];
    assert_eq!(ours.len(), theirs.len());
    let first = ours.iter().zip(&theirs).position(|(a, b)| a.0 != b.0);
    // Told after that request, and heard two requests later.
    assert_eq!(first, Some(ours.len() - 3));
    end(&mut host);
    end(&mut guest);
}

#[test]
fn nothing_but_the_controllers_moves_a_room() {
    let table = Table::new();
    let game = table.game(0);
    let seats = [
        RoomSeat::Guest(1),
        RoomSeat::Empty,
        RoomSeat::Host,
        RoomSeat::Host,
    ];
    let (mut host, invite) = host(&game, seats, 2);
    let mut guest = open(&game, RoomPlan::Join(invite));
    for player in [&mut host, &mut guest] {
        until(player, |view| view.phase == Phase::Playing);
        // A player who fast-forwards, slows down or holds the GameShark
        // button must not even change the pace.
        player.set_fast_forward(true);
        player.set_gameshark(true);
        for action in [
            Action::ResumeForPaks,
            Action::CaptureState,
            Action::LoadState,
            Action::UndoLoad,
            Action::UndoSave,
            Action::Continue,
            Action::Advance,
            Action::ChangePak(0, PakChoice::Rumble, 0),
            Action::SetCheats(Cheats::default()),
        ] {
            assert!(!player.request(action));
        }
        assert!(!player.next_state_slot());
    }
    let begun = (Instant::now(), requests(&host));
    // The second gamepad here plays this player's second port.
    let second = ControllerState {
        buttons: 0x4000,
        ..ControllerState::default()
    };
    let view = host.observe(false);
    let seats = [
        Presence::Connected,
        Presence::Auto,
        Presence::Empty,
        Presence::Empty,
    ];
    assert_eq!(view.presence, seats);
    {
        // A room takes a repeat button for an ordinary one.
        let mut input = host.exchange.input.lock().unwrap();
        input.repeats = [0x8000, 0x4000, 0, 0];
        input.gamepads[1] = Some(second);
    }
    hold(&mut host, A, 30);
    let rate = (requests(&host) - begun.1) as f64 / begun.0.elapsed().as_secs_f64();
    assert!(rate < 75.0, "{rate} requests per second");
    guest.set_slow_motion(true);
    guest.set_rewind(true);
    hold(&mut guest, 0, 10);
    let [ours, theirs] = [trace(&host), trace(&guest)];
    let both = ours.len().min(theirs.len());
    assert_eq!(ours[..both], theirs[..both]);
    // The host's first controller plays its first port, here port 3. The
    // button it held was down all the time.
    let pressed = |(ports, _): &(Ports, _)| ports[2].unwrap().buttons == 0x8000;
    let press = ours.iter().skip_while(|step| !pressed(step));
    let press = press.take_while(|step| pressed(step)).count();
    assert!(press >= 20, "{press} requests");
    assert!(ours.iter().all(|(ports, _)| {
        ports[0] == Some(ControllerState::default())
            && ports[1].is_none()
            && [Some(second), Some(ControllerState::default())].contains(&ports[3])
    }));
    assert!(ours.iter().any(|(ports, _)| ports[3] == Some(second)));
    let view = host.observe(false);
    assert!(view.fast_forward.is_none() && !view.slow_motion);
    assert_eq!(guest.observe(false).rewind, None);
    // Nothing was written beside the game.
    end(&mut guest);
    end(&mut host);
    let files = std::fs::read_dir(table.folder.path()).unwrap().count();
    assert_eq!(files, 1);
}

#[test]
fn either_player_pauses_and_resumes_the_game_for_both() {
    let table = Table::new();
    let game = table.game(0);
    let (mut host, invite) = host(&game, ONE_EACH, 2);
    assert!(!host.request(Action::Pause), "no game yet");
    let mut guest = open(&game, RoomPlan::Join(invite));
    let paused = |view: &Observation| view.phase == Phase::Paused;
    let playing = |view: &Observation| view.phase == Phase::Playing;
    for player in [&mut host, &mut guest] {
        until(player, playing);
    }
    for (host_asks, host_resumes) in [(true, false), (false, false), (false, true)] {
        hold(&mut host, A, 5);
        hold(&mut guest, START, 5);
        let asks = if host_asks { &mut host } else { &mut guest };
        assert!(asks.request(Action::Pause));
        for (player, asked) in [(&mut host, host_asks), (&mut guest, !host_asks)] {
            let view = until(player, paused);
            assert_eq!(view.pending, Pending::None);
            let asked = if asked { Asked::Here } else { Asked::There };
            assert_eq!(view.room.unwrap().paused, Some(asked));
            assert!(!player.request(Action::Pause));
            assert!(!player.request(Action::CaptureState));
        }
        let stood = requests(&host);
        assert_eq!(stood, requests(&guest));
        thread::sleep(Duration::from_millis(300));
        assert_eq!((stood, stood), (requests(&host), requests(&guest)));
        let resumes = if host_resumes { &mut host } else { &mut guest };
        assert!(resumes.request(Action::Resume));
        for player in [&mut host, &mut guest] {
            let view = until(player, playing);
            assert_eq!(view.room.unwrap().paused, None);
            until_ran(player, stood + 5);
        }
    }

    // One taken back before it came stops nobody for long, and one taken
    // back at once is mostly never sent.
    let pauses = |player: &mut Player| player.observe(false).room.unwrap().pauses;
    let before = pauses(&mut guest);
    for _ in 0..10 {
        assert!(host.request(Action::Pause) && host.request(Action::Resume));
        let ran = requests(&host);
        until_ran(&host, ran + 10);
        until_ran(&guest, ran + 10);
        assert!(playing(&host.observe(false)) && playing(&guest.observe(false)));
    }
    assert!(pauses(&mut guest) - before < 5);

    // Who leaves a paused game leaves it paused for the other.
    assert!(guest.request(Action::Pause));
    until(&mut host, paused);
    until(&mut guest, paused);
    let theirs = trace(&guest);
    end(&mut guest);
    let view = until(&mut host, |view| {
        view.room.as_ref().unwrap().departed.is_some()
    });
    assert!(paused(&view));
    assert!(host.request(Action::Resume));
    until(&mut host, playing);
    // Alone, the game still pauses, and ends from there.
    hold(&mut host, 0, 5);
    assert!(host.request(Action::Pause));
    until(&mut host, paused);
    let ours = trace(&host);
    assert!(theirs.len() > 30);
    assert_eq!(ours[..theirs.len()], theirs);
    assert_plain_run_matches(&game, &ours);
    end(&mut host);
}

#[test]
fn either_player_restarts_the_game_for_both() {
    let table = Table::new();
    let game = table.game(0);
    let (mut host, invite) = host(&game, ONE_EACH, 2);
    assert!(!host.request(Action::Restart), "no game yet");
    let mut guest = open(&game, RoomPlan::Join(invite));
    let playing = |view: &Observation| view.phase == Phase::Playing;
    let paused = |view: &Observation| view.phase == Phase::Paused;
    until(&mut host, playing);
    until(&mut guest, playing);
    for (times, (host_asks, stands)) in (1..).zip([(true, false), (false, true), (true, true)]) {
        hold(&mut host, A, 5);
        hold(&mut guest, START, 20);
        let before = requests(&host);
        let timelines =
            [host.observe(false), guest.observe(false)].map(|view| view.revision.timeline);
        let asks = if host_asks { &mut host } else { &mut guest };
        if stands {
            assert!(asks.request(Action::Pause));
            until(&mut host, paused);
            until(&mut guest, paused);
        }
        let asks = if host_asks { &mut host } else { &mut guest };
        assert!(asks.request(Action::Restart));
        for (player, asked, timeline) in [
            (&mut host, host_asks, timelines[0]),
            (&mut guest, !host_asks, timelines[1]),
        ] {
            let asked = if asked { Asked::Here } else { Asked::There };
            let view = until(player, |view| view.room.as_ref().unwrap().restarts == times);
            assert_eq!(view.room.as_ref().unwrap().restarted, Some(asked));
            assert_eq!((view.phase, view.pending), (Phase::Playing, Pending::None));
            assert_eq!(view.revision.timeline, timeline + 1);
        }
        assert_eq!(restarts(&host), restarts(&guest));
        assert!(*restarts(&host).last().unwrap() >= before);
        until_ran(&host, before + 40);
        until_ran(&guest, before + 40);
    }

    // Not while the game writes to its Controller Pak. Both go on.
    for player in [&host, &guest] {
        player.exchange.writes_pak.store(true, Ordering::Relaxed);
    }
    assert!(guest.request(Action::Restart));
    for player in [&mut host, &mut guest] {
        let view = until(player, |view| {
            view.room.as_ref().unwrap().refused_restarts == 1
        });
        assert_eq!(view.room.unwrap().restarts, 3);
        assert_eq!(view.phase, Phase::Playing);
    }
    let ran = requests(&host).max(requests(&guest));
    until_ran(&host, ran + 20);
    until_ran(&guest, ran + 20);
    for player in [&host, &guest] {
        player.exchange.writes_pak.store(false, Ordering::Relaxed);
    }

    // It works alone too.
    let theirs = trace(&guest);
    end(&mut guest);
    until(&mut host, |view| {
        view.room.as_ref().unwrap().departed.is_some()
    });
    assert!(host.request(Action::Restart));
    until(&mut host, |view| view.room.as_ref().unwrap().restarts == 4);
    let ran = requests(&host);
    until_ran(&host, ran + 40);
    let ours = trace(&host);
    assert!(theirs.len() > 120);
    assert_eq!(ours[..theirs.len()], theirs);
    assert_plain_runs_match(&game, &ours, &restarts(&host), "", None);
    end(&mut host);
}

#[test]
fn a_player_who_gets_to_a_pause_after_it_is_over_plays_on() {
    let table = Table::new();
    let game = table.game(0);
    let (mut host, invite) = host(&game, ONE_EACH, 5);
    let mut guest = open(&game, RoomPlan::Join(invite));
    let playing = |view: &Observation| view.phase == Phase::Playing;
    let paused = |view: &Observation| view.phase == Phase::Paused;
    until(&mut host, playing);
    until(&mut guest, playing);
    until_ran(&host, 10);
    until_ran(&guest, 10);
    // The host falls behind, so that it holds the guest's entries up to the
    // pause. Then the guest stops, and gets there after both went on.
    let (hosts, guests) = (host.exchange.clone(), guest.exchange.clone());
    let slow = hosts.output.lock().unwrap();
    let ask = host.requests.as_ref().unwrap();
    ask.send(Action::Pause).unwrap();
    thread::sleep(Duration::from_millis(500));
    let stalled = guests.output.lock().unwrap();
    drop(slow);
    until(&mut host, paused);
    assert!(host.request(Action::Resume));
    until(&mut host, playing);
    thread::sleep(Duration::from_millis(100));
    drop(stalled);
    let view = until(&mut guest, |view| {
        assert!(playing(view));
        view.room.as_ref().unwrap().pauses != 0
    });
    assert_eq!(view.room.unwrap().pauses, 1);
    end(&mut guest);
    end(&mut host);
}

#[test]
fn a_guest_with_another_game_is_told_and_the_host_waits_on() {
    let table = Table::new();
    let game = table.game(0);
    let (mut host, invite) = host(&game, ONE_EACH, 1);
    let mut guest = open(&table.game(1), RoomPlan::Join(invite.clone()));
    let refused = |view: &Observation| view.pending == Pending::None;
    let view = until(&mut guest, refused);
    assert_eq!(view.phase, Phase::Home);
    assert_eq!(view.problem, Problem::Room(RoomProblem::Differs));
    assert_eq!(view.room, None);
    let view = until(&mut host, |view| {
        view.room.as_ref().unwrap().refused.is_some()
    });
    assert_eq!(view.pending, Pending::Opening);
    assert_eq!(view.room.unwrap().refused, Some(RoomProblem::Differs));

    // The same player and invitation, now with the right game.
    assert!(enter(&mut guest, &game, RoomPlan::Join(invite.clone())));
    for player in [&mut host, &mut guest] {
        let view = until(player, |view| view.phase == Phase::Playing);
        assert_eq!(view.room.unwrap().refused, None);
    }
    // A room in play takes nobody else, and one that ended is not there.
    let mut third = open(&game, RoomPlan::Join(invite.clone()));
    assert_eq!(
        until(&mut third, refused).problem,
        Problem::Room(RoomProblem::Busy)
    );
    end(&mut guest);
    end(&mut host);
}

#[test]
fn a_host_on_the_internet_has_the_port_that_was_chosen() {
    let _slot = ROOM_PROCESS.lock().unwrap();
    let table = Table::new();
    let game = table.game(0);
    let held = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = held.local_addr().unwrap().port();
    let outside = SocketAddr::from(([203, 0, 113, 7], 40000));
    let plan = || RoomPlan::Host {
        addresses: vec![Ipv4Addr::LOCALHOST.into()],
        ports: ONE_EACH,
        delay: 1,
        fit_delay: false,
        nearby: false,
        internet: Some(RoomInternet { port, outside }),
        progress: None,
    };
    // Another program has the port, until it ends.
    let mut host = open(&game, plan());
    let view = until(&mut host, |view| view.pending == Pending::None);
    assert_eq!(view.phase, Phase::Home);
    assert_eq!(view.problem, Problem::Room(RoomProblem::Port));
    drop(held);
    assert!(enter(&mut host, &game, plan()));
    let invite = invitation(&mut host);
    let start = format!("pinch64-room/2/127.0.0.1:{port},{outside}/");
    assert!(invite.to_string().starts_with(&start));
    let mut guest = open(&game, RoomPlan::Join(invite));
    for player in [&mut host, &mut guest] {
        until(player, |view| view.phase == Phase::Playing);
    }
    end(&mut guest);
    end(&mut host);
}

/// A BPS patch that makes `target` of `source` and copies nothing. `note` is
/// its metadata, which changes nothing in the game.
fn bps(source: &[u8], target: &[u8], note: &str) -> Vec<u8> {
    let crc = |bytes: &[u8]| {
        let rest = bytes.iter().fold(!0, |rest, &byte| {
            (0..8).fold(rest ^ u32::from(byte), |rest, _| {
                (rest >> 1) ^ (0xedb8_8320 & (rest & 1).wrapping_neg())
            })
        });
        (!rest).to_le_bytes()
    };
    let number = |mut value: usize| {
        let mut bytes = Vec::new();
        while value >= 0x80 {
            bytes.push(value as u8 & 0x7f);
            value = (value >> 7) - 1;
        }
        bytes.push(value as u8 | 0x80);
        bytes
    };
    let mut patch = b"BPS1".to_vec();
    let lengths = [source.len(), target.len(), note.len()];
    patch.extend(lengths.map(number).concat());
    patch.extend(note.as_bytes());
    patch.extend(number((target.len() - 1) << 2 | 1));
    patch.extend(target);
    patch.extend(crc(source));
    patch.extend(crc(target));
    let own = crc(&patch);
    patch.extend(own);
    patch
}

#[test]
fn both_players_patch_the_game_they_play() {
    let table = Table::new();
    let (game, other) = (table.game(0), table.game(1));
    let [original, patched] = [&game, &other].map(|game| std::fs::read(game).unwrap());
    let patch = table.folder.path().join("change.bps");
    std::fs::write(&patch, bps(&original, &patched, "")).unwrap();
    let twin = table.folder.path().join("twin.bps");
    std::fs::write(&twin, bps(&original, &patched, "twin")).unwrap();

    let plan = RoomPlan::Host {
        addresses: vec![Ipv4Addr::LOCALHOST.into()],
        ports: ONE_EACH,
        delay: 1,
        fit_delay: false,
        nearby: false,
        internet: None,
        progress: None,
    };
    let mut host = Player::new(|| {}).unwrap();
    assert!(enter_patched(&mut host, &game, Some(&patch), plan));
    let invite = invitation(&mut host);
    let mut guest = Player::new(|| {}).unwrap();
    for (game, patch, problem) in [
        (&game, None, Problem::Room(RoomProblem::Differs)),
        // The same game, but nobody can tell how it was made.
        (&other, None, Problem::Room(RoomProblem::Differs)),
        // Another file that makes the same game.
        (&game, Some(&*twin), Problem::Room(RoomProblem::Differs)),
        (&other, Some(&*patch), Problem::OtherPatch),
        (&game, Some(&*game), Problem::ReadPatch),
    ] {
        let join = RoomPlan::Join(invite.clone());
        assert!(enter_patched(&mut guest, game, patch, join));
        let view = until(&mut guest, |view| view.pending == Pending::None);
        assert_eq!((view.phase, view.problem), (Phase::Home, problem));
    }
    let refused = host.observe(false).room.unwrap().refused;
    assert_eq!(refused, Some(RoomProblem::Differs));
    let join = RoomPlan::Join(invite);
    assert!(enter_patched(&mut guest, &game, Some(&patch), join));
    for player in [&mut host, &mut guest] {
        let view = until(player, |view| view.phase == Phase::Playing);
        // Smaller than any cartridge, but the patch checked it.
        assert!(!view.may_be_cut_off);
    }
    hold(&mut host, A, 20);
    hold(&mut guest, START, 20);
    // It is the patched game that they play.
    for player in [&host, &guest] {
        assert_plain_run_matches(&other, &trace(player));
    }
    end(&mut guest);
    end(&mut host);
}

#[test]
fn the_cheats_of_the_host_act_for_both_players() {
    // The start of the game's sum, which it reads and goes on from, and a
    // count that only a start sets.
    const CODES: &str = "F1003200 0001\nD1003200 0001\nA1003100 4321\n";
    let table = Table::new();
    let game = table.game(0);
    let file = |name: &str, text: &str| {
        let path = table.folder.path().join(name);
        std::fs::write(&path, text).unwrap();
        let on = Some(vec![String::from("Sum")]);
        Some(AddOn::Cheats {
            file: path,
            on,
            patch: None,
        })
    };
    let list = |codes: &str| format!("[Off]\n80003300 0001\n[Sum]\n{codes}");
    let plan = || RoomPlan::Host {
        addresses: vec![Ipv4Addr::LOCALHOST.into()],
        ports: ONE_EACH,
        delay: 1,
        fit_delay: false,
        nearby: false,
        internet: None,
        progress: None,
    };
    let mut host = Player::new(|| {}).unwrap();
    // One that can't be used makes no room.
    let broken = file("broken.txt", &list("2A000000 0000\n"));
    assert!(enter_with(&mut host, &game, broken, plan()));
    let view = until(&mut host, |view| view.pending == Pending::None);
    assert!(matches!(view.problem, Problem::CheatLine(_)));

    let cheats = file("host.txt", &list(CODES));
    assert!(enter_with(&mut host, &game, cheats, plan()));
    let invite = invitation(&mut host);
    assert!(host.observe(false).room.unwrap().cheats);
    // The guest's own don't count, not even if they can't be used.
    let own = file("guest.txt", &list("2A000000 0000\n"));
    let mut guest = Player::new(|| {}).unwrap();
    let join = RoomPlan::Join(invite);
    assert!(enter_with(&mut guest, &game, own, join));
    for player in [&mut host, &mut guest] {
        let view = until(player, |view| view.phase == Phase::Playing);
        assert!(view.room.unwrap().cheats);
    }
    hold(&mut host, A, 20);
    hold(&mut guest, START, 20);
    assert!(guest.request(Action::Restart));
    for player in [&mut host, &mut guest] {
        until(player, |view| {
            view.room.as_ref().is_some_and(|room| room.restarts == 1)
        });
        let ran = requests(player);
        until_ran(player, ran + 40);
    }
    for player in [&host, &guest] {
        assert_plain_runs_match(&game, &trace(player), &restarts(player), CODES, None);
    }
    end(&mut guest);
    end(&mut host);
}

#[test]
fn both_games_start_from_a_copy_of_the_hosts_save() {
    let table = Table::new();
    let game = table.game(0);
    let mut rom = std::fs::read(&game).unwrap();
    rom[0x3c..0x40].copy_from_slice(b"ED\0\x30"); // 32 KiB of SRAM
    std::fs::write(&game, &rom).unwrap();
    let digest = CartridgeImage::from_bytes(rom).unwrap().sha256();
    let profile = table.folder.path().join("profile");
    let name = digest.map(|byte| format!("{byte:02x}")).concat();
    let file = profile.join("saves").join(name).with_extension("sav");
    let save: Vec<u8> = (0..0x8000).map(|at| (at % 251) as u8).collect();

    let plan = || RoomPlan::Host {
        addresses: vec![Ipv4Addr::LOCALHOST.into()],
        ports: ONE_EACH,
        delay: 1,
        fit_delay: false,
        nearby: false,
        internet: None,
        progress: Some(RoomProgress {
            profile: profile.clone(),
            start: RoomStart::Save,
        }),
    };
    let mut host = Player::new(|| {}).unwrap();
    let refused = |host: &mut Player| {
        assert!(enter(host, &game, plan()));
        until(host, |view| view.pending == Pending::None).problem
    };
    assert_eq!(refused(&mut host), Problem::Room(RoomProblem::NoSave));
    assert!(!profile.exists());
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    // As in play alone, a lost save with a history isn't passed over.
    let history = file.with_added_extension("previous");
    std::fs::create_dir(&history).unwrap();
    assert_eq!(refused(&mut host), Problem::MissingSaveWithHistory);
    std::fs::remove_dir(&history).unwrap();
    std::fs::write(&file, &save[1..]).unwrap();
    assert_eq!(refused(&mut host), Problem::SaveSize);

    std::fs::write(&file, &save).unwrap();
    assert!(enter(&mut host, &game, plan()));
    let invite = invitation(&mut host);
    assert!(host.observe(false).room.unwrap().save);
    let mut guest = open(&game, RoomPlan::Join(invite));
    for player in [&mut host, &mut guest] {
        let view = until(player, |view| view.phase == Phase::Playing);
        assert!(view.room.unwrap().save);
    }
    hold(&mut host, A, 20);
    hold(&mut guest, START, 20);
    assert!(guest.request(Action::Restart));
    for player in [&mut host, &mut guest] {
        until(player, |view| {
            view.room.as_ref().is_some_and(|room| room.restarts == 1)
        });
        let ran = requests(player);
        until_ran(player, ran + 40);
    }
    // The traced states hold the save's bytes.
    for player in [&host, &guest] {
        assert_plain_runs_match(&game, &trace(player), &restarts(player), "", Some(&save));
    }
    end(&mut guest);
    end(&mut host);
    assert_eq!(std::fs::read(&file).unwrap(), save);
    assert!(!history.exists());
}

#[test]
fn the_host_keeps_the_progress_for_the_next_room() {
    let table = Table::new();
    let game = table.folder.path().join("saves.z64");
    let rom = saving_game();
    std::fs::write(&game, &rom).unwrap();
    let digest = CartridgeImage::from_bytes(rom).unwrap().sha256();
    let profile = table.folder.path().join("profile");
    let name = digest.map(|byte| format!("{byte:02x}")).concat();
    let file = profile.join("together").join(name).with_extension("sav");
    let plan = |start| RoomPlan::Host {
        addresses: vec![Ipv4Addr::LOCALHOST.into()],
        ports: ONE_EACH,
        delay: 1,
        fit_delay: false,
        nearby: false,
        internet: None,
        progress: Some(RoomProgress {
            profile: profile.clone(),
            start,
        }),
    };
    let mut host = Player::new(|| {}).unwrap();
    let mut guest = Player::new(|| {}).unwrap();
    let mut kept: Option<Vec<u8>> = None;
    for start in [
        RoomStart::Together,
        RoomStart::Together,
        RoomStart::Beginning,
    ] {
        let from = kept.clone().filter(|_| start == RoomStart::Together);
        assert!(enter(&mut host, &game, plan(start)));
        let invite = invitation(&mut host);
        // Nothing is replaced before there is something new.
        assert_eq!(std::fs::read(&file).ok(), kept);
        assert!(enter(&mut guest, &game, RoomPlan::Join(invite)));
        for player in [&mut host, &mut guest] {
            let view = until(player, |view| view.phase == Phase::Playing);
            assert_eq!(view.room.unwrap().save, from.is_some());
        }
        hold(&mut host, A, 8);
        hold(&mut guest, START, 8);
        assert!(guest.request(Action::Pause));
        for player in [&mut host, &mut guest] {
            until(player, |view| view.phase == Phase::Paused);
        }
        let ran = trace(&host);
        assert_eq!(ran.len(), requests(&guest));
        // What the last request did is told with the first one after the
        // pause, or is all there is without the other player.
        let before = plain_save(&game, &ran[..ran.len() - 1], from.as_deref());
        until_kept(&file, &before);
        end(&mut guest);
        let all = plain_save(&game, &ran, from.as_deref());
        assert_ne!(before, all);
        until_kept(&file, &all);
        kept = Some(all);
        // Whoever stays plays on, and that is kept too.
        assert!(host.request(Action::Resume));
        until(&mut host, |view| view.phase == Phase::Playing);
        hold(&mut host, A, 8);
        end(&mut host);
        assert_ne!(std::fs::read(&file).ok(), kept);
        kept = std::fs::read(&file).ok();
    }
    // Neither player's progress alone has changed.
    assert!(!profile.join("saves").exists());

    // Two games that part keep what both did, and nothing of what differs.
    // It is heard late here.
    let mut late = plan(RoomStart::Together);
    if let RoomPlan::Host { delay, .. } = &mut late {
        *delay = 15;
    }
    assert!(enter(&mut host, &game, late));
    let invite = invitation(&mut host);
    assert!(enter(&mut guest, &game, RoomPlan::Join(invite)));
    until_ran(&guest, 20);
    // It can't be written until the games have stopped.
    let aside = file.with_extension("aside");
    std::fs::rename(&file, &aside).unwrap();
    std::fs::create_dir(&file).unwrap();
    guest.exchange.tamper.store(true, Ordering::Relaxed);
    for player in [&mut host, &mut guest] {
        until(player, |view| view.phase == Phase::Interrupted);
    }
    let [ours, theirs] = [trace(&host), trace(&guest)];
    let first = ours.iter().zip(&theirs).position(|(a, b)| a.0 != b.0);
    let first = first.unwrap();
    assert_eq!(ours.len() - first, 16);
    let unkept = |view: &Observation| view.room.as_ref().unwrap().unkept;
    until(&mut host, unkept);
    // Nor does the end lose it then.
    assert!(host.request(Action::Return {
        discard_programming: false
    }));
    let view = until(&mut host, |view| view.pending == Pending::None);
    assert_eq!(view.phase, Phase::Interrupted);
    assert_eq!(view.room.unwrap().refused_ends, 1);
    std::fs::remove_dir(&file).unwrap();
    std::fs::rename(&aside, &file).unwrap();
    until(&mut host, |view| !unkept(view));
    let agreed = plain_save(&game, &ours[..first], kept.as_deref());
    assert_eq!(std::fs::read(&file).unwrap(), agreed);
    end(&mut host);
    end(&mut guest);
    assert_eq!(std::fs::read(&file).unwrap(), agreed);

    // A room never starts over by itself because it can't read them.
    std::fs::write(&file, b"short").unwrap();
    for damage in [true, false] {
        if !damage {
            std::fs::remove_file(&file).unwrap();
        }
        assert!(enter(&mut host, &game, plan(RoomStart::Together)));
        let view = until(&mut host, |view| view.pending == Pending::None);
        assert_eq!(view.problem, Problem::Room(RoomProblem::Kept));
    }
    assert!(enter(&mut host, &game, plan(RoomStart::Beginning)));
    invitation(&mut host);
    assert!(host.cancel_open());
    until(&mut host, |view| view.pending == Pending::None);
}

/// Two guests get a copy of the host's progress, and only what all three
/// machines ran is kept.
#[test]
fn the_host_keeps_the_progress_of_three_players() {
    let table = Table::new();
    let game = table.folder.path().join("saves.z64");
    let rom = saving_game();
    std::fs::write(&game, &rom).unwrap();
    let digest = CartridgeImage::from_bytes(rom).unwrap().sha256();
    let profile = table.folder.path().join("profile");
    let name = digest.map(|byte| format!("{byte:02x}")).concat();
    let file = profile.join("together").join(name).with_extension("sav");
    let mut kept: Option<Vec<u8>> = None;
    for _ in 0..2 {
        let mut host = open(
            &game,
            RoomPlan::Host {
                addresses: vec![Ipv4Addr::LOCALHOST.into()],
                ports: [
                    RoomSeat::Host,
                    RoomSeat::Guest(1),
                    RoomSeat::Guest(2),
                    RoomSeat::Empty,
                ],
                delay: 1,
                fit_delay: false,
                nearby: false,
                internet: None,
                progress: Some(RoomProgress {
                    profile: profile.clone(),
                    start: RoomStart::Together,
                }),
            },
        );
        let invite = invitation(&mut host);
        let first = open(&game, RoomPlan::Join(invite.clone()));
        until(&mut host, |view| view.room.as_ref().unwrap().seated == 1);
        let second = open(&game, RoomPlan::Join(invite));
        let mut players = [host, first, second];
        for player in &mut players {
            let view = until(player, |view| view.phase == Phase::Playing);
            assert_eq!(view.room.unwrap().save, kept.is_some());
        }
        hold(&mut players[0], A, 8);
        hold(&mut players[1], START, 8);
        hold(&mut players[2], A, 8);
        assert!(players[2].request(Action::Pause));
        for player in &mut players {
            until(player, |view| view.phase == Phase::Paused);
        }
        let ran = trace(&players[0]);
        for player in &players[1..] {
            assert_eq!(trace(player), ran);
        }
        // The last request is only agreed on once nobody else is left.
        let before = plain_save(&game, &ran[..ran.len() - 1], kept.as_deref());
        until_kept(&file, &before);
        end(&mut players[1]);
        end(&mut players[2]);
        let all = plain_save(&game, &ran, kept.as_deref());
        assert_ne!(before, all);
        until_kept(&file, &all);
        end(&mut players[0]);
        assert_eq!(std::fs::read(&file).unwrap(), all);
        kept = Some(all);
    }
}

/// A game without a save on its cartridge, which counts the rounds it ran on
/// the Controller Pak in controller 1.
fn pak_game() -> Vec<u8> {
    let build = |frames: u32| {
        let mut code = guest::vi_ntsc(0x10_0000);
        let top = code.len();
        code.extend(guest::count_pak(0, frames, 0x3000));
        let back = top as i32 - code.len() as i32 - 1;
        code.extend([0x1000_0000 | (back as u32 & 0xffff), 0]);
        // The frames start at a multiple of 8.
        code.resize(code.len().next_multiple_of(2), 0);
        code
    };
    let length = build(0).len() as u32;
    let mut code = build(0x400 + 4 * length);
    code.extend(guest::pak_counter_frames(0));
    let mut rom = guest::rom(code);
    rom[0x3c..0x40].copy_from_slice(b"ED\0\0"); // No save.
    rom
}

/// Controller 1's Controller Pak once exactly these requests ran.
fn plain_pak(game: &Path, trace: &[(Ports, Option<[u8; 32]>)], pak: &[u8]) -> Vec<u8> {
    plain_paks(game, trace, pak).pop().unwrap()
}

/// The same after each of these requests, from before the first.
fn plain_paks(game: &Path, trace: &[(Ports, Option<[u8; 32]>)], pak: &[u8]) -> Vec<Vec<u8>> {
    let hardware = LaunchHardware {
        expansion_pak: true,
        ..LaunchHardware::default()
    };
    let pak = pinch64_host::Accessory::ControllerPak(Box::new(pak.try_into().unwrap()));
    let bytes = std::fs::read(game).unwrap();
    let mut plain =
        CartridgeSession::boot_with_accessory(bytes, None, hardware, Some(pak)).unwrap();
    plain.set_engine(EngineChoice::at_launch().engine());
    let mut paks = vec![plain.controller_pak().unwrap().to_vec()];
    for (ports, state) in trace {
        plain.run_field_with_ports(*ports);
        if let Some(state) = state {
            assert_eq!(plain.machine().state_digest(), *state);
        }
        paks.push(plain.controller_pak().unwrap().to_vec());
    }
    paks
}

#[test]
fn a_game_without_a_cartridge_save_keeps_a_controller_pak() {
    const COUNT: usize = 0x7fe0;
    let table = Table::new();
    let game = table.folder.path().join("pak.z64");
    let rom = pak_game();
    std::fs::write(&game, &rom).unwrap();
    let digest = CartridgeImage::from_bytes(rom).unwrap().sha256();
    let name = digest.map(|byte| format!("{byte:02x}")).concat();
    let profile = table.folder.path().join("profile");
    let file = profile.join(format!("together/{name}-pak.mpk"));
    let plan = |start| RoomPlan::Host {
        addresses: vec![Ipv4Addr::LOCALHOST.into()],
        ports: ONE_EACH,
        delay: 1,
        fit_delay: false,
        nearby: false,
        internet: None,
        progress: Some(RoomProgress {
            profile: profile.clone(),
            start,
        }),
    };
    let mut host = Player::new(|| {}).unwrap();
    let mut guest = Player::new(|| {}).unwrap();
    let mut kept: Option<Vec<u8>> = None;
    for start in [
        RoomStart::Together,
        RoomStart::Together,
        RoomStart::Beginning,
    ] {
        assert!(enter(&mut host, &game, plan(start)));
        let invite = invitation(&mut host);
        assert_eq!(std::fs::read(&file).ok(), kept);
        assert!(enter(&mut guest, &game, RoomPlan::Join(invite)));
        let goes_on = start == RoomStart::Together && kept.is_some();
        for player in [&mut host, &mut guest] {
            let view = until(player, |view| view.phase == Phase::Playing);
            assert_eq!(view.room.unwrap().save, goes_on);
        }
        until_ran(&host, 40);
        assert!(guest.request(Action::Pause));
        for player in [&mut host, &mut guest] {
            until(player, |view| view.phase == Phase::Paused);
        }
        let ran = trace(&host);
        assert_eq!(ran.len(), requests(&guest));
        end(&mut guest);
        end(&mut host);
        let now = std::fs::read(&file).unwrap();
        let mut from = now.clone();
        from[COUNT] = match &kept {
            Some(kept) if goes_on => {
                // Only the count changed since.
                assert_eq!(kept[..COUNT], now[..COUNT]);
                kept[COUNT]
            }
            _ => 0,
        };
        assert_eq!(plain_pak(&game, &ran, &from), now);
        assert_ne!(plain_pak(&game, &ran[..10], &from), from, "it counts");
        if start == RoomStart::Beginning {
            // Another new one, with its own serial number.
            assert_ne!(kept.unwrap()[..COUNT], now[..COUNT]);
            kept = None;
        } else {
            kept = Some(now);
        }
    }
    // The numbered cards and saves of play alone are not touched.
    let folders = std::fs::read_dir(&profile).unwrap();
    let names: Vec<_> = folders.map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(names, ["together"]);

    // What play alone keeps on a card can't be used.
    assert!(enter(&mut host, &game, plan(RoomStart::Save)));
    let view = until(&mut host, |view| view.pending == Pending::None);
    assert_eq!(view.problem, Problem::Room(RoomProblem::NoSave));
}

#[test]
fn a_room_replaces_only_the_progress_it_adds_to() {
    let table = Table::new();
    let profile = table.folder.path().join("profile");
    let path = table.folder.path().join("game.z64");
    // Give the file for its progress, without and with cheats.
    let game = |rom: Vec<u8>| {
        std::fs::write(&path, &rom).unwrap();
        let digest = CartridgeImage::from_bytes(rom).unwrap().sha256();
        let name = digest.map(|byte| format!("{byte:02x}")).concat();
        ["", "-cheats"].map(|cheats| {
            let folder = profile.join("together");
            folder.join(format!("{name}{cheats}.sav"))
        })
    };
    let mut host = Player::new(|| {}).unwrap();
    let mut guest = Player::new(|| {}).unwrap();
    let play = |host: &mut Player, guest: &mut Player, start, add_on| {
        let plan = RoomPlan::Host {
            addresses: vec![Ipv4Addr::LOCALHOST.into()],
            ports: ONE_EACH,
            delay: 1,
            fit_delay: false,
            nearby: false,
            internet: None,
            progress: Some(RoomProgress {
                profile: profile.clone(),
                start,
            }),
        };
        assert!(enter_with(host, &path, add_on, plan));
        let invite = invitation(host);
        assert!(enter(guest, &path, RoomPlan::Join(invite)));
        until_ran(host, 40);
    };

    // This one saves nothing, so starting over replaces nothing.
    let mut rom = history_game(0);
    rom[0x3c..0x40].copy_from_slice(b"ED\0\x30");
    let [kept, _] = game(rom);
    std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
    std::fs::write(&kept, [7; 0x8000]).unwrap();
    play(&mut host, &mut guest, RoomStart::Beginning, None);
    end(&mut guest);
    end(&mut host);
    assert_eq!(std::fs::read(&kept).unwrap(), [7; 0x8000]);

    // Progress with cheats goes to a file of its own.
    let [kept, with_cheats] = game(saving_game());
    std::fs::write(&kept, [7; 0x8000]).unwrap();
    let file = table.folder.path().join("codes.txt");
    std::fs::write(&file, "80003300 0001\n").unwrap();
    let cheats = AddOn::Cheats {
        file,
        on: None,
        patch: None,
    };
    play(&mut host, &mut guest, RoomStart::Together, Some(cheats));
    assert!(host.observe(false).room.unwrap().save);
    end(&mut guest);
    end(&mut host);
    assert_eq!(std::fs::read(&kept).unwrap(), [7; 0x8000]);
    let saved = std::fs::read(&with_cheats).unwrap();
    assert_eq!(saved[8..], [7; 0x8000 - 8]);

    // What can't be written is told at a pause and after the game.
    play(&mut host, &mut guest, RoomStart::Together, None);
    let ours = [7; 0x8000];
    std::fs::write(&kept, "somebody else's").unwrap();
    let unkept = |view: &Observation| view.room.as_ref().unwrap().unkept;
    assert!(!unkept(&host.observe(false)));
    assert!(host.request(Action::Pause));
    until(&mut host, |view| {
        view.phase == Phase::Paused && unkept(view)
    });
    // It is tried again meanwhile.
    std::fs::write(&kept, ours).unwrap();
    until(&mut host, |view| !unkept(view));
    assert_ne!(std::fs::read(&kept).unwrap(), ours);
    std::fs::write(&kept, "somebody else's").unwrap();
    // In play it is told once it is due. This save never stands still, so
    // that is after 600 requests at the latest.
    assert!(host.request(Action::Resume));
    let view = until_due(&mut host, 700, unkept);
    assert_eq!(view.phase, Phase::Playing);
    assert!(!unkept(&guest.observe(false)));
    end(&mut guest);
    assert!(host.request(Action::Return {
        discard_programming: true
    }));
    let view = until(&mut host, |view| view.pending == Pending::None);
    assert_eq!(view.problem, Problem::Room(RoomProblem::NotKept));
    assert_eq!(std::fs::read(&kept).unwrap(), b"somebody else's");
}

/// Where a room in `profile` keeps the Controller Pak of [`pak_game`].
fn pak_file(profile: &Path) -> PathBuf {
    let digest = CartridgeImage::from_bytes(pak_game()).unwrap().sha256();
    let name = digest.map(|byte| format!("{byte:02x}")).concat();
    profile.join(format!("together/{name}-pak.mpk"))
}

/// End rooms whose Controller Pak can't be written while `blocked` holds, and
/// where no write failed before. `last` is where the last good file is then.
fn end_rooms_that_cannot_save(profile: &Path, last: &Path, blocked: &dyn Fn(bool)) {
    let folder = tempfile::tempdir().unwrap();
    let game = folder.path().join("pak.z64");
    std::fs::write(&game, pak_game()).unwrap();
    let file = pak_file(profile);
    // Both traces are final once the players have returned home. A paused
    // host can still hear from a guest catching up during shutdown.
    let check = |host: &Player, guest: &Player, start: &[u8], now: &[u8], how: &str| {
        let ours = trace(host);
        let both = if how == "left" {
            ours.len()
        } else {
            requests(guest).min(ours.len())
        };
        let paks = plain_paks(&game, &ours[..both], start);
        assert!(paks[both - 4..].iter().any(|pak| pak == now), "{how}");
    };
    let mut good = None;
    let give_up = |player: &mut Player, gives_up| {
        assert!(player.request(Action::Return {
            discard_programming: gives_up
        }));
        until(player, |view| view.pending == Pending::None)
    };
    for how in ["saved", "together", "left", "cut", "given up"] {
        let plan = RoomPlan::Host {
            addresses: vec![Ipv4Addr::LOCALHOST.into()],
            ports: ONE_EACH,
            delay: 2,
            fit_delay: false,
            nearby: false,
            internet: None,
            progress: Some(RoomProgress {
                profile: profile.to_owned(),
                start: RoomStart::Together,
            }),
        };
        let mut host = open(&game, plan);
        let (invite, cut) = behind_a_switch(&invitation(&mut host));
        let mut guest = open(&game, RoomPlan::Join(invite));
        until_ran(&host, 30);
        let Some(start) = good.clone() else {
            // Nothing is in the way, and the end writes what is new.
            assert!(!file.exists());
            end(&mut host);
            end(&mut guest);
            let now = std::fs::read(&file).unwrap();
            // Only the serial varies on a fresh card.
            let serial = u64::from_be_bytes(now[0x28..0x30].try_into().unwrap());
            check(
                &host,
                &guest,
                &pinch64_host::new_controller_pak(serial)[..],
                &now,
                how,
            );
            good = Some(now);
            continue;
        };
        let room = |view: &Observation| view.room.clone().unwrap();
        if how == "left" {
            end(&mut guest);
            until(&mut host, |view| room(view).departed.is_some());
            let ran = requests(&host);
            until_ran(&host, ran + 10);
        }
        // Whatever a wait wrote until now is good.
        let before = std::fs::read(&file).unwrap();
        // The game writes in every request, so some of it is not there yet.
        blocked(true);
        if how == "cut" {
            cut.both.store(true, Ordering::Relaxed);
        } else {
            assert!(!room(&host.observe(false)).unkept, "{how}: told early");
        }
        if how == "given up" {
            let view = give_up(&mut host, true);
            let lost = Problem::Room(RoomProblem::NotKept);
            assert_eq!((view.phase, view.problem), (Phase::Home, lost));
            assert_eq!(std::fs::read(last).unwrap(), before);
            blocked(false);
            end(&mut guest);
            assert_eq!(std::fs::read(&file).unwrap(), before);
            continue;
        }
        for times in 1..=2 {
            let view = give_up(&mut host, false);
            assert_ne!(view.phase, Phase::Home, "{how}");
            assert_eq!(view.problem, Problem::None);
            assert!(room(&view).unkept);
            assert_eq!(room(&view).refused_ends, times);
            assert_eq!(std::fs::read(last).unwrap(), before);
        }
        // The game stands for whoever is left, so that this player can choose.
        if how == "cut" {
            until(&mut host, |view| room(view).away);
        } else {
            until(&mut host, |view| view.phase == Phase::Paused);
        }
        blocked(false);
        end(&mut host);
        let now = std::fs::read(&file).unwrap();
        assert_ne!(now, before, "{how}");
        if how != "left" {
            end(&mut guest);
        }
        check(&host, &guest, &start, &now, how);
        good = Some(now);
    }
}

#[test]
fn a_room_stays_open_if_its_first_write_fails_as_it_ends() {
    let table = Table::new();
    let profile = table.folder.path().join("profile");
    let file = pak_file(&profile);
    let aside = file.with_extension("aside");
    end_rooms_that_cannot_save(&profile, &aside, &|block| {
        if block {
            std::fs::rename(&file, &aside).unwrap();
            std::fs::create_dir(&file).unwrap();
        } else {
            std::fs::remove_dir(&file).unwrap();
            std::fs::rename(&aside, &file).unwrap();
        }
    });
}

#[test]
fn a_resume_while_an_end_fails_does_not_undo_its_pause() {
    let table = Table::new();
    let profile = table.folder.path().join("profile");
    let game = table.folder.path().join("pak.z64");
    std::fs::write(&game, pak_game()).unwrap();
    let plan = RoomPlan::Host {
        addresses: vec![Ipv4Addr::LOCALHOST.into()],
        ports: ONE_EACH,
        delay: 2,
        fit_delay: false,
        nearby: false,
        internet: None,
        progress: Some(RoomProgress {
            profile: profile.clone(),
            start: RoomStart::Together,
        }),
    };
    let mut host = open(&game, plan);
    let invite = invitation(&mut host);
    // Something else is in its place.
    let file = pak_file(&profile);
    std::fs::create_dir(&file).unwrap();
    let mut guest = open(&game, RoomPlan::Join(invite));
    until_ran(&host, 20);
    assert!(guest.request(Action::Pause));
    for player in [&mut host, &mut guest] {
        until(player, |view| view.phase == Phase::Paused);
    }
    host.exchange.refuses_late.store(300, Ordering::Relaxed);
    assert!(host.request(Action::Return {
        discard_programming: false
    }));
    assert!(guest.request(Action::Resume));
    let view = until(&mut host, |view| view.pending == Pending::None);
    assert_eq!(view.room.unwrap().refused_ends, 1);
    // The resume counts, and then both stand again until somebody goes on.
    for player in [&mut host, &mut guest] {
        until(player, |view| {
            let room = view.room.as_ref().unwrap();
            view.phase == Phase::Paused && room.pauses == 1 && room.paused.is_some()
        });
    }
    let stands = requests(&host);
    thread::sleep(Duration::from_millis(300));
    assert_eq!(requests(&host), stands);
    assert!(host.request(Action::Resume));
    until_ran(&host, stands + 5);
    std::fs::remove_dir(&file).unwrap();
    end(&mut host);
    end(&mut guest);
    assert!(file.is_file());
}

/// What the other player confirms only after the first write at the end is
/// written as the room closes. The game is still there if that fails.
#[test]
fn a_game_stays_if_its_last_write_fails_as_the_room_closes() {
    if ran_in_child() {
        return;
    }
    let table = Table::new();
    let profile = table.folder.path().join("profile");
    let game = table.folder.path().join("pak.z64");
    std::fs::write(&game, pak_game()).unwrap();
    let file = pak_file(&profile);
    let aside = file.with_extension("aside");
    let give_up = |player: &mut Player, gives_up| {
        assert!(player.request(Action::Return {
            discard_programming: gives_up
        }));
        until(player, |view| view.pending == Pending::None)
    };
    for then in ["silent", "saved", "given up", "stopped"] {
        let plan = RoomPlan::Host {
            addresses: vec![Ipv4Addr::LOCALHOST.into()],
            ports: ONE_EACH,
            delay: 4,
            fit_delay: false,
            nearby: false,
            internet: None,
            progress: Some(RoomProgress {
                profile: profile.clone(),
                start: RoomStart::Beginning,
            }),
        };
        let mut host = open(&game, plan);
        let (invite, cut) = behind_a_switch(&invitation(&mut host));
        let mut guest = open(&game, RoomPlan::Join(invite));
        until_ran(&host, 20);
        // The host runs what it has the controllers for, and hears no more.
        loop {
            cut.to_host.store(true, Ordering::Relaxed);
            let view = until(&mut host, |view| view.room.as_ref().unwrap().waiting);
            if !view.room.unwrap().behind {
                break;
            }
            // It heard already that the guest has everything, as on a busy
            // computer. Then nothing is left to confirm.
            cut.to_host.store(false, Ordering::Relaxed);
            let ran = requests(&host);
            until_ran(&host, ran + 10);
        }
        let ours = trace(&host);
        assert!(host.request(Action::Return {
            discard_programming: false
        }));
        let begun = Instant::now();
        while !host.exchange.closes.load(Ordering::Relaxed) {
            assert!(begun.elapsed() < Duration::from_secs(20), "it stays open");
            thread::sleep(Duration::from_millis(2));
        }
        let first = std::fs::read(&file).unwrap();
        if then == "silent" {
            // Only this machine is known to have run the rest.
            let view = until(&mut host, |view| view.pending == Pending::None);
            assert_eq!((view.phase, view.problem), (Phase::Home, Problem::None));
            assert_eq!(std::fs::read(&file).unwrap(), first);
            let paks = plain_paks(&game, &ours, &first_pak(&first));
            assert_ne!(*paks.last().unwrap(), first);
            cut.to_host.store(false, Ordering::Relaxed);
            end(&mut guest);
            continue;
        }
        std::fs::rename(&file, &aside).unwrap();
        std::fs::create_dir(&file).unwrap();
        cut.to_host.store(false, Ordering::Relaxed);

        let view = until(&mut host, |view| view.pending == Pending::None);
        assert_eq!(
            (view.phase, view.problem),
            (Phase::Interrupted, Problem::None)
        );
        let room = view.room.unwrap();
        assert!(room.unkept && !room.waiting && room.refused_ends == 1);
        assert_eq!(std::fs::read(&aside).unwrap(), first);
        until(&mut guest, |view| {
            view.room.as_ref().unwrap().departed.is_some()
        });
        end(&mut guest);
        let unblock = || {
            std::fs::remove_dir(&file).unwrap();
            std::fs::rename(&aside, &file).unwrap();
        };
        match then {
            "saved" => {
                let view = give_up(&mut host, false);
                assert_eq!(view.phase, Phase::Interrupted);
                assert_eq!(view.room.unwrap().refused_ends, 2);
                unblock();
                // It is also tried again meanwhile.
                until(&mut host, |view| !view.room.as_ref().unwrap().unkept);
                let last = std::fs::read(&file).unwrap();
                assert_ne!(last, first);
                end(&mut host);
                assert_eq!(std::fs::read(&file).unwrap(), last);
                // What was confirmed late is in it.
                let paks = plain_paks(&game, &ours, &first_pak(&first));
                let at = |pak: &[u8]| paks.iter().rposition(|it| it == pak).unwrap();
                assert!(at(&first) < at(&last), "{} {}", at(&first), at(&last));
            }
            "given up" => {
                let view = give_up(&mut host, true);
                let lost = Problem::Room(RoomProblem::NotKept);
                assert_eq!((view.phase, view.problem), (Phase::Home, lost));
                unblock();
                assert_eq!(std::fs::read(&file).unwrap(), first);
            }
            _ => {
                // The app goes away, and does not wait for an answer.
                let begun = Instant::now();
                drop(host);
                assert!(begun.elapsed() < Duration::from_secs(5));
                unblock();
                assert_eq!(std::fs::read(&file).unwrap(), first);
            }
        }
    }
}

/// The Controller Pak that a new game with `pak` of [`pak_game`] started from.
fn first_pak(pak: &[u8]) -> Vec<u8> {
    let mut from = pak.to_vec();
    from[0x7fe0] = 0;
    from
}

/// The same on a disk that is really full.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs PINCH64_SMALL_TMPFS, an empty tmpfs of 1 MiB"]
fn a_room_stays_open_if_a_full_disk_is_found_as_it_ends() {
    use std::io::Write;
    let _table = Table::new();
    let root = std::env::var_os("PINCH64_SMALL_TMPFS").map(PathBuf::from);
    let root = root.expect("PINCH64_SMALL_TMPFS names an empty tmpfs of 1 MiB");
    // It is filled, so nothing else can be there.
    assert!(std::fs::read_dir(&root).unwrap().next().is_none());
    let filler = root.join("filler");
    let profile = root.join("profile");
    let file = pak_file(&profile);
    end_rooms_that_cannot_save(&profile, &file, &|block| {
        if !block {
            return std::fs::remove_file(&filler).unwrap();
        }
        let mut filler = std::fs::File::create(&filler).unwrap();
        let full = (0..512).find_map(|_| filler.write_all(&[0; 4096]).err());
        let full = full.expect("a tmpfs of 1 MiB");
        assert_eq!(full.kind(), std::io::ErrorKind::StorageFull);
    });
    std::fs::remove_dir_all(&profile).unwrap();
}

#[test]
fn the_host_copies_the_progress_into_new_folders() {
    let table = Table::new();
    let profile = table.folder.path().join("profile");
    let game = table.folder.path().join("game.z64");
    let rom = saving_game();
    std::fs::write(&game, &rom).unwrap();
    let plan = RoomPlan::Host {
        addresses: vec![Ipv4Addr::LOCALHOST.into()],
        ports: ONE_EACH,
        delay: 1,
        fit_delay: false,
        nearby: false,
        internet: None,
        progress: Some(RoomProgress {
            profile: profile.clone(),
            start: RoomStart::Together,
        }),
    };
    let mut host = open(&game, plan);
    let invite = invitation(&mut host);
    let mut guest = open(&game, RoomPlan::Join(invite));
    until_ran(&host, 20);
    let parent = table.folder.path().join("copies");
    std::fs::create_dir(&parent).unwrap();
    let copy = |player: &mut Player, parent: &Path| {
        player.request(Action::CopyTogether {
            parent: parent.to_owned(),
        })
    };
    let copied = |player: &mut Player| {
        let made = |view: &Observation| view.room.as_ref().unwrap().copy;
        let done = |view: &Observation| made(view) != Some(RoomCopy::Copying);
        made(&until(player, done)).unwrap()
    };
    // The guest keeps nothing.
    assert!(!copy(&mut guest, &parent));
    // The other player can have resumed the game while this one chose.
    assert!(copy(&mut host, &parent));
    assert_eq!(copied(&mut host), RoomCopy::Copied(1));
    assert!(host.request(Action::Pause));
    let paused = |view: &Observation| view.phase == Phase::Paused;
    for player in [&mut host, &mut guest] {
        until(player, paused);
    }
    let image = CartridgeImage::from_bytes(rom).unwrap();
    let name = image.sha256().map(|byte| format!("{byte:02x}")).concat() + ".sav";
    let kept = profile.join("together").join(&name);
    let first = parent.join("Pinch64-together-1").join(&name);
    let before = std::fs::read(&first).unwrap();
    assert!(copy(&mut host, &parent));
    assert_eq!(copied(&mut host), RoomCopy::Copied(2));
    let second = parent.join("Pinch64-together-2").join(&name);
    let after = std::fs::read(&second).unwrap();
    assert_eq!(after.len(), 0x8000);
    assert_ne!(after, before);
    assert_eq!(std::fs::read(&first).unwrap(), before);
    assert!(copy(&mut host, &parent.join("nowhere")));
    assert_eq!(copied(&mut host), RoomCopy::Failed);
    // It is what the next game together goes on from, and nothing else changed.
    until(&mut host, |_| {
        std::fs::read(&kept).is_ok_and(|kept| kept == after)
    });
    assert!(!profile.join("saves").exists());
    // An import takes it for playing alone.
    let own = profile.join("saves").join(&name);
    crate::progress::recover_cartridge(&profile, &game, &image, &second, None).unwrap();
    assert_eq!(std::fs::read(own).unwrap(), after);
    assert!(host.request(Action::Resume));
    for player in [&mut host, &mut guest] {
        until(player, |view| view.phase == Phase::Playing);
    }
    assert_eq!(copied(&mut host), RoomCopy::Failed);
    // It still can be copied once the game stopped.
    guest.exchange.tamper.store(true, Ordering::Relaxed);
    until(&mut host, |view| view.phase == Phase::Interrupted);
    assert!(copy(&mut host, &parent));
    assert_eq!(copied(&mut host), RoomCopy::Copied(3));
    let third = std::fs::read(parent.join("Pinch64-together-3").join(&name)).unwrap();
    assert_eq!(third, std::fs::read(&kept).unwrap());
    let view = until(&mut host, |_| true);
    assert_eq!(view.phase, Phase::Interrupted);
    end(&mut guest);
    end(&mut host);
}

#[test]
fn progress_is_written_while_the_link_is_cut_once_it_can_be() {
    if ran_in_child() {
        return;
    }
    let table = Table::new();
    let profile = table.folder.path().join("profile");
    let game = table.folder.path().join("game.z64");
    std::fs::write(&game, saving_game()).unwrap();
    let plan = RoomPlan::Host {
        addresses: vec![Ipv4Addr::LOCALHOST.into()],
        ports: ONE_EACH,
        delay: 1,
        fit_delay: false,
        nearby: false,
        internet: None,
        progress: Some(RoomProgress {
            profile: profile.clone(),
            start: RoomStart::Together,
        }),
    };
    let mut host = open(&game, plan);
    let (invite, cut) = behind_a_switch(&invitation(&mut host));
    let digest = CartridgeImage::from_bytes(saving_game()).unwrap().sha256();
    let name = digest.map(|byte| format!("{byte:02x}")).concat();
    let file = profile.join("together").join(format!("{name}.sav"));
    // Something else is in its place, from before the first request.
    std::fs::create_dir(&file).unwrap();
    let mut guest = open(&game, RoomPlan::Join(invite));
    until_ran(&host, 20);
    cut.both.store(true, Ordering::Relaxed);
    let room = |view: &Observation| view.room.clone().unwrap();
    until(&mut host, |view| room(view).away && room(view).unkept);
    // A copy can be made in the wait, which goes on.
    let parent = table.folder.path().to_owned();
    assert!(host.request(Action::CopyTogether { parent }));
    let view = until(&mut host, |view| room(view).copy != Some(RoomCopy::Copying));
    assert_eq!(room(&view).copy, Some(RoomCopy::Copied(1)));
    // So can one of the picture settings that comes in the wait.
    host.exchange.observation().phase = Phase::Paused;
    let next = host.display().next_crop();
    assert!(host.change_display(&profile, next));
    host.exchange.observation().phase = Phase::Playing;
    let view = until(&mut host, |view| view.edit_result.is_some());
    assert_eq!(view.edit_result, Some(EditResult::Saved));
    assert!(view.display == next && view.phase == Phase::Playing && room(&view).away);
    assert!(host.request(Action::Pause));
    std::fs::remove_dir(&file).unwrap();
    let view = until(&mut host, |view| !room(view).unkept);
    assert!(room(&view).away && file.is_file());
    let copy = table.folder.path().join("Pinch64-together-1");
    let copy = std::fs::read(copy.join(format!("{name}.sav"))).unwrap();
    assert_eq!(copy, std::fs::read(&file).unwrap());
    end(&mut host);
    end(&mut guest);
}

#[test]
fn a_player_without_an_invitation_is_let_in_or_turned_away() {
    let table = Table::new();
    let game = table.game(0);
    let mut host = open(
        &game,
        RoomPlan::Host {
            addresses: vec![Ipv4Addr::LOCALHOST.into()],
            ports: ONE_EACH,
            delay: 1,
            fit_delay: false,
            nearby: true,
            internet: None,
            progress: None,
        },
    );
    let at = invitation(&mut host).addresses[0];
    let knock = |view: &Observation| view.room.as_ref().and_then(|room| room.knock);
    // Both see the same code. The host's player answers.
    let meets = |host: &mut Player, guest: &mut Player| {
        let code = knock(&until(guest, |view| knock(view).is_some())).unwrap();
        assert!(!code.admitted);
        assert_eq!(
            knock(&until(host, |view| knock(view).is_some())),
            Some(code)
        );
        code.code
    };
    let mut guest = open(&game, RoomPlan::Knock(at));
    let code = meets(&mut host, &mut guest);
    host.answer_knock(code, false);
    let view = until(&mut guest, |view| view.pending == Pending::None);
    assert_eq!(view.problem, Problem::Room(RoomProblem::TurnedAway));
    // One who gives up leaves the door.
    assert!(enter(&mut guest, &game, RoomPlan::Knock(at)));
    meets(&mut host, &mut guest);
    assert!(guest.cancel_open());
    until(&mut host, |view| knock(view).is_none());
    until(&mut guest, |view| view.pending == Pending::None);
    // One with another game is let in, and then has no room.
    let other = table.game(1);
    assert!(enter(&mut guest, &other, RoomPlan::Knock(at)));
    let code = meets(&mut host, &mut guest);
    host.answer_knock(code, true);
    let view = until(&mut guest, |view| view.pending == Pending::None);
    assert_eq!(view.problem, Problem::Room(RoomProblem::Differs));
    let view = until(&mut host, |view| {
        view.room.as_ref().unwrap().refused.is_some()
    });
    assert_eq!((knock(&view), view.pending), (None, Pending::Opening));

    assert!(enter(&mut guest, &game, RoomPlan::Knock(at)));
    let earlier = code;
    let code = meets(&mut host, &mut guest);
    // The worker looks for an answer every 50 ms.
    for welcome in [true, false] {
        host.answer_knock(earlier, welcome);
        thread::sleep(Duration::from_millis(200));
        let waits = Knock {
            code,
            admitted: false,
        };
        assert_eq!(knock(&host.observe(false)), Some(waits));
        assert_eq!(guest.observe(false).pending, Pending::Opening);
    }
    host.answer_knock(code, true);
    for player in [&mut host, &mut guest] {
        let view = until(player, |view| view.phase == Phase::Playing);
        let admitted = Knock {
            code,
            admitted: true,
        };
        assert_eq!(knock(&view), Some(admitted));
    }
    end(&mut guest);
    end(&mut host);
}

#[test]
fn a_host_takes_only_so_many_knocks() {
    let table = Table::new();
    let game = table.game(0);
    let mut host = open(
        &game,
        RoomPlan::Host {
            addresses: vec![Ipv4Addr::LOCALHOST.into()],
            ports: ONE_EACH,
            delay: 1,
            fit_delay: false,
            nearby: true,
            internet: None,
            progress: None,
        },
    );
    let invite = invitation(&mut host);
    let found = host.observe(false).room.unwrap().nearby;
    let mut guest = Player::new(|| {}).unwrap();
    let turned_away = Problem::Room(RoomProblem::TurnedAway);
    for _ in 0..KNOCKS {
        assert_eq!(host.observe(false).room.unwrap().nearby, found);
        assert!(enter(
            &mut guest,
            &game,
            RoomPlan::Knock(invite.addresses[0])
        ));
        let waits = |view: &Observation| view.room.as_ref().unwrap().knock.is_some();
        let knock = until(&mut host, waits).room.unwrap().knock.unwrap();
        host.answer_knock(knock.code, false);
        let view = until(&mut guest, |view| view.pending == Pending::None);
        assert_eq!(view.problem, turned_away);
        until(&mut host, |view| !waits(view));
    }
    until(&mut host, |view| !view.room.as_ref().unwrap().nearby);
    assert!(enter(
        &mut guest,
        &game,
        RoomPlan::Knock(invite.addresses[0])
    ));
    let view = until(&mut guest, |view| view.pending == Pending::None);
    assert_eq!(view.problem, turned_away);
    // The invitation still opens the room.
    assert!(enter(&mut guest, &game, RoomPlan::Join(invite)));
    for player in [&mut host, &mut guest] {
        until(player, |view| view.phase == Phase::Playing);
    }
    end(&mut guest);
    end(&mut host);
}

#[test]
fn either_side_can_give_up_before_the_room_opens() {
    let table = Table::new();
    let game = table.game(0);
    let (mut host, invite) = host(&game, ONE_EACH, 1);
    assert!(!host.request(Action::Return {
        discard_programming: false
    }));
    assert!(host.cancel_open());
    let quiet = |view: &Observation| view.pending == Pending::None;
    let view = until(&mut host, quiet);
    assert_eq!((view.problem, view.room), (Problem::None, None));

    // Nobody answers there any more, and the guest need not wait for that.
    let mut guest = open(&game, RoomPlan::Join(invite));
    until(&mut guest, |view| view.room.is_some());
    let asked = Instant::now();
    assert!(guest.cancel_open());
    let view = until(&mut guest, quiet);
    assert_eq!((view.problem, view.room), (Problem::None, None));
    assert!(asked.elapsed() < Duration::from_secs(5));

    // No room without a guest's port, and closing the player closes one.
    let mut ports = ONE_EACH;
    ports[1] = RoomSeat::Empty;
    let plan = |ports| RoomPlan::Host {
        addresses: vec![Ipv4Addr::LOCALHOST.into()],
        ports,
        delay: 1,
        fit_delay: false,
        nearby: false,
        internet: None,
        progress: None,
    };
    // Nor can an invitation name every address at once.
    let everywhere = RoomPlan::Host {
        addresses: vec![Ipv4Addr::UNSPECIFIED.into()],
        ports: ONE_EACH,
        delay: 1,
        fit_delay: false,
        nearby: false,
        internet: None,
        progress: None,
    };
    for (refused, problem) in [
        (plan(ports), RoomProblem::Terms),
        (everywhere, RoomProblem::Setup),
    ] {
        assert!(enter(&mut host, &game, refused));
        let view = until(&mut host, quiet);
        assert_eq!(view.problem, Problem::Room(problem));
    }
    assert!(enter(&mut host, &game, plan(ONE_EACH)));
    invitation(&mut host);
    host.finish().unwrap();
}

#[test]
fn a_player_who_waits_is_told_and_can_still_end_the_game() {
    let table = Table::new();
    let game = table.game(0);
    let (mut host, invite) = host(&game, ONE_EACH, 1);
    let mut guest = open(&game, RoomPlan::Join(invite));
    until(&mut guest, |view| view.phase == Phase::Playing);
    until(&mut host, |view| view.phase == Phase::Playing);
    // The guest's worker stands still while its link lives on.
    let stall = Arc::clone(&guest.exchange);
    let held = stall.output.lock().unwrap();
    let view = until(&mut host, |view| view.room.as_ref().unwrap().waiting);
    assert_eq!(view.room.unwrap().departed, None);
    // The guest's link answered, so it is not what the host waits for.
    until(&mut host, |view| view.room.as_ref().unwrap().behind);
    drop(held);
    // The schedule counts the wait, so that it is made up for.
    let view = until(&mut host, |view| !view.room.as_ref().unwrap().waiting);
    assert!(!view.room.as_ref().unwrap().behind);
    assert!(view.pacing_health.max_late_ns > 200_000_000);
    let held = stall.output.lock().unwrap();
    until(&mut host, |view| view.room.as_ref().unwrap().waiting);
    end(&mut host);
    drop(held);
    let view = until(&mut guest, |view| {
        view.room.as_ref().unwrap().departed.is_some()
    });
    assert_eq!(view.phase, Phase::Playing);
    end(&mut guest);
}

/// The guest's computer stops running the game, but its link lives on. The host
/// chooses between waiting and going on.
#[test]
fn a_host_can_go_on_without_a_guest_that_does_not_answer() {
    let table = Table::new();
    let game = table.game(0);
    let (mut host, invite) = host(&game, ONE_EACH, 1);
    let mut guest = open(&game, RoomPlan::Join(invite));
    let silent = |view: &Observation| view.room.as_ref().unwrap().silent_ports[1];
    for player in [&mut host, &mut guest] {
        until(player, |view| view.phase == Phase::Playing);
    }
    let stall = Arc::clone(&guest.exchange);
    let held = stall.output.lock().unwrap();
    until(&mut host, |view| view.room.as_ref().unwrap().waiting);
    assert!(!host.request(Action::GoOnAlone), "it is too early");
    let view = until(&mut host, silent);
    assert_eq!(view.phase, Phase::Playing);
    let room = view.room.unwrap();
    assert!(room.can_go_on() && room.waiting && room.behind && !room.away);
    assert_eq!(room.silent_ports, [false, true, false, false]);
    assert_eq!(room.departed, None);
    // It answers after all.
    drop(held);
    until(&mut host, |view| !silent(view));
    assert!(!host.request(Action::GoOnAlone), "the guest is there");
    let ran = requests(&host).max(requests(&guest));
    for player in [&mut host, &mut guest] {
        until_ran(player, ran + 20);
        assert_eq!(player.observe(false).room.unwrap().departed, None);
    }
    let held = stall.output.lock().unwrap();
    until(&mut host, silent);
    let stood = requests(&host);
    assert!(host.request(Action::GoOnAlone));
    let view = until(&mut host, |view| {
        view.room.as_ref().unwrap().departed.is_some() && !silent(view)
    });
    assert_eq!(view.room.unwrap().departed, Some(Reason::Lost));
    until_ran(&host, stood + 20);
    drop(held);
    let view = until(&mut guest, |view| {
        view.room.as_ref().unwrap().departed.is_some()
    });
    assert_eq!(view.room.unwrap().departed, Some(Reason::Left));
    let ran = requests(&guest);
    until_ran(&guest, ran + 20);
    end(&mut host);
    end(&mut guest);
    assert_plain_run_matches(&game, &trace(&host));
}

#[test]
fn a_game_that_halts_halts_for_both_and_can_be_ended() {
    let table = Table::new();
    let game = table.folder.path().join("halts.z64");
    // Load from an address that no device answers.
    let code = vec![0x3c18_a490, 0x8f19_0000, 0x1000_ffff, 0];
    std::fs::write(&game, guest::rom(code)).unwrap();
    let (mut host, invite) = host(&game, ONE_EACH, 1);
    let mut guest = open(&game, RoomPlan::Join(invite));
    for player in [&mut host, &mut guest] {
        let view = until(player, |view| view.phase == Phase::Interrupted);
        assert_eq!(view.problem, Problem::GameStopped);
        // The test's image is smaller than any cartridge.
        assert!(view.may_be_cut_off);
        assert!(!player.request(Action::Restart));
    }
    assert_eq!(trace(&host), trace(&guest));
    // Asked for in the last request, before the halt was seen.
    let late = host.requests.as_ref().unwrap();
    for action in [Action::Pause, Action::Resume] {
        late.send(action).unwrap();
        thread::sleep(Duration::from_millis(100));
    }
    let view = host.observe(false);
    assert_eq!(
        (view.phase, view.problem),
        (Phase::Interrupted, Problem::GameStopped)
    );
    end(&mut host);
    end(&mut guest);
}

#[test]
fn a_game_that_its_boot_code_refuses_says_so_to_both() {
    let table = Table::new();
    let game = table.folder.path().join("changed.z64");
    std::fs::write(&game, guest::rom(guest::refusal())).unwrap();
    let (mut host, invite) = host(&game, ONE_EACH, 1);
    let mut guest = open(&game, RoomPlan::Join(invite));
    for player in [&mut host, &mut guest] {
        let view = until(player, |view| view.picture == Picture::Refused);
        assert_eq!(view.phase, Phase::Playing);
    }
    end(&mut host);
    end(&mut guest);
}

/// Each player learns why the game does not keep its speed.
#[test]
fn a_slow_game_says_what_slows_it_down() {
    if ran_in_child() {
        return;
    }
    let table = Table::new();
    let game = table.game(0);
    let (mut host, invite) = host(&game, ONE_EACH, 1);
    let mut guest = open(&game, RoomPlan::Join(behind_a_long_way(&invite)));
    for player in [&mut host, &mut guest] {
        until(player, |view| view.phase == Phase::Playing);
    }
    let (hosts, guests) = (host.exchange.clone(), guest.exchange.clone());
    let drag = |exchange: &Exchange, ms| exchange.drag.store(ms, Ordering::Relaxed);
    let mut both = |ours: SlowCause, theirs: SlowCause| {
        for (player, cause) in [(&mut host, ours), (&mut guest, theirs)] {
            until(player, |view| {
                let slow = view.room.as_ref().unwrap().slow;
                slow.is_some_and(|slow| slow.cause == cause && slow.percent < 95)
            });
        }
    };
    // The way takes longer than the delay covers.
    drag(&hosts, 1);
    drag(&guests, 1);
    both(SlowCause::Link, SlowCause::Link);
    drag(&guests, 90);
    both(SlowCause::There, SlowCause::Here);
    drag(&hosts, 90);
    both(SlowCause::Both, SlowCause::Both);
    let way = host.observe(false).room.unwrap().round_trip.unwrap();
    assert!(way >= 200, "{way}");
    end(&mut host);
    end(&mut guest);
}

/// The invitation over a way that takes 100 ms in each direction.
fn behind_a_long_way(invite: &Invite) -> Invite {
    let (relay, inside, invite) = detour(invite);
    relay
        .set_read_timeout(Some(Duration::from_millis(1)))
        .unwrap();
    // It ends with the test's process.
    thread::spawn(move || {
        let mut outside = None;
        let mut bytes = [0; 2048];
        let mut on_the_way = VecDeque::new();
        loop {
            if let Ok((length, from)) = relay.recv_from(&mut bytes) {
                let to = if from == inside {
                    outside
                } else {
                    outside = Some(from);
                    Some(inside)
                };
                let there = Instant::now() + Duration::from_millis(100);
                on_the_way.extend(to.map(|to| (there, to, bytes[..length].to_vec())));
            }
            while let Some((_, to, bytes)) =
                on_the_way.pop_front_if(|(there, ..)| *there <= Instant::now())
            {
                let _ = relay.send_to(&bytes, to);
            }
        }
    });
    invite
}

/// A socket in front of the host, the host's own address, and the invitation
/// that leads to the socket.
fn detour(invite: &Invite) -> (UdpSocket, SocketAddr, Invite) {
    let text = invite.to_string();
    let mut parts: Vec<_> = text.split('/').collect();
    let inside = parts[2].parse().unwrap();
    let relay = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let front = relay.local_addr().unwrap().to_string();
    parts[2] = &front;
    (relay, inside, parts.join("/").parse().unwrap())
}

/// Which ways of a link are cut.
#[derive(Default)]
struct Cut {
    both: AtomicBool,
    to_guest: AtomicBool,
    to_host: AtomicBool,
}

/// The invitation over a link that can be cut.
fn behind_a_switch(invite: &Invite) -> (Invite, Arc<Cut>) {
    let (relay, inside, invite) = detour(invite);
    let cut = Arc::new(Cut::default());
    let switch = cut.clone();
    // It ends with the test's process.
    thread::spawn(move || {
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
            let is_cut = switch.both.load(Ordering::Relaxed)
                || from == inside && switch.to_guest.load(Ordering::Relaxed)
                || from != inside && switch.to_host.load(Ordering::Relaxed);
            if let Some(to) = to.filter(|_| !is_cut) {
                let _ = relay.send_to(&bytes[..length], to);
            }
        }
    });
    (invite, cut)
}

/// Both games stand still while the network is gone, in play and in a pause,
/// and go on as if nothing had happened. A player who does not wait goes on
/// alone.
#[test]
fn a_game_waits_for_a_cut_link_until_a_player_goes_on_alone() {
    if ran_in_child() {
        return;
    }
    let table = Table::new();
    let game = table.game(0);
    let (mut host, invite) = host(&game, ONE_EACH, 2);
    let (invite, cut) = behind_a_switch(&invite);
    let mut guest = open(&game, RoomPlan::Join(invite));
    let playing = |view: &Observation| view.phase == Phase::Playing;
    let paused = |view: &Observation| view.phase == Phase::Paused;
    let away = |view: &Observation| view.room.as_ref().unwrap().away;
    for player in [&mut host, &mut guest] {
        until(player, playing);
    }
    assert!(!host.request(Action::GoOnAlone), "the guest is there");
    hold(&mut host, A, 5);
    hold(&mut guest, START, 5);
    // One way first: with both cut at once, the guest may just have confirmed
    // all that the host sent, and then its computer looks slow.
    cut.to_guest.store(true, Ordering::Relaxed);
    until(&mut host, |view| {
        let room = view.room.as_ref().unwrap();
        room.waiting && !room.behind
    });
    cut.both.store(true, Ordering::Relaxed);
    cut.to_guest.store(false, Ordering::Relaxed);
    for player in [&mut host, &mut guest] {
        let view = until(player, away);
        assert!(playing(&view));
        assert_eq!(view.room.unwrap().departed, None);
    }
    let stood = [requests(&host), requests(&guest)];
    // This pause comes once they can agree on it.
    assert!(guest.request(Action::Pause));
    thread::sleep(Duration::from_millis(500));
    assert_eq!(stood, [requests(&host), requests(&guest)]);
    cut.both.store(false, Ordering::Relaxed);
    for player in [&mut host, &mut guest] {
        let view = until(player, paused);
        assert!(!view.room.unwrap().away);
    }
    assert_eq!(trace(&host), trace(&guest));

    cut.both.store(true, Ordering::Relaxed);
    for player in [&mut host, &mut guest] {
        assert!(paused(&until(player, away)));
    }
    cut.both.store(false, Ordering::Relaxed);
    for player in [&mut host, &mut guest] {
        assert!(paused(&until(player, |view| !away(view))));
    }
    assert!(host.request(Action::Resume));
    for player in [&mut host, &mut guest] {
        let ran = requests(player);
        until(player, playing);
        until_ran(player, ran + 20);
    }

    // Going on alone does not end a pause by itself.
    assert!(guest.request(Action::Pause));
    until(&mut host, paused);
    until(&mut guest, paused);
    cut.both.store(true, Ordering::Relaxed);
    until(&mut host, away);
    until(&mut guest, away);
    assert!(host.request(Action::GoOnAlone));
    let gone = |view: &Observation| view.room.as_ref().unwrap().departed;
    // A look at the room as the other one goes can still show it as away.
    let view = until(&mut host, |view| gone(view).is_some() && !away(view));
    assert_eq!(gone(&view), Some(Reason::Lost));
    assert!(paused(&view));
    assert!(host.request(Action::Resume));
    assert!(guest.request(Action::Resume));
    until(&mut guest, playing);
    let ran = requests(&host);
    until_ran(&host, ran + 20);
    assert!(away(&guest.observe(false)));
    cut.both.store(false, Ordering::Relaxed);
    let view = until(&mut guest, |view| gone(view).is_some());
    assert_eq!(gone(&view), Some(Reason::Left));
    let ran = requests(&guest);
    until_ran(&guest, ran + 20);
    let theirs = trace(&guest);
    assert_plain_run_matches(&game, &theirs);
    assert_plain_run_matches(&game, &trace(&host));
    end(&mut guest);
    end(&mut host);
}

/// Four players on as many computers. Two come by the invitation and one asks
/// to come in. Everybody plays the same game through a pause and a restart, a
/// link that is cut until it is back or the host goes on without it, and a
/// guest who leaves, until the host does.
#[test]
fn four_players_play_one_game() {
    if ran_in_child() {
        return;
    }
    let table = Table::new();
    let game = table.game(0);
    let mut host = open(
        &game,
        RoomPlan::Host {
            addresses: vec![Ipv4Addr::LOCALHOST.into()],
            ports: [
                RoomSeat::Host,
                RoomSeat::Guest(1),
                RoomSeat::Guest(2),
                RoomSeat::Guest(3),
            ],
            delay: 2,
            fit_delay: false,
            nearby: true,
            internet: None,
            progress: None,
        },
    );
    let room = |view: &Observation| view.room.clone().unwrap();
    let playing = |view: &Observation| view.phase == Phase::Playing;
    let paused = |view: &Observation| view.phase == Phase::Paused;
    let port = |port: usize| std::array::from_fn(|at| at == port);
    let invite = invitation(&mut host);
    let view = room(&host.observe(false));
    assert!(view.hosts);
    assert_eq!((view.guests, view.seated, view.ports), (3, 0, port(0)));

    // One who goes away again leaves its place to the next.
    let mut first = open(&game, RoomPlan::Join(invite.clone()));
    until(&mut host, |view| room(view).seated == 1);
    let view = until(&mut first, |view| room(view).seated == 1);
    assert_eq!(view.phase, Phase::Home);
    assert_eq!((room(&view).guests, room(&view).ports), (3, port(1)));
    first.cancel_open();
    until(&mut host, |view| room(view).seated == 0);
    until(&mut first, |view| view.pending == Pending::None);
    drop(first);

    let first = open(&game, RoomPlan::Knock(invite.addresses[0]));
    let asks = until(&mut host, |view| room(view).knock.is_some());
    let knock = room(&asks).knock.unwrap();
    host.answer_knock(knock.code, true);
    let view = until(&mut host, |view| room(view).seated == 1);
    assert_eq!((room(&view).knock, view.phase), (None, Phase::Home));
    let (relayed, cut) = behind_a_switch(&invite);
    let second = open(&game, RoomPlan::Join(relayed));
    until(&mut host, |view| room(view).seated == 2);
    let third = open(&game, RoomPlan::Join(invite));
    let mut players = [host, first, second, third];
    for (at, player) in players.iter_mut().enumerate() {
        let view = until(player, playing);
        let room = room(&view);
        assert_eq!((room.ports, room.hosts), (port(at), at == 0));
        assert_eq!((room.guests, room.delay, room.invite), (3, 2, None));
    }
    for (at, player) in players.iter_mut().enumerate() {
        player.set_keys(if at % 2 == 0 { A } else { START }, true, true);
    }
    let all_run = |players: &[Player], more: usize| {
        let ran = players.iter().map(requests).max().unwrap();
        for player in players {
            until_ran(player, ran + more);
        }
    };
    all_run(&players, 30);

    // A guest pauses, and another one resumes.
    assert!(players[1].request(Action::Pause));
    for (at, player) in players.iter_mut().enumerate() {
        let asked = if at == 1 { Asked::Here } else { Asked::There };
        assert_eq!(room(&until(player, paused)).paused, Some(asked));
    }
    let stood = requests(&players[0]);
    thread::sleep(Duration::from_millis(300));
    assert!(players.iter().all(|player| requests(player) == stood));
    assert!(players[3].request(Action::Resume));
    for player in &mut players {
        until(player, playing);
    }
    all_run(&players, 20);
    assert!(players[2].request(Action::Restart));
    for player in &mut players {
        until(player, |view| room(view).restarts == 1);
    }
    all_run(&players, 20);

    // Everybody sees whose link is cut. Only that player and the host can go
    // on without each other.
    cut.both.store(true, Ordering::Relaxed);
    for (at, player) in players.iter_mut().enumerate() {
        let view = room(&until(player, |view| {
            room(view).away_ports.contains(&true) && room(view).waiting
        }));
        let gone = if at == 2 {
            [true, true, false, true]
        } else {
            port(2)
        };
        assert_eq!((view.away_ports, view.departed), (gone, None), "{at}");
        assert_eq!(view.away, at == 0 || at == 2);
        assert!(!view.behind);
        if !view.away {
            assert!(!player.request(Action::GoOnAlone));
        }
    }
    cut.both.store(false, Ordering::Relaxed);
    for player in &mut players {
        until(player, |view| !room(view).away_ports.contains(&true));
    }
    all_run(&players, 20);
    let theirs = trace(&players[2]);
    cut.both.store(true, Ordering::Relaxed);
    until(&mut players[0], |view| room(view).away);
    assert!(players[0].request(Action::GoOnAlone));
    for at in [0, 1, 3] {
        let view = until(&mut players[at], |view| room(view).gone_ports == port(2));
        assert_eq!(room(&view).departed, None);
    }
    let [host, first, lost, third] = players;
    let mut rest = vec![host, first, third];
    all_run(&rest, 20);

    // One leaves by itself, and then the host.
    end(&mut rest[1]);
    for at in [0, 2] {
        let view = until(&mut rest[at], |view| room(view).gone_ports[1]);
        assert_eq!(room(&view).gone_ports, [false, true, true, false]);
        assert_eq!(room(&view).departed, None);
    }
    rest.remove(1);
    all_run(&rest, 20);
    let ours = trace(&rest[0]);
    assert_eq!(ours[..theirs.len()], theirs);
    let restarted = restarts(&rest[0]);
    end(&mut rest[0]);
    let mut last = rest.pop().unwrap();
    let view = room(&until(&mut last, |view| room(view).departed.is_some()));
    assert_eq!(view.departed, Some(Reason::Left));
    assert_eq!(view.gone_ports, [true, true, true, false]);
    all_run(std::slice::from_ref(&last), 20);
    let theirs = trace(&last);
    let both = ours.len().min(theirs.len());
    assert_eq!(ours[..both], theirs[..both]);
    assert_eq!(restarts(&last), restarted);
    assert_plain_runs_match(&game, &theirs, &restarted, "", None);
    end(&mut last);
    drop(lost);
}
