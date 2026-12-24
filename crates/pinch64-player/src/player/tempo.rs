// SPDX-License-Identifier: GPL-3.0-or-later

//! Whether a game with another player keeps its speed, and what slows it
//! down. The two games run in step, so the slower side sets the speed of
//! both, and each side tells the other how busy its computer is.

use std::time::{Duration, Instant};

/// How long the time is that a verdict is about.
const WINDOW: Duration = Duration::from_secs(2);
/// A game below this many percent of its speed is slow.
const SLOW: u32 = 95;
/// A computer that needs this many percent of the time that the game has
/// cannot make up for anything.
const FULL: u8 = 98;

/// A game that does not keep its speed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slow {
    /// Of its speed, over the last seconds that it ran.
    pub percent: u8,
    pub cause: SlowCause,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlowCause {
    /// This player's computer is too slow.
    Here,
    /// The other player's is.
    There,
    Both,
    /// Neither is, and the controllers are on their way for too long.
    Link,
    /// Something else, such as a link or a computer that stood still now and
    /// then.
    Unknown,
}

/// What is known of the other player.
#[derive(Clone, Copy, Default)]
pub(super) struct Other {
    /// How busy its computer is, in percent.
    pub(super) load: Option<u8>,
    pub(super) round_trip: Option<Duration>,
    /// How many requests late both players' controllers apply.
    pub(super) delay: u32,
}

/// The time that has run since the last verdict.
pub(super) struct Tempo {
    begun: Instant,
    /// The game has just started, which takes time of its own. No verdict is
    /// about that.
    starts: bool,
    requests: u32,
    /// How much time passed in the game.
    game: Duration,
    /// How long the game was to rest, so as not to run too fast.
    rest: Duration,
    /// How long it waited for the other player's controllers.
    waited: Duration,
}

impl Tempo {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            begun: now,
            starts: false,
            requests: 0,
            game: Duration::ZERO,
            rest: Duration::ZERO,
            waited: Duration::ZERO,
        }
    }

    pub(super) fn starting(now: Instant) -> Self {
        Self {
            starts: true,
            ..Self::new(now)
        }
    }

    pub(super) fn wait(&mut self, waited: Duration) {
        self.waited += waited;
    }

    /// Count a request that ran and the rest after it. After enough of them,
    /// give how busy this computer was in percent, and what `judge` says, and
    /// begin again. All time that was neither rest nor waiting counts as
    /// work, also when the computer was too busy to end a rest in time.
    pub(super) fn step(
        &mut self,
        game: Duration,
        rest: Duration,
        other: impl FnOnce() -> Other,
        now: Instant,
    ) -> Option<(u8, Option<Slow>)> {
        self.requests += 1;
        self.game += game;
        let ran = now - self.begun;
        if ran < WINDOW {
            self.rest += rest;
            return None;
        }
        let work = ran.saturating_sub(self.rest + self.waited);
        let load = percent(work, self.game).clamp(1, u8::MAX.into()) as u8;
        let slow = self.judge(ran, work, load, other());
        let starts = self.starts;
        *self = Self::new(now);
        self.rest = rest;
        (!starts).then_some((load, slow))
    }

    fn judge(&self, ran: Duration, work: Duration, load: u8, other: Other) -> Option<Slow> {
        let speed = percent(self.game, ran);
        if speed >= SLOW {
            return None;
        }
        // A request waits for the controllers from `delay` requests before,
        // which were sent before that one ran. So this is how long `delay`
        // + 1 requests take at least, against how long they should take,
        // with some room for an average.
        let link = other.round_trip.is_some_and(|way| {
            let least = way / 2 + work / self.requests;
            least * 5 >= self.game / self.requests * (other.delay + 1) * 4
        });
        // Most of the time that is missing went there.
        let waited = self.waited * 2 >= ran - self.game;
        let cause = match (load >= FULL, other.load.map(|load| load >= FULL)) {
            (true, Some(true)) => SlowCause::Both,
            (true, _) => SlowCause::Here,
            (false, Some(true)) => SlowCause::There,
            (false, Some(false)) if link && waited => SlowCause::Link,
            (false, _) => SlowCause::Unknown,
        };
        Some(Slow {
            percent: speed as u8,
            cause,
        })
    }
}

fn percent(part: Duration, whole: Duration) -> u32 {
    (part.as_secs_f64() * 100. / whole.as_secs_f64()) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 100 requests of 16 ms that took 20 ms each.
    fn verdicts(rest: u64, waited: u64, other: Other) -> [(u8, SlowCause); 2] {
        let ms = Duration::from_millis;
        let begun = Instant::now();
        let mut tempo = Tempo::new(begun);
        let mut rounds = 0..2;
        [(); 2].map(|()| {
            let round = rounds.next().unwrap();
            for request in 1..=100 {
                let now = begun + ms(20) * (round * 100 + request);
                tempo.wait(ms(waited));
                let told = tempo.step(ms(16), ms(rest), || other, now);
                assert_eq!(told.is_some(), request == 100);
                if let Some((load, slow)) = told {
                    let slow = slow.unwrap();
                    assert_eq!(slow.percent, 80);
                    return (load, slow.cause);
                }
            }
            unreachable!()
        })
    }

    #[test]
    fn a_slow_game_has_the_cause_that_explains_it() {
        let verdict = |rest, waited, load, way| {
            let other = Other {
                load,
                round_trip: Some(Duration::from_millis(way)),
                delay: 2,
            };
            // The first round has no rest from before.
            verdicts(rest, waited, other)[1]
        };
        assert_eq!(verdict(0, 0, Some(40), 1), (125, SlowCause::Here));
        assert_eq!(verdict(0, 0, None, 1), (125, SlowCause::Here));
        assert_eq!(verdict(0, 0, Some(125), 1), (125, SlowCause::Both));
        assert_eq!(verdict(0, 12, Some(125), 1), (50, SlowCause::There));
        assert_eq!(verdict(0, 12, Some(40), 100), (50, SlowCause::Link));
        // Such a link is fast enough, and the other one has not said.
        assert_eq!(verdict(0, 12, Some(40), 40), (50, SlowCause::Unknown));
        assert_eq!(verdict(0, 12, None, 100), (50, SlowCause::Unknown));
        // The game did not wait.
        assert_eq!(verdict(12, 0, Some(40), 100), (50, SlowCause::Unknown));
    }

    #[test]
    fn a_game_that_keeps_its_speed_is_not_slow() {
        let ms = Duration::from_millis;
        let begun = Instant::now();
        let mut tempo = Tempo::new(begun);
        for request in 1..=200 {
            let other = || Other {
                load: Some(100),
                ..Other::default()
            };
            let told = tempo.step(ms(16), ms(6), other, begun + ms(16) * request);
            let expected = (request == 125).then_some((62, None));
            assert_eq!(told, expected, "{request}");
        }
        // The first two seconds of a game do not count.
        let mut tempo = Tempo::starting(begun);
        for request in 1..=100 {
            let told = tempo.step(ms(16), ms(0), Other::default, begun + ms(40) * request);
            assert_eq!(told.is_some(), request == 100, "{request}");
        }
    }
}
