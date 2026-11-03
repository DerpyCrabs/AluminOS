/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_NVK_NATIVE_H
#define ALUMINOS_NVK_NATIVE_H
#include "vk_instance.h"
#include "nvk_native_memory.h"
/* Supplied by the native GPU owner. No implicit device enumeration or fallback. */
VkResult aluminos_nvk_enumerate(struct vk_instance *instance);
uint64_t aluminos_nvk_sysmem(struct vk_instance *, bool available);
void aluminos_nvk_finish(void *context);
VkResult aluminos_nvk_create_instance(void *owner, const struct aluminos_nvk_memory_ops *,
                                     const struct aluminos_nvk_render_info *,
                                     const VkInstanceCreateInfo *, const VkAllocationCallbacks *, VkInstance *);
bool aluminos_nvk_render_qualification(VkDevice, VkQueue, const VkPhysicalDeviceMemoryProperties *, unsigned);
bool aluminos_nvk_device_qualification(VkPhysicalDevice, const VkPhysicalDeviceMemoryProperties *, unsigned);
bool aluminos_nvk_frontend_qualification(void *, const struct aluminos_nvk_memory_ops *, const struct aluminos_nvk_render_info *);
bool aluminos_nvk_build_id(uint8_t *output, size_t size);
#endif
