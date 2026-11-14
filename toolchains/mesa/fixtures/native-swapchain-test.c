/* SPDX-License-Identifier: MIT */
#include "nvk_native_swapchain.h"
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

struct test {unsigned leases, live, attempts, fail_at, signals; uint64_t sent, completed; VkExtent2D extent;};
static VkResult retain(void *p) {((struct test *)p)->leases++; return VK_SUCCESS;}
static void release(void *p) {assert(((struct test *)p)->leases--);}
static VkResult snapshot(void *p,VkExtent2D *e) {*e=((struct test *)p)->extent; return VK_SUCCESS;}
static VkResult create(void *p,const VkImageCreateInfo *info,VkImage *image,VkDeviceMemory *memory) {
   struct test *t=p; t->attempts++;
   assert(info->tiling==VK_IMAGE_TILING_OPTIMAL && info->extent.width==1280 && info->extent.height==720);
   assert(info->usage & VK_IMAGE_USAGE_SAMPLED_BIT);
   if (t->attempts==t->fail_at) return VK_ERROR_OUT_OF_DEVICE_MEMORY;
   *image=(VkImage)(uintptr_t)t->attempts; *memory=(VkDeviceMemory)(uintptr_t)t->attempts; t->live++; return VK_SUCCESS;
}
static void destroy(void *p,VkImage image,VkDeviceMemory memory) {
   struct test *t=p; assert(image && memory && t->live); t->live--;
}
static VkResult submit(void *p,VkQueue queue,VkImage image,uint32_t count,const VkSemaphore *waits,uint64_t *receipt) {
   struct test *t=p; assert(queue == (VkQueue)(uintptr_t)5 && image && count==1 && waits[0]==(VkSemaphore)(uintptr_t)42);
   *receipt=++t->sent; return VK_SUCCESS;
}
static VkResult poll(void *p,uint64_t receipt) {return receipt<=((struct test *)p)->completed ? VK_SUCCESS : VK_NOT_READY;}
static VkResult signal_acquire(void *p,VkSemaphore semaphore,VkFence fence) {
   assert(semaphore || fence); ((struct test *)p)->signals++; return VK_SUCCESS;
}
struct allocation {unsigned live; bool reject;};
static void *VKAPI_CALL allocate(void *p,size_t size,size_t alignment,VkSystemAllocationScope scope) {
   struct allocation *a=p; assert(alignment<=_Alignof(max_align_t) && scope==VK_SYSTEM_ALLOCATION_SCOPE_OBJECT);
   if (a->reject) return NULL;
   a->live++; return malloc(size);
}
static void VKAPI_CALL deallocate(void *p,void *memory) {
   struct allocation *a=p; assert(a->live); a->live--; free(memory);
}
int main(void) {
   struct test t={.extent={1280,720}};
   VkInstance instance=(VkInstance)(uintptr_t)1; VkSurfaceKHR surface;
   struct aluminos_wsi_window window={.owner=&t,.retain=retain,.release=release,.snapshot=snapshot};
   assert(aluminos_wsi_surface_create(instance,&window,(VkExtent2D){8192,8192},NULL,&surface)==VK_SUCCESS);
   struct aluminos_wsi_chain_ops ops={&t,0,create,destroy,submit,poll,signal_acquire};
   VkSwapchainCreateInfoKHR info={.sType=VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR,.surface=surface,
      .minImageCount=2,.imageFormat=VK_FORMAT_B8G8R8A8_UNORM,.imageColorSpace=VK_COLOR_SPACE_SRGB_NONLINEAR_KHR,
      .imageExtent={1280,720},.imageArrayLayers=1,.imageUsage=VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT,
      .imageSharingMode=VK_SHARING_MODE_EXCLUSIVE,.preTransform=VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR,
      .compositeAlpha=VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR,.presentMode=VK_PRESENT_MODE_FIFO_KHR};
   struct aluminos_wsi_chain *chain;
   struct allocation allocation={.reject=true};
   VkAllocationCallbacks allocator={.pUserData=&allocation,.pfnAllocation=allocate,.pfnFree=deallocate};
   assert(aluminos_wsi_chain_create(instance,&info,&ops,&allocator,&chain)==VK_ERROR_OUT_OF_HOST_MEMORY);
   assert(!chain && !t.attempts && !allocation.live);
   info.presentMode=VK_PRESENT_MODE_IMMEDIATE_KHR;
   assert(aluminos_wsi_chain_create(instance,&info,&ops,&allocator,&chain)==VK_ERROR_INITIALIZATION_FAILED);
   assert(!chain && !t.attempts);
   info.presentMode=VK_PRESENT_MODE_FIFO_KHR;
   allocation.reject=false;
   t.fail_at=2;
   assert(aluminos_wsi_chain_create(instance,&info,&ops,&allocator,&chain)==VK_ERROR_OUT_OF_DEVICE_MEMORY);
   assert(!chain && !t.live && !allocation.live);
   t.fail_at=0;
   assert(aluminos_wsi_chain_create(instance,&info,&ops,&allocator,&chain)==VK_SUCCESS && t.live==2 && allocation.live==1);
   uint32_t count=1; VkImage images[2]={0};
   assert(aluminos_wsi_chain_images(chain,&count,images)==VK_INCOMPLETE && count==1 && images[0] && !images[1]);
   uint32_t first,second,index=99; VkSemaphore semaphore=(VkSemaphore)(uintptr_t)42;
   assert(aluminos_wsi_chain_acquire(chain,semaphore,VK_NULL_HANDLE,&first)==VK_SUCCESS);
   assert(aluminos_wsi_chain_acquire(chain,VK_NULL_HANDLE,(VkFence)(uintptr_t)7,&second)==VK_SUCCESS && first!=second);
   assert(aluminos_wsi_chain_acquire(chain,semaphore,VK_NULL_HANDLE,&index)==VK_NOT_READY && index==99 && t.signals==2);
   assert(aluminos_wsi_chain_present(chain,(VkQueue)(uintptr_t)5,first,1,&semaphore)==VK_SUCCESS);
   assert(aluminos_wsi_chain_present(chain,(VkQueue)(uintptr_t)5,first,1,&semaphore)==VK_ERROR_INITIALIZATION_FAILED);
   assert(aluminos_wsi_chain_destroy(chain)==VK_NOT_READY && t.live==2 && allocation.live==1);
   assert(aluminos_wsi_chain_acquire(chain,semaphore,VK_NULL_HANDLE,&index)==VK_NOT_READY);
   t.completed=1;
   assert(aluminos_wsi_chain_acquire(chain,semaphore,VK_NULL_HANDLE,&index)==VK_SUCCESS && index==first);
   t.extent.width=1920;
   assert(aluminos_wsi_chain_acquire(chain,semaphore,VK_NULL_HANDLE,&index)==VK_ERROR_OUT_OF_DATE_KHR);
   aluminos_wsi_chain_retire(chain);
   t.extent.width=1280;
   assert(aluminos_wsi_chain_acquire(chain,semaphore,VK_NULL_HANDLE,&index)==VK_ERROR_OUT_OF_DATE_KHR);
   assert(aluminos_wsi_chain_present(chain,(VkQueue)(uintptr_t)5,second,1,&semaphore)==VK_SUCCESS);
   assert(aluminos_wsi_chain_destroy(chain)==VK_NOT_READY && t.live==2 && allocation.live==1);
   t.completed=2;
   assert(aluminos_wsi_chain_destroy(chain)==VK_SUCCESS && !t.live && !allocation.live);
   aluminos_wsi_surface_destroy(instance,surface); assert(!t.leases);
   window.immediate_present=VK_TRUE;
   assert(aluminos_wsi_surface_create(instance,&window,(VkExtent2D){8192,8192},NULL,&surface)==VK_SUCCESS);
   info.surface=surface;info.presentMode=VK_PRESENT_MODE_IMMEDIATE_KHR;
   assert(aluminos_wsi_chain_create(instance,&info,&ops,&allocator,&chain)==VK_SUCCESS && t.live==2);
   assert(aluminos_wsi_chain_destroy(chain)==VK_SUCCESS && !t.live);
   ops.preferred_images=3;
   assert(info.minImageCount==2);
   assert(aluminos_wsi_chain_create(instance,&info,&ops,&allocator,&chain)==VK_SUCCESS && t.live==3);
   count=0;assert(aluminos_wsi_chain_images(chain,&count,NULL)==VK_SUCCESS && count==3);
   uint32_t slots[3];
   for(unsigned n=0;n<3;n++)assert(aluminos_wsi_chain_acquire(chain,semaphore,VK_NULL_HANDLE,&slots[n])==VK_SUCCESS);
   assert(slots[0]!=slots[1] && slots[1]!=slots[2] && slots[0]!=slots[2]);
   assert(aluminos_wsi_chain_acquire(chain,semaphore,VK_NULL_HANDLE,&index)==VK_NOT_READY);
   assert(aluminos_wsi_chain_destroy(chain)==VK_SUCCESS && !t.live);
   aluminos_wsi_surface_destroy(instance,surface);assert(!t.leases);
   puts("Native swapchain: allocation rollback, GPU-reader retirement, semaphore handoff and resize verified");
}
