// SPDX-License-Identifier: GPL-3.0-or-later

//! How a player without an invitation asks to be let in.
//!
//! Nothing a host announces proves who it is, so both players see a short
//! code and the host lets the other one in when both codes are equal. A
//! computer between them would have a link of its own to each, with another
//! certificate, and so two codes. Neither side may be able to choose its
//! code, or that computer could try until both were equal: the guest first
//! commits to a random number, the host answers with one of its own, and only
//! then the guest shows the number it had.

use std::fmt;

use sha2::{Digest, Sha256};

pub type Nonce = [u8; 16];

/// The four digits that both players see before a guest without an
/// invitation is let in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Code(u16);

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}", self.0)
    }
}

impl Code {
    /// Of a link to the host whose certificate `pin` names.
    pub(crate) fn new(pin: &[u8; 32], guest: &Nonce, host: &Nonce) -> Self {
        let digest = Sha256::new()
            .chain_update(b"pinch64-room code")
            .chain_update(pin)
            .chain_update(guest)
            .chain_update(host)
            .finalize();
        let number = u64::from_le_bytes(digest[..8].try_into().expect("8 bytes"));
        Self((number % 10_000) as u16)
    }
}

pub fn commit(nonce: &Nonce) -> [u8; 32] {
    Sha256::digest(nonce).into()
}
