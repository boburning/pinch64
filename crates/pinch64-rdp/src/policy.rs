// SPDX-License-Identifier: GPL-3.0-or-later

//! Portable requirements for the bank pinned in build.rs. The shim observes
//! Vulkan and Granite, then calls these checks during negotiation and on every
//! processor creation. Only the processor can report which path actually ran.

use super::ffi::{Check, Choices, DeviceInfo, Policy, Profile};
use super::{DeviceFeatures, DeviceLimits, HostUploadMode};
use std::ffi::{CStr, c_char};

pub(super) const POLICY: Policy = Policy {
    rank,
    features,
    choose,
    failed_import,
};

// shim.cpp checks these Vulkan values against the pinned headers.
const API_11: u32 = 0x401000;
const API_12: u32 = 0x402000;

/// Granite's preference. The shim applies any forced index before sorting
/// and preserves the physical enumeration order among tied devices.
extern "C" fn rank(api: u32, kind: u32) -> u32 {
    if api < API_11 {
        return 0;
    }
    match kind {
        2 => 3, // discrete
        1 => 2, // integrated
        4 => 1, // CPU
        _ => 0,
    }
}

pub(super) fn required(api: u32, storage32: bool) -> DeviceFeatures {
    DeviceFeatures {
        storage_buffer_8bit: !storage32,
        storage_buffer_16bit: !storage32,
        render_pass_2: true,
        khr_8bit_storage: !storage32 && api < API_12,
        khr_create_renderpass2: api < API_12,
        ..Default::default()
    }
}

extern "C" fn features(api: u32, supported: u32, enabled: u32) -> Check {
    check_features(api, supported, enabled, cfg!(pinch64_storage32))
}

fn missing(supported: bool, name: &'static CStr) -> Check {
    Check::new(
        if supported {
            c"enablement"
        } else {
            c"physical"
        },
        name,
        1,
        0,
    )
}

fn check_features(api: u32, supported: u32, enabled: u32, storage32: bool) -> Check {
    if api < API_11 {
        return Check::new(c"negotiation", c"apiVersion", API_11, api);
    }
    let need = required(api, storage32);
    let have = DeviceFeatures::from_bits(supported);
    let used = DeviceFeatures::from_bits(enabled);
    macro_rules! check {
        ($field:ident, $name:literal) => {
            if need.$field && !(have.$field && used.$field) {
                return missing(have.$field, $name);
            }
        };
    }
    check!(storage_buffer_8bit, c"storageBuffer8BitAccess");
    check!(storage_buffer_16bit, c"storageBuffer16BitAccess");
    check!(render_pass_2, c"renderPass2");
    check!(khr_8bit_storage, c"VK_KHR_8bit_storage");
    check!(khr_create_renderpass2, c"VK_KHR_create_renderpass2");
    Check::default()
}

// Rasterizer has 16 storage variables and ubershader 17, each on 14
// bindings across all sets. Both layouts are eager. The diagnostic adds
// a UBO and a texel buffer. Granite pads dynamic uniform descriptors to
// 64 KiB. The native tile list has 16 bytes × 64 states × 32768 instances.
// Only mirrors dispatch the two 256-wide page shaders. See GRAPHICS_STRATEGY.
fn minimum(scale: u32, mirror: bool) -> DeviceLimits {
    // valid_scale in the shim admits just native and double.
    let scale = if scale == 2 { 2 } else { 1 };
    DeviceLimits {
        stage_storage_buffers: 14,
        layout_storage_buffers: 14,
        stage_resources: 16,
        descriptor_sets: 3,
        push_bytes: 36,
        uniform_bytes: 65536,
        storage_bytes: 32 * 1024 * 1024 * scale * scale,
        texel_elements: 32768,
        invocations: if mirror { 256 } else { 128 },
        group_x: if mirror { 256 } else { 64 * scale },
        group_y: 8,
        shared_bytes: 4,
        dispatch_x: 32768,
        dispatch_y: 156 * scale,
        dispatch_z: 32 * scale,
        image_2d: 3083 * scale,
        image_layers: 2,
        attachments: 2,
    }
}

fn check_limits(have: &DeviceLimits, need: &DeviceLimits, stage: &'static CStr) -> Check {
    macro_rules! check {
        ($field:ident, $name:literal) => {
            if have.$field < need.$field {
                return Check::new(stage, $name, need.$field, have.$field);
            }
        };
    }
    check!(
        stage_storage_buffers,
        c"maxPerStageDescriptorStorageBuffers"
    );
    check!(layout_storage_buffers, c"maxDescriptorSetStorageBuffers");
    check!(stage_resources, c"maxPerStageResources");
    check!(descriptor_sets, c"maxBoundDescriptorSets");
    check!(push_bytes, c"maxPushConstantsSize");
    check!(uniform_bytes, c"maxUniformBufferRange");
    check!(storage_bytes, c"maxStorageBufferRange");
    check!(texel_elements, c"maxTexelBufferElements");
    check!(invocations, c"maxComputeWorkGroupInvocations");
    check!(group_x, c"maxComputeWorkGroupSize[0]");
    check!(group_y, c"maxComputeWorkGroupSize[1]");
    check!(shared_bytes, c"maxComputeSharedMemorySize");
    check!(dispatch_x, c"maxComputeWorkGroupCount[0]");
    check!(dispatch_y, c"maxComputeWorkGroupCount[1]");
    check!(dispatch_z, c"maxComputeWorkGroupCount[2]");
    check!(image_2d, c"maxImageDimension2D");
    check!(image_layers, c"maxImageArrayLayers");
    check!(attachments, c"maxColorAttachments");
    Check::default()
}

fn choose_memory(p: &mut Profile, alignment: u64, allocation: usize, bytes: usize, allow: bool) {
    if p.failure.failed() {
        return;
    }
    let imported = minimum(p.scale, false);
    p.failure = check_limits(&p.limits, &imported, c"layout");
    if p.failure.failed() {
        return;
    }

    // An import-only device is usable. Preserve the mirror's first failed
    // check in case upstream encounters a driver or allocation failure later.
    let mirror = minimum(p.scale, true);
    p.mirror_check = check_limits(&p.limits, &mirror, c"mirror");
    let supported = DeviceFeatures::from_bits(p.supported).external_memory_host;
    let enabled = DeviceFeatures::from_bits(p.enabled).external_memory_host;
    let available = allocation.min(bytes);
    p.import_check = if !allow {
        Check::new(c"import", c"PARALLEL_RDP_ALLOW_EXTERNAL_HOST", 1, 0)
    } else if !(supported && enabled) {
        missing(supported, c"VK_EXT_external_memory_host")
    } else if alignment == 0 || alignment > available as u64 {
        Check::new(
            c"import",
            c"minImportedHostPointerAlignment",
            alignment.min(u32::MAX.into()) as u32,
            available as u32,
        )
    } else {
        // The Vulkan external-buffer query can itself preclude import.
        p.import_check
    };
    if p.import_check.failed() {
        p.minimum = mirror;
        p.failure = p.mirror_check;
    } else {
        p.minimum = imported;
    }
}

extern "C" fn failed_import(p: &mut Profile, cause: Check) {
    p.import_check = cause;
    p.minimum = minimum(p.scale, true);
    p.failure = p.mirror_check;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Platform {
    Windows,
    AndroidArm64,
    Other,
}

// Match exact, terminated bytes within the Vulkan field, including embedded
// line breaks. Never trim or accept lossy substitutions in a driver identity.
fn matches_field(field: &[c_char; 256], expected: &CStr) -> bool {
    let bytes = expected.to_bytes_with_nul();
    field
        .iter()
        .take(bytes.len())
        .map(|byte| byte.to_ne_bytes()[0])
        .eq(bytes.iter().copied())
}

fn device_choices(
    info: &DeviceInfo,
    platform: Platform,
    storage32: bool,
    block: u32,
    tile: u32,
) -> Choices {
    // Several boards share the PCI ID. Uploads and rasterizer compilation
    // have separate qualifications on these exact driver builds.
    let radeon = platform == Platform::Windows
        && info.vendor_id == 0x1002 && info.device_id == 0x7550
        && info.driver_id == 1 // VK_DRIVER_ID_AMD_PROPRIETARY
        && matches_field(&info.device_name, c"AMD Radeon RX 9070 XT");
    let november = radeon
        && info.driver_version == 0x8001a0
        && matches_field(&info.driver_info, c"26.11.2 (LLPC)");
    let december = radeon
        && info.driver_version == 0x8001a8
        && matches_field(&info.driver_info, c"26.12.1 (LLPC)");

    // Compiling the generic rasterizer can block the first draw on this
    // build. Use the existing cold specialization path until it is ready.
    let adreno = platform == Platform::AndroidArm64 && storage32
        && info.vendor_id == 0x5143 && info.device_id == 0x06040001
        && info.driver_id == 8 // VK_DRIVER_ID_QUALCOMM_PROPRIETARY
        && info.driver_version == 0x801f6000 && info.api_version == (API_11 | 128)
        && matches_field(&info.device_name, c"Adreno (TM) 640")
        && matches_field(&info.driver_info, c"Driver Build: 83a0eede45, If3f4a1ab82, 1637303585\nDate: 11/18/21\nCompiler Version: EV031.32.02.15\nDriver Branch: \n");
    let enabled = |mode| {
        u32::from(
            mode == HostUploadMode::Host as u32
                || mode == HostUploadMode::CountedHost as u32
                || (mode == HostUploadMode::DeviceDefault as u32 && november),
        )
    };
    Choices {
        host_block: enabled(block),
        host_tile: enabled(tile),
        async_fallback: u32::from(november || december || adreno),
    }
}

extern "C" fn choose(
    info: &mut DeviceInfo,
    allocation: usize,
    bytes: usize,
    allow_import: u32,
    block_mode: u32,
    tile_mode: u32,
) -> Choices {
    choose_memory(
        &mut info.profile,
        info.import_alignment,
        allocation,
        bytes,
        allow_import != 0,
    );
    let platform = if cfg!(windows) {
        Platform::Windows
    } else if cfg!(all(target_os = "android", target_arch = "aarch64")) {
        Platform::AndroidArm64
    } else {
        Platform::Other
    };
    device_choices(
        info,
        platform,
        cfg!(pinch64_storage32),
        block_mode,
        tile_mode,
    )
}

#[cfg(test)]
mod tests;
