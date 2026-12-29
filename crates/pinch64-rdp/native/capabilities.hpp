// SPDX-License-Identifier: GPL-3.0-or-later
//
// Vulkan requirements for the bank pinned in build.rs. This is renderer
// policy, independent of adapter ranking and of any frontend's GPU choice.
#pragma once

#include "shim.h"
#include "context.hpp"
#include "device.hpp"

#include <algorithm>
#include <cstdlib>
#include <cstring>
#include <vector>

namespace Profile
{
#ifdef PINCH64_RDP_STORAGE32
constexpr bool storage32 = true;
#else
constexpr bool storage32 = false;
#endif

// Bits shared with profile.rs. Only the default bank needs narrow storage.
// KHR_8bit_storage and KHR_create_renderpass2 supply the 1.1 route.
enum Feature : uint32_t
{
	Storage8 = 1, Storage16 = 2, RenderPass2 = 4,
	Int8 = 8, Int16 = 16, SubgroupControl = 32, FullSubgroups = 64, HostMemory = 128,
	Storage8Extension = 256, RenderPass2Extension = 512
};

constexpr p64_rdp_check check_features(uint32_t supported, uint32_t enabled, uint32_t api,
                                       bool wide = storage32)
{
	if (api < VK_API_VERSION_1_1)
		return { "negotiation", "apiVersion", VK_API_VERSION_1_1, api };
	for (auto bit : { Storage8, Storage16, RenderPass2, Storage8Extension, RenderPass2Extension })
	{
		if (wide && (bit == Storage8 || bit == Storage16 || bit == Storage8Extension))
			continue;
		if (api >= VK_API_VERSION_1_2 && (bit == Storage8Extension || bit == RenderPass2Extension))
			continue;
		if ((supported & enabled & bit) == 0)
		{
			const char *name = bit == Storage8 ? "storageBuffer8BitAccess" :
			                   bit == Storage16 ? "storageBuffer16BitAccess" :
			                   bit == RenderPass2 ? "renderPass2" :
			                   bit == Storage8Extension ? VK_KHR_8BIT_STORAGE_EXTENSION_NAME :
			                   VK_KHR_CREATE_RENDERPASS_2_EXTENSION_NAME;
			return { (supported & bit) ? "enablement" : "physical", name, 1, 0 };
		}
	}
	return {};
}

// Count descriptor bindings, including arrays, across all sets in a layout.
// Rasterizer has 16 storage variables on 14 bindings, ubershader 17 on 14.
// Both layouts are built eagerly. The diagnostic also has a UBO and a texel
// buffer. Granite pads dynamic uniform descriptors to 64 KiB. At native scale
// the tile work list is 16 bytes x 64 states x 32768 instances. Only mirrors
// dispatch the two 256-wide page shaders. See GRAPHICS_STRATEGY.md.
constexpr p64_rdp_limits minimum(unsigned scale, bool mirror)
{
	return {
		14, // maxPerStageDescriptorStorageBuffers
		14, // maxDescriptorSetStorageBuffers
		16, // maxPerStageResources
		3, // maxBoundDescriptorSets
		36, // maxPushConstantsSize
		65536, // maxUniformBufferRange
		32u * 1024u * 1024u * scale * scale, // maxStorageBufferRange
		32768, // maxTexelBufferElements
		mirror ? 256u : 128u, // maxComputeWorkGroupInvocations
		mirror ? 256u : 64u * scale, // maxComputeWorkGroupSize[0]
		8, // maxComputeWorkGroupSize[1]
		4, // maxComputeSharedMemorySize
		32768, // maxComputeWorkGroupCount[0]
		156u * scale, // maxComputeWorkGroupCount[1]
		32u * scale, // maxComputeWorkGroupCount[2]
		3083u * scale, // maxImageDimension2D
		2, // maxImageArrayLayers
		2, // maxColorAttachments
	};
}

constexpr p64_rdp_limits limits(const VkPhysicalDeviceLimits &l)
{
	return {
		l.maxPerStageDescriptorStorageBuffers,
		l.maxDescriptorSetStorageBuffers,
		l.maxPerStageResources,
		l.maxBoundDescriptorSets,
		l.maxPushConstantsSize,
		l.maxUniformBufferRange,
		l.maxStorageBufferRange,
		l.maxTexelBufferElements,
		l.maxComputeWorkGroupInvocations,
		l.maxComputeWorkGroupSize[0],
		l.maxComputeWorkGroupSize[1],
		l.maxComputeSharedMemorySize,
		l.maxComputeWorkGroupCount[0],
		l.maxComputeWorkGroupCount[1],
		l.maxComputeWorkGroupCount[2],
		l.maxImageDimension2D,
		l.maxImageArrayLayers,
		l.maxColorAttachments,
	};
}

constexpr p64_rdp_check check_limits(const p64_rdp_limits &have, const p64_rdp_limits &need, const char *stage)
{
#define CHECK(member, name) if (have.member < need.member) return { stage, #name, need.member, have.member }
	CHECK(stage_storage_buffers, maxPerStageDescriptorStorageBuffers);
	CHECK(layout_storage_buffers, maxDescriptorSetStorageBuffers);
	CHECK(stage_resources, maxPerStageResources);
	CHECK(descriptor_sets, maxBoundDescriptorSets);
	CHECK(push_bytes, maxPushConstantsSize);
	CHECK(uniform_bytes, maxUniformBufferRange);
	CHECK(storage_bytes, maxStorageBufferRange);
	CHECK(texel_elements, maxTexelBufferElements);
	CHECK(invocations, maxComputeWorkGroupInvocations);
	CHECK(group_x, maxComputeWorkGroupSize[0]);
	CHECK(group_y, maxComputeWorkGroupSize[1]);
	CHECK(shared_bytes, maxComputeSharedMemorySize);
	CHECK(dispatch_x, maxComputeWorkGroupCount[0]);
	CHECK(dispatch_y, maxComputeWorkGroupCount[1]);
	CHECK(dispatch_z, maxComputeWorkGroupCount[2]);
	CHECK(image_2d, maxImageDimension2D);
	CHECK(image_layers, maxImageArrayLayers);
	CHECK(attachments, maxColorAttachments);
#undef CHECK
	return {};
}

constexpr p64_rdp_check import_check(uint32_t supported, uint32_t enabled, bool allow, uint64_t alignment,
                                     size_t allocation_alignment, size_t bytes)
{
	if (!allow)
		return { "import", "PARALLEL_RDP_ALLOW_EXTERNAL_HOST", 1, 0 };
	if (!(supported & enabled & HostMemory))
		return { (supported & HostMemory) ? "enablement" : "physical", VK_EXT_EXTERNAL_MEMORY_HOST_EXTENSION_NAME, 1, 0 };
	if (!alignment || alignment > allocation_alignment || alignment > bytes)
		return { "import", "minImportedHostPointerAlignment", uint32_t(std::min<uint64_t>(alignment, UINT32_MAX)),
		         uint32_t(std::min(allocation_alignment, bytes)) };
	return {};
}

inline p64_rdp_check check_formats(const Vulkan::Context &context)
{
	const auto &table = context.get_instance_table();
	for (auto format : { VK_FORMAT_R8_UINT, VK_FORMAT_R16G16B16A16_UINT, VK_FORMAT_R32G32B32A32_SINT })
	{
		VkFormatProperties props{};
		table.vkGetPhysicalDeviceFormatProperties(context.get_gpu(), format, &props);
		if (!(props.bufferFeatures & VK_FORMAT_FEATURE_UNIFORM_TEXEL_BUFFER_BIT))
			return { "uniform_texel", format == VK_FORMAT_R8_UINT ? "R8_UINT" :
			          format == VK_FORMAT_R16G16B16A16_UINT ? "R16G16B16A16_UINT" : "R32G32B32A32_SINT",
			         VK_FORMAT_FEATURE_UNIFORM_TEXEL_BUFFER_BIT, props.bufferFeatures };
	}
	for (auto format : { VK_FORMAT_R8G8B8A8_UINT, VK_FORMAT_R8G8B8A8_UNORM, VK_FORMAT_R8G8B8A8_SRGB })
	{
		VkFormatProperties props{};
		table.vkGetPhysicalDeviceFormatProperties(context.get_gpu(), format, &props);
		VkFormatFeatureFlags want = VK_FORMAT_FEATURE_SAMPLED_IMAGE_BIT | VK_FORMAT_FEATURE_COLOR_ATTACHMENT_BIT;
		want |= format == VK_FORMAT_R8G8B8A8_UINT ? VK_FORMAT_FEATURE_STORAGE_IMAGE_BIT :
		        VK_FORMAT_FEATURE_TRANSFER_SRC_BIT | VK_FORMAT_FEATURE_SAMPLED_IMAGE_FILTER_LINEAR_BIT;
		if ((props.optimalTilingFeatures & want) != want)
			return { "optimal_image", format == VK_FORMAT_R8G8B8A8_UINT ? "R8G8B8A8_UINT" :
			          format == VK_FORMAT_R8G8B8A8_UNORM ? "R8G8B8A8_UNORM" : "R8G8B8A8_SRGB",
			         want, props.optimalTilingFeatures };
	}
	return {};
}

// The frontend may lend extension strings only for negotiation. Record
// the accepted creation request now. A v2 wrapper can add its own requirements
// but must honor this request. Vulkan exposes no later enabled-feature query.
inline p64_rdp_profile inspect(const Vulkan::Context &context, bool frontend)
{
	p64_rdp_profile result{};
	result.frontend = frontend;
	const auto &gpu = context.get_gpu_props();
	const auto &ext = context.get_enabled_device_features();
	const auto &table = context.get_instance_table();
	result.negotiated_api = ext.device_api_core_version;
	result.limits = limits(gpu.limits);
	result.subgroup_size = ext.vk11_props.subgroupSize;

	const auto &q = context.get_queue_info();
	using namespace Vulkan;
	result.graphics_family = q.family_indices[QUEUE_INDEX_GRAPHICS];
	result.compute_family = q.family_indices[QUEUE_INDEX_COMPUTE];
	result.transfer_family = q.family_indices[QUEUE_INDEX_TRANSFER];
	result.compute_on_graphics = q.queues[QUEUE_INDEX_COMPUTE] == q.queues[QUEUE_INDEX_GRAPHICS];
	result.transfer_on_compute = q.queues[QUEUE_INDEX_TRANSFER] == q.queues[QUEUE_INDEX_COMPUTE];

	uint32_t count = 0;
	const auto list = table.vkEnumerateDeviceExtensionProperties;
	if (list(context.get_gpu(), nullptr, &count, nullptr) != VK_SUCCESS)
	{
		result.failure = { "physical", "deviceExtensionCount", 1, 0 };
		return result;
	}
	std::vector<VkExtensionProperties> properties(count);
	if (list(context.get_gpu(), nullptr, &count, properties.data()) != VK_SUCCESS)
	{
		result.failure = { "physical", "deviceExtensions", 1, 0 };
		return result;
	}
	const auto advertised = [&](const char *name) {
		return std::any_of(properties.begin(), properties.end(), [name](const auto &e) {
			return std::strcmp(e.extensionName, name) == 0;
		});
	};
	const auto requested = [&](const char *name) {
		for (uint32_t i = 0; i < ext.num_device_extensions; ++i)
			if (std::strcmp(ext.device_extensions[i], name) == 0)
				return true;
		return false;
	};

	// Query physical support independently. Granite copies fallback values
	// into its unlinked core structs, so only count linked feature requests.
	VkPhysicalDeviceFeatures2 physical{ VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2 };
	VkPhysicalDevice16BitStorageFeatures s16{ VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_16BIT_STORAGE_FEATURES };
	VkPhysicalDevice8BitStorageFeatures s8{ VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_8BIT_STORAGE_FEATURES };
	VkPhysicalDeviceShaderFloat16Int8Features small{ VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SHADER_FLOAT16_INT8_FEATURES };
	VkPhysicalDeviceSubgroupSizeControlFeatures group{ VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SUBGROUP_SIZE_CONTROL_FEATURES };
	const auto add = [&](auto &f) { f.pNext = physical.pNext; physical.pNext = &f; };
	add(s16);
	if (gpu.apiVersion >= VK_API_VERSION_1_2 || advertised(VK_KHR_8BIT_STORAGE_EXTENSION_NAME))
		add(s8);
	if (gpu.apiVersion >= VK_API_VERSION_1_2 || advertised(VK_KHR_SHADER_FLOAT16_INT8_EXTENSION_NAME))
		add(small);
	if (gpu.apiVersion >= VK_API_VERSION_1_3 || advertised(VK_EXT_SUBGROUP_SIZE_CONTROL_EXTENSION_NAME))
		add(group);
	table.vkGetPhysicalDeviceFeatures2(context.get_gpu(), &physical);

	const auto &create = context.get_physical_device_features();
	const auto linked = [&](const void *feature) {
		for (auto p = static_cast<const VkBaseInStructure *>(create.pNext); p; p = p->pNext)
			if (p == feature)
				return true;
		return false;
	};
	const auto record = [&](Feature bit, bool supported, bool enabled) {
		if (supported)
			result.supported |= bit;
		if (enabled)
			result.enabled |= bit;
	};
	const bool core12 = result.negotiated_api >= VK_API_VERSION_1_2;
	const bool core13 = result.negotiated_api >= VK_API_VERSION_1_3;
	const bool enable8 = requested(VK_KHR_8BIT_STORAGE_EXTENSION_NAME);
	const bool enable_pass = requested(VK_KHR_CREATE_RENDERPASS_2_EXTENSION_NAME);
	const bool has_pass = advertised(VK_KHR_CREATE_RENDERPASS_2_EXTENSION_NAME);
	record(Storage8Extension, advertised(VK_KHR_8BIT_STORAGE_EXTENSION_NAME), enable8);
	record(RenderPass2Extension, has_pass, enable_pass);
	record(RenderPass2, gpu.apiVersion >= VK_API_VERSION_1_2 || has_pass, core12 || enable_pass);
	record(Storage16, s16.storageBuffer16BitAccess,
	       core12 ? linked(&ext.vk11_features) && ext.vk11_features.storageBuffer16BitAccess :
	                linked(&ext.storage_16bit_features) && ext.storage_16bit_features.storageBuffer16BitAccess);
	record(Storage8, s8.storageBuffer8BitAccess,
	       core12 ? linked(&ext.vk12_features) && ext.vk12_features.storageBuffer8BitAccess :
	                linked(&ext.storage_8bit_features) && ext.storage_8bit_features.storageBuffer8BitAccess);
	record(Int16, physical.features.shaderInt16, create.features.shaderInt16);
	record(Int8, small.shaderInt8,
	       core12 ? linked(&ext.vk12_features) && ext.vk12_features.shaderInt8 :
	                requested(VK_KHR_SHADER_FLOAT16_INT8_EXTENSION_NAME) &&
	                linked(&ext.float16_int8_features) && ext.float16_int8_features.shaderInt8);
	const bool group_linked = core13 ? linked(&ext.vk13_features) :
	        requested(VK_EXT_SUBGROUP_SIZE_CONTROL_EXTENSION_NAME) && linked(&ext.subgroup_size_control_features);
	record(SubgroupControl, group.subgroupSizeControl, group_linked && ext.vk13_features.subgroupSizeControl);
	record(FullSubgroups, group.computeFullSubgroups, group_linked && ext.vk13_features.computeFullSubgroups);
	record(HostMemory, advertised(VK_EXT_EXTERNAL_MEMORY_HOST_EXTENSION_NAME),
	       requested(VK_EXT_EXTERNAL_MEMORY_HOST_EXTENSION_NAME) && ext.supports_external_memory_host);

	result.failure = check_features(result.supported, result.enabled, result.negotiated_api);
	if (!result.failure.stage)
		result.failure = check_formats(context);
	if (!result.failure.stage && (result.enabled & HostMemory))
	{
		VkPhysicalDeviceExternalBufferInfo info{ VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_EXTERNAL_BUFFER_INFO };
		info.handleType = VK_EXTERNAL_MEMORY_HANDLE_TYPE_HOST_ALLOCATION_BIT_EXT;
		info.usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT;
		if (ext.vk12_features.bufferDeviceAddress)
			info.usage |= VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT;
		VkExternalBufferProperties props{ VK_STRUCTURE_TYPE_EXTERNAL_BUFFER_PROPERTIES };
		table.vkGetPhysicalDeviceExternalBufferProperties(context.get_gpu(), &info, &props);
		const auto flags = props.externalMemoryProperties.externalMemoryFeatures;
		if (!(flags & VK_EXTERNAL_MEMORY_FEATURE_IMPORTABLE_BIT) || (flags & VK_EXTERNAL_MEMORY_FEATURE_DEDICATED_ONLY_BIT))
			result.import_check = { "import", "externalMemoryFeatures", VK_EXTERNAL_MEMORY_FEATURE_IMPORTABLE_BIT, flags };
	}
	return result;
}

// Real initialization and the boundary checks below share these decisions.
// A usable import must not depend on the mirror being usable.
constexpr void choose_memory(p64_rdp_profile &p, uint64_t alignment, size_t allocation_alignment,
                             size_t bytes, bool allow)
{
	if (p.failure.stage)
		return;
	const auto imported = minimum(p.scale, false);
	const auto mirror = minimum(p.scale, true);
	p.failure = check_limits(p.limits, imported, "layout");
	if (p.failure.stage)
		return;
	p.mirror_check = check_limits(p.limits, mirror, "mirror");
	if (auto check = import_check(p.supported, p.enabled, allow, alignment, allocation_alignment, bytes);
	    check.stage)
		p.import_check = check;
	if (p.import_check.stage)
		p.failure = p.mirror_check;
	p.minimum = p.import_check.stage ? mirror : imported;
}

constexpr void failed_import(p64_rdp_profile &p, const char *property)
{
	p.import_check = { "import", property, 1, 0 };
	p.minimum = minimum(p.scale, true);
	p.failure = p.mirror_check;
}

static_assert([] {
	constexpr auto required = Storage8 | Storage16 | RenderPass2;
	constexpr auto khr = required | Storage8Extension | RenderPass2Extension;
	if (check_features(required, required, VK_API_VERSION_1_2, false).stage ||
	    check_features(khr, khr, VK_API_VERSION_1_1, false).stage)
		return false;
	for (auto bit : { Storage8, Storage16, RenderPass2, Storage8Extension, RenderPass2Extension })
		if (!check_features(khr & ~bit, khr, VK_API_VERSION_1_1, false).stage ||
		    !check_features(khr, khr & ~bit, VK_API_VERSION_1_1, false).stage)
			return false;
	constexpr auto wide_khr = RenderPass2 | RenderPass2Extension;
	if (check_features(RenderPass2, RenderPass2, VK_API_VERSION_1_2, true).stage ||
	    check_features(wide_khr, wide_khr, VK_API_VERSION_1_1, true).stage ||
	    !check_features(wide_khr, RenderPass2, VK_API_VERSION_1_1, true).stage ||
	    !check_features(0, RenderPass2, VK_API_VERSION_1_2, true).stage ||
	    !check_features(wide_khr, wide_khr, VK_API_VERSION_1_0, true).stage)
		return false;
	auto limits = minimum(1, true);
	const auto matches = [&]() { return !check_limits(limits, minimum(1, true), "mirror").stage; };
	if (!matches())
		return false;
	limits.stage_storage_buffers = 13;
	if (matches())
		return false;
	limits.stage_storage_buffers = 14;
	limits.layout_storage_buffers = 13;
	if (matches())
		return false;
	limits.layout_storage_buffers = 14;
	limits.group_x = 255;
	if (matches())
		return false;
	limits.group_x = 256;
	limits.invocations = 255;
	if (matches())
		return false;
	p64_rdp_profile p{};
	p.scale = 1;
	p.limits = minimum(1, false);
	p.enabled = p.supported = required | HostMemory;
	choose_memory(p, 4096, 65536, 4 << 20, true);
	if (p.failure.stage || p.import_check.stage || !p.mirror_check.stage)
		return false;
	failed_import(p, "hostBufferSize");
	if (!p.failure.stage)
		return false;
	return import_check(required, required, true, 4096, 65536, 4 << 20).stage &&
	       import_check(p.supported, p.enabled, false, 4096, 65536, 4 << 20).stage &&
	       import_check(p.supported, p.enabled, true, 4096, 2048, 4 << 20).stage;
}(), "RDP capability boundaries");
}
