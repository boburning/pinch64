// SPDX-License-Identifier: GPL-3.0-or-later

//! Timing of the requests this run performed. The host makes one choice
//! for the run. From boot, reset or restore the machine can therefore
//! switch at most once before the next reset. A roundtrip verifies the
//! very same state in place and does not start a new timeline.

use pinch64_core::{Engine, Machine, TimingProfile};
use pinch64_host::script::{Script, Start};
use std::path::Path;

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

/// Controller input can intentionally be shared between engines.
#[derive(serde::Serialize)]
pub(super) struct ScriptComparison {
    recorded: Timing,
    requested_match: bool,
    effective_match: Option<bool>,
}

impl ScriptComparison {
    pub(super) fn print(&self) {
        println!("Script recording");
        self.recorded.print("  ");
        let result = |same| if same { "matches" } else { "differs" };
        println!("Script requested timing {}", result(self.requested_match));
        if let Some(same) = self.effective_match {
            println!("Script effective timing {}", result(same));
        } else {
            println!("Script effective timing unknown (no requests)");
        }
    }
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
        Self::from_boot(header, engine, fields).map_err(|error| format!("--verify-trace: {error}"))
    }

    /// A resolved route starts at boot, declares its cartridge and ends
    /// at the number of requests actually made, even on a missed mark.
    pub(super) fn from_script(path: &Path, script: &Script, digest: &str) -> Result<Self, String> {
        let bytes = crate::case::read_bounded(path, 16 * 1024, "--input-timing")
            .map_err(|error| error.to_string())?;
        let malformed = "--input-timing: malformed script timing record";
        let crate::case::StrictValue(mut record) =
            serde_json::from_slice(&bytes).map_err(|_| malformed)?;
        let parts = record
            .as_object_mut()
            .filter(|r| r.len() == 2)
            .ok_or(malformed)?;
        let output = parts.remove("script_out").ok_or(malformed)?;
        let header = parts.remove("timing").ok_or(malformed)?;
        if output["sha256"] != digest {
            return Err("--input-timing: script SHA-256 differs from --input".into());
        }
        let fields = script
            .end()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or("--input-timing: the resolved script must declare its end")?;
        if script.program().is_none()
            || !matches!(script.start(), Some(Start::Boot { .. }))
            || output != serde_json::json!({"requests": fields, "written": true, "sha256": digest})
        {
            return Err("--input-timing: record does not describe this resolved script".into());
        }
        let engine = match header["requested"]["name"].as_str() {
            Some("exact") => Engine::Exact,
            Some("fast") => Engine::Fast,
            _ => return Err("--input-timing: unknown timing profile".into()),
        };
        Self::from_boot(header, engine, fields).map_err(|error| format!("--input-timing: {error}"))
    }

    /// Both the route and the standalone trace start at boot and exclude
    /// the Snap Station. Only the handover point comes from the recording.
    fn from_boot(header: serde_json::Value, engine: Engine, fields: u32) -> Result<Self, String> {
        let mut timing = Self::new(engine);
        if header["requested"] != serde_json::json!(timing.requested) {
            let recorded = &header["requested"];
            if let (Some(name @ ("exact" | "fast")), Some(version)) =
                (recorded["name"].as_str(), recorded["version"].as_u64())
                && (name != timing.requested.name || version != u64::from(timing.requested.version))
            {
                return Err(format!(
                    "recorded timing {name} v{version} differs from requested {} v{}",
                    timing.requested.name, timing.requested.version
                ));
            }
            return Err("invalid timing profile or costs".into());
        }

        // Check the entire supplied object against the known schema and rule sets.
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
            return Err("invalid timing record for a run from boot".into());
        }
        Ok(timing)
    }

    /// A script can be replayed from a saved request or just through
    /// a prefix. Compare the profile on entry, then all switches during
    /// the requests actually made. A switch in the first request is
    /// still to come when that request's state is restored.
    pub(super) fn compare_script(self, running: &Self, end: u32) -> ScriptComparison {
        let effective_match = running.effective.split_first().map(|(start, changes)| {
            let (boot, switches) = self.effective.split_first().expect("checked boot record");
            let (earlier, remaining) =
                switches.split_at(switches.partition_point(|b| b.request < start.request));
            earlier.last().unwrap_or(boot).profile == start.profile
                && remaining.iter().take_while(|b| b.request < end).eq(changes)
        });
        ScriptComparison {
            requested_match: self.requested == running.requested,
            effective_match,
            recorded: self,
        }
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
