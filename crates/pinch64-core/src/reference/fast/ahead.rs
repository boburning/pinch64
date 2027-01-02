// SPDX-License-Identifier: GPL-3.0-or-later

//! Running the RSP past the time that the guest has brought it to.
//!
//! A CPU instruction that opens or closes the CPU's gate for the RCP's
//! interrupts must first see what the RSP has raised by then. Games do that
//! many times in a slice, and catching up each time costs far more than the
//! words that ran in between. So the RSP goes on alone from the first one, up
//! to the slice's end or a word that the CPU or a device could notice or that
//! depends on one. Until then no such change has to wait for it.
//!
//! Rounds of a thread that yields to itself ([`super::yields`]) pass up to such
//! a word too, so for them it can go past the slice's end.
//!
//! [`super::FastState::rsp_time`] keeps the time that the guest has brought it
//! to. The words run ahead change only SP memory and RSP state. Before the CPU
//! accesses those or writes the DPC, and at a request's end, the RSP returns to
//! that time.

use super::RSP_WORD;
use crate::{GuestTime, dp::CurrentView, machine::Machine, rsp::Rsp};

/// Host state. It never changes a guest result.
#[derive(Default)]
pub(crate) struct Ahead {
    /// The RSP as it was at the first time below. Kept to reuse its memory.
    origin: Option<Box<Rsp>>,
    /// While ahead, that time and the time reached, in half ticks.
    span: Option<(u64, u64)>,
    /// What DPC_CURRENT and DPC_STATUS report between them, and whether the RSP
    /// read one.
    current: CurrentView,
    reads: bool,
}

impl Ahead {
    #[inline(always)]
    pub(crate) fn is_ahead(&self) -> bool {
        self.span.is_some()
    }

    /// How many ticks a burst may take from `now` and never meet an interrupt
    /// that the RSP raises. It can take longer, but changes the gate only
    /// before that.
    pub(super) fn quiet_ticks(&self, now: u64) -> u64 {
        self.span.map_or(0, |(_, to)| (to / 2).saturating_sub(now))
    }

    /// The guest brings the RSP to `target`. Returns the time reached by whole
    /// words from `reached`, if it has gone that far already.
    pub(super) fn pass(&mut self, reached: u64, target: u64) -> Option<u64> {
        let (_, to) = self.span?;
        let whole = reached + target.saturating_sub(reached) / RSP_WORD * RSP_WORD;
        if whole >= to {
            self.span = None;
        }
        Some(whole.min(to))
    }
}

impl Machine {
    /// Whether the running RSP can't have raised an interrupt in the words that
    /// it owes at the CPU's time, because it depends on nothing else in them.
    #[cold]
    pub(super) fn owed_rsp_words_are_quiet(&mut self) -> bool {
        let fast = self.fast.as_ref().expect("the fast engine runs");
        let now = self.cpu.time.ticks();
        let from = fast.rsp_time;
        let owed = from + (2 * now).saturating_sub(from) / RSP_WORD * RSP_WORD;
        let end = 2 * fast.slice_end.max(now);
        if let Some((_, to)) = self.rsp_ahead.span {
            if to >= owed {
                return true;
            }
            if !self.rsp.as_ref().is_some_and(Rsp::goes_ahead) {
                // It has met the word that the CPU or a device could notice.
                return false;
            }
            self.return_rsp();
        }
        if !self.rsp.as_ref().is_some_and(Rsp::goes_ahead) {
            return false;
        }
        self.save_rsp();
        let ahead = &mut self.rsp_ahead;
        let rsp = self.rsp.as_mut().expect("a running RSP");
        match &self.dp {
            Some(dp) => dp.current_view(&mut ahead.current, end / 2),
            None => ahead.current = CurrentView::default(),
        }
        let blocks = &mut self.rsp_blocks;
        let (mut to, mut reads) = rsp.run_foreseen(from, end, RSP_WORD, &ahead.current, blocks);
        // What STATUS reads costs more to know than CURRENT, and few tasks ask.
        while to + RSP_WORD <= end
            && rsp.next_status_read()
            && let Some(dp) = &self.dp
            && dp.status_view(&mut ahead.current, to / 2, end / 2 + 1)
        {
            // This begins with the read.
            (to, reads) = rsp.run_foreseen(to, end, RSP_WORD, &ahead.current, blocks);
        }
        ahead.span = (to > from).then_some((from, to));
        ahead.reads = reads;
        to >= owed
    }

    /// Keep the RSP as it is, before it goes ahead.
    fn save_rsp(&mut self) {
        let ahead = &mut self.rsp_ahead;
        let rsp = self.rsp.as_mut().expect("a running RSP");
        match &mut ahead.origin {
            Some(origin) => (**origin).clone_from(rsp),
            None => ahead.origin = Some(Box::new(rsp.clone())),
        }
        self.rsp_blocks.save_lead_issues();
    }

    /// The tick up to which, but no further than `end`, the running RSP does
    /// nothing that the CPU or a device could notice and reads nothing of
    /// theirs. It goes ahead that far.
    pub(super) fn rsp_unnoticed_until(&mut self, end: u64) -> u64 {
        let from = self.fast.as_ref().expect("the fast engine runs").rsp_time;
        let reached = match self.rsp_ahead.span {
            Some(_) if self.rsp_ahead.reads => return 0,
            Some((_, to)) => to,
            None => {
                self.save_rsp();
                (self.rsp_ahead.current, self.rsp_ahead.reads) = (CurrentView::default(), false);
                from
            }
        };
        let rsp = self.rsp.as_mut().expect("a running RSP");
        let unknown = CurrentView::default();
        let blocks = &mut self.rsp_blocks;
        let (to, _) = rsp.run_foreseen(reached, 2 * end, RSP_WORD, &unknown, blocks);
        self.rsp_ahead.span = match self.rsp_ahead.span {
            Some((origin, _)) => Some((origin, to)),
            None => (to > from).then_some((from, to)),
        };
        to / 2
    }

    /// Bring the DPC to `time`. It then forgets what CURRENT reported before,
    /// so an RSP that is a tick behind reads the later address. One that ran
    /// ahead has read the earlier. The same goes for STATUS.
    #[inline]
    pub(in crate::reference) fn advance_dpc(&mut self, time: GuestTime) {
        let Some(dp) = &mut self.dp else { return };
        dp.advance(time);
        if self.rsp_ahead.is_ahead() && self.rsp_ahead.reads {
            let reached = self.fast.as_ref().expect("the fast engine runs").rsp_time;
            let current = &self.rsp_ahead.current;
            let (reached, time) = (reached / 2, time.ticks());
            if current.known() && current.steady_through(reached) < time
                || current.status_moves(reached, time)
            {
                self.return_rsp();
            }
        }
    }

    /// Return the RSP to the time that the guest has brought it to.
    #[cold]
    pub(in crate::reference) fn return_rsp(&mut self) {
        let Some((from, _)) = self.rsp_ahead.span.take() else {
            return;
        };
        let reached = self.fast.as_ref().expect("the fast engine runs").rsp_time;
        let ahead = &mut self.rsp_ahead;
        let rsp = self.rsp.as_mut().expect("a running RSP");
        let origin = ahead.origin.as_deref_mut();
        std::mem::swap(rsp, origin.expect("saved when it went ahead"));
        self.rsp_blocks.discard_lead_issues();
        let (to, _) = rsp.run_foreseen(
            from,
            reached,
            RSP_WORD,
            &ahead.current,
            &mut self.rsp_blocks,
        );
        assert_eq!(to, reached, "it went further before");
    }
}
