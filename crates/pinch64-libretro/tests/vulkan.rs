// SPDX-License-Identifier: GPL-3.0-or-later

//! The core's Vulkan hardware context (M3-06, #33) against a fake frontend.
//!
//! Commands, structures and their order follow `libretro.h` and
//! `libretro_vulkan.h` at libretro-common `ae22debd`: the core sets
//! `RETRO_HW_CONTEXT_VULKAN` and its negotiation interface at load; the
//! frontend calls `create_device` on its instance, then `context_reset`, where
//! the core reads `GET_HW_RENDER_INTERFACE`; each frame is `set_image` and
//! `RETRO_HW_FRAME_BUFFER_VALID`, or a NULL dupe; `context_destroy` comes
//! before the frontend destroys the device. CI runs this on lavapipe.
#![cfg(feature = "rdp")]

use std::ffi::{c_char, c_uint, c_void};
use std::sync::Mutex;

// Links the core's entry points.
use pinch64_libretro as _;

unsafe extern "C" {
    fn retro_set_environment(callback: Option<unsafe extern "C" fn(c_uint, *mut c_void) -> bool>);
    fn retro_set_video_refresh(
        callback: Option<unsafe extern "C" fn(*const c_void, c_uint, c_uint, usize)>,
    );
    fn retro_set_audio_sample_batch(
        callback: Option<unsafe extern "C" fn(*const i16, usize) -> usize>,
    );
    fn retro_set_input_poll(callback: Option<unsafe extern "C" fn()>);
    fn retro_set_input_state(
        callback: Option<unsafe extern "C" fn(c_uint, c_uint, c_uint, c_uint) -> i16>,
    );
    fn retro_init();
    fn retro_deinit();
    fn retro_load_game(game: *const GameInfo) -> bool;
    fn retro_unload_game();
    fn retro_run();
    fn retro_reset();
    // pinch64-rdp's stand-in for a frontend's instance (native/shim.h).
    fn p64_rdp_test_instance_create(
        out: *mut *mut c_void,
        instance: *mut *mut c_void,
        get_instance_proc_addr: *mut *mut c_void,
    ) -> i32;
    fn p64_rdp_test_instance_destroy_device(owner: *mut c_void, device: *mut c_void);
    fn p64_rdp_test_instance_destroy(owner: *mut c_void);
}

const SET_PIXEL_FORMAT: c_uint = 10;
const SET_HW_RENDER: c_uint = 14;
const GET_HW_RENDER_INTERFACE: c_uint = 41 | 0x10000;
const SET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE: c_uint = 43 | 0x10000;
const GET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_SUPPORT: c_uint = 73 | 0x10000;
const HW_CONTEXT_VULKAN: c_uint = 6;
const HW_RENDER_INTERFACE_VULKAN: c_uint = 0;
const NEGOTIATION_INTERFACE_VULKAN: c_uint = 0;
const HW_FRAME_BUFFER_VALID: usize = usize::MAX;
/// `VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL`.
const SHADER_READ_ONLY_OPTIMAL: u32 = 5;

/// `struct retro_game_info`.
#[repr(C)]
struct GameInfo {
    path: *const c_char,
    data: *const c_void,
    size: usize,
    meta: *const c_char,
}

/// `struct retro_hw_render_callback`.
#[repr(C)]
#[derive(Clone, Copy)]
struct HwRenderCallback {
    context_type: c_uint,
    context_reset: Option<unsafe extern "C" fn()>,
    get_current_framebuffer: Option<unsafe extern "C" fn() -> usize>,
    get_proc_address: *const c_void,
    depth: bool,
    stencil: bool,
    bottom_left_origin: bool,
    version_major: c_uint,
    version_minor: c_uint,
    cache_context: bool,
    context_destroy: Option<unsafe extern "C" fn()>,
    debug_context: bool,
}

/// `struct retro_hw_render_context_negotiation_interface`.
#[repr(C)]
struct NegotiationSupport {
    interface_type: c_uint,
    interface_version: c_uint,
}

/// `struct retro_vulkan_context`.
#[repr(C)]
#[derive(Debug)]
struct VulkanContext {
    gpu: *mut c_void,
    device: *mut c_void,
    queue: *mut c_void,
    queue_family_index: u32,
    presentation_queue: *mut c_void,
    presentation_queue_family_index: u32,
}

type CreateDevice = unsafe extern "C" fn(
    *mut VulkanContext,
    *mut c_void,
    *mut c_void,
    u64,
    *mut c_void,
    *mut *const c_char,
    c_uint,
    *mut *const c_char,
    c_uint,
    *const c_void,
) -> bool;

/// `VkApplicationInfo`, as far as the test reads it.
#[repr(C)]
struct ApplicationInfo {
    s_type: u32,
    next: *const c_void,
    name: *const c_char,
    version: u32,
    engine: *const c_char,
    engine_version: u32,
    api_version: u32,
}

/// `struct retro_hw_render_context_negotiation_interface_vulkan`, version 1.
#[repr(C)]
struct Negotiation {
    interface_type: c_uint,
    interface_version: c_uint,
    get_application_info: Option<unsafe extern "C" fn() -> *const ApplicationInfo>,
    create_device: Option<CreateDevice>,
    destroy_device: Option<unsafe extern "C" fn()>,
}

/// `struct retro_vulkan_image`: a `VkImageViewCreateInfo` (80 bytes on
/// 64-bit hosts) between the view and the layout.
#[repr(C)]
struct VulkanImage {
    image_view: u64,
    image_layout: u32,
    create_info: ImageViewCreateInfo,
}

/// `VkImageViewCreateInfo`.
#[repr(C)]
struct ImageViewCreateInfo {
    s_type: u32,
    next: *const c_void,
    flags: u32,
    image: u64,
    view_type: u32,
    format: u32,
    components: [u32; 4],
    subresource_range: [u32; 5],
}

type SetImage = unsafe extern "C" fn(*mut c_void, *const VulkanImage, u32, *const u64, u32);
type GetSyncIndex = unsafe extern "C" fn(*mut c_void) -> u32;
type QueueLock = unsafe extern "C" fn(*mut c_void);

/// `struct retro_hw_render_interface_vulkan`, version 5.
#[repr(C)]
struct HwRenderInterface {
    interface_type: c_uint,
    interface_version: c_uint,
    handle: *mut c_void,
    instance: *mut c_void,
    gpu: *mut c_void,
    device: *mut c_void,
    get_device_proc_addr: *const c_void,
    get_instance_proc_addr: *mut c_void,
    queue: *mut c_void,
    queue_index: c_uint,
    set_image: Option<SetImage>,
    get_sync_index: Option<GetSyncIndex>,
    get_sync_index_mask: Option<GetSyncIndex>,
    set_command_buffers: *const c_void,
    wait_sync_index: Option<unsafe extern "C" fn(*mut c_void)>,
    lock_queue: Option<QueueLock>,
    unlock_queue: Option<QueueLock>,
    set_signal_semaphore: *const c_void,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Frame {
    Dupe,
    Hardware(c_uint, c_uint),
    Software,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SyncCall {
    Mask(u32),
    Index(u32),
    Wait(u32),
    SetImage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QueueCall {
    Lock,
    Unlock,
    ReplacementLock,
    ReplacementUnlock,
}

/// The fake frontend's answers and records.
struct Frontend {
    /// The answer to the negotiation support query, if any.
    support: Option<c_uint>,
    accept_hw_render: bool,
    callback: Option<HwRenderCallback>,
    negotiation: *const Negotiation,
    interface: Option<Box<HwRenderInterface>>,
    frames: Vec<Frame>,
    /// Image, view and layout of each `set_image`.
    images: Vec<(u64, u64, u32)>,
    sync_index: u32,
    sync_mask: u32,
    /// Calls in order and whether the frontend queue lock was held.
    sync_calls: Vec<(SyncCall, bool)>,
    locked: i32,
    queue_calls: Vec<QueueCall>,
    /// Stereo frames passed to the audio callback.
    audio_frames: usize,
}

impl Frontend {
    fn record_sync_call(&mut self, call: SyncCall) {
        self.sync_calls.push((call, self.locked != 0));
    }

    fn locks(&self) -> usize {
        self.queue_calls
            .iter()
            .filter(|&&call| call == QueueCall::Lock)
            .count()
    }
}

// SAFETY: the tests run one core at a time under `TURN`.
unsafe impl Send for Frontend {}

static TURN: Mutex<()> = Mutex::new(());
static FRONTEND: Mutex<Frontend> = Mutex::new(Frontend {
    support: None,
    accept_hw_render: false,
    callback: None,
    negotiation: std::ptr::null(),
    interface: None,
    frames: Vec::new(),
    images: Vec::new(),
    sync_index: 0,
    sync_mask: 1,
    sync_calls: Vec::new(),
    locked: 0,
    queue_calls: Vec::new(),
    audio_frames: 0,
});

fn frontend() -> std::sync::MutexGuard<'static, Frontend> {
    FRONTEND.lock().unwrap()
}

unsafe extern "C" fn environment(command: c_uint, data: *mut c_void) -> bool {
    let mut frontend = frontend();
    match command {
        SET_PIXEL_FORMAT => true,
        GET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_SUPPORT => {
            let Some(version) = frontend.support else {
                return false;
            };
            // SAFETY: the core passes a writable support structure.
            let support = unsafe { &mut *data.cast::<NegotiationSupport>() };
            assert_eq!(support.interface_type, NEGOTIATION_INTERFACE_VULKAN);
            support.interface_version = version;
            true
        }
        SET_HW_RENDER => {
            // SAFETY: the core passes a valid callback structure.
            let callback = unsafe { *data.cast::<HwRenderCallback>() };
            assert_eq!(callback.context_type, HW_CONTEXT_VULKAN);
            assert!(frontend.support != Some(0), "asked without negotiation");
            frontend.callback = Some(callback);
            frontend.accept_hw_render
        }
        SET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE => {
            frontend.negotiation = data.cast();
            true
        }
        GET_HW_RENDER_INTERFACE => {
            let Some(interface) = frontend.interface.as_deref() else {
                return false;
            };
            // SAFETY: the core passes writable storage for the pointer; the
            // boxed interface stays until after context_destroy.
            unsafe { *data.cast::<*const HwRenderInterface>() = interface };
            true
        }
        _ => false,
    }
}

unsafe extern "C" fn video(data: *const c_void, width: c_uint, height: c_uint, _: usize) {
    let frame = match data as usize {
        0 => Frame::Dupe,
        HW_FRAME_BUFFER_VALID => Frame::Hardware(width, height),
        _ => Frame::Software,
    };
    frontend().frames.push(frame);
}

unsafe extern "C" fn set_image(
    _: *mut c_void,
    image: *const VulkanImage,
    semaphores: u32,
    _: *const u64,
    family: u32,
) {
    assert_eq!((semaphores, family), (0, !0));
    // SAFETY: the core passes an image description valid for the call.
    let image = unsafe { &*image };
    assert_eq!(image.create_info.image != 0, image.image_view != 0);
    let mut frontend = frontend();
    frontend.record_sync_call(SyncCall::SetImage);
    frontend.images.push((
        image.create_info.image,
        image.image_view,
        image.image_layout,
    ));
}

unsafe extern "C" fn get_sync_index(_: *mut c_void) -> u32 {
    let mut frontend = frontend();
    let index = frontend.sync_index;
    frontend.record_sync_call(SyncCall::Index(index));
    index
}

unsafe extern "C" fn get_sync_index_mask(_: *mut c_void) -> u32 {
    let mut frontend = frontend();
    let mask = frontend.sync_mask;
    frontend.record_sync_call(SyncCall::Mask(mask));
    mask
}

unsafe extern "C" fn wait_sync_index(_: *mut c_void) {
    let mut frontend = frontend();
    let index = frontend.sync_index;
    frontend.record_sync_call(SyncCall::Wait(index));
}

/// The queue lock: exclusive, as a frontend's is, and not recursive.
static QUEUE: (Mutex<Option<std::thread::ThreadId>>, std::sync::Condvar) =
    (Mutex::new(None), std::sync::Condvar::new());

unsafe extern "C" fn lock_queue(_: *mut c_void) {
    acquire_queue(QueueCall::Lock);
}

unsafe extern "C" fn unlock_queue(_: *mut c_void) {
    release_queue(QueueCall::Unlock);
}

unsafe extern "C" fn lock_replacement_queue(_: *mut c_void) {
    acquire_queue(QueueCall::ReplacementLock);
}

unsafe extern "C" fn unlock_replacement_queue(_: *mut c_void) {
    release_queue(QueueCall::ReplacementUnlock);
}

fn acquire_queue(call: QueueCall) {
    let me = std::thread::current().id();
    let mut holder = QUEUE.0.lock().unwrap();
    assert_ne!(*holder, Some(me), "the queue lock is not recursive");
    while holder.is_some() {
        holder = QUEUE.1.wait(holder).unwrap();
    }
    *holder = Some(me);
    drop(holder);
    let mut frontend = frontend();
    frontend.locked += 1;
    frontend.queue_calls.push(call);
}

fn release_queue(call: QueueCall) {
    {
        let mut frontend = frontend();
        frontend.locked -= 1;
        frontend.queue_calls.push(call);
    }
    *QUEUE.0.lock().unwrap() = None;
    QUEUE.1.notify_one();
}

unsafe extern "C" fn audio(_: *const i16, frames: usize) -> usize {
    frontend().audio_frames += frames;
    frames
}

unsafe extern "C" fn poll() {}

unsafe extern "C" fn input(_: c_uint, _: c_uint, _: c_uint, _: c_uint) -> i16 {
    0
}

/// A guest that fills its 640-pixel RGBA16 framebuffer red with one RDP
/// list and shows it with an NTSC VI (formats as in pinch64-host's restore
/// tests). It either blanks the VI after a number of visible fields or
/// keeps the AI queue fed with two stereo samples so the fields pass audio.
fn image(blank_after: Option<u16>) -> Vec<u8> {
    const SEGMENT: u32 = 0x400;
    const LIST: u32 = 0x900;
    const PCM: u32 = 0xa00;
    const FRAMEBUFFER: u32 = 0x0010_0000;
    fn store(code: &mut Vec<u32>, register: u32, value: u32) {
        code.extend([
            0x3c09_0000 | value >> 16,
            0x3529_0000 | value & 0xffff,
            0xad09_0000 | register,
        ]);
    }
    let mut code = vec![0x3c08_a410]; // t0 = DPC
    store(&mut code, 0, LIST);
    store(&mut code, 4, LIST + 48);
    code.push(0x3c08_a440); // t0 = VI
    for (register, value) in [
        (0x04, FRAMEBUFFER),
        (0x08, 640),
        (0x14, 0x03e5_2239),
        (0x18, 0x020d),
        (0x1c, 0x0c15),
        (0x20, 0x0c15_0c15),
        (0x24, 0x006c_02ec),
        (0x28, 0x0025_01ff),
        (0x2c, 0x000e_0204),
        (0x30, 0x400),
        (0x34, 0x400),
        (0x00, 0x3302),
    ] {
        store(&mut code, register, value);
    }
    if let Some(fields) = blank_after {
        // Bit 8 of VI_CURRENT rises once per field, after visible scanout
        // has begun. Wait for its rise and fall before counting each field.
        code.extend([
            0x240a_0000 | u32::from(fields), // li t2, fields
            0x8d09_0010,                     // high: lw t1, VI_CURRENT
            0x3129_0100,                     // andi t1, t1, 0x100
            0x1120_fffd,                     // beqz t1, high
            0,
            0x8d09_0010, // low: lw t1, VI_CURRENT
            0x3129_0100, // andi t1, t1, 0x100
            0x1520_fffd, // bnez t1, low
            0,
            0x254a_ffff, // addiu t2, t2, -1
            0x1540_fff6, // bnez t2, high
            0,
            0xad00_0000, // sw zero, VI_CONTROL
            0x1000_ffff, // idle: b idle
            0,
        ]);
    } else {
        code.push(0x3c08_a450); // t0 = AI
        for (register, value) in [(0x10, 1520), (0x14, 15), (0x08, 1)] {
            store(&mut code, register, value); // DACRATE, BITRATE, CONTROL
        }
        code.extend([
            0x8d09_000c, // loop: lw t1, AI_STATUS
            0x0520_fffe, // bltz t1, loop (FULL)
            0,
        ]);
        store(&mut code, 0x00, PCM);
        store(&mut code, 0x04, 8);
        code.extend([0x1000_fff6, 0]); // b loop
    }
    code.resize(((LIST - SEGMENT) / 4) as usize, 0);
    code.extend([
        0x3f10_027f,
        FRAMEBUFFER,
        0x2d00_0000,
        0x009f_c3c0,
        0x2f30_0000,
        0,
        0x3700_0000,
        0xf801_f801,
        0x369f_c3bc,
        0,
        0x2900_0000,
        0,
    ]);
    code.resize(((PCM - SEGMENT) / 4) as usize, 0);
    code.extend([0x0064_ff9c, 0x0065_ff9b]);
    let mut rom =
        include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
    rom[0x10..0x14].copy_from_slice(&(4 * code.len() as u32).to_be_bytes());
    rom.extend(code.into_iter().flat_map(u32::to_be_bytes));
    rom
}

/// The core loaded behind the fake frontend; unloaded on drop.
struct Core {
    _turn: std::sync::MutexGuard<'static, ()>,
}

impl Core {
    fn load(support: Option<c_uint>, accept_hw_render: bool) -> Self {
        Self::load_rom(support, accept_hw_render, &image(None))
    }

    fn load_rom(support: Option<c_uint>, accept_hw_render: bool, rom: &[u8]) -> Self {
        let turn = TURN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        {
            let mut frontend = frontend();
            *frontend = Frontend {
                support,
                accept_hw_render,
                callback: None,
                negotiation: std::ptr::null(),
                interface: None,
                frames: Vec::new(),
                images: Vec::new(),
                sync_index: 0,
                sync_mask: 1,
                sync_calls: Vec::new(),
                locked: 0,
                queue_calls: Vec::new(),
                audio_frames: 0,
            };
        }
        let game = GameInfo {
            path: std::ptr::null(),
            data: rom.as_ptr().cast(),
            size: rom.len(),
            meta: std::ptr::null(),
        };
        // SAFETY: the callbacks keep libretro's signatures; `game` outlives the load.
        unsafe {
            retro_set_environment(Some(environment));
            retro_set_video_refresh(Some(video));
            retro_set_audio_sample_batch(Some(audio));
            retro_set_input_poll(Some(poll));
            retro_set_input_state(Some(input));
            retro_init();
            assert!(retro_load_game(&game));
        }
        Self { _turn: turn }
    }

    fn run(&self, times: usize) -> Vec<Frame> {
        for _ in 0..times {
            // SAFETY: content is loaded.
            unsafe { retro_run() };
        }
        std::mem::take(&mut frontend().frames)
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        // SAFETY: content is loaded.
        unsafe {
            retro_unload_game();
            retro_deinit();
        }
    }
}

/// A frontend's instance and the device it negotiated with the core.
struct Instance {
    owner: *mut c_void,
    instance: *mut c_void,
    lookup: *mut c_void,
    device: Option<VulkanContext>,
    _previous_interface: Option<Box<HwRenderInterface>>,
}

impl Instance {
    fn new() -> Self {
        let mut instance = Self {
            owner: std::ptr::null_mut(),
            instance: std::ptr::null_mut(),
            lookup: std::ptr::null_mut(),
            device: None,
            _previous_interface: None,
        };
        // SAFETY: valid out-pointers.
        let status = unsafe {
            p64_rdp_test_instance_create(
                &mut instance.owner,
                &mut instance.instance,
                &mut instance.lookup,
            )
        };
        assert_eq!(status, 0, "a Vulkan instance");
        instance
    }

    /// Negotiate a device as a frontend does before `context_reset`.
    fn negotiate(&mut self) {
        self.negotiate_for(None);
    }

    /// As [`Self::negotiate`], with `device` in the interface instead of the
    /// negotiated one when given.
    fn negotiate_for(&mut self, device: Option<*mut c_void>) {
        let negotiation = frontend().negotiation;
        assert!(!negotiation.is_null(), "the core offers negotiation");
        // SAFETY: the core's negotiation interface is static.
        let negotiation = unsafe { &*negotiation };
        assert_eq!(
            (negotiation.interface_type, negotiation.interface_version),
            (NEGOTIATION_INTERFACE_VULKAN, 1)
        );
        // SAFETY: the core's application info is static.
        let application = unsafe { &*(negotiation.get_application_info.unwrap())() };
        assert!(application.api_version >= (1 << 22 | 1 << 12), "Vulkan 1.1");
        let mut context = VulkanContext {
            gpu: std::ptr::null_mut(),
            device: std::ptr::null_mut(),
            queue: std::ptr::null_mut(),
            queue_family_index: 0,
            presentation_queue: std::ptr::null_mut(),
            presentation_queue_family_index: 0,
        };
        // SAFETY: a live instance created through `lookup`, with no surface,
        // extensions, layers or features.
        let created = unsafe {
            (negotiation.create_device.unwrap())(
                &mut context,
                self.instance,
                std::ptr::null_mut(),
                0,
                self.lookup,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            )
        };
        assert!(created);
        assert!(!context.gpu.is_null() && !context.device.is_null() && !context.queue.is_null());
        assert_eq!(context.presentation_queue, context.queue);
        let interface = HwRenderInterface {
            interface_type: HW_RENDER_INTERFACE_VULKAN,
            interface_version: 5,
            handle: std::ptr::null_mut(),
            instance: self.instance,
            gpu: context.gpu,
            device: device.unwrap_or(context.device),
            get_device_proc_addr: std::ptr::null(),
            get_instance_proc_addr: self.lookup,
            queue: context.queue,
            queue_index: context.queue_family_index,
            set_image: Some(set_image),
            get_sync_index: Some(get_sync_index),
            get_sync_index_mask: Some(get_sync_index_mask),
            set_command_buffers: std::ptr::null(),
            wait_sync_index: Some(wait_sync_index),
            lock_queue: Some(lock_queue),
            unlock_queue: Some(unlock_queue),
            set_signal_semaphore: std::ptr::null(),
        };
        frontend().interface = Some(Box::new(interface));
        self.device = Some(context);
    }

    fn replace_queue_callbacks(&mut self) {
        let mut frontend = frontend();
        let previous = frontend.interface.take().unwrap();
        frontend.interface = Some(Box::new(HwRenderInterface {
            lock_queue: Some(lock_replacement_queue),
            unlock_queue: Some(unlock_replacement_queue),
            ..*previous
        }));
        // Keep the previous callback table valid through teardown even if
        // the core mistakenly retains its pointer.
        self._previous_interface = Some(previous);
    }

    fn wait_idle(&self) {
        type VulkanFunction = unsafe extern "system" fn();
        type GetInstanceProcAddr =
            unsafe extern "system" fn(*mut c_void, *const c_char) -> Option<VulkanFunction>;

        let device = self.device.as_ref().unwrap().device;
        // SAFETY: `lookup` is vkGetInstanceProcAddr for this live instance.
        let lookup: GetInstanceProcAddr = unsafe { std::mem::transmute(self.lookup) };
        // SAFETY: the live instance and static command name are valid inputs.
        let wait = unsafe { lookup(self.instance, c"vkDeviceWaitIdle".as_ptr()) }.unwrap();
        // SAFETY: the named Vulkan command has this signature.
        let wait: unsafe extern "system" fn(*mut c_void) -> i32 =
            unsafe { std::mem::transmute(wait) };
        // SAFETY: the device is live and the frontend's lock excludes core
        // submissions during the call.
        let status = unsafe {
            lock_queue(std::ptr::null_mut());
            let status = wait(device);
            unlock_queue(std::ptr::null_mut());
            status
        };
        assert_eq!(status, 0, "the frontend waits for its Vulkan device");
    }

    /// Destroy the frontend's context: `context_destroy`, then the device.
    fn destroy_context(&mut self) {
        let destroy = frontend().callback.unwrap().context_destroy.unwrap();
        // SAFETY: the core's callback, outside retro_run.
        unsafe { destroy() };
        frontend().interface = None;
        if let Some(device) = self.device.take() {
            // SAFETY: the device was created on this instance, and the core
            // released it at context_destroy.
            unsafe { p64_rdp_test_instance_destroy_device(self.owner, device.device) };
        }
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        if std::thread::panicking() && self.device.is_some() {
            self.destroy_context();
        }
        assert!(self.device.is_none(), "destroy the context first");
        // SAFETY: created in `new`; no device remains.
        unsafe { p64_rdp_test_instance_destroy(self.owner) };
    }
}

fn context_reset() {
    let reset = frontend().callback.unwrap().context_reset.unwrap();
    // SAFETY: the core's callback, outside retro_run.
    unsafe { reset() };
}

fn hardware_images(frames: &[Frame]) -> Vec<(u64, u64, u32)> {
    let images = std::mem::take(&mut frontend().images);
    // Blank fields before the guest programs VI are dupes.
    let hardware = frames.iter().filter(|&&frame| frame != Frame::Dupe);
    assert!(
        hardware
            .clone()
            .all(|&frame| frame == Frame::Hardware(640, 240)),
        "{frames:?}"
    );
    assert_eq!(hardware.count(), images.len(), "{frames:?}");
    for &(image, view, layout) in &images {
        assert!(image != 0 && view != 0);
        assert_eq!(layout, SHADER_READ_ONLY_OPTIMAL);
    }
    images
}

fn assert_only_replacement_queue_calls() {
    let (calls, locked) = {
        let mut frontend = frontend();
        (std::mem::take(&mut frontend.queue_calls), frontend.locked)
    };
    assert!(!calls.is_empty(), "the replacement callbacks were used");
    assert!(
        calls
            .chunks(2)
            .all(|pair| { pair == [QueueCall::ReplacementLock, QueueCall::ReplacementUnlock] }),
        "expected only the replacement lock and unlock: {calls:?}"
    );
    assert_eq!(locked, 0, "the replacement queue is unlocked");
}

#[test]
fn a_frontend_that_cannot_negotiate_keeps_software_video() {
    let core = Core::load(Some(0), true);
    assert!(
        frontend().callback.is_none(),
        "no hardware context requested"
    );
    let frames = core.run(4);
    assert_eq!(frames.len(), 4);
    assert!(frames.iter().all(|&frame| frame == Frame::Software));
}

#[test]
fn a_refused_hardware_context_keeps_software_video() {
    let core = Core::load(None, false);
    assert!(frontend().callback.is_some());
    let frames = core.run(4);
    assert!(frames.iter().all(|&frame| frame == Frame::Software));
}

#[test]
fn a_hardware_context_without_a_device_sends_only_dupes() {
    let core = Core::load(Some(1), true);
    let frames = core.run(4);
    assert_eq!(frames.len(), 4);
    assert!(
        frames.iter().all(|&frame| frame == Frame::Dupe),
        "{frames:?}"
    );
}

#[test]
fn negotiated_device_images_reach_the_frontend_across_context_loss() {
    let core = Core::load(Some(1), true);
    let mut instance = Instance::new();
    instance.negotiate();
    context_reset();

    let shown = |frames: &[Frame]| {
        assert!(!hardware_images(frames).is_empty(), "{frames:?}");
    };
    let first = core.run(4);
    shown(&first);
    assert!(frontend().audio_frames > 0, "the guest passes audio");
    {
        let frontend = frontend();
        assert!(frontend.locks() > 0 && frontend.locked == 0);
    }

    // RetroArch's reinit, such as a fullscreen toggle: a new device.
    instance.destroy_context();
    instance.negotiate();
    context_reset();
    shown(&core.run(4));

    // A reset, then a lost context before the next field, then a new one.
    // SAFETY: content is loaded.
    unsafe { retro_reset() };
    instance.destroy_context();
    frontend().audio_frames = 0;
    assert_eq!(core.run(2), [Frame::Dupe; 2], "no new video while detached");
    assert_eq!(frontend().audio_frames, 0, "the guest waits for a context");
    instance.negotiate();
    context_reset();
    shown(&core.run(4));

    // A context whose interface names another device is not used: the
    // renderer runs on the core's own device, without video.
    instance.destroy_context();
    instance.negotiate_for(Some(std::ptr::dangling_mut()));
    context_reset();
    frontend().audio_frames = 0;
    assert_eq!(core.run(2), [Frame::Dupe; 2]);
    assert!(frontend().images.is_empty());
    assert!(frontend().audio_frames > 0, "the guest runs");
    // A frontend that then fails to negotiate keeps that renderer; the next
    // usable context gets images again. Destroying a context no renderer
    // used still waits for its device under the frontend's queue lock.
    let locks = frontend().locks();
    instance.destroy_context();
    assert!(frontend().locks() > locks);
    frontend().interface = None;
    context_reset();
    frontend().audio_frames = 0;
    assert_eq!(core.run(2), [Frame::Dupe; 2]);
    assert!(frontend().audio_frames > 0, "the guest runs");
    instance.negotiate();
    context_reset();
    shown(&core.run(4));

    // Without the wait callback a deferred frontend cannot safely take
    // images. It still owns a device whose teardown needs the queue lock.
    instance.destroy_context();
    instance.negotiate();
    frontend().interface.as_mut().unwrap().wait_sync_index = None;
    context_reset();
    assert_eq!(core.run(2), [Frame::Dupe; 2]);
    let locks = frontend().locks();
    // RetroArch destroys the context before unloading.
    instance.destroy_context();
    assert!(frontend().locks() > locks);
    drop(core);
}

#[test]
fn same_device_context_reset_replaces_queue_callbacks() {
    let core = Core::load(Some(1), true);
    let mut instance = Instance::new();
    instance.negotiate();
    context_reset();
    assert!(!hardware_images(&core.run(4)).is_empty());
    assert!(frontend().locks() > 0);

    instance.wait_idle();
    frontend().queue_calls.clear();
    instance.replace_queue_callbacks();
    context_reset();
    let images = hardware_images(&core.run(4));
    assert!(
        images.windows(2).any(|pair| pair[0] != pair[1]),
        "the same device presents fresh images with the replacement callbacks"
    );
    assert_only_replacement_queue_calls();
    instance.destroy_context();
    assert_only_replacement_queue_calls();
}

#[test]
fn repeated_device_negotiation_abandons_the_old_context() {
    const CHILD: &str = "PINCH64_TEST_REPEATED_VULKAN_NEGOTIATION";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "repeated_device_negotiation_abandons_the_old_context",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .expect("start the isolated Vulkan test");
        assert!(
            output.status.success(),
            "isolated Vulkan test exited with {}\n{}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    let core = Core::load(Some(1), true);
    // The old device and its instance must stay alive even on a failed
    // assertion. The subprocess exit reclaims the deliberately abandoned
    // Vulkan objects without interfering with other tests.
    let mut instance = std::mem::ManuallyDrop::new(Instance::new());
    instance.negotiate();
    context_reset();
    assert!(!hardware_images(&core.run(4)).is_empty());
    assert!(frontend().locks() > 0);
    instance.wait_idle();

    frontend().queue_calls.clear();
    let previous_device = instance.device.as_ref().unwrap().device;
    std::mem::forget(frontend().interface.take().unwrap());
    instance.negotiate();
    assert_ne!(instance.device.as_ref().unwrap().device, previous_device);
    instance.replace_queue_callbacks();
    context_reset();
    // The old renderer's continuation may be unavailable. A frontend can
    // get dupes until the next guest reset, then it needs fresh scanouts.
    let before_reset = core.run(2);
    assert_eq!(before_reset.len(), 2);
    drop(hardware_images(&before_reset));
    // SAFETY: content is loaded and the replacement context is current.
    unsafe { retro_reset() };
    let images = hardware_images(&core.run(4));
    assert!(
        images.windows(2).any(|pair| pair[0] != pair[1]),
        "the guest reset presents fresh images on the replacement device"
    );
    instance.destroy_context();
    drop(core);
    assert_only_replacement_queue_calls();
}

#[test]
fn presentations_wait_for_the_current_sparse_sync_index() {
    const INITIAL_MASK: u32 = (1 << 3) | (1 << 11) | (1 << 17) | (1 << 29);
    const CHANGED_MASK: u32 = (1 << 5) | (1 << 11) | (1 << 31);

    let core = Core::load_rom(Some(1), true, &image(Some(8)));
    let mut instance = Instance::new();
    {
        let mut frontend = frontend();
        frontend.sync_mask = INITIAL_MASK;
        frontend.sync_index = 3;
    }
    instance.negotiate();
    context_reset();

    let run = |mask, index| {
        {
            let mut frontend = frontend();
            frontend.sync_mask = mask;
            frontend.sync_index = index;
            frontend.sync_calls.clear();
        }
        let frames = core.run(1);
        let (images, calls) = {
            let mut frontend = frontend();
            (
                std::mem::take(&mut frontend.images),
                std::mem::take(&mut frontend.sync_calls),
            )
        };
        assert!(
            calls
                .iter()
                .all(|&(call, locked)| call == SyncCall::SetImage || !locked),
            "sync callbacks with the queue locked at index {index}: {calls:?}"
        );
        if frames == [Frame::Dupe] {
            assert!(images.is_empty());
            return None;
        }
        assert_eq!(frames, [Frame::Hardware(640, 240)]);
        let [image] = images.as_slice() else {
            panic!("expected one image for index {index}: {images:?}");
        };
        let handoff = calls
            .iter()
            .position(|&(call, _)| call == SyncCall::SetImage)
            .unwrap();
        for required in [
            SyncCall::Mask(mask),
            SyncCall::Index(index),
            SyncCall::Wait(index),
        ] {
            assert!(
                calls[..handoff].contains(&(required, false)),
                "missing {required:?} before set_image at index {index}: {calls:?}"
            );
        }
        assert!(image.0 != 0 && image.1 != 0);
        assert_eq!(image.2, SHADER_READ_ONLY_OPTIMAL);
        Some(*image)
    };

    // Revisit slot 3 only after three other slots have received new images.
    let first = (0..4)
        .find_map(|_| run(INITIAL_MASK, 3))
        .expect("the guest presents its first visible field");
    let mut first_images = vec![first];
    for index in [17, 29, 11] {
        let image = run(INITIAL_MASK, index).expect("a new visible field");
        assert!(!first_images.contains(&image), "distinct scanouts per slot");
        first_images.push(image);
    }
    assert_ne!(run(INITIAL_MASK, 3).unwrap(), first_images[3]);

    // The frontend guarantees an idle device on a mask change. Keep one
    // slot, remove the others and add two, including the highest index.
    instance.wait_idle();
    let high = run(CHANGED_MASK, 31).unwrap();
    let shared = run(CHANGED_MASK, 11).unwrap();
    let last = run(CHANGED_MASK, 5).unwrap();
    assert_ne!(high, shared);
    assert_ne!(shared, last);

    // Blanking VI leaves no new scanout. The same image is handed off
    // under different sync indices, and each handoff still needs a wait.
    assert_eq!(run(CHANGED_MASK, 31), Some(last));
    assert_eq!(run(CHANGED_MASK, 11), Some(last));

    // SAFETY: content is loaded, and the frontend's context stays attached.
    unsafe { retro_reset() };
    let after_reset = (0..4)
        .find_map(|_| run(CHANGED_MASK, 5))
        .expect("the reset guest presents again on the negotiated device");
    assert_ne!(run(CHANGED_MASK, 31).unwrap(), after_reset);
    instance.destroy_context();
}
