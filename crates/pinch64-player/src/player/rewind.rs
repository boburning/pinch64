// SPDX-License-Identifier: GPL-3.0-or-later

//! Going back through the last seconds of play while a control is held. The
//! game keeps a state of itself in memory every second, as Quick save would,
//! and enters them from the newest back by the same rules: never back past
//! progress that the game has saved since.

use super::*;
use pinch64_host::GUEST_TICKS_PER_SECOND;
use std::collections::VecDeque;

/// Guest time between two points.
const SPACING: u64 = GUEST_TICKS_PER_SECOND;
/// How many points are kept. With the Expansion Pak each takes about 12 MB,
/// for RDRAM and its hidden bits.
const POINTS: usize = 30;
/// A point this close behind the game is where it is now.
const HERE: u64 = SPACING / 4;
/// Host time from one point to the one before it while going back.
const PERIOD: Duration = Duration::from_millis(150);
/// How often a held control is looked at between points.
const POLL: Duration = Duration::from_millis(10);

/// Play that goes back. See [`Player::set_rewind`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rewinding {
    /// Whole seconds from where the control was pressed.
    pub seconds: u32,
    pub stopped: Option<RewindStop>,
}

impl Rewinding {
    pub(super) const OFF: Self = Self {
        seconds: 0,
        stopped: Some(RewindStop::Off),
    };
}

/// Why play goes no further back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RewindStop {
    /// The profile's setting is off.
    Off,
    /// This is the oldest point.
    Oldest,
    /// The game or its accessories have saved since the points before.
    Progress,
    /// A point could not be entered.
    Failed,
}

struct Point {
    ticks: u64,
    state: State,
}

struct Run {
    view: Rewinding,
    /// Guest time where it began.
    from: u64,
    next: Instant,
}

#[derive(Default)]
pub(super) struct Rewind {
    points: VecDeque<Point>,
    run: Option<Run>,
}

impl Rewind {
    /// Forget the points, after the game went somewhere else.
    pub fn clear(&mut self) {
        self.points.clear();
    }

    pub fn running(&self) -> bool {
        self.run.is_some()
    }

    /// Let the next step back come now.
    #[cfg(test)]
    pub fn hurry(&mut self) {
        if let Some(run) = &mut self.run {
            run.next = Instant::now();
        }
    }

    #[cfg(test)]
    pub fn newest(&self) -> Option<u64> {
        self.points.back().map(|point| point.ticks)
    }

    fn due(&self, ticks: u64) -> bool {
        self.points
            .back()
            .is_none_or(|point| ticks >= point.ticks + SPACING)
    }

    fn keep(&mut self, ticks: u64, state: State) {
        if self.points.len() == POINTS {
            self.points.pop_front();
        }
        self.points.push_back(Point { ticks, state });
    }

    /// The newest point behind the game. It stays the newest, so that a
    /// moment of play from there comes back to it.
    fn before(&mut self, ticks: u64) -> Option<&State> {
        while self
            .points
            .back()
            .is_some_and(|point| point.ticks + HERE > ticks)
        {
            if self.points.len() == 1 {
                return None;
            }
            self.points.pop_back();
        }
        self.points.back().map(|point| &point.state)
    }
}

impl Active {
    /// Keep this point of play if the last one is a second old.
    pub(super) fn keep_point(&mut self, ticks: u64) {
        if self.rewind.due(ticks)
            && let Some(state) = self.point()
        {
            self.rewind.keep(ticks, state);
        }
    }

    /// Go back by one point if that is due, and run the one request that
    /// shows it, without sound or rumble.
    pub(super) fn step_back(&mut self, exchange: &Exchange, wake: &Wake) -> Instant {
        let start = Instant::now();
        let ticks = self.session.machine().observe_cpu().time.ticks();
        // Its waits say nothing about the pace of play.
        self.unpaced_deadline = true;
        if !self.rewind.running() {
            self.set_fast(false, exchange, start, ticks);
            self.set_slow(false, exchange);
            self.mixer.clear(&exchange.audio);
            exchange.observation().rumble_motors.fill(false);
            self.rewind.run = Some(Run {
                view: Rewinding::default(),
                from: ticks,
                next: start,
            });
        }
        let run = self.rewind.run.as_mut().expect("play goes back");
        if run.view.stopped.is_some() || start < run.next {
            return start + POLL;
        }
        run.next = start + PERIOD;
        let mut view = run.view;
        let from = run.from;
        let entered = self.enter_point_before(ticks);
        let now = self.session.machine().observe_cpu().time.ticks();
        view.stopped = entered.err();
        view.seconds = (from.saturating_sub(now) / GUEST_TICKS_PER_SECOND) as u32;
        let mut output = exchange.observation();
        output.voice.cancel();
        output.rewind = Some(view);
        if view.stopped.is_none() {
            // The preview step must not consume motion from the future.
            *exchange.mouse.lock().unwrap() = Default::default();
            output.voice = Default::default();
            output.pictures.rewind();
        }
        if self.session.halted().is_some() {
            // The renderer is lost with the point. The pause menu recovers it.
            output.vulkan = VulkanDevice::attached(&self.session);
            output.inspect_progress(&self.session, None);
            output.finish_state_action(StateResult::RecoverRenderer, true);
            self.end_rewind(&mut output);
            drop(output);
            wake();
            return start;
        }
        drop(output);
        self.rewind.run.as_mut().expect("play goes back").view = view;
        if view.stopped.is_none() {
            self.step(exchange, wake, false);
            self.unpaced_deadline = true;
            if self.session.halted().is_some() {
                self.end_rewind(&mut exchange.observation());
            }
        }
        wake();
        Instant::now() + POLL
    }

    fn enter_point_before(&mut self, ticks: u64) -> Result<(), RewindStop> {
        // Its own copy of the points, so that the game can change.
        let mut rewind = std::mem::take(&mut self.rewind);
        let entered = match rewind.before(ticks) {
            None => Err(RewindStop::Oldest),
            Some(_) if self.save_blocked => Err(RewindStop::Progress),
            Some(state) if self.refusal(state).is_some() => Err(RewindStop::Progress),
            Some(state) => self.go_to(state).map_err(|_| RewindStop::Failed),
        };
        if matches!(entered, Err(RewindStop::Progress | RewindStop::Failed)) {
            // Those before it are no better.
            rewind.clear();
        }
        self.rewind = rewind;
        entered
    }

    /// Play on from here, on a fresh schedule.
    pub(super) fn end_rewind(&mut self, output: &mut Output) {
        if self.rewind.run.take().is_some() {
            self.pacer = Pacer::new(60.0);
            self.repaying = false;
            output.reset_worker_run();
        }
        output.rewind = None;
    }
}
