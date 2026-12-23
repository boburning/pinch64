// SPDX-License-Identifier: GPL-3.0-or-later

//! Rooms on the local network, by multicast DNS service discovery (RFC 6762
//! and RFC 6763).
//!
//! An announcement holds the host's address and port under a random name.
//! It names neither the game, the player nor the computer, and leaves out
//! the invitation. Anybody on the network can announce anything, so what a
//! search finds is only a place to knock.

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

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
    pub(crate) fn start(at: &[SocketAddr]) -> Result<Self, String> {
        Self::start_on(PORT, at)
    }

    pub(crate) fn start_on(port: u16, at: &[SocketAddr]) -> Result<Self, String> {
        let local: Vec<IpAddr> = at
            .iter()
            .filter(|at| is_local(at))
            .map(SocketAddr::ip)
            .collect();
        let Some(room) = at.first().filter(|_| !local.is_empty()) else {
            return Err(format!("{at:?} has no address of a local IPv4 network"));
        };
        let name: String = tls::random::<8>()?
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let daemon = Daemon::new(port)?;
        let announce = || {
            // Only on the networks that the addresses are on. Each hears of
            // its own address.
            daemon.0.disable_interface(IfKind::All)?;
            daemon.0.enable_interface(local.clone())?;
            daemon.0.register(ServiceInfo::new(
                SERVICE,
                &name,
                &format!("{name}.local."),
                &local[..],
                room.port(),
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
    /// There were more rooms than places for them.
    missed: bool,
    daemon: Daemon,
}

impl Search {
    pub fn start() -> Result<Self, String> {
        Self::start_on(PORT)
    }

    pub(crate) fn start_on(port: u16) -> Result<Self, String> {
        let daemon = Daemon::new(port)?;
        Ok(Self {
            events: daemon.browse()?,
            rooms: BTreeMap::new(),
            missed: false,
            daemon,
        })
    }

    /// The hosts that are announced now, in a stable order, 16 at most. One
    /// that vanished without a word stays for up to two minutes. After more
    /// than 16, the list can be empty for a moment. An error means that the
    /// search has ended.
    pub fn hosts(&mut self) -> Result<Vec<SocketAddr>, String> {
        for event in self.events.try_iter() {
            match event {
                ServiceEvent::ServiceResolved(room) => {
                    let name = room.get_fullname();
                    let at = best(room.get_addresses_v4());
                    let at = at.map(|ip| SocketAddr::from((ip, room.get_port())));
                    match at.filter(is_local) {
                        None => {
                            self.rooms.remove(name);
                        }
                        Some(at) if self.rooms.len() < MOST || self.rooms.contains_key(name) => {
                            self.rooms.insert(name.to_owned(), at);
                        }
                        Some(_) => self.missed = true,
                    }
                }
                ServiceEvent::ServiceRemoved(_, name) => {
                    self.rooms.remove(&name);
                }
                _ => {}
            }
        }
        // The daemon drops a search that lags too far behind, and tells of a
        // room only once. A new search hears of every known room again.
        if self.events.is_disconnected() || self.missed && self.rooms.len() < MOST {
            self.rooms.clear();
            self.events = self.daemon.browse()?;
            self.missed = false;
        }
        let mut hosts: Vec<_> = self.rooms.values().copied().collect();
        hosts.sort();
        hosts.dedup();
        Ok(hosts)
    }
}

/// Where to knock at a host that was heard on several networks. An address
/// that a computer gave itself is the last resort.
fn best(ips: impl IntoIterator<Item = Ipv4Addr>) -> Option<Ipv4Addr> {
    ips.into_iter().min_by_key(|ip| (ip.is_link_local(), *ip))
}

/// Whether a host can listen at `at` on a local network. Anybody can announce
/// any address, and a guest should not be sent out to the internet.
fn is_local(at: &SocketAddr) -> bool {
    at.port() != 0 && is_near(*at)
}

/// Whether this is an address of a local IPv4 network. A socket for both
/// kinds of address gives IPv4 ones as IPv6.
pub(crate) fn is_near(at: SocketAddr) -> bool {
    match at.ip().to_canonical() {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local() || ip.is_loopback(),
        IpAddr::V6(_) => false,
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

    fn browse(&self) -> Result<Receiver<ServiceEvent>, String> {
        self.0.browse(SERVICE).map_err(|error| error.to_string())
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        // It takes back what it announced, then ends.
        let _ = self.0.shutdown();
    }
}

#[cfg(test)]
mod tests {
    //! Over the loopback interface, and not at the port that other programs
    //! use.

    use std::net::UdpSocket;
    use std::time::{Duration, Instant};

    use super::*;

    fn free_port() -> u16 {
        let free = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        free.local_addr().unwrap().port()
    }

    fn until(search: &mut Search, done: impl Fn(&[SocketAddr]) -> bool) {
        let begun = Instant::now();
        loop {
            let hosts = search.hosts().unwrap();
            if done(&hosts) {
                return;
            }
            assert!(begun.elapsed() < Duration::from_secs(30), "{hosts:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Announce anything.
    fn room(port: u16, name: &str, at: u16) -> Daemon {
        let daemon = Daemon::new(port).unwrap();
        daemon.0.disable_interface(IfKind::All).unwrap();
        daemon.0.enable_interface(IfKind::LoopbackV4).unwrap();
        daemon.0.register(info(name, at)).unwrap();
        daemon
    }

    fn info(name: &str, at: u16) -> ServiceInfo {
        let ip = IpAddr::from(Ipv4Addr::LOCALHOST);
        ServiceInfo::new(SERVICE, name, &format!("{name}.local."), ip, at, None).unwrap()
    }

    #[test]
    fn a_room_is_found_while_it_is_announced() {
        let port = free_port();
        let at = SocketAddr::from((Ipv4Addr::LOCALHOST, 4100));
        // Nobody hears of an address on the internet.
        let elsewhere = "192.0.2.7:4100".parse().unwrap();
        assert!(Announcement::start_on(port, &[elsewhere]).is_err());
        let mut search = Search::start_on(port).unwrap();
        assert!(search.hosts().unwrap().is_empty());
        let announced = Announcement::start_on(port, &[elsewhere, at]).unwrap();
        until(&mut search, |hosts| hosts == [at]);
        // Another search in its place ends this one, as one that lags does.
        let _other = search.daemon.browse().unwrap();
        let begun = Instant::now();
        while !search.events.is_disconnected() {
            assert!(begun.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(5));
        }
        until(&mut search, <[_]>::is_empty);
        until(&mut search, |hosts| hosts == [at]);
        drop(announced);
        until(&mut search, <[_]>::is_empty);
        // One that nobody could join is not shown.
        let _nowhere = room(port, "nowhere", 0);
        let other = Daemon::new(port).unwrap();
        let heard = other.browse().unwrap();
        while !matches!(
            heard.recv_timeout(Duration::from_secs(30)).unwrap(),
            ServiceEvent::ServiceResolved(_)
        ) {}
        let _there = room(port, "there", 4200);
        until(&mut search, |hosts| {
            assert!(hosts.iter().all(|at| at.port() != 0));
            hosts.iter().any(|at| at.port() == 4200)
        });
    }

    #[test]
    fn an_address_from_a_router_beats_one_a_computer_gave_itself() {
        let ips = [[169, 254, 3, 4], [192, 168, 7, 1], [192, 168, 7, 2]].map(Ipv4Addr::from);
        assert_eq!(best(ips), Some(ips[1]));
        assert_eq!(best([ips[0]]), Some(ips[0]));
        assert_eq!(best([]), None);
    }

    #[test]
    fn a_crowd_hides_a_room_only_while_it_is_there() {
        let port = free_port();
        let crowd = room(port, "room0", 5000);
        let rooms = 0..MOST as u16 + 4;
        for number in rooms.clone().skip(1) {
            let room = info(&format!("room{number}"), 5000 + number);
            crowd.0.register(room).unwrap();
        }
        let mut search = Search::start_on(port).unwrap();
        until(&mut search, |hosts| hosts.len() == MOST);
        let shown = search.hosts().unwrap();
        // Who is shown leaves, and the rest appears.
        for number in rooms {
            if shown.iter().any(|at| at.port() == 5000 + number) {
                let name = format!("room{number}.{SERVICE}");
                let _ = crowd.0.unregister(&name).unwrap();
            }
        }
        until(&mut search, |hosts| {
            hosts.len() == 4 && !hosts.iter().any(|at| shown.contains(at))
        });
    }

    #[test]
    fn only_addresses_of_a_local_network_count() {
        for (at, local) in [
            ("192.168.1.20:4100", true),
            ("169.254.3.4:4100", true),
            ("192.168.1.20:0", false),
            ("0.0.0.0:4100", false),
            ("224.0.0.251:4100", false),
            ("8.8.8.8:4100", false),
            ("[fe80::1]:4100", false),
            ("[::ffff:192.168.1.20]:4100", true),
            ("[::ffff:8.8.8.8]:4100", false),
        ] {
            assert_eq!(is_local(&at.parse().unwrap()), local, "{at}");
        }
    }
}
