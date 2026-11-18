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

PFN_vkVoidFunction aluminos_nvk_application_proc(VkInstance instance,const char *name)
{
   if(!name)return NULL;
   /* Returning the raw driver's CreateInstance would bypass native admission.
    * Preserve this binding even when an app resolves GIPA through GIPA. */
   if(strcmp(name,"vkGetInstanceProcAddr")==0)return (PFN_vkVoidFunction)aluminos_nvk_application_proc;
   if(strcmp(name,"vkCreateInstance")==0)return (PFN_vkVoidFunction)create_instance;
   return aluminos_nvk_instance_proc(instance,name);
}

VkResult aluminos_wsi_application_surface(PFN_vkGetInstanceProcAddr lookup, uint64_t token, VkInstance instance,
   const VkAllocationCallbacks *allocator, VkSurfaceKHR *output)
{
   *output=VK_NULL_HANDLE;
   struct aluminos_wsi_window window={0};
   VkResult result=aluminos_window_v1_surface_owner(token,&window);
   if(result!=VK_SUCCESS)return result;
   /* This instance's admission names one physical GPU. Never use a process
    * global last device, a monitor index as a handle, or another instance. */
   PFN_vkEnumeratePhysicalDevices enumerate=(PFN_vkEnumeratePhysicalDevices)
      lookup(instance,"vkEnumeratePhysicalDevices");
   if(!enumerate)result=VK_ERROR_INITIALIZATION_FAILED;
   else {
      VkPhysicalDevice physical=VK_NULL_HANDLE;uint32_t count=1;
      result=enumerate(instance,&count,&physical);
      if(result>=0) {
         if(result!=VK_SUCCESS || count!=1 || !physical)result=VK_ERROR_INITIALIZATION_FAILED;
         else result=aluminos_wsi_create_device_surface(physical,&window,allocator,output);
      }
   }
   window.release(window.owner);
   return result;
}

VkResult aluminos_nvk_application_surface(uint64_t token, VkInstance instance,
   const VkAllocationCallbacks *allocator, VkSurfaceKHR *output)
{
   return aluminos_wsi_application_surface(aluminos_nvk_instance_proc, token, instance, allocator, output);
}

VkBool32 aluminos_nvk_application_support(VkInstance instance,VkPhysicalDevice physical,uint32_t family)
{
   if(!instance || !physical)return VK_FALSE;
   return aluminos_wsi_presentation_support(instance,physical,family);
}
