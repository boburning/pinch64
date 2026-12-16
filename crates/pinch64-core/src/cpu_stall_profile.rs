// SPDX-License-Identifier: GPL-3.0-or-later

//! Scratch attribution for the headless cartridge driver on its calling thread.

use crate::{GuestTime, Machine};
use std::cell::RefCell;

#[derive(Clone, Copy)]
pub(crate) enum Source {
    Ordinary(Option<GuestTime>),
    #[cfg(feature = "rdp-output-window")]
    PendingDraw,
}

#[derive(Default)]
pub struct Counts {
    pub ordinary_ticks: u64,
    pub pending_draw_ticks: u64,
    pub rsp_only_ticks: u64,
    pub dma_only_ticks: u64,
    pub rsp_and_dma_ticks: u64,
    pub unknown_deadline_ticks: u64,
    pub deadline_next_ticks: u64,
    pub count_matches_next: u64,
    pub device_deadlines_next: u64,
    pub request_events_next: u64,
    pub single_tick_prefixes: u64,
    pub bulk_windows: u64,
    pub bulk_ticks: u64,
    pub planned_bulk_ticks: u64,
    pub shortest_bulk_window: u64,
    pub longest_bulk_window: u64,
}

#[derive(Default)]
struct Profile {
    counts: Counts,
    /// Last guest tick covered by the currently attributed window.
    bulk_through: u64,
}

thread_local! {
    static PROFILE: RefCell<Option<Profile>> = const { RefCell::new(None) };
}

pub fn start() {
    PROFILE.with_borrow_mut(|profile| *profile = Some(Profile::default()));
}

pub fn finish() -> Option<Counts> {
    PROFILE.with_borrow_mut(|profile| profile.take().map(|profile| profile.counts))
}

pub(crate) fn is_active() -> bool {
    PROFILE.with_borrow(Option::is_some)
}

pub(crate) fn observe(machine: &Machine, pending: u32, source: Source) {
    PROFILE.with_borrow_mut(|profile| {
        let profile = profile.as_mut().expect("active CPU stall profile");
        let counts = &mut profile.counts;
        let event_at = match source {
            Source::Ordinary(event_at) => event_at,
            #[cfg(feature = "rdp-output-window")]
            Source::PendingDraw => {
                counts.pending_draw_ticks += 1;
                return;
            }
        };
        counts.ordinary_ticks += 1;
        let now = machine.cpu.time.ticks();
        if now < profile.bulk_through {
            // The admitted prefix has no work that can change its eligibility.
            counts.bulk_ticks += 1;
            return;
        }
        let activity = machine.rsp.as_ref().map_or((false, false), |rsp| {
            (!rsp.cpu_clock_idle(), rsp.dma_active())
        });
        match activity {
            (true, false) => counts.rsp_only_ticks += 1,
            (false, true) => counts.dma_only_ticks += 1,
            (true, true) => counts.rsp_and_dma_ticks += 1,
            (false, false) => observe_deadline(profile, machine, pending, event_at, now),
        }
    });
}

fn observe_deadline(
    profile: &mut Profile,
    machine: &Machine,
    pending: u32,
    event_at: Option<GuestTime>,
    now: u64,
) {
    let counts = &mut profile.counts;
    let device = machine.device_deadline;
    let Some(cop0) = machine
        .cop0
        .as_ref()
        .filter(|_| device != 0 && machine.devices.is_none())
    else {
        counts.unknown_deadline_ticks += 1;
        return;
    };
    let timer = cop0.next_timer_tick(machine.cpu.time);
    let request = event_at.map_or(u64::MAX, GuestTime::ticks);
    let limit = device.min(timer).min(request);
    let span = u64::from(pending).min(limit.saturating_sub(now).saturating_sub(1));
    match span {
        0 => {
            counts.deadline_next_ticks += 1;
            // More than one deadline can select the same tick.
            counts.count_matches_next += u64::from(timer == limit);
            counts.device_deadlines_next += u64::from(device == limit);
            counts.request_events_next += u64::from(event_at.is_some() && request == limit);
        }
        1 => counts.single_tick_prefixes += 1,
        _ => {
            counts.bulk_windows += 1;
            counts.bulk_ticks += 1;
            counts.planned_bulk_ticks += span;
            if counts.shortest_bulk_window == 0 || span < counts.shortest_bulk_window {
                counts.shortest_bulk_window = span;
            }
            counts.longest_bulk_window = counts.longest_bulk_window.max(span);
            profile.bulk_through = now + span;
        }
    }
}
