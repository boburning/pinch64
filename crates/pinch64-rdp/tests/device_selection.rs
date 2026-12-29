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
//! by its position in the instance's enumeration. Doc-hidden fault masks
//! send chosen candidates down the shim's failed-support-check and
//! failed-device-creation paths. With fewer than two devices the tests that
//! need them print "skipped:" and pass vacuously, unless
//! PINCH64_REQUIRE_TWO_DEVICES is set, as in CI, which makes them fail.
//!
//! The ignored test checks `GRANITE_VULKAN_DEVICE_INDEX`, which has to be set
//! for the whole process:
//!
//! ```text
//! GRANITE_VULKAN_DEVICE_INDEX=1 VK_DRIVER_FILES=a.json:b.json \
//!     cargo test -p pinch64-rdp --test device_selection -- --ignored
//! ```

use pinch64_rdp::{
    RDRAM_BASE_BYTES, Rdp, RdpError, RefusalReason, RefusedDevice, Selection, SelectionFaults,
};

const NONE: SelectionFaults = SelectionFaults {
    refuse: 0,
    fail_creation: 0,
    storage_ceiling: 0,
};

fn select(refuse: u32, fail_creation: u32) -> Selection {
    Rdp::new_refusing(
        RDRAM_BASE_BYTES,
        SelectionFaults {
            refuse,
            fail_creation,
            storage_ceiling: 0,
        },
    )
}

fn reasons(refused: &[RefusedDevice]) -> Vec<RefusalReason> {
    refused.iter().map(|r| r.reason).collect()
}

fn indices(refused: &[RefusedDevice]) -> Vec<u32> {
    refused.iter().map(|r| r.enumeration_index).collect()
}

/// The candidates in preference order, found by refusing every one of them.
fn candidates() -> Vec<RefusedDevice> {
    let Selection {
        result,
        refused,
        selected_index,
    } = select(u32::MAX, 0);
    assert_eq!(result.err(), Some(RdpError::DeviceUnsupported));
    assert_eq!(selected_index, None);
    assert!(
        refused.iter().all(|r| r.reason == RefusalReason::Requested),
        "{refused:?}"
    );
    assert!(!refused.is_empty(), "no Vulkan device");
    refused
}

fn two_candidates() -> Option<Vec<RefusedDevice>> {
    let candidates = candidates();
    if candidates.len() < 2 {
        let message = format!(
            "skipped: {} Vulkan device(s); point VK_DRIVER_FILES at two driver manifests",
            candidates.len()
        );
        assert!(
            std::env::var_os("PINCH64_REQUIRE_TWO_DEVICES").is_none(),
            "{message}"
        );
        eprintln!("{message}");
        return None;
    }
    assert_ne!(
        candidates[0].enumeration_index, candidates[1].enumeration_index,
        "{candidates:?}"
    );
    Some(candidates)
}

#[test]
fn the_pinned_layout_refuses_thirteen_storage_buffers_and_accepts_fourteen() {
    // Both rasterizer and ubershader alias storage variables. Count the
    // distinct set/binding pairs (13 + 1 and 3 + 11, respectively).
    let capped = |storage_ceiling| {
        Rdp::new_refusing(
            RDRAM_BASE_BYTES,
            SelectionFaults {
                storage_ceiling,
                ..NONE
            },
        )
    };
    let selection = capped(13);
    assert!(selection.selected_index.is_none());
    let Some(RdpError::Capability(failure)) = selection.result.err() else {
        panic!("expected a specific layout refusal");
    };
    assert_eq!(failure.stage, pinch64_rdp::CapabilityStage::Layout);
    assert_eq!(failure.property, "maxPerStageDescriptorStorageBuffers");
    assert_eq!((failure.required, failure.available), (14, 13));
    assert!(!selection.refused.is_empty());
    assert!(
        selection
            .refused
            .iter()
            .all(|d| d.reason == RefusalReason::Capability(failure))
    );
    eprintln!("controlled refusal: {failure}");

    let rdp = capped(14).result.unwrap();
    let p = rdp.device().profile;
    assert_eq!(p.limits.stage_storage_buffers, 14);
    assert_eq!(p.minimum.layout_storage_buffers, 14);
    assert_eq!(p.minimum.stage_resources, 16);
    assert_eq!(p.minimum.push_bytes, 36);
    assert_eq!(p.minimum.uniform_bytes, 65536);
    assert_eq!(p.minimum.storage_bytes, 32 << 20);
    assert_eq!(p.render_scale, 1);
    assert!(p.required.render_pass_2 && p.enabled.render_pass_2);
    assert_eq!(p.required.storage_buffer_8bit, !cfg!(pinch64_storage32));
    assert_eq!(p.required.storage_buffer_16bit, !cfg!(pinch64_storage32));
    if cfg!(pinch64_storage32) {
        assert!(!p.required.khr_8bit_storage);
        assert_eq!(p.tile_binning, "fixed_32");
        assert_eq!(p.arithmetic, "int32");
    }
    let imported = rdp.device().rdram_imported;
    assert_eq!(p.minimum.group_x, if imported { 64 } else { 256 });
    assert_eq!(p.minimum.invocations, if imported { 128 } else { 256 });
    assert_eq!(p.import_fallback.is_none(), imported);
    assert_eq!(p.shader_bank_sha256.len(), 64);
    assert_eq!(p.native_source_sha256.len(), 64);
    eprintln!("controlled boundary: {} {p}", rdp.device());
}

#[cfg(pinch64_storage32)]
#[test]
fn storage32_refuses_double_scale_before_creating_a_device() {
    use pinch64_rdp::{RdpDevice, RenderScale};
    assert!(matches!(
        Rdp::scaled(RDRAM_BASE_BYTES, &RdpDevice::Own, RenderScale::Double),
        Err(RdpError::InvalidArgument)
    ));
}

#[test]
fn the_first_supported_candidate_is_selected_without_refusals() {
    let candidates = candidates();
    let selection = Rdp::new_refusing(RDRAM_BASE_BYTES, NONE);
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
    } = select(1, 0);
    let mut rdp = result.unwrap();
    assert_eq!(refused, candidates[..1], "{refused:?}");
    assert_eq!(selected_index, Some(candidates[1].enumeration_index));
    assert_eq!(rdp.device().device_name, candidates[1].device_name);
    assert_eq!(rdp.device().refused, refused);
    let shown = rdp.device().to_string();
    let expected = format!(
        "; refused {}: requested by caller",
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
    let selection = select(0b11, 0);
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

#[test]
fn no_creatable_device_is_no_device() {
    let candidates = candidates();
    let selection = select(0, u32::MAX);
    // Callers map NoDevice, not DeviceUnsupported, to a missing renderer.
    assert_eq!(selection.result.err(), Some(RdpError::NoDevice));
    assert_eq!(selection.selected_index, None);
    assert_eq!(indices(&selection.refused), indices(&candidates));
    assert!(
        reasons(&selection.refused)
            .iter()
            .all(|&r| r == RefusalReason::DeviceCreation),
        "{:?}",
        selection.refused
    );
}

#[test]
fn an_unsupported_device_is_reported_over_later_creation_failures() {
    let candidates = candidates();
    let selection = select(1, !1);
    assert_eq!(selection.result.err(), Some(RdpError::DeviceUnsupported));
    assert_eq!(indices(&selection.refused), indices(&candidates));
    assert_eq!(selection.refused[0].reason, RefusalReason::Requested);
    assert!(
        reasons(&selection.refused[1..])
            .iter()
            .all(|&r| r == RefusalReason::DeviceCreation),
        "{:?}",
        selection.refused
    );
}

#[test]
fn selection_moves_past_a_device_that_cannot_be_created() {
    let Some(candidates) = two_candidates() else {
        return;
    };
    let selection = select(0, 1);
    selection.result.unwrap();
    assert_eq!(
        selection.selected_index,
        Some(candidates[1].enumeration_index)
    );
    assert_eq!(
        indices(&selection.refused),
        [candidates[0].enumeration_index]
    );
    assert_eq!(reasons(&selection.refused), [RefusalReason::DeviceCreation]);
}

#[test]
#[ignore = "needs GRANITE_VULKAN_DEVICE_INDEX for the whole process"]
fn the_forced_device_is_the_only_candidate() {
    let forced: u32 = std::env::var("GRANITE_VULKAN_DEVICE_INDEX")
        .expect("set GRANITE_VULKAN_DEVICE_INDEX")
        .parse()
        .unwrap();
    // Refusing the forced device must not fall back to another one.
    let candidates = candidates();
    assert_eq!(indices(&candidates), [forced]);
    let selection = Rdp::new_refusing(RDRAM_BASE_BYTES, NONE);
    selection.result.unwrap();
    assert_eq!(selection.selected_index, Some(forced));
}
