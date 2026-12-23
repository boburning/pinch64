// SPDX-License-Identifier: GPL-3.0-or-later

//! How a player without an invitation asks to be let in.
//!
//! Nothing a host announces proves who it is, so both players see a short
//! code, and the host's player lets the other one in when both codes are
//! equal. The code is made from the host's certificate and a random number of
//! each side. A computer between the players has a link of its own to each,
//! with another certificate, and so two codes that differ but by chance.
//!
//! That computer must not be able to try until they are equal. So:
//!
//! 1. The host commits to its number before it sees the guest's, and shows
//!    it after. Neither side can change its number once it knows the code.
//! 2. The host shows its number only to the one guest its player is asked
//!    about, so nobody learns the host's code without a knock that the
//!    player sees.
//! 3. A host takes [`KNOCKS`] knocks in all. After that only its invitation
//!    opens the room.
//!
//! When a guest knocks at that computer instead of at the host, it knows the
//! guest's code first and can hang up instead of showing its number. So every
//! knock of a guest is one more chance, and a guest must knock only when its
//! player asks for it.

use std::fmt;

use sha2::{Digest, Sha256};

pub type Nonce = [u8; 16];

/// How many players can knock at one host. Each is one chance in a million
/// for a computer between two players, as is each knock of the guest.
pub const KNOCKS: u32 = 10;

/// The six digits that both players see before a guest without an
/// invitation is let in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Code(u32);

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:06}", self.0)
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
        Self((number % 1_000_000) as u32)
    }
}

pub fn commit(nonce: &Nonce) -> [u8; 32] {
    Sha256::digest(nonce).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_code_depends_on_the_certificate_and_both_numbers() {
        let code = Code::new(&[1; 32], &[2; 16], &[3; 16]);
        assert_eq!(code, Code::new(&[1; 32], &[2; 16], &[3; 16]));
        for other in [
            Code::new(&[4; 32], &[2; 16], &[3; 16]),
            Code::new(&[1; 32], &[4; 16], &[3; 16]),
            Code::new(&[1; 32], &[2; 16], &[4; 16]),
        ] {
            assert_ne!(code, other);
        }
        assert_eq!(Code(7).to_string(), "000007");
    }
}
