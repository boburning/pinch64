// SPDX-License-Identifier: GPL-3.0-or-later

//! Device selection over more than one candidate. Run with the Vulkan loader
//! pointed at two driver manifests that name the same driver, for example
//! lavapipe twice:
//!
//! ```text
//! VK_DRIVER_FILES=a.json:b.json cargo test -p pinch64-rdp --test device_selection
//! ```
//!
//! Identical devices have the same name, so the tests follow each candidate
//! by its position in the instance's enumeration. A refusal is applied after
//! the candidate's renderer is complete, so a refused candidate also goes
//! through the full teardown. With fewer than two devices the tests that need
//! them return early, saying so, rather than passing on a single device.

use pinch64_rdp::{RDRAM_BASE_BYTES, Rdp, RdpError, RefusalReason, RefusedDevice, Selection};

/// The candidates in preference order, found by refusing every one of them.
fn candidates() -> Vec<RefusedDevice> {
    let Selection {
        result,
        refused,
        selected_index,
    } = Rdp::new_refusing(RDRAM_BASE_BYTES, u32::MAX);
    assert_eq!(result.err(), Some(RdpError::DeviceUnsupported));
    assert_eq!(selected_index, None);
    assert!(
        refused.iter().all(|r| r.reason == RefusalReason::Requested),
        "{refused:?}"
    );
    refused
}

fn two_candidates() -> Option<Vec<RefusedDevice>> {
    let candidates = candidates();
    if candidates.len() < 2 {
        eprintln!(
            "skipped: {} Vulkan device(s); point VK_DRIVER_FILES at two driver manifests",
            candidates.len()
        );
        return None;
    }
    assert_ne!(
        candidates[0].enumeration_index, candidates[1].enumeration_index,
        "{candidates:?}"
    );
    Some(candidates)
}

#[test]
fn the_first_supported_candidate_is_selected_without_refusals() {
    let candidates = candidates();
    assert!(!candidates.is_empty(), "no Vulkan device");
    let selection = Rdp::new_refusing(RDRAM_BASE_BYTES, 0);
    let rdp = selection.result.unwrap();
    assert!(selection.refused.is_empty(), "{:?}", selection.refused);
    assert!(rdp.device().refused.is_empty());
    assert_eq!(rdp.device().device_name, candidates[0].device_name);
    assert_eq!(
        selection.selected_index,
        Some(candidates[0].enumeration_index)
    );
}

#[test]
fn selection_moves_past_a_refused_candidate_and_reports_it() {
    let Some(candidates) = two_candidates() else {
        return;
    };
    let Selection {
        result,
        refused,
        selected_index,
    } = Rdp::new_refusing(RDRAM_BASE_BYTES, 1);
    let mut rdp = result.unwrap();
    assert_eq!(refused, candidates[..1], "{refused:?}");
    assert_eq!(selected_index, Some(candidates[1].enumeration_index));
    assert_eq!(rdp.device().device_name, candidates[1].device_name);
    assert_eq!(rdp.device().refused, refused);
    let shown = rdp.device().to_string();
    let expected = format!(
        "; refused {}: refused on request",
        candidates[0].device_name
    );
    assert!(shown.contains(&expected), "{shown}");
    // The selected device renders, and a rebuild keeps the record.
    rdp = rdp.rebuild().unwrap();
    assert_eq!(rdp.device().refused, refused);
    assert!(rdp.scanout().is_ok());
}

#[test]
fn refusing_every_candidate_reports_each_one() {
    let Some(candidates) = two_candidates() else {
        return;
    };
    let selection = Rdp::new_refusing(RDRAM_BASE_BYTES, 0b11);
    assert_eq!(selection.refused, candidates[..2]);
    if candidates.len() == 2 {
        assert_eq!(selection.result.err(), Some(RdpError::DeviceUnsupported));
        assert_eq!(selection.selected_index, None);
    } else {
        // A third candidate is selected after both refusals.
        selection.result.unwrap();
        assert_eq!(
            selection.selected_index,
            Some(candidates[2].enumeration_index)
        );
    }
}
