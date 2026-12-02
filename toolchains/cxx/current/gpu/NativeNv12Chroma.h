// SPDX-License-Identifier: MIT
#pragma once

#include <vulkan/vulkan_core.h>

namespace Compositor {
struct NativeNv12Chroma {
    VkChromaLocation x;
    VkChromaLocation y;

    constexpr bool supported_by(VkFormatFeatureFlags features) const
    {
        auto supports = [features](VkChromaLocation location) {
            return (location == VK_CHROMA_LOCATION_COSITED_EVEN && (features & VK_FORMAT_FEATURE_COSITED_CHROMA_SAMPLES_BIT))
                || (location == VK_CHROMA_LOCATION_MIDPOINT && (features & VK_FORMAT_FEATURE_MIDPOINT_CHROMA_SAMPLES_BIT));
        };
        return supports(x) && supports(y);
    }
};

inline constexpr NativeNv12Chroma native_nv12_chroma { VK_CHROMA_LOCATION_COSITED_EVEN, VK_CHROMA_LOCATION_MIDPOINT };
}
