// SPDX-License-Identifier: GPL-3.0-or-later

//! Declarations matching `native/shim.h`. Safety obligations are stated there
//! and at each call site in `lib.rs`.

use std::ffi::{CStr, c_char, c_void};

pub(crate) const OK: i32 = 0;
pub(crate) const LOADER_UNAVAILABLE: i32 = 1;
pub(crate) const NO_DEVICE: i32 = 2;
pub(crate) const DEVICE_UNSUPPORTED: i32 = 3;
pub(crate) const ALLOCATION_FAILED: i32 = 4;
pub(crate) const INVALID_ARGUMENT: i32 = 6;
/// `P64_RDP_BATCH_WORDS`.
pub(crate) const BATCH_WORDS: usize = 512;

#[repr(C)]
pub(crate) struct Rdp {
    _opaque: [u8; 0],
}

#[repr(C)]
pub(crate) struct HiddenSpan {
    pub(crate) offset: usize,
    pub(crate) input: *const u8,
    pub(crate) size: usize,
}

#[repr(C)]
pub(crate) struct PendingScanout {
    _opaque: [u8; 0],
}

#[repr(C)]
pub(crate) struct RetainedImage {
    _opaque: [u8; 0],
}

#[repr(C)]
pub(crate) struct FrontendContext {
    _opaque: [u8; 0],
}

#[repr(C)]
pub(crate) struct TestInstance {
    _opaque: [u8; 0],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct FrontendDevice {
    pub gpu: *mut c_void,
    pub device: *mut c_void,
    pub queue: *mut c_void,
    pub queue_family_index: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct Image {
    pub image: u64,
    pub view: u64,
    pub format: u32,
    pub layout: u32,
    pub width: u32,
    pub height: u32,
}

pub(crate) type QueueLockFn = unsafe extern "C" fn(handle: *mut c_void);

pub(crate) const REFUSED_BY_CALLER: u32 = 1;
pub(crate) const REFUSED_DEVICE_CREATION: u32 = 2;
// P64_RDP_REFUSED_UNSUPPORTED (3) is every other reason.
pub(crate) const MAX_REFUSALS: usize = 8;

// A check contains a pair of static literals or two nulls. Private pointer
// fields keep other Rust code from constructing a check with borrowed data.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct Check {
    stage: *const c_char,
    property: *const c_char,
    required: u32,
    available: u32,
}

impl Check {
    pub fn new(
        stage: &'static CStr,
        property: &'static CStr,
        required: u32,
        available: u32,
    ) -> Self {
        Self {
            stage: stage.as_ptr(),
            property: property.as_ptr(),
            required,
            available,
        }
    }

    pub fn failed(self) -> bool {
        !self.stage.is_null()
    }

    pub fn failure(self) -> Option<super::CapabilityFailure> {
        if self.stage.is_null() || self.property.is_null() {
            return None;
        }
        // SAFETY: shim.h restricts both non-null pointers to immutable,
        // NUL-terminated literals with static lifetime. No driver or frontend
        // string, or pointer into the returned struct, is accepted here.
        let (stage, property) = unsafe {
            (
                std::ffi::CStr::from_ptr(self.stage),
                std::ffi::CStr::from_ptr(self.property),
            )
        };
        Some(super::CapabilityFailure {
            stage: stage.to_str().unwrap_or("unknown").into(),
            property: property.to_str().unwrap_or("unknown"),
            required: self.required,
            available: self.available,
            import_blocker: None,
        })
    }

    pub fn refusal(self, import_check: Self) -> Option<super::CapabilityFailure> {
        let mut failure = self.failure()?;
        if failure.stage == super::CapabilityStage::Mirror {
            failure.import_blocker = import_check.failure().map(|reason| reason.property);
        }
        Some(failure)
    }
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct Profile {
    pub minimum: super::DeviceLimits,
    pub limits: super::DeviceLimits,
    pub negotiated_api: u32,
    pub frontend: u32,
    pub supported: u32,
    pub enabled: u32,
    pub graphics_family: u32,
    pub compute_family: u32,
    pub transfer_family: u32,
    pub compute_on_graphics: u32,
    pub transfer_on_compute: u32,
    pub scale: u32,
    pub small_arithmetic: u32,
    pub subgroup_binning: u32,
    pub ubershader: u32,
    pub synchronous: u32,
    pub async_fallback: u32,
    pub host_block: u32,
    pub host_tile: u32,
    pub subgroup_size: u32,
    pub import_check: Check,
    pub mirror_check: Check,
    pub failure: Check,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct Refusal {
    pub reason: u32,
    pub enumeration_index: u32,
    pub device_name: [c_char; 256],
    pub failure: Check,
    pub import_check: Check,
}

#[repr(C)]
pub(crate) struct Refusals {
    pub total: u32,
    pub selected_index: u32,
    pub entries: [Refusal; MAX_REFUSALS],
}

// The shim calls these functions synchronously. The mutable arguments refer
// to initialized, exclusive outputs for the duration of the callback.
// No policy callback owns or can access a renderer, context or GPU handle.
#[repr(C)]
pub(crate) struct Policy {
    pub rank: extern "C" fn(u32, u32) -> u32,
    pub features: extern "C" fn(u32, u32, u32) -> Check,
    pub choose: extern "C" fn(&mut DeviceInfo, usize, usize, u32, u32, u32) -> Choices,
    pub failed_import: extern "C" fn(&mut Profile, Check),
}

#[repr(C)]
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Choices {
    pub host_block: u32,
    pub host_tile: u32,
    pub async_fallback: u32,
}

// shim.cpp checks the same sizes.
const _: () = {
    assert!(size_of::<Choices>() == 3 * size_of::<u32>());
    assert!(size_of::<Refusal>() == 264 + 2 * size_of::<Check>());
    assert!(size_of::<Refusals>() == 8 + MAX_REFUSALS * size_of::<Refusal>());
    assert!(size_of::<super::DeviceLimits>() == 18 * size_of::<u32>());
    assert!(size_of::<Profile>() == 54 * size_of::<u32>() + 3 * size_of::<Check>());
    assert!(size_of::<DeviceInfo>() == 808 + size_of::<Profile>());
};

impl Refusals {
    pub(crate) fn zeroed() -> Self {
        Self {
            total: 0,
            selected_index: u32::MAX,
            entries: [Refusal {
                reason: 0,
                enumeration_index: 0,
                device_name: [0; 256],
                failure: Check::default(),
                import_check: Check::default(),
            }; MAX_REFUSALS],
        }
    }
}

#[repr(C)]
pub(crate) struct DeviceInfo {
    pub api_version: u32,
    pub driver_version: u32,
    pub vendor_id: u32,
    pub device_id: u32,
    pub device_type: u32,
    pub driver_id: u32,
    pub rdram_imported: u32,
    pub reserved: u32,
    pub import_alignment: u64,
    pub device_name: [c_char; 256],
    pub driver_name: [c_char; 256],
    pub driver_info: [c_char; 256],
    pub profile: Profile,
}

impl DeviceInfo {
    pub(crate) fn zeroed() -> Self {
        Self {
            api_version: 0,
            driver_version: 0,
            vendor_id: 0,
            device_id: 0,
            device_type: 0,
            driver_id: 0,
            rdram_imported: 0,
            reserved: 0,
            import_alignment: 0,
            device_name: [0; 256],
            driver_name: [0; 256],
            driver_info: [0; 256],
            profile: Profile::default(),
        }
    }
}

unsafe extern "C" {
    pub(crate) fn p64_rdp_create(
        policy: &Policy,
        rdram: *mut std::ffi::c_void,
        rdram_size: usize,
        rdram_alignment: usize,
        hidden_rdram_size: usize,
        host_block_mode: u32,
        host_tile_mode: u32,
        scale: u32,
        refuse_mask: u32,
        fail_creation_mask: u32,
        storage_ceiling: u32,
        out: *mut *mut Rdp,
        info: *mut DeviceInfo,
        refusals: *mut Refusals,
    ) -> i32;
    pub(crate) fn p64_rdp_rebuild(
        policy: &Policy,
        rdp: *mut Rdp,
        rdram: *mut std::ffi::c_void,
        rdram_size: usize,
        rdram_alignment: usize,
        hidden_rdram_size: usize,
        host_block_mode: u32,
        host_tile_mode: u32,
        info: *mut DeviceInfo,
    ) -> i32;
    pub(crate) fn p64_rdp_destroy(rdp: *mut Rdp);
    pub(crate) fn p64_rdp_frontend_context_create(
        policy: &Policy,
        instance: *mut c_void,
        gpu: *mut c_void,
        surface: u64,
        get_instance_proc_addr: *const c_void,
        device_extensions: *const *const c_char,
        device_extension_count: u32,
        required_features: *const c_void,
        wrapper: Option<
            unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_void) -> *mut c_void,
        >,
        opaque: *mut c_void,
        out: *mut *mut FrontendContext,
        device: *mut FrontendDevice,
    ) -> i32;
    pub(crate) fn p64_rdp_frontend_context_destroy(frontend: *mut FrontendContext);
    pub(crate) fn p64_rdp_frontend_context_set_queue_lock(
        frontend: *mut FrontendContext,
        lock: QueueLockFn,
        unlock: QueueLockFn,
        lock_handle: *mut c_void,
    );
    pub(crate) fn p64_rdp_test_instance_create(
        out: *mut *mut TestInstance,
        instance: *mut *mut c_void,
        get_instance_proc_addr: *mut *mut c_void,
    ) -> i32;
    pub(crate) fn p64_rdp_test_instance_destroy_device(
        owner: *mut TestInstance,
        device: *mut c_void,
    );
    pub(crate) fn p64_rdp_test_instance_destroy(owner: *mut TestInstance);
    pub(crate) fn p64_rdp_retain_delivered_image(rdp: *const Rdp) -> *mut RetainedImage;
    pub(crate) fn p64_rdp_release_image(held: *mut RetainedImage);
    pub(crate) fn p64_rdp_test_drawing_unwaited(rdp: *const Rdp) -> i32;
    pub(crate) fn p64_rdp_test_read_retained_image(
        held: *mut RetainedImage,
        out: *mut u8,
        capacity: usize,
    ) -> i32;
    pub(crate) fn p64_rdp_create_on_frontend(
        policy: &Policy,
        frontend: *mut FrontendContext,
        rdram: *mut c_void,
        rdram_size: usize,
        rdram_alignment: usize,
        hidden_rdram_size: usize,
        host_block_mode: u32,
        host_tile_mode: u32,
        scale: u32,
        out: *mut *mut Rdp,
        info: *mut DeviceInfo,
    ) -> i32;
    pub(crate) fn p64_rdp_scanout_image(rdp: *mut Rdp, out: *mut Image) -> i32;
    pub(crate) fn p64_rdp_deliver_image(rdp: *mut Rdp, out: *mut Image) -> i32;
    pub(crate) fn p64_rdp_skip_scanout(rdp: *mut Rdp) -> i32;
    pub(crate) fn p64_rdp_enqueue(rdp: *mut Rdp, words: *const u32, num_words: u32) -> i32;
    pub(crate) fn p64_rdp_enqueue_batch(rdp: *mut Rdp, words: *const u32, num_words: u32) -> i32;
    pub(crate) fn p64_rdp_register_thread();
    pub(crate) fn p64_rdp_flush_commands(rdp: *mut Rdp, submit: u8) -> i32;
    pub(crate) fn p64_rdp_begin_host_access(rdp: *mut Rdp) -> i32;
    pub(crate) fn p64_rdp_mark_host_write(rdp: *mut Rdp, offset: usize, size: usize) -> i32;
    pub(crate) fn p64_rdp_mirror_uploads(rdp: *const Rdp, pages: *mut u64) -> i32;
    pub(crate) fn p64_rdp_end_host_access(rdp: *mut Rdp) -> i32;
    pub(crate) fn p64_rdp_read_hidden_rdram(
        rdp: *mut Rdp,
        offset: usize,
        out: *mut u8,
        size: usize,
    ) -> i32;
    pub(crate) fn p64_rdp_write_hidden_rdram(
        rdp: *mut Rdp,
        spans: *const HiddenSpan,
        count: usize,
    ) -> i32;
    pub(crate) fn p64_rdp_read_tmem(rdp: *mut Rdp, out: *mut u8, size: usize) -> i32;
    pub(crate) fn p64_rdp_host_tile_stats(
        rdp: *const Rdp,
        capable: *mut u32,
        copied: *mut u64,
    ) -> i32;
    pub(crate) fn p64_rdp_host_block_stats(
        rdp: *const Rdp,
        capable: *mut u32,
        copied: *mut u64,
    ) -> i32;
    pub(crate) fn p64_rdp_reused_scratch_buffers(rdp: *const Rdp, reused: *mut u32) -> i32;
    pub(crate) fn p64_rdp_set_pass_budget(rdp: *mut Rdp, passes: u64) -> i32;
    pub(crate) fn p64_rdp_pass_budget_stats(
        rdp: *const Rdp,
        passes: *mut u64,
        rotations: *mut u64,
    ) -> i32;
    pub(crate) fn p64_rdp_read_continuation(rdp: *mut Rdp, out: *mut crate::Continuation) -> i32;
    pub(crate) fn p64_rdp_set_continuation(rdp: *mut Rdp, state: *const crate::Continuation)
    -> i32;
    pub(crate) fn p64_rdp_set_vi_register(rdp: *mut Rdp, reg: u32, value: u32) -> i32;
    pub(crate) fn p64_rdp_set_vi_gamma_dither(rdp: *mut Rdp, enabled: i32);
    pub(crate) fn p64_rdp_prepare_pipelines(rdp: *mut Rdp) -> i32;
    pub(crate) fn p64_rdp_stop_compiler(rdp: *mut Rdp);
    pub(crate) fn p64_rdp_rotate_frame_context(rdp: *mut Rdp) -> i32;
    pub(crate) fn p64_rdp_repeat_scanout(rdp: *mut Rdp) -> i32;
    pub(crate) fn p64_rdp_scanout(
        rdp: *mut Rdp,
        out_rgba: *mut u8,
        capacity: usize,
        width: *mut u32,
        height: *mut u32,
    ) -> i32;
    pub(crate) fn p64_rdp_scanout_pending(
        rdp: *mut Rdp,
        out: *mut *mut PendingScanout,
        width: *mut u32,
        height: *mut u32,
    ) -> i32;
    pub(crate) fn p64_rdp_read_pending_scanout(
        pending: *mut PendingScanout,
        out_rgba: *mut u8,
        capacity: usize,
    ) -> i32;
    pub(crate) fn p64_rdp_free_pending_scanout(pending: *mut PendingScanout);
    #[cfg(test)]
    pub(crate) fn p64_rdp_fail_pending_scanout(rdp: *mut Rdp);
}
