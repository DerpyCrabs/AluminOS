/* SPDX-License-Identifier: MIT */
#include "nvk_native_wsi.h"
#include "vk_physical_device.h"
#include <stdlib.h>
#include "nvk_entrypoints.h"
#include "vk_instance.h"

/* Surface entrypoints are deliberately not advertised until the native
 * swapchain/presentation implementation is installed. The common NVK dispatch
 * table can then use these definitions without a second global loader. */
VkResult aluminos_wsi_create_device_surface(VkPhysicalDevice physical, const struct aluminos_wsi_window *window,
   const VkAllocationCallbacks *allocator, VkSurfaceKHR *output)
{
   struct vk_physical_device *pdev = vk_physical_device_from_handle(physical);
   uint32_t limit = pdev->properties.maxImageDimension2D;
   return aluminos_wsi_surface_create(vk_instance_to_handle(pdev->instance), window,
                                     (VkExtent2D){limit,limit}, allocator, output);
}

VkBool32 aluminos_wsi_presentation_support(VkInstance instance, VkPhysicalDevice physical, uint32_t family)
{
   struct vk_physical_device *pdev = vk_physical_device_from_handle(physical);
   if (vk_instance_to_handle(pdev->instance) != instance)
      return VK_FALSE;

   uint32_t count = 0;
   PFN_vkGetPhysicalDeviceQueueFamilyProperties query = pdev->dispatch_table.GetPhysicalDeviceQueueFamilyProperties;
   query(physical, &count, NULL);
   if (family >= count)
      return VK_FALSE;

   count = family + 1;
   VkQueueFamilyProperties *properties = calloc(count, sizeof(*properties));
   if (!properties)
      return VK_FALSE;
   query(physical, &count, properties);
   VkBool32 supported = family < count && (properties[family].queueFlags & VK_QUEUE_GRAPHICS_BIT) != 0;
   free(properties);
   return supported;
}

VKAPI_ATTR void VKAPI_CALL nvk_DestroySurfaceKHR(VkInstance instance, VkSurfaceKHR surface,
                                                const VkAllocationCallbacks *allocator)
{
   (void)allocator; /* Stored at creation; Vulkan requires compatible callbacks. */
   aluminos_wsi_surface_destroy(instance, surface);
}

VKAPI_ATTR VkResult VKAPI_CALL nvk_GetPhysicalDeviceSurfaceSupportKHR(VkPhysicalDevice physical,
   uint32_t family, VkSurfaceKHR surface, VkBool32 *supported)
{
   struct vk_physical_device *pdev = vk_physical_device_from_handle(physical);
   *supported = VK_FALSE;
   VkExtent2D extent;
   VkResult result = aluminos_wsi_surface_extent(vk_instance_to_handle(pdev->instance), surface, &extent);
   if (result != VK_SUCCESS) return result;
   *supported = aluminos_wsi_presentation_support(vk_instance_to_handle(pdev->instance), physical, family);
   return VK_SUCCESS;
}

VKAPI_ATTR VkResult VKAPI_CALL nvk_GetPhysicalDeviceSurfaceCapabilitiesKHR(VkPhysicalDevice physical,
   VkSurfaceKHR surface, VkSurfaceCapabilitiesKHR *caps)
{
   struct vk_physical_device *pdev = vk_physical_device_from_handle(physical);
   return aluminos_wsi_surface_capabilities(vk_instance_to_handle(pdev->instance), surface, caps);
}

VKAPI_ATTR VkResult VKAPI_CALL nvk_GetPhysicalDeviceSurfaceFormatsKHR(VkPhysicalDevice physical,
   VkSurfaceKHR surface, uint32_t *count, VkSurfaceFormatKHR *formats)
{
   struct vk_physical_device *pdev = vk_physical_device_from_handle(physical);
   VkExtent2D extent;
   VkResult result = aluminos_wsi_surface_extent(vk_instance_to_handle(pdev->instance), surface, &extent);
   return result == VK_SUCCESS ? aluminos_wsi_surface_formats(count, formats) : result;
}

VKAPI_ATTR VkResult VKAPI_CALL nvk_GetPhysicalDeviceSurfacePresentModesKHR(VkPhysicalDevice physical,
   VkSurfaceKHR surface, uint32_t *count, VkPresentModeKHR *modes)
{
   struct vk_physical_device *pdev = vk_physical_device_from_handle(physical);
   VkExtent2D extent;
   VkResult result = aluminos_wsi_surface_extent(vk_instance_to_handle(pdev->instance), surface, &extent);
   return result == VK_SUCCESS ? aluminos_wsi_surface_present_modes(vk_instance_to_handle(pdev->instance),surface,count,modes) : result;
}

/* Both Mesa entrypoint tables dispatch to the same native window implementation. */
extern __typeof__(nvk_DestroySurfaceKHR) anv_DestroySurfaceKHR __attribute__((alias("nvk_DestroySurfaceKHR")));
extern __typeof__(nvk_GetPhysicalDeviceSurfaceSupportKHR) anv_GetPhysicalDeviceSurfaceSupportKHR __attribute__((alias("nvk_GetPhysicalDeviceSurfaceSupportKHR")));
extern __typeof__(nvk_GetPhysicalDeviceSurfaceCapabilitiesKHR) anv_GetPhysicalDeviceSurfaceCapabilitiesKHR __attribute__((alias("nvk_GetPhysicalDeviceSurfaceCapabilitiesKHR")));
extern __typeof__(nvk_GetPhysicalDeviceSurfaceFormatsKHR) anv_GetPhysicalDeviceSurfaceFormatsKHR __attribute__((alias("nvk_GetPhysicalDeviceSurfaceFormatsKHR")));
extern __typeof__(nvk_GetPhysicalDeviceSurfacePresentModesKHR) anv_GetPhysicalDeviceSurfacePresentModesKHR __attribute__((alias("nvk_GetPhysicalDeviceSurfacePresentModesKHR")));
