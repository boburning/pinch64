// SPDX-License-Identifier: GPL-3.0-or-later
//
// Narrow C ABI between Pinch64 and the pinned paraLLEl-RDP CommandProcessor.
// The owner and its field thread take turns: one thread at a time calls these
// functions. Only a pending scanout may be waited for, read and freed on another
// thread meanwhile. None of them throws.

#pragma once

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct p64_rdp p64_rdp;
typedef struct p64_rdp_retained_image p64_rdp_retained_image;
typedef struct p64_rdp_frontend_context p64_rdp_frontend_context;
typedef void *(*p64_rdp_create_device_fn)(void *gpu, void *opaque, const void *info);
typedef void (*p64_rdp_queue_lock_fn)(void *handle);

enum p64_rdp_status
{
	P64_RDP_OK = 0,
	P64_RDP_LOADER_UNAVAILABLE = 1,
	P64_RDP_NO_DEVICE = 2,
	P64_RDP_DEVICE_UNSUPPORTED = 3,
	P64_RDP_ALLOCATION_FAILED = 4,
	P64_RDP_INTERNAL_ERROR = 5,
	P64_RDP_INVALID_ARGUMENT = 6
};

enum p64_rdp_host_upload_mode
{
	P64_RDP_HOST_UPLOAD_VULKAN = 0,
	P64_RDP_HOST_UPLOAD_HOST = 1,
	P64_RDP_HOST_UPLOAD_COUNTED = 2,
	P64_RDP_HOST_UPLOAD_DEVICE_DEFAULT = 3
};

// Names are null or pointers to immutable, NUL-terminated literals in Rust or the shim.
// They never refer to a driver, a frontend, an environment variable or an input.
struct p64_rdp_check
{
	const char *stage;
	const char *property;
	uint32_t required;
	uint32_t available;
};

struct p64_rdp_limits
{
	uint32_t stage_storage_buffers;
	uint32_t layout_storage_buffers;
	uint32_t stage_resources;
	uint32_t descriptor_sets;
	uint32_t push_bytes;
	uint32_t uniform_bytes;
	uint32_t storage_bytes;
	uint32_t texel_elements;
	uint32_t invocations;
	uint32_t group_x;
	uint32_t group_y;
	uint32_t shared_bytes;
	uint32_t dispatch_x;
	uint32_t dispatch_y;
	uint32_t dispatch_z;
	uint32_t image_2d;
	uint32_t image_layers;
	uint32_t attachments;
};

struct p64_rdp_profile
{
	struct p64_rdp_limits minimum;
	struct p64_rdp_limits limits;
	uint32_t negotiated_api;
	uint32_t frontend;
	uint32_t supported;
	uint32_t enabled;
	uint32_t graphics_family;
	uint32_t compute_family;
	uint32_t transfer_family;
	uint32_t compute_on_graphics;
	uint32_t transfer_on_compute;
	uint32_t scale;
	uint32_t small_arithmetic;
	uint32_t subgroup_binning;
	uint32_t ubershader;
	uint32_t synchronous;
	uint32_t async_fallback;
	uint32_t host_block;
	uint32_t host_tile;
	uint32_t subgroup_size;
	// Why an import was skipped or a mirror would be unsafe, even if import succeeded.
	struct p64_rdp_check import_check;
	struct p64_rdp_check mirror_check;
	struct p64_rdp_check failure;
};

struct p64_rdp_device_info
{
	uint32_t api_version;
	uint32_t driver_version;
	uint32_t vendor_id;
	uint32_t device_id;
	uint32_t device_type;
	uint32_t driver_id;
	// 1 when upstream's RDRAM mapping is the caller's allocation (imported with
	// VK_EXT_external_memory_host), 0 when upstream mirrors RDRAM in its own buffer.
	uint32_t rdram_imported;
	uint32_t reserved;
	uint64_t import_alignment;
	char device_name[256];
	char driver_name[256];
	char driver_info[256];
	struct p64_rdp_profile profile;
};

// Private, synchronous callbacks. The caller supplies the table on each
// operation. Nothing retains it or passes a Vulkan handle through it.
// During choose and failed_import the initialized destination belongs
// exclusively to the callback. The returned check strings are static.
struct p64_rdp_choices
{
	uint32_t host_block;
	uint32_t host_tile;
	uint32_t async_fallback;
};

struct p64_rdp_policy
{
	uint32_t (*rank)(uint32_t api, uint32_t type);
	struct p64_rdp_check (*features)(uint32_t api, uint32_t supported, uint32_t enabled);
	struct p64_rdp_choices (*choose)(struct p64_rdp_device_info *info, size_t alignment, size_t bytes,
	                                 uint32_t allow_import, uint32_t block_mode, uint32_t tile_mode);
	void (*failed_import)(struct p64_rdp_profile *profile, struct p64_rdp_check cause);
};

enum p64_rdp_refusal_reason
{
	// The caller asked to skip this candidate (diagnostics and tests).
	P64_RDP_REFUSED_BY_CALLER = 1,
	// Granite could not create a device on it.
	P64_RDP_REFUSED_DEVICE_CREATION = 2,
	// The device lacks features paraLLEl-RDP requires.
	P64_RDP_REFUSED_UNSUPPORTED = 3
};

#define P64_RDP_MAX_REFUSALS 8

struct p64_rdp_refusal
{
	uint32_t reason;
	// The candidate's position in the instance's physical device enumeration.
	uint32_t enumeration_index;
	char device_name[256];
	struct p64_rdp_check failure;
	struct p64_rdp_check import_check;
};

// Candidates refused before a device was selected, in the order tried. `total`
// counts every refusal; only the first P64_RDP_MAX_REFUSALS are described.
// `selected_index` is the selected device's position in the enumeration, read
// back from the created context, or UINT32_MAX when none was selected.
struct p64_rdp_refusals
{
	uint32_t total;
	uint32_t selected_index;
	struct p64_rdp_refusal entries[P64_RDP_MAX_REFUSALS];
};

// `rdram` must stay valid, unmoved and otherwise unaccessed except between
// p64_rdp_begin_host_access and p64_rdp_end_host_access until p64_rdp_destroy.
// `rdram_size` must be a power of two; the allocation must cover it rounded up
// to `rdram_alignment`, and `rdram` must be aligned to it.
//
// Candidates are tried in Granite's preference order (discrete, integrated,
// CPU, other; enumeration order within a type) until one creates a device
// that meets paraLLEl-RDP's requirements. GRANITE_VULKAN_DEVICE_INDEX, when
// it names an enumerated device, makes that device the only candidate. For
// diagnostics and tests, bit i of `refuse_mask` fails the i-th candidate's
// paraLLEl-RDP support check, after its processor is built, and bit i of
// `fail_creation_mask` fails its device creation. A nonzero storage ceiling
// lowers the reported stage limit for a diagnostic. With no candidate left,
// the status is P64_RDP_DEVICE_UNSUPPORTED when some device was created and
// then refused, and P64_RDP_NO_DEVICE otherwise. Any other failure, or an
// exception, ends the search with its own status. After the argument checks,
// `refusals` is filled whatever the status, and `*out` is null unless the
// status is P64_RDP_OK. `scale` is the launch-only rendering scale, 1 or 2.
// At 2 progressive scanouts have twice the native width and height and
// serrated fields twice the width, while RDRAM and every guest-visible
// readback stay at native resolution. A rebuild keeps it.
int p64_rdp_create(const struct p64_rdp_policy *policy,
                   void *rdram, size_t rdram_size, size_t rdram_alignment, size_t hidden_rdram_size,
                   unsigned host_block_mode, unsigned host_tile_mode, unsigned scale, uint32_t refuse_mask,
                   uint32_t fail_creation_mask, uint32_t storage_ceiling, p64_rdp **out,
                   struct p64_rdp_device_info *info,
                   struct p64_rdp_refusals *refusals);
// Retire the processor, zero the same caller-owned RDRAM allocation, and
// initialize a fresh processor on the existing Vulkan context and device, so
// compiled pipelines survive. The caller must own the handle exclusively and
// have no active host access. On an owned device no scanout image may be
// delivered or retained. On a frontend device, images the frontend may still
// draw stay alive until the next delivery (after an error, until destroy),
// and the frontend's queue lock must be installed. After any error, only
// p64_rdp_destroy may follow.
int p64_rdp_rebuild(const struct p64_rdp_policy *policy,
                    p64_rdp *rdp, void *rdram, size_t rdram_size, size_t rdram_alignment,
                    size_t hidden_rdram_size, unsigned host_block_mode, unsigned host_tile_mode,
                    struct p64_rdp_device_info *info);
void p64_rdp_destroy(p64_rdp *rdp);

// The handles a libretro frontend receives from Vulkan context negotiation
// (v1 or v2). The queue supports graphics, compute and, when a
// surface was given, presentation to it.
struct p64_rdp_frontend_device
{
	void *gpu;
	void *device;
	void *queue;
	uint32_t queue_family_index;
};

// Creates a device on the frontend's `instance` for paraLLEl-RDP and hands it
// to the frontend, keeping a Granite context that describes it. Arguments are
// v1 extension and feature requirements or a synchronous v2 wrapper and its
// opaque state. The wrapper receives a borrowed VkDeviceCreateInfo and
// returns a VkDevice or null. The `gpu` and `surface` arguments may
// be null. The context must outlive every renderer created on it and be
// destroyed before the frontend destroys the device.
int p64_rdp_frontend_context_create(const struct p64_rdp_policy *policy,
                                    void *instance, void *gpu, uint64_t surface, void *get_instance_proc_addr,
                                    const char *const *device_extensions, unsigned device_extension_count,
                                    const void *required_features, p64_rdp_create_device_fn wrapper, void *opaque,
                                    p64_rdp_frontend_context **out,
                                    struct p64_rdp_frontend_device *device);
// Waits for the device to idle, holding the queue lock of the latest renderer
// created on it, if any, and leaves the device to the frontend.
void p64_rdp_frontend_context_destroy(p64_rdp_frontend_context *frontend);

// Test support: a Vulkan instance for p64_rdp_frontend_context_create, as a
// frontend would create it, and destruction of a device created on it.
typedef struct p64_rdp_test_instance p64_rdp_test_instance;
int p64_rdp_test_instance_create(p64_rdp_test_instance **out, void **instance, void **get_instance_proc_addr);
void p64_rdp_test_instance_destroy_device(p64_rdp_test_instance *owner, void *device);
void p64_rdp_test_instance_destroy(p64_rdp_test_instance *owner);
// Test support: whether a renderer on a frontend's device submitted drawing
// and has not waited for it.
int p64_rdp_test_drawing_unwaited(const p64_rdp *rdp);
// Test support: copies the delivered image's texels (4 bytes each, rows
// packed) to `out`.
int p64_rdp_test_read_retained_image(p64_rdp_retained_image *held, uint8_t *out, size_t capacity);

// Install or replace the shared queue lock between renderer calls.
void p64_rdp_frontend_context_set_queue_lock(p64_rdp_frontend_context *frontend, p64_rdp_queue_lock_fn lock,
                                             p64_rdp_queue_lock_fn unlock, void *lock_handle);
// As p64_rdp_create, on a frontend context. Every queue submission holds the
// current queue lock installed on the context.
int p64_rdp_create_on_frontend(const struct p64_rdp_policy *policy,
                               p64_rdp_frontend_context *frontend, void *rdram, size_t rdram_size,
                               size_t rdram_alignment, size_t hidden_rdram_size, unsigned host_block_mode,
                               unsigned host_tile_mode, unsigned scale, p64_rdp **out,
                               struct p64_rdp_device_info *info);

// Enqueues one complete RDP command: an even count of 2 to 44 words (two per 64-bit
// command doubleword). Opcodes 0x00-0x07 are rejected: the command worker uses 0x01-0x05 for
// host meta-operations, and the guest-visible NOPs must not reach them.
int p64_rdp_enqueue(p64_rdp *rdp, const uint32_t *words, unsigned num_words);
// Enqueues several commands in order, as p64_rdp_enqueue does each. `words`
// holds every command's word count followed by its words, at most
// P64_RDP_BATCH_WORDS in all. Rejects the whole batch if one command is invalid.
// The worker's queue (4,096 words) must hold a whole batch.
#define P64_RDP_BATCH_WORDS 512
int p64_rdp_enqueue_batch(p64_rdp *rdp, const uint32_t *words, unsigned num_words);
// Ends the current pass in FIFO order. With submit set, the worker also
// submits its pending work to the GPU. Neither mode waits for completion.
int p64_rdp_flush_commands(p64_rdp *rdp, uint8_t submit);

// Call once on a further thread that will use renderers. Upstream keeps command
// pools per registered thread. This one shares the pools of the thread that
// created the device, so never use a renderer from both at the same time.
void p64_rdp_register_thread(void);

// Waits until every enqueued command has completed and its RDRAM writes are
// visible in the host buffer, then permits host reads and writes of RDRAM.
int p64_rdp_begin_host_access(p64_rdp *rdp);
// Reports bytes stored during host access. Mirrored RDRAM uploads only
// reported pages.
int p64_rdp_mark_host_write(p64_rdp *rdp, size_t offset, size_t size);
// 1 KiB pages copied into mirrored RDRAM since creation.
int p64_rdp_mirror_uploads(const p64_rdp *rdp, uint64_t *pages);
// Publishes host RDRAM writes before further commands. Retire the renderer
// if this fails. Host access stays active to block later commands.
int p64_rdp_end_host_access(p64_rdp *rdp);

// Copies `size` values of hidden RDRAM from value `offset` (one byte of
// coverage/"9th bit" data per RDRAM halfword in upstream's representation)
// after a full wait. The range must lie within hidden RDRAM.
int p64_rdp_read_hidden_rdram(p64_rdp *rdp, size_t offset, uint8_t *out, size_t size);
// `size` values of hidden RDRAM from value `offset`, in the same representation.
typedef struct
{
	size_t offset;
	const uint8_t *in;
	size_t size;
} p64_rdp_hidden_span;
// Replaces the values of every span after one full wait. Each span must lie
// within hidden RDRAM and overlap no other. A failed flush leaves the
// renderer closed to commands until destruction.
int p64_rdp_write_hidden_rdram(p64_rdp *rdp, const p64_rdp_hidden_span *spans, size_t count);

// Copies the 4 KiB TMEM in upstream's representation after a full wait.
int p64_rdp_read_tmem(p64_rdp *rdp, uint8_t *out, size_t size);

// Scratch diagnostics from completed work. Does not drain queued commands.
int p64_rdp_host_block_stats(const p64_rdp *rdp, unsigned *capable, uint64_t *copied);
int p64_rdp_host_tile_stats(const p64_rdp *rdp, unsigned *capable, uint64_t *copied);
// How many renderer buffers the current processor took over from a retired one.
int p64_rdp_reused_scratch_buffers(const p64_rdp *rdp, unsigned *reused);

// Scalar continuation for the current scanout options. No Vulkan resources.
struct p64_rdp_continuation
{
	uint32_t primitive_index;
	uint32_t vi_frame_count;
	uint32_t vi_previous_frame_blank;
};
// Drain the command processor before transferring continuation. Read only at a
// published guest boundary; set only on a rebuilt processor before new drawing.
int p64_rdp_read_continuation(p64_rdp *rdp, struct p64_rdp_continuation *out);
int p64_rdp_set_continuation(p64_rdp *rdp, const struct p64_rdp_continuation *state);

// VI register indices follow RDP::VIRegister.
int p64_rdp_set_vi_register(p64_rdp *rdp, unsigned reg, uint32_t value);
// Host display policy for later scanouts, on by default: with `enabled` zero
// the VI scans out as if VI_CTRL bit 2 (gamma dither) were clear, so a still
// source gives the same pixels every time. Guest registers, RDRAM and the
// continuation are untouched, and a rebuild keeps the setting. Cannot fail.
void p64_rdp_set_vi_gamma_dither(p64_rdp *rdp, int enabled);

// Compile the pipelines of ordinary passes in the background, so that the first
// pass finds them ready. For a new renderer.
int p64_rdp_prepare_pipelines(p64_rdp *rdp);
// Join the compiler worker, on a frontend device without any use of the queue
// (an owned one first finishes its queued commands). For a renderer that is
// then leaked because its frontend replaced the device. Later pipelines compile
// where they are needed.
void p64_rdp_stop_compiler(p64_rdp *rdp);

// Rotate Granite's frame context after a completed rendering request without VI.
int p64_rdp_rotate_frame_context(p64_rdp *rdp);
// Prepare the same progressive scanout and rotate without replacing the pixels.
int p64_rdp_repeat_scanout(p64_rdp *rdp);
// Test hooks. The renderer also rotates the frame context after this many
// passes since the last rotation (512 unless set; 0 is refused). The stats
// read the passes submitted so far and the rotations the budget caused; they
// do not drain queued commands.
int p64_rdp_set_pass_budget(p64_rdp *rdp, uint64_t passes);
int p64_rdp_pass_budget_stats(const p64_rdp *rdp, uint64_t *passes, uint64_t *rotations);

// Synchronously scans out with upstream default options, less gamma dither
// after p64_rdp_set_vi_gamma_dither switched it off; `out_rgba` receives
// width * height RGBA8 pixels when `capacity` bytes suffice.
int p64_rdp_scanout(p64_rdp *rdp, uint8_t *out_rgba, size_t capacity, unsigned *width, unsigned *height);

// A submitted scanout whose pixels the GPU may still be writing.
typedef struct p64_rdp_pending_scanout p64_rdp_pending_scanout;
// Submits the scanout of p64_rdp_scanout and returns without waiting for it.
// `out` is null and the size zero when VI shows nothing. The next host access,
// scanout or frame rotation on this renderer waits for it first and fails if
// the device was lost. The caller frees every pending scanout before it
// destroys the renderer.
int p64_rdp_scanout_pending(p64_rdp *rdp, p64_rdp_pending_scanout **out, unsigned *width, unsigned *height);
// Waits for a pending scanout and copies its pixels, as p64_rdp_scanout does.
// This and the free may run on any thread, one call at a time per scanout,
// while another thread uses the renderer.
int p64_rdp_read_pending_scanout(p64_rdp_pending_scanout *pending, uint8_t *out_rgba, size_t capacity);
void p64_rdp_free_pending_scanout(p64_rdp_pending_scanout *pending);
// Test hook. The next wait for the latest pending scanout fails.
void p64_rdp_fail_pending_scanout(p64_rdp *rdp);

// A scanout image the renderer owns, in VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL
// on the renderer's queue family. Handles are Vulkan non-dispatchable handles.
struct p64_rdp_image
{
	uint64_t image;
	uint64_t view;
	uint32_t format;
	uint32_t layout;
	uint32_t width;
	uint32_t height;
};

// Scans out with the options of p64_rdp_scanout into an image instead of host
// memory and submits the work. A dark field produces an opaque black image on
// a frontend device and a zeroed `out` on an owned device. The image
// replaces the previous undelivered one. The VI may still read RDRAM after the
// return; the next host access or scanout waits for it.
int p64_rdp_scanout_image(p64_rdp *rdp, struct p64_rdp_image *out);
// Records and submits the work of p64_rdp_scanout_image without waiting for it
// or keeping an image, for a field nobody sees. The VI continuation advances as
// a scanout's does, and any undelivered image is discarded. As after
// p64_rdp_scanout_image, the VI may still read RDRAM.
int p64_rdp_skip_scanout(p64_rdp *rdp);
// Marks the latest scanout image as delivered and describes it. It stays valid
// until another is delivered or the renderer is destroyed, so a frontend can
// draw it again; a replaced image lives until work submitted after the next
// visible field completes. That covers a frontend that submits each use of an
// image on the shared queue before the core's next field, as RetroArch does,
// but deferred submissions also require the reference below. Fails without
// a latest image.
int p64_rdp_deliver_image(p64_rdp *rdp, struct p64_rdp_image *out);
// Keep a delivered frontend image and its allocating device across renderer
// replacement. Returns NULL on failure. Keep the RDRAM allocation, frontend
// context and queue lock live until releasing this reference exactly once.
p64_rdp_retained_image *p64_rdp_retain_delivered_image(const p64_rdp *rdp);
void p64_rdp_release_image(p64_rdp_retained_image *held);

#ifdef __cplusplus
}
#endif
