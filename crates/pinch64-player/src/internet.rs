// SPDX-License-Identifier: GPL-3.0-or-later

//! What this player last chose to host over the internet with, in a small text
//! file of the profile. It is a convenience: one that can't be read or written
//! is only typed again.

use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};

use crate::RoomInternet;

/// Below the ports that systems hand out by themselves.
pub const PORT: u16 = 26464;

/// The first ten bits of 100.64.0.0/10.
const SHARED: u32 = u32::from_be_bytes([100, 64, 0, 0]) >> 22;

/// What the player has to correct.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrong {
    Address,
    /// It is not one of the internet.
    Private,
    /// Between a provider and its customers, and in some VPNs.
    Shared,
    Port,
}

/// Read what the player typed. An address without a port has the same as this
/// computer.
pub fn read(outside: &str, port: &str) -> Result<RoomInternet, Wrong> {
    let port = port
        .trim()
        .parse()
        .ok()
        .filter(|port| *port >= 1024)
        .ok_or(Wrong::Port)?;
    let outside = outside.trim();
    let bare = outside
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(outside);
    let outside = match bare.parse::<IpAddr>() {
        Ok(ip) => SocketAddr::new(ip, port),
        Err(_) => outside.parse().map_err(|_| Wrong::Address)?,
    };
    if outside.port() == 0 {
        return Err(Wrong::Address);
    }
    // A guest without IPv6 can use an IPv4 address in IPv6 only as IPv4.
    let ip = outside.ip().to_canonical();
    let outside = SocketAddr::new(ip, outside.port());
    if matches!(ip, IpAddr::V4(ip) if u32::from(ip) >> 22 == SHARED) {
        return Err(Wrong::Shared);
    }
    if !is_public(ip) {
        return Err(Wrong::Private);
    }
    Ok(RoomInternet { port, outside })
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            // From 224 on, for groups and for nothing yet.
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || matches!(ip.octets()[0], 0 | 224..))
        }
        // Everything that the internet uses so far.
        IpAddr::V6(ip) => ip.segments()[0] >> 13 == 1,
    }
}

/// The address as the player types it: with a port only if it differs.
pub fn shown(internet: RoomInternet) -> String {
    let RoomInternet { port, outside } = internet;
    if outside.port() == port {
        outside.ip().to_string()
    } else {
        outside.to_string()
    }
}

fn file(profile: &Path) -> PathBuf {
    profile.join("internet.txt")
}

/// What the player chose last, if anything.
pub fn load(profile: &Path) -> Option<RoomInternet> {
    use std::io::Read;
    let mut text = String::new();
    let file = std::fs::File::open(file(profile)).ok()?;
    file.take(128).read_to_string(&mut text).ok()?;
    let (outside, port) = text.trim().split_once(' ')?;
    read(outside, port).ok()
}

/// Keep it for the next time.
pub fn save(profile: &Path, internet: RoomInternet) {
    let RoomInternet { port, outside } = internet;
    let text = format!("{outside} {port}\n");
    // A new player has no profile yet.
    let kept = std::fs::create_dir_all(profile)
        .map_err(pinch64_host::WriteStateError::from)
        .and_then(|()| pinch64_host::write_state(&file(profile), text.as_bytes()));
    if let Err(error) = kept {
        report_error!("room: can't keep the address for the next time: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_of_the_internet_is_read_as_it_is_typed() {
        for (typed, outside, again) in [
            ("203.0.113.7", "203.0.113.7:26464", "203.0.113.7"),
            (" 203.0.113.7:26464 ", "203.0.113.7:26464", "203.0.113.7"),
            ("203.0.113.7:80", "203.0.113.7:80", "203.0.113.7:80"),
            ("2001:db8::7", "[2001:db8::7]:26464", "2001:db8::7"),
            ("[2001:db8::7]", "[2001:db8::7]:26464", "2001:db8::7"),
            ("[2001:db8::7]:9", "[2001:db8::7]:9", "[2001:db8::7]:9"),
            ("::ffff:203.0.113.7", "203.0.113.7:26464", "203.0.113.7"),
        ] {
            let internet = read(typed, " 26464").unwrap();
            assert_eq!(internet.port, 26464);
            assert_eq!(internet.outside, outside.parse().unwrap(), "{typed}");
            assert_eq!(shown(internet), again);
        }
        for (typed, port, wrong) in [
            ("", "26464", Wrong::Address),
            ("example.org", "26464", Wrong::Address),
            ("203.0.113", "26464", Wrong::Address),
            ("203.0.113.7:0", "26464", Wrong::Address),
            ("203.0.113.7:70000", "26464", Wrong::Address),
            ("203.0.113.7", "", Wrong::Port),
            ("203.0.113.7", "80", Wrong::Port),
            ("203.0.113.7", "65536", Wrong::Port),
        ] {
            assert_eq!(read(typed, port), Err(wrong), "{typed} {port}");
        }
        for inside in [
            "192.168.1.20",
            "10.0.0.1:26464",
            "172.31.0.1",
            "169.254.1.1",
            "127.0.0.1",
            "0.0.0.0",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "fe80::1",
            "fd00::1",
            "::ffff:192.168.1.20",
        ] {
            assert_eq!(read(inside, "26464"), Err(Wrong::Private), "{inside}");
        }
        for shared in ["100.64.0.1", "100.127.255.254", "::ffff:100.64.0.1"] {
            assert_eq!(read(shared, "26464"), Err(Wrong::Shared), "{shared}");
        }
        assert!(read("100.128.0.1", "26464").is_ok() && read("172.32.0.1", "26464").is_ok());
    }

    #[test]
    fn the_last_choice_is_there_again() {
        let folder = tempfile::tempdir().unwrap();
        let profile = &folder.path().join("profile");
        assert_eq!(load(profile), None);
        for typed in ["203.0.113.7", "[2001:db8::7]:40000"] {
            let internet = read(typed, "5000").unwrap();
            save(profile, internet);
            assert_eq!(load(profile), Some(internet));
        }
        for damaged in ["", "203.0.113.7", "10.0.0.1 5000", "\u{0} \u{0}"] {
            std::fs::write(file(profile), damaged).unwrap();
            assert_eq!(load(profile), None, "{damaged:?}");
        }
    }
}
