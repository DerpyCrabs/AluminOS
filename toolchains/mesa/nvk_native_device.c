/* SPDX-License-Identifier: MIT */
#include "nvk_native.h"
#include "nvk_native_texture.h"
#include "nvk_device.h"
#include "nvk_entrypoints.h"
#include <stdio.h>
#include <string.h>

static bool texture_qualification(VkDevice device, VkQueue queue,
   const VkPhysicalDeviceMemoryProperties *heaps, VkCommandPool pool, VkBuffer readback, void *mapped)
{
   struct vk_device_dispatch_table *vk = &nvk_device_from_handle(device)->vk.dispatch_table;
   struct aluminos_nvk_texture texture = {0};
   uint32_t pixels[16 * 16];
   for (unsigned i = 0; i < 256; i++) pixels[i] = 0xff301020u + i;
   if (aluminos_nvk_texture_create(device, heaps, 16, 16, VK_FORMAT_R8G8B8A8_UNORM, &texture) != VK_SUCCESS)
      return false;
   bool ok = false;
   VkFence fence = VK_NULL_HANDLE;
   VkFenceCreateInfo fence_info = { .sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO };
   if (vk->CreateFence(device, &fence_info, NULL, &fence) != VK_SUCCESS) goto finish;
   uint64_t total = 0;
   for (unsigned step = 0; step < 3; step++) {
      VkCommandBuffer cmd;
      VkCommandBufferAllocateInfo allocation = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
         .commandPool = pool, .level = VK_COMMAND_BUFFER_LEVEL_PRIMARY, .commandBufferCount = 1 };
      if (vk->AllocateCommandBuffers(device, &allocation, &cmd) != VK_SUCCESS) goto finish;
      VkCommandBufferBeginInfo begin = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
         .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT };
      if (vk->BeginCommandBuffer(cmd, &begin) != VK_SUCCESS) goto finish;
      struct aluminos_nvk_texture_rect rect = step ?
         (struct aluminos_nvk_texture_rect){3, 5, 4, 2} : (struct aluminos_nvk_texture_rect){0, 0, 16, 16};
      if (step == 1) for (unsigned y = 5; y < 7; y++)
         for (unsigned x = 3; x < 7; x++) pixels[y * 16 + x] = 0xff123456;
      uint64_t copied = 0;
      if (aluminos_nvk_texture_upload(device, cmd, &texture, pixels, sizeof(pixels), 64,
          &rect, step == 2 ? 0 : 1, &copied) != VK_SUCCESS || copied != (step == 0 ? 1024 : step == 1 ? 32 : 0))
         goto finish;
      total += copied;
      VkImageMemoryBarrier barrier = { .sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
         .srcAccessMask = VK_ACCESS_SHADER_READ_BIT, .dstAccessMask = VK_ACCESS_TRANSFER_READ_BIT,
         .oldLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL, .newLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
         .srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED, .dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
         .image = texture.image, .subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1} };
      vk->CmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT,
                             0, 0, NULL, 0, NULL, 1, &barrier);
      VkBufferImageCopy copy = { .imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1},
         .imageExtent = {16, 16, 1} };
      vk->CmdCopyImageToBuffer(cmd, texture.image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, readback, 1, &copy);
      barrier.srcAccessMask = VK_ACCESS_TRANSFER_READ_BIT;
      barrier.dstAccessMask = VK_ACCESS_SHADER_READ_BIT;
      barrier.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
      barrier.newLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
      vk->CmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,
                             0, 0, NULL, 0, NULL, 1, &barrier);
      VkMemoryBarrier host = { .sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER,
         .srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT, .dstAccessMask = VK_ACCESS_HOST_READ_BIT };
      vk->CmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_HOST_BIT,
                             0, 1, &host, 0, NULL, 0, NULL);
      if (vk->EndCommandBuffer(cmd) != VK_SUCCESS || vk->ResetFences(device, 1, &fence) != VK_SUCCESS) goto finish;
      VkSubmitInfo submit = { .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount = 1, .pCommandBuffers = &cmd };
      if (vk->QueueSubmit(queue, 1, &submit, fence) != VK_SUCCESS ||
          vk->WaitForFences(device, 1, &fence, VK_TRUE, 2000000000ull) != VK_SUCCESS) goto finish;
      if (memcmp(mapped, pixels, sizeof(pixels))) goto finish;
      vk->FreeCommandBuffers(device, pool, 1, &cmd);
   }
   fprintf(stderr, "AluminOS: MESA texture retained=1 updates=3 upload-bytes=%llu pixels=verified\n",
           (unsigned long long)total);
   ok = true;
finish:
   if (fence) vk->DestroyFence(device, fence, NULL);
   aluminos_nvk_texture_destroy(device, &texture);
   return ok;
}

bool aluminos_nvk_device_qualification(VkPhysicalDevice physical,
                                      const VkPhysicalDeviceMemoryProperties *heaps,
                                      unsigned generation)
{
   const float priority = 1.0f;
   const VkDeviceQueueCreateInfo queue_info = { .sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
      .queueFamilyIndex = 0, .queueCount = 1, .pQueuePriorities = &priority };
   const VkDeviceCreateInfo create = { .sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
      .queueCreateInfoCount = 1, .pQueueCreateInfos = &queue_info };
   VkDevice device = VK_NULL_HANDLE;
   fprintf(stderr, "NVK frontend: create device %u\n", generation);
   VkResult result = nvk_CreateDevice(physical, &create, NULL, &device);
   if (result != VK_SUCCESS) { fprintf(stderr, "NVK device failed: %d\n", result); return false; }
   struct vk_device_dispatch_table *vk = &nvk_device_from_handle(device)->vk.dispatch_table;
   bool ok = false;
   VkBuffer buffers[2] = {0};
   VkDeviceMemory memory[2] = {0};
   void *mapped = NULL;
   VkCommandPool pool = VK_NULL_HANDLE;
   VkFence fence = VK_NULL_HANDLE;
   VkCommandBuffer commands = VK_NULL_HANDLE;
   VkQueue queue = VK_NULL_HANDLE;
#define REQUIRE_ENTRY(name) if (!vk->name) { fprintf(stderr, "Missing device entry: " #name "\n"); goto finish; }
   REQUIRE_ENTRY(GetDeviceQueue); REQUIRE_ENTRY(CreateBuffer); REQUIRE_ENTRY(GetBufferMemoryRequirements);
   REQUIRE_ENTRY(AllocateMemory); REQUIRE_ENTRY(BindBufferMemory); REQUIRE_ENTRY(MapMemory);
   REQUIRE_ENTRY(UnmapMemory); REQUIRE_ENTRY(FreeMemory); REQUIRE_ENTRY(DestroyBuffer);
   REQUIRE_ENTRY(CreateCommandPool); REQUIRE_ENTRY(DestroyCommandPool); REQUIRE_ENTRY(AllocateCommandBuffers);
   REQUIRE_ENTRY(BeginCommandBuffer); REQUIRE_ENTRY(EndCommandBuffer); REQUIRE_ENTRY(CmdFillBuffer);
   REQUIRE_ENTRY(CmdCopyBuffer); REQUIRE_ENTRY(CmdPipelineBarrier); REQUIRE_ENTRY(CreateFence);
   REQUIRE_ENTRY(DestroyFence); REQUIRE_ENTRY(QueueSubmit); REQUIRE_ENTRY(WaitForFences);
#undef REQUIRE_ENTRY
#define CHECK(call) do { result = (call); if (result != VK_SUCCESS) { fprintf(stderr, "NVK " #call " failed: %d\n", result); goto finish; } } while (0)
   vk->GetDeviceQueue(device, 0, 0, &queue);
   if (!queue) goto finish;
   for (unsigned i = 0; i < 2; i++) {
      VkBufferCreateInfo buffer_info = { .sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
         .size = 65536, .usage = VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
         .sharingMode = VK_SHARING_MODE_EXCLUSIVE };
      CHECK(vk->CreateBuffer(device, &buffer_info, NULL, &buffers[i]));
      VkMemoryRequirements requirements;
      vk->GetBufferMemoryRequirements(device, buffers[i], &requirements);
      uint32_t type = UINT32_MAX;
      VkMemoryPropertyFlags needed = i == 0 ? VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT :
         VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
      for (unsigned t = 0; t < heaps->memoryTypeCount; t++)
         if ((requirements.memoryTypeBits & (1u << t)) &&
             (heaps->memoryTypes[t].propertyFlags & needed) == needed) { type = t; break; }
      if (type == UINT32_MAX) goto finish;
      VkMemoryAllocateInfo allocation = { .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
         .allocationSize = requirements.size, .memoryTypeIndex = type };
      CHECK(vk->AllocateMemory(device, &allocation, NULL, &memory[i]));
      CHECK(vk->BindBufferMemory(device, buffers[i], memory[i], 0));
   }
   CHECK(vk->MapMemory(device, memory[1], 0, 65536, 0, &mapped));
   memset(mapped, 0x5a, 65536);
   VkCommandPoolCreateInfo pool_info = { .sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO, .queueFamilyIndex = 0 };
   CHECK(vk->CreateCommandPool(device, &pool_info, NULL, &pool));
   VkCommandBufferAllocateInfo allocate = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
      .commandPool = pool, .level = VK_COMMAND_BUFFER_LEVEL_PRIMARY, .commandBufferCount = 1 };
   CHECK(vk->AllocateCommandBuffers(device, &allocate, &commands));
   VkCommandBufferBeginInfo begin = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
      .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT };
   CHECK(vk->BeginCommandBuffer(commands, &begin));
   const uint32_t pattern = UINT32_C(0xa1700000) + generation;
   vk->CmdFillBuffer(commands, buffers[0], 0, 65536, pattern);
   VkMemoryBarrier barrier = { .sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER,
      .srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT, .dstAccessMask = VK_ACCESS_TRANSFER_READ_BIT };
   vk->CmdPipelineBarrier(commands, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT,
                          0, 1, &barrier, 0, NULL, 0, NULL);
   VkBufferCopy copy = { .size = 65536 };
   vk->CmdCopyBuffer(commands, buffers[0], buffers[1], 1, &copy);
   barrier.dstAccessMask = VK_ACCESS_HOST_READ_BIT;
   vk->CmdPipelineBarrier(commands, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_HOST_BIT,
                          0, 1, &barrier, 0, NULL, 0, NULL);
   CHECK(vk->EndCommandBuffer(commands));
   VkFenceCreateInfo fence_info = { .sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO };
   CHECK(vk->CreateFence(device, &fence_info, NULL, &fence));
   VkSubmitInfo submit = { .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO,
      .commandBufferCount = 1, .pCommandBuffers = &commands };
   CHECK(vk->QueueSubmit(queue, 1, &submit, fence));
   CHECK(vk->WaitForFences(device, 1, &fence, VK_TRUE, UINT64_C(2000000000)));
   ok = true;
   for (unsigned i = 0; i < 65536 / 4; i++) {
      uint32_t observed = ((volatile uint32_t *)mapped)[i];
      if (observed != pattern) {
         fprintf(stderr, "NVK fill mismatch word=%u expected=%x observed=%x\n", i, pattern, observed);
         ok = false; break;
      }
   }
   if (ok) ok = texture_qualification(device, queue, heaps, pool, buffers[1], mapped);
   if (ok) ok = aluminos_nvk_render_qualification(device, queue, heaps, generation);
finish:
   /* The native queue is synchronous: QueueSubmit returns after completion or
    * failure. The owner quarantines published backing when quiescence could
    * not be established; freeing the C wrapper does not reclaim that backing. */
   if (fence) vk->DestroyFence(device, fence, NULL);
   if (pool) vk->DestroyCommandPool(device, pool, NULL);
   if (mapped) vk->UnmapMemory(device, memory[1]);
   for (unsigned i = 0; i < 2; i++) {
      if (buffers[i]) vk->DestroyBuffer(device, buffers[i], NULL);
      if (memory[i]) vk->FreeMemory(device, memory[i], NULL);
   }
   nvk_DestroyDevice(device, NULL);
   fprintf(stderr, "AluminOS: MESA Vulkan device generation=%u fill-copy-bytes=65536 verified=%u destroyed=true\n", generation, ok);
   return ok;
#undef CHECK
}
