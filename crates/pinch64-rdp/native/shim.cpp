// SPDX-License-Identifier: GPL-3.0-or-later
//
// C ABI shim over the pinned paraLLEl-RDP CommandProcessor. It owns the Granite
// device and the processor, and either its own Vulkan context or a reference to
// a frontend context; the caller owns the RDRAM allocation.
// No C++ exception crosses this boundary.

#include "shim.h"

#include "context.hpp"
#include "device.hpp"
#include "rdp_device.hpp"
#include "environment.hpp"
#include "capabilities.hpp"
#include "thread_id.hpp"

#include <algorithm>
#include <cinttypes>
#include <cstdio>
#include <cstring>
#include <memory>
#include <mutex>
#include <new>
#include <string_view>
#include <type_traits>
#include <vector>

// A Granite context around a device a libretro frontend owns. The context
// created the device during negotiation and released it, so destroying the
// context waits for the device but leaves it alive.
struct p64_rdp_frontend_context
{
	Vulkan::Context context;
	p64_rdp_profile profile{};
	// The frontend's queue lock, replaced at a serialized context reset.
	// Destroying the context waits for the device idle, which needs every
	// queue externally synchronized.
	p64_rdp_queue_lock_fn lock = nullptr;
	p64_rdp_queue_lock_fn unlock = nullptr;
	void *lock_handle = nullptr;
};

// The image must release its Granite resources before the allocating device.
// Rust keeps the backing allocation and context live until the device drops.
struct p64_rdp_retained_image
{
	std::shared_ptr<Vulkan::Device> owner;
	Vulkan::ImageHandle image;
};

struct p64_rdp
{
	// Declared before `device`, which refers to it; null on a frontend context.
	std::unique_ptr<Vulkan::Context> owned_context;
	// The frontend context this device runs on, or null on an owned context.
	p64_rdp_frontend_context *frontend = nullptr;
	std::shared_ptr<Vulkan::Device> device_owner = std::make_shared<Vulkan::Device>();
	Vulkan::Device &device = *device_owner;
	p64_rdp_profile profile{};
	// The scanout image of the latest field, and the one last delivered to a
	// frontend, which it may draw again until another is delivered.
	Vulkan::ImageHandle latest_image;
	Vulkan::ImageHandle delivered_image;
	// Images delivered before, which work the frontend submitted earlier
	// may still sample. They are released after the next field's
	// submission, whose completion Granite waits for before destroying them.
	std::vector<Vulkan::ImageHandle> retiring_images;
	std::unique_ptr<RDP::CommandProcessor> processor;
	void *rdram = nullptr;
	size_t rdram_size = 0;
	size_t rdram_alignment = 0;
	size_t hidden_rdram_size = 0;
	// Launch-only rendering scale, 1 or 2. A rebuild keeps it.
	unsigned scale = 1;
	bool host_access = false;
	bool processor_work_pending = false;
	// The latest scanout that was not waited for reads RDRAM until this
	// signals. Neither the processor's idle nor a frame rotation waits for it.
	Vulkan::Fence pending_scanout;
	// Test hook: the next wait for `pending_scanout` reports a lost device.
	bool fail_pending_scanout = false;
	bool count_host_blocks = false;
	bool count_host_tiles = false;
	// Host display policy for every scanout, not guest state: no continuation
	// carries it and a rebuild keeps it. Off, the VI adds no gamma dither
	// noise, so equal sources scan out as equal pixels.
	bool vi_gamma_dither = true;

	// The upstream defaults, less what the host switched off.
	RDP::ScanoutOptions scanout_options() const
	{
		RDP::ScanoutOptions options;
		options.vi.gamma_dither = vi_gamma_dither;
		return options;
	}

	// Each mapping still performs its own host cache maintenance. Reuse only
	// the completed processor wait while no operation can enqueue more work.
	bool synchronize_processor()
	{
		if (!finish_pending_scanout())
			return false;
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

	// Granite only logs a failed submission or wait, so for pending scanouts
	// this is also where the owning thread learns of a lost device.
	bool finish_pending_scanout()
	{
		if (!pending_scanout)
			return true;
		// A failed fence stays, so every later use of the renderer fails too.
		if (fail_pending_scanout || !pending_scanout->wait_timeout(UINT64_MAX))
			return false;
		pending_scanout.reset();
		return true;
	}

	// Fence a scanout that hands out no fence of its own. The empty submission
	// follows the VI's RDRAM read on its queue.
	void fence_scanout()
	{
		device.submit_empty(Vulkan::CommandBuffer::Type::AsyncCompute, &pending_scanout);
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
	// On a frontend instance, which Granite treats as Vulkan 1.1, Granite
	// keeps only the driver ID from VK_KHR_driver_properties. Device defaults
	// match on the driver name and info too, so read them the same way.
	const auto properties2 = device.get_instance_table().vkGetPhysicalDeviceProperties2;
	if (info.driver_name[0] == '\0' && features.supports_driver_properties && properties2)
	{
		VkPhysicalDeviceDriverProperties driver = { VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES };
		VkPhysicalDeviceProperties2 queried = { VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2 };
		queried.pNext = &driver;
		properties2(device.get_physical_device(), &queried);
		copy_string(info.driver_name, driver.driverName);
		copy_string(info.driver_info, driver.driverInfo);
	}
}

struct RadeonDefaults
{
	bool host_uploads;
	bool async_fallback;
};

constexpr RadeonDefaults radeon_defaults(bool windows, const p64_rdp_device_info &info)
{
	// Several boards share the PCI ID. Qualify uploads and rasterizer
	// compilation separately on the exact board and driver build.
	if (!windows || info.vendor_id != 0x1002 || info.device_id != 0x7550 ||
	    info.driver_id != VK_DRIVER_ID_AMD_PROPRIETARY ||
	    std::string_view(info.device_name) != "AMD Radeon RX 9070 XT")
		return {};

	const std::string_view release(info.driver_info);
	const bool driver_26_11_2 = info.driver_version == 0x8001a0 && release == "26.11.2 (LLPC)";
	const bool driver_26_12_1 = info.driver_version == 0x8001a8 && release == "26.12.1 (LLPC)";
	return { driver_26_11_2, driver_26_11_2 || driver_26_12_1 };
}

// Exercise the Windows selection on hosts other than the qualified board.
static_assert([] {
	constexpr p64_rdp_device_info november = {
		0, 0x8001a0, 0x1002, 0x7550, 2, VK_DRIVER_ID_AMD_PROPRIETARY, 0, 0, 0,
		"AMD Radeon RX 9070 XT", "AMD proprietary driver", "26.11.2 (LLPC)"};
	constexpr p64_rdp_device_info december = {
		0, 0x8001a8, 0x1002, 0x7550, 2, VK_DRIVER_ID_AMD_PROPRIETARY, 0, 0, 0,
		"AMD Radeon RX 9070 XT", "AMD proprietary driver", "26.12.1 (LLPC)"};
	constexpr auto both = radeon_defaults(true, november);
	constexpr auto rasterizer = radeon_defaults(true, december);
	const auto neither = [](RadeonDefaults defaults) {
		return !defaults.host_uploads && !defaults.async_fallback;
	};
	auto sibling = december;
	sibling.device_name[18] = '\0'; // Radeon RX 9070, which shares this PCI ID.
	auto mixed = november;
	mixed.driver_version = december.driver_version;
	auto reverse = december;
	reverse.driver_version = november.driver_version;
	return both.host_uploads && both.async_fallback && !rasterizer.host_uploads && rasterizer.async_fallback &&
	       neither(radeon_defaults(false, november)) && neither(radeon_defaults(false, december)) &&
	       neither(radeon_defaults(true, sibling)) && neither(radeon_defaults(true, mixed)) &&
	       neither(radeon_defaults(true, reverse));
}(), "Renderer defaults require the qualified Windows board and driver.");

RadeonDefaults radeon_defaults(const p64_rdp_device_info &info)
{
#ifdef _WIN32
	return radeon_defaults(true, info);
#else
	return radeon_defaults(false, info);
#endif
}

// On this build compiling the generic rasterizer can block the first draw
// for two seconds. Use the existing cold specialization path until ready.
constexpr bool adreno_fallback(bool android_arm64_storage32, const p64_rdp_device_info &info)
{
	return android_arm64_storage32 && info.vendor_id == 0x5143 && info.device_id == 0x06040001 &&
	       info.driver_id == VK_DRIVER_ID_QUALCOMM_PROPRIETARY && info.driver_version == 0x801f6000 &&
	       info.api_version == VK_MAKE_API_VERSION(0, 1, 1, 128) &&
	       std::string_view(info.device_name) == "Adreno (TM) 640" &&
	       std::string_view(info.driver_info) ==
	           "Driver Build: 83a0eede45, If3f4a1ab82, 1637303585\nDate: 11/18/21\n"
	           "Compiler Version: EV031.32.02.15\nDriver Branch: \n";
}

static_assert([] {
	constexpr p64_rdp_device_info phone = {
		VK_MAKE_API_VERSION(0, 1, 1, 128), 0x801f6000, 0x5143, 0x06040001, 1, VK_DRIVER_ID_QUALCOMM_PROPRIETARY,
		0, 0, 0, "Adreno (TM) 640", "Qualcomm Technologies Inc. Adreno Vulkan Driver",
		"Driver Build: 83a0eede45, If3f4a1ab82, 1637303585\nDate: 11/18/21\n"
		"Compiler Version: EV031.32.02.15\nDriver Branch: \n"};
	auto other = phone;
	other.device_id++;
	auto newer = phone;
	newer.driver_version++;
	auto rebuilt = phone;
	rebuilt.driver_info[14] = '7';
	return adreno_fallback(true, phone) && !adreno_fallback(false, phone) && !adreno_fallback(true, other) &&
	       !adreno_fallback(true, newer) && !adreno_fallback(true, rebuilt);
}(), "Cold specialization requires the qualified Android build, GPU and driver.");

#if defined(__ANDROID__) && defined(__aarch64__)
constexpr bool android_arm64_storage32 = Profile::storage32;
#else
constexpr bool android_arm64_storage32 = false;
#endif

// Volk uses a global vkGetDeviceProcAddr while loading a device table.
// Serialize creation from loader initialization through table loading.
std::mutex creation_lock;

bool power_of_two(size_t value)
{
	return value != 0 && (value & (value - 1)) == 0;
}
}

namespace
{
bool valid_scale(unsigned scale)
{
	return scale == 1 || (!Profile::storage32 && scale == 2);
}

bool valid_rdram(void *rdram, size_t rdram_size, size_t rdram_alignment)
{
	return rdram && power_of_two(rdram_size) && power_of_two(rdram_alignment) &&
	       (reinterpret_cast<uintptr_t>(rdram) & (rdram_alignment - 1)) == 0;
}

// Builds the processor on `rdp->device`, whose context is already set.
// `refuse` fails the support check, for diagnostics and tests.
int initialize_processor(p64_rdp *rdp, void *rdram, size_t rdram_size, size_t rdram_alignment,
                         size_t hidden_rdram_size, unsigned host_block_mode, unsigned host_tile_mode,
                         p64_rdp_device_info *info, bool refuse = false,
                         RDP::Renderer::ScratchBuffers scratch = {})
{
	describe(rdp->device, *info);

	// Also run on rebuild. The device properties are unchanged, the launch
	// overrides and success of a fresh host allocation need not be.
	auto &profile = info->profile;
	profile = rdp->profile;
	profile.scale = rdp->scale;
	const char *allow = std::getenv("PARALLEL_RDP_ALLOW_EXTERNAL_HOST");
	Profile::choose_memory(profile, info->import_alignment, rdram_alignment, rdram_size,
	                       !allow || std::strtol(allow, nullptr, 0) > 0);
	if (profile.failure.stage)
		return P64_RDP_DEVICE_UNSUPPORTED;

	RDP::CommandProcessorFlags flags = RDP::COMMAND_PROCESSOR_FLAG_HOST_VISIBLE_HIDDEN_RDRAM_BIT |
	                                   RDP::COMMAND_PROCESSOR_FLAG_HOST_VISIBLE_TMEM_BIT;
	// A frontend can revoke its device between calls and unload the core.
	// No command or fence worker may outlive such a call. The compiler worker
	// uses only the device. It ends with the processor or p64_rdp_stop_compiler.
	if (!rdp->owned_context)
		flags |= RDP::COMMAND_PROCESSOR_FLAG_FRONTEND_BIT;
	if (profile.import_check.stage)
		flags |= RDP::COMMAND_PROCESSOR_FLAG_DISABLE_HOST_IMPORT_BIT;
	if (profile.mirror_check.stage)
		flags |= RDP::COMMAND_PROCESSOR_FLAG_REQUIRE_HOST_IMPORT_BIT;

	const auto defaults = radeon_defaults(*info);
	if (defaults.async_fallback || adreno_fallback(android_arm64_storage32, *info))
		flags |= RDP::COMMAND_PROCESSOR_FLAG_ASYNC_RASTERIZER_FALLBACK_BIT;
	// Upstream still renders every pass at native scale for RDRAM, so
	// guest-visible memory does not depend on the scale.
	if (rdp->scale == 2)
		flags |= RDP::COMMAND_PROCESSOR_FLAG_UPSCALING_2X_BIT;

	const auto enabled = [defaults](unsigned mode) {
		return mode == P64_RDP_HOST_UPLOAD_HOST || mode == P64_RDP_HOST_UPLOAD_COUNTED ||
		       (mode == P64_RDP_HOST_UPLOAD_DEVICE_DEFAULT && defaults.host_uploads);
	};
	rdp->count_host_blocks = host_block_mode == P64_RDP_HOST_UPLOAD_COUNTED;
	rdp->count_host_tiles = host_tile_mode == P64_RDP_HOST_UPLOAD_COUNTED;
	// A failed import can stop construction before the command ring starts.
	// Only install a complete processor, including when rebuilding in place.
	const char *import_failure = nullptr;
	auto processor = std::make_unique<RDP::CommandProcessor>(rdp->device, rdram, 0, rdram_size,
	                                                         hidden_rdram_size, flags, import_failure,
	                                                         enabled(host_block_mode), rdp->count_host_blocks,
	                                                         enabled(host_tile_mode), rdp->count_host_tiles,
	                                                         std::move(scratch));
	if (import_failure)
		Profile::failed_import(profile, import_failure);
	if (profile.failure.stage || refuse || !processor->device_is_supported() ||
	    (!rdp->owned_context && processor->has_queue_workers()))
		return P64_RDP_DEVICE_UNSUPPORTED;
	rdp->processor = std::move(processor);
	// Each pass allocates descriptor sets in the current frame context, which
	// only rotation recycles, and a guest can submit thousands of short passes
	// between scanouts. The renderer rotates after this many passes since the
	// last rotation, between passes, so no pass boundary moves.
	rdp->processor->set_render_pass_budget(512);
	// Only a successful import maps to the caller's own pages.
	rdp->processor->idle();
	info->rdram_imported = rdp->processor->uses_imported_rdram() ? 1u : 0u;
	if (info->rdram_imported)
	{
		if (rdp->processor->begin_read_rdram(true) != rdram)
			return P64_RDP_INTERNAL_ERROR;
		if (!rdp->processor->end_write_rdram())
			return P64_RDP_INTERNAL_ERROR;
	}
	else if (!profile.import_check.stage)
		return P64_RDP_INTERNAL_ERROR;
	rdp->processor->set_host_block_imported(info->rdram_imported != 0);
	profile.small_arithmetic = rdp->processor->small_arithmetic();
	profile.subgroup_binning = rdp->processor->subgroup_binning();
	profile.ubershader = rdp->processor->ubershader();
	profile.synchronous = rdp->processor->force_sync_shader();
	profile.async_fallback = rdp->processor->async_fallback();
	profile.host_block = rdp->processor->host_block_probe_capable();
	profile.host_tile = rdp->processor->host_tile_probe_capable();
	rdp->rdram = rdram;
	rdp->rdram_size = rdram_size;
	rdp->rdram_alignment = rdram_alignment;
	rdp->hidden_rdram_size = hidden_rdram_size;
	rdp->processor_work_pending = false;
	return P64_RDP_OK;
}

int finish_create(std::unique_ptr<p64_rdp> rdp, void *rdram, size_t rdram_size, size_t rdram_alignment,
                  size_t hidden_rdram_size, unsigned host_block_mode, unsigned host_tile_mode, p64_rdp **out,
                  p64_rdp_device_info *info, bool refuse = false)
{
	const int status = initialize_processor(rdp.get(), rdram, rdram_size, rdram_alignment, hidden_rdram_size,
	                                        host_block_mode, host_tile_mode, info, refuse);
	if (status == P64_RDP_OK)
		*out = rdp.release();
	return status;
}

// Images a frontend may still draw belong to the device, not the processor:
// a rebuild on a frontend device keeps them until the next delivery.
// `scratch` receives the renderer's scratch buffers for a rebuild to reuse.
// A rebuild also keeps Granite's buffer pools, descriptor pools and device
// memory, which the next processor allocates from again.
bool retire_processor(p64_rdp *rdp, bool keep_delivered = false,
                      RDP::Renderer::ScratchBuffers *scratch = nullptr)
{
	// Retire all GPU and coherency work before the caller may reuse or free RDRAM.
	bool ok = rdp->finish_pending_scanout();
	rdp->pending_scanout.reset();
	if (rdp->processor)
	{
		rdp->processor->invalidate_host_block_retirement();
		rdp->processor->idle();
		ok = ok && !rdp->processor->mirror_read_failed();
		if (rdp->count_host_blocks)
			std::fprintf(stderr, "p64-host-block capable=%u copied=%" PRIu64 "\n",
			             unsigned(rdp->processor->host_block_probe_capable()),
			             rdp->processor->copied_host_blocks());
		if (rdp->count_host_tiles)
			std::fprintf(stderr, "p64-host-tile capable=%u copied=%" PRIu64 "\n",
			             unsigned(rdp->processor->host_tile_probe_capable()),
			             rdp->processor->copied_host_tiles());
		if (scratch)
			*scratch = rdp->processor->take_scratch_buffers();
	}
	rdp->latest_image.reset();
	if (!keep_delivered)
	{
		rdp->delivered_image.reset();
		rdp->retiring_images.clear();
	}
	// The processor's members join the command, coherency and compiler workers.
	rdp->processor.reset();
	// Drain Granite's deferred resource destruction, including the RDRAM import.
	if (scratch)
		rdp->device.drain_idle();
	else
		rdp->device.wait_idle();
	return ok;
}
}

namespace
{
// Granite's own preference: discrete, integrated, CPU, then anything else,
// keeping enumeration order within a type.
constexpr unsigned device_rank(const VkPhysicalDeviceProperties &props)
{
	if (props.apiVersion < VK_API_VERSION_1_1)
		return 0;
	switch (props.deviceType)
	{
	case VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU:
		return 3;
	case VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU:
		return 2;
	case VK_PHYSICAL_DEVICE_TYPE_CPU:
		return 1;
	default:
		return 0;
	}
}

static_assert([] {
	VkPhysicalDeviceProperties discrete = {}, integrated = {}, cpu = {}, virtual_gpu = {}, old = {};
	discrete.apiVersion = integrated.apiVersion = cpu.apiVersion = virtual_gpu.apiVersion = VK_API_VERSION_1_1;
	old.apiVersion = VK_API_VERSION_1_0;
	discrete.deviceType = old.deviceType = VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU;
	integrated.deviceType = VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU;
	cpu.deviceType = VK_PHYSICAL_DEVICE_TYPE_CPU;
	virtual_gpu.deviceType = VK_PHYSICAL_DEVICE_TYPE_VIRTUAL_GPU;
	return device_rank(discrete) > device_rank(integrated) && device_rank(integrated) > device_rank(cpu) &&
	       device_rank(cpu) > device_rank(virtual_gpu) && device_rank(old) == device_rank(virtual_gpu);
}(), "Candidates follow Granite's type preference.");

// The Rust declarations in ffi.rs check the same sizes.
static_assert(sizeof(p64_rdp_refusal) == 264 + 2 * sizeof(p64_rdp_check));
static_assert(sizeof(p64_rdp_refusals) == 8 + P64_RDP_MAX_REFUSALS * sizeof(p64_rdp_refusal));
static_assert(sizeof(p64_rdp_limits) == 18 * sizeof(uint32_t));
static_assert(sizeof(p64_rdp_profile) == 54 * sizeof(uint32_t) + 3 * sizeof(p64_rdp_check));
static_assert(sizeof(p64_rdp_device_info) == 808 + sizeof(p64_rdp_profile));

struct Candidate
{
	VkPhysicalDevice gpu;
	VkPhysicalDeviceProperties props;
	uint32_t enumeration_index;
};

std::vector<VkPhysicalDevice> enumerate(const Vulkan::Context &context)
{
	// Volk's global entry points stay unloaded; use the instance's own table.
	const auto &table = context.get_instance_table();
	uint32_t count = 0;
	if (table.vkEnumeratePhysicalDevices(context.get_instance(), &count, nullptr) != VK_SUCCESS || count == 0)
		return {};
	std::vector<VkPhysicalDevice> gpus(count);
	if (table.vkEnumeratePhysicalDevices(context.get_instance(), &count, gpus.data()) != VK_SUCCESS)
		return {};
	gpus.resize(count);
	return gpus;
}

// The physical devices of `context`'s instance in the order to try them.
std::vector<Candidate> candidates(const Vulkan::Context &context)
{
	const auto gpus = enumerate(context);
	std::vector<Candidate> found;
	for (uint32_t i = 0; i < gpus.size(); i++)
	{
		Candidate candidate = { gpus[i], {}, i };
		context.get_instance_table().vkGetPhysicalDeviceProperties(gpus[i], &candidate.props);
		found.push_back(candidate);
	}
	const int forced = Util::get_environment_int("GRANITE_VULKAN_DEVICE_INDEX", -1);
	if (forced >= 0 && forced < int(found.size()))
		return { found[forced] };
	std::stable_sort(found.begin(), found.end(), [](const Candidate &a, const Candidate &b) {
		return device_rank(a.props) > device_rank(b.props);
	});
	return found;
}

void refuse(p64_rdp_refusals &refusals, const Candidate &candidate, uint32_t reason,
            const p64_rdp_profile &profile = {})
{
	if (refusals.total < P64_RDP_MAX_REFUSALS)
	{
		auto &entry = refusals.entries[refusals.total];
		entry.reason = reason;
		entry.failure = profile.failure;
		entry.import_check = profile.import_check;
		entry.enumeration_index = candidate.enumeration_index;
		copy_string(entry.device_name, candidate.props.deviceName);
	}
	refusals.total++;
}

// With no candidate left: unsupported once any device was created and
// refused, otherwise no usable device.
int exhausted(bool created_any)
{
	return created_any ? P64_RDP_DEVICE_UNSUPPORTED : P64_RDP_NO_DEVICE;
}
}

extern "C" int p64_rdp_create(void *rdram, size_t rdram_size, size_t rdram_alignment, size_t hidden_rdram_size,
                              unsigned host_block_mode, unsigned host_tile_mode, unsigned scale, uint32_t refuse_mask,
                              uint32_t fail_creation_mask, uint32_t storage_ceiling, p64_rdp **out,
                              p64_rdp_device_info *info, p64_rdp_refusals *refusals)
{
	if (!out || !info || !refusals || !valid_rdram(rdram, rdram_size, rdram_alignment) || !valid_scale(scale))
		return P64_RDP_INVALID_ARGUMENT;
	*out = nullptr;
	*refusals = {};
	refusals->selected_index = UINT32_MAX;
	try
	{
		std::lock_guard<std::mutex> hold(creation_lock);
		if (!Vulkan::Context::init_loader(nullptr))
			return P64_RDP_LOADER_UNAVAILABLE;

		// Each attempt gets its own instance: a refused attempt tears down its
		// processor, device and instance before the next one starts. Every
		// instance is assumed to enumerate the same devices in the same order.
		// If a later instance cannot be created, the search ends as if no
		// candidate were left. An exception ends it with its own status.
		bool created_any = false;
		for (size_t index = 0;; index++)
		{
			std::unique_ptr<p64_rdp> rdp(new p64_rdp);
			rdp->scale = scale;
			rdp->owned_context.reset(new Vulkan::Context);
			if (!rdp->owned_context->init_instance(nullptr, 0))
				return exhausted(created_any);
			const auto gpus = candidates(*rdp->owned_context);
			if (index >= gpus.size())
				return exhausted(created_any);
			// A copy: a refused attempt destroys the instance that owns its handle.
			const Candidate candidate = gpus[index];
			const auto masked = [index](uint32_t mask) { return index < 32 && (mask >> index & 1) != 0; };
			if (masked(fail_creation_mask) || !rdp->owned_context->init_device(candidate.gpu, VK_NULL_HANDLE, nullptr, 0))
			{
				refuse(*refusals, candidate, P64_RDP_REFUSED_DEVICE_CREATION);
				continue;
			}
			created_any = true;
			// Where the device actually came from, read back from the context.
			const auto selected = enumerate(*rdp->owned_context);
			const auto at = std::find(selected.begin(), selected.end(), rdp->owned_context->get_gpu());
			const uint32_t selected_index = at == selected.end() ? UINT32_MAX : uint32_t(at - selected.begin());
			rdp->profile = Profile::inspect(*rdp->owned_context, false);
			if (storage_ceiling)
				rdp->profile.limits.stage_storage_buffers =
				    std::min(rdp->profile.limits.stage_storage_buffers, storage_ceiling);
			rdp->device.set_context(*rdp->owned_context);
			const bool refuse_this = masked(refuse_mask);
			const int status = finish_create(std::move(rdp), rdram, rdram_size, rdram_alignment, hidden_rdram_size,
			                                 host_block_mode, host_tile_mode, out, info, refuse_this);
			const uint32_t reason = refuse_this ? P64_RDP_REFUSED_BY_CALLER : P64_RDP_REFUSED_UNSUPPORTED;
			if (status == P64_RDP_OK)
				refusals->selected_index = selected_index;
			if (status != P64_RDP_DEVICE_UNSUPPORTED)
				return status;
			refuse(*refusals, candidate, reason, info->profile);
		}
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

// The v2 wrapper augments Granite's queue, extension and feature requests.
// The frontend owns the resulting device. Neither callback nor opaque state
// may be used after negotiation returns.
struct FrontendDeviceFactory final : Vulkan::DeviceFactory
{
	p64_rdp_create_device_fn wrapper;
	void *opaque;

	VkDevice create_device(VkPhysicalDevice gpu, const VkDeviceCreateInfo *info) override
	{
		return static_cast<VkDevice>(wrapper(gpu, opaque, info));
	}
};

extern "C" int p64_rdp_frontend_context_create(void *instance, void *gpu, uint64_t surface,
                                               void *get_instance_proc_addr,
                                               const char *const *device_extensions,
                                               unsigned device_extension_count, const void *required_features,
                                               p64_rdp_create_device_fn wrapper, void *opaque,
                                               p64_rdp_frontend_context **out,
                                               struct p64_rdp_frontend_device *device)
{
	if (!instance || !get_instance_proc_addr || !out || !device ||
	    (device_extension_count && !device_extensions))
		return P64_RDP_INVALID_ARGUMENT;
	*out = nullptr;
	try
	{
		std::lock_guard<std::mutex> hold(creation_lock);
		if (!Vulkan::Context::init_loader(reinterpret_cast<PFN_vkGetInstanceProcAddr>(get_instance_proc_addr)))
			return P64_RDP_LOADER_UNAVAILABLE;
		FrontendDeviceFactory factory;
		factory.wrapper = wrapper;
		factory.opaque = opaque;
		std::unique_ptr<p64_rdp_frontend_context> frontend(new p64_rdp_frontend_context);
		if (wrapper)
			frontend->context.set_device_factory(&factory);
		// Granite reads the features unconditionally; none means none required.
		const VkPhysicalDeviceFeatures no_features = {};
		auto *features = required_features ? static_cast<const VkPhysicalDeviceFeatures *>(required_features)
		                                   : &no_features;
		// Granite's v1 entry point takes a mutable array it does not modify.
		if (!frontend->context.init_device_from_instance(
		        static_cast<VkInstance>(instance), static_cast<VkPhysicalDevice>(gpu),
		        reinterpret_cast<VkSurfaceKHR>(surface), const_cast<const char **>(device_extensions),
		        device_extension_count, features))
			return P64_RDP_NO_DEVICE;
		frontend->context.set_device_factory(nullptr);
		// Preserve the negotiated frontend device even when later renderer
		// attachment will refuse it. No private device substitution.
		frontend->profile = Profile::inspect(frontend->context, true);
		const auto &queues = frontend->context.get_queue_info();
		device->gpu = frontend->context.get_gpu();
		device->device = frontend->context.get_device();
		// Granite's graphics queue also supports compute, and Granite asks
		// for presentation support on it when a surface is given.
		device->queue = queues.queues[Vulkan::QUEUE_INDEX_GRAPHICS];
		device->queue_family_index = queues.family_indices[Vulkan::QUEUE_INDEX_GRAPHICS];
		// The frontend owns the device from here on.
		frontend->context.release_device();
		*out = frontend.release();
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

extern "C" void p64_rdp_frontend_context_destroy(p64_rdp_frontend_context *frontend)
{
	try
	{
		if (frontend && frontend->lock)
		{
			auto unlock = frontend->unlock;
			void *handle = frontend->lock_handle;
			frontend->lock(handle);
			delete frontend;
			unlock(handle);
			return;
		}
		delete frontend;
	}
	catch (...)
	{
	}
}

// A Vulkan instance standing in for a libretro frontend's in tests.
struct p64_rdp_test_instance
{
	Vulkan::Context context;
};

extern "C" int p64_rdp_test_instance_create(p64_rdp_test_instance **out, void **instance,
                                            void **get_instance_proc_addr)
{
	if (!out || !instance || !get_instance_proc_addr)
		return P64_RDP_INVALID_ARGUMENT;
	*out = nullptr;
	try
	{
		std::lock_guard<std::mutex> hold(creation_lock);
		if (!Vulkan::Context::init_loader(nullptr))
			return P64_RDP_LOADER_UNAVAILABLE;
		std::unique_ptr<p64_rdp_test_instance> owner(new p64_rdp_test_instance);
		if (!owner->context.init_instance(nullptr, 0))
			return P64_RDP_NO_DEVICE;
		*instance = owner->context.get_instance();
		*get_instance_proc_addr = reinterpret_cast<void *>(Vulkan::Context::get_instance_proc_addr());
		*out = owner.release();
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

extern "C" void p64_rdp_test_instance_destroy_device(p64_rdp_test_instance *owner, void *device)
{
	if (!owner || !device)
		return;
	auto destroy = reinterpret_cast<PFN_vkDestroyDevice>(
	    Vulkan::Context::get_instance_proc_addr()(owner->context.get_instance(), "vkDestroyDevice"));
	if (destroy)
		destroy(static_cast<VkDevice>(device), nullptr);
}

extern "C" p64_rdp_retained_image *p64_rdp_retain_delivered_image(const p64_rdp *rdp)
{
	if (!rdp || rdp->owned_context || !rdp->delivered_image)
		return nullptr;
	try
	{
		return new p64_rdp_retained_image{rdp->device_owner, rdp->delivered_image};
	}
	catch (...)
	{
		return nullptr;
	}
}

extern "C" void p64_rdp_release_image(p64_rdp_retained_image *held)
{
	delete held;
}

extern "C" int p64_rdp_test_drawing_unwaited(const p64_rdp *rdp)
{
	return rdp->processor->has_unretired_operations();
}

extern "C" int p64_rdp_test_read_retained_image(p64_rdp_retained_image *held, uint8_t *out, size_t capacity)
{
	if (!held || !out)
		return P64_RDP_INVALID_ARGUMENT;
	try
	{
		auto &image = *held->image;
		const VkDeviceSize bytes = VkDeviceSize(image.get_width()) * image.get_height() * 4;
		if (bytes > capacity)
			return P64_RDP_INVALID_ARGUMENT;
		Vulkan::BufferCreateInfo info = {};
		info.size = bytes;
		info.usage = VK_BUFFER_USAGE_TRANSFER_DST_BIT;
		info.domain = Vulkan::BufferDomain::CachedHost;
		auto buffer = held->owner->create_buffer(info);
		auto cmd = held->owner->request_command_buffer();
		cmd->image_barrier(image, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
		                   VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT, 0, VK_PIPELINE_STAGE_2_COPY_BIT,
		                   VK_ACCESS_2_TRANSFER_READ_BIT);
		cmd->copy_image_to_buffer(*buffer, image, 0, {}, { image.get_width(), image.get_height(), 1 }, 0, 0,
		                          { VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1 });
		cmd->image_barrier(image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
		                   VK_PIPELINE_STAGE_2_COPY_BIT, 0, VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT,
		                   VK_ACCESS_2_SHADER_SAMPLED_READ_BIT);
		cmd->barrier(VK_PIPELINE_STAGE_2_COPY_BIT, VK_ACCESS_2_TRANSFER_WRITE_BIT, VK_PIPELINE_STAGE_HOST_BIT,
		             VK_ACCESS_HOST_READ_BIT);
		Vulkan::Fence fence;
		held->owner->submit(cmd, &fence);
		fence->wait();
		const void *pixels = held->owner->map_host_buffer(*buffer, Vulkan::MEMORY_ACCESS_READ_BIT);
		if (!pixels)
			return P64_RDP_INTERNAL_ERROR;
		std::memcpy(out, pixels, size_t(bytes));
		held->owner->unmap_host_buffer(*buffer, Vulkan::MEMORY_ACCESS_READ_BIT);
		return P64_RDP_OK;
	}
	catch (...)
	{
		return P64_RDP_INTERNAL_ERROR;
	}
}

extern "C" void p64_rdp_test_instance_destroy(p64_rdp_test_instance *owner)
{
	try
	{
		delete owner;
	}
	catch (...)
	{
	}
}

extern "C" void p64_rdp_frontend_context_set_queue_lock(p64_rdp_frontend_context *frontend,
                                                       p64_rdp_queue_lock_fn lock, p64_rdp_queue_lock_fn unlock,
                                                       void *lock_handle)
{
	if (!frontend || !lock || !unlock)
		return;
	frontend->lock = lock;
	frontend->unlock = unlock;
	frontend->lock_handle = lock_handle;
}

extern "C" int p64_rdp_create_on_frontend(p64_rdp_frontend_context *frontend, void *rdram,
                                          size_t rdram_size, size_t rdram_alignment, size_t hidden_rdram_size,
                                          unsigned host_block_mode, unsigned host_tile_mode, unsigned scale,
                                          p64_rdp **out, struct p64_rdp_device_info *info)
{
	if (!frontend || !frontend->lock || !frontend->unlock || !out || !info ||
	    !valid_rdram(rdram, rdram_size, rdram_alignment) || !valid_scale(scale))
		return P64_RDP_INVALID_ARGUMENT;
	*out = nullptr;
	try
	{
		std::lock_guard<std::mutex> hold(creation_lock);
		std::unique_ptr<p64_rdp> rdp(new p64_rdp);
		rdp->scale = scale;
		// set_context initializes frame contexts with vkDeviceWaitIdle.
		// Even this first wait must exclude deferred frontend submissions.
		rdp->device.set_queue_lock([frontend] { frontend->lock(frontend->lock_handle); },
		                           [frontend] { frontend->unlock(frontend->lock_handle); });
		rdp->profile = frontend->profile;
		rdp->device.set_context(frontend->context);
		rdp->frontend = frontend;
		return finish_create(std::move(rdp), rdram, rdram_size, rdram_alignment, hidden_rdram_size,
		                     host_block_mode, host_tile_mode, out, info);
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

extern "C" int p64_rdp_rebuild(p64_rdp *rdp, void *rdram, size_t rdram_size, size_t rdram_alignment,
                               size_t hidden_rdram_size, unsigned host_block_mode, unsigned host_tile_mode,
                               struct p64_rdp_device_info *info)
{
	const bool owned = rdp && rdp->owned_context;
	// On an owned device nothing else may hold the device or a delivered
	// image. A frontend's retained images share the device, which stays.
	if (!rdp || !info || !rdp->processor || rdp->host_access ||
	    (owned && (rdp->delivered_image || !rdp->retiring_images.empty() || rdp->device_owner.use_count() != 1)) ||
	    (!owned && !rdp->frontend) || rdp->rdram != rdram || rdp->rdram_size != rdram_size ||
	    rdp->rdram_alignment != rdram_alignment || rdp->hidden_rdram_size != hidden_rdram_size ||
	    host_block_mode > P64_RDP_HOST_UPLOAD_DEVICE_DEFAULT || host_tile_mode > P64_RDP_HOST_UPLOAD_DEVICE_DEFAULT)
		return P64_RDP_INVALID_ARGUMENT;
	try
	{
		// The rebuilt processor has the same size, so it reuses the retired
		// one's scratch buffers rather than zero-filling new ones.
		RDP::Renderer::ScratchBuffers scratch;
		if (!retire_processor(rdp, !owned, &scratch))
			return P64_RDP_INTERNAL_ERROR;
		// Granite's wait reports errors only to its log. Check the Vulkan result
		// before using this device again. A frontend's queue needs its lock.
		const auto &table = rdp->device.get_device_table();
		VkResult idle;
		if (owned)
			idle = table.vkDeviceWaitIdle(rdp->device.get_device());
		else
		{
			// vkDeviceWaitIdle does not throw, so the unlock always runs.
			rdp->frontend->lock(rdp->frontend->lock_handle);
			idle = table.vkDeviceWaitIdle(rdp->device.get_device());
			rdp->frontend->unlock(rdp->frontend->lock_handle);
		}
		if (idle != VK_SUCCESS)
			return P64_RDP_INTERNAL_ERROR;
		std::memset(rdram, 0, rdram_size);
		return initialize_processor(rdp, rdram, rdram_size, rdram_alignment, hidden_rdram_size,
		                            host_block_mode, host_tile_mode, info, false, std::move(scratch));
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
		retire_processor(rdp);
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

extern "C" int p64_rdp_enqueue_batch(p64_rdp *rdp, const uint32_t *words, unsigned num_words)
{
	if (!rdp || !words || num_words == 0 || num_words > P64_RDP_BATCH_WORDS || rdp->host_access)
		return P64_RDP_INVALID_ARGUMENT;
	for (unsigned at = 0; at < num_words; at += 1 + words[at])
	{
		unsigned count = words[at];
		if (count == 0 || count > 44 || (count & 1) != 0 || count >= num_words - at ||
		    ((words[at + 1] >> 24) & 63) < 8)
			return P64_RDP_INVALID_ARGUMENT;
	}
	try
	{
		rdp->processor_work_pending = true;
		rdp->processor->enqueue_commands(num_words, words);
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

extern "C" void p64_rdp_register_thread(void)
{
	Util::register_thread_index(0);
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

// The logical host and snapshot format stays one byte per halfword.
using HiddenSlot = std::conditional_t<Profile::storage32, uint32_t, uint8_t>;

extern "C" int p64_rdp_read_hidden_rdram(p64_rdp *rdp, size_t offset, uint8_t *out, size_t size)
{
	if (!rdp || (!out && size) || offset > rdp->hidden_rdram_size || size > rdp->hidden_rdram_size - offset ||
	    rdp->host_access)
		return P64_RDP_INVALID_ARGUMENT;
	try
	{
		if (!rdp->synchronize_processor())
			return P64_RDP_INTERNAL_ERROR;
		auto *hidden = static_cast<const HiddenSlot *>(rdp->processor->begin_read_hidden_rdram(true));
		if (!hidden)
			return P64_RDP_INTERNAL_ERROR;
		if (size)
			std::copy_n(hidden + offset, size, out);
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
		auto *hidden = static_cast<HiddenSlot *>(rdp->processor->begin_read_hidden_rdram(true));
		if (!hidden)
			return P64_RDP_INTERNAL_ERROR;
		// Keep further commands blocked if the host bytes cannot be published.
		rdp->host_access = true;
		if (size)
			std::copy_n(in, size, hidden + offset);
		if (!rdp->processor->end_write_hidden_rdram())
			return P64_RDP_INTERNAL_ERROR;
		rdp->host_access = false;
		// Upstream refreshes the scaled copy only where a color or depth
		// word changed. Publish hidden-only changes to it as well.
		if (rdp->scale > 1 && size)
		{
			rdp->processor_work_pending = true;
			rdp->processor->refresh_upscaled_hidden_rdram(offset, size);
		}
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

extern "C" int p64_rdp_reused_scratch_buffers(const p64_rdp *rdp, unsigned *reused)
{
	if (!rdp || !rdp->processor || !reused)
		return P64_RDP_INVALID_ARGUMENT;
	*reused = rdp->processor->reused_scratch_buffers();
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

extern "C" int p64_rdp_set_pass_budget(p64_rdp *rdp, uint64_t passes)
{
	if (!rdp || passes == 0)
		return P64_RDP_INVALID_ARGUMENT;
	rdp->processor->set_render_pass_budget(passes);
	return P64_RDP_OK;
}

extern "C" int p64_rdp_pass_budget_stats(const p64_rdp *rdp, uint64_t *passes, uint64_t *rotations)
{
	if (!rdp || !passes || !rotations)
		return P64_RDP_INVALID_ARGUMENT;
	*passes = rdp->processor->get_render_pass_count();
	*rotations = rdp->processor->get_budget_rotations();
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

extern "C" void p64_rdp_set_vi_gamma_dither(p64_rdp *rdp, int enabled)
{
	if (rdp)
		rdp->vi_gamma_dither = enabled != 0;
}

extern "C" int p64_rdp_prepare_pipelines(p64_rdp *rdp)
{
	if (!rdp || rdp->host_access)
		return P64_RDP_INVALID_ARGUMENT;
	try
	{
		rdp->processor->prepare_pipelines();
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

extern "C" void p64_rdp_stop_compiler(p64_rdp *rdp)
{
	if (rdp && rdp->processor)
		rdp->processor->stop_pipeline_worker();
}

static int rotate_without_readback(p64_rdp *rdp, bool repeat)
{
	if (!rdp || rdp->host_access)
		return P64_RDP_INVALID_ARGUMENT;
	try
	{
		if (!rdp->finish_pending_scanout() || rdp->processor->mirror_read_failed())
			return P64_RDP_INTERNAL_ERROR;
		rdp->processor->invalidate_host_block_retirement();
		if (repeat)
		{
			// Preparing a scanout can submit mirror uploads even if the
			// previous pixels can be returned directly.
			rdp->processor_work_pending = true;
			if (!rdp->processor->repeat_scanout())
				return P64_RDP_INTERNAL_ERROR;
		}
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

extern "C" int p64_rdp_rotate_frame_context(p64_rdp *rdp)
{
	return rotate_without_readback(rdp, false);
}

extern "C" int p64_rdp_repeat_scanout(p64_rdp *rdp)
{
	return rotate_without_readback(rdp, true);
}

struct p64_rdp_pending_scanout
{
	Vulkan::Device &device;
	RDP::VIScanoutBuffer scanout;
};

// Copy a scanout whose fence has signaled.
static int copy_scanout(Vulkan::Device &device, const RDP::VIScanoutBuffer &scanout, uint8_t *out_rgba, size_t capacity)
{
	static_assert(sizeof(RDP::RGBA) == sizeof(uint32_t));
	if (!out_rgba || size_t(scanout.width) > capacity / sizeof(RDP::RGBA) / scanout.height)
		return P64_RDP_INVALID_ARGUMENT;
	const size_t bytes = size_t(scanout.width) * scanout.height * sizeof(RDP::RGBA);
	if (bytes > scanout.buffer->get_create_info().size)
		return P64_RDP_INTERNAL_ERROR;
	const auto *pixels = device.map_host_buffer(
	    *scanout.buffer, Vulkan::MEMORY_ACCESS_READ_BIT | Vulkan::MEMORY_ACCESS_FAIL_ON_INVALIDATE_ERROR_BIT);
	if (!pixels)
		return P64_RDP_INTERNAL_ERROR;
	std::memcpy(out_rgba, pixels, bytes);
	device.unmap_host_buffer(*scanout.buffer, Vulkan::MEMORY_ACCESS_READ_BIT);
	return P64_RDP_OK;
}

extern "C" int p64_rdp_scanout_pending(p64_rdp *rdp, p64_rdp_pending_scanout **out, unsigned *width, unsigned *height)
{
	if (!rdp || !out || !width || !height || rdp->host_access)
		return P64_RDP_INVALID_ARGUMENT;
	*out = nullptr;
	*width = *height = 0;
	try
	{
		// This also reports a mirror copy that failed under the last one.
		if (!rdp->finish_pending_scanout() || rdp->processor->mirror_read_failed())
			return P64_RDP_INTERNAL_ERROR;
		rdp->processor_work_pending = true;
		rdp->processor->invalidate_host_block_retirement();
		std::unique_ptr<p64_rdp_pending_scanout> pending(new p64_rdp_pending_scanout{ rdp->device, {} });
		auto &scanout = pending->scanout;
		if (!rdp->processor->scanout_async_buffer(scanout, rdp->scanout_options()))
			return P64_RDP_ALLOCATION_FAILED;
		rdp->pending_scanout = scanout.fence;
		const bool visible = scanout.width && scanout.height;
		if (visible && (!scanout.buffer || !scanout.fence))
			return P64_RDP_INTERNAL_ERROR;
		if (!rdp->rotate_frame_context())
			return P64_RDP_INTERNAL_ERROR;
		if (visible)
		{
			*width = scanout.width;
			*height = scanout.height;
			*out = pending.release();
		}
		return P64_RDP_OK;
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

extern "C" int p64_rdp_read_pending_scanout(p64_rdp_pending_scanout *pending, uint8_t *out_rgba, size_t capacity)
{
	if (!pending)
		return P64_RDP_INVALID_ARGUMENT;
	try
	{
		if (!pending->scanout.fence->wait_timeout(UINT64_MAX))
			return P64_RDP_INTERNAL_ERROR;
		return copy_scanout(pending->device, pending->scanout, out_rgba, capacity);
	}
	catch (...)
	{
		return P64_RDP_INTERNAL_ERROR;
	}
}

extern "C" void p64_rdp_fail_pending_scanout(p64_rdp *rdp)
{
	rdp->fail_pending_scanout = true;
}

extern "C" void p64_rdp_free_pending_scanout(p64_rdp_pending_scanout *pending)
{
	delete pending;
}

extern "C" int p64_rdp_scanout(p64_rdp *rdp, uint8_t *out_rgba, size_t capacity, unsigned *width, unsigned *height)
{
	if (!rdp || !width || !height || rdp->host_access)
		return P64_RDP_INVALID_ARGUMENT;
	try
	{
		if (!rdp->finish_pending_scanout() || rdp->processor->mirror_read_failed())
			return P64_RDP_INTERNAL_ERROR;
		unsigned w = 0, h = 0;
		int status = P64_RDP_OK;
		// Scanout and frame rotation can submit work, including on an error path.
		rdp->processor_work_pending = true;
		rdp->processor->invalidate_host_block_retirement();
		{
			// Release the staging buffer and fence before rotating the frame context.
			RDP::VIScanoutBuffer scanout;
			if (!rdp->processor->scanout_async_buffer(scanout, rdp->scanout_options()))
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
				status = copy_scanout(rdp->device, scanout, out_rgba, capacity);
				if (status == P64_RDP_INTERNAL_ERROR)
					return status;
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

namespace
{
void describe_image(const Vulkan::Image &image, p64_rdp_image &out)
{
	out.image = reinterpret_cast<uint64_t>(image.get_image());
	out.view = reinterpret_cast<uint64_t>(image.get_view().get_view());
	out.format = uint32_t(image.get_format());
	out.layout = uint32_t(VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL);
	out.width = image.get_width();
	out.height = image.get_height();
}
}

extern "C" int p64_rdp_scanout_image(p64_rdp *rdp, struct p64_rdp_image *out)
{
	if (!rdp || !out || rdp->host_access)
		return P64_RDP_INVALID_ARGUMENT;
	*out = {};
	try
	{
		if (!rdp->finish_pending_scanout() || rdp->processor->mirror_read_failed())
			return P64_RDP_INTERNAL_ERROR;
		// Scanout and frame rotation can submit work, including on an error path.
		rdp->processor_work_pending = true;
		rdp->processor->invalidate_host_block_retirement();
		// The same options as p64_rdp_scanout, left in the layout a fragment
		// shader samples.
		rdp->latest_image = rdp->processor->scanout(rdp->scanout_options());
		// Resolving VI sources can overlap a failed mirror copy.
		if (rdp->processor->mirror_read_failed())
			return P64_RDP_INTERNAL_ERROR;
		// Submit now: the frontend's own work that samples the image follows
		// on the same queue.
		rdp->device.flush_frame();
		if (rdp->latest_image)
		{
			rdp->fence_scanout();
			describe_image(*rdp->latest_image, *out);
			// This submission covers prior shared-queue redraws. A deferred
			// frontend also holds an independent reference per sync index.
			rdp->retiring_images.clear();
		}
		// Recycle the command pools and staging resources used by this field.
		// Granite defers destroying a released image until the frame context
		// that released it is recycled behind a fence on this queue.
		if (!rdp->rotate_frame_context())
			return P64_RDP_INTERNAL_ERROR;
		return P64_RDP_OK;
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

extern "C" int p64_rdp_skip_scanout(p64_rdp *rdp)
{
	if (!rdp || rdp->host_access)
		return P64_RDP_INVALID_ARGUMENT;
	try
	{
		if (!rdp->finish_pending_scanout() || rdp->processor->mirror_read_failed())
			return P64_RDP_INTERNAL_ERROR;
		// Scanout and frame rotation can submit work, including on an error path.
		rdp->processor_work_pending = true;
		rdp->processor->invalidate_host_block_retirement();
		// Record the field's VI work as p64_rdp_scanout_image does, so the VI
		// continuation and blank-field history advance as they would there,
		// but wait for none of it. Granite releases the image after the
		// frame context recycles. An undelivered image is no longer the latest
		// field's. The next host access or scanout waits for the VI's read of
		// RDRAM, which with mirrored RDRAM follows the coherency upload, as
		// after p64_rdp_scanout_image. The VI's previous
		// image stays in a sampled layout rather than the transfer layout a
		// readback leaves; only options off by default ever read it.
		if (rdp->processor->scanout(rdp->scanout_options()))
			rdp->fence_scanout();
		rdp->latest_image.reset();
		// Resolving VI sources can overlap a failed mirror copy.
		if (rdp->processor->mirror_read_failed())
			return P64_RDP_INTERNAL_ERROR;
		return rdp->rotate_frame_context() ? P64_RDP_OK : P64_RDP_INTERNAL_ERROR;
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

extern "C" int p64_rdp_deliver_image(p64_rdp *rdp, struct p64_rdp_image *out)
{
	if (!rdp || !out)
		return P64_RDP_INVALID_ARGUMENT;
	*out = {};
	if (!rdp->latest_image || rdp->host_access)
		return P64_RDP_INVALID_ARGUMENT;
	try
	{
		if (rdp->delivered_image)
			rdp->retiring_images.push_back(std::move(rdp->delivered_image));
		rdp->delivered_image = std::move(rdp->latest_image);
		describe_image(*rdp->delivered_image, *out);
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
