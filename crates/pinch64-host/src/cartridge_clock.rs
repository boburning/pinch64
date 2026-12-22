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
//!   Wall time that went backwards adds nothing.
//! - Unlike ares, which counts and restarts every loaded clock at power,
//!   a clock whose stored control word stops it neither counts nor runs,
//!   and its locks stay, as the core keeps them. A control word of all
//!   ones, which is how ares leaves a block 0 the guest never wrote (it
//!   fills new save memory with `ff`), mounts as zero: running and
//!   unlocked. A guest-written all-ones block cannot be told apart and
//!   mounts the same way, its calibration bytes reading back as zero.
//! - Without a wall clock (`None`), as for repeatable runs, a new clock
//!   starts at the core's 2000-01-01 00:00:00 and a file's clock does not
//!   count on.
//!
//! The Game Boy MBC3 timer's file keeps guest time only between sessions.
//! This clock counts powered-off time, the chosen way to meet #404's
//! acceptance of battery clock progression across power cycles. The
//! correction is a one-time input to the initial state, so a recording or
//! replay starts from the mounted state, or mounts with `None`. The ares
//! layout has no version field, so this format is the fixed ares layout
//! rather than a versioned Pinch64 one.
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
    /// The host's wall clock and local time zone now. A time zone that
    /// cannot be found counts as UTC.
    pub fn now() -> Self {
        Self::at(std::time::SystemTime::now())
    }

    /// A host time and the local time zone then, as [`Self::now`].
    pub fn at(now: std::time::SystemTime) -> Self {
        let unix_seconds = match now.duration_since(std::time::UNIX_EPOCH) {
            Ok(after) => i64::try_from(after.as_secs()).unwrap_or(i64::MAX),
            Err(before) => i64::try_from(before.duration().as_secs()).map_or(i64::MIN, |s| -s),
        };
        // A time outside jiff's range, years -9999 to 9999, counts as UTC.
        let utc_offset_seconds = jiff::Timestamp::try_from(now).map_or(0, |instant| {
            jiff::tz::TimeZone::system().to_offset(instant).seconds()
        });
        Self {
            unix_seconds,
            utc_offset_seconds,
        }
    }

    /// The written-time field for this instant. Times before 1970 write 0,
    /// so a later mount on a correct host clock counts from 1970.
    pub fn written_at(self) -> u64 {
        u64::try_from(self.unix_seconds).unwrap_or(0)
    }

    /// A running, unlocked clock's time block at this local time. Times
    /// before 2000-01-01 keep the core's default time.
    fn local_time(self) -> [u8; 8] {
        let local = self
            .unix_seconds
            .saturating_add(i64::from(self.utc_offset_seconds));
        let since = local
            .checked_sub(DEFAULT_CLOCK_UNIX)
            .and_then(|since| u64::try_from(since).ok())
            .unwrap_or(0);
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
    let mut control = block(0);
    if control == [0xff; 8] {
        control = [0; 8];
    }
    let mut clock = CartridgeClock {
        control,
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
    fn local_time_crosses_dates_both_ways_and_2000_bounds_it() {
        // Five hours west at 2026-12-13T03:00:00Z: 12-12 22:00, a Saturday.
        let west = WallClock {
            unix_seconds: NOW - 12 * 3600 - 4 * 60 - 5,
            utc_offset_seconds: -5 * 3600,
        };
        assert_eq!(
            mount(None, Some(west)).unwrap().time,
            [0x00, 0x00, 0xa2, 0x12, 0x06, 0x12, 0x26, 0x01]
        );
        let default = CartridgeClock::default().time;
        assert_eq!(
            mount(None, utc(DEFAULT_CLOCK_UNIX - 1)).unwrap().time,
            default
        );
        assert_eq!(mount(None, utc(DEFAULT_CLOCK_UNIX)).unwrap().time, default);
        assert_eq!(
            mount(None, utc(DEFAULT_CLOCK_UNIX + 1)).unwrap().time,
            [0x01, 0x00, 0x80, 0x01, 0x06, 0x01, 0x00, 0x01]
        );
        for extreme in [i64::MIN, i64::MAX] {
            let wall = WallClock {
                unix_seconds: extreme,
                utc_offset_seconds: if extreme < 0 { -50_400 } else { 50_400 },
            };
            assert!(mount(None, Some(wall)).is_ok());
        }
    }

    #[test]
    fn write_times_of_0_and_past_i64_count_from_1970_or_not_at_all() {
        let mut bytes = file(&CartridgeClock::default(), 0);
        let from_1970 = mount(Some(&bytes), utc(DEFAULT_CLOCK_UNIX)).unwrap();
        // 2000-01-01 plus the 30 years since 1970: 2029-12-31 00:00:00 Monday.
        assert_eq!(
            from_1970.time,
            [0x00, 0x00, 0x80, 0x31, 0x01, 0x12, 0x29, 0x01]
        );
        bytes[24..].copy_from_slice(&(i64::MAX as u64 + 1).to_be_bytes());
        assert_eq!(
            mount(Some(&bytes), utc(NOW)).unwrap(),
            CartridgeClock::default()
        );
    }

    #[test]
    fn an_ares_control_block_never_written_mounts_running_and_unlocked() {
        let mut bytes = file(&CartridgeClock::default(), NOW as u64);
        bytes[..16].fill(0xff);
        let clock = mount(Some(&bytes), utc(NOW + 1)).unwrap();
        assert_eq!(clock.control, [0; 8]);
        assert_eq!(
            clock.block1, [0xff; 8],
            "only the control block is read as zero"
        );
        assert_eq!(clock.time[0], 0x01, "it counted the second since the write");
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
