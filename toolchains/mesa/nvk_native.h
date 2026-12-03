/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_NVK_NATIVE_H
#define ALUMINOS_NVK_NATIVE_H
#include "vk_instance.h"
#include "nvk_native_memory.h"
/* Native display import. Caller completes GPU writes before present, excludes
 * subsequent writes until release/reacquire, and completes reads before release.
 * Presentation completion retires the previous display surface. */
#define ALUMINOS_NVK_MAX_DIRTY_RECTS 16
struct aluminos_nvk_scanout_rect {
   uint32_t x, y, width, height;
};
struct aluminos_nvk_scanout {
   struct aluminos_nvk_scanout_info info;
   VkBuffer buffer;
   VkDeviceMemory memory;
   bool initialized;
   bool dirty_full;
   uint32_t dirty_count;
   struct aluminos_nvk_scanout_rect dirty_rects[ALUMINOS_NVK_MAX_DIRTY_RECTS];
};
/* Slot mappings live until pool destroy; lease is a distinct write token. */
struct aluminos_nvk_scanout_pool {
   uint64_t token, lease;
   uint32_t count, slot;
   bool pending, writing;
   struct aluminos_nvk_scanout *slots;
};
VkResult aluminos_nvk_present_pool_open(VkDevice,uint32_t,struct aluminos_nvk_scanout_pool *);
VkResult aluminos_nvk_present_pool_acquire(VkDevice,struct aluminos_nvk_scanout_pool *);
VkResult aluminos_nvk_present_pool_begin(VkDevice,struct aluminos_nvk_scanout_pool *,VkPresentModeKHR);
VkResult aluminos_nvk_present_pool_poll(VkDevice,struct aluminos_nvk_scanout_pool *,uint64_t *);
void aluminos_nvk_present_pool_destroy(VkDevice,struct aluminos_nvk_scanout_pool *);
VkResult aluminos_nvk_present_output_info(VkDevice, uint32_t, struct aluminos_nvk_scanout_info *);
VkResult aluminos_nvk_present_output_acquire(VkDevice, uint32_t, struct aluminos_nvk_scanout *);
VkResult aluminos_nvk_present_info(VkDevice, struct aluminos_nvk_scanout_info *);
VkResult aluminos_nvk_present_acquire(VkDevice, struct aluminos_nvk_scanout *);
VkResult aluminos_nvk_present(VkDevice, const struct aluminos_nvk_scanout *, uint64_t *);
VkResult aluminos_nvk_present_begin(VkDevice, const struct aluminos_nvk_scanout *);
VkResult aluminos_nvk_present_begin_mode(VkDevice, const struct aluminos_nvk_scanout *, VkPresentModeKHR);
/* VK_NOT_READY retains all ownership. VK_SUCCESS retires the old front buffer. */
VkResult aluminos_nvk_present_poll(VkDevice, const struct aluminos_nvk_scanout *, uint64_t *);
void aluminos_nvk_present_release(VkDevice, struct aluminos_nvk_scanout *);
/* One exclusive borrow of the Rust owner. All instances/physical devices using
 * this borrow share these callbacks. Destroy only after all callers and Vulkan
 * objects have finished; the original owner cannot be used during the borrow. */
struct aluminos_nvk_owner;
struct aluminos_nvk_owner *aluminos_nvk_owner_create(void *, const struct aluminos_nvk_memory_ops *);
const struct aluminos_nvk_memory_ops *aluminos_nvk_owner_callbacks(void);
void aluminos_nvk_owner_destroy(struct aluminos_nvk_owner *);
bool aluminos_nvk_owned_qualification(void *, const struct aluminos_nvk_memory_ops *, const struct aluminos_nvk_render_info *);
/* Supplied by the native GPU owner. No implicit device enumeration or fallback. */
VkResult aluminos_nvk_enumerate(struct vk_instance *instance);
uint64_t aluminos_nvk_sysmem(struct vk_instance *, bool available);
void aluminos_nvk_finish(void *context);
VkResult aluminos_nvk_create_instance(void *owner, const struct aluminos_nvk_memory_ops *,
                                     const struct aluminos_nvk_render_info *,
                                     const VkInstanceCreateInfo *, const VkAllocationCallbacks *, VkInstance *);
bool aluminos_nvk_render_qualification(VkDevice, VkQueue, const VkPhysicalDeviceMemoryProperties *, unsigned);
bool aluminos_nvk_video_qualification(VkPhysicalDevice, const VkPhysicalDeviceMemoryProperties *);
bool aluminos_nvk_device_qualification(VkPhysicalDevice, const VkPhysicalDeviceMemoryProperties *, unsigned);
bool aluminos_nvk_frontend_qualification(void *, const struct aluminos_nvk_memory_ops *, const struct aluminos_nvk_render_info *);
PFN_vkVoidFunction aluminos_nvk_instance_proc(VkInstance, const char *);
bool aluminos_nvk_build_id(uint8_t *output, size_t size);
#endif
