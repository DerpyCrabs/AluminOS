/* SPDX-License-Identifier: MIT */
#include "nvk_native_wsi_present.h"
#include "nvk_native_swapchain.h"
#include "nvk_native_scene.h"
#include "nvk_native_memory.h"
#include "nvk_native_sync.h"
#include "nvk_device.h"
#include "vk_queue.h"
#include "util/os_time.h"
#include <stdlib.h>

struct presenter {
   VkDevice device;
   VkQueue queue;
   uint32_t output;
   VkPresentModeKHR mode;
   VkExtent2D extent;
   struct aluminos_nvk_scene *scene;
   struct aluminos_nvk_surface *surface;
   uint64_t submitted,completed,presented;
   bool flip_pending,failed;
   struct aluminos_nvk_event_handle event;
};
static VkResult retire_reader(struct presenter *p)
{
   if (p->failed) return VK_ERROR_DEVICE_LOST;
   if (!p->surface) return VK_SUCCESS;
   VkResult result=aluminos_nvk_scene_render_ready(p->scene);
   if (result==VK_NOT_READY) return result;
   if (result==VK_SUCCESS) result=aluminos_nvk_scene_release(p->scene,p->surface);
   if (result!=VK_SUCCESS) {p->failed=true;return result;}
   p->surface=NULL;p->completed=p->submitted;
   return VK_SUCCESS;
}
static VkResult poll(void *context,uint64_t receipt)
{
   struct presenter *p=context;
   if (!receipt || receipt>p->submitted) return VK_ERROR_INITIALIZATION_FAILED;
   VkResult result=retire_reader(p);
   if (result<0) return result;
   return receipt<=p->completed ? VK_SUCCESS : VK_NOT_READY;
}
static VkResult wait_retired(void *context,uint64_t receipt,uint64_t timeout)
{
   struct presenter *p=context;
   if (!receipt || receipt>p->submitted) return VK_ERROR_INITIALIZATION_FAILED;
   uint64_t start=os_time_get_nano();
   uint64_t bound=timeout<UINT64_C(2000000000)?timeout:UINT64_C(2000000000);
   uint64_t deadline=start+bound;
   for (;;) {
      uint64_t epoch=p->event.ops->snapshot(p->event.owner);
      VkResult result=retire_reader(p);
      if (result<0) return result;
      if (receipt<=p->completed) return VK_SUCCESS;
      if (!timeout) return VK_NOT_READY;
      uint64_t now=os_time_get_nano();
      if (now>=deadline) {
         if (bound==UINT64_C(2000000000)) {p->failed=true;return VK_ERROR_DEVICE_LOST;}
         return VK_TIMEOUT;
      }
      p->event.ops->wait(p->event.owner,epoch,deadline);
   }
}
static VkResult prepare_destroy(void *context)
{
   struct presenter *p=context;
   if (p->failed) return VK_ERROR_DEVICE_LOST;
   VkResult result=p->scene?aluminos_nvk_scene_retire(p->scene):VK_SUCCESS;
   if (result!=VK_SUCCESS) {p->failed=true;return result;}
   result=retire_reader(p);
   if (result!=VK_SUCCESS) {p->failed=true;return result;}
   p->completed=p->submitted;p->flip_pending=false;
   return VK_SUCCESS;
}
static VkResult wait_output(struct presenter *p)
{
   /* One scene command buffer and two native scanout buffers. Keep the wait
    * here on QueuePresent's externally synchronized queue, never in poll().
    * GPU-read completion and display retirement remain separate events. */
   int64_t deadline=os_time_get_nano()+INT64_C(2000000000);
   for (;;) {
      uint64_t epoch=p->event.ops->snapshot(p->event.owner);
      VkResult result=retire_reader(p);
      if (result<0) return result;
      if (result==VK_SUCCESS && p->flip_pending) {
         uint64_t stamp;
         result=aluminos_nvk_scene_poll_output(p->scene,p->output,&stamp);
         if (result==VK_SUCCESS) {p->flip_pending=false;p->presented=p->submitted;}
      }
      if (result==VK_SUCCESS) return result;
      if (result!=VK_NOT_READY || os_time_get_nano()>=deadline) {
         p->failed=true;return VK_ERROR_DEVICE_LOST;
      }
      uint64_t now=os_time_get_nano();
      uint64_t check=now+UINT64_C(100000000);
      p->event.ops->wait(p->event.owner,epoch,check<(uint64_t)deadline?check:(uint64_t)deadline);
   }
}
/* The dispatch mutex serializes this scene's single command buffer with submit. */
static VkResult wait_presented(void *context,uint64_t receipt,uint64_t timeout)
{
   struct presenter *p=context;
   if (!receipt || receipt>p->submitted) return VK_ERROR_INITIALIZATION_FAILED;
   uint64_t end=os_time_get_nano()+(timeout<UINT64_C(100000000)?timeout:UINT64_C(100000000));
   while (receipt>p->presented) {
      uint64_t epoch=p->event.ops->snapshot(p->event.owner);
      VkResult result=retire_reader(p);
      if (result==VK_SUCCESS && p->flip_pending) {
         uint64_t stamp;
         result=aluminos_nvk_scene_poll_output(p->scene,p->output,&stamp);
         if (result==VK_SUCCESS) {p->flip_pending=false;p->presented=p->submitted;break;}
      }
      if (result<0) return result;
      if (!timeout || (uint64_t)os_time_get_nano()>=end) return VK_NOT_READY;
      p->event.ops->wait(p->event.owner,epoch,end);
   }
   return VK_SUCCESS;
}
static VkResult submit(void *context,VkQueue queue,VkImage image,uint64_t *receipt)
{
   struct presenter *p=context;
   if(p->failed) return VK_ERROR_DEVICE_LOST;
   if(vk_queue_from_handle(queue)->base.device!=&nvk_device_from_handle(p->device)->vk ||
      (p->queue && p->queue!=queue)) return VK_ERROR_INITIALIZATION_FAILED;
   VkResult result;
   if (!p->scene) {
      result=aluminos_nvk_scene_create_on_device(p->device,queue,&p->scene);
      if (result!=VK_SUCCESS) return result;
      p->queue=queue;
   }
   result=wait_output(p);
   if (result!=VK_SUCCESS) return result;
   result=aluminos_nvk_scene_import_present(p->scene,image,p->output,&p->surface);
   if(result!=VK_SUCCESS)return result;
   result=aluminos_nvk_scene_begin_output_mode(p->scene,p->output,p->mode);
   struct aluminos_nvk_scene_draw draw={.surface=p->surface,.width=p->extent.width,.height=p->extent.height,.color={1,1,1,1}};
   if(result==VK_SUCCESS)result=aluminos_nvk_scene_submit(p->scene,&draw,1);
   if(result!=VK_SUCCESS){p->failed=true;return result;}
   p->flip_pending=true;
   *receipt=++p->submitted;
   return VK_SUCCESS;
}
static VkResult disconnect(void *context)
{
   struct presenter *p=context;
   VkResult result=prepare_destroy(p);
   if(result!=VK_SUCCESS)return result; /* Retain presenter and native claim. */
   if(p->scene) {
      result=aluminos_nvk_scene_destroy(p->scene);
      if(result!=VK_SUCCESS){p->failed=true;return result;}
   }
   p->event.ops->release(p->event.owner);
   free(p);return VK_SUCCESS;
}
VkResult aluminos_nvk_wsi_presenter(VkDevice device,uint32_t output,
   const VkSwapchainCreateInfoKHR *info,struct aluminos_wsi_consumer *consumer)
{
   if(!device || !info || !consumer)return VK_ERROR_INITIALIZATION_FAILED;
   *consumer=(struct aluminos_wsi_consumer){0};
   struct aluminos_nvk_scanout_info mode;
   VkResult result=aluminos_nvk_present_output_info(device,output,&mode);
   if(result!=VK_SUCCESS)return result;
   /* This adapter owns a complete output. Desktop window placement is a
    * different owner contract; never silently stretch a window over a monitor. */
   if(info->imageExtent.width!=mode.width || info->imageExtent.height!=mode.height)return VK_ERROR_OUT_OF_DATE_KHR;
   if(info->imageFormat==VK_FORMAT_B8G8R8A8_UNORM)
      return aluminos_nvk_wsi_direct(device,output,info,consumer);
   struct presenter *p=calloc(1,sizeof(*p));
   if(!p)return VK_ERROR_OUT_OF_HOST_MEMORY;
   result=aluminos_nvk_completion_acquire(nvk_device_from_handle(device)->nvkmd,&p->event);
   if(result!=VK_SUCCESS){free(p);return result;}
   p->device=device;p->output=output;p->extent=info->imageExtent;p->mode=info->presentMode;
   *consumer=(struct aluminos_wsi_consumer){.context=p,.submit=submit,.poll=poll,.disconnect=disconnect,.wait_retired=wait_retired,.wait_presented=wait_presented,.serialize_present_wait=true,.prepare_destroy=prepare_destroy};
   return VK_SUCCESS;
}

/* Qualification shares the real application queue and optimal-tiled image
 * path. Readback is confined to this test, never used by presentation. */
bool aluminos_nvk_wsi_presenter_qualify(VkDevice device,VkQueue queue)
{
   struct vk_device_dispatch_table *vk=&nvk_device_from_handle(device)->vk.dispatch_table;
   struct aluminos_nvk_scanout_info mode;
   if(aluminos_nvk_present_output_info(device,0,&mode)!=VK_SUCCESS)return false;
   struct aluminos_wsi_consumer consumer={0};
   VkSwapchainCreateInfoKHR info={.sType=VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR,
      .imageExtent={mode.width,mode.height},.presentMode=VK_PRESENT_MODE_FIFO_KHR};
   if(aluminos_nvk_wsi_presenter(device,0,&info,&consumer)!=VK_SUCCESS)return false;
   VkImage images[2]={VK_NULL_HANDLE,VK_NULL_HANDLE};
   VkDeviceMemory memories[2]={VK_NULL_HANDLE,VK_NULL_HANDLE};
   VkCommandPool pool=VK_NULL_HANDLE;VkCommandBuffer command=VK_NULL_HANDLE;
   unsigned char *pixels=NULL;
   bool ok=false;
#define CHECK(call) do {if((call)!=VK_SUCCESS)goto done;}while(0)
   VkImageCreateInfo create={.sType=VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,.imageType=VK_IMAGE_TYPE_2D,
      .format=VK_FORMAT_B8G8R8A8_UNORM,.extent={mode.width,mode.height,1},.mipLevels=1,.arrayLayers=1,
      .samples=VK_SAMPLE_COUNT_1_BIT,.tiling=VK_IMAGE_TILING_OPTIMAL,
      .usage=VK_IMAGE_USAGE_SAMPLED_BIT|VK_IMAGE_USAGE_TRANSFER_SRC_BIT|VK_IMAGE_USAGE_TRANSFER_DST_BIT,
      .sharingMode=VK_SHARING_MODE_EXCLUSIVE};
   CHECK(aluminos_nvk_swapchain_image_create(device,&create,&images[0],&memories[0]));
   create.format=VK_FORMAT_R8G8B8A8_UNORM;
   CHECK(aluminos_nvk_swapchain_image_create(device,&create,&images[1],&memories[1]));
   VkCommandPoolCreateInfo pool_info={.sType=VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
      .flags=VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT,.queueFamilyIndex=0};
   CHECK(vk->CreateCommandPool(device,&pool_info,NULL,&pool));
   VkCommandBufferAllocateInfo allocation={.sType=VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
      .commandPool=pool,.level=VK_COMMAND_BUFFER_LEVEL_PRIMARY,.commandBufferCount=1};
   CHECK(vk->AllocateCommandBuffers(device,&allocation,&command));
   size_t stride=(size_t)mode.width*4,bytes=stride*mode.height;
   pixels=malloc(bytes);if(!pixels)goto done;
   /* BGRA exercises direct copy; RGBA exercises the conversion compositor. */
   for(unsigned cycle=0;cycle<6;cycle++) {
      VkImage image=images[cycle/3];unsigned color_index=cycle%3;
      CHECK(vk->ResetCommandBuffer(command,0));
      VkCommandBufferBeginInfo begin={.sType=VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
      CHECK(vk->BeginCommandBuffer(command,&begin));
      VkImageMemoryBarrier barrier={.sType=VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
         .oldLayout=color_index?VK_IMAGE_LAYOUT_PRESENT_SRC_KHR:VK_IMAGE_LAYOUT_UNDEFINED,
         .newLayout=VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,.srcAccessMask=VK_ACCESS_MEMORY_READ_BIT,
         .dstAccessMask=VK_ACCESS_TRANSFER_WRITE_BIT,.srcQueueFamilyIndex=VK_QUEUE_FAMILY_IGNORED,
         .dstQueueFamilyIndex=VK_QUEUE_FAMILY_IGNORED,.image=image,.subresourceRange={VK_IMAGE_ASPECT_COLOR_BIT,0,1,0,1}};
      vk->CmdPipelineBarrier(command,VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,VK_PIPELINE_STAGE_TRANSFER_BIT,0,0,NULL,0,NULL,1,&barrier);
      VkClearColorValue color={.float32={color_index==0,color_index==1,color_index==2,1}};
      vk->CmdClearColorImage(command,image,VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,&color,1,&barrier.subresourceRange);
      barrier.oldLayout=VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;barrier.newLayout=VK_IMAGE_LAYOUT_PRESENT_SRC_KHR;
      barrier.srcAccessMask=VK_ACCESS_TRANSFER_WRITE_BIT;barrier.dstAccessMask=VK_ACCESS_MEMORY_READ_BIT;
      vk->CmdPipelineBarrier(command,VK_PIPELINE_STAGE_TRANSFER_BIT,VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,0,0,NULL,0,NULL,1,&barrier);
      CHECK(vk->EndCommandBuffer(command));
      VkSubmitInfo render={.sType=VK_STRUCTURE_TYPE_SUBMIT_INFO,.commandBufferCount=1,.pCommandBuffers=&command};
      CHECK(vk->QueueSubmit(queue,1,&render,VK_NULL_HANDLE));
      uint64_t receipt=0;
      CHECK(consumer.submit(consumer.context,queue,image,&receipt));
      if(receipt!=cycle+1)goto done;
      CHECK(wait_output(consumer.context));
      CHECK(consumer.poll(consumer.context,receipt));
      struct presenter *p=consumer.context;
      CHECK(aluminos_nvk_scene_readback(p->scene,pixels,bytes,stride));
      for(size_t i=0;i<bytes;i+=4)
         if(pixels[i]!=(color_index==2?255:0) || pixels[i+1]!=(color_index==1?255:0) ||
            pixels[i+2]!=(color_index==0?255:0) || pixels[i+3]!=255)goto done;
   }
   ok=true;
done:
   (void)vk->QueueWaitIdle(queue);
   consumer.disconnect(consumer.context);
   if(pool)vk->DestroyCommandPool(device,pool,NULL);
   for(unsigned i=0;i<2;i++)if(images[i])aluminos_nvk_swapchain_image_destroy(device,images[i],memories[i]);
   free(pixels);return ok;
#undef CHECK
}
