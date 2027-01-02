// SPDX-License-Identifier: GPL-3.0-or-later

//! paraLLEl-RDP integration boundary.
//!
//! [`Rdp`] owns a Vulkan device, or uses one a libretro frontend negotiated
//! ([`FrontendContext`]), with the pinned paraLLEl-RDP `CommandProcessor` and the
//! RDRAM allocation that the renderer imports or mirrors. Host access to RDRAM
//! first retires all submitted work, so a borrow can never overlap a GPU or
//! coherency-thread write. The `pinch64-host` renderer connects canonical-machine
//! RDRAM and DP submissions to this boundary; see `docs/DEPENDENCIES.md`.

use std::{
    alloc::{Layout, alloc_zeroed, dealloc},
    ffi::{CStr, c_char, c_void},
    fmt,
    ptr::NonNull,
    rc::Rc,
};

mod ffi;
mod field;
mod pending;
mod policy;
mod profile;

pub use profile::{
    CapabilityFailure, CapabilityStage, DeviceFeatures, DeviceLimits, DeviceProfile, QueuePaths,
};

pub use ffi::FrontendDevice;
pub use field::{CommandList, Processor};
pub use pending::PendingScanout;

/// SHA-256 of the native sources the renderer was compiled from, after the
/// pinned patches: paraLLEl-RDP, Granite, Volk, the headers they include and
/// the C ABI shim. It does not identify the compiler or the Vulkan driver.
pub const SOURCE_DIGEST: [u8; 32] = include!(concat!(env!("OUT_DIR"), "/source_digest.rs"));

/// Base RDRAM capacity (4 MiB). Upstream's copy fallback needs a power of two.
pub const RDRAM_BASE_BYTES: usize = 4 << 20;
/// Expanded RDRAM capacity (8 MiB).
pub const RDRAM_EXPANDED_BYTES: usize = 8 << 20;

// Covers the largest host-import alignment upstream documents (Intel Windows, 64 KiB).
const RDRAM_ALIGNMENT: usize = 64 << 10;
// Upstream stores one hidden ("9th bit") byte per RDRAM halfword.
const HIDDEN_DIVISOR: usize = 2;
/// TMEM capacity in bytes.
pub const TMEM_BYTES: usize = 0x1000;
// Generous bound on one VI scanout at native scale (bytes of RGBA8).
// Each axis grows with the rendering scale.
const SCANOUT_CAPACITY: usize = 1024 * 1024 * 4;

/// The renderer's rendering scale, fixed when it is created.
///
/// Upstream renders every pass at native scale too, so RDRAM, hidden RDRAM
/// and all guest-visible results are the same at either scale. Only
/// scanouts differ. At [`Self::Double`] a progressive scanout has twice the
/// native width and height. A serrated (interlaced) field has twice the
/// native width and the same height, because upstream's deinterlacing
/// doubles lines only at native scale. Host Block and Tile uploads are off
/// above native scale.
///
/// Scaled samples are not saved. A renderer created over existing memory,
/// as on restore, starts them from replicated native pixels, so finer
/// detail in a framebuffer the game shows again without redrawing it is
/// lost after a restore at [`Self::Double`].
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RenderScale {
    #[default]
    Native,
    /// The Android storage32 proof rejects this scale at creation.
    Double,
}

impl RenderScale {
    /// How many rendered pixels cover one native pixel along each axis.
    pub fn factor(self) -> u32 {
        match self {
            Self::Native => 1,
            Self::Double => 2,
        }
    }
}

/// Why the renderer could not be created or used.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RdpError {
    /// No Vulkan loader library could be opened.
    LoaderUnavailable,
    /// The loader found no usable physical device.
    NoDevice,
    /// The device lacks features paraLLEl-RDP requires.
    DeviceUnsupported,
    /// A specific unmet renderer requirement, including failure on a frontend device.
    Capability(CapabilityFailure),
    AllocationFailed,
    /// An upstream exception or failed upstream call.
    Internal,
    /// The request violated the boundary contract.
    InvalidArgument,
}

impl fmt::Display for RdpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::LoaderUnavailable => "no Vulkan loader is available",
            Self::NoDevice => "no Vulkan device is available",
            Self::DeviceUnsupported => "the Vulkan device does not meet paraLLEl-RDP requirements",
            Self::Capability(failure) => return write!(f, "Vulkan renderer refused at {failure}"),
            Self::AllocationFailed => "allocation failed",
            Self::Internal => "paraLLEl-RDP reported an internal error",
            Self::InvalidArgument => "invalid paraLLEl-RDP request",
        })
    }
}

impl std::error::Error for RdpError {}

fn check(status: i32) -> Result<(), RdpError> {
    match status {
        ffi::OK => Ok(()),
        ffi::LOADER_UNAVAILABLE => Err(RdpError::LoaderUnavailable),
        ffi::NO_DEVICE => Err(RdpError::NoDevice),
        ffi::DEVICE_UNSUPPORTED => Err(RdpError::DeviceUnsupported),
        ffi::ALLOCATION_FAILED => Err(RdpError::AllocationFailed),
        ffi::INVALID_ARGUMENT => Err(RdpError::InvalidArgument),
        _ => Err(RdpError::Internal),
    }
}

/// A malformed RDP command, rejected before it reaches the renderer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CommandLengthError {
    pub opcode: u8,
    pub expected_doublewords: usize,
    /// The 32-bit words supplied, which need not be a whole doubleword count.
    pub actual_words: usize,
}

impl fmt::Display for CommandLengthError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "RDP opcode {:#04x} needs {} doublewords, got {} words",
            self.opcode, self.expected_doublewords, self.actual_words
        )
    }
}

impl std::error::Error for CommandLengthError {}

/// Whether N64brew lists `opcode` as No Operation: 0x00–0x07, 0x10–0x23 and 0x31
/// ("Reality Display Processor/Commands", revision 5947).
pub fn is_documented_nop(opcode: u8) -> bool {
    matches!(opcode & 0x3f, 0x00..=0x07 | 0x10..=0x23 | 0x31)
}

/// Whether the renderer receives the command `words`, which must have the
/// length its opcode requires. Documented NOPs stay here.
fn is_forwarded(words: &[u32]) -> Result<bool, CommandError> {
    let opcode = words.first().map_or(0, |w| (w >> 24) as u8 & 0x3f);
    let expected = command_doublewords(opcode);
    if words.len() != expected * 2 {
        return Err(CommandError::Length(CommandLengthError {
            opcode,
            expected_doublewords: expected,
            actual_words: words.len(),
        }));
    }
    Ok(!is_documented_nop(opcode))
}

/// Number of 64-bit command doublewords for an RDP opcode.
///
/// Triangles (0x08–0x0F) carry 4 edge doublewords plus 8 shade, 8 texture and
/// 2 depth doublewords selected by opcode bits 2, 1 and 0. Texture rectangles
/// carry two doublewords; every other command one.
pub fn command_doublewords(opcode: u8) -> usize {
    match opcode & 0x3f {
        op @ 0x08..=0x0f => {
            4 + if op & 4 != 0 { 8 } else { 0 }
                + if op & 2 != 0 { 8 } else { 0 }
                + if op & 1 != 0 { 2 } else { 0 }
        }
        0x24 | 0x25 => 2,
        _ => 1,
    }
}

/// Why device selection passed over a candidate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum RefusalReason {
    /// The caller asked to refuse it (diagnostics and tests).
    Requested,
    /// No Vulkan device could be created on it.
    DeviceCreation,
    /// It lacks features paraLLEl-RDP requires.
    Unsupported,
    /// A specific failed check before processor or mirror use.
    Capability(CapabilityFailure),
}

/// Candidates [`Rdp::new_refusing`] treats as failing. Bit i of each mask is
/// the i-th candidate in preference order.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default)]
pub struct SelectionFaults {
    /// Refused at paraLLEl-RDP's support check, after the processor is built.
    pub refuse: u32,
    /// Refused on the failed-device-creation path.
    pub fail_creation: u32,
    /// Nonzero clamps the real storage buffer limit for all candidates in a test.
    pub storage_ceiling: u32,
}

/// The outcome of [`Rdp::new_refusing`].
#[doc(hidden)]
pub struct Selection {
    pub result: Result<Rdp, RdpError>,
    pub refused: Vec<RefusedDevice>,
    /// The selected device's position in the instance's enumeration.
    pub selected_index: Option<u32>,
}

/// A candidate passed over before a device was selected.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct RefusedDevice {
    pub device_name: String,
    /// Its position in the Vulkan instance's physical device enumeration.
    pub enumeration_index: u32,
    pub reason: RefusalReason,
}

/// The selected Vulkan device and driver, as reported by the runtime.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeviceInfo {
    pub api_version: u32,
    pub driver_version: u32,
    pub vendor_id: u32,
    pub device_id: u32,
    /// `VkPhysicalDeviceType`.
    pub device_type: u32,
    /// `VkDriverId`.
    pub driver_id: u32,
    pub device_name: String,
    pub driver_name: String,
    pub driver_info: String,
    /// Whether upstream actually imported RDRAM with `VK_EXT_external_memory_host`
    /// (its mapping is this crate's allocation) rather than mirroring it.
    pub rdram_imported: bool,
    pub import_alignment: u64,
    /// Negotiated features, checked limits and selected renderer paths.
    pub profile: DeviceProfile,
    /// Candidates refused before this device was selected, in the order
    /// tried; at most the first 8 are described. Empty on a frontend's
    /// device, which the frontend selects.
    pub refused: Vec<RefusedDevice>,
}

impl DeviceInfo {
    /// `VK_PHYSICAL_DEVICE_TYPE_CPU`: a software implementation such as lavapipe.
    pub fn is_cpu(&self) -> bool {
        self.device_type == 4
    }
}

impl fmt::Display for DeviceInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let v = self.api_version;
        write!(
            f,
            "{} [{:04x}:{:04x}, type {}], Vulkan {}.{}.{}, driver {} ({}, id {}, version {:#x}), RDRAM {}",
            self.device_name,
            self.vendor_id,
            self.device_id,
            self.device_type,
            v >> 22 & 0x7f,
            v >> 12 & 0x3ff,
            v & 0xfff,
            self.driver_name,
            self.driver_info,
            self.driver_id,
            self.driver_version,
            if self.rdram_imported {
                "imported"
            } else {
                "mirrored"
            },
        )?;
        for refused in &self.refused {
            write!(f, "; refused {}: {}", refused.device_name, refused.reason)?;
        }
        Ok(())
    }
}

impl fmt::Display for RefusalReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Requested => "requested by caller",
            Self::DeviceCreation => "device creation failed",
            Self::Unsupported => "does not meet paraLLEl-RDP requirements",
            Self::Capability(failure) => return failure.fmt(f),
        })
    }
}

/// One synchronous VI scanout in RGBA8.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Scanout {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<[u8; 4]>,
}

impl Scanout {
    /// The pixel at column `x` of row `y`.
    ///
    /// # Panics
    ///
    /// If `(x, y)` is outside the scanout.
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        assert!(
            x < self.width && y < self.height,
            "pixel ({x}, {y}) is outside the {}x{} scanout",
            self.width,
            self.height
        );
        self.rgba[y as usize * self.width as usize + x as usize]
    }
}

/// VI registers by their hardware byte offset from `0x0440_0000`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum ViRegister {
    Control = 0x00,
    Origin = 0x04,
    Width = 0x08,
    VIntr = 0x0c,
    VCurrent = 0x10,
    Burst = 0x14,
    VTotal = 0x18,
    HTotal = 0x1c,
    HTotalLeap = 0x20,
    HVideo = 0x24,
    VVideo = 0x28,
    VBurst = 0x2c,
    XScale = 0x30,
    YScale = 0x34,
}

struct Rdram {
    ptr: NonNull<u8>,
    layout: Layout,
}

impl Rdram {
    fn new(bytes: usize, alignment: usize) -> Result<Self, RdpError> {
        let layout =
            Layout::from_size_align(bytes, alignment).map_err(|_| RdpError::InvalidArgument)?;
        // SAFETY: the layout has a non-zero size (checked by the caller).
        let ptr = unsafe { alloc_zeroed(layout) };
        NonNull::new(ptr)
            .map(|ptr| Self { ptr, layout })
            .ok_or(RdpError::AllocationFailed)
    }
}

impl Drop for Rdram {
    fn drop(&mut self) {
        // SAFETY: allocated in `new` with this layout. The renderer and
        // every retained image drop their device references first.
        unsafe { dealloc(self.ptr.as_ptr(), self.layout) }
    }
}

/// Scalar rendering state carried across a rebuild of this backend, in memory
/// or through persistent state bytes ([`Self::to_words`]).
/// RDRAM, hidden RDRAM, TMEM and rendering registers are restored separately.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Continuation {
    primitive_index: u32,
    vi_frame_count: u32,
    vi_previous_frame_blank: u32,
}

impl Continuation {
    /// The state as words, for persistent snapshots: primitive index, VI
    /// frame count and whether the previous VI frame was blank.
    pub fn to_words(self) -> [u32; 3] {
        [
            self.primitive_index,
            self.vi_frame_count,
            self.vi_previous_frame_blank,
        ]
    }

    /// The state from [`Self::to_words`].
    pub fn from_words(
        [primitive_index, vi_frame_count, vi_previous_frame_blank]: [u32; 3],
    ) -> Self {
        Self {
            primitive_index,
            vi_frame_count,
            vi_previous_frame_blank,
        }
    }
}

/// A Granite context describing a Vulkan device this crate created for a
/// libretro frontend during context negotiation (v1 or v2). The
/// frontend owns the device; dropping the context waits for it to idle.
pub struct FrontendContext {
    raw: NonNull<ffi::FrontendContext>,
}

/// The frontend either states its own device requirements (v1) or adds
/// them to the renderer's VkDeviceCreateInfo during creation (v2).
pub enum FrontendNegotiation {
    Requirements {
        extensions: *const *const c_char,
        extension_count: u32,
        features: *const c_void,
    },
    Wrapper {
        create: unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_void) -> *mut c_void,
        opaque: *mut c_void,
    },
}

impl FrontendContext {
    /// Create a device suitable for paraLLEl-RDP on the frontend's instance,
    /// returning the handles the frontend adopts.
    ///
    /// # Safety
    ///
    /// The arguments must be valid as libretro's `retro_vulkan_create_device_t`
    /// receives them: a live `instance` created through `get_instance_proc_addr`
    /// (a `PFN_vkGetInstanceProcAddr`), a physical device of it or null, a
    /// surface of it or 0, `extension_count` extension names and optional
    /// `VkPhysicalDeviceFeatures`. Alternatively the wrapper must accept
    /// a physical device, its opaque pointer and a borrowed VkDeviceCreateInfo
    /// for this call, returning a compatible device or null without retaining
    /// the create info. The returned context must be dropped before
    /// the frontend destroys the device or instance.
    pub unsafe fn create(
        instance: *mut c_void,
        gpu: *mut c_void,
        surface: u64,
        get_instance_proc_addr: *const c_void,
        negotiation: FrontendNegotiation,
    ) -> Result<(Self, FrontendDevice), RdpError> {
        let (extensions, extension_count, features, wrapper, opaque) = match negotiation {
            FrontendNegotiation::Requirements {
                extensions,
                extension_count,
                features,
            } => (
                extensions,
                extension_count,
                features,
                None,
                std::ptr::null_mut(),
            ),
            FrontendNegotiation::Wrapper { create, opaque } => {
                (std::ptr::null(), 0, std::ptr::null(), Some(create), opaque)
            }
        };
        let mut raw = std::ptr::null_mut();
        let mut device = FrontendDevice {
            gpu: std::ptr::null_mut(),
            device: std::ptr::null_mut(),
            queue: std::ptr::null_mut(),
            queue_family_index: 0,
        };
        // SAFETY: the caller guarantees the frontend's arguments; out-pointers are valid.
        check(unsafe {
            ffi::p64_rdp_frontend_context_create(
                &policy::POLICY,
                instance,
                gpu,
                surface,
                get_instance_proc_addr,
                extensions,
                extension_count,
                features,
                wrapper,
                opaque,
                &mut raw,
                &mut device,
            )
        })?;
        let raw = NonNull::new(raw).ok_or(RdpError::Internal)?;
        Ok((Self { raw }, device))
    }

    /// Install the queue lock before creating a renderer. All devices on
    /// this context, including those retained by images, use the current
    /// lock for submissions and destruction.
    pub fn set_queue_lock(&self, lock: QueueLock) {
        // SAFETY: `raw` is live; `QueueLock::new`'s caller guaranteed the
        // functions while installed.
        unsafe {
            ffi::p64_rdp_frontend_context_set_queue_lock(
                self.raw.as_ptr(),
                lock.lock,
                lock.unlock,
                lock.handle,
            )
        }
    }
}

impl Drop for FrontendContext {
    fn drop(&mut self) {
        // SAFETY: created once by `create`; every `Rdp` on it holds an `Rc` to
        // this value, so none remains.
        unsafe { ffi::p64_rdp_frontend_context_destroy(self.raw.as_ptr()) }
    }
}

/// The frontend's queue lock, held around every submission to the shared queue.
#[derive(Clone, Copy)]
pub struct QueueLock {
    lock: ffi::QueueLockFn,
    unlock: ffi::QueueLockFn,
    handle: *mut c_void,
}

impl QueueLock {
    /// # Safety
    ///
    /// `lock` and `unlock` called with `handle` must lock and unlock the
    /// frontend's queue for every renderer and retained image on the
    /// context. They must remain valid until replaced between calls or
    /// until the context has been destroyed, even without a renderer.
    pub unsafe fn new(
        lock: unsafe extern "C" fn(*mut c_void),
        unlock: unsafe extern "C" fn(*mut c_void),
        handle: *mut c_void,
    ) -> Self {
        Self {
            lock,
            unlock,
            handle,
        }
    }
}

/// Where a renderer runs: a Vulkan device of its own, or a frontend's.
#[derive(Clone, Default)]
pub enum RdpDevice {
    #[default]
    Own,
    Frontend {
        context: Rc<FrontendContext>,
    },
}

impl RdpDevice {
    /// Whether the renderer presents images on a frontend's device
    /// ([`Rdp::scanout_image`]) rather than reading scanouts back.
    pub fn is_frontend(&self) -> bool {
        matches!(self, Self::Frontend { .. })
    }

    /// Whether both are the renderer's own device, or the same frontend context.
    pub fn same_as(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Own, Self::Own) => true,
            (Self::Frontend { context: a, .. }, Self::Frontend { context: b, .. }) => {
                Rc::ptr_eq(a, b)
            }
            _ => false,
        }
    }
}

/// A scanout image the renderer owns, in `VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL`
/// on the renderer's queue. `image` and `view` are Vulkan handles; `format`
/// and `layout` are Vulkan enum values.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScanoutImage {
    pub image: u64,
    pub view: u64,
    pub format: u32,
    pub layout: u32,
    pub width: u32,
    pub height: u32,
}

impl From<ffi::Image> for ScanoutImage {
    fn from(image: ffi::Image) -> Self {
        Self {
            image: image.image,
            view: image.view,
            format: image.format,
            layout: image.layout,
            width: image.width,
            height: image.height,
        }
    }
}

/// Keeps a delivered scanout alive through deferred frontend use, even
/// across renderer replacement. Drop before destroying the frontend device.
pub struct RetainedImage {
    raw: NonNull<ffi::RetainedImage>,
    // Granite can defer releasing imported host memory until the final
    // device drain, including if renderer teardown encounters an exception.
    // This keeps the allocation alive without exposing or copying its bytes.
    _rdram: Rc<Rdram>,
    _frontend: Rc<FrontendContext>,
}

impl Drop for RetainedImage {
    fn drop(&mut self) {
        // SAFETY: unique native reference, released before its context.
        unsafe { ffi::p64_rdp_release_image(self.raw.as_ptr()) }
    }
}

/// A paraLLEl-RDP renderer over its own RDRAM.
pub struct Rdp {
    // Use it through `Self::raw`, which waits for a field that is being sent.
    raw: NonNull<ffi::Rdp>,
    sender: field::Sender,
    // Declared after `raw`; `Drop` destroys the renderer explicitly before this frees.
    rdram: Rc<Rdram>,
    device: DeviceInfo,
    // Keeps a frontend context alive until `Drop` has destroyed the renderer.
    frontend: Option<Rc<FrontendContext>>,
    // A scanout image awaits `deliver_image`.
    undelivered: bool,
    // Allocated only for synchronous scanout. Each result owns its visible pixels.
    scanout_bytes: Vec<u8>,
    scanout_size: Option<(u32, u32)>,
    outstanding: pending::Outstanding,
    scale: RenderScale,
    // Mirrors the native setting, which a rebuild keeps.
    vi_gamma_dither: bool,
}

// Matches p64_rdp_host_upload_mode in the native shim.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HostUploadMode {
    Vulkan = 0,
    Host = 1,
    CountedHost = 2,
    DeviceDefault = 3,
}

impl HostUploadMode {
    fn from_override(value: Result<&str, &std::env::VarError>) -> Self {
        match value {
            Err(std::env::VarError::NotPresent) => Self::DeviceDefault,
            Ok("1") => Self::Host,
            Ok("2") => Self::CountedHost,
            _ => Self::Vulkan,
        }
    }
}

// The host Block and Tile upload paths, each read at processor creation.
#[derive(Clone, Copy)]
struct HostUploads {
    block: HostUploadMode,
    tile: HostUploadMode,
}

impl HostUploads {
    fn from_env() -> Self {
        let mode = |name| HostUploadMode::from_override(std::env::var(name).as_deref());
        Self {
            block: mode("PINCH64_RDP_HOST_BLOCK"),
            tile: mode("PINCH64_RDP_HOST_TILE"),
        }
    }
}

impl Rdp {
    /// Creates a renderer with zeroed RDRAM of `rdram_bytes`
    /// ([`RDRAM_BASE_BYTES`] or [`RDRAM_EXPANDED_BYTES`]).
    pub fn new(rdram_bytes: usize) -> Result<Self, RdpError> {
        Self::on_device(rdram_bytes, &RdpDevice::Own)
    }

    /// As [`Self::new`], on `device`.
    pub fn on_device(rdram_bytes: usize, device: &RdpDevice) -> Result<Self, RdpError> {
        Self::scaled(rdram_bytes, device, RenderScale::Native)
    }

    /// As [`Self::on_device`], rendering scanouts at `scale`.
    pub fn scaled(
        rdram_bytes: usize,
        device: &RdpDevice,
        scale: RenderScale,
    ) -> Result<Self, RdpError> {
        Self::on_device_with_alignment(rdram_bytes, RDRAM_ALIGNMENT, device, scale)
    }

    #[cfg(test)]
    fn with_rdram_alignment(rdram_bytes: usize, alignment: usize) -> Result<Self, RdpError> {
        Self::on_device_with_alignment(rdram_bytes, alignment, &RdpDevice::Own, RenderScale::Native)
    }

    fn on_device_with_alignment(
        rdram_bytes: usize,
        alignment: usize,
        device: &RdpDevice,
        scale: RenderScale,
    ) -> Result<Self, RdpError> {
        let Selection {
            result, refused, ..
        } = Self::selecting(
            rdram_bytes,
            alignment,
            device,
            scale,
            SelectionFaults::default(),
        );
        if result.is_err() {
            // On success the device info carries the refusals.
            for refused in &refused {
                eprintln!(
                    "paraLLEl-RDP refused {}: {}",
                    refused.device_name, refused.reason
                );
            }
        }
        result
    }

    /// As [`Self::new`], with `faults` marking candidates to treat as
    /// failing. Also returns the refused candidates (at most the first 8),
    /// whether or not a device was selected, and the selected device's
    /// position in the Vulkan instance's enumeration.
    #[doc(hidden)]
    pub fn new_refusing(rdram_bytes: usize, faults: SelectionFaults) -> Selection {
        Self::selecting(
            rdram_bytes,
            RDRAM_ALIGNMENT,
            &RdpDevice::Own,
            RenderScale::Native,
            faults,
        )
    }

    fn selecting(
        rdram_bytes: usize,
        alignment: usize,
        device: &RdpDevice,
        scale: RenderScale,
        faults: SelectionFaults,
    ) -> Selection {
        let mut refusals = ffi::Refusals::zeroed();
        let result = Self::create(
            rdram_bytes,
            alignment,
            HostUploads::from_env(),
            device,
            scale,
            faults,
            &mut refusals,
        );
        Selection {
            result,
            refused: Vec::from(&refusals),
            selected_index: (refusals.selected_index != u32::MAX)
                .then_some(refusals.selected_index),
        }
    }

    /// Select the Vulkan or counted host Block path for a directed regression.
    #[doc(hidden)]
    pub fn new_for_host_block_probe(rdram_bytes: usize, enabled: bool) -> Result<Self, RdpError> {
        use HostUploadMode::{CountedHost, Vulkan};
        Self::with_host_upload_modes(
            rdram_bytes,
            RDRAM_ALIGNMENT,
            if enabled { CountedHost } else { Vulkan },
            Vulkan,
        )
    }

    /// Keep counted host Block enabled and select the ordinary or counted Tile path.
    #[doc(hidden)]
    pub fn new_for_host_tile_probe(rdram_bytes: usize, enabled: bool) -> Result<Self, RdpError> {
        use HostUploadMode::{CountedHost, Vulkan};
        Self::with_host_upload_modes(
            rdram_bytes,
            RDRAM_ALIGNMENT,
            CountedHost,
            if enabled { CountedHost } else { Vulkan },
        )
    }

    fn with_host_upload_modes(
        rdram_bytes: usize,
        alignment: usize,
        host_block_mode: HostUploadMode,
        host_tile_mode: HostUploadMode,
    ) -> Result<Self, RdpError> {
        Self::create(
            rdram_bytes,
            alignment,
            HostUploads {
                block: host_block_mode,
                tile: host_tile_mode,
            },
            &RdpDevice::Own,
            RenderScale::Native,
            SelectionFaults::default(),
            &mut ffi::Refusals::zeroed(),
        )
    }

    fn create(
        rdram_bytes: usize,
        alignment: usize,
        uploads: HostUploads,
        device: &RdpDevice,
        scale: RenderScale,
        faults: SelectionFaults,
        refusals: &mut ffi::Refusals,
    ) -> Result<Self, RdpError> {
        if rdram_bytes != RDRAM_BASE_BYTES && rdram_bytes != RDRAM_EXPANDED_BYTES {
            return Err(RdpError::InvalidArgument);
        }
        let rdram = Rc::new(Rdram::new(rdram_bytes, alignment)?);
        let mut info = ffi::DeviceInfo::zeroed();
        let mut raw = std::ptr::null_mut();
        let status = match device {
            // SAFETY: `rdram` is a live, aligned allocation of `rdram_bytes` that this
            // value keeps unmoved until after `p64_rdp_destroy`; out-pointers are valid.
            RdpDevice::Own => unsafe {
                ffi::p64_rdp_create(
                    &policy::POLICY,
                    rdram.ptr.as_ptr().cast(),
                    rdram_bytes,
                    rdram.layout.align(),
                    rdram_bytes / HIDDEN_DIVISOR,
                    uploads.block as u32,
                    uploads.tile as u32,
                    scale.factor(),
                    faults.refuse,
                    faults.fail_creation,
                    faults.storage_ceiling,
                    &mut raw,
                    &mut info,
                    refusals,
                )
            },
            // SAFETY: as above; the context is live and outlives the renderer
            // through the `Rc` kept below, and `QueueLock::new`'s caller
            // guaranteed the currently installed lock functions.
            RdpDevice::Frontend { context } => unsafe {
                ffi::p64_rdp_create_on_frontend(
                    &policy::POLICY,
                    context.raw.as_ptr(),
                    rdram.ptr.as_ptr().cast(),
                    rdram_bytes,
                    rdram.layout.align(),
                    rdram_bytes / HIDDEN_DIVISOR,
                    uploads.block as u32,
                    uploads.tile as u32,
                    scale.factor(),
                    &mut raw,
                    &mut info,
                )
            },
        };
        check_creation(status, &info)?;
        let raw = NonNull::new(raw).ok_or(RdpError::Internal)?;
        let mut device_info = DeviceInfo::from(info);
        device_info.refused = Vec::from(&*refusals);
        Ok(Self {
            raw,
            sender: field::Sender::default(),
            rdram,
            device: device_info,
            frontend: match device {
                RdpDevice::Own => None,
                RdpDevice::Frontend { context, .. } => Some(Rc::clone(context)),
            },
            undelivered: false,
            scanout_bytes: Vec::new(),
            scanout_size: None,
            outstanding: pending::Outstanding::default(),
            scale,
            vi_gamma_dither: true,
        })
    }

    /// Replace the command processor with the initial memory and state of a
    /// fresh renderer, keeping the Vulkan device and its compiled pipelines.
    /// On a frontend device, images already delivered stay valid and an
    /// undelivered scanout is discarded; an owned device refuses a rebuild
    /// with an undelivered scanout. After an error the renderer is destroyed
    /// and only images taken with [`Self::retain_delivered_image`] remain.
    pub fn rebuild(mut self) -> Result<Self, RdpError> {
        self.outstanding.settle();
        let owned = self.frontend.is_none();
        // Retained frontend images share the allocation, which stays put.
        if owned && (self.undelivered || Rc::strong_count(&self.rdram) != 1) {
            return Err(RdpError::InvalidArgument);
        }
        let uploads = HostUploads::from_env();
        let mut info = ffi::DeviceInfo::zeroed();
        let size = self.rdram.layout.size();
        // SAFETY: consuming self excludes live mappings. The original allocation
        // stays live through retirement and reuse. Failure drops the renderer
        // without exposing a partially reconstructed command processor.
        let status = unsafe {
            ffi::p64_rdp_rebuild(
                &policy::POLICY,
                self.raw(),
                self.rdram.ptr.as_ptr().cast(),
                size,
                self.rdram.layout.align(),
                size / HIDDEN_DIVISOR,
                uploads.block as u32,
                uploads.tile as u32,
                &mut info,
            )
        };
        check_creation(status, &info)?;
        let refused = std::mem::take(&mut self.device.refused);
        self.device = info.into();
        self.device.refused = refused;
        self.undelivered = false;
        // Also replaces a thread that panicked.
        self.sender = field::Sender::default();
        self.forget_picture();
        Ok(self)
    }

    /// The rendering scale chosen at creation. A rebuild keeps it.
    pub fn scale(&self) -> RenderScale {
        self.scale
    }

    /// The Vulkan device that executes this renderer.
    pub fn device(&self) -> &DeviceInfo {
        &self.device
    }

    /// Submits one RDP command of the length its opcode requires (two words per doubleword).
    ///
    /// Documented NOPs are accepted and not forwarded. The command worker
    /// reserves 0x01–0x05 for host-only operations.
    pub fn command(&mut self, words: &[u32]) -> Result<(), CommandError> {
        if !is_forwarded(words)? {
            return Ok(());
        }
        let count = u32::try_from(words.len()).expect("at most 44 words");
        // SAFETY: `raw` is live; `words` is valid for `count` reads during the call.
        check(unsafe { ffi::p64_rdp_enqueue(self.raw(), words.as_ptr(), count) })
            .map_err(CommandError::Renderer)
    }

    /// Submits `commands` in order, as [`Rdp::command`] does each, but wakes
    /// the command worker once for many of them. At an error, the commands
    /// before one of the wrong length are submitted. After a renderer error
    /// it is unknown how many were.
    pub fn commands<'a>(
        &mut self,
        commands: impl IntoIterator<Item = &'a [u32]>,
    ) -> Result<(), CommandError> {
        let mut batch = Vec::with_capacity(ffi::BATCH_WORDS);
        for words in commands {
            match is_forwarded(words) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(error) => {
                    self.enqueue_batch(&batch)?;
                    return Err(error);
                }
            }
            if batch.len() + 1 + words.len() > ffi::BATCH_WORDS {
                self.enqueue_batch(&batch)?;
                batch.clear();
            }
            batch.push(u32::try_from(words.len()).expect("at most 44 words"));
            batch.extend_from_slice(words);
        }
        self.enqueue_batch(&batch)
    }

    fn enqueue_batch(&mut self, batch: &[u32]) -> Result<(), CommandError> {
        // SAFETY: `raw` is live and not in use elsewhere.
        unsafe { field::enqueue_batch(self.raw(), batch) }.map_err(CommandError::Renderer)
    }

    /// Submits `commands` as [`Rdp::commands`] and [`Rdp::seal_render_pass`]
    /// do.
    pub fn submit(&mut self, commands: &CommandList) -> Result<(), RdpError> {
        // SAFETY: `raw` is live and not in use elsewhere.
        unsafe { commands.enqueue(self.raw()) }
    }

    /// Runs `work` on a thread of this renderer and returns at once with the
    /// picture of its [`Processor::scan_out`]. Every other use of the renderer
    /// waits until `work` is done. Each [`Self::processor`] and [`Self::rdram`]
    /// reports its error until a rebuild. A picture that it did not scan out
    /// fails with [`RdpError::Internal`]. If `work` panics, that is its error,
    /// and debug builds pass the panic on when this renderer is rebuilt or
    /// dropped. The picture is empty when VI
    /// shows nothing. Needs the renderer's own device.
    pub fn send_field(
        &mut self,
        work: impl FnOnce(Processor<'_>) -> Result<(), RdpError> + Send + 'static,
    ) -> Result<PendingScanout, RdpError> {
        self.start_sending()?;
        let (picture, promise) = self.outstanding.promise();
        self.send_work(Some(promise), work)?;
        Ok(picture)
    }

    /// As [`Self::send_field`], for drawing without a picture.
    /// [`Processor::scan_out`] is an error there.
    pub fn send_drawing(
        &mut self,
        work: impl FnOnce(Processor<'_>) -> Result<(), RdpError> + Send + 'static,
    ) -> Result<(), RdpError> {
        self.start_sending()?;
        self.send_work(None, work)
    }

    fn start_sending(&mut self) -> Result<(), RdpError> {
        if self.frontend.is_some() {
            return Err(RdpError::InvalidArgument);
        }
        // Waits for the work before this.
        self.sender.wait();
        self.sender.result()?;
        self.forget_picture();
        Ok(())
    }

    /// Only after [`Self::start_sending`].
    fn send_work(
        &mut self,
        picture: Option<pending::Promise>,
        work: impl FnOnce(Processor<'_>) -> Result<(), RdpError> + Send + 'static,
    ) -> Result<(), RdpError> {
        // SAFETY: the renderer is live, and until the thread is done with it
        // every use of it here, `Drop` included, waits in `Self::raw`. `work`
        // cannot keep the processor.
        let processor = unsafe { self.exclusive(picture) };
        self.sender.send(Box::new(move || work(processor)))
    }

    /// This renderer for its caller, after the work of [`Self::send_field`] or
    /// [`Self::send_drawing`].
    pub fn processor(&mut self) -> Result<Processor<'_>, RdpError> {
        self.sender.wait();
        self.sender.result()?;
        // SAFETY: no thread uses the renderer, and the borrow excludes others.
        Ok(unsafe { self.exclusive(None) })
    }

    /// # Safety
    ///
    /// For `'a`, the renderer stays live and only the result uses it.
    unsafe fn exclusive<'a>(&mut self, picture: Option<pending::Promise>) -> Processor<'a> {
        // SAFETY: the caller's promise. The RDRAM belongs to this renderer, as
        // does the picture.
        unsafe { Processor::new(self.raw, self.rdram.ptr, self.rdram.layout.size(), picture) }
    }

    /// The native renderer, once its own thread has no work left.
    fn raw(&self) -> *mut ffi::Rdp {
        self.sender.wait();
        self.raw.as_ptr()
    }

    /// Retires all submitted work, then grants host access to RDRAM in guest byte
    /// order. Use [`RdramAccess::finish`] to publish host writes and check the
    /// result. Dropping the guard also attempts to publish the writes.
    pub fn rdram(&mut self) -> Result<RdramAccess<'_>, RdpError> {
        self.processor()?.into_rdram()
    }

    /// Retires all submitted work and copies hidden RDRAM in upstream's layout
    /// (one byte for each RDRAM halfword).
    pub fn hidden_rdram(&mut self) -> Result<Vec<u8>, RdpError> {
        let mut hidden = vec![0; self.hidden_rdram_len()];
        self.read_hidden_rdram(0, &mut hidden)?;
        Ok(hidden)
    }

    /// Retires all submitted work and replaces hidden RDRAM, in the layout
    /// [`Rdp::hidden_rdram`] returns. `hidden` must hold one byte for each RDRAM
    /// halfword.
    pub fn set_hidden_rdram(&mut self, hidden: &[u8]) -> Result<(), RdpError> {
        if hidden.len() != self.hidden_rdram_len() {
            return Err(RdpError::InvalidArgument);
        }
        self.write_hidden_rdram(0, hidden)
    }

    /// The number of hidden RDRAM values: one for each RDRAM halfword.
    pub fn hidden_rdram_len(&self) -> usize {
        self.rdram.layout.size() / HIDDEN_DIVISOR
    }

    /// Retires all submitted work and copies the hidden RDRAM values from index
    /// `offset` (the halfword at RDRAM byte `2 * offset`) into `out`. The range
    /// must lie within [`Rdp::hidden_rdram_len`].
    pub fn read_hidden_rdram(&mut self, offset: usize, out: &mut [u8]) -> Result<(), RdpError> {
        self.processor()?.read_hidden_rdram(offset, out)
    }

    /// Retires all submitted work and replaces the hidden RDRAM values from index
    /// `offset` with `values`. The range must lie within [`Rdp::hidden_rdram_len`].
    pub fn write_hidden_rdram(&mut self, offset: usize, values: &[u8]) -> Result<(), RdpError> {
        self.processor()?.write_hidden_rdram(offset, values)
    }

    /// Retires all submitted work and copies TMEM in hardware byte order: index `b`
    /// is TMEM byte address `b`, so 64-bit TMEM word `w` spans `8 * w..8 * w + 8`.
    /// This is the stored layout, not a texel view: for example, 4/8/16-bit tile
    /// loads leave odd lines with their 32-bit words swapped, and 32-bit and YUV
    /// loads split texels across the TMEM halves.
    pub fn tmem(&mut self) -> Result<Vec<u8>, RdpError> {
        self.processor()?.tmem()
    }

    /// Return whether the probe can run and how many copies it retired.
    #[doc(hidden)]
    pub fn host_block_probe_stats(&self) -> Result<(bool, u64), RdpError> {
        let (mut capable, mut copied) = (0, 0);
        // SAFETY: raw and both output pointers remain live throughout the call.
        check(unsafe { ffi::p64_rdp_host_block_stats(self.raw(), &mut capable, &mut copied) })?;
        Ok((capable != 0, copied))
    }

    /// Report Tile capability and completed counted host copies.
    #[doc(hidden)]
    pub fn host_tile_probe_stats(&self) -> Result<(bool, u64), RdpError> {
        let (mut capable, mut copied) = (0, 0);
        // SAFETY: raw and both output pointers remain live throughout the call.
        check(unsafe { ffi::p64_rdp_host_tile_stats(self.raw(), &mut capable, &mut copied) })?;
        Ok((capable != 0, copied))
    }

    /// Report how many renderer buffers the current processor took
    /// over from the processor that a rebuild retired.
    #[doc(hidden)]
    pub fn reused_scratch_buffers(&self) -> Result<u32, RdpError> {
        let mut reused = 0;
        // SAFETY: raw and the output pointer remain live throughout the call.
        check(unsafe { ffi::p64_rdp_reused_scratch_buffers(self.raw(), &mut reused) })?;
        Ok(reused)
    }

    /// Set how many render passes the renderer submits before it rotates the
    /// native frame context, between passes (512 by default). For tests.
    #[doc(hidden)]
    pub fn set_render_pass_budget(&mut self, passes: u64) -> Result<(), RdpError> {
        // SAFETY: `raw` is live and the mutable borrow excludes other calls.
        check(unsafe { ffi::p64_rdp_set_pass_budget(self.raw(), passes) })
    }

    /// Report submitted render passes and the rotations the pass budget
    /// forced.
    #[doc(hidden)]
    pub fn render_pass_stats(&self) -> Result<(u64, u64), RdpError> {
        let (mut passes, mut rotations) = (0, 0);
        // SAFETY: raw and both output pointers remain live throughout the call.
        check(unsafe { ffi::p64_rdp_pass_budget_stats(self.raw(), &mut passes, &mut rotations) })?;
        Ok((passes, rotations))
    }

    /// Report the 1 KiB pages copied into mirrored RDRAM since creation.
    /// Imported RDRAM has no copies.
    #[doc(hidden)]
    pub fn mirror_uploads(&self) -> Result<u64, RdpError> {
        let mut pages = 0;
        // SAFETY: raw and the output pointer remain live throughout the call.
        check(unsafe { ffi::p64_rdp_mirror_uploads(self.raw(), &mut pages) })?;
        Ok(pages)
    }

    /// Enqueues a render-pass flush and GPU submission before the next
    /// commands. The usual host memory access waits for enqueued work.
    pub fn flush_commands(&mut self) -> Result<(), RdpError> {
        self.queue_pass_boundary(true)
    }

    /// Ends the current pass at this point in the worker queue. The
    /// renderer's existing limits decide when pending work is submitted.
    pub fn seal_render_pass(&mut self) -> Result<(), RdpError> {
        self.queue_pass_boundary(false)
    }

    fn queue_pass_boundary(&mut self, submit: bool) -> Result<(), RdpError> {
        // SAFETY: `raw` is live and not in use elsewhere.
        unsafe { field::queue_pass_boundary(self.raw(), submit) }
    }

    /// Read continuation after the current commands have been published.
    pub fn continuation(&self) -> Result<Continuation, RdpError> {
        let mut state = Continuation::default();
        // SAFETY: `raw` is an unshared opaque processor with no active mapping.
        // The shim drains its ring and locks access to the renderer's counters.
        check(unsafe { ffi::p64_rdp_read_continuation(self.raw(), &mut state) })?;
        Ok(state)
    }

    /// Restore continuation after rebuilding memory and register state and
    /// before accepting new drawing commands or scanning out another field.
    pub fn set_continuation(&mut self, state: Continuation) -> Result<(), RdpError> {
        // SAFETY: `raw` is live and `state` matches the C representation.
        check(unsafe { ffi::p64_rdp_set_continuation(self.raw(), &state) })
    }

    /// Sets the frame-global value of a VI register used by the next scanout.
    pub fn set_vi_register(&mut self, register: ViRegister, value: u32) -> Result<(), RdpError> {
        // SAFETY: `raw` is live and not in use elsewhere.
        unsafe { field::set_vi_register(self.raw(), register, value) }
    }

    /// Whether later scanouts add the VI's gamma dither noise where the
    /// guest's VI control asks for it (bit 2). On by default, as on hardware.
    /// Off, every scanout is made as if that bit were clear, so equal sources
    /// give equal pixels: with it, a still picture gets different noise at
    /// each scanout. Without the bit in the guest's control, the setting
    /// changes nothing.
    ///
    /// This is host display policy. The guest's registers and memory and the
    /// [`Continuation`] are the same either way, and [`Self::rebuild`] keeps
    /// the setting.
    pub fn set_vi_gamma_dither(&mut self, enabled: bool) {
        // SAFETY: `raw` is live and the mutable borrow excludes a host mapping.
        unsafe { ffi::p64_rdp_set_vi_gamma_dither(self.raw(), i32::from(enabled)) };
        self.vi_gamma_dither = enabled;
    }

    /// The setting of [`Self::set_vi_gamma_dither`].
    pub fn vi_gamma_dither(&self) -> bool {
        self.vi_gamma_dither
    }

    /// Start to compile the pipelines that ordinary draws need, so that the
    /// first ones find them ready. This changes no result. Call it on a new
    /// or rebuilt renderer, where it helps most. Upscaled
    /// passes still compile their own.
    pub fn prepare_pipelines(&mut self) -> Result<(), RdpError> {
        // SAFETY: `raw` is live and the mutable borrow excludes a host mapping.
        check(unsafe { ffi::p64_rdp_prepare_pipelines(self.raw()) })
    }

    /// End the compiler thread, before a renderer is leaked because its
    /// frontend replaced the device without warning. No thread then runs on
    /// when the frontend unloads the core. On a frontend's
    /// device this doesn't use the queue or its lock. Later pipelines
    /// compile where they are needed.
    pub fn stop_compiler(&mut self) {
        // SAFETY: `raw` is live and the mutable borrow excludes a host mapping.
        unsafe { ffi::p64_rdp_stop_compiler(self.raw()) }
    }

    /// Rotate the native frame context after publishing work without a VI field.
    pub fn rotate_frame_context(&mut self) -> Result<(), RdpError> {
        // SAFETY: `raw` is live and the mutable borrow excludes a host mapping.
        check(unsafe { ffi::p64_rdp_rotate_frame_context(self.raw()) })
    }

    /// Repeat the last visible synchronous scanout under the options of
    /// [`Self::scanout`]. The caller must have synchronized memory, sent the
    /// registers, ruled out intervening draws and proved identical
    /// progressive pixels, whatever [`Self::set_vi_gamma_dither`] says. Above
    /// native scale the scaled samples change only through draws or through
    /// native bytes that differ, so the same proof holds.
    pub fn repeat_scanout(&mut self) -> Result<Scanout, RdpError> {
        let (width, height) = self.scanout_size.take().ok_or(RdpError::InvalidArgument)?;
        // SAFETY: `raw` is live and the mutable borrow excludes a host mapping.
        check(unsafe { ffi::p64_rdp_repeat_scanout(self.raw()) })?;
        Ok(self.copy_scanout(width, height))
    }

    /// Scans out RDRAM with upstream's default options (all VI filters honored, no
    /// crop, upscale deinterlacing), less gamma dither after
    /// [`Self::set_vi_gamma_dither`] switched it off. Upstream drains submitted
    /// commands first and orders the scanout after their rendering on the GPU; the
    /// call returns the finished image.
    pub fn scanout(&mut self) -> Result<Scanout, RdpError> {
        self.forget_picture();
        let raw = self.raw();
        let bytes = &mut self.scanout_bytes;
        let factor = self.scale.factor() as usize;
        bytes.resize(SCANOUT_CAPACITY * factor * factor, 0);
        let (mut width, mut height) = (0, 0);
        // SAFETY: `raw` is live and `bytes` is writable for its whole length.
        check(unsafe {
            ffi::p64_rdp_scanout(
                raw,
                bytes.as_mut_ptr(),
                bytes.len(),
                &mut width,
                &mut height,
            )
        })?;
        Ok(self.copy_scanout(width, height))
    }

    /// Scans out as [`Self::scanout`] does and returns before the GPU finishes.
    /// `None` when VI shows nothing. The next host access, scanout or frame
    /// rotation waits for it, because it still reads RDRAM, and reports a
    /// device that was lost under it.
    pub fn scanout_pending(&mut self) -> Result<Option<PendingScanout>, RdpError> {
        self.forget_picture();
        // SAFETY: `raw` is live and not in use elsewhere. `Drop` settles the
        // new scanout before the renderer goes.
        let submitted = unsafe { field::scanout_pending(self.raw()) }?;
        Ok(submitted.map(|submitted| self.outstanding.submit(submitted)))
    }

    /// Repeat the last visible [`Self::scanout_pending`] under the conditions
    /// of [`Self::repeat_scanout`].
    pub fn repeat_scanout_pending(&mut self) -> Result<PendingScanout, RdpError> {
        let latest = self.outstanding.latest().ok_or(RdpError::InvalidArgument)?;
        if let Some(error) = latest.failure() {
            return Err(error);
        }
        // SAFETY: `raw` is live and the mutable borrow excludes a host mapping.
        let status = unsafe { ffi::p64_rdp_repeat_scanout(self.raw()) };
        check(status).inspect_err(|_| self.outstanding.forget_latest())?;
        Ok(latest)
    }

    /// No later field can repeat the last picture.
    fn forget_picture(&mut self) {
        self.scanout_size = None;
        self.outstanding.forget_latest();
    }

    fn copy_scanout(&mut self, width: u32, height: u32) -> Scanout {
        let pixels = width as usize * height as usize;
        let rgba = self.scanout_bytes[..pixels * 4].as_chunks::<4>().0.to_vec();
        self.scanout_size = (pixels != 0).then_some((width, height));
        Scanout {
            width,
            height,
            rgba,
        }
    }
}

impl Rdp {
    /// Scans out as [`Self::scanout`] does, into an image this renderer owns
    /// instead of host memory, and submits the work to the queue. A dark field
    /// produces opaque black on a frontend device and `None` on an owned
    /// device. The image replaces an undelivered previous one.
    pub fn scanout_image(&mut self) -> Result<Option<ScanoutImage>, RdpError> {
        self.forget_picture();
        let mut image = ffi::Image::default();
        self.undelivered = false;
        // SAFETY: `raw` is live and the mutable borrow excludes a host mapping.
        check(unsafe { ffi::p64_rdp_scanout_image(self.raw(), &mut image) })?;
        self.undelivered = image.width != 0 && image.height != 0;
        Ok(self.undelivered.then(|| image.into()))
    }

    /// Scan out a field nobody sees: submit the same VI work as
    /// [`Self::scanout`] and [`Self::scanout_image`], but neither wait for it
    /// as the first does nor keep an image as the second does, so later
    /// scanouts continue exactly as if this one had been shown. Discards an
    /// undelivered image.
    pub fn skip_scanout(&mut self) -> Result<(), RdpError> {
        self.forget_picture();
        self.undelivered = false;
        // SAFETY: `raw` is live and the mutable borrow excludes a host mapping.
        check(unsafe { ffi::p64_rdp_skip_scanout(self.raw()) })
    }

    /// Hand the latest scanout image to a frontend. It stays valid, so the
    /// frontend can draw it again, until another is delivered or this renderer
    /// is dropped. `None` without an undelivered image.
    pub fn deliver_image(&mut self) -> Option<ScanoutImage> {
        if !std::mem::take(&mut self.undelivered) {
            return None;
        }
        let mut image = ffi::Image::default();
        // SAFETY: `raw` is live.
        check(unsafe { ffi::p64_rdp_deliver_image(self.raw(), &mut image) }).ok()?;
        Some(image.into())
    }

    /// Retain the last delivered image on a frontend device until the
    /// frontend has completed its use. Returns None if retention failed.
    pub fn retain_delivered_image(&self) -> Option<RetainedImage> {
        let context = self.frontend.as_ref()?;
        // SAFETY: the renderer is live and the returned reference keeps
        // both the allocating device and its context alive.
        let raw = unsafe { ffi::p64_rdp_retain_delivered_image(self.raw()) };
        Some(RetainedImage {
            raw: NonNull::new(raw)?,
            _rdram: Rc::clone(&self.rdram),
            _frontend: Rc::clone(context),
        })
    }
}

impl Drop for Rdp {
    fn drop(&mut self) {
        self.outstanding.settle();
        // SAFETY: `raw` came from `p64_rdp_create` and is destroyed once. Destruction
        // waits for all GPU and coherency work before `rdram` is freed.
        unsafe { ffi::p64_rdp_destroy(self.raw()) }
    }
}

/// Host RDRAM access while the renderer is idle.
///
/// Addresses and byte order are the guest's. Upstream stores RDRAM (and TMEM) as
/// little-endian 32-bit words, so guest byte `a` lives at host byte `a ^ 3`; that
/// representation stays private to this boundary.
pub struct RdramAccess<'a> {
    words: &'a mut [u8],
    raw: Option<NonNull<ffi::Rdp>>,
}

// Upstream's buffers hold 32-bit words as the little-endian GPU and host see them;
// only little-endian hosts are built and verified.
#[cfg(not(target_endian = "little"))]
compile_error!("pinch64-rdp supports only little-endian hosts");

const fn host_index(address: usize) -> usize {
    address ^ 3
}

impl RdramAccess<'_> {
    pub fn len(&self) -> usize {
        self.words.len()
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    /// Copies guest bytes starting at `address`; `None` if the range leaves RDRAM.
    pub fn read(&self, address: usize, out: &mut [u8]) -> Option<()> {
        address
            .checked_add(out.len())
            .filter(|&end| end <= self.words.len())?;
        let words = &*self.words;
        let head = ((4 - address % 4) % 4).min(out.len());
        let (head_out, rest) = out.split_at_mut(head);
        for (offset, byte) in head_out.iter_mut().enumerate() {
            *byte = words[host_index(address + offset)];
        }
        let start = address + head;
        let (body, tail) = rest.as_chunks_mut::<4>();
        for (index, chunk) in body.iter_mut().enumerate() {
            let host = start + 4 * index;
            let word = u32::from_le_bytes(words[host..host + 4].try_into().expect("four bytes"));
            *chunk = word.to_be_bytes();
        }
        let tail_start = start + 4 * body.len();
        for (offset, byte) in tail.iter_mut().enumerate() {
            *byte = words[host_index(tail_start + offset)];
        }
        Some(())
    }

    /// Stores guest bytes starting at `address`; `None` (and no change) if the range leaves RDRAM.
    pub fn write(&mut self, address: usize, bytes: &[u8]) -> Option<()> {
        address
            .checked_add(bytes.len())
            .filter(|&end| end <= self.words.len())?;
        let words = &mut *self.words;
        // Copy whole words at a time: each host word holds the guest word's
        // bytes reversed.
        let head = ((4 - address % 4) % 4).min(bytes.len());
        for (offset, &byte) in bytes[..head].iter().enumerate() {
            words[host_index(address + offset)] = byte;
        }
        let (body, tail) = bytes[head..].as_chunks::<4>();
        let start = address + head;
        for (index, chunk) in body.iter().enumerate() {
            let host = start + 4 * index;
            words[host..host + 4].copy_from_slice(&u32::from_be_bytes(*chunk).to_le_bytes());
        }
        let tail_start = start + 4 * body.len();
        for (offset, &byte) in tail.iter().enumerate() {
            words[host_index(tail_start + offset)] = byte;
        }
        if let Some(raw) = self.raw {
            // SAFETY: the renderer outlives this guard, which holds host
            // access. The range was checked above.
            let status =
                unsafe { ffi::p64_rdp_mark_host_write(raw.as_ptr(), address, bytes.len()) };
            debug_assert_eq!(status, ffi::OK);
        }
        Some(())
    }

    /// Big-endian guest halfword at a halfword-aligned `address`.
    pub fn read_u16(&self, address: usize) -> Option<u16> {
        let mut bytes = [0; 2];
        address.is_multiple_of(2).then_some(())?;
        self.read(address, &mut bytes)?;
        Some(u16::from_be_bytes(bytes))
    }

    /// Ends host access and publishes host writes to the renderer.
    /// If publishing fails, the renderer stays in host-access state and rejects
    /// further work.
    pub fn finish(mut self) -> Result<(), RdpError> {
        self.end_host_access()
    }

    fn end_host_access(&mut self) -> Result<(), RdpError> {
        let Some(raw) = self.raw.take() else {
            return Ok(());
        };
        // SAFETY: the renderer outlives this guard. Taking `raw` ensures that
        // host access ends at most once, including when publishing fails.
        check(unsafe { ffi::p64_rdp_end_host_access(raw.as_ptr()) })
    }
}

impl Drop for RdramAccess<'_> {
    fn drop(&mut self) {
        let _ = self.end_host_access();
    }
}

/// A command rejected at the boundary or by the renderer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CommandError {
    Length(CommandLengthError),
    Renderer(RdpError),
}

impl fmt::Display for CommandError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Length(e) => e.fmt(formatter),
            Self::Renderer(e) => write!(formatter, "the renderer rejected the command: {e}"),
        }
    }
}

impl std::error::Error for CommandError {}

fn check_creation(status: i32, info: &ffi::DeviceInfo) -> Result<(), RdpError> {
    if status == ffi::DEVICE_UNSUPPORTED
        && let Some(failure) = info.profile.failure.refusal(info.profile.import_check)
    {
        return Err(RdpError::Capability(failure));
    }
    check(status)
}

impl From<ffi::DeviceInfo> for DeviceInfo {
    fn from(info: ffi::DeviceInfo) -> Self {
        let text = c_text;
        Self {
            api_version: info.api_version,
            driver_version: info.driver_version,
            vendor_id: info.vendor_id,
            device_id: info.device_id,
            device_type: info.device_type,
            driver_id: info.driver_id,
            device_name: text(&info.device_name),
            driver_name: text(&info.driver_name),
            driver_info: text(&info.driver_info),
            rdram_imported: info.rdram_imported != 0,
            import_alignment: info.import_alignment,
            profile: DeviceProfile::from_device(&info),
            refused: Vec::new(),
        }
    }
}

// The shim NUL-terminates these fixed buffers; a missing terminator
// yields an empty name rather than a read past the buffer.
fn c_text(chars: &[std::ffi::c_char; 256]) -> String {
    let bytes = chars.map(|c| c.to_ne_bytes()[0]);
    CStr::from_bytes_until_nul(&bytes)
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

impl From<&ffi::Refusals> for Vec<RefusedDevice> {
    fn from(refusals: &ffi::Refusals) -> Self {
        let described = (refusals.total as usize).min(ffi::MAX_REFUSALS);
        refusals.entries[..described]
            .iter()
            .map(|entry| RefusedDevice {
                device_name: c_text(&entry.device_name),
                enumeration_index: entry.enumeration_index,
                reason: match entry.reason {
                    ffi::REFUSED_BY_CALLER => RefusalReason::Requested,
                    ffi::REFUSED_DEVICE_CREATION => RefusalReason::DeviceCreation,
                    _ => entry
                        .failure
                        .refusal(entry.import_check)
                        .map_or(RefusalReason::Unsupported, RefusalReason::Capability),
                },
            })
            .collect()
    }
}

/// Test support for the frontend device path, for this and other crates' tests.
#[doc(hidden)]
pub mod test_support {
    use super::*;

    /// A stand-in libretro frontend: a Vulkan 1.1 instance, a device negotiated
    /// on it through [`FrontendContext::create`] as a frontend's
    /// `create_device` call would, and a queue lock. Every renderer on
    /// [`Self::device`] must be dropped before this value.
    pub struct TestFrontend {
        owner: NonNull<ffi::TestInstance>,
        context: Option<Rc<FrontendContext>>,
        device: FrontendDevice,
    }

    // The test frontend submits nothing itself.
    unsafe extern "C" fn no_lock(_: *mut c_void) {}

    impl TestFrontend {
        pub fn new() -> Result<Self, RdpError> {
            let mut owner = std::ptr::null_mut();
            let mut instance = std::ptr::null_mut();
            let mut lookup = std::ptr::null_mut();
            // SAFETY: valid out-pointers.
            check(unsafe {
                ffi::p64_rdp_test_instance_create(&mut owner, &mut instance, &mut lookup)
            })?;
            let owner = NonNull::new(owner).ok_or(RdpError::Internal)?;
            // SAFETY: a live instance created through `lookup`; no GPU,
            // surface, extensions or features are requested.
            let created = unsafe {
                FrontendContext::create(
                    instance,
                    std::ptr::null_mut(),
                    0,
                    lookup,
                    super::FrontendNegotiation::Requirements {
                        extensions: std::ptr::null(),
                        extension_count: 0,
                        features: std::ptr::null(),
                    },
                )
            };
            match created {
                Ok((context, device)) => Ok(Self {
                    owner,
                    context: Some(Rc::new(context)),
                    device,
                }),
                Err(error) => {
                    // SAFETY: created above and not used again.
                    unsafe { ffi::p64_rdp_test_instance_destroy(owner.as_ptr()) };
                    Err(error)
                }
            }
        }

        /// The negotiated device, as a renderer's [`RdpDevice`].
        pub fn device(&self) -> RdpDevice {
            let context = Rc::clone(self.context.as_ref().expect("live until drop"));
            // SAFETY: the no-op functions accept any handle, forever.
            context
                .set_queue_lock(unsafe { QueueLock::new(no_lock, no_lock, std::ptr::null_mut()) });
            RdpDevice::Frontend { context }
        }

        /// Whether `rdp`, on a frontend's device, submitted drawing and has
        /// not waited for it. The GPU itself may be done.
        pub fn drawing_unwaited(rdp: &Rdp) -> bool {
            // SAFETY: the renderer is live.
            unsafe { ffi::p64_rdp_test_drawing_unwaited(rdp.raw()) != 0 }
        }

        /// Read a retained image after delivery, as a delayed frontend would.
        pub fn read_retained_image(held: &mut RetainedImage, image: &ScanoutImage) -> Vec<[u8; 4]> {
            let mut texels = vec![[0; 4]; (image.width * image.height) as usize];
            // SAFETY: `raw` is live, and `texels` holds every texel.
            check(unsafe {
                ffi::p64_rdp_test_read_retained_image(
                    held.raw.as_ptr(),
                    texels.as_mut_ptr().cast(),
                    texels.len() * 4,
                )
            })
            .expect("a delivered image");
            texels
        }

        /// The handles the frontend adopted.
        pub fn handles(&self) -> FrontendDevice {
            self.device
        }
    }

    impl Drop for TestFrontend {
        fn drop(&mut self) {
            let context = self.context.take().expect("dropped once");
            match Rc::try_unwrap(context) {
                Ok(context) => {
                    drop(context);
                    // SAFETY: the device was created on this instance, and no
                    // context or renderer on it remains.
                    unsafe {
                        ffi::p64_rdp_test_instance_destroy_device(
                            self.owner.as_ptr(),
                            self.device.device,
                        );
                        ffi::p64_rdp_test_instance_destroy(self.owner.as_ptr());
                    }
                }
                // A renderer outlives the frontend: leak the device rather
                // than destroy it under that renderer.
                Err(context) => {
                    std::mem::forget(context);
                    assert!(
                        std::thread::panicking(),
                        "a renderer outlived its test frontend"
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod host_upload_tests {
    use super::*;

    #[test]
    fn only_an_absent_override_uses_the_device_default() {
        for (value, expected) in [
            (
                Err(&std::env::VarError::NotPresent),
                HostUploadMode::DeviceDefault,
            ),
            (Ok("0"), HostUploadMode::Vulkan),
            (Ok("1"), HostUploadMode::Host),
            (Ok("2"), HostUploadMode::CountedHost),
            (Ok("3"), HostUploadMode::Vulkan),
        ] {
            assert_eq!(HostUploadMode::from_override(value), expected);
        }
    }

    #[test]
    fn default_host_uploads_follow_the_selected_vulkan_device() {
        let capabilities = |mode| {
            let rdp =
                Rdp::with_host_upload_modes(RDRAM_BASE_BYTES, RDRAM_ALIGNMENT, mode, mode).unwrap();
            let mut device = rdp.device().clone();
            let probes = [
                rdp.host_block_probe_stats().unwrap().0,
                rdp.host_tile_probe_stats().unwrap().0,
            ];
            // Both requested modes use the same device. Check the two
            // policy-dependent observations separately against the probes.
            let profile = &mut device.profile;
            assert_eq!(
                [profile.host_block_eligible, profile.host_tile_eligible],
                probes
            );
            profile.host_block_eligible = false;
            profile.host_tile_eligible = false;
            (device, probes)
        };
        let (device, explicit) = capabilities(HostUploadMode::Host);
        let (default_device, default) = capabilities(HostUploadMode::DeviceDefault);
        assert_eq!(default_device, device);
        let qualified = cfg!(windows)
            && (device.vendor_id, device.device_id, device.driver_id) == (0x1002, 0x7550, 1)
            && device.driver_version == 0x8001a0
            && device.device_name == "AMD Radeon RX 9070 XT"
            && device.driver_info == "26.11.2 (LLPC)";
        eprintln!("{}: explicit {explicit:?}, default {default:?}", device);
        if std::env::var_os("PINCH64_RDP_HOST_TILE_TEST_REQUIRE_CAPABLE").is_some() {
            assert!(
                explicit[1],
                "expected to exercise a host Tile copy on this device"
            );
        }
        assert_eq!(default, if qualified { explicit } else { [false; 2] });
    }
}

#[cfg(test)]
mod import_alignment_tests {
    use super::*;

    #[test]
    fn insufficient_import_alignment_still_publishes_native_effects() {
        // Smaller than llvmpipe's external-host requirement. The caller owns
        // only this alignment even if its pointer happens to be more aligned.
        const ALLOCATION_ALIGNMENT: usize = 64;
        let mut rdp = Rdp::with_rdram_alignment(RDRAM_BASE_BYTES, ALLOCATION_ALIGNMENT).unwrap();
        eprintln!(
            "{}, advertised import alignment {} bytes",
            rdp.device(),
            rdp.device().import_alignment,
        );
        if rdp.device().import_alignment > ALLOCATION_ALIGNMENT as u64 {
            assert!(!rdp.device().rdram_imported);
            let fallback = rdp.device().profile.import_fallback.unwrap();
            if std::env::var("PARALLEL_RDP_ALLOW_EXTERNAL_HOST").is_err() {
                assert_eq!(fallback.property, "minImportedHostPointerAlignment");
                assert_eq!(fallback.available, ALLOCATION_ALIGNMENT as u32);
            }
        }

        // Authored RGBA16 fill of a 64×32 framebuffer. Command fields follow
        // N64brew RDP Commands rev. 5947. The sample is inside the scissor.
        const FB: usize = 0x10_0000;
        for command in [
            [0x3f10_003f, FB as u32],   // SetColorImage
            [0x2d00_0000, 0x000f_c080], // SetScissor
            [0x2f30_0000, 0],           // SetOtherModes: FILL
            [0x3700_0000, 0x07c1_07c1], // SetFillColor
            [0x360f_c07c, 0],           // FillRectangle
            [0x2900_0000, 0],           // SyncFull
        ] {
            rdp.command(&command).unwrap();
        }
        let ram = rdp.rdram().unwrap();
        assert_eq!(ram.read_u16(FB + (64 + 1) * 2), Some(0x07c1));
        assert_eq!(ram.read_u16(FB - 2), Some(0));
    }
}

#[cfg(test)]
mod frontend_device_tests {
    use super::test_support::TestFrontend;
    use super::*;

    const FB: u32 = 0x10_0000;

    /// Fills a 320×240 RGBA16 framebuffer with one color and shows it with a
    /// 16-bit, non-antialiased VI (field formats as in `tests/vi_scanout.rs`).
    fn draw_and_show(rdp: &mut Rdp) {
        for command in [
            [0x3f10_013f, FB],          // SetColorImage, 320 wide
            [0x2d00_0000, 0x0050_03c0], // SetScissor 320×240
            [0x2f30_0000, 0],           // SetOtherModes: FILL
            [0x3700_0000, 0x07c1_07c1], // SetFillColor
            [0x364f_c3bc, 0],           // FillRectangle 0..319, 0..239
            [0x2900_0000, 0],           // SyncFull
        ] {
            rdp.command(&command).unwrap();
        }
        for (register, value) in [
            (ViRegister::Control, 2 | 3 << 8),
            (ViRegister::Origin, FB),
            (ViRegister::Width, 320),
            (ViRegister::Burst, 0x03e5_2239),
            (ViRegister::VTotal, 525),
            (ViRegister::HTotal, 3093),
            (ViRegister::HVideo, 108 << 16 | 748),
            (ViRegister::VVideo, 37 << 16 | 511),
            (ViRegister::VBurst, 0x000e << 16 | 0x0204),
            (ViRegister::XScale, 0x200),
            (ViRegister::YScale, 0x400),
        ] {
            rdp.set_vi_register(register, value).unwrap();
        }
    }

    #[test]
    fn rebuilding_a_processor_starts_with_fresh_memory_and_vi() {
        let frontend = TestFrontend::new().unwrap();
        for device in [RdpDevice::Own, frontend.device()] {
            rebuild_starts_fresh(&device);
        }
    }

    fn rebuild_starts_fresh(device: &RdpDevice) {
        let picture = |rdp: &mut Rdp| {
            draw_and_show(rdp);
            let scanout = rdp.scanout().unwrap();
            let mut ram = vec![0; 320 * 240 * 2];
            rdp.rdram().unwrap().read(FB as usize, &mut ram).unwrap();
            (ram, scanout.rgba)
        };
        let fresh = picture(&mut Rdp::on_device(RDRAM_BASE_BYTES, device).unwrap());
        let mut rdp = Rdp::on_device(RDRAM_BASE_BYTES, device).unwrap();
        let initial = rdp.continuation().unwrap().to_words();
        // A second replacement also exercises the reused device's pools.
        for tag in [0x51, 0xac] {
            draw_and_show(&mut rdp);
            // A frontend may still draw the image delivered last. The first
            // round keeps a retained reference and discards a newer
            // undelivered scanout; the second leaves the image to the
            // renderer alone, with the earlier delivery still retiring.
            let delivered = device.is_frontend().then(|| {
                if tag == 0xac {
                    rdp.scanout_image().unwrap().unwrap();
                    rdp.deliver_image().unwrap();
                }
                let image = rdp.scanout_image().unwrap().unwrap();
                rdp.deliver_image().unwrap();
                let mut held = rdp.retain_delivered_image().unwrap();
                let texels = TestFrontend::read_retained_image(&mut held, &image);
                if tag == 0x51 {
                    rdp.scanout_image().unwrap().unwrap();
                }
                ((tag == 0x51).then_some(held), image, texels)
            });
            assert!(!rdp.scanout().unwrap().rgba.is_empty());
            assert_ne!(rdp.continuation().unwrap().to_words(), initial);
            {
                let mut access = rdp.rdram().unwrap();
                access.write(0, &[tag; 4096]).unwrap();
                access.write(RDRAM_BASE_BYTES - 1, &[tag]).unwrap();
                access.finish().unwrap();
            }
            // The same RGBA16 Load Block used for TMEM restore.
            rdp.command(&[0x3d10_0000, 0]).unwrap();
            rdp.command(&[0x3300_0000, 0x007f_f000]).unwrap();
            assert!(rdp.tmem().unwrap().iter().all(|&v| v == tag));
            rdp.write_hidden_rdram(0, &[0; 32]).unwrap();

            rdp = rdp.rebuild().unwrap();
            if let Some((held, image, texels)) = delivered {
                if let Some(mut held) = held {
                    assert!(TestFrontend::read_retained_image(&mut held, &image) == texels);
                }
                // The renderer itself kept the delivered image.
                let mut again = rdp.retain_delivered_image().expect("rebuild keeps it");
                assert!(TestFrontend::read_retained_image(&mut again, &image) == texels);
                assert_eq!(rdp.deliver_image(), None, "the undelivered scanout is gone");
            }
            assert_eq!(rdp.continuation().unwrap().to_words(), initial);
            assert!(rdp.tmem().unwrap().iter().all(|&v| v == 0));
            assert!(rdp.hidden_rdram().unwrap().iter().all(|&v| v == 3));
            let mut ram = vec![0xff; RDRAM_BASE_BYTES];
            rdp.rdram().unwrap().read(0, &mut ram).unwrap();
            assert!(ram.iter().all(|&v| v == 0));
        }
        // A rebuilt processor draws what a fresh one draws.
        assert!(
            picture(&mut rdp) == fresh,
            "a rebuilt processor draws differently"
        );
    }

    #[test]
    fn a_pending_scanout_matches_a_waited_one_from_any_thread() {
        let mut waited = Rdp::new(RDRAM_BASE_BYTES).unwrap();
        let mut pending = Rdp::new(RDRAM_BASE_BYTES).unwrap();
        let mut expected = Vec::new();
        let mut pictures = Vec::new();
        // VI history remembers a blank field, so only the second shows nothing.
        let mut blank = 0;
        for color in [0x07c1, 0xf801, 0, 0, 0xf801, 0x003f] {
            for rdp in [&mut waited, &mut pending] {
                draw_and_show(rdp);
                rdp.command(&[0x3700_0000, color << 16 | color]).unwrap();
                rdp.command(&[0x364f_c3bc, 0]).unwrap();
                rdp.command(&[0x2900_0000, 0]).unwrap();
                if color == 0 {
                    rdp.set_vi_register(ViRegister::Control, 0).unwrap();
                }
            }
            let picture = waited.scanout().unwrap();
            let submitted = pending.scanout_pending().unwrap();
            assert_eq!(submitted.is_none(), picture.rgba.is_empty());
            blank += u32::from(submitted.is_none());
            if let Some(submitted) = submitted {
                expected.push(picture);
                pictures.push(submitted);
            }
            assert_eq!(
                pending.continuation().unwrap().to_words(),
                waited.continuation().unwrap().to_words()
            );
        }
        assert_eq!(blank, 1);
        // An unfinished picture can be discarded, and only the latest visible
        // one repeats.
        drop(pending.scanout_pending().unwrap().unwrap());
        expected.push(waited.scanout().unwrap());
        pictures.push(pending.repeat_scanout_pending().unwrap());
        assert_eq!(pending.repeat_scanout(), Err(RdpError::InvalidArgument));
        pending.skip_scanout().unwrap();
        assert_eq!(
            pending.repeat_scanout_pending().err(),
            Some(RdpError::InvalidArgument)
        );

        // One thread reads while this one keeps drawing and then drops the
        // renderer with pictures unread.
        let reader = std::thread::spawn(move || {
            pictures
                .into_iter()
                .map(|picture| picture.finish().unwrap())
                .collect::<Vec<_>>()
        });
        for _ in 0..4 {
            draw_and_show(&mut pending);
            pending.skip_scanout().unwrap();
        }
        let last = pending.scanout_pending().unwrap().unwrap();
        drop(pending);
        draw_and_show(&mut waited);
        assert!(last.finish().unwrap() == waited.scanout().unwrap());
        assert!(reader.join().unwrap() == expected);
    }

    fn send(
        rdp: &mut Rdp,
        commands: CommandList,
        registers: Vec<(ViRegister, u32)>,
    ) -> Result<PendingScanout, RdpError> {
        rdp.send_field(move |mut processor| {
            processor.submit(&commands)?;
            processor.scan_out(&registers)
        })
    }

    #[test]
    fn a_sent_field_draws_and_shows_what_the_same_calls_do() {
        let mut called = Rdp::new(RDRAM_BASE_BYTES).unwrap();
        let mut sent = Rdp::new(RDRAM_BASE_BYTES).unwrap();
        eprintln!("{}", sent.device());
        for rdp in [&mut called, &mut sent] {
            draw_and_show(rdp);
        }
        let mut pictures = Vec::new();
        for field in 0..6_u32 {
            // Of two dark fields VI history lets only the second show nothing.
            let control = if matches!(field, 3 | 4) {
                0
            } else {
                2 | 3 << 8
            };
            let registers = vec![(ViRegister::Control, control)];
            let mut list = CommandList::default();
            // Enough commands to fill several batches and the native queue.
            for step in 0..600 {
                let color = (field * 600 + step) << 1 | 1;
                list.command(&[0x3700_0000, color << 16 | color]).unwrap();
                list.command(&[0x364f_c3bc, 0]).unwrap();
                if step % 200 == 0 {
                    list.seal_render_pass();
                }
            }
            called.submit(&list).unwrap();
            for &(register, value) in &registers {
                called.set_vi_register(register, value).unwrap();
            }
            let expected = called.scanout().unwrap();
            assert_eq!(expected.rgba.is_empty(), field == 4);
            pictures.push((expected, send(&mut sent, list, registers).unwrap()));
            // Half of the fields meet a renderer that nothing waited for.
            if field % 2 == 0 {
                assert!(sent.tmem().unwrap() == called.tmem().unwrap());
                let mut memory = [vec![0; RDRAM_BASE_BYTES], vec![0; RDRAM_BASE_BYTES]];
                for (rdp, memory) in [&mut called, &mut sent].into_iter().zip(&mut memory) {
                    rdp.rdram().unwrap().read(0, memory).unwrap();
                }
                assert!(memory[0] == memory[1]);
            }
            assert_eq!(
                sent.repeat_scanout_pending().err(),
                Some(RdpError::InvalidArgument)
            );
        }
        // The last field may still be on its way.
        drop(sent);
        for (expected, picture) in pictures {
            assert!(picture.finish().unwrap() == expected);
        }
    }

    #[test]
    fn a_sent_drawing_reaches_the_next_field() {
        let mut called = Rdp::new(RDRAM_BASE_BYTES).unwrap();
        let mut sent = Rdp::new(RDRAM_BASE_BYTES).unwrap();
        for rdp in [&mut called, &mut sent] {
            draw_and_show(rdp);
        }
        let list = |color: u32| {
            let mut list = CommandList::default();
            list.command(&[0x3700_0000, color]).unwrap();
            list.command(&[0x364f_c3bc, 0]).unwrap();
            list
        };
        let before = called.scanout().unwrap();
        called.submit(&list(0x1235_1235)).unwrap();
        let drawing = list(0x1235_1235);
        sent.send_drawing(move |mut processor| processor.submit(&drawing))
            .unwrap();
        let picture = send(&mut sent, CommandList::default(), Vec::new()).unwrap();
        let expected = called.scanout().unwrap();
        assert!(expected != before);
        assert!(picture.finish().unwrap() == expected);
        // It has no picture to scan out to, and the error stays.
        sent.send_drawing(|mut processor| processor.scan_out(&[]))
            .unwrap();
        assert_eq!(sent.tmem().err(), Some(RdpError::InvalidArgument));
    }

    #[test]
    fn a_field_that_fails_stops_the_renderer_until_a_rebuild() {
        let mut rdp = Rdp::new(RDRAM_BASE_BYTES).unwrap();
        draw_and_show(&mut rdp);
        let picture = send(&mut rdp, CommandList::refused(), Vec::new()).unwrap();
        assert_eq!(picture.finish().err(), Some(RdpError::Internal));
        assert_eq!(rdp.rdram().err(), Some(RdpError::InvalidArgument));
        assert_eq!(rdp.tmem().err(), Some(RdpError::InvalidArgument));
        assert!(send(&mut rdp, CommandList::default(), Vec::new()).is_err());
        let mut rdp = rdp.rebuild().unwrap();
        draw_and_show(&mut rdp);
        rdp.rdram().unwrap().finish().unwrap();
        let picture = send(&mut rdp, CommandList::default(), Vec::new()).unwrap();
        assert!(!picture.finish().unwrap().rgba.is_empty());
        // Work can also fail behind its picture.
        let picture = rdp
            .send_field(|mut processor| {
                processor.scan_out(&[])?;
                processor.scan_out(&[])
            })
            .unwrap();
        assert!(!picture.finish().unwrap().rgba.is_empty());
        assert_eq!(rdp.tmem().err(), Some(RdpError::InvalidArgument));
    }

    #[test]
    fn a_panic_on_the_thread_fails_its_field_and_reaches_debug_callers() {
        use std::panic::{AssertUnwindSafe, catch_unwind};

        for rebuild in [false, true] {
            let mut rdp = Rdp::new(RDRAM_BASE_BYTES).unwrap();
            let picture = rdp.send_field(|_| panic!("a test of a panic")).unwrap();
            assert_eq!(picture.finish().err(), Some(RdpError::Internal));
            assert_eq!(rdp.tmem().err(), Some(RdpError::Internal));
            let retired = catch_unwind(AssertUnwindSafe(|| {
                if rebuild {
                    rdp.rebuild().unwrap().tmem().unwrap();
                } else {
                    drop(rdp);
                }
            }));
            assert_eq!(retired.is_err(), cfg!(debug_assertions));
        }
    }

    #[test]
    fn a_frontend_device_refuses_a_field() {
        let frontend = TestFrontend::new().unwrap();
        let mut rdp = Rdp::on_device(RDRAM_BASE_BYTES, &frontend.device()).unwrap();
        assert_eq!(
            send(&mut rdp, CommandList::default(), Vec::new()).err(),
            Some(RdpError::InvalidArgument)
        );
    }

    /// Without imported RDRAM, an upload can wait with host memory from before
    /// a field. On a busy host the field's readback often ends meanwhile, and
    /// the next field's drawing finds nothing left to protect.
    #[test]
    fn a_pending_scanout_shows_its_own_field_on_a_busy_host() {
        use std::{
            sync::Arc,
            time::{Duration, Instant},
        };
        let busy = Arc::new(());
        for _ in 0..2 * std::thread::available_parallelism().map_or(4, usize::from) {
            let busy = Arc::downgrade(&busy);
            std::thread::spawn(move || while busy.strong_count() > 0 {});
        }
        let mut rdp = Rdp::new(RDRAM_BASE_BYTES).unwrap();
        eprintln!("{}", rdp.device());
        draw_and_show(&mut rdp);
        let draw = |rdp: &mut Rdp, color: u32| {
            rdp.command(&[0x3700_0000, color << 16 | color]).unwrap();
            rdp.command(&[0x364f_c3bc, 0]).unwrap();
            rdp.command(&[0x2900_0000, 0]).unwrap();
        };
        let red = (0xf801, [248, 0, 0, 255]);
        let blue = (0x003f, [0, 0, 248, 255]);
        let shown = [red, blue].map(|(color, pixel)| {
            draw(&mut rdp, color);
            let picture = rdp.scanout().unwrap();
            assert_eq!(picture.rgba[picture.rgba.len() / 2 + 320], pixel);
            (color, picture)
        });
        let mut wrong = 0;
        let mut last: Option<(&Scanout, PendingScanout)> = None;
        for field in 0..150 {
            let (color, expected) = &shown[field % 2];
            draw(&mut rdp, *color);
            if let Some((expected, pending)) = last.take() {
                wrong += usize::from(pending.finish().unwrap() != *expected);
            }
            last = Some((expected, rdp.scanout_pending().unwrap().unwrap()));
            let submitted = Instant::now();
            while submitted.elapsed() < Duration::from_micros(field as u64 % 40 * 8) {}
        }
        assert_eq!(wrong, 0, "pictures with parts of another field");
    }

    #[test]
    fn a_device_lost_under_a_pending_scanout_stops_the_renderer() {
        let mut rdp = Rdp::new(RDRAM_BASE_BYTES).unwrap();
        draw_and_show(&mut rdp);
        rdp.scanout_pending().unwrap().unwrap();
        // SAFETY: `raw` is live.
        unsafe { ffi::p64_rdp_fail_pending_scanout(rdp.raw.as_ptr()) };
        assert!(rdp.rdram().is_err());
        assert!(rdp.hidden_rdram().is_err());
        assert!(rdp.rotate_frame_context().is_err());
        assert!(rdp.repeat_scanout_pending().is_err());
        assert!(rdp.scanout_pending().is_err());
        assert!(rdp.scanout().is_err());
        assert!(rdp.scanout_image().is_err());
        assert!(rdp.skip_scanout().is_err());
        assert!(rdp.tmem().is_err());
    }

    #[test]
    fn host_access_waits_for_every_scanout_that_reads_rdram() {
        let frontend = TestFrontend::new().unwrap();
        // The injected failure shows that host access asks for the scanout's
        // own fence, which draining the renderer's work doesn't cover.
        for device in [RdpDevice::Own, frontend.device()] {
            for skip in [false, true] {
                let mut rdp = Rdp::on_device(RDRAM_BASE_BYTES, &device).unwrap();
                draw_and_show(&mut rdp);
                rdp.rdram().unwrap().finish().unwrap();
                if skip {
                    rdp.skip_scanout().unwrap();
                } else {
                    rdp.scanout_image().unwrap().unwrap();
                }
                // SAFETY: `raw` is live.
                unsafe { ffi::p64_rdp_fail_pending_scanout(rdp.raw.as_ptr()) };
                assert!(rdp.rdram().is_err(), "skip {skip}");
            }
        }
    }

    #[test]
    fn a_skipped_scanout_continues_like_a_shown_one() {
        let frontend = TestFrontend::new().unwrap();
        for device in [RdpDevice::Own, frontend.device()] {
            let on_frontend = device.is_frontend();
            // Visible, blank twice, then visible again: VI history counts
            // fields and remembers a blank one.
            let fields = [true, false, false, true, true];
            let mut shown = Rdp::on_device(RDRAM_BASE_BYTES, &device).unwrap();
            let mut skipped = Rdp::on_device(RDRAM_BASE_BYTES, &device).unwrap();
            for (index, visible) in fields.into_iter().enumerate() {
                for rdp in [&mut shown, &mut skipped] {
                    draw_and_show(rdp);
                    if !visible {
                        rdp.set_vi_register(ViRegister::Control, 0).unwrap();
                    }
                }
                let picture = shown.scanout().unwrap();
                if index + 1 == fields.len() {
                    assert!(!picture.rgba.is_empty());
                    assert!(
                        skipped.scanout().unwrap() == picture,
                        "frontend {on_frontend}"
                    );
                } else {
                    skipped.skip_scanout().unwrap();
                }
                assert_eq!(
                    skipped.continuation().unwrap().to_words(),
                    shown.continuation().unwrap().to_words(),
                    "frontend {on_frontend}: field {index}"
                );
            }
            assert_ne!(
                shown.continuation().unwrap().to_words(),
                Rdp::on_device(RDRAM_BASE_BYTES, &device)
                    .unwrap()
                    .continuation()
                    .unwrap()
                    .to_words()
            );
            // A skipped field discards an undelivered image and leaves none,
            // so even an owned device can be rebuilt.
            skipped.scanout_image().unwrap().unwrap();
            skipped.skip_scanout().unwrap();
            assert_eq!(skipped.deliver_image(), None, "frontend {on_frontend}");
            skipped.rebuild().unwrap();
        }
    }

    #[test]
    fn a_negotiated_device_renders_what_an_owned_device_renders() {
        let frontend = TestFrontend::new().unwrap();
        let handles = frontend.handles();
        assert!(!handles.device.is_null() && !handles.queue.is_null());
        let mut outputs = Vec::new();
        let mut identities = Vec::new();
        for device in [RdpDevice::Own, frontend.device()] {
            let mut rdp = Rdp::on_device(RDRAM_BASE_BYTES, &device).unwrap();
            // Device defaults match on this identity, so a negotiated device
            // must report what the device's own instance reports. Negotiated
            // API, extensions, queue use and import can differ.
            let profile = rdp.device().profile;
            assert_eq!(
                profile.frontend,
                matches!(device, RdpDevice::Frontend { .. })
            );
            let narrow = !cfg!(pinch64_storage32);
            assert_eq!(profile.required.storage_buffer_8bit, narrow);
            assert_eq!(profile.required.storage_buffer_16bit, narrow);
            if narrow {
                assert!(
                    profile.supported.storage_buffer_8bit && profile.enabled.storage_buffer_8bit
                );
                assert!(
                    profile.supported.storage_buffer_16bit && profile.enabled.storage_buffer_16bit
                );
            }
            assert!(profile.enabled.render_pass_2);
            if profile.frontend {
                assert_eq!(profile.required.khr_8bit_storage, narrow);
                if narrow {
                    assert!(profile.enabled.khr_8bit_storage);
                }
                assert!(
                    profile.required.khr_create_renderpass2
                        && profile.enabled.khr_create_renderpass2
                );
            }
            identities.push(DeviceInfo {
                profile: DeviceProfile::default(),
                rdram_imported: false,
                ..rdp.device().clone()
            });
            draw_and_show(&mut rdp);
            let scanout = rdp.scanout().unwrap();
            let mut ram = vec![0; 320 * 240 * 2];
            rdp.rdram().unwrap().read(FB as usize, &mut ram).unwrap();
            outputs.push((ram, scanout.width, scanout.height, scanout.rgba));
        }
        assert!(outputs[0].0.chunks(2).all(|pixel| pixel == [0x07, 0xc1]));
        assert!(outputs[0] == outputs[1], "devices disagree");
        // lavapipe exposes VK_KHR_driver_properties; a 1.1 driver without it
        // would leave both names empty.
        assert!(!identities[0].driver_name.is_empty(), "{:?}", identities[0]);
        assert_eq!(identities[0], identities[1]);
    }

    #[test]
    fn a_blank_field_clears_the_delivered_picture() {
        let frontend = TestFrontend::new().unwrap();
        let mut rdp = Rdp::on_device(RDRAM_BASE_BYTES, &frontend.device()).unwrap();
        draw_and_show(&mut rdp);
        rdp.scanout_image().unwrap();
        let visible = rdp.deliver_image().unwrap();
        let mut previous = rdp.retain_delivered_image().unwrap();

        rdp.set_vi_register(ViRegister::Control, 0).unwrap();
        rdp.scanout_image().unwrap();
        rdp.scanout_image().unwrap();
        let blank = rdp.deliver_image().expect("replace the visible picture");
        let mut held = rdp.retain_delivered_image().unwrap();
        assert_eq!(rdp.scanout_image().unwrap(), Some(blank));
        assert!(
            TestFrontend::read_retained_image(&mut held, &blank)
                .iter()
                .all(|p| *p == [0, 0, 0, 255])
        );
        assert!(
            TestFrontend::read_retained_image(&mut previous, &visible)
                .iter()
                .any(|p| p[..3] != [0; 3])
        );
    }

    #[test]
    fn a_delivered_scanout_image_is_handed_over_once() {
        let frontend = TestFrontend::new().unwrap();
        let mut rdp = Rdp::on_device(RDRAM_BASE_BYTES, &frontend.device()).unwrap();
        // A frontend can still be showing a picture from a previous timeline.
        let dark = rdp.scanout_image().unwrap().unwrap();
        assert_eq!((dark.width, dark.height), (320, 240));
        assert_eq!(rdp.deliver_image(), Some(dark));
        assert_eq!(rdp.deliver_image(), None);

        draw_and_show(&mut rdp);
        let image = rdp.scanout_image().unwrap().expect("a visible field");
        // VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL.
        assert_eq!(image.layout, 5);
        assert!(image.image != 0 && image.view != 0 && image.width > 0 && image.height > 0);
        assert_eq!(rdp.deliver_image(), Some(image));
        assert_eq!(rdp.deliver_image(), None, "delivered once");
        // The image holds what a host scanout of the same VI state reads.
        // VK_FORMAT_R8G8B8A8_UNORM.
        assert_eq!(image.format, 37);
        let mut held = rdp.retain_delivered_image().unwrap();
        let texels = TestFrontend::read_retained_image(&mut held, &image);
        let scanout = rdp.scanout().unwrap();
        assert_eq!((scanout.width, scanout.height), (image.width, image.height));
        assert!(
            texels.iter().any(|texel| texel[..3] != [0; 3]),
            "a visible fill"
        );
        assert!(texels == scanout.rgba, "image and host scanout differ");

        // A newer field replaces an undelivered image before delivery.
        rdp.scanout_image().unwrap().unwrap();
        let newest = rdp.scanout_image().unwrap().unwrap();
        assert_eq!(rdp.deliver_image(), Some(newest));
        // Rotate past the shared-queue retirement window, then replace
        // the renderer before the frontend submits its use of the old image.
        for _ in 0..8 {
            rdp.scanout_image().unwrap().unwrap();
            rdp.deliver_image().unwrap();
        }
        let backing = Rc::downgrade(&rdp.rdram);
        drop(rdp);
        assert!(backing.upgrade().is_some());
        assert!(TestFrontend::read_retained_image(&mut held, &image) == texels);
        drop(held);
        assert!(backing.upgrade().is_none());
    }
}
