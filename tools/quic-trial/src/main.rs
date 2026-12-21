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
    let bytes: Vec<u8> = (0..64)
        .step_by(2)
        .map(|at| {
            text.get(at..at + 2)
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
        })
        .collect::<Option<_>>()
        .ok_or("--peer-pin: not hexadecimal")?;
    Ok(bytes.try_into().expect("32 bytes"))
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
    provider: Arc<CryptoProvider>,
}

impl Pinned {
    fn check(&self, certificate: &CertificateDer<'_>) -> Result<(), rustls::Error> {
        if self.pins.contains(&pin_of(certificate)) {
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
    image: PathBuf,
    script: PathBuf,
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
            "--leave-at" => options.leave_at = Some(number(value(&mut args, name)?, name)?),
            "--vanish-at" => options.vanish_at = Some(number(value(&mut args, name)?, name)?),
            "--pause-at" => options.pause_at = Some(number(value(&mut args, name)?, name)?),
            "--pause-ms" => options.pause_ms = number(value(&mut args, name)?, name)?,
            "--rejoin-ms" => {
                options.rejoin = Duration::from_millis(number(value(&mut args, name)?, name)?)
            }
            "--drop-at" => options.drop_at = Some(number(value(&mut args, name)?, name)?),
            "--drop-ms" => options.drop_ms = number(value(&mut args, name)?, name)?,
            "--timeout-ms" => {
                options.timeout = Duration::from_millis(number(value(&mut args, name)?, name)?)
            }
            _ if name.starts_with("--") => return Err(format!("unknown option {name}")),
            _ => positional.push(arg.clone()),
        }
    }
    let [image, script] =
        <[String; 2]>::try_from(positional).map_err(|_| "peer: IMAGE SCRIPT after the options")?;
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
    if options.pins.is_empty()
        || options.ports.is_empty()
        || options.fields == 0
        || options.drop > 90
        || options.pace > 1000
    {
        return Err(
            "peer: --peer-pin, --ports and --fields are required; --drop is 0 to 90, --pace-hz 0 to 1000"
                .into(),
        );
    }
    if let Some(problem) = invitation_problem(&options.ports, &options.pins) {
        return Err(problem);
    }
    // Only a host-routed host agrees a stop for the room, so only a peer
    // with one link can leave. A peer cannot tell whether that link's
    // other end relays: a guest of a direct room that leaves fails it.
    let leaving = options.leave_at.or(options.vanish_at);
    if leaving.is_some_and(|at| at == 0 || at >= options.fields)
        || (leaving.is_some() && (options.accept > 0 || options.connect.len() != 1))
        || (options.leave_at.is_some() && options.vanish_at.is_some())
    {
        return Err(
            "peer: one of --leave-at or --vanish-at, 1 to --fields - 1, on a peer with one --connect and no --accept"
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
    let guest = options.connect.len() == 1 && options.accept == 0;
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
    options.image = image.into();
    options.script = script.into();
    Ok(options)
}

fn boot(bytes: &[u8]) -> CartridgeSession {
    let mut session = CartridgeSession::boot(bytes.to_vec(), None).expect("the image boots");
    session.set_native_rsp(false);
    session
}

fn digest(session: &CartridgeSession) -> [u8; 32] {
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

/// The independent expectation: one session applying every entry `delay`
/// requests late, with connected ports at rest before the first.
fn plain(bytes: &[u8], script: &Script, fields: u32, delay: u32) -> Vec<[u8; 32]> {
    let mut session = boot(bytes);
    let rest = at_rest(script);
    (0..fields)
        .map(|field| {
            let ports = match field.checked_sub(delay) {
                Some(entry) => script.ports_at(u64::from(entry)),
                None => rest,
            };
            run(&mut session, ports);
            digest(&session)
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

/// The connecting peer's setup message: one line of words, then its
/// contract. `you` is the seat its invitation binds to the accepting
/// peer's key.
fn hello(contract: &str, ports: &[usize], you: &[usize], delay: u32, fields: u32) -> Vec<u8> {
    format!(
        "hello ports {} you {} delay {delay} fields {fields}\n{contract}",
        port_list(ports),
        port_list(you)
    )
    .into_bytes()
}

/// Why a hello cannot join the session, ports aside: one reason per line.
/// With none comes the connecting peer's ports.
fn check_hello(
    message: &[u8],
    ours: &Contract,
    own: &[usize],
    delay: u32,
    fields: u32,
) -> Result<Vec<usize>, Vec<String>> {
    let Ok(text) = std::str::from_utf8(message) else {
        return Err(vec!["the hello is not text".into()]);
    };
    let Some((first, contract)) = text.split_once('\n') else {
        return Err(vec!["the hello has no contract".into()]);
    };
    let words: Vec<&str> = first.split(' ').collect();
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
    if their_delay != delay.to_string() {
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
}

/// Link to every peer, agree on the session, or say why not.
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
        provider: provider.clone(),
    });
    let mut client_tls = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| error.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(pinned.clone())
        .with_client_auth_cert(vec![certificate.clone()], key.clone_key())
        .map_err(|error| error.to_string())?;
    client_tls.alpn_protocols = vec![ALPN.to_vec()];
    let mut client = quinn::ClientConfig::new(Arc::new(
        QuicClientConfig::try_from(client_tls).map_err(|error| error.to_string())?,
    ));
    client.transport_config(transport(options.timeout));
    let mut endpoint = match options.listen {
        Some(listen) => {
            let mut tls = rustls::ServerConfig::builder_with_provider(provider)
                .with_protocol_versions(&[&rustls::version::TLS13])
                .map_err(|error| error.to_string())?
                .with_client_cert_verifier(pinned)
                .with_single_cert(vec![certificate], key)
                .map_err(|error| error.to_string())?;
            tls.alpn_protocols = vec![ALPN.to_vec()];
            let mut server = quinn::ServerConfig::with_crypto(Arc::new(
                QuicServerConfig::try_from(tls).map_err(|error| error.to_string())?,
            ));
            server.transport_config(transport(options.timeout));
            let endpoint =
                quinn::Endpoint::server(server, listen).map_err(|error| error.to_string())?;
            // The room driver reads the bound address from the first line.
            let bound = endpoint.local_addr().map_err(|error| error.to_string())?;
            println!("listening {bound}");
            endpoint
        }
        None => quinn::Endpoint::client(SocketAddr::new(client_address(&options.connect), 0))
            .map_err(|error| error.to_string())?,
    };
    endpoint.set_default_client_config(client);
    match admit(&endpoint, options, contract_text, contract, connected).await? {
        Ok(links) => Ok(Ok(Room { endpoint, links })),
        Err(refusal) => {
            // Turn away peers still waiting to link, and let the closes
            // reach the other peers before this one exits.
            while let Ok(Some(incoming)) =
                tokio::time::timeout(Duration::from_millis(50), endpoint.accept()).await
            {
                incoming.refuse();
            }
            let _ = tokio::time::timeout(Duration::from_secs(1), endpoint.wait_idle()).await;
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
/// link closed.
async fn admit(
    endpoint: &quinn::Endpoint,
    options: &PeerOptions,
    contract_text: &str,
    contract: &Contract,
    connected: [bool; 4],
) -> Result<Result<Vec<Link>, String>, String> {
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
            options.delay,
            options.fields,
        );
        if let Err(error) = send.write_all(&message).await {
            return refuse(&all, format!("the peer closed the link: {error}"));
        }
        if let Err(error) = send.finish() {
            return refuse(&all, format!("the peer closed the link: {error}"));
        }
        let message =
            match tokio::time::timeout(options.timeout, recv.read_to_end(SETUP_LIMIT)).await {
                Err(_) => return refuse(&all, "no answer in time".into()),
                Ok(Err(error)) => return refuse(&all, format!("reading the answer: {error}")),
                Ok(Ok(message)) => message,
            };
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
        let words: Vec<&str> = text.trim_end().split(' ').collect();
        let welcome = match words[..] {
            ["welcome", "ports", remote, "own", own, "epoch", epoch] => parse_ports(remote)
                .zip(parse_ports(own))
                .zip(epoch.parse::<u64>().ok()),
            _ => None,
        };
        let Some(((remote, own), epoch)) = welcome else {
            return refuse(&all, "the answer is malformed".into());
        };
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
            options.delay,
            options.fields,
        )
        .and_then(|theirs| {
            // A key links once, and only for its own seat.
            let twice = links
                .iter()
                .map(|link| identity(&link.connection))
                .chain(hellos.iter().map(|(connection, _, _)| identity(connection)))
                .any(|other| other.is_some() && other == pin);
            match seat_problem(&options.pins, pin, &theirs) {
                _ if twice => Err(vec!["the peer's key is already linked".into()]),
                Some(problem) => Err(vec![problem]),
                None => Ok(theirs),
            }
        });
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
    let mut answered = Vec::new();
    for ((connection, mut send, verdict), refusal) in hellos.into_iter().zip(&refusals) {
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
                    "welcome ports {} own {} epoch {epoch}\n",
                    port_list(&sends),
                    port_list(&options.ports)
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
    /// Run every request before this one, then wait for `Resume`.
    Pause(u32),
    Resume,
    /// This guest knows of the pause before this request.
    Heard(u32),
    /// This guest ran every request before the pause and waits.
    Paused(u32),
    /// This guest asks the host to pause the room for this many ms.
    AskPause(u32),
}

impl Control {
    fn encode(self) -> Vec<u8> {
        match self {
            Self::Stop(at) => format!("stop {at}\n"),
            Self::Pause(at) => format!("pause {at}\n"),
            Self::Resume => "resume\n".to_owned(),
            Self::Heard(at) => format!("heard {at}\n"),
            Self::Paused(at) => format!("paused {at}\n"),
            Self::AskPause(ms) => format!("ask-pause {ms}\n"),
        }
        .into_bytes()
    }

    fn parse(message: &[u8]) -> Option<Self> {
        let line = std::str::from_utf8(message).ok()?.strip_suffix('\n')?;
        if line == "resume" {
            return Some(Self::Resume);
        }
        let (word, number) = line.split_once(' ')?;
        let number: u32 = number.parse().ok()?;
        match word {
            "stop" => Some(Self::Stop(number)),
            "pause" => Some(Self::Pause(number)),
            "heard" => Some(Self::Heard(number)),
            "paused" => Some(Self::Paused(number)),
            "ask-pause" => Some(Self::AskPause(number)),
            _ => None,
        }
    }

    /// Whether a host sends this message, rather than a guest.
    fn sent_by_host(self) -> bool {
        matches!(self, Self::Stop(_) | Self::Pause(_) | Self::Resume)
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

/// The last request count every peer can reach once a peer is gone: no
/// request needs an entry of its ports past those held.
fn agreed_stop(held: u32, delay: u32, fields: u32) -> u32 {
    held.saturating_add(delay).min(fields)
}

/// One peer's session state across its links.
struct Peer<'a> {
    options: &'a PeerOptions,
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
        let cap = link.cap;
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
        Ok(())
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
        let pin = identity(&connection);
        let verdict = check_hello(
            hello,
            self.contract,
            &options.ports,
            options.delay,
            options.fields,
        )
        .map_err(|reasons| reasons.join("\n"))
        .and_then(|theirs| match seat_problem(&options.pins, pin, &theirs) {
            Some(problem) => Err(problem),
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
            Ok((index, theirs))
        });
        let text = match verdict {
            Ok((index, theirs)) => {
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
                let text = format!(
                    "welcome ports {} own {} epoch {epoch}\n",
                    port_list(&link.send),
                    port_list(&options.ports)
                );
                self.rejoined.push(Rejoined {
                    ports: link.recv.clone(),
                    held: down.held,
                    down_ms: down.since.elapsed().as_secs_f64() * 1e3,
                    cause: down.cause,
                });
                spawn_readers(index, &link, &self.tell, true);
                self.closing.0.push(connection.clone());
                self.links[index] = link;
                text
            }
            Err(reason) => format!("refused\n{reason}\n"),
        };
        tokio::spawn(async move {
            if send.write_all(text.as_bytes()).await.is_ok() {
                let _ = send.finish();
            }
            if text.starts_with("refused") {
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
        if self.handle(event)? && self.options.relay {
            for index in (0..self.links.len()).filter(|&index| index != from) {
                self.send(index, false);
            }
        }
        Ok(())
    }

    fn control(&mut self, from: usize, message: Control) -> Result<(), String> {
        match message {
            Control::Stop(stop) => {
                self.stop = Some(self.stop.map_or(stop, |earlier| earlier.min(stop)));
            }
            // The host withholds what would let this peer pass the pause
            // until the pause has arrived, so a late one is a fault.
            Control::Pause(at) if at < self.checked => {
                return Err(format!(
                    "the pause at {at} arrived after this peer passed it"
                ));
            }
            Control::Pause(at) if self.pause.is_none() && self.paused_at.is_none() => {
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
            Control::AskPause(ms) => self.agree_pause(ms),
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
    fn agree_pause(&mut self, ms: u32) {
        let options = self.options;
        if self.pause.is_some()
            || self.paused_at.is_some()
            || self.stop.is_some()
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
            .saturating_add(options.delay + 1)
            .max(self.checked);
        if at >= options.fields {
            return;
        }
        self.pause = Some(at);
        self.pause_ms = ms;
        self.waiting = vec![false; self.links.len()];
        let cap = at.saturating_sub(options.delay + 1);
        for link in self.links.iter_mut().filter(|link| link.closed.is_none()) {
            link.cap = cap;
            send_control(&link.connection, Control::Pause(at));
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
        if self.options.relay {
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
        let relay = self.options.relay;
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
                let held = self.store.contiguous(&link.recv);
                let cause = match &error {
                    quinn::ConnectionError::ApplicationClosed(close)
                        if close.error_code == LEAVE.into() =>
                    {
                        "left".to_owned()
                    }
                    quinn::ConnectionError::ApplicationClosed(close)
                        if close.error_code == DROP.into() =>
                    {
                        "dropped".to_owned()
                    }
                    quinn::ConnectionError::TimedOut => "lost".to_owned(),
                    other => other.to_string(),
                };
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
    /// run further: stop the room there.
    fn depart(&mut self, index: usize, held: u32, cause: String) {
        let fields = self.options.fields;
        self.departed.push(Departure {
            ports: self.links[index].recv.clone(),
            held,
            cause,
        });
        let stop = agreed_stop(held, self.options.delay, fields);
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

    /// Both peers of the link hold every entry it carries that the
    /// session uses: all of them, or after a stop those the stop's last
    /// request needs. A departed peer's link counts as complete; one that
    /// may still rejoin only once both peers hold those entries.
    fn complete(&self, index: usize) -> bool {
        let link = &self.links[index];
        let needed = match self.stop {
            Some(stop) => stop.saturating_sub(self.options.delay),
            None => self.options.fields,
        };
        // A host keeps a link open until its guest has the latest stop.
        let told = self.stop.is_none_or(|stop| {
            !self.options.relay
                || link.stop_acked.load(std::sync::atomic::Ordering::Relaxed) == stop
        });
        (link.closed == Some(false) && self.down[index].is_none())
            || (told
                && link.acked.iter().all(|&acked| acked >= needed)
                && self.store.contiguous(&link.recv) >= needed)
    }
}

async fn peer_session(options: PeerOptions) -> Result<ExitCode, String> {
    let bytes = std::fs::read(&options.image).map_err(|error| error.to_string())?;
    let script_text = std::fs::read_to_string(&options.script).map_err(|e| e.to_string())?;
    let script = Script::parse(&script_text)
        .map_err(|error| format!("{}: {error}", options.script.display()))?;
    let contract_text =
        std::fs::read_to_string(&options.contract).map_err(|error| error.to_string())?;
    let contract = Contract::parse(&contract_text)?;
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
    let Room { endpoint, links } =
        match setup(&options, &contract_text, &contract, connected).await? {
            Ok(room) => room,
            Err(refusal) => {
                eprintln!("{refusal}");
                return Ok(ExitCode::from(1));
            }
        };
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
    let mut peer = Peer {
        options: &options,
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
    };
    // The machine runs on its own thread, so that this one keeps serving
    // the links during a field.
    let (to_machine, requests) = std::sync::mpsc::channel::<[Option<ControllerState>; 4]>();
    let (machine_done, mut done_fields) = tokio::sync::mpsc::unbounded_channel();
    let machine = std::thread::spawn(move || {
        let mut session = boot(&bytes);
        for ports in requests {
            let start = Instant::now();
            run(&mut session, ports);
            let field = (digest(&session), start.elapsed().as_nanos());
            if machine_done.send(field).is_err() {
                break;
            }
        }
    });
    let rest = at_rest(&script);
    let all: Vec<usize> = (0..4).filter(|&port| connected[port]).collect();
    let mut produced = Vec::with_capacity(fields as usize);
    let mut digests = Vec::with_capacity(fields as usize);
    // Pacing: request `anchor.1` is due at `anchor.0`.
    let mut anchor = (Instant::now(), 0u32);
    let mut left = None;
    let mut left_acked = false;
    'requests: for request in 0..fields {
        if peer.stop.is_some_and(|stop| request >= stop) {
            break;
        }
        if options.pause_at == Some(request) {
            if options.relay {
                peer.agree_pause(options.pause_ms);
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
            let waited = Instant::now();
            while peer.links[0].acked.iter().any(|&acked| acked < request)
                && waited.elapsed() < options.timeout
            {
                peer.resend();
                peer.pump(Duration::from_millis(5)).await?;
            }
            left_acked = peer.links[0].acked.iter().all(|&acked| acked >= request);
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
        produced.push(now_us());
        for index in 0..peer.links.len() {
            peer.send(index, false);
        }
        let ports = match request.checked_sub(options.delay) {
            None => rest,
            Some(entry) => {
                let waited = Instant::now();
                let mut stalled = false;
                while all
                    .iter()
                    .any(|&port| peer.store.get(port, entry).is_none())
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
                    if waited.elapsed() > options.timeout * 2 + options.rejoin {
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
                    ports[port] = peer.store.get(port, entry).map(ControllerState::from);
                }
                ports
            }
        };
        to_machine
            .send(ports)
            .map_err(|_| "the emulation thread stopped")?;
        let (digest, ns) = peer.field(&mut done_fields).await?;
        digests.push(digest);
        peer.stats.run_ns += ns;
    }
    drop(to_machine);
    machine.join().map_err(|_| "the emulation thread failed")?;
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
    while !finished(&peer) && finishing.elapsed() < options.timeout * 2 + options.rejoin {
        peer.resend();
        if peer.pump(Duration::from_millis(5)).await.is_err() {
            break;
        }
    }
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
    let _ = tokio::time::timeout(Duration::from_secs(1), endpoint.wait_idle()).await;
    let stats = &peer.stats;
    let arrived: serde_json::Map<String, serde_json::Value> = (0..4)
        .filter(|&port| connected[port] && !options.ports.contains(&port))
        .map(|port| ((port + 1).to_string(), peer.arrived[port].clone().into()))
        .collect();
    let report = serde_json::json!({
        "relay": options.relay,
        "ports": options.ports.iter().map(|port| port + 1).collect::<Vec<_>>(),
        "links": reports,
        "delay": options.delay,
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
        "rejoins": peer.rejoins,
        "rejoined": peer.rejoined.iter().map(|rejoin| serde_json::json!({
            "ports": rejoin.ports.iter().map(|port| port + 1).collect::<Vec<_>>(),
            "held": rejoin.held,
            "down_ms": rejoin.down_ms,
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

/// Start one peer; for a listening peer, read the address it bound.
fn start(command: &mut Command, listens: bool) -> Result<(Child, Option<String>), String> {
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
        address = line.trim().strip_prefix("listening ").map(str::to_owned);
    }
    let output = std::thread::spawn(move || {
        let (mut out, mut error) = (String::new(), String::new());
        let _ = std::io::Read::read_to_string(&mut stdout, &mut out);
        let _ = std::io::Read::read_to_string(&mut stderr, &mut error);
        (out, error)
    });
    Ok((Child { process, output }, address))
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
            "--drop" | "--timeout-ms" | "--pace-hz" => {
                extra.push(arg.clone());
                extra.push(value(&mut args, name)?.into());
            }
            "--reorder" => extra.push(arg.clone()),
            "--noise" => noise = true,
            "--ipv6" => listen = "[::1]:0",
            _ if name.starts_with("--") => return Err(format!("unknown option {name}")),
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
    let departing = matches!(
        case.as_str(),
        "guest-leaves" | "guest-vanishes" | "guest-drops-late"
    );
    let pausing = matches!(case.as_str(), "guest-pauses" | "host-pauses");
    let dropping = matches!(case.as_str(), "guest-drops" | "guest-drops-late");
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
    // The faulty peer of each refusal case is the last one.
    let faulty = peers - 1;
    let faulty_contract = directory.join("faulty.contract");
    let text = std::fs::read_to_string(&contract).map_err(|error| error.to_string())?;
    let faulty_text = match case.as_str() {
        "other-contract" => text.replace("\ncpu reference\n", "\ncpu native\n"),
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
    let mut addresses: Vec<String> = Vec::new();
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
        for other in (0..peers).filter(|&other| other != index) {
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
        command.args([
            "--ports",
            ports,
            "--fields",
            &fields.to_string(),
            "--delay",
            &peer_delay.to_string(),
            "--seed",
            &index.to_string(),
        ]);
        command.args(&extra);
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
            if is_faulty {
                command.args([
                    "--drop-at",
                    &leave_at.to_string(),
                    "--drop-ms",
                    &drop_ms.to_string(),
                ]);
            }
        } else if is_faulty && departing {
            let option = if case == "guest-leaves" {
                "--leave-at"
            } else {
                "--vanish-at"
            };
            command.args([option, &leave_at.to_string()]);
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
        for address in &addresses[..connect] {
            command.args(["--connect", address]);
        }
        command.args([&image, &script_path]);
        let (child, address) = start(&mut command, accept > 0)?;
        children.push(child);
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
    let mut outputs = Vec::new();
    for mut child in children {
        let status = child.process.wait().map_err(|error| error.to_string())?;
        let (out, error) = child.output.join().map_err(|_| "a reader thread failed")?;
        outputs.push((status.code(), out, error.trim().to_owned()));
    }
    if case != "ok" && !departing && !pausing && !dropping {
        // Every peer must stop before the session: none reports one.
        let refused = outputs.iter().all(|(code, out, _)| {
            *code == Some(1) && out.lines().all(|line| line.starts_with("listening "))
        });
        let report = serde_json::json!({
            "case": case,
            "topology": topology,
            "refused": refused,
            "exits": outputs.iter().map(|(code, _, _)| *code).collect::<Vec<_>>(),
            "stderr": outputs.iter().map(|(_, _, error)| error.clone()).collect::<Vec<_>>(),
        });
        println!("{report}");
        return Ok(if refused {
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
        return Err(format!("peer {index} failed with {code:?}: {error}"));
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
    let expected: Vec<String> = plain(&bytes, &script, fields, delay)
        .iter()
        .map(|digest| hex(digest))
        .collect();
    let mut reports = Vec::new();
    for (index, (_, out, _)) in outputs.iter().enumerate() {
        if case == "guest-vanishes" && index == faulty {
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
    }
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
            let relayed = routed && from != 0 && receiver != 0;
            for (made, came) in produced.iter().zip(times.as_array().into_iter().flatten()) {
                let (Some(made), Some(came)) = (made.as_u64(), came.as_u64()) else {
                    continue;
                };
                if came == 0 {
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
    let agreed = if departing {
        let stop = stops[0].filter(|_| stops.iter().all(|other| *other == stops[0]));
        let latest = u64::from(leave_at + delay).min(u64::from(fields));
        // The host saw exactly the faulty guest go, for the case's reason,
        // and stopped where the entries it held end.
        let departed = reports[0]["departed"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let seat: Vec<serde_json::Value> = parse_ports(&seats[faulty])
            .unwrap_or_default()
            .iter()
            .map(|port| (port + 1).into())
            .collect();
        let cause = match case.as_str() {
            "guest-leaves" => "left",
            "guest-drops-late" => "dropped",
            _ => "lost",
        };
        let host_saw = match departed.as_slice() {
            [departure] => {
                departure["ports"].as_array() == Some(&seat)
                    && departure["cause"] == cause
                    && departure["held"]
                        .as_u64()
                        .map(|held| (held + u64::from(delay)).min(u64::from(fields)))
                        == stop
            }
            _ => false,
        };
        let left_in_order = case != "guest-leaves"
            || (stop == Some(latest)
                && reports
                    .iter()
                    .any(|report| report["left_at"].as_u64() == Some(u64::from(leave_at))));
        stop.filter(|&stop| host_saw && left_in_order && stop <= latest)
    } else {
        stops
            .iter()
            .all(Option::is_none)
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
    let pause_ok = if pausing {
        paused.is_some()
    } else {
        pauses.iter().all(Option::is_none)
    };
    // A guest that dropped within the window linked again once, and the
    // host saw exactly that seat come back; otherwise nobody rejoined.
    let rejoined =
        |report: &serde_json::Value| report["rejoined"].as_array().cloned().unwrap_or_default();
    let rejoin_ok = if case == "guest-drops" {
        let seat: Vec<serde_json::Value> = parse_ports(&seats[faulty])
            .unwrap_or_default()
            .iter()
            .map(|port| (port + 1).into())
            .collect();
        let back = rejoined(&reports[0]);
        matches!(back.as_slice(), [rejoin] if rejoin["ports"].as_array() == Some(&seat)
            && rejoin["cause"] == "dropped"
            && rejoin["held"].as_u64().is_some_and(|held| held <= u64::from(leave_at)))
            && reports[faulty]["rejoins"] == 1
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
    let mut matched = agreed.is_some() && pause_ok && rejoin_ok;
    let mut peers_out = Vec::new();
    for mut report in reports {
        let digests: Vec<String> =
            serde_json::from_value(report["digests"].take()).map_err(|e| e.to_string())?;
        let first = digests
            .iter()
            .zip(&expected)
            .position(|(ours, plain)| ours != plain);
        // A peer that left ran to its leaving request; the others to the
        // agreed stop.
        let length = report["left_at"]
            .as_u64()
            .or(agreed)
            .unwrap_or(u64::from(fields));
        let same = first.is_none() && digests.len() as u64 == length;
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

    const CONTRACT: &str = "pinch64-session-contract 2
core 6c9d8cd8d8f34d17be824f89f6b20f9fe44887097c5c29ad85492bcafc3a4ac6
host ed7a78bd5e8a6affefa9201d64b56ea3d4439f0d3217ab04ff3f7f862be5a36a
render off
renderer none
cpu reference
rsp reference
cartridge save none television ntsc clock no
program c88b04b782682e4d02dad7e6b97a4c46db37d76c3f66affaf4db1de6b03eabf1
patches none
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
    fn a_departure_stops_the_room_where_its_entries_end() {
        // Entries 0 to 119 held with delay 2: requests 0 to 121 can run.
        assert_eq!(agreed_stop(120, 2, 240), 122);
        assert_eq!(agreed_stop(0, 2, 240), 2);
        assert_eq!(agreed_stop(239, 2, 240), 240);
        for message in [
            Control::Stop(122),
            Control::Pause(7),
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
    fn a_hello_is_checked_against_this_peers_session() {
        let ours = Contract::parse(CONTRACT).unwrap();
        assert_eq!(
            check_hello(&hello(CONTRACT, &[1, 3], &[0], 2, 240), &ours, &[0], 2, 240),
            Ok(vec![1, 3])
        );
        let reasons =
            check_hello(&hello(CONTRACT, &[1], &[2], 3, 120), &ours, &[0], 2, 240).unwrap_err();
        assert_eq!(
            reasons,
            [
                "the peer seats this peer on ports 3, not 1",
                "another input delay: here 2, the peer 3",
                "another session length: here 240 requests, the peer 120",
            ]
        );
        let native = CONTRACT.replace("cpu reference", "cpu native");
        let reasons =
            check_hello(&hello(&native, &[1], &[0], 2, 240), &ours, &[0], 2, 240).unwrap_err();
        assert!(reasons[0].contains("cpu native"), "{reasons:?}");
        for message in [&b"hello"[..], b"\xff\n", b"hi ports 2\nx"] {
            assert!(check_hello(message, &ours, &[0], 2, 240).is_err());
        }
        let bad_ports = check_hello(
            b"hello ports 9 you 1 delay 2 fields 240\n",
            &ours,
            &[0],
            2,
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
