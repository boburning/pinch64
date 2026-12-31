// SPDX-License-Identifier: GPL-3.0-or-later

//! Players over real loopback sockets.

use std::cell::Cell;
use std::net::{Ipv4Addr, Ipv6Addr, UdpSocket};
use std::sync::atomic::{AtomicU16, Ordering};

use super::*;

thread_local! {
    /// Which datagrams the links this thread makes lose, by their number.
    pub static LOSES: Cell<fn(u64) -> bool> = const { Cell::new(|_| false) };
    /// Who can knock at the hosts this thread opens.
    pub static NEAR: Cell<fn(SocketAddr) -> bool> = const { Cell::new(nearby::is_near) };
}

const SOON: Duration = Duration::from_secs(10);
pub const GUEST: [bool; 4] = [false, true, false, false];

fn contract(program: &str, ports: &str, timeline: &str) -> Contract {
    let digest = "ab".repeat(32);
    Contract::parse(&format!(
        "pinch64-session-contract 4\ncore {digest}\nhost {digest}\nrender off\nrenderer none\n\
         timing exact 1\nrsp reference\ncartridge save none television ntsc clock no\n\
         program {}\npatches none\ncheats none\nstart boot\nports {ports}\ntimeline {timeline}\n",
        program.repeat(32)
    ))
    .unwrap()
}

fn agreed(delay: u32) -> Contract {
    contract("cd", "1 2", &format!("delay {delay}"))
}

const HERE: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

pub fn offer() -> Offer {
    Offer::new(agreed(2), &[GUEST]).unwrap()
}

fn host(contract: Contract) -> (Host, Invite) {
    host_behind(contract, Door::Invited)
}

fn host_behind(contract: Contract, door: Door) -> (Host, Invite) {
    let offer = Offer::new(contract, &[GUEST]).unwrap();
    let host = Host::open(&[HERE], 0, offer, door).unwrap();
    let invite = host.invite();
    (host, invite)
}

fn joined(host: &mut Host) -> Room {
    match host.wait(SOON).unwrap() {
        Arrival::Joined(room) => room,
        Arrival::Refused(error) => panic!("{error}"),
        Arrival::Nobody => panic!("nobody came"),
        Arrival::Knock(_) | Arrival::Withdrawn => panic!("without the invitation"),
        Arrival::Seated(_) => panic!("somebody is missing"),
    }
}

/// An open room, the host's side first.
fn room(delay: u32) -> (Room, Room) {
    let (mut host, invite) = host(agreed(delay));
    let guest = Guest::join(&invite, SOON).unwrap();
    assert_eq!(guest.offer().contract(), &agreed(delay));
    assert_eq!(guest.offer().ports(), GUEST);
    assert_eq!(guest.offer().delay(), delay);
    let theirs = guest.accept(&agreed(delay)).unwrap();
    (joined(&mut host), theirs)
}

/// What a player of port `port` holds at request `entry`.
fn pad(port: usize, entry: u32) -> ControllerState {
    ControllerState {
        buttons: (entry * 7) as u16 ^ (port as u16) << 12,
        x: entry as i8,
        y: -(port as i8),
    }
}

fn expected(request: u32, delay: u32) -> [Option<ControllerState>; 4] {
    std::array::from_fn(|port| {
        (port < 2).then(|| match request.checked_sub(delay) {
            Some(entry) => pad(port, entry),
            None => ControllerState::default(),
        })
    })
}

fn step(room: &mut Room, request: u32) -> [Option<ControllerState>; 4] {
    room.submit(std::array::from_fn(|port| pad(port, request)));
    room.take(SOON).expect("the other player's entry")
}

fn refusal(result: Result<impl Sized, Error>) -> Error {
    match result {
        Ok(_) => panic!("not refused"),
        Err(error) => error,
    }
}

#[test]
fn both_players_run_the_same_controllers_and_part() {
    for (delay, loses) in [
        (0, (|_| false) as fn(u64) -> bool),
        (2, |_| false),
        (1, |number| number % 3 != 0),
        (15, |number| number % 2 == 0),
    ] {
        LOSES.set(loses);
        let (ours, theirs) = room(delay);
        let play = move |mut room: Room| {
            for request in 0..300 {
                assert_eq!(step(&mut room, request), expected(request, delay));
            }
            assert_eq!(room.rests_from(), None);
            room.leave();
        };
        // One of them finishes first: the other still gets every entry.
        let guest = std::thread::spawn(move || play(theirs));
        play(ours);
        guest.join().unwrap();
    }
}

#[test]
fn the_other_player_plays_on_when_one_leaves() {
    for host_leaves in [false, true] {
        let (ours, theirs) = room(2);
        let (mut leaves, mut stays) = if host_leaves {
            (ours, theirs)
        } else {
            (theirs, ours)
        };
        let gone = usize::from(!host_leaves);
        for request in 0..5 {
            stays.submit(std::array::from_fn(|port| pad(port, request)));
            assert_eq!(step(&mut leaves, request), expected(request, 2));
            assert_eq!(stays.take(SOON), Some(expected(request, 2)));
        }
        leaves.leave();
        // Entries 0 to 4 arrived, so requests to 6 run with them.
        for request in 5..20 {
            let mut ports = expected(request, 2);
            if request > 6 {
                ports[gone] = Some(ControllerState::default());
            }
            assert_eq!(step(&mut stays, request), ports, "{request}");
        }
        assert_eq!(stays.departed(), Some(Reason::Left));
        assert_eq!(stays.rests_from(), Some(7));
    }
}

#[test]
fn a_pause_stops_both_and_either_goes_on() {
    for (delay, loses) in [
        (0, (|_| false) as fn(u64) -> bool),
        (2, |number| number % 3 != 0),
    ] {
        LOSES.set(loses);
        let (ours, theirs) = room(delay);
        // Longer than the link needs to notice a player who is gone.
        let still = Duration::from_secs(6);
        let play = move |mut room: Room, me: Asked| {
            for request in 0..60 {
                // One taken back in time never comes.
                if request == 3 {
                    room.ask_pause(true);
                    room.ask_pause(false);
                }
                if request == 10 && me == Asked::Here {
                    room.ask_pause(true);
                }
                assert_eq!(step(&mut room, request), expected(request, delay));
                let paused = room.paused();
                assert_eq!(paused, (request == 10 + delay).then_some(me), "{request}");
                if paused.is_some() {
                    // The one who did not ask goes on. The other follows.
                    let begun = Instant::now();
                    while room.paused().is_some() {
                        std::thread::sleep(Duration::from_millis(5));
                        assert!(begun.elapsed() < still + SOON);
                        if me == Asked::There && begun.elapsed() > still {
                            break;
                        }
                    }
                    assert!(begun.elapsed() > still - Duration::from_secs(1));
                    assert_eq!(room.departed(), None);
                }
            }
            assert_eq!(room.pauses(), 1);
            room.leave();
        };
        let guest = std::thread::spawn(move || play(theirs, Asked::There));
        play(ours, Asked::Here);
        guest.join().unwrap();
    }
    LOSES.set(|_| false);
}

#[test]
fn a_player_that_waits_is_not_gone() {
    let (mut ours, mut theirs) = room(1);
    assert_eq!(step(&mut ours, 0), expected(0, 1));
    ours.submit([pad(0, 1); 4]);
    // Longer than a silent link lives: the guest's own thread keeps it.
    let begun = Instant::now();
    assert_eq!(ours.take(Duration::from_secs(7)), None);
    assert!(begun.elapsed() >= Duration::from_secs(7));
    assert_eq!(ours.departed(), None);
    assert_eq!(step(&mut theirs, 0), expected(0, 1));
    assert_eq!(ours.take(SOON), Some(expected(1, 1)));
}

#[test]
fn mpal_and_ntsc_refuse_the_same_program_on_different_consoles() {
    let (mut host, invite) = host(agreed(2));
    let guest = Guest::join(&invite, SOON).unwrap();
    let mpal = Contract::parse(
        &agreed(2)
            .to_text()
            .replace("television ntsc", "television mpal"),
    )
    .unwrap();
    let Error::Differs(reasons) = refusal(guest.accept(&mpal)) else {
        panic!("expected a console mismatch");
    };
    assert_eq!(reasons.len(), 1);
    assert!(reasons[0].contains("television mpal"));
    assert!(matches!(
        host.wait(SOON).unwrap(),
        Arrival::Refused(Error::Differs(_))
    ));
}

#[test]
fn players_with_different_games_get_no_room_and_can_try_again() {
    let (mut host, invite) = host(agreed(2));
    let guest = Guest::join(&invite, SOON).unwrap();
    let other = contract("ef", "1 2", "delay 2");
    let Error::Differs(differences) = refusal(guest.accept(&other)) else {
        panic!("another refusal");
    };
    assert_eq!(differences.len(), 1);
    assert!(differences[0].starts_with("another cartridge image: here `program efef"));
    let Arrival::Refused(Error::Differs(differences)) = host.wait(SOON).unwrap() else {
        panic!("another arrival");
    };
    assert_eq!(differences.len(), 1);
    assert!(differences[0].starts_with("another cartridge image: here `program cdcd"));
    // One who looks at the offer and leaves is reported too.
    drop(Guest::join(&invite, SOON).unwrap());
    assert!(matches!(
        host.wait(SOON).unwrap(),
        Arrival::Refused(Error::Gone(Reason::Left))
    ));
    // The same invitation then opens the room.
    let guest = Guest::join(&invite, SOON).unwrap();
    let mut theirs = guest.accept(&agreed(2)).unwrap();
    let mut ours = joined(&mut host);
    assert_eq!(step(&mut ours, 0), step(&mut theirs, 0));
}

#[test]
fn only_the_invited_player_joins_and_only_the_host_is_joined() {
    let (mut host, invite) = host(agreed(2));
    let mut wrong = invite.clone();
    wrong.secret[15] ^= 1;
    assert_eq!(refusal(Guest::join(&wrong, SOON)), Error::NotInvited);
    let mut wrong = invite.clone();
    wrong.pin[0] ^= 1;
    assert_eq!(refusal(Guest::join(&wrong, SOON)), Error::OtherHost);
    // Neither reaches the player who hosts.
    assert!(matches!(
        host.wait(Duration::from_millis(50)).unwrap(),
        Arrival::Nobody
    ));
    let theirs = Guest::join(&invite, SOON).unwrap();
    let _theirs = theirs.accept(&agreed(2)).unwrap();
    let _ours = joined(&mut host);
    // The room is taken: the invitation is spent.
    assert_eq!(refusal(Guest::join(&invite, SOON)), Error::Busy);
}

/// A guest who knocks at `at`, and the code it is shown.
type Knocking = std::thread::JoinHandle<(Option<Code>, Result<Option<Room>, Error>)>;
fn knocks(at: SocketAddr, stop: impl Fn() -> bool + Send + 'static) -> Knocking {
    std::thread::spawn(move || {
        let mut shown = None;
        let show = |code| assert!(shown.replace(code).is_none());
        let guest = Guest::knock_unless(at, SOON, show, stop);
        let room = guest.and_then(|guest| guest.map(|it| it.accept(&agreed(2))).transpose());
        (shown, room)
    })
}

fn knock(host: &mut Host) -> Code {
    match host.wait(SOON).unwrap() {
        Arrival::Knock(code) => code,
        _ => panic!("another arrival"),
    }
}

#[test]
fn a_player_without_an_invitation_is_let_in_by_the_host() {
    let (mut host, invite) = host_behind(agreed(2), Door::Nearby);
    // One is turned away, and hears so.
    let guest = knocks(invite.addresses[0], || false);
    let first = knock(&mut host);
    host.turn_away(first);
    // This answer comes so soon that it can overtake the code.
    let (shown, room) = guest.join().unwrap();
    assert!(shown.is_none_or(|code| code == first));
    assert_eq!(refusal(room), Error::TurnedAway);
    // The next one waits for the host's player, however long that takes, and
    // an answer to the first one is not for it.
    let guest = knocks(invite.addresses[0], || false);
    let code = knock(&mut host);
    host.let_in(Code::new(&[0; 32], &[0; 16], &[0; 16]));
    assert!(matches!(
        host.wait(Duration::from_secs(7)).unwrap(),
        Arrival::Nobody
    ));
    assert!(!guest.is_finished());
    // Nobody else can knock meanwhile, or learns a code.
    let (shown, room) = knocks(invite.addresses[0], || false).join().unwrap();
    assert_eq!((shown, refusal(room)), (None, Error::Busy));
    host.let_in(code);
    let mut ours = joined(&mut host);
    let (shown, room) = guest.join().unwrap();
    assert_eq!(shown, Some(code));
    let mut theirs = room.unwrap().unwrap();
    assert_eq!(step(&mut ours, 0), step(&mut theirs, 0));
}

#[test]
fn the_invited_player_comes_before_one_who_knocks() {
    let (mut host, invite) = host_behind(agreed(2), Door::Nearby);
    // One who gives up is gone from the door.
    let begun = Instant::now();
    let gives_up = knocks(invite.addresses[0], move || begun.elapsed().as_secs() > 1);
    knock(&mut host);
    assert!(matches!(host.wait(SOON).unwrap(), Arrival::Withdrawn));
    assert!(gives_up.join().unwrap().1.unwrap().is_none());

    let waits = knocks(invite.addresses[0], || false);
    let code = knock(&mut host);
    let guest = Guest::join(&invite, SOON).unwrap();
    assert!(matches!(host.wait(SOON).unwrap(), Arrival::Withdrawn));
    assert_eq!(refusal(waits.join().unwrap().1), Error::Busy);
    // Too late for that one, and nothing to the invited one.
    host.let_in(code);
    let _theirs = guest.accept(&agreed(2)).unwrap();
    joined(&mut host);
}

#[test]
fn a_host_that_is_not_open_to_others_hears_no_knock() {
    let (mut host, invite) = host(agreed(2));
    let (_, room) = knocks(invite.addresses[0], || false).join().unwrap();
    assert_eq!(refusal(room), Error::NotInvited);
    assert!(matches!(
        host.wait(Duration::from_millis(50)).unwrap(),
        Arrival::Nobody
    ));
}

/// Send one setup message, or read one.
async fn say(stream: &mut (quinn::SendStream, quinn::RecvStream), message: &[u8]) {
    let length = (message.len() as u32).to_le_bytes();
    stream.0.write_all(&length).await.unwrap();
    stream.0.write_all(message).await.unwrap();
}

async fn hear(stream: &mut (quinn::SendStream, quinn::RecvStream)) -> Option<Vec<u8>> {
    let mut length = [0; 4];
    stream.1.read_exact(&mut length).await.ok()?;
    let mut message = vec![0; u32::from_le_bytes(length) as usize];
    stream.1.read_exact(&mut message).await.ok()?;
    Some(message)
}

/// Connect to a host as a computer does that wants the code to come out its
/// way: it stops after the setup message it likes.
pub async fn meddle(at: SocketAddr) -> (quinn::Connection, (quinn::SendStream, quinn::RecvStream)) {
    let endpoint = quinn::Endpoint::client((Ipv4Addr::LOCALHOST, 0).into()).unwrap();
    let (config, _) = tls::client(None).unwrap();
    let connecting = endpoint.connect_with(config, at, "pinch64-room");
    let connection = connecting.unwrap().await.unwrap();
    let stream = connection.open_bi().await.unwrap();
    (connection, stream)
}

#[test]
fn a_computer_between_two_players_gives_them_two_codes() {
    let (mut host, invite) = host_behind(agreed(2), Door::Nearby);
    let (config, _) = tls::server().unwrap();
    let (sender, at) = std::sync::mpsc::channel();
    let between = alone(async move || {
        let endpoint = quinn::Endpoint::server(config, (Ipv4Addr::LOCALHOST, 0).into()).unwrap();
        sender.send(endpoint.local_addr().unwrap()).unwrap();
        let guest = endpoint.accept().await.unwrap().await.unwrap();
        let mut from = guest.accept_bi().await.unwrap();
        let (_host, mut to) = meddle(invite.addresses[0]).await;
        // It passes on every number as it is.
        for _ in 0..2 {
            say(&mut to, &hear(&mut from).await.unwrap()).await;
            say(&mut from, &hear(&mut to).await.unwrap()).await;
        }
        guest.closed().await;
    });
    let (sender, shown) = std::sync::mpsc::channel();
    let guest = std::thread::spawn(move || {
        let gives_up = Cell::new(false);
        let show = |code| {
            sender.send(code).unwrap();
            gives_up.set(true);
        };
        let guest = Guest::knock_unless(at.recv().unwrap(), SOON, show, || gives_up.get());
        assert!(guest.unwrap().is_none());
    });
    let code = knock(&mut host);
    let shown = shown.recv().unwrap();
    assert_ne!(shown, code);
    guest.join().unwrap();
    between.join().unwrap();
}

/// A host that could choose its number after it saw the guest's could choose
/// the code.
#[test]
fn a_host_keeps_to_the_number_it_committed_to() {
    let (config, _) = tls::server().unwrap();
    let (sender, at) = std::sync::mpsc::channel();
    let cheat = alone(async move || {
        let endpoint = quinn::Endpoint::server(config, (Ipv4Addr::LOCALHOST, 0).into()).unwrap();
        sender.send(endpoint.local_addr().unwrap()).unwrap();
        let mut numbers = Vec::new();
        for shows in [[1; 16], [2; 16]] {
            let guest = endpoint.accept().await.unwrap().await.unwrap();
            let mut stream = guest.accept_bi().await.unwrap();
            assert_eq!(hear(&mut stream).await.unwrap(), []);
            say(&mut stream, &knock::commit(&[1; 16])).await;
            numbers.push(hear(&mut stream).await.unwrap());
            say(&mut stream, &shows).await;
            guest.closed().await;
        }
        numbers
    });
    let at = at.recv().unwrap();
    // One that keeps to it gets to the code.
    let shown = Cell::new(None);
    let guest = Guest::knock_unless(
        at,
        SOON,
        |code| shown.set(Some(code)),
        || shown.get().is_some(),
    );
    assert!(guest.unwrap().is_none() && shown.take().is_some());
    let guest = Guest::knock_unless(at, SOON, |code| shown.set(Some(code)), || false);
    assert_eq!(refusal(guest), Error::Gone(Reason::Broken));
    assert_eq!(shown.get(), None);
    let numbers = cheat.join().unwrap();
    assert_ne!(numbers[0], numbers[1]);
}

/// Nobody learns a code that the host's player does not see, nor more than
/// a few.
#[test]
fn codes_cannot_be_tried_until_one_fits() {
    let (mut host, invite) = host_behind(agreed(2), Door::Nearby);
    let at = invite.addresses[0];
    let cheat = alone(async move || {
        let (_first, mut stream) = meddle(at).await;
        say(&mut stream, &[]).await;
        let commitment = hear(&mut stream).await.unwrap();
        // While one waits at the door, another gets a commitment only.
        say(&mut stream, &[1; 16]).await;
        let number: knock::Nonce = hear(&mut stream).await.unwrap().try_into().unwrap();
        assert_eq!(knock::commit(&number)[..], commitment);
        let (_second, mut other) = meddle(at).await;
        say(&mut other, &[]).await;
        assert_ne!(hear(&mut other).await.unwrap(), commitment);
        say(&mut other, &[1; 16]).await;
        assert_eq!(hear(&mut other).await, None);
    });
    knock(&mut host);
    cheat.join().unwrap();
    assert!(matches!(host.wait(SOON).unwrap(), Arrival::Withdrawn));
    for _ in 1..KNOCKS {
        let guest = knocks(at, || false);
        let code = knock(&mut host);
        host.turn_away(code);
        assert_eq!(refusal(guest.join().unwrap().1), Error::TurnedAway);
    }
    let (shown, room) = knocks(at, || false).join().unwrap();
    assert_eq!((shown, refusal(room)), (None, Error::TurnedAway));
    // The invited player still gets in.
    let guest = Guest::join(&invite, SOON).unwrap();
    let _theirs = guest.accept(&agreed(2)).unwrap();
    joined(&mut host);
}

/// Run `task` to its end on a thread of its own.
fn alone<T: Send + 'static>(
    task: impl AsyncFnOnce() -> T + Send + 'static,
) -> std::thread::JoinHandle<T> {
    std::thread::spawn(|| {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(task())
    })
}

#[test]
fn strangers_who_stall_keep_the_guest_out_only_when_many() {
    let (mut host, invite) = host(agreed(2));
    let stall = |count: usize| {
        let invite = invite.clone();
        let (sender, connected) = std::sync::mpsc::channel();
        let strangers = alone(async move || {
            let endpoint = quinn::Endpoint::client((Ipv4Addr::LOCALHOST, 0).into()).unwrap();
            let (config, _) = tls::client(Some(invite.pin)).unwrap();
            let mut connections = Vec::new();
            for _ in 0..count {
                let connecting = endpoint
                    .connect_with(config.clone(), invite.addresses[0], "pinch64-room")
                    .unwrap();
                connections.push(connecting.await.unwrap());
            }
            sender.send(()).unwrap();
            for connection in connections {
                connection.closed().await;
            }
        });
        connected.recv().unwrap();
        strangers
    };
    let some = stall(7);
    drop(Guest::join(&invite, SOON).unwrap());
    let more = stall(1);
    assert_eq!(refusal(Guest::join(&invite, SOON)), Error::Busy);
    // Their time runs out.
    some.join().unwrap();
    more.join().unwrap();
    assert!(matches!(
        host.wait(SOON).unwrap(),
        Arrival::Refused(Error::Gone(Reason::Left))
    ));
    let theirs = Guest::join(&invite, SOON).unwrap();
    let _theirs = theirs.accept(&agreed(2)).unwrap();
    joined(&mut host);
}

/// Lines of the other player's contract are shown to this one.
#[test]
fn a_contract_with_control_characters_is_not_shown() {
    let (mut host, invite) = host(agreed(2));
    let guest = Guest::join(&invite, SOON).unwrap();
    let hostile = contract("cd", "1 2", "delay 2\u{1b}[2J");
    assert!(guest.accept(&hostile).is_err());
    assert!(matches!(
        host.wait(SOON).unwrap(),
        Arrival::Refused(Error::Gone(Reason::Broken))
    ));
}

/// Nobody waits for a message longer than any there is.
#[test]
fn a_message_that_is_too_long_is_refused_by_its_length() {
    let (mut host, invite) = host(agreed(2));
    let (at, secret) = (invite.addresses[0], invite.secret);
    let stranger = alone(async move || {
        let (connection, mut stream) = meddle(at).await;
        say(&mut stream, &secret).await;
        let length = link::MESSAGE_LIMIT as u32 + 1;
        stream.0.write_all(&length.to_le_bytes()).await.unwrap();
        connection.closed().await;
    });
    assert!(matches!(
        host.wait(SOON).unwrap(),
        Arrival::Refused(Error::Gone(Reason::Broken))
    ));
    stranger.join().unwrap();
}

/// A guest names its saves as the host does. The name can be one that leaves
/// it with a contract that nobody can read.
#[test]
fn a_host_that_names_no_save_leaves_the_guest_a_difference() {
    let terms = |start: &str| {
        let text = agreed(2).to_text().replace("start boot", start);
        Contract::parse(&text).unwrap()
    };
    let hostile = terms("start boot save  x");
    let (_host, invite) = host(hostile);
    let guest = Guest::join(&invite, SOON).unwrap();
    let named = guest.offer().contract().save().map(String::from);
    let digest = [0xab; 32];
    let start = pinch64_host::script::Start::Boot {
        expansion_pak: false,
        console: Default::default(),
        eeprom_mode: pinch64_core::EepromMode::Timed,
        save: named,
        clock: None,
        pak: None,
        ports: Default::default(),
    };
    let ours = Contract::new(&pinch64_host::session::ContractParts {
        core: &digest,
        host: &digest,
        render: pinch64_host::movie::Render::Off,
        renderer: None,
        timing: &pinch64_core::Engine::Exact.timing_profile(),
        native_rsp: false,
        cartridge: pinch64_host::movie::Cartridge {
            save: None,
            television: pinch64_core::Television::Ntsc,
            clock: false,
        },
        program: &"cd".repeat(32),
        patches: &[],
        cheats: &[],
        start: &start,
        connected: [true, true, false, false],
        timeline: Timeline::Delay(2),
    });
    assert!(Contract::parse(&ours.to_text()).is_err());
    let Error::Differs(differences) = refusal(guest.accept(&ours)) else {
        panic!("another reason");
    };
    assert_eq!(differences.len(), 1, "{differences:?}");
}

#[test]
fn a_second_guest_hears_that_the_host_is_busy() {
    let (_host, invite) = host(agreed(2));
    let _first = Guest::join(&invite, SOON).unwrap();
    assert_eq!(refusal(Guest::join(&invite, SOON)), Error::Busy);
}

/// Whichever of them the host takes first.
#[test]
fn of_two_guests_at_once_one_hears_that_the_host_is_busy() {
    let (mut host, invite) = host(agreed(2));
    let guests = [(); 2].map(|()| {
        let invite = invite.clone();
        std::thread::spawn(move || Guest::join(&invite, SOON)?.accept(&agreed(2)))
    });
    let _ours = joined(&mut host);
    let rooms = guests.map(|guest| guest.join().unwrap());
    assert_eq!(rooms.iter().filter(|room| room.is_ok()).count(), 1);
    for error in rooms.into_iter().filter_map(Result::err) {
        assert_eq!(error, Error::Busy);
    }
}

/// A host that makes its offer and then says nothing more.
fn mute_host() -> (Invite, std::thread::JoinHandle<()>) {
    let (config, pin) = tls::server().unwrap();
    let (sender, at) = std::sync::mpsc::channel();
    let mute = alone(async move || {
        let endpoint = quinn::Endpoint::server(config, (Ipv4Addr::LOCALHOST, 0).into()).unwrap();
        sender.send(endpoint.local_addr().unwrap()).unwrap();
        let connection = endpoint.accept().await.unwrap().await.unwrap();
        let (mut send, _receive) = connection.accept_bi().await.unwrap();
        let text = agreed(2).to_text();
        let length = (text.len() as u32 + 5).to_le_bytes();
        send.write_all(&length).await.unwrap();
        send.write_all(&[1, 0, 1, 255, 255]).await.unwrap();
        send.write_all(text.as_bytes()).await.unwrap();
        connection.closed().await;
    });
    let invite = Invite {
        addresses: vec![at.recv().unwrap()],
        pin,
        secret: [0; 16],
    };
    (invite, mute)
}

#[test]
fn a_guest_does_not_wait_for_a_mute_host() {
    let (invite, mute) = mute_host();
    let guest = Guest::join(&invite, SOON).unwrap();
    let begun = Instant::now();
    assert_eq!(refusal(guest.accept(&agreed(2))), Error::TooLate);
    assert!(begun.elapsed() < SOON);
    mute.join().unwrap();
}

#[test]
fn a_guest_can_give_up_on_a_mute_host() {
    let (invite, mute) = mute_host();
    let guest = Guest::join(&invite, SOON).unwrap();
    // It gives up once the host already had its answer.
    let looks = std::cell::Cell::new(0);
    let stop = || {
        looks.set(looks.get() + 1);
        looks.get() > 3
    };
    assert!(
        guest
            .accept_unless(&agreed(2), |_| false, || {}, stop)
            .unwrap()
            .is_none()
    );
    assert_eq!(looks.get(), 4);
    mute.join().unwrap();
}

/// Anyone who connects sees the host's certificate, so showing it is not
/// enough.
#[test]
fn a_host_without_the_certificates_key_is_refused() {
    #[derive(Debug)]
    struct Stolen(std::sync::Arc<rustls::sign::CertifiedKey>);
    impl rustls::server::ResolvesServerCert for Stolen {
        fn resolve(
            &self,
            _: rustls::server::ClientHello<'_>,
        ) -> Option<std::sync::Arc<rustls::sign::CertifiedKey>> {
            Some(self.0.clone())
        }
    }
    let made = || rcgen::generate_simple_self_signed(vec![String::from("pinch64-room")]).unwrap();
    let certificate = made().cert.der().clone();
    let other_key = rustls::pki_types::PrivatePkcs8KeyDer::from(made().signing_key.serialize_der());
    let key = tls::provider()
        .key_provider
        .load_private_key(other_key.into())
        .unwrap();
    let pin = tls::pin_of(&certificate);
    let stolen = rustls::sign::CertifiedKey::new(vec![certificate], key);
    let mut config = rustls::ServerConfig::builder_with_provider(tls::provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(std::sync::Arc::new(Stolen(stolen.into())));
    config.alpn_protocols = vec![tls::ALPN.to_vec()];
    let config = quinn::crypto::rustls::QuicServerConfig::try_from(config).unwrap();
    let config = quinn::ServerConfig::with_crypto(std::sync::Arc::new(config));
    let (sender, at) = std::sync::mpsc::channel();
    let thief = alone(async move || {
        let endpoint = quinn::Endpoint::server(config, (Ipv4Addr::LOCALHOST, 0).into()).unwrap();
        sender.send(endpoint.local_addr().unwrap()).unwrap();
        endpoint.accept().await.unwrap().await.is_err()
    });
    let invite = Invite {
        addresses: vec![at.recv().unwrap()],
        pin,
        secret: [0; 16],
    };
    assert_eq!(refusal(Guest::join(&invite, SOON)), Error::OtherHost);
    assert!(thief.join().unwrap());
}

#[test]
fn a_host_that_closed_or_never_was_does_not_answer() {
    let (host, invite) = host(agreed(2));
    drop(host);
    let begun = Instant::now();
    // Longer than one attempt lasts.
    let wait = Duration::from_millis(6500);
    assert_eq!(refusal(Guest::join(&invite, wait)), Error::NoAnswer);
    let waited = begun.elapsed();
    assert!((wait..wait * 2).contains(&waited), "{waited:?}");
}

#[test]
fn a_taken_port_is_reported() {
    let taken = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let offer = Offer::new(agreed(2), &[GUEST]).unwrap();
    let port = taken.local_addr().unwrap().port();
    let error = refusal(Host::open(&[HERE], port, offer, Door::Invited));
    assert_eq!(error, Error::Port(port));
}

#[test]
fn an_offer_needs_two_players_and_a_delay_a_room_can_run() {
    let refused = |ports, timeline, guests: &[[bool; 4]]| {
        let Err(Error::Terms(why)) = Offer::new(contract("cd", ports, timeline), guests) else {
            panic!("{ports} {timeline} {guests:?}");
        };
        why
    };
    assert!(refused("1 2", "predict", &[GUEST]).contains("delay"));
    assert!(refused("1 2", "delay 16", &[GUEST]).contains("delay"));
    assert!(refused("1 2", "delay x", &[GUEST]).contains("delay"));
    assert!(refused("2 1", "delay 2", &[GUEST]).contains("not readable"));
    assert!(refused("1", "delay 2", &[GUEST]).contains("no controller"));
    assert!(refused("1 2", "delay 2", &[[false; 4]]).contains("a guest has no port"));
    assert!(refused("2", "delay 2", &[GUEST]).contains("the host has no port"));
    assert!(
        Offer::new(
            contract("cd", "1 2 3 4", "delay 15"),
            &[[false, true, true, true]]
        )
        .is_ok()
    );
    let ports = |ports: [u8; 4]| ports.map(|port| port == 1);
    let [second, third, fourth] = [[0, 1, 0, 0], [0, 0, 1, 0], [0, 0, 0, 1]].map(ports);
    let four = |guests: &[[bool; 4]]| refused("1 2 3 4", "delay 2", guests);
    assert!(four(&[]).contains("no guest"));
    assert!(four(&[second, second]).contains("the same port"));
    assert!(four(&[second, [false; 4]]).contains("a guest has no port"));
    let first = ports([1, 0, 0, 0]);
    assert!(four(&[first, second, third, fourth]).contains("the host has no port"));
    let offer = Offer::new(contract("cd", "1 2 3 4", "delay 2"), &[fourth, third]).unwrap();
    assert_eq!((offer.guests(), offer.ports()), (2, ports([1, 1, 0, 0])));
    assert_eq!(offer.to(1).ports(), fourth);
    assert_eq!(offer.to(2).ports(), third);
}

#[test]
fn a_host_opens_with_the_longest_terms_that_a_guest_reads() {
    let longest = link::MESSAGE_LIMIT - link::proposal(&offer().with_delay(MAX_DELAY)).len();
    let open = |delay, more: usize| {
        let patches = format!("patches none{}", "0".repeat(more));
        let text = agreed(delay).to_text().replace("patches none", &patches);
        let contract = Contract::parse(&text).unwrap();
        let offer = Offer::new(contract.clone(), &[GUEST]).unwrap();
        Host::open(&[HERE], 0, offer, Door::Invited).map(|host| (host, contract))
    };
    let (mut host, contract) = open(MAX_DELAY, longest).unwrap();
    let invite = host.invite();
    let guest = std::thread::spawn(move || {
        let guest = Guest::join(&invite, SOON).unwrap();
        guest.accept(&contract).unwrap()
    });
    let _ours = joined(&mut host);
    guest.join().unwrap();
    // The link could make this delay longer.
    for delay in [2, MAX_DELAY] {
        assert!(matches!(open(delay, longest + 1), Err(Error::Terms(_))));
    }
}

const SAVE: &[u8] = &[7; 0x2_0000];

static PAK: [u8; 0x8000] = [9; 0x8000];

/// Both, either or none, in bits 0 and 1.
pub fn saves(which: usize) -> Saves {
    Saves {
        cartridge: (which & 1 != 0).then(|| SAVE.into()),
        pak: (which & 2 != 0).then(|| Box::new(PAK)),
    }
}

pub fn naming(saves: &Saves) -> Contract {
    let mut start = String::from("start boot");
    if let Some(save) = &saves.cartridge {
        start += &format!(" save {}", pinch64_host::sha256_hex(save));
    }
    if let Some(pak) = &saves.pak {
        start += &format!(" pak {}", pinch64_host::sha256_hex(&pak[..]));
    }
    Contract::parse(&agreed(2).to_text().replace("start boot", &start)).unwrap()
}

fn saved() -> Contract {
    naming(&saves(3))
}

#[test]
fn a_guest_gets_exactly_what_the_contract_names() {
    let offer = |named: usize| Offer::new(naming(&saves(named)), &[GUEST]).unwrap();
    for named in 0..4 {
        for given in 0..4 {
            let offered = offer(named).with_saves(saves(given));
            assert_eq!(offered.is_ok(), named == given, "{named} {given}");
        }
        let offered = offer(named).with_saves(saves(named)).unwrap();
        let mut host = Host::open(&[HERE], 0, offered, Door::Invited).unwrap();
        let guest = Guest::join(&host.invite(), SOON).unwrap();
        let theirs = std::thread::spawn(move || {
            let mut got = None;
            let insert = |saves| {
                got = Some(saves);
                true
            };
            let room = guest.accept_unless(&naming(&saves(named)), insert, || {}, || false);
            (room.unwrap().unwrap(), got)
        });
        let _ours = joined(&mut host);
        let (_theirs, got) = theirs.join().unwrap();
        assert_eq!(got, (named != 0).then(|| saves(named)));
        // Others than it names break the protocol.
        for other in (0..4).filter(|&other| other != named && other != 0) {
            let mut offered = offer(named);
            offered.saves = Some(saves(other).into());
            let host = Host::open(&[HERE], 0, offered, Door::Invited).unwrap();
            let guest = Guest::join(&host.invite(), SOON).unwrap();
            let error = refusal(guest.accept(&naming(&saves(named))));
            assert_eq!(error, Error::Gone(Reason::Broken), "{named} {other}");
        }
    }
}

#[test]
fn the_room_opens_once_the_guest_has_loaded_the_saves() {
    let offer = |contract| Offer::new(contract, &[GUEST]).unwrap();
    let mut other = saves(3);
    other.pak.as_mut().unwrap()[0] = 0;
    let refused = offer(saved()).with_saves(other.clone());
    assert!(matches!(refused, Err(Error::Terms(_))));
    let given = || offer(saved()).with_saves(saves(3)).unwrap();
    // The host's measured delay keeps it.
    let mut host = Host::open(&[HERE], 0, given().fitting(), Door::Invited).unwrap();
    let invite = host.invite();
    let guest = Guest::join(&invite, SOON).unwrap();
    assert_eq!(refusal(guest.accept(&agreed(2))), {
        let Arrival::Refused(Error::Differs(differences)) = host.wait(SOON).unwrap() else {
            panic!("not refused");
        };
        assert_eq!(differences.len(), 1);
        Error::Differs(agreed(2).differences(&saved()))
    });
    let guest = Guest::join(&invite, SOON).unwrap();
    let contract = guest.offer().contract().clone();
    let (loads, loading) = std::sync::mpsc::channel();
    let (go, gone_on) = std::sync::mpsc::channel();
    let theirs = std::thread::spawn(move || {
        let insert = |saves: Saves| {
            loads.send(saves).unwrap();
            gone_on.recv().unwrap()
        };
        guest
            .accept_unless(&contract, insert, || {}, || false)
            .unwrap()
    });
    assert_eq!(loading.recv_timeout(SOON).unwrap(), saves(3));
    // The host does not start before the guest can.
    let early = host.wait(Duration::from_millis(300)).unwrap();
    assert!(matches!(early, Arrival::Nobody));
    go.send(true).unwrap();
    let _ours = joined(&mut host);
    assert!(theirs.join().unwrap().is_some());

    // One that can't load it leaves, and the host waits on.
    let mut host = Host::open(&[HERE], 0, given(), Door::Invited).unwrap();
    let guest = Guest::join(&host.invite(), SOON).unwrap();
    let left = guest.accept_unless(&saved(), |_| false, || {}, || false);
    assert!(left.unwrap().is_none());
    let refused = host.wait(SOON).unwrap();
    assert!(matches!(
        refused,
        Arrival::Refused(Error::Gone(Reason::Left))
    ));
    let guest = Guest::join(&host.invite(), SOON).unwrap();
    let theirs = std::thread::spawn(|| guest.accept_unless(&saved(), |_| true, || {}, || false));
    let _ours = joined(&mut host);
    assert!(theirs.join().unwrap().unwrap().is_some());

    // Other bytes than it names break the protocol.
    let mut wrong = given();
    wrong.saves = Some(other.into());
    let host = Host::open(&[HERE], 0, wrong, Door::Invited).unwrap();
    let guest = Guest::join(&host.invite(), SOON).unwrap();
    let error = refusal(guest.accept(&saved()));
    assert_eq!(error, Error::Gone(Reason::Broken));
}

/// As told apart by a guest that does not close the connection itself.
#[test]
fn a_guest_that_differs_gets_no_byte_of_the_saves() {
    let offer = Offer::new(saved(), &[GUEST]).unwrap();
    let offer = offer.with_saves(saves(3)).unwrap();
    let host = Host::open(&[HERE], 0, offer, Door::Invited).unwrap();
    let invite = host.invite();
    let differs = alone(async move || {
        let (_connection, mut stream) = meddle(invite.addresses[0]).await;
        say(&mut stream, &invite.secret).await;
        let proposal = hear(&mut stream).await.unwrap();
        assert_eq!(proposal[5..], *saved().to_text().as_bytes());
        say(&mut stream, agreed(2).to_text().as_bytes()).await;
        assert!(stream.1.read(&mut [0]).await.is_err());
    });
    differs.join().unwrap();
}

/// A player that follows the setup but speaks out of turn in the room.
#[test]
fn a_datagram_no_player_sends_ends_the_link() {
    let (mut host, invite) = host(agreed(2));
    let (config, _) = tls::client(Some(invite.pin)).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let intruder = std::thread::spawn(move || {
        runtime.block_on(async move {
            let endpoint = quinn::Endpoint::client((Ipv4Addr::LOCALHOST, 0).into()).unwrap();
            let connection = endpoint
                .connect_with(config, invite.addresses[0], "pinch64-room")
                .unwrap()
                .await
                .unwrap();
            let (mut send, mut receive) = connection.open_bi().await.unwrap();
            let text = agreed(2).to_text();
            for message in [&invite.secret[..], text.as_bytes()] {
                let length = (message.len() as u32).to_le_bytes();
                send.write_all(&length).await.unwrap();
                send.write_all(message).await.unwrap();
            }
            // The offer, then the guest's place, then the opening.
            let mut answers = vec![0; 4 + 5 + text.len() + 4 + 1 + 4 + 2];
            receive.read_exact(&mut answers).await.unwrap();
            // A head and one byte more.
            connection.send_datagram(vec![0; 17].into()).unwrap();
            connection.closed().await
        })
    });
    let mut ours = joined(&mut host);
    let quinn::ConnectionError::ApplicationClosed(close) = intruder.join().unwrap() else {
        panic!("not closed by the host");
    };
    assert_eq!(&close.reason[..], b"a datagram that ends within an entry");
    // The host plays on alone.
    for request in 0..5 {
        let mut ports = expected(request, 2);
        ports[1] = Some(ControllerState::default());
        assert_eq!(step(&mut ours, request), ports);
    }
    assert_eq!(ours.departed(), Some(Reason::Broken));
}

/// The way between a guest and its host, which a test can cut.
pub struct Cable {
    front: SocketAddr,
    /// Nothing passes.
    cut: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// What the host says takes 50 ms.
    slow: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// What the host says gets lost.
    deaf: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Cable {
    /// Whoever sends last from outside gets the answers.
    fn new(inside: SocketAddr) -> Self {
        let relay = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let front = relay.local_addr().unwrap();
        let switch = || std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (cut, slow, deaf) = (switch(), switch(), switch());
        let (is_cut, is_slow, is_deaf) = (cut.clone(), slow.clone(), deaf.clone());
        // It ends with the test's process.
        std::thread::spawn(move || {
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
                let on = |switch: &std::sync::atomic::AtomicBool| {
                    switch.load(std::sync::atomic::Ordering::Relaxed)
                };
                if from == inside && on(&is_slow) && !on(&is_deaf) {
                    std::thread::sleep(Duration::from_millis(50));
                }
                let to = if from == inside {
                    outside.filter(|_| !on(&is_deaf))
                } else {
                    Some(inside)
                };
                if let Some(to) = to.filter(|_| !on(&is_cut)) {
                    let _ = relay.send_to(&bytes[..length], to);
                }
            }
        });
        Self {
            front,
            cut,
            slow,
            deaf,
        }
    }

    pub fn cut(&self, cut: bool) {
        self.cut.store(cut, std::sync::atomic::Ordering::Relaxed);
    }
}

/// An open room over a cable, the host's side first.
pub fn cabled() -> (Cable, Room, Room) {
    let (mut host, mut invite) = host(agreed(2));
    let cable = Cable::new(invite.addresses[0]);
    invite.addresses[0] = cable.front;
    let guest = Guest::join(&invite, SOON).unwrap();
    let theirs = guest.accept(&agreed(2)).unwrap();
    let ours = joined(&mut host);
    (cable, ours, theirs)
}

/// Run request `request` in both rooms.
fn both(ours: &mut Room, theirs: &mut Room, request: u32) {
    ours.submit(std::array::from_fn(|port| pad(port, request)));
    assert_eq!(step(theirs, request), expected(request, 2));
    assert_eq!(ours.take(SOON), Some(expected(request, 2)));
}

pub fn until_away(room: &Room, away: bool) -> Duration {
    let begun = Instant::now();
    while room.away() != away {
        assert!(begun.elapsed() < SOON, "still {}", !away);
        std::thread::sleep(Duration::from_millis(5));
    }
    begun.elapsed()
}

/// The network fails for longer than a connection lasts, twice. What the
/// players did just before is not lost.
#[test]
fn a_cut_link_comes_back_and_the_game_goes_on_where_it_stood() {
    let (cable, mut ours, mut theirs) = cabled();
    let mut request = 0;
    for _ in 0..2 {
        for _ in 0..4 {
            both(&mut ours, &mut theirs, request);
            request += 1;
        }
        cable.cut(true);
        // What the last entries said may still be on its way.
        let mut taken = [0; 2];
        for (room, taken) in [&mut ours, &mut theirs].into_iter().zip(&mut taken) {
            loop {
                room.submit(std::array::from_fn(|port| pad(port, request + *taken)));
                match room.take(Duration::from_millis(50)) {
                    Some(ports) => assert_eq!(ports, expected(request + *taken, 2)),
                    None => break,
                }
                *taken += 1;
            }
            assert!(*taken <= 2, "{taken}");
        }
        for room in [&ours, &theirs] {
            let waited = until_away(room, true);
            assert!(waited < Duration::from_secs(7), "{waited:?}");
            assert_eq!(room.departed(), None);
        }
        assert_eq!(ours.take(Duration::ZERO), None);
        assert_eq!(theirs.take(Duration::ZERO), None);
        // Longer than one try to come back takes.
        std::thread::sleep(Duration::from_secs(3));
        assert!(ours.away() && theirs.away());
        cable.cut(false);
        for room in [&ours, &theirs] {
            let waited = until_away(room, false);
            assert!(waited < Duration::from_secs(4), "{waited:?}");
        }
        for (room, taken) in [&mut ours, &mut theirs].into_iter().zip(taken) {
            assert_eq!(room.take(SOON), Some(expected(request + taken, 2)));
        }
        // Both run the same requests from here on.
        let next = request + taken.into_iter().max().unwrap() + 1;
        for (room, taken) in [&mut ours, &mut theirs].into_iter().zip(taken) {
            for late in request + taken + 1..next {
                assert_eq!(step(room, late), expected(late, 2));
            }
        }
        request = next;
    }
    both(&mut ours, &mut theirs, request);
    assert_eq!((ours.departed(), theirs.departed()), (None, None));
}

/// The host lets its guest back in, but the guest does not hear it. The host
/// must not take that for a guest who left.
#[test]
fn a_guest_who_does_not_hear_the_answer_comes_back_again() {
    let set = |switch: &std::sync::atomic::AtomicBool, on| {
        switch.store(on, std::sync::atomic::Ordering::Relaxed);
    };
    let (cable, mut ours, mut theirs) = cabled();
    both(&mut ours, &mut theirs, 0);
    cable.cut(true);
    until_away(&ours, true);
    until_away(&theirs, true);
    set(&cable.slow, true);
    cable.cut(false);
    until_away(&ours, false);
    set(&cable.deaf, true);
    // Sooner than from silence.
    let waited = until_away(&ours, true);
    assert!(waited < Duration::from_secs(4), "{waited:?}");
    assert!(theirs.away());
    set(&cable.slow, false);
    set(&cable.deaf, false);
    until_away(&ours, false);
    until_away(&theirs, false);
    for request in 1..5 {
        both(&mut ours, &mut theirs, request);
    }
}

/// What a player can know of a wait: how far away the other one is, whether
/// it has all it needs, and how busy its computer is.
#[test]
fn both_players_know_how_the_other_one_is_doing() {
    let (cable, mut ours, mut theirs) = cabled();
    assert_eq!((ours.their_load(), theirs.their_load()), (None, None));
    assert_eq!((ours.their_margin(), theirs.their_margin()), (None, None));
    ours.set_load(40);
    theirs.set_load(130);
    ours.set_margin(Some(-30));
    for request in 0..4 {
        both(&mut ours, &mut theirs, request);
    }
    assert_eq!(
        (ours.their_load(), theirs.their_load()),
        (Some(130), Some(40))
    );
    assert_eq!(
        (ours.their_margin(), theirs.their_margin()),
        (None, Some(-30))
    );
    let near = ours.take_round_trip().unwrap();
    assert!(near < Duration::from_millis(50), "{near:?}");
    let settles = |room: &Room, flushed: bool| {
        let begun = Instant::now();
        while room.flushed() != flushed {
            assert!(begun.elapsed() < SOON, "still {}", !flushed);
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    // The other player gets everything and does nothing.
    let pads = std::array::from_fn(|port| pad(port, 4));
    settles(&ours, true);
    ours.submit(pads);
    settles(&ours, true);
    // Nothing gets there.
    theirs.submit(pads);
    ours.take(SOON).unwrap();
    theirs.take(SOON).unwrap();
    settles(&ours, true);
    cable.cut(true);
    ours.submit(pads);
    std::thread::sleep(Duration::from_millis(300));
    assert!(!ours.flushed() && !ours.away());
}

/// The margin is that of the entry which the taken request needs.
#[test]
fn a_player_knows_how_early_the_controllers_were_there() {
    let (_cable, mut ours, mut theirs) = cabled();
    ours.submit(Default::default());
    ours.take(SOON).unwrap();
    assert_eq!(ours.margin(), None, "the first requests need none");
    assert_eq!(step(&mut theirs, 0), expected(0, 2));
    for request in 1..4 {
        both(&mut ours, &mut theirs, request);
    }
    // Requests 4 and 5 need what the other player gave at 2 and 3. It hears
    // that both are here before the time runs.
    let begun = Instant::now();
    while !theirs.flushed() {
        assert!(begun.elapsed() < SOON);
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(60));
    for _ in 4..6 {
        ours.submit(Default::default());
        ours.take(SOON).unwrap();
        let early = ours.margin().unwrap();
        assert!((60.0..1e4).contains(&early), "{early}");
    }
    ours.submit(Default::default());
    assert_eq!(ours.take(Duration::from_millis(60)), None);
    theirs.submit(Default::default());
    ours.take(SOON).unwrap();
    assert!(ours.margin().unwrap() <= -60.);
}

/// Either player can go on alone. The other one's program can have ended
/// without a word.
#[test]
fn a_player_goes_on_without_one_whose_link_is_cut_only_when_told() {
    let (cable, mut ours, mut theirs) = cabled();
    for request in 0..4 {
        both(&mut ours, &mut theirs, request);
    }
    // Nothing to go on from.
    ours.go_on();
    both(&mut ours, &mut theirs, 4);
    cable.cut(true);
    until_away(&ours, true);
    until_away(&theirs, true);
    ours.go_on();
    let mut request = 5;
    while ours.rests_from().is_none() {
        let ports = step(&mut ours, request);
        request += 1;
        assert!(request < 100, "never at rest");
        if ours.rests_from().is_some() {
            assert_eq!(ports[1], Some(ControllerState::default()));
        }
    }
    assert_eq!(ours.departed(), Some(Reason::Lost));
    assert!(!ours.away());
    // The other one hears it as soon as it is back.
    assert_eq!(theirs.departed(), None);
    cable.cut(false);
    let begun = Instant::now();
    while theirs.departed().is_none() {
        assert!(begun.elapsed() < SOON, "still waits");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(theirs.departed(), Some(Reason::Left));
    assert!(!theirs.away());
}

/// The host says that it went on alone each time its guest comes.
#[test]
fn a_guest_who_does_not_hear_that_the_room_is_over_asks_again() {
    let set = |switch: &std::sync::atomic::AtomicBool, on| {
        switch.store(on, std::sync::atomic::Ordering::Relaxed);
    };
    let (cable, mut ours, mut theirs) = cabled();
    both(&mut ours, &mut theirs, 0);
    cable.cut(true);
    until_away(&ours, true);
    until_away(&theirs, true);
    ours.go_on();
    until_away(&ours, false);
    set(&cable.slow, true);
    cable.cut(false);
    // Time for a try, whose handshake takes 0.1 seconds, and none for more
    // than some of them to be heard.
    std::thread::sleep(Duration::from_millis(350));
    set(&cable.deaf, true);
    std::thread::sleep(Duration::from_secs(3));
    set(&cable.slow, false);
    set(&cable.deaf, false);
    let begun = Instant::now();
    while theirs.departed().is_none() {
        assert!(begun.elapsed() < SOON, "still waits");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(theirs.departed(), Some(Reason::Left));
}

/// Neither the invitation nor a guess brings a stranger into a room that
/// waits for its guest.
#[test]
fn only_the_guest_itself_comes_back() {
    let (mut host, mut invite) = host(agreed(2));
    let inside = invite.addresses[0];
    let secret = invite.secret;
    let cable = Cable::new(inside);
    invite.addresses[0] = cable.front;
    let guest = Guest::join(&invite, SOON).unwrap();
    let mut theirs = guest.accept(&agreed(2)).unwrap();
    let mut ours = joined(&mut host);
    both(&mut ours, &mut theirs, 0);
    cable.cut(true);
    until_away(&ours, true);
    for shown in [secret.to_vec(), vec![0; 32], vec![]] {
        let stranger = alone(async move || {
            let (connection, mut stream) = meddle(inside).await;
            say(&mut stream, &shown).await;
            assert!(hear(&mut stream).await.is_none());
            let closed = connection.closed().await;
            let quinn::ConnectionError::ApplicationClosed(closed) = closed else {
                panic!("{closed}");
            };
            assert_eq!(closed.error_code, 2u32.into());
        });
        stranger.join().unwrap();
    }
    assert!(ours.away());
    cable.cut(false);
    until_away(&ours, false);
    until_away(&theirs, false);
    both(&mut ours, &mut theirs, 1);
}

/// Carry every datagram between a guest and `inside` `late` later, until the
/// result is dropped.
fn slow_way(inside: SocketAddr, late: Duration) -> (SocketAddr, impl Drop) {
    struct Way(std::sync::Arc<std::sync::atomic::AtomicBool>);
    impl Drop for Way {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
    let front = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = front.local_addr().unwrap();
    front.set_nonblocking(true).unwrap();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stops = stop.clone();
    std::thread::spawn(move || {
        let mut outside = None;
        let mut held = std::collections::VecDeque::<(Instant, SocketAddr, Vec<u8>)>::new();
        let mut bytes = [0; 2048];
        while !stops.load(std::sync::atomic::Ordering::Relaxed) {
            if let Ok((length, from)) = front.recv_from(&mut bytes) {
                let to = if from == inside {
                    outside.expect("the guest spoke first")
                } else {
                    outside = Some(from);
                    inside
                };
                held.push_back((Instant::now() + late, to, bytes[..length].to_vec()));
            } else {
                std::thread::sleep(Duration::from_millis(1));
            }
            while let Some((_, to, bytes)) = held.pop_front_if(|(due, ..)| *due <= Instant::now()) {
                // One side can be gone.
                let _ = front.send_to(&bytes, to);
            }
        }
    });
    (address, Way(stop))
}

#[test]
fn a_host_fits_the_delay_to_the_way() {
    // Requests that a round trip takes: none, 3.6 and 30.
    for (late, least, most) in [(0, 2, 6), (30, 5, 10), (250, MAX_DELAY, MAX_DELAY)] {
        let offer = Offer::new(agreed(2), &[GUEST]).unwrap().fitting();
        let mut host = Host::open(&[HERE], 0, offer, Door::Invited).unwrap();
        let mut invite = host.invite();
        let (address, _way) = slow_way(invite.addresses[0], Duration::from_millis(late));
        invite.addresses[0] = address;
        let guest = std::thread::spawn(move || {
            // The slowest measurement takes longer than this. It is the
            // time to get the host's attention.
            let guest = Guest::join(&invite, Duration::from_secs(4)).unwrap();
            let delay = guest.offer().delay();
            assert_eq!(guest.offer().contract(), &agreed(delay));
            guest.accept(&agreed(delay)).unwrap()
        });
        let mut ours = joined(&mut host);
        let mut theirs = guest.join().unwrap();
        let delay = ours.delay();
        assert_eq!(theirs.delay(), delay);
        assert!((least..=most).contains(&delay), "{late} ms: {delay}");
        for request in 0..delay + 3 {
            ours.submit(std::array::from_fn(|port| pad(port, request)));
            assert_eq!(step(&mut theirs, request), expected(request, delay));
            assert_eq!(ours.take(SOON), Some(expected(request, delay)));
        }
    }
}

/// Guests with the invitation who do not answer the measurement as every
/// guest does.
#[test]
fn a_guest_who_spoils_the_measurement_is_refused_and_the_host_waits_on() {
    let offer = Offer::new(agreed(2), &[GUEST]).unwrap().fitting();
    let mut host = Host::open(&[HERE], 0, offer, Door::Invited).unwrap();
    let invite = host.invite();
    let (at, secret) = (invite.addresses[0], invite.secret);
    for (spoils, reason) in [
        ("another answer", Reason::Broken),
        ("no more answers", Reason::Broken),
        ("leaves", Reason::Left),
    ] {
        let spoiler = alone(async move || {
            let (connection, mut stream) = meddle(at).await;
            say(&mut stream, &secret).await;
            assert_eq!(hear(&mut stream).await.unwrap(), b"");
            say(&mut stream, b"").await;
            assert_eq!(hear(&mut stream).await.unwrap(), b"");
            match spoils {
                "another answer" => say(&mut stream, b"?").await,
                "no more answers" => stream.0.finish().unwrap(),
                _ => connection.close(0u32.into(), b""),
            }
            connection.closed().await;
            // What it said last has to leave its computer.
            tokio::time::sleep(Duration::from_millis(100)).await;
        });
        let refused = loop {
            match host.wait(SOON).unwrap() {
                Arrival::Refused(error) => break error,
                Arrival::Nobody => panic!("{spoils}: not refused"),
                _ => {}
            }
        };
        assert_eq!(refused, Error::Gone(reason), "{spoils}");
        spoiler.join().unwrap();
    }
    let guest = std::thread::spawn(move || {
        let guest = Guest::join(&invite, SOON).unwrap();
        let delay = guest.offer().delay();
        guest.accept(&agreed(delay)).unwrap()
    });
    let _ours = joined(&mut host);
    guest.join().unwrap();
}

/// The host's player gives up while the way to the guest is measured.
#[test]
fn a_guest_hears_that_the_host_left_during_the_measurement() {
    let offer = Offer::new(agreed(2), &[GUEST]).unwrap().fitting();
    let host = Host::open(&[HERE], 0, offer, Door::Invited).unwrap();
    let mut invite = host.invite();
    // Ten round trips take five seconds, and the first ends after about one.
    let (address, _way) = slow_way(invite.addresses[0], Duration::from_millis(250));
    invite.addresses[0] = address;
    let guest = std::thread::spawn(move || Guest::join(&invite, SOON).err());
    std::thread::sleep(Duration::from_secs(3));
    drop(host);
    assert_eq!(guest.join().unwrap(), Some(Error::Gone(Reason::Left)));
}

/// Something that takes datagrams and never answers.
fn mute() -> (UdpSocket, SocketAddr) {
    let mute = UdpSocket::bind((HERE, 0)).unwrap();
    let at = mute.local_addr().unwrap();
    (mute, at)
}

#[test]
fn a_guest_comes_to_whichever_address_works() {
    let (_mute, silent) = mute();
    let (_other, other) = host(agreed(2));
    let other = other.addresses[0];
    // Not even one to send to.
    let nowhere = SocketAddr::from((HERE, 0));
    for before in [
        vec![silent],
        vec![other],
        vec![nowhere; 7],
        vec![silent, other, nowhere, silent, other, silent, silent],
    ] {
        let (mut host, mut invite) = host(agreed(2));
        let begun = Instant::now();
        invite.addresses.splice(..0, before.iter().copied());
        let guest = Guest::join(&invite, SOON).unwrap();
        // The slowest gives each address its turn. One that can't be used
        // takes none.
        let most = if before.contains(&silent) { 3000 } else { 1000 };
        let took = begun.elapsed();
        assert!(took < Duration::from_millis(most), "{before:?}: {took:?}");
        let _theirs = guest.accept(&agreed(2)).unwrap();
        joined(&mut host);
    }
}

#[test]
fn a_guest_hears_why_no_address_works() {
    let (_mute, silent) = mute();
    let (_other, other) = host(agreed(2));
    let (_host, mut invite) = host(agreed(2));
    let nowhere = SocketAddr::from((HERE, 0));
    let mut refused = |addresses: &[SocketAddr], wait| {
        invite.addresses = addresses.to_vec();
        let begun = Instant::now();
        (refusal(Guest::join(&invite, wait)), begun.elapsed())
    };
    // A spent invitation says so soon, whatever the others do.
    let other = other.addresses[0];
    let (error, took) = refused(&[silent, other, silent], SOON);
    assert_eq!(error, Error::OtherHost);
    assert!(took < SOON / 2, "{took:?}");
    let (error, took) = refused(&[other, other], SOON);
    assert_eq!(error, Error::OtherHost);
    assert!(took < SOON / 5, "{took:?}");
    // An address that can't be used says less than one without an answer.
    let wait = Duration::from_secs(1);
    let (error, took) = refused(&[nowhere, silent], wait);
    assert_eq!(error, Error::NoAnswer);
    assert!((wait..wait * 4).contains(&took), "{took:?}");
    for addresses in [&[nowhere][..], &[nowhere, nowhere]] {
        let (error, _) = refused(addresses, wait);
        assert!(matches!(error, Error::Setup(_)), "{error:?}");
    }
}

#[test]
fn a_guest_comes_in_by_the_address_that_a_router_sends_on() {
    // Holds a port for the host, as a player chooses one for the router.
    let held = UdpSocket::bind((HERE, 0)).unwrap();
    let port = held.local_addr().unwrap().port();
    drop(held);
    let mut host = Host::open(&[HERE], port, offer(), Door::Invited).unwrap();
    let inside = host.invite().addresses[0];
    assert_eq!(inside.port(), port);
    let outside = detour(inside);
    assert_ne!(outside.port(), port);
    host.advertise(outside);
    let mut invite = host.invite();
    assert_eq!(invite.addresses, [inside, outside]);
    // The first one leads nowhere from another network.
    invite.addresses[0] = (Ipv4Addr::LOCALHOST, 9).into();
    let guest = Guest::join(&invite, SOON).unwrap();
    let mut theirs = guest.accept(&agreed(2)).unwrap();
    let mut ours = joined(&mut host);
    for room in [&mut ours, &mut theirs] {
        room.submit([pad(0, 1); 4]);
    }
    for room in [&mut ours, &mut theirs] {
        assert!(room.take(SOON).is_some());
    }

    // It is one of eight at most, and named once.
    let every: Vec<_> = (1..=8).map(|last| Ipv4Addr::new(127, 0, 0, last)).collect();
    let every: Vec<_> = every.into_iter().map(IpAddr::from).collect();
    let mut host = Host::open(&every, 0, offer(), Door::Invited).unwrap();
    let own = host.invite().addresses;
    host.advertise(outside);
    let named = host.invite().addresses;
    assert_eq!((named.len(), named[0], named[1]), (8, own[0], outside));
    assert_eq!(named[2..], own[1..7]);
    host.advertise(own[7]);
    assert_eq!(host.invite().addresses, own);
}

/// A router's port that sends datagrams on to `inside`, and the answers back.
fn detour(inside: SocketAddr) -> SocketAddr {
    let outer = UdpSocket::bind((HERE, 0)).unwrap();
    let inner = UdpSocket::bind((HERE, 0)).unwrap();
    let outside = outer.local_addr().unwrap();
    let guest = std::sync::Arc::new(std::sync::Mutex::new(None));
    let (outer_back, inner_in, to) = (
        outer.try_clone().unwrap(),
        inner.try_clone().unwrap(),
        guest.clone(),
    );
    std::thread::spawn(move || {
        let mut bytes = [0; 2048];
        while let Ok((length, from)) = outer.recv_from(&mut bytes) {
            *to.lock().unwrap() = Some(from);
            let _ = inner.send_to(&bytes[..length], inside);
        }
    });
    std::thread::spawn(move || {
        let mut bytes = [0; 2048];
        while let Ok(length) = inner_in.recv(&mut bytes) {
            if let Some(guest) = *guest.lock().unwrap() {
                let _ = outer_back.send_to(&bytes[..length], guest);
            }
        }
    });
    outside
}

#[test]
fn a_host_is_there_at_every_address_it_names() {
    for named in [vec![], vec![HERE; 9], vec![Ipv4Addr::UNSPECIFIED.into()]] {
        let error = refusal(Host::open(&named, 0, offer(), Door::Invited));
        assert!(matches!(error, Error::Setup(_)), "{error:?}");
    }
    let mut every = vec![vec![HERE], vec![HERE, HERE]];
    let v6 = IpAddr::from(Ipv6Addr::LOCALHOST);
    if UdpSocket::bind((v6, 0)).is_ok() {
        every.extend([vec![v6], vec![v6, HERE]]);
    } else {
        assert!(!cfg!(target_os = "linux") || std::env::var_os("CI").is_none());
        eprintln!("skipped: no IPv6");
    }
    for named in every {
        for at in 0..named.len() {
            let mut host = Host::open(&named, 0, offer(), Door::Nearby).unwrap();
            let mut invite = host.invite();
            let ips: Vec<_> = invite.addresses.iter().map(SocketAddr::ip).collect();
            assert_eq!(ips, named);
            let at = invite.addresses[at];
            invite.addresses = vec![at];
            // Those of the local IPv4 network can also knock.
            let theirs = if at.is_ipv4() {
                let guest = knocks(at, || false);
                let code = knock(&mut host);
                host.let_in(code);
                let ours = joined(&mut host);
                (guest.join().unwrap().1.unwrap().unwrap(), ours)
            } else {
                let guest = knocks(at, || false);
                assert_eq!(refusal(guest.join().unwrap().1), Error::NotInvited);
                let guest = Guest::join(&invite, SOON).unwrap();
                (guest.accept(&agreed(2)).unwrap(), joined(&mut host))
            };
            drop(theirs);
        }
    }
}

/// The host's port can be open to the internet.
#[test]
fn a_player_from_elsewhere_can_not_knock() {
    /// The port of the only guest that is near.
    static LOCAL: AtomicU16 = AtomicU16::new(0);
    NEAR.set(|at| at.port() == LOCAL.load(Ordering::Relaxed));
    let (mut host, invite) = host_behind(agreed(2), Door::Nearby);
    let at = invite.addresses[0];
    let stranger = knocks(at, || false).join().unwrap();
    assert_eq!((stranger.0, refusal(stranger.1)), (None, Error::NotInvited));
    // One that says it has moved to a local address stays a stranger.
    let local = UdpSocket::bind((HERE, 0)).unwrap();
    LOCAL.store(local.local_addr().unwrap().port(), Ordering::Relaxed);
    let mover = alone(async move || {
        let endpoint = quinn::Endpoint::client((HERE, 0).into()).unwrap();
        let (config, _) = tls::client(None).unwrap();
        let connecting = endpoint.connect_with(config, at, "pinch64-room");
        let connection = connecting.unwrap().await.unwrap();
        let mut stream = connection.open_bi().await.unwrap();
        endpoint.rebind(local).unwrap();
        say(&mut stream, &[]).await;
        hear(&mut stream).await
    });
    assert_eq!(mover.join().unwrap(), None);
    assert!(matches!(
        host.wait(Duration::from_millis(100)).unwrap(),
        Arrival::Nobody
    ));
    // The invitation is good from anywhere.
    let guest = Guest::join(&invite, SOON).unwrap();
    let _theirs = guest.accept(&agreed(2)).unwrap();
    joined(&mut host);
}

/// A guest that gives up while it still looks for its host.
#[test]
fn a_guest_can_stop_before_any_address_answers() {
    let (_mute, silent) = mute();
    let (_host, mut invite) = host(agreed(2));
    invite.addresses = vec![silent; 3];
    let begun = Instant::now();
    let stop = || begun.elapsed() > Duration::from_millis(600);
    assert!(Guest::join_unless(&invite, SOON, stop).unwrap().is_none());
    assert!(begun.elapsed() < Duration::from_secs(3));
}

/// An open room with this many guests, who play a port each, and their cables.
/// The host comes first.
fn party(guests: usize, delay: u32) -> (Vec<Cable>, Vec<Room>) {
    let ports = &"1 2 3 4"[..guests * 2 + 1];
    let contract = contract("cd", ports, &format!("delay {delay}"));
    let of = |guest: usize| std::array::from_fn(|port| port == guest);
    let seats: Vec<_> = (1..=guests).map(of).collect();
    let offer = Offer::new(contract.clone(), &seats).unwrap();
    let mut host = Host::open(&[HERE], 0, offer, Door::Invited).unwrap();
    let mut cables = Vec::new();
    let mut coming = Vec::new();
    for guest in 1..=guests {
        let mut invite = host.invite();
        let cable = Cable::new(invite.addresses[0]);
        invite.addresses[0] = cable.front;
        cables.push(cable);
        let contract = contract.clone();
        let joins = Guest::join(&invite, SOON).unwrap();
        assert_eq!(joins.offer().guests(), guests);
        assert_eq!(joins.offer().ports(), of(guest));
        coming.push(std::thread::spawn(move || joins.accept(&contract).unwrap()));
        if guest < guests {
            assert!(matches!(host.wait(SOON).unwrap(), Arrival::Seated(there) if there == guest));
        }
    }
    let mut rooms = vec![joined(&mut host)];
    rooms.extend(coming.into_iter().map(|room| room.join().unwrap()));
    (cables, rooms)
}

/// What everybody runs request `request` with, once the ports in `rests` do so
/// from the entry given there.
fn shared(
    ports: usize,
    request: u32,
    delay: u32,
    rests: &[(usize, u32)],
) -> [Option<ControllerState>; 4] {
    std::array::from_fn(|port| {
        let rested = |entry| rests.iter().any(|&(at, from)| at == port && entry >= from);
        (port < ports).then(|| match request.checked_sub(delay) {
            Some(entry) if !rested(entry) => pad(port, entry),
            _ => ControllerState::default(),
        })
    })
}

#[test]
fn up_to_four_players_run_the_same_controllers_over_a_bad_link() {
    for guests in 1..=MAX_GUESTS {
        for (delay, loses) in [
            (0, (|_| false) as fn(u64) -> bool),
            (1, |number| number % 3 != 0),
            (4, |number| number % 2 == 0),
        ] {
            LOSES.set(loses);
            let (_cables, rooms) = party(guests, delay);
            let players = rooms.into_iter().map(|mut room| {
                std::thread::spawn(move || {
                    for request in 0..200 {
                        let ports = shared(guests + 1, request, delay, &[]);
                        assert_eq!(step(&mut room, request), ports);
                    }
                    assert_eq!((room.rests_from(), room.parted()), (None, None));
                    room.leave();
                })
            });
            for player in players.collect::<Vec<_>>() {
                player.join().unwrap();
            }
        }
    }
}

fn news(room: &Room, is: impl Fn(&Room) -> bool) {
    let begun = Instant::now();
    while !is(room) {
        assert!(begun.elapsed() < SOON, "never heard");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Run a request in all of these rooms.
fn all(rooms: &mut [Room], request: u32, ports: [Option<ControllerState>; 4]) {
    for room in rooms.iter_mut() {
        room.submit(std::array::from_fn(|port| pad(port, request)));
    }
    for (at, room) in rooms.iter_mut().enumerate() {
        assert_eq!(
            room.take(SOON),
            Some(ports),
            "player {at}, request {request}"
        );
    }
}

#[test]
fn the_others_play_on_alike_when_a_guest_leaves() {
    let (_cables, mut rooms) = party(3, 2);
    for request in 0..5 {
        all(&mut rooms, request, shared(4, request, 2, &[]));
    }
    // It has given entries 0 to 4.
    rooms.remove(2).leave();
    for request in 5..12 {
        all(&mut rooms, request, shared(4, request, 2, &[(2, 5)]));
    }
    let gone = [false, false, true, false];
    for room in &rooms {
        news(room, |room| room.gone_ports() == gone);
        assert_eq!(room.departed(), None);
        assert_eq!(room.away_ports(), [false; 4]);
    }
    assert_eq!(rooms[0].rests_from(), Some(7));
    rooms.remove(1).leave();
    let rests = [(1, 12), (2, 5)];
    for request in 12..18 {
        all(&mut rooms, request, shared(4, request, 2, &rests));
    }
    // Without its host the last guest is alone.
    let mut last = rooms.pop().unwrap();
    rooms.pop().unwrap().leave();
    news(&last, |room| room.departed() == Some(Reason::Left));
    assert_eq!(last.gone_ports(), [true, true, true, false]);
    for request in 18..24 {
        step(&mut last, request);
    }
    let alone = step(&mut last, 24);
    assert_eq!(
        alone,
        [0, 1, 2, 3].map(|port| match port {
            3 => Some(pad(3, 22)),
            _ => Some(ControllerState::default()),
        })
    );
}

/// The link of one guest is cut. Everybody waits for it, and hears of it, and
/// the game goes on alike when it is back or the host goes on without it.
#[test]
fn everybody_waits_for_a_guest_whose_link_is_cut() {
    let (cables, mut rooms) = party(3, 2);
    all(&mut rooms, 0, shared(4, 0, 2, &[]));
    let third = [false, false, true, false];
    let cut = |rooms: &[Room]| {
        cables[1].cut(true);
        for at in [0, 1, 3] {
            news(&rooms[at], |room| room.away_ports() == third);
        }
        news(&rooms[2], Room::away);
        assert_eq!(rooms[2].away_ports(), [true, true, false, true]);
        assert!(rooms[0].away() && !rooms[1].away() && !rooms[3].away());
    };
    cut(&rooms);
    // A guest can't go on without another one.
    rooms[1].go_on();
    cables[1].cut(false);
    for room in &rooms {
        news(room, |room| room.away_ports() == [false; 4]);
    }
    for request in 1..5 {
        all(&mut rooms, request, shared(4, request, 2, &[]));
    }
    rooms[2].settle();
    cut(&rooms);
    rooms[0].go_on();
    let mut lost = rooms.remove(2);
    for request in 5..12 {
        all(&mut rooms, request, shared(4, request, 2, &[(2, 5)]));
    }
    for room in &rooms {
        news(room, |room| room.gone_ports() == third);
        assert_eq!((room.away_ports(), room.departed()), ([false; 4], None));
    }
    cables[1].cut(false);
    news(&lost, |room| room.departed() == Some(Reason::Left));
    lost.submit(Default::default());
    lost.take(SOON).unwrap();
}

/// Two guests' links are there, but nothing comes from their machines. Everybody
/// waits until they go on or the host does without them, and hears nothing
/// before it asks.
#[test]
fn a_host_goes_on_without_silent_guests_only_when_told() {
    let (_cables, mut rooms) = party(3, 2);
    let none = [false; 4];
    let last_two = [false, false, true, true];
    let controllers = |request| std::array::from_fn(|port| pad(port, request));
    // The other two take what they can, and then wait for request `stops`.
    let wait = |rooms: &mut [Room], stops: u32| {
        for request in stops - 2..stops {
            all(&mut rooms[..2], request, shared(4, request, 2, &[]));
        }
        let begun = Instant::now();
        for room in &mut rooms[..2] {
            room.submit(controllers(stops));
        }
        assert_eq!(rooms[0].take(Duration::from_secs(3)), None);
        assert_eq!(rooms[0].silent_ports(), none);
        // It comes too early.
        rooms[0].go_on();
        news(&rooms[0], |room| room.silent_ports() == last_two);
        let waited = begun.elapsed();
        assert!(waited >= Duration::from_secs(5), "{waited:?}");
        assert!(waited < Duration::from_secs(8), "{waited:?}");
        for room in rooms {
            assert_eq!((room.away_ports(), room.departed()), (none, None));
        }
    };
    for request in 0..5 {
        all(&mut rooms, request, shared(4, request, 2, &[]));
    }
    wait(&mut rooms, 7);
    // A guest can't tell who it waits for, or go on without them.
    assert_eq!(rooms[1].silent_ports(), none);
    rooms[1].go_on();
    // One of them answers, and then the other one.
    for request in 5..8 {
        rooms[2].submit(controllers(request));
        if request < 7 {
            assert_eq!(rooms[2].take(SOON), Some(shared(4, request, 2, &[])));
        }
    }
    let last = [false, false, false, true];
    news(&rooms[0], |room| room.silent_ports() == last);
    for request in 5..7 {
        assert_eq!(step(&mut rooms[3], request), shared(4, request, 2, &[]));
    }
    rooms[3].submit(controllers(7));
    for room in &mut rooms {
        assert_eq!(room.take(SOON), Some(shared(4, 7, 2, &[])));
        assert_eq!(room.silent_ports(), none);
    }
    wait(&mut rooms, 10);
    rooms[0].go_on();
    assert_eq!(rooms[0].silent_ports(), none);
    let rests = [(2, 8), (3, 8)];
    let mut silent = rooms.split_off(2);
    for room in &mut rooms {
        assert_eq!(room.take(SOON), Some(shared(4, 10, 2, &rests)));
    }
    for request in 11..16 {
        all(&mut rooms, request, shared(4, request, 2, &rests));
    }
    for room in &rooms {
        news(room, |room| room.gone_ports() == last_two);
        assert_eq!((room.away_ports(), room.departed()), (none, None));
    }
    // They hear it, and can play on alone.
    for room in &mut silent {
        news(room, |room| room.departed() == Some(Reason::Left));
        for request in 8..20 {
            step(room, request);
        }
    }
}

/// The time counts from when the host itself began to wait, and again from when
/// the link came back.
#[test]
fn a_host_does_not_call_a_guest_silent_that_had_no_time_to_answer() {
    let (cable, mut ours, mut theirs) = cabled();
    for request in 0..3 {
        both(&mut ours, &mut theirs, request);
    }
    // The host stands still, as in a pause.
    std::thread::sleep(Duration::from_millis(5200));
    assert_eq!(ours.silent_ports(), [false; 4]);
    for request in 3..6 {
        ours.submit(std::array::from_fn(|port| pad(port, request)));
        let taken = ours.take(Duration::from_millis(300));
        assert_eq!(taken.is_some(), request < 5);
    }
    assert_eq!(ours.silent_ports(), [false; 4]);
    cable.cut(true);
    until_away(&ours, true);
    until_away(&theirs, true);
    assert_eq!(ours.silent_ports(), [false; 4]);
    let back = Instant::now();
    cable.cut(false);
    until_away(&ours, false);
    assert_eq!(ours.silent_ports(), [false; 4]);
    news(&ours, |room| room.silent_ports() == GUEST);
    let waited = back.elapsed();
    assert!(waited >= Duration::from_secs(5), "{waited:?}");
    // Its link is cut just as the host goes on without it.
    cable.cut(true);
    ours.go_on();
    assert!(ours.take(SOON).is_some());
    assert_eq!(ours.departed(), Some(Reason::Lost));
    assert_eq!((ours.away(), theirs.departed()), (false, None));
    cable.cut(false);
    news(&theirs, |room| room.departed() == Some(Reason::Left));
}

#[test]
fn everybody_pauses_restarts_and_parts_at_the_same_request() {
    let (_cables, mut rooms) = party(3, 1);
    // A guest asks, and another one goes on.
    rooms[2].ask_pause(true);
    rooms[3].ask_restart();
    all(&mut rooms, 0, shared(4, 0, 1, &[]));
    all(&mut rooms, 1, shared(4, 1, 1, &[]));
    for (at, room) in rooms.iter().enumerate() {
        let asked = |by| if at == by { Asked::Here } else { Asked::There };
        assert_eq!(room.paused(), Some(asked(2)));
        assert_eq!(room.restarting(), Some(asked(3)));
    }
    std::thread::sleep(Duration::from_millis(100));
    assert!(rooms.iter().all(|room| room.paused().is_some()));
    rooms[1].submit(std::array::from_fn(|port| pad(port, 2)));
    news(&rooms[0], |room| room.paused().is_none());
    rooms[0].submit(std::array::from_fn(|port| pad(port, 2)));
    for room in &mut rooms[2..] {
        news(room, |room| room.paused().is_none());
        room.submit(std::array::from_fn(|port| pad(port, 2)));
    }
    for room in &mut rooms {
        assert_eq!(room.take(SOON), Some(shared(4, 2, 1, &[])));
        assert_eq!(room.pauses(), 1);
    }
    // One of the guests' machines does something else before entry 4.
    let machine = pinch64_core::Machine::new(pinch64_core::VirtualAddress(0));
    for (at, room) in rooms.iter_mut().enumerate() {
        room.ran(
            &machine.observe_cpu(),
            &[AudioBatch {
                clock_hz: 1,
                clocks_per_sample: 1,
                samples: vec![[i16::from(at == 3); 2]],
                incomplete: false,
            }],
        );
    }
    all(&mut rooms, 3, shared(4, 3, 1, &[]));
    assert!(rooms.iter().all(|room| room.parted().is_none()));
    all(&mut rooms, 4, shared(4, 4, 1, &[]));
    for room in &rooms {
        assert_eq!((room.parted(), room.agreed()), (Some(3), 2));
    }
}

/// Guests who come at once all get a place, one who goes leaves it to the
/// next, and one more than there are places is turned away.
#[test]
fn a_host_fills_every_place() {
    let contract = contract("cd", "1 2 3", "delay 2");
    let of = |guest: usize| std::array::from_fn(|port| port == guest);
    let offer = Offer::new(contract.clone(), &[of(1), of(2)]).unwrap();
    let mut host = Host::open(&[HERE], 0, offer.fitting(), Door::Invited).unwrap();
    let invite = host.invite();
    let first = Guest::join(&invite, SOON).unwrap();
    let terms = first.offer().contract().clone();
    let (sits, sat) = std::sync::mpsc::channel();
    let leaves = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop = leaves.clone();
    let gone = std::thread::spawn(move || {
        let seated = || sits.send(()).unwrap();
        let stop = || stop.load(Ordering::Relaxed);
        first
            .accept_unless(&terms, |_| false, seated, stop)
            .unwrap()
    });
    assert!(matches!(host.wait(SOON).unwrap(), Arrival::Seated(1)));
    sat.recv_timeout(SOON).unwrap();
    // A guest who waits for the others does so for longer than the host may
    // take to answer.
    std::thread::sleep(Duration::from_secs(6));
    leaves.store(true, Ordering::Relaxed);
    assert!(gone.join().unwrap().is_none());
    assert!(matches!(host.wait(SOON).unwrap(), Arrival::Seated(0)));

    let guests = [(); 2].map(|()| {
        let invite = invite.clone();
        std::thread::spawn(move || {
            let guest = Guest::join(&invite, SOON).unwrap();
            let terms = guest.offer().contract().clone();
            let ports = guest.offer().ports();
            (ports, guest.accept(&terms).unwrap())
        })
    });
    assert!(matches!(host.wait(SOON).unwrap(), Arrival::Seated(1)));
    let ours = joined(&mut host);
    let guests = guests.map(|guest| guest.join().unwrap());
    assert_ne!(guests[0].0, guests[1].0);
    for (_, room) in &guests {
        assert_eq!(room.delay(), ours.delay());
    }
    assert!(Guest::join(&invite, Duration::from_secs(1)).is_err());
}

/// The delay fits the longest link, also for those with a short one.
#[test]
fn a_room_has_the_delay_of_its_farthest_guest() {
    let contract = contract("cd", "1 2 3", "delay 2");
    let of = |guest: usize| std::array::from_fn(|port| port == guest);
    let offer = Offer::new(contract, &[of(1), of(2)]).unwrap();
    let mut host = Host::open(&[HERE], 0, offer.fitting(), Door::Invited).unwrap();
    let near = host.invite();
    let mut far = near.clone();
    let (address, _way) = slow_way(far.addresses[0], Duration::from_millis(30));
    far.addresses[0] = address;
    let guests = [near, far].map(|invite| {
        std::thread::spawn(move || {
            let guest = Guest::join(&invite, SOON).unwrap();
            let terms = guest.offer().contract().clone();
            (guest.offer().delay(), guest.accept(&terms).unwrap())
        })
    });
    assert!(matches!(host.wait(SOON).unwrap(), Arrival::Seated(1)));
    let ours = joined(&mut host);
    let [(short, near), (long, far)] = guests.map(|guest| guest.join().unwrap());
    assert!(short < long, "{short} {long}");
    assert_eq!([ours, near, far].map(|room| room.delay()), [long; 3]);
}
