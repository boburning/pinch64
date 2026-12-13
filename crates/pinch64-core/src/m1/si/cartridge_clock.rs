// SPDX-License-Identifier: GPL-3.0-or-later

//! The cartridge-channel Joybus real-time clock.
//!
//! Commands, block layout and status follow the pinned ares comparator
//! (`ares/n64/cartridge/joybus.cpp` and `rtc.cpp` at 99a40a4) and the
//! libdragon driver (`src/rtc.c` at e356bf3):
//!
//! - `06` status replies `00 10` and the status byte.
//! - `07` reads an eight-byte block and then the status byte.
//! - `08` writes an eight-byte block and replies with the status byte.
//!
//! Block 0 starts with the big-endian control word, followed by calibration
//! bytes that are stored as written. Control bit 2 stops the clock, which
//! sets status bit 7. Control bits 8 and 9 lock blocks 1 and 2 against
//! writes. libdragon writes `0x0004` before it sets the time and `0x0300`
//! after it. Block 1 is stored as written. Block 2 holds the BCD time:
//! seconds, minutes, hours (bit 7 set), day of month, day of week (0–6,
//! Sunday first), month (1–12), then the years since 1900 as two BCD
//! bytes, low two digits first. Both comparators count years from 1900:
//! ares fills them from `tm_year` and libdragon subtracts 1900.
//!
//! The clock counts guest time, one second per [`GUEST_TICKS_PER_SECOND`]
//! guest ticks, as the MBC3 timer does, so a replay reads the same times.
//! Correction for time that passed outside the guest belongs to the host,
//! through [`CartridgeClock`]. Pinch64's choices without a hardware source:
//! counting sets hour bit 7, as ares does; a time block that is not a
//! valid Gregorian date and time in BCD holds until software writes a valid
//! one (ares instead applies the leap rule to the years since 1900, which
//! makes 2000 a common year); after 11899 the years wrap to 1900; and
//! block 3 is refused, since ares maps it onto its own persistence
//! timestamp. As in ares, every block 0 write starts a new second, so
//! stopping drops the partial second, and a time write keeps it. As with
//! ares's latch, the locks change on block 0 writes; Pinch64 keeps them in
//! the stored control word, so they also persist across host sets and
//! resets, which ares rebuilds at power.

use crate::GuestTime;

use super::GUEST_TICKS_PER_SECOND;

/// The status reply's identifier bytes, `0x1000` byte-swapped in
/// libdragon's terms.
const IDENTIFIER: [u8; 2] = [0x00, 0x10];
const STOPPED: u8 = 0x80;
const CONTROL_STOP: u16 = 0x0004;
const CONTROL_LOCK_BLOCK_1: u16 = 0x0100;
const CONTROL_LOCK_BLOCK_2: u16 = 0x0200;
const HOUR_FLAG: u8 = 0x80;
const SECONDS_PER_DAY: u64 = 86_400;
/// The year that the two BCD year bytes count from.
const BASE_YEAR: i64 = 1900;
/// The two BCD year bytes hold 0–9999 years.
const YEARS: i64 = 10_000;

/// The battery-backed state of a cartridge Joybus clock: its three blocks
/// and the guest ticks already counted toward the next second.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CartridgeClock {
    /// Block 0: the big-endian control word, then calibration bytes.
    pub control: [u8; 8],
    /// Block 1, stored as written.
    pub block1: [u8; 8],
    /// Block 2: the BCD time.
    pub time: [u8; 8],
    /// Less than one second of guest ticks.
    pub subsecond_ticks: u64,
}

impl Default for CartridgeClock {
    /// A running, unlocked clock at 2000-01-01 00:00:00, a Saturday.
    fn default() -> Self {
        Self {
            control: [0; 8],
            block1: [0; 8],
            time: [0x00, 0x00, HOUR_FLAG, 0x01, 0x06, 0x01, 0x00, 0x01],
            subsecond_ticks: 0,
        }
    }
}

impl CartridgeClock {
    fn control_word(&self) -> u16 {
        u16::from_be_bytes([self.control[0], self.control[1]])
    }

    /// Whether control bit 2 stops the clock.
    pub fn stopped(&self) -> bool {
        self.control_word() & CONTROL_STOP != 0
    }

    fn status(&self) -> u8 {
        if self.stopped() { STOPPED } else { 0 }
    }

    /// Count `seconds` whole seconds of a running clock. An invalid time
    /// holds.
    fn count(&mut self, seconds: u64) {
        let Some(time) = Time::decode(&self.time) else {
            return;
        };
        self.time = time.plus(seconds).encode();
    }

    /// The state after `seconds` more whole seconds, as a host correction
    /// for time that passed outside the guest. A stopped clock or an
    /// invalid time is unchanged, as in the guest.
    #[must_use]
    pub fn advanced(mut self, seconds: u64) -> Self {
        if !self.stopped() && seconds != 0 {
            self.count(seconds);
        }
        self
    }

    /// Whether the subsecond count is less than one second.
    pub fn is_representable(&self) -> bool {
        self.subsecond_ticks < GUEST_TICKS_PER_SECOND
    }
}

/// A decoded, valid clock time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Time {
    second_of_day: u64,
    /// Days since 0000-03-01 in the proleptic Gregorian calendar.
    day: i64,
    weekday: u8,
}

fn bcd(byte: u8) -> Option<u8> {
    let (high, low) = (byte >> 4, byte & 0x0f);
    (high < 10 && low < 10).then_some(high * 10 + low)
}

fn to_bcd(value: u8) -> u8 {
    ((value / 10) << 4) | (value % 10)
}

fn leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn days_in_month(year: i64, month: u8) -> u8 {
    match month {
        2 if leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 0000-03-01 (H. Hinnant's `days_from_civil`, shifted).
fn day_number(year: i64, month: u8, day: u8) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day_of_year =
        (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era
}

/// The inverse of [`day_number`].
fn civil(days: i64) -> (i64, u8, u8) {
    let era = days.div_euclid(146_097);
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * shifted_month + 2) / 5 + 1) as u8;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    } as u8;
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

impl Time {
    fn decode(bytes: &[u8; 8]) -> Option<Self> {
        let second = bcd(bytes[0]).filter(|&s| s < 60)?;
        let minute = bcd(bytes[1]).filter(|&m| m < 60)?;
        let hour = bcd(bytes[2] & !HOUR_FLAG).filter(|&h| h < 24)?;
        let weekday = bcd(bytes[4]).filter(|&w| w < 7)?;
        let month = bcd(bytes[5]).filter(|m| (1..=12).contains(m))?;
        let year = BASE_YEAR + i64::from(bcd(bytes[6])?) + 100 * i64::from(bcd(bytes[7])?);
        let day = bcd(bytes[3]).filter(|&d| (1..=days_in_month(year, month)).contains(&d))?;
        Some(Self {
            second_of_day: u64::from(second) + 60 * (u64::from(minute) + 60 * u64::from(hour)),
            day: day_number(year, month, day),
            weekday,
        })
    }

    /// The time `seconds` later. Past 11899-12-31 the year wraps to 1900.
    fn plus(self, seconds: u64) -> Self {
        // 10,000 Gregorian years are 3,652,425 days, a whole number of
        // weeks, so dropping whole spans changes neither the encoded date
        // nor the weekday.
        let span = SECONDS_PER_DAY * 3_652_425;
        let total = self.second_of_day + seconds % span;
        let days = total / SECONDS_PER_DAY;
        Self {
            second_of_day: total % SECONDS_PER_DAY,
            day: self.day + days as i64,
            weekday: ((u64::from(self.weekday) + days % 7) % 7) as u8,
        }
    }

    fn encode(self) -> [u8; 8] {
        let (year, month, day) = civil(self.day);
        let second = (self.second_of_day % 60) as u8;
        let minute = (self.second_of_day / 60 % 60) as u8;
        let hour = (self.second_of_day / 3600) as u8;
        let year = (year - BASE_YEAR).rem_euclid(YEARS);
        [
            to_bcd(second),
            to_bcd(minute),
            to_bcd(hour) | HOUR_FLAG,
            to_bcd(day),
            to_bcd(self.weekday),
            to_bcd(month),
            to_bcd((year % 100) as u8),
            to_bcd((year / 100) as u8),
        ]
    }
}

/// The clock on a cartridge's Joybus channel.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct JoybusClock {
    live: CartridgeClock,
    /// The live state as of this guest time.
    anchor: GuestTime,
}

impl JoybusClock {
    pub(super) fn new(live: CartridgeClock, time: GuestTime) -> Self {
        Self { live, anchor: time }
    }

    /// The state at `time`, or as of the anchor for an earlier time.
    pub(super) fn at(&self, time: GuestTime) -> CartridgeClock {
        let mut clock = self.live;
        if !clock.stopped()
            && let Some(elapsed) = time.ticks().checked_sub(self.anchor.ticks())
        {
            let ticks = clock.subsecond_ticks.saturating_add(elapsed);
            clock.subsecond_ticks = ticks % GUEST_TICKS_PER_SECOND;
            let seconds = ticks / GUEST_TICKS_PER_SECOND;
            // Only a whole second counts, so an hour without the flag keeps it clear.
            if seconds != 0 {
                clock.count(seconds);
            }
        }
        clock
    }

    fn advance(&mut self, time: GuestTime) {
        if time > self.anchor {
            self.live = self.at(time);
            self.anchor = time;
        }
    }

    /// Replace the state as of `time`, for a host correction.
    pub(super) fn set(&mut self, live: CartridgeClock, time: GuestTime) {
        self.live = live;
        self.anchor = time;
    }

    /// Answer a validated `06`, `07` or `08` packet. Returns `false`, before
    /// any effect, for block 3.
    pub(super) fn exchange(&mut self, packet: &mut [u8], time: GuestTime) -> bool {
        if matches!(
            packet[2],
            super::joybus::RTC_READ | super::joybus::RTC_WRITE
        ) && packet[3] & 3 == 3
        {
            return false;
        }
        self.advance(time);
        match packet[2] {
            super::joybus::RTC_STATUS => {
                let [high, low] = IDENTIFIER;
                super::joybus::receive(packet, &[high, low, self.live.status()]);
            }
            super::joybus::RTC_READ => {
                let block = self.block(packet[3]).expect("blocks 0-2");
                let mut reply = [0; 9];
                reply[..8].copy_from_slice(block);
                reply[8] = self.live.status();
                super::joybus::receive(packet, &reply);
            }
            super::joybus::RTC_WRITE => {
                let index = packet[3] & 3;
                let bytes: [u8; 8] = packet[4..12].try_into().expect("RTC write block");
                let control = self.live.control_word();
                match index {
                    // As in ares, every control write starts a new second.
                    0 => {
                        self.live.control = bytes;
                        self.live.subsecond_ticks = 0;
                    }
                    1 if control & CONTROL_LOCK_BLOCK_1 == 0 => self.live.block1 = bytes,
                    2 if control & CONTROL_LOCK_BLOCK_2 == 0 => self.live.time = bytes,
                    _ => {}
                }
                super::joybus::receive(packet, &[self.live.status()]);
            }
            _ => unreachable!("validated clock command"),
        }
        true
    }

    fn block(&self, address: u8) -> Option<&[u8; 8]> {
        match address & 3 {
            0 => Some(&self.live.control),
            1 => Some(&self.live.block1),
            2 => Some(&self.live.time),
            _ => None,
        }
    }

    pub(super) fn encode(&self, output: &mut Vec<u8>) {
        output.extend(self.live.control);
        output.extend(self.live.block1);
        output.extend(self.live.time);
        output.extend(self.live.subsecond_ticks.to_be_bytes());
        output.extend(self.anchor.ticks().to_be_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::{CartridgeClock, JoybusClock, Time, civil, day_number};
    use crate::GuestTime;

    const SECOND: u64 = super::GUEST_TICKS_PER_SECOND;

    fn at(seconds: u64) -> GuestTime {
        GuestTime::from_ticks(seconds * SECOND)
    }

    fn clock(time: [u8; 8]) -> JoybusClock {
        JoybusClock::new(
            CartridgeClock {
                time,
                ..CartridgeClock::default()
            },
            GuestTime::default(),
        )
    }

    #[test]
    fn civil_dates_round_trip_across_leap_rules() {
        for (year, month, day) in [
            (0, 3, 1),
            (1999, 12, 31),
            (2000, 2, 29),
            (2100, 2, 28),
            (2100, 3, 1),
            (9999, 12, 31),
        ] {
            assert_eq!(civil(day_number(year, month, day)), (year, month, day));
        }
        assert_eq!(day_number(2000, 3, 1) - day_number(2000, 2, 28), 2);
        assert_eq!(day_number(1900, 3, 1) - day_number(1900, 2, 28), 1);
    }

    #[test]
    fn seconds_carry_into_minutes_hours_days_months_and_years() {
        // 1999-12-31 23:59:59, a Friday (5): 99 years after 1900.
        let rtc = clock([0x59, 0x59, 0xa3, 0x31, 0x05, 0x12, 0x99, 0x00]);
        assert_eq!(
            rtc.at(at(1)).time,
            [0x00, 0x00, 0x80, 0x01, 0x06, 0x01, 0x00, 0x01]
        );
        // 2000-02-28 12:00:00 Monday plus one day and one hour: a leap day.
        let rtc = clock([0x00, 0x00, 0x92, 0x28, 0x01, 0x02, 0x00, 0x01]);
        assert_eq!(
            rtc.at(at(25 * 3600)).time,
            [0x00, 0x00, 0x93, 0x29, 0x02, 0x02, 0x00, 0x01]
        );
        // 2100 and 1900 are not leap years.
        for century in [0x02, 0x00] {
            let rtc = clock([0x00, 0x00, 0x80, 0x28, 0x00, 0x02, 0x00, century]);
            assert_eq!(
                rtc.at(at(86_400)).time,
                [0x00, 0x00, 0x80, 0x01, 0x01, 0x03, 0x00, century]
            );
        }
    }

    #[test]
    fn counting_sets_the_hour_flag_and_invalid_times_hold() {
        let rtc = clock([0x58, 0x00, 0x05, 0x01, 0x00, 0x01, 0x00, 0x01]);
        let early = rtc.at(GuestTime::from_ticks(SECOND - 1));
        assert_eq!(early.time[..3], [0x58, 0x00, 0x05], "no whole second yet");
        assert_eq!(early.subsecond_ticks, SECOND - 1);
        assert_eq!(rtc.at(at(1)).time[..3], [0x59, 0x00, 0x85]);
        for invalid in [
            [0x60, 0x00, 0x80, 0x01, 0x00, 0x01, 0x00, 0x01], // second 60
            [0x00, 0x00, 0xa4, 0x01, 0x00, 0x01, 0x00, 0x01], // hour 24
            [0x00, 0x00, 0x80, 0x29, 0x00, 0x02, 0x00, 0x02], // 2100-02-29
            [0x00, 0x00, 0x80, 0x01, 0x07, 0x01, 0x00, 0x01], // weekday 7
            [0x00, 0x00, 0x80, 0x01, 0x00, 0x1a, 0x00, 0x01], // not BCD
        ] {
            assert_eq!(clock(invalid).at(at(5)).time, invalid);
        }
    }

    #[test]
    fn the_year_wraps_after_11899() {
        let rtc = clock([0x59, 0x59, 0xa3, 0x31, 0x03, 0x12, 0x99, 0x99]);
        assert_eq!(
            rtc.at(at(1)).time,
            [0x00, 0x00, 0x80, 0x01, 0x04, 0x01, 0x00, 0x00]
        );
        // A large count stays exact: 400 Gregorian years are 146,097 days.
        let start = [0x00, 0x00, 0x80, 0x01, 0x06, 0x01, 0x00, 0x01];
        let days = 146_097;
        let rtc = clock(start);
        let later = rtc.at(at(days * 86_400));
        assert_eq!(later.time[..6], start[..6]);
        assert_eq!(
            later.time[6..],
            [0x00, 0x05],
            "2400 is 500 years after 1900"
        );
        assert!(Time::decode(&later.time).is_some());
    }

    #[test]
    fn partial_seconds_accumulate_and_a_control_write_starts_a_second() {
        let mut rtc = clock(CartridgeClock::default().time);
        assert_eq!(rtc.at(GuestTime::from_ticks(SECOND - 1)).time[0], 0x00);
        assert_eq!(rtc.at(GuestTime::from_ticks(SECOND)).time[0], 0x01);
        let mut write = [0x0a, 0x01, 0x08, 0x00, 0x00, 0x04, 0, 0, 0, 0, 0, 0, 0xaa];
        assert!(rtc.exchange(&mut write, GuestTime::from_ticks(SECOND + SECOND / 2)));
        assert_eq!(write[12], 0x80, "the write reply carries the new status");
        assert_eq!(rtc.at(at(100)).time[0], 0x01);
        write[4..6].copy_from_slice(&[0x03, 0x00]);
        assert!(rtc.exchange(&mut write, at(100)));
        assert_eq!(write[12], 0x00);
        // The stop dropped the half second, as in ares, so a whole second
        // has to pass after the restart.
        let half = GuestTime::from_ticks(100 * SECOND + SECOND / 2);
        assert_eq!(rtc.at(half).time[0], 0x01);
        assert_eq!(rtc.at(at(101)).time[0], 0x02);
    }

    #[test]
    fn control_bits_lock_blocks_and_a_time_write_keeps_the_second() {
        let mut rtc = clock(CartridgeClock::default().time);
        let lock = |rtc: &mut JoybusClock, control: [u8; 2], time| {
            let mut packet = [
                0x0a, 0x01, 0x08, 0x00, control[0], control[1], 0, 0, 0, 0, 0, 0, 0,
            ];
            assert!(rtc.exchange(&mut packet, time));
        };
        lock(&mut rtc, [0x03, 0x00], at(0));
        let new_time = [0x30, 0x15, 0x92, 0x24, 0x04, 0x12, 0x26, 0x01];
        let mut write = [0x0a, 0x01, 0x08, 0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        write[4..12].copy_from_slice(&new_time);
        assert!(rtc.exchange(&mut write, at(3)));
        assert_eq!(rtc.at(at(3)).time[0], 0x03, "block 2 is locked");
        let mut block1 = [0x0a, 0x01, 0x08, 0x01, 1, 2, 3, 4, 5, 6, 7, 8, 0];
        assert!(rtc.exchange(&mut block1, at(3)));
        assert_eq!(rtc.at(at(3)).block1, [0; 8], "block 1 is locked");

        lock(
            &mut rtc,
            [0x00, 0x00],
            GuestTime::from_ticks(3 * SECOND + SECOND / 2),
        );
        // The unlock at 3.5 s started a second; the time write keeps it.
        let after = GuestTime::from_ticks(3 * SECOND + 3 * SECOND / 4);
        assert!(rtc.exchange(&mut write, after));
        assert!(rtc.exchange(&mut block1, after));
        let now = rtc.at(GuestTime::from_ticks(4 * SECOND + SECOND / 4));
        assert_eq!(now.time, new_time, "the second started at the unlock");
        assert_eq!(now.block1, [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(
            rtc.at(GuestTime::from_ticks(4 * SECOND + SECOND / 2)).time[0],
            0x31
        );
    }

    #[test]
    fn each_lock_bit_guards_only_its_block() {
        for (control, block1_writable, time_writable) in
            [([0x01, 0x00], false, true), ([0x02, 0x00], true, false)]
        {
            let mut rtc = clock(CartridgeClock::default().time);
            let mut lock = [
                0x0a, 0x01, 0x08, 0x00, control[0], control[1], 0, 0, 0, 0, 0, 0, 0,
            ];
            assert!(rtc.exchange(&mut lock, at(0)));
            let mut block1 = [0x0a, 0x01, 0x08, 0x01, 1, 2, 3, 4, 5, 6, 7, 8, 0];
            assert!(rtc.exchange(&mut block1, at(0)));
            let new_time = [0x30, 0x15, 0x92, 0x24, 0x04, 0x12, 0x26, 0x01];
            let mut time = [0x0a, 0x01, 0x08, 0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            time[4..12].copy_from_slice(&new_time);
            assert!(rtc.exchange(&mut time, at(0)));
            let now = rtc.at(at(0));
            assert_eq!(now.block1 == [1, 2, 3, 4, 5, 6, 7, 8], block1_writable);
            assert_eq!(now.time == new_time, time_writable);
        }
    }

    #[test]
    fn host_advances_count_running_clocks_only() {
        let running = CartridgeClock::default();
        // 850,489,445 s after 2000-01-01 reaches 2026-12-13T15:04:05.
        let later = running.advanced(850_489_445);
        assert_eq!(later.time, [0x05, 0x04, 0x95, 0x13, 0x00, 0x12, 0x26, 0x01]);
        assert_eq!(running.advanced(0), running);
        let stopped = CartridgeClock {
            control: [0x00, 0x04, 0, 0, 0, 0, 0, 0],
            ..running
        };
        assert_eq!(stopped.advanced(60), stopped);
    }

    #[test]
    fn reads_return_the_block_and_status_and_block_3_is_refused() {
        let mut rtc = clock(CartridgeClock::default().time);
        // libdragon fills the receive bytes with 0xff; a status command has
        // no block number to refuse.
        let mut status = [0x01, 0x03, 0x06, 0xff, 0xff, 0xff];
        assert!(rtc.exchange(&mut status, at(0)));
        assert_eq!(status[3..], [0x00, 0x10, 0x00]);
        let mut read = [0x02, 0x09, 0x07, 0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        assert!(rtc.exchange(&mut read, at(61)));
        assert_eq!(
            read[4..],
            [0x01, 0x01, 0x80, 0x01, 0x06, 0x01, 0x00, 0x01, 0x00]
        );
        let before = rtc.clone();
        let mut block3 = [0x02, 0x09, 0x07, 0x03, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        assert!(!rtc.exchange(&mut block3, at(90)));
        assert_eq!(rtc, before, "a refusal leaves the anchor");
        let mut block3 = [0x02, 0x09, 0x07, 0x03, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        assert!(!rtc.exchange(&mut block3, at(61)));
        assert_eq!(block3[4..], [0; 9]);
        let mut write3 = [0x0a, 0x01, 0x08, 0x03, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        assert!(!rtc.exchange(&mut write3, at(61)));
        assert_eq!(rtc.at(at(61)), before.at(at(61)));
    }
}
