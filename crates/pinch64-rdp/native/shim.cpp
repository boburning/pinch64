// SPDX-License-Identifier: GPL-3.0-or-later
//
// C ABI shim over the pinned paraLLEl-RDP CommandProcessor. It owns the Vulkan
// context/device and the processor; the caller owns the RDRAM allocation.
// No C++ exception crosses this boundary.

#include "shim.h"

#include "context.hpp"
#include "device.hpp"
#include "rdp_device.hpp"

#include <algorithm>
#include <cinttypes>
#include <cstdio>
#include <cstring>
#include <memory>
#include <mutex>
#include <new>
#include <string_view>

struct p64_rdp
{
	Vulkan::Context context;
	Vulkan::Device device;
	std::unique_ptr<RDP::CommandProcessor> processor;
	size_t hidden_rdram_size = 0;
	bool host_access = false;
	bool processor_work_pending = false;
	bool count_host_blocks = false;
	bool count_host_tiles = false;

	// Each mapping still performs its own host cache maintenance. Reuse only
	// the completed processor wait while no operation can enqueue more work.
	bool synchronize_processor()
	{
		if (processor_work_pending)
		{
			try
			{
				processor->idle();
			}
			catch (...)
			{
				processor->invalidate_host_block_retirement();
				throw;
			}
			// A missing mirror copy cannot be repaired by waiting again.
			if (processor->mirror_read_failed())
				return false;
			processor->arm_host_block_after_idle();
			processor_work_pending = false;
		}
		return true;
	}

	bool rotate_frame_context()
	{
		// Flushing and rotating can enqueue work even after the last readback.
		processor_work_pending = true;
		processor->begin_frame_context();
		processor->invalidate_host_block_retirement();
		return !processor->mirror_read_failed();
	}
};

namespace
{
void copy_string(char (&dst)[256], const char *src)
{
	std::strncpy(dst, src ? src : "", sizeof(dst) - 1);
	dst[sizeof(dst) - 1] = '\0';
}

void describe(const Vulkan::Device &device, p64_rdp_device_info &info)
{
	const auto &props = device.get_gpu_properties();
	const auto &features = device.get_device_features();
	info = {};
	info.api_version = props.apiVersion;
	info.driver_version = props.driverVersion;
	info.vendor_id = props.vendorID;
	info.device_id = props.deviceID;
	info.device_type = uint32_t(props.deviceType);
	info.driver_id = uint32_t(features.driver_id);
	info.import_alignment = features.host_memory_properties.minImportedHostPointerAlignment;
	copy_string(info.device_name, props.deviceName);
	copy_string(info.driver_name, features.vk12_props.driverName);
	copy_string(info.driver_info, features.vk12_props.driverInfo);
}

constexpr bool default_host_uploads_for(bool windows, const p64_rdp_device_info &info)
{
	// The PCI ID is shared by several boards. Match the device and driver
	// identity observed in the Windows playback and rebuild qualification.
	return windows && info.vendor_id == 0x1002 && info.device_id == 0x7550 &&
	       info.driver_id == VK_DRIVER_ID_AMD_PROPRIETARY &&
	       info.driver_version == 0x8001a0 &&
	       std::string_view(info.device_name) == "AMD Radeon RX 9070 XT" &&
	       std::string_view(info.driver_info) == "26.11.2 (LLPC)";
}

// Exercise the Windows selection on hosts other than the qualified board.
static_assert([] {
	constexpr p64_rdp_device_info qualified = {
		0, 0x8001a0, 0x1002, 0x7550, 2, VK_DRIVER_ID_AMD_PROPRIETARY, 0, 0, 0,
		"AMD Radeon RX 9070 XT", "AMD proprietary driver", "26.11.2 (LLPC)"};
	auto sibling = qualified;
	sibling.device_name[18] = '\0'; // Radeon RX 9070, which shares this PCI ID.
	auto driver_build = qualified;
	++driver_build.driver_version;
	auto driver_release = qualified;
	driver_release.driver_info[6] = '3';
	return default_host_uploads_for(true, qualified) && !default_host_uploads_for(false, qualified) &&
	       !default_host_uploads_for(true, sibling) && !default_host_uploads_for(true, driver_build) &&
	       !default_host_uploads_for(true, driver_release);
}(), "Host upload defaults require the qualified Windows board and driver.");

bool default_host_uploads(const p64_rdp_device_info &info)
{
#ifdef _WIN32
	return default_host_uploads_for(true, info);
#else
	return default_host_uploads_for(false, info);
#endif
}

// Volk uses a global vkGetDeviceProcAddr while loading a device table.
// Serialize creation from loader initialization through table loading.
std::mutex creation_lock;

bool power_of_two(size_t value)
{
	return value != 0 && (value & (value - 1)) == 0;
}
}

extern "C" int p64_rdp_create(void *rdram, size_t rdram_size, size_t rdram_alignment, size_t hidden_rdram_size,
                              unsigned host_block_mode, unsigned host_tile_mode, p64_rdp **out, p64_rdp_device_info *info)
{
	if (!rdram || !out || !info || !power_of_two(rdram_size) || !power_of_two(rdram_alignment) ||
	    (reinterpret_cast<uintptr_t>(rdram) & (rdram_alignment - 1)) != 0)
		return P64_RDP_INVALID_ARGUMENT;
	*out = nullptr;
	try
	{
		std::lock_guard<std::mutex> hold(creation_lock);
		if (!Vulkan::Context::init_loader(nullptr))
			return P64_RDP_LOADER_UNAVAILABLE;

		std::unique_ptr<p64_rdp> rdp(new p64_rdp);
		if (!rdp->context.init_instance_and_device(nullptr, 0, nullptr, 0))
			return P64_RDP_NO_DEVICE;
		rdp->device.set_context(rdp->context);
		describe(rdp->device, *info);

		// Upstream rounds imported bytes up to the device's alignment. Use
		// its ordinary mirror path when the caller cannot cover that range.
		RDP::CommandProcessorFlags flags = RDP::COMMAND_PROCESSOR_FLAG_HOST_VISIBLE_HIDDEN_RDRAM_BIT |
		                                   RDP::COMMAND_PROCESSOR_FLAG_HOST_VISIBLE_TMEM_BIT;
		if (info->import_alignment > rdram_alignment || info->import_alignment > rdram_size)
			flags |= RDP::COMMAND_PROCESSOR_FLAG_DISABLE_HOST_IMPORT_BIT;

		const bool default_uploads = default_host_uploads(*info);
		const auto enabled = [default_uploads](unsigned mode) {
			return mode == P64_RDP_HOST_UPLOAD_HOST || mode == P64_RDP_HOST_UPLOAD_COUNTED ||
			       (mode == P64_RDP_HOST_UPLOAD_DEVICE_DEFAULT && default_uploads);
		};
		rdp->count_host_blocks = host_block_mode == P64_RDP_HOST_UPLOAD_COUNTED;
		rdp->count_host_tiles = host_tile_mode == P64_RDP_HOST_UPLOAD_COUNTED;
		rdp->processor.reset(new RDP::CommandProcessor(rdp->device, rdram, 0, rdram_size,
		                                               hidden_rdram_size, flags,
		                                               enabled(host_block_mode), rdp->count_host_blocks,
		                                               enabled(host_tile_mode), rdp->count_host_tiles));
		if (!rdp->processor->device_is_supported())
			return P64_RDP_DEVICE_UNSUPPORTED;
		// Upstream also checks device support, PARALLEL_RDP_ALLOW_EXTERNAL_HOST and
		// import success. Only an imported buffer maps to the caller's own pages.
		rdp->processor->idle();
		info->rdram_imported = rdp->processor->uses_imported_rdram() ? 1u : 0u;
		if (info->rdram_imported)
		{
			if (rdp->processor->begin_read_rdram(true) != rdram)
				return P64_RDP_INTERNAL_ERROR;
			if (!rdp->processor->end_write_rdram())
				return P64_RDP_INTERNAL_ERROR;
		}
		rdp->processor->set_host_block_imported(info->rdram_imported != 0);
		rdp->hidden_rdram_size = hidden_rdram_size;
		*out = rdp.release();
		return P64_RDP_OK;
	}
	catch (const std::bad_alloc &)
	{
		return P64_RDP_ALLOCATION_FAILED;
	}
	catch (...)
	{
		return P64_RDP_INTERNAL_ERROR;
	}
}

extern "C" void p64_rdp_destroy(p64_rdp *rdp)
{
	if (!rdp)
		return;
	try
	{
		// Retire all GPU and coherency work before the caller may free RDRAM.
		if (rdp->processor)
		{
			rdp->processor->invalidate_host_block_retirement();
			rdp->processor->idle();
			if (rdp->count_host_blocks)
				std::fprintf(stderr, "p64-host-block capable=%u copied=%" PRIu64 "\n",
				             unsigned(rdp->processor->host_block_probe_capable()),
				             rdp->processor->copied_host_blocks());
			if (rdp->count_host_tiles)
				std::fprintf(stderr, "p64-host-tile capable=%u copied=%" PRIu64 "\n",
				             unsigned(rdp->processor->host_tile_probe_capable()),
				             rdp->processor->copied_host_tiles());
		}
		rdp->processor.reset();
		rdp->device.wait_idle();
	}
	catch (...)
	{
	}
	delete rdp;
}

extern "C" int p64_rdp_enqueue(p64_rdp *rdp, const uint32_t *words, unsigned num_words)
{
	if (!rdp || !words || num_words == 0 || num_words > 44 || (num_words & 1) != 0 || rdp->host_access)
		return P64_RDP_INVALID_ARGUMENT;
	// Defense in depth: never let a guest word reach upstream's meta-operations.
	if (((words[0] >> 24) & 63) < 8)
		return P64_RDP_INVALID_ARGUMENT;
	try
	{
		// Enqueue can fail after handing off work to the processor.
		rdp->processor_work_pending = true;
		rdp->processor->enqueue_command(num_words, words);
		return P64_RDP_OK;
	}
	catch (...)
	{
		rdp->processor->invalidate_host_block_retirement();
		return P64_RDP_INTERNAL_ERROR;
	}
}

extern "C" int p64_rdp_flush_commands(p64_rdp *rdp, uint8_t submit)
{
	if (!rdp || rdp->host_access || submit > 1)
		return P64_RDP_INVALID_ARGUMENT;
	try
	{
		rdp->processor_work_pending = true;
		if (submit)
			rdp->processor->flush();
		else
			rdp->processor->seal_render_pass();
		return P64_RDP_OK;
	}
	catch (...)
	{
		rdp->processor->invalidate_host_block_retirement();
		return P64_RDP_INTERNAL_ERROR;
	}
}

extern "C" int p64_rdp_begin_host_access(p64_rdp *rdp)
{
	if (!rdp || rdp->host_access)
		return P64_RDP_INVALID_ARGUMENT;
	try
	{
		if (!rdp->synchronize_processor())
			return P64_RDP_INTERNAL_ERROR;
		// For imported memory this maps the same pages and invalidates host caches when the
		// memory type requires it. In upstream's copy fallback the caller's pointer is already
		// authoritative after the timeline wait, and the device mirror is not host-mapped.
		if (rdp->processor->uses_imported_rdram() && !rdp->processor->begin_read_rdram(true))
			return P64_RDP_INTERNAL_ERROR;
		rdp->host_access = true;
		return P64_RDP_OK;
	}
	catch (...)
	{
		return P64_RDP_INTERNAL_ERROR;
	}
}

extern "C" int p64_rdp_end_host_access(p64_rdp *rdp)
{
	if (!rdp || !rdp->host_access)
		return P64_RDP_INVALID_ARGUMENT;
	try
	{
		if (rdp->processor->uses_imported_rdram() && !rdp->processor->end_write_rdram())
			return P64_RDP_INTERNAL_ERROR;
		rdp->host_access = false;
		return P64_RDP_OK;
	}
	catch (...)
	{
		return P64_RDP_INTERNAL_ERROR;
	}
}

extern "C" int p64_rdp_read_hidden_rdram(p64_rdp *rdp, size_t offset, uint8_t *out, size_t size)
{
	if (!rdp || (!out && size) || offset > rdp->hidden_rdram_size || size > rdp->hidden_rdram_size - offset ||
	    rdp->host_access)
		return P64_RDP_INVALID_ARGUMENT;
	try
	{
		if (!rdp->synchronize_processor())
			return P64_RDP_INTERNAL_ERROR;
		auto *hidden = static_cast<const uint8_t *>(rdp->processor->begin_read_hidden_rdram(true));
		if (!hidden)
			return P64_RDP_INTERNAL_ERROR;
		if (size)
			std::memcpy(out, hidden + offset, size);
		return P64_RDP_OK;
	}
	catch (...)
	{
		return P64_RDP_INTERNAL_ERROR;
	}
}

extern "C" int p64_rdp_write_hidden_rdram(p64_rdp *rdp, size_t offset, const uint8_t *in, size_t size)
{
	if (!rdp || (!in && size) || offset > rdp->hidden_rdram_size || size > rdp->hidden_rdram_size - offset ||
	    rdp->host_access)
		return P64_RDP_INVALID_ARGUMENT;
	try
	{
		// The buffer is host-visible (COMMAND_PROCESSOR_FLAG_HOST_VISIBLE_HIDDEN_RDRAM_BIT).
		// After the timeline wait no command reads or writes it; unmapping with write
		// access flushes the host writes for the next command.
		if (!rdp->synchronize_processor())
			return P64_RDP_INTERNAL_ERROR;
		auto *hidden = static_cast<uint8_t *>(rdp->processor->begin_read_hidden_rdram(true));
		if (!hidden)
			return P64_RDP_INTERNAL_ERROR;
		// Keep further commands blocked if the host bytes cannot be published.
		rdp->host_access = true;
		if (size)
			std::memcpy(hidden + offset, in, size);
		if (!rdp->processor->end_write_hidden_rdram())
			return P64_RDP_INTERNAL_ERROR;
		rdp->host_access = false;
		return P64_RDP_OK;
	}
	catch (...)
	{
		return P64_RDP_INTERNAL_ERROR;
	}
}

extern "C" int p64_rdp_read_tmem(p64_rdp *rdp, uint8_t *out, size_t size)
{
	if (!rdp || !out || size != 0x1000 || rdp->host_access)
		return P64_RDP_INVALID_ARGUMENT;
	try
	{
		// After the timeline wait, upstream's TMEM update pass has written the final
		// contents back to this buffer.
		if (!rdp->synchronize_processor())
			return P64_RDP_INTERNAL_ERROR;
		auto *tmem = static_cast<const uint8_t *>(rdp->processor->get_tmem());
		if (!tmem)
			return P64_RDP_INTERNAL_ERROR;
		std::memcpy(out, tmem, size);
		return P64_RDP_OK;
	}
	catch (...)
	{
		return P64_RDP_INTERNAL_ERROR;
	}
}

extern "C" int p64_rdp_host_tile_stats(const p64_rdp *rdp, unsigned *capable, uint64_t *copied)
{
	if (!rdp || !capable || !copied)
		return P64_RDP_INVALID_ARGUMENT;
	*capable = rdp->processor->host_tile_probe_capable();
	*copied = rdp->processor->copied_host_tiles();
	return P64_RDP_OK;
}

extern "C" int p64_rdp_host_block_stats(const p64_rdp *rdp, unsigned *capable, uint64_t *copied)
{
	if (!rdp || !capable || !copied)
		return P64_RDP_INVALID_ARGUMENT;
	*capable = rdp->processor->host_block_probe_capable();
	*copied = rdp->processor->copied_host_blocks();
	return P64_RDP_OK;
}

extern "C" int p64_rdp_read_continuation(p64_rdp *rdp, p64_rdp_continuation *out)
{
	if (!rdp || !out || rdp->host_access)
		return P64_RDP_INVALID_ARGUMENT;
	try
	{
		auto state = rdp->processor->read_continuation();
		*out = {state.primitive_index, state.vi_frame_count, uint32_t(state.vi_previous_frame_blank)};
		return P64_RDP_OK;
	}
	catch (...)
	{
		return P64_RDP_INTERNAL_ERROR;
	}
}

extern "C" int p64_rdp_set_continuation(p64_rdp *rdp, const p64_rdp_continuation *state)
{
	if (!rdp || !state || state->vi_previous_frame_blank > 1 || rdp->host_access)
		return P64_RDP_INVALID_ARGUMENT;
	try
	{
		rdp->processor->invalidate_host_block_retirement();
		rdp->processor->set_continuation({state->primitive_index, state->vi_frame_count,
		                                   state->vi_previous_frame_blank != 0});
		rdp->processor->invalidate_host_block_retirement();
		return P64_RDP_OK;
	}
	catch (...)
	{
		rdp->processor->invalidate_host_block_retirement();
		return P64_RDP_INTERNAL_ERROR;
	}
}

extern "C" int p64_rdp_set_vi_register(p64_rdp *rdp, unsigned reg, uint32_t value)
{
	if (!rdp || reg >= unsigned(RDP::VIRegister::Count) || rdp->host_access)
		return P64_RDP_INVALID_ARGUMENT;
	try
	{
		rdp->processor->set_vi_register(RDP::VIRegister(reg), value);
		return P64_RDP_OK;
	}
	catch (...)
	{
		return P64_RDP_INTERNAL_ERROR;
	}
}

extern "C" int p64_rdp_rotate_frame_context(p64_rdp *rdp)
{
	if (!rdp || rdp->host_access)
		return P64_RDP_INVALID_ARGUMENT;
	try
	{
		if (rdp->processor->mirror_read_failed())
			return P64_RDP_INTERNAL_ERROR;
		rdp->processor->invalidate_host_block_retirement();
		return rdp->rotate_frame_context() ? P64_RDP_OK : P64_RDP_INTERNAL_ERROR;
	}
	catch (const std::bad_alloc &)
	{
		rdp->processor->invalidate_host_block_retirement();
		return P64_RDP_ALLOCATION_FAILED;
	}
	catch (...)
	{
		rdp->processor->invalidate_host_block_retirement();
		return P64_RDP_INTERNAL_ERROR;
	}
}

extern "C" int p64_rdp_scanout(p64_rdp *rdp, uint8_t *out_rgba, size_t capacity, unsigned *width, unsigned *height)
{
	if (!rdp || !width || !height || rdp->host_access)
		return P64_RDP_INVALID_ARGUMENT;
	try
	{
		if (rdp->processor->mirror_read_failed())
			return P64_RDP_INTERNAL_ERROR;
		unsigned w = 0, h = 0;
		int status = P64_RDP_OK;
		// Scanout and frame rotation can submit work, including on an error path.
		rdp->processor_work_pending = true;
		rdp->processor->invalidate_host_block_retirement();
		{
			// Release the staging buffer and fence before rotating the frame context.
			RDP::VIScanoutBuffer scanout;
			if (!rdp->processor->scanout_async_buffer(scanout))
				return P64_RDP_ALLOCATION_FAILED;
			if (scanout.width && scanout.height)
			{
				if (!scanout.buffer || !scanout.fence || !scanout.fence->wait_timeout(UINT64_MAX))
					return P64_RDP_INTERNAL_ERROR;
				// Resolving VI sources can overlap a failed mirror copy.
				if (rdp->processor->mirror_read_failed())
					return P64_RDP_INTERNAL_ERROR;
				w = scanout.width;
				h = scanout.height;
				static_assert(sizeof(RDP::RGBA) == sizeof(uint32_t));
				if (!out_rgba || size_t(w) > capacity / sizeof(RDP::RGBA) / h)
					status = P64_RDP_INVALID_ARGUMENT;
				else
				{
					const size_t bytes = size_t(w) * h * sizeof(RDP::RGBA);
					if (bytes > scanout.buffer->get_create_info().size)
						return P64_RDP_INTERNAL_ERROR;
					const auto *pixels = rdp->device.map_host_buffer(
					    *scanout.buffer, Vulkan::MEMORY_ACCESS_READ_BIT | Vulkan::MEMORY_ACCESS_FAIL_ON_INVALIDATE_ERROR_BIT);
					if (!pixels)
						return P64_RDP_INTERNAL_ERROR;
					std::memcpy(out_rgba, pixels, bytes);
					rdp->device.unmap_host_buffer(*scanout.buffer, Vulkan::MEMORY_ACCESS_READ_BIT);
				}
			}
		}
		// Recycle the command pools and staging resources used by this field.
		if (!rdp->rotate_frame_context())
			return P64_RDP_INTERNAL_ERROR;
		*width = w;
		*height = h;
		return status;
	}
	catch (const std::bad_alloc &)
	{
		return P64_RDP_ALLOCATION_FAILED;
	}
	catch (...)
	{
		rdp->processor->invalidate_host_block_retirement();
		return P64_RDP_INTERNAL_ERROR;
	}
}
