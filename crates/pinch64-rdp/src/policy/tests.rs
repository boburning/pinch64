// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::{CapabilityFailure, CapabilityStage::*};

#[test]
fn api_and_physical_type_order_candidates() {
    let preferences = [2, 1, 4, 3, 0, 99].map(|kind| rank(0x401000, kind));
    assert_eq!(preferences, [3, 2, 1, 0, 0, 0]);
    assert_eq!(rank(0x400fff, 2), 0);
}

#[test]
fn both_banks_check_physical_and_enabled_features_of_the_negotiated_api() {
    let features = [
        (1, "storageBuffer8BitAccess"),
        (2, "storageBuffer16BitAccess"),
        (4, "renderPass2"),
        (256, "VK_KHR_8bit_storage"),
        (512, "VK_KHR_create_renderpass2"),
    ];
    for (wide, api, mask) in [
        (false, 0x401000, 0x307u32),
        (true, 0x401000, 0x204),
        (false, 0x402000, 7),
        (true, 0x402000, 4),
    ] {
        assert!(!check_features(api, mask, mask, wide).failed());
        for (bit, property) in features {
            for (physical, enabled, stage) in [
                (mask & !bit, mask, Physical),
                (mask, mask & !bit, Enablement),
            ] {
                let actual = check_features(api, physical, enabled, wide).failure();
                assert_eq!(
                    actual,
                    (mask & bit != 0).then_some(CapabilityFailure {
                        stage,
                        property,
                        required: 1,
                        available: 0,
                        import_blocker: None
                    })
                );
            }
        }
        let e = check_features(0x400000, 0, 0, wide).failure().unwrap();
        assert_eq!(
            (e.stage, e.property, e.required, e.available),
            (Negotiation, "apiVersion", 0x401000, 0x400000)
        );
    }
    // Report the first missing requirement in bank order even when the
    // physical device supplies a different subset than the creation chain.
    let e = check_features(0x401000, 1, 2, false).failure().unwrap();
    assert_eq!(
        (e.stage, e.property),
        (Enablement, "storageBuffer8BitAccess")
    );
}

#[test]
fn every_layout_minimum_is_inclusive_and_names_a_shortfall() {
    for scale in [1, 2] {
        for mirror in [false, true] {
            let required = minimum(scale, mirror);
            assert!(!check_limits(&required, &required, c"layout").failed());
            macro_rules! boundary {
                ($field:ident, $value:expr, $name:literal) => {{
                    let expected = $value;
                    let mut below = required;
                    below.$field = expected - 1;
                    let e = check_limits(&below, &required, c"layout")
                        .failure()
                        .unwrap();
                    assert_eq!(
                        (e.property, e.required, e.available),
                        ($name, expected, expected - 1)
                    );
                }};
            }
            boundary!(
                stage_storage_buffers,
                14,
                "maxPerStageDescriptorStorageBuffers"
            );
            boundary!(layout_storage_buffers, 14, "maxDescriptorSetStorageBuffers");
            boundary!(stage_resources, 16, "maxPerStageResources");
            boundary!(descriptor_sets, 3, "maxBoundDescriptorSets");
            boundary!(push_bytes, 36, "maxPushConstantsSize");
            boundary!(uniform_bytes, 65536, "maxUniformBufferRange");
            boundary!(
                storage_bytes,
                if scale == 1 { 33_554_432 } else { 134_217_728 },
                "maxStorageBufferRange"
            );
            boundary!(texel_elements, 32768, "maxTexelBufferElements");
            boundary!(
                invocations,
                if mirror { 256 } else { 128 },
                "maxComputeWorkGroupInvocations"
            );
            boundary!(
                group_x,
                if mirror {
                    256
                } else if scale == 1 {
                    64
                } else {
                    128
                },
                "maxComputeWorkGroupSize[0]"
            );
            boundary!(group_y, 8, "maxComputeWorkGroupSize[1]");
            boundary!(shared_bytes, 4, "maxComputeSharedMemorySize");
            boundary!(dispatch_x, 32768, "maxComputeWorkGroupCount[0]");
            boundary!(
                dispatch_y,
                if scale == 1 { 156 } else { 312 },
                "maxComputeWorkGroupCount[1]"
            );
            boundary!(
                dispatch_z,
                if scale == 1 { 32 } else { 64 },
                "maxComputeWorkGroupCount[2]"
            );
            boundary!(
                image_2d,
                if scale == 1 { 3083 } else { 6166 },
                "maxImageDimension2D"
            );
            boundary!(image_layers, 2, "maxImageArrayLayers");
            boundary!(attachments, 2, "maxColorAttachments");
        }
    }
}

fn profile(mirror: bool) -> Profile {
    Profile {
        scale: 1,
        supported: 135,
        enabled: 135,
        limits: minimum(1, mirror),
        ..Default::default()
    }
}

#[test]
fn import_only_then_late_allocation_refusal_identifies_both_causes() {
    for mirror in [false, true] {
        let mut p = profile(mirror);
        choose_memory(&mut p, 4096, 4096, 4 << 20, true);
        assert!(!p.import_check.failed() && !p.failure.failed());
        assert_eq!(p.minimum.group_x, 64);
        assert_eq!(p.mirror_check.failed(), !mirror);
        failed_import(&mut p, Check::new(c"import", c"hostBufferSize", 1, 0));
        assert_eq!(p.minimum.group_x, 256);
        assert_eq!(
            p.failure.refusal(p.import_check),
            (!mirror).then_some(CapabilityFailure {
                stage: Mirror,
                property: "maxComputeWorkGroupInvocations",
                required: 256,
                available: 128,
                import_blocker: Some("hostBufferSize")
            })
        );
    }
}

#[test]
fn independent_import_blockers_and_refusal_precedence() {
    let mut p = profile(false);
    p.limits.stage_storage_buffers = 13;
    choose_memory(&mut p, 0, 0, 0, false);
    assert_eq!(p.failure.failure().unwrap().stage, Layout);
    assert!(!p.import_check.failed() && !p.mirror_check.failed());

    for (alignment, allocation, bytes, required, available) in [
        (4096, 2048, 8192, 4096, 2048),
        (4096, 65536, 2048, 4096, 2048),
        (0, 4096, 4096, 0, 4096),
        (1u64 << 32, 4096, 4096, u32::MAX, 4096),
    ] {
        let mut p = profile(true);
        choose_memory(&mut p, alignment, allocation, bytes, true);
        assert!(!p.failure.failed());
        let e = p.import_check.failure().unwrap();
        assert_eq!(
            (e.stage, e.property, e.required, e.available),
            (
                Import,
                "minImportedHostPointerAlignment",
                required,
                available
            )
        );
    }

    for (supported, enabled, allow, stage, property) in [
        (0, 0, false, Import, "PARALLEL_RDP_ALLOW_EXTERNAL_HOST"),
        (0, 128, true, Physical, "VK_EXT_external_memory_host"),
        (128, 0, true, Enablement, "VK_EXT_external_memory_host"),
        (128, 128, true, Import, "externalMemoryFeatures"),
    ] {
        let mut p = profile(false);
        p.import_check = Check::new(c"import", c"externalMemoryFeatures", 4, 1);
        p.supported = supported;
        p.enabled = enabled;
        choose_memory(&mut p, 4096, 4096, 4096, allow);
        let e = p.import_check.failure().unwrap();
        assert_eq!((e.stage, e.property), (stage, property));
        assert_eq!(
            p.failure.refusal(p.import_check).unwrap().import_blocker,
            Some(property)
        );
    }
}

#[test]
fn driver_fields_match_raw_bytes_through_the_terminator() {
    // All bits set is 0xff on both signed and unsigned c_char targets.
    let mut driver = [!0; 256];
    driver[1] = 0;
    assert!(matches_field(&driver, c"\xff"));
    assert!(!matches_field(&driver, c"\xfe"));

    driver[1] = 1;
    assert!(!matches_field(&driver, c"\xff"));
}

fn field(s: &str) -> [c_char; 256] {
    let mut result = [0; 256];
    for (dst, byte) in result.iter_mut().zip(s.bytes()) {
        *dst = byte as c_char;
    }
    result
}

fn radeon() -> DeviceInfo {
    DeviceInfo {
        vendor_id: 0x1002,
        device_id: 0x7550,
        driver_id: 1,
        driver_version: 0x8001a0,
        device_name: field("AMD Radeon RX 9070 XT"),
        driver_info: field("26.11.2 (LLPC)"),
        ..DeviceInfo::zeroed()
    }
}

#[test]
fn windows_qualifies_uploads_and_fallback_separately_and_honors_both_overrides() {
    let defaults = |device: &DeviceInfo| device_choices(device, Platform::Windows, false, 3, 3);
    let mut gpu = radeon();
    assert_eq!(
        defaults(&gpu),
        Choices {
            host_block: 1,
            host_tile: 1,
            async_fallback: 1
        }
    );
    assert_eq!(
        device_choices(&gpu, Platform::Other, false, 3, 3),
        Choices::default()
    );
    assert_eq!(
        device_choices(&gpu, Platform::Windows, false, 0, 3).host_block,
        0
    );
    assert_eq!(
        device_choices(&gpu, Platform::Windows, false, 3, 0).host_tile,
        0
    );
    gpu.driver_version = 0x8001a8;
    assert_eq!(defaults(&gpu), Choices::default());
    gpu.driver_info = field("26.12.1 (LLPC)");
    assert_eq!(
        defaults(&gpu),
        Choices {
            host_block: 0,
            host_tile: 0,
            async_fallback: 1
        }
    );
    assert_eq!(
        device_choices(&gpu, Platform::Windows, false, 1, 2),
        Choices {
            host_block: 1,
            host_tile: 1,
            async_fallback: 1
        }
    );
    gpu.driver_version = 0x8001a0;
    assert_eq!(defaults(&gpu), Choices::default());
    for name in [
        "AMD Radeon RX 9070",
        "AMD Radeon RX 9070 XT ",
        "amd Radeon RX 9070 XT",
    ] {
        let mut gpu = radeon();
        gpu.device_name = field(name);
        assert_eq!(defaults(&gpu), Choices::default());
    }
    let mut gpu = radeon();
    gpu.driver_info.fill(-1i8 as c_char);
    assert_eq!(defaults(&gpu), Choices::default());
    let mut gpu = radeon();
    gpu.driver_id = 2;
    assert_eq!(defaults(&gpu), Choices::default());
}

#[test]
fn adreno_needs_the_exact_android_arm64_wide_bank_and_build() {
    let gpu = || DeviceInfo {
        vendor_id: 0x5143,
        device_id: 0x06040001,
        api_version: 0x401080,
        driver_id: 8,
        driver_version: 0x801f6000,
        device_name: field("Adreno (TM) 640"),
        driver_info: field(concat!(
            "Driver Build: 83a0eede45, If3f4a1ab82, 1637303585\n",
            "Date: 11/18/21\n",
            "Compiler Version: EV031.32.02.15\n",
            "Driver Branch: \n"
        )),
        ..DeviceInfo::zeroed()
    };
    let fallback = |device: &DeviceInfo| device_choices(device, Platform::AndroidArm64, true, 3, 3);
    assert_eq!(
        fallback(&gpu()),
        Choices {
            host_block: 0,
            host_tile: 0,
            async_fallback: 1
        }
    );
    assert_eq!(
        device_choices(&gpu(), Platform::AndroidArm64, false, 3, 3),
        Choices::default()
    );
    assert_eq!(
        device_choices(&gpu(), Platform::Other, true, 3, 3),
        Choices::default()
    );
    let mut other = gpu();
    other.api_version += 1;
    assert_eq!(fallback(&other), Choices::default());
    let mut other = gpu();
    other.device_id += 1;
    assert_eq!(fallback(&other), Choices::default());
    let mut other = gpu();
    other.driver_version += 1;
    assert_eq!(fallback(&other), Choices::default());
    let mut other = gpu();
    other.driver_info[14] = b'7' as c_char;
    assert_eq!(fallback(&other), Choices::default());
}
