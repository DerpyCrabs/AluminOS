/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_NVK_NATIVE_COMPOSITE_H
#define ALUMINOS_NVK_NATIVE_COMPOSITE_H
#include "nvk_native_texture.h"
struct aluminos_nvk_target {
   VkImage image;
   VkImageView view;
   VkDeviceMemory image_memory;
   VkFramebuffer framebuffer;
   uint32_t width, height;
};
struct aluminos_nvk_rect {
   uint32_t x, y, width, height;
};
struct aluminos_nvk_compositor {
   struct aluminos_nvk_target target;
   VkRenderPass pass;
   VkRenderPass pass_dont_care;
   VkFormat format;
   VkShaderModule shaders[3];
   VkPipelineLayout layout;
   VkPipeline pipelines[2];
   VkDescriptorSetLayout set_layout;
   VkDescriptorPool descriptors;
   struct aluminos_group_surface *groups;
};
struct aluminos_nvk_draw {
   uint32_t x, y, width, height;
   uint32_t source_x, source_y, source_width, source_height;
   VkDescriptorSet texture; /* null means solid premultiplied RGBA */
   float color[4];
   uint64_t layer;
   uint32_t opacity;
   bool flattened;
};
/* Resources must be retired before replacement/destruction. Commands only:
 * the owner schedules queue submission, dependencies, presentation and fences. */
VkResult aluminos_nvk_compositor_create(VkDevice, const VkPhysicalDeviceMemoryProperties *,
   uint32_t, uint32_t, VkFormat, uint32_t, struct aluminos_nvk_compositor *);
void aluminos_nvk_compositor_destroy(VkDevice, struct aluminos_nvk_compositor *);
VkResult aluminos_nvk_compositor_bind(VkDevice, struct aluminos_nvk_compositor *,
   const struct aluminos_nvk_texture *, VkDescriptorSet *);
VkResult aluminos_nvk_compositor_unbind(VkDevice, struct aluminos_nvk_compositor *, VkDescriptorSet);
VkResult aluminos_nvk_compositor_record(VkDevice, VkCommandBuffer,
   const struct aluminos_nvk_compositor *, const struct aluminos_nvk_draw *, uint32_t);
VkResult aluminos_nvk_target_create(VkDevice, const VkPhysicalDeviceMemoryProperties *,
   const struct aluminos_nvk_compositor *, uint32_t, uint32_t, struct aluminos_nvk_target *);
void aluminos_nvk_target_destroy(VkDevice, struct aluminos_nvk_target *);
VkResult aluminos_nvk_compositor_record_target(VkDevice, VkCommandBuffer,
   const struct aluminos_nvk_compositor *, const struct aluminos_nvk_target *, const struct aluminos_nvk_draw *, uint32_t);
VkResult aluminos_nvk_compositor_record_groups(VkDevice, VkCommandBuffer,
   const VkPhysicalDeviceMemoryProperties *, struct aluminos_nvk_compositor *,
   const struct aluminos_nvk_target *, struct aluminos_nvk_draw *, uint32_t, uint32_t, uint32_t);
VkResult aluminos_nvk_compositor_record_rows(VkDevice, VkCommandBuffer,
   const struct aluminos_nvk_compositor *, const struct aluminos_nvk_target *,
   const struct aluminos_nvk_draw *, uint32_t count, uint32_t first, uint32_t end);
VkResult aluminos_nvk_compositor_record_rects(VkDevice, VkCommandBuffer,
   const struct aluminos_nvk_compositor *, const struct aluminos_nvk_target *,
   const struct aluminos_nvk_draw *, uint32_t count,
   const struct aluminos_nvk_rect *rects, uint32_t rect_count);
VkResult aluminos_nvk_compositor_record_groups_rects(VkDevice, VkCommandBuffer,
   const VkPhysicalDeviceMemoryProperties *, struct aluminos_nvk_compositor *,
   const struct aluminos_nvk_target *, struct aluminos_nvk_draw *, uint32_t count,
   const struct aluminos_nvk_rect *rects, uint32_t rect_count);
#endif
