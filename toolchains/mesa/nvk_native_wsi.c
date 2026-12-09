/* SPDX-License-Identifier: MIT */
#include "nvk_native_wsi.h"
#include <stdlib.h>
#include <string.h>
#include <stdint.h>

struct native_surface {
   VkInstance instance;
   struct aluminos_wsi_window window;
   VkExtent2D max_extent;
   VkAllocationCallbacks allocator;
   bool custom_allocator;
};

static struct native_surface *surface_ptr(VkSurfaceKHR handle)
{
   return (struct native_surface *)(uintptr_t)handle;
}

VkResult aluminos_wsi_surface_connect(VkInstance instance, VkSurfaceKHR handle, VkDevice device,
   const VkSwapchainCreateInfoKHR *info, struct aluminos_wsi_consumer *consumer)
{
   VkExtent2D extent;
   VkResult result=aluminos_wsi_surface_extent(instance,handle,&extent);
   if (result != VK_SUCCESS) return result;
   struct native_surface *surface=surface_ptr(handle);
   if (!surface->window.connect) return VK_ERROR_FEATURE_NOT_PRESENT;
   *consumer=(struct aluminos_wsi_consumer){0};
   return surface->window.connect(surface->window.owner,device,info,consumer);
}

VkResult aluminos_wsi_surface_extent(VkInstance instance, VkSurfaceKHR handle, VkExtent2D *extent)
{
   struct native_surface *surface = surface_ptr(handle);
   if (!surface || surface->instance != instance || !extent) return VK_ERROR_SURFACE_LOST_KHR;
   VkExtent2D current;
   VkResult result = surface->window.snapshot(surface->window.owner, &current);
   if (result != VK_SUCCESS) return result;
   if (current.width > surface->max_extent.width || current.height > surface->max_extent.height)
      return VK_ERROR_OUT_OF_DATE_KHR;
   /* A minimized window legitimately has zero extent. It cannot create a new
    * nonzero swapchain until restored; never substitute a fake desktop size. */
   *extent = current;
   return VK_SUCCESS;
}

VkResult aluminos_wsi_surface_create(VkInstance instance, const struct aluminos_wsi_window *window,
   VkExtent2D max_extent, const VkAllocationCallbacks *allocator, VkSurfaceKHR *output)
{
   if (!output) return VK_ERROR_INITIALIZATION_FAILED;
   *output = VK_NULL_HANDLE;
   if (!instance || !window || !window->owner || !window->retain || !window->release || !window->snapshot ||
       !max_extent.width || !max_extent.height ||
       (allocator && (!allocator->pfnAllocation || !allocator->pfnFree))) return VK_ERROR_INITIALIZATION_FAILED;
   struct native_surface *surface = allocator ? allocator->pfnAllocation(allocator->pUserData,
      sizeof(*surface), _Alignof(struct native_surface), VK_SYSTEM_ALLOCATION_SCOPE_OBJECT) : malloc(sizeof(*surface));
   if (!surface) return VK_ERROR_OUT_OF_HOST_MEMORY;
   *surface = (struct native_surface){.instance=instance, .window=*window, .max_extent=max_extent,
                                      .custom_allocator=allocator != NULL};
   if (allocator) surface->allocator = *allocator;
   VkResult result = window->retain(window->owner);
   if (result != VK_SUCCESS) {
      if (allocator) allocator->pfnFree(allocator->pUserData, surface);
      else free(surface);
      return result;
   }
   VkSurfaceKHR handle = (VkSurfaceKHR)(uintptr_t)surface;
   VkExtent2D extent;
   result = aluminos_wsi_surface_extent(instance, handle, &extent);
   if (result != VK_SUCCESS) {
      aluminos_wsi_surface_destroy(instance, handle);
      return result;
   }
   *output = handle;
   return VK_SUCCESS;
}

void aluminos_wsi_surface_destroy(VkInstance instance, VkSurfaceKHR handle)
{
   struct native_surface *surface = surface_ptr(handle);
   if (!surface) return;
   if (surface->instance != instance) return;
   surface->window.release(surface->window.owner);
   if (surface->custom_allocator) surface->allocator.pfnFree(surface->allocator.pUserData, surface);
   else free(surface);
}

VkResult aluminos_wsi_surface_capabilities(VkInstance instance, VkSurfaceKHR handle, VkSurfaceCapabilitiesKHR *caps)
{
   if (!caps) return VK_ERROR_INITIALIZATION_FAILED;
   VkExtent2D extent;
   VkResult result = aluminos_wsi_surface_extent(instance, handle, &extent);
   if (result != VK_SUCCESS) return result;
   *caps = (VkSurfaceCapabilitiesKHR){
      .minImageCount=2, .maxImageCount=0, .currentExtent=extent,
      .minImageExtent={1,1}, .maxImageExtent=surface_ptr(handle)->max_extent,
      .maxImageArrayLayers=1,
      .supportedTransforms=VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR,
      .currentTransform=VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR,
      .supportedCompositeAlpha=VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR,
      .supportedUsageFlags=VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT |
                           VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_SAMPLED_BIT |
                           VK_IMAGE_USAGE_STORAGE_BIT,
   };
   return VK_SUCCESS;
}

VkResult aluminos_wsi_surface_formats(uint32_t *count, VkSurfaceFormatKHR *formats)
{
   static const VkSurfaceFormatKHR supported[] = {
      {VK_FORMAT_B8G8R8A8_UNORM, VK_COLOR_SPACE_SRGB_NONLINEAR_KHR},
      {VK_FORMAT_R8G8B8A8_UNORM, VK_COLOR_SPACE_SRGB_NONLINEAR_KHR},
      {VK_FORMAT_B8G8R8A8_SRGB, VK_COLOR_SPACE_SRGB_NONLINEAR_KHR},
      {VK_FORMAT_R8G8B8A8_SRGB, VK_COLOR_SPACE_SRGB_NONLINEAR_KHR},
   };
   if (!count) return VK_ERROR_INITIALIZATION_FAILED;
   const uint32_t available = sizeof(supported) / sizeof(supported[0]);
   if (!formats) { *count=available; return VK_SUCCESS; }
   uint32_t written = *count < available ? *count : available;
   memcpy(formats, supported, written * sizeof(*formats));
   *count = written;
   return written < available ? VK_INCOMPLETE : VK_SUCCESS;
}

VkResult aluminos_wsi_surface_present_modes(VkInstance instance, VkSurfaceKHR handle, uint32_t *count, VkPresentModeKHR *modes)
{
   if (!count) return VK_ERROR_INITIALIZATION_FAILED;
   VkExtent2D extent;
   VkResult result=aluminos_wsi_surface_extent(instance,handle,&extent);
   if (result!=VK_SUCCESS) return result;
   VkPresentModeKHR supported[3]={VK_PRESENT_MODE_FIFO_KHR};
   uint32_t available=1;
   if (surface_ptr(handle)->window.immediate_present) supported[available++]=VK_PRESENT_MODE_IMMEDIATE_KHR;
   if (surface_ptr(handle)->window.mailbox_present) supported[available++]=VK_PRESENT_MODE_MAILBOX_KHR;
   if (!modes) {*count=available;return VK_SUCCESS;}
   uint32_t written=*count<available ? *count : available;
   memcpy(modes,supported,written*sizeof(*modes));*count=written;
   return written<available ? VK_INCOMPLETE : VK_SUCCESS;
}
