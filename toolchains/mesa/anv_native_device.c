/* SPDX-License-Identifier: MIT */
#include "anv_private.h"
#include "anv_native_device.h"
#include <math.h>

bool
aluminos_anv_image_supported(const struct vk_image *image)
{
   return image && !(image->create_flags &
      (VK_IMAGE_CREATE_SPARSE_BINDING_BIT | VK_IMAGE_CREATE_SPARSE_RESIDENCY_BIT |
       VK_IMAGE_CREATE_SPARSE_ALIASED_BIT | VK_IMAGE_CREATE_PROTECTED_BIT)) &&
      !image->external_handle_types &&
      (image->tiling == VK_IMAGE_TILING_LINEAR || image->tiling == VK_IMAGE_TILING_OPTIMAL);
}

bool
aluminos_anv_device_create_info_valid(const VkDeviceCreateInfo *info)
{
   if (!info || info->sType != VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO ||
       info->flags || !info->queueCreateInfoCount || info->queueCreateInfoCount > 2 || !info->pQueueCreateInfos)
      return false;
   unsigned families = 0;
   for (unsigned i = 0; i < info->queueCreateInfoCount; ++i) {
      const VkDeviceQueueCreateInfo *queue = &info->pQueueCreateInfos[i];
      if (queue->sType != VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO || queue->flags ||
          queue->queueFamilyIndex > 1 || queue->queueCount != 1 || !queue->pQueuePriorities)
         return false;
      unsigned bit = 1u << queue->queueFamilyIndex;
      float priority = queue->pQueuePriorities[0];
      if ((families & bit) || !isfinite(priority) || priority < 0 || priority > 1)
         return false;
      families |= bit;
   }
   return true;
}

VkResult
aluminos_anv_device_acquire(struct anv_device *device, const VkDeviceCreateInfo *info,
                           uint32_t num_queues)
{
   if (!device || !device->physical || !device->physical->instance ||
       !device->info || device->info->kmd_type != INTEL_KMD_TYPE_ALUMINOS ||
       !aluminos_anv_device_create_info_valid(info) || num_queues != info->queueCreateInfoCount)
      return VK_ERROR_INITIALIZATION_FAILED;
   enum anv_native_status status =
      aluminos_anv_owner_device_claim(device->physical->instance->native_owner);
   if (status == ANV_NATIVE_LOST) return VK_ERROR_DEVICE_LOST;
   return status == ANV_NATIVE_OK ? VK_SUCCESS : VK_ERROR_INITIALIZATION_FAILED;
}

bool
aluminos_anv_device_release(struct anv_device *device)
{
   struct aluminos_anv_owner *owner = device->physical->instance->native_owner;
   if (aluminos_anv_owner_device_unclaim(owner) == ANV_NATIVE_OK) return true;
   /* A failed retirement never grants another VkDevice the same live VM. */
   aluminos_anv_owner_mark_lost(owner);
   return false;
}

VkResult
aluminos_anv_device_check_status(struct vk_device *base)
{
   struct anv_device *device = container_of(base, struct anv_device, vk);
   enum anv_native_status status =
      aluminos_anv_owner_device_status(device->physical->instance->native_owner);
   return status == ANV_NATIVE_OK ? VK_SUCCESS :
      vk_device_set_lost(base, "native Intel logical-device ownership lost");
}
