// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_host::GUEST_TICKS_PER_SECOND;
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
        self.period = period;
        self.next += self.period;
        let now = Instant::now();
        if now > self.next + self.period * Self::MAX_LAG {
            self.next = now;
        }
        self.next.saturating_duration_since(now)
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
}
