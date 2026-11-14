/* SPDX-License-Identifier: MIT */
#pragma once
#include "nvk_native_memory.h"
#include "nvk_native_wsi.h"
/* An application admission, obtained from the calling native task. Success
 * transfers one lease to the instance constructor; release runs after Vulkan
 * instance/physical-device teardown, or immediately if construction fails.
 * The owner serializes GPU callbacks and remains valid across worker tasks. */
struct aluminos_nvk_application_gpu {
   void *owner;
   struct aluminos_nvk_memory_ops ops;
   struct aluminos_nvk_render_info info;
   void (*release)(void *);
};
VkResult aluminos_nvk_application_instance(const struct aluminos_nvk_application_gpu *,
   const VkInstanceCreateInfo *, const VkAllocationCallbacks *, VkInstance *);
/* Implemented by the application owner. No implicit PCI discovery or global
 * last-device selection is performed by the Vulkan loader. */
VkResult aluminos_window_v1_gpu_acquire(struct aluminos_nvk_application_gpu *);
PFN_vkVoidFunction aluminos_window_v1_vulkan_proc(VkInstance, const char *);
/* Resolve the application's live window token on its UI task. Success transfers
 * one temporary window lease to the C bridge. The bridge releases it on every
 * return path, after surface_create obtains its own persistent retain. */
VkResult aluminos_window_v1_surface_owner(uint64_t, struct aluminos_wsi_window *);
VkResult aluminos_window_v1_vulkan_surface(uint64_t, VkInstance, const VkAllocationCallbacks *, VkSurfaceKHR *);
VkBool32 aluminos_window_v1_vulkan_support(VkInstance, VkPhysicalDevice, uint32_t);
