// SPDX-License-Identifier: GPL-3.0-or-later

//! Scratch-only counter for extending an existing draw pair by one draw.
//!
//! It preserves the observed publication groups, including all load/draw
//! pairs, and never moves work between them. A draw pair and the immediately
//! following single-draw group are the only possible merger. The second group
//! must have one drawing command and pass the existing pending-RSP entry
//! check at its observed boundary. Within a VI field, V_CURRENT and the
//! first-to-third tick distance rule out crossing a line or the 1,024-tick
//! cap.
//!
//! This is optimistic within that scope. It does not watch intervening CPU
//! accesses, device deadlines, the remaining instruction budget, DPC fetches,
//! DMA or dirty spans, or prove mirror/hidden-memory visibility without the
//! actual intermediate publication. It changes no guest or renderer work.

use pinch64_core::{Machine, RdpCapture};

const WINDOW_TICKS: u64 = 1024;

#[derive(Clone, Copy)]
struct Clock {
    tick: u64,
    vi_current: u32,
}

#[derive(Clone, Copy)]
pub(super) struct Capture {
    clock: Clock,
    kind: Kind,
    third_eligible: bool,
    has_load: bool,
}

#[derive(Clone, Copy)]
enum Kind {
    Draw,
    Load,
    Other,
}

impl Capture {
    pub(super) fn observe(machine: &Machine, capture: &RdpCapture, entry_allowed: bool) -> Self {
        let kind = if capture.draws_only() {
            Kind::Draw
        } else if capture.loads_only() {
            Kind::Load
        } else {
            Kind::Other
        };
        // A capture can have several draws, but the current DPC guard accepts
        // only one drawing effect in a successor END transaction.
        let third_eligible = entry_allowed
            && matches!(kind, Kind::Draw)
            && capture
                .commands
                .iter()
                .filter(|command| matches!(command[0] >> 24 & 63, 0x08..=0x0f | 0x24 | 0x25 | 0x36))
                .count()
                == 1;
        Self {
            clock: Clock {
                tick: machine.observe_cpu().time.ticks(),
                vi_current: machine.video_registers().expect("cartridge VI")[4],
            },
            kind,
            third_eligible,
            has_load: match kind {
                Kind::Draw => false,
                Kind::Load => true,
                Kind::Other => capture
                    .commands
                    .iter()
                    .any(|command| matches!(command[0] >> 24 & 63, 0x30 | 0x33 | 0x34)),
            },
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Counts {
    draw_single: u64,
    draw_draw: u64,
    load_single: u64,
    load_draw: u64,
    other: u64,
    load_bearing: u64,
    after_pair: u64,
    blocked_entry: u64,
    blocked_line: u64,
    blocked_ticks: u64,
    saved: u64,
}

impl Counts {
    fn groups(self) -> u64 {
        self.draw_single + self.draw_draw + self.load_single + self.load_draw + self.other
    }
}

#[derive(Default)]
struct Packing {
    previous_pair: Option<Clock>,
    counts: Counts,
}

impl Packing {
    fn group(&mut self, head: Capture, joined: bool) {
        let preceding_pair = self.previous_pair.take();
        let counts = &mut self.counts;
        counts.load_bearing += u64::from(head.has_load);
        match (head.kind, joined) {
            (Kind::Draw, true) => {
                counts.draw_draw += 1;
                self.previous_pair = Some(head.clock);
            }
            (Kind::Draw, false) => {
                counts.draw_single += 1;
                if let Some(first) = preceding_pair {
                    counts.after_pair += 1;
                    if !head.third_eligible {
                        counts.blocked_entry += 1;
                    } else if head.clock.vi_current != first.vi_current {
                        counts.blocked_line += 1;
                    } else if !head
                        .clock
                        .tick
                        .checked_sub(first.tick)
                        .is_some_and(|delta| (1..=WINDOW_TICKS).contains(&delta))
                    {
                        counts.blocked_ticks += 1;
                    } else {
                        counts.saved += 1;
                    }
                }
            }
            (Kind::Load, true) => counts.load_draw += 1,
            (Kind::Load, false) => counts.load_single += 1,
            (Kind::Other, _) => counts.other += 1,
        }
    }
}

pub(super) struct Probe {
    prefix_fields: u64,
    fields: u64,
    packing: Packing,
    through_last_field: Counts,
}

impl Probe {
    pub(super) fn from_env() -> Option<Self> {
        let prefix_fields = std::env::var("PINCH64_RDP_THREE_DRAW_FIELDS")
            .ok()?
            .parse()
            .ok()?;
        (prefix_fields > 0).then(|| Self {
            prefix_fields,
            fields: 0,
            packing: Packing::default(),
            through_last_field: Counts::default(),
        })
    }

    pub(super) fn break_adjacency(&mut self) {
        self.packing.previous_pair = None;
    }

    pub(super) fn discard_incomplete_field(&mut self) {
        self.break_adjacency();
        self.packing.counts = self.through_last_field;
    }

    pub(super) fn group(&mut self, head: Capture, joined: bool) {
        self.packing.group(head, joined);
    }

    pub(super) fn field(&mut self) {
        self.fields += 1;
        self.through_last_field = self.packing.counts;
        self.break_adjacency();
        if self.fields == self.prefix_fields {
            self.report("prefix");
        }
    }

    fn report(&self, window: &str) {
        let counts = self.through_last_field;
        let groups = counts.groups();
        eprintln!(
            "RDP_THREE_DRAW window={window} fields={} captures={} actual_groups={} \
             draw_single={} draw_draw={} load_single={} load_draw={} other={} load_bearing={} after_draw_pair={} \
             blocked_entry={} blocked_line={} blocked_ticks={} optimistic_saved={} optimistic_groups={}",
            self.fields,
            groups + counts.draw_draw + counts.load_draw,
            groups,
            counts.draw_single,
            counts.draw_draw,
            counts.load_single,
            counts.load_draw,
            counts.other,
            counts.load_bearing,
            counts.after_pair,
            counts.blocked_entry,
            counts.blocked_line,
            counts.blocked_ticks,
            counts.saved,
            groups - counts.saved,
        );
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.report("total");
    }
}

#[cfg(test)]
mod tests {
    use super::{Capture, Clock, Kind, Packing, Probe};

    fn draw(tick: u64) -> Capture {
        Capture {
            clock: Clock {
                tick,
                vi_current: 4,
            },
            kind: Kind::Draw,
            third_eligible: true,
            has_load: false,
        }
    }

    #[test]
    fn extends_an_observed_pair_by_one_without_splitting_another_pair() {
        let mut three = Packing::default();
        three.group(draw(30), true);
        three.group(draw(60), false);
        assert_eq!((three.counts.groups(), three.counts.saved), (2, 1));

        let mut four = Packing::default();
        four.group(draw(30), true);
        four.group(draw(60), true);
        assert_eq!((four.counts.groups(), four.counts.saved), (2, 0));
    }

    #[test]
    fn preserves_load_draw_and_single_draw_before_a_pair() {
        let mut packing = Packing::default();
        packing.group(draw(30), false);
        packing.group(draw(50), true);
        packing.group(
            Capture {
                kind: Kind::Load,
                has_load: true,
                ..draw(60)
            },
            true,
        );
        packing.group(draw(90), false);
        assert_eq!(packing.counts.groups(), 4);
        assert_eq!(packing.counts.load_draw, 1);
        assert_eq!(packing.counts.load_bearing, 1);
        assert_eq!(packing.counts.saved, 0);
    }

    #[test]
    fn checks_whole_window_line_and_observed_entry() {
        let mut packing = Packing::default();
        packing.group(draw(1000), true);
        packing.group(draw(2024), false);
        packing.group(draw(3000), true);
        packing.group(draw(4025), false);
        packing.group(draw(5000), true);
        packing.group(
            Capture {
                clock: Clock {
                    tick: 5050,
                    vi_current: 6,
                },
                ..draw(5050)
            },
            false,
        );
        packing.group(draw(6000), true);
        packing.group(
            Capture {
                third_eligible: false,
                ..draw(6050)
            },
            false,
        );
        assert_eq!(packing.counts.after_pair, 4);
        assert_eq!(
            (
                packing.counts.blocked_entry,
                packing.counts.blocked_line,
                packing.counts.blocked_ticks
            ),
            (1, 1, 1)
        );
        assert_eq!(packing.counts.saved, 1);
    }

    #[test]
    fn field_boundary_breaks_adjacency_and_counts_only_finished_fields() {
        let mut probe = Probe {
            prefix_fields: 1,
            fields: 0,
            packing: Packing::default(),
            through_last_field: Default::default(),
        };
        probe.group(draw(30), true);
        probe.field();
        // The prefix was reached after the first field. Later completed
        // groups still contribute to the total.
        // Deliberately keep the same sampled V_CURRENT in the next field.
        probe.group(draw(70), false);
        assert_eq!(probe.through_last_field.groups(), 1);
        probe.field();
        assert_eq!(probe.through_last_field.groups(), 2);
        assert_eq!(probe.through_last_field.saved, 0);
    }
}
