/* SPDX-License-Identifier: MIT */
#include "nvk_native.h"
#include "nvk_native_video.h"
#include "nvk_device.h"
#include "nvk_entrypoints.h"
#include "native_video_qualification.h"

static bool video_timeline(struct vk_device_dispatch_table *vk,VkDevice dev,VkQueue gr,VkQueue video)
{
   VkSemaphore sem[2]={0};
   VkSemaphoreTypeCreateInfo type={.sType=VK_STRUCTURE_TYPE_SEMAPHORE_TYPE_CREATE_INFO,.semaphoreType=VK_SEMAPHORE_TYPE_TIMELINE};
   VkSemaphoreCreateInfo create={.sType=VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO,.pNext=&type};
   bool ok=false,queued=false,producer=false;
   uint64_t value=UINT64_C(0x100000009),completed=0;
   VkSemaphoreSignalInfo release={.sType=VK_STRUCTURE_TYPE_SEMAPHORE_SIGNAL_INFO,.value=value};
   for(unsigned i=0;i<2;i++)if(vk->CreateSemaphore(dev,&create,NULL,&sem[i])!=VK_SUCCESS)goto done;
   release.semaphore=sem[0];
   VkPipelineStageFlags stage=VK_PIPELINE_STAGE_ALL_COMMANDS_BIT;
   VkTimelineSemaphoreSubmitInfo times={.sType=VK_STRUCTURE_TYPE_TIMELINE_SEMAPHORE_SUBMIT_INFO,
      .waitSemaphoreValueCount=1,.pWaitSemaphoreValues=&value,.signalSemaphoreValueCount=1,.pSignalSemaphoreValues=&value};
   VkSubmitInfo consumer={.sType=VK_STRUCTURE_TYPE_SUBMIT_INFO,.pNext=&times,
      .waitSemaphoreCount=1,.pWaitSemaphores=&sem[0],.pWaitDstStageMask=&stage,.signalSemaphoreCount=1,.pSignalSemaphores=&sem[1]};
   if(vk->QueueSubmit(video,1,&consumer,VK_NULL_HANDLE)!=VK_SUCCESS)goto done;
   queued=true;
   VkSemaphoreWaitInfo wait={.sType=VK_STRUCTURE_TYPE_SEMAPHORE_WAIT_INFO,.semaphoreCount=1,.pSemaphores=&sem[1],.pValues=&value};
   if(vk->WaitSemaphores(dev,&wait,0)!=VK_TIMEOUT)goto done;
   VkTimelineSemaphoreSubmitInfo signal_times={.sType=VK_STRUCTURE_TYPE_TIMELINE_SEMAPHORE_SUBMIT_INFO,
      .signalSemaphoreValueCount=1,.pSignalSemaphoreValues=&value};
   VkSubmitInfo signal={.sType=VK_STRUCTURE_TYPE_SUBMIT_INFO,.pNext=&signal_times,.signalSemaphoreCount=1,.pSignalSemaphores=&sem[0]};
   if(vk->QueueSubmit(gr,1,&signal,VK_NULL_HANDLE)!=VK_SUCCESS)goto done;
   producer=true;
   if(vk->WaitSemaphores(dev,&wait,UINT64_C(2000000000))!=VK_SUCCESS)goto done;
   if(vk->GetSemaphoreCounterValue(dev,sem[1],&completed)!=VK_SUCCESS || completed!=value)goto done;
   release.value=value+1;
   if(vk->SignalSemaphore(dev,&release)!=VK_SUCCESS)goto done;
   wait.pSemaphores=&sem[0];wait.pValues=&release.value;
   ok=vk->WaitSemaphores(dev,&wait,0)==VK_SUCCESS;
done:
   // Even an oracle failure must release a queued future wait before teardown.
   if(queued && !producer) (void)vk->SignalSemaphore(dev,&release);
   if(queued && vk->QueueWaitIdle(video)!=VK_SUCCESS)ok=false;
   if(producer && vk->QueueWaitIdle(gr)!=VK_SUCCESS)ok=false;
   for(unsigned i=0;i<2;i++)if(sem[i])vk->DestroySemaphore(dev,sem[i],NULL);
   if(ok)fprintf(stderr,"AluminOS: MESA video-sync timeline64=verified wait-before-signal=returned gr-to-nvdec=verified host-signal=verified\n");
   return ok;
}

/* A real Vulkan Video session, with CPU readback only for the pixel oracle. */
static bool video_qualification(VkPhysicalDevice physical,
   const VkPhysicalDeviceMemoryProperties *heaps,const struct aluminos_skia_context *shared,
   aluminos_nvk_video_sample sample,void *sample_owner)
{
   VkResult result;
   uint32_t count=0,video_family=UINT32_MAX,graphics_family=UINT32_MAX;
   nvk_GetPhysicalDeviceQueueFamilyProperties2(physical,&count,NULL);
   if (!count || count>16) return false;
   VkQueueFamilyProperties2 families[16];
   for (uint32_t i=0;i<count;i++) families[i]=(VkQueueFamilyProperties2){.sType=VK_STRUCTURE_TYPE_QUEUE_FAMILY_PROPERTIES_2};
   nvk_GetPhysicalDeviceQueueFamilyProperties2(physical,&count,families);
   for (uint32_t i=0;i<count;i++) {
      if (families[i].queueFamilyProperties.queueFlags & VK_QUEUE_VIDEO_DECODE_BIT_KHR) video_family=i;
      if (families[i].queueFamilyProperties.queueFlags & VK_QUEUE_GRAPHICS_BIT) graphics_family=i;
   }
   if (video_family==UINT32_MAX || graphics_family==UINT32_MAX || video_family==graphics_family) return false;
   float priority=1;
   VkDeviceQueueCreateInfo queues[2]={
      {.sType=VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,.queueFamilyIndex=graphics_family,.queueCount=1,.pQueuePriorities=&priority},
      {.sType=VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,.queueFamilyIndex=video_family,.queueCount=1,.pQueuePriorities=&priority}};
   const char *extensions[]={VK_KHR_VIDEO_QUEUE_EXTENSION_NAME,VK_KHR_VIDEO_DECODE_QUEUE_EXTENSION_NAME,
      VK_KHR_VIDEO_DECODE_H264_EXTENSION_NAME,VK_KHR_SYNCHRONIZATION_2_EXTENSION_NAME,VK_KHR_TIMELINE_SEMAPHORE_EXTENSION_NAME};
   VkPhysicalDeviceTimelineSemaphoreFeatures timeline={.sType=VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_TIMELINE_SEMAPHORE_FEATURES,.timelineSemaphore=VK_TRUE};
   VkPhysicalDeviceSynchronization2Features sync={.sType=VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SYNCHRONIZATION_2_FEATURES,.synchronization2=VK_TRUE,.pNext=&timeline};
   VkDeviceCreateInfo create={.sType=VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,.pNext=&sync,.queueCreateInfoCount=2,.pQueueCreateInfos=queues,
      .enabledExtensionCount=5,.ppEnabledExtensionNames=extensions};
   VkDevice dev=shared?shared->device:VK_NULL_HANDLE;
   result=shared?VK_SUCCESS:nvk_CreateDevice(physical,&create,NULL,&dev);
   if (result!=VK_SUCCESS) {fprintf(stderr,"NVK video device failed: %d\n",result);return false;}
   struct vk_device_dispatch_table *vk=&nvk_device_from_handle(dev)->vk.dispatch_table;
   VkQueue gr,video;vk->GetDeviceQueue(dev,graphics_family,0,&gr);vk->GetDeviceQueue(dev,video_family,0,&video);
   if(!shared && !video_timeline(vk,dev,gr,video)) {vk->DestroyDevice(dev,NULL);return false;}
   bool ok = qualify_h264_frame(vk,physical,dev,gr,video,graphics_family,video_family,heaps,
      nvk_GetPhysicalDeviceVideoCapabilitiesKHR,nvk_GetPhysicalDeviceFormatProperties2,sample,sample_owner);
   if (ok && !shared) fprintf(stderr,"AluminOS: MESA H264 decode=nvk-nvdec extent=128x128 planes=NV12 bytes=24576 pixels=verified\n");
   if (!shared) vk->DestroyDevice(dev,NULL);return ok;
#undef CHECK
}

bool aluminos_nvk_video_qualification(VkPhysicalDevice physical,const VkPhysicalDeviceMemoryProperties *heaps)
{
   return video_qualification(physical,heaps,NULL,NULL,NULL);
}
bool aluminos_nvk_video_sampling_qualification(const struct aluminos_skia_context *context,aluminos_nvk_video_sample sample,void *owner)
{
   if (!context || !context->sampler_ycbcr || !sample) return false;
   VkPhysicalDeviceMemoryProperties2 heaps={.sType=VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MEMORY_PROPERTIES_2};
   nvk_GetPhysicalDeviceMemoryProperties2(context->physical,&heaps);
   return video_qualification(context->physical,&heaps.memoryProperties,context,sample,owner);
}
