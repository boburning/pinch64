// SPDX-License-Identifier: GPL-3.0-or-later

//! Carry a Pinch64 delay session between two to four processes over QUIC
//! and compare every field's machine state with a plain run of the same
//! confirmed script.
//!
//! - `keygen DIR` writes a self-signed certificate and key for one peer and
//!   prints its pin, the SHA-256 of the certificate.
//! - `peer` runs one peer. It accepts links from some peers and connects to
//!   others; each side of a link pins the room's other certificates, so a
//!   peer with another key cannot join in either direction. Over one
//!   reliable stream per link the connecting peer sends its session
//!   contract and ports, and the accepting peer answers, once every link it
//!   accepts has said hello, with the ports it will send and a link epoch,
//!   or refuses. Then each peer sends entries as QUIC datagrams on each
//!   link, resending every entry the other has not acknowledged, and runs
//!   request `r` with every port's entry `r - DELAY`. A relaying peer sends
//!   each link every port but the other peer's own, so guests need only
//!   their link to it.
//! - `room` runs the plain session itself, starts the peers as child
//!   processes on loopback, host-routed or directly linked, and compares
//!   their field digests with it.
//!
//! See README.md for the options and results.

mod wire;

use std::collections::{BTreeMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pinch64_core::ControllerState;
use pinch64_host::script::Script;
use pinch64_host::session::Contract;
use pinch64_host::{CartridgeField, CartridgeSession};
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{DigitallySignedStruct, DistinguishedName, SignatureScheme};
use sha2::{Digest, Sha256};
use wire::{Pad, Received, Section, Store};

const ALPN: &[u8] = b"pinch64-quic-trial/1";
/// The largest setup message either peer reads.
const SETUP_LIMIT: usize = 64 * 1024;
/// The largest answer that carries a host's state.
const STATE_LIMIT: usize = 64 * 1024 * 1024;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("keygen") => keygen(&args[1..]),
        Some("peer") => peer(&args[1..]),
        Some("room") => room(&args[1..]),
        _ => Err(String::from(
            "usage: pinch64-quic-trial keygen DIR | peer ... | room ... (see README.md)",
        )),
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(2)
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn pin_of(certificate: &[u8]) -> [u8; 32] {
    Sha256::digest(certificate).into()
}

/// The pin of the certificate the other side of a link presented.
fn identity(connection: &quinn::Connection) -> Option<[u8; 32]> {
    let certificates = connection
        .peer_identity()?
        .downcast::<Vec<CertificateDer<'static>>>()
        .ok()?;
    certificates.first().map(|certificate| pin_of(certificate))
}

/// Why a linked peer's ports do not match the seat its key holds.
fn seat_problem(
    pins: &[([u8; 32], Vec<usize>)],
    pin: Option<[u8; 32]>,
    ports: &[usize],
) -> Option<String> {
    let seat = pin.and_then(|pin| pins.iter().find(|(held, _)| *held == pin));
    match seat {
        None => Some("the peer's key holds no seat".into()),
        Some((_, seat)) if seat != ports => Some(format!(
            "the peer's key holds ports {}, not {}",
            port_list(seat),
            port_list(ports)
        )),
        Some(_) => None,
    }
}

/// Why an invitation's seats cannot be one room: each key once, and every
/// seat, this peer's own included, on ports of its own.
fn invitation_problem(own: &[usize], pins: &[([u8; 32], Vec<usize>)]) -> Option<String> {
    for (index, (pin, seat)) in pins.iter().enumerate() {
        if pins[..index].iter().any(|(other, _)| other == pin) {
            return Some(format!("--peer-pin: {} twice", hex(pin)));
        }
        if overlap(own, seat) {
            return Some(format!(
                "--peer-pin: seat {} overlaps this peer's --ports",
                port_list(seat)
            ));
        }
        if pins[..index].iter().any(|(_, other)| overlap(other, seat)) {
            return Some(format!(
                "--peer-pin: seat {} overlaps another seat",
                port_list(seat)
            ));
        }
    }
    None
}

fn parse_pin(text: &str) -> Result<[u8; 32], String> {
    if text.len() != 64 {
        return Err("--peer-pin: not 64 hexadecimal digits".into());
    }
    unhex(text).ok_or_else(|| "--peer-pin: not hexadecimal".into())
}

/// `N` bytes from exactly `2 * N` hexadecimal digits.
fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != 2 * N || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let bytes: Vec<u8> = (0..text.len())
        .step_by(2)
        .map(|at| {
            text.get(at..at + 2)
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
        })
        .collect::<Option<_>>()?;
    bytes.try_into().ok()
}

/// Milliseconds since 1970 on this host's clock, for invitation expiry.
fn now_ms() -> u64 {
    now_us() / 1000
}

/// Fill `bytes` from the TLS provider's secure random source.
fn provider_random(bytes: &mut [u8]) -> Result<(), String> {
    // See `setup` on the provider choice.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    provider
        .secure_random
        .fill(bytes)
        .map_err(|_| "no secure random source".to_owned())
}

/// What starts every invitation, with its version.
const INVITE_PREFIX: &str = "pinch64-invite/1/";

/// A host's invitation for one guest seat: where the host listens, its
/// key's pin and seat, the guest's seat, when the invitation expires and a
/// secret. The guest pins the host's key from it and shows the secret
/// only inside the pinned TLS session; the host then binds the guest's
/// key to the seat.
#[derive(Clone, PartialEq)]
struct Invite {
    address: SocketAddr,
    host: [u8; 32],
    host_seat: Vec<usize>,
    seat: Vec<usize>,
    /// Milliseconds since 1970.
    expires_ms: u64,
    secret: [u8; 16],
}

/// Everything but the secret.
impl std::fmt::Debug for Invite {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Invite")
            .field("address", &self.address)
            .field("host", &hex(&self.host))
            .field("host_seat", &self.host_seat)
            .field("seat", &self.seat)
            .field("expires_ms", &self.expires_ms)
            .finish_non_exhaustive()
    }
}

impl Invite {
    fn encode(&self) -> String {
        format!(
            "{INVITE_PREFIX}{}/{}/{}/{}/{}/{}",
            self.address,
            hex(&self.host),
            port_list(&self.host_seat),
            port_list(&self.seat),
            self.expires_ms,
            hex(&self.secret)
        )
    }

    /// Read an invitation. A malformed one is refused without repeating
    /// it, since it holds a secret.
    fn parse(text: &str) -> Result<Self, String> {
        let malformed = || String::from("--invite: not an invitation from a host");
        let fields: Vec<&str> = text
            .strip_prefix(INVITE_PREFIX)
            .ok_or_else(malformed)?
            .split('/')
            .collect();
        let [address, host, host_seat, seat, expires_ms, secret] = fields[..] else {
            return Err(malformed());
        };
        let invite = Self {
            address: address.parse().map_err(|_| malformed())?,
            host: unhex(host).ok_or_else(malformed)?,
            host_seat: parse_ports(host_seat).ok_or_else(malformed)?,
            seat: parse_ports(seat).ok_or_else(malformed)?,
            expires_ms: expires_ms.parse().map_err(|_| malformed())?,
            secret: unhex(secret).ok_or_else(malformed)?,
        };
        if overlap(&invite.host_seat, &invite.seat) {
            return Err(malformed());
        }
        Ok(invite)
    }
}

/// An invitation a host issued, and the key it was bound to on first use.
struct Offer {
    seat: Vec<usize>,
    expires_ms: u64,
    secret: [u8; 16],
    key: Option<[u8; 32]>,
}

/// Whether two secrets are equal, comparing every byte whatever differs.
fn same_secret(ours: &[u8; 16], theirs: &[u8; 16]) -> bool {
    ours.iter()
        .zip(theirs)
        .fold(0u8, |differs, (a, b)| differs | (a ^ b))
        == 0
}

/// Bind a key that holds no seat to the seat of the invitation whose
/// secret it shows, or say why not. A bound invitation takes only its own
/// key again. No reason repeats the secret.
fn redeem(
    offers: &mut [Offer],
    secret: Option<[u8; 16]>,
    key: Option<[u8; 32]>,
    ports: &[usize],
    now_ms: u64,
) -> Result<(), String> {
    let (Some(secret), Some(key)) = (secret, key) else {
        return Err("the peer's key holds no seat, and it shows no invitation".into());
    };
    let Some(offer) = offers
        .iter_mut()
        .find(|offer| same_secret(&offer.secret, &secret))
    else {
        return Err("the peer's invitation matches none this host issued".into());
    };
    if offer.key.is_some_and(|bound| bound != key) {
        return Err("the peer's invitation is already bound to another key".into());
    }
    if offer.key.is_none() && now_ms > offer.expires_ms {
        return Err("the peer's invitation expired".into());
    }
    if offer.seat != ports {
        return Err(format!(
            "the peer's invitation is for ports {}, not {}",
            port_list(&offer.seat),
            port_list(ports)
        ));
    }
    offer.key = Some(key);
    Ok(())
}

/// The secret a guest's hello shows, if any.
fn hello_secret(message: &[u8]) -> Option<[u8; 16]> {
    let first = message.split(|&byte| byte == b'\n').next()?;
    let words: Vec<&[u8]> = first.split(|&byte| byte == b' ').collect();
    let at = words.iter().position(|&word| word == b"invite")?;
    unhex(std::str::from_utf8(words.get(at + 1)?).ok()?)
}

fn keygen(args: &[String]) -> Result<ExitCode, String> {
    let [directory] = args else {
        return Err("usage: keygen DIR".into());
    };
    let directory = Path::new(directory);
    std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    let key = rcgen::generate_simple_self_signed(vec![String::from("pinch64-peer")])
        .map_err(|error| error.to_string())?;
    let certificate = key.cert.der().to_vec();
    std::fs::write(directory.join("cert.der"), &certificate).map_err(|error| error.to_string())?;
    std::fs::write(directory.join("key.der"), key.signing_key.serialize_der())
        .map_err(|error| error.to_string())?;
    println!("{}", hex(&pin_of(&certificate)));
    Ok(ExitCode::SUCCESS)
}

/// Accepts only the pinned certificates: the room's other peers.
/// Signatures are still checked, so a peer must hold a pinned
/// certificate's key.
#[derive(Debug)]
struct Pinned {
    pins: Vec<[u8; 32]>,
    /// Accept any client's certificate: a host with invitations to give
    /// binds a key that shows one after the handshake, and refuses the
    /// others then.
    open: bool,
    provider: Arc<CryptoProvider>,
}

impl Pinned {
    fn check(&self, certificate: &CertificateDer<'_>) -> Result<(), rustls::Error> {
        if self.open || self.pins.contains(&pin_of(certificate)) {
            Ok(())
        } else {
            Err(rustls::Error::General(String::from(
                "the peer's certificate is not a pinned one",
            )))
        }
    }

    fn tls12(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            certificate,
            signature,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn tls13(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            certificate,
            signature,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        self.check(end_entity)
            .map(|()| ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.tls12(message, certificate, signature)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.tls13(message, certificate, signature)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.schemes()
    }
}

impl ClientCertVerifier for Pinned {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        self.check(end_entity)
            .map(|()| ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.tls12(message, certificate, signature)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.tls13(message, certificate, signature)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.schemes()
    }
}

struct PeerOptions {
    /// Where this peer accepts links, if it accepts any.
    listen: Option<SocketAddr>,
    /// How many links this peer accepts.
    accept: usize,
    /// The peers this peer links to, in order.
    connect: Vec<SocketAddr>,
    /// On each accepted link, send every connected port but the other
    /// peer's own: the host of a host-routed room.
    relay: bool,
    keys: PathBuf,
    /// The certificates of the room's other peers, each bound to its
    /// seat: the ports that peer owns.
    pins: Vec<([u8; 32], Vec<usize>)>,
    contract: PathBuf,
    /// This peer's ports, counted from 0.
    ports: Vec<usize>,
    delay: u32,
    fields: u32,
    /// Percent of outgoing input datagrams dropped, chosen by sequence.
    drop: u32,
    /// Hold every other input datagram back until after the next one.
    reorder: bool,
    /// After each input datagram, send one the other peer must reject:
    /// another epoch, a wrong length or entries past the session's end.
    noise: bool,
    /// Requests per second, counted from the end of setup; 0 runs as fast
    /// as the entries arrive.
    pace: u32,
    /// Seeds this peer's choice of dropped datagrams.
    seed: u64,
    /// Longest wait for setup or a link; an entry may wait twice as long,
    /// so that a lost guest is found before its entries are given up.
    timeout: Duration,
    /// Leave the room before this request, once the links hold this
    /// peer's entries.
    leave_at: Option<u32>,
    /// Stop answering before this request, as a lost peer would.
    vanish_at: Option<u32>,
    /// Ask for the room to pause before this request, for `pause_ms`.
    pause_at: Option<u32>,
    pause_ms: u32,
    /// How long a host keeps a dropped guest's seat for it to rejoin, and
    /// how long that guest tries; 0 for none. Every peer of a room gets
    /// the same value, since an entry may wait that much longer.
    rejoin: Duration,
    /// Drop the link before this request, as a lost network path would,
    /// and link again after `drop_ms`.
    drop_at: Option<u32>,
    drop_ms: u32,
    /// Drop the link before this request and exit, as a guest that
    /// restarts would; the room driver then starts it again with
    /// `resume`.
    restart_at: Option<u32>,
    /// Start without state: link to a running room and continue from the
    /// host's confirmed state.
    resume: bool,
    /// On a guest, listen here from setup and offer to take over as the
    /// room's host if the host is lost.
    standby: Option<SocketAddr>,
    /// On a host, send the guest on these ports no entry from this one
    /// on, so that the guests hold different counts when the host is lost.
    withhold: Option<(Vec<usize>, u32)>,
    /// On a host, give an invitation for each of these seats, each valid
    /// for its milliseconds, in place of a pinned guest key.
    issue: Vec<(Vec<usize>, u64)>,
    /// On a guest, the host's invitation: it names the host, its key and
    /// both seats in place of `connect`, `pins` and `ports`.
    invite: Option<Invite>,
    /// Send every datagram this many microseconds late, plus up to
    /// `jitter_us` more.
    latency_us: u64,
    jitter_us: u64,
    /// From this request on, send every datagram this many microseconds
    /// late in place of `latency_us`.
    latency_change: Option<(u32, u64)>,
    /// Let the host choose the delay, from `delay` up to this, from the
    /// links' round-trip times at setup.
    delay_auto: Option<u32>,
    /// On a host, end the room when a guest is gone for good, as before
    /// the owner's choice, in place of going on with that seat's ports at
    /// rest.
    end_on_leave: bool,
    /// On a host that chooses the delay, check the links' round trips
    /// again every this many requests, and change the delay at an agreed
    /// pause if they need another.
    readapt: Option<u32>,
    /// Run up to this many requests ahead of the confirmed ones, with a
    /// remote port's missing entry predicted, and run them again from the
    /// state before the first wrong one once its entry arrives.
    rollback: Option<u32>,
    image: PathBuf,
    script: PathBuf,
}

impl PeerOptions {
    /// How long a datagram this peer sends may be held back.
    fn linger(&self) -> Duration {
        let changed = self.latency_change.map_or(0, |(_, latency)| latency);
        Duration::from_micros(self.latency_us.max(changed) + self.jitter_us)
    }

    /// The delay as a hello states it: the delay, or the range the host
    /// chooses it from.
    fn delay_word(&self) -> String {
        match self.delay_auto {
            Some(most) => format!("{}..{most}", self.delay),
            None => self.delay.to_string(),
        }
    }

    /// How long a peer waits for an entry, or for its links to finish: a
    /// lost peer is found by the idle timeout, and a rejoin or a new host
    /// may take longer.
    /// The longest a peer waits for the room, with `standbys` standby
    /// guests to try in turn, each for twice `--timeout-ms`, after a host
    /// it finds lost by an idle timeout.
    fn longest_wait(&self, standbys: usize) -> Duration {
        self.timeout * (2 + 2 * standbys as u32) + self.rejoin
    }
}

fn value<'a>(args: &mut impl Iterator<Item = &'a String>, name: &str) -> Result<&'a str, String> {
    args.next()
        .map(String::as_str)
        .ok_or_else(|| format!("{name} needs a value"))
}

fn number<T: std::str::FromStr>(text: &str, name: &str) -> Result<T, String> {
    text.parse()
        .map_err(|_| format!("{name}: not a number in range"))
}

fn parse_peer(args: &[String]) -> Result<PeerOptions, String> {
    let mut options = PeerOptions {
        listen: None,
        accept: 0,
        connect: Vec::new(),
        relay: false,
        keys: PathBuf::new(),
        pins: Vec::new(),
        contract: PathBuf::new(),
        ports: Vec::new(),
        delay: 2,
        fields: 0,
        drop: 0,
        reorder: false,
        noise: false,
        pace: 0,
        seed: 0,
        timeout: Duration::from_secs(10),
        leave_at: None,
        vanish_at: None,
        pause_at: None,
        pause_ms: 300,
        rejoin: Duration::ZERO,
        drop_at: None,
        drop_ms: 300,
        restart_at: None,
        resume: false,
        standby: None,
        withhold: None,
        issue: Vec::new(),
        invite: None,
        latency_us: 0,
        jitter_us: 0,
        latency_change: None,
        delay_auto: None,
        readapt: None,
        end_on_leave: false,
        rollback: None,
        image: PathBuf::new(),
        script: PathBuf::new(),
    };
    let mut positional = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let name = arg.as_str();
        match name {
            "--listen" => options.listen = Some(number(value(&mut args, name)?, name)?),
            "--accept" => options.accept = number(value(&mut args, name)?, name)?,
            "--connect" => options.connect.push(number(value(&mut args, name)?, name)?),
            "--relay" => options.relay = true,
            "--keys" => options.keys = value(&mut args, name)?.into(),
            "--peer-pin" => {
                let text = value(&mut args, name)?;
                let (pin, seat) = text
                    .split_once('@')
                    .ok_or("--peer-pin: PIN@PORTS, the pin and that peer's seat")?;
                let seat = parse_ports(seat).ok_or("--peer-pin: a seat of ports 1 to 4")?;
                options.pins.push((parse_pin(pin)?, seat));
            }
            "--contract" => options.contract = value(&mut args, name)?.into(),
            "--ports" => {
                options.ports =
                    parse_ports(value(&mut args, name)?).ok_or("--ports: 1 to 4, each once")?;
            }
            "--delay" => options.delay = number(value(&mut args, name)?, name)?,
            "--fields" => options.fields = number(value(&mut args, name)?, name)?,
            "--drop" => options.drop = number(value(&mut args, name)?, name)?,
            "--reorder" => options.reorder = true,
            "--noise" => options.noise = true,
            "--pace-hz" => options.pace = number(value(&mut args, name)?, name)?,
            "--seed" => options.seed = number(value(&mut args, name)?, name)?,
            "--latency-ms" => {
                options.latency_us = number::<u64>(value(&mut args, name)?, name)?.min(1000) * 1000
            }
            "--jitter-ms" => {
                options.jitter_us = number::<u64>(value(&mut args, name)?, name)?.min(1000) * 1000
            }
            "--latency-change" => {
                let (at, latency) = value(&mut args, name)?
                    .split_once(':')
                    .ok_or("--latency-change: REQUEST:MS")?;
                let latency = number::<u64>(latency, name)?.min(1000) * 1000;
                options.latency_change = Some((number(at, name)?, latency));
            }
            "--delay-auto" => options.delay_auto = Some(number(value(&mut args, name)?, name)?),
            "--readapt" => options.readapt = Some(number(value(&mut args, name)?, name)?),
            "--end-on-leave" => options.end_on_leave = true,
            "--rollback" => options.rollback = Some(number(value(&mut args, name)?, name)?),
            "--leave-at" => options.leave_at = Some(number(value(&mut args, name)?, name)?),
            "--vanish-at" => options.vanish_at = Some(number(value(&mut args, name)?, name)?),
            "--pause-at" => options.pause_at = Some(number(value(&mut args, name)?, name)?),
            "--pause-ms" => options.pause_ms = number(value(&mut args, name)?, name)?,
            "--rejoin-ms" => {
                options.rejoin = Duration::from_millis(number(value(&mut args, name)?, name)?)
            }
            "--drop-at" => options.drop_at = Some(number(value(&mut args, name)?, name)?),
            "--drop-ms" => options.drop_ms = number(value(&mut args, name)?, name)?,
            "--restart-at" => options.restart_at = Some(number(value(&mut args, name)?, name)?),
            "--resume" => options.resume = true,
            "--standby" => options.standby = Some(number(value(&mut args, name)?, name)?),
            "--withhold" => {
                let (ports, from) = value(&mut args, name)?
                    .split_once('@')
                    .ok_or("--withhold: PORTS@ENTRY")?;
                let ports = parse_ports(ports).ok_or("--withhold: a seat of ports 1 to 4")?;
                options.withhold = Some((ports, number(from, name)?));
            }
            "--timeout-ms" => {
                options.timeout = Duration::from_millis(number(value(&mut args, name)?, name)?)
            }
            "--issue" => {
                let text = value(&mut args, name)?;
                let (seat, ttl) = text.split_once('@').unwrap_or((text, "600000"));
                let seat = parse_ports(seat).ok_or("--issue: a seat of ports 1 to 4")?;
                let ttl: u64 = number(ttl, name)?;
                if !(1..=86_400_000).contains(&ttl) {
                    return Err("--issue: SEAT@MS, valid for 1 ms to a day".into());
                }
                options.issue.push((seat, ttl));
            }
            "--invite" => {
                let invite = Invite::parse(value(&mut args, name)?)?;
                if options.invite.replace(invite).is_some() {
                    return Err("--invite: one invitation".into());
                }
            }
            _ if name.starts_with("--") => {
                // An option given as --name=value may hold a secret.
                let name = name.split('=').next().unwrap_or(name);
                return Err(format!("unknown option {name}"));
            }
            _ => positional.push(arg.clone()),
        }
    }
    let [image, script] =
        <[String; 2]>::try_from(positional).map_err(|_| "peer: IMAGE SCRIPT after the options")?;
    // An invited guest links to its host alone, as the invitation says.
    if let Some(invite) = &options.invite {
        if !options.connect.is_empty()
            || !options.pins.is_empty()
            || options.accept > 0
            || options.relay
            || !options.issue.is_empty()
            || !(options.ports.is_empty() || options.ports == invite.seat)
        {
            return Err(
                "peer: --invite in place of --connect and --peer-pin, with no --ports but its seat, on a guest that neither accepts nor relays"
                    .into(),
            );
        }
        options.connect = vec![invite.address];
        options.pins = vec![(invite.host, invite.host_seat.clone())];
        options.ports = invite.seat.clone();
    }
    // A host's invitations are for seats no other key holds.
    if !options.issue.is_empty() {
        let mut seats: Vec<&[usize]> = vec![&options.ports];
        seats.extend(options.pins.iter().map(|(_, seat)| &seat[..]));
        for (seat, _) in &options.issue {
            if !options.relay || seats.iter().any(|other| overlap(other, seat)) {
                return Err(
                    "peer: --issue on a relaying host, for seats that overlap no other".into(),
                );
            }
            seats.push(seat);
        }
    }
    if options.listen.is_some() != (options.accept > 0)
        || options.accept + options.connect.len() == 0
        || options.accept + options.connect.len() > 3
    {
        return Err(
            "peer: --listen with --accept N, --connect for each other link; 1 to 3 links".into(),
        );
    }
    if options.relay && !options.connect.is_empty() {
        return Err("peer: a relaying peer only accepts links".into());
    }
    if (options.pins.is_empty() && options.issue.is_empty())
        || options.ports.is_empty()
        || options.fields == 0
        || options.drop > 90
        || options.pace > 1000
    {
        return Err(
            "peer: --peer-pin or --issue, --ports and --fields are required; --drop is 0 to 90, --pace-hz 0 to 1000"
                .into(),
        );
    }
    if let Some(problem) = invitation_problem(&options.ports, &options.pins) {
        return Err(problem);
    }
    // Only a host-routed host agrees a stop for the room, so only a peer
    // with one link can leave, or the host, whose standby guest then
    // agrees it. A peer cannot tell whether that link's other end relays:
    // a guest of a direct room that leaves fails it.
    let guest = options.connect.len() == 1 && options.accept == 0;
    let leaving = options.leave_at.or(options.vanish_at);
    if leaving.is_some_and(|at| at == 0 || at >= options.fields)
        || (leaving.is_some() && !guest && !options.relay)
        || (options.leave_at.is_some() && options.vanish_at.is_some())
    {
        return Err(
            "peer: one of --leave-at or --vanish-at, 1 to --fields - 1, on a relaying host or a peer with one --connect and no --accept"
                .into(),
        );
    }
    // Only a host-routed room agrees a pause: its host or a guest of it.
    if options.pause_at.is_some_and(|at| at >= options.fields)
        || (options.pause_at.is_some()
            && !options.relay
            && (options.connect.len() != 1 || options.accept > 0))
        || options.pause_ms > 60_000
    {
        return Err(
            "peer: --pause-at before --fields, on a relaying host or a peer with one --connect and no --accept; --pause-ms up to 60000"
                .into(),
        );
    }
    // Only a host-routed room keeps seats: its host, or a guest with one
    // link and none it accepts.
    if !options.rejoin.is_zero() && !options.relay && !guest {
        return Err(
            "peer: --rejoin-ms on a relaying host or a peer with one --connect and no --accept"
                .into(),
        );
    }
    // Only a guest of a host-routed room drops and links again.
    if options
        .drop_at
        .is_some_and(|at| at == 0 || at >= options.fields)
        || (options.drop_at.is_some()
            && (options.accept > 0 || options.connect.len() != 1 || options.rejoin.is_zero()))
        || options.rejoin > Duration::from_secs(60)
        || options.drop_ms > 60_000
    {
        return Err(
            "peer: --drop-at 1 to --fields - 1, with --rejoin-ms, on a peer with one --connect and no --accept; --rejoin-ms and --drop-ms up to 60000"
                .into(),
        );
    }
    // Only a guest of a room that keeps seats restarts or resumes.
    if options
        .restart_at
        .is_some_and(|at| at == 0 || at >= options.fields)
        || ((options.restart_at.is_some() || options.resume)
            && (!guest || options.rejoin.is_zero()))
        || (options.restart_at.is_some() && options.resume)
    {
        return Err(
            "peer: one of --restart-at (1 to --fields - 1) or --resume, with --rejoin-ms, on a peer with one --connect and no --accept"
                .into(),
        );
    }
    // Only a guest of a host-routed room offers to stand by. A lost host's
    // seat is not kept, so standing by does not mix with rejoins; a guest
    // that leaves would leave the room it stood by for, but one may vanish,
    // as a standby guest lost with the host.
    if options.standby.is_some()
        && (!guest || !options.rejoin.is_zero() || options.leave_at.is_some())
    {
        return Err(
            "peer: --standby without --rejoin-ms or --leave-at, on a peer with one --connect and no --accept"
                .into(),
        );
    }
    // Only a host-routed room's host chooses a delay, and every peer of it
    // must take the same range. A guest that restarts would state the
    // range again, which the host no longer takes.
    if let Some(most) = options.delay_auto
        && (most < options.delay
            || most > 60
            || options.pace == 0
            || !(options.relay || guest)
            || options.resume
            || options.restart_at.is_some())
    {
        return Err(
            "peer: --delay-auto from --delay up to 60, with --pace-hz, on a relaying host or a peer with one --connect and no --accept, without --resume or --restart-at"
                .into(),
        );
    }
    // A host changes the delay at its room's one pause, and the changed
    // delay is not one a later hello could state: no other pause, and no
    // rejoin, departure or takeover by the host.
    if options.readapt.is_some()
        && (options.readapt == Some(0)
            || options.delay_auto.is_none()
            || !options.relay
            || options.pause_at.is_some()
            || !options.rejoin.is_zero()
            || leaving.is_some())
    {
        return Err(
            "peer: --readapt 1 or more, with --delay-auto, on a relaying host without --pause-at, --rejoin-ms, --leave-at or --vanish-at"
                .into(),
        );
    }
    // Longer injected latencies were not run; past about a second the
    // trial's waits for a peer's last datagrams no longer hold.
    if options.latency_us + options.jitter_us > 500_000
        || options.latency_change.is_some_and(|(at, latency)| {
            at >= options.fields || latency + options.jitter_us > 500_000
        })
    {
        return Err(
            "peer: --latency-ms or --latency-change and --jitter-ms up to 500 ms together; --latency-change before --fields"
                .into(),
        );
    }
    if options.withhold.is_some() && !options.relay {
        return Err("peer: --withhold on a relaying host".into());
    }
    // A peer that runs ahead has no settled state to pause at, give a
    // guest that links again or hand to a standby guest, and a raised
    // delay would skip entries it predicted from.
    if let Some(window) = options.rollback
        && (!(1..=60).contains(&window)
            || leaving.is_some()
            || options.pause_at.is_some()
            || !options.rejoin.is_zero()
            || options.drop_at.is_some()
            || options.restart_at.is_some()
            || options.resume
            || options.standby.is_some()
            || options.readapt.is_some()
            || options.end_on_leave)
    {
        return Err(
            "peer: --rollback 1 to 60, without --leave-at, --vanish-at, --pause-at, --rejoin-ms, --drop-at, --restart-at, --resume, --standby, --readapt or --end-on-leave"
                .into(),
        );
    }
    options.image = image.into();
    options.script = script.into();
    Ok(options)
}

/// The machine thread: runs requests and gives its state on order, and on
/// a peer that runs ahead keeps and goes back to earlier states.
fn machine_thread(
    bytes: Vec<u8>,
    restore: Option<Vec<u8>>,
    give_state: std::sync::mpsc::Sender<Vec<u8>>,
    requests: std::sync::mpsc::Receiver<Order>,
    machine_done: tokio::sync::mpsc::UnboundedSender<([u8; 32], u128)>,
    keep: bool,
    first: u32,
) -> Result<(), String> {
    let mut session = boot(&bytes);
    if let Some(bytes) = restore {
        let snapshot = pinch64_host::CartridgeSnapshot::from_bytes(&bytes, &session)
            .map_err(|error| format!("the host's state: {error:?}"))?;
        session
            .restore_owned(snapshot)
            .map_err(|error| format!("the host's state: {error:?}"))?;
        // The driver checks the restored state against the plain run.
        if give_state.send(digest(&mut session).to_vec()).is_err() {
            return Ok(());
        }
    }
    // A peer that runs ahead keeps the state from before each request
    // it may run again, by request.
    let mut ran = first;
    let mut kept = keep.then(|| Kept::new(ran, session.snapshot().expect("a request boundary")));
    for command in requests {
        match command {
            Order::Run(ports, keep) => {
                let start = Instant::now();
                run(&mut session, ports);
                ran += 1;
                let digest = if keep && let Some(kept) = &mut kept {
                    let snapshot = session
                        .snapshot()
                        .expect("a request boundary without RDP output");
                    let digest = Sha256::digest(snapshot.to_bytes()).into();
                    kept.keep(ran, snapshot);
                    digest
                } else {
                    digest(&mut session)
                };
                if machine_done
                    .send((digest, start.elapsed().as_nanos()))
                    .is_err()
                {
                    break;
                }
            }
            Order::Rewind(request) => {
                let snapshot = kept
                    .as_mut()
                    .and_then(|kept| kept.rewind(request))
                    .ok_or_else(|| format!("no state kept from before request {request}"))?;
                session
                    .restore(snapshot)
                    .map_err(|error| format!("the state before {request}: {error:?}"))?;
                ran = request;
            }
            Order::Forget(request) => {
                if let Some(kept) = &mut kept {
                    kept.forget(request);
                }
            }
            Order::State => {
                let snapshot = session
                    .snapshot()
                    .expect("a request boundary without RDP output");
                if give_state.send(snapshot.to_bytes()).is_err() {
                    break;
                }
            }
        }
    }
    Ok(())
}

fn boot(bytes: &[u8]) -> CartridgeSession {
    let mut session = CartridgeSession::boot(bytes.to_vec(), None).expect("the image boots");
    session.set_native_rsp(false);
    session
}

fn digest(session: &mut CartridgeSession) -> [u8; 32] {
    let snapshot = session
        .snapshot()
        .expect("a request boundary without RDP output");
    Sha256::digest(snapshot.to_bytes()).into()
}

fn run(session: &mut CartridgeSession, ports: [Option<ControllerState>; 4]) {
    match session.run_field_with_ports(ports) {
        CartridgeField::Field | CartridgeField::NoField => {}
        CartridgeField::Halted(halt) => panic!("the guest halted: {halt:?}"),
    }
}

fn at_rest(script: &Script) -> [Option<ControllerState>; 4] {
    script
        .ports_at(0)
        .map(|port| port.map(|_| ControllerState::default()))
}

/// The independent expectation: one session applying every entry as many
/// requests late as the timeline's delay, with connected ports at rest
/// before the first.
/// A seat gone for good has its ports at rest from its switch on.
fn plain(
    bytes: &[u8],
    script: &Script,
    fields: u32,
    timeline: Timeline,
    rests: &[(u32, Vec<usize>)],
) -> Vec<[u8; 32]> {
    let mut session = boot(bytes);
    let rest = at_rest(script);
    (0..fields)
        .map(|field| {
            let mut ports = match timeline.entry(field) {
                Some(entry) => script.ports_at(u64::from(entry)),
                None => rest,
            };
            for (_, seat) in rests.iter().filter(|(at, _)| field >= *at) {
                for &port in seat {
                    ports[port] = Some(ControllerState::default());
                }
            }
            run(&mut session, ports);
            digest(&mut session)
        })
        .collect()
}

/// Ports as `1,3`: each 1 to 4, once, returned counted from 0 in order.
fn parse_ports(text: &str) -> Option<Vec<usize>> {
    let ports: Vec<usize> = text
        .split(',')
        .map(|port| {
            port.parse::<usize>()
                .ok()
                .filter(|port| (1..=4).contains(port))
                .map(|port| port - 1)
        })
        .collect::<Option<_>>()?;
    let mut sorted = ports.clone();
    sorted.sort_unstable();
    sorted.dedup();
    (sorted.len() == ports.len()).then_some(sorted)
}

fn port_list(ports: &[usize]) -> String {
    let ports: Vec<String> = ports.iter().map(|port| (port + 1).to_string()).collect();
    ports.join(",")
}

/// How a peer links: at setup or to rejoin, without state, or to the
/// room's new host after the host was lost, holding this many entries of
/// each port.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Arrival {
    Setup,
    Fresh,
    Migrate([u32; 4]),
}

/// What a guest's hello shows beyond its seat and session: an invitation's
/// secret, and where it offers to stand by.
#[derive(Clone, Copy, Default)]
struct Shows<'a> {
    secret: Option<&'a [u8; 16]>,
    offer: Option<SocketAddr>,
}

/// The connecting peer's setup message: one line of words, then its
/// contract. `you` is the seat its invitation binds to the accepting
/// peer's key.
fn hello(
    contract: &str,
    ports: &[usize],
    you: &[usize],
    delay: &str,
    fields: u32,
    shows: Shows<'_>,
    arrival: Arrival,
) -> Vec<u8> {
    let invite = shows
        .secret
        .map_or_else(String::new, |secret| format!(" invite {}", hex(secret)));
    let offer = shows
        .offer
        .map_or_else(String::new, |address| format!(" standby {address}"));
    let tail = match arrival {
        Arrival::Setup => String::new(),
        Arrival::Fresh => " fresh".into(),
        Arrival::Migrate(held) => {
            format!(" migrate {}", held.map(|held| held.to_string()).join(","))
        }
    };
    format!(
        "hello ports {} you {} delay {delay} fields {fields}{invite}{offer}{tail}\n{contract}",
        port_list(ports),
        port_list(you),
    )
    .into_bytes()
}

/// How the peer that sent a hello links; a malformed tail reads as setup,
/// and `check_hello` refuses it.
fn arrival(message: &[u8]) -> Arrival {
    let first = message.split(|&byte| byte == b'\n').next().unwrap_or(&[]);
    let words: Vec<&[u8]> = first.split(|&byte| byte == b' ').collect();
    match words[..] {
        [.., b"fresh"] => Arrival::Fresh,
        [.., b"migrate", held] => std::str::from_utf8(held)
            .ok()
            .and_then(|held| {
                let held: Vec<u32> = held
                    .split(',')
                    .map(str::parse)
                    .collect::<Result<_, _>>()
                    .ok()?;
                <[u32; 4]>::try_from(held).ok()
            })
            .map_or(Arrival::Setup, Arrival::Migrate),
        _ => Arrival::Setup,
    }
}

/// Where a guest that offers to stand by listens, as its hello says.
/// `Err` for an offer whose address does not read.
fn standby_offer(message: &[u8]) -> Result<Option<SocketAddr>, ()> {
    let first = message.split(|&byte| byte == b'\n').next().unwrap_or(&[]);
    let first = std::str::from_utf8(first).map_err(|_| ())?;
    let words: Vec<&str> = first.split(' ').collect();
    let Some(at) = words.iter().position(|&word| word == "standby") else {
        return Ok(None);
    };
    words
        .get(at + 1)
        .and_then(|address| address.parse().ok())
        .map(Some)
        .ok_or(())
}

/// Where a host tells guests to find an offering guest: an unspecified
/// address is taken as the one that guest linked from.
fn reachable_offer(offer: SocketAddr, linked_from: SocketAddr) -> SocketAddr {
    if offer.ip().is_unspecified() {
        // A dual-stack host sees an IPv4 guest as IPv4-mapped IPv6.
        SocketAddr::new(linked_from.ip().to_canonical(), offer.port())
    } else {
        offer
    }
}

/// Whether a hello comes from a peer that lost its state: it can only
/// join a running room, from the host's state.
fn hello_is_fresh(message: &[u8]) -> bool {
    arrival(message) == Arrival::Fresh
}

/// Why a hello cannot join the session, ports aside: one reason per line.
/// With none comes the connecting peer's ports.
fn check_hello(
    message: &[u8],
    ours: &Contract,
    own: &[usize],
    delay: &str,
    fields: u32,
) -> Result<Vec<usize>, Vec<String>> {
    let Ok(text) = std::str::from_utf8(message) else {
        return Err(vec!["the hello is not text".into()]);
    };
    let Some((first, contract)) = text.split_once('\n') else {
        return Err(vec!["the hello has no contract".into()]);
    };
    let mut words: Vec<&str> = first.split(' ').collect();
    match arrival(message) {
        Arrival::Setup => {}
        Arrival::Fresh => {
            words.pop();
        }
        Arrival::Migrate(_) => {
            words.truncate(words.len() - 2);
        }
    }
    // A guest that offers to stand by says where it listens; the host
    // checks it on its own.
    if words.len() >= 11 && words[words.len() - 2] == "standby" {
        words.truncate(words.len() - 2);
    }
    // An invited guest shows its secret; the host checks it on its own.
    if words.len() == 11 && words[9] == "invite" {
        words.truncate(9);
    }
    let (remote, you, their_delay, their_fields) = match words[..] {
        [
            "hello",
            "ports",
            remote,
            "you",
            you,
            "delay",
            their_delay,
            "fields",
            their_fields,
        ] => (
            parse_ports(remote),
            parse_ports(you),
            their_delay,
            their_fields,
        ),
        _ => return Err(vec!["the hello's first line is malformed".into()]),
    };
    let mut reasons = match Contract::parse(contract) {
        Ok(theirs) => ours.differences(&theirs),
        Err(error) => vec![format!("the peer's contract: {error}")],
    };
    match you {
        None => reasons.push("the peer's seat for this peer is malformed".into()),
        Some(you) if you != own => reasons.push(format!(
            "the peer seats this peer on ports {}, not {}",
            port_list(&you),
            port_list(own)
        )),
        Some(_) => {}
    }
    if their_delay != delay {
        reasons.push(format!(
            "another input delay: here {delay}, the peer {their_delay}"
        ));
    }
    if their_fields != fields.to_string() {
        reasons.push(format!(
            "another session length: here {fields} requests, the peer {their_fields}"
        ));
    }
    match remote {
        None => reasons.push("the peer's ports are malformed".into()),
        Some(remote) if reasons.is_empty() => return Ok(remote),
        Some(_) => {}
    }
    Err(reasons)
}

/// Why a room's ports cannot run the session: the peers must own each
/// connected port once.
fn coverage_problem(owners: &[&[usize]], connected: [bool; 4]) -> Option<String> {
    let mut all: Vec<usize> = owners
        .iter()
        .flat_map(|ports| ports.iter())
        .copied()
        .collect();
    all.sort_unstable();
    let expected: Vec<usize> = (0..4).filter(|&port| connected[port]).collect();
    (all != expected).then(|| {
        format!(
            "the peers must own the connected ports {}, each once",
            port_list(&expected)
        )
    })
}

/// Ports two sets share.
fn overlap(ours: &[usize], theirs: &[usize]) -> bool {
    ours.iter().any(|port| theirs.contains(port))
}

fn keys(directory: &Path) -> Result<(CertificateDer<'static>, PrivateKeyDer<'static>), String> {
    let read = |name: &str| {
        let path = directory.join(name);
        std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))
    };
    Ok((
        CertificateDer::from(read("cert.der")?),
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(read("key.der")?)),
    ))
}

/// The latency `Delayed` adds, in microseconds. A peer is a process of
/// its own, so one value serves its endpoints, and the session can change
/// it at a request.
static LATENCY_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A UDP socket that sends every datagram `LATENCY_US` (plus up to
/// `jitter`) late, as a longer network path would. QUIC sees it as such:
/// its RTT estimate, acknowledgements and resends all include it.
/// Datagrams keep their order, as behind a queue: one never leaves before
/// the one sent ahead of it, even when the latency falls.
#[derive(Debug)]
struct Delayed {
    inner: Arc<dyn quinn::AsyncUdpSocket>,
    jitter_us: u64,
    /// The state of the jitter's xorshift generator.
    state: std::sync::atomic::AtomicU64,
    /// When the last datagram leaves.
    last: std::sync::Mutex<tokio::time::Instant>,
    /// The datagrams held back, in order, for the one task that sends them.
    queue: tokio::sync::mpsc::UnboundedSender<(tokio::time::Instant, Held)>,
}

/// A datagram held back by `Delayed`.
struct Held {
    destination: SocketAddr,
    ecn: Option<quinn::udp::EcnCodepoint>,
    src_ip: Option<IpAddr>,
    contents: Vec<u8>,
}

impl quinn::AsyncUdpSocket for Delayed {
    fn create_io_poller(self: Arc<Self>) -> std::pin::Pin<Box<dyn quinn::UdpPoller>> {
        self.inner.clone().create_io_poller()
    }

    fn try_send(&self, transmit: &quinn::udp::Transmit) -> std::io::Result<()> {
        use std::sync::atomic::Ordering;
        let mut extra = 0;
        if self.jitter_us > 0 {
            let mut state = self.state.load(Ordering::Relaxed);
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            self.state.store(state, Ordering::Relaxed);
            extra = state % (self.jitter_us + 1);
        }
        let due = {
            let mut last = self.last.lock().expect("not poisoned");
            let latency = LATENCY_US.load(Ordering::Relaxed);
            *last =
                (tokio::time::Instant::now() + Duration::from_micros(latency + extra)).max(*last);
            *last
        };
        let held = Held {
            destination: transmit.destination,
            ecn: transmit.ecn,
            src_ip: transmit.src_ip,
            contents: transmit.contents.to_vec(),
        };
        // The sending task lives as long as this socket; only a runtime
        // shutting down could refuse it.
        let _ = self.queue.send((due, held));
        Ok(())
    }

    fn poll_recv(
        &self,
        cx: &mut std::task::Context,
        bufs: &mut [std::io::IoSliceMut<'_>],
        meta: &mut [quinn::udp::RecvMeta],
    ) -> std::task::Poll<std::io::Result<usize>> {
        self.inner.poll_recv(cx, bufs, meta)
    }

    fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.inner.local_addr()
    }

    fn max_receive_segments(&self) -> usize {
        self.inner.max_receive_segments()
    }

    fn may_fragment(&self) -> bool {
        self.inner.may_fragment()
    }
}

/// An endpoint on `address`, sending through `Delayed` when the peer is
/// given a latency. A delayed endpoint binds a plain socket: on IPv6 it is
/// not dual-stack.
fn endpoint(
    address: SocketAddr,
    server: Option<quinn::ServerConfig>,
    options: &PeerOptions,
) -> Result<quinn::Endpoint, String> {
    if options.latency_us == 0 && options.jitter_us == 0 && options.latency_change.is_none() {
        return match server {
            Some(server) => quinn::Endpoint::server(server, address),
            None => quinn::Endpoint::client(address),
        }
        .map_err(|error| error.to_string());
    }
    let runtime = quinn::default_runtime().ok_or("no async runtime")?;
    let socket = std::net::UdpSocket::bind(address).map_err(|error| error.to_string())?;
    let inner = runtime
        .wrap_udp_socket(socket)
        .map_err(|error| error.to_string())?;
    // One task sends every held datagram in turn, so none overtakes another.
    let (queue, mut held) = tokio::sync::mpsc::unbounded_channel::<(tokio::time::Instant, Held)>();
    let sender = inner.clone();
    tokio::spawn(async move {
        while let Some((due, datagram)) = held.recv().await {
            tokio::time::sleep_until(due).await;
            // A datagram the socket cannot take then is lost, as on a
            // network.
            let _ = sender.try_send(&quinn::udp::Transmit {
                destination: datagram.destination,
                ecn: datagram.ecn,
                contents: &datagram.contents,
                segment_size: None,
                src_ip: datagram.src_ip,
            });
        }
    });
    let delayed = Arc::new(Delayed {
        queue,
        inner,
        jitter_us: options.jitter_us,
        last: std::sync::Mutex::new(tokio::time::Instant::now()),
        state: std::sync::atomic::AtomicU64::new(
            options.seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1,
        ),
    });
    quinn::Endpoint::new_with_abstract_socket(
        quinn::EndpointConfig::default(),
        server,
        delayed,
        runtime,
    )
    .map_err(|error| error.to_string())
}

fn transport(timeout: Duration) -> Arc<quinn::TransportConfig> {
    let mut transport = quinn::TransportConfig::default();
    transport
        .max_idle_timeout(Some(timeout.try_into().expect("a bounded idle timeout")))
        .keep_alive_interval(Some(Duration::from_millis(500)))
        .datagram_receive_buffer_size(Some(64 * 1024))
        .max_concurrent_uni_streams(4u8.into())
        .max_concurrent_bidi_streams(1u8.into());
    Arc::new(transport)
}

/// A new epoch for each link, so a datagram from another session between
/// the same keys is rejected.
fn new_epoch(salt: &str) -> u64 {
    u64::from_le_bytes(
        Sha256::digest(format!("{:?} {salt}", std::time::SystemTime::now()))[..8]
            .try_into()
            .expect("8 bytes"),
    )
}

/// Microseconds on the host's clock, which every peer on one host shares.
fn now_us() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("after 1970")
        .as_micros() as u64
}

/// One link to another peer of the room.
struct Link {
    connection: quinn::Connection,
    epoch: u64,
    /// The ports this peer sends on the link, and those the other sends.
    send: Vec<usize>,
    recv: Vec<usize>,
    /// Per port of `send`, the other peer holds every entry before this.
    acked: Vec<u32>,
    /// The other peer closed the link: `DONE` after a complete session,
    /// otherwise it failed.
    closed: Option<bool>,
    sequence: u64,
    seed: u64,
    held: Option<Vec<u8>>,
    /// When a datagram was last sent, for resends.
    last: Instant,
    /// The lowest stop the other peer acknowledged receiving, or
    /// `u32::MAX`; set by the task that sent it.
    stop_acked: Arc<std::sync::atomic::AtomicU32>,
    /// How many seats' switches to rest the other peer acknowledged
    /// receiving; set by the tasks that sent them.
    rest_acked: Arc<std::sync::atomic::AtomicUsize>,
    /// Until the guest reports that it knows of a pause, entries from
    /// this one on are not sent, so it cannot pass the pause before then.
    cap: u32,
    /// How many connections this link had before this one.
    generation: u32,
}

impl Link {
    fn new(connection: quinn::Connection, epoch: u64, send: Vec<usize>, recv: Vec<usize>) -> Self {
        Self {
            connection,
            epoch,
            acked: vec![0; send.len()],
            send,
            recv,
            closed: None,
            sequence: 0,
            seed: 0,
            held: None,
            last: Instant::now(),
            stop_acked: Arc::new(std::sync::atomic::AtomicU32::new(u32::MAX)),
            rest_acked: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            cap: u32::MAX,
            generation: 0,
        }
    }
}

#[derive(Default)]
struct Stats {
    sent: u64,
    sent_bytes: u64,
    dropped: u64,
    received: u64,
    rejected: u64,
    stale: u64,
    stall_ns: u128,
    stalls: u64,
    longest_stall_ns: u128,
    run_ns: u128,
    /// Requests that started later than their pace allowed.
    late: u64,
}

fn peer(args: &[String]) -> Result<ExitCode, String> {
    let options = parse_peer(args)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    runtime.block_on(peer_session(options))
}

/// A refusal: every link is closed with code 1 and the reason returned.
fn refuse(
    links: &[quinn::Connection],
    reason: String,
) -> Result<Result<Vec<Link>, String>, String> {
    for connection in links {
        connection.close(1u32.into(), b"refused");
    }
    Ok(Err(reason))
}

struct Room {
    endpoint: quinn::Endpoint,
    links: Vec<Link>,
    /// For a resuming peer, the host's state to continue from.
    resume: Option<Resume>,
    /// The guest keys this host bound to seats by their invitations.
    bound: Vec<([u8; 32], Vec<usize>)>,
    /// The delay the host chose, if it chose one.
    agreed: Option<Agreed>,
    /// The standby guests the host agreed, first to last.
    standby: Vec<Standby>,
}

/// The state a host gives a guest that lost its own: the host's machine
/// after `start` requests, and the guest's own entries the host holds,
/// which end before `first`.
#[derive(Debug)]
struct Resume {
    start: u32,
    first: u32,
    own: Vec<(usize, u32, ControllerState)>,
    snapshot: Vec<u8>,
}

impl Resume {
    /// The answer's text after its first line: `resume START FIRST`, then
    /// `pad PORT ENTRY BUTTONS X Y` lines, then `state LENGTH` and that
    /// many bytes of snapshot.
    fn encode(&self) -> Vec<u8> {
        let mut text = format!("resume {} {}\n", self.start, self.first);
        for (port, entry, state) in &self.own {
            text.push_str(&format!(
                "pad {port} {entry} {} {} {}\n",
                state.buttons, state.x, state.y
            ));
        }
        text.push_str(&format!("state {}\n", self.snapshot.len()));
        let mut bytes = text.into_bytes();
        bytes.extend_from_slice(&self.snapshot);
        bytes
    }

    /// Whether the answer fits this session: a start and entries within it.
    /// The host may hold entries past its start, made ahead by the delay.
    /// It is trusted to send every entry before `first`.
    fn check(&self, fields: u32) -> Result<(), String> {
        if self.start > fields || self.first > fields {
            return Err(format!(
                "the host's state starts at {} with entries to {}, in {fields} requests",
                self.start, self.first
            ));
        }
        if let Some((_, entry, _)) = self.own.iter().find(|(_, entry, _)| *entry >= self.first) {
            return Err(format!("the host's state holds entry {entry}"));
        }
        Ok(())
    }

    /// Take the state out of an answer, leaving its first line.
    fn split(message: &mut Vec<u8>) -> Result<Self, String> {
        let first = message
            .iter()
            .position(|&byte| byte == b'\n')
            .ok_or("no first line")?;
        let rest = message.split_off(first + 1);
        let mut lines = rest.split(|&byte| byte == b'\n');
        let mut offset = 0;
        let mut next = || {
            let line = lines.next()?;
            offset += line.len() + 1;
            std::str::from_utf8(line).ok()
        };
        let header: Vec<&str> = next().ok_or("no resume line")?.split(' ').collect();
        let (start, first) = match header[..] {
            ["resume", start, first] => (
                start.parse().map_err(|_| "a bad start")?,
                first.parse().map_err(|_| "a bad first entry")?,
            ),
            _ => return Err("no resume line".into()),
        };
        let mut own = Vec::new();
        let length = loop {
            let words: Vec<&str> = next().ok_or("no state")?.split(' ').collect();
            match words[..] {
                ["pad", port, entry, buttons, x, y] => own.push((
                    port.parse().map_err(|_| "a bad port")?,
                    entry.parse().map_err(|_| "a bad entry")?,
                    ControllerState {
                        buttons: buttons.parse().map_err(|_| "bad buttons")?,
                        x: x.parse().map_err(|_| "a bad x")?,
                        y: y.parse().map_err(|_| "a bad y")?,
                    },
                )),
                ["state", length] => break length.parse::<usize>().map_err(|_| "a bad length")?,
                _ => return Err("a malformed line".into()),
            }
        };
        let snapshot = rest.get(offset..).ok_or("a short state")?.to_vec();
        if snapshot.len() != length {
            return Err(format!("{} bytes of state, not {length}", snapshot.len()));
        }
        Ok(Self {
            start,
            first,
            own,
            snapshot,
        })
    }
}

/// How this peer links out: TLS 1.3 with its own certificate, to the
/// server certificates `verifier` takes.
fn client_config(
    verifier: Arc<Pinned>,
    certificate: &CertificateDer<'static>,
    key: &PrivateKeyDer<'static>,
    timeout: Duration,
) -> Result<quinn::ClientConfig, String> {
    let provider = verifier.provider.clone();
    let mut client_tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| error.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_auth_cert(vec![certificate.clone()], key.clone_key())
        .map_err(|error| error.to_string())?;
    client_tls.alpn_protocols = vec![ALPN.to_vec()];
    let mut client = quinn::ClientConfig::new(Arc::new(
        QuicClientConfig::try_from(client_tls).map_err(|error| error.to_string())?,
    ));
    client.transport_config(transport(timeout));
    Ok(client)
}

/// How this peer accepts links: TLS 1.3 with its own certificate, and the
/// client certificates `verifier` takes.
fn server_config(
    verifier: Pinned,
    certificate: &CertificateDer<'static>,
    key: &PrivateKeyDer<'static>,
    timeout: Duration,
) -> Result<quinn::ServerConfig, String> {
    let provider = verifier.provider.clone();
    let mut tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| error.to_string())?
        .with_client_cert_verifier(Arc::new(verifier))
        .with_single_cert(vec![certificate.clone()], key.clone_key())
        .map_err(|error| error.to_string())?;
    tls.alpn_protocols = vec![ALPN.to_vec()];
    let mut server = quinn::ServerConfig::with_crypto(Arc::new(
        QuicServerConfig::try_from(tls).map_err(|error| error.to_string())?,
    ));
    server.transport_config(transport(timeout));
    Ok(server)
}

async fn setup(
    options: &PeerOptions,
    contract_text: &str,
    contract: &Contract,
    connected: [bool; 4],
) -> Result<Result<Room, String>, String> {
    let (certificate, key) = keys(&options.keys)?;
    // rustls 0.23.49 deprecates its ring provider (no post-quantum key
    // exchange); see README.md on the provider choice.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let pinned = Arc::new(Pinned {
        pins: options.pins.iter().map(|(pin, _)| *pin).collect(),
        open: false,
        provider: provider.clone(),
    });
    let host_pin = pin_of(&certificate);
    let client = client_config(pinned.clone(), &certificate, &key, options.timeout)?;
    // A standby guest listens from setup, so that the other guests know
    // where to link if the host is lost.
    let mut endpoint = match options.listen.or(options.standby) {
        Some(listen) => {
            let server = server_config(
                Pinned {
                    pins: pinned.pins.clone(),
                    open: !options.issue.is_empty(),
                    provider: provider.clone(),
                },
                &certificate,
                &key,
                options.timeout,
            )?;
            let endpoint = endpoint(listen, Some(server), options)?;
            // The room driver reads the bound address from the first line.
            let bound = endpoint.local_addr().map_err(|error| error.to_string())?;
            let role = if options.standby.is_some() {
                "standby"
            } else {
                "listening"
            };
            println!("{role} {bound}");
            endpoint
        }
        None => endpoint(
            SocketAddr::new(client_address(&options.connect), 0),
            None,
            options,
        )?,
    };
    endpoint.set_default_client_config(client);
    // The host gives its invitations once it knows where it listens.
    let mut terms = Terms::default();
    if !options.issue.is_empty() {
        let address = endpoint.local_addr().map_err(|error| error.to_string())?;
        for (seat, ttl) in &options.issue {
            let mut secret = [0u8; 16];
            provider_random(&mut secret)?;
            let invite = Invite {
                address,
                host: host_pin,
                host_seat: options.ports.clone(),
                seat: seat.clone(),
                expires_ms: now_ms() + ttl,
                secret,
            };
            println!("invitation {}", invite.encode());
            terms.offers.push(Offer {
                seat: seat.clone(),
                expires_ms: invite.expires_ms,
                secret,
                key: None,
            });
        }
    }
    let mut resume = None;
    let mut admitted = admit(
        &endpoint,
        options,
        contract_text,
        contract,
        connected,
        options.resume.then_some(&mut resume),
        &mut terms,
    )
    .await?;
    // A resuming peer keeps trying while the host may still keep its seat,
    // and reports the host's refusal over a later timeout.
    let started = Instant::now();
    let mut refused = None;
    while options.resume && admitted.is_err() && started.elapsed() < options.rejoin {
        if let Err(refusal) = &admitted
            && refusal.contains("refused this peer")
        {
            refused = Some(refusal.clone());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        admitted = admit(
            &endpoint,
            options,
            contract_text,
            contract,
            connected,
            options.resume.then_some(&mut resume),
            &mut terms,
        )
        .await?;
    }
    if let (Err(last), Some(refusal)) = (&mut admitted, refused)
        && !last.contains("refused this peer")
    {
        *last = format!("{refusal}\nthen: {last}");
    }
    if let (true, Ok(links)) = (options.resume, &admitted) {
        let checked = resume.as_ref().map_or_else(
            || Err("the host answered a resuming peer without its state".to_owned()),
            |resume| resume.check(options.fields),
        );
        if let Err(problem) = checked {
            // Refuse the answer, so that the host does not keep the seat.
            for link in links {
                link.connection.close(1u32.into(), b"refused");
            }
            let _ = tokio::time::timeout(
                Duration::from_secs(1) + options.linger(),
                endpoint.wait_idle(),
            )
            .await;
            // Datagrams still held back by an injected latency go out too.
            tokio::time::sleep(options.linger()).await;
            return Err(problem);
        }
    }
    match admitted {
        Ok(links) => {
            let bound: Vec<([u8; 32], Vec<usize>)> = terms
                .offers
                .into_iter()
                .filter_map(|offer| Some((offer.key?, offer.seat)))
                .collect();
            // Once its invitations are bound, a host takes only the pinned
            // and bound keys again, as one without invitations does.
            if !options.issue.is_empty() {
                let mut pins = pinned.pins.clone();
                pins.extend(bound.iter().map(|(key, _)| *key));
                endpoint.set_server_config(Some(server_config(
                    Pinned {
                        pins,
                        open: false,
                        provider: pinned.provider.clone(),
                    },
                    &certificate,
                    &key,
                    options.timeout,
                )?));
            }
            // A guest takes the agreed standby guests' keys: a standby
            // guest accepts those of the guests that may link to it, and a
            // guest may link to any other standby guest.
            let (mut accepts, mut links_to) = (Vec::new(), Vec::new());
            for standby in terms.standby.iter().filter(|_| !options.relay) {
                match standby {
                    Standby::Me(guests) => accepts.extend(guests.iter().map(|(pin, _)| *pin)),
                    Standby::Other { pin, .. } => links_to.push(*pin),
                }
            }
            let verifier = |learned: Vec<[u8; 32]>| {
                let mut pins = pinned.pins.clone();
                pins.extend(learned);
                Pinned {
                    pins,
                    open: false,
                    provider: pinned.provider.clone(),
                }
            };
            if !accepts.is_empty() {
                endpoint.set_server_config(Some(server_config(
                    verifier(accepts),
                    &certificate,
                    &key,
                    options.timeout,
                )?));
            }
            if !links_to.is_empty() {
                endpoint.set_default_client_config(client_config(
                    Arc::new(verifier(links_to)),
                    &certificate,
                    &key,
                    options.timeout,
                )?);
            }
            Ok(Ok(Room {
                endpoint,
                links,
                resume,
                bound,
                agreed: terms.agreed,
                standby: terms.standby,
            }))
        }
        Err(refusal) => {
            // Turn away peers still waiting to link, and let the closes
            // reach the other peers before this one exits.
            while let Ok(Some(incoming)) =
                tokio::time::timeout(Duration::from_millis(50), endpoint.accept()).await
            {
                incoming.refuse();
            }
            let _ = tokio::time::timeout(
                Duration::from_secs(1) + options.linger(),
                endpoint.wait_idle(),
            )
            .await;
            // Datagrams still held back by an injected latency go out too.
            tokio::time::sleep(options.linger()).await;
            Ok(Err(refusal))
        }
    }
}

/// The local address for a peer that only connects. IPv4 links that all go
/// to loopback stay on 127.0.0.1, as before. Any IPv6 link takes a
/// dual-stack [::]: quinn makes every IPv6 socket dual-stack, which Windows
/// refuses on [::1] (WSAEINVAL). Otherwise the peer binds 0.0.0.0, so it
/// can reach another host's peer.
fn client_address(connect: &[SocketAddr]) -> IpAddr {
    if connect.iter().any(SocketAddr::is_ipv6) {
        Ipv6Addr::UNSPECIFIED.into()
    } else if connect.iter().all(|address| address.ip().is_loopback()) {
        Ipv4Addr::LOCALHOST.into()
    } else {
        Ipv4Addr::UNSPECIFIED.into()
    }
}

/// Link to every peer and agree on the session, or say why not, with every
/// link closed. A peer that lost its state passes where to put the host's.
async fn admit(
    endpoint: &quinn::Endpoint,
    options: &PeerOptions,
    contract_text: &str,
    contract: &Contract,
    connected: [bool; 4],
    mut resume: Option<&mut Option<Resume>>,
    terms: &mut Terms,
) -> Result<Result<Vec<Link>, String>, String> {
    let Terms {
        offers,
        agreed,
        standby: agreed_standby,
    } = terms;
    let mut links: Vec<Link> = Vec::new();
    let opened = |links: &[Link]| -> Vec<quinn::Connection> {
        links.iter().map(|link| link.connection.clone()).collect()
    };

    // Link to the peers that accept, one after another.
    for &target in &options.connect {
        let connecting = endpoint
            .connect(target, "pinch64-peer")
            .map_err(|error| error.to_string())?;
        let connection = match tokio::time::timeout(options.timeout, connecting).await {
            Err(_) => {
                return refuse(
                    &opened(&links),
                    format!("the handshake with {target} timed out"),
                );
            }
            Ok(Err(error)) => {
                return refuse(&opened(&links), format!("the handshake failed: {error}"));
            }
            Ok(Ok(connection)) => connection,
        };
        let mut all = opened(&links);
        all.push(connection.clone());
        let (mut send, mut recv) = match connection.open_bi().await {
            Ok(streams) => streams,
            Err(error) => return refuse(&all, format!("the peer closed the link: {error}")),
        };
        // The invitation names the seat of the key that answered.
        let pin = identity(&connection);
        let Some((_, you)) = options.pins.iter().find(|(held, _)| pin == Some(*held)) else {
            return refuse(
                &all,
                format!("the peer at {target}: the peer's key holds no seat"),
            );
        };
        let message = hello(
            contract_text,
            &options.ports,
            you,
            &options.delay_word(),
            options.fields,
            Shows {
                secret: options.invite.as_ref().map(|invite| &invite.secret),
                // A standby guest's endpoint listens where it offers.
                offer: options.standby.and(endpoint.local_addr().ok()),
            },
            if resume.is_some() {
                Arrival::Fresh
            } else {
                Arrival::Setup
            },
        );
        if let Err(error) = send.write_all(&message).await {
            return refuse(&all, format!("the peer closed the link: {error}"));
        }
        if let Err(error) = send.finish() {
            return refuse(&all, format!("the peer closed the link: {error}"));
        }
        // A resuming peer's answer carries the host's state.
        let limit = if resume.is_some() {
            STATE_LIMIT
        } else {
            SETUP_LIMIT
        };
        let mut message = match tokio::time::timeout(options.timeout, recv.read_to_end(limit)).await
        {
            Err(_) => return refuse(&all, "no answer in time".into()),
            Ok(Err(error)) => return refuse(&all, format!("reading the answer: {error}")),
            Ok(Ok(message)) => message,
        };
        if let Some(resume) = resume.as_deref_mut()
            && message.starts_with(b"welcome")
        {
            match Resume::split(&mut message) {
                Ok(state) => *resume = Some(state),
                Err(problem) => return refuse(&all, format!("the host's state: {problem}")),
            }
        }
        let Ok(text) = String::from_utf8(message) else {
            return refuse(&all, "the answer is not text".into());
        };
        if let Some(reasons) = text.strip_prefix("refused\n") {
            return refuse(
                &all,
                format!(
                    "the peer at {target} refused this peer:\n{}",
                    reasons.trim_end()
                ),
            );
        }
        let (first, rest) = text.split_once('\n').unwrap_or((&text, ""));
        let mut words: Vec<&str> = first.split(' ').collect();
        // A host that chooses the delay names it after the epoch.
        let chosen = match words[..] {
            [.., "delay", chosen] if words.len() == 9 => chosen.parse::<u32>().ok(),
            _ => None,
        };
        if chosen.is_some() {
            words.truncate(7);
        }
        let welcome = match words[..] {
            ["welcome", "ports", remote, "own", own, "epoch", epoch] => parse_ports(remote)
                .zip(parse_ports(own))
                .zip(epoch.parse::<u64>().ok()),
            _ => None,
        };
        let Some(((remote, own), epoch)) = welcome else {
            return refuse(&all, "the answer is malformed".into());
        };
        // The standby guests the host agreed, if this guest can take them.
        let standbys = match parse_standby(rest) {
            Err(problem) => return refuse(&all, problem),
            Ok(standbys) => standbys,
        };
        let follows = options.connect.len() == 1 && options.accept == 0;
        for standby in &standbys {
            if let Some(problem) = standby_problem(
                standby,
                follows,
                options.standby.is_some(),
                &options.ports,
                &own,
                &options.pins,
            ) {
                return refuse(&all, format!("the peer at {target}: {problem}"));
            }
        }
        *agreed_standby = standbys;
        match (options.delay_auto, chosen) {
            (None, None) => {}
            (Some(most), Some(chosen)) if (options.delay..=most).contains(&chosen) => {
                *agreed = Some(Agreed {
                    delay: chosen,
                    rtts_us: Vec::new(),
                });
            }
            (Some(most), _) => {
                return refuse(
                    &all,
                    format!(
                        "the peer at {target} chose no delay from {} to {most}",
                        options.delay
                    ),
                );
            }
            (None, Some(_)) => {
                return refuse(&all, format!("the peer at {target} chose a delay"));
            }
        }
        // The accepting peer's own ports must be its key's seat, and it
        // sends them on the link (a relay the other ports as well).
        if let Some(problem) = seat_problem(&options.pins, identity(&connection), &own) {
            return refuse(&all, format!("the peer at {target}: {problem}"));
        }
        if !own.iter().all(|port| remote.contains(port)) {
            return refuse(
                &all,
                format!("the peer at {target} does not send its own ports"),
            );
        }
        // What a peer sends on a link it must not own here or hear on
        // another link.
        if overlap(&options.ports, &remote) || links.iter().any(|link| overlap(&link.recv, &remote))
        {
            return refuse(
                &all,
                format!(
                    "the peer at {target} sends ports {} twice",
                    port_list(&remote)
                ),
            );
        }
        links.push(Link::new(connection, epoch, options.ports.clone(), remote));
    }

    // Accept the other peers, then answer them all at once, so that none
    // boots in a room that another peer cannot join.
    let mut hellos: Vec<(quinn::Connection, quinn::SendStream, _)> = Vec::new();
    // Per hello, where its guest offers to stand by.
    let mut offered: Vec<Option<SocketAddr>> = Vec::new();
    // On a failure, the peers already accepted learn of it at once.
    let pending = |links: &[Link], hellos: &[(quinn::Connection, quinn::SendStream, _)]| {
        let mut all = opened(links);
        all.extend(hellos.iter().map(|(connection, _, _)| connection.clone()));
        all
    };
    for _ in 0..options.accept {
        let incoming = match tokio::time::timeout(options.timeout, endpoint.accept()).await {
            Ok(Some(incoming)) => incoming,
            _ => {
                return refuse(
                    &pending(&links, &hellos),
                    "a peer did not link in time".into(),
                );
            }
        };
        let connection = match incoming.await {
            Ok(connection) => connection,
            Err(error) => {
                return refuse(
                    &pending(&links, &hellos),
                    format!("the handshake failed: {error}"),
                );
            }
        };
        let streams = tokio::time::timeout(options.timeout, connection.accept_bi()).await;
        let Ok(Ok((send, mut recv))) = streams else {
            connection.close(1u32.into(), b"refused");
            return refuse(&pending(&links, &hellos), "no hello in time".into());
        };
        let message =
            match tokio::time::timeout(options.timeout, recv.read_to_end(SETUP_LIMIT)).await {
                Ok(Ok(message)) => message,
                _ => {
                    connection.close(1u32.into(), b"refused");
                    return refuse(
                        &pending(&links, &hellos),
                        "the hello did not end in time".into(),
                    );
                }
            };
        let pin = identity(&connection);
        let verdict = check_hello(
            &message,
            contract,
            &options.ports,
            &options.delay_word(),
            options.fields,
        )
        .and_then(|theirs| {
            match arrival(&message) {
                Arrival::Fresh => {
                    return Err(vec![
                        "the peer has no state: it can only rejoin a running room".into(),
                    ]);
                }
                Arrival::Migrate(_) => {
                    return Err(vec!["the room's host is here: nobody takes over".into()]);
                }
                Arrival::Setup => {}
            }
            // A key links once, and only for its own seat: the one pinned
            // for it, or the one of the invitation it shows.
            let twice = links
                .iter()
                .map(|link| identity(&link.connection))
                .chain(hellos.iter().map(|(connection, _, _)| identity(connection)))
                .any(|other| other.is_some() && other == pin);
            let pinned = options.pins.iter().any(|(held, _)| Some(*held) == pin);
            if twice {
                Err(vec!["the peer's key is already linked".into()])
            } else if !pinned && !offers.is_empty() {
                redeem(
                    &mut offers[..],
                    hello_secret(&message),
                    pin,
                    &theirs,
                    now_ms(),
                )
                .map(|()| theirs)
                .map_err(|problem| vec![problem])
            } else {
                match seat_problem(&options.pins, pin, &theirs) {
                    Some(problem) => Err(vec![problem]),
                    None => Ok(theirs),
                }
            }
        });
        // Only a host-routed host agrees a standby guest, and its room
        // keeps no seat for a rejoin, as a lost host's seat is not kept.
        // An offer of an unspecified address is taken as one of the
        // address the guest linked from, which the other guests can more
        // likely reach.
        let offer = standby_offer(&message).map(|offer| {
            offer.map(|address| reachable_offer(address, connection.remote_address()))
        });
        let verdict = verdict.and_then(|theirs| match offer {
            Err(()) => Err(vec!["the hello's standby address is malformed".into()]),
            Ok(Some(_)) if !options.relay || !options.rejoin.is_zero() => Err(vec![
                "only a host-routed host that keeps no seat for a rejoin agrees a standby".into(),
            ]),
            Ok(_) => Ok(theirs),
        });
        let offer = offer.ok().flatten();
        offered.push(offer);
        hellos.push((connection, send, verdict));
    }
    let mut owners: Vec<&[usize]> = vec![&options.ports];
    owners.extend(links.iter().map(|link| &link.recv[..]));
    let mut refusals: Vec<Option<Vec<String>>> = Vec::new();
    for (_, _, verdict) in &hellos {
        refusals.push(match verdict {
            Err(reasons) => Some(reasons.clone()),
            Ok(theirs) if owners.iter().any(|ports| overlap(ports, theirs)) => Some(vec![format!(
                "the peers must own the connected ports {}, each once",
                port_list(&(0..4).filter(|&port| connected[port]).collect::<Vec<_>>())
            )]),
            Ok(theirs) => {
                owners.push(theirs);
                None
            }
        });
    }
    // An accepting peer knows the whole room now: a relaying host hears
    // every guest, and a directly linked peer accepts the later peers after
    // linking to the earlier ones.
    let room_problem = if options.accept > 0 && refusals.iter().all(Option::is_none) {
        coverage_problem(&owners, connected)
    } else {
        None
    };
    let refused = refusals.iter().any(Option::is_some) || room_problem.is_some();
    // A host that chooses the delay does so from its links' round trips,
    // once every guest has linked.
    let chosen = match options.delay_auto {
        Some(most) if options.relay && !refused => {
            let rtts: Vec<Duration> = hellos
                .iter()
                .map(|(connection, _, _)| connection.rtt())
                .collect();
            let delay = choose_delay(options.delay, most, options.pace, &rtts);
            *agreed = Some(Agreed {
                delay,
                rtts_us: rtts.iter().map(|rtt| rtt.as_micros() as u64).collect(),
            });
            format!(" delay {delay}")
        }
        _ => String::new(),
    };
    // The standby guests: of those that offer, the ones on the lowest
    // ports, first to last.
    let members: Vec<Option<Member>> = hellos
        .iter()
        .map(|(connection, _, verdict)| {
            Some((identity(connection)?, verdict.as_ref().ok()?.clone()))
        })
        .collect();
    let ranks = if refused {
        Vec::new()
    } else {
        standby_ranks(&offered, &members)
    };
    // A guest that accepts nobody keeps those its own host agreed.
    if !ranks.is_empty() {
        *agreed_standby = ranks
            .iter()
            .filter_map(|&(index, address)| {
                let (pin, seat) = members[index].as_ref()?;
                Some(Standby::Other {
                    address,
                    pin: *pin,
                    seat: seat.clone(),
                })
            })
            .collect();
    }
    let mut answered = Vec::new();
    for (index, ((connection, mut send, verdict), refusal)) in
        hellos.into_iter().zip(&refusals).enumerate()
    {
        let text = match (refusal, &room_problem, verdict) {
            (Some(reasons), _, _) => format!("refused\n{}\n", reasons.join("\n")),
            (None, Some(problem), _) => format!("refused\n{problem}\n"),
            (None, None, _) if refused => "refused\nanother peer was refused\n".to_owned(),
            (None, None, Ok(theirs)) => {
                let epoch = new_epoch(&format!("{:?}", connection.remote_address()));
                let sends: Vec<usize> = if options.relay {
                    (0..4)
                        .filter(|&port| connected[port] && !theirs.contains(&port))
                        .collect()
                } else {
                    options.ports.clone()
                };
                let text = format!(
                    "welcome ports {} own {} epoch {epoch}{chosen}\n{}",
                    port_list(&sends),
                    port_list(&options.ports),
                    standby_lines(index, &ranks, &members)
                );
                links.push(Link::new(connection.clone(), epoch, sends, theirs));
                text
            }
            (None, None, Err(_)) => unreachable!("a refused hello has reasons"),
        };
        if send.write_all(text.as_bytes()).await.is_ok() {
            let _ = send.finish();
        }
        answered.push((connection, send, text));
    }
    if refused {
        let mut reasons = Vec::new();
        for (connection, send, text) in answered {
            // Let the answer reach the peer before closing.
            let _ = tokio::time::timeout(Duration::from_secs(2), send.stopped()).await;
            connection.close(1u32.into(), b"refused");
            reasons.push(text.trim_end().to_owned());
        }
        return refuse(
            &opened(&links),
            format!("refused the room:\n{}", reasons.join("\n")),
        );
    }
    for (_, send, _) in answered {
        let _ = tokio::time::timeout(Duration::from_secs(2), send.stopped()).await;
    }

    // Every connected port must reach this peer once: its own, or on one
    // link.
    let mut heard: Vec<&[usize]> = vec![&options.ports];
    heard.extend(links.iter().map(|link| &link.recv[..]));
    if let Some(problem) = coverage_problem(&heard, connected) {
        return refuse(&opened(&links), format!("the room does not fit: {problem}"));
    }
    for (index, link) in links.iter_mut().enumerate() {
        link.seed = (options.seed << 40) ^ ((index as u64) << 32);
    }
    Ok(Ok(links))
}

/// What a peer agrees at setup besides its links: on a host, the
/// invitations it gave and the keys they bound; the delay the host chose.
#[derive(Default)]
struct Terms {
    offers: Vec<Offer>,
    agreed: Option<Agreed>,
    /// The standby guests the host agreed, first to last, as this peer
    /// knows them.
    standby: Vec<Standby>,
}

/// A guest's key and seat.
type Member = ([u8; 32], Vec<usize>);

/// A guest that takes over if the host is lost, as the host agreed it at
/// setup from the guests that offered: the first if it answers, else the
/// next.
#[derive(Clone, Debug, PartialEq)]
enum Standby {
    /// This guest, with every other guest's key and seat.
    Me(Vec<Member>),
    /// Another guest: where it listens, its key and its seat.
    Other {
        address: SocketAddr,
        pin: [u8; 32],
        seat: Vec<usize>,
    },
}

/// The most standby guests a host agrees.
const STANDBYS: usize = 2;

/// The standby guests a host agrees, first to last, as hello indexes and
/// where each listens: of the accepted guests that offer, the ones on the
/// lowest ports, at most [`STANDBYS`].
fn standby_ranks(
    offered: &[Option<SocketAddr>],
    members: &[Option<Member>],
) -> Vec<(usize, SocketAddr)> {
    let mut ranks: Vec<(usize, SocketAddr, usize)> = offered
        .iter()
        .zip(members)
        .enumerate()
        .filter_map(|(index, (offer, member))| Some((index, (*offer)?, member.as_ref()?.1[0])))
        .collect();
    ranks.sort_by_key(|&(_, _, port)| port);
    ranks
        .into_iter()
        .take(STANDBYS)
        .map(|(index, address, _)| (index, address))
        .collect()
}

/// What a host's welcome adds for the guest of hello `index`: the lines of
/// the standby guests it agreed, first to last.
fn standby_lines(
    index: usize,
    ranks: &[(usize, SocketAddr)],
    members: &[Option<Member>],
) -> String {
    let mut text = String::new();
    for &(chosen, address) in ranks {
        if index == chosen {
            text.push_str("standby you\n");
            for (other, member) in members.iter().enumerate() {
                if let (true, Some((pin, seat))) = (other != chosen, member) {
                    text.push_str(&format!("guest {} {}\n", hex(pin), port_list(seat)));
                }
            }
        } else {
            let (pin, seat) = members[chosen].as_ref().expect("an accepted guest");
            text.push_str(&format!(
                "standby {address} {} {}\n",
                hex(pin),
                port_list(seat)
            ));
        }
    }
    text
}

/// Why a guest cannot take a standby guest its host agreed: only a
/// guest with one link takes one, it is this guest only if it offered,
/// no seat it names is this guest's or the host's, and a seat or key it
/// names that this guest pinned must be the pinned pair.
fn standby_problem(
    standby: &Standby,
    follows: bool,
    offered: bool,
    own: &[usize],
    host: &[usize],
    pins: &[Member],
) -> Option<String> {
    let members = match standby {
        Standby::Me(guests) => guests.clone(),
        Standby::Other { pin, seat, .. } => vec![(*pin, seat.clone())],
    };
    if !follows {
        return Some("only a guest with one link takes a standby guest".into());
    }
    if matches!(standby, Standby::Me(_)) && !offered {
        return Some("it made this guest the standby guest, which did not offer".into());
    }
    for member in &members {
        let (_, seat) = member;
        if overlap(seat, own) || overlap(seat, host) {
            return Some(format!(
                "it names a guest on ports {}, this guest's or the host's",
                port_list(seat)
            ));
        }
        // A pinned seat keeps its key, and a pinned key its seat.
        let pinned = pins
            .iter()
            .any(|(key, held)| overlap(held, seat) || *key == member.0);
        if pinned && !pins.contains(member) {
            return Some(format!(
                "it names another key for ports {} than this guest pinned",
                port_list(seat)
            ));
        }
    }
    None
}

/// The standby lines of a welcome, after its first line: at most
/// [`STANDBYS`] standby guests, first to last, this guest at most once,
/// no key or seat named twice, and every other standby guest among this
/// one's guests.
fn parse_standby(lines: &str) -> Result<Vec<Standby>, String> {
    let malformed = || "the welcome's standby lines are malformed".to_owned();
    let mut standbys = Vec::new();
    for line in lines.lines() {
        let words: Vec<&str> = line.split(' ').collect();
        if let ["guest", pin, seat] = words[..] {
            let Some(Standby::Me(guests)) = standbys.last_mut() else {
                return Err(malformed());
            };
            guests.push((
                unhex(pin).ok_or_else(malformed)?,
                parse_ports(seat).ok_or_else(malformed)?,
            ));
            continue;
        }
        standbys.push(match words[..] {
            ["standby", "you"] => Standby::Me(Vec::new()),
            ["standby", address, pin, seat] => Standby::Other {
                address: address.parse().map_err(|_| malformed())?,
                pin: unhex(pin).ok_or_else(malformed)?,
                seat: parse_ports(seat).ok_or_else(malformed)?,
            },
            _ => return Err(malformed()),
        });
    }
    let others: Vec<Member> = standbys
        .iter()
        .filter_map(|standby| match standby {
            Standby::Other { pin, seat, .. } => Some((*pin, seat.clone())),
            Standby::Me(_) => None,
        })
        .collect();
    let twice = others.iter().enumerate().any(|(at, (pin, seat))| {
        others[at + 1..]
            .iter()
            .any(|(other, held)| other == pin || overlap(seat, held))
    });
    // This guest, if a standby guest, accepts every other one.
    let unknown = standbys.iter().any(|standby| match standby {
        Standby::Me(guests) => others.iter().any(|other| !guests.contains(other)),
        Standby::Other { .. } => false,
    });
    if standbys.len() > STANDBYS || standbys.len() - others.len() > 1 || twice || unknown {
        return Err(malformed());
    }
    Ok(standbys)
}

/// The delay a room's host chose at setup, and on a host the round trips
/// it chose it from.
struct Agreed {
    delay: u32,
    rtts_us: Vec<u64>,
}

/// The smallest delay from `floor` to `most` that the room's round trips
/// allow at `pace` requests per second: the longest
/// round trip, in requests, and one more for the time a peer takes.
///
/// A guest starts its requests when its welcome arrives, half a round trip
/// after the host sends it; the host starts once the welcome is
/// acknowledged, a round trip after. So a host's entry reaches a guest a
/// round trip after the guest's own clock made it, and a guest's entry
/// reaches another guest through the host two half round trips after it
/// was made, plus the first guest's head start.
fn choose_delay(floor: u32, most: u32, pace: u32, rtts: &[Duration]) -> u32 {
    let longest = rtts.iter().map(Duration::as_micros).max().unwrap_or(0);
    let hz = u128::from(pace);
    let need = u32::try_from((longest * hz).div_ceil(1_000_000)).unwrap_or(u32::MAX);
    need.saturating_add(1).clamp(floor, most)
}

/// The close code of a link once both of its peers hold every entry it
/// carries. It is not 0, which Quinn uses when a connection is dropped
/// without a close.
const DONE: u32 = 2;
/// The close code of a peer that leaves the room before its end.
const LEAVE: u32 = 3;
/// The close code of a guest that drops its link and means to link again.
const DROP: u32 = 4;

/// Whether a guest may link again after its link ended this way: a drop,
/// a close without a code (what Quinn sends for a dropped connection), a
/// lost path or a reset. Not a completed session, a departure, a failure,
/// this peer's own close or a protocol error.
fn rejoinable(error: &quinn::ConnectionError) -> bool {
    match error {
        quinn::ConnectionError::ApplicationClosed(close) => {
            close.error_code == DROP.into() || close.error_code == 0u32.into()
        }
        quinn::ConnectionError::TimedOut | quinn::ConnectionError::Reset => true,
        _ => false,
    }
}

/// Whether the other peer left the room: close code 3.
fn left(error: &quinn::ConnectionError) -> bool {
    matches!(error, quinn::ConnectionError::ApplicationClosed(close)
        if close.error_code == LEAVE.into())
}

/// Why a link ended, as a report gives it: `left` for close code 3,
/// `dropped` for 4, `lost` for the idle timeout, otherwise the error.
fn cause(error: &quinn::ConnectionError) -> String {
    match error {
        quinn::ConnectionError::ApplicationClosed(close) if close.error_code == LEAVE.into() => {
            "left".to_owned()
        }
        quinn::ConnectionError::ApplicationClosed(close) if close.error_code == DROP.into() => {
            "dropped".to_owned()
        }
        quinn::ConnectionError::TimedOut => "lost".to_owned(),
        other => other.to_string(),
    }
}

/// Closes every link with code 1 unless they were taken.
struct Closing(Vec<quinn::Connection>);

impl Drop for Closing {
    fn drop(&mut self) {
        for connection in &self.0 {
            connection.close(1u32.into(), b"failed");
        }
    }
}

struct Departure {
    ports: Vec<usize>,
    held: u32,
    /// `left` for close code 3, `lost` for the idle timeout, otherwise
    /// the link's error.
    cause: String,
}

enum Event {
    /// A link's datagram, or its end. `generation` counts the link's
    /// connections, so a link that a rejoin replaced ignores what its old
    /// connection sent.
    Datagram {
        link: usize,
        generation: u32,
        read: Result<Vec<u8>, quinn::ConnectionError>,
    },
    /// A control message from the peer at the other end of a link.
    Control {
        link: usize,
        generation: u32,
        message: Control,
    },
    /// A guest linking again during the session, with its hello.
    Join(quinn::Connection, quinn::SendStream, Vec<u8>),
}

/// A guest whose link ended, kept in the room for a while to rejoin.
struct Down {
    since: Instant,
    held: u32,
    cause: String,
}

/// A guest that linked again: its ports, the entries of them the host held
/// when the link ended, how long it was gone and why.
struct Rejoined {
    ports: Vec<usize>,
    held: u32,
    down_ms: f64,
    cause: String,
    /// For a guest that lost its state, the request it continued from.
    from: Option<u32>,
}

/// Read a link's datagrams and, in a host-routed room, its control
/// messages, into the session's events.
fn spawn_readers(
    index: usize,
    link: &Link,
    events: &tokio::sync::mpsc::UnboundedSender<Event>,
    relay: bool,
) {
    let generation = link.generation;
    let connection = link.connection.clone();
    let datagrams = events.clone();
    let reader = connection.clone();
    tokio::spawn(async move {
        loop {
            let read = reader.read_datagram().await;
            let end = read.is_err();
            if datagrams
                .send(Event::Datagram {
                    link: index,
                    generation,
                    read: read.map(|datagram| datagram.to_vec()),
                })
                .is_err()
                || end
            {
                break;
            }
        }
    });
    // A host-routed room's links carry control messages: the host's to a
    // guest, and a guest's to the host.
    let control = events.clone();
    tokio::spawn(async move {
        while let Ok(mut stream) = connection.accept_uni().await {
            let Ok(message) = stream.read_to_end(64).await else {
                break;
            };
            let Some(message) = Control::parse(&message).filter(|m| m.sent_by_host() != relay)
            else {
                // Not a message this peer's partner sends: end the link.
                connection.close(1u32.into(), b"control");
                break;
            };
            if control
                .send(Event::Control {
                    link: index,
                    generation,
                    message,
                })
                .is_err()
            {
                break;
            }
        }
    });
}

/// On a host that keeps seats for rejoining guests, take each link a guest
/// opens during the session and pass on its hello.
fn spawn_rejoins(
    endpoint: &quinn::Endpoint,
    events: &tokio::sync::mpsc::UnboundedSender<Event>,
    timeout: Duration,
) {
    let endpoint = endpoint.clone();
    let events = events.clone();
    tokio::spawn(async move {
        while let Some(incoming) = endpoint.accept().await {
            let events = events.clone();
            tokio::spawn(async move {
                let Ok(Ok(connection)) = tokio::time::timeout(timeout, incoming).await else {
                    return;
                };
                let streams = tokio::time::timeout(timeout, connection.accept_bi()).await;
                let Ok(Ok((send, mut recv))) = streams else {
                    connection.close(1u32.into(), b"refused");
                    return;
                };
                match tokio::time::timeout(timeout, recv.read_to_end(SETUP_LIMIT)).await {
                    Ok(Ok(hello)) => {
                        let _ = events.send(Event::Join(connection, send, hello));
                    }
                    _ => connection.close(1u32.into(), b"refused"),
                }
            });
        }
    });
}

/// A control message, on a QUIC stream of its own per message. The host
/// sends the first three to its guests, and a guest the others to its
/// host.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Control {
    /// Run every request before this one, then end.
    Stop(u32),
    /// Run every request before this one, then wait for `Resume`; with a
    /// delay, run the requests from this one on with it.
    Pause(u32, Option<u32>),
    Resume,
    /// This guest knows of the pause before this request.
    Heard(u32),
    /// This guest ran every request before the pause and waits.
    Paused(u32),
    /// This guest asks the host to pause the room for this many ms.
    AskPause(u32),
    /// From this request on, the ports of a seat gone for good are at
    /// rest; up to 4 ports, as a bit set.
    Rest(u32, u8),
}

impl Control {
    fn encode(self) -> Vec<u8> {
        match self {
            Self::Stop(at) => format!("stop {at}\n"),
            Self::Pause(at, None) => format!("pause {at}\n"),
            Self::Pause(at, Some(delay)) => format!("pause {at} delay {delay}\n"),
            Self::Resume => "resume\n".to_owned(),
            Self::Heard(at) => format!("heard {at}\n"),
            Self::Paused(at) => format!("paused {at}\n"),
            Self::AskPause(ms) => format!("ask-pause {ms}\n"),
            Self::Rest(at, ports) => format!(
                "rest {at} ports {}\n",
                port_list(
                    &(0..4)
                        .filter(|port| ports & (1 << port) != 0)
                        .collect::<Vec<_>>()
                )
            ),
        }
        .into_bytes()
    }

    fn parse(message: &[u8]) -> Option<Self> {
        let line = std::str::from_utf8(message).ok()?.strip_suffix('\n')?;
        if line == "resume" {
            return Some(Self::Resume);
        }
        if let Some((at, ports)) = line
            .strip_prefix("rest ")
            .and_then(|rest| rest.split_once(" ports "))
        {
            let ports = parse_ports(ports)?
                .iter()
                .fold(0u8, |set, port| set | 1 << port);
            return Some(Self::Rest(at.parse().ok()?, ports));
        }
        if let Some((at, delay)) = line
            .strip_prefix("pause ")
            .and_then(|rest| rest.split_once(" delay "))
        {
            return Some(Self::Pause(at.parse().ok()?, Some(delay.parse().ok()?)));
        }
        let (word, number) = line.split_once(' ')?;
        let number: u32 = number.parse().ok()?;
        match word {
            "stop" => Some(Self::Stop(number)),
            "pause" => Some(Self::Pause(number, None)),
            "heard" => Some(Self::Heard(number)),
            "paused" => Some(Self::Paused(number)),
            "ask-pause" => Some(Self::AskPause(number)),
            _ => None,
        }
    }

    /// Whether a host sends this message, rather than a guest.
    fn sent_by_host(self) -> bool {
        matches!(
            self,
            Self::Stop(_) | Self::Pause(..) | Self::Resume | Self::Rest(..)
        )
    }
}

/// Send a control message on a new stream, without waiting.
fn send_control(connection: &quinn::Connection, message: Control) {
    send_acked(connection, message, |_| {});
}

/// Send a control message on a new stream, and call `acked` with whether
/// the other peer acknowledged all of it.
fn send_acked(
    connection: &quinn::Connection,
    message: Control,
    acked: impl FnOnce(bool) + Send + 'static,
) {
    let connection = connection.clone();
    tokio::spawn(async move {
        let sent = match connection.open_uni().await {
            Ok(mut stream) => {
                stream.write_all(&message.encode()).await.is_ok()
                    && stream.finish().is_ok()
                    && matches!(stream.stopped().await, Ok(None))
            }
            Err(_) => false,
        };
        if !sent && connection.close_reason().is_none() {
            eprintln!("control message {message:?} was not acknowledged");
        }
        acked(sent);
    });
}

/// The delay each request runs with: `before`, until a raise agreed at a
/// pause takes over from that request on.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Timeline {
    before: u32,
    change: Option<(u32, u32)>,
}

impl Timeline {
    fn delay(self, request: u32) -> u32 {
        match self.change {
            Some((at, delay)) if request >= at => delay,
            _ => self.before,
        }
    }

    /// The entry a request uses, if any: none while the ports are at rest.
    /// After a raise, the requests that the new delay leaves without a
    /// new entry hold the last entry applied before it, as a held
    /// controller would: every entry is used in order, none is skipped or
    /// replayed, and the last one before the raise is held.
    fn entry(self, request: u32) -> Option<u32> {
        let new = request.checked_sub(self.delay(request));
        match self.change {
            Some((at, _)) if request >= at => new.max(at.checked_sub(self.before + 1)),
            _ => new,
        }
    }

    /// The last request count every peer can reach once a peer is gone:
    /// no request needs an entry of its ports past those held.
    fn stop(self, held: u32, fields: u32) -> u32 {
        let before = held.saturating_add(self.before);
        match self.change {
            Some((at, delay)) if before >= at => held.saturating_add(delay).max(at),
            _ => before,
        }
        .min(fields)
    }

    /// How many entries of each port the requests before `stop` use.
    fn needed(self, stop: u32) -> u32 {
        let before = match self.change {
            Some((at, _)) => stop.min(at),
            None => stop,
        };
        let after = match self.change {
            Some((at, delay)) if stop > at => stop - delay.min(stop),
            _ => 0,
        };
        before.saturating_sub(self.before).max(after)
    }
}

/// One peer's session state across its links.
struct Peer<'a> {
    options: &'a PeerOptions,
    /// This peer relays every port between its links: the host, or a
    /// standby guest once it took over.
    relay: bool,
    links: Vec<Link>,
    store: Store,
    stats: Stats,
    /// When each entry of each port arrived on a link, on the host's
    /// clock; 0 for none.
    arrived: [Vec<u64>; 4],
    events: tokio::sync::mpsc::UnboundedReceiver<Event>,
    /// Run every request before this one, then end: agreed by the host
    /// when a guest left.
    stop: Option<u32>,
    /// Each departed guest's ports, how many of their entries this peer
    /// held, and how the link ended.
    departed: Vec<Departure>,
    /// The session's connected ports.
    connected: Vec<usize>,
    /// The agreed pause: run every request before this one, then wait.
    pause: Option<u32>,
    /// On a host, how long the pause lasts once every guest waits.
    pause_ms: u32,
    /// On a host, per link, the guest reported waiting at the pause.
    waiting: Vec<bool>,
    /// On a guest, the host ended the pause.
    resumed: bool,
    /// Where the room paused and resumed, and for how long this peer
    /// waited.
    paused_at: Option<u32>,
    paused_ns: u128,
    /// On a host, when it resumed the room, on the host's clock.
    resumed_us: u64,
    /// The requests this peer has passed the pause check for.
    checked: u32,
    /// The delay of each request, with any change agreed at the pause.
    timeline: Timeline,
    /// The range a host chooses the delay from, and a guest takes it in.
    range: Option<(u32, u32)>,
    /// On a host, the links' round trips when it changed the delay.
    readapt_rtts_us: Vec<u64>,
    /// Seats gone for good whose ports are at rest from a request on, as
    /// the host agreed them.
    rests: Vec<(u32, Vec<usize>)>,
    /// What a guest needs to link again, and where links send events.
    endpoint: quinn::Endpoint,
    contract_text: &'a str,
    contract: &'a Contract,
    ports_connected: [bool; 4],
    tell: tokio::sync::mpsc::UnboundedSender<Event>,
    /// On a host, per link, a guest that may still rejoin.
    down: Vec<Option<Down>>,
    rejoined: Vec<Rejoined>,
    /// On a guest, when its link to the host ended, until it links again.
    lost: Option<Instant>,
    rejoins: u32,
    /// Closes every link with code 1 on an early return.
    closing: Closing,
    /// The machine thread, until the last request, and its states.
    machine: Option<std::sync::mpsc::Sender<Order>>,
    states: std::sync::mpsc::Receiver<Vec<u8>>,
    /// The machine is running a request, so it has no state to give.
    running: bool,
    /// Requests the machine has run.
    done: u32,
    /// Requests run with the entries every peer made: all of them, but on
    /// a peer that runs ahead.
    confirmed: u32,
    /// The first request this peer ran: where it resumed, or 0.
    start: u32,
    /// Guests without state that linked while the machine ran.
    deferred: Vec<(quinn::Connection, quinn::SendStream, Vec<u8>)>,
    /// On a guest, the host's seat, and when and how its link ended for
    /// good, until this peer takes over or links to the standby guest.
    host_seat: Vec<usize>,
    host_lost: Option<(Instant, String)>,
    /// On a standby guest that took over, or a guest that linked to it.
    took_over: Option<serde_json::Value>,
    migrated: Option<serde_json::Value>,
    /// The standby guests the host agreed at setup, first to last.
    standby: Vec<Standby>,
    /// Each key's seat, for a takeover.
    seats: Vec<Member>,
}

/// What the session asks of the machine thread.
enum Order {
    /// Run a request with these ports; with `true`, keep the state after
    /// it to run again from.
    Run(Ports, bool),
    /// Give the state after the last request, encoded.
    State,
    /// Go back to the kept state from before this request, and drop the
    /// ones after it.
    Rewind(u32),
    /// Drop the kept states from before this request.
    Forget(u32),
}

type Ports = [Option<ControllerState>; 4];

/// The machine states a peer that runs ahead may go back to, each under
/// the request it comes before.
struct Kept<S>(BTreeMap<u32, S>);

impl<S> Kept<S> {
    /// Start with the state before the first request.
    fn new(first: u32, state: S) -> Self {
        Self(BTreeMap::from([(first, state)]))
    }

    fn keep(&mut self, before: u32, state: S) {
        self.0.insert(before, state);
    }

    /// The state before this request, once the ones after it are dropped.
    fn rewind(&mut self, request: u32) -> Option<&S> {
        self.0.split_off(&(request + 1));
        self.0.get(&request)
    }

    /// Drop the states before this request.
    fn forget(&mut self, request: u32) {
        self.0 = self.0.split_off(&request);
    }
}

/// What a peer that runs ahead has run past its confirmed requests.
#[derive(Default)]
struct Speculation {
    /// Every request before this one applied the entries every peer made.
    frontier: u32,
    /// From the frontier on, the ports each request run applied.
    used: VecDeque<Ports>,
    rollbacks: u64,
    replayed: u64,
    replay_ns: u128,
    /// Requests first run with a predicted entry.
    predicted: u64,
    /// The most requests run again at once.
    deepest: u32,
    window_stalls: u64,
    window_stall_ns: u128,
}

impl Speculation {
    /// The first request run whose entry for some port is now known and
    /// differs from what it applied. `known` gives a request's entry for a
    /// connected port, or `None` while it has not arrived.
    fn wrong(&self, known: impl Fn(u32, usize) -> Option<ControllerState>) -> Option<u32> {
        (self.frontier..)
            .zip(&self.used)
            .find(|&(request, used)| {
                (0..4).any(|port| {
                    used[port].is_some()
                        && known(request, port).is_some_and(|state| used[port] != Some(state))
                })
            })
            .map(|(request, _)| request)
    }

    /// The requests to run again, from the state before the first wrong
    /// one through the last one run.
    fn rerun(
        &self,
        known: impl Fn(u32, usize) -> Option<ControllerState>,
    ) -> Option<std::ops::Range<u32>> {
        let ran = self.frontier + self.used.len() as u32;
        self.wrong(known).map(|wrong| wrong..ran)
    }

    /// Move the frontier past every request whose entries are all known
    /// and were all applied.
    fn confirm(&mut self, known: impl Fn(u32, usize) -> Option<ControllerState>) {
        while let Some(used) = self.used.front() {
            let backed =
                (0..4).all(|port| used[port].is_none() || known(self.frontier, port) == used[port]);
            if !backed {
                break;
            }
            self.used.pop_front();
            self.frontier += 1;
        }
    }
}

/// On a peer that runs ahead: run again, from the state before it, the
/// first request whose applied entries turned out wrong and every one
/// after it, then confirm what the entries now back.
async fn reconcile(
    peer: &mut Peer<'_>,
    speculation: &mut Speculation,
    digests: &mut [[u8; 32]],
    fields: &mut tokio::sync::mpsc::UnboundedReceiver<([u8; 32], u128)>,
    all: &[usize],
    rest: Ports,
) -> Result<(), String> {
    if let Some(again) = speculation.rerun(|request, port| peer.known(request, port)) {
        debug_assert_eq!(again.end, peer.done);
        let wrong = again.start;
        let started = Instant::now();
        let machine = peer
            .machine
            .clone()
            .expect("the machine runs until the last request");
        machine
            .send(Order::Rewind(wrong))
            .map_err(|_| "the emulation thread stopped")?;
        speculation.rollbacks += 1;
        speculation.deepest = speculation.deepest.max(peer.done - wrong);
        for request in again {
            let (ports, _) = peer.guess(request, all, rest);
            machine
                .send(Order::Run(ports, true))
                .map_err(|_| "the emulation thread stopped")?;
            peer.running = true;
            let (digest, _) = peer.field(fields).await?;
            peer.running = false;
            digests[(request - peer.start) as usize] = digest;
            speculation.used[(request - speculation.frontier) as usize] = ports;
            speculation.replayed += 1;
        }
        speculation.replay_ns += started.elapsed().as_nanos();
    }
    let before = speculation.frontier;
    speculation.confirm(|request, port| peer.known(request, port));
    if speculation.frontier > before {
        peer.machine
            .as_ref()
            .expect("the machine runs until the last request")
            .send(Order::Forget(speculation.frontier))
            .map_err(|_| "the emulation thread stopped")?;
    }
    peer.confirmed = speculation.frontier;
    Ok(())
}

impl Peer<'_> {
    /// Send a link, for each port it carries, the entries the other peer
    /// lacks, up to a window, with this peer's acknowledgements. Fault
    /// injection drops or reorders them here, except for the closing
    /// acknowledgements.
    fn send(&mut self, index: usize, exempt: bool) {
        let options = self.options;
        let link = &mut self.links[index];
        if link.closed.is_some() {
            return;
        }
        link.last = Instant::now();
        let mut cap = link.cap;
        if let Some((ports, from)) = &options.withhold
            && link.recv == *ports
        {
            cap = cap.min(*from);
        }
        let sections: Vec<Section> = link
            .send
            .iter()
            .zip(&link.acked)
            .map(|(&port, &first)| {
                let known = self.store.contiguous(&[port]).min(cap);
                let last = known.max(first).min(first.saturating_add(wire::WINDOW));
                Section {
                    first,
                    pads: (first..last)
                        .map(|entry| self.store.get(port, entry).expect("contiguous"))
                        .collect(),
                }
            })
            .collect();
        let holding: Vec<u32> = link
            .recv
            .iter()
            .map(|&port| self.store.contiguous(&[port]))
            .collect();
        let datagram = wire::encode(link.epoch, &holding, &sections);
        link.sequence += 1;
        if !exempt && wire::dropped(link.sequence ^ link.seed, options.drop) {
            self.stats.dropped += 1;
            return;
        }
        let mut out = vec![datagram];
        if options.reorder && !exempt {
            match link.held.take() {
                Some(earlier) => out.push(earlier),
                None => link.held = out.pop(),
            }
        }
        if options.noise {
            let mut noise = wire::encode(link.epoch, &holding, &sections);
            let first = 9 + holding.len() * 4;
            match link.sequence % 3 {
                0 => noise[1] ^= 1,
                1 => noise.push(0),
                _ => noise[first..first + 4].copy_from_slice(&u32::MAX.to_le_bytes()),
            }
            out.push(noise);
        }
        for datagram in out {
            let bytes = datagram.len() as u64;
            if link.connection.send_datagram(datagram.into()).is_ok() {
                self.stats.sent += 1;
                self.stats.sent_bytes += bytes;
            }
        }
    }

    /// Send again on every link that has sent nothing for 5 ms.
    fn resend(&mut self) {
        for index in 0..self.links.len() {
            if self.links[index].last.elapsed() >= Duration::from_millis(5) {
                self.send(index, false);
            }
        }
    }

    /// Wait up to `wait` for an event, then take every event already
    /// queued. A link that fails ends the session.
    async fn pump(&mut self, wait: Duration) -> Result<(), String> {
        let mut next = match tokio::time::timeout(wait, self.events.recv()).await {
            Ok(Some(event)) => Some(event),
            _ => None,
        };
        while let Some(event) = next {
            self.take(event)?;
            next = self.events.try_recv().ok();
        }
        if !self.running {
            for (connection, send, hello) in std::mem::take(&mut self.deferred) {
                self.join(connection, send, &hello);
            }
        }
        self.recover().await
    }

    /// On a host, give up the seats of guests gone past the rejoin window;
    /// on a guest whose link ended, link again.
    async fn recover(&mut self) -> Result<(), String> {
        for index in 0..self.links.len() {
            if self.down[index]
                .as_ref()
                .is_some_and(|down| down.since.elapsed() > self.options.rejoin)
            {
                let down = self.down[index].take().expect("down");
                self.depart(index, down.held, down.cause);
            }
        }
        if self.lost.is_some() {
            self.rejoin().await?;
        }
        if self.host_lost.is_some() {
            self.migrate().await?;
        }
        Ok(())
    }

    /// On a standby guest once the host is gone: accept the other guests
    /// for up to `window`, but not the earlier standby guests on `passed`,
    /// which did not answer and so do not link either, each holding the
    /// seat its key holds, and relay between them from now on. The lost
    /// host's entries end at the most any guest holds, so the room stops
    /// there; every guest that holds more sends them, as each link carries
    /// the host's ports both ways. A guest that does not link is gone as
    /// well.
    async fn take_over(&mut self, window: Duration, passed: &[Vec<usize>]) {
        let Some((since, cause)) = self.host_lost.take() else {
            return;
        };
        let options = self.options;
        let host = self.host_seat.clone();
        // A seat already at rest is not waited for: it stays at rest.
        let (passed, mut waiting): (Vec<Vec<usize>>, Vec<Vec<usize>>) = self
            .seats
            .iter()
            .map(|(_, seat)| seat.clone())
            .filter(|seat| *seat != host)
            .filter(|seat| !seat.iter().all(|&port| self.rest_from(port).is_some()))
            .partition(|seat| passed.contains(seat));
        let mut links = Vec::new();
        // Per port, the most entries this peer or any linked guest holds.
        let mut most: [u32; 4] = std::array::from_fn(|port| self.store.contiguous(&[port]));
        let deadline = Instant::now() + window;
        while !waiting.is_empty() {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let Ok(Some(incoming)) = tokio::time::timeout(left, self.endpoint.accept()).await
            else {
                break;
            };
            if let Some((link, theirs)) = self.answer_migration(incoming, &waiting, left).await {
                waiting.retain(|seat| *seat != theirs);
                for (most, held) in most.iter_mut().zip(link.1) {
                    *most = (*most).max(held);
                }
                links.push(link.0);
            }
        }
        let generation = self.links[0].generation + 1;
        for (index, link) in links.iter_mut().enumerate() {
            link.seed = (options.seed << 40) ^ ((index as u64 + 1) << 36);
            link.generation = generation;
            spawn_readers(index, link, &self.tell, true);
            self.closing.0.push(link.connection.clone());
        }
        // Later links find the room's seats settled.
        let endpoint = self.endpoint.clone();
        tokio::spawn(async move {
            while let Some(incoming) = endpoint.accept().await {
                incoming.refuse();
            }
        });
        let guests = links.len();
        self.relay = true;
        self.down = links.iter().map(|_| None).collect();
        self.waiting = vec![false; links.len()];
        // Every guest learns of each seat at rest from the new host too.
        for link in &links {
            self.send_rests(link);
        }
        self.links = links;
        // Each lost seat's entries end at the most anyone holds: a peer
        // that ran a request held its entry `request - DELAY`.
        let held_of = |seat: &[usize]| seat.iter().map(|&port| most[port]).min().unwrap_or(0);
        let mut seats = vec![(host, cause)];
        seats.extend(
            passed
                .into_iter()
                .chain(waiting)
                .map(|seat| (seat, "did not link to the new host".to_owned())),
        );
        // A seat at rest whose entries before its switch nobody holds any
        // more ends where they do: no peer can have run past that.
        let fields = options.fields;
        let short: Vec<Vec<usize>> = self
            .rests
            .iter()
            .filter(|(at, seat)| self.timeline.stop(held_of(seat), fields) < *at)
            .map(|(_, seat)| seat.clone())
            .collect();
        seats.extend(short.into_iter().map(|seat| {
            (
                seat,
                "its entries before the switch to rest were lost".to_owned(),
            )
        }));
        let mut lost = Vec::new();
        for (seat, cause) in seats {
            let own = self.store.contiguous(&seat);
            let held = held_of(&seat);
            lost.push(serde_json::json!({
                "ports": seat.iter().map(|port| port + 1).collect::<Vec<_>>(),
                "held": held,
                "own_held": own,
            }));
            self.end_seat(seat, held, cause);
        }
        self.took_over = Some(serde_json::json!({
            "ms": since.elapsed().as_secs_f64() * 1e3,
            "guests": guests,
            "lost": lost,
        }));
    }

    /// Answer one guest linking to the standby guest after the host's
    /// loss: the hello must hold as at setup, say what the guest holds of
    /// each port, and come from a key whose seat is still waiting. With the
    /// link come those counts. Every wait ends by `wait`.
    async fn answer_migration(
        &self,
        incoming: quinn::Incoming,
        waiting: &[Vec<usize>],
        wait: Duration,
    ) -> Option<((Link, [u32; 4]), Vec<usize>)> {
        let deadline = Instant::now() + wait;
        let left = || deadline.saturating_duration_since(Instant::now());
        let options = self.options;
        let connection = tokio::time::timeout(left(), incoming).await.ok()?.ok()?;
        let streams = tokio::time::timeout(left(), connection.accept_bi()).await;
        let Ok(Ok((mut send, mut recv))) = streams else {
            connection.close(1u32.into(), b"refused");
            return None;
        };
        let Ok(Ok(hello)) = tokio::time::timeout(left(), recv.read_to_end(SETUP_LIMIT)).await
        else {
            connection.close(1u32.into(), b"refused");
            return None;
        };
        let pin = identity(&connection);
        let verdict = check_hello(
            &hello,
            self.contract,
            &options.ports,
            &options.delay_word(),
            options.fields,
        )
        .map_err(|reasons| reasons.join("\n"))
        .and_then(|theirs| {
            let Arrival::Migrate(held) = arrival(&hello) else {
                return Err("the room's host was lost: only its guests link now".to_owned());
            };
            if let Some(problem) = seat_problem(&self.seats, pin, &theirs) {
                return Err(problem);
            }
            if !waiting.contains(&theirs) {
                return Err("the seat is not waiting for its guest".to_owned());
            }
            Ok((theirs, held))
        });
        let (text, accepted) = match verdict {
            Ok((theirs, held)) => {
                let epoch = new_epoch(&format!("{:?}", connection.remote_address()));
                let sends: Vec<usize> = self
                    .connected
                    .iter()
                    .copied()
                    .filter(|port| !theirs.contains(port))
                    .collect();
                let text = format!(
                    "welcome ports {} own {} epoch {epoch}\n",
                    port_list(&sends),
                    port_list(&options.ports)
                );
                // The guest sends every port but this peer's, so that the
                // entries of every seat that is gone are pooled here.
                let hears: Vec<usize> = self
                    .connected
                    .iter()
                    .copied()
                    .filter(|port| !options.ports.contains(port))
                    .collect();
                let mut link = Link::new(connection.clone(), epoch, sends, hears);
                // The guest holds what it reported: send it only the rest.
                for (acked, &port) in link.acked.iter_mut().zip(&link.send) {
                    *acked = held[port];
                }
                (text, Some(((link, held), theirs)))
            }
            Err(reason) => (format!("refused\n{reason}\n"), None),
        };
        if send.write_all(text.as_bytes()).await.is_ok() {
            let _ = send.finish();
        }
        let _ = tokio::time::timeout(left(), send.stopped()).await;
        if accepted.is_none() {
            connection.close(1u32.into(), b"refused");
        }
        accepted
    }

    /// On a guest once the host is gone: link to the first standby guest,
    /// as at setup, saying how many entries of each port this peer holds,
    /// until it answers or twice `--timeout-ms` passes, as the standby
    /// guest may find the loss up to an idle timeout later; then to the
    /// next one. The first standby guest takes over at once, for up to
    /// `--timeout-ms`; the next one only after trying the first, and then
    /// for up to twice `--timeout-ms`, as long as the guests try it. The
    /// link then carries every port but the new host's from here, so the
    /// guests pool what they hold of the seats that are gone.
    async fn migrate(&mut self) -> Result<(), String> {
        let Some((since, _)) = self.host_lost else {
            return Ok(());
        };
        let timeout = self.options.timeout;
        let held: [u32; 4] = std::array::from_fn(|port| self.store.contiguous(&[port]));
        let mut problem = "no standby guest".to_owned();
        for rank in 0..self.standby.len() {
            if matches!(self.standby[rank], Standby::Me(_)) {
                // The earlier standby guests did not answer: their seats
                // are not waited for.
                let passed: Vec<Vec<usize>> = self.standby[..rank]
                    .iter()
                    .filter_map(|standby| match standby {
                        Standby::Other { seat, .. } => Some(seat.clone()),
                        Standby::Me(_) => None,
                    })
                    .collect();
                let window = if rank == 0 { timeout } else { timeout * 2 };
                self.take_over(window, &passed).await;
                return Ok(());
            }
            let deadline = Instant::now() + timeout * 2;
            while let Some(left) = deadline.checked_duration_since(Instant::now()) {
                match self.link_successor(rank, held, left.min(timeout)).await {
                    Ok(mut link) => {
                        link.seed = self.links[0].seed;
                        link.generation = self.links[0].generation + 1;
                        spawn_readers(0, &link, &self.tell, false);
                        self.closing.0.push(link.connection.clone());
                        self.links[0] = link;
                        self.host_lost = None;
                        self.migrated = Some(serde_json::json!({
                            "ms": since.elapsed().as_secs_f64() * 1e3,
                            "held": held,
                            "standby": rank,
                        }));
                        return Ok(());
                    }
                    // A refusal is final; a standby guest that does not
                    // answer may still be finding the host's loss.
                    Err((true, refused)) => {
                        return Err(format!("could not link to the room's new host: {refused}"));
                    }
                    Err((false, unanswered)) => {
                        problem = unanswered;
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
            }
        }
        Err(format!("could not link to the room's new host: {problem}"))
    }

    /// One try at linking to standby guest `rank`, waiting up to `wait`
    /// for the handshake; an error says whether it refused this peer.
    async fn link_successor(
        &self,
        rank: usize,
        held: [u32; 4],
        wait: Duration,
    ) -> Result<Link, (bool, String)> {
        self.try_successor(rank, held, wait)
            .await
            .map_err(|problem| {
                let refused = problem.starts_with("refused: ");
                (refused, problem)
            })
    }

    async fn try_successor(
        &self,
        rank: usize,
        held: [u32; 4],
        wait: Duration,
    ) -> Result<Link, String> {
        let options = self.options;
        let Standby::Other {
            address: target,
            pin: standby_pin,
            seat,
        } = &self.standby[rank]
        else {
            unreachable!("a guest that follows another agreed standby guest");
        };
        let target = *target;
        let ends = Instant::now() + wait;
        let left = || ends.saturating_duration_since(Instant::now());
        let connecting = self
            .endpoint
            .connect(target, "pinch64-peer")
            .map_err(|error| error.to_string())?;
        let connection = tokio::time::timeout(left(), connecting)
            .await
            .map_err(|_| format!("the handshake with {target} timed out"))?
            .map_err(|error| match error {
                quinn::ConnectionError::ConnectionClosed(close)
                    if close.error_code == quinn::TransportErrorCode::CONNECTION_REFUSED =>
                {
                    format!("refused: {target} takes no more links")
                }
                error => format!("the handshake failed: {error}"),
            })?;
        let refuse = |reason: String| {
            connection.close(1u32.into(), b"refused");
            reason
        };
        let (mut send, mut recv) = connection
            .open_bi()
            .await
            .map_err(|error| refuse(format!("the peer closed the link: {error}")))?;
        // The agreed standby guest's key holds its seat.
        if identity(&connection) != Some(*standby_pin) {
            return Err(refuse(format!(
                "the peer at {target}: its key is not the agreed standby guest's"
            )));
        }
        let you = seat.clone();
        let message = hello(
            self.contract_text,
            &options.ports,
            &you,
            &options.delay_word(),
            options.fields,
            Shows::default(),
            Arrival::Migrate(held),
        );
        send.write_all(&message)
            .await
            .map_err(|error| refuse(format!("the peer closed the link: {error}")))?;
        send.finish()
            .map_err(|error| refuse(format!("the peer closed the link: {error}")))?;
        // Once the hello is sent the standby guest may count this peer as
        // linked: its answer gets the full `--timeout-ms`.
        let answer = tokio::time::timeout(options.timeout, recv.read_to_end(SETUP_LIMIT))
            .await
            .map_err(|_| refuse("no answer in time".into()))?
            .map_err(|error| refuse(format!("reading the answer: {error}")))?;
        let text =
            String::from_utf8(answer).map_err(|_| refuse("the answer is not text".into()))?;
        if let Some(reasons) = text.strip_prefix("refused\n") {
            return Err(refuse(format!(
                "refused: the peer at {target} refused this peer:\n{}",
                reasons.trim_end()
            )));
        }
        let words: Vec<&str> = text.trim_end().split(' ').collect();
        let welcome = match words[..] {
            ["welcome", "ports", remote, "own", own, "epoch", epoch] => parse_ports(remote)
                .zip(parse_ports(own))
                .zip(epoch.parse::<u64>().ok()),
            _ => None,
        };
        let ((remote, own), epoch) =
            welcome.ok_or_else(|| refuse("the answer is malformed".into()))?;
        // It sends every other port now, and its own are its key's seat.
        let others: Vec<usize> = self
            .connected
            .iter()
            .copied()
            .filter(|port| !options.ports.contains(port))
            .collect();
        if own != you || remote != others {
            return Err(refuse(format!(
                "the peer at {target} answers for ports {} with {}",
                port_list(&own),
                port_list(&remote)
            )));
        }
        let sends: Vec<usize> = self
            .connected
            .iter()
            .copied()
            .filter(|port| !you.contains(port))
            .collect();
        Ok(Link::new(connection, epoch, sends, remote))
    }

    /// Link to the host again, as at setup, until the rejoin window ends;
    /// at least once.
    async fn rejoin(&mut self) -> Result<(), String> {
        let Some(since) = self.lost else {
            return Ok(());
        };
        loop {
            match admit(
                &self.endpoint,
                self.options,
                self.contract_text,
                self.contract,
                self.ports_connected,
                None,
                &mut Terms::default(),
            )
            .await?
            {
                Ok(mut links) => {
                    let mut link = links.pop().expect("a guest links to its host");
                    link.seed = self.links[0].seed;
                    link.generation = self.links[0].generation + 1;
                    spawn_readers(0, &link, &self.tell, false);
                    self.closing.0.push(link.connection.clone());
                    self.links[0] = link;
                    self.lost = None;
                    self.rejoins += 1;
                    return Ok(());
                }
                Err(refusal) if since.elapsed() >= self.options.rejoin => {
                    return Err(format!("could not link to the host again: {refusal}"));
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
    }

    /// On a host, answer a guest that links again during the session: the
    /// hello must hold as at setup, for the seat of a guest whose link
    /// ended within the rejoin window, before any stop or pause.
    fn join(&mut self, connection: quinn::Connection, mut send: quinn::SendStream, hello: &[u8]) {
        let options = self.options;
        // A guest without state needs the machine's state between
        // requests.
        let fresh = hello_is_fresh(hello);
        let pin = identity(&connection);
        // Only a key that holds a seat waits for the machine's state. A
        // link queued while a host's invitations were open may hold any
        // other key; it is refused below.
        let seated = options.pins.iter().any(|(held, _)| Some(*held) == pin);
        if fresh && seated && self.running {
            self.deferred.push((connection, send, hello.to_vec()));
            return;
        }
        let verdict = check_hello(
            hello,
            self.contract,
            &options.ports,
            &options.delay_word(),
            options.fields,
        )
        .map_err(|reasons| reasons.join("\n"))
        .and_then(|theirs| match seat_problem(&options.pins, pin, &theirs) {
            Some(problem) => Err(problem),
            None if matches!(arrival(hello), Arrival::Migrate(_)) => {
                Err("the room's host is here: nobody takes over".to_owned())
            }
            None => Ok(theirs),
        })
        .and_then(|theirs| {
            let index = self
                .links
                .iter()
                .position(|link| link.recv == theirs)
                .ok_or("the room has no such seat")?;
            let waiting = self.down[index]
                .as_ref()
                .is_some_and(|down| down.since.elapsed() <= options.rejoin);
            if !waiting || self.stop.is_some() || self.pause.is_some() {
                return Err("the seat is not waiting for its guest".to_owned());
            }
            if fresh && self.machine.is_none() {
                return Err("the room has ended".to_owned());
            }
            Ok((index, theirs))
        });
        let text = match verdict {
            Ok((index, theirs)) => {
                // The machine's state after its last request, and every
                // entry of the guest's own ports held: the guest's store
                // holds each port's entries from the first, and the
                // requests from that state need the last DELAY of them.
                let resume = fresh.then(|| {
                    let machine = self.machine.as_ref().expect("checked above");
                    machine.send(Order::State).expect("the machine runs");
                    let snapshot = self.states.recv().expect("the machine gives its state");
                    let start = self.done;
                    let first = self.store.contiguous(&theirs);
                    let own = theirs
                        .iter()
                        .flat_map(|&port| (0..first).map(move |entry| (port, entry)))
                        .map(|(port, entry)| {
                            let pad = self.store.get(port, entry).expect("contiguous");
                            (port, entry, ControllerState::from(pad))
                        })
                        .collect();
                    Resume {
                        start,
                        first,
                        own,
                        snapshot,
                    }
                });
                let down = self.down[index].take().expect("down");
                let epoch = new_epoch(&format!("{:?}", connection.remote_address()));
                let mut link = Link::new(
                    connection.clone(),
                    epoch,
                    self.links[index].send.clone(),
                    theirs,
                );
                link.seed = self.links[index].seed;
                link.generation = self.links[index].generation + 1;
                let mut text = format!(
                    "welcome ports {} own {} epoch {epoch}\n",
                    port_list(&link.send),
                    port_list(&options.ports)
                )
                .into_bytes();
                if let Some(resume) = &resume {
                    text.extend(resume.encode());
                }
                self.rejoined.push(Rejoined {
                    ports: link.recv.clone(),
                    held: down.held,
                    down_ms: down.since.elapsed().as_secs_f64() * 1e3,
                    cause: down.cause,
                    from: resume.as_ref().map(|resume| resume.start),
                });
                spawn_readers(index, &link, &self.tell, true);
                self.closing.0.push(connection.clone());
                // A rejoining guest learns of every seat now at rest.
                self.send_rests(&link);
                self.links[index] = link;
                text
            }
            Err(reason) => format!("refused\n{reason}\n").into_bytes(),
        };
        tokio::spawn(async move {
            if send.write_all(&text).await.is_ok() {
                let _ = send.finish();
            }
            if text.starts_with(b"refused") {
                let _ = tokio::time::timeout(Duration::from_secs(2), send.stopped()).await;
                connection.close(1u32.into(), b"refused");
            }
        });
    }

    /// Handle an event; a relaying peer passes new entries on at once.
    fn take(&mut self, event: Event) -> Result<(), String> {
        let from = match event {
            Event::Control {
                link,
                generation,
                message,
            } => {
                if self.links[link].generation != generation {
                    return Ok(());
                }
                return self.control(link, message);
            }
            Event::Join(connection, send, hello) => {
                self.join(connection, send, &hello);
                return Ok(());
            }
            Event::Datagram { link, .. } => link,
        };
        if self.handle(event)? && self.relay {
            for index in (0..self.links.len()).filter(|&index| index != from) {
                self.send(index, false);
            }
        }
        Ok(())
    }

    fn control(&mut self, from: usize, message: Control) -> Result<(), String> {
        match message {
            // A stop comes from what the host holds, so no peer can have run
            // past it.
            Control::Stop(stop) if stop < self.confirmed => {
                return Err(format!(
                    "the stop at {stop} arrived after this peer ran past it"
                ));
            }
            Control::Stop(stop) => {
                self.stop = Some(self.stop.map_or(stop, |earlier| earlier.min(stop)));
            }
            // A peer that runs ahead does not wait for the entries a
            // pause withholds, so it cannot keep one.
            Control::Pause(..) | Control::AskPause(_) if self.options.rollback.is_some() => {
                return Err("a pause, which a peer that runs ahead does not take".into());
            }
            // The host withholds what would let this peer pass the pause
            // until the pause has arrived, so a late one is a fault.
            Control::Pause(at, _) if at < self.checked => {
                return Err(format!(
                    "the pause at {at} arrived after this peer passed it"
                ));
            }
            Control::Pause(at, delay) if self.pause.is_none() && self.paused_at.is_none() => {
                // A guest takes only a raise, within the range it offered
                // at setup.
                if let Some(delay) = delay
                    && (delay <= self.timeline.before
                        || !self.range.is_some_and(|(_, most)| delay <= most))
                {
                    return Err(format!(
                        "the host changed the delay to {delay}, not a raise within the range this peer offered"
                    ));
                }
                self.timeline.change = delay.map(|delay| (at, delay));
                self.pause = Some(at);
                send_control(&self.links[0].connection, Control::Heard(at));
            }
            Control::Resume => self.resumed = true,
            // Even after a stop ended the pause, the guest needs what was
            // withheld to reach the stop.
            Control::Heard(_) => {
                if let Some(link) = self.links.get_mut(from) {
                    link.cap = u32::MAX;
                }
            }
            Control::Paused(at) if self.pause == Some(at) => {
                if let Some(waiting) = self.waiting.get_mut(from) {
                    *waiting = true;
                }
            }
            Control::AskPause(ms) => self.agree_pause(ms, None),
            // The host holds back no entry this peer needs before the
            // switch, and none after it arrives: a peer that ran the
            // request already got entries the departed seat never made.
            Control::Rest(at, set) => {
                let ports: Vec<usize> = (0..4).filter(|port| set & (1 << port) != 0).collect();
                // A guest that links again is told every switch again.
                if self.rests.contains(&(at, ports.clone())) {
                    return Ok(());
                }
                if at > self.options.fields
                    || ports.iter().any(|port| self.options.ports.contains(port))
                {
                    return Err(format!(
                        "a switch to rest at {at}, past the end or of this peer's own ports"
                    ));
                }
                // A guest that resumed past the switch took it with the
                // host's state; one that ran past it did not.
                if self.start <= at && at < self.confirmed {
                    return Err(format!(
                        "the switch to rest at {at} arrived after this peer ran past it"
                    ));
                }
                self.rests.push((at, ports));
            }
            _ => {}
        }
        Ok(())
    }

    /// On a host, agree one pause for the room: before a request P that
    /// no peer has passed the pause check for. A peer passes that check
    /// for request `r` once it has run request `r - 1`, which needs entry
    /// `r - 1 - DELAY` of every port outside its seat, and those reach a
    /// guest only through this host. If the host holds entries `0..c` of
    /// some such port, the peer can be at most inside request `c + DELAY`,
    /// so P is one past that for every seat, and no earlier than this
    /// host's own next check. Until a guest reports that it knows of the
    /// pause, the host sends it no entry from `P - 1 - DELAY` on, so it
    /// cannot finish request `P - 1` and pass the check for P. Every
    /// peer can reach P, since each keeps making its own entries until
    /// then.
    fn agree_pause(&mut self, ms: u32, delay: Option<u32>) {
        let options = self.options;
        if self.pause.is_some()
            || self.paused_at.is_some()
            || self.stop.is_some()
            || !self.rests.is_empty()
            || self.down.iter().any(Option::is_some)
        {
            return;
        }
        let connected = &self.connected;
        let seats = std::iter::once(&options.ports).chain(self.links.iter().map(|link| &link.recv));
        let at = seats
            .map(|seat| {
                connected
                    .iter()
                    .filter(|port| !seat.contains(port))
                    .map(|&port| self.store.contiguous(&[port]))
                    .min()
                    .unwrap_or(0)
            })
            .max()
            .unwrap_or(0)
            .saturating_add(self.timeline.before + 1)
            .max(self.checked);
        if at >= options.fields {
            return;
        }
        self.pause = Some(at);
        self.pause_ms = ms;
        self.timeline.change = delay.map(|delay| (at, delay));
        self.waiting = vec![false; self.links.len()];
        let cap = at.saturating_sub(self.timeline.before + 1);
        for link in self.links.iter_mut().filter(|link| link.closed.is_none()) {
            link.cap = cap;
            send_control(&link.connection, Control::Pause(at, delay));
        }
    }

    /// On a host that chooses the delay, choose it again from the links'
    /// round trips now, and agree a pause to raise it if it needs to. A
    /// room raises its delay once, at its one pause. It does not lower
    /// it: every entry already sent is scheduled for its request, and a
    /// lower delay would have to skip or merge some.
    fn readapt(&mut self) {
        let Some((floor, most)) = self.range else {
            return;
        };
        let rtts: Vec<Duration> = self
            .links
            .iter()
            .filter(|link| link.closed.is_none())
            .map(|link| link.connection.rtt())
            .collect();
        let delay = self.timeline.before;
        let chosen = choose_delay(floor, most, self.options.pace, &rtts);
        if chosen > delay {
            self.agree_pause(0, Some(chosen));
            if self.timeline.change.is_some() {
                self.readapt_rtts_us = rtts.iter().map(|rtt| rtt.as_micros() as u64).collect();
            }
        }
    }

    /// Wait at the agreed pause until the host resumes the room. The host
    /// waits for every remaining guest to report, then for the pause's
    /// length, then resumes them all. A stop at or before the pause ends
    /// the wait with no resume.
    async fn hold(&mut self, at: u32) -> Result<(), String> {
        let started = Instant::now();
        // Entries stay withheld from a guest until it has heard of the
        // pause, even after a stop, so that it never passes a pause it
        // has not heard of.
        let stopped = |peer: &mut Self| {
            let stopped = peer.stop.is_some_and(|stop| stop <= at);
            if stopped {
                peer.pause = None;
            }
            stopped
        };
        if self.relay {
            while !(0..self.links.len())
                .all(|index| self.waiting[index] || self.links[index].closed.is_some())
            {
                if stopped(self) {
                    return Ok(());
                }
                if started.elapsed() > self.options.timeout * 2 {
                    return Err(format!("a guest did not reach the pause at {at} in time"));
                }
                self.pump(Duration::from_millis(5)).await?;
                self.resend();
            }
            let resume = Instant::now() + Duration::from_millis(u64::from(self.pause_ms));
            while let Some(left) = resume.checked_duration_since(Instant::now()) {
                if stopped(self) {
                    return Ok(());
                }
                self.pump(left.min(Duration::from_millis(5))).await?;
                self.resend();
            }
            self.resumed_us = now_us();
            for link in self.links.iter().filter(|link| link.closed.is_none()) {
                send_control(&link.connection, Control::Resume);
            }
        } else {
            send_control(&self.links[0].connection, Control::Paused(at));
            while !self.resumed {
                if stopped(self) {
                    return Ok(());
                }
                self.pump(Duration::from_millis(5)).await?;
                self.resend();
            }
        }
        self.pause = None;
        self.paused_at = Some(at);
        self.paused_ns = started.elapsed().as_nanos();
        Ok(())
    }

    /// Wait for the emulation thread's field while serving every link.
    async fn field(
        &mut self,
        fields: &mut tokio::sync::mpsc::UnboundedReceiver<([u8; 32], u128)>,
    ) -> Result<([u8; 32], u128), String> {
        loop {
            tokio::select! {
                done = fields.recv() => return done.ok_or_else(|| "the emulation thread stopped".into()),
                event = self.events.recv() => {
                    if let Some(event) = event {
                        self.take(event)?;
                    }
                    self.recover().await?;
                    self.resend();
                }
                () = tokio::time::sleep(Duration::from_millis(5)) => self.resend(),
            }
        }
    }

    /// Apply one datagram or a link's end. Datagrams from another epoch or
    /// that fail the format's checks are counted and dropped; an entry
    /// that contradicts one already held ends the session.
    fn handle(&mut self, event: Event) -> Result<bool, String> {
        let Event::Datagram {
            link: index,
            generation,
            read,
        } = event
        else {
            return Ok(false);
        };
        if self.links[index].generation != generation {
            // From a connection that a rejoin replaced.
            return Ok(false);
        }
        let fields = self.options.fields;
        let relay = self.relay;
        let rejoin = !self.options.rejoin.is_zero();
        let datagram = match read {
            Ok(datagram) => datagram,
            Err(quinn::ConnectionError::ApplicationClosed(close))
                if close.error_code == DONE.into() =>
            {
                // The other peer held every entry of this link.
                let link = &mut self.links[index];
                link.acked.fill(fields);
                link.closed = Some(true);
                return Ok(false);
            }
            Err(error) if !relay => {
                if rejoin && rejoinable(&error) {
                    // Link again from the session's next wait.
                    self.lost.get_or_insert_with(Instant::now);
                    return Ok(false);
                }
                // The host left or was lost: take over, or link to the
                // guest that does, from the session's next wait. Only once.
                let standing_by = !self.standby.is_empty();
                // Nobody would end a pause the lost host agreed: the
                // guests fail instead.
                if standing_by
                    && self.took_over.is_none()
                    && self.migrated.is_none()
                    && self.pause.is_none()
                    && (rejoinable(&error) || left(&error))
                {
                    self.host_lost
                        .get_or_insert_with(|| (Instant::now(), cause(&error)));
                    return Ok(false);
                }
                let link = &mut self.links[index];
                link.closed = Some(false);
                return Err(format!(
                    "the link to ports {} ended: {error}",
                    port_list(&link.recv)
                ));
            }
            Err(error) => {
                let link = &mut self.links[index];
                link.closed = Some(false);
                // After a takeover a link carries the pooled seats as well
                // as its guest's, and only that guest holds some of them:
                // no stop is safe, so the room fails.
                if self.took_over.is_some() {
                    return Err(format!(
                        "a guest was lost after the host: the link to ports {} ended: {error}",
                        port_list(&link.recv)
                    ));
                }
                let held = self.store.contiguous(&link.recv);
                let cause = cause(&error);
                // A guest that may come back keeps its seat for the rejoin
                // window: no peer can run past its missing entries
                // meanwhile, and each waits that much longer for them.
                if rejoin && rejoinable(&error) && self.stop.is_none() && self.pause.is_none() {
                    self.down[index] = Some(Down {
                        since: Instant::now(),
                        held,
                        cause,
                    });
                } else {
                    self.depart(index, held, cause);
                }
                return Ok(false);
            }
        };
        let link = &mut self.links[index];
        let mut arrived = false;
        let decoded = wire::decode(
            &datagram,
            link.epoch,
            link.send.len(),
            link.recv.len(),
            fields,
        );
        match decoded {
            Err(_) => self.stats.rejected += 1,
            Ok(Received { holding, sections }) => {
                self.stats.received += 1;
                // The trial trusts its peers' acknowledgements: one that
                // claims more than was sent would skip entries.
                for (acked, held) in link.acked.iter_mut().zip(holding) {
                    *acked = (*acked).max(held);
                }
                let now = now_us();
                for (&port, section) in link.recv.iter().zip(sections) {
                    for (entry, pad) in (section.first..).zip(section.pads) {
                        if self.store.insert(port, entry, pad)? {
                            self.arrived[port][entry as usize] = now;
                            arrived = true;
                        } else {
                            self.stats.stale += 1;
                        }
                    }
                }
            }
        }
        Ok(arrived)
    }

    /// A guest left or was lost for good. Every other peer can run each
    /// request whose entries of its ports this host holds, and none can
    /// run further with them: from there its ports are at rest, or with
    /// `--end-on-leave` the room stops there.
    fn depart(&mut self, index: usize, held: u32, cause: String) {
        let ports = self.links[index].recv.clone();
        if self.options.end_on_leave {
            self.end_seat(ports, held, cause);
            return;
        }
        let at = self.timeline.stop(held, self.options.fields);
        self.departed.push(Departure {
            ports: ports.clone(),
            held,
            cause,
        });
        self.rests.push((at, ports.clone()));
        let set = ports.iter().fold(0u8, |set, port| set | 1 << port);
        for (other, down) in self.links.iter().zip(&self.down) {
            if other.closed.is_some() || down.is_some() {
                continue;
            }
            let acked = other.rest_acked.clone();
            send_acked(&other.connection, Control::Rest(at, set), move |sent| {
                if sent {
                    acked.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
            });
        }
    }

    /// The peer on these ports is gone for good, holding entries up to
    /// `held`: stop the room where they end and tell every remaining guest.
    fn end_seat(&mut self, ports: Vec<usize>, held: u32, cause: String) {
        let fields = self.options.fields;
        self.departed.push(Departure { ports, held, cause });
        let stop = self.timeline.stop(held, fields);
        let stop = self.stop.map_or(stop, |earlier| earlier.min(stop));
        self.stop = Some(stop);
        // Each remaining guest acknowledges the stop's stream; its link
        // stays open until then.
        for (other, down) in self.links.iter().zip(&self.down) {
            if other.closed.is_some() || down.is_some() {
                continue;
            }
            let acked = other.stop_acked.clone();
            send_acked(&other.connection, Control::Stop(stop), move |sent| {
                if sent {
                    acked.fetch_min(stop, std::sync::atomic::Ordering::Relaxed);
                }
            });
        }
    }

    /// A connected port's entry for a request, as this peer knows it: rest
    /// before the first entry and once the port's seat is gone for good,
    /// or `None` while the entry has not arrived.
    fn known(&self, request: u32, port: usize) -> Option<ControllerState> {
        match self.timeline.entry(request) {
            None => Some(ControllerState::default()),
            Some(_) if self.rest_from(port).is_some_and(|rest| request >= rest) => {
                Some(ControllerState::default())
            }
            Some(entry) => self.store.get(port, entry).map(ControllerState::from),
        }
    }

    /// The ports a request applies on a peer that runs ahead: each one's
    /// known entry, or else a prediction, the port's last entry held in
    /// order; and whether any was predicted.
    fn guess(&self, request: u32, all: &[usize], rest: Ports) -> (Ports, bool) {
        let mut ports = rest;
        let mut guessed = false;
        for &port in all {
            ports[port] = Some(self.known(request, port).unwrap_or_else(|| {
                guessed = true;
                self.store
                    .contiguous(&[port])
                    .checked_sub(1)
                    .and_then(|entry| self.store.get(port, entry))
                    .map(ControllerState::from)
                    .unwrap_or_default()
            }));
        }
        (ports, guessed)
    }

    /// The request from which this port is at rest, if its seat is gone
    /// for good and the room went on.
    fn rest_from(&self, port: usize) -> Option<u32> {
        self.rests
            .iter()
            .find(|(_, ports)| ports.contains(&port))
            .map(|&(at, _)| at)
    }

    /// Tell a guest every switch to rest so far, on its stream each; the
    /// guest acknowledges each.
    fn send_rests(&self, link: &Link) {
        for (at, ports) in &self.rests {
            let set = ports.iter().fold(0u8, |set, port| set | 1 << port);
            let acked = link.rest_acked.clone();
            send_acked(&link.connection, Control::Rest(*at, set), move |sent| {
                if sent {
                    acked.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
            });
        }
    }

    /// Both peers of the link hold every entry it carries that the
    /// session uses: all of them, or after a stop those the stop's last
    /// request needs; of a port at rest, those the requests before its
    /// rest need. A departed peer's link counts as complete; one that
    /// may still rejoin only once both peers hold those entries.
    fn complete(&self, index: usize) -> bool {
        let link = &self.links[index];
        let needed = |port: usize| match (self.stop, self.rest_from(port)) {
            (Some(stop), Some(rest)) => self.timeline.needed(stop.min(rest)),
            (Some(end), None) | (None, Some(end)) => self.timeline.needed(end),
            (None, None) => self.options.fields,
        };
        // A host keeps a link open until its guest has the latest stop and
        // every switch to rest.
        let told = !self.relay
            || link.closed == Some(true)
            || (self.stop.is_none_or(|stop| {
                link.stop_acked.load(std::sync::atomic::Ordering::Relaxed) == stop
            }) && link.rest_acked.load(std::sync::atomic::Ordering::Relaxed)
                >= self.rests.len());
        (link.closed == Some(false) && self.down[index].is_none())
            || (told
                && link
                    .send
                    .iter()
                    .zip(&link.acked)
                    .all(|(&port, &acked)| acked >= needed(port))
                && link
                    .recv
                    .iter()
                    .all(|&port| self.store.contiguous(&[port]) >= needed(port)))
    }
}

async fn peer_session(mut options: PeerOptions) -> Result<ExitCode, String> {
    LATENCY_US.store(options.latency_us, std::sync::atomic::Ordering::Relaxed);
    let bytes = std::fs::read(&options.image).map_err(|error| error.to_string())?;
    let script_text = std::fs::read_to_string(&options.script).map_err(|e| e.to_string())?;
    let script = Script::parse(&script_text)
        .map_err(|error| format!("{}: {error}", options.script.display()))?;
    let mut contract_text =
        std::fs::read_to_string(&options.contract).map_err(|error| error.to_string())?;
    let mut contract = Contract::parse(&contract_text)?;
    let connected = script.ports_at(0).map(|port| port.is_some());
    // The contract file is this peer's own: its program, ports and
    // timeline lines must describe the session it runs. The core, host and
    // other lines are taken from the file as written.
    let program = pinch64_core::CartridgeImage::from_bytes(bytes.clone())
        .map_err(|error| format!("{}: {error}", options.image.display()))?
        .sha256();
    let lines: Vec<&str> = contract_text.lines().collect();
    let expected = [
        format!("program {}", hex(&program)),
        format!(
            "ports {}",
            (1..=4)
                .filter(|&port| connected[port - 1])
                .map(|port| port.to_string())
                .collect::<Vec<_>>()
                .join(" ")
        ),
        format!("timeline delay {}", options.delay),
    ];
    for line in &expected {
        if !lines.contains(&line.as_str()) {
            eprintln!("{}: has no line `{line}`", options.contract.display());
            return Ok(ExitCode::from(2));
        }
    }
    // Ports connect and disconnect only at agreed boundaries, which the
    // trial does not exchange.
    if let Some(entry) = (1..options.fields)
        .find(|&entry| script.ports_at(u64::from(entry)).map(|port| port.is_some()) != connected)
    {
        eprintln!("the script changes which ports are connected at entry {entry}");
        return Ok(ExitCode::from(2));
    }
    let started = Instant::now();
    let Room {
        endpoint,
        links,
        mut resume,
        bound,
        agreed,
        standby,
    } = match setup(&options, &contract_text, &contract, connected).await? {
        Ok(room) => room,
        Err(refusal) => {
            eprintln!("{refusal}");
            return Ok(ExitCode::from(1));
        }
    };
    // A key bound by its invitation holds its seat from now on, as a
    // pinned one does: a guest that rejoins needs no invitation.
    let invited = bound.len();
    options.pins.extend(bound);
    // The room runs with the delay its host chose, and so does its
    // contract; later hellos state it as a fixed delay.
    let mut delay_rtts_us = Vec::new();
    let range = options.delay_auto.map(|most| (options.delay, most));
    if let Some(agreed) = agreed {
        contract_text = contract_text.replace(
            &format!("timeline delay {}", options.delay),
            &format!("timeline delay {}", agreed.delay),
        );
        contract = Contract::parse(&contract_text)?;
        options.delay = agreed.delay;
        options.delay_auto = None;
        delay_rtts_us = agreed.rtts_us;
    }
    let setup_ns = started.elapsed().as_nanos();
    // The room driver tells a refusal from a later failure by this line.
    println!("booted");
    // Any early return from here on closes every link with code 1, so
    // that no peer mistakes it for a completed session.
    let closing = Closing(links.iter().map(|link| link.connection.clone()).collect());
    let (tell, events) = tokio::sync::mpsc::unbounded_channel();
    for (index, link) in links.iter().enumerate() {
        spawn_readers(index, link, &tell, options.relay);
    }
    if options.relay && !options.rejoin.is_zero() {
        spawn_rejoins(&endpoint, &tell, options.timeout);
    }
    let fields = options.fields;
    let down = links.iter().map(|_| None).collect();
    // The machine runs on its own thread, so that this one keeps serving
    // the links during a field. Between requests it can also give its
    // state to a guest that lost its own.
    let (to_machine, requests) = std::sync::mpsc::channel::<Order>();
    let (machine_done, mut done_fields) = tokio::sync::mpsc::unbounded_channel();
    let (give_state, states) = std::sync::mpsc::channel::<Vec<u8>>();
    let state_bytes = resume.as_ref().map(|resume| resume.snapshot.len());
    let restore = resume
        .as_mut()
        .map(|resume| std::mem::take(&mut resume.snapshot));
    let keep = options.rollback.is_some();
    let first = resume.as_ref().map_or(0, |resume| resume.start);
    let machine = std::thread::spawn(move || {
        let ended = machine_thread(
            bytes,
            restore,
            give_state,
            requests,
            machine_done,
            keep,
            first,
        );
        // The session sees only that the thread stopped; say why here.
        if let Err(error) = &ended {
            eprintln!("the emulation thread: {error}");
        }
        ended
    });
    let restored = match &resume {
        Some(_) => match states.recv() {
            Ok(digest) => Some(hex(&digest)),
            Err(_) => {
                let error = machine.join().map_err(|_| "the emulation thread failed")?;
                return Err(error
                    .err()
                    .unwrap_or_else(|| "the state was not restored".into()));
            }
        },
        None => None,
    };
    let start = resume.as_ref().map_or(0, |resume| resume.start);
    // A guest's invitation names the seat of the host's key.
    let host_seat = match &links[..] {
        [host] if !options.relay => options
            .pins
            .iter()
            .find(|(pin, _)| identity(&host.connection) == Some(*pin))
            .map(|(_, seat)| seat.clone())
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let mut peer = Peer {
        options: &options,
        relay: options.relay,
        links,
        store: Store::new(fields),
        stats: Stats::default(),
        arrived: std::array::from_fn(|_| vec![0; fields as usize]),
        events,
        stop: None,
        departed: Vec::new(),
        connected: (0..4).filter(|&port| connected[port]).collect(),
        pause: None,
        pause_ms: 0,
        waiting: Vec::new(),
        resumed: false,
        paused_at: None,
        paused_ns: 0,
        resumed_us: 0,
        checked: 0,
        timeline: Timeline {
            before: options.delay,
            change: None,
        },
        range,
        readapt_rtts_us: Vec::new(),
        rests: Vec::new(),
        endpoint: endpoint.clone(),
        contract_text: &contract_text,
        contract: &contract,
        ports_connected: connected,
        tell,
        down,
        rejoined: Vec::new(),
        lost: None,
        rejoins: 0,
        closing,
        machine: Some(to_machine),
        states,
        running: false,
        done: start,
        confirmed: start,
        start,
        deferred: Vec::new(),
        host_seat,
        host_lost: None,
        took_over: None,
        migrated: None,
        seats: {
            // The keys whose seats a takeover checks: the pinned ones and
            // those the agreed standby guests brought.
            let mut seats = options.pins.clone();
            let learned = standby.iter().flat_map(|standby| match standby {
                Standby::Me(guests) => guests.clone(),
                Standby::Other { pin, seat, .. } => vec![(*pin, seat.clone())],
            });
            for member in learned {
                if !seats.contains(&member) {
                    seats.push(member);
                }
            }
            seats
        },
        standby,
    };
    // A guest may try every standby guest in turn after the host's loss.
    let standbys = if peer.relay { 0 } else { peer.standby.len() };
    let rest = at_rest(&script);
    // A resuming guest takes its own entries the host held, and makes the
    // ones the host lacked before its first request.
    if let Some(resume) = &resume {
        for &(port, entry, state) in &resume.own {
            if !options.ports.contains(&port) {
                return Err(format!("the host's state holds port {} entries", port + 1));
            }
            // This peer made them from its script before it restarted.
            let made = script.ports_at(u64::from(entry))[port].unwrap_or_default();
            if Pad::from(state) != Pad::from(made) {
                return Err(format!(
                    "the host holds another entry {entry} for port {}",
                    port + 1
                ));
            }
            peer.store.insert(port, entry, Pad::from(state))?;
        }
        for entry in resume.first..start {
            let own = script.ports_at(u64::from(entry));
            for &port in &options.ports {
                peer.store
                    .insert(port, entry, Pad::from(own[port].unwrap_or_default()))?;
            }
        }
        peer.checked = start;
    }
    let all: Vec<usize> = (0..4).filter(|&port| connected[port]).collect();
    // A resuming guest made nothing before its start.
    let mut produced = vec![0; start as usize];
    let mut digests = Vec::with_capacity(fields as usize);
    let mut speculation = Speculation {
        frontier: start,
        ..Speculation::default()
    };
    // Pacing: request `anchor.1` is due at `anchor.0`.
    let mut anchor = (Instant::now(), start);
    let mut left = None;
    let mut left_acked = false;
    'requests: for request in start..fields {
        if peer.stop.is_some_and(|stop| request >= stop) {
            break;
        }
        // A guest that resumes past the change takes it at its first
        // request.
        if let Some((at, latency)) = options.latency_change
            && request >= at
        {
            LATENCY_US.store(latency, std::sync::atomic::Ordering::Relaxed);
        }
        if let Some(every) = options.readapt
            && peer.relay
            && request > 0
            && request % every == 0
            && peer.pause.is_none()
            && peer.paused_at.is_none()
        {
            peer.readapt();
        }
        if options.pause_at == Some(request) {
            if peer.relay {
                peer.agree_pause(options.pause_ms, None);
            } else {
                send_control(
                    &peer.links[0].connection,
                    Control::AskPause(options.pause_ms),
                );
            }
        }
        if peer.pause == Some(request) {
            peer.hold(request).await?;
            if peer.stop.is_some_and(|stop| request >= stop) {
                break;
            }
            // Pacing starts again from the resume: this request is due now.
            anchor = (Instant::now(), request);
        }
        peer.checked = request + 1;
        if options.vanish_at == Some(request) {
            // Go silent without closing, as a crashed or disconnected
            // peer would: the host finds it by the idle timeout.
            println!("vanished {request}");
            std::process::exit(0);
        }
        if options.restart_at == Some(request) {
            // Lose the link and the state, as a guest that crashes or
            // restarts would; the room driver starts this peer again.
            peer.links[0].connection.close(DROP.into(), b"restart");
            let _ = tokio::time::timeout(
                Duration::from_secs(1) + options.linger(),
                endpoint.wait_idle(),
            )
            .await;
            // Datagrams still held back by an injected latency go out too.
            tokio::time::sleep(options.linger()).await;
            println!("restarting {request}");
            std::process::exit(0);
        }
        if options.drop_at == Some(request) {
            // Lose the link, as a failing network path would, and link
            // again after a while; the session goes on from here.
            peer.links[0].connection.close(DROP.into(), b"drop");
            peer.lost = Some(Instant::now());
            tokio::time::sleep(Duration::from_millis(options.drop_ms.into())).await;
            peer.rejoin().await?;
        }
        if options.leave_at == Some(request) {
            // Leave once the host holds every entry this peer made, so
            // that the room's stop does not depend on timing.
            // A host leaves once every guest holds them.
            let waited = Instant::now();
            let held = |peer: &Peer| {
                peer.links
                    .iter()
                    .filter(|link| link.closed.is_none())
                    .all(|link| {
                        link.send
                            .iter()
                            .zip(&link.acked)
                            .all(|(port, &acked)| !options.ports.contains(port) || acked >= request)
                    })
            };
            while !held(&peer) && waited.elapsed() < options.timeout {
                peer.resend();
                peer.pump(Duration::from_millis(5)).await?;
            }
            left_acked = held(&peer);
            left = Some(request);
            break;
        }
        if options.pace > 0 {
            let due = anchor.0
                + Duration::from_nanos(
                    u64::from(request - anchor.1) * 1_000_000_000 / u64::from(options.pace),
                );
            if Instant::now() > due + Duration::from_millis(1) {
                peer.stats.late += 1;
            }
            while let Some(left) = due.checked_duration_since(Instant::now()) {
                peer.pump(left.min(Duration::from_millis(5))).await?;
                peer.resend();
            }
        }
        // This request's own entries exist once the request starts.
        let own = script.ports_at(u64::from(request));
        for &port in &options.ports {
            peer.store
                .insert(port, request, Pad::from(own[port].unwrap_or_default()))?;
        }
        // A resumed guest made the entries the host held before it exited.
        let held = resume.as_ref().is_some_and(|resume| request < resume.first);
        produced.push(if held { 0 } else { now_us() });
        for index in 0..peer.links.len() {
            peer.send(index, false);
        }
        let ports = if let Some(window) = options.rollback {
            reconcile(
                &mut peer,
                &mut speculation,
                &mut digests,
                &mut done_fields,
                &all,
                rest,
            )
            .await?;
            // Run no further ahead of the confirmed requests than the window.
            let waited = Instant::now();
            let mut stalled = false;
            while request - speculation.frontier >= window {
                stalled = true;
                if peer.stop.is_some_and(|stop| request >= stop) {
                    break;
                }
                if waited.elapsed() > options.longest_wait(standbys) {
                    eprintln!(
                        "no entry to confirm request {} arrived in time",
                        speculation.frontier
                    );
                    return Ok(ExitCode::from(1));
                }
                peer.pump(Duration::from_millis(5)).await?;
                peer.resend();
                reconcile(
                    &mut peer,
                    &mut speculation,
                    &mut digests,
                    &mut done_fields,
                    &all,
                    rest,
                )
                .await?;
            }
            if stalled {
                speculation.window_stalls += 1;
                speculation.window_stall_ns += waited.elapsed().as_nanos();
            }
            if peer.stop.is_some_and(|stop| request >= stop) {
                break;
            }
            let (ports, guessed) = peer.guess(request, &all, rest);
            speculation.predicted += u64::from(guessed);
            speculation.used.push_back(ports);
            ports
        } else {
            match peer.timeline.entry(request) {
                None => rest,
                Some(entry) => {
                    let waited = Instant::now();
                    let mut stalled = false;
                    // A port at rest needs no entry from its rest on.
                    let live = |peer: &Peer, port: usize| {
                        peer.rest_from(port).is_none_or(|rest| request < rest)
                    };
                    while all
                        .iter()
                        .any(|&port| live(&peer, port) && peer.store.get(port, entry).is_none())
                    {
                        stalled = true;
                        if peer.stop.is_some_and(|stop| request >= stop) {
                            // The wait for the departed peer's entry ends here.
                            let ns = waited.elapsed().as_nanos();
                            peer.stats.stalls += 1;
                            peer.stats.stall_ns += ns;
                            peer.stats.longest_stall_ns = peer.stats.longest_stall_ns.max(ns);
                            continue 'requests;
                        }
                        if waited.elapsed() > options.longest_wait(standbys) {
                            eprintln!("no entry {entry} of every port arrived in time");
                            return Ok(ExitCode::from(1));
                        }
                        peer.pump(Duration::from_millis(5)).await?;
                        peer.resend();
                    }
                    if stalled {
                        let ns = waited.elapsed().as_nanos();
                        peer.stats.stalls += 1;
                        peer.stats.stall_ns += ns;
                        peer.stats.longest_stall_ns = peer.stats.longest_stall_ns.max(ns);
                    }
                    let mut ports = rest;
                    for &port in &all {
                        ports[port] = if live(&peer, port) {
                            peer.store.get(port, entry).map(ControllerState::from)
                        } else {
                            Some(ControllerState::default())
                        };
                    }
                    ports
                }
            }
        };
        peer.machine
            .as_ref()
            .expect("the machine runs until the last request")
            .send(Order::Run(ports, keep))
            .map_err(|_| "the emulation thread stopped")?;
        peer.running = true;
        let (digest, ns) = peer.field(&mut done_fields).await?;
        peer.running = false;
        peer.done = request + 1;
        if !keep {
            peer.confirmed = peer.done;
        }
        digests.push(digest);
        peer.stats.run_ns += ns;
    }
    // A peer that runs ahead waits until every request it ran is
    // confirmed, short of a stop the room agreed, which may arrive
    // meanwhile: the requests past it are dropped.
    if keep {
        let waited = Instant::now();
        loop {
            let end = peer
                .stop
                .map_or(fields, |stop| stop.min(fields))
                .max(peer.confirmed);
            if peer.done > end {
                digests.truncate((end - start) as usize);
                speculation
                    .used
                    .truncate((end - speculation.frontier) as usize);
                peer.done = end;
            }
            reconcile(
                &mut peer,
                &mut speculation,
                &mut digests,
                &mut done_fields,
                &all,
                rest,
            )
            .await?;
            if speculation.frontier >= peer.done {
                break;
            }
            if waited.elapsed() > options.longest_wait(standbys) {
                eprintln!(
                    "no entry to confirm request {} arrived in time",
                    speculation.frontier
                );
                return Ok(ExitCode::from(1));
            }
            peer.pump(Duration::from_millis(5)).await?;
            peer.resend();
        }
    }
    // Keep sending until every link's other peer holds every entry, and
    // keep acknowledging until this peer has every entry of every link. A
    // link closes with code DONE only once both of its peers hold every
    // entry it carries, so that close stands in for an acknowledgement
    // lost on the way.
    let finishing = Instant::now();
    let links = peer.links.len();
    let finished = |peer: &Peer| left.is_some() || (0..links).all(|index| peer.complete(index));
    // A departure near the end is found only by the idle timeout, so wait
    // as long as an entry may.
    while !finished(&peer) && finishing.elapsed() < options.longest_wait(standbys) {
        peer.resend();
        if peer.pump(Duration::from_millis(5)).await.is_err() {
            break;
        }
    }
    // The machine stays until here, for a guest that restarts near the
    // end to take its state.
    peer.machine = None;
    machine
        .join()
        .map_err(|_| "the emulation thread failed")??;
    let complete = if left.is_some() {
        left_acked
    } else {
        finished(&peer)
    };
    // Acknowledge the end a few more times, without fault injection: the
    // other peers may still wait for it.
    for _ in 0..if left.is_some() { 0 } else { 3 } {
        for index in 0..links {
            peer.send(index, true);
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let reports: Vec<serde_json::Value> = peer
        .links
        .iter()
        .map(|link| {
            serde_json::json!({
                "sends": link.send.iter().map(|port| port + 1).collect::<Vec<_>>(),
                "hears": link.recv.iter().map(|port| port + 1).collect::<Vec<_>>(),
                "rtt_us": link.connection.rtt().as_micros() as u64,
                "lost_packets": link.connection.stats().path.lost_packets,
            })
        })
        .collect();
    peer.closing.0.clear();
    for link in &peer.links {
        if link.closed.is_none() {
            let code = match left {
                Some(_) => LEAVE,
                None if complete => DONE,
                None => 1,
            };
            link.connection.close(code.into(), b"done");
        }
    }
    let _ = tokio::time::timeout(
        Duration::from_secs(1) + options.linger(),
        endpoint.wait_idle(),
    )
    .await;
    // Datagrams still held back by an injected latency go out too.
    tokio::time::sleep(options.linger()).await;
    let stats = &peer.stats;
    let arrived: serde_json::Map<String, serde_json::Value> = (0..4)
        .filter(|&port| connected[port] && !options.ports.contains(&port))
        .map(|port| ((port + 1).to_string(), peer.arrived[port].clone().into()))
        .collect();
    let rests: Vec<serde_json::Value> = peer
        .rests
        .iter()
        .map(|(at, ports)| {
            let ports: Vec<usize> = ports.iter().map(|port| port + 1).collect();
            serde_json::json!([at, ports])
        })
        .collect();
    let mut report = serde_json::json!({
        "relay": options.relay,
        "ports": options.ports.iter().map(|port| port + 1).collect::<Vec<_>>(),
        "links": reports,
        "delay": options.delay,
        "delay_change": peer.timeline.change,
        "readapt_rtts_us": peer.readapt_rtts_us,
        "fields": options.fields,
        "pace_hz": options.pace,
        "setup_ms": setup_ns as f64 / 1e6,
        "sent_datagrams": stats.sent,
        "sent_bytes": stats.sent_bytes,
        "dropped_datagrams": stats.dropped,
        "received_datagrams": stats.received,
        "rejected_datagrams": stats.rejected,
        "stale_entries": stats.stale,
        "stalls": stats.stalls,
        "stall_ms": stats.stall_ns as f64 / 1e6,
        "longest_stall_ms": stats.longest_stall_ns as f64 / 1e6,
        "late_requests": stats.late,
        "run_ms": stats.run_ns as f64 / 1e6,
        "complete": complete,
        "stopped_at": peer.stop,
        "paused_at": peer.paused_at,
        "paused_ms": peer.paused_ns as f64 / 1e6,
        "resumed_us": peer.resumed_us,
        "left_at": left,
        "started_at": start,
        "state_bytes": state_bytes,
        "restored_digest": restored,
        "took_over": peer.took_over,
        "migrated": peer.migrated,
        "rejoins": peer.rejoins,
        "invited": invited,
        "delay_rtts_us": delay_rtts_us,
        "rejoined": peer.rejoined.iter().map(|rejoin| serde_json::json!({
            "ports": rejoin.ports.iter().map(|port| port + 1).collect::<Vec<_>>(),
            "held": rejoin.held,
            "down_ms": rejoin.down_ms,
            "from": rejoin.from,
            "cause": rejoin.cause,
        })).collect::<Vec<_>>(),
        "departed": peer.departed.iter().map(|departure| serde_json::json!({
            "ports": departure.ports.iter().map(|port| port + 1).collect::<Vec<_>>(),
            "held": departure.held,
            "cause": departure.cause,
        })).collect::<Vec<_>>(),
        "produced_us": produced,
        "arrived_us": arrived,
        "digests": digests.iter().map(|digest| hex(digest)).collect::<Vec<_>>(),
    });
    report["rests"] = rests.into();
    // The agreed standby guests, first to last: this peer, or where the
    // other one listens.
    report["standby"] = peer
        .standby
        .iter()
        .map(|standby| match standby {
            Standby::Me(_) => "this peer".to_owned(),
            Standby::Other { address, .. } => address.to_string(),
        })
        .collect::<Vec<_>>()
        .into();
    if let Some(window) = options.rollback {
        report["rollback"] = serde_json::json!({
            "window": window,
            "confirmed": speculation.frontier,
            "predicted_requests": speculation.predicted,
            "rollbacks": speculation.rollbacks,
            "replayed_requests": speculation.replayed,
            "replay_ms": speculation.replay_ns as f64 / 1e6,
            "deepest": speculation.deepest,
            "window_stalls": speculation.window_stalls,
            "window_stall_ms": speculation.window_stall_ns as f64 / 1e6,
        });
    }
    println!("{report}");
    Ok(if complete {
        ExitCode::SUCCESS
    } else {
        eprintln!("the session ended before every link's peers held all of its entries");
        ExitCode::from(1)
    })
}

/// Percentiles of a latency sample, in milliseconds.
fn summary(mut sample: Vec<f64>) -> serde_json::Value {
    if sample.is_empty() {
        return serde_json::Value::Null;
    }
    sample.sort_by(f64::total_cmp);
    let at = |share: f64| sample[((sample.len() - 1) as f64 * share).round() as usize];
    serde_json::json!({
        "entries": sample.len(),
        "p50_ms": at(0.5),
        "p95_ms": at(0.95),
        "max_ms": at(1.0),
    })
}

/// A peer process the room driver started, with its output read on its
/// own thread so that no pipe fills.
struct Child {
    process: std::process::Child,
    output: std::thread::JoinHandle<(String, String)>,
}

/// Start one peer; for a listening peer, read the address it bound and
/// then the invitations it gives.
fn start(
    command: &mut Command,
    listens: bool,
    invitations: usize,
) -> Result<(Child, Option<String>, Vec<String>), String> {
    let mut process = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| error.to_string())?;
    let mut stdout = std::io::BufReader::new(process.stdout.take().expect("piped"));
    let mut stderr = process.stderr.take().expect("piped");
    let mut address = None;
    if listens {
        let mut line = String::new();
        std::io::BufRead::read_line(&mut stdout, &mut line).map_err(|e| e.to_string())?;
        let line = line.trim();
        address = line
            .strip_prefix("listening ")
            .or_else(|| line.strip_prefix("standby "))
            .map(str::to_owned);
    }
    let mut codes = Vec::new();
    for _ in 0..invitations {
        let mut line = String::new();
        std::io::BufRead::read_line(&mut stdout, &mut line).map_err(|e| e.to_string())?;
        match line.trim().strip_prefix("invitation ") {
            Some(code) => codes.push(code.to_owned()),
            None => break,
        }
    }
    let output = std::thread::spawn(move || {
        let (mut out, mut error) = (String::new(), String::new());
        let _ = std::io::Read::read_to_string(&mut stdout, &mut out);
        let _ = std::io::Read::read_to_string(&mut stderr, &mut error);
        (out, error)
    });
    Ok((Child { process, output }, address, codes))
}

/// A seat's ports as a report lists them, from 1.
fn ports_json(seat: &str) -> Vec<serde_json::Value> {
    parse_ports(seat)
        .unwrap_or_default()
        .iter()
        .map(|port| (port + 1).into())
        .collect()
}

/// Run a room of peers on IPv4 loopback, or IPv6 loopback with --ipv6, and
/// compare them with the plain run.
fn room(args: &[String]) -> Result<ExitCode, String> {
    let mut args = args.iter();
    let mut directory = None;
    let mut extra: Vec<String> = Vec::new();
    let mut seats = String::from("1/2,3,4");
    let mut topology = String::from("routed");
    let mut case = String::from("ok");
    let mut noise = false;
    let mut listen = "127.0.0.1:0";
    let mut fields = 0u32;
    let mut delay = 2u32;
    let mut depart_at: Option<u32> = None;
    let mut pause_ms = 300u32;
    let mut rejoin_ms = 1000u32;
    let mut drop_ms: Option<u32> = None;
    let mut invited = false;
    let mut delay_auto: Option<u32> = None;
    let mut readapt: Option<u32> = None;
    let mut end_on_leave = false;
    let mut rollback: Option<u32> = None;
    let mut positional = Vec::new();
    while let Some(arg) = args.next() {
        let name = arg.as_str();
        match name {
            "--work" => directory = Some(PathBuf::from(value(&mut args, name)?)),
            "--seats" => seats = value(&mut args, name)?.into(),
            "--topology" => topology = value(&mut args, name)?.into(),
            "--case" => case = value(&mut args, name)?.into(),
            "--fields" => fields = number(value(&mut args, name)?, name)?,
            "--delay" => delay = number(value(&mut args, name)?, name)?,
            "--depart-at" => depart_at = Some(number(value(&mut args, name)?, name)?),
            "--pause-ms" => pause_ms = number(value(&mut args, name)?, name)?,
            "--rejoin-ms" => rejoin_ms = number(value(&mut args, name)?, name)?,
            "--drop-ms" => drop_ms = Some(number(value(&mut args, name)?, name)?),
            "--drop" | "--timeout-ms" | "--pace-hz" | "--latency-ms" | "--jitter-ms"
            | "--latency-change" => {
                extra.push(arg.clone());
                extra.push(value(&mut args, name)?.into());
            }
            "--reorder" => extra.push(arg.clone()),
            "--noise" => noise = true,
            "--invited" => invited = true,
            "--delay-auto" => delay_auto = Some(number(value(&mut args, name)?, name)?),
            "--readapt" => readapt = Some(number(value(&mut args, name)?, name)?),
            "--end-on-leave" => end_on_leave = true,
            "--rollback" => rollback = Some(number(value(&mut args, name)?, name)?),
            "--ipv6" => listen = "[::1]:0",
            _ if name.starts_with("--") => {
                // An option given as --name=value may hold a secret.
                let name = name.split('=').next().unwrap_or(name);
                return Err(format!("unknown option {name}"));
            }
            _ => positional.push(arg.clone()),
        }
    }
    let [image, script_path, contract] = <[String; 3]>::try_from(positional)
        .map_err(|_| "usage: room IMAGE SCRIPT CONTRACT --work DIR --fields N [options]")?;
    let directory = directory.ok_or("room: --work DIR is required")?;
    if fields == 0 {
        return Err("room: --fields is required".into());
    }
    let mut seats: Vec<String> = seats.split('/').map(str::to_owned).collect();
    let peers = seats.len();
    if !(2..=4).contains(&peers) {
        return Err("room: --seats gives 2 to 4 peers' ports, as 1/2,3/4".into());
    }
    let routed = match topology.as_str() {
        "routed" => true,
        "direct" => false,
        _ => return Err("room: --topology is routed or direct".into()),
    };
    let cases = [
        "ok",
        "guest-key",
        "host-key",
        "other-contract",
        "other-delay",
        "port-overlap",
        "seat-swap",
        "guest-leaves",
        "guest-vanishes",
        "guest-pauses",
        "host-pauses",
        "guest-drops",
        "guest-drops-late",
        "guest-restarts",
        "host-leaves",
        "host-vanishes",
        "host-vanishes-unevenly",
        "standby-vanishes",
        "invite-expired",
        "invite-wrong",
        "invite-reused",
        "invite-forged",
    ];
    if !cases.contains(&case.as_str()) {
        return Err(format!("room: --case is one of {cases:?}"));
    }
    // Two peers that both swap agree with each other: no peer is left to
    // see the swap.
    if case == "seat-swap" && peers < 3 {
        return Err("room: seat-swap needs three or more peers".into());
    }
    // Only a host-routed host agrees a stop for the room, or keeps a seat
    // for a guest to rejoin. A guest that drops past the rejoin window
    // departs.
    let host_loss = matches!(
        case.as_str(),
        "host-leaves" | "host-vanishes" | "host-vanishes-unevenly" | "standby-vanishes"
    );
    // The host withholds its last entries from the standby guest, and the
    // last guest vanishes with it: the remaining guest holds more of both
    // seats than the standby guest.
    let uneven = case == "host-vanishes-unevenly";
    if uneven && peers != 4 {
        return Err("room: host-vanishes-unevenly needs four peers".into());
    }
    // The first standby guest vanishes with the host, and the second one
    // takes over.
    let standby_lost = case == "standby-vanishes";
    if standby_lost && peers < 3 {
        return Err("room: standby-vanishes needs three or more peers".into());
    }
    let departing = host_loss
        || matches!(
            case.as_str(),
            "guest-leaves" | "guest-vanishes" | "guest-drops-late"
        );
    let pausing = matches!(case.as_str(), "guest-pauses" | "host-pauses");
    let dropping = matches!(
        case.as_str(),
        "guest-drops" | "guest-drops-late" | "guest-restarts"
    );
    if (departing || pausing || dropping) && !routed {
        return Err(format!("room: {case} needs --topology routed"));
    }
    if depart_at.is_some() && !departing && !dropping {
        return Err(
            "room: --depart-at needs a case where a guest leaves, vanishes or drops".into(),
        );
    }
    let leave_at = depart_at.unwrap_or(fields / 2);
    if (departing || dropping) && (leave_at == 0 || leave_at >= fields) {
        return Err("room: --depart-at is 1 to --fields - 1".into());
    }
    // A late guest tries to link again just after its seat is given up;
    // another stays away for less than the window.
    let drop_ms = drop_ms.unwrap_or(if case == "guest-drops-late" {
        rejoin_ms + 100
    } else {
        rejoin_ms / 3
    });
    if dropping && (case == "guest-drops-late") != (drop_ms > rejoin_ms) {
        return Err(
            "room: --drop-ms is within --rejoin-ms for guest-drops, past it for guest-drops-late"
                .into(),
        );
    }
    // Invited guests show the host's invitations in place of pinned keys.
    // A faulty guest's invitation expired, has another secret, is another
    // guest's or names another host's key.
    let invite_case = case.starts_with("invite-");
    let invited = invited || invite_case;
    if invited
        && (!routed
            || matches!(
                case.as_str(),
                "guest-key"
                    | "host-key"
                    | "other-contract"
                    | "other-delay"
                    | "port-overlap"
                    | "seat-swap"
            ))
    {
        return Err(
            "room: --invited needs --topology routed, and a case without a pinned key's refusal"
                .into(),
        );
    }
    // Only a host-routed host chooses the delay; a restarted guest cannot
    // follow it.
    let paced = extra
        .windows(2)
        .any(|pair| pair[0] == "--pace-hz" && pair[1] != "0");
    if delay_auto.is_some() && (!routed || !paced || case == "guest-restarts") {
        return Err(
            "room: --delay-auto needs --topology routed and --pace-hz, and not guest-restarts"
                .into(),
        );
    }
    // A peer takes the last of each, as the room passes them on.
    let last = |flag: &str| {
        extra
            .windows(2)
            .filter(|pair| pair[0] == flag)
            .filter_map(|pair| pair[1].parse::<u64>().ok())
            .next_back()
            .unwrap_or(0)
    };
    let mut changed = 0;
    for pair in extra
        .windows(2)
        .filter(|pair| pair[0] == "--latency-change")
    {
        changed = pair[1]
            .split_once(':')
            .and_then(|(at, latency)| Some((at.parse::<u32>().ok()?, latency.parse::<u64>().ok()?)))
            .filter(|&(at, _)| at < fields)
            .ok_or("room: --latency-change is REQUEST:MS, the request before --fields")?
            .1;
    }
    if readapt == Some(0) {
        return Err("room: --readapt is 1 or more".into());
    }
    let held_back = last("--latency-ms")
        .max(changed)
        .saturating_add(last("--jitter-ms"));
    if held_back > 500 {
        return Err(
            "room: --latency-ms or --latency-change and --jitter-ms up to 500 ms together".into(),
        );
    }
    // The host changes the delay at the room's one pause; it keeps no
    // seat for a guest to rejoin, and does not leave.
    if readapt.is_some() && (delay_auto.is_none() || pausing || dropping || host_loss) {
        return Err(
            "room: --readapt needs --delay-auto, and not a case where a peer pauses, drops or the host is lost"
                .into(),
        );
    }
    // Every peer runs ahead, so none pauses, links again or leaves; the
    // cases refused at setup run as before.
    if rollback.is_some_and(|window| !(1..=60).contains(&window)) {
        return Err("room: --rollback is 1 to 60".into());
    }
    if rollback.is_some()
        && (readapt.is_some()
            || end_on_leave
            || !matches!(
                case.as_str(),
                "ok" | "guest-key"
                    | "host-key"
                    | "other-contract"
                    | "other-delay"
                    | "port-overlap"
                    | "invite-expired"
                    | "invite-wrong"
                    | "invite-reused"
                    | "invite-forged"
            ))
    {
        return Err(
            "room: --rollback runs ok and the cases refused at setup, without --readapt or --end-on-leave"
                .into(),
        );
    }
    if case == "invite-reused" && peers < 3 {
        return Err("room: invite-reused needs three or more peers".into());
    }
    let mut codes: Vec<String> = Vec::new();
    // The secrets guests show, some of them altered.
    let mut presented: Vec<String> = Vec::new();
    let me = std::env::current_exe().map_err(|error| error.to_string())?;
    let mut pins = Vec::new();
    let names: Vec<String> = (0..peers)
        .map(|index| format!("peer{index}"))
        .chain([String::from("stranger")])
        .collect();
    for name in &names {
        let output = Command::new(&me)
            .arg("keygen")
            .arg(directory.join(name))
            .output()
            .map_err(|error| error.to_string())?;
        if !output.status.success() {
            return Err(format!("keygen {name} failed"));
        }
        pins.push(String::from_utf8_lossy(&output.stdout).trim().to_owned());
    }
    // The faulty peer of each refusal case is the last one; of a host's
    // loss, the host. The next peer stands by to take over from it.
    let faulty = if host_loss { 0 } else { peers - 1 };
    let standby = 1;
    // The guest that takes over from it: the first standby guest, or the
    // second when the first is lost too.
    let taker = if standby_lost { 2 } else { standby };
    let faulty_contract = directory.join("faulty.contract");
    let text = std::fs::read_to_string(&contract).map_err(|error| error.to_string())?;
    let faulty_text = match case.as_str() {
        "other-contract" => text.replace("\ntiming exact 1\n", "\ntiming fast 1\n"),
        // The faulty peer's own contract agrees with its delay, so another
        // peer is the one to refuse.
        "other-delay" => text.replace(
            &format!("\ntimeline delay {delay}"),
            &format!("\ntimeline delay {}", delay + 1),
        ),
        _ => text,
    };
    std::fs::write(&faulty_contract, faulty_text).map_err(|error| error.to_string())?;
    // Each key is bound to the seat the room gave it.
    let bound = seats.clone();
    if case == "port-overlap" {
        seats[faulty] = seats[0].clone();
    }
    // The faulty peer and the one before it each claim the other's seat:
    // together they still own every port once.
    if case == "seat-swap" {
        seats.swap(faulty, faulty - 1);
    }
    // A peer that claims another seat holds an invitation altered to agree
    // with its claim, so it passes its own checks and the other peers must
    // refuse it.
    let mut claimed = seats.clone();
    if case == "port-overlap" {
        claimed[0] = bound[faulty].clone();
    }
    let mut children: Vec<Child> = Vec::new();
    let mut faulty_args: Vec<std::ffi::OsString> = Vec::new();
    let mut addresses: Vec<String> = Vec::new();
    // Where each guest that offers to stand by listens.
    let mut offer_addresses: Vec<Option<String>> = vec![None; peers];
    for (index, ports) in seats.iter().enumerate() {
        let is_faulty = index == faulty && case != "ok";
        let mut command = Command::new(&me);
        command.arg("peer");
        let keys = if is_faulty && case == "guest-key" {
            peers
        } else {
            index
        };
        command.arg("--keys").arg(directory.join(&names[keys]));
        let view = if seats[index] == bound[index] {
            &bound
        } else {
            &claimed
        };
        for other in (0..peers).filter(|&other| other != index && !invited) {
            // The faulty peer pins a stranger in place of the first peer.
            let pin = if is_faulty && case == "host-key" && other == 0 {
                &pins[peers]
            } else {
                &pins[other]
            };
            command.args(["--peer-pin", &format!("{pin}@{}", view[other])]);
        }
        command.arg("--contract");
        if is_faulty {
            command.arg(&faulty_contract);
        } else {
            command.arg(&contract);
        }
        let peer_delay = if is_faulty && case == "other-delay" {
            delay + 1
        } else {
            delay
        };
        if invited && index > 0 {
            let mut code = codes[index - 1].clone();
            if is_faulty {
                code = match case.as_str() {
                    "invite-reused" => codes[0].clone(),
                    // The last digit of the secret.
                    "invite-wrong" => {
                        let last = if code.ends_with('0') { '1' } else { '0' };
                        code.pop();
                        code.push(last);
                        code
                    }
                    "invite-forged" => code.replace(&pins[0], &pins[peers]),
                    _ => code,
                };
            }
            presented.extend(code.rsplit('/').next().map(str::to_owned));
            command.args(["--invite", &code]);
        } else {
            command.args(["--ports", ports]);
        }
        if invited && index == 0 {
            for (guest, seat) in seats.iter().enumerate().skip(1) {
                let ttl = if guest == faulty && case == "invite-expired" {
                    "@1"
                } else {
                    ""
                };
                command.args(["--issue", &format!("{seat}{ttl}")]);
            }
        }
        command.args([
            "--fields",
            &fields.to_string(),
            "--delay",
            &peer_delay.to_string(),
            "--seed",
            &index.to_string(),
        ]);
        command.args(&extra);
        if let Some(most) = delay_auto {
            command.args(["--delay-auto", &most.to_string()]);
        }
        if let Some(every) = readapt
            && index == 0
        {
            command.args(["--readapt", &every.to_string()]);
        }
        if end_on_leave && index == 0 {
            command.arg("--end-on-leave");
        }
        if let Some(window) = rollback {
            command.args(["--rollback", &window.to_string()]);
        }
        if noise && index == peers - 1 {
            command.arg("--noise");
        }
        let pauser = if case == "host-pauses" { 0 } else { faulty };
        if pausing && index == pauser {
            command.args([
                "--pause-at",
                &(fields / 2).to_string(),
                "--pause-ms",
                &pause_ms.to_string(),
            ]);
        }
        if dropping {
            command.args(["--rejoin-ms", &rejoin_ms.to_string()]);
            if is_faulty && case == "guest-restarts" {
                command.args(["--restart-at", &leave_at.to_string()]);
            } else if is_faulty {
                command.args([
                    "--drop-at",
                    &leave_at.to_string(),
                    "--drop-ms",
                    &drop_ms.to_string(),
                ]);
            }
        } else if is_faulty && departing {
            let option = if case.ends_with("leaves") {
                "--leave-at"
            } else {
                "--vanish-at"
            };
            command.args([option, &leave_at.to_string()]);
        }
        if uneven && index == 0 {
            command.args([
                "--withhold",
                &format!("{}@{}", seats[standby], leave_at.saturating_sub(3)),
            ]);
        }
        if (uneven && index == peers - 1) || (standby_lost && index == standby) {
            command.args(["--vanish-at", &leave_at.to_string()]);
        }
        // Every guest that stays, and a standby guest lost with the host,
        // offers to stand by; the host agrees the ones on the lowest ports,
        // the first guests'.
        let offers = host_loss && index > 0 && !(uneven && index == peers - 1);
        if offers {
            command.args(["--standby", listen]);
        }
        // Host-routed: the first peer relays and every other links to it.
        // Direct: each peer links to every earlier one and accepts the
        // later ones.
        let (accept, connect) = if routed {
            if index == 0 { (peers - 1, 0) } else { (0, 1) }
        } else {
            (peers - 1 - index, index)
        };
        if accept > 0 {
            command.args(["--listen", listen, "--accept", &accept.to_string()]);
        }
        if routed && index == 0 {
            command.arg("--relay");
        }
        for address in &addresses[..if invited { 0 } else { connect }] {
            command.args(["--connect", address]);
        }
        command.args([&image, &script_path]);
        if index == faulty {
            faulty_args = command.get_args().map(ToOwned::to_owned).collect();
        }
        let issues = if invited && index == 0 { peers - 1 } else { 0 };
        let (child, address, issued) = start(&mut command, accept > 0 || offers, issues)?;
        children.push(child);
        // A host that does not listen is reported below.
        if address.is_some() && issued.len() != issues {
            for mut child in children {
                let _ = child.process.kill();
                let _ = child.process.wait();
            }
            return Err("the host did not give its invitations".into());
        }
        codes.extend(issued);
        // An invitation that expires at once has expired before its guest
        // links.
        if invited && index == 0 && case == "invite-expired" {
            std::thread::sleep(Duration::from_millis(20));
        }
        if offers {
            offer_addresses[index] = address.clone();
            if address.is_none() {
                for mut child in children {
                    let _ = child.process.kill();
                    let _ = child.process.wait();
                }
                return Err(format!("peer {index} did not stand by"));
            }
        }
        if accept > 0 {
            match address {
                Some(address) => addresses.push(address),
                None => {
                    // A peer that stops before listening ends the room.
                    for mut child in children {
                        let _ = child.process.kill();
                        let _ = child.process.wait();
                    }
                    return Err(format!("peer {index} did not listen"));
                }
            }
        }
    }
    // A restarting guest exits at its request; after `--drop-ms` it starts
    // again without state, with the same key and seat.
    if case == "guest-restarts" {
        let mut first = children.remove(faulty);
        let status = first.process.wait().map_err(|error| error.to_string())?;
        let (out, error) = first.output.join().map_err(|_| "a reader thread failed")?;
        if status.code() != Some(0)
            || !out
                .lines()
                .any(|line| line == format!("restarting {leave_at}"))
        {
            for mut child in children {
                let _ = child.process.kill();
                let _ = child.process.wait();
            }
            return Err(format!(
                "the restarting peer did not reach its request: {error}"
            ));
        }
        std::thread::sleep(Duration::from_millis(drop_ms.into()));
        let mut command = Command::new(&me);
        let mut args = faulty_args.iter();
        while let Some(arg) = args.next() {
            if arg == "--restart-at" {
                args.next();
            } else {
                command.arg(arg);
            }
        }
        command.arg("--resume");
        let (child, _, _) = start(&mut command, false, 0)?;
        children.insert(faulty, child);
    }
    let mut outputs = Vec::new();
    for mut child in children {
        let status = child.process.wait().map_err(|error| error.to_string())?;
        let (out, error) = child.output.join().map_err(|_| "a reader thread failed")?;
        outputs.push((status.code(), out, error.trim().to_owned()));
    }
    // No peer repeats an invitation's secret, issued or shown, except the
    // host as it gives the invitation.
    let secrets: Vec<&str> = codes
        .iter()
        .filter_map(|code| code.rsplit('/').next())
        .chain(presented.iter().map(String::as_str))
        .collect();
    let leaked = outputs.iter().enumerate().any(|(index, (_, out, error))| {
        out.lines()
            .filter(|line| !(index == 0 && line.starts_with("invitation ")))
            .chain(error.lines())
            .any(|line| secrets.iter().any(|secret| line.contains(secret)))
    });
    if case != "ok" && !departing && !pausing && !dropping {
        // Every peer must stop before the session: none reports one.
        let refused = outputs.iter().all(|(code, out, _)| {
            *code == Some(1)
                && out
                    .lines()
                    .all(|line| line.starts_with("listening ") || line.starts_with("invitation "))
        });
        // Who refuses an invitation, and why.
        let (refuser, reason) = match case.as_str() {
            "invite-expired" => (0, "the peer's invitation expired"),
            "invite-wrong" => (0, "the peer's invitation matches none this host issued"),
            "invite-reused" => (0, "the peer's invitation is already bound to another key"),
            "invite-forged" => (faulty, "the peer's certificate is not a pinned one"),
            _ => (0, ""),
        };
        let reason_seen = outputs[refuser].2.contains(reason);
        let report = serde_json::json!({
            "case": case,
            "topology": topology,
            "refused": refused,
            "reason_seen": reason_seen,
            "leaked": leaked,
            "exits": outputs.iter().map(|(code, _, _)| *code).collect::<Vec<_>>(),
            "stderr": outputs.iter().map(|(_, _, error)| error.clone()).collect::<Vec<_>>(),
        });
        println!("{report}");
        return Ok(if refused && reason_seen && !leaked {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        });
    }
    // A guest that comes back too late is refused and fails.
    let refused_late = |index: usize| case == "guest-drops-late" && index == faulty;
    if let Some((index, (code, _, error))) = outputs
        .iter()
        .enumerate()
        .find(|&(index, (code, _, _))| *code != Some(0) && !refused_late(index))
    {
        let others: Vec<String> = outputs
            .iter()
            .enumerate()
            .filter(|&(other, (code, _, _))| other != index && *code != Some(0))
            .map(|(other, (code, _, error))| format!("peer {other} failed with {code:?}: {error}"))
            .collect();
        return Err(format!(
            "peer {index} failed with {code:?}: {error}{}",
            others
                .iter()
                .map(|line| format!("\n{line}"))
                .collect::<String>()
        ));
    }
    // The host refuses it, or has already ended the room.
    if case == "guest-drops-late"
        && !(outputs[faulty].0 != Some(0)
            && outputs[faulty]
                .2
                .contains("could not link to the host again"))
    {
        return Err(format!(
            "the late guest was not refused: {:?}",
            outputs[faulty]
        ));
    }
    let bytes = std::fs::read(&image).map_err(|error| error.to_string())?;
    let script_text = std::fs::read_to_string(&script_path).map_err(|e| e.to_string())?;
    let script = Script::parse(&script_text).map_err(|error| error.to_string())?;
    let mut reports = Vec::new();
    // The peer each report comes from.
    let mut ids = Vec::new();
    for (index, (_, out, _)) in outputs.iter().enumerate() {
        let vanished = (case.ends_with("vanishes") && index == faulty)
            || (uneven && (index == 0 || index == peers - 1))
            || (standby_lost && index == standby);
        if vanished {
            // A lost peer reports nothing; it went silent at `leave_at`.
            if !out
                .lines()
                .any(|line| line == format!("vanished {leave_at}"))
            {
                return Err("the vanishing peer did not reach its request".into());
            }
            continue;
        }
        if refused_late(index) {
            continue;
        }
        let line = out
            .lines()
            .find(|line| line.starts_with('{'))
            .ok_or("a peer printed no report")?;
        let report: serde_json::Value =
            serde_json::from_str(line).map_err(|error| format!("a peer's report: {error}"))?;
        reports.push(report);
        ids.push(index);
    }
    // With a chosen delay, every peer must run the one its host chose,
    // within the range; the plain session runs it too.
    let chosen = reports.first().and_then(|report| report["delay"].as_u64());
    let delay_ok = match (delay_auto, chosen) {
        (Some(most), Some(chosen)) => {
            (u64::from(delay)..=u64::from(most)).contains(&chosen)
                && reports.iter().all(|report| report["delay"] == chosen)
        }
        (None, _) => reports.iter().all(|report| report["delay"] == delay),
        (Some(_), None) => false,
    };
    // The host reports the round trips it chose from, when it reports.
    let delay_rtts = reports
        .iter()
        .find(|report| report["relay"] == true)
        .map(|report| report["delay_rtts_us"].clone());
    let delay = chosen
        .and_then(|chosen| u32::try_from(chosen).ok())
        .filter(|_| delay_auto.is_some())
        .unwrap_or(delay);
    // A delay the host changed at the pause, in the range, from the
    // request it paused before; the plain session changes it there too.
    // A guest that left, or that a stop ended, before the pause may not
    // have heard of it.
    // A peer that ran request P - 1 got the entry the host withheld until
    // it heard of the pause, so only one that ended before then may lack
    // the raise. A stop at P also ends the pause with no wait.
    let ended =
        |report: &serde_json::Value| report["left_at"].as_u64().or(report["stopped_at"].as_u64());
    let unheard =
        |report: &serde_json::Value, at: u32| ended(report).is_some_and(|end| end < u64::from(at));
    let unpaused = |report: &serde_json::Value, at: u32| {
        unheard(report, at) || report["stopped_at"].as_u64() == Some(u64::from(at))
    };
    let host_report = reports.iter().find(|report| report["relay"] == true);
    let change: Option<(u32, u32)> = host_report
        .and_then(|report| serde_json::from_value(report["delay_change"].clone()).ok())
        .flatten();
    let change_ok = match (readapt, change) {
        (_, None) => reports
            .iter()
            .all(|report| report["delay_change"].is_null()),
        (None, Some(_)) => false,
        (Some(_), Some((at, changed))) => {
            changed > delay
                && delay_auto.is_some_and(|most| changed <= most)
                && reports.iter().all(|report| {
                    let theirs: Option<(u32, u32)> =
                        serde_json::from_value(report["delay_change"].clone())
                            .ok()
                            .flatten();
                    theirs == change || (theirs.is_none() && unheard(report, at))
                })
        }
    };
    let readapt_rtts = host_report.map(|report| report["readapt_rtts_us"].clone());
    let host_rests = host_report.map(|report| report["rests"].clone());
    let timeline = Timeline {
        before: delay,
        change,
    };
    // A guest gone for good has its ports at rest from where the host
    // switched them, unless the room ends there; a host's loss still ends
    // it.
    let resting = departing && !host_loss && !end_on_leave;
    let rests: Vec<(u32, Vec<usize>)> = host_report
        .and_then(|report| report["rests"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|rest| {
            let at = u32::try_from(rest[0].as_u64()?).ok()?;
            let ports = rest[1]
                .as_array()?
                .iter()
                .map(|port| Some(port.as_u64()? as usize - 1))
                .collect::<Option<Vec<usize>>>()?;
            Some((at, ports))
        })
        .collect();
    let expected: Vec<String> = plain(&bytes, &script, fields, timeline, &rests)
        .iter()
        .map(|digest| hex(digest))
        .collect();
    // One-way latency of each entry from its owner to each other peer, on
    // the host's shared clock. In a host-routed room an entry between two
    // guests crosses two links.
    let owner = |port: usize| {
        reports.iter().position(|report| {
            report["ports"]
                .as_array()
                .is_some_and(|ports| ports.contains(&port.into()))
        })
    };
    let (mut one_link, mut two_links) = (Vec::new(), Vec::new());
    for (receiver, report) in reports.iter().enumerate() {
        let Some(arrived) = report["arrived_us"].as_object() else {
            continue;
        };
        for (port, times) in arrived {
            let port: usize = port.parse().map_err(|_| "a port in a report")?;
            // A lost peer reports no production times.
            let Some(from) = owner(port) else {
                continue;
            };
            let produced = reports[from]["produced_us"]
                .as_array()
                .ok_or("a report without production times")?;
            // As the room was set up: a host's loss changes it near the end.
            let relayed = routed && ids[from] != 0 && ids[receiver] != 0;
            let started = report["started_at"].as_u64().unwrap_or(0) as usize;
            for (made, came) in produced
                .iter()
                .zip(times.as_array().into_iter().flatten())
                .skip(started)
            {
                let (Some(made), Some(came)) = (made.as_u64(), came.as_u64()) else {
                    continue;
                };
                // A restarted guest made nothing before it started, and
                // took what came before as its state.
                if came == 0 || made == 0 {
                    continue;
                }
                let ms = came.saturating_sub(made) as f64 / 1e3;
                if relayed {
                    two_links.push(ms);
                } else {
                    one_link.push(ms);
                }
            }
        }
    }
    // After a departure every remaining peer must stop at the same
    // request, and a guest that left in order fixes it: its last entry
    // plus the delay.
    let stops: Vec<Option<u64>> = reports
        .iter()
        .filter(|report| report["left_at"].is_null())
        .map(|report| report["stopped_at"].as_u64())
        .collect();
    // With the seat at rest every remaining peer reports the host's one
    // switch, for that seat, and none stops.
    let switches: Vec<Option<u64>> = reports
        .iter()
        .filter(|report| report["left_at"].is_null())
        .map(|report| {
            let rests = report["rests"].as_array()?;
            match rests.as_slice() {
                [rest] if rest[1].as_array() == Some(&ports_json(&seats[faulty])) => {
                    rest[0].as_u64()
                }
                _ => None,
            }
        })
        .collect();
    let agreed = if departing {
        let (points, others) = if resting {
            (&switches, &stops)
        } else {
            (&stops, &switches)
        };
        let stop = points[0].filter(|_| {
            points.iter().all(|other| *other == points[0]) && others.iter().all(Option::is_none)
        });
        let latest = u64::from(timeline.stop(leave_at, fields));
        // The host, or the guest that took over from it, saw exactly the
        // faulty peer go, for the case's reason, and stopped where the
        // entries it held end.
        let observer = if host_loss { taker } else { 0 };
        let departed = ids
            .iter()
            .position(|&id| id == observer)
            .and_then(|at| reports[at]["departed"].as_array().cloned())
            .unwrap_or_default();
        let seat = ports_json(&seats[faulty]);
        let cause = match case.as_str() {
            "guest-leaves" | "host-leaves" => "left",
            "guest-drops-late" => "dropped",
            _ => "lost",
        };
        // With an uneven loss the last guest is gone as well, having
        // never linked to the standby guest. The stop is where the first
        // gone seat's entries end.
        let mut gone = vec![(seat, cause)];
        if uneven {
            gone.push((
                ports_json(&seats[peers - 1]),
                "did not link to the new host",
            ));
        }
        if standby_lost {
            gone.push((ports_json(&seats[standby]), "did not link to the new host"));
        }
        let host_saw = departed.len() == gone.len()
            && departed
                .iter()
                .zip(&gone)
                .all(|(departure, (seat, cause))| {
                    departure["ports"].as_array() == Some(seat) && departure["cause"] == *cause
                })
            && departed
                .iter()
                .filter_map(|departure| departure["held"].as_u64())
                .min()
                .and_then(|held| u32::try_from(held).ok())
                .map(|held| u64::from(timeline.stop(held, fields)))
                == stop;
        // Nobody else saw a departure.
        let only_observer = reports
            .iter()
            .zip(&ids)
            .filter(|&(_, &id)| id != observer)
            .all(|(report, _)| report["departed"].as_array().is_some_and(Vec::is_empty));
        let left_in_order = !case.ends_with("leaves")
            || (stop == Some(latest)
                && reports
                    .iter()
                    .any(|report| report["left_at"].as_u64() == Some(u64::from(leave_at))));
        let point =
            stop.filter(|&stop| host_saw && only_observer && left_in_order && stop <= latest);
        // A room that went on runs to its end.
        if resting {
            point.map(|_| u64::from(fields))
        } else {
            point
        }
    } else {
        (stops.iter().all(Option::is_none)
            && reports
                .iter()
                .all(|report| report["rests"].as_array().is_some_and(Vec::is_empty)))
        .then_some(u64::from(fields))
    };
    // A pause: every peer waited at the same request, no earlier than the
    // one where it was asked for, for at least its length, and made that
    // request's entries only after the host resumed the room.
    let pauses: Vec<Option<u64>> = reports
        .iter()
        .map(|report| report["paused_at"].as_u64())
        .collect();
    let resumed = reports[0]["resumed_us"].as_u64().unwrap_or(0);
    let paused = if pausing {
        pauses[0].filter(|&at| {
            pauses.iter().all(|other| *other == Some(at))
                && at >= u64::from(fields / 2)
                && resumed > 0
                && reports.iter().all(|report| {
                    report["paused_ms"].as_f64().unwrap_or(0.0) >= f64::from(pause_ms)
                        && report["produced_us"][at as usize]
                            .as_u64()
                            .is_some_and(|made| made >= resumed)
                })
        })
    } else {
        None
    };
    // A delay change pauses the room for no time: every peer that ran
    // to it waited there.
    let pause_ok = match change {
        _ if pausing => paused.is_some(),
        Some((at, _)) => reports.iter().zip(&pauses).all(|(report, pause)| {
            *pause == Some(u64::from(at)) || (pause.is_none() && unpaused(report, at))
        }),
        None => pauses.iter().all(Option::is_none),
    };
    // A guest that dropped within the window linked again once, and the
    // host saw exactly that seat come back; otherwise nobody rejoined.
    let rejoined =
        |report: &serde_json::Value| report["rejoined"].as_array().cloned().unwrap_or_default();
    // A restarted guest continued from where the host's machine was, after
    // the drop and no later than the room could run without it.
    let restart = case == "guest-restarts";
    let resumed_from = if restart {
        reports[faulty]["started_at"].as_u64().unwrap_or(0)
    } else {
        0
    };
    let starts_ok = reports.iter().enumerate().all(|(index, report)| {
        let start = report["started_at"].as_u64();
        if restart && index == faulty {
            start.is_some_and(|start| start > 0 && start <= u64::from(leave_at + delay))
        } else {
            start == Some(0)
        }
    });
    let rejoin_ok = if matches!(case.as_str(), "guest-drops" | "guest-restarts") {
        let seat = ports_json(&seats[faulty]);
        let back = rejoined(&reports[0]);
        matches!(back.as_slice(), [rejoin] if rejoin["ports"].as_array() == Some(&seat)
        && rejoin["cause"] == "dropped"
        && rejoin["held"].as_u64().is_some_and(|held| held <= u64::from(leave_at))
        && if restart {
            rejoin["from"].as_u64() == Some(resumed_from)
        } else {
            rejoin["from"].is_null()
        }) && reports[faulty]["rejoins"] == u64::from(!restart)
            && reports.iter().enumerate().all(|(index, report)| {
                (index == 0 || rejoined(report).is_empty())
                    && (index == faulty || report["rejoins"] == 0)
            })
            && reports
                .iter()
                .all(|report| report["departed"].as_array().is_some_and(Vec::is_empty))
    } else {
        reports
            .iter()
            .all(|report| rejoined(report).is_empty() && report["rejoins"] == 0)
    };
    // After a host's loss the standby guest took over, with every other
    // guest linked to it; otherwise nobody did either.
    // Each seat it gave up ends no earlier than what it or any guest that
    // linked held of it, as its departure says; with an uneven loss, past
    // what it held itself.
    let migrated: Vec<Vec<u64>> = reports
        .iter()
        .filter_map(|report| report["migrated"]["held"].as_array())
        .map(|held| held.iter().filter_map(serde_json::Value::as_u64).collect())
        .collect();
    let pooled = |report: &serde_json::Value| {
        let lost = report["took_over"]["lost"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let departed = report["departed"].as_array().cloned().unwrap_or_default();
        lost.len() == departed.len()
            && lost.iter().zip(&departed).all(|(lost, departure)| {
                let held = lost["held"].as_u64().unwrap_or(0);
                let own = lost["own_held"].as_u64().unwrap_or(0);
                let ports: Vec<usize> = lost["ports"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|port| port.as_u64().map(|port| port as usize - 1))
                    .collect();
                let most = migrated
                    .iter()
                    .filter_map(|counts| ports.iter().map(|&port| counts.get(port)).min()?)
                    .copied()
                    .chain([own])
                    .max();
                lost["ports"] == departure["ports"]
                    && departure["held"].as_u64() == Some(held)
                    && most.is_some_and(|most| held >= most)
                    && (!uneven || held > own)
            })
    };
    let linked = peers - 2 - usize::from(uneven) - usize::from(standby_lost);
    // Every peer took the guests that offered on the lowest ports, at most
    // two, as the standby guests the host agreed.
    let mut ranks: Vec<usize> = (0..peers)
        .filter(|&index| offer_addresses[index].is_some())
        .collect();
    ranks.sort_by_key(|&index| {
        seats[index]
            .split(',')
            .filter_map(|port| port.parse::<u8>().ok())
            .min()
    });
    ranks.truncate(2);
    let standby_ok = reports.iter().zip(&ids).all(|(report, &id)| {
        let expected: Vec<String> = ranks
            .iter()
            .map(|&index| {
                if index == id {
                    "this peer".to_owned()
                } else {
                    offer_addresses[index].clone().unwrap_or_default()
                }
            })
            .collect();
        report["standby"] == serde_json::json!(expected)
    });
    // Every other guest linked to the guest that took over.
    let taken = ranks.iter().position(|&index| index == taker);
    let migration_ok = reports.iter().zip(&ids).all(|(report, &id)| {
        let took_over = &report["took_over"];
        let migrated = &report["migrated"];
        if !host_loss || id == 0 {
            took_over.is_null() && migrated.is_null()
        } else if id == taker {
            took_over["guests"] == linked && pooled(report) && migrated.is_null()
        } else {
            took_over.is_null() && taken.is_some_and(|rank| migrated["standby"] == rank)
        }
    });
    // The host bound each invited guest's key.
    // A host that vanished has no report.
    let invites_ok = !invited
        || match ids.iter().position(|&id| id == 0) {
            Some(host) => reports[host]["invited"] == peers - 1,
            None => case == "host-vanishes" || uneven || standby_lost,
        };
    let mut matched = agreed.is_some()
        && pause_ok
        && rejoin_ok
        && starts_ok
        && migration_ok
        && standby_ok
        && invites_ok
        && delay_ok
        && change_ok
        && !leaked;
    let mut peers_out = Vec::new();
    for mut report in reports {
        let digests: Vec<String> =
            serde_json::from_value(report["digests"].take()).map_err(|e| e.to_string())?;
        // A peer that resumed from the host's state ran from there.
        let from = report["started_at"].as_u64().unwrap_or(0);
        // Its restored state must be the plain run's after `from` requests.
        let restored_ok = from == 0
            || report["restored_digest"].as_str()
                == expected.get(from as usize - 1).map(String::as_str);
        let first = if restored_ok {
            digests
                .iter()
                .zip(expected.iter().skip(from as usize))
                .position(|(ours, plain)| ours != plain)
                .map(|index| index as u64 + from)
        } else {
            Some(from - 1)
        };
        // A peer that left ran to its leaving request; the others to the
        // agreed stop.
        let length = report["left_at"]
            .as_u64()
            .or(agreed)
            .unwrap_or(u64::from(fields));
        let same = first.is_none() && digests.len() as u64 + from == length;
        matched &= same && report["complete"] == true;
        report["matches_plain"] = same.into();
        report["first_difference"] = first.into();
        if let Some(fields) = report.as_object_mut() {
            fields.remove("produced_us");
            fields.remove("arrived_us");
        }
        peers_out.push(report);
    }
    println!(
        "{}",
        serde_json::json!({
            "case": case,
            "topology": topology,
            "matched": matched,
            "invited": invited,
            "leaked": leaked,
            "delay": delay,
            "delay_rtts_us": delay_rtts,
            "delay_change": change,
            "rests": host_rests,
            "readapt_rtts_us": readapt_rtts,
            "stop": agreed,
            "pause": paused,
            "late_guest": (case == "guest-drops-late").then(|| outputs[faulty].2.clone()),
            "latency_one_link": summary(one_link),
            "latency_two_links": summary(two_links),
            "peers": peers_out,
        })
    );
    Ok(if matched {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTRACT: &str = "pinch64-session-contract 4
core 6c9d8cd8d8f34d17be824f89f6b20f9fe44887097c5c29ad85492bcafc3a4ac6
host ed7a78bd5e8a6affefa9201d64b56ea3d4439f0d3217ab04ff3f7f862be5a36a
render off
renderer none
timing exact 1
rsp reference
cartridge save none television ntsc clock no
program c88b04b782682e4d02dad7e6b97a4c46db37d76c3f66affaf4db1de6b03eabf1
patches none
cheats none
start boot
ports 1 2 3 4
timeline delay 2
";

    #[test]
    fn a_connecting_peer_binds_what_its_links_can_reach() {
        let bind = |links: &[&str]| {
            let links: Vec<SocketAddr> = links.iter().map(|link| link.parse().unwrap()).collect();
            client_address(&links).to_string()
        };
        assert_eq!(bind(&["127.0.0.1:5000"]), "127.0.0.1");
        assert_eq!(bind(&["[::1]:5000", "[::1]:5001"]), "::");
        assert_eq!(bind(&["192.168.1.3:5000"]), "0.0.0.0");
        assert_eq!(bind(&["127.0.0.1:5000", "192.168.1.3:5000"]), "0.0.0.0");
        assert_eq!(bind(&["[2001:db8::1]:5000"]), "::");
        // Mixed families need one dual-stack socket.
        assert_eq!(bind(&["127.0.0.1:5000", "[::1]:5000"]), "::");
        assert_eq!(bind(&["192.0.2.1:5000", "[2001:db8::1]:5000"]), "::");
    }

    #[test]
    fn ports_are_one_to_four_each_once() {
        assert_eq!(parse_ports("3,1"), Some(vec![0, 2]));
        assert_eq!(parse_ports("1,1"), None);
        assert_eq!(parse_ports("0"), None);
        assert_eq!(parse_ports("5"), None);
        assert_eq!(parse_ports(""), None);
        assert!(overlap(&[0, 2], &[2]));
        assert!(!overlap(&[0, 2], &[1, 3]));
    }

    #[test]
    fn a_room_owns_each_connected_port_once() {
        let connected = [true, true, true, false];
        assert_eq!(coverage_problem(&[&[0], &[1, 2]], connected), None);
        // A port twice, a port nobody owns, a port that is not connected.
        assert!(coverage_problem(&[&[0, 1], &[1, 2]], connected).is_some());
        assert!(coverage_problem(&[&[0], &[1]], connected).is_some());
        assert!(
            coverage_problem(&[&[0], &[1, 2, 3]], connected)
                .unwrap()
                .contains("ports 1,2,3, each once")
        );
    }

    #[test]
    fn a_key_holds_one_seat() {
        let pins = [([1; 32], vec![1]), ([2; 32], vec![2, 3])];
        assert_eq!(seat_problem(&pins, Some([1; 32]), &[1]), None);
        assert!(
            seat_problem(&pins, Some([1; 32]), &[2, 3])
                .unwrap()
                .contains("holds ports 2, not 3,4")
        );
        // Part of the seat is not the seat.
        assert!(seat_problem(&pins, Some([2; 32]), &[2]).is_some());
        assert!(seat_problem(&pins, Some([3; 32]), &[1]).is_some());
        assert!(seat_problem(&pins, None, &[1]).is_some());
        // An invitation holds each key once, on seats of their own.
        assert_eq!(invitation_problem(&[0], &pins), None);
        assert!(invitation_problem(&[1], &pins).is_some());
        let twice = [([1; 32], vec![1]), ([1; 32], vec![2])];
        assert!(invitation_problem(&[0], &twice).unwrap().contains("twice"));
        let shared = [([1; 32], vec![1, 2]), ([2; 32], vec![2, 3])];
        assert!(
            invitation_problem(&[0], &shared)
                .unwrap()
                .contains("overlaps")
        );
    }

    #[test]
    fn a_raised_delay_holds_from_its_pause_on() {
        let raised = Timeline {
            before: 2,
            change: Some((100, 5)),
        };
        // Requests 100 to 102 hold entry 97, the last applied; request
        // 103 applies entry 98, three requests later than before.
        let entries: Vec<Option<u32>> = (98..105).map(|request| raised.entry(request)).collect();
        assert_eq!(entries, [96, 97, 97, 97, 97, 98, 99].map(Some).to_vec());
        assert_eq!(raised.entry(1), None);
        // A raise before any entry was applied keeps the ports at rest.
        let early = Timeline {
            before: 2,
            change: Some((1, 4)),
        };
        assert_eq!(
            (0..6)
                .map(|request| early.entry(request))
                .collect::<Vec<_>>(),
            [None, None, None, None, Some(0), Some(1)]
        );
        // Held entries 0 to 89 end the room before the raise; 0 to 99
        // after it, with the new delay.
        assert_eq!(raised.stop(90, 240), 92);
        assert_eq!(raised.stop(98, 240), 103);
        assert_eq!(raised.stop(100, 240), 105);
        assert_eq!(raised.stop(239, 240), 240);
        // Every request before a stop finds its entries held, and the
        // stop's own request does not; every entry is applied in order.
        for timeline in [raised, early] {
            assert!((1..240).all(|request| timeline.entry(request) >= timeline.entry(request - 1)));
            for held in 0..200 {
                let stop = timeline.stop(held, 240);
                assert!((0..stop).all(|request| timeline.entry(request).is_none_or(|e| e < held)));
                assert!(
                    stop == 240 || timeline.entry(stop).is_some_and(|e| e >= held),
                    "{timeline:?} {held} {stop}"
                );
                let used = (0..stop)
                    .filter_map(|r| timeline.entry(r))
                    .max()
                    .map_or(0, |e| e + 1);
                assert_eq!(timeline.needed(stop), used, "{timeline:?} {stop}");
            }
        }
    }

    #[test]
    fn kept_states_are_the_ones_before_each_request() {
        // The state before request r is r's own number here.
        let mut kept = Kept::new(3, 3);
        for before in 4..=9 {
            kept.keep(before, before);
        }
        assert_eq!(kept.rewind(6), Some(&6));
        assert_eq!(kept.0.keys().copied().collect::<Vec<_>>(), [3, 4, 5, 6]);
        // Running 6 and 7 again keeps the states before 7 and 8 anew.
        kept.keep(7, 70);
        kept.keep(8, 80);
        kept.forget(5);
        assert_eq!(kept.0.keys().copied().collect::<Vec<_>>(), [5, 6, 7, 8]);
        assert_eq!(kept.rewind(7), Some(&70));
        assert_eq!(kept.rewind(4), None);
        assert_eq!(kept.rewind(3), None);
    }

    #[test]
    fn a_late_entry_finds_its_first_wrong_request() {
        let pad = |buttons: u16| ControllerState {
            buttons,
            ..ControllerState::default()
        };
        let applied = |port_2: u16| [Some(pad(0)), Some(pad(port_2)), None, None];
        let mut speculation = Speculation {
            frontier: 10,
            used: [applied(1), applied(1), applied(1), applied(1)].into(),
            ..Speculation::default()
        };
        // Port 1 is this peer's own; port 2 arrived for 10 and 12 only.
        let known = |request: u32, port: usize| match (port, request) {
            (0, _) => Some(pad(0)),
            (1, 10) => Some(pad(1)),
            (1, 12) => Some(pad(4)),
            _ => None,
        };
        assert_eq!(speculation.wrong(known), Some(12));
        // Confirming never passes a request that applied a wrong entry.
        let mut unchecked = Speculation {
            frontier: 10,
            used: speculation.used.clone(),
            ..Speculation::default()
        };
        unchecked.confirm(|request, port| known(request, port).or(Some(pad(1))));
        assert_eq!(unchecked.frontier, 12);
        speculation.confirm(known);
        assert_eq!((speculation.frontier, speculation.used.len()), (11, 3));
        // Run again from 12 with what is known: 11 is still predicted.
        speculation.used[1] = applied(4);
        speculation.used[2] = applied(4);
        assert_eq!(speculation.wrong(known), None);
        let all = |request: u32, port: usize| match (port, request) {
            (0, _) => Some(pad(0)),
            (1, 11) => Some(pad(1)),
            (1, _) => known(request, port).or(Some(pad(4))),
            _ => None,
        };
        assert_eq!(speculation.wrong(all), None);
        speculation.confirm(all);
        assert_eq!((speculation.frontier, speculation.used.len()), (14, 0));
    }

    /// Against a toy machine whose state is every entry applied so far,
    /// rewinding to the first wrong request and running again with what is
    /// known ends where applying every entry in order ends, whatever order
    /// and lateness the entries arrive with.
    #[test]
    fn running_again_from_the_first_wrong_request_ends_as_in_order() {
        let pad = |buttons: u16| ControllerState {
            buttons,
            ..ControllerState::default()
        };
        for seed in 0..200u64 {
            let mut random = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
            let mut next = |most: u64| {
                random ^= random << 13;
                random ^= random >> 7;
                random ^= random << 17;
                random % most
            };
            let requests = 40u32;
            let actual: Vec<u16> = (0..requests).map(|_| next(3) as u16).collect();
            let arrives: Vec<u32> = (0..requests).map(|r| r + next(6) as u32).collect();
            let mut speculation = Speculation::default();
            let mut machine: Vec<Ports> = Vec::new();
            let known_at = |now: u32| {
                let actual = &actual;
                let arrives = &arrives;
                move |request: u32, port: usize| match port {
                    0 => Some(pad(0)),
                    _ => (arrives[request as usize] <= now).then(|| pad(actual[request as usize])),
                }
            };
            let guess = |now: u32, request: u32| -> Ports {
                let known = known_at(now);
                let held = (0..requests)
                    .take_while(|&entry| known(entry, 1).is_some())
                    .last();
                let predicted = held.map_or(pad(0), |entry| pad(actual[entry as usize]));
                [
                    Some(pad(0)),
                    Some(known(request, 1).unwrap_or(predicted)),
                    None,
                    None,
                ]
            };
            for now in 0..=requests + 6 {
                if let Some(again) = speculation.rerun(known_at(now)) {
                    assert_eq!(again.end as usize, machine.len(), "seed {seed}");
                    machine.truncate(again.start as usize);
                    for request in again {
                        let ports = guess(now, request);
                        machine.push(ports);
                        speculation.used[(request - speculation.frontier) as usize] = ports;
                    }
                }
                speculation.confirm(known_at(now));
                if now < requests {
                    let ports = guess(now, now);
                    machine.push(ports);
                    speculation.used.push_back(ports);
                }
            }
            assert_eq!(speculation.frontier, requests, "seed {seed}");
            let in_order: Vec<Ports> = actual
                .iter()
                .map(|&buttons| [Some(pad(0)), Some(pad(buttons)), None, None])
                .collect();
            assert_eq!(machine, in_order, "seed {seed}");
        }
    }

    #[test]
    fn a_raised_delay_is_a_held_controller() {
        // An independent model: a request applies its entry under the
        // delay it runs with, or keeps the one it applied last.
        for before in 0..4 {
            for at in 0..20 {
                for raised in before + 1..before + 7 {
                    let timeline = Timeline {
                        before,
                        change: Some((at, raised)),
                    };
                    let mut last: Option<u32> = None;
                    for request in 0..60 {
                        let delay = if request >= at { raised } else { before };
                        last = last.max(request.checked_sub(delay));
                        assert_eq!(timeline.entry(request), last, "{timeline:?} {request}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_departure_stops_the_room_where_its_entries_end() {
        // Entries 0 to 119 held with delay 2: requests 0 to 121 can run.
        let fixed = Timeline {
            before: 2,
            change: None,
        };
        assert_eq!(fixed.stop(120, 240), 122);
        assert_eq!(fixed.stop(0, 240), 2);
        assert_eq!(fixed.stop(239, 240), 240);
        for message in [
            Control::Stop(122),
            Control::Pause(7, None),
            Control::Pause(7, Some(5)),
            Control::Rest(122, 0b1010),
            Control::Resume,
            Control::Paused(7),
            Control::AskPause(300),
            Control::Heard(9),
        ] {
            assert_eq!(Control::parse(&message.encode()), Some(message));
        }
        for message in [
            &b"stop 12"[..],
            b"stop x\n",
            b"go 1\n",
            b"resume 1\n",
            b"rest 5 ports 5\n",
            b"rest 5 ports 2,2\n",
            b"rest 5\n",
            b"\xff",
        ] {
            assert_eq!(Control::parse(message), None);
        }
        assert!(Control::Resume.sent_by_host() && !Control::Paused(1).sent_by_host());
        // A guest may link again after a drop or a lost path, not after a
        // completed session, a departure or a failure.
        let closed = |code: u32| {
            quinn::ConnectionError::ApplicationClosed(quinn::ApplicationClose {
                error_code: code.into(),
                reason: Default::default(),
            })
        };
        assert!(rejoinable(&closed(DROP)) && rejoinable(&closed(0)));
        assert!(rejoinable(&quinn::ConnectionError::TimedOut));
        assert!(rejoinable(&quinn::ConnectionError::Reset));
        assert!(!rejoinable(&quinn::ConnectionError::LocallyClosed));
        assert!(!rejoinable(&quinn::ConnectionError::VersionMismatch));
        assert!(
            ![1, DONE, LEAVE]
                .iter()
                .any(|&code| rejoinable(&closed(code)))
        );
    }

    #[test]
    fn a_fresh_hello_is_marked_and_still_checked() {
        let ours = Contract::parse(CONTRACT).unwrap();
        let fresh = hello(
            CONTRACT,
            &[1, 3],
            &[0],
            "2",
            240,
            Shows::default(),
            Arrival::Fresh,
        );
        assert!(hello_is_fresh(&fresh));
        assert!(!hello_is_fresh(&hello(
            CONTRACT,
            &[1, 3],
            &[0],
            "2",
            240,
            Shows::default(),
            Arrival::Setup
        )));
        assert_eq!(check_hello(&fresh, &ours, &[0], "2", 240), Ok(vec![1, 3]));
        let late = hello(
            CONTRACT,
            &[1],
            &[0],
            "3",
            240,
            Shows::default(),
            Arrival::Fresh,
        );
        assert!(check_hello(&late, &ours, &[0], "2", 240).is_err());
    }

    #[test]
    fn a_chosen_delay_covers_the_rooms_longest_round_trip() {
        let ms = Duration::from_millis;
        // At 60 Hz a request is 16.67 ms. A 50 ms round trip needs 3
        // requests, and one more.
        assert_eq!(choose_delay(1, 30, 60, &[ms(50)]), 4);
        assert_eq!(choose_delay(1, 30, 60, &[ms(51)]), 5);
        // The longest link counts.
        assert_eq!(choose_delay(1, 30, 60, &[ms(40), ms(10), ms(50)]), 4);
        // Loopback needs only the margin, which the floor may raise.
        assert_eq!(choose_delay(1, 30, 60, &[ms(0), ms(0)]), 1);
        assert_eq!(choose_delay(2, 30, 60, &[ms(1)]), 2);
        // The range caps it.
        assert_eq!(choose_delay(1, 4, 60, &[ms(500)]), 4);
        assert_eq!(choose_delay(1, 30, 120, &[ms(50)]), 7);
        // Every peer of a room states the same range.
        let ours = Contract::parse(CONTRACT).unwrap();
        let ranged = hello(
            CONTRACT,
            &[1],
            &[0],
            "2..6",
            240,
            Shows::default(),
            Arrival::Setup,
        );
        assert_eq!(check_hello(&ranged, &ours, &[0], "2..6", 240), Ok(vec![1]));
        assert!(check_hello(&ranged, &ours, &[0], "2", 240).is_err());
        assert!(check_hello(&ranged, &ours, &[0], "2..7", 240).is_err());
    }

    #[test]
    fn an_invitation_reads_back_and_keeps_its_secret_out_of_errors() {
        let invite = Invite {
            address: "[::1]:4000".parse().unwrap(),
            host: [7; 32],
            host_seat: vec![0],
            seat: vec![1, 2],
            expires_ms: 1_000,
            secret: [0xab; 16],
        };
        let code = invite.encode();
        let shown = format!("{invite:?}");
        assert!(!shown.contains("171") && !shown.contains(&hex(&invite.secret)));
        assert_eq!(Invite::parse(&code), Ok(invite));
        let secret = hex(&[0xab; 16]);
        for bad in [
            code.replacen("pinch64-invite/1/", "pinch64-invite/2/", 1),
            code.replace(&secret, &secret[1..]),
            code.replace("/2,3/", "/1,2/"),
            format!("{code}/1"),
            code.replace(&secret, &format!("+{}", &secret[1..])),
        ] {
            let error = Invite::parse(&bad).unwrap_err();
            assert!(!error.contains(&secret[1..]), "{error}");
        }
    }

    #[test]
    fn an_invitation_binds_one_key_to_its_seat() {
        let offer = |secret, expires_ms| Offer {
            seat: vec![1],
            expires_ms,
            secret: [secret; 16],
            key: None,
        };
        let mut offers = [offer(1, 100), offer(2, 10)];
        let refused = |offers: &mut [Offer], secret, key, ports: &[usize], now| {
            redeem(offers, secret, key, ports, now).unwrap_err()
        };
        // A key that shows no secret, or one that matches no invitation.
        assert!(refused(&mut offers, None, Some([9; 32]), &[1], 0).contains("no invitation"));
        assert!(refused(&mut offers, Some([3; 16]), Some([9; 32]), &[1], 0).contains("none"));
        // Another seat, or an expired invitation, binds nothing.
        assert!(refused(&mut offers, Some([1; 16]), Some([9; 32]), &[2], 0).contains("ports"));
        assert!(refused(&mut offers, Some([2; 16]), Some([9; 32]), &[1], 11).contains("expired"));
        assert_eq!(offers.iter().filter(|offer| offer.key.is_some()).count(), 0);
        // The first key binds; another key cannot use it again.
        assert_eq!(
            redeem(&mut offers, Some([1; 16]), Some([9; 32]), &[1], 100),
            Ok(())
        );
        assert_eq!(offers[0].key, Some([9; 32]));
        assert!(
            refused(&mut offers, Some([1; 16]), Some([8; 32]), &[1], 0).contains("another key")
        );
        assert_eq!(offers[0].key, Some([9; 32]));
    }

    #[test]
    fn a_standby_offer_rides_any_hello() {
        let ours = Contract::parse(CONTRACT).unwrap();
        let address: SocketAddr = "127.0.0.1:4000".parse().unwrap();
        let secret = [7u8; 16];
        for (invite, way) in [
            (None, Arrival::Setup),
            (Some(&secret), Arrival::Setup),
            (None, Arrival::Fresh),
        ] {
            let offered = hello(
                CONTRACT,
                &[1],
                &[0],
                "2",
                240,
                Shows {
                    secret: invite,
                    offer: Some(address),
                },
                way,
            );
            assert_eq!(standby_offer(&offered), Ok(Some(address)));
            assert_eq!(check_hello(&offered, &ours, &[0], "2", 240), Ok(vec![1]));
            assert_eq!(hello_secret(&offered), invite.copied());
            assert_eq!(arrival(&offered), way);
            let plain = hello(
                CONTRACT,
                &[1],
                &[0],
                "2",
                240,
                Shows {
                    secret: invite,
                    offer: None,
                },
                way,
            );
            assert_eq!(standby_offer(&plain), Ok(None));
        }
        let mut garbled = hello(
            CONTRACT,
            &[1],
            &[0],
            "2",
            240,
            Shows::default(),
            Arrival::Setup,
        );
        let line = garbled.iter().position(|&byte| byte == b'\n').unwrap();
        garbled.splice(line..line, b" standby nowhere".iter().copied());
        assert_eq!(standby_offer(&garbled), Err(()));
        let from: SocketAddr = "192.0.2.7:5555".parse().unwrap();
        for (offer, taken) in [
            ("0.0.0.0:4000", "192.0.2.7:4000"),
            ("[::]:4000", "192.0.2.7:4000"),
            ("198.51.100.1:4000", "198.51.100.1:4000"),
        ] {
            assert_eq!(
                reachable_offer(offer.parse().unwrap(), from),
                taken.parse::<SocketAddr>().unwrap()
            );
        }
        let mapped: SocketAddr = "[::ffff:192.0.2.7]:5555".parse().unwrap();
        assert_eq!(
            reachable_offer("[::]:4000".parse().unwrap(), mapped),
            "192.0.2.7:4000".parse::<SocketAddr>().unwrap()
        );
    }

    #[test]
    fn a_guest_takes_only_a_standby_it_can() {
        let other = |pin: u8, seat: Vec<usize>| Standby::Other {
            address: "127.0.0.1:4000".parse().unwrap(),
            pin: [pin; 32],
            seat,
        };
        let pins: Vec<Member> = vec![([9; 32], vec![0]), ([2; 32], vec![2, 3])];
        let check = |standby: &Standby, follows, offered, pins: &[Member]| {
            standby_problem(standby, follows, offered, &[1], &[0], pins)
        };
        // Pinned or invited, a guest follows the standby guest it is told.
        assert_eq!(check(&other(2, vec![2, 3]), true, false, &pins), None);
        assert_eq!(check(&other(5, vec![2, 3]), true, false, &pins[..1]), None);
        assert_eq!(
            check(
                &Standby::Me(vec![([3; 32], vec![2])]),
                true,
                true,
                &pins[..1]
            ),
            None
        );
        assert_eq!(check(&Standby::Me(Vec::new()), true, true, &pins), None);
        for (standby, follows, offered) in [
            // Only a guest with one link takes one.
            (other(2, vec![2, 3]), false, false),
            // Standing by needs an offer.
            (Standby::Me(Vec::new()), true, false),
            // Never on this guest's or the host's ports.
            (other(2, vec![1]), true, false),
            (other(2, vec![0]), true, false),
            (Standby::Me(vec![([3; 32], vec![1, 2])]), true, true),
            // A pinned seat keeps its pinned key.
            (other(5, vec![2, 3]), true, false),
            (other(2, vec![2]), true, false),
            (Standby::Me(vec![([5; 32], vec![3])]), true, true),
        ] {
            assert!(
                check(&standby, follows, offered, &pins).is_some(),
                "{standby:?}"
            );
        }
        // A pinned key keeps its pinned seat, even for a seat nobody pinned.
        let partly: Vec<Member> = vec![([9; 32], vec![0]), ([2; 32], vec![2])];
        assert_eq!(check(&other(4, vec![3]), true, false, &partly), None);
        assert!(check(&other(2, vec![3]), true, false, &partly).is_some());
        assert!(check(&Standby::Me(vec![([2; 32], vec![3])]), true, true, &partly).is_some());
    }

    #[test]
    fn every_guest_learns_the_agreed_standbys_in_order() {
        let first: SocketAddr = "127.0.0.1:4000".parse().unwrap();
        let second: SocketAddr = "127.0.0.1:4001".parse().unwrap();
        let members = vec![
            Some(([1u8; 32], vec![1])),
            None,
            Some(([2u8; 32], vec![2, 3])),
            Some(([3u8; 32], vec![0])),
        ];
        let other = |address, pin: u8, seat: Vec<usize>| Standby::Other {
            address,
            pin: [pin; 32],
            seat,
        };
        // The host agrees the two that offer on the lowest ports.
        let offered = [Some(second), Some(first), Some(first), Some(first)];
        assert_eq!(standby_ranks(&offered, &members), [(3, first), (0, second)]);
        assert_eq!(
            standby_ranks(&[None, Some(first), Some(first), None], &members),
            [(2, first)]
        );
        assert_eq!(standby_ranks(&[None; 4], &members), []);
        assert_eq!(standby_lines(0, &[], &members), "");
        assert_eq!(parse_standby(""), Ok(Vec::new()));
        let one = [(2, first)];
        assert_eq!(
            parse_standby(&standby_lines(2, &one, &members)),
            Ok(vec![Standby::Me(vec![
                ([1; 32], vec![1]),
                ([3; 32], vec![0])
            ])])
        );
        assert_eq!(
            parse_standby(&standby_lines(0, &one, &members)),
            Ok(vec![other(first, 2, vec![2, 3])])
        );
        // With two, each guest learns both, first to last.
        let two = [(2, first), (0, second)];
        assert_eq!(
            parse_standby(&standby_lines(2, &two, &members)),
            Ok(vec![
                Standby::Me(vec![([1; 32], vec![1]), ([3; 32], vec![0])]),
                other(second, 1, vec![1]),
            ])
        );
        assert_eq!(
            parse_standby(&standby_lines(0, &two, &members)),
            Ok(vec![
                other(first, 2, vec![2, 3]),
                Standby::Me(vec![([2; 32], vec![2, 3]), ([3; 32], vec![0])]),
            ])
        );
        assert_eq!(
            parse_standby(&standby_lines(3, &two, &members)),
            Ok(vec![other(first, 2, vec![2, 3]), other(second, 1, vec![1])])
        );
        let pin = hex(&[2u8; 32]);
        let key = hex(&[3u8; 32]);
        for malformed in [
            "standby".to_owned(),
            "standby me\n".to_owned(),
            format!("guest {pin} 2\n"),
            "standby you\nguest 12 2\n".to_owned(),
            format!("standby you\nhost {pin} 2\n"),
            format!("standby nowhere {pin} 2,3\n"),
            format!("standby {first} {pin} 2,3\nguest {pin} 2\n"),
            // At most two, this guest at most once, no seat twice.
            format!("standby {first} {pin} 2\nstandby {second} {key} 3\nstandby you\n"),
            "standby you\nstandby you\n".to_owned(),
            format!("standby {first} {pin} 2,3\nstandby {second} {key} 3\n"),
            format!("standby {first} {pin} 2\nstandby {second} {pin} 3\n"),
            // The other standby guest must be among this one's guests.
            format!("standby you\nguest {key} 3\nstandby {second} {pin} 2\n"),
            format!("standby {second} {pin} 2\nstandby you\nguest {pin} 3\n"),
        ] {
            assert!(parse_standby(&malformed).is_err(), "{malformed}");
        }
    }

    #[test]
    fn an_invited_hello_shows_its_secret_and_is_still_checked() {
        let ours = Contract::parse(CONTRACT).unwrap();
        let secret = [0x5a; 16];
        for way in [Arrival::Setup, Arrival::Fresh] {
            let invited = hello(
                CONTRACT,
                &[1],
                &[0],
                "2",
                240,
                Shows {
                    secret: Some(&secret),
                    offer: None,
                },
                way,
            );
            assert_eq!(hello_secret(&invited), Some(secret));
            assert_eq!(arrival(&invited), way);
            assert_eq!(check_hello(&invited, &ours, &[0], "2", 240), Ok(vec![1]));
            assert!(check_hello(&invited, &ours, &[0], "3", 240).is_err());
        }
        let plain = hello(
            CONTRACT,
            &[1],
            &[0],
            "2",
            240,
            Shows::default(),
            Arrival::Setup,
        );
        assert_eq!(hello_secret(&plain), None);
    }

    #[test]
    fn a_migrating_hello_says_what_it_holds() {
        let ours = Contract::parse(CONTRACT).unwrap();
        let held = [120, 118, 119, 119];
        let migrating = hello(
            CONTRACT,
            &[2, 3],
            &[1],
            "2",
            240,
            Shows::default(),
            Arrival::Migrate(held),
        );
        assert_eq!(arrival(&migrating), Arrival::Migrate(held));
        assert!(!hello_is_fresh(&migrating));
        assert_eq!(
            check_hello(&migrating, &ours, &[1], "2", 240),
            Ok(vec![2, 3])
        );
        let setup = hello(
            CONTRACT,
            &[2, 3],
            &[1],
            "2",
            240,
            Shows::default(),
            Arrival::Setup,
        );
        assert_eq!(arrival(&setup), Arrival::Setup);
        // Counts that are not four numbers are no migration, and no hello.
        let text = String::from_utf8(migrating).unwrap();
        for bad in [
            text.replacen("118", "x", 1),
            text.replacen(",119\n", "\n", 1),
        ] {
            assert_eq!(arrival(bad.as_bytes()), Arrival::Setup, "{bad}");
            assert!(check_hello(bad.as_bytes(), &ours, &[1], "2", 240).is_err());
        }
    }

    #[test]
    fn a_resume_survives_its_answer() {
        let resume = Resume {
            start: 122,
            first: 120,
            own: vec![
                (
                    0,
                    0,
                    ControllerState {
                        buttons: 0x8000,
                        x: -5,
                        y: 7,
                    },
                ),
                (
                    2,
                    119,
                    ControllerState {
                        buttons: 0,
                        x: 0,
                        y: 0,
                    },
                ),
            ],
            // Snapshot bytes may hold line breaks and spaces.
            snapshot: b"\nstate 3\n\x00\xff pad".to_vec(),
        };
        let mut answer = b"welcome own 1\n".to_vec();
        answer.extend(resume.encode());
        let back = Resume::split(&mut answer).unwrap();
        assert_eq!(answer, b"welcome own 1\n");
        assert_eq!((back.start, back.first), (122, 120));
        assert_eq!(back.own, resume.own);
        assert_eq!(back.snapshot, resume.snapshot);

        let mut short = b"welcome\n".to_vec();
        short.extend(resume.encode());
        short.pop();
        assert!(
            Resume::split(&mut short)
                .unwrap_err()
                .contains("bytes of state")
        );
        let mut none = b"welcome\n".to_vec();
        assert!(Resume::split(&mut none).is_err());

        assert_eq!(back.check(240), Ok(()));
        assert!(back.check(121).is_err());
        let mut late = back;
        // The host may hold entries made ahead of its start.
        late.first = 124;
        assert_eq!(late.check(240), Ok(()));
        late.first = 241;
        assert!(late.check(240).is_err());
        late.first = 119;
        assert!(late.check(240).unwrap_err().contains("entry 119"));
    }

    #[test]
    fn a_hello_is_checked_against_this_peers_session() {
        let ours = Contract::parse(CONTRACT).unwrap();
        assert_eq!(
            check_hello(
                &hello(
                    CONTRACT,
                    &[1, 3],
                    &[0],
                    "2",
                    240,
                    Shows::default(),
                    Arrival::Setup
                ),
                &ours,
                &[0],
                "2",
                240
            ),
            Ok(vec![1, 3])
        );
        let reasons = check_hello(
            &hello(
                CONTRACT,
                &[1],
                &[2],
                "3",
                120,
                Shows::default(),
                Arrival::Setup,
            ),
            &ours,
            &[0],
            "2",
            240,
        )
        .unwrap_err();
        assert_eq!(
            reasons,
            [
                "the peer seats this peer on ports 3, not 1",
                "another input delay: here 2, the peer 3",
                "another session length: here 240 requests, the peer 120",
            ]
        );
        let native = CONTRACT.replace("timing exact 1", "timing fast 1");
        let reasons = check_hello(
            &hello(
                &native,
                &[1],
                &[0],
                "2",
                240,
                Shows::default(),
                Arrival::Setup,
            ),
            &ours,
            &[0],
            "2",
            240,
        )
        .unwrap_err();
        assert!(reasons[0].contains("timing fast 1"), "{reasons:?}");
        for message in [&b"hello"[..], b"\xff\n", b"hi ports 2\nx"] {
            assert!(check_hello(message, &ours, &[0], "2", 240).is_err());
        }
        let bad_ports = check_hello(
            b"hello ports 9 you 1 delay 2 fields 240\n",
            &ours,
            &[0],
            "2",
            240,
        );
        assert!(
            bad_ports
                .unwrap_err()
                .iter()
                .any(|reason| reason.contains("ports"))
        );
    }
}
