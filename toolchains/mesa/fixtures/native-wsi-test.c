/* SPDX-License-Identifier: MIT */
#include "nvk_native_wsi.h"
#include <assert.h>
#include <stdlib.h>
#include <stdio.h>
#include <string.h>

struct owner {unsigned leases; bool closed, reject; VkExtent2D extent;};
static VkResult retain(void *context) {
   struct owner *o=context;
   if (o->reject) return VK_ERROR_SURFACE_LOST_KHR;
   o->leases++; return VK_SUCCESS;
}
static void release(void *context) {struct owner *o=context; assert(o->leases); o->leases--;}
static VkResult snapshot(void *context, VkExtent2D *extent) {
   struct owner *o=context; assert(o->leases);
   if (o->closed) return VK_ERROR_SURFACE_LOST_KHR;
   *extent=o->extent; return VK_SUCCESS;
}
struct allocation {unsigned count; bool reject;};
static void *VKAPI_CALL allocate(void *context, size_t size, size_t alignment, VkSystemAllocationScope scope) {
   struct allocation *a=context; assert(alignment<=_Alignof(max_align_t));
   assert(scope==VK_SYSTEM_ALLOCATION_SCOPE_OBJECT);
   if (a->reject) return NULL;
   a->count++; return malloc(size);
}
static void VKAPI_CALL deallocate(void *context, void *memory) {
   struct allocation *a=context; assert(a->count); a->count--; free(memory);
}
int main(void) {
   VkInstance instance=(VkInstance)(uintptr_t)1;
   struct owner owner={.extent={1280,720}};
   struct aluminos_wsi_window window={.owner=&owner,.retain=retain,.release=release,.snapshot=snapshot};
   struct allocation memory={0};
   VkAllocationCallbacks allocator={.pUserData=&memory,.pfnAllocation=allocate,.pfnFree=deallocate};
   VkSurfaceKHR surface;
   assert(aluminos_wsi_surface_create(instance,&window,(VkExtent2D){8192,8192},&allocator,&surface)==VK_SUCCESS);
   assert(owner.leases==1 && memory.count==1);
   VkSurfaceCapabilitiesKHR caps;
   assert(aluminos_wsi_surface_capabilities(instance,surface,&caps)==VK_SUCCESS);
   assert(caps.currentExtent.width==1280 && caps.currentExtent.height==720);
   owner.extent=(VkExtent2D){1920,1080};
   assert(aluminos_wsi_surface_capabilities(instance,surface,&caps)==VK_SUCCESS && caps.currentExtent.width==1920);
   owner.extent=(VkExtent2D){0,0};
   assert(aluminos_wsi_surface_capabilities(instance,surface,&caps)==VK_SUCCESS && caps.currentExtent.width==0);
   owner.extent=(VkExtent2D){9000,1000};
   assert(aluminos_wsi_surface_capabilities(instance,surface,&caps)==VK_ERROR_OUT_OF_DATE_KHR);
   owner.closed=true;
   assert(aluminos_wsi_surface_capabilities(instance,surface,&caps)==VK_ERROR_SURFACE_LOST_KHR);
   assert(owner.leases==1); /* close does not invalidate retained metadata */
   aluminos_wsi_surface_destroy(instance,surface);
   assert(owner.leases==0 && memory.count==0);
   surface=(VkSurfaceKHR)(uintptr_t)123;
   assert(aluminos_wsi_surface_create(instance,&window,(VkExtent2D){8192,8192},&allocator,&surface)==VK_ERROR_SURFACE_LOST_KHR);
   assert(!surface && !owner.leases && !memory.count);
   owner.closed=false; owner.reject=true;
   assert(aluminos_wsi_surface_create(instance,&window,(VkExtent2D){8192,8192},&allocator,&surface)==VK_ERROR_SURFACE_LOST_KHR);
   assert(!surface && !owner.leases && !memory.count);
   owner.reject=false; memory.reject=true;
   assert(aluminos_wsi_surface_create(instance,&window,(VkExtent2D){8192,8192},&allocator,&surface)==VK_ERROR_OUT_OF_HOST_MEMORY);
   assert(!surface && !owner.leases && !memory.count);
   uint32_t count=0;
   assert(aluminos_wsi_surface_formats(&count,NULL)==VK_SUCCESS && count==4);
   VkSurfaceFormatKHR formats[4]; memset(formats,0,sizeof(formats)); count=1;
   assert(aluminos_wsi_surface_formats(&count,formats)==VK_INCOMPLETE && count==1);
   assert(formats[0].format==VK_FORMAT_B8G8R8A8_UNORM && formats[1].format==VK_FORMAT_UNDEFINED);
   count=4; assert(aluminos_wsi_surface_formats(&count,formats)==VK_SUCCESS && count==4);
   assert(formats[0].format==VK_FORMAT_B8G8R8A8_UNORM && formats[1].format==VK_FORMAT_R8G8B8A8_UNORM);
   assert(formats[2].format==VK_FORMAT_B8G8R8A8_SRGB && formats[3].format==VK_FORMAT_R8G8B8A8_SRGB);
   for (uint32_t i=0;i<count;i++) assert(formats[i].colorSpace==VK_COLOR_SPACE_SRGB_NONLINEAR_KHR);
   memory.reject=false;owner.extent=(VkExtent2D){1280,720};
   assert(aluminos_wsi_surface_create(instance,&window,(VkExtent2D){8192,8192},&allocator,&surface)==VK_SUCCESS);
   VkPresentModeKHR mode=VK_PRESENT_MODE_IMMEDIATE_KHR; count=0;
   assert(aluminos_wsi_surface_present_modes(instance,surface,&count,&mode)==VK_INCOMPLETE && count==0);
   assert(mode==VK_PRESENT_MODE_IMMEDIATE_KHR);
   count=1; assert(aluminos_wsi_surface_present_modes(instance,surface,&count,&mode)==VK_SUCCESS && mode==VK_PRESENT_MODE_FIFO_KHR);
   aluminos_wsi_surface_destroy(instance,surface);
   window.immediate_present=VK_TRUE;
   assert(aluminos_wsi_surface_create(instance,&window,(VkExtent2D){8192,8192},&allocator,&surface)==VK_SUCCESS);
   count=0;assert(aluminos_wsi_surface_present_modes(instance,surface,&count,NULL)==VK_SUCCESS && count==2);
   VkPresentModeKHR modes[2];count=1;
   assert(aluminos_wsi_surface_present_modes(instance,surface,&count,modes)==VK_INCOMPLETE && count==1 && modes[0]==VK_PRESENT_MODE_FIFO_KHR);
   count=2;assert(aluminos_wsi_surface_present_modes(instance,surface,&count,modes)==VK_SUCCESS && count==2 && modes[1]==VK_PRESENT_MODE_IMMEDIATE_KHR);
   aluminos_wsi_surface_destroy(instance,surface);
   window.immediate_present=VK_FALSE;
   window.mailbox_present=VK_TRUE;
   assert(aluminos_wsi_surface_create(instance,&window,(VkExtent2D){8192,8192},&allocator,&surface)==VK_SUCCESS);
   count=2;
   assert(aluminos_wsi_surface_present_modes(instance,surface,&count,modes)==VK_SUCCESS);
   assert(count==2 && modes[0]==VK_PRESENT_MODE_FIFO_KHR && modes[1]==VK_PRESENT_MODE_MAILBOX_KHR);
   aluminos_wsi_surface_destroy(instance,surface);
   assert(owner.leases==0 && memory.count==0);
   puts("Native WSI surfaces: retained close/resize, allocation rollback and Vulkan enumeration verified");
}
