// SPDX-License-Identifier: GPL-3.0-or-later

//! The link's encryption: TLS 1.3 inside QUIC, where the host proves itself
//! with a certificate made for the room and an invited guest accepts only the
//! one its invitation names. The guest needs no certificate: it shows the
//! invitation's secret inside that link, or knocks there ([`crate::knock`]).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use sha2::{Digest, Sha256};

/// Names the protocol and its version: a peer with another one is refused in
/// the handshake. A new version of the session contract needs a new one here
/// too: a peer that cannot read the terms cannot say what differs.
pub const ALPN: &[u8] = b"pinch64-room/14";

/// How long a silent link lives. After this a room looks for a new one. A host
/// can also go on without a guest that kept the game waiting for as long.
pub const SILENCE: Duration = Duration::from_secs(5);
const KEEP_ALIVE: Duration = Duration::from_secs(1);

/// The one place that chooses the TLS provider.
pub fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

pub fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut bytes = [0; N];
    provider()
        .secure_random
        .fill(&mut bytes)
        .map_err(|_| String::from("the system gave no random numbers"))?;
    Ok(bytes)
}

pub fn pin_of(certificate: &[u8]) -> [u8; 32] {
    Sha256::digest(certificate).into()
}

fn transport() -> Arc<quinn::TransportConfig> {
    let mut transport = quinn::TransportConfig::default();
    transport
        .max_idle_timeout(Some(SILENCE.try_into().expect("a bounded idle timeout")))
        .keep_alive_interval(Some(KEEP_ALIVE))
        .datagram_receive_buffer_size(Some(64 * 1024))
        // About two of the largest: each repeats what an older one said, so
        // a slow link drops the old ones instead of queueing them.
        .datagram_send_buffer_size(1024)
        .max_concurrent_uni_streams(0u8.into())
        .max_concurrent_bidi_streams(1u8.into());
    Arc::new(transport)
}

/// A new certificate's server configuration, and its pin.
pub fn server() -> Result<(quinn::ServerConfig, [u8; 32]), String> {
    let key = rcgen::generate_simple_self_signed(vec![String::from("pinch64-room")])
        .map_err(|error| error.to_string())?;
    let certificate = key.cert.der().clone();
    let pin = pin_of(&certificate);
    let secret = PrivatePkcs8KeyDer::from(key.signing_key.serialize_der());
    let mut tls = rustls::ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .and_then(|builder| {
            builder
                .with_no_client_auth()
                .with_single_cert(vec![certificate], secret.into())
        })
        .map_err(|error| error.to_string())?;
    tls.alpn_protocols = vec![ALPN.to_vec()];
    let tls = QuicServerConfig::try_from(tls).map_err(|error| error.to_string())?;
    let mut config = quinn::ServerConfig::with_crypto(Arc::new(tls));
    config
        .transport_config(transport())
        // Connections that wait to be looked at.
        .max_incoming(16)
        .incoming_buffer_size(16 * 1024)
        .incoming_buffer_size_total(64 * 1024);
    Ok((config, pin))
}

/// A client that accepts only the certificate `pin` names, or any without
/// one: then the players compare a code made from it. The flag says whether
/// it turned another one away.
pub fn client(pin: Option<[u8; 32]>) -> Result<(quinn::ClientConfig, Arc<AtomicBool>), String> {
    let other = Arc::new(AtomicBool::new(false));
    let provider = provider();
    let mut tls = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| error.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned {
            pin,
            provider,
            other: other.clone(),
        }))
        .with_no_client_auth();
    tls.alpn_protocols = vec![ALPN.to_vec()];
    let tls = QuicClientConfig::try_from(tls).map_err(|error| error.to_string())?;
    let mut config = quinn::ClientConfig::new(Arc::new(tls));
    config.transport_config(transport());
    Ok((config, other))
}

/// Accepts one certificate, or any. Its signature is still checked, so the host must
/// hold the certificate's key.
#[derive(Debug)]
struct Pinned {
    pin: Option<[u8; 32]>,
    provider: Arc<CryptoProvider>,
    other: Arc<AtomicBool>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if self.pin.is_none_or(|pin| pin_of(certificate) == pin) {
            Ok(ServerCertVerified::assertion())
        } else {
            self.other.store(true, Ordering::Relaxed);
            Err(rustls::Error::General(String::from(
                "the host is not the one that gave the invitation",
            )))
        }
    }

    fn verify_tls12_signature(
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

    fn verify_tls13_signature(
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
        .inspect_err(|_| self.other.store(true, Ordering::Relaxed))
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}
