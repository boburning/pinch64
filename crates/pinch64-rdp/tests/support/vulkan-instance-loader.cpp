// SPDX-License-Identifier: GPL-3.0-or-later

// Wrap four commands with instance-specific functions and forward them to the
// system Vulkan loader. A shared dispatch pointer then fails even with a driver
// whose actual function pointer happens to be identical for both instances.
#define VK_NO_PROTOTYPES
#include <vulkan/vulkan.h>

#include <array>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <dlfcn.h>
#include <mutex>
#include <vector>

namespace {
PFN_vkGetInstanceProcAddr real_lookup()
{
    static const auto proc = [] {
        auto *handle = dlopen("libvulkan.so.1", RTLD_LOCAL | RTLD_NOW);
        if (!handle) std::abort();
        return reinterpret_cast<PFN_vkGetInstanceProcAddr>(dlsym(handle, "vkGetInstanceProcAddr"));
    }();
    if (!proc) std::abort();
    return proc;
}

std::mutex mutex;
struct Live {
    VkInstance instance = VK_NULL_HANDLE;
    VkDevice device = VK_NULL_HANDLE;
    unsigned format_queries = 0;
};
std::array<Live, 2> live;

[[noreturn]] void fail(const char *call, size_t slot)
{
    std::fprintf(stderr, "scoped instance %zu rejected foreign %s\n", slot, call);
    std::exit(87);
}

bool owns_physical(VkInstance instance, VkPhysicalDevice physical)
{
    if (instance == VK_NULL_HANDLE) return false;
    auto proc = reinterpret_cast<PFN_vkEnumeratePhysicalDevices>(real_lookup()(instance, "vkEnumeratePhysicalDevices"));
    uint32_t count = 0;
    if (proc(instance, &count, nullptr) != VK_SUCCESS) std::abort();
    std::vector<VkPhysicalDevice> devices(count);
    if (proc(instance, &count, devices.data()) != VK_SUCCESS) std::abort();
    for (auto device : devices) if (physical == device) return true;
    return false;
}

VKAPI_ATTR VkResult VKAPI_CALL create_instance(const VkInstanceCreateInfo *info,
                                              const VkAllocationCallbacks *alloc, VkInstance *out)
{
    std::lock_guard<std::mutex> guard(mutex);
    auto proc = reinterpret_cast<PFN_vkCreateInstance>(real_lookup()(VK_NULL_HANDLE, "vkCreateInstance"));
    auto result = proc(info, alloc, out);
    if (result != VK_SUCCESS) return result;
    for (size_t slot = 0; slot < live.size(); ++slot) {
        if (!live[slot].instance) {
            live[slot] = {};
            live[slot].instance = *out;
            std::fprintf(stderr, "scoped instance %zu created\n", slot);
            return result;
        }
    }
    fail("excess instance", live.size());
}

template<size_t slot>
VKAPI_ATTR void VKAPI_CALL destroy_instance(VkInstance instance, const VkAllocationCallbacks *alloc)
{
    std::lock_guard<std::mutex> guard(mutex);
    if (!live[slot].instance || live[slot].instance != instance) fail("destroy", slot);
    auto proc = reinterpret_cast<PFN_vkDestroyInstance>(real_lookup()(instance, "vkDestroyInstance"));
    proc(instance, alloc);
    std::fprintf(stderr, "scoped instance %zu destroyed after %u format queries\n", slot, live[slot].format_queries);
    live[slot] = {};
}

template<size_t slot>
VKAPI_ATTR void VKAPI_CALL format(VkPhysicalDevice physical, VkFormat fmt, VkFormatProperties2 *out)
{
    std::lock_guard<std::mutex> guard(mutex);
    auto instance = live[slot].instance;
    if (!owns_physical(instance, physical)) fail("format query", slot);
    auto proc = reinterpret_cast<PFN_vkGetPhysicalDeviceFormatProperties2>(real_lookup()(instance, "vkGetPhysicalDeviceFormatProperties2"));
    proc(physical, fmt, out);
    ++live[slot].format_queries;
}

template<size_t slot>
VKAPI_ATTR VkResult VKAPI_CALL create_device(VkPhysicalDevice physical, const VkDeviceCreateInfo *info,
                                            const VkAllocationCallbacks *alloc, VkDevice *out)
{
    std::lock_guard<std::mutex> guard(mutex);
    auto instance = live[slot].instance;
    if (!owns_physical(instance, physical)) fail("device creation", slot);
    auto proc = reinterpret_cast<PFN_vkCreateDevice>(real_lookup()(instance, "vkCreateDevice"));
    const auto result = proc(physical, info, alloc, out);
    if (result == VK_SUCCESS) live[slot].device = *out;
    return result;
}

template<size_t slot>
VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL device_proc(VkDevice device, const char *command)
{
    std::lock_guard<std::mutex> guard(mutex);
    auto instance = live[slot].instance;
    if (!instance || live[slot].device != device) fail("device proc lookup", slot);
    auto proc = reinterpret_cast<PFN_vkGetDeviceProcAddr>(real_lookup()(instance, "vkGetDeviceProcAddr"));
    return proc(device, command);
}

PFN_vkVoidFunction select(size_t slot, const char *name, PFN_vkVoidFunction original)
{
    if (std::strcmp(name, "vkGetPhysicalDeviceFormatProperties2") == 0)
        return slot == 0 ? reinterpret_cast<PFN_vkVoidFunction>(format<0>)
                         : reinterpret_cast<PFN_vkVoidFunction>(format<1>);
    if (std::strcmp(name, "vkDestroyInstance") == 0)
        return slot == 0 ? reinterpret_cast<PFN_vkVoidFunction>(destroy_instance<0>)
                         : reinterpret_cast<PFN_vkVoidFunction>(destroy_instance<1>);
    if (std::strcmp(name, "vkCreateDevice") == 0)
        return slot == 0 ? reinterpret_cast<PFN_vkVoidFunction>(create_device<0>)
                         : reinterpret_cast<PFN_vkVoidFunction>(create_device<1>);
    if (std::strcmp(name, "vkGetDeviceProcAddr") == 0)
        return slot == 0 ? reinterpret_cast<PFN_vkVoidFunction>(device_proc<0>)
                         : reinterpret_cast<PFN_vkVoidFunction>(device_proc<1>);
    return original;
}
} // namespace

extern "C" VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL vkGetInstanceProcAddr(VkInstance instance, const char *command)
{
    const auto ptr = real_lookup()(instance, command);
    if (!ptr) return ptr;
    if (!instance && std::strcmp(command, "vkCreateInstance") == 0)
        return reinterpret_cast<PFN_vkVoidFunction>(create_instance);
    if (instance) {
        std::lock_guard<std::mutex> guard(mutex);
        for (size_t slot = 0; slot < live.size(); ++slot)
            if (live[slot].instance == instance) return select(slot, command, ptr);
        fail("instance lookup", live.size());
    }
    return ptr;
}
