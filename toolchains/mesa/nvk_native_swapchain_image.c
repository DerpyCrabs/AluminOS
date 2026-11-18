/* SPDX-License-Identifier: MIT */
#include "nvk_native_swapchain.h"
#include "nvk_device.h"
#include "nvk_image.h"
#include "nvk_device_memory.h"
#include "nvk_native_memory.h"
#include "nvk_physical_device.h"

void aluminos_nvk_swapchain_image_destroy(VkDevice device, VkImage image, VkDeviceMemory memory)
{
   struct vk_device_dispatch_table *vk=&vk_device_from_handle(device)->dispatch_table;
   if (image) vk->DestroyImage(device,image,NULL);
   if (memory) vk->FreeMemory(device,memory,NULL);
}

static VkResult image_create(VkDevice device, const VkImageCreateInfo *info, bool scanout,
                             VkImage *out_image, VkDeviceMemory *out_memory)
{
   VkImage image=VK_NULL_HANDLE;
   *out_image=VK_NULL_HANDLE;
   *out_memory=VK_NULL_HANDLE;
   VkResult result=vk_device_from_handle(device)->dispatch_table.CreateImage(device,info,NULL,&image);
   if (result!=VK_SUCCESS) return result;
   result=aluminos_wsi_bind_image_memory(device,image,scanout,out_memory);
   if (result==VK_SUCCESS) *out_image=image;
   else aluminos_nvk_swapchain_image_destroy(device,image,VK_NULL_HANDLE);
   return result;
}

VkResult aluminos_wsi_bind_image_memory(VkDevice device,VkImage image,bool scanout,VkDeviceMemory *out_memory)
{
   struct vk_device *dev=vk_device_from_handle(device);
   struct vk_device_dispatch_table *vk=&dev->dispatch_table;
   VkPhysicalDeviceMemoryProperties memory_properties;
   dev->physical->dispatch_table.GetPhysicalDeviceMemoryProperties(
      vk_physical_device_to_handle(dev->physical), &memory_properties);
   VkDeviceMemory memory=VK_NULL_HANDLE;
   VkResult result;
   VkMemoryRequirements requirements;
   if (scanout) {
      VkMemoryDedicatedRequirements dedicated={.sType=VK_STRUCTURE_TYPE_MEMORY_DEDICATED_REQUIREMENTS};
      VkMemoryRequirements2 query={.sType=VK_STRUCTURE_TYPE_MEMORY_REQUIREMENTS_2,.pNext=&dedicated};
      VkImageMemoryRequirementsInfo2 request={.sType=VK_STRUCTURE_TYPE_IMAGE_MEMORY_REQUIREMENTS_INFO_2,.image=image};
      vk->GetImageMemoryRequirements2(device,&request,&query);
      if (dedicated.requiresDedicatedAllocation) {result=VK_ERROR_FORMAT_NOT_SUPPORTED;goto fail;}
      requirements=query.memoryRequirements;
   } else vk->GetImageMemoryRequirements(device,image,&requirements);
   uint32_t type=UINT32_MAX;
   for (uint32_t i=0;i<memory_properties.memoryTypeCount;i++) {
      VkMemoryPropertyFlags flags=memory_properties.memoryTypes[i].propertyFlags;
      if (!(requirements.memoryTypeBits & (1u<<i)) || !(flags & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT)) continue;
      if (type==UINT32_MAX) type=i;
      if (!(flags & VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT)) {type=i; break;}
   }
   if (type==UINT32_MAX) {result=VK_ERROR_FEATURE_NOT_PRESENT; goto fail;}
   VkMemoryDedicatedAllocateInfo dedicated={.sType=VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO,.image=image};
   VkMemoryAllocateInfo allocation={.sType=VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
                                    .pNext=scanout ? NULL : &dedicated,.allocationSize=requirements.size,.memoryTypeIndex=type};
   result=vk->AllocateMemory(device,&allocation,NULL,&memory);
   if (result != VK_SUCCESS) goto fail;
   result=vk->BindImageMemory(device,image,memory,0);
   if (result != VK_SUCCESS) goto fail;
   *out_memory=memory;
   return VK_SUCCESS;
fail:
   if (memory) vk->FreeMemory(device,memory,NULL);
   return result;
}

VkResult aluminos_nvk_swapchain_image_create(VkDevice device,const VkImageCreateInfo *info,VkImage *image,VkDeviceMemory *memory)
{
   return image_create(device,info,false,image,memory);
}
/* The display contract is uncompressed blocklinear. A regular allocation
 * binds NIL's generic PTE kind; a dedicated image allocation can select the
 * compressed kind. This policy applies only to display-owned swapchain images. */
VkResult aluminos_nvk_swapchain_image_create_scanout(VkDevice device,const VkImageCreateInfo *info,VkImage *image,VkDeviceMemory *memory)
{
   return image_create(device,info,true,image,memory);
}

/* Only images allocated and bound by the swapchain owner enter this path.
 * Layout comes from this image's NIL record, never from monitor-specific math. */
VkResult aluminos_nvk_swapchain_image_direct(VkDevice device,VkImage handle,VkDeviceMemory backing,uint32_t output,uint32_t *context)
{
   struct nvk_image *image=nvk_image_from_handle(handle);
   struct nvk_device_memory *memory=nvk_device_memory_from_handle(backing);
   struct vk_device *dev=&nvk_device_from_handle(device)->vk;
   if (!image || !memory || image->vk.base.device!=dev || memory->vk.base.device!=dev ||
       image->vk.format!=VK_FORMAT_B8G8R8A8_UNORM || image->vk.image_type!=VK_IMAGE_TYPE_2D ||
       image->vk.samples!=VK_SAMPLE_COUNT_1_BIT || image->vk.mip_levels!=1 || image->vk.array_layers!=1 ||
       image->plane_count!=1 || image->is_compressed || image->planes[0].plane_offset_B)
      return VK_ERROR_FORMAT_NOT_SUPPORTED;
   const struct nil_image *nil=&image->planes[0].nil;
   const struct nil_image_level *level=&nil->levels[0];
   if (nil->pte_kind!=6 || level->offset_B || level->tiling.gob_type!=NIL_GOB_TYPE_TURING_COLOR2_D ||
       level->tiling.x_log2 || level->tiling.z_log2 || level->tiling.y_log2>5)
      return VK_ERROR_FORMAT_NOT_SUPPORTED;
   struct aluminos_nvk_direct_info info={image->vk.extent.width,image->vk.extent.height,
      level->row_stride_B,level->tiling.y_log2,nil->size_B};
   return aluminos_nvk_direct_register(memory->mem,output,&info,context);
}
