// SPDX-License-Identifier: GPL-3.0-or-later

//! Bounded, shareable observations of the negotiated Vulkan renderer.
//! Raw device names, driver strings and Vulkan handles stay out of this record.

use super::ffi;
use serde::Serialize;
use std::fmt;

/// Keep the stage compact. A restore can report two independent renderer
/// errors, including why each attempt was unable to import guest memory.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityStage {
    Negotiation,
    Physical,
    Enablement,
    UniformTexel,
    OptimalImage,
    Layout,
    Import,
    Mirror,
    Unknown,
}

impl From<&str> for CapabilityStage {
    fn from(stage: &str) -> Self {
        match stage {
            "negotiation" => Self::Negotiation,
            "physical" => Self::Physical,
            "enablement" => Self::Enablement,
            "uniform_texel" => Self::UniformTexel,
            "optimal_image" => Self::OptimalImage,
            "layout" => Self::Layout,
            "import" => Self::Import,
            "mirror" => Self::Mirror,
            _ => Self::Unknown,
        }
    }
}

/// A failed comparison. Format checks compare Vulkan feature masks.
/// Feature checks use 1 for required and 0 for absent.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct CapabilityFailure {
    pub stage: CapabilityStage,
    pub property: &'static str,
    pub required: u32,
    pub available: u32,
    /// If neither path works, name the import check that forced a mirror.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub import_blocker: Option<&'static str>,
}

impl fmt::Display for CapabilityFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:?} {} requires {}, available {}",
            self.stage, self.property, self.required, self.available
        )?;
        if let Some(reason) = self.import_blocker {
            write!(f, " (import unavailable due to {reason})")?;
        }
        Ok(())
    }
}

/// Vulkan device limits used by the pinned bank and Granite.
/// The layout storage count includes all sets in the pipeline.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct DeviceLimits {
    pub stage_storage_buffers: u32,
    pub layout_storage_buffers: u32,
    pub stage_resources: u32,
    pub descriptor_sets: u32,
    pub push_bytes: u32,
    pub uniform_bytes: u32,
    pub storage_bytes: u32,
    pub texel_elements: u32,
    pub invocations: u32,
    pub group_x: u32,
    pub group_y: u32,
    pub shared_bytes: u32,
    pub dispatch_x: u32,
    pub dispatch_y: u32,
    pub dispatch_z: u32,
    pub image_2d: u32,
    pub image_layers: u32,
    pub attachments: u32,
}

/// The individual extensions distinguish the Vulkan 1.1 route from core 1.2.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct DeviceFeatures {
    pub storage_buffer_8bit: bool,
    pub storage_buffer_16bit: bool,
    pub render_pass_2: bool,
    pub shader_int8: bool,
    pub shader_int16: bool,
    pub subgroup_size_control: bool,
    pub compute_full_subgroups: bool,
    pub external_memory_host: bool,
    pub khr_8bit_storage: bool,
    pub khr_create_renderpass2: bool,
}

impl DeviceFeatures {
    // Profile::Feature in native/capabilities.hpp.
    fn from_bits(bits: u32) -> Self {
        Self {
            storage_buffer_8bit: bits & 1 != 0,
            storage_buffer_16bit: bits & 2 != 0,
            render_pass_2: bits & 4 != 0,
            shader_int8: bits & 8 != 0,
            shader_int16: bits & 16 != 0,
            subgroup_size_control: bits & 32 != 0,
            compute_full_subgroups: bits & 64 != 0,
            external_memory_host: bits & 128 != 0,
            khr_8bit_storage: bits & 256 != 0,
            khr_create_renderpass2: bits & 512 != 0,
        }
    }
}

/// The queue families and whether the corresponding queues are identical.
/// Distinct queues may belong to the same family.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct QueuePaths {
    pub graphics_family: u32,
    pub compute_family: u32,
    pub transfer_family: u32,
    pub compute_on_graphics: bool,
    pub transfer_on_compute: bool,
}

/// Present only after renderer creation. These are selected paths, not
/// counters of which shader or eligible texture copy a game has exercised.
/// The native source digest is separate from executable and driver identity.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct DeviceProfile {
    pub native_source_sha256: &'static str,
    pub shader_bank_sha256: &'static str,
    pub negotiated_api: u32,
    pub frontend: bool,
    pub required: DeviceFeatures,
    pub supported: DeviceFeatures,
    pub enabled: DeviceFeatures,
    pub minimum: DeviceLimits,
    pub limits: DeviceLimits,
    pub queues: QueuePaths,
    pub render_scale: u32,
    pub shader: &'static str,
    pub arithmetic: &'static str,
    pub tile_binning: &'static str,
    pub subgroup_size: u32,
    pub rasterizer: &'static str,
    pub host_block_eligible: bool,
    pub host_tile_eligible: bool,
    pub rdram: &'static str,
    pub import_alignment: u64,
    pub import_fallback: Option<CapabilityFailure>,
    pub mirror_unavailable: Option<CapabilityFailure>,
}

impl DeviceProfile {
    pub(crate) fn from_device(info: &ffi::DeviceInfo) -> Self {
        let p = &info.profile;
        let imported = info.rdram_imported != 0;
        let narrow = !cfg!(all(target_os = "android", feature = "android-storage32"));
        let via_khr = p.negotiated_api < (1 << 22 | 2 << 12);
        Self {
            native_source_sha256: env!("PINCH64_RDP_SOURCE"),
            shader_bank_sha256: env!("PINCH64_RDP_SHADER_BANK"),
            negotiated_api: p.negotiated_api,
            frontend: p.frontend != 0,
            required: DeviceFeatures {
                storage_buffer_8bit: narrow,
                storage_buffer_16bit: narrow,
                render_pass_2: true,
                khr_8bit_storage: narrow && via_khr,
                khr_create_renderpass2: via_khr,
                ..Default::default()
            },
            supported: DeviceFeatures::from_bits(p.supported),
            enabled: DeviceFeatures::from_bits(p.enabled),
            minimum: p.minimum,
            limits: p.limits,
            queues: QueuePaths {
                graphics_family: p.graphics_family,
                compute_family: p.compute_family,
                transfer_family: p.transfer_family,
                compute_on_graphics: p.compute_on_graphics != 0,
                transfer_on_compute: p.transfer_on_compute != 0,
            },
            render_scale: p.scale,
            shader: if p.ubershader != 0 {
                "ubershader"
            } else {
                "rasterizer_depth_blend"
            },
            arithmetic: if p.small_arithmetic != 0 {
                "int8_int16"
            } else {
                "int32"
            },
            subgroup_size: p.subgroup_size,
            tile_binning: if p.subgroup_binning != 0 {
                "subgroup"
            } else {
                "fixed_32"
            },
            rasterizer: if p.ubershader != 0 {
                "unused"
            } else if p.synchronous != 0 {
                "synchronous"
            } else if p.async_fallback != 0 {
                "async_fallback"
            } else {
                "async"
            },
            host_block_eligible: p.host_block != 0,
            host_tile_eligible: p.host_tile != 0,
            rdram: if imported { "imported" } else { "mirrored" },
            import_alignment: info.import_alignment,
            import_fallback: p.import_check.failure(),
            mirror_unavailable: p.mirror_check.failure(),
        }
    }
}

impl fmt::Display for DeviceProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}x {} {} {} {}, queues {}/{}/{}, storage buffers {}/{} (need {}), group X {}/{} invocations {}/{}, bank {}, native {}",
            self.render_scale,
            self.shader,
            self.arithmetic,
            self.tile_binning,
            self.rasterizer,
            self.queues.graphics_family,
            self.queues.compute_family,
            self.queues.transfer_family,
            self.limits.stage_storage_buffers,
            self.limits.layout_storage_buffers,
            self.minimum.stage_storage_buffers,
            self.limits.group_x,
            self.minimum.group_x,
            self.limits.invocations,
            self.minimum.invocations,
            self.shader_bank_sha256,
            self.native_source_sha256
        )?;
        if let Some(reason) = self.import_fallback {
            write!(f, ", mirror fallback ({reason})")?;
        }
        if let Some(reason) = self.mirror_unavailable {
            write!(f, ", mirror unavailable ({reason})")?;
        }
        Ok(())
    }
}
