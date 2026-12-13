// SPDX-License-Identifier: MIT
#include "NativeNv12Chroma.h"
#include <AluminOSNativeRuntime/NativeVulkanVideoImage.h>
#include <Compositor/SkiaBackendContext.h>
#include <Compositor/SkiaUtils.h>
#include <Compositor/VideoFrameSkia.h>
#include <LibGfx/ColorSpace.h>
#include <LibMediaCodecs/VideoSurface.h>
#include <core/SkImage.h>
#include <gpu/ganesh/GrBackendSurface.h>
#include <gpu/ganesh/GrDirectContext.h>
#include <gpu/ganesh/SkImageGanesh.h>
#include <gpu/ganesh/vk/GrVkBackendSurface.h>
#include <gpu/ganesh/vk/GrVkTypes.h>

namespace Compositor {
sk_sp<SkImage> sk_image_from_video_surface(Media::VideoSurface const& surface,
    Media::CodingIndependentCodePoints cicp, Gfx::SkiaBackendContext& backend,
    Media::VideoSurface const* attached_alpha_surface)
{
    if (attached_alpha_surface)
        return nullptr;
    auto const& lease = surface.native_surface();
    auto const* native = lease.vulkan_image();
    if (!native || !native->device || native->device != backend.native_video_device()
        || !native->image || !native->memory || !native->allocation_size)
        return nullptr;
    // NV12 is the qualified native path. Do not reinterpret an unsupported
    // bit depth or chroma layout as an 8-bit surface.
    if (native->format != VK_FORMAT_G8_B8R8_2PLANE_420_UNORM
        || !(native->format_features & VK_FORMAT_FEATURE_SAMPLED_IMAGE_BIT))
        return nullptr;
    auto features = native->format_features;
    if (!native_nv12_chroma.supported_by(features))
        return nullptr;
    auto model = VK_SAMPLER_YCBCR_MODEL_CONVERSION_YCBCR_709;
    switch (cicp.matrix_coefficients()) {
    case Media::MatrixCoefficients::BT470BG:
    case Media::MatrixCoefficients::BT601: model = VK_SAMPLER_YCBCR_MODEL_CONVERSION_YCBCR_601; break;
    case Media::MatrixCoefficients::BT2020NonConstantLuminance: model = VK_SAMPLER_YCBCR_MODEL_CONVERSION_YCBCR_2020; break;
    case Media::MatrixCoefficients::Identity: model = VK_SAMPLER_YCBCR_MODEL_CONVERSION_RGB_IDENTITY; break;
    // Match Ladybird's software and Vulkan paths for untagged video.
    case Media::MatrixCoefficients::Unspecified:
    case Media::MatrixCoefficients::BT709: break;
    default: return nullptr;
    }
    GrVkImageInfo info;
    info.fImage = native->image;
    info.fAlloc.fMemory = native->memory;
    info.fAlloc.fSize = native->allocation_size;
    info.fImageTiling = VK_IMAGE_TILING_OPTIMAL;
    info.fImageLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
    info.fFormat = native->format;
    info.fImageUsageFlags = native->usage;
    info.fLevelCount = 1;
    info.fSharingMode = VK_SHARING_MODE_CONCURRENT;
    info.fCurrentQueueFamily = VK_QUEUE_FAMILY_IGNORED;
    info.fYcbcrConversionInfo = skgpu::VulkanYcbcrConversionInfo {
        native->format, model,
        cicp.video_full_range_flag() == Media::VideoFullRangeFlag::Full ? VK_SAMPLER_YCBCR_RANGE_ITU_FULL : VK_SAMPLER_YCBCR_RANGE_ITU_NARROW,
        native_nv12_chroma.x, native_nv12_chroma.y, VK_FILTER_NEAREST, VK_FALSE, {}, features
    };
    auto colors = Gfx::ColorSpace::from_cicp(cicp);
    auto color_space = colors.is_error() ? Gfx::ColorSpace {} : colors.release_value();
    auto size = surface.size();
    auto texture = GrBackendTextures::MakeVk(size.width(), size.height(), info);
    // The release callback belongs to Skia's resource lifetime, including GPU
    // work submitted after the last CPU reference to the SkImage is dropped.
    auto* retained = new NonnullRefPtr<AluminOS::NativeVideoSurface const>(lease);
    return SkImages::BorrowTextureFrom(backend.sk_context(), texture, kTopLeft_GrSurfaceOrigin,
        kRGB_888x_SkColorType, kOpaque_SkAlphaType, Gfx::to_skia_color_space(color_space),
        [](void* owner) { delete static_cast<NonnullRefPtr<AluminOS::NativeVideoSurface const>*>(owner); }, retained);
}

sk_sp<SkImage> sk_image_of_video_surface_luma(Media::VideoSurface const&, Gfx::SkiaBackendContext&)
{
    return nullptr;
}
}
