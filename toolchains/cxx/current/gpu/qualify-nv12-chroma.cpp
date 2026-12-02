// SPDX-License-Identifier: MIT
#include "NativeNv12Chroma.h"

int main()
{
    using Compositor::native_nv12_chroma;
    constexpr auto sampled = VK_FORMAT_FEATURE_SAMPLED_IMAGE_BIT;
    constexpr auto midpoint = VK_FORMAT_FEATURE_MIDPOINT_CHROMA_SAMPLES_BIT;
    constexpr auto cosited = VK_FORMAT_FEATURE_COSITED_CHROMA_SAMPLES_BIT;
    static_assert(native_nv12_chroma.x == VK_CHROMA_LOCATION_COSITED_EVEN);
    static_assert(native_nv12_chroma.y == VK_CHROMA_LOCATION_MIDPOINT);
    return native_nv12_chroma.supported_by(sampled)
        || native_nv12_chroma.supported_by(sampled | midpoint)
        || native_nv12_chroma.supported_by(sampled | cosited)
        || !native_nv12_chroma.supported_by(sampled | midpoint | cosited);
}
