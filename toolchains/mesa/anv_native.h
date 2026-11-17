/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_ANV_NATIVE_H
#define ALUMINOS_ANV_NATIVE_H
#include "vk_instance.h"
#include "anv_native_memory.h"
#include "intel_native_device.h"
struct aluminos_anv_owner;
struct anv_device;
struct anv_bo;
VkResult aluminos_anv_unmap_bo(struct anv_device *, struct anv_bo *, void *, size_t, bool);
/* Borrow one already admitted GPU owner until this Vulkan instance and its
 * children are destroyed. No implicit device enumeration or hardware fallback. */
VkResult aluminos_anv_create_instance(struct aluminos_anv_owner *,
                                     const struct aluminos_intel_device_snapshot *,
                                     const VkInstanceCreateInfo *,
                                     const VkAllocationCallbacks *, VkInstance *);
bool aluminos_anv_render_qualification(VkDevice, VkQueue,
                                       const VkPhysicalDeviceMemoryProperties *, unsigned);
int aluminos_anv_probe_instance(struct aluminos_anv_owner *,
                                const struct aluminos_intel_device_snapshot *);
void aluminos_anv_release_instance_owner(struct aluminos_anv_owner *);
/* Implemented by the native physical-device backend. */
VkResult aluminos_anv_enumerate(struct vk_instance *);
#endif
