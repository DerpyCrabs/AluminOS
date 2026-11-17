/* SPDX-License-Identifier: MIT */
#include "anv_private.h"
#include "anv_native.h"

_Static_assert(sizeof(struct aluminos_intel_device_snapshot) == 64, "snapshot ABI");
_Static_assert(offsetof(struct aluminos_intel_device_snapshot, timestamp_frequency) == 24, "clock ABI");
_Static_assert(offsetof(struct aluminos_intel_device_snapshot, hwconfig) == 48, "HWCONFIG ABI");

VkResult
aluminos_anv_create_instance(struct aluminos_anv_owner *owner,
                             const struct aluminos_intel_device_snapshot *snapshot,
                             const VkInstanceCreateInfo *create_info,
                             const VkAllocationCallbacks *allocator,
                             VkInstance *output)
{
   if (!owner || !create_info || !output)
      return VK_ERROR_INITIALIZATION_FAILED;
   struct intel_device_info info;
   if (!aluminos_intel_device_info(snapshot, &info))
      return VK_ERROR_INCOMPATIBLE_DRIVER;
   if (aluminos_anv_owner_claim(owner) != ANV_NATIVE_OK)
      return VK_ERROR_INITIALIZATION_FAILED;
   VkInstance handle;
   VkResult result = anv_CreateInstance(create_info, allocator, &handle);
   if (result != VK_SUCCESS) {
      if (aluminos_anv_owner_unclaim(owner) != ANV_NATIVE_OK)
         aluminos_anv_owner_mark_lost(owner);
      return result;
   }
   struct anv_instance *instance = anv_instance_from_handle(handle);
   instance->native_owner = owner;
   instance->native_info = info;
   *output = handle;
   return VK_SUCCESS;
}

void
aluminos_anv_release_instance_owner(struct aluminos_anv_owner *owner)
{
   if (owner && aluminos_anv_owner_unclaim(owner) != ANV_NATIVE_OK)
      aluminos_anv_owner_mark_lost(owner);
}

/* Exercise public dispatch, the actual graphics queue and GPU readback. */
int
aluminos_anv_probe_instance(struct aluminos_anv_owner *owner,
                           const struct aluminos_intel_device_snapshot *snapshot)
{
   VkInstance instance = VK_NULL_HANDLE;
   const VkApplicationInfo application = {
      .sType = VK_STRUCTURE_TYPE_APPLICATION_INFO,
      .pApplicationName = "AluminOS Intel offscreen",
      .apiVersion = VK_API_VERSION_1_0,
   };
   const VkInstanceCreateInfo create = {
      .sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
      .pApplicationInfo = &application,
   };
   VkResult result = aluminos_anv_create_instance(owner, snapshot, &create, NULL, &instance);
   if (result != VK_SUCCESS) return result;
   PFN_vkEnumeratePhysicalDevices enumerate = (void *)anv_GetInstanceProcAddr(instance, "vkEnumeratePhysicalDevices");
   PFN_vkGetPhysicalDeviceProperties properties = (void *)anv_GetInstanceProcAddr(instance, "vkGetPhysicalDeviceProperties");
   PFN_vkGetPhysicalDeviceMemoryProperties memory = (void *)anv_GetInstanceProcAddr(instance, "vkGetPhysicalDeviceMemoryProperties");
   PFN_vkGetPhysicalDeviceQueueFamilyProperties queues = (void *)anv_GetInstanceProcAddr(instance, "vkGetPhysicalDeviceQueueFamilyProperties");
   if (!enumerate || !properties || !memory || !queues) {
      result = VK_ERROR_INITIALIZATION_FAILED;
      goto done;
   }
   uint32_t count = 0;
   result = enumerate(instance, &count, NULL);
   if (result != VK_SUCCESS) goto done;
   if (count != 1) { result = VK_ERROR_INITIALIZATION_FAILED; goto done; }
   VkPhysicalDevice physical;
   result = enumerate(instance, &count, &physical);
   if (result != VK_SUCCESS) goto done;
   VkPhysicalDeviceProperties props;
   VkPhysicalDeviceMemoryProperties mem;
   VkQueueFamilyProperties queue;
   properties(physical, &props);
   memory(physical, &mem);
   queues(physical, &count, NULL);
   if (count != 1) { result = VK_ERROR_INITIALIZATION_FAILED; goto done; }
   queues(physical, &count, &queue);
   if (props.vendorID != 0x8086 || props.deviceID != snapshot->pci_id ||
       props.apiVersion != VK_API_VERSION_1_0 || mem.memoryHeapCount != 1 ||
       mem.memoryHeaps[0].size != snapshot->memory_size || queue.queueCount != 1 ||
       !(queue.queueFlags & VK_QUEUE_GRAPHICS_BIT))
      result = VK_ERROR_INITIALIZATION_FAILED;
   if (result == VK_SUCCESS) {
      const float priority = 0.5f;
      const VkDeviceQueueCreateInfo queue_info = {
         .sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
         .queueFamilyIndex = 0, .queueCount = 1, .pQueuePriorities = &priority,
      };
      const VkDeviceCreateInfo device_info = {
         .sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
         .queueCreateInfoCount = 1, .pQueueCreateInfos = &queue_info,
      };
      PFN_vkCreateDevice create_device = (void *)anv_GetInstanceProcAddr(instance, "vkCreateDevice");
      PFN_vkGetDeviceProcAddr device_proc = (void *)anv_GetInstanceProcAddr(instance, "vkGetDeviceProcAddr");
      if (!create_device || !device_proc) { result = VK_ERROR_INITIALIZATION_FAILED; goto done; }
      VkDevice device = VK_NULL_HANDLE;
      result = create_device(physical, &device_info, NULL, &device);
      if (result != VK_SUCCESS) goto done;
      PFN_vkGetDeviceQueue get_queue = (void *)device_proc(device, "vkGetDeviceQueue");
      PFN_vkDeviceWaitIdle wait_idle = (void *)device_proc(device, "vkDeviceWaitIdle");
      if (!get_queue || !wait_idle) {
         result = VK_ERROR_INITIALIZATION_FAILED;
      } else {
         VkQueue queue_handle = VK_NULL_HANDLE;
         get_queue(device, 0, 0, &queue_handle);
         result = queue_handle ? wait_idle(device) : VK_ERROR_INITIALIZATION_FAILED;
         for (unsigned generation = 0; result == VK_SUCCESS && generation < 2; generation++) {
            if (!aluminos_anv_render_qualification(device, queue_handle, &mem, generation))
               result = VK_ERROR_INITIALIZATION_FAILED;
         }
      }
      anv_DestroyDevice(device, NULL);
   }
 done:
   anv_DestroyInstance(instance, NULL);
   return result;
}
