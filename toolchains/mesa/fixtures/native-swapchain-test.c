/* SPDX-License-Identifier: MIT */
#include "nvk_native_swapchain.h"
#include <assert.h>
#include <stdint.h>
#include <stdio.h>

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
static VkResult submit(void *p,VkImage image,uint32_t count,const VkSemaphore *waits,uint64_t *receipt) {
   struct test *t=p; assert(image && count==1 && waits[0]==(VkSemaphore)(uintptr_t)42);
   *receipt=++t->sent; return VK_SUCCESS;
}
static VkResult poll(void *p,uint64_t receipt) {return receipt<=((struct test *)p)->completed ? VK_SUCCESS : VK_NOT_READY;}
static VkResult signal_acquire(void *p,VkSemaphore semaphore,VkFence fence) {
   assert(semaphore || fence); ((struct test *)p)->signals++; return VK_SUCCESS;
}
int main(void) {
   struct test t={.extent={1280,720}};
   VkInstance instance=(VkInstance)(uintptr_t)1; VkSurfaceKHR surface;
   struct aluminos_wsi_window window={&t,retain,release,snapshot};
   assert(aluminos_wsi_surface_create(instance,&window,(VkExtent2D){8192,8192},NULL,&surface)==VK_SUCCESS);
   struct aluminos_wsi_chain_ops ops={&t,create,destroy,submit,poll,signal_acquire};
   VkSwapchainCreateInfoKHR info={.sType=VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR,.surface=surface,
      .minImageCount=2,.imageFormat=VK_FORMAT_B8G8R8A8_UNORM,.imageColorSpace=VK_COLOR_SPACE_SRGB_NONLINEAR_KHR,
      .imageExtent={1280,720},.imageArrayLayers=1,.imageUsage=VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT,
      .imageSharingMode=VK_SHARING_MODE_EXCLUSIVE,.preTransform=VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR,
      .compositeAlpha=VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR,.presentMode=VK_PRESENT_MODE_FIFO_KHR};
   struct aluminos_wsi_chain *chain;
   t.fail_at=2;
   assert(aluminos_wsi_chain_create(instance,&info,&ops,&chain)==VK_ERROR_OUT_OF_DEVICE_MEMORY);
   assert(!chain && !t.live);
   t.fail_at=0;
   assert(aluminos_wsi_chain_create(instance,&info,&ops,&chain)==VK_SUCCESS && t.live==2);
   uint32_t count=1; VkImage images[2]={0};
   assert(aluminos_wsi_chain_images(chain,&count,images)==VK_INCOMPLETE && count==1 && images[0] && !images[1]);
   uint32_t first,second,index=99; VkSemaphore semaphore=(VkSemaphore)(uintptr_t)42;
   assert(aluminos_wsi_chain_acquire(chain,semaphore,VK_NULL_HANDLE,&first)==VK_SUCCESS);
   assert(aluminos_wsi_chain_acquire(chain,VK_NULL_HANDLE,(VkFence)(uintptr_t)7,&second)==VK_SUCCESS && first!=second);
   assert(aluminos_wsi_chain_acquire(chain,semaphore,VK_NULL_HANDLE,&index)==VK_NOT_READY && index==99 && t.signals==2);
   assert(aluminos_wsi_chain_present(chain,first,1,&semaphore)==VK_SUCCESS);
   assert(aluminos_wsi_chain_present(chain,first,1,&semaphore)==VK_ERROR_INITIALIZATION_FAILED);
   assert(aluminos_wsi_chain_destroy(chain)==VK_NOT_READY && t.live==2);
   assert(aluminos_wsi_chain_acquire(chain,semaphore,VK_NULL_HANDLE,&index)==VK_NOT_READY);
   t.completed=1;
   assert(aluminos_wsi_chain_acquire(chain,semaphore,VK_NULL_HANDLE,&index)==VK_SUCCESS && index==first);
   t.extent.width=1920;
   assert(aluminos_wsi_chain_acquire(chain,semaphore,VK_NULL_HANDLE,&index)==VK_ERROR_OUT_OF_DATE_KHR);
   aluminos_wsi_chain_retire(chain);
   t.extent.width=1280;
   assert(aluminos_wsi_chain_acquire(chain,semaphore,VK_NULL_HANDLE,&index)==VK_ERROR_OUT_OF_DATE_KHR);
   assert(aluminos_wsi_chain_present(chain,second,1,&semaphore)==VK_SUCCESS);
   assert(aluminos_wsi_chain_destroy(chain)==VK_NOT_READY && t.live==2);
   t.completed=2;
   assert(aluminos_wsi_chain_destroy(chain)==VK_SUCCESS && !t.live);
   aluminos_wsi_surface_destroy(instance,surface); assert(!t.leases);
   puts("Native swapchain: allocation rollback, GPU-reader retirement, semaphore handoff and resize verified");
}
