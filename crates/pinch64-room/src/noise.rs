// SPDX-License-Identifier: GPL-3.0-or-later

//! Whatever another computer sends, a room must not panic, stand still for
//! longer than it says, or keep more than it is owed. These checks change
//! valid messages at random, and print the seed before each round.

use std::net::Ipv4Addr;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::oneshot;

use super::*;

/// SplitMix64.
pub struct Noise(u64);

impl Noise {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// One of the numbers in the range, which is not empty.
    pub fn within(&mut self, range: Range<usize>) -> usize {
        range.start + (self.next() % range.len() as u64) as usize
    }

    pub fn one_in(&mut self, times: usize) -> bool {
        self.within(0..times) == 0
    }

    /// Change the message in one way.
    pub fn change(&mut self, message: &mut Vec<u8>) {
        let at = self.within(0..message.len() + 1);
        match self.within(0..7) {
            0 => message.truncate(at),
            1 => {
                let more = self.within(1..80);
                message.extend((0..more).map(|_| self.next() as u8));
            }
            2 if at < message.len() => message[at] ^= 1 << self.within(0..8),
            3 if at < message.len() => message[at] = self.next() as u8,
            // A number at the edge of what it can be, or a little beside what
            // it was.
            4 | 5 => {
                let words = message.as_chunks_mut::<4>().0;
                if !words.is_empty() {
                    let at = self.within(0..words.len());
                    let was = u32::from_le_bytes(words[at]);
                    let near = self.next() as u32 % 40;
                    let edges = [
                        was.wrapping_add(near),
                        was.wrapping_sub(near),
                        0,
                        u32::MAX,
                        1 << 31,
                    ];
                    words[at] = edges[self.within(0..edges.len())].to_le_bytes();
                }
            }
            // A part of it comes twice.
            _ => {
                let end = self.within(at..message.len() + 1);
                message.splice(end..end, message[at..end].to_vec());
            }
        }
    }
}

/// What each side of the setup sends, as the length and bytes of each message.
fn framed(messages: &[&[u8]]) -> Vec<Vec<u8>> {
    let length = |message: &[u8]| (message.len() as u32).to_le_bytes();
    messages
        .iter()
        .map(|message| [&length(message), *message].concat())
        .collect()
}

/// Change what one side sends, somewhere: a message, their order or their
/// number.
fn spoil(noise: &mut Noise, messages: &mut Vec<Vec<u8>>) {
    let before = messages.clone();
    while *messages == before {
        let at = noise.within(0..messages.len());
        match noise.within(0..6) {
            0 => messages.swap(0, at),
            1 => messages.truncate(at),
            2 => messages.insert(at, before[noise.within(0..before.len())].clone()),
            _ => noise.change(&mut messages[at]),
        }
    }
}

/// A second player's side of a stream: send all of it, then end it.
async fn pour(stream: &mut quinn::SendStream, messages: Vec<Vec<u8>>) {
    for message in messages {
        // The other side can have hung up.
        let _ = stream.write_all(&message).await;
    }
    let _ = stream.finish();
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

const SEEDS: u64 = 60;
/// Far less than any time a room waits for a player to decide.
const BOUND: Duration = Duration::from_secs(20);

/// A host takes a guest who plays by the rules, whoever came before.
#[test]
fn a_host_outlasts_guests_who_send_noise() {
    let saves = tests::saves(3);
    let contract = tests::naming(&saves);
    let text = contract.to_text();
    for seed in 0..SEEDS {
        eprintln!("seed {seed}");
        let begun = Instant::now();
        let mut noise = Noise::new(seed);
        let offer = Offer::new(contract.clone(), &[tests::GUEST]).unwrap();
        let offer = offer.with_saves(saves.clone()).unwrap();
        let ips = [Ipv4Addr::LOCALHOST.into()];
        let mut host = Host::open(&ips, 0, offer, Door::Nearby).unwrap();
        let invite = host.invite();
        let invited = framed(&[&invite.secret, text.as_bytes(), b""]);
        let knocks = framed(&[b"", &[7; 16], text.as_bytes(), b""]);
        let mut messages = if noise.one_in(3) { knocks } else { invited };
        spoil(&mut noise, &mut messages);
        let at = invite.addresses[0];
        let runtime = runtime();
        let noisy = std::thread::spawn(move || {
            runtime.block_on(async {
                let (connection, mut stream) = tests::meddle(at).await;
                pour(&mut stream.0, messages).await;
                // It hears the host out, for a while.
                let mut heard = vec![0; 4096];
                let hears = async { while let Ok(Some(_)) = stream.1.read(&mut heard).await {} };
                let _ = tokio::time::timeout(Duration::from_millis(100), hears).await;
                connection.close(0u32.into(), b"");
                connection.closed().await;
            });
        });
        // The noise can hold all that a guest has to say.
        let mut opened = false;
        while !noisy.is_finished() {
            match host.wait(Duration::from_millis(10)).unwrap() {
                Arrival::Knock(code) => host.let_in(code),
                Arrival::Joined(_) => {
                    opened = true;
                    break;
                }
                _ => {}
            }
        }
        noisy.join().unwrap();
        if !opened {
            // The host can still be busy with the noise, which can even open
            // the room late.
            let over = std::sync::Arc::new(AtomicBool::new(false));
            let (stop, ours) = (over.clone(), contract.clone());
            let guest = std::thread::spawn(move || {
                let stopped = || stop.load(Ordering::Relaxed);
                while !stopped() {
                    let joined = Guest::join_unless(&invite, Duration::from_secs(5), stopped);
                    let room = joined.and_then(|guest| match guest {
                        Some(guest) => guest.accept_unless(&ours, |_| true, || {}, stopped),
                        None => Ok(None),
                    });
                    match room {
                        Ok(_) => return,
                        Err(error) => eprintln!("again: {error}"),
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            });
            while !matches!(
                host.wait(Duration::from_millis(100)).unwrap(),
                Arrival::Joined(_)
            ) {
                assert!(begun.elapsed() < BOUND, "seed {seed}: nobody gets in");
            }
            over.store(true, Ordering::Relaxed);
            guest.join().unwrap();
        }
        assert!(begun.elapsed() < BOUND, "seed {seed}");
    }
}

/// A guest gives up on a host that sends noise, or gets a room with the terms
/// that it agreed to.
#[test]
fn a_guest_gives_up_on_hosts_that_send_noise() {
    let saves = tests::saves(3);
    let contract = tests::naming(&saves);
    let offer = Offer::new(contract.clone(), &[tests::GUEST]).unwrap();
    let proposal = link::proposal(&offer.to(1));
    let given = link::given(&saves);
    let runtime = runtime();
    let (sender, at) = std::sync::mpsc::channel();
    let (config, pin) = tls::server().unwrap();
    let (over, ends) = oneshot::channel::<()>();
    let noisy = std::thread::spawn(move || {
        runtime.block_on(async {
            let endpoint = quinn::Endpoint::server(config, (Ipv4Addr::LOCALHOST, 0).into());
            let endpoint = endpoint.unwrap();
            sender.send(endpoint.local_addr().unwrap()).unwrap();
            let comes = async {
                for seed in 0..SEEDS {
                    let mut noise = Noise::new(seed);
                    let mut messages = framed(&[b"", &proposal, &given, &[2], &[0, 2]]);
                    spoil(&mut noise, &mut messages);
                    let connection = endpoint.accept().await.unwrap().await.unwrap();
                    let mut stream = connection.accept_bi().await.unwrap();
                    pour(&mut stream.0, messages).await;
                    connection.closed().await;
                }
            };
            tokio::select! {
                () = comes => {}
                _ = ends => {}
            }
        });
    });
    let invite = Invite {
        addresses: vec![at.recv().unwrap()],
        pin,
        secret: [0; 16],
    };
    let mut offered = 0;
    for seed in 0..SEEDS {
        eprintln!("seed {seed}");
        let begun = Instant::now();
        // Anything but that its thread is gone.
        let refused = |error| match error {
            Error::Setup(why) => panic!("seed {seed}: {why}"),
            error => eprintln!("{error}"),
        };
        let guest = Guest::join(&invite, BOUND).map_err(refused);
        if let Ok(guest) = guest {
            offered += 1;
            let mut inserted = false;
            let insert = |given| {
                assert!(given == saves, "seed {seed}: other saves than named");
                inserted = true;
                true
            };
            let terms = guest.offer().clone();
            let room = guest.accept_unless(&contract, insert, || {}, || false);
            if let Ok(room) = room.map_err(refused) {
                assert_eq!(terms.contract(), &contract, "seed {seed}");
                let delay = room.unwrap().delay();
                assert!((2..=MAX_DELAY).contains(&delay), "seed {seed}: {delay}");
                assert!(inserted, "seed {seed}");
            }
        }
        assert!(begun.elapsed() < BOUND, "seed {seed}");
    }
    assert!(
        offered > SEEDS / 4,
        "too little gets past the offer: {offered}"
    );
    let _ = over.send(());
    noisy.join().unwrap();
}
