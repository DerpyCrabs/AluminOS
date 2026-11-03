/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_NVK_NATIVE_TEXTURE_H
#define ALUMINOS_NVK_NATIVE_TEXTURE_H
#include "nvk_native.h"

/* One retained window texture. Upload storage is persistently mapped; callers
 * must retire the previous upload before writing it, and retire all sampling
 * before destroying the texture. No queue submission or CPU wait is hidden in
 * these operations. A command buffer that records uploads must be submitted
 * successfully, or the caller must discard this texture (layout is scheduled). */
struct aluminos_nvk_texture {
   VkImage image;
   VkImageView view;
   VkDeviceMemory memory;
   VkBuffer staging;
   VkDeviceMemory staging_memory;
   void *mapped;
   uint32_t width, height;
   VkImageLayout layout;
};
struct aluminos_nvk_texture_rect { uint32_t x, y, width, height; };
VkResult aluminos_nvk_texture_create(VkDevice, const VkPhysicalDeviceMemoryProperties *,
                                    uint32_t, uint32_t, VkFormat, struct aluminos_nvk_texture *);
void aluminos_nvk_texture_destroy(VkDevice, struct aluminos_nvk_texture *);
/* Source uses the texture's RGBA/BGRA premultiplied format. All rectangles are
 * checked before any mutation. Copies only damaged rows; source is borrowed
 * for this call. First upload must cover the complete texture. */
VkResult aluminos_nvk_texture_upload(VkDevice, VkCommandBuffer, struct aluminos_nvk_texture *,
                                    const void *, size_t, size_t,
                                    const struct aluminos_nvk_texture_rect *, uint32_t, uint64_t *);
#endif
