/* SPDX-License-Identifier: MIT */
#include "nvk_native_wsi.h"
#include "nvk_physical_device.h"
#include "nvk_entrypoints.h"
#include "vk_instance.h"

/* Surface entrypoints are deliberately not advertised until the native
 * swapchain/presentation implementation is installed. The common NVK dispatch
 * table can then use these definitions without a second global loader. */
VkResult aluminos_nvk_surface_create(VkPhysicalDevice physical, const struct aluminos_wsi_window *window,
   const VkAllocationCallbacks *allocator, VkSurfaceKHR *output)
{
   struct nvk_physical_device *pdev = nvk_physical_device_from_handle(physical);
   uint32_t limit = pdev->vk.properties.maxImageDimension2D;
   return aluminos_wsi_surface_create(vk_instance_to_handle(pdev->vk.instance), window,
                                     (VkExtent2D){limit,limit}, allocator, output);
}

VkBool32 aluminos_nvk_presentation_support(VkInstance instance, VkPhysicalDevice physical, uint32_t family)
{
   struct nvk_physical_device *pdev = nvk_physical_device_from_handle(physical);
   return vk_instance_to_handle(pdev->vk.instance) == instance && family < pdev->queue_family_count &&
          (pdev->queue_families[family].queue_flags & VK_QUEUE_GRAPHICS_BIT) != 0;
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
   struct nvk_physical_device *pdev = nvk_physical_device_from_handle(physical);
   *supported = VK_FALSE;
   VkExtent2D extent;
   VkResult result = aluminos_wsi_surface_extent(vk_instance_to_handle(pdev->vk.instance), surface, &extent);
   if (result != VK_SUCCESS) return result;
   if (family < pdev->queue_family_count &&
       (pdev->queue_families[family].queue_flags & VK_QUEUE_GRAPHICS_BIT)) *supported=VK_TRUE;
   return VK_SUCCESS;
}

VKAPI_ATTR VkResult VKAPI_CALL nvk_GetPhysicalDeviceSurfaceCapabilitiesKHR(VkPhysicalDevice physical,
   VkSurfaceKHR surface, VkSurfaceCapabilitiesKHR *caps)
{
   struct nvk_physical_device *pdev = nvk_physical_device_from_handle(physical);
   return aluminos_wsi_surface_capabilities(vk_instance_to_handle(pdev->vk.instance), surface, caps);
}

VKAPI_ATTR VkResult VKAPI_CALL nvk_GetPhysicalDeviceSurfaceFormatsKHR(VkPhysicalDevice physical,
   VkSurfaceKHR surface, uint32_t *count, VkSurfaceFormatKHR *formats)
{
   struct nvk_physical_device *pdev = nvk_physical_device_from_handle(physical);
   VkExtent2D extent;
   VkResult result = aluminos_wsi_surface_extent(vk_instance_to_handle(pdev->vk.instance), surface, &extent);
   return result == VK_SUCCESS ? aluminos_wsi_surface_formats(count, formats) : result;
}

VKAPI_ATTR VkResult VKAPI_CALL nvk_GetPhysicalDeviceSurfacePresentModesKHR(VkPhysicalDevice physical,
   VkSurfaceKHR surface, uint32_t *count, VkPresentModeKHR *modes)
{
   struct nvk_physical_device *pdev = nvk_physical_device_from_handle(physical);
   VkExtent2D extent;
   VkResult result = aluminos_wsi_surface_extent(vk_instance_to_handle(pdev->vk.instance), surface, &extent);
   return result == VK_SUCCESS ? aluminos_wsi_surface_present_modes(vk_instance_to_handle(pdev->vk.instance),surface,count,modes) : result;
}
