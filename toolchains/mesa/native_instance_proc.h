/* SPDX-License-Identifier: MIT */
#pragma once
#include <vulkan/vulkan.h>
#include <string.h>
/* The native runtime has no Vulkan loader/layer registry. Report that fact
 * through the standard enumeration contract; delegate actual driver functions. */
static VkResult VKAPI_CALL native_instance_layers(uint32_t *count, VkLayerProperties *properties)
{
   (void)properties;
   *count=0;
   return VK_SUCCESS;
}
static inline PFN_vkVoidFunction
native_instance_proc(PFN_vkGetInstanceProcAddr driver, VkInstance instance, const char *name)
{
   if (name && strcmp(name, "vkEnumerateInstanceLayerProperties") == 0)
      return (PFN_vkVoidFunction)native_instance_layers;
   return driver(instance, name);
}
