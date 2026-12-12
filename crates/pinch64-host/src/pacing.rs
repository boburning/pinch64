// SPDX-License-Identifier: GPL-3.0-or-later

use crate::GUEST_TICKS_PER_SECOND;
use std::thread;
use std::time::{Duration, Instant};

/// Host wait for a request that retired `elapsed` guest ticks. A halted
/// session retires nothing; it still waits one nominal 60 Hz period, so the
/// window stays responsive without spinning a host core.
pub fn pace_for(elapsed: u64) -> Duration {
    if elapsed == 0 {
        return Duration::from_secs(1) / 60;
    }
    Duration::from_secs_f64(elapsed as f64 / GUEST_TICKS_PER_SECOND as f64)
}

/// Result of one host scheduling decision, before any wait.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PaceDecision {
    pub delay: Duration,
    /// How far the request finished past its deadline, before a rebase.
    pub late: Duration,
    /// The lag exceeded the catch-up allowance and the schedule restarted.
    pub rebased: bool,
}

/// Schedules one guest field per host period. A host that falls more than a
/// few fields behind restarts the schedule rather than running a burst.
pub struct Pacer {
    period: Duration,
    next: Instant,
}

impl Pacer {
    const MAX_LAG: u32 = 4;

    /// Begin a schedule at the current host time.
    pub fn new(fields_per_second: f64) -> Self {
        Self {
            period: Duration::from_secs_f64(1.0 / fields_per_second),
            next: Instant::now(),
        }
    }

    /// Sleep until the next deadline at the current period.
    pub fn wait(&mut self) {
        self.wait_for(self.period);
    }

    /// Wait until `period` after the previous deadline.
    pub fn wait_for(&mut self, period: Duration) {
        let delay = self.next_delay(period);
        if !delay.is_zero() {
            thread::sleep(delay);
        }
    }

    /// Advance the schedule and return the wait without blocking. This lets
    /// an adapter wait for host commands and its deadline together.
    pub fn next_delay(&mut self, period: Duration) -> Duration {
        self.advance_at(period, Instant::now()).delay
    }

    /// Advance using the completion time on the same host clock as the
    /// schedule. Add the returned delay to this instant to wait until the
    /// next step without charging intervening work twice.
    pub fn advance_at(&mut self, period: Duration, now: Instant) -> PaceDecision {
        self.period = period;
        self.next += self.period;
        let late = now.saturating_duration_since(self.next);
        let rebased = late > self.period * Self::MAX_LAG;
        if rebased {
            self.next = now;
        }
        PaceDecision {
            delay: self.next.saturating_duration_since(now),
            late,
            rebased,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_lasts_its_guest_time() {
        // One NTSC field is about 1.56 million ticks of 93.75 MHz: 16.7 ms.
        let field = pace_for(1_562_500);
        assert!((field.as_secs_f64() - 1.0 / 60.0).abs() < 1e-9, "{field:?}");
        assert_eq!(pace_for(93_750_000), Duration::from_secs(1));
    }

    #[test]
    fn a_halted_request_still_waits() {
        assert_eq!(pace_for(0), Duration::from_secs(1) / 60);
    }

    #[test]
    fn lag_is_measured_before_restarting_the_schedule() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let mut pacer = Pacer {
            period: ms(10),
            next: start,
        };
        let mut step = |period, t| pacer.advance_at(ms(period), start + ms(t));
        assert_eq!(
            step(10, 4),
            PaceDecision {
                delay: ms(6),
                late: ms(0),
                rebased: false
            }
        );
        assert_eq!(
            step(20, 30),
            PaceDecision {
                delay: ms(0),
                late: ms(0),
                rebased: false
            }
        );
        assert_eq!(
            step(10, 80),
            PaceDecision {
                delay: ms(0),
                late: ms(40),
                rebased: false
            }
        );
        assert_eq!(
            step(10, 91),
            PaceDecision {
                delay: ms(0),
                late: ms(41),
                rebased: true
            }
        );
        assert_eq!(step(10, 93).delay, ms(8));
    }
}
