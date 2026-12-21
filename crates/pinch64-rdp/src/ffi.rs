// SPDX-License-Identifier: GPL-3.0-or-later

//! Declarations matching `native/shim.h`. Safety obligations are stated there
//! and at each call site in `lib.rs`.

use std::ffi::{c_char, c_void};

pub(crate) const OK: i32 = 0;
pub(crate) const LOADER_UNAVAILABLE: i32 = 1;
pub(crate) const NO_DEVICE: i32 = 2;
pub(crate) const DEVICE_UNSUPPORTED: i32 = 3;
pub(crate) const ALLOCATION_FAILED: i32 = 4;
pub(crate) const INVALID_ARGUMENT: i32 = 6;

#[repr(C)]
pub(crate) struct Rdp {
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

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct Refusal {
    pub reason: u32,
    pub enumeration_index: u32,
    pub device_name: [c_char; 256],
}

#[repr(C)]
pub(crate) struct Refusals {
    pub total: u32,
    pub selected_index: u32,
    pub entries: [Refusal; MAX_REFUSALS],
}

// shim.cpp checks the same sizes.
const _: () =
    assert!(std::mem::size_of::<Refusal>() == 264 && std::mem::size_of::<Refusals>() == 2120);

impl Refusals {
    pub(crate) fn zeroed() -> Self {
        Self {
            total: 0,
            selected_index: u32::MAX,
            entries: [Refusal {
                reason: 0,
                enumeration_index: 0,
                device_name: [0; 256],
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
        }
    }
}

unsafe extern "C" {
    pub(crate) fn p64_rdp_create(
        rdram: *mut std::ffi::c_void,
        rdram_size: usize,
        rdram_alignment: usize,
        hidden_rdram_size: usize,
        host_block_mode: u32,
        host_tile_mode: u32,
        scale: u32,
        refuse_mask: u32,
        fail_creation_mask: u32,
        out: *mut *mut Rdp,
        info: *mut DeviceInfo,
        refusals: *mut Refusals,
    ) -> i32;
    pub(crate) fn p64_rdp_rebuild(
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
    #[cfg(test)]
    pub(crate) fn p64_rdp_test_read_retained_image(
        held: *mut RetainedImage,
        out: *mut u8,
        capacity: usize,
    ) -> i32;
    pub(crate) fn p64_rdp_create_on_frontend(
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
    pub(crate) fn p64_rdp_flush_commands(rdp: *mut Rdp, submit: u8) -> i32;
    pub(crate) fn p64_rdp_begin_host_access(rdp: *mut Rdp) -> i32;
    pub(crate) fn p64_rdp_end_host_access(rdp: *mut Rdp) -> i32;
    pub(crate) fn p64_rdp_read_hidden_rdram(
        rdp: *mut Rdp,
        offset: usize,
        out: *mut u8,
        size: usize,
    ) -> i32;
    pub(crate) fn p64_rdp_write_hidden_rdram(
        rdp: *mut Rdp,
        offset: usize,
        input: *const u8,
        size: usize,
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
    pub(crate) fn p64_rdp_rotate_frame_context(rdp: *mut Rdp) -> i32;
    pub(crate) fn p64_rdp_repeat_scanout(rdp: *mut Rdp) -> i32;
    pub(crate) fn p64_rdp_scanout(
        rdp: *mut Rdp,
        out_rgba: *mut u8,
        capacity: usize,
        width: *mut u32,
        height: *mut u32,
    ) -> i32;
}
