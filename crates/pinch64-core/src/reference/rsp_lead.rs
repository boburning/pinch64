// SPDX-License-Identifier: GPL-3.0-or-later

//! Clocking a local RSP ahead of the CPU.
//!
//! When the RSP's due tick is local (no SP DMA, not halted or stepped, and
//! its next issue local to SP),
//! reference execution (including native fallback) clocks local ticks with
//! [`Rsp::run_local_clocks_with_current`], then lets the CPU catch up. Until
//! the first external RSP operation, those ticks change only SP local memory
//! and RSP state, so nothing else in the machine depends on them.
//!
//! A lead also issues reads of DPC_CURRENT, which microcode polls while it
//! waits for the RDP to drain an RDRAM command buffer. They change nothing.
//! Only a DPC write changes what CURRENT reports at a tick, and a lead ends
//! before any write. The lead reads a copy taken when it began, so a replay
//! reads the same values even after device ticks have retired intakes.
//!
//! The CPU can observe or change that state only through SP memory, the SP
//! registers, DPC register writes (an XBUS fetch reads DMEM), or the end of
//! the request. SP_STATUS reads see constant bits throughout a lead.
//! Before other observations, the RSP returns to the start of the lead
//! and replays exactly to the CPU's time. This matches clocking one
//! tick at a time. Paths that pass several CPU ticks at once
//! (stall skips, active idle windows) must not clock ticks a lead covers.
//!
//! The lead's length and back-off are host scheduling state. They change how
//! much work is replayed, never a guest result.

use crate::{GuestTime, PhysicalAddress, machine::Machine, rsp::Rsp};

/// The longest lead, in CPU ticks.
#[cfg(not(feature = "e20-research"))]
const MAX_TICKS: u64 = 1536;
/// E20 tuning: with the CPU parked, nothing observes a lead before the
/// request's event, so leads may run longer (host scheduling only).
#[cfg(feature = "e20-research")]
const MAX_TICKS: u64 = 1 << 16;
/// The shortest lead after the CPU observed a previous one.
const MIN_TICKS: u64 = 24;
/// A lead shorter than this waits as long again before the next attempt,
/// so frequent external issues do not copy the RSP for a few ticks each.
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
    /// The next lead's length, adapted to how far the CPU lets leads run.
    window: u64,
    /// Whether the CPU or the request's end interrupted the last lead.
    observed: bool,
    /// No lead starts before this tick.
    retry_at: u64,
    /// The current back-off after polling observations, or zero.
    backoff: u64,
    /// DPC_CURRENT for the lead and its replay.
    current: crate::dp::CurrentView,
}

impl RspLead {
    pub(crate) fn open(&mut self, allowed: bool, event_at: Option<GuestTime>) {
        debug_assert!(self.through.is_none());
        self.allowed = allowed;
        self.limit = event_at.map_or(u64::MAX, GuestTime::ticks);
        if self.window == 0 {
            self.window = MAX_TICKS;
        }
        self.retry_at = 0;
    }

    pub(crate) fn close(&mut self) {
        debug_assert!(self.through.is_none());
        self.allowed = false;
    }

    /// Whether the RSP has already clocked the tick at `time`.
    #[inline]
    pub(crate) fn covers(&self, time: GuestTime) -> bool {
        self.through.is_some_and(|through| time.ticks() <= through)
    }

    /// Whether the RSP has clocked a tick after `time`.
    #[inline]
    pub(crate) fn ahead_of(&self, time: GuestTime) -> bool {
        self.through.is_some_and(|through| time.ticks() < through)
    }

    #[cfg(test)]
    pub(super) fn has_led(&self) -> bool {
        self.origin.is_some()
    }

    pub(crate) fn through(&self) -> u64 {
        self.through.expect("a leading RSP")
    }
}

impl Machine {
    /// Clock the RSP tick due at the current time and up to the lead's
    /// window of following local ticks. Returns false, with no change, when
    /// the RSP cannot lead from here.
    #[inline(never)]
    pub(super) fn start_rsp_lead(&mut self) -> bool {
        let now = self.cpu.time.ticks();
        let lead = &mut self.rsp_lead;
        // The DPC fetches commands only at a DPC write. A CPU DPC write
        // catches up first and an RSP DPC write is not local, so an XBUS
        // fetch reads the lockstep DMEM.
        if !lead.allowed || now < lead.retry_at {
            return false;
        }
        let Some(rsp) = self.rsp.as_mut().filter(|rsp| rsp.next_issue_local()) else {
            return false;
        };
        // A lead that ended unobserved lets the next one grow.
        if !lead.observed {
            lead.window = (2 * lead.window).min(MAX_TICKS);
            lead.backoff = 0;
        }
        lead.observed = false;
        debug_assert!(now != 0, "the first RSP tick follows a CPU tick");
        // The due tick is the first of the lead.
        let origin_time = now - 1;
        let window = lead.window.min(lead.limit.saturating_sub(origin_time));
        match &mut lead.origin {
            Some(origin) => (**origin).clone_from(rsp),
            None => lead.origin = Some(Box::new(rsp.clone())),
        }
        self.rsp_blocks.save_lead_issues();
        match &self.dp {
            Some(dp) => dp.current_view(&mut lead.current),
            None => lead.current = Default::default(),
        }
        let (ticks, exit) = rsp.run_local_clocks_with_current(
            GuestTime::from_ticks(origin_time),
            window,
            &mut self.rsp_blocks,
            &lead.current,
        );
        if exit.is_some() || ticks == 0 {
            // Leave a local fault and its retry to the ordinary tick.
            rsp.clone_from(lead.origin.as_ref().expect("saved above"));
            self.rsp_blocks.discard_lead_issues();
            lead.retry_at = now.saturating_add(SHORT_TICKS);
            return false;
        }
        if ticks < SHORT_TICKS {
            lead.retry_at = now.saturating_add(ticks + SHORT_TICKS);
        }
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
            // No local tick changes SP_STATUS. A lead excludes single-step
            // and active DMA, and ends before BREAK, a status write or a
            // DMA start. The read itself has no side effects.
            if !write && Rsp::register_address(physical) == Some(Rsp::SP_STATUS) {
                return;
            }
            self.catch_up_rsp_lead(true);
        }
    }

    /// Return a leading RSP to the state it has after the CPU's current tick.
    /// `polled` marks an observation by a CPU access rather than the end of
    /// the request.
    pub(super) fn catch_up_rsp_lead(&mut self, polled: bool) {
        let now = self.cpu.time.ticks();
        let lead = &mut self.rsp_lead;
        // A passed lead needs no replay; clear it either way.
        let Some(through) = lead.through.take() else {
            return;
        };
        if through <= now {
            return;
        }
        let origin = lead.origin.as_ref().expect("a lead saves its origin");
        let span = now - lead.origin_time;
        lead.observed = true;
        // Keep later leads near the distance the CPU allowed this one, so a
        // periodically observing CPU replays little.
        lead.window = (span + MIN_TICKS).clamp(MIN_TICKS, MAX_TICKS);
        if polled && span < POLL_TICKS {
            lead.backoff = (2 * lead.backoff).clamp(BACKOFF_TICKS[0], BACKOFF_TICKS[1]);
            lead.retry_at = now.saturating_add(lead.backoff);
        }
        let rsp = self.rsp.as_mut().expect("a leading RSP");
        rsp.clone_from(origin);
        self.rsp_blocks.discard_lead_issues();
        // The lead clocked at least the tick after its origin.
        let (ticks, exit) = rsp.run_local_clocks_with_current(
            GuestTime::from_ticks(lead.origin_time),
            span,
            &mut self.rsp_blocks,
            &lead.current,
        );
        assert!(
            ticks == span && exit.is_none(),
            "a replayed lead stops where the original passed"
        );
    }
}
