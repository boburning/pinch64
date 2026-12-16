// SPDX-License-Identifier: GPL-3.0-or-later

//! Device selection over more than one candidate. Run with the Vulkan loader
//! pointed at two driver manifests that name the same driver, for example
//! lavapipe twice:
//!
//! ```text
//! VK_DRIVER_FILES=a.json:b.json cargo test -p pinch64-rdp --test device_selection
//! ```
//!
//! With fewer than two devices the tests that need them return early, saying
//! so, rather than passing on a single device.

use pinch64_rdp::{RDRAM_BASE_BYTES, Rdp, RdpError, RefusalReason};

/// The enumerated candidates, found by refusing every one of them.
fn candidates() -> Vec<String> {
    let (result, refused) = Rdp::new_refusing(RDRAM_BASE_BYTES, u32::MAX);
    assert_eq!(result.err(), Some(RdpError::DeviceUnsupported));
    assert!(
        refused.iter().all(|r| r.reason == RefusalReason::Requested),
        "{refused:?}"
    );
    refused.into_iter().map(|r| r.device_name).collect()
}

fn two_candidates() -> Option<Vec<String>> {
    let names = candidates();
    if names.len() < 2 {
        eprintln!(
            "skipped: {} Vulkan device(s); point VK_DRIVER_FILES at two driver manifests",
            names.len()
        );
        return None;
    }
    Some(names)
}

#[test]
fn the_first_supported_candidate_is_selected_without_refusals() {
    let names = candidates();
    assert!(!names.is_empty(), "no Vulkan device");
    let (result, refused) = Rdp::new_refusing(RDRAM_BASE_BYTES, 0);
    let rdp = result.unwrap();
    assert!(refused.is_empty(), "{refused:?}");
    assert!(rdp.device().refused.is_empty());
    assert_eq!(rdp.device().device_name, names[0]);
}

#[test]
fn selection_moves_past_a_refused_candidate_and_reports_it() {
    let Some(names) = two_candidates() else {
        return;
    };
    let (result, refused) = Rdp::new_refusing(RDRAM_BASE_BYTES, 1);
    let mut rdp = result.unwrap();
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(refused[0].device_name, names[0]);
    assert_eq!(refused[0].reason, RefusalReason::Requested);
    assert_eq!(rdp.device().device_name, names[1]);
    assert_eq!(rdp.device().refused, refused);
    let shown = rdp.device().to_string();
    assert!(shown.contains("; refused "), "{shown}");
    // The selected device renders, and a rebuild keeps the record.
    rdp = rdp.rebuild().unwrap();
    assert_eq!(rdp.device().refused, refused);
    assert!(rdp.scanout().is_ok());
}

#[test]
fn refusing_every_candidate_reports_each_one() {
    let Some(names) = two_candidates() else {
        return;
    };
    let (result, refused) = Rdp::new_refusing(RDRAM_BASE_BYTES, 0b11);
    if names.len() == 2 {
        assert_eq!(result.err(), Some(RdpError::DeviceUnsupported));
        let refused_names: Vec<_> = refused.iter().map(|r| r.device_name.clone()).collect();
        assert_eq!(refused_names, names);
    } else {
        // A third candidate is selected after both refusals.
        assert_eq!(result.unwrap().device().device_name, names[2]);
        assert_eq!(refused.len(), 2);
    }
}
