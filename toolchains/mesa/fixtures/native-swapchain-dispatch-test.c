/* SPDX-License-Identifier: MIT */
#include <assert.h>
#include <stdio.h>
#include "nvk_native_swapchain_dispatch.c"

static unsigned allocations,images,connections,wait_batches,fenced_batches,owned_created,owned_destroyed,prepared,wait_calls;
static VkResult submit_result=VK_SUCCESS;
static void *VKAPI_CALL allocate(void *p,size_t n,size_t align,VkSystemAllocationScope scope) {
   (void)p;(void)align;(void)scope; allocations++; return malloc(n);
}
static void VKAPI_CALL deallocate(void *p,void *memory) {(void)p; if(memory){assert(allocations);allocations--;free(memory);}}
VkResult aluminos_nvk_swapchain_image_create(VkDevice d,const VkImageCreateInfo *i,VkImage *image,VkDeviceMemory *memory) {
   (void)d;assert(i->tiling==VK_IMAGE_TILING_OPTIMAL);images++;
   *image=(VkImage)(uintptr_t)images;*memory=(VkDeviceMemory)(uintptr_t)images;return VK_SUCCESS;
}
void aluminos_nvk_swapchain_image_destroy(VkDevice d,VkImage i,VkDeviceMemory m) {(void)d;assert(i&&m&&images);images--;}
static VkResult VKAPI_CALL submit(VkQueue q,uint32_t count,const VkSubmitInfo *info,VkFence fence) {
   assert(q && count==1 && !info->commandBufferCount);
   assert(info->waitSemaphoreCount==(fence ? 2u : 1u));
   for (uint32_t i=0;i<info->waitSemaphoreCount;i++)
      assert(info->pWaitSemaphores[i] && info->pWaitDstStageMask[i]==VK_PIPELINE_STAGE_ALL_COMMANDS_BIT);
   if (fence) fenced_batches++; else wait_batches++;
   return submit_result;
}
struct owner {unsigned leases,submitted,waits; uint64_t completed,displaced,last_wait_receipt; VkResult wait_result; bool fail,owned,prepared;};
static VkResult retain(void *p) {((struct owner *)p)->leases++;return VK_SUCCESS;}
static void release(void *p) {assert(((struct owner *)p)->leases--);}
static VkResult snapshot(void *p,VkExtent2D *e) {(void)p;*e=(VkExtent2D){1280,720};return VK_SUCCESS;}
static VkResult consume(void *p,VkQueue q,VkImage i,uint64_t *receipt) {
   struct owner *o=p; assert(q && i);
   if(o->fail)return VK_ERROR_SURFACE_LOST_KHR;
   *receipt=++o->submitted;return VK_SUCCESS;
}
static VkResult poll(void *p,uint64_t receipt) {
   struct owner *o=p;
   return receipt<=o->completed || receipt==o->displaced ? VK_SUCCESS : VK_NOT_READY;
}
static VkResult wait_presented(void *p,uint64_t receipt,uint64_t timeout) {
   struct owner *o=p;
   assert(receipt==o->submitted);
   (void)timeout;
   return o->wait_result;
}
static VkResult disconnect(void *p) {(void)p;assert(connections);connections--;return VK_SUCCESS;}
static VkResult owned_create(void *p,const VkImageCreateInfo *info,VkImage *image,VkDeviceMemory *memory) {
   assert(((struct owner *)p)->owned);owned_created++;
   return aluminos_nvk_swapchain_image_create(VK_NULL_HANDLE,info,image,memory);
}
static void owned_destroy(void *p,VkImage image,VkDeviceMemory memory) {
   assert(((struct owner *)p)->prepared);owned_destroyed++;
   aluminos_nvk_swapchain_image_destroy(VK_NULL_HANDLE,image,memory);
}
static VkResult prepare_destroy(void *p) {((struct owner *)p)->prepared=true;prepared++;return VK_SUCCESS;}
static VkResult wait_retired(void *p,uint64_t receipt,uint64_t timeout) {
   struct owner *o=p;
   assert((receipt || o->owned) && receipt<=o->submitted && timeout);wait_calls++;o->waits++;o->last_wait_receipt=receipt;
   if(o->wait_result==VK_SUCCESS) {
      if(receipt)o->completed=receipt;
      else o->displaced=o->submitted;
   }
   return o->wait_result;
}
static VkResult consume_region(void *p,VkQueue queue,VkImage image,uint64_t *receipt,const VkPresentRegionKHR *region,const VkSubmitInfo *info) {
   assert(submit(queue,1,info,(VkFence)(uintptr_t)1)==VK_SUCCESS);
   assert(region && region->rectangleCount == 1);
   const VkRectLayerKHR *r = region->pRectangles;
   assert(r->offset.x == 7 && r->offset.y == 11 && r->extent.width == 16 && r->extent.height == 32 && !r->layer);
   return consume(p,queue,image,receipt);
}
static VkResult connect(void *p,VkDevice device,const VkSwapchainCreateInfoKHR *info,struct aluminos_wsi_consumer *out) {
   assert(device && info->minImageCount==2);connections++;
   *out=(struct aluminos_wsi_consumer){.context=p,.submit=consume,.poll=poll,.disconnect=disconnect,.wait_presented=wait_presented};
   if(((struct owner *)p)->owned) {out->submit_region=consume_region;out->create_image=owned_create;out->destroy_image=owned_destroy;out->prepare_destroy=prepare_destroy;out->wait_retired=wait_retired;}
   return VK_SUCCESS;
}
int main(void) {
   struct vk_instance instance={0};
   struct vk_physical_device physical={.instance=&instance};
   struct vk_device device={.physical=&physical,.alloc={.pfnAllocation=allocate,.pfnFree=deallocate},.dispatch_table={.QueueSubmit=submit}};
   VkDevice d=(VkDevice)&device;
   struct vk_queue queue={.base={&device}};VkQueue q=(VkQueue)&queue;
   struct vk_semaphore semaphore={.base={&device},.type=VK_SEMAPHORE_TYPE_BINARY};
   VkSemaphore sem=(VkSemaphore)(uintptr_t)&semaphore;
   struct owner owners[2]={{.owned=true,.wait_result=VK_NOT_READY},{0}};VkSurfaceKHR surfaces[2];VkSwapchainKHR chains[2];uint32_t indices[2];
   for(unsigned i=0;i<2;i++) {
      struct aluminos_wsi_window w={&owners[i],retain,release,snapshot,connect,i==0,0};
      assert(aluminos_wsi_surface_create((VkInstance)&instance,&w,(VkExtent2D){8192,8192},NULL,&surfaces[i])==VK_SUCCESS);
      VkSwapchainCreateInfoKHR info={.sType=VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR,.surface=surfaces[i],.minImageCount=2,
         .imageFormat=VK_FORMAT_B8G8R8A8_UNORM,.imageColorSpace=VK_COLOR_SPACE_SRGB_NONLINEAR_KHR,.imageExtent={1280,720},
         .imageArrayLayers=1,.imageUsage=VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT,.imageSharingMode=VK_SHARING_MODE_EXCLUSIVE,
         .preTransform=VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR,.compositeAlpha=VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR,.presentMode=i==0 ? VK_PRESENT_MODE_IMMEDIATE_KHR : VK_PRESENT_MODE_FIFO_KHR};
      assert(nvk_CreateSwapchainKHR(d,&info,NULL,&chains[i])==VK_SUCCESS);
      assert(nvk_AcquireNextImageKHR(d,chains[i],0,sem,VK_NULL_HANDLE,&indices[i])==VK_SUCCESS);
   }
   VkResult results[2];
   VkPresentInfoKHR present={.sType=VK_STRUCTURE_TYPE_PRESENT_INFO_KHR,.waitSemaphoreCount=1,.pWaitSemaphores=&sem,
      .swapchainCount=2,.pSwapchains=chains,.pImageIndices=indices,.pResults=results};
   /* A malformed first presentation must not suppress the valid second one;
    * the binary render-finished wait is consumed once for the entire batch. */
   uint32_t valid=indices[0];indices[0]=99;
   assert(nvk_QueuePresentKHR(q,&present)==VK_ERROR_INITIALIZATION_FAILED);
   assert(results[0]==VK_ERROR_INITIALIZATION_FAILED && results[1]==VK_SUCCESS && wait_batches==1);
   assert(!owners[0].submitted && owners[1].submitted==1);indices[0]=valid;
   VkRectLayerKHR rect = {.offset={7,11},.extent={16,32}};
   VkPresentRegionKHR region = {.rectangleCount=1,.pRectangles=&rect};
   VkPresentRegionsKHR regions = {.sType=VK_STRUCTURE_TYPE_PRESENT_REGIONS_KHR,.swapchainCount=1,.pRegions=&region};
   present.pNext=&regions;
   struct vk_semaphore second_sem={.base={&device},.type=VK_SEMAPHORE_TYPE_BINARY};
   VkSemaphore waits[]={sem,(VkSemaphore)(uintptr_t)&second_sem};
   present.waitSemaphoreCount=2; present.pWaitSemaphores=waits;
   present.swapchainCount=1;
   assert(nvk_QueuePresentKHR(q,&present)==VK_SUCCESS && owners[0].submitted==1 && wait_batches==1 && fenced_batches==1);
   uint32_t index=99;
   uint32_t count=0;
   assert(nvk_GetSwapchainImagesKHR(d,chains[0],&count,NULL)==VK_SUCCESS && count==4);
   for (uint32_t slot=1;slot<count;slot++) {
      assert(nvk_AcquireNextImageKHR(d,chains[0],0,sem,VK_NULL_HANDLE,&indices[0])==VK_SUCCESS);
      assert(nvk_QueuePresentKHR(q,&present)==VK_SUCCESS);
   }
   assert(nvk_AcquireNextImageKHR(d,chains[0],0,sem,VK_NULL_HANDLE,&index)==VK_NOT_READY);
   assert(nvk_AcquireNextImageKHR(d,chains[0],100000,sem,VK_NULL_HANDLE,&index)==VK_TIMEOUT);
   owners[0].wait_result=VK_SUCCESS;
   unsigned before=owners[0].waits;
   assert(nvk_AcquireNextImageKHR(d,chains[0],1000000000,sem,VK_NULL_HANDLE,&index)==VK_SUCCESS);
   assert(index==indices[0] && owners[0].last_wait_receipt==0 && owners[0].waits==before+1);
   assert(poll(&owners[0],1)==VK_NOT_READY && owners[0].displaced==4);
   /* A normal consumer without notifications can still poll, but cannot
    * service a blocking acquire once all producer slots are occupied. */
   assert(nvk_AcquireNextImageKHR(d,chains[1],0,sem,VK_NULL_HANDLE,&index)==VK_SUCCESS);
   index=99;
   assert(nvk_AcquireNextImageKHR(d,chains[1],0,sem,VK_NULL_HANDLE,&index)==VK_NOT_READY && index==99);
   assert(nvk_AcquireNextImageKHR(d,chains[1],UINT64_MAX,sem,VK_NULL_HANDLE,&index)==VK_ERROR_FEATURE_NOT_PRESENT && index==99);
   assert(!owners[1].waits && !device.lost);
   present.pNext=NULL; present.swapchainCount=2; present.waitSemaphoreCount=1;
   submit_result=VK_ERROR_DEVICE_LOST;
   assert(nvk_QueuePresentKHR(q,&present)==VK_ERROR_DEVICE_LOST && results[0]==VK_ERROR_DEVICE_LOST && owners[0].submitted==4);
   /* Missing or failed retirement notification must quarantine the complete
    * chain. A later successful notification retires the exact pending receipt. */
   unsigned live_images=images,live_allocations=allocations;
   nvk_DestroySwapchainKHR(d,chains[1],NULL);
   assert(device.lost && images==live_images && allocations==live_allocations && connections==2);
   assert(owners[1].leases && !owners[1].completed && !owners[1].waits);
   swapchain(chains[1])->consumer.wait_retired=wait_retired;
   owners[1].wait_result=VK_ERROR_DEVICE_LOST;
   device.lost=false;
   nvk_DestroySwapchainKHR(d,chains[1],NULL);
   assert(device.lost && images==live_images && allocations==live_allocations && connections==2);
   assert(owners[1].leases && !owners[1].completed && owners[1].waits==1 && owners[1].last_wait_receipt==1);
   device.lost=false;
   owners[1].wait_result=VK_SUCCESS;
   nvk_DestroySwapchainKHR(d,chains[1],NULL);
   assert(!device.lost && owners[1].completed==1 && owners[1].waits==2 && owners[1].last_wait_receipt==1);
   assert(images==live_images-2 && allocations<live_allocations && connections==1);
   aluminos_wsi_surface_destroy((VkInstance)&instance,surfaces[1]);assert(!owners[1].leases);
   owners[0].completed=owners[0].submitted;
   nvk_DestroySwapchainKHR(d,chains[0],NULL);
   VkSwapchainCreateInfoKHR storage_info={.sType=VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR,.surface=surfaces[0],.minImageCount=2,
      .imageFormat=VK_FORMAT_B8G8R8A8_UNORM,.imageColorSpace=VK_COLOR_SPACE_SRGB_NONLINEAR_KHR,.imageExtent={1280,720},
      .imageArrayLayers=1,.imageUsage=VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT|VK_IMAGE_USAGE_STORAGE_BIT,
      .imageSharingMode=VK_SHARING_MODE_EXCLUSIVE,.preTransform=VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR,
      .compositeAlpha=VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR,.presentMode=VK_PRESENT_MODE_IMMEDIATE_KHR};
   VkSwapchainKHR storage_chain=VK_NULL_HANDLE;
   assert(nvk_CreateSwapchainKHR(d,&storage_info,NULL,&storage_chain)==VK_SUCCESS);
   uint32_t storage_idx=0;
   assert(nvk_AcquireNextImageKHR(d,storage_chain,0,sem,VK_NULL_HANDLE,&storage_idx)==VK_SUCCESS);
   uint64_t pid_val=7;
   VkPresentIdKHR pid_ext={.sType=VK_STRUCTURE_TYPE_PRESENT_ID_KHR,.swapchainCount=1,.pPresentIds=&pid_val};
   VkPresentRegionKHR sreg={.rectangleCount=1,.pRectangles=&rect};
   VkPresentRegionsKHR sregs={.sType=VK_STRUCTURE_TYPE_PRESENT_REGIONS_KHR,.pNext=&pid_ext,.swapchainCount=1,.pRegions=&sreg};
   VkPresentInfoKHR pid_present={.sType=VK_STRUCTURE_TYPE_PRESENT_INFO_KHR,.pNext=&sregs,.waitSemaphoreCount=2,.pWaitSemaphores=waits,
      .swapchainCount=1,.pSwapchains=&storage_chain,.pImageIndices=&storage_idx};
   owners[0].wait_result=VK_NOT_READY;
   submit_result=VK_SUCCESS;
   assert(nvk_QueuePresentKHR(q,&pid_present)==VK_SUCCESS);
   assert(nvk_WaitForPresentKHR(d,storage_chain,0,0)==VK_ERROR_INITIALIZATION_FAILED);
   owners[0].displaced=owners[0].submitted; /* release alone is insufficient */
   assert(nvk_WaitForPresentKHR(d,storage_chain,7,0)==VK_TIMEOUT);
   owners[0].displaced=0; /* a retained current image can already be visible */
   owners[0].wait_result=VK_SUCCESS;
   assert(nvk_WaitForPresentKHR(d,storage_chain,7,1000000)==VK_SUCCESS);
   assert(nvk_WaitForPresentKHR(d,storage_chain,7,0)==VK_SUCCESS);
   owners[0].completed=owners[0].submitted;
   nvk_DestroySwapchainKHR(d,storage_chain,NULL);
   aluminos_wsi_surface_destroy((VkInstance)&instance,surfaces[0]);assert(!owners[0].leases);
   assert(!images && !connections && !allocations && owned_created==8 && owned_destroyed==8 && prepared==2 && wait_calls>0);
   puts("Native WSI dispatch: batch waits, independent results, present_id/present_wait, storage usage, and retained teardown verified");
}
