// SPDX-License-Identifier: GPL-3.0-or-later

//! Where a guest can reach this computer.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, UdpSocket};

use crate::invite::ADDRESSES;

/// The addresses of this computer that another one may reach, the likeliest
/// first, and no more than an invitation names. Empty without a network.
pub fn own_addresses() -> Vec<IpAddr> {
    // Without the list, the system's choice still works on most computers.
    let every = if_addrs::get_if_addrs().unwrap_or_default();
    let every = every.iter().filter(|it| it.is_oper_up()).map(|it| it.ip());
    let main = [
        sends_from(
            Ipv4Addr::UNSPECIFIED.into(),
            Ipv4Addr::new(192, 0, 2, 1).into(),
        ),
        sends_from(
            Ipv6Addr::UNSPECIFIED.into(),
            Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1).into(),
        ),
    ];
    likeliest(main, every)
}

/// The address that the system would send from to one on the internet, here
/// to addresses that are reserved for documentation. Connecting a UDP socket
/// sends nothing.
fn sends_from(any: IpAddr, other: IpAddr) -> Option<IpAddr> {
    let socket = UdpSocket::bind((any, 0)).ok()?;
    socket.connect((other, 9)).ok()?;
    Some(socket.local_addr().ok()?.ip())
}

/// The main addresses come first, then IPv4, which most home networks use.
/// The ones that a computer without a router gives itself come last.
fn likeliest(main: [Option<IpAddr>; 2], every: impl Iterator<Item = IpAddr>) -> Vec<IpAddr> {
    let mut every: Vec<_> = every.collect();
    // A stable sort, so interfaces stay in the system's order.
    every.sort_by_key(|ip| match ip {
        IpAddr::V4(ip) if ip.is_link_local() => 2,
        IpAddr::V4(_) => 0,
        IpAddr::V6(_) => 1,
    });
    let mut addresses = Vec::new();
    for ip in main.into_iter().flatten().chain(every) {
        let reachable = !ip.is_unspecified()
            && !ip.is_loopback()
            && !ip.is_multicast()
            // Says nothing without an interface of the guest's computer.
            && !matches!(ip, IpAddr::V6(ip) if ip.is_unicast_link_local());
        if reachable && !addresses.contains(&ip) && addresses.len() < ADDRESSES {
            addresses.push(ip);
        }
    }
    addresses
}

/// Where to listen for guests who come to any of these.
pub(crate) fn listening(ips: &[IpAddr]) -> IpAddr {
    match ips {
        [ip] => *ip,
        ips if ips.iter().all(IpAddr::is_ipv4) => Ipv4Addr::UNSPECIFIED.into(),
        // Takes both kinds.
        _ => Ipv6Addr::UNSPECIFIED.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ips(text: &str) -> Vec<IpAddr> {
        text.split_whitespace()
            .map(|ip| ip.parse().unwrap())
            .collect()
    }

    #[test]
    fn the_likeliest_addresses_come_first() {
        let vpn = "10.8.0.2".parse().ok();
        let every = "127.0.0.1 ::1 169.254.3.4 fe80::1 2001:db8::7 fd00::7 192.168.1.20 10.8.0.2";
        assert_eq!(
            likeliest([vpn, None], ips(every).into_iter()),
            ips("10.8.0.2 192.168.1.20 2001:db8::7 fd00::7 169.254.3.4")
        );
        // Two computers on one cable.
        let every = ips("127.0.0.1 169.254.3.4 fe80::1").into_iter();
        assert_eq!(likeliest([None; 2], every), ips("169.254.3.4"));
        // Some systems name no address in place of failing.
        let none = [vpn, "::".parse().ok()];
        assert_eq!(likeliest(none, std::iter::empty()), ips("10.8.0.2"));
        let many = (1..=20).map(|last| Ipv4Addr::new(172, 17, 0, last).into());
        let main = likeliest([None, "2001:db8::7".parse().ok()], many);
        assert_eq!(main.len(), ADDRESSES);
        assert_eq!(main[0], ips("2001:db8::7")[0]);
    }

    #[test]
    fn a_host_listens_no_wider_than_it_must() {
        for (named, at) in [
            ("192.168.1.20", "192.168.1.20"),
            ("2001:db8::7", "2001:db8::7"),
            ("192.168.1.20 10.8.0.2", "0.0.0.0"),
            ("192.168.1.20 2001:db8::7", "::"),
        ] {
            assert_eq!([listening(&ips(named))][..], ips(at));
        }
    }
}
