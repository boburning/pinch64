// SPDX-License-Identifier: GPL-3.0-or-later

//! Rendering on the frontend's Vulkan device (M3-06, #33).
//!
//! At load the core asks for `RETRO_HW_CONTEXT_VULKAN` and offers context
//! negotiation (v2 when supported, otherwise v1). The frontend then calls
//! [`create_device2`] or [`create_device`],
//! which creates the device paraLLEl-RDP needs on the frontend's instance and
//! hands it over, then [`context_reset`], where the renderer is built on that
//! device, queue and queue lock. Each field start is scanned out to an image
//! on the device and passed with `set_image` and
//! `RETRO_HW_FRAME_BUFFER_VALID`, with no copy through host memory.
//!
//! [`context_destroy`] detaches the renderer, keeping what the session needs
//! to rebuild it from the machine's state on the next context. A frontend
//! that cannot negotiate the device, or refuses the hardware context, keeps
//! the fallback renderer on a private device and the software video callback
//! (see `frontend.rs`). A frontend that accepts both but then never calls
//! [`create_device`] gets the renderer on the core's own device, without
//! video, from [`context_reset`] on: a frame with
//! `RETRO_HW_FRAME_BUFFER_VALID` needs an image on the frontend's device, and
//! libretro does not allow software frames with a hardware context.
//!
//! The frontend calls these entry points on the thread that calls
//! `retro_run`, possibly from inside it: RetroArch reinitializes its video
//! driver during `SET_SYSTEM_AV_INFO`, which a run can send. The frontend
//! lock is released before any frontend callback, as elsewhere in the
//! adapter, so a rebuilt renderer passes its first image at the next field.

use core::ffi::{c_char, c_uint, c_void};
use std::rc::Rc;
use std::sync::Mutex;

use pinch64_host::{
    FrontendContext, FrontendNegotiation, QueueLock, RdpDevice, RetainedImage, ScanoutImage,
};

use crate::frontend::{EnvironmentRegistration, video_refresh};
use crate::sys;
use crate::sys_vulkan as vk;

/// Vulkan 1.1, which paraLLEl-RDP's Granite requires of the instance.
const API_VERSION_1_1: u32 = 1 << 22 | 1 << 12;
/// `VK_STRUCTURE_TYPE_APPLICATION_INFO` and `VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO`.
const APPLICATION_INFO: u32 = 0;
const IMAGE_VIEW_CREATE_INFO: u32 = 15;
const VIEW_TYPE_2D: u32 = 1;
const ASPECT_COLOR: u32 = 1;
/// `VK_QUEUE_FAMILY_IGNORED`: the image stays on the shared queue's family.
const QUEUE_FAMILY_IGNORED: u32 = !0;
/// `RETRO_HW_FRAME_BUFFER_VALID`, `(void *)-1` in libretro.h.
const HW_FRAME_BUFFER_VALID: *const c_void = usize::MAX as *const c_void;

struct Application(vk::VkApplicationInfo);
// SAFETY: every pointer is to immutable static data.
unsafe impl Sync for Application {}

static APPLICATION: Application = Application(vk::VkApplicationInfo {
    sType: APPLICATION_INFO,
    pNext: std::ptr::null(),
    pApplicationName: c"Pinch64".as_ptr(),
    applicationVersion: 0,
    pEngineName: c"paraLLEl-RDP".as_ptr(),
    engineVersion: 0,
    apiVersion: API_VERSION_1_1,
});

struct Negotiation(vk::retro_hw_render_context_negotiation_interface_vulkan);
// SAFETY: only function pointers and integers.
unsafe impl Sync for Negotiation {}

static NEGOTIATION: Negotiation = negotiation(false);
static NEGOTIATION_V2: Negotiation = negotiation(true);

const fn negotiation(v2: bool) -> Negotiation {
    Negotiation(vk::retro_hw_render_context_negotiation_interface_vulkan {
        interface_type:
            sys::retro_hw_render_context_negotiation_interface_type_RETRO_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_VULKAN,
        interface_version: if v2 { 2 } else { 1 },
        get_application_info: Some(application_info),
        create_device: Some(create_device),
        // RetroArch 1.18 calls this after unloading the core when it exits,
        // so the core releases the device at context_destroy instead, which
        // comes first.
        destroy_device: None,
        create_instance: if v2 { Some(create_instance) } else { None },
        create_device2: if v2 { Some(create_device2) } else { None },
    })
}

/// The context negotiated with the frontend, and the `VkDevice` it handed
/// over, until [`context_destroy`].
struct Negotiated {
    context: Rc<FrontendContext>,
    device: *mut c_void,
    reset: bool,
}
// SAFETY: reached only from the libretro thread (module contract), under the lock.
unsafe impl Send for Negotiated {}

static NEGOTIATED: Mutex<Option<Negotiated>> = Mutex::new(None);

fn negotiated() -> std::sync::MutexGuard<'static, Option<Negotiated>> {
    NEGOTIATED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The frontend's presentation interface between [`context_reset`] and
/// [`context_destroy`], and the image description it was last given, which
/// the frontend reads until the next `set_image`.
pub(crate) struct Presentation {
    interface: *const vk::retro_hw_render_interface_vulkan,
    image: Box<vk::retro_vulkan_image>,
    /// Size of `image` while it may be shown again on this timeline.
    shown: Option<(u16, u16)>,
    // A NULL dupe can still sample the last delivery after a guest reset.
    last: Option<Rc<RetainedImage>>,
    mask: u32,
    slots: Box<[Option<Rc<RetainedImage>>; 32]>,
}

// SAFETY: the interface stays valid until context_destroy and is only used
// from the libretro thread (module contract).
unsafe impl Send for Presentation {}

/// Copy out the callback interface so the wait holds neither the adapter
/// mutex nor the queue lock.
pub(crate) struct SyncIndex(*const vk::retro_hw_render_interface_vulkan);

pub(crate) struct Completed {
    interface: *const vk::retro_hw_render_interface_vulkan,
    mask: u32,
    index: usize,
}

impl SyncIndex {
    pub(crate) fn wait(self) -> Option<Completed> {
        // SAFETY: retrieved from the live presentation immediately before
        // these synchronous callbacks on the frontend thread.
        let interface = unsafe { &*self.0 };
        unsafe {
            let mask = interface.get_sync_index_mask?(interface.handle);
            let index = interface.get_sync_index?(interface.handle);
            if mask & 1u32.checked_shl(index)? == 0 {
                return None;
            }
            interface.wait_sync_index?(interface.handle);
            Some(Completed {
                interface: self.0,
                mask,
                index: index as usize,
            })
        }
    }
}

impl Presentation {
    pub(crate) fn replace_interface(&mut self, next: Self) {
        self.interface = next.interface;
    }

    pub(crate) fn sync_index(&self) -> SyncIndex {
        SyncIndex(self.interface)
    }

    pub(crate) fn current(&self, completed: &Completed) -> bool {
        self.interface == completed.interface
    }

    /// Forget the shown image: its renderer is being replaced.
    pub(crate) fn invalidate(&mut self) {
        self.shown = None;
    }

    /// Describe a delivered image for the next [`Self::show`].
    pub(crate) fn adopt(&mut self, image: ScanoutImage, held: RetainedImage, size: (u16, u16)) {
        self.last = Some(Rc::new(held));
        let info = &mut self.image.create_info;
        info.sType = IMAGE_VIEW_CREATE_INFO;
        info.pNext = std::ptr::null();
        info.flags = 0;
        info.image = image.image as vk::VkImage;
        info.viewType = VIEW_TYPE_2D;
        info.format = image.format;
        info.components = vk::VkComponentMapping {
            r: 0,
            g: 0,
            b: 0,
            a: 0,
        };
        info.subresourceRange = vk::VkImageSubresourceRange {
            aspectMask: ASPECT_COLOR,
            baseMipLevel: 0,
            levelCount: 1,
            baseArrayLayer: 0,
            layerCount: 1,
        };
        self.image.image_view = image.view as vk::VkImageView;
        self.image.image_layout = image.layout;
        self.shown = Some(size);
    }

    /// What [`show`] passes to the frontend.
    pub(crate) fn frame(&mut self, completed: Completed) -> Option<Shown> {
        // libretro_vulkan.h guarantees device idle on mask change. Bits
        // need not be contiguous. A repeated image can occupy several slots.
        if self.mask != completed.mask {
            self.slots.fill(None);
            self.mask = completed.mask;
        }
        self.slots[completed.index] = self.last.clone();
        let (width, height) = self.shown?;
        Some(Shown {
            interface: self.interface,
            image: &*self.image,
            width,
            height,
        })
    }
}

/// An image to pass, copied out of the frontend lock.
pub(crate) struct Shown {
    interface: *const vk::retro_hw_render_interface_vulkan,
    image: *const vk::retro_vulkan_image,
    width: u16,
    height: u16,
}

/// Pass `shown` to the frontend as this run's frame.
pub(crate) fn show(shown: &Shown) {
    // SAFETY: the interface is the frontend's, valid until context_destroy;
    // no frontend callback, and so no context_destroy, runs between
    // `hardware_frame` copying this out and this call. The image description lives in the
    // presentation, which keeps it unmoved until the next set_image or
    // context_destroy. The sync slot holds the image through frontend use.
    unsafe {
        if let Some(set_image) = (*shown.interface).set_image {
            set_image(
                (*shown.interface).handle,
                shown.image,
                0,
                std::ptr::null(),
                QUEUE_FAMILY_IGNORED,
            );
        }
        // set_image itself can change the frontend's refresh function.
        if let Some(video) = video_refresh() {
            video(
                HW_FRAME_BUFFER_VALID,
                c_uint::from(shown.width),
                c_uint::from(shown.height),
                0,
            );
        }
    }
}

fn supported_interface(registration: EnvironmentRegistration) -> Option<&'static Negotiation> {
    let environment = registration.callback()?;
    let mut support = sys::retro_hw_render_context_negotiation_interface {
        interface_type: NEGOTIATION.0.interface_type,
        interface_version: 0,
    };
    // SAFETY: a valid structure for the duration of the call.
    let answered = unsafe {
        environment(
            sys::RETRO_ENVIRONMENT_GET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_SUPPORT,
            (&raw mut support).cast(),
        )
    };
    // Frontends older than the query support version 1 with the context.
    if answered && support.interface_version == 0 {
        None
    } else if answered && support.interface_version >= 2 {
        Some(&NEGOTIATION_V2)
    } else {
        Some(&NEGOTIATION)
    }
}

/// Ask for the frontend's Vulkan context at load, if it can negotiate the
/// device. Returns whether it agreed; the renderer then arrives at
/// [`context_reset`].
pub(crate) fn request() -> bool {
    let initial = EnvironmentRegistration::current();
    let Some(negotiation) = supported_interface(initial) else {
        return false;
    };
    // A replacement during the query has not agreed to this exchange.
    let Some(environment) = initial.callback() else {
        return false;
    };
    let mut callback = sys::retro_hw_render_callback {
        context_type: sys::retro_hw_context_type_RETRO_HW_CONTEXT_VULKAN,
        context_reset: Some(context_reset),
        get_current_framebuffer: None,
        get_proc_address: None,
        depth: false,
        stencil: false,
        bottom_left_origin: false,
        version_major: 1,
        version_minor: 1,
        cache_context: false,
        context_destroy: Some(context_destroy),
        debug_context: false,
    };
    // SAFETY: a valid hardware callback structure for the duration of the call.
    let accepted = unsafe {
        environment(
            sys::RETRO_ENVIRONMENT_SET_HW_RENDER,
            (&raw mut callback).cast(),
        )
    };
    if !accepted {
        return false;
    }

    // SET_HW_RENDER commits us to hardware frames even if the frontend
    // withdraws its callback. A replacement needs its own version query.
    let active = EnvironmentRegistration::current();
    let offer = if active == initial {
        Some(negotiation)
    } else {
        supported_interface(active)
    };
    if let Some(negotiation) = offer
        && let Some(environment) = active.callback()
    {
        // SAFETY: the frontend keeps only the static negotiation interface.
        unsafe {
            environment(
                sys::RETRO_ENVIRONMENT_SET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE,
                (&raw const negotiation.0).cast_mut().cast(),
            );
        }
    }
    true
}

/// Pass no new frame: before the first image, or without a device to show one.
pub(crate) fn show_nothing((width, height): (u16, u16)) {
    if let Some(video) = video_refresh() {
        // SAFETY: a null frame is a dupe; with a hardware context the frontend
        // shows its last hardware frame, if any, and no memory is read.
        unsafe {
            video(
                std::ptr::null(),
                c_uint::from(width),
                c_uint::from(height),
                0,
            )
        };
    }
}

unsafe extern "C" fn application_info() -> *const vk::VkApplicationInfo {
    &APPLICATION.0
}

unsafe extern "C" fn create_device(
    context: *mut vk::retro_vulkan_context,
    instance: vk::VkInstance,
    gpu: vk::VkPhysicalDevice,
    surface: vk::VkSurfaceKHR,
    get_instance_proc_addr: vk::PFN_vkGetInstanceProcAddr,
    extensions: *mut *const c_char,
    extension_count: c_uint,
    _layers: *mut *const c_char,
    _layer_count: c_uint,
    features: *const vk::VkPhysicalDeviceFeatures,
) -> bool {
    // A second negotiation without context_destroy gives us no guarantee
    // that the old device is alive, even if the new negotiation fails.
    abandon_context();
    // SAFETY: the v1 arguments are borrowed for this negotiation.
    unsafe {
        negotiate_device(
            context,
            instance,
            gpu,
            surface,
            get_instance_proc_addr,
            FrontendNegotiation::Requirements {
                extensions: extensions.cast_const(),
                extension_count,
                features: features.cast(),
            },
        )
    }
}

unsafe extern "C" fn create_instance(
    lookup: vk::PFN_vkGetInstanceProcAddr,
    app: *const vk::VkApplicationInfo,
    wrapper: vk::retro_vulkan_create_instance_wrapper_t,
    opaque: *mut c_void,
) -> vk::VkInstance {
    let (Some(_), Some(wrapper)) = (lookup, wrapper) else {
        return std::ptr::null_mut();
    };
    // As in v1 we need only core Vulkan 1.1. The frontend adds its
    // platform surface extensions and layers and owns the instance.
    let info = vk::VkInstanceCreateInfo {
        sType: 1, // VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO
        pNext: std::ptr::null(),
        flags: 0,
        pApplicationInfo: if app.is_null() { &APPLICATION.0 } else { app },
        enabledLayerCount: 0,
        ppEnabledLayerNames: std::ptr::null(),
        enabledExtensionCount: 0,
        ppEnabledExtensionNames: std::ptr::null(),
    };
    // SAFETY: the frontend supplied the wrapper, opaque state and optional
    // application info for this synchronous call.
    unsafe { wrapper(opaque, &info) }
}

unsafe extern "C" fn create_device2(
    context: *mut vk::retro_vulkan_context,
    instance: vk::VkInstance,
    gpu: vk::VkPhysicalDevice,
    surface: vk::VkSurfaceKHR,
    lookup: vk::PFN_vkGetInstanceProcAddr,
    wrapper: vk::retro_vulkan_create_device_wrapper_t,
    opaque: *mut c_void,
) -> bool {
    abandon_context();
    let Some(wrapper) = wrapper else { return false };
    // Adapt the opaque shim ABI without casting the callback's function type.
    struct Factory {
        wrapper: unsafe extern "C" fn(
            vk::VkPhysicalDevice,
            *mut c_void,
            *const vk::VkDeviceCreateInfo,
        ) -> vk::VkDevice,
        opaque: *mut c_void,
    }
    unsafe extern "C" fn create(
        gpu: *mut c_void,
        data: *mut c_void,
        info: *const c_void,
    ) -> *mut c_void {
        // SAFETY: the shim calls synchronously with this factory, the
        // selected physical device and Granite's live VkDeviceCreateInfo.
        unsafe {
            let factory = &*data.cast::<Factory>();
            (factory.wrapper)(gpu.cast(), factory.opaque, info.cast()).cast()
        }
    }
    let mut factory = Factory { wrapper, opaque };
    // SAFETY: the frontend supplies live v2 arguments and the factory
    // remains on this stack until device creation returns.
    unsafe {
        negotiate_device(
            context,
            instance,
            gpu,
            surface,
            lookup,
            FrontendNegotiation::Wrapper {
                create,
                opaque: (&raw mut factory).cast(),
            },
        )
    }
}

unsafe fn negotiate_device(
    context: *mut vk::retro_vulkan_context,
    instance: vk::VkInstance,
    gpu: vk::VkPhysicalDevice,
    surface: vk::VkSurfaceKHR,
    get_instance_proc_addr: vk::PFN_vkGetInstanceProcAddr,
    negotiation: FrontendNegotiation,
) -> bool {
    let Some(get_instance_proc_addr) = get_instance_proc_addr else {
        return false;
    };
    if context.is_null() {
        return false;
    }
    // SAFETY: the frontend passes live v1 or v2 device creation arguments,
    // and destroys the device only after context_destroy drops the context.
    let created = unsafe {
        FrontendContext::create(
            instance.cast(),
            gpu.cast(),
            surface as u64,
            get_instance_proc_addr as *const c_void,
            negotiation,
        )
    };
    match created {
        Ok((frontend, device)) => {
            // SAFETY: the frontend passes a writable context.
            unsafe {
                *context = vk::retro_vulkan_context {
                    gpu: device.gpu.cast(),
                    device: device.device.cast(),
                    queue: device.queue.cast(),
                    queue_family_index: device.queue_family_index,
                    presentation_queue: device.queue.cast(),
                    presentation_queue_family_index: device.queue_family_index,
                };
            }
            *negotiated() = Some(Negotiated {
                context: Rc::new(frontend),
                device: device.device,
                reset: false,
            });
            true
        }
        Err(error) => {
            crate::frontend::warn_text(&format!(
                "Pinch64: could not create a Vulkan device for paraLLEl-RDP ({error})\n"
            ));
            false
        }
    }
}

fn abandon_context() {
    let stale = negotiated().take();
    if let Some(stale) = stale {
        crate::frontend::with_cartridge(|cartridge| cartridge.abandon_context());
        std::mem::forget(stale);
    }
}

unsafe extern "C" fn context_reset() {
    let environment = crate::frontend::environment();
    let mut interface: *const vk::retro_hw_render_interface_vulkan = std::ptr::null();
    // SAFETY: GET_HW_RENDER_INTERFACE writes an interface pointer.
    let got = environment.is_some_and(|environment| unsafe {
        environment(
            sys::RETRO_ENVIRONMENT_GET_HW_RENDER_INTERFACE,
            (&raw mut interface).cast(),
        )
    });
    let mut repeated = false;
    let device = negotiated().as_mut().and_then(|state| {
        repeated = std::mem::replace(&mut state.reset, true);
        if !got || interface.is_null() {
            return None;
        }
        // SAFETY: GET_HW_RENDER_INTERFACE returned a live interface.
        let interface = unsafe { &*interface };
        if interface.interface_type
            != sys::retro_hw_render_interface_type_RETRO_HW_RENDER_INTERFACE_VULKAN
            || interface.interface_version < vk::RETRO_HW_RENDER_INTERFACE_VULKAN_VERSION
        {
            return None;
        }
        // Even a context we cannot present on needs the queue lock at teardown.
        // SAFETY: the callbacks and handle stay valid until context_destroy,
        // which drops all retained images, renderers and the context.
        let lock = unsafe {
            QueueLock::new(
                interface.lock_queue?,
                interface.unlock_queue?,
                interface.handle,
            )
        };
        state.context.set_queue_lock(lock);
        if interface.device.cast::<c_void>() != state.device {
            return None;
        }
        interface.set_image?;
        interface.get_sync_index?;
        interface.get_sync_index_mask?;
        interface.wait_sync_index?;
        Some(RdpDevice::Frontend {
            context: Rc::clone(&state.context),
        })
    });
    if repeated && device.is_none() {
        // No usable replacement interface. The previous callbacks may
        // already be invalid, so even normal detachment is unsafe.
        abandon_context();
    }
    let report = crate::frontend::gain_renderer(device.map(|device| {
        (
            device,
            Presentation {
                interface,
                image: Box::new(blank_image()),
                shown: None,
                last: None,
                mask: 0,
                slots: Box::new(std::array::from_fn(|_| None)),
            },
        )
    }));
    match report {
        Some(Ok(line)) => crate::frontend::info_text(&line),
        Some(Err(warning)) => crate::frontend::warn_text(&warning),
        None => {}
    }
}

unsafe extern "C" fn context_destroy() {
    // The renderer must go before the context, and both before the
    // frontend's device.
    crate::frontend::with_cartridge(|cartridge| {
        cartridge.lose_renderer();
    });
    let context = negotiated().take();
    drop(context);
}

fn blank_image() -> vk::retro_vulkan_image {
    // SAFETY: an all-zero retro_vulkan_image is valid: null handles and pointers.
    unsafe { std::mem::zeroed() }
}
