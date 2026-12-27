// SPDX-License-Identifier: GPL-3.0-or-later

//! When a game moves between the ordinary machine and the runtime by itself.
//! Only graphics tasks decide, so the same input makes the same moves.

/// Fields after a move back until a steady game may move to the runtime again.
/// The first move has no such wait.
const AGAIN: u64 = 60;
/// It moves once it has had this many graphics tasks in this many fields.
const STEADY_FIELDS: usize = 60;
const STEADY_TASKS: u64 = 10;
/// After a pause it moves again at this many, if it had drawn on the runtime for
/// `SETTLED` fields and the runtime is not doubted. A new scene is heavy, so it
/// should not start on the slower machine.
const RESUMED_TASKS: u64 = 2;
/// It moves back after this many fields there without one. The ordinary
/// machine is too slow for some pauses between scenes, so this is longer than
/// nearly all of them.
const STALL: u64 = 300;
/// If it then draws again within this many fields, the runtime may have been
/// at fault. A pause that ends just then looks the same, so one is only a
/// doubt, and two if the game had not drawn for this long there. Each `CLEARED`
/// fields of one stay on the runtime take a doubt away, so pauses that are
/// further apart never add up.
const CURED: u64 = 120;
const SETTLED: u64 = 300;
const CLEARED: u64 = 1800;
/// From this many doubts on, the next try waits this long, twice as long each
/// time up to the longest wait. The wait starts over once a doubt is gone.
const DOUBTS: u64 = 2;
const DISTRUST: u64 = 600;
const LONGEST: u64 = 9600;

#[derive(Clone)]
pub struct Auto {
    ordinary: bool,
    /// The field of the last move, and how many fields must pass before the
    /// next one to the runtime.
    moved: u64,
    wait: u64,
    distrust: u64,
    doubts: u64,
    /// The last field with a graphics task before it, and how long the game
    /// drew on the runtime when it was last there.
    drew: u64,
    stayed: u64,
    /// Graphics tasks before the last move back.
    before: u64,
    /// Whether the last move back has been judged.
    judged: bool,
    /// Graphics tasks by the end of each recent field, the latest last.
    tasks: [u64; STEADY_FIELDS],
}

impl Default for Auto {
    fn default() -> Self {
        Self {
            ordinary: true,
            moved: 0,
            wait: 0,
            distrust: DISTRUST,
            doubts: 0,
            drew: 0,
            stayed: 0,
            before: 0,
            judged: false,
            tasks: [0; STEADY_FIELDS],
        }
    }
}

impl Auto {
    /// Whether the ordinary machine runs `field`, given how many graphics
    /// tasks there were before it. Call it once before each field.
    pub fn ordinary(&mut self, field: u64, tasks: u64) -> bool {
        let [oldest, .., latest] = self.tasks;
        if tasks != latest {
            self.drew = field;
            let since = field - self.moved;
            if self.ordinary && self.moved != 0 && since <= CURED && !self.judged {
                self.judged = true;
                let doubts = if self.stayed < SETTLED { 2 } else { 1 };
                self.doubts = (self.doubts + doubts).min(DOUBTS);
                if self.doubts == DOUBTS {
                    self.wait = self.distrust;
                    self.distrust = (self.distrust * 2).min(LONGEST);
                }
            }
        }
        self.tasks.rotate_left(1);
        self.tasks[STEADY_FIELDS - 1] = tasks;
        let moves = if self.ordinary {
            let steady = field >= self.moved + self.wait && tasks - oldest >= STEADY_TASKS;
            let trusted = self.stayed >= SETTLED && self.doubts < DOUBTS;
            steady || trusted && tasks - self.before >= RESUMED_TASKS
        } else {
            field >= self.drew + STALL
        };
        if moves {
            self.ordinary = !self.ordinary;
            if self.ordinary {
                self.stayed = self.drew - self.moved;
                let cleared = self.stayed / CLEARED;
                if cleared != 0 {
                    self.doubts = self.doubts.saturating_sub(cleared);
                    self.distrust = DISTRUST;
                }
                self.before = tasks;
                self.judged = false;
            }
            self.moved = field;
            self.drew = field;
            self.wait = AGAIN;
        }
        self.ordinary
    }
}

/// Chooses the machine for each field of one session, as
/// `PINCH64_HYBRID_SWITCH` asks. A copy taken with a save state goes back
/// with it, so the same moves follow again.
#[derive(Clone)]
pub struct Mover {
    /// `None` moves at the listed fields.
    auto: Option<Auto>,
    field: u64,
    /// Graphics tasks of this session, and of the process when last counted.
    tasks: u64,
    counted: u64,
}

impl Mover {
    pub fn from_environment() -> Option<Self> {
        std::env::var_os("PINCH64_HYBRID_SWITCH")?;
        Some(Self::new(
            crate::moves_by_itself().then(Auto::default),
            crate::graphics_tasks(),
        ))
    }

    fn new(auto: Option<Auto>, counted: u64) -> Self {
        Self {
            auto,
            field: 0,
            tasks: 0,
            counted,
        }
    }

    /// Whether the ordinary machine runs the next field.
    pub fn next_field(&mut self) -> bool {
        self.after(crate::graphics_tasks())
    }

    fn after(&mut self, now: u64) -> bool {
        self.count(now);
        let field = self.field;
        self.field += 1;
        match &mut self.auto {
            Some(auto) => auto.ordinary(field, self.tasks),
            None => crate::held_at(field).unwrap_or(false),
        }
    }

    fn count(&mut self, now: u64) {
        self.tasks += now - self.counted;
        self.counted = now;
    }

    /// This point, between two fields, to come back to.
    pub fn point(&self) -> Self {
        let mut point = self.clone();
        point.count(crate::graphics_tasks());
        point
    }

    /// Go on from an earlier point.
    pub fn go_back(&mut self, point: &Self) {
        *self = point.clone();
        self.counted = crate::graphics_tasks();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fields at which a game moves that has a graphics task before each
    /// of the fields that `draws` accepts, given which machine runs it.
    fn moves(fields: u64, draws: impl Fn(u64, bool) -> bool) -> Vec<u64> {
        let (mut auto, mut tasks, mut ordinary) = (Auto::default(), 0, true);
        let mut moves = Vec::new();
        for field in 0..fields {
            tasks += u64::from(draws(field, ordinary));
            if auto.ordinary(field, tasks) != ordinary {
                ordinary = !ordinary;
                moves.push(field);
            }
        }
        moves
    }

    #[test]
    fn a_game_that_draws_moves_once() {
        assert_eq!(moves(10_000, |field, _| field % 3 == 0), [27]);
        assert_eq!(moves(10_000, |_, _| false), []);
    }

    #[test]
    fn a_pause_costs_little_time_on_the_runtime() {
        // Nothing from field 1,000 to 1,290, on either machine.
        let pause = |field, _| !(1000..1290).contains(&field);
        assert_eq!(moves(10_000, pause), [9]);
        // A longer one changes machines twice, and does not count as a fault.
        let pause = |field, _| !(1000..1600).contains(&field);
        assert_eq!(moves(10_000, pause), [9, 1299, 1601]);
        // One that ends at once looks like a fault, and one is forgiven.
        let pause = |field, _| !(1000..1302).contains(&field);
        assert_eq!(moves(10_000, pause), [9, 1299, 1303]);
        // A pause counts if it ends within 120 fields of the move back. Two
        // that do hold the game there.
        let two = |len| {
            move |field, _| {
                ![1000, 2200]
                    .iter()
                    .any(|&at| (at..at + len).contains(&field))
            }
        };
        assert_eq!(moves(10_000, two(419)), [9, 1299, 1420, 2499, 3099]);
        assert_eq!(moves(10_000, two(420)), [9, 1299, 1421, 2499, 2621]);
    }

    /// Pauses of 302 fields, one from each of `starts`.
    fn pauses(starts: &[u64]) -> impl Fn(u64, bool) -> bool {
        move |field, _| !starts.iter().any(|&at| (at..at + 302).contains(&field))
    }

    #[test]
    fn a_game_that_seldom_draws_does_not_change_machines_without_end() {
        let seldom = |every| {
            move |field, _| {
                if field < 1000 {
                    true
                } else {
                    field % every == 0
                }
            }
        };
        assert_eq!(moves(20_000, seldom(200)), [9]);
        // One quick return after a long stay, and none after an empty one.
        assert_eq!(moves(20_000, seldom(350)), [9, 1350, 1750, 2050]);
    }

    #[test]
    fn a_game_that_recovers_late_in_the_window_is_not_sent_back_at_once() {
        // The runtime stops it, and it draws again 110 fields after each move
        // back. Later than 120 it would be sent back without end.
        let (mut auto, mut tasks, mut ordinary, mut there) = (Auto::default(), 0, true, 0);
        for field in 0..20_000 {
            tasks += u64::from(ordinary && (field < 10 || there >= 110));
            let was = std::mem::replace(&mut ordinary, auto.ordinary(field, tasks));
            there = if ordinary == was { there + 1 } else { 0 };
        }
        assert!(tasks > 2000, "{tasks} tasks");
    }

    #[test]
    fn many_pauses_close_together_look_like_a_fault() {
        let expected = [9, 1299, 1303, 3299, 3899];
        assert_eq!(moves(10_000, pauses(&[1000, 3000])), expected);
    }

    /// The price of starting early: one pause of just this length while a game
    /// boots.
    #[test]
    fn one_pause_in_the_first_seconds_looks_like_a_fault_too() {
        assert_eq!(moves(5000, pauses(&[100])), [9, 399, 999]);
    }

    #[test]
    fn pauses_far_apart_never_do() {
        let starts: Vec<u64> = (1..20).map(|n| n * 3000).collect();
        let moves = moves(60_000, pauses(&starts));
        assert_eq!(moves.len(), 1 + 2 * starts.len());
        assert!(moves[1..].chunks(2).all(|pair| pair[1] - pair[0] == 4));
    }

    #[test]
    fn a_long_stay_ends_the_growing_waits() {
        // Four pauses close together, then one every 3,000 fields.
        let mut starts = vec![1000, 3000, 5000, 8000];
        starts.extend((1..17).map(|n| 14_000 + n * 3000));
        let moves = moves(65_000, pauses(&starts));
        let stays = moves[1..].chunks(2).map(|pair| pair[1] - pair[0]);
        let stays: Vec<u64> = stays.collect();
        assert_eq!(stays[..5], [4, 600, 1200, 2400, 4]);
        assert!(stays[4..].iter().all(|&stay| stay == 4), "{stays:?}");
    }

    /// The price of the test above: a game that the runtime does stop, but
    /// only after a long time, stops for 300 fields each time.
    #[test]
    fn a_game_that_stops_late_is_always_tried_again() {
        let (mut auto, mut tasks, mut ordinary, mut there) = (Auto::default(), 0, true, 0);
        let mut back = 0;
        for field in 0..60_000 {
            tasks += u64::from(ordinary || there < 1900);
            there = if ordinary { 0 } else { there + 1 };
            let was = std::mem::replace(&mut ordinary, auto.ordinary(field, tasks));
            back += u64::from(ordinary && !was);
        }
        assert!(back > 20, "{back} moves back");
    }

    #[test]
    fn a_save_state_brings_the_moves_back() {
        // The process has drawn before, and each field draws once but for a
        // pause.
        let task = |field: u64| u64::from(!(700..1100).contains(&field));
        let run = |mover: &mut Mover, now: &mut u64, fields: std::ops::Range<u64>| {
            let ran = fields.map(|field| {
                let ordinary = mover.after(*now);
                *now += task(field);
                ordinary
            });
            ran.collect::<Vec<_>>()
        };
        let (mut mover, mut now) = (Mover::new(Some(Auto::default()), 5000), 5000);
        // Before the move back at field 1,000, and between it and the return.
        for (from, to) in [(0, 750), (750, 1050)] {
            run(&mut mover, &mut now, from..to);
            mover.count(now);
            let point = mover.clone();
            let first = run(&mut mover, &mut now, to..1500);
            assert!(first.contains(&true) && first.contains(&false));
            mover = point.clone();
            mover.counted = now;
            assert_eq!(run(&mut mover, &mut now, to..1500), first);
            mover = point;
            mover.counted = now;
        }
    }

    #[test]
    fn a_game_that_stops_only_on_the_runtime_is_tried_less_and_less() {
        let stops = |_, ordinary| ordinary;
        let waits = [9, 600, 1200, 2400, 4800, 9600, 9600];
        let mut back = 0;
        let expected = waits.map(|wait| {
            let there = back + wait;
            back = there + 300;
            [there, back]
        });
        assert_eq!(moves(back + 1, stops), expected.as_flattened());
    }
}
