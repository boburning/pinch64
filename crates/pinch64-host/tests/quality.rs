// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_host::{QualityReason, QualityStatus, SpeedLimit, WorkBudget};
use std::time::Duration;

const SECOND: Duration = Duration::from_secs(1);

fn limit(budget: &WorkBudget) -> Option<SpeedLimit> {
    let status = QualityStatus::auto(budget);
    // Pressure never moves the setting: nothing lower is qualified.
    assert_eq!(status.scale, 1);
    assert_eq!(status.reason, QualityReason::OnlyQualifiedSetting);
    status.limit
}

#[test]
fn auto_starts_native_with_no_measurements() {
    assert_eq!(limit(&WorkBudget::default()), None);
}

#[test]
fn auto_explains_only_sustained_pressure_and_clears_after_recovery() {
    let mut budget = WorkBudget::default();
    let slow = SECOND * 3 / 2;
    // Isolated slow windows, such as a compilation burst or a scene
    // change, never report a limit.
    for _ in 0..10 {
        budget.observe(SECOND, slow);
        assert_eq!(limit(&budget), None);
        budget.observe(SECOND, SECOND / 2);
        assert_eq!(limit(&budget), None);
    }
    for _ in 0..2 {
        budget.observe(SECOND, slow);
        assert_eq!(limit(&budget), None);
    }
    budget.observe(SECOND, slow);
    assert_eq!(limit(&budget), Some(SpeedLimit::EmulationWorker));

    // Recovery needs a longer run within budget. Noise keeps the note.
    for _ in 0..4 {
        budget.observe(SECOND, SECOND / 2);
        assert_eq!(limit(&budget), Some(SpeedLimit::EmulationWorker));
    }
    budget.observe(SECOND, slow);
    for _ in 0..4 {
        budget.observe(SECOND, SECOND / 2);
        assert_eq!(limit(&budget), Some(SpeedLimit::EmulationWorker));
    }
    budget.observe(SECOND, SECOND / 2);
    assert_eq!(limit(&budget), None);
}

#[test]
fn a_request_without_guest_progress_clears_the_limit() {
    let mut budget = WorkBudget::default();
    for _ in 0..3 {
        budget.observe(SECOND, SECOND * 2);
    }
    assert_eq!(limit(&budget), Some(SpeedLimit::EmulationWorker));
    // A halt, pause or restore gives no evidence about the next scene.
    budget.observe(Duration::ZERO, SECOND);
    assert_eq!(limit(&budget), None);
}
