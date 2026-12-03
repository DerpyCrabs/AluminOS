/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_NVK_NATIVE_SCENE_IMAGE_H
#define ALUMINOS_NVK_NATIVE_SCENE_IMAGE_H
#include <vulkan/vulkan.h>
#include <stddef.h>
#include <stdbool.h>
#ifdef __cplusplus
extern "C" {
#endif
struct aluminos_nvk_scene;
VkResult aluminos_nvk_scene_restore_queue(struct aluminos_nvk_scene *);
VkResult aluminos_nvk_scene_yield_output(struct aluminos_nvk_scene *,uint32_t);
void *aluminos_nvk_scene_owner(struct aluminos_nvk_scene *);
struct aluminos_nvk_surface;
struct aluminos_nvk_scene_draw {
   struct aluminos_nvk_surface *surface;
   uint32_t x, y, width, height, source_x, source_y;
   float color[4];
   uint64_t layer;
   uint32_t opacity;
};
/* Single-sample 2D image with SAMPLED usage and top-left origin; width/height
 * describe mip zero. Same VkDevice and queue family as the scene.
 * The producer transitions to
 * SHADER_READ_ONLY_OPTIMAL and excludes writes while the publication is retained.
 * poll_ready is one bounded observation, not a wait. Ownership transfers only
 * on VK_SUCCESS; NOT_READY/errors leave the caller's reference untouched.
 * release runs exactly once after consumers retire, before scene device teardown.
 * The owner must retain its image, context and any producer completion state. */
struct aluminos_nvk_published_image {
   VkImage image;
   VkFormat format;
   uint32_t width, height;
   void *owner;
   VkResult (*poll_ready)(void *);
   void (*release)(void *);
};
/* previous=0 declares a full publication without incremental history. */
uint32_t aluminos_gpu_v1_publish(uint64_t capture, uint64_t revision,
    const struct aluminos_nvk_published_image *, uint64_t previous, uint64_t publication,
    int32_t x, int32_t y, int32_t width, int32_t height);
bool aluminos_desktop_opaque_image(const struct aluminos_nvk_published_image *);
VkDeviceMemory aluminos_desktop_nvk_backing(const struct aluminos_nvk_published_image *);
VkResult aluminos_nvk_scene_import(struct aluminos_nvk_scene*,const struct aluminos_nvk_published_image*,struct aluminos_nvk_surface**);
VkResult aluminos_nvk_scene_begin(struct aluminos_nvk_scene*);
VkResult aluminos_nvk_scene_release(struct aluminos_nvk_scene*,struct aluminos_nvk_surface*);
struct aluminos_nvk_scanout_rect;
VkResult aluminos_nvk_scene_submit_rows(struct aluminos_nvk_scene *,const struct aluminos_nvk_scene_draw *,uint32_t,uint32_t,uint32_t);
VkResult aluminos_nvk_scene_submit_rects(struct aluminos_nvk_scene *,const struct aluminos_nvk_scene_draw *,uint32_t,const struct aluminos_nvk_scanout_rect *,uint32_t);
VkResult aluminos_nvk_scene_submit(struct aluminos_nvk_scene*,const struct aluminos_nvk_scene_draw*,uint32_t);
VkResult aluminos_nvk_scene_poll(struct aluminos_nvk_scene*,uint64_t*);
VkResult aluminos_nvk_scene_readback(struct aluminos_nvk_scene*,void*,size_t,size_t);
#ifdef __cplusplus
}
#endif
#endif
