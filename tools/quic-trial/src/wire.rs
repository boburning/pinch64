// SPDX-License-Identifier: GPL-3.0-or-later

//! The input datagram and the store of the other peer's entries.
//!
//! ```text
//! 0      version, 1
//! 1..9   session epoch, little-endian
//! 9..13  index of the first entry carried
//! 13..17 holding: the sender holds every entry of the receiver's before it
//! 17     count of entries carried, 0 to WINDOW
//! 18..   count entries, each one pad per sender port in port order:
//!        buttons (u16, little-endian), stick x (i8), stick y (i8)
//! ```

use pinch64_core::ControllerState;

/// The most entries one datagram carries.
pub const WINDOW: u32 = 32;
const HEADER: usize = 18;
const PAD: usize = 4;
const VERSION: u8 = 1;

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

pub fn encode(epoch: u64, first: u32, holding: u32, entries: &[Vec<Pad>]) -> Vec<u8> {
    assert!(entries.len() <= WINDOW as usize, "a window of entries");
    let mut datagram = Vec::with_capacity(HEADER + entries.len() * 4 * PAD);
    datagram.push(VERSION);
    datagram.extend(epoch.to_le_bytes());
    datagram.extend(first.to_le_bytes());
    datagram.extend(holding.to_le_bytes());
    datagram.push(entries.len() as u8);
    for pads in entries {
        for pad in pads {
            datagram.extend(pad.buttons.to_le_bytes());
            datagram.push(pad.x as u8);
            datagram.push(pad.y as u8);
        }
    }
    datagram
}

#[derive(Debug, PartialEq, Eq)]
pub struct Received {
    pub first: u32,
    pub holding: u32,
    pub entries: Vec<Vec<Pad>>,
}

/// Read a datagram from the other peer, which owns `ports` ports, in a
/// session of `fields` requests.
pub fn decode(
    datagram: &[u8],
    epoch: u64,
    ports: usize,
    fields: u32,
) -> Result<Received, &'static str> {
    if datagram.len() < HEADER {
        return Err("short");
    }
    let word = |at: usize| u32::from_le_bytes(datagram[at..at + 4].try_into().expect("4 bytes"));
    if datagram[0] != VERSION {
        return Err("version");
    }
    if u64::from_le_bytes(datagram[1..9].try_into().expect("8 bytes")) != epoch {
        return Err("epoch");
    }
    let (first, holding, count) = (word(9), word(13), u32::from(datagram[17]));
    if count > WINDOW {
        return Err("count");
    }
    if datagram.len() != HEADER + count as usize * ports * PAD {
        return Err("length");
    }
    if first.checked_add(count).is_none_or(|end| end > fields) || holding > fields {
        return Err("range");
    }
    let entries = datagram[HEADER..]
        .chunks_exact(ports * PAD)
        .map(|entry| {
            entry
                .as_chunks::<PAD>()
                .0
                .iter()
                .map(|pad| Pad {
                    buttons: u16::from_le_bytes([pad[0], pad[1]]),
                    x: pad[2] as i8,
                    y: pad[3] as i8,
                })
                .collect()
        })
        .collect();
    Ok(Received {
        first,
        holding,
        entries,
    })
}

/// The other peer's entries, each held once it arrives.
pub struct Entries {
    held: Vec<Option<Vec<Pad>>>,
    ports: usize,
    /// Every entry before this is held.
    contiguous: u32,
}

impl Entries {
    pub fn new(fields: u32, ports: usize) -> Self {
        Self {
            held: vec![None; fields as usize],
            ports,
            contiguous: 0,
        }
    }

    pub fn len(&self) -> u32 {
        self.held.len() as u32
    }

    pub fn contiguous(&self) -> u32 {
        self.contiguous
    }

    pub fn get(&self, entry: u32) -> Option<&[Pad]> {
        self.held.get(entry as usize)?.as_deref()
    }

    /// Hold an entry: `true` when new, `false` when the same entry is
    /// already held. A different entry for the same request means the
    /// peer's history changed, which ends the session.
    pub fn insert(&mut self, entry: u32, pads: Vec<Pad>) -> Result<bool, String> {
        assert_eq!(pads.len(), self.ports, "decoded for this peer's ports");
        let slot = &mut self.held[entry as usize];
        match slot {
            Some(held) if *held == pads => return Ok(false),
            Some(_) => return Err(format!("the peer sent two different entries {entry}")),
            None => *slot = Some(pads),
        }
        while self
            .held
            .get(self.contiguous as usize)
            .is_some_and(Option::is_some)
        {
            self.contiguous += 1;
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

    #[test]
    fn a_datagram_reads_back_as_written() {
        let entries: Vec<_> = (0..3).map(|seed| pads(seed, 2)).collect();
        let datagram = encode(9, 5, 4, &entries);
        assert_eq!(datagram.len(), HEADER + 3 * 2 * PAD);
        let read = decode(&datagram, 9, 2, 8).unwrap();
        assert_eq!(
            read,
            Received {
                first: 5,
                holding: 4,
                entries
            }
        );
        // An acknowledgement alone carries no entries.
        assert_eq!(
            decode(&encode(9, 8, 8, &[]), 9, 2, 8)
                .unwrap()
                .entries
                .len(),
            0
        );
    }

    #[test]
    fn malformed_and_foreign_datagrams_are_rejected() {
        let datagram = encode(9, 5, 4, &[pads(1, 2), pads(2, 2)]);
        let rejected =
            |bytes: &[u8], epoch, ports, fields| decode(bytes, epoch, ports, fields).unwrap_err();
        assert_eq!(rejected(&datagram[..10], 9, 2, 8), "short");
        assert_eq!(rejected(&datagram, 8, 2, 8), "epoch");
        let mut version = datagram.clone();
        version[0] = 2;
        assert_eq!(rejected(&version, 9, 2, 8), "version");
        // The sender owns another number of ports than agreed.
        assert_eq!(rejected(&datagram, 9, 1, 8), "length");
        assert_eq!(rejected(&[&datagram[..], &[0]].concat(), 9, 2, 8), "length");
        // Entries past the session's end, an acknowledgement past it.
        assert_eq!(rejected(&datagram, 9, 2, 6), "range");
        assert_eq!(rejected(&encode(9, 0, 9, &[]), 9, 2, 8), "range");
        let mut count = encode(9, 0, 0, &[]);
        count[17] = WINDOW as u8 + 1;
        assert_eq!(rejected(&count, 9, 2, 64), "count");
        let mut wrapped = encode(9, 0, 0, &[pads(1, 2)]);
        wrapped[9..13].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(rejected(&wrapped, 9, 2, 8), "range");
    }

    #[test]
    fn entries_are_held_once_and_never_changed() {
        let mut entries = Entries::new(4, 1);
        assert_eq!(entries.insert(1, pads(1, 1)), Ok(true));
        assert_eq!(entries.contiguous(), 0);
        assert_eq!(entries.insert(0, pads(0, 1)), Ok(true));
        assert_eq!(entries.contiguous(), 2);
        assert_eq!(entries.insert(1, pads(1, 1)), Ok(false));
        assert!(
            entries
                .insert(1, pads(2, 1))
                .unwrap_err()
                .contains("two different")
        );
        assert_eq!(entries.get(1), Some(&pads(1, 1)[..]));
        assert_eq!(entries.get(2), None);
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
