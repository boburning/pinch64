// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include "rdp_data_structures.hpp"
#include "timer.hpp"
#include <cstring>
#include <memory>
#include <new>

namespace Pinch64::Literal
{
// The rasterizer in storage32-trial.hpp. build.rs pins the bank and the
// generated request. Never use words from a transient shader input.
constexpr size_t words = 267492 / sizeof(uint32_t);

// The incoming command processor flag carries policy.rs's exact device
// match, independent of any runtime synchronous compilation override.
inline bool enabled(const VkPhysicalDeviceProperties &gpu, bool qualified, bool frontend, unsigned scale)
{
	return qualified && !frontend && scale == 1 && gpu.vendorID == 0x5143 && gpu.deviceID == 0x06040001 &&
	       gpu.driverVersion == 0x801f6000 && gpu.apiVersion == VK_MAKE_VERSION(1, 1, 128);
}

// Use only the complete map Granite built for this creation. In particular
// leave the generic fallback, partial maps and cache probes alone.
inline bool read_values(const VkComputePipelineCreateInfo &info, uint32_t (&values)[8])
{
	const auto &stage = info.stage;
	const auto *map = stage.pSpecializationInfo;
	if (info.flags || info.pNext || info.basePipelineHandle || !info.layout ||
	    info.sType != VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO ||
	    stage.sType != VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO ||
	    stage.stage != VK_SHADER_STAGE_COMPUTE_BIT || stage.flags || stage.pNext || !stage.module ||
	    !stage.pName || std::strcmp(stage.pName, "main") != 0 ||
	    !map || !map->pMapEntries || map->mapEntryCount != 8 || !map->pData || map->dataSize != sizeof(values))
		return false;

	for (unsigned i = 0; i < 8; i++)
	{
		const auto &entry = map->pMapEntries[i];
		if (entry.constantID != i || entry.offset != i * sizeof(uint32_t) || entry.size != sizeof(uint32_t))
			return false;
	}

	std::memcpy(values, map->pData, sizeof(values));
	constexpr uint32_t full = RDP::RASTERIZATION_USE_SPECIALIZATION_CONSTANT_BIT;
	constexpr uint32_t scale = 3u << RDP::RASTERIZATION_UPSCALING_LOG2_BIT_OFFSET;
	return values[0] == 8 && values[1] == 8 && (values[2] & (full | scale | 0x80000000u)) == full;
}

// Remove the eight SpecId decorations. Change their scalar OpSpecConstant
// instructions to OpConstant with the supplied bits. Keep the result IDs,
// WorkgroupSize composite and all other instructions byte for byte.
// The destination has room for the original words, even on a rejected edit.
constexpr size_t literal_words = words - 8 * 4;
inline bool freeze(uint32_t *out, const uint32_t *source, const uint32_t (&values)[8])
{
	uint32_t ids[8] = {};
	unsigned decorations = 0, constants = 0;
	size_t start = 0, write = 0;
	for (size_t i = 5; i < words;)
	{
		const uint32_t n = source[i] >> 16;
		if (!n || n > words - i)
			return false;
		if (source[i] == 0x40047 && source[i + 2] == 1) // OpDecorate SpecId
		{
			const auto slot = source[i + 3];
			if (slot >= 8 || ids[slot] || !source[i + 1] || constants)
				return false;
			ids[slot] = source[i + 1];
			decorations++;
			std::memcpy(out + write, source + start, (i - start) * sizeof(uint32_t));
			write += i - start;
			start = i + n;
		}
		else if (source[i] == 0x40032) // OpSpecConstant
		{
			unsigned slot = 0;
			while (slot < 8 && ids[slot] != source[i + 2])
				slot++;
			if (decorations != 8 || slot == 8 || (constants & (1u << slot)))
				return false;
			constants |= 1u << slot;
			std::memcpy(out + write, source + start, (i + n - start) * sizeof(uint32_t));
			write += i + n - start;
			start = i + n;
			out[write - 4] = 0x4002b; // OpConstant
			out[write - 1] = values[slot];
			if (constants == 0xff)
			{
				std::memcpy(out + write, source + start, (words - start) * sizeof(uint32_t));
				return true;
			}
		}
		i += n;
	}
	return false;
}

template <typename Table>
VkResult create(const Table &table, VkDevice device, VkPipelineCache cache, const VkComputePipelineCreateInfo &info,
                const uint32_t *source, VkPipeline &output)
{
	auto original = [&]() { return table.vkCreateComputePipelines(device, cache, 1, &info, nullptr, &output); };
	uint32_t values[8];
	if (!source || cache || !read_values(info, values))
		return original();

	VkShaderModule module = VK_NULL_HANDLE;
	std::unique_ptr<uint32_t[]> data(new (std::nothrow) uint32_t[words]);
	if (!data || !freeze(data.get(), source, values))
	{
		LOGW("Pinch64 Android literal trial could not prepare module.\n");
		return original();
	}

	VkShaderModuleCreateInfo shader = {};
	shader.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO;
	shader.codeSize = literal_words * sizeof(uint32_t);
	shader.pCode = data.get();
	auto result = table.vkCreateShaderModule(device, &shader, nullptr, &module);
	data.reset();
	if (result == VK_ERROR_DEVICE_LOST)
		return result;
	if (result != VK_SUCCESS || !module)
	{
		LOGW("Pinch64 Android literal trial module refused.\n");
		return original();
	}

	VkComputePipelineCreateInfo replacement = info;
	replacement.stage.module = module;
	replacement.stage.pSpecializationInfo = nullptr;
	VkPipeline pipeline = VK_NULL_HANDLE;
	result = table.vkCreateComputePipelines(device, cache, 1, &replacement, nullptr, &pipeline);
	table.vkDestroyShaderModule(device, module, nullptr);
	if (result == VK_SUCCESS && pipeline)
	{
		LOGI("Pinch64 Android literal trial created rasterizer pipeline. monotonic_ns=%lld\n",
		     static_cast<long long>(Util::get_current_time_nsecs()));
		output = pipeline;
		return result;
	}

	if (pipeline)
		table.vkDestroyPipeline(device, pipeline, nullptr);
	if (result == VK_ERROR_DEVICE_LOST)
		return result;
	LOGW("Pinch64 Android literal trial pipeline refused.\n");
	return original();
}
}
