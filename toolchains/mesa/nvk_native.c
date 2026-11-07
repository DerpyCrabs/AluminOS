/* SPDX-License-Identifier: MIT */
#include "nvk_native.h"
#include "nvk_native_application.h"
#include "nvk_instance.h"
#include "nvk_physical_device.h"
#include "nvk_entrypoints.h"
#include "nvkmd/nvkmd.h"
#include "nvk_native_build_id.h"
#include <stdlib.h>
#include <stdio.h>
#include <string.h>

struct native_instance_context {
   void *owner;
   void (*release)(void *);
   struct aluminos_nvk_memory_ops ops;
   struct aluminos_nvk_render_info info;
};

bool aluminos_nvk_build_id(uint8_t *output, size_t size)
{
   if (size != sizeof(native_build_id)) return false;
   memcpy(output, native_build_id, size); return true;
}

uint64_t aluminos_nvk_sysmem(struct vk_instance *base, bool available)
{
   struct nvk_instance *instance = container_of(base, struct nvk_instance, vk);
   struct native_instance_context *c = instance->native_context;
   uint64_t total = 0, free_bytes = 0;
   if (!c || !c->ops.sysmem_budget ||
       c->ops.sysmem_budget(c->owner, &total, &free_bytes) != VK_SUCCESS || free_bytes > total) return 0;
   return available ? free_bytes : total;
}

void aluminos_nvk_finish(void *context)
{
   struct native_instance_context *c=context;
   if(c && c->release)c->release(c->owner);
   free(context);
}

VkResult aluminos_nvk_create_instance(void *owner,
                                     const struct aluminos_nvk_memory_ops *ops,
                                     const struct aluminos_nvk_render_info *info,
                                     const VkInstanceCreateInfo *create,
                                     const VkAllocationCallbacks *allocator,
                                     VkInstance *out)
{
   *out = VK_NULL_HANDLE;
   if (!owner || !ops || !info) return VK_ERROR_INITIALIZATION_FAILED;
   struct native_instance_context *context = malloc(sizeof(*context));
   if (!context) return VK_ERROR_OUT_OF_HOST_MEMORY;
   *context = (struct native_instance_context) { .owner = owner, .ops = *ops, .info = *info };
   VkResult result = nvk_CreateInstance(create, allocator, out);
   if (result != VK_SUCCESS) { free(context); return result; }
   /* Physical enumeration is deferred by vk_instance. No global GPU registry
    * or TLS state: the explicit owner's lifetime encloses the entire instance. */
   nvk_instance_from_handle(*out)->native_context = context;
   return VK_SUCCESS;
}

VkResult aluminos_nvk_application_instance(const struct aluminos_nvk_application_gpu *lease,
   const VkInstanceCreateInfo *create,const VkAllocationCallbacks *allocator,VkInstance *out)
{
   *out=VK_NULL_HANDLE;
   if(!lease || !lease->owner || !lease->release)return VK_ERROR_INITIALIZATION_FAILED;
   VkResult result=aluminos_nvk_create_instance(lease->owner,&lease->ops,&lease->info,create,allocator,out);
   if(result!=VK_SUCCESS)lease->release(lease->owner);
   else {
      struct native_instance_context *context=nvk_instance_from_handle(*out)->native_context;
      context->release=lease->release;
   }
   return result;
}

VkResult aluminos_nvk_enumerate(struct vk_instance *base)
{
   struct nvk_instance *instance = container_of(base, struct nvk_instance, vk);
   struct native_instance_context *context = instance->native_context;
   if (!context) return VK_ERROR_INITIALIZATION_FAILED;
   struct nvkmd_pdev *native = aluminos_nvk_physical_device(context->owner, &context->ops, &context->info);
   if (!native) return VK_ERROR_INITIALIZATION_FAILED;
   /* Native queue qualification is explicit; no process environment controls
    * whether a firmware-owned decoder is exposed to this instance. */
   if (native->dev_info.has_video) instance->experimental_flags |= NVK_EXPERIMENTAL_VIDEO;
   struct vk_physical_device *physical = NULL;
   /* The factory consumes native, including on failure. */
   VkResult result = nvk_create_native_physical_device(base, native, &physical);
   if (result == VK_SUCCESS) list_addtail(&physical->link, &base->physical_devices.list);
   return result;
}

bool aluminos_nvk_frontend_qualification(void *owner,
                                       const struct aluminos_nvk_memory_ops *ops,
                                       const struct aluminos_nvk_render_info *info)
{
   const VkApplicationInfo app = { .sType = VK_STRUCTURE_TYPE_APPLICATION_INFO,
                                  .pApplicationName = "AluminOS native NVK qualification",
                                  .apiVersion = VK_API_VERSION_1_1 };
   const VkInstanceCreateInfo create = { .sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
                                        .pApplicationInfo = &app };
   for (unsigned generation = 0; generation < 2; generation++) {
      VkInstance instance = VK_NULL_HANDLE;
      fprintf(stderr, "NVK frontend: create instance %u\n", generation);
      VkResult result = aluminos_nvk_create_instance(owner, ops, info, &create, NULL, &instance);
      if (result != VK_SUCCESS) { fprintf(stderr, "NVK instance failed: %d\n", result); return false; }
      fprintf(stderr, "NVK frontend: instance created\n");
      PFN_vkEnumeratePhysicalDevices enumerate = (void *)nvk_GetInstanceProcAddr(instance, "vkEnumeratePhysicalDevices");
      PFN_vkGetPhysicalDeviceProperties properties = (void *)nvk_GetInstanceProcAddr(instance, "vkGetPhysicalDeviceProperties");
      PFN_vkGetPhysicalDeviceMemoryProperties memory = (void *)nvk_GetInstanceProcAddr(instance, "vkGetPhysicalDeviceMemoryProperties");
      PFN_vkGetPhysicalDeviceQueueFamilyProperties queues = (void *)nvk_GetInstanceProcAddr(instance, "vkGetPhysicalDeviceQueueFamilyProperties");
      PFN_vkGetPhysicalDeviceFeatures features = (void *)nvk_GetInstanceProcAddr(instance, "vkGetPhysicalDeviceFeatures");
      bool ok = enumerate && properties && memory && queues && features;
      uint32_t count = 0;
      VkPhysicalDevice physical = VK_NULL_HANDLE, again = VK_NULL_HANDLE;
      if (ok) {
         result = enumerate(instance, &count, NULL);
         fprintf(stderr, "NVK frontend: enumerate result=%d count=%u\n", result, count);
         ok = result == VK_SUCCESS && count == 1;
      }
      if (ok) ok = enumerate(instance, &count, &physical) == VK_SUCCESS && count == 1;
      if (ok) ok = enumerate(instance, &count, &again) == VK_SUCCESS && again == physical;
      if (ok) {
         VkPhysicalDeviceProperties props;
         VkPhysicalDeviceMemoryProperties heaps;
         VkPhysicalDeviceFeatures supported;
         properties(physical, &props); memory(physical, &heaps); features(physical, &supported);
         ok = props.vendorID == 0x10de && props.deviceID == info->identity.device_id &&
              props.limits.maxComputeSharedMemorySize > 0 && !supported.sparseBinding;
         bool vram = false, host = false;
         for (unsigned i = 0; i < heaps.memoryTypeCount; i++) {
            VkMemoryType type = heaps.memoryTypes[i];
            if (type.heapIndex >= heaps.memoryHeapCount) { ok = false; break; }
            if (type.propertyFlags & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT) {
               vram = true;
               ok &= !(type.propertyFlags & VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT) &&
                     heaps.memoryHeaps[type.heapIndex].size == info->native_heap;
            } else if (type.propertyFlags & VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT) host = true;
         }
         count = 1;
         VkQueueFamilyProperties queue;
         queues(physical, &count, &queue);
         ok &= vram && host && count == 1 && queue.queueCount == 1 &&
               !(queue.queueFlags & VK_QUEUE_SPARSE_BINDING_BIT);
         fprintf(stderr, "AluminOS: MESA Vulkan physical generation=%u device=%x heaps=%u types=%u shared=%u valid=%u\n",
                generation, props.deviceID, heaps.memoryHeapCount, heaps.memoryTypeCount,
                props.limits.maxComputeSharedMemorySize, ok);
         if (ok) {
            uint64_t total_before, free_before, total_after, free_after;
            ok = ops->memory_budget(owner, &total_before, &free_before) == VK_SUCCESS;
            if (ok) {
               ok = aluminos_nvk_device_qualification(physical, &heaps, generation);
               if (ok && generation == 0) ok = aluminos_nvk_video_qualification(physical, &heaps);
               bool restored = ops->memory_budget(owner, &total_after, &free_after) == VK_SUCCESS &&
                               total_before == total_after && free_before == free_after;
               fprintf(stderr, "AluminOS: MESA Vulkan resources generation=%u vram-restored=%u\n", generation, restored);
               ok &= restored;
            }
         }
      }
      nvk_DestroyInstance(instance, NULL);
      if (!ok) return false;
   }
   return true;
}

/* The native runtime has no Vulkan loader/layer registry. Report that fact
 * through the standard enumeration contract; delegate actual driver functions. */
static VkResult VKAPI_CALL native_instance_layers(uint32_t *count, VkLayerProperties *properties)
{
   (void)properties;
   *count=0;
   return VK_SUCCESS;
}
PFN_vkVoidFunction aluminos_nvk_instance_proc(VkInstance instance, const char *name)
{
   if (name && strcmp(name,"vkEnumerateInstanceLayerProperties")==0)
      return (PFN_vkVoidFunction)native_instance_layers;
   return nvk_GetInstanceProcAddr(instance,name);
}
