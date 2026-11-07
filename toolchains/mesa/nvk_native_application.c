/* SPDX-License-Identifier: MIT */
#include "nvk_native_application.h"
extern PFN_vkVoidFunction aluminos_nvk_instance_proc(VkInstance, const char *);
#include <string.h>

static VkResult VKAPI_CALL create_instance(const VkInstanceCreateInfo *info,
   const VkAllocationCallbacks *allocator,VkInstance *output)
{
   *output=VK_NULL_HANDLE;
   struct aluminos_nvk_application_gpu lease={0};
   VkResult result=aluminos_window_v1_gpu_acquire(&lease);
   if(result!=VK_SUCCESS)return result;
   return aluminos_nvk_application_instance(&lease,info,allocator,output);
}

PFN_vkVoidFunction aluminos_window_v1_vulkan_proc(VkInstance instance,const char *name)
{
   if(!name)return NULL;
   /* Returning the raw driver's CreateInstance would bypass native admission.
    * Preserve this binding even when an app resolves GIPA through GIPA. */
   if(strcmp(name,"vkGetInstanceProcAddr")==0)return (PFN_vkVoidFunction)aluminos_window_v1_vulkan_proc;
   if(strcmp(name,"vkCreateInstance")==0)return (PFN_vkVoidFunction)create_instance;
   return aluminos_nvk_instance_proc(instance,name);
}
