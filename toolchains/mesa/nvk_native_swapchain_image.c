/* SPDX-License-Identifier: MIT */
#include "nvk_native_swapchain.h"
#include "nvk_device.h"
#include "nvk_physical_device.h"

void aluminos_nvk_swapchain_image_destroy(VkDevice device, VkImage image, VkDeviceMemory memory)
{
   struct vk_device_dispatch_table *vk=&nvk_device_from_handle(device)->vk.dispatch_table;
   if (image) vk->DestroyImage(device,image,NULL);
   if (memory) vk->FreeMemory(device,memory,NULL);
}

VkResult aluminos_nvk_swapchain_image_create(VkDevice device, const VkImageCreateInfo *info,
                                            VkImage *out_image, VkDeviceMemory *out_memory)
{
   *out_image=VK_NULL_HANDLE; *out_memory=VK_NULL_HANDLE;
   struct nvk_device *dev=nvk_device_from_handle(device);
   struct nvk_physical_device *physical=nvk_device_physical_mut(dev);
   struct vk_device_dispatch_table *vk=&dev->vk.dispatch_table;
   VkImage image=VK_NULL_HANDLE;
   VkDeviceMemory memory=VK_NULL_HANDLE;
   VkResult result=vk->CreateImage(device,info,NULL,&image);
   if (result != VK_SUCCESS) return result;
   VkMemoryRequirements requirements;
   vk->GetImageMemoryRequirements(device,image,&requirements);
   uint32_t type=UINT32_MAX;
   for (uint32_t i=0;i<physical->mem_type_count;i++) {
      VkMemoryPropertyFlags flags=physical->mem_types[i].propertyFlags;
      if (!(requirements.memoryTypeBits & (1u<<i)) || !(flags & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT)) continue;
      if (type==UINT32_MAX) type=i;
      if (!(flags & VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT)) {type=i; break;}
   }
   if (type==UINT32_MAX) {result=VK_ERROR_FEATURE_NOT_PRESENT; goto fail;}
   VkMemoryDedicatedAllocateInfo dedicated={.sType=VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO,.image=image};
   VkMemoryAllocateInfo allocation={.sType=VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
                                    .pNext=&dedicated,.allocationSize=requirements.size,.memoryTypeIndex=type};
   result=vk->AllocateMemory(device,&allocation,NULL,&memory);
   if (result != VK_SUCCESS) goto fail;
   result=vk->BindImageMemory(device,image,memory,0);
   if (result != VK_SUCCESS) goto fail;
   *out_image=image; *out_memory=memory;
   return VK_SUCCESS;
fail:
   aluminos_nvk_swapchain_image_destroy(device,image,memory);
   return result;
}
