// SPDX-License-Identifier: GPL-3.0-or-later

//! Cartridge clock files for a cartridge's Joybus real-time clock.
//!
//! A file holds 32 bytes in the layout of the pinned ares `save.rtc`
//! ([`rtc.cpp`](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cartridge/rtc.cpp)),
//! so a clock moves between ares and Pinch64:
//!
//! | Offset | Size | Contents |
//! |---|---|---|
//! | 0 | 8 | Block 0: the big-endian control word, then calibration bytes |
//! | 8 | 8 | Block 1 |
//! | 16 | 8 | Block 2: the BCD time, as the guest reads it |
//! | 24 | 8 | Big-endian Unix time of the write; all ones if never written |
//!
//! Wall-clock policy, applied once before the guest runs so guest time
//! stays deterministic within a session:
//!
//! - A new clock, or a file whose time was never written, starts at the
//!   host's local date and time, as in ares.
//! - A file written earlier counts on by the whole seconds of wall time
//!   since its write, as a battery-powered clock would, again as in ares.
//!   A stopped clock does not count, and wall time that went backwards
//!   adds nothing.
//! - Without a wall clock (`None`), as for repeatable runs, a new clock
//!   starts at the core's 2000-01-01 00:00:00 and a file's clock does not
//!   count on.
//!
//! The file has no subsecond, so a mounted clock starts on a whole second.

use pinch64_core::CartridgeClock;
use std::fmt;

/// Bytes of a cartridge clock file.
pub const CLOCK_FILE_BYTES: usize = 32;
/// The write time of a file that was never written, as ares marks it.
const UNWRITTEN: u64 = u64::MAX;
/// 2000-01-01T00:00:00 as Unix time: the core's default clock time.
const DEFAULT_CLOCK_UNIX: i64 = 946_684_800;

/// The host's wall clock when a clock file is mounted or written.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WallClock {
    /// Seconds since 1970-01-01T00:00:00 UTC.
    pub unix_seconds: i64,
    /// The local time zone's offset from UTC at that instant, in seconds
    /// east of UTC.
    pub utc_offset_seconds: i32,
}

impl WallClock {
    /// The written-time field for this instant. Times before 1970 write 0.
    pub fn written_at(self) -> u64 {
        u64::try_from(self.unix_seconds).unwrap_or(0)
    }

    /// A running, unlocked clock's time block at this local time. Times
    /// before 2000-01-01 keep the core's default time.
    fn local_time(self) -> [u8; 8] {
        let local = self.unix_seconds + i64::from(self.utc_offset_seconds);
        let since = u64::try_from(local - DEFAULT_CLOCK_UNIX).unwrap_or(0);
        CartridgeClock::default().advanced(since).time
    }
}

/// Why a file did not make a cartridge clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockFileLength(pub usize);

impl fmt::Display for ClockFileLength {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "a cartridge clock file holds {CLOCK_FILE_BYTES} bytes, not {}",
            self.0
        )
    }
}

impl std::error::Error for ClockFileLength {}

/// The clock to mount from its file, if one exists, at wall time `now`
/// (see the module's policy).
pub fn mount(
    file: Option<&[u8]>,
    now: Option<WallClock>,
) -> Result<CartridgeClock, ClockFileLength> {
    let Some(file) = file else {
        let mut clock = CartridgeClock::default();
        if let Some(now) = now {
            clock.time = now.local_time();
        }
        return Ok(clock);
    };
    let file: &[u8; CLOCK_FILE_BYTES] = file.try_into().map_err(|_| ClockFileLength(file.len()))?;
    let block = |index: usize| -> [u8; 8] {
        file[index * 8..index * 8 + 8]
            .try_into()
            .expect("an eight-byte block")
    };
    let mut clock = CartridgeClock {
        control: block(0),
        block1: block(1),
        time: block(2),
        subsecond_ticks: 0,
    };
    let written = u64::from_be_bytes(block(3));
    if let Some(now) = now {
        if written == UNWRITTEN {
            clock.time = now.local_time();
        } else if let Some(elapsed) = now
            .unix_seconds
            .checked_sub_unsigned(written)
            .and_then(|elapsed| u64::try_from(elapsed).ok())
        {
            clock = clock.advanced(elapsed);
        }
    }
    Ok(clock)
}

/// The file for `clock`, written at Unix time `written_at`.
pub fn file(clock: &CartridgeClock, written_at: u64) -> [u8; CLOCK_FILE_BYTES] {
    [
        clock.control,
        clock.block1,
        clock.time,
        written_at.to_be_bytes(),
    ]
    .as_flattened()
    .try_into()
    .expect("four eight-byte blocks")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-13T15:04:05Z, a Sunday.
    const NOW: i64 = 1_797_174_245;
    const TIME: [u8; 8] = [0x05, 0x04, 0x95, 0x13, 0x00, 0x12, 0x26, 0x01];

    fn utc(unix_seconds: i64) -> Option<WallClock> {
        Some(WallClock {
            unix_seconds,
            utc_offset_seconds: 0,
        })
    }

    #[test]
    fn a_new_clock_starts_at_local_time_or_the_default() {
        assert_eq!(mount(None, utc(NOW)).unwrap().time, TIME);
        // Nine hours east, as in Japan: 2026-12-14 00:04:05, a Monday.
        let tokyo = WallClock {
            unix_seconds: NOW,
            utc_offset_seconds: 9 * 3600,
        };
        assert_eq!(
            mount(None, Some(tokyo)).unwrap().time,
            [0x05, 0x04, 0x80, 0x14, 0x01, 0x12, 0x26, 0x01]
        );
        assert_eq!(mount(None, None).unwrap(), CartridgeClock::default());
        assert_eq!(
            mount(None, utc(0)).unwrap(),
            CartridgeClock::default(),
            "before 2000 the default time is kept"
        );
    }

    #[test]
    fn files_round_trip_and_count_the_time_since_their_write() {
        let clock = CartridgeClock {
            control: [0x03, 0x00, 1, 2, 3, 4, 5, 6],
            block1: [9, 8, 7, 6, 5, 4, 3, 2],
            time: TIME,
            subsecond_ticks: 12,
        };
        let bytes = file(&clock, NOW as u64);
        assert_eq!(bytes[..8], clock.control);
        assert_eq!(bytes[16..24], TIME);
        assert_eq!(bytes[24..], (NOW as u64).to_be_bytes());
        let mounted = CartridgeClock {
            subsecond_ticks: 0,
            ..clock
        };
        assert_eq!(mount(Some(&bytes), None).unwrap(), mounted);
        assert_eq!(mount(Some(&bytes), utc(NOW)).unwrap(), mounted);
        assert_eq!(
            mount(Some(&bytes), utc(NOW - 5)).unwrap(),
            mounted,
            "wall time that went backwards adds nothing"
        );
        // One day, hour, minute and second later.
        let later = mount(Some(&bytes), utc(NOW + 90_061)).unwrap();
        assert_eq!(later.time, [0x06, 0x05, 0x96, 0x14, 0x01, 0x12, 0x26, 0x01]);
        assert_eq!(later.control, clock.control);
        assert_eq!(later.block1, clock.block1);
        // A stopped clock does not count while the console is off.
        let stopped = CartridgeClock {
            control: [0x00, 0x04, 0, 0, 0, 0, 0, 0],
            ..mounted
        };
        let bytes = file(&stopped, NOW as u64);
        assert_eq!(mount(Some(&bytes), utc(NOW + 90_061)).unwrap(), stopped);
    }

    #[test]
    fn an_unwritten_file_starts_at_local_time_and_keeps_its_blocks() {
        let mut bytes = [0; CLOCK_FILE_BYTES];
        bytes[..2].copy_from_slice(&[0x03, 0x00]);
        bytes[24..].fill(0xff);
        let clock = mount(Some(&bytes), utc(NOW)).unwrap();
        assert_eq!(clock.time, TIME);
        assert_eq!(clock.control[..2], [0x03, 0x00]);
        assert_eq!(mount(Some(&bytes), None).unwrap().time, [0; 8]);
    }

    #[test]
    fn other_lengths_are_refused() {
        for length in [0, 31, 33, 48] {
            assert_eq!(
                mount(Some(&vec![0; length]), utc(NOW)),
                Err(ClockFileLength(length))
            );
        }
        assert_eq!(
            ClockFileLength(5).to_string(),
            "a cartridge clock file holds 32 bytes, not 5"
        );
    }
}
