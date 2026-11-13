/* SPDX-License-Identifier: MIT */
#include "nvk_native_texture.h"
#include "nvk_device.h"
#include <string.h>

static VkResult allocate(VkDevice device, const VkPhysicalDeviceMemoryProperties *heaps,
                         VkMemoryRequirements requirements, VkMemoryPropertyFlags flags,
                         VkImage dedicated_image, VkDeviceMemory *out)
{
   struct vk_device_dispatch_table *vk = &nvk_device_from_handle(device)->vk.dispatch_table;
   for (uint32_t i = 0; i < heaps->memoryTypeCount; i++) {
      if (!(requirements.memoryTypeBits & (1u << i)) ||
          (heaps->memoryTypes[i].propertyFlags & flags) != flags) continue;
      VkMemoryDedicatedAllocateInfo dedicated={.sType=VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO,.image=dedicated_image};
      VkMemoryAllocateInfo info = { .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
         .pNext=dedicated_image?&dedicated:NULL, .allocationSize = requirements.size, .memoryTypeIndex = i };
      return vk->AllocateMemory(device, &info, NULL, out);
   }
   return VK_ERROR_FEATURE_NOT_PRESENT;
}

void aluminos_nvk_texture_destroy(VkDevice device, struct aluminos_nvk_texture *t)
{
   struct vk_device_dispatch_table *vk = &nvk_device_from_handle(device)->vk.dispatch_table;
   if (t->mapped) vk->UnmapMemory(device, t->staging_memory);
   if (t->view) vk->DestroyImageView(device, t->view, NULL);
   if (t->image) vk->DestroyImage(device, t->image, NULL);
   if (t->memory) vk->FreeMemory(device, t->memory, NULL);
   if (t->staging) vk->DestroyBuffer(device, t->staging, NULL);
   if (t->staging_memory) vk->FreeMemory(device, t->staging_memory, NULL);
   memset(t, 0, sizeof(*t));
}

VkResult aluminos_nvk_texture_create(VkDevice device, const VkPhysicalDeviceMemoryProperties *heaps,
                                    uint32_t width, uint32_t height, VkFormat format,
                                    struct aluminos_nvk_texture *out)
{
   if (!width || !height || width > 8192 || height > 8192 ||
       (format != VK_FORMAT_R8G8B8A8_UNORM && format != VK_FORMAT_B8G8R8A8_UNORM))
      return VK_ERROR_FORMAT_NOT_SUPPORTED;
   struct vk_device_dispatch_table *vk = &nvk_device_from_handle(device)->vk.dispatch_table;
   struct aluminos_nvk_texture t = { .width = width, .height = height };
   VkResult result;
#define CHECK(call) do { result = (call); if (result != VK_SUCCESS) goto fail; } while (0)
   VkImageCreateInfo image = { .sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
      .imageType = VK_IMAGE_TYPE_2D, .format = format, .extent = {width, height, 1},
      .mipLevels = 1, .arrayLayers = 1, .samples = VK_SAMPLE_COUNT_1_BIT,
      .tiling = VK_IMAGE_TILING_OPTIMAL,
      .usage = VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT,
      .sharingMode = VK_SHARING_MODE_EXCLUSIVE, .initialLayout = VK_IMAGE_LAYOUT_UNDEFINED };
   CHECK(vk->CreateImage(device, &image, NULL, &t.image));
   VkMemoryRequirements requirements;
   vk->GetImageMemoryRequirements(device, t.image, &requirements);
   CHECK(allocate(device, heaps, requirements, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT, t.image, &t.memory));
   CHECK(vk->BindImageMemory(device, t.image, t.memory, 0));
   VkImageViewCreateInfo view = { .sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
      .image = t.image, .viewType = VK_IMAGE_VIEW_TYPE_2D, .format = format,
      .subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 } };
   CHECK(vk->CreateImageView(device, &view, NULL, &t.view));
   VkBufferCreateInfo buffer = { .sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
      .size = (uint64_t)width * height * 4, .usage = VK_BUFFER_USAGE_TRANSFER_SRC_BIT,
      .sharingMode = VK_SHARING_MODE_EXCLUSIVE };
   CHECK(vk->CreateBuffer(device, &buffer, NULL, &t.staging));
   vk->GetBufferMemoryRequirements(device, t.staging, &requirements);
   CHECK(allocate(device, heaps, requirements,
      VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT, VK_NULL_HANDLE, &t.staging_memory));
   CHECK(vk->BindBufferMemory(device, t.staging, t.staging_memory, 0));
   CHECK(vk->MapMemory(device, t.staging_memory, 0, buffer.size, 0, &t.mapped));
   *out = t;
   return VK_SUCCESS;
fail:
   aluminos_nvk_texture_destroy(device, &t);
   return result;
#undef CHECK
}

VkResult aluminos_nvk_texture_upload(VkDevice device, VkCommandBuffer cmd, struct aluminos_nvk_texture *t,
                                    const void *pixels, size_t bytes, size_t stride,
                                    const struct aluminos_nvk_texture_rect *rects, uint32_t count,
                                    uint64_t *copied)
{
   *copied = 0;
   if (!count) return VK_SUCCESS;
   if (!pixels || !rects || !t->mapped || stride < (size_t)t->width * 4 ||
       stride > SIZE_MAX / t->height || bytes < (t->height - 1) * stride + (size_t)t->width * 4)
      return VK_ERROR_UNKNOWN;
   if (t->layout == VK_IMAGE_LAYOUT_UNDEFINED && (count != 1 || rects[0].x || rects[0].y ||
       rects[0].width != t->width || rects[0].height != t->height)) return VK_ERROR_UNKNOWN;
   for (uint32_t i = 0; i < count; i++) {
      const struct aluminos_nvk_texture_rect r = rects[i];
      if (!r.width || !r.height || r.x >= t->width || r.y >= t->height ||
          r.width > t->width - r.x || r.height > t->height - r.y) return VK_ERROR_UNKNOWN;
      /* Avoid overlapping transfer writes without an intervening dependency.
       * The scene damage union already emits disjoint rectangles. */
      for (uint32_t j = 0; j < i; j++) {
         const struct aluminos_nvk_texture_rect p = rects[j];
         if (r.x < p.x + p.width && p.x < r.x + r.width &&
             r.y < p.y + p.height && p.y < r.y + r.height) return VK_ERROR_UNKNOWN;
      }
   }
   struct vk_device_dispatch_table *vk = &nvk_device_from_handle(device)->vk.dispatch_table;
   VkImageMemoryBarrier barrier = { .sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
      .srcAccessMask = t->layout == VK_IMAGE_LAYOUT_UNDEFINED ? 0 : VK_ACCESS_SHADER_READ_BIT,
      .dstAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT, .oldLayout = t->layout,
      .newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
      .srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED, .dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
      .image = t->image, .subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 } };
   vk->CmdPipelineBarrier(cmd, t->layout == VK_IMAGE_LAYOUT_UNDEFINED ? VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT :
      VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT, 0, 0, NULL, 0, NULL, 1, &barrier);
   for (uint32_t i = 0; i < count; i++) {
      const struct aluminos_nvk_texture_rect r = rects[i];
      for (uint32_t y = r.y; y < r.y + r.height; y++)
         memcpy((char *)t->mapped + ((size_t)y * t->width + r.x) * 4,
                (const char *)pixels + y * stride + (size_t)r.x * 4, (size_t)r.width * 4);
      VkBufferImageCopy copy = { .bufferOffset = ((uint64_t)r.y * t->width + r.x) * 4,
         .bufferRowLength = t->width, .bufferImageHeight = t->height,
         .imageSubresource = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1 },
         .imageOffset = {(int32_t)r.x, (int32_t)r.y, 0}, .imageExtent = {r.width, r.height, 1} };
      vk->CmdCopyBufferToImage(cmd, t->staging, t->image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 1, &copy);
      *copied += (uint64_t)r.width * r.height * 4;
   }
   barrier.srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT;
   barrier.dstAccessMask = VK_ACCESS_SHADER_READ_BIT;
   barrier.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
   barrier.newLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
   vk->CmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,
                          0, 0, NULL, 0, NULL, 1, &barrier);
   t->layout = barrier.newLayout;
   return VK_SUCCESS;
}
