// SPDX-License-Identifier: GPL-3.0-or-later

//! Timing of the requests this run performed. The host makes one choice
//! for the run. From boot, reset or restore the machine can therefore
//! switch at most once before the next reset. A roundtrip verifies the
//! very same state in place and does not start a new timeline.

use pinch64_core::{Engine, Machine, TimingProfile};

#[derive(serde::Serialize)]
struct Boundary {
    event: &'static str,
    request: u32,
    ticks: u64,
    profile: TimingProfile,
}

#[derive(serde::Serialize)]
pub(super) struct Timing {
    schema: u8,
    requested: TimingProfile,
    effective: Vec<Boundary>,
}

impl Timing {
    pub fn new(requested: Engine) -> Self {
        Self {
            schema: 1,
            requested: requested.timing_profile(),
            effective: Vec::new(),
        }
    }

    pub fn begin(&mut self, event: &'static str, request: u32, machine: &Machine) {
        self.effective.push(Boundary {
            event,
            request,
            ticks: machine.observe_cpu().time.ticks(),
            profile: machine.engine().timing_profile(),
        });
    }

    pub fn after_request(&mut self, request: u32, before: Engine, machine: &Machine) {
        if machine.engine() != before {
            self.effective.push(Boundary {
                event: "switch",
                request,
                ticks: machine.engine_since().ticks(),
                profile: machine.engine().timing_profile(),
            });
        }
    }

    /// The existing renderer label covers the whole run, even if the
    /// machine came back to exact timing after a restore or reset.
    #[cfg(feature = "rdp")]
    pub fn contract(&self) -> &'static str {
        let Some(first) = self.effective.first() else {
            return "none";
        };
        if self.effective.iter().all(|b| b.profile == first.profile) {
            first.profile.name
        } else {
            "mixed"
        }
    }

    pub fn print(&self) {
        println!(
            "Requested timing {} v{}",
            self.requested.name, self.requested.version
        );
        if self.effective.is_empty() {
            println!("No field requests performed");
        }
        for boundary in &self.effective {
            let profile = &boundary.profile;
            println!(
                "Guest timing {} at request {} tick {}: {} v{}",
                boundary.event, boundary.request, boundary.ticks, profile.name, profile.version
            );
        }
    }
}
