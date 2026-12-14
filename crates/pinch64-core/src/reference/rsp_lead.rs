// SPDX-License-Identifier: GPL-3.0-or-later

//! Clocking a local RSP ahead of the CPU.
//!
//! When the RSP's due tick is local (no SP DMA, not halted or stepped, its
//! next issue neither COP0 nor BREAK, and no XBUS command fetch from DMEM),
//! a reference request clocks it and following local ticks at once with
//! [`Rsp::run_local_clocks`], then lets the CPU catch up. Until the first
//! external RSP operation, those ticks change only SP local memory and RSP
//! state, so nothing else in the machine depends on them.
//!
//! The CPU can observe or change that state only through SP memory, the SP
//! registers, DPC register writes (an XBUS fetch reads DMEM), or the end of
//! the request. Before each, the RSP returns to its state at the lead's start
//! and replays exactly to the CPU's time, so every observation matches
//! clocking one tick at a time. Paths that pass several CPU ticks at once
//! (stall skips, active idle windows) must not clock ticks a lead covers.
//!
//! A longer lead can run on a worker thread ([`super::rsp_worker`]). The
//! machine's RSP then stays the lead's origin, and before an observation the
//! CPU stops the worker at its own tick; only a worker that had already
//! passed that tick needs the replay.
//!
//! The lead's length, back-off and thread are host scheduling state. They
//! change how much work is replayed and where, never a guest result.

use super::rsp_worker::{Finished, RspWorker, Wait};
use crate::{GuestTime, PhysicalAddress, machine::Machine, rsp::Rsp};

/// The longest lead, in CPU ticks.
const MAX_TICKS: u64 = 1536;
/// The longest lead on the worker, where the CPU usually replays nothing
/// and the per-lead copy of the RSP is the cost to amortize.
const WORKER_MAX_TICKS: u64 = 6144;
/// A shorter lead, or one expected to end sooner, stays on the CPU's
/// thread: the copy and handoff would cost more than the overlap saves.
const WORKER_MIN_TICKS: u64 = 256;
/// After the CPU takes back a stalled lead, leads stay off the worker for
/// this many ticks, doubling while it keeps stalling.
const WORKER_BACKOFF_TICKS: [u64; 2] = [1 << 20, 1 << 26];
/// A stall this soon after the back-off ends counts as recurring.
const RECUR_TICKS: u64 = 16 * WORKER_MAX_TICKS;
/// The shortest lead after the CPU observed a previous one.
const MIN_TICKS: u64 = 24;
/// A lead shorter than this waits as long again before the next attempt,
/// so frequent COP0 issues do not copy the RSP for a few ticks each.
const SHORT_TICKS: u64 = 16;
/// A CPU observation this soon after a lead started backs leads off, from
/// the first to the last of these ticks, doubling while the CPU keeps
/// polling. Lockstep costs no more than before leads existed.
const POLL_TICKS: u64 = 48;
const BACKOFF_TICKS: [u64; 2] = [64, 4096];

#[derive(Default)]
pub(crate) struct RspLead {
    allowed: bool,
    /// The request's event: a lead ends no later, so it needs no replay.
    limit: u64,
    /// The last CPU tick the RSP has clocked, while leading.
    through: Option<u64>,
    /// The RSP before the lead's first tick, at `origin_time`.
    origin: Option<Box<Rsp>>,
    origin_time: u64,
    /// The last tick a lead on the worker would clock unless stopped.
    end: u64,
    /// The next lead's length, adapted to how far the CPU lets leads run.
    window: u64,
    /// Whether the CPU or the request's end interrupted the last lead.
    observed: bool,
    /// No lead starts before this tick.
    retry_at: u64,
    /// The current back-off after polling observations, or zero.
    backoff: u64,
    /// Host policy: clock leads on a worker thread.
    use_worker: bool,
    /// The worker, once a lead needed it. While it holds a posted lead,
    /// `origin` is empty, the machine's RSP is still the origin and
    /// `through` is the worker's last published progress.
    worker: Option<Box<RspWorker>>,
    /// The length of the last lead that ended at a non-local issue, or
    /// `u64::MAX` when it ran to its end or, on the worker, was stopped for
    /// an observation. A lead on the CPU's thread cannot tell an early end
    /// from an observation after it and keeps its length.
    run_length: u64,
    /// No lead goes to the worker before this tick.
    worker_retry_at: u64,
    /// The current back-off after stalled worker leads, or zero.
    worker_backoff: u64,
    #[cfg(test)]
    pub(super) posts: u64,
    #[cfg(test)]
    pub(super) take_backs: u64,
    /// Tests: spawn a worker that stalls before every chunk.
    #[cfg(test)]
    pub(super) slow_worker: bool,
}

impl RspLead {
    pub(crate) fn open(&mut self, allowed: bool, event_at: Option<GuestTime>) {
        debug_assert!(self.through.is_none());
        self.allowed = allowed;
        self.limit = event_at.map_or(u64::MAX, GuestTime::ticks);
        if self.window == 0 {
            self.window = self.max_ticks();
            self.run_length = u64::MAX;
        }
        self.retry_at = 0;
    }

    pub(crate) fn close(&mut self) {
        debug_assert!(self.through.is_none());
        self.allowed = false;
    }

    pub(crate) fn set_worker(&mut self, enabled: bool) {
        debug_assert!(self.through.is_none());
        self.use_worker = enabled;
        if !enabled {
            self.worker = None;
        }
        self.window = self.window.min(self.max_ticks());
    }

    fn max_ticks(&self) -> u64 {
        if self.use_worker {
            WORKER_MAX_TICKS
        } else {
            MAX_TICKS
        }
    }

    /// Whether the RSP has clocked the tick at `time`, as far as is known
    /// without waiting for the worker: see [`Machine::start_rsp_lead`].
    #[inline]
    pub(crate) fn covers(&self, time: GuestTime) -> bool {
        self.through.is_some_and(|through| time.ticks() <= through)
    }

    #[inline]
    pub(crate) fn posted(&self) -> bool {
        self.worker.as_ref().is_some_and(|worker| worker.posted())
    }

    pub(crate) fn through(&self) -> u64 {
        self.through.expect("a leading RSP")
    }
}

impl Machine {
    /// Host policy: whether the reference engine may clock RSP leads on a
    /// second host thread while the CPU runs. Guest results are the same
    /// either way; only host time changes. Off by default.
    pub fn set_rsp_worker(&mut self, enabled: bool) {
        self.rsp_lead.set_worker(enabled);
    }

    /// Whether the RSP has clocked a tick after `time`. A lead on the worker
    /// answers once the worker clocked that tick or ended before it.
    #[inline]
    pub(super) fn rsp_lead_ahead_of(&mut self, time: GuestTime) -> bool {
        self.rsp_lead.through.is_some() && self.leading_rsp_ahead_of(time.ticks())
    }

    #[inline(never)]
    fn leading_rsp_ahead_of(&mut self, tick: u64) -> bool {
        self.rsp_lead.covers(GuestTime::from_ticks(tick + 1))
            || self.rsp_lead.posted() && self.wait_for_rsp_lead(tick + 1)
    }

    #[cold]
    #[inline(never)]
    fn wait_for_rsp_lead(&mut self, tick: u64) -> bool {
        let lead = &mut self.rsp_lead;
        let origin = lead.origin_time;
        let worker = lead.worker.as_ref().expect("a posted lead");
        let mut wait = Wait::default();
        loop {
            // Read completion first: progress is final once it is done.
            let done = worker.done();
            let through = origin + worker.progress();
            lead.through = Some(through);
            if tick <= through {
                return true;
            }
            if done {
                self.collect_rsp_lead();
                return false;
            }
            if worker.stalled(&mut wait) {
                let window = lead.end - origin;
                self.take_back_rsp_lead(window);
                return self.rsp_lead.covers(GuestTime::from_ticks(tick));
            }
        }
    }

    /// Clock a stalled worker's lead here instead, up to `limit` ticks after
    /// its origin, and keep later leads off the worker for a while. The
    /// machine's RSP is still the origin.
    #[cold]
    #[inline(never)]
    fn take_back_rsp_lead(&mut self, limit: u64) {
        let lead = &mut self.rsp_lead;
        lead.worker.as_mut().expect("a posted lead").abandon();
        #[cfg(test)]
        {
            lead.take_backs += 1;
        }
        let origin_time = lead.origin_time;
        // A stall within the first few leads after a back-off grows it;
        // an occasional one (a host hiccup) starts it over.
        let recurring = lead.worker_backoff != 0
            && origin_time < lead.worker_retry_at.saturating_add(RECUR_TICKS);
        lead.worker_backoff = if recurring {
            (2 * lead.worker_backoff).min(WORKER_BACKOFF_TICKS[1])
        } else {
            WORKER_BACKOFF_TICKS[0]
        };
        lead.worker_retry_at = origin_time + limit + lead.worker_backoff;
        let rsp = self.rsp.as_mut().expect("a leading RSP");
        // The posted copy was the origin's box.
        debug_assert!(lead.origin.is_none());
        let origin = Box::new(rsp.clone());
        // The worker clocked the ticks the CPU passed, so a fault can only
        // come later; the ordinary path takes it.
        let (mut ticks, exit) = rsp.run_local_clocks(GuestTime::from_ticks(origin_time), limit);
        if exit.is_some() {
            ticks -= 1;
            rsp.clone_from(&origin);
            let (clocked, exit) = rsp.run_local_clocks(GuestTime::from_ticks(origin_time), ticks);
            assert!(
                clocked == ticks && exit.is_none(),
                "a replayed lead stops before its fault"
            );
        }
        lead.run_length = if ticks < limit { ticks } else { u64::MAX };
        lead.through = Some(origin_time + ticks);
        lead.origin = Some(origin);
    }

    /// Take a finished lead back from the worker. Afterwards it is an
    /// ordinary lead: the machine's RSP clocked through `through` and
    /// `origin` holds its state before.
    #[inline(never)]
    fn collect_rsp_lead(&mut self) {
        let lead = &mut self.rsp_lead;
        let Finished {
            rsp: mut other,
            ticks,
            fault,
        } = lead.worker.as_mut().expect("a posted lead").finish();
        let origin_time = lead.origin_time;
        lead.through = Some(origin_time + ticks);
        // An early end at a non-local issue predicts the next one, like the
        // CPU-thread path. A stop for an observation is undone in
        // `catch_up_rsp_lead`, whose polling back-off also replaces this
        // throttle (a stop this short is a poll) or whose request ends.
        let short = !fault && origin_time + ticks < lead.end;
        lead.run_length = if short { ticks } else { u64::MAX };
        if short && ticks < SHORT_TICKS {
            lead.retry_at = origin_time + 1 + ticks + SHORT_TICKS;
        }
        let rsp = self.rsp.as_mut().expect("a leading RSP");
        if fault {
            // Clock the ticks before the fault again here; the ordinary
            // path takes the faulting tick.
            (*other).clone_from(rsp);
            let (clocked, exit) = rsp.run_local_clocks(GuestTime::from_ticks(origin_time), ticks);
            assert!(
                clocked == ticks && exit.is_none(),
                "a replayed lead stops where the worker faulted"
            );
        } else {
            std::mem::swap(rsp, &mut *other);
        }
        lead.origin = Some(other);
    }

    #[cfg(test)]
    pub(super) fn rsp_lead_has_led(&self) -> bool {
        self.rsp_lead.origin.is_some() || self.rsp_lead.posted()
    }
}

impl Machine {
    /// Clock the RSP tick due at the current time and up to the lead's
    /// window of following local ticks. Returns false, with no change, when
    /// the RSP cannot lead from here.
    #[inline(never)]
    pub(super) fn start_rsp_lead(&mut self) -> bool {
        let now = self.cpu.time.ticks();
        // A lead on the worker may cover this tick; the hot path checks
        // only what is already known.
        if self.rsp_lead.posted() && self.wait_for_rsp_lead(now) {
            return true;
        }
        let lead = &mut self.rsp_lead;
        // DPC writes catch up before an XBUS fetch reads DMEM, so refusing
        // under XBUS is a second guard, not a requirement.
        if !lead.allowed
            || now < lead.retry_at
            || self.dp.as_ref().is_some_and(crate::dp::Dpc::xbus)
        {
            return false;
        }
        let Some(rsp) = self.rsp.as_mut().filter(|rsp| rsp.next_issue_local()) else {
            return false;
        };
        // A lead that ended unobserved lets the next one grow.
        if !lead.observed {
            lead.window = (2 * lead.window).min(lead.max_ticks());
            lead.backoff = 0;
        }
        lead.observed = false;
        debug_assert!(now != 0, "the first RSP tick follows a CPU tick");
        // The due tick is the first of the lead.
        let origin_time = now - 1;
        let mut window = lead.window.min(lead.limit.saturating_sub(origin_time));
        match &mut lead.origin {
            Some(origin) => (**origin).clone_from(rsp),
            None => lead.origin = Some(Box::new(rsp.clone())),
        }
        let mut to_worker = lead.use_worker
            && window >= WORKER_MIN_TICKS
            && lead.run_length >= WORKER_MIN_TICKS / 2
            // A restore to an earlier time ends the back-off.
            && (now >= lead.worker_retry_at
                || lead.worker_retry_at - now > WORKER_BACKOFF_TICKS[1] + WORKER_MAX_TICKS);
        if to_worker && lead.worker.is_none() {
            lead.worker = RspWorker::spawn(
                #[cfg(test)]
                lead.slow_worker,
            )
            .map(Box::new);
            lead.use_worker = lead.worker.is_some();
        }
        to_worker &= lead.worker.as_mut().is_some_and(|worker| worker.reclaim());
        if !to_worker {
            window = window.min(MAX_TICKS);
        }
        if let Some(worker) = lead.worker.as_mut().filter(|_| to_worker) {
            // Clock the due tick here, so a fault in it stays on the
            // ordinary path, then let the worker continue from it.
            let mut copy = lead.origin.take().expect("saved above");
            let (ticks, exit) = copy.run_local_clocks(GuestTime::from_ticks(origin_time), 1);
            if exit.is_some() || ticks == 0 {
                lead.origin = Some(copy);
                lead.retry_at = now + SHORT_TICKS;
                return false;
            }
            worker.post(copy, origin_time, ticks, window);
            #[cfg(test)]
            {
                lead.posts += 1;
            }
            lead.end = origin_time + window;
            lead.origin_time = origin_time;
            lead.through = Some(origin_time + ticks);
            return true;
        }
        let (ticks, exit) = rsp.run_local_clocks(GuestTime::from_ticks(origin_time), window);
        if exit.is_some() || ticks == 0 {
            // Leave a local fault and its retry to the ordinary tick.
            rsp.clone_from(lead.origin.as_ref().expect("saved above"));
            lead.retry_at = now + SHORT_TICKS;
            return false;
        }
        if ticks < SHORT_TICKS {
            lead.retry_at = now + ticks + SHORT_TICKS;
        }
        lead.run_length = if ticks < window { ticks } else { u64::MAX };
        lead.origin_time = origin_time;
        lead.through = Some(origin_time + ticks);
        true
    }

    /// Before the CPU accesses `physical`, bring a leading RSP back to the
    /// CPU's time if the access can observe or change it: SP local memory,
    /// the SP registers and SP_PC/IBIST, and DPC register writes.
    #[inline]
    pub(super) fn catch_up_rsp_lead_before(&mut self, physical: PhysicalAddress, write: bool) {
        let end = if write { 0x0420_0000 } else { 0x0410_0000 };
        if (0x0400_0000..end).contains(&physical.0) && self.rsp_lead.through.is_some() {
            self.catch_up_rsp_lead(true);
        }
    }

    /// Return a leading RSP to the state it has after the CPU's current tick.
    /// `polled` marks an observation by a CPU access rather than the end of
    /// the request.
    #[inline(never)]
    pub(super) fn catch_up_rsp_lead(&mut self, polled: bool) {
        let now = self.cpu.time.ticks();
        // A worker stopped at the CPU's time needs no replay, but it was
        // still cut short, which adapts later leads like a replay does.
        let mut cut = false;
        let posted = self.rsp_lead.posted();
        if posted {
            let lead = &self.rsp_lead;
            let span = now.saturating_sub(lead.origin_time);
            let worker = lead.worker.as_ref().expect("a posted lead");
            worker.stop_at(span);
            let mut wait = Wait::default();
            let mut stalled = false;
            while !worker.done() {
                if worker.stalled(&mut wait) {
                    stalled = true;
                    break;
                }
            }
            if stalled {
                self.take_back_rsp_lead(span);
            } else {
                self.collect_rsp_lead();
            }
            let lead = &mut self.rsp_lead;
            cut = lead.end > now && lead.through >= Some(now);
            if cut {
                lead.run_length = u64::MAX;
            }
        }
        let lead = &mut self.rsp_lead;
        // A passed lead needs no replay; clear it either way.
        let Some(through) = lead.through.take() else {
            return;
        };
        if through < now || through == now && !cut {
            return;
        }
        let span = now - lead.origin_time;
        lead.observed = true;
        // Keep later leads near the distance the CPU allowed this one, so a
        // periodically observing CPU replays little. The worker usually
        // runs ahead of the CPU, so its leads end a little short of that
        // distance, where the next observation stops a new lead instead of
        // replaying this one.
        let distance = if posted {
            span.saturating_sub(MIN_TICKS)
        } else {
            span + MIN_TICKS
        };
        lead.window = distance.clamp(MIN_TICKS, lead.max_ticks());
        if polled && span < POLL_TICKS {
            lead.backoff = (2 * lead.backoff).clamp(BACKOFF_TICKS[0], BACKOFF_TICKS[1]);
            lead.retry_at = now + lead.backoff;
        }
        if through == now {
            return;
        }
        let origin = lead.origin.as_ref().expect("a lead saves its origin");
        let rsp = self.rsp.as_mut().expect("a leading RSP");
        rsp.clone_from(origin);
        // The lead clocked at least the tick after its origin.
        let (ticks, exit) = rsp.run_local_clocks(GuestTime::from_ticks(lead.origin_time), span);
        assert!(
            ticks == span && exit.is_none(),
            "a replayed lead stops where the original passed"
        );
    }
}
