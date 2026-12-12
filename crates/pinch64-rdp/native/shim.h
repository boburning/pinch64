// SPDX-License-Identifier: GPL-3.0-or-later
//
// Narrow C ABI between Pinch64 and the pinned paraLLEl-RDP CommandProcessor.
// All functions are called from one owning thread; none of them throws.

#pragma once

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct p64_rdp p64_rdp;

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
};

// `rdram` must stay valid, unmoved and otherwise unaccessed except between
// p64_rdp_begin_host_access and p64_rdp_end_host_access until p64_rdp_destroy.
// `rdram_size` must be a power of two; the allocation must cover it rounded up
// to `rdram_alignment`, and `rdram` must be aligned to it.
int p64_rdp_create(void *rdram, size_t rdram_size, size_t rdram_alignment, size_t hidden_rdram_size,
                   unsigned host_block_mode, unsigned host_tile_mode, p64_rdp **out, struct p64_rdp_device_info *info);
void p64_rdp_destroy(p64_rdp *rdp);

// Enqueues one complete RDP command: an even count of 2 to 44 words (two per 64-bit
// command doubleword). Opcodes 0x00-0x07 are rejected: the command worker uses 0x01-0x05 for
// host meta-operations, and the guest-visible NOPs must not reach them.
int p64_rdp_enqueue(p64_rdp *rdp, const uint32_t *words, unsigned num_words);
// Ends the current pass in FIFO order. With submit set, the worker also
// submits its pending work to the GPU. Neither mode waits for completion.
int p64_rdp_flush_commands(p64_rdp *rdp, uint8_t submit);

// Waits until every enqueued command has completed and its RDRAM writes are
// visible in the host buffer, then permits host reads and writes of RDRAM.
int p64_rdp_begin_host_access(p64_rdp *rdp);
// Publishes host RDRAM writes before further commands. Retire the renderer
// if this fails. Host access stays active to block later commands.
int p64_rdp_end_host_access(p64_rdp *rdp);

// Copies `size` values of hidden RDRAM from value `offset` (one byte of
// coverage/"9th bit" data per RDRAM halfword in upstream's representation)
// after a full wait. The range must lie within hidden RDRAM.
int p64_rdp_read_hidden_rdram(p64_rdp *rdp, size_t offset, uint8_t *out, size_t size);
// Replaces `size` values of hidden RDRAM from value `offset`, in the same
// representation, after a full wait. The range must lie within hidden RDRAM.
// A failed flush leaves the renderer closed to commands until destruction.
int p64_rdp_write_hidden_rdram(p64_rdp *rdp, size_t offset, const uint8_t *in, size_t size);

// Copies the 4 KiB TMEM in upstream's representation after a full wait.
int p64_rdp_read_tmem(p64_rdp *rdp, uint8_t *out, size_t size);

// Scratch diagnostics from completed work. Does not drain queued commands.
int p64_rdp_host_block_stats(const p64_rdp *rdp, unsigned *capable, uint64_t *copied);
int p64_rdp_host_tile_stats(const p64_rdp *rdp, unsigned *capable, uint64_t *copied);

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

// Rotate Granite's frame context after a completed rendering request without VI.
int p64_rdp_rotate_frame_context(p64_rdp *rdp);

// Synchronously scans out with upstream default options; `out_rgba` receives
// width * height RGBA8 pixels when `capacity` bytes suffice.
int p64_rdp_scanout(p64_rdp *rdp, uint8_t *out_rgba, size_t capacity, unsigned *width, unsigned *height);

#ifdef __cplusplus
}
#endif
