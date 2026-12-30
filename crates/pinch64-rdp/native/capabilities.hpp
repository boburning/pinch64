// SPDX-License-Identifier: GPL-3.0-or-later
//
// Read physical support and the Granite feature chain while Vulkan and
// frontend data are live. Rust checks the observations for the pinned bank.
#pragma once

#include "shim.h"
#include "context.hpp"
#include "device.hpp"

#include <algorithm>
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
inline p64_rdp_profile inspect(const p64_rdp_policy &policy, const Vulkan::Context &context, bool frontend)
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

	result.failure = policy.features(result.negotiated_api, result.supported, result.enabled);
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
}
