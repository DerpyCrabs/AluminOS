// SPDX-License-Identifier: MIT
#pragma once
#include <vulkan/vulkan.h>

namespace AluminOS {
// Published only after decoding and the shader-read barrier have completed.
// The NativeVideoSurface lease owns the image and backing. Concurrent sharing
// between decode/graphics queues avoids transferring queue ownership to Skia.
struct NativeVulkanVideoImage {
    VkDevice device;
    VkImage image;
    VkDeviceMemory memory;
    VkDeviceSize allocation_size;
    VkFormat format;
    VkFormatFeatureFlags format_features;
    VkImageUsageFlags usage;
};
}
