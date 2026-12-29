// SPDX-License-Identifier: GPL-3.0-or-later

//! Timing of the requests this run performed. The host makes one choice
//! for the run. From boot, reset or restore the machine can therefore
//! switch at most once before the next reset. A roundtrip verifies the
//! very same state in place and does not start a new timeline.

use pinch64_core::{Engine, Machine, TimingProfile};

#[derive(PartialEq, serde::Serialize)]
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

    /// Standalone verification starts at power-on. It excludes saved
    /// states and the Snap Station, so only a switch can follow boot.
    pub(super) fn from_trace(line: &str, engine: Engine, fields: u32) -> Result<Self, String> {
        let crate::case::StrictValue(header) =
            serde_json::from_str(line).map_err(|_| "--verify-trace: malformed timing record")?;
        let mut timing = Self::new(engine);
        if header["requested"] != serde_json::json!(timing.requested) {
            let recorded = &header["requested"];
            if let (Some(name @ ("exact" | "fast")), Some(version)) =
                (recorded["name"].as_str(), recorded["version"].as_u64())
                && (name != timing.requested.name || version != u64::from(timing.requested.version))
            {
                return Err(format!(
                    "--verify-trace: recorded timing {name} v{version} differs from requested {} v{}",
                    timing.requested.name, timing.requested.version
                ));
            }
            return Err("--verify-trace: invalid timing profile or costs".into());
        }

        // Only the handover point comes from the recording. Check the
        // entire supplied object against the known schema and rule sets.
        timing.effective.push(Boundary {
            event: "boot",
            request: 0,
            ticks: 0,
            profile: Engine::Exact.timing_profile(),
        });
        if engine == Engine::Fast
            && let Some(change) = header["effective"].get(1)
            && let Some(request) = change["request"].as_u64()
            && request < u64::from(fields)
            && let Some(ticks) = change["ticks"].as_u64()
        {
            timing.effective.push(Boundary {
                event: "switch",
                request: request as u32,
                ticks,
                profile: engine.timing_profile(),
            });
        }
        if header != serde_json::json!(timing) {
            return Err("--verify-trace: invalid timing record for a run from boot".into());
        }
        Ok(timing)
    }

    /// Compare only boundaries due by this request. A later switch
    /// in the recording says nothing about the rows before it.
    pub(super) fn matches_through(&self, request: u32, running: &Self) -> bool {
        self.effective
            .iter()
            .take_while(|b| b.request <= request)
            .eq(&running.effective)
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

    pub fn print(&self, indent: &str) {
        println!(
            "{indent}Requested timing {} v{}",
            self.requested.name, self.requested.version
        );
        if self.effective.is_empty() {
            println!("{indent}No field requests performed");
        }
        for boundary in &self.effective {
            let profile = &boundary.profile;
            println!(
                "{indent}Guest timing {} at request {} tick {}: {} v{}",
                boundary.event, boundary.request, boundary.ticks, profile.name, profile.version
            );
        }
    }
}
