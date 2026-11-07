/* SPDX-License-Identifier: MIT */
#include "nvk_native.h"
#include "nvk_device.h"
#include "nvk_device_memory.h"
#include "nvk_physical_device.h"
#include "nvkmd/nvkmd.h"

VkResult aluminos_nvk_present_info(VkDevice device, struct aluminos_nvk_scanout_info *out)
{
   return aluminos_nvk_present_output_info(device, 0, out);
}
VkResult aluminos_nvk_present_output_info(VkDevice device, uint32_t index, struct aluminos_nvk_scanout_info *out)
{
   VkResult result = aluminos_nvk_output_info(nvk_device_from_handle(device)->nvkmd, index, out);
   if (result != VK_SUCCESS) return result;
   if (!out->width || !out->height || out->width > 8192 || out->height > 8192 ||
       out->format != VK_FORMAT_B8G8R8A8_UNORM || out->pitch < out->width * 4 ||
       (out->pitch & 63) || (out->size & 4095) || out->size < (uint64_t)out->pitch * out->height)
      return VK_ERROR_FORMAT_NOT_SUPPORTED;
   return VK_SUCCESS;
}

/* Native platform import. The display owner supplies the backing; Vulkan owns
 * only its render mapping. No fd, DRM object or process-global registry exists.
 * FreeMemory follows the regular NVK reference-counted teardown path. */
VkResult aluminos_nvk_present_acquire(VkDevice device, struct aluminos_nvk_scanout *out)
{
   return aluminos_nvk_present_output_acquire(device, 0, out);
}
VkResult aluminos_nvk_present_output_acquire(VkDevice device, uint32_t index, struct aluminos_nvk_scanout *out)
{
   *out = (struct aluminos_nvk_scanout) {0};
   struct nvk_device *dev = nvk_device_from_handle(device);
   struct nvk_physical_device *pdev = nvk_device_physical_mut(dev);
   struct vk_device_dispatch_table *vk = &dev->vk.dispatch_table;
   VkResult result = aluminos_nvk_present_output_info(device, index, &out->info);
   if (result != VK_SUCCESS) return result;
   VkBufferCreateInfo buffer = { .sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
      .size = out->info.size, .usage = VK_BUFFER_USAGE_TRANSFER_DST_BIT | VK_BUFFER_USAGE_TRANSFER_SRC_BIT,
      .sharingMode = VK_SHARING_MODE_EXCLUSIVE };
   result = vk->CreateBuffer(device, &buffer, NULL, &out->buffer);
   if (result != VK_SUCCESS) return result;
   VkMemoryRequirements requirements;
   vk->GetBufferMemoryRequirements(device, out->buffer, &requirements);
   unsigned type;
   for (type = 0; type < pdev->mem_type_count; type++) {
      VkMemoryPropertyFlags flags = pdev->mem_types[type].propertyFlags;
      if ((requirements.memoryTypeBits & (1u << type)) &&
          (flags & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT) && !(flags & VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT)) break;
   }
   if (type == pdev->mem_type_count) { result = VK_ERROR_FEATURE_NOT_PRESENT; goto fail; }
   struct nvkmd_mem *backing = NULL;
   result = aluminos_nvk_acquire_output(dev->nvkmd, index, &backing);
   if (result != VK_SUCCESS) goto fail;
   if (backing->size_B != out->info.size || backing->size_B < requirements.size ||
       backing->va->addr % requirements.alignment) {
      nvkmd_mem_unref(backing); result = VK_ERROR_INVALID_EXTERNAL_HANDLE; goto fail;
   }
   VkMemoryAllocateInfo allocation = { .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
      .allocationSize = backing->size_B, .memoryTypeIndex = type };
   struct nvk_device_memory *memory = vk_device_memory_create(&dev->vk, &allocation, NULL, sizeof(*memory));
   if (!memory) { nvkmd_mem_unref(backing); result = VK_ERROR_OUT_OF_HOST_MEMORY; goto fail; }
   memory->mem = backing;
   p_atomic_add(&pdev->mem_heaps[pdev->mem_types[type].heapIndex].used, backing->size_B);
   out->memory = nvk_device_memory_to_handle(memory);
   result = vk->BindBufferMemory(device, out->buffer, out->memory, 0);
   if (result != VK_SUCCESS) goto fail;
   return VK_SUCCESS;
fail:
   aluminos_nvk_present_release(device, out);
   return result;
}

VkResult aluminos_nvk_present(VkDevice device, const struct aluminos_nvk_scanout *surface, uint64_t *stamp)
{
   if (!surface->memory || !surface->buffer || !stamp) return VK_ERROR_UNKNOWN;
   struct nvk_device_memory *memory = nvk_device_memory_from_handle(surface->memory);
   if (memory->vk.base.device != &nvk_device_from_handle(device)->vk) return VK_ERROR_UNKNOWN;
   return aluminos_nvk_present_scanout(memory->mem, stamp);
}

VkResult aluminos_nvk_present_begin(VkDevice device, const struct aluminos_nvk_scanout *surface)
{
   return aluminos_nvk_present_begin_mode(device,surface,VK_PRESENT_MODE_FIFO_KHR);
}
VkResult aluminos_nvk_present_begin_mode(VkDevice device, const struct aluminos_nvk_scanout *surface, VkPresentModeKHR mode)
{
   if (!surface->memory || !surface->buffer) return VK_ERROR_UNKNOWN;
   struct nvk_device_memory *memory = nvk_device_memory_from_handle(surface->memory);
   if (memory->vk.base.device != &nvk_device_from_handle(device)->vk) return VK_ERROR_UNKNOWN;
   return aluminos_nvk_begin_scanout_mode(memory->mem,mode);
}
VkResult aluminos_nvk_present_poll(VkDevice device, const struct aluminos_nvk_scanout *surface, uint64_t *stamp)
{
   if (!surface->memory || !surface->buffer || !stamp) return VK_ERROR_UNKNOWN;
   struct nvk_device_memory *memory = nvk_device_memory_from_handle(surface->memory);
   if (memory->vk.base.device != &nvk_device_from_handle(device)->vk) return VK_ERROR_UNKNOWN;
   return aluminos_nvk_poll_scanout(memory->mem, stamp);
}

void aluminos_nvk_present_release(VkDevice device, struct aluminos_nvk_scanout *surface)
{
   struct vk_device_dispatch_table *vk = &nvk_device_from_handle(device)->vk.dispatch_table;
   if (surface->buffer) vk->DestroyBuffer(device, surface->buffer, NULL);
   if (surface->memory) vk->FreeMemory(device, surface->memory, NULL);
   *surface = (struct aluminos_nvk_scanout) {0};
}
