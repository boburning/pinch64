// SPDX-License-Identifier: GPL-3.0-or-later

//! Automatic picture quality for standalone players ([D22]).
//!
//! The renderer has qualified native rendering only, and no quality
//! setting can change during play. Auto therefore resolves to native
//! rendering at launch and never requests a change. When the emulation
//! worker stays over its guest-time budget, a lower setting does not
//! exist. Report that limit rather than adjusting anything.
//!
//! [D22]: https://github.com/boburning/pinch64/blob/main/docs/DECISIONS.md#d22-delivery-boundaries

use crate::WorkBudget;

/// Internal rendering scales qualified for automatic or manual use,
/// lowest first. Native rendering is scale 1.
pub const QUALIFIED_SCALES: &[u8] = &[1];

/// Why Auto chose its effective setting.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QualityReason {
    /// No other setting is qualified for this renderer.
    OnlyQualifiedSetting,
}

/// A target the player is missing that no safe setting change can fix.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpeedLimit {
    /// Emulation work has stayed over the guest's own time. This covers
    /// the whole worker request, so it does not name the CPU, RSP or
    /// renderer submission as the cause.
    EmulationWorker,
}

/// The effective automatic quality and any limit to explain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QualityStatus {
    pub scale: u8,
    pub reason: QualityReason,
    pub limit: Option<SpeedLimit>,
}

impl QualityStatus {
    /// Resolve Auto from the worker's sustained-pressure signal. Missing
    /// windows, single slow windows and resets report no limit.
    pub fn auto(budget: &WorkBudget) -> Self {
        Self {
            scale: QUALIFIED_SCALES[0],
            reason: QualityReason::OnlyQualifiedSetting,
            // Every lower setting would need a qualified scale below the
            // current one. There is none, so sustained pressure is final.
            limit: budget.over_budget().then_some(SpeedLimit::EmulationWorker),
        }
    }
}
