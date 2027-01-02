// SPDX-License-Identifier: GPL-3.0-or-later

//! The core's Vulkan hardware context (M3-06, #33) against a fake frontend.
//!
//! Commands, structures and their order follow `libretro.h` and
//! `libretro_vulkan.h` at libretro-common `ae22debd`: the core sets
//! `RETRO_HW_CONTEXT_VULKAN` and its negotiation interface at load; the
//! frontend negotiates a device, then calls `context_reset`, where the core
//! reads `GET_HW_RENDER_INTERFACE`; each frame is `set_image` and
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
    fn retro_serialize_size() -> usize;
    fn retro_serialize(data: *mut c_void, size: usize) -> bool;
    fn retro_unserialize(data: *const c_void, size: usize) -> bool;
    fn retro_get_memory_data(id: c_uint) -> *mut c_void;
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

type VulkanFunction = unsafe extern "C" fn();
type GetInstanceProcAddr =
    unsafe extern "C" fn(*mut c_void, *const c_char) -> Option<VulkanFunction>;

type CreateDevice = unsafe extern "C" fn(
    *mut VulkanContext,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    Option<GetInstanceProcAddr>,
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

impl HwRenderInterface {
    fn new(
        instance: *mut c_void,
        lookup: *mut c_void,
        context: &VulkanContext,
        device: Option<*mut c_void>,
    ) -> Self {
        Self {
            interface_type: HW_RENDER_INTERFACE_VULKAN,
            interface_version: 5,
            handle: std::ptr::null_mut(),
            instance,
            gpu: context.gpu,
            device: device.unwrap_or(context.device),
            get_device_proc_addr: std::ptr::null(),
            get_instance_proc_addr: lookup,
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
        }
    }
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
    support_replies: Vec<c_uint>,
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
    /// Only those with sound: the core also passes silence for a guest that
    /// plays none, or that has halted.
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
    support_replies: Vec::new(),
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
            frontend.support_replies.push(version);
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

unsafe extern "C" fn audio(data: *const i16, frames: usize) -> usize {
    // SAFETY: the core passes `frames` interleaved stereo pairs, alive for the call.
    let pcm = unsafe { std::slice::from_raw_parts(data, frames * 2) };
    let (pcm, _) = pcm.as_chunks::<2>();
    frontend().audio_frames += pcm.iter().filter(|frame| **frame != [0, 0]).count();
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
fn image(blank_after: Option<(u16, u16)>) -> Vec<u8> {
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
    if let Some((fields, register)) = blank_after {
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
            0xad00_0000 | u32::from(register), // sw zero, register(t0)
            0x1000_ffff,                       // idle: b idle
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
        Self::load_with_environment(support, accept_hw_render, rom, environment)
    }

    fn load_with_environment(
        support: Option<c_uint>,
        accept_hw_render: bool,
        rom: &[u8],
        initial: unsafe extern "C" fn(c_uint, *mut c_void) -> bool,
    ) -> Self {
        let turn = TURN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        {
            let mut frontend = frontend();
            *frontend = Frontend {
                support,
                support_replies: Vec::new(),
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
            retro_set_environment(Some(initial));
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
                std::ptr::null_mut(),
                Some(std::mem::transmute::<*mut c_void, GetInstanceProcAddr>(
                    self.lookup,
                )),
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
        let interface = HwRenderInterface::new(self.instance, self.lookup, &context, device);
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
    // Runs without a usable device can be dupes.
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

unsafe extern "C" fn withdraw_after<const COMMAND: c_uint>(
    command: c_uint,
    data: *mut c_void,
) -> bool {
    // SAFETY: forward the core's command, then retire this callback.
    let result = unsafe { environment(command, data) };
    if command == COMMAND {
        // SAFETY: no frontend lock is held during re-entry.
        unsafe { retro_set_environment(None) };
    }
    result
}

#[test]
fn withdrawing_the_environment_during_the_support_query_keeps_software_video() {
    let core = Core::load_with_environment(
        Some(2),
        true,
        &image(None),
        withdraw_after::<GET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_SUPPORT>,
    );
    assert!(frontend().callback.is_none());
    assert!(frontend().negotiation.is_null());
    assert_eq!(core.run(4), [Frame::Software; 4]);
}

#[test]
fn withdrawing_the_environment_after_acceptance_keeps_hardware_video() {
    let core =
        Core::load_with_environment(Some(2), true, &image(None), withdraw_after::<SET_HW_RENDER>);
    assert!(frontend().callback.is_some());
    assert!(frontend().negotiation.is_null());
    // After SET_HW_RENDER the only valid output without a device is a dupe.
    assert_eq!(core.run(4), [Frame::Dupe; 4]);
}

#[test]
fn replacement_environment_negotiates_its_own_version_after_acceptance() {
    unsafe extern "C" fn replace(command: c_uint, data: *mut c_void) -> bool {
        // SAFETY: forward the core's command, then install a v1 driver.
        let result = unsafe { environment(command, data) };
        if command == SET_HW_RENDER {
            frontend().support = Some(1);
            // Reusing the function address does not keep the old driver's capabilities.
            // SAFETY: no frontend lock is held during re-entry.
            unsafe { retro_set_environment(Some(replace)) };
        }
        result
    }
    let core = Core::load_with_environment(Some(2), true, &image(None), replace);
    assert_eq!(frontend().support_replies, [2, 1]);
    // Instance::negotiate checks for the v1 offer and uses its entry points.
    let mut instance = Instance::new();
    instance.negotiate();
    context_reset();
    assert!(!hardware_images(&core.run(4)).is_empty());
    instance.destroy_context();
}

#[test]
fn withdrawal_during_the_replacement_environment_query_cancels_the_offer() {
    unsafe extern "C" fn replace(command: c_uint, data: *mut c_void) -> bool {
        // SAFETY: the command and data are the core's original arguments.
        let result = unsafe { environment(command, data) };
        if command == SET_HW_RENDER {
            frontend().support = Some(1);
            // SAFETY: the replacement uses the same ABI and withdraws after replying.
            unsafe {
                retro_set_environment(Some(
                    withdraw_after::<GET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_SUPPORT>,
                ))
            };
        }
        result
    }
    let core = Core::load_with_environment(Some(2), true, &image(None), replace);
    assert_eq!(frontend().support_replies, [2, 1]);
    assert!(frontend().negotiation.is_null());
    assert_eq!(core.run(4), [Frame::Dupe; 4]);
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
fn an_older_frontend_is_offered_version_one_negotiation() {
    let _core = Core::load(None, true);
    let negotiation = frontend().negotiation;
    assert!(!negotiation.is_null());
    // SAFETY: the core returns the static negotiation interface.
    let negotiation = unsafe { &*negotiation };
    assert_eq!(
        (negotiation.interface_type, negotiation.interface_version),
        (NEGOTIATION_INTERFACE_VULKAN, 1)
    );
    assert!(negotiation.create_device.is_some());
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
fn video_handoff_inside_set_image_retires_the_refresh_callback() {
    static BEFORE_WITHDRAWAL: Mutex<Option<usize>> = Mutex::new(None);
    unsafe extern "C" fn withdraw(
        handle: *mut c_void,
        image: *const VulkanImage,
        count: u32,
        semaphores: *const u64,
        family: u32,
    ) {
        BEFORE_WITHDRAWAL
            .lock()
            .unwrap()
            .get_or_insert_with(|| frontend().frames.len());
        // SAFETY: forward the live image, then withdraw video before returning.
        unsafe {
            set_image(handle, image, count, semaphores, family);
            retro_set_video_refresh(None);
        }
    }
    let core = Core::load(Some(1), true);
    let mut instance = Instance::new();
    instance.negotiate();
    frontend().interface.as_mut().unwrap().set_image = Some(withdraw);
    context_reset();
    let frames = core.run(4);
    instance.destroy_context();
    let before = BEFORE_WITHDRAWAL.lock().unwrap().take().expect("set_image");
    // Dupes may precede the first image. No callback at all is valid after withdrawal.
    assert_eq!(frames, vec![Frame::Dupe; before]);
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

/// The start of [`image`]'s framebuffer as a frontend tool reads it.
fn framebuffer_words() -> [u32; 4] {
    const MEMORY_SYSTEM_RAM: c_uint = 2;
    // SAFETY: content is loaded, and system memory covers 8 MiB of RDRAM.
    unsafe {
        let memory = retro_get_memory_data(MEMORY_SYSTEM_RAM);
        assert!(!memory.is_null());
        memory.byte_add(0x0010_0000).cast::<[u32; 4]>().read()
    }
}

#[test]
fn system_memory_holds_a_field_the_gpu_was_still_drawing() {
    const RED: [u32; 4] = [0xf801_f801; 4];
    let core = Core::load(Some(0), true);
    // The run that draws, on a device whose every run waits.
    let drawn = (0..4)
        .position(|_| {
            core.run(1);
            framebuffer_words() == RED
        })
        .unwrap();
    drop(core);

    // Once requested, the memory follows every run. A first request right
    // after the run also finds its drawing.
    for early in [true, false] {
        let core = Core::load(Some(1), true);
        let mut instance = Instance::new();
        instance.negotiate();
        context_reset();
        if early {
            framebuffer_words();
        }
        core.run(drawn + 1);
        assert_eq!(framebuffer_words(), RED, "early: {early}");
        instance.destroy_context();
        drop(core);
    }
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

#[cfg(target_os = "linux")]
/// The threads of this process, once none starts or ends for a while.
fn settled_threads() -> std::collections::BTreeSet<std::ffi::OsString> {
    let list = || -> std::collections::BTreeSet<_> {
        let tasks = std::fs::read_dir("/proc/self/task").unwrap();
        tasks.map(|task| task.unwrap().file_name()).collect()
    };
    let mut threads = list();
    let mut since = std::time::Instant::now();
    while since.elapsed() < std::time::Duration::from_millis(300) {
        std::thread::sleep(std::time::Duration::from_millis(10));
        let now = list();
        if now != threads {
            threads = now;
            since = std::time::Instant::now();
        }
    }
    threads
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
    #[cfg(target_os = "linux")]
    let threads = settled_threads();
    std::mem::forget(frontend().interface.take().unwrap());
    instance.negotiate();
    assert_ne!(instance.device.as_ref().unwrap().device, previous_device);
    // The old device keeps the driver's threads. Only the abandoned renderer's
    // compiler ends, since the frontend may unload the core at any time.
    #[cfg(target_os = "linux")]
    assert_eq!(threads.difference(&settled_threads()).count(), 1);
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
fn a_blank_field_clears_the_software_picture() {
    static LIT: std::sync::Mutex<Vec<bool>> = std::sync::Mutex::new(Vec::new());
    unsafe extern "C" fn capture(data: *const c_void, _: u32, height: u32, pitch: usize) {
        if !data.is_null() && data as usize != HW_FRAME_BUFFER_VALID {
            // SAFETY: the core supplies height tightly packed XRGB8888 rows for this call.
            let pixels = unsafe {
                std::slice::from_raw_parts(data.cast::<u32>(), pitch / 4 * height as usize)
            };
            LIT.lock()
                .unwrap()
                .push(pixels.iter().any(|p| p & 0xffffff != 0));
        }
    }

    // Zero VI_H_START. Fields keep starting with no visible area.
    let core = Core::load_rom(Some(0), false, &image(Some((8, 0x24))));
    // SAFETY: the callback remains valid through unload.
    unsafe { retro_set_video_refresh(Some(capture)) };
    core.run(16);
    let lit = LIT.lock().unwrap();
    assert_eq!(lit.len(), 16);
    assert!(lit.contains(&true));
    assert_eq!(lit.last(), Some(&false));
}

#[test]
fn a_dark_field_after_restore_replaces_the_frontends_image() {
    let core = Core::load_rom(Some(1), true, &image(Some((8, 0x24))));
    let mut instance = Instance::new();
    instance.negotiate();
    context_reset();
    let early = serialize();
    let frames = core.run(16);
    assert!(frames.contains(&Frame::Hardware(640, 240)));
    assert_eq!(frames.last(), Some(&Frame::Hardware(320, 240)));
    let dark = serialize();

    assert!(unserialize(&early));
    assert!(core.run(4).contains(&Frame::Hardware(640, 240)));
    assert!(unserialize(&dark));
    frontend().images.clear();
    assert_eq!(core.run(1), [Frame::Hardware(320, 240)]);
    assert_eq!(frontend().images.len(), 1);
    instance.destroy_context();
}

#[test]
fn presentations_wait_for_the_current_sparse_sync_index() {
    const INITIAL_MASK: u32 = (1 << 3) | (1 << 11) | (1 << 17) | (1 << 29);
    const CHANGED_MASK: u32 = (1 << 5) | (1 << 11) | (1 << 31);

    let core = Core::load_rom(Some(1), true, &image(Some((8, 0))));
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

    // Zero VI_CONTROL stops field starts. The same image is handed off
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

mod v2 {
    use super::*;
    use std::ffi::CStr;
    use std::ptr::{null, null_mut};

    type InstanceWrapper = unsafe extern "C" fn(*mut c_void, *const InstanceInfo) -> *mut c_void;
    type DeviceWrapper =
        unsafe extern "C" fn(*mut c_void, *mut c_void, *const DeviceInfo) -> *mut c_void;
    type CreateInstance = unsafe extern "C" fn(
        Option<GetInstanceProcAddr>,
        *const ApplicationInfo,
        Option<InstanceWrapper>,
        *mut c_void,
    ) -> *mut c_void;
    type CreateDevice2 = unsafe extern "C" fn(
        *mut VulkanContext,
        *mut c_void,
        *mut c_void,
        *mut c_void,
        Option<GetInstanceProcAddr>,
        Option<DeviceWrapper>,
        *mut c_void,
    ) -> bool;

    #[repr(C)]
    struct NegotiationV2 {
        v1: Negotiation,
        create_instance: Option<CreateInstance>,
        create_device2: Option<CreateDevice2>,
    }

    /// Prefix of `VkInstanceCreateInfo`, through `pApplicationInfo`.
    #[repr(C)]
    struct InstanceInfo {
        s_type: u32,
        next: *const c_void,
        flags: u32,
        app: *const ApplicationInfo,
    }

    /// Prefix of `VkDeviceCreateInfo`, through `pQueueCreateInfos`.
    #[repr(C)]
    struct DeviceInfo {
        s_type: u32,
        next: *const c_void,
        flags: u32,
        queue_info_count: u32,
        queue_infos: *const QueueInfo,
    }

    /// `VkDeviceQueueCreateInfo`.
    #[repr(C)]
    struct QueueInfo {
        s_type: u32,
        next: *const c_void,
        flags: u32,
        family: u32,
        count: u32,
        priorities: *const f32,
    }

    #[derive(Debug)]
    struct InstanceCall {
        s_type: u32,
        application_version: u32,
        api_version: u32,
        result: i32,
        handle: *mut c_void,
    }

    #[derive(Debug)]
    struct DeviceCall {
        s_type: u32,
        features_s_type: Option<u32>,
        gpu: *mut c_void,
        queues: Vec<(u32, u32)>,
        result: i32,
        handle: *mut c_void,
    }

    /// Frontend-owned Vulkan objects and a record of the synchronous wrappers.
    struct WrappedVulkan {
        lookup: GetInstanceProcAddr,
        instance: *mut c_void,
        device: *mut c_void,
        instance_calls: Vec<InstanceCall>,
        device_calls: Vec<DeviceCall>,
    }

    impl WrappedVulkan {
        fn symbol(&self, name: &CStr) -> VulkanFunction {
            // SAFETY: the name is NUL-terminated and the instance is live, or
            // null for a global command before instance creation.
            unsafe { (self.lookup)(self.instance, name.as_ptr()) }.expect("Vulkan entry point")
        }

        fn physical_device(&self) -> *mut c_void {
            // SAFETY: the Vulkan command has this signature.
            let enumerate: unsafe extern "system" fn(
                *mut c_void,
                *mut u32,
                *mut *mut c_void,
            ) -> i32 = unsafe { std::mem::transmute(self.symbol(c"vkEnumeratePhysicalDevices")) };
            let mut count = 0;
            // SAFETY: the live instance and writable count are valid.
            assert_eq!(
                unsafe { enumerate(self.instance, &mut count, null_mut()) },
                0
            );
            assert!(count > 0);
            let mut devices = vec![null_mut(); count as usize];
            // SAFETY: the array fits the count that was just queried.
            assert_eq!(
                unsafe { enumerate(self.instance, &mut count, devices.as_mut_ptr()) },
                0
            );
            assert!(!devices[0].is_null());
            devices[0]
        }

        fn destroy_context(&mut self) {
            let destroy = frontend().callback.unwrap().context_destroy.unwrap();
            // SAFETY: the frontend calls context_destroy before destroying its device.
            unsafe { destroy() };
            frontend().interface = None;
            // SAFETY: the command has this signature and the device was created
            // on this instance and released by the core at context_destroy.
            let destroy_device: unsafe extern "system" fn(*mut c_void, *const c_void) =
                unsafe { std::mem::transmute(self.symbol(c"vkDestroyDevice")) };
            unsafe { destroy_device(self.device, null()) };
            self.device = null_mut();
        }
    }

    impl Drop for WrappedVulkan {
        fn drop(&mut self) {
            if !self.device.is_null() {
                self.destroy_context();
            }
            if !self.instance.is_null() {
                // SAFETY: the command has this signature and the live instance
                // has no remaining devices.
                let destroy_instance: unsafe extern "system" fn(*mut c_void, *const c_void) =
                    unsafe { std::mem::transmute(self.symbol(c"vkDestroyInstance")) };
                unsafe { destroy_instance(self.instance, null()) };
            }
        }
    }

    unsafe extern "C" fn wrap_instance(
        opaque: *mut c_void,
        info: *const InstanceInfo,
    ) -> *mut c_void {
        // SAFETY: negotiation passes the frontend's state and a complete
        // VkInstanceCreateInfo valid for the call.
        let (frontend, prefix) = unsafe { (&mut *opaque.cast::<WrappedVulkan>(), &*info) };
        // SAFETY: vkCreateInstance has this signature. Keep the complete Vulkan
        // structure intact when forwarding its original pointer to the driver.
        let create: unsafe extern "system" fn(
            *const InstanceInfo,
            *const c_void,
            *mut *mut c_void,
        ) -> i32 = unsafe { std::mem::transmute(frontend.symbol(c"vkCreateInstance")) };
        let mut handle = null_mut();
        let result = unsafe { create(info, null(), &mut handle) };
        let (application_version, api_version) =
            unsafe { prefix.app.as_ref() }.map_or((0, 0), |app| (app.version, app.api_version));
        frontend.instance_calls.push(InstanceCall {
            s_type: prefix.s_type,
            application_version,
            api_version,
            result,
            handle,
        });
        if result == 0 { handle } else { null_mut() }
    }

    unsafe extern "C" fn wrap_device(
        gpu: *mut c_void,
        opaque: *mut c_void,
        info: *const DeviceInfo,
    ) -> *mut c_void {
        // SAFETY: negotiation passes the frontend's state and a complete
        // VkDeviceCreateInfo valid for the call.
        let (frontend, prefix) = unsafe { (&mut *opaque.cast::<WrappedVulkan>(), &*info) };
        let queues = if prefix.queue_infos.is_null() {
            &[]
        } else {
            // SAFETY: Vulkan supplies this array of queue descriptions.
            unsafe {
                std::slice::from_raw_parts(prefix.queue_infos, prefix.queue_info_count as usize)
            }
        };
        let queues = queues
            .iter()
            .map(|queue| (queue.family, queue.count))
            .collect();
        // SAFETY: each Vulkan feature structure begins with its structure type.
        let features_s_type = unsafe { prefix.next.cast::<u32>().as_ref() }.copied();
        // SAFETY: vkCreateDevice has this signature. The incoming pointer
        // still addresses the complete Vulkan structure on the chosen GPU.
        let create: unsafe extern "system" fn(
            *mut c_void,
            *const DeviceInfo,
            *const c_void,
            *mut *mut c_void,
        ) -> i32 = unsafe { std::mem::transmute(frontend.symbol(c"vkCreateDevice")) };
        let mut handle = null_mut();
        let result = unsafe { create(gpu, info, null(), &mut handle) };
        frontend.device_calls.push(DeviceCall {
            s_type: prefix.s_type,
            features_s_type,
            gpu,
            queues,
            result,
            handle,
        });
        if result == 0 { handle } else { null_mut() }
    }

    #[test]
    fn frontend_wrappers_create_v2_context_and_present_images() {
        const APP_VERSION: u32 = 7;
        const VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO: u32 = 1;
        const VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO: u32 = 3;
        const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2: u32 = 1_000_059_000;

        let core = Core::load(Some(2), true);
        let base = frontend().negotiation;
        assert!(!base.is_null());
        // SAFETY: the core advertises a static negotiation interface. Read
        // only the common prefix until its version has been checked.
        let v1 = unsafe { &*base };
        assert_eq!(
            (v1.interface_type, v1.interface_version),
            (NEGOTIATION_INTERFACE_VULKAN, 2)
        );
        assert!(v1.create_device.is_some(), "the v1 prefix remains usable");
        let negotiation = unsafe { &*base.cast::<NegotiationV2>() };
        let app = unsafe { (v1.get_application_info.unwrap())() };
        assert!(!app.is_null());
        // SAFETY: the application info is static. Like a frontend, copy it and
        // supply its own data to create_instance.
        let app = unsafe {
            ApplicationInfo {
                version: APP_VERSION,
                ..*app
            }
        };
        assert!(app.api_version >= (1 << 22 | 1 << 12), "Vulkan 1.1");

        // Use the existing test shim to keep the Vulkan loader available.
        // Neither test wrapper creates its objects on that bootstrap instance.
        let bootstrap = Instance::new();
        let mut vulkan = WrappedVulkan {
            lookup: unsafe {
                std::mem::transmute::<*mut c_void, GetInstanceProcAddr>(bootstrap.lookup)
            },
            instance: null_mut(),
            device: null_mut(),
            instance_calls: Vec::new(),
            device_calls: Vec::new(),
        };
        let opaque = (&raw mut vulkan).cast();
        // SAFETY: these are the frontend's Vulkan loader, application info and
        // synchronous wrapper with its state alive for both negotiation calls.
        vulkan.instance = unsafe {
            (negotiation.create_instance.unwrap())(
                Some(vulkan.lookup),
                &app,
                Some(wrap_instance),
                opaque,
            )
        };
        let [call] = vulkan.instance_calls.as_slice() else {
            panic!(
                "expected one instance wrapper call: {:?}",
                vulkan.instance_calls
            );
        };
        assert_eq!(call.result, 0, "{call:?}");
        assert_eq!(call.s_type, VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO);
        assert_eq!(call.application_version, APP_VERSION);
        assert_eq!(call.api_version, app.api_version);
        assert_eq!(call.handle, vulkan.instance);
        assert!(!vulkan.instance.is_null());

        let gpu = vulkan.physical_device();
        let mut context = VulkanContext {
            gpu: null_mut(),
            device: null_mut(),
            queue: null_mut(),
            queue_family_index: 0,
            presentation_queue: null_mut(),
            presentation_queue_family_index: 0,
        };
        // The frontend can refuse a creation. The core must neither bypass
        // the wrapper nor hand back a partial device. Allow a subsequent retry.
        unsafe extern "C" fn refuse(
            _: *mut c_void,
            opaque: *mut c_void,
            _: *const DeviceInfo,
        ) -> *mut c_void {
            // SAFETY: the caller supplies a writable flag for this call.
            unsafe { *opaque.cast::<bool>() = true };
            null_mut()
        }
        let mut refused = false;
        // SAFETY: live instance, its selected GPU and a synchronous wrapper.
        assert!(!unsafe {
            (negotiation.create_device2.unwrap())(
                &mut context,
                vulkan.instance,
                gpu,
                null_mut(),
                Some(vulkan.lookup),
                Some(refuse),
                (&raw mut refused).cast(),
            )
        });
        assert!(refused && context.device.is_null() && context.queue.is_null());
        // SAFETY: this is the live wrapped instance and the frontend's
        // selected physical device, with no window-system surface.
        let created = unsafe {
            (negotiation.create_device2.unwrap())(
                &mut context,
                vulkan.instance,
                gpu,
                null_mut(),
                Some(vulkan.lookup),
                Some(wrap_device),
                opaque,
            )
        };
        assert!(created, "device wrapper calls: {:?}", vulkan.device_calls);
        vulkan.device = context.device;
        let [call] = vulkan.device_calls.as_slice() else {
            panic!(
                "expected one device wrapper call: {:?}",
                vulkan.device_calls
            );
        };
        assert_eq!(call.result, 0, "{call:?}");
        assert_eq!(call.s_type, VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO);
        assert_eq!(
            call.features_s_type,
            Some(VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2)
        );
        assert_eq!((call.gpu, context.gpu), (gpu, gpu));
        assert_eq!(call.handle, context.device);
        assert!(!context.device.is_null() && !context.queue.is_null());
        assert!(
            call.queues
                .iter()
                .any(|&(family, count)| family == context.queue_family_index && count > 0)
        );
        assert_eq!(context.presentation_queue, context.queue);
        assert_eq!(
            context.presentation_queue_family_index,
            context.queue_family_index
        );

        frontend().interface = Some(Box::new(HwRenderInterface::new(
            vulkan.instance,
            bootstrap.lookup,
            &context,
            None,
        )));
        context_reset();
        assert!(!hardware_images(&core.run(4)).is_empty());
        vulkan.destroy_context();
        assert_eq!(core.run(2), [Frame::Dupe; 2]);
        assert!(frontend().images.is_empty());
    }
}

/// Save a state into a buffer of the reported size.
fn serialize() -> Vec<u8> {
    // SAFETY: content is loaded; the buffer is writable for its size.
    unsafe {
        let mut state = vec![0; retro_serialize_size()];
        assert!(retro_serialize(state.as_mut_ptr().cast(), state.len()));
        state
    }
}

fn unserialize(state: &[u8]) -> bool {
    // SAFETY: content is loaded; the buffer is readable for its size.
    unsafe { retro_unserialize(state.as_ptr().cast(), state.len()) }
}

#[test]
fn a_state_rebuilds_the_renderer_on_the_frontend_device() {
    let mut instance = Instance::new();
    let core = Core::load(Some(1), true);
    // The frontend accepted hardware rendering but has no device yet.
    // SAFETY: the core is loaded and the buffer has the reported size.
    unsafe {
        let mut buffer = vec![0xaa; retro_serialize_size()];
        assert!(!retro_serialize(buffer.as_mut_ptr().cast(), buffer.len()));
        assert!(buffer.iter().all(|&byte| byte == 0xaa));
    }
    instance.negotiate();
    context_reset();
    let early = serialize();
    let first = core.run(4);
    assert!(unserialize(&early));
    assert_eq!(core.run(4), first);
    let state = serialize();
    let expected = core.run(4);
    assert!(
        expected.contains(&Frame::Hardware(640, 240)),
        "{expected:?}"
    );
    frontend().images.clear();

    assert!(unserialize(&state));
    assert_eq!(core.run(4), expected);
    assert!(
        !frontend().images.is_empty(),
        "the rebuilt renderer presents"
    );

    // Without a context there is no device to rebuild on: the state is
    // refused. A state saved meanwhile keeps the detached renderer's
    // continuation, and the next context continues the session.
    instance.destroy_context();
    assert!(!unserialize(&state));
    let detached = serialize();
    instance.negotiate();
    context_reset();
    frontend().images.clear();
    let continued = core.run(4);
    assert!(
        continued.contains(&Frame::Hardware(640, 240)),
        "{continued:?}"
    );
    assert!(!frontend().images.is_empty());
    assert!(unserialize(&detached));
    assert_eq!(core.run(4), continued);
    assert!(unserialize(&state));
    assert_eq!(core.run(4), expected);

    instance.destroy_context();
    drop(core);
}

#[test]
fn a_live_pak_removal_survives_a_run_without_a_vulkan_context() {
    // Signal the change for one run only. The slot starts with the legacy
    // Controller Pak because the ordinary test frontend supplies no options.
    unsafe extern "C" fn remove_pak(command: c_uint, data: *mut c_void) -> bool {
        const GET_VARIABLE: c_uint = 15;
        const GET_VARIABLE_UPDATE: c_uint = 17;
        #[repr(C)]
        struct Variable {
            key: *const c_char,
            value: *const c_char,
        }
        // SAFETY: the core passes a writable bool or retro_variable with a
        // NUL-terminated key. Forward all other queries unchanged.
        unsafe {
            match command {
                GET_VARIABLE_UPDATE => {
                    *data.cast::<bool>() = true;
                    true
                }
                GET_VARIABLE => {
                    let variable = &mut *data.cast::<Variable>();
                    if std::ffi::CStr::from_ptr(variable.key) != c"pinch64_pak1" {
                        return false;
                    }
                    variable.value = c"none".as_ptr();
                    true
                }
                _ => environment(command, data),
            }
        }
    }

    let core = Core::load(Some(1), true);
    let mut instance = Instance::new();
    instance.negotiate();
    context_reset();
    core.run(4);
    let with_card = serialize();
    assert!(unserialize(&with_card));
    instance.destroy_context();
    let paused = serialize();
    // SAFETY: both callbacks implement the test frontend's ABI.
    unsafe { retro_set_environment(Some(remove_pak)) };
    assert_eq!(core.run(1), [Frame::Dupe]);
    // SAFETY: restore the usual callback with no further updates.
    unsafe { retro_set_environment(Some(environment)) };
    assert_eq!(core.run(1), [Frame::Dupe]);
    assert!(serialize() == paused, "the detached guest must not advance");
    instance.negotiate();
    context_reset();
    core.run(1);
    let resumed = serialize();
    assert!(unserialize(&resumed));
    // A port 1 Controller Pak state cannot load into an empty slot.
    assert!(!unserialize(&with_card), "the card should have come out");
    instance.destroy_context();
}
