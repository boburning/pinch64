// SPDX-License-Identifier: GPL-3.0-or-later

//! How two players share the time that the input delay leaves them.
//!
//! The delay covers the way to the other player and back, and what it has
//! beyond that is a reserve against entries that come late. Which player has
//! it depends on when each one's requests begin: the one that runs ahead
//! gets the other's controllers just in time or waits for them, while the
//! other has them long before. So the one ahead falls back until both have
//! the same. Neither ever runs faster for it.

use std::time::Duration;

/// How many requests a verdict is about.
const ENOUGH: usize = 32;
/// About how long a request lasts.
const REQUEST: Duration = Duration::from_nanos(1_000_000_000 / 60);
/// Less than this apart is even, in milliseconds.
const EVEN: f64 = 6.;
/// A request takes at most a 400th longer. That is half of what the sound can
/// be slowed down by, so its queue does not run dry meanwhile.
const STRETCH: u32 = 400;

/// This player's part in that.
#[derive(Default)]
pub(super) struct Reserve {
    /// The first controllers after a start or a pause can be older than the
    /// game, so these requests don't count.
    skip: u32,
    margins: Vec<f64>,
    /// How far this player still has to fall back.
    back: Duration,
    /// The game has just started or a cut link came back, so the game may
    /// stand still once for all of it.
    starts: bool,
    at_once: bool,
}

impl Reserve {
    pub(super) fn starting(delay: u32) -> Self {
        Self {
            starts: true,
            ..Self::new(delay)
        }
    }

    pub(super) fn new(delay: u32) -> Self {
        Self {
            skip: delay + 1,
            ..Self::default()
        }
    }

    /// Count the margin of a request, in milliseconds. Once there are enough,
    /// give their median for the other player and compare it with what that
    /// one said last. A short moment in which a computer stood still does
    /// not change it.
    pub(super) fn count(
        &mut self,
        margin: Option<f64>,
        theirs: Option<i16>,
        delay: u32,
    ) -> Option<i16> {
        let margin = margin?;
        if self.skip > 0 {
            self.skip -= 1;
            return None;
        }
        self.margins.push(margin);
        if self.margins.len() < ENOUGH {
            return None;
        }
        self.margins.sort_unstable_by(f64::total_cmp);
        let ours = self.margins[ENOUGH / 2];
        self.margins.clear();
        // Falling back by one gives this player one more and the other one
        // less.
        let ahead = theirs.map_or(0., |theirs| f64::from(theirs) - ours);
        self.back = match ahead > EVEN {
            // Never by more than the delay, whatever they say.
            true => Duration::from_secs_f64(ahead / 2e3).min(REQUEST * delay),
            false => Duration::ZERO,
        };
        self.at_once = self.starts && theirs.is_some();
        self.starts &= theirs.is_none();
        Some((ours as i16).max(-i16::MAX))
    }

    /// How much longer the request that takes `pace` lasts.
    pub(super) fn stretch(&mut self, pace: Duration) -> Duration {
        let most = if self.at_once {
            self.back
        } else {
            pace / STRETCH
        };
        let now = self.back.min(most);
        self.back -= now;
        now
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DELAY: u32 = 8;

    /// Two players whose requests begin `apart` ms from each other, with
    /// entries that take 45 ms, up to 20 more now and then. Gives how far
    /// apart they are and how many requests waited, for the last third of
    /// some seconds, and the longest that a request got longer.
    fn play(mut apart: f64, start: fn(u32) -> Reserve, seconds: u32) -> (f64, u32, f64) {
        let mut players = [start(DELAY), start(DELAY)];
        let mut told = [None; 2];
        let (mut waits, mut longest) = (0, 0f64);
        let requests = seconds * 60;
        for request in 0..requests {
            for me in 0..2 {
                // The later the other one is, the less this one has left.
                let late = if me == 0 { apart } else { -apart };
                let trip = 45. + f64::from(request * 7 % 5 + me as u32) * 4.;
                let margin = f64::from(DELAY) * 1e3 / 60. - trip - late;
                if let Some(ours) = players[me].count(Some(margin), told[1 - me], DELAY) {
                    told[me] = Some(ours);
                }
                let longer = players[me].stretch(REQUEST).as_secs_f64() * 1e3;
                longest = longest.max(longer);
                apart += if me == 0 { -longer } else { longer };
                waits += u32::from(margin < 0. && request > requests * 2 / 3);
            }
        }
        (apart, waits, longest)
    }

    #[test]
    fn the_player_ahead_falls_back_until_both_have_the_same_reserve() {
        for apart in [100., -100., 30., 0.] {
            let (left, waits, longest) = play(apart, Reserve::new, 90);
            assert!(left.abs() < 6., "{apart}: {left}");
            assert_eq!(waits, 0);
            assert!(longest <= 0.042, "{longest}");
            // A start does it before two seconds are over.
            let (left, ..) = play(apart, Reserve::starting, 2);
            assert!(left.abs() < 6., "{apart}: {left}");
        }
    }

    #[test]
    fn nothing_is_judged_without_the_other_player_or_right_after_a_pause() {
        let mut reserve = Reserve::new(2);
        // Controllers from before the pause.
        for _ in 0..3 {
            assert_eq!(reserve.count(Some(9e9), Some(0), 2), None);
        }
        for _ in 1..ENOUGH {
            assert_eq!(reserve.count(Some(-20.), None, 2), None);
        }
        assert_eq!(reserve.count(Some(-20.), None, 2), Some(-20));
        assert_eq!(reserve.stretch(REQUEST), Duration::ZERO);
        assert_eq!(reserve.count(None, Some(i16::MAX), 2), None);
        // A quarter of a second in which a computer stood still says nothing.
        let mut reserve = Reserve::starting(0);
        for request in 0..=ENOUGH {
            let margin = if request % 3 == 0 { -250. } else { 40. };
            reserve.count(Some(margin), Some(40), 8);
        }
        assert_eq!(reserve.stretch(REQUEST), Duration::ZERO);
        // It takes no one's word for more than the delay.
        let mut reserve = Reserve::starting(0);
        for _ in 0..=ENOUGH {
            reserve.count(Some(0.), Some(i16::MAX), 2);
        }
        assert_eq!(reserve.stretch(REQUEST), REQUEST * 2);
        assert_eq!(reserve.stretch(REQUEST), Duration::ZERO);
    }
}
