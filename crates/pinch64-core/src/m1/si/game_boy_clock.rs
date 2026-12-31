// SPDX-License-Identifier: GPL-3.0-or-later

//! The MBC3 real-time clock, counted in guest time.
//!
//! Pan Docs (MBC3 page, gbdev/pandocs master, 2026) gives the registers:
//! seconds 0–59, minutes 0–59, hours 0–23, the day counter's low eight bits, and a register holding day bit 8
//! (bit 0), the halt flag (bit 6) and the day-carry flag (bit 7). Writing 0
//! and then 1 to 6000–7FFF latches the counters; register reads return the
//! latched copy. The day counter wraps after 511 and sets the carry, which
//! stays until software clears it.
//!
//! The clock runs on guest time, one second per [`GUEST_TICKS_PER_SECOND`]
//! guest ticks, so a replay reads the same times. Corrections for time
//! that passed outside the guest belong to the host, through
//! [`GameBoyClock`]. Some details have no source here and are Pinch64's
//! choices: a register holds only the bits Pan Docs names (six for seconds
//! and minutes, five for hours) and other bits read as 0; a counter outside
//! its range counts up to the top of its bits and wraps to 0 without a
//! carry; writing the seconds restarts the current second; a write changes
//! the running counters, not the latched copy (as in Mupen64Plus); a new cartridge's
//! latched copy holds its starting counters; only a write of exactly 0 arms
//! the latch and only a following write of exactly 1 fires it; and a
//! mapper reset disarms it.
//!
//! Mupen64Plus (`device/gb/mbc3_rtc.c`, 2026) differs: it counts host wall
//! time, has no halt, returns the running counters until a latch write
//! with bit 0 set and while the last one had bit 0 clear, arms on bit 0 alone and starts armed, and zeroes the
//! counters at power-on, plug-in and cartridge change. Pinch64 keeps the
//! battery-backed clock counting through those.

use crate::GuestTime;

/// Nominal guest ticks per second: one tick per cycle of the nominal
/// 93.75 MHz CPU clock.
pub const GUEST_TICKS_PER_SECOND: u64 = 93_750_000;

const DAYS: u16 = 512;
const HALT: u8 = 0x40;
const DAY_CARRY: u8 = 0x80;

/// The running counters of an MBC3 clock.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GameBoyClock {
    /// 0–59 when valid; the register holds six bits.
    pub seconds: u8,
    /// 0–59 when valid; the register holds six bits.
    pub minutes: u8,
    /// 0–23 when valid; the register holds five bits.
    pub hours: u8,
    /// The nine-bit day counter, 0–511.
    pub days: u16,
    /// The halt flag stops the counters.
    pub halted: bool,
    /// Set when the day counter wrapped past 511.
    pub day_carry: bool,
    /// Guest ticks already counted toward the next second.
    pub subsecond_ticks: u64,
}

impl GameBoyClock {
    /// Whether every field fits its register and the subsecond is less
    /// than a second.
    pub fn is_representable(&self) -> bool {
        self.seconds < 64
            && self.minutes < 64
            && self.hours < 32
            && self.days < DAYS
            && self.subsecond_ticks < GUEST_TICKS_PER_SECOND
    }

    fn in_range(&self) -> bool {
        self.seconds < 60 && self.minutes < 60 && self.hours < 24
    }

    fn day_high(&self) -> u8 {
        (self.days >> 8) as u8
            | if self.halted { HALT } else { 0 }
            | if self.day_carry { DAY_CARRY } else { 0 }
    }

    fn registers(&self) -> [u8; 5] {
        [
            self.seconds,
            self.minutes,
            self.hours,
            self.days as u8,
            self.day_high(),
        ]
    }

    fn count_day(&mut self) {
        self.days += 1;
        if self.days == DAYS {
            self.days = 0;
            self.day_carry = true;
        }
    }

    /// Count one second, carrying from 59 seconds, 59 minutes and 23 hours.
    fn tick(&mut self) {
        if self.seconds != 59 {
            self.seconds = (self.seconds + 1) & 0x3f;
            return;
        }
        self.seconds = 0;
        if self.minutes != 59 {
            self.minutes = (self.minutes + 1) & 0x3f;
            return;
        }
        self.minutes = 0;
        if self.hours != 23 {
            self.hours = (self.hours + 1) & 0x1f;
            return;
        }
        self.hours = 0;
        self.count_day();
    }

    /// Count `seconds` whole seconds.
    fn count(&mut self, mut seconds: u64) {
        // Out-of-range counters wrap through their unused values first, one
        // second at a time; at most about eight hours of them.
        while seconds > 0 && !self.in_range() {
            self.tick();
            seconds -= 1;
        }
        if seconds == 0 {
            return;
        }
        let elapsed = u64::from(self.seconds)
            + 60 * (u64::from(self.minutes)
                + 60 * (u64::from(self.hours) + 24 * u64::from(self.days)))
            + seconds;
        self.seconds = (elapsed % 60) as u8;
        self.minutes = (elapsed / 60 % 60) as u8;
        self.hours = (elapsed / 3600 % 24) as u8;
        let days = elapsed / 86_400;
        if days >= u64::from(DAYS) {
            self.day_carry = true;
        }
        self.days = (days % u64::from(DAYS)) as u16;
    }
}

/// The clock inside an MBC3 cartridge with the timer.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Rtc {
    live: GameBoyClock,
    /// The counters as of this guest time.
    anchor: GuestTime,
    latched: [u8; 5],
    /// The last latch write was 0.
    latch_armed: bool,
}

impl Rtc {
    pub(super) fn new(live: GameBoyClock) -> Self {
        Self {
            live,
            anchor: GuestTime::default(),
            latched: live.registers(),
            latch_armed: false,
        }
    }

    pub(super) fn latched(&self) -> [u8; 5] {
        self.latched
    }

    pub(super) fn set_latched(&mut self, registers: [u8; 5]) -> bool {
        if registers[0] >= 64
            || registers[1] >= 64
            || registers[2] >= 32
            || registers[4] & !(1 | HALT | DAY_CARRY) != 0
        {
            return false;
        }
        self.latched = registers;
        true
    }

    /// The running counters at `time`, or as of the anchor for an earlier
    /// time.
    pub(super) fn at(&self, time: GuestTime) -> GameBoyClock {
        let mut clock = self.live;
        if !clock.halted
            && let Some(elapsed) = time.ticks().checked_sub(self.anchor.ticks())
        {
            let ticks = clock.subsecond_ticks.saturating_add(elapsed);
            clock.subsecond_ticks = ticks % GUEST_TICKS_PER_SECOND;
            clock.count(ticks / GUEST_TICKS_PER_SECOND);
        }
        clock
    }

    /// Bring the counters to `time`. An earlier time changes nothing, so
    /// no span is counted twice.
    pub(super) fn advance(&mut self, time: GuestTime) {
        if time > self.anchor {
            self.live = self.at(time);
            self.anchor = time;
        }
    }

    /// Count from `time` on, without counting time before it: the
    /// cartridge entered a machine whose guest time starts elsewhere.
    pub(super) fn rebase(&mut self, time: GuestTime) {
        self.anchor = time;
    }

    /// The cartridge's mapper was reset; the battery keeps the clock.
    pub(super) fn reset(&mut self) {
        self.latch_armed = false;
    }

    /// Read RTC register `select` (8–12) from the latched copy.
    pub(super) fn read(&self, select: u8) -> u8 {
        self.latched[usize::from(select - 8)]
    }

    pub(super) fn write(&mut self, select: u8, value: u8, time: GuestTime) {
        self.advance(time);
        let live = &mut self.live;
        match select {
            8 => {
                live.seconds = value & 0x3f;
                live.subsecond_ticks = 0;
            }
            9 => live.minutes = value & 0x3f,
            10 => live.hours = value & 0x1f,
            11 => live.days = live.days & 0x100 | u16::from(value),
            _ => {
                live.days = live.days & 0xff | u16::from(value & 1) << 8;
                live.halted = value & HALT != 0;
                live.day_carry = value & DAY_CARRY != 0;
            }
        }
    }

    pub(super) fn latch(&mut self, value: u8, time: GuestTime) {
        if self.latch_armed && value == 1 {
            self.advance(time);
            self.latched = self.live.registers();
        }
        self.latch_armed = value == 0;
    }

    pub(super) fn encode(&self, output: &mut Vec<u8>) {
        output.extend(self.live.registers());
        output.extend(self.live.subsecond_ticks.to_be_bytes());
        output.extend(self.anchor.ticks().to_be_bytes());
        output.extend(self.latched);
        output.push(u8::from(self.latch_armed));
    }
}

#[cfg(test)]
mod tests {
    use super::{GUEST_TICKS_PER_SECOND, GameBoyClock, Rtc};
    use crate::GuestTime;

    const SECOND: u64 = GUEST_TICKS_PER_SECOND;

    fn at(seconds: u64) -> GuestTime {
        GuestTime::from_ticks(seconds * SECOND)
    }

    #[test]
    fn counters_carry_through_days_and_set_the_day_carry() {
        let clock = GameBoyClock {
            seconds: 59,
            minutes: 59,
            hours: 23,
            days: 511,
            ..GameBoyClock::default()
        };
        let rtc = Rtc::new(clock);
        let later = rtc.at(at(1));
        assert_eq!(
            (later.seconds, later.minutes, later.hours, later.days),
            (0, 0, 0, 0)
        );
        assert!(later.day_carry);
        // 1 day, 2 hours, 3 minutes and 4 seconds after midnight of day 0.
        let rtc = Rtc::new(GameBoyClock::default());
        let later = rtc.at(at(86_400 + 2 * 3600 + 3 * 60 + 4));
        assert_eq!(
            (later.seconds, later.minutes, later.hours, later.days),
            (4, 3, 2, 1)
        );
        assert!(!later.day_carry);
    }

    #[test]
    fn partial_seconds_accumulate_and_halt_stops_the_count() {
        let mut rtc = Rtc::new(GameBoyClock::default());
        rtc.advance(GuestTime::from_ticks(SECOND - 1));
        assert_eq!(rtc.at(GuestTime::from_ticks(SECOND - 1)).seconds, 0);
        assert_eq!(rtc.at(GuestTime::from_ticks(SECOND)).seconds, 1);
        rtc.write(12, 0x40, at(1));
        assert_eq!(rtc.at(at(100)).seconds, 1);
        rtc.write(12, 0x00, at(100));
        assert_eq!(rtc.at(at(102)).seconds, 3);
    }

    #[test]
    fn reads_return_the_latched_copy_after_a_0_then_1_write() {
        let mut rtc = Rtc::new(GameBoyClock::default());
        rtc.latch(1, at(5));
        assert_eq!(rtc.read(8), 0, "1 without a preceding 0 does not latch");
        rtc.latch(0, at(5));
        rtc.latch(1, at(5));
        assert_eq!(rtc.read(8), 5);
        assert_eq!(rtc.read(8), 5);
        rtc.write(8, 30, at(6));
        assert_eq!(rtc.read(8), 5, "a write leaves the latched copy");
        rtc.latch(0, at(7));
        rtc.latch(1, at(7));
        assert_eq!(rtc.read(8), 31);
    }

    #[test]
    fn day_high_holds_bit_8_halt_and_carry() {
        let mut rtc = Rtc::new(GameBoyClock::default());
        rtc.write(11, 0xff, at(0));
        rtc.write(12, 0xc1, at(0));
        rtc.latch(0, at(0));
        rtc.latch(1, at(0));
        assert_eq!(rtc.read(11), 0xff);
        assert_eq!(rtc.read(12), 0xc1);
        let clock = rtc.at(at(0));
        assert_eq!(clock.days, 0x1ff);
        assert!(clock.halted && clock.day_carry);
    }

    #[test]
    fn out_of_range_counters_wrap_without_carry() {
        let rtc = Rtc::new(GameBoyClock {
            seconds: 63,
            minutes: 5,
            ..GameBoyClock::default()
        });
        let later = rtc.at(at(1));
        assert_eq!((later.seconds, later.minutes), (0, 5));
        let rtc = Rtc::new(GameBoyClock {
            hours: 31,
            minutes: 59,
            seconds: 59,
            ..GameBoyClock::default()
        });
        let later = rtc.at(at(61));
        assert_eq!(
            (later.hours, later.minutes, later.seconds, later.days),
            (0, 1, 0, 0)
        );
    }

    #[test]
    fn time_while_halted_is_not_counted() {
        let mut rtc = Rtc::new(GameBoyClock::default());
        rtc.write(12, 0x40, GuestTime::from_ticks(SECOND + SECOND / 2));
        rtc.write(12, 0x00, at(100));
        // 1.5 s before the halt and 0.5 s after it.
        assert_eq!(
            rtc.at(GuestTime::from_ticks(100 * SECOND + SECOND / 2))
                .seconds,
            2
        );
    }

    #[test]
    fn counting_past_512_days_wraps_and_keeps_the_carry() {
        let rtc = Rtc::new(GameBoyClock::default());
        let later = rtc.at(at(1030 * 86_400 + 7));
        assert_eq!((later.days, later.seconds), (1030 % 512, 7));
        assert!(later.day_carry);
        let mut rtc = Rtc::new(GameBoyClock::default());
        rtc.advance(at(100));
        rtc.advance(at(50));
        assert_eq!(rtc.at(at(100)).minutes, 1, "an earlier time counts nothing");
    }

    #[test]
    fn writing_seconds_restarts_the_second() {
        let mut rtc = Rtc::new(GameBoyClock::default());
        rtc.write(8, 10, GuestTime::from_ticks(SECOND / 2));
        assert_eq!(
            rtc.at(GuestTime::from_ticks(SECOND + SECOND / 4)).seconds,
            10
        );
        assert_eq!(
            rtc.at(GuestTime::from_ticks(SECOND + SECOND / 2)).seconds,
            11
        );
    }
}
