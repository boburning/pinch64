// SPDX-License-Identifier: GPL-3.0-or-later

//! The input datagram and the store of every port's entries.
//!
//! ```text
//! 0      version, 2
//! 1..9   link epoch, little-endian
//! then, for each port the receiver sends on this link, in port order:
//!        holding (u32): the sender holds every entry of it before this
//! then, for each port the sender sends on this link, in port order:
//!        first (u32): index of the first entry carried
//!        count (u8): entries carried, 0 to WINDOW
//!        count pads: buttons (u16, little-endian), stick x (i8), stick y (i8)
//! ```
//!
//! Each port has its own window, so an entry that has arrived is passed on
//! without waiting for the other ports' entries of the same request.

use pinch64_core::ControllerState;

/// The most entries of one port that one datagram carries.
pub const WINDOW: u32 = 32;
const HEADER: usize = 9;
const PAD: usize = 4;
const SECTION: usize = 5;
const VERSION: u8 = 2;

/// One controller's state as it travels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pad {
    buttons: u16,
    x: i8,
    y: i8,
}

impl From<ControllerState> for Pad {
    fn from(state: ControllerState) -> Self {
        Self {
            buttons: state.buttons,
            x: state.x,
            y: state.y,
        }
    }
}

impl From<Pad> for ControllerState {
    fn from(pad: Pad) -> Self {
        Self {
            buttons: pad.buttons,
            x: pad.x,
            y: pad.y,
        }
    }
}

/// One port's run of consecutive entries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    pub first: u32,
    pub pads: Vec<Pad>,
}

pub fn encode(epoch: u64, holding: &[u32], sections: &[Section]) -> Vec<u8> {
    let mut datagram = Vec::with_capacity(
        HEADER
            + holding.len() * 4
            + sections
                .iter()
                .map(|section| SECTION + section.pads.len() * PAD)
                .sum::<usize>(),
    );
    datagram.push(VERSION);
    datagram.extend(epoch.to_le_bytes());
    for held in holding {
        datagram.extend(held.to_le_bytes());
    }
    for section in sections {
        assert!(section.pads.len() <= WINDOW as usize, "a window of entries");
        datagram.extend(section.first.to_le_bytes());
        datagram.push(section.pads.len() as u8);
        for pad in &section.pads {
            datagram.extend(pad.buttons.to_le_bytes());
            datagram.push(pad.x as u8);
            datagram.push(pad.y as u8);
        }
    }
    datagram
}

#[derive(Debug, PartialEq, Eq)]
pub struct Received {
    /// Per port the receiver sends on the link.
    pub holding: Vec<u32>,
    /// Per port the sender sends on the link.
    pub sections: Vec<Section>,
}

/// Read a datagram from a link on which this peer sends `sends` ports and
/// the other peer `hears` ports, in a session of `fields` requests.
pub fn decode(
    datagram: &[u8],
    epoch: u64,
    sends: usize,
    hears: usize,
    fields: u32,
) -> Result<Received, &'static str> {
    if datagram.len() < HEADER + sends * 4 {
        return Err("short");
    }
    if datagram[0] != VERSION {
        return Err("version");
    }
    if u64::from_le_bytes(datagram[1..9].try_into().expect("8 bytes")) != epoch {
        return Err("epoch");
    }
    let word = |at: usize| u32::from_le_bytes(datagram[at..at + 4].try_into().expect("4 bytes"));
    let holding: Vec<u32> = (0..sends).map(|index| word(HEADER + index * 4)).collect();
    if holding.iter().any(|&held| held > fields) {
        return Err("range");
    }
    let mut at = HEADER + sends * 4;
    let mut sections = Vec::with_capacity(hears);
    for _ in 0..hears {
        if datagram.len() < at + SECTION {
            return Err("length");
        }
        let (first, count) = (word(at), u32::from(datagram[at + 4]));
        at += SECTION;
        if count > WINDOW {
            return Err("count");
        }
        if first.checked_add(count).is_none_or(|end| end > fields) {
            return Err("range");
        }
        let end = at + count as usize * PAD;
        if datagram.len() < end {
            return Err("length");
        }
        let pads = datagram[at..end]
            .as_chunks::<PAD>()
            .0
            .iter()
            .map(|pad| Pad {
                buttons: u16::from_le_bytes([pad[0], pad[1]]),
                x: pad[2] as i8,
                y: pad[3] as i8,
            })
            .collect();
        sections.push(Section { first, pads });
        at = end;
    }
    if at != datagram.len() {
        return Err("length");
    }
    Ok(Received { holding, sections })
}

/// Every port's entries this peer holds, its own and those that arrived,
/// each held once.
pub struct Store {
    held: [Vec<Option<Pad>>; 4],
    /// Per port, every entry before this is held.
    contiguous: [u32; 4],
}

impl Store {
    pub fn new(fields: u32) -> Self {
        Self {
            held: std::array::from_fn(|_| vec![None; fields as usize]),
            contiguous: [0; 4],
        }
    }

    pub fn len(&self) -> u32 {
        self.held[0].len() as u32
    }

    /// Every entry of these ports before this is held: the session's
    /// length for no ports.
    pub fn contiguous(&self, ports: &[usize]) -> u32 {
        ports
            .iter()
            .map(|&port| self.contiguous[port])
            .min()
            .unwrap_or(self.len())
    }

    pub fn get(&self, port: usize, entry: u32) -> Option<Pad> {
        *self.held[port].get(entry as usize)?
    }

    /// Hold an entry: `true` when new, `false` when the same entry is
    /// already held. A different entry for the same port and request means
    /// a peer's history changed, which ends the session.
    pub fn insert(&mut self, port: usize, entry: u32, pad: Pad) -> Result<bool, String> {
        let slot = &mut self.held[port][entry as usize];
        match slot {
            Some(held) if *held == pad => return Ok(false),
            Some(_) => {
                return Err(format!(
                    "two different entries {entry} for port {}",
                    port + 1
                ));
            }
            None => *slot = Some(pad),
        }
        let held = &self.held[port];
        let contiguous = &mut self.contiguous[port];
        while held.get(*contiguous as usize).is_some_and(Option::is_some) {
            *contiguous += 1;
        }
        Ok(true)
    }
}

/// Whether fault injection drops the datagram with this sequence number:
/// a fixed choice of `percent` of them.
pub fn dropped(sequence: u64, percent: u32) -> bool {
    // SplitMix64, so the choice spreads over consecutive sequences.
    let mut z = sequence.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^= z >> 31;
    z % 100 < u64::from(percent)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pads(seed: u16, ports: usize) -> Vec<Pad> {
        (0..ports as u16)
            .map(|port| Pad {
                buttons: seed * 7 + port,
                x: -(seed as i8),
                y: port as i8,
            })
            .collect()
    }

    fn section(first: u32, seed: u16, count: usize) -> Section {
        Section {
            first,
            pads: (seed..seed + count as u16)
                .flat_map(|seed| pads(seed, 1))
                .collect(),
        }
    }

    #[test]
    fn a_datagram_reads_back_as_written() {
        // Two ports with windows of their own, one of them empty.
        let sections = vec![section(5, 1, 3), section(8, 0, 0)];
        let datagram = encode(9, &[4], &sections);
        assert_eq!(datagram.len(), HEADER + 4 + 2 * SECTION + 3 * PAD);
        let read = decode(&datagram, 9, 1, 2, 8).unwrap();
        assert_eq!(
            read,
            Received {
                holding: vec![4],
                sections
            }
        );
    }

    #[test]
    fn malformed_and_foreign_datagrams_are_rejected() {
        let datagram = encode(9, &[4], &[section(5, 1, 2), section(0, 3, 1)]);
        let rejected =
            |bytes: &[u8], epoch, fields| decode(bytes, epoch, 1, 2, fields).unwrap_err();
        assert_eq!(rejected(&datagram[..10], 9, 8), "short");
        assert_eq!(rejected(&datagram, 8, 8), "epoch");
        let mut version = datagram.clone();
        version[0] = 1;
        assert_eq!(rejected(&version, 9, 8), "version");
        // Another number of ports than the link carries, a byte too many.
        assert_eq!(decode(&datagram, 9, 1, 1, 8).unwrap_err(), "length");
        assert_eq!(decode(&datagram, 9, 1, 3, 8).unwrap_err(), "length");
        assert_eq!(rejected(&[&datagram[..], &[0]].concat(), 9, 8), "length");
        assert_eq!(rejected(&datagram[..datagram.len() - 1], 9, 8), "length");
        // Entries past the session's end, an acknowledgement past it.
        assert_eq!(rejected(&datagram, 9, 6), "range");
        assert_eq!(
            rejected(
                &encode(9, &[9], &[section(0, 0, 0), section(0, 0, 0)]),
                9,
                8
            ),
            "range"
        );
        let mut count = encode(9, &[0], &[section(0, 0, 0), section(0, 0, 0)]);
        count[HEADER + 4 + 4] = WINDOW as u8 + 1;
        assert_eq!(rejected(&count, 9, 64), "count");
        let mut wrapped = encode(9, &[0], &[section(0, 1, 1), section(0, 0, 0)]);
        wrapped[HEADER + 4..HEADER + 8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(rejected(&wrapped, 9, 8), "range");
    }

    #[test]
    fn entries_are_held_once_and_never_changed() {
        let pad = |seed| pads(seed, 1)[0];
        let mut store = Store::new(4);
        assert_eq!(store.insert(2, 1, pad(1)), Ok(true));
        assert_eq!(store.contiguous(&[2]), 0);
        assert_eq!(store.insert(2, 0, pad(0)), Ok(true));
        assert_eq!(store.contiguous(&[2]), 2);
        // The slowest of several ports, and the session's end for none.
        assert_eq!(store.contiguous(&[0, 2]), 0);
        assert_eq!(store.contiguous(&[]), 4);
        assert_eq!(store.insert(2, 1, pad(1)), Ok(false));
        assert!(
            store
                .insert(2, 1, pad(2))
                .unwrap_err()
                .contains("two different entries 1 for port 3")
        );
        assert_eq!(store.get(2, 1), Some(pad(1)));
        assert_eq!(store.get(2, 2), None);
        assert_eq!(store.get(0, 1), None);
    }

    #[test]
    fn dropping_takes_about_the_share_asked_for() {
        let share = (0..10_000)
            .filter(|&sequence| dropped(sequence, 20))
            .count();
        assert!((1_800..2_200).contains(&share), "{share}");
        assert!(!(0..1_000).any(|sequence| dropped(sequence, 0)));
    }
}
