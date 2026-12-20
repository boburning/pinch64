// SPDX-License-Identifier: GPL-3.0-or-later

//! Carry a Pinch64 delay session between two processes over QUIC and
//! compare every field's machine state with a plain run of the same
//! confirmed script.
//!
//! - `keygen DIR` writes a self-signed certificate and key for one peer and
//!   prints its pin, the SHA-256 of the certificate.
//! - `peer` runs one side. The host listens, the guest connects; each pins
//!   the other's certificate, so a peer with another key cannot join in
//!   either direction. Over one reliable stream the guest sends its session
//!   contract and ports and the host answers with its own ports and a
//!   session epoch, or refuses with the contract's differences. Then each
//!   peer sends its own ports' entries as QUIC datagrams, resending every
//!   entry the other has not acknowledged, and runs request `r` with every
//!   port's entry `r - DELAY`.
//! - `pair` runs the plain session itself, starts both peers as child
//!   processes on loopback and compares their field digests with it.
//!
//! See README.md for the options and results.

mod wire;

use std::net::{Ipv4Addr, SocketAddr};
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
use wire::{Entries, Pad, Received};

const ALPN: &[u8] = b"pinch64-quic-trial/1";
/// The largest setup message either peer reads.
const SETUP_LIMIT: usize = 64 * 1024;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("keygen") => keygen(&args[1..]),
        Some("peer") => peer(&args[1..]),
        Some("pair") => pair(&args[1..]),
        _ => Err(String::from(
            "usage: pinch64-quic-trial keygen DIR | peer ... | pair ... (see README.md)",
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

/// Accepts exactly one certificate: the pinned one. Signatures are still
/// checked, so a peer must hold the pinned certificate's key.
#[derive(Debug)]
struct Pinned {
    pin: [u8; 32],
    provider: Arc<CryptoProvider>,
}

impl Pinned {
    fn check(&self, certificate: &CertificateDer<'_>) -> Result<(), rustls::Error> {
        if pin_of(certificate) == self.pin {
            Ok(())
        } else {
            Err(rustls::Error::General(String::from(
                "the peer's certificate is not the pinned one",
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
    listen: Option<SocketAddr>,
    connect: Option<SocketAddr>,
    keys: PathBuf,
    peer_pin: [u8; 32],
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
    /// Longest wait for the other peer's entry or setup.
    timeout: Duration,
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
        connect: None,
        keys: PathBuf::new(),
        peer_pin: [0; 32],
        contract: PathBuf::new(),
        ports: Vec::new(),
        delay: 2,
        fields: 0,
        drop: 0,
        reorder: false,
        noise: false,
        timeout: Duration::from_secs(10),
        image: PathBuf::new(),
        script: PathBuf::new(),
    };
    let mut positional = Vec::new();
    let mut pinned = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let name = arg.as_str();
        match name {
            "--listen" => options.listen = Some(number(value(&mut args, name)?, name)?),
            "--connect" => options.connect = Some(number(value(&mut args, name)?, name)?),
            "--keys" => options.keys = value(&mut args, name)?.into(),
            "--peer-pin" => {
                options.peer_pin = parse_pin(value(&mut args, name)?)?;
                pinned = true;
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
            "--timeout-ms" => {
                options.timeout = Duration::from_millis(number(value(&mut args, name)?, name)?)
            }
            _ if name.starts_with("--") => return Err(format!("unknown option {name}")),
            _ => positional.push(arg.clone()),
        }
    }
    let [image, script] =
        <[String; 2]>::try_from(positional).map_err(|_| "peer: IMAGE SCRIPT after the options")?;
    if options.listen.is_some() == options.connect.is_some() {
        return Err("peer: give exactly one of --listen and --connect".into());
    }
    if !pinned || options.ports.is_empty() || options.fields == 0 || options.drop > 90 {
        return Err(
            "peer: --peer-pin, --ports and --fields are required; --drop is 0 to 90".into(),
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

/// The guest's setup message: one line of words, then its contract.
fn hello(contract: &str, ports: &[usize], delay: u32, fields: u32) -> Vec<u8> {
    format!(
        "hello ports {} delay {delay} fields {fields}\n{contract}",
        port_list(ports)
    )
    .into_bytes()
}

/// Why two peers' ports cannot run the session: together they must own
/// each connected port once.
fn port_problem(ours: &[usize], theirs: &[usize], connected: [bool; 4]) -> Option<String> {
    let mut all: Vec<usize> = ours.iter().chain(theirs).copied().collect();
    all.sort_unstable();
    let expected: Vec<usize> = (0..4).filter(|&port| connected[port]).collect();
    (all != expected).then(|| {
        format!(
            "the peers must own the connected ports {}, each once",
            port_list(&expected)
        )
    })
}

/// The host's answer to a hello, as the text it sends: `welcome` with its
/// ports and the epoch, or `refused` with one reason per line. With the
/// welcome comes the guest's ports.
fn answer(
    message: &[u8],
    ours: &Contract,
    ports: &[usize],
    delay: u32,
    fields: u32,
    connected: [bool; 4],
    epoch: u64,
) -> (String, Option<Vec<usize>>) {
    let refuse = |reasons: Vec<String>| (format!("refused\n{}\n", reasons.join("\n")), None);
    let Ok(text) = std::str::from_utf8(message) else {
        return refuse(vec!["the hello is not text".into()]);
    };
    let Some((first, contract)) = text.split_once('\n') else {
        return refuse(vec!["the hello has no contract".into()]);
    };
    let words: Vec<&str> = first.split(' ').collect();
    let (remote, their_delay, their_fields) = match words[..] {
        [
            "hello",
            "ports",
            remote,
            "delay",
            their_delay,
            "fields",
            their_fields,
        ] => (parse_ports(remote), their_delay, their_fields),
        _ => return refuse(vec!["the hello's first line is malformed".into()]),
    };
    let mut reasons = match Contract::parse(contract) {
        Ok(theirs) => ours.differences(&theirs),
        Err(error) => vec![format!("the peer's contract: {error}")],
    };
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
    match &remote {
        None => reasons.push("the peer's ports are malformed".into()),
        Some(remote) => reasons.extend(port_problem(ports, remote, connected)),
    }
    if !reasons.is_empty() {
        return refuse(reasons);
    }
    (
        format!("welcome ports {} epoch {epoch}\n", port_list(ports)),
        remote,
    )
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
        .max_concurrent_uni_streams(0u8.into())
        .max_concurrent_bidi_streams(1u8.into());
    Arc::new(transport)
}

/// What a peer learns at setup, beyond its own options.
struct Setup {
    epoch: u64,
    /// The other peer's ports, counted from 0.
    remote: Vec<usize>,
}

#[derive(Default)]
struct Stats {
    sent: u64,
    dropped: u64,
    received: u64,
    rejected: u64,
    stale: u64,
    stall_ns: u128,
    stalls: u64,
    longest_stall_ns: u128,
    run_ns: u128,
}

fn peer(args: &[String]) -> Result<ExitCode, String> {
    let options = parse_peer(args)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    runtime.block_on(peer_session(options))
}

/// Connect, agree on the session, or say why not.
async fn setup(
    options: &PeerOptions,
    contract_text: &str,
    contract: &Contract,
    connected: [bool; 4],
) -> Result<Result<(quinn::Endpoint, quinn::Connection, Setup), String>, String> {
    let (certificate, key) = keys(&options.keys)?;
    // rustls 0.23.49 deprecates its ring provider (no post-quantum key
    // exchange); see README.md on the provider choice.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let pinned = Arc::new(Pinned {
        pin: options.peer_pin,
        provider: provider.clone(),
    });
    if let Some(listen) = options.listen {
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
        // The pair driver reads the bound address from the first line.
        let bound = endpoint.local_addr().map_err(|error| error.to_string())?;
        println!("listening {bound}");
        let incoming = tokio::time::timeout(options.timeout, endpoint.accept())
            .await
            .map_err(|_| "no peer connected in time")?
            .ok_or("the endpoint closed")?;
        let connection = match incoming.await {
            Ok(connection) => connection,
            Err(error) => return Ok(Err(format!("the handshake failed: {error}"))),
        };
        let (mut send, mut recv) = tokio::time::timeout(options.timeout, connection.accept_bi())
            .await
            .map_err(|_| "no hello in time")?
            .map_err(|error| error.to_string())?;
        let message = tokio::time::timeout(options.timeout, recv.read_to_end(SETUP_LIMIT))
            .await
            .map_err(|_| "the hello did not end in time")?
            .map_err(|error| format!("reading the hello: {error}"))?;
        // A new epoch for each session, so a datagram from another session
        // between the same keys is rejected.
        let epoch = u64::from_le_bytes(
            Sha256::digest(format!("{:?} {bound}", std::time::SystemTime::now()))[..8]
                .try_into()
                .expect("8 bytes"),
        );
        let (text, remote) = answer(
            &message,
            contract,
            &options.ports,
            options.delay,
            options.fields,
            connected,
            epoch,
        );
        send.write_all(text.as_bytes())
            .await
            .map_err(|error| error.to_string())?;
        send.finish().map_err(|error| error.to_string())?;
        let Some(remote) = remote else {
            // Let the answer reach the peer before closing.
            let _ = tokio::time::timeout(Duration::from_secs(2), send.stopped()).await;
            connection.close(1u32.into(), b"refused");
            return Ok(Err(format!("refused the peer:\n{}", text.trim_end())));
        };
        Ok(Ok((endpoint, connection, Setup { epoch, remote })))
    } else {
        let mut tls = rustls::ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|error| error.to_string())?
            .dangerous()
            .with_custom_certificate_verifier(pinned)
            .with_client_auth_cert(vec![certificate], key)
            .map_err(|error| error.to_string())?;
        tls.alpn_protocols = vec![ALPN.to_vec()];
        let mut client = quinn::ClientConfig::new(Arc::new(
            QuicClientConfig::try_from(tls).map_err(|error| error.to_string())?,
        ));
        client.transport_config(transport(options.timeout));
        let local: SocketAddr = (Ipv4Addr::LOCALHOST, 0).into();
        let mut endpoint = quinn::Endpoint::client(local).map_err(|error| error.to_string())?;
        endpoint.set_default_client_config(client);
        let target = options.connect.expect("checked");
        let connecting = endpoint
            .connect(target, "pinch64-peer")
            .map_err(|error| error.to_string())?;
        let connection = match tokio::time::timeout(options.timeout, connecting).await {
            Err(_) => return Ok(Err("the handshake timed out".into())),
            Ok(Err(error)) => return Ok(Err(format!("the handshake failed: {error}"))),
            Ok(Ok(connection)) => connection,
        };
        let (mut send, mut recv) = match connection.open_bi().await {
            Ok(streams) => streams,
            Err(error) => return Ok(Err(format!("the host closed the connection: {error}"))),
        };
        let sent = send
            .write_all(&hello(
                contract_text,
                &options.ports,
                options.delay,
                options.fields,
            ))
            .await;
        if let Err(error) = sent {
            return Ok(Err(format!("the host closed the connection: {error}")));
        }
        send.finish().map_err(|error| error.to_string())?;
        let message =
            match tokio::time::timeout(options.timeout, recv.read_to_end(SETUP_LIMIT)).await {
                Err(_) => return Ok(Err("no answer in time".into())),
                Ok(Err(error)) => return Ok(Err(format!("reading the answer: {error}"))),
                Ok(Ok(message)) => message,
            };
        let text = String::from_utf8(message).map_err(|_| "the answer is not text")?;
        if let Some(reasons) = text.strip_prefix("refused\n") {
            return Ok(Err(format!(
                "the host refused this peer:\n{}",
                reasons.trim_end()
            )));
        }
        let words: Vec<&str> = text.trim_end().split(' ').collect();
        let (remote, epoch) = match words[..] {
            ["welcome", "ports", remote, "epoch", epoch] => (
                parse_ports(remote).ok_or("the answer's ports are malformed")?,
                number::<u64>(epoch, "epoch")?,
            ),
            _ => return Err("the answer is malformed".into()),
        };
        if let Some(problem) = port_problem(&options.ports, &remote, connected) {
            connection.close(1u32.into(), b"refused");
            return Ok(Err(format!("the host's ports do not fit: {problem}")));
        }
        Ok(Ok((endpoint, connection, Setup { epoch, remote })))
    }
}

/// Sends input datagrams: entries from the other peer's acknowledgement up
/// to `known`, at most a window of them, with this peer's own
/// acknowledgement. Fault injection drops or reorders them here.
struct Sender<'a> {
    options: &'a PeerOptions,
    script: &'a Script,
    epoch: u64,
    sequence: u64,
    held: Option<Vec<u8>>,
    /// When a datagram was last sent, for resends.
    last: Instant,
    /// Send without fault injection: the closing acknowledgements.
    exempt: bool,
}

impl Sender<'_> {
    fn local(&self, entry: u32) -> Vec<Pad> {
        let ports = self.script.ports_at(u64::from(entry));
        self.options
            .ports
            .iter()
            .map(|&port| Pad::from(ports[port].unwrap_or_default()))
            .collect()
    }

    fn send(
        &mut self,
        connection: &quinn::Connection,
        stats: &mut Stats,
        acked: u32,
        known: u32,
        holding: u32,
    ) {
        self.last = Instant::now();
        let last = known.min(acked.saturating_add(wire::WINDOW));
        let entries: Vec<Vec<Pad>> = (acked..last).map(|entry| self.local(entry)).collect();
        let datagram = wire::encode(self.epoch, acked, holding, &entries);
        self.sequence += 1;
        // Each role drops its own choice of sequence numbers.
        let role = u64::from(self.options.listen.is_some()) << 63;
        if !self.exempt && wire::dropped(self.sequence ^ role, self.options.drop) {
            stats.dropped += 1;
            return;
        }
        let mut out = vec![datagram];
        if self.options.reorder && !self.exempt {
            match self.held.take() {
                Some(earlier) => out.push(earlier),
                None => self.held = out.pop(),
            }
        }
        if self.options.noise {
            let mut noise = wire::encode(self.epoch, acked, holding, &entries);
            match self.sequence % 3 {
                0 => noise[1] ^= 1,
                1 => noise.push(0),
                _ => noise[9..13].copy_from_slice(&u32::MAX.to_le_bytes()),
            }
            out.push(noise);
        }
        for datagram in out {
            if connection.send_datagram(datagram.into()).is_ok() {
                stats.sent += 1;
            }
        }
    }
}

/// The close code of a session in which both peers hold every entry. It is
/// not 0, which Quinn uses when a connection is dropped without a close.
const DONE: u32 = 2;

/// Closes the connection with code 1 unless it was taken.
struct Closing(Option<quinn::Connection>);

impl Drop for Closing {
    fn drop(&mut self) {
        if let Some(connection) = &self.0 {
            connection.close(1u32.into(), b"failed");
        }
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
    let (endpoint, connection, setup) =
        match setup(&options, &contract_text, &contract, connected).await? {
            Ok(done) => done,
            Err(refusal) => {
                eprintln!("{refusal}");
                return Ok(ExitCode::from(1));
            }
        };
    let setup_ns = started.elapsed().as_nanos();
    // Any early return from here on closes with code 1, so that the other
    // peer never mistakes it for a completed session.
    let mut closing = Closing(Some(connection.clone()));
    let mut session = boot(&bytes);

    let mut stats = Stats::default();
    let rest = at_rest(&script);
    let mut remote = Entries::new(options.fields, setup.remote.len());
    // The other peer holds every entry of ours before this.
    let mut acked = 0u32;
    let mut sender = Sender {
        options: &options,
        script: &script,
        epoch: setup.epoch,
        sequence: 0,
        held: None,
        last: Instant::now(),
        exempt: false,
    };
    let mut digests = Vec::with_capacity(options.fields as usize);
    for request in 0..options.fields {
        // This request's local entries exist once the request starts.
        sender.send(
            &connection,
            &mut stats,
            acked,
            request + 1,
            remote.contiguous(),
        );
        let ports = match request.checked_sub(options.delay) {
            None => rest,
            Some(entry) => {
                let waited = Instant::now();
                let mut stalled = false;
                while remote.get(entry).is_none() {
                    stalled = true;
                    if waited.elapsed() > options.timeout {
                        eprintln!("the peer sent no entry {entry} in time");
                        return Ok(ExitCode::from(1));
                    }
                    let read =
                        tokio::time::timeout(Duration::from_millis(5), connection.read_datagram())
                            .await;
                    match read {
                        Ok(Ok(datagram)) => {
                            receive(&datagram, &setup, &mut remote, &mut acked, &mut stats)?
                        }
                        Ok(Err(error)) => return Err(format!("the connection ended: {error}")),
                        Err(_) => {}
                    }
                    // Send again what is unacknowledged every 5 ms, even
                    // while other datagrams arrive.
                    if sender.last.elapsed() >= Duration::from_millis(5) {
                        sender.send(
                            &connection,
                            &mut stats,
                            acked,
                            request + 1,
                            remote.contiguous(),
                        );
                    }
                }
                if stalled {
                    let ns = waited.elapsed().as_nanos();
                    stats.stalls += 1;
                    stats.stall_ns += ns;
                    stats.longest_stall_ns = stats.longest_stall_ns.max(ns);
                }
                let mut ports = rest;
                for (&port, pad) in options.ports.iter().zip(sender.local(entry)) {
                    ports[port] = Some(pad.into());
                }
                let theirs = remote.get(entry).expect("arrived");
                for (&port, &pad) in setup.remote.iter().zip(theirs) {
                    ports[port] = Some(pad.into());
                }
                ports
            }
        };
        // Take what has arrived without waiting.
        while let Ok(Ok(datagram)) =
            tokio::time::timeout(Duration::ZERO, connection.read_datagram()).await
        {
            receive(&datagram, &setup, &mut remote, &mut acked, &mut stats)?;
        }
        let start = Instant::now();
        run(&mut session, ports);
        digests.push(digest(&session));
        stats.run_ns += start.elapsed().as_nanos();
    }
    // Keep sending until the other peer holds every entry, and keep
    // acknowledging until it has every entry of ours. A peer closes with
    // code DONE only once both hold every entry, so that close stands in for
    // an acknowledgement lost on the way.
    let finishing = Instant::now();
    let done = |acked: u32, remote: &Entries| {
        acked >= options.fields && remote.contiguous() >= options.fields
    };
    while !done(acked, &remote) && finishing.elapsed() < options.timeout {
        if sender.last.elapsed() >= Duration::from_millis(5) {
            sender.send(
                &connection,
                &mut stats,
                acked,
                options.fields,
                remote.contiguous(),
            );
        }
        let read = tokio::time::timeout(Duration::from_millis(5), connection.read_datagram()).await;
        match read {
            Ok(Ok(datagram)) => receive(&datagram, &setup, &mut remote, &mut acked, &mut stats)?,
            Ok(Err(quinn::ConnectionError::ApplicationClosed(close)))
                if close.error_code == DONE.into() =>
            {
                acked = options.fields;
                break;
            }
            Ok(Err(_)) => break,
            Err(_) => {}
        }
    }
    let complete = done(acked, &remote);
    // Acknowledge the end a few more times, without fault injection: the
    // other peer may still wait for it.
    sender.exempt = true;
    for _ in 0..3 {
        sender.send(
            &connection,
            &mut stats,
            acked,
            options.fields,
            remote.contiguous(),
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let rtt = connection.rtt();
    let path = connection.stats().path;
    closing.0 = None;
    connection.close(if complete { DONE } else { 1 }.into(), b"done");
    let _ = tokio::time::timeout(Duration::from_secs(1), endpoint.wait_idle()).await;
    let report = serde_json::json!({
        "role": if options.listen.is_some() { "host" } else { "guest" },
        "ports": options.ports.iter().map(|port| port + 1).collect::<Vec<_>>(),
        "remote_ports": setup.remote.iter().map(|port| port + 1).collect::<Vec<_>>(),
        "delay": options.delay,
        "fields": options.fields,
        "setup_ms": setup_ns as f64 / 1e6,
        "rtt_us": rtt.as_micros() as u64,
        "lost_packets": path.lost_packets,
        "sent_datagrams": stats.sent,
        "dropped_datagrams": stats.dropped,
        "received_datagrams": stats.received,
        "rejected_datagrams": stats.rejected,
        "stale_entries": stats.stale,
        "stalls": stats.stalls,
        "stall_ms": stats.stall_ns as f64 / 1e6,
        "longest_stall_ms": stats.longest_stall_ns as f64 / 1e6,
        "run_ms": stats.run_ns as f64 / 1e6,
        "peer_holds_all": acked >= options.fields,
        "holds_all": remote.contiguous() >= options.fields,
        "digests": digests.iter().map(|digest| hex(digest)).collect::<Vec<_>>(),
    });
    println!("{report}");
    Ok(if complete {
        ExitCode::SUCCESS
    } else {
        eprintln!("the session ended before both peers held every entry");
        ExitCode::from(1)
    })
}

/// Apply one datagram. Datagrams from another epoch or that fail the
/// format's checks are counted and dropped; an entry that contradicts one
/// already held ends the session.
fn receive(
    datagram: &[u8],
    setup: &Setup,
    remote: &mut Entries,
    acked: &mut u32,
    stats: &mut Stats,
) -> Result<(), String> {
    match wire::decode(datagram, setup.epoch, setup.remote.len(), remote.len()) {
        Err(_) => stats.rejected += 1,
        Ok(Received {
            first,
            holding,
            entries,
        }) => {
            stats.received += 1;
            *acked = (*acked).max(holding);
            for (entry, pads) in (first..).zip(entries) {
                if !remote.insert(entry, pads)? {
                    stats.stale += 1;
                }
            }
        }
    }
    Ok(())
}

/// Run both peers on loopback and compare them with the plain run.
fn pair(args: &[String]) -> Result<ExitCode, String> {
    let mut args = args.iter();
    let mut directory = None;
    let mut extra: Vec<String> = Vec::new();
    let mut host_ports = String::from("1");
    let mut guest_ports = String::from("2,3,4");
    let mut case = String::from("ok");
    let mut noise = false;
    let mut fields = 0u32;
    let mut delay = 2u32;
    let mut positional = Vec::new();
    while let Some(arg) = args.next() {
        let name = arg.as_str();
        match name {
            "--work" => directory = Some(PathBuf::from(value(&mut args, name)?)),
            "--host-ports" => host_ports = value(&mut args, name)?.into(),
            "--guest-ports" => guest_ports = value(&mut args, name)?.into(),
            "--case" => case = value(&mut args, name)?.into(),
            "--fields" => fields = number(value(&mut args, name)?, name)?,
            "--delay" => delay = number(value(&mut args, name)?, name)?,
            "--drop" | "--timeout-ms" => {
                extra.push(arg.clone());
                extra.push(value(&mut args, name)?.into());
            }
            "--reorder" => extra.push(arg.clone()),
            "--noise" => noise = true,
            _ if name.starts_with("--") => return Err(format!("unknown option {name}")),
            _ => positional.push(arg.clone()),
        }
    }
    let [image, script_path, contract] = <[String; 3]>::try_from(positional)
        .map_err(|_| "usage: pair IMAGE SCRIPT CONTRACT --work DIR --fields N [options]")?;
    let directory = directory.ok_or("pair: --work DIR is required")?;
    if fields == 0 {
        return Err("pair: --fields is required".into());
    }
    let cases = [
        "ok",
        "guest-key",
        "host-key",
        "other-contract",
        "other-delay",
        "port-overlap",
    ];
    if !cases.contains(&case.as_str()) {
        return Err(format!("pair: --case is one of {cases:?}"));
    }
    let me = std::env::current_exe().map_err(|error| error.to_string())?;
    let mut pins = Vec::new();
    for name in ["host", "guest", "stranger"] {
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
    // The faulty side of each refusal case is the guest.
    let guest_contract = directory.join("guest.contract");
    let text = std::fs::read_to_string(&contract).map_err(|error| error.to_string())?;
    let guest_text = match case.as_str() {
        "other-contract" => text.replace("\ncpu reference\n", "\ncpu native\n"),
        // The guest's own contract agrees with its delay, so the host is
        // the one to refuse.
        "other-delay" => text.replace(
            &format!("\ntimeline delay {delay}"),
            &format!("\ntimeline delay {}", delay + 1),
        ),
        _ => text,
    };
    std::fs::write(&guest_contract, guest_text).map_err(|error| error.to_string())?;
    let guest_keys = if case == "guest-key" {
        "stranger"
    } else {
        "guest"
    };
    // The guest pins a stranger as the host.
    let host_pin = if case == "host-key" {
        &pins[2]
    } else {
        &pins[0]
    };
    let guest_delay = if case == "other-delay" {
        delay + 1
    } else {
        delay
    };
    if case == "port-overlap" {
        guest_ports = host_ports.clone();
    }
    let common = |ports: &str, delay: u32| -> Vec<String> {
        let mut args = vec![
            String::from("--ports"),
            ports.into(),
            "--fields".into(),
            fields.to_string(),
            "--delay".into(),
            delay.to_string(),
        ];
        args.extend(extra.iter().cloned());
        args
    };
    let mut host = Command::new(&me)
        .arg("peer")
        .args(["--listen", "127.0.0.1:0", "--keys"])
        .arg(directory.join("host"))
        .args(["--peer-pin", &pins[1], "--contract", &contract])
        .args(common(&host_ports, delay))
        .args([&image, &script_path])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| error.to_string())?;
    let mut host_out = std::io::BufReader::new(host.stdout.take().expect("piped"));
    let mut line = String::new();
    std::io::BufRead::read_line(&mut host_out, &mut line).map_err(|e| e.to_string())?;
    let address = line
        .trim()
        .strip_prefix("listening ")
        .ok_or_else(|| format!("the host did not listen: {line:?}"))?
        .to_owned();
    let guest = Command::new(&me)
        .arg("peer")
        .args(["--connect", &address, "--keys"])
        .arg(directory.join(guest_keys))
        .args(["--peer-pin", host_pin, "--contract"])
        .arg(&guest_contract)
        .args(common(&guest_ports, guest_delay))
        .args(noise.then_some("--noise"))
        .args([&image, &script_path])
        .output()
        .map_err(|error| error.to_string())?;
    let mut host_rest = String::new();
    std::io::Read::read_to_string(&mut host_out, &mut host_rest).map_err(|e| e.to_string())?;
    let host_output = host.wait_with_output().map_err(|error| error.to_string())?;
    let host_error = String::from_utf8_lossy(&host_output.stderr)
        .trim()
        .to_owned();
    let guest_text = String::from_utf8_lossy(&guest.stdout).into_owned();
    let guest_error = String::from_utf8_lossy(&guest.stderr).trim().to_owned();
    if case != "ok" {
        // Both sides must stop before the session: neither reports one.
        let refused = host_output.status.code() == Some(1)
            && guest.status.code() == Some(1)
            && host_rest.trim().is_empty()
            && guest_text.trim().is_empty();
        let report = serde_json::json!({
            "case": case,
            "refused": refused,
            "host_exit": host_output.status.code(),
            "guest_exit": guest.status.code(),
            "host_stderr": host_error,
            "guest_stderr": guest_error,
        });
        println!("{report}");
        return Ok(if refused {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        });
    }
    if !host_output.status.success() || !guest.status.success() {
        return Err(format!(
            "a peer failed: host {} ({host_error}), guest {} ({guest_error})",
            host_output.status, guest.status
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
    let mut matched = true;
    for text in [host_rest, guest_text] {
        let mut report: serde_json::Value = serde_json::from_str(text.trim())
            .map_err(|error| format!("a peer's report: {error}"))?;
        let digests: Vec<String> =
            serde_json::from_value(report["digests"].take()).map_err(|e| e.to_string())?;
        let first = digests
            .iter()
            .zip(&expected)
            .position(|(ours, plain)| ours != plain);
        let same = first.is_none() && digests.len() == expected.len();
        matched &= same && report["peer_holds_all"] == true && report["holds_all"] == true;
        report["matches_plain"] = same.into();
        report["first_difference"] = first.into();
        reports.push(report);
    }
    println!(
        "{}",
        serde_json::json!({ "case": case, "matched": matched, "peers": reports })
    );
    Ok(if matched {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
