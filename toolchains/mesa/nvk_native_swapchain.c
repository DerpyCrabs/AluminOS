/* SPDX-License-Identifier: MIT */
#include "nvk_native_swapchain.h"
#include <stdlib.h>
#include <stdint.h>
#include <string.h>

enum image_state {AVAILABLE, ACQUIRED, PRESENTED};
struct chain_image {VkImage image; VkDeviceMemory memory; enum image_state state; uint64_t receipt;};
struct aluminos_wsi_chain {
   VkAllocationCallbacks allocator;
   bool custom_allocator;
   VkInstance instance;
   VkSurfaceKHR surface;
   VkExtent2D extent;
   struct aluminos_wsi_chain_ops ops;
   uint32_t count, next;
   bool retired, failed;
   uint64_t last_receipt;
   struct chain_image images[];
};

static void free_chain(struct aluminos_wsi_chain *chain)
{
   if (chain->custom_allocator) chain->allocator.pfnFree(chain->allocator.pUserData,chain);
   else free(chain);
}

VkResult aluminos_wsi_chain_create(VkInstance instance, const VkSwapchainCreateInfoKHR *info,
   const struct aluminos_wsi_chain_ops *ops, const VkAllocationCallbacks *allocator, struct aluminos_wsi_chain **out)
{
   if (!out) return VK_ERROR_INITIALIZATION_FAILED;
   *out=NULL;
   if (!info || !ops || !ops->create || !ops->destroy || !ops->submit || !ops->poll || !ops->signal_acquire)
      return VK_ERROR_INITIALIZATION_FAILED;
   VkSurfaceCapabilitiesKHR caps;
   VkResult result = aluminos_wsi_surface_capabilities(instance, info->surface, &caps);
   if (result != VK_SUCCESS) return result;
   VkImageFormatListCreateInfo format_list = {0};
   for (const VkBaseInStructure *ext = info->pNext; ext; ext = ext->pNext) {
      switch (ext->sType) {
      case VK_STRUCTURE_TYPE_IMAGE_FORMAT_LIST_CREATE_INFO:
         format_list = *(const VkImageFormatListCreateInfo *)ext;
         format_list.pNext = NULL;
         break;
#ifdef VK_STRUCTURE_TYPE_SWAPCHAIN_PRESENT_MODES_CREATE_INFO_EXT
      case VK_STRUCTURE_TYPE_SWAPCHAIN_PRESENT_MODES_CREATE_INFO_EXT:
         break;
#elif defined(VK_EXT_swapchain_maintenance1)
      /* Vulkan headers normally declare the structure type as an enum. */
      case VK_STRUCTURE_TYPE_SWAPCHAIN_PRESENT_MODES_CREATE_INFO_EXT:
         break;
#endif
      default:
         return VK_ERROR_INITIALIZATION_FAILED;
      }
   }
   if ((info->flags & ~VK_SWAPCHAIN_CREATE_MUTABLE_FORMAT_BIT_KHR) || info->imageArrayLayers != 1 || info->minImageCount < caps.minImageCount ||
       (caps.maxImageCount && info->minImageCount > caps.maxImageCount) ||
       info->imageSharingMode != VK_SHARING_MODE_EXCLUSIVE ||
       info->preTransform != VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR || info->compositeAlpha != VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR ||
       info->imageColorSpace != VK_COLOR_SPACE_SRGB_NONLINEAR_KHR || !info->imageUsage ||
       (info->imageUsage & ~caps.supportedUsageFlags)) return VK_ERROR_INITIALIZATION_FAILED;
   if (info->imageFormat != VK_FORMAT_B8G8R8A8_UNORM && info->imageFormat != VK_FORMAT_R8G8B8A8_UNORM &&
       info->imageFormat != VK_FORMAT_B8G8R8A8_SRGB && info->imageFormat != VK_FORMAT_R8G8B8A8_SRGB)
      return VK_ERROR_FORMAT_NOT_SUPPORTED;
   if (!info->imageExtent.width || !info->imageExtent.height ||
       info->imageExtent.width != caps.currentExtent.width || info->imageExtent.height != caps.currentExtent.height)
      return VK_ERROR_OUT_OF_DATE_KHR;
   VkPresentModeKHR supported[3];uint32_t supported_count=3;
   result=aluminos_wsi_surface_present_modes(instance,info->surface,&supported_count,supported);
   if (result!=VK_SUCCESS) return result;
   bool admitted=false;
   for(uint32_t i=0;i<supported_count;i++) admitted |= supported[i]==info->presentMode;
   if(!admitted) return VK_ERROR_INITIALIZATION_FAILED;
   uint32_t image_count=info->minImageCount;
   /* Two compositor references (current and retiring), one queued frame,
    * and one render target let a newer mailbox frame replace its predecessor. */
   if (info->presentMode==VK_PRESENT_MODE_MAILBOX_KHR && image_count<4) image_count=4;
   if (ops->preferred_images>image_count) image_count=ops->preferred_images;
   if (caps.maxImageCount && image_count>caps.maxImageCount) image_count=caps.maxImageCount;
   size_t bytes;
   if (__builtin_mul_overflow((size_t)image_count, sizeof(struct chain_image), &bytes) ||
       __builtin_add_overflow(bytes, sizeof(struct aluminos_wsi_chain), &bytes)) return VK_ERROR_OUT_OF_HOST_MEMORY;
   if (allocator && (!allocator->pfnAllocation || !allocator->pfnFree)) return VK_ERROR_INITIALIZATION_FAILED;
   struct aluminos_wsi_chain *chain=allocator ? allocator->pfnAllocation(allocator->pUserData,bytes,
      _Alignof(struct aluminos_wsi_chain),VK_SYSTEM_ALLOCATION_SCOPE_OBJECT) : malloc(bytes);
   if (!chain) return VK_ERROR_OUT_OF_HOST_MEMORY;
   memset(chain,0,bytes);
   if (allocator) {chain->custom_allocator=true; chain->allocator=*allocator;}
   chain->instance=instance; chain->surface=info->surface; chain->extent=info->imageExtent; chain->ops=*ops;
   VkImageCreateInfo image = {.sType=VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
      .imageType=VK_IMAGE_TYPE_2D,.format=info->imageFormat,
      .extent={info->imageExtent.width,info->imageExtent.height,1},
      .mipLevels=1,.arrayLayers=1,.samples=VK_SAMPLE_COUNT_1_BIT,.tiling=VK_IMAGE_TILING_OPTIMAL,
      .usage=info->imageUsage | VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT,
      .sharingMode=VK_SHARING_MODE_EXCLUSIVE,.initialLayout=VK_IMAGE_LAYOUT_UNDEFINED};
   if (info->flags & VK_SWAPCHAIN_CREATE_MUTABLE_FORMAT_BIT_KHR) {
      image.flags |= VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT;
      if (info->imageUsage & VK_IMAGE_USAGE_STORAGE_BIT)
         image.flags |= VK_IMAGE_CREATE_EXTENDED_USAGE_BIT;
      if (format_list.sType) image.pNext = &format_list;
   }
   for (uint32_t i=0;i<image_count;i++) {
      result=ops->create(ops->context,&image,&chain->images[i].image,&chain->images[i].memory);
      if (result != VK_SUCCESS) {
         for (uint32_t j=0;j<i;j++) ops->destroy(ops->context,chain->images[j].image,chain->images[j].memory);
         free_chain(chain); return result;
      }
      chain->count++;
   }
   *out=chain;
   return VK_SUCCESS;
}

VkResult aluminos_wsi_chain_images(struct aluminos_wsi_chain *chain, uint32_t *count, VkImage *images)
{
   if (!chain || !count) return VK_ERROR_INITIALIZATION_FAILED;
   if (!images) {*count=chain->count; return VK_SUCCESS;}
   uint32_t written=*count < chain->count ? *count : chain->count;
   for (uint32_t i=0;i<written;i++) images[i]=chain->images[i].image;
   *count=written;
   return written < chain->count ? VK_INCOMPLETE : VK_SUCCESS;
}

VkResult aluminos_wsi_chain_poll(struct aluminos_wsi_chain *chain)
{
   if (chain->failed) return VK_ERROR_DEVICE_LOST;
   bool pending=false;
   for (uint32_t i=0;i<chain->count;i++) {
      struct chain_image *image=&chain->images[i];
      if (image->state != PRESENTED) continue;
      VkResult result=chain->ops.poll(chain->ops.context,image->receipt);
      if (result == VK_SUCCESS) image->state=AVAILABLE;
      else if (result == VK_NOT_READY) pending=true;
      else {chain->failed=true; return VK_ERROR_DEVICE_LOST;}
   }
   return pending ? VK_NOT_READY : VK_SUCCESS;
}

uint64_t aluminos_wsi_chain_wait_target(const struct aluminos_wsi_chain *chain)
{
   uint64_t target=0;
   for(uint32_t i=0;i<chain->count;i++)if(chain->images[i].state==PRESENTED &&
      (!target || chain->images[i].receipt<target))target=chain->images[i].receipt;
   return target;
}

uint64_t aluminos_wsi_chain_last_receipt(const struct aluminos_wsi_chain *chain)
{
   return chain ? chain->last_receipt : 0;
}

VkResult aluminos_wsi_chain_acquire(struct aluminos_wsi_chain *chain, VkSemaphore semaphore, VkFence fence, uint32_t *out)
{
   if (!out || (!semaphore && !fence)) return VK_ERROR_INITIALIZATION_FAILED;
   if (chain->failed) return VK_ERROR_DEVICE_LOST;
   if (chain->retired) return VK_ERROR_OUT_OF_DATE_KHR;
   VkExtent2D extent;
   VkResult result=aluminos_wsi_surface_extent(chain->instance,chain->surface,&extent);
   if (result != VK_SUCCESS) return result;
   if (extent.width != chain->extent.width || extent.height != chain->extent.height) return VK_ERROR_OUT_OF_DATE_KHR;
   result=aluminos_wsi_chain_poll(chain);
   if (result < 0) return result;
   for (uint32_t n=0;n<chain->count;n++) {
      uint32_t i=(chain->next+n)%chain->count;
      if (chain->images[i].state != AVAILABLE) continue;
      result=chain->ops.signal_acquire(chain->ops.context,semaphore,fence);
      if (result != VK_SUCCESS) {chain->failed=true; return result;}
      chain->images[i].state=ACQUIRED; chain->next=(i+1)%chain->count;
      *out=i; return VK_SUCCESS;
   }
   return VK_NOT_READY;
}

VkResult aluminos_wsi_chain_present(struct aluminos_wsi_chain *chain, VkQueue queue, uint32_t index,
                                   uint32_t wait_count, const VkSemaphore *waits)
{
   if (chain->failed) return VK_ERROR_DEVICE_LOST;
   if (index>=chain->count || chain->images[index].state != ACQUIRED || (wait_count && !waits))
      return VK_ERROR_INITIALIZATION_FAILED;
   /* An acquired image from a retired chain may still be presented. The
    * consumer must retire it normally, including its render-finished waits. */
   uint64_t receipt=0;
   VkResult result=chain->ops.submit(chain->ops.context,queue,chain->images[index].image,wait_count,waits,&receipt);
   if (result != VK_SUCCESS || receipt<=chain->last_receipt) {
      chain->failed=true; return result < 0 ? result : VK_ERROR_DEVICE_LOST;
   }
   chain->last_receipt=receipt;
   chain->images[index].receipt=receipt; chain->images[index].state=PRESENTED;
   return VK_SUCCESS;
}

void aluminos_wsi_chain_retire(struct aluminos_wsi_chain *chain) {chain->retired=true;}

VkResult aluminos_wsi_chain_destroy(struct aluminos_wsi_chain *chain)
{
   if (!chain) return VK_SUCCESS;
   VkResult result=aluminos_wsi_chain_poll(chain);
   if (result != VK_SUCCESS) return result;
   for (uint32_t i=0;i<chain->count;i++) chain->ops.destroy(chain->ops.context,chain->images[i].image,chain->images[i].memory);
   free_chain(chain); return VK_SUCCESS;
}
