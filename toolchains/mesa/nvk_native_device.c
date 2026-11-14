/* SPDX-License-Identifier: MIT */
#include "nvk_native.h"
#include "nvk_native_texture.h"
#include "nvk_native_composite.h"
#include "nvk_device.h"
#include "nvk_native_swapchain.h"
#include "util/os_time.h"
#include "nvk_entrypoints.h"
#include <stdio.h>
#include <string.h>

static bool composite_qualification(VkDevice device, VkQueue queue, VkCommandPool pool, VkFence fence,
   struct aluminos_nvk_compositor *compositor, VkDescriptorSet set, const uint32_t *pixels,
   VkBuffer readback, void *mapped, unsigned step)
{
   struct vk_device_dispatch_table *vk = &nvk_device_from_handle(device)->vk.dispatch_table;
   VkCommandBuffer cmd = VK_NULL_HANDLE;
   VkCommandBufferAllocateInfo allocate = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
      .commandPool = pool, .level = VK_COMMAND_BUFFER_LEVEL_PRIMARY, .commandBufferCount = 1 };
   if (vk->AllocateCommandBuffers(device, &allocate, &cmd) != VK_SUCCESS) return false;
   VkCommandBufferBeginInfo begin = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
      .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT };
   bool ok = false;
   struct aluminos_nvk_draw draws[] = {
      {.width = 32, .height = 24, .color = {20.0f/255, 40.0f/255, 60.0f/255, 1}},
      {.x = 2 + step, .y = 3, .width = 12, .height = 10, .source_x = 2, .source_y = 1,
       .source_width = 16, .source_height = 16, .texture = set},
      {.x = 8, .y = 7, .width = 8, .height = 8, .source_x = 5, .source_y = 4,
       .source_width = 16, .source_height = 16, .texture = set},
      {.x = 0, .y = 12, .width = 9, .height = 8, .color = {16.0f/255, 32.0f/255, 8.0f/255, 64.0f/255}},
   };
   if (vk->BeginCommandBuffer(cmd, &begin) != VK_SUCCESS ||
       aluminos_nvk_compositor_record(device, cmd, compositor, draws, 4) != VK_SUCCESS) goto finish;
   VkBufferImageCopy copy = { .imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1},
      .imageExtent = {32, 24, 1} };
   vk->CmdCopyImageToBuffer(cmd, compositor->target.image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, readback, 1, &copy);
   VkMemoryBarrier host = { .sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER,
      .srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT, .dstAccessMask = VK_ACCESS_HOST_READ_BIT };
   vk->CmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_HOST_BIT,
                          0, 1, &host, 0, NULL, 0, NULL);
   if (vk->EndCommandBuffer(cmd) != VK_SUCCESS || vk->ResetFences(device, 1, &fence) != VK_SUCCESS) goto finish;
   VkSubmitInfo submit = { .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount = 1, .pCommandBuffers = &cmd };
   if (vk->QueueSubmit(queue, 1, &submit, fence) != VK_SUCCESS ||
       vk->WaitForFences(device, 1, &fence, VK_TRUE, 2000000000ull) != VK_SUCCESS) goto finish;
   for (unsigned y = 0; y < 24; y++) for (unsigned x = 0; x < 32; x++) {
      uint8_t expected[4] = {0};
      for (unsigned i = 0; i < 4; i++) {
         const struct aluminos_nvk_draw *d = &draws[i];
         if (x < d->x || y < d->y || x >= d->x + d->width || y >= d->y + d->height) continue;
         uint8_t source[4];
         if (d->texture) memcpy(source, &pixels[(d->source_y + y - d->y) * 16 + d->source_x + x - d->x], 4);
         else for (unsigned k = 0; k < 4; k++) source[k] = (uint8_t)(d->color[k] * 255 + 0.5f);
         for (unsigned k = 0; k < 4; k++) expected[k] = source[k] + (expected[k] * (255 - source[3]) + 127) / 255;
      }
      for (unsigned k = 0; k < 4; k++) {
         int actual = ((uint8_t *)mapped)[(y * 32 + x) * 4 + k];
         int delta = actual - expected[k];
         if (delta < -1 || delta > 1) {
            fprintf(stderr, "NVK composite mismatch step=%u xy=%u,%u channel=%u expected=%u actual=%d\n",
                    step, x, y, k, expected[k], actual);
            goto finish;
         }
      }
   }
   ok = true;
finish:
   vk->FreeCommandBuffers(device, pool, 1, &cmd);
   return ok;
}

static bool texture_qualification(VkDevice device, VkQueue queue,
   const VkPhysicalDeviceMemoryProperties *heaps, VkCommandPool pool, VkBuffer readback, void *mapped)
{
   struct vk_device_dispatch_table *vk = &nvk_device_from_handle(device)->vk.dispatch_table;
   struct aluminos_nvk_texture texture = {0};
   struct aluminos_nvk_compositor compositor = {0};
   VkDescriptorSet texture_set = VK_NULL_HANDLE;
   uint32_t pixels[16 * 16];
   for (unsigned i = 0; i < 256; i++) pixels[i] = 0x80302000u + i % 16;
   if (aluminos_nvk_texture_create(device, heaps, 16, 16, VK_FORMAT_R8G8B8A8_UNORM, &texture) != VK_SUCCESS)
      return false;
   bool ok = false;
   VkFence fence = VK_NULL_HANDLE;
   VkFenceCreateInfo fence_info = { .sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO };
   if (vk->CreateFence(device, &fence_info, NULL, &fence) != VK_SUCCESS) goto finish;
   if (aluminos_nvk_compositor_create(device, heaps, 32, 24, VK_FORMAT_R8G8B8A8_UNORM, 1, &compositor) != VK_SUCCESS ||
       aluminos_nvk_compositor_bind(device, &compositor, &texture, &texture_set) != VK_SUCCESS) goto finish;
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
         for (unsigned x = 3; x < 7; x++) pixels[y * 16 + x] = 0x80402010;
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
      if (!composite_qualification(device, queue, pool, fence, &compositor, texture_set, pixels, readback, mapped, step)) goto finish;
   }
   fprintf(stderr, "AluminOS: MESA composite frames=3 draws=12 alpha=verified motion=verified pixels=2304 upload-bytes=1056\n");
   fprintf(stderr, "AluminOS: MESA texture retained=1 updates=3 upload-bytes=%llu pixels=verified\n",
           (unsigned long long)total);
   ok = true;
finish:
   if (fence) vk->DestroyFence(device, fence, NULL);
   if (texture_set && aluminos_nvk_compositor_unbind(device, &compositor, texture_set) != VK_SUCCESS) ok = false;
   aluminos_nvk_compositor_destroy(device, &compositor);
   aluminos_nvk_texture_destroy(device, &texture);
   return ok;
}

/* Dedicated hardware qualification, before any scene opens an output pool.
 * Readback checks the complete logical image; physical visual correctness is
 * separate. The timedemo never executes this upload/readback workload. */
static VkResult wait_direct(struct nvkmd_dev *dev,uint64_t *stamp)
{
   int64_t deadline=os_time_get_nano()+INT64_C(2000000000);
   for (;;) {
      VkResult result=aluminos_nvk_direct_poll(dev,0,stamp);
      if (result!=VK_NOT_READY) return result;
      if (os_time_get_nano()>=deadline) return VK_TIMEOUT;
      os_time_sleep(100);
   }
}
static bool direct_qualification(VkDevice device,VkQueue queue,const VkPhysicalDeviceMemoryProperties *heaps)
{
   struct nvk_device *dev=nvk_device_from_handle(device);
   struct vk_device_dispatch_table *vk=&dev->vk.dispatch_table;
   struct aluminos_nvk_scanout_info mode;
   if (aluminos_nvk_present_info(device,&mode)!=VK_SUCCESS) return false;
   VkImage image[2]={0};VkDeviceMemory image_memory[2]={0};uint32_t context[2]={0};
   VkBuffer buffer=VK_NULL_HANDLE;VkDeviceMemory memory=VK_NULL_HANDLE;
   VkCommandPool pool=VK_NULL_HANDLE;VkCommandBuffer command=VK_NULL_HANDLE;VkFence fence=VK_NULL_HANDLE;
   void *mapped=NULL;bool ok=false,display_used=false,display_uncertain=false;
   VkDeviceSize bytes=(VkDeviceSize)mode.width*mode.height*4;
   uint64_t previous=0,stamp=0;
   VkResult result=VK_SUCCESS;
#define DIRECT_CHECK(call) do {result=(call);if(result!=VK_SUCCESS){fprintf(stderr,"NVK direct " #call " failed: %d\n",result);goto done;}}while(0)
   VkImageCreateInfo create={.sType=VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,.imageType=VK_IMAGE_TYPE_2D,
      .format=VK_FORMAT_B8G8R8A8_UNORM,.extent={mode.width,mode.height,1},.mipLevels=1,.arrayLayers=1,
      .samples=VK_SAMPLE_COUNT_1_BIT,.tiling=VK_IMAGE_TILING_OPTIMAL,
      .usage=VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT|VK_IMAGE_USAGE_TRANSFER_SRC_BIT|VK_IMAGE_USAGE_TRANSFER_DST_BIT,
      .sharingMode=VK_SHARING_MODE_EXCLUSIVE};
   for (unsigned i=0;i<2;i++) {
      DIRECT_CHECK(aluminos_nvk_swapchain_image_create_scanout(device,&create,&image[i],&image_memory[i]));
      DIRECT_CHECK(aluminos_nvk_swapchain_image_direct(device,image[i],image_memory[i],0,&context[i]));
   }
   VkBufferCreateInfo buffer_info={.sType=VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,.size=bytes*2,
      .usage=VK_BUFFER_USAGE_TRANSFER_SRC_BIT|VK_BUFFER_USAGE_TRANSFER_DST_BIT,.sharingMode=VK_SHARING_MODE_EXCLUSIVE};
   DIRECT_CHECK(vk->CreateBuffer(device,&buffer_info,NULL,&buffer));
   VkMemoryRequirements requirements;vk->GetBufferMemoryRequirements(device,buffer,&requirements);
   uint32_t type=UINT32_MAX;
   for (uint32_t i=0;i<heaps->memoryTypeCount;i++)
      if ((requirements.memoryTypeBits&(1u<<i)) &&
          (heaps->memoryTypes[i].propertyFlags&(VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT|VK_MEMORY_PROPERTY_HOST_COHERENT_BIT))==
          (VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT|VK_MEMORY_PROPERTY_HOST_COHERENT_BIT)) {type=i;break;}
   if(type==UINT32_MAX)goto done;
   VkMemoryAllocateInfo allocation={.sType=VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,.allocationSize=requirements.size,.memoryTypeIndex=type};
   DIRECT_CHECK(vk->AllocateMemory(device,&allocation,NULL,&memory));
   DIRECT_CHECK(vk->BindBufferMemory(device,buffer,memory,0));
   DIRECT_CHECK(vk->MapMemory(device,memory,0,bytes*2,0,&mapped));
   VkCommandPoolCreateInfo pool_info={.sType=VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,.queueFamilyIndex=0,.flags=VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT};
   DIRECT_CHECK(vk->CreateCommandPool(device,&pool_info,NULL,&pool));
   VkCommandBufferAllocateInfo commands={.sType=VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,.commandPool=pool,.level=VK_COMMAND_BUFFER_LEVEL_PRIMARY,.commandBufferCount=1};
   DIRECT_CHECK(vk->AllocateCommandBuffers(device,&commands,&command));
   VkFenceCreateInfo fence_info={.sType=VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
   DIRECT_CHECK(vk->CreateFence(device,&fence_info,NULL,&fence));
   for(unsigned frame=0;frame<4;frame++) {
      unsigned slot=frame%2;
      uint32_t *source=mapped;
      for(uint32_t y=0;y<mode.height;y++)for(uint32_t x=0;x<mode.width;x++)
         source[(size_t)y*mode.width+x]=0xff000000u|(((x+frame*53)&255)<<16)|(((y+frame*71)&255)<<8)|((x^y^frame)&255);
      memset((char *)mapped+bytes,0,bytes);
      DIRECT_CHECK(vk->ResetCommandBuffer(command,0));
      VkCommandBufferBeginInfo begin={.sType=VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
      DIRECT_CHECK(vk->BeginCommandBuffer(command,&begin));
      VkImageMemoryBarrier barrier={.sType=VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
         .oldLayout=frame<2?VK_IMAGE_LAYOUT_UNDEFINED:VK_IMAGE_LAYOUT_GENERAL,.newLayout=VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
         .srcAccessMask=VK_ACCESS_MEMORY_READ_BIT,.dstAccessMask=VK_ACCESS_TRANSFER_WRITE_BIT,
         .srcQueueFamilyIndex=VK_QUEUE_FAMILY_IGNORED,.dstQueueFamilyIndex=VK_QUEUE_FAMILY_IGNORED,
         .image=image[slot],.subresourceRange={VK_IMAGE_ASPECT_COLOR_BIT,0,1,0,1}};
      vk->CmdPipelineBarrier(command,VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,VK_PIPELINE_STAGE_TRANSFER_BIT,0,0,NULL,0,NULL,1,&barrier);
      VkBufferImageCopy copy={.imageSubresource={VK_IMAGE_ASPECT_COLOR_BIT,0,0,1},.imageExtent={mode.width,mode.height,1}};
      vk->CmdCopyBufferToImage(command,buffer,image[slot],VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,1,&copy);
      barrier.oldLayout=VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;barrier.newLayout=VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
      barrier.srcAccessMask=VK_ACCESS_TRANSFER_WRITE_BIT;barrier.dstAccessMask=VK_ACCESS_TRANSFER_READ_BIT;
      vk->CmdPipelineBarrier(command,VK_PIPELINE_STAGE_TRANSFER_BIT,VK_PIPELINE_STAGE_TRANSFER_BIT,0,0,NULL,0,NULL,1,&barrier);
      copy.bufferOffset=bytes;
      vk->CmdCopyImageToBuffer(command,image[slot],VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,buffer,1,&copy);
      barrier.oldLayout=VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;barrier.newLayout=VK_IMAGE_LAYOUT_GENERAL;
      barrier.srcAccessMask=VK_ACCESS_TRANSFER_READ_BIT;barrier.dstAccessMask=VK_ACCESS_MEMORY_READ_BIT;
      VkMemoryBarrier host={.sType=VK_STRUCTURE_TYPE_MEMORY_BARRIER,.srcAccessMask=VK_ACCESS_TRANSFER_WRITE_BIT,.dstAccessMask=VK_ACCESS_HOST_READ_BIT};
      vk->CmdPipelineBarrier(command,VK_PIPELINE_STAGE_TRANSFER_BIT,VK_PIPELINE_STAGE_ALL_COMMANDS_BIT|VK_PIPELINE_STAGE_HOST_BIT,0,1,&host,0,NULL,1,&barrier);
      DIRECT_CHECK(vk->EndCommandBuffer(command));
      DIRECT_CHECK(vk->ResetFences(device,1,&fence));
      VkSubmitInfo submit={.sType=VK_STRUCTURE_TYPE_SUBMIT_INFO,.commandBufferCount=1,.pCommandBuffers=&command};
      DIRECT_CHECK(vk->QueueSubmit(queue,1,&submit,fence));
      DIRECT_CHECK(vk->WaitForFences(device,1,&fence,VK_TRUE,UINT64_C(2000000000)));
      const volatile uint32_t *readback=(const volatile uint32_t *)((char *)mapped+bytes);
      for(size_t i=0;i<bytes/4;i++)if(readback[i]!=source[i]) {fprintf(stderr,"NVK direct pixel mismatch frame=%u word=%zu\n",frame,i);goto done;}
      display_uncertain=true;
      DIRECT_CHECK(aluminos_nvk_direct_begin(dev->nvkmd,0,context[slot],VK_PRESENT_MODE_IMMEDIATE_KHR));
      DIRECT_CHECK(wait_direct(dev->nvkmd,&stamp));
      display_uncertain=false;display_used=true;
      if(stamp<=previous)goto done;
      previous=stamp;
   }
   ok=true;
done:
   if(display_used && !display_uncertain) {
      result=aluminos_nvk_direct_begin(dev->nvkmd,0,0,VK_PRESENT_MODE_FIFO_KHR);
      if(result==VK_SUCCESS)result=wait_direct(dev->nvkmd,&stamp);
      if(result!=VK_SUCCESS)display_uncertain=true;
   }
   if(display_uncertain || vk->QueueWaitIdle(queue)!=VK_SUCCESS) {
      vk_device_set_lost(&dev->vk,"direct scanout qualification could not retire readers");return false;
   }
   for(unsigned i=0;i<2;i++)if(context[i] && aluminos_nvk_direct_unregister(dev->nvkmd,context[i])!=VK_SUCCESS) {
      vk_device_set_lost(&dev->vk,"direct scanout qualification could not unregister image");return false;
   }
   if(fence)vk->DestroyFence(device,fence,NULL);
   if(pool)vk->DestroyCommandPool(device,pool,NULL);
   if(mapped)vk->UnmapMemory(device,memory);
   if(buffer)vk->DestroyBuffer(device,buffer,NULL);
   if(memory)vk->FreeMemory(device,memory,NULL);
   for(unsigned i=0;i<2;i++)aluminos_nvk_swapchain_image_destroy(device,image[i],image_memory[i]);
   fprintf(stderr,"AluminOS: MESA direct-scanout frames=4 logical-pixels=%u restored=%u physical-visual=unverified\n",ok,ok);
   return ok;
#undef DIRECT_CHECK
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
   if (ok) ok = direct_qualification(device,queue,heaps);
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
