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

/// Observes sustained worker cost relative to elapsed guest time. Feed
/// complete requests from a single uninterrupted run, excluding scheduler
/// waits. This measures neither presentation nor the cause of slow work.
#[derive(Default)]
pub struct WorkBudget {
    guest: Duration,
    work: Duration,
    last: Option<(Duration, Duration)>,
    streak: u8,
    over: bool,
}

impl WorkBudget {
    /// Include the whole request in the current window. A request with no
    /// guest progress breaks the observation instead of inventing a period.
    pub fn observe(&mut self, guest: Duration, work: Duration) -> bool {
        if guest.is_zero() {
            *self = Self::default();
            return false;
        }
        self.guest = self.guest.saturating_add(guest);
        self.work = self.work.saturating_add(work);
        if self.guest >= Duration::from_secs(1) {
            let guest = std::mem::take(&mut self.guest);
            let work = std::mem::take(&mut self.work);
            self.last = Some((guest, work));
            // Require headroom above noise to enter, then a longer run
            // within budget to recover. One long request votes only once.
            let change = if self.over {
                work <= guest
            } else {
                work.as_nanos() * 10 > guest.as_nanos() * 11
            };
            self.streak = if change { self.streak + 1 } else { 0 };
            let required = if self.over { 5 } else { 3 };
            if self.streak == required {
                self.over = !self.over;
                self.streak = 0;
            }
        }
        self.over
    }

    /// The most recent complete window as (guest time, worker time).
    pub fn last_window(&self) -> Option<(Duration, Duration)> {
        self.last
    }

    /// Three consecutive windows above 110% of budget trigger the signal.
    /// Five consecutive windows at or below 100% clear it.
    pub fn over_budget(&self) -> bool {
        self.over
    }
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

/// Schedules one guest field per host period. A host that falls behind runs
/// later requests without waiting until it is back on schedule. Past the
/// catch-up allowance it restarts the schedule rather than repaying the lag.
pub struct Pacer {
    period: Duration,
    next: Instant,
}

impl Pacer {
    /// Sixteen periods, so short loading bursts at 1x are repaid instead of
    /// losing time (#1264). A slowed period still allows no more host time
    /// than sixteen NTSC fields.
    const MAX_LAG: u32 = 16;
    const MAX_CATCH_UP: Duration = Duration::from_millis(267);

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
        let rebased = late > (self.period * Self::MAX_LAG).min(Self::MAX_CATCH_UP);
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
        // Deadlines are now 40 ms and 50 ms: 160 ms late is the allowance.
        assert_eq!(
            step(10, 200),
            PaceDecision {
                delay: ms(0),
                late: ms(160),
                rebased: false
            }
        );
        assert_eq!(
            step(10, 211),
            PaceDecision {
                delay: ms(0),
                late: ms(161),
                rebased: true
            }
        );
        assert_eq!(step(10, 213).delay, ms(8));
    }

    #[test]
    fn lag_under_the_allowance_is_repaid_then_waits_resume() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let mut pacer = Pacer {
            period: ms(10),
            next: start,
        };
        // One 100 ms step leaves 90 ms of lag; 1 ms steps then run without
        // waiting until the schedule is reached, and waits come back.
        let first = pacer.advance_at(ms(10), start + ms(100));
        assert_eq!(
            (first.late, first.rebased, first.delay),
            (ms(90), false, ms(0))
        );
        let delays: Vec<_> = (1..=12)
            .map(|i| pacer.advance_at(ms(10), start + ms(100 + i)).delay)
            .collect();
        assert!(delays[..10].iter().all(Duration::is_zero), "{delays:?}");
        assert_eq!(&delays[10..], &[ms(9), ms(18)]);
    }

    #[test]
    fn a_slowed_period_allows_at_most_sixteen_ntsc_fields() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let mut pacer = Pacer {
            period: ms(67),
            next: start,
        };
        assert!(!pacer.advance_at(ms(67), start + ms(67 + 267)).rebased);
        assert!(pacer.advance_at(ms(67), start + ms(134 + 268)).rebased);
    }
}
