/* SPDX-License-Identifier: MIT */
#pragma once
#include <vulkan/vulkan.h>
#include <stdbool.h>

/* The window owner grants a retained lease, not a borrowed SDL_Window pointer.
 * snapshot returns SURFACE_LOST after close and the current pixel extent after
 * resize. release drops this lease; it must not destroy outstanding GPU work.
 * These callbacks execute without a Vulkan queue lock or native State borrow. */
struct aluminos_wsi_window {
   void *owner;
   VkResult (*retain)(void *);
   void (*release)(void *);
   VkResult (*snapshot)(void *, VkExtent2D *);
};
VkResult aluminos_wsi_surface_create(VkInstance, const struct aluminos_wsi_window *,
   VkExtent2D max_extent, const VkAllocationCallbacks *, VkSurfaceKHR *);
void aluminos_wsi_surface_destroy(VkInstance, VkSurfaceKHR);
VkResult aluminos_wsi_surface_capabilities(VkInstance, VkSurfaceKHR, VkSurfaceCapabilitiesKHR *);
VkResult aluminos_wsi_surface_formats(uint32_t *, VkSurfaceFormatKHR *);
VkResult aluminos_wsi_surface_present_modes(uint32_t *, VkPresentModeKHR *);
/* Used again at swapchain acquisition/presentation, not only at creation. */
VkResult aluminos_wsi_surface_extent(VkInstance, VkSurfaceKHR, VkExtent2D *);
/* NVK binding supplies the physical image limit and originating instance. */
VkResult aluminos_nvk_surface_create(VkPhysicalDevice, const struct aluminos_wsi_window *,
   const VkAllocationCallbacks *, VkSurfaceKHR *);
