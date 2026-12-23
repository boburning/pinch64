// SPDX-License-Identifier: GPL-3.0-or-later

//! Rooms on the local network, by multicast DNS service discovery (RFC 6762
//! and RFC 6763).
//!
//! An announcement holds the host's address and port under a random name.
//! It names neither the game, the player nor the computer, and leaves out
//! the invitation. Anybody on the network can announce anything, so what a
//! search finds is only a place to knock.

use std::collections::BTreeMap;
use std::net::SocketAddr;

use mdns_sd::{IfKind, Receiver, ServiceDaemon, ServiceEvent, ServiceInfo};

use crate::tls;

const SERVICE: &str = "_pinch64._udp.local.";
/// The port of multicast DNS.
const PORT: u16 = 5353;
/// More rooms than one network has. The rest is ignored.
const MOST: usize = 16;

/// Answers whoever looks for rooms on the host's network, until it is
/// dropped.
pub struct Announcement {
    _daemon: Daemon,
}

impl Announcement {
    pub(crate) fn start(at: SocketAddr) -> Result<Self, String> {
        Self::start_on(PORT, at)
    }

    pub(crate) fn start_on(port: u16, at: SocketAddr) -> Result<Self, String> {
        if !at.is_ipv4() || at.ip().is_unspecified() {
            return Err(format!("{at} is not one IPv4 address"));
        }
        let name: String = tls::random::<8>()?
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let daemon = Daemon::new(port)?;
        let announce = || {
            // Only on the network that the address is on.
            daemon.0.disable_interface(IfKind::All)?;
            daemon.0.enable_interface(at.ip())?;
            daemon.0.register(ServiceInfo::new(
                SERVICE,
                &name,
                &format!("{name}.local."),
                at.ip(),
                at.port(),
                None,
            )?)
        };
        announce().map_err(|error: mdns_sd::Error| error.to_string())?;
        Ok(Self { _daemon: daemon })
    }
}

/// Looks for rooms on every network of this computer, until it is dropped.
pub struct Search {
    events: Receiver<ServiceEvent>,
    rooms: BTreeMap<String, SocketAddr>,
    _daemon: Daemon,
}

impl Search {
    pub fn start() -> Result<Self, String> {
        Self::start_on(PORT)
    }

    pub(crate) fn start_on(port: u16) -> Result<Self, String> {
        let daemon = Daemon::new(port)?;
        let events = daemon.0.browse(SERVICE).map_err(|e| e.to_string())?;
        Ok(Self {
            events,
            rooms: BTreeMap::new(),
            _daemon: daemon,
        })
    }

    /// The hosts that are announced now, in a stable order. One that
    /// vanished without a word stays for up to two minutes.
    pub fn hosts(&mut self) -> Vec<SocketAddr> {
        for event in self.events.try_iter() {
            match event {
                ServiceEvent::ServiceResolved(room) => {
                    let known = self.rooms.contains_key(room.get_fullname());
                    let address = room.get_addresses_v4().into_iter().min();
                    if let Some(address) = address
                        && (known || self.rooms.len() < MOST)
                    {
                        let at = SocketAddr::from((address, room.get_port()));
                        self.rooms.insert(room.get_fullname().to_owned(), at);
                    }
                }
                ServiceEvent::ServiceRemoved(_, name) => {
                    self.rooms.remove(&name);
                }
                _ => {}
            }
        }
        let mut hosts: Vec<_> = self.rooms.values().copied().collect();
        hosts.sort();
        hosts.dedup();
        hosts
    }
}

/// The thread that speaks multicast DNS.
struct Daemon(ServiceDaemon);

impl Daemon {
    fn new(port: u16) -> Result<Self, String> {
        ServiceDaemon::new_with_port(port)
            .map(Self)
            .map_err(|error| error.to_string())
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        // It takes back what it announced, then ends.
        let _ = self.0.shutdown();
    }
}
