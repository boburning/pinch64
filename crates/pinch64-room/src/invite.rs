// SPDX-License-Identifier: GPL-3.0-or-later

//! What a host gives the player it wants in its room.

use std::fmt;
use std::net::SocketAddr;
use std::str::FromStr;

/// What starts every invitation, with its version.
const PREFIX: &str = "pinch64-room/2/";
/// The most addresses that an invitation names.
pub(crate) const ADDRESSES: usize = 8;

/// Where a host listens, the certificate it proves itself with, and the
/// secret that admits its bearer. It opens one room, and only while the host
/// waits. Whoever reads it can join in place of the invited player, so keep
/// it out of logs: `Debug` leaves the secret out.
#[derive(Clone, PartialEq, Eq)]
pub struct Invite {
    /// Every way to the host that it knows of, the likeliest first: at least
    /// one and at most eight.
    pub addresses: Vec<SocketAddr>,
    /// The SHA-256 of the host's certificate, made for this room.
    pub(crate) pin: [u8; 32],
    pub(crate) secret: [u8; 16],
}

impl fmt::Debug for Invite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Invite")
            .field("addresses", &self.addresses)
            .finish_non_exhaustive()
    }
}

/// The text a player copies: `pinch64-room/2/ADDRESS:PORT/PIN/SECRET`,
/// with a comma between several addresses, and the last two in lower-case
/// hex.
impl fmt::Display for Invite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(PREFIX)?;
        for (index, address) in self.addresses.iter().enumerate() {
            let comma = if index == 0 { "" } else { "," };
            write!(f, "{comma}{address}")?;
        }
        f.write_str("/")?;
        for byte in self.pin {
            write!(f, "{byte:02x}")?;
        }
        f.write_str("/")?;
        for byte in self.secret {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

/// The text is not an invitation. The text is not repeated, since it may
/// hold a secret.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotAnInvite;

impl fmt::Display for NotAnInvite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not an invitation to a Pinch64 room")
    }
}

impl std::error::Error for NotAnInvite {}

impl FromStr for Invite {
    type Err = NotAnInvite;

    fn from_str(text: &str) -> Result<Self, NotAnInvite> {
        let rest = text.trim().strip_prefix(PREFIX).ok_or(NotAnInvite)?;
        let mut parts = rest.split('/');
        let (Some(addresses), Some(pin), Some(secret), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(NotAnInvite);
        };
        let addresses = addresses.split(',').map(str::parse);
        let addresses: Vec<_> = addresses
            .collect::<Result<_, _>>()
            .map_err(|_| NotAnInvite)?;
        if addresses.len() > ADDRESSES {
            return Err(NotAnInvite);
        }
        Ok(Self {
            addresses,
            pin: unhex(pin).ok_or(NotAnInvite)?,
            secret: unhex(secret).ok_or(NotAnInvite)?,
        })
    }
}

/// `N` bytes from exactly `2 * N` hexadecimal digits.
fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != 2 * N || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = [0; N];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * index..2 * index + 2], 16).ok()?;
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_invitation_reads_back_as_written() {
        let [v4, v6] = ["192.0.2.7:4100", "[2001:db8::7]:4100"].map(|at| at.parse().unwrap());
        for addresses in [vec![v4], vec![v6], vec![v6, v4], vec![v4; ADDRESSES]] {
            let invite = Invite {
                addresses,
                pin: std::array::from_fn(|index| index as u8),
                secret: [0xa5; 16],
            };
            let text = invite.to_string();
            assert_eq!(text.parse(), Ok(invite.clone()));
            // As pasted, with the line's end.
            assert_eq!(format!(" {text}\n").parse(), Ok(invite.clone()));
            assert!(!format!("{invite:?}").contains("a5a5"), "{invite:?}");
        }
    }

    #[test]
    fn other_text_is_no_invitation() {
        let good = format!(
            "pinch64-room/2/192.0.2.7:4100/{}/{}",
            "0a".repeat(32),
            "0b".repeat(16)
        );
        assert!(good.parse::<Invite>().is_ok());
        for bad in [
            String::new(),
            good.replace("room/2", "room/1"),
            good.replace(":4100", ""),
            good.replace("192.0.2.7", "host.example"),
            good.replace(":4100", ":4100,"),
            good.replace(
                "192.0.2.7:4100",
                &["192.0.2.7:4100"; ADDRESSES + 1].join(","),
            ),
            good.replace("192.0.2.7:4100", ""),
            good.replacen("0a", "+a", 1),
            good.replacen("0a", "é", 1),
            good[..good.len() - 1].to_owned(),
            format!("{good}/"),
            format!("{good}0"),
        ] {
            assert_eq!(bad.parse::<Invite>(), Err(NotAnInvite), "{bad}");
        }
    }
}
