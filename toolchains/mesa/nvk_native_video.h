/* SPDX-License-Identifier: MIT */
#pragma once
#include "skia_native_context.h"
#include <stdbool.h>
#ifdef __cplusplus
extern "C" {
#endif
struct aluminos_nvk_video_image {
    VkImage image;
    VkDeviceMemory memory;
    VkDeviceSize allocation_size;
    VkFormat format;
    VkFormatFeatureFlags features;
    VkImageUsageFlags usage;
};
/* Qualification callback borrows a completed immutable NV12 decode on the
 * scene's device. It must retire all GPU reads and release its leases before
 * returning. Production decode pools own the same resources across frames. */
typedef bool (*aluminos_nvk_video_sample)(void *,const struct aluminos_nvk_video_image *);
bool aluminos_nvk_video_sampling_qualification(const struct aluminos_skia_context *,aluminos_nvk_video_sample,void *);
#ifdef __cplusplus
}
#endif
