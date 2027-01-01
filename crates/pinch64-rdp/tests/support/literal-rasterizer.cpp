// SPDX-License-Identifier: GPL-3.0-or-later
// Linux check for the ARM64 trial. Compare the emitted module with spirv-opt.
#define VK_NO_PROTOTYPES
#include <vulkan/vulkan.h>
#include <cassert>
#include <cstdio>
#include <initializer_list>
#define LOGI(...) ((void)0)
#define LOGW(...) ((void)0)
#include "literal_rasterizer.hpp"
#include "storage32-trial.hpp"

#ifdef NDEBUG
#error These checks need assertions enabled.
#endif

namespace
{
using namespace Pinch64::Literal;
constexpr auto source = RDP::spirv_bank + 189342;

template <typename T>
T handle(unsigned index)
{
	static unsigned handles[4];
	return reinterpret_cast<T>(&handles[index]);
}

enum class Path { Original, Success, Refused, Partial, Lost, ModuleLost };
struct Driver
{
	Path path;
	const VkComputePipelineCreateInfo &original;
	VkPipelineCache expected_cache;
	mutable bool created = false, tried = false, destroyed = false, released = false, retried = false;

	VkResult vkCreateShaderModule(VkDevice, const VkShaderModuleCreateInfo *info, void *, VkShaderModule *out) const
	{
		assert(!created && !*out && path != Path::Original);
		created = true;
		assert(info->codeSize == 267492 - 128 && info->pCode != source);
		if (path == Path::ModuleLost)
			return VK_ERROR_DEVICE_LOST;
		if (path == Path::Refused)
			return VK_ERROR_OUT_OF_DEVICE_MEMORY;
		if (path == Path::Success)
			assert(std::fwrite(info->pCode, 1, info->codeSize, stdout) == info->codeSize);
		*out = handle<VkShaderModule>(2);
		return VK_SUCCESS;
	}

	VkResult vkCreateComputePipelines(VkDevice, VkPipelineCache cache, unsigned count,
	                                  const VkComputePipelineCreateInfo *info, void *, VkPipeline *out) const
	{
		assert(count == 1 && !*out && cache == expected_cache && info->layout == original.layout);
		if (info == &original)
		{
			assert(!retried && tried == destroyed && info->stage.pSpecializationInfo);
			assert(info->stage.module == handle<VkShaderModule>(1));
			retried = true;
			*out = handle<VkPipeline>(1);
			return VK_SUCCESS;
		}
		assert(created && !tried && !destroyed && !info->stage.pSpecializationInfo);
		assert(info->stage.module == handle<VkShaderModule>(2));
		tried = true;
		if (path == Path::Lost)
			return VK_ERROR_DEVICE_LOST;
		*out = handle<VkPipeline>(2);
		return path == Path::Partial ? VK_ERROR_UNKNOWN : VK_SUCCESS;
	}

	void vkDestroyShaderModule(VkDevice, VkShaderModule module, void *) const
	{
		assert(tried && !destroyed && module == handle<VkShaderModule>(2));
		destroyed = true;
	}

	void vkDestroyPipeline(VkDevice, VkPipeline pipeline, void *) const
	{
		assert(!released && !retried && pipeline == handle<VkPipeline>(2));
		released = true;
	}
};
}

int main(int argc, char **argv)
{
	if (argc == 2 && !std::strcmp(argv[1], "source"))
		return std::fwrite(source, 1, 267492, stdout) == 267492 ? 0 : 1;
	assert(argc == 1);

	VkPhysicalDeviceProperties gpu = {};
	gpu.vendorID = 0x5143;
	gpu.deviceID = 0x06040001;
	gpu.apiVersion = VK_MAKE_VERSION(1, 1, 128);
	gpu.driverVersion = 0x801f6000;
	assert(enabled(gpu, true, false, 1));
	assert(!enabled(gpu, false, false, 1));
	assert(!enabled(gpu, true, true, 1));
	assert(!enabled(gpu, true, false, 2));
	gpu.driverVersion++;
	assert(!enabled(gpu, true, false, 1));

	uint32_t values[8] = { 8, 8, 1u << 30, ~0u, 123, 456, 789, 1u << 31 };
	VkSpecializationMapEntry entries[8];
	for (unsigned i = 0; i < 8; i++)
		entries[i] = { i, i * 4, 4 };
	VkSpecializationInfo map = { 8, entries, sizeof(values), values };
	VkComputePipelineCreateInfo info = {};
	info.sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO;
	info.layout = handle<VkPipelineLayout>(1);
	info.stage.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
	info.stage.module = handle<VkShaderModule>(1);
	info.stage.stage = VK_SHADER_STAGE_COMPUTE_BIT;
	info.stage.pName = "main";
	info.stage.pSpecializationInfo = &map;
	auto check = [&](Path path, const uint32_t *program = source, VkPipelineCache cache = VK_NULL_HANDLE) {
		Driver driver = { path, info, cache };
		VkPipeline pipeline = VK_NULL_HANDLE;
		auto result = create(driver, handle<VkDevice>(1), cache, info, program, pipeline);
		const bool lost = path == Path::Lost || path == Path::ModuleLost;
		assert(driver.created == (path != Path::Original));
		assert(driver.tried == (driver.created && path != Path::Refused && path != Path::ModuleLost));
		assert(driver.destroyed == driver.tried && driver.released == (path == Path::Partial));
		assert(driver.retried == (path != Path::Success && !lost));
		assert(result == (lost ? VK_ERROR_DEVICE_LOST : VK_SUCCESS));
		assert(pipeline == (lost ? VK_NULL_HANDLE : handle<VkPipeline>(driver.retried ? 1 : 2)));
	};

	for (auto path : { Path::Success, Path::Refused, Path::Partial, Path::Lost, Path::ModuleLost })
		check(path);
	check(Path::Original, nullptr);
	check(Path::Original, source, handle<VkPipelineCache>(1));
	info.flags = VK_PIPELINE_CREATE_FAIL_ON_PIPELINE_COMPILE_REQUIRED_BIT;
	check(Path::Original);
	info.flags = 0;
	values[2] = 0;
	check(Path::Original);
	values[2] = (1u << 30) | (1u << 26);
	check(Path::Original);
	values[2] = 1u << 30;
	map.mapEntryCount = 3;
	check(Path::Original);
	map.mapEntryCount = 8;
	entries[6].offset = 28;
	check(Path::Original);
}
