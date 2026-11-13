/* SPDX-License-Identifier: MIT */
#include "nvk_native.h"
#include "nvk_native_video.h"
#include "nvk_device.h"
#include "nvk_entrypoints.h"
#include "fixtures/h264-red-128.h"
#include <stdio.h>
#include <string.h>

static VkResult video_memory(struct vk_device_dispatch_table *vk, VkDevice dev,
   const VkPhysicalDeviceMemoryProperties *heaps, const VkMemoryRequirements *req,
   VkMemoryPropertyFlags flags, VkImage dedicated_image, VkDeviceMemory *out)
{
   for (uint32_t i=0;i<heaps->memoryTypeCount;i++) {
      if (!(req->memoryTypeBits & (1u<<i)) || (heaps->memoryTypes[i].propertyFlags & flags)!=flags) continue;
      VkMemoryDedicatedAllocateInfo dedicated={.sType=VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO,.image=dedicated_image};
      VkMemoryAllocateInfo a={.sType=VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,.pNext=dedicated_image?&dedicated:NULL,.allocationSize=req->size,.memoryTypeIndex=i};
      return vk->AllocateMemory(dev,&a,NULL,out);
   }
   return VK_ERROR_FEATURE_NOT_PRESENT;
}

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
   VkVideoDecodeH264ProfileInfoKHR h264={.sType=VK_STRUCTURE_TYPE_VIDEO_DECODE_H264_PROFILE_INFO_KHR,
      .stdProfileIdc=STD_VIDEO_H264_PROFILE_IDC_BASELINE,
      .pictureLayout=VK_VIDEO_DECODE_H264_PICTURE_LAYOUT_PROGRESSIVE_KHR};
   VkVideoProfileInfoKHR profile={.sType=VK_STRUCTURE_TYPE_VIDEO_PROFILE_INFO_KHR,.pNext=&h264,
      .videoCodecOperation=VK_VIDEO_CODEC_OPERATION_DECODE_H264_BIT_KHR,
      .chromaSubsampling=VK_VIDEO_CHROMA_SUBSAMPLING_420_BIT_KHR,
      .lumaBitDepth=VK_VIDEO_COMPONENT_BIT_DEPTH_8_BIT_KHR,.chromaBitDepth=VK_VIDEO_COMPONENT_BIT_DEPTH_8_BIT_KHR};
   VkVideoProfileListInfoKHR profiles={.sType=VK_STRUCTURE_TYPE_VIDEO_PROFILE_LIST_INFO_KHR,.profileCount=1,.pProfiles=&profile};
   VkVideoDecodeH264CapabilitiesKHR h264caps={.sType=VK_STRUCTURE_TYPE_VIDEO_DECODE_H264_CAPABILITIES_KHR};
   VkVideoDecodeCapabilitiesKHR decodecaps={.sType=VK_STRUCTURE_TYPE_VIDEO_DECODE_CAPABILITIES_KHR,.pNext=&h264caps};
   VkVideoCapabilitiesKHR caps={.sType=VK_STRUCTURE_TYPE_VIDEO_CAPABILITIES_KHR,.pNext=&decodecaps};
   VkResult result=nvk_GetPhysicalDeviceVideoCapabilitiesKHR(physical,&profile,&caps);
   if (result!=VK_SUCCESS) {fprintf(stderr,"NVK video capabilities failed: %d\n",result);return false;}
   if (!(decodecaps.flags & VK_VIDEO_DECODE_CAPABILITY_DPB_AND_OUTPUT_COINCIDE_BIT_KHR) ||
       caps.minCodedExtent.width>128 || caps.minCodedExtent.height>128 ||
       caps.maxCodedExtent.width<128 || caps.maxCodedExtent.height<128) return false;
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
   fprintf(stderr,"NVK video queues=%u graphics=%u decode=%u min=%ux%u max=%ux%u\n",count,graphics_family,video_family,
      caps.minCodedExtent.width,caps.minCodedExtent.height,caps.maxCodedExtent.width,caps.maxCodedExtent.height);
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
   VkVideoSessionKHR session=VK_NULL_HANDLE;
   VkVideoSessionParametersKHR parameters=VK_NULL_HANDLE;
   VkDeviceMemory session_memory[16]={0},buffer_memory[2]={0},image_memory=VK_NULL_HANDLE;
   VkBuffer buffers[2]={0};void *maps[2]={0};
   VkDeviceSize image_allocation_size=0;
   VkImage image=VK_NULL_HANDLE;VkImageView view=VK_NULL_HANDLE;
   VkCommandPool pools[2]={0};VkCommandBuffer cmds[2]={0};VkFence fences[2]={0};
   bool ok=false;
#define CHECK(call) do {result=(call);if(result!=VK_SUCCESS){fprintf(stderr,"NVK video " #call " failed: %d\n",result);goto finish;}}while(0)
   VkVideoSessionCreateInfoKHR sc={.sType=VK_STRUCTURE_TYPE_VIDEO_SESSION_CREATE_INFO_KHR,.queueFamilyIndex=video_family,
      .pVideoProfile=&profile,.pictureFormat=VK_FORMAT_G8_B8R8_2PLANE_420_UNORM,.maxCodedExtent={128,128},
      .referencePictureFormat=VK_FORMAT_G8_B8R8_2PLANE_420_UNORM,.maxDpbSlots=1,.maxActiveReferencePictures=0,
      .pStdHeaderVersion=&caps.stdHeaderVersion};
   CHECK(vk->CreateVideoSessionKHR(dev,&sc,NULL,&session));
   uint32_t memory_count=0;
   CHECK(vk->GetVideoSessionMemoryRequirementsKHR(dev,session,&memory_count,NULL));
   if (memory_count>16) goto finish;
   VkVideoSessionMemoryRequirementsKHR reqs[16];VkBindVideoSessionMemoryInfoKHR bindings[16];
   for (uint32_t i=0;i<memory_count;i++) reqs[i]=(VkVideoSessionMemoryRequirementsKHR){.sType=VK_STRUCTURE_TYPE_VIDEO_SESSION_MEMORY_REQUIREMENTS_KHR};
   CHECK(vk->GetVideoSessionMemoryRequirementsKHR(dev,session,&memory_count,reqs));
   for (uint32_t i=0;i<memory_count;i++) {
      CHECK(video_memory(vk,dev,heaps,&reqs[i].memoryRequirements,VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,VK_NULL_HANDLE,&session_memory[i]));
      bindings[i]=(VkBindVideoSessionMemoryInfoKHR){.sType=VK_STRUCTURE_TYPE_BIND_VIDEO_SESSION_MEMORY_INFO_KHR,
         .memoryBindIndex=reqs[i].memoryBindIndex,.memory=session_memory[i],.memorySize=reqs[i].memoryRequirements.size};
   }
   CHECK(vk->BindVideoSessionMemoryKHR(dev,session,memory_count,bindings));
   StdVideoH264SequenceParameterSet sps={.flags={.constraint_set0_flag=1,.constraint_set1_flag=1,.frame_mbs_only_flag=1,.direct_8x8_inference_flag=1},
      .profile_idc=STD_VIDEO_H264_PROFILE_IDC_BASELINE,.level_idc=STD_VIDEO_H264_LEVEL_IDC_3_0,
      .chroma_format_idc=STD_VIDEO_H264_CHROMA_FORMAT_IDC_420,.pic_order_cnt_type=STD_VIDEO_H264_POC_TYPE_2,
      .pic_width_in_mbs_minus1=7,.pic_height_in_map_units_minus1=7};
   StdVideoH264PictureParameterSet pps={.flags={.deblocking_filter_control_present_flag=1},
      .pic_init_qp_minus26=-3,.chroma_qp_index_offset=-2,.second_chroma_qp_index_offset=-2};
   VkVideoDecodeH264SessionParametersAddInfoKHR add={.sType=VK_STRUCTURE_TYPE_VIDEO_DECODE_H264_SESSION_PARAMETERS_ADD_INFO_KHR,
      .stdSPSCount=1,.pStdSPSs=&sps,.stdPPSCount=1,.pStdPPSs=&pps};
   VkVideoDecodeH264SessionParametersCreateInfoKHR hc={.sType=VK_STRUCTURE_TYPE_VIDEO_DECODE_H264_SESSION_PARAMETERS_CREATE_INFO_KHR,
      .maxStdSPSCount=1,.maxStdPPSCount=1,.pParametersAddInfo=&add};
   VkVideoSessionParametersCreateInfoKHR pc={.sType=VK_STRUCTURE_TYPE_VIDEO_SESSION_PARAMETERS_CREATE_INFO_KHR,.pNext=&hc,.videoSession=session};
   CHECK(vk->CreateVideoSessionParametersKHR(dev,&pc,NULL,&parameters));
   uint64_t alignment=caps.minBitstreamBufferSizeAlignment;
   if (!alignment || alignment>65536) goto finish;
   uint64_t stream_size=(sizeof(h264_red_128)+alignment-1)/alignment*alignment;
   for (unsigned i=0;i<2;i++) {
      VkBufferCreateInfo bc={.sType=VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,.pNext=i?NULL:&profiles,
         .size=i?24576:stream_size,.usage=i?VK_BUFFER_USAGE_TRANSFER_DST_BIT:VK_BUFFER_USAGE_VIDEO_DECODE_SRC_BIT_KHR};
      CHECK(vk->CreateBuffer(dev,&bc,NULL,&buffers[i]));
      VkMemoryRequirements mr;vk->GetBufferMemoryRequirements(dev,buffers[i],&mr);
      CHECK(video_memory(vk,dev,heaps,&mr,VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT|VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,VK_NULL_HANDLE,&buffer_memory[i]));
      CHECK(vk->BindBufferMemory(dev,buffers[i],buffer_memory[i],0));
      CHECK(vk->MapMemory(dev,buffer_memory[i],0,VK_WHOLE_SIZE,0,&maps[i]));
      memset(maps[i],0,i?24576:stream_size);
   }
   memcpy(maps[0],h264_red_128,sizeof(h264_red_128));
   uint32_t sharing[2]={graphics_family,video_family};
   VkImageCreateInfo ic={.sType=VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,.pNext=&profiles,.imageType=VK_IMAGE_TYPE_2D,
      .format=VK_FORMAT_G8_B8R8_2PLANE_420_UNORM,.extent={128,128,1},.mipLevels=1,.arrayLayers=1,.samples=VK_SAMPLE_COUNT_1_BIT,
      .tiling=VK_IMAGE_TILING_OPTIMAL,.usage=VK_IMAGE_USAGE_VIDEO_DECODE_DST_BIT_KHR|VK_IMAGE_USAGE_VIDEO_DECODE_DPB_BIT_KHR|VK_IMAGE_USAGE_TRANSFER_SRC_BIT|VK_IMAGE_USAGE_TRANSFER_DST_BIT|VK_IMAGE_USAGE_SAMPLED_BIT,
      .sharingMode=VK_SHARING_MODE_CONCURRENT,.queueFamilyIndexCount=2,.pQueueFamilyIndices=sharing};
   CHECK(vk->CreateImage(dev,&ic,NULL,&image));
   VkMemoryRequirements mr;vk->GetImageMemoryRequirements(dev,image,&mr);
   image_allocation_size=mr.size;
   CHECK(video_memory(vk,dev,heaps,&mr,VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,image,&image_memory));
   CHECK(vk->BindImageMemory(dev,image,image_memory,0));
   VkImageViewCreateInfo vc={.sType=VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,.image=image,.viewType=VK_IMAGE_VIEW_TYPE_2D,
      .format=ic.format,.subresourceRange={VK_IMAGE_ASPECT_COLOR_BIT,0,1,0,1}};
   CHECK(vk->CreateImageView(dev,&vc,NULL,&view));
   for (unsigned i=0;i<2;i++) {
      VkCommandPoolCreateInfo cp={.sType=VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,.queueFamilyIndex=i?graphics_family:video_family};
      CHECK(vk->CreateCommandPool(dev,&cp,NULL,&pools[i]));
      VkCommandBufferAllocateInfo ca={.sType=VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,.commandPool=pools[i],.level=VK_COMMAND_BUFFER_LEVEL_PRIMARY,.commandBufferCount=1};
      CHECK(vk->AllocateCommandBuffers(dev,&ca,&cmds[i]));
      VkFenceCreateInfo fc={.sType=VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};CHECK(vk->CreateFence(dev,&fc,NULL,&fences[i]));
   }
   VkCommandBufferBeginInfo cb={.sType=VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,.flags=VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT};
   CHECK(vk->BeginCommandBuffer(cmds[0],&cb));
   VkImageMemoryBarrier2 barrier={.sType=VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2,.dstStageMask=VK_PIPELINE_STAGE_2_VIDEO_DECODE_BIT_KHR,
      .dstAccessMask=VK_ACCESS_2_VIDEO_DECODE_WRITE_BIT_KHR,.oldLayout=VK_IMAGE_LAYOUT_UNDEFINED,.newLayout=VK_IMAGE_LAYOUT_VIDEO_DECODE_DPB_KHR,
      .srcQueueFamilyIndex=VK_QUEUE_FAMILY_IGNORED,.dstQueueFamilyIndex=VK_QUEUE_FAMILY_IGNORED,
      .image=image,.subresourceRange={VK_IMAGE_ASPECT_COLOR_BIT,0,1,0,1}};
   VkDependencyInfo dependency={.sType=VK_STRUCTURE_TYPE_DEPENDENCY_INFO,.imageMemoryBarrierCount=1,.pImageMemoryBarriers=&barrier};
   vk->CmdPipelineBarrier2(cmds[0],&dependency);
   VkVideoPictureResourceInfoKHR picture={.sType=VK_STRUCTURE_TYPE_VIDEO_PICTURE_RESOURCE_INFO_KHR,.codedExtent={128,128},.imageViewBinding=view};
   StdVideoDecodeH264ReferenceInfo reference={0};
   VkVideoDecodeH264DpbSlotInfoKHR slot_info={.sType=VK_STRUCTURE_TYPE_VIDEO_DECODE_H264_DPB_SLOT_INFO_KHR,.pStdReferenceInfo=&reference};
   VkVideoReferenceSlotInfoKHR slot={.sType=VK_STRUCTURE_TYPE_VIDEO_REFERENCE_SLOT_INFO_KHR,.pNext=&slot_info,.slotIndex=-1,.pPictureResource=&picture};
   VkVideoBeginCodingInfoKHR begin={.sType=VK_STRUCTURE_TYPE_VIDEO_BEGIN_CODING_INFO_KHR,.videoSession=session,.videoSessionParameters=parameters,
      .referenceSlotCount=1,.pReferenceSlots=&slot};
   vk->CmdBeginVideoCodingKHR(cmds[0],&begin);
   VkVideoCodingControlInfoKHR control={.sType=VK_STRUCTURE_TYPE_VIDEO_CODING_CONTROL_INFO_KHR,.flags=VK_VIDEO_CODING_CONTROL_RESET_BIT_KHR};
   vk->CmdControlVideoCodingKHR(cmds[0],&control);
   StdVideoDecodeH264PictureInfo pi={.flags={.is_intra=1,.IdrPicFlag=1,.is_reference=1}};
   uint32_t slice_offset=0;
   VkVideoDecodeH264PictureInfoKHR hi={.sType=VK_STRUCTURE_TYPE_VIDEO_DECODE_H264_PICTURE_INFO_KHR,.pStdPictureInfo=&pi,.sliceCount=1,.pSliceOffsets=&slice_offset};
   slot.slotIndex=0;
   VkVideoDecodeInfoKHR decode={.sType=VK_STRUCTURE_TYPE_VIDEO_DECODE_INFO_KHR,.pNext=&hi,.srcBuffer=buffers[0],.srcBufferRange=stream_size,
      .dstPictureResource=picture,.pSetupReferenceSlot=&slot};
   vk->CmdDecodeVideoKHR(cmds[0],&decode);
   VkVideoEndCodingInfoKHR end={.sType=VK_STRUCTURE_TYPE_VIDEO_END_CODING_INFO_KHR};vk->CmdEndVideoCodingKHR(cmds[0],&end);
   barrier.srcStageMask=VK_PIPELINE_STAGE_2_VIDEO_DECODE_BIT_KHR;barrier.srcAccessMask=VK_ACCESS_2_VIDEO_DECODE_WRITE_BIT_KHR;
   barrier.dstStageMask=0;barrier.dstAccessMask=0;barrier.oldLayout=VK_IMAGE_LAYOUT_VIDEO_DECODE_DPB_KHR;barrier.newLayout=VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
   vk->CmdPipelineBarrier2(cmds[0],&dependency);
   CHECK(vk->EndCommandBuffer(cmds[0]));
   VkSubmitInfo submit={.sType=VK_STRUCTURE_TYPE_SUBMIT_INFO,.commandBufferCount=1,.pCommandBuffers=&cmds[0]};
   CHECK(vk->QueueSubmit(video,1,&submit,fences[0]));CHECK(vk->WaitForFences(dev,1,&fences[0],VK_TRUE,2000000000ull));
   CHECK(vk->BeginCommandBuffer(cmds[1],&cb));
   barrier.srcStageMask=0;barrier.srcAccessMask=0;barrier.dstStageMask=VK_PIPELINE_STAGE_2_TRANSFER_BIT;barrier.dstAccessMask=VK_ACCESS_2_TRANSFER_READ_BIT;
   barrier.oldLayout=barrier.newLayout;vk->CmdPipelineBarrier2(cmds[1],&dependency);
   VkBufferImageCopy copies[2]={
      {.imageSubresource={VK_IMAGE_ASPECT_PLANE_0_BIT,0,0,1},.imageExtent={128,128,1}},
      {.bufferOffset=16384,.imageSubresource={VK_IMAGE_ASPECT_PLANE_1_BIT,0,0,1},.imageExtent={64,64,1}}};
   vk->CmdCopyImageToBuffer(cmds[1],image,VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,buffers[1],2,copies);
   VkMemoryBarrier host={.sType=VK_STRUCTURE_TYPE_MEMORY_BARRIER,.srcAccessMask=VK_ACCESS_TRANSFER_WRITE_BIT,.dstAccessMask=VK_ACCESS_HOST_READ_BIT};
   vk->CmdPipelineBarrier(cmds[1],VK_PIPELINE_STAGE_TRANSFER_BIT,VK_PIPELINE_STAGE_HOST_BIT,0,1,&host,0,NULL,0,NULL);
   CHECK(vk->EndCommandBuffer(cmds[1]));submit.pCommandBuffers=&cmds[1];
   CHECK(vk->QueueSubmit(gr,1,&submit,fences[1]));CHECK(vk->WaitForFences(dev,1,&fences[1],VK_TRUE,2000000000ull));
   for (unsigned i=0;i<24576;i++) {
      unsigned expected=i<16384?81:((i-16384)&1)?240:90;
      if (((unsigned char *)maps[1])[i]!=expected) {fprintf(stderr,"NVK video pixel %u actual=%u expected=%u\n",i,((unsigned char *)maps[1])[i],expected);goto finish;}
   }
   if (sample) {
      CHECK(vk->ResetCommandPool(dev,pools[1],0));
      CHECK(vk->ResetFences(dev,1,&fences[1]));
      CHECK(vk->BeginCommandBuffer(cmds[1],&cb));
      barrier.srcStageMask=VK_PIPELINE_STAGE_2_TRANSFER_BIT;barrier.srcAccessMask=VK_ACCESS_2_TRANSFER_READ_BIT;
      barrier.dstStageMask=VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT;barrier.dstAccessMask=VK_ACCESS_2_SHADER_SAMPLED_READ_BIT;
      barrier.oldLayout=VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;barrier.newLayout=VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
      vk->CmdPipelineBarrier2(cmds[1],&dependency);
      CHECK(vk->EndCommandBuffer(cmds[1]));
      CHECK(vk->QueueSubmit(gr,1,&submit,fences[1]));CHECK(vk->WaitForFences(dev,1,&fences[1],VK_TRUE,2000000000ull));
      VkFormatProperties2 properties={.sType=VK_STRUCTURE_TYPE_FORMAT_PROPERTIES_2};
      nvk_GetPhysicalDeviceFormatProperties2(physical,ic.format,&properties);
      struct aluminos_nvk_video_image sampled={image,image_memory,image_allocation_size,ic.format,properties.formatProperties.optimalTilingFeatures,ic.usage};
      if (!sample(sample_owner,&sampled)) goto finish;
   }
   if (!shared) fprintf(stderr,"AluminOS: MESA H264 decode=nvk-nvdec extent=128x128 planes=NV12 bytes=24576 pixels=verified\n");
   ok=true;
finish:
   /* Device loss remains terminal in the backend; teardown cannot recycle its backing. */
   if (vk->DeviceWaitIdle(dev)!=VK_SUCCESS) ok=false;
   for(unsigned i=0;i<2;i++){if(fences[i])vk->DestroyFence(dev,fences[i],NULL);if(pools[i])vk->DestroyCommandPool(dev,pools[i],NULL);}
   if(view)vk->DestroyImageView(dev,view,NULL);if(image)vk->DestroyImage(dev,image,NULL);if(image_memory)vk->FreeMemory(dev,image_memory,NULL);
   for(unsigned i=0;i<2;i++){if(maps[i])vk->UnmapMemory(dev,buffer_memory[i]);if(buffers[i])vk->DestroyBuffer(dev,buffers[i],NULL);if(buffer_memory[i])vk->FreeMemory(dev,buffer_memory[i],NULL);}
   if(parameters)vk->DestroyVideoSessionParametersKHR(dev,parameters,NULL);if(session)vk->DestroyVideoSessionKHR(dev,session,NULL);
   for(unsigned i=0;i<16;i++)if(session_memory[i])vk->FreeMemory(dev,session_memory[i],NULL);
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
