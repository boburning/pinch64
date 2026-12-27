// SPDX-License-Identifier: GPL-3.0-or-later

//! Which kinds of gamepads a player wants on the first controllers.

use crate::bindings::SettingsFile;
use crate::gamepad::PORTS;
use pinch64_host::WriteStateError;
use std::io::{self, Read};
use std::path::Path;

const SETTINGS: SettingsFile = SettingsFile {
    name: "gamepad-order.bin",
    kind: "gamepad order",
    header: *b"P64ORD\x01",
};

/// SDL's identifier for a kind of gamepad. Two of the same kind share it.
pub type Guid = [u8; 16];

/// Kinds of gamepads, the one for the first controller first. It ranks only
/// gamepads that are connected together, so one alone is still controller 1.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Order(Vec<Guid>);

impl Order {
    /// More kinds than anyone connects. The last one that isn't
    /// connected makes room.
    const MOST: usize = 32;

    pub fn load(profile: &Path) -> io::Result<Self> {
        let Some(file) = SETTINGS.open(profile)? else {
            return Ok(Self::default());
        };
        let mut bytes = Vec::new();
        file.take((SETTINGS.header.len() + Self::MOST * size_of::<Guid>() + 1) as u64)
            .read_to_end(&mut bytes)?;
        bytes
            .strip_prefix(&SETTINGS.header)
            .and_then(Self::decode)
            .ok_or_else(|| SETTINGS.invalid())
    }

    /// Replace the order if it is still the one this program read.
    pub fn save(&self, profile: &Path, previous: &Self) -> Result<(), WriteStateError> {
        SETTINGS.save(profile, self.0.as_flattened(), || {
            Ok(Self::load(profile)? == *previous)
        })
    }

    fn decode(payload: &[u8]) -> Option<Self> {
        let (kinds, []) = payload.as_chunks() else {
            return None;
        };
        let distinct = (1..kinds.len()).all(|index| !kinds[..index].contains(&kinds[index]));
        (kinds.len() <= Self::MOST && distinct).then(|| Self(kinds.to_vec()))
    }

    /// This order with the gamepads on the ports in the order they have now.
    /// Kinds that aren't connected keep their places.
    #[must_use]
    pub fn with(&self, ports: [Option<Guid>; PORTS]) -> Self {
        let mut connected: Vec<Guid> = Vec::new();
        for guid in ports.into_iter().flatten() {
            if !connected.contains(&guid) {
                connected.push(guid);
            }
        }
        if connected.len() < 2 {
            return self.clone();
        }
        let mut order = Vec::new();
        let mut next = connected.iter();
        for kind in &self.0 {
            if !connected.contains(kind) {
                order.push(*kind);
                continue;
            }
            // Each place of a connected kind takes the next one that had a
            // place, after the new ones that come before it.
            for guid in next.by_ref() {
                order.push(*guid);
                if self.0.contains(guid) {
                    break;
                }
            }
        }
        order.extend(next);
        while order.len() > Self::MOST
            && let Some(last) = order.iter().rposition(|kind| !connected.contains(kind))
        {
            order.remove(last);
        }
        Self(order)
    }

    /// Whether the player gave this kind a place.
    #[must_use]
    pub fn contains(&self, kind: Guid) -> bool {
        self.0.contains(&kind)
    }

    /// Two ports whose gamepads are the wrong way round. No gamepad that has
    /// a place is between them, so two of a kind never pass each other.
    #[must_use]
    pub fn misplaced(&self, ports: [Option<Guid>; PORTS]) -> Option<(usize, usize)> {
        let ranked: Vec<_> = (0..PORTS)
            .filter_map(|port| {
                let kind = ports[port]?;
                Some((port, self.0.iter().position(|other| *other == kind)?))
            })
            .collect();
        ranked
            .windows(2)
            .find(|pair| pair[1].1 < pair[0].1)
            .map(|pair| (pair[0].0, pair[1].0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::TestProfile;
    use std::fs;

    const A: Guid = [1; 16];
    const B: Guid = [2; 16];
    const C: Guid = [3; 16];

    fn sort(order: &Order, mut ports: [Option<Guid>; PORTS]) -> [Option<Guid>; PORTS] {
        for _ in 0..PORTS * PORTS {
            let Some((first, second)) = order.misplaced(ports) else {
                return ports;
            };
            ports.swap(first, second);
        }
        panic!("the order never settles");
    }

    #[test]
    fn a_swap_is_repeated_only_for_gamepads_connected_together() {
        let order = Order::default().with([Some(B), Some(A), None, None]);
        assert_eq!(
            sort(&order, [Some(A), Some(B), None, None]),
            [Some(B), Some(A), None, None]
        );
        // One alone stays, and so do unknown ones and free ports.
        assert_eq!(order.misplaced([Some(A), None, None, None]), None);
        assert_eq!(
            sort(&order, [Some(A), Some(C), None, Some(B)]),
            [Some(B), Some(C), None, Some(A)]
        );
        // Two of a kind stay as they are when another one passes them.
        let mut pads = [('a', A), ('b', A), ('c', B)];
        while let Some((first, second)) =
            order.misplaced([Some(pads[0].1), Some(pads[1].1), Some(pads[2].1), None])
        {
            pads.swap(first, second);
        }
        assert_eq!(pads.map(|(name, _)| name), ['c', 'a', 'b']);
        // They can't be told apart.
        assert_eq!(order.misplaced([Some(A), Some(A), None, None]), None);
        assert_eq!(order.with([Some(A), Some(A), None, None]), order);
        assert_eq!(order.with([None, Some(A), None, None]), order);
    }

    #[test]
    fn a_new_choice_keeps_the_other_ones() {
        let order = Order::default().with([Some(B), Some(A), None, None]);
        // A new kind before A says nothing about it and B.
        let three = order.with([Some(C), Some(A), None, None]);
        assert_eq!(three, Order(vec![B, C, A]));
        assert_eq!(
            three.with([Some(A), None, Some(B), None]),
            Order(vec![A, C, B])
        );
        assert_eq!(order.with([Some(A), Some(C), None, None]).0, [B, A, C]);
        let ports = [Some(C), Some(B), Some(A), None];
        assert_eq!(sort(&three.with(ports), ports), ports);
    }

    #[test]
    fn the_order_is_kept_and_an_unusable_file_refused() {
        let TestProfile(profile) = &TestProfile::new();
        let none = Order::load(profile).unwrap();
        assert_eq!(none, Order::default());
        let one = none.with([Some(B), Some(A), None, None]);
        one.save(profile, &none).unwrap();
        assert_eq!(Order::load(profile).unwrap(), one);
        assert!(
            one.with([Some(A), Some(B), None, None])
                .save(profile, &none)
                .is_err()
        );
        let many = (10..60).fold(one.clone(), |order, kind| {
            order.with([Some(A), Some([kind; 16]), None, None])
        });
        assert_eq!(many.0.len(), Order::MOST);
        // A full list makes room for the kinds that are connected.
        assert!(many.contains([59; 16]) && !many.contains([58; 16]));
        many.save(profile, &one).unwrap();
        assert_eq!(Order::load(profile).unwrap(), many);

        let path = profile.join(SETTINGS.name);
        let good = fs::read(&path).unwrap();
        let header = SETTINGS.header.len();
        let mut newer = good.clone();
        newer[header - 1] = 2;
        for bad in [
            Vec::new(),
            good[..good.len() - 1].to_vec(),
            [&good[..], &[0; 16]].concat(),
            [&good[..header], &A, &A].concat(),
            newer,
        ] {
            fs::write(&path, &bad).unwrap();
            assert!(Order::load(profile).is_err());
            assert!(one.save(profile, &many).is_err());
            assert_eq!(fs::read(&path).unwrap(), bad);
        }
    }
}
