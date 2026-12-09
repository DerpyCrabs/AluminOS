/* SPDX-License-Identifier: MIT */
#include "nvk_native_swapchain.h"
#include "vk_device.h"
#include "vk_alloc.h"
#include "vk_physical_device.h"
#include "nvk_entrypoints.h"
#include "vk_instance.h"
#include "vk_queue.h"
#include "vk_fence.h"
#include "vk_semaphore.h"
#include "vk_sync.h"
#include "c11/threads.h"
#include <time.h>
#include <stdlib.h>

#define NATIVE_PRESENT_ID_RING 16
struct present_id_entry {
   uint64_t present_id;
   uint64_t receipt;
};
struct native_swapchain {
   VkDevice device;
   VkAllocationCallbacks allocator;
   struct aluminos_wsi_consumer consumer;
   struct aluminos_wsi_chain *chain;
   mtx_t mutex;
   const VkSubmitInfo *present_submit; /* borrowed under the same mutex */
   const VkPresentRegionKHR *region; /* borrowed under mutex during chain_present */
   uint64_t last_present_id;
   uint64_t completed_present_id;
   uint32_t present_id_head;
   struct present_id_entry present_ids[NATIVE_PRESENT_ID_RING];
};
static struct native_swapchain *swapchain(VkSwapchainKHR handle) {return (void *)(uintptr_t)handle;}
static VkResult create_image(void *context,const VkImageCreateInfo *info,VkImage *image,VkDeviceMemory *memory)
{
   struct native_swapchain *s=context;
   return s->consumer.create_image ? s->consumer.create_image(s->consumer.context,info,image,memory)
      : aluminos_nvk_swapchain_image_create(s->device,info,image,memory);
}
static void destroy_image(void *context,VkImage image,VkDeviceMemory memory)
{
   struct native_swapchain *s=context;
   if(s->consumer.destroy_image)s->consumer.destroy_image(s->consumer.context,image,memory);
   else aluminos_nvk_swapchain_image_destroy(s->device,image,memory);
}
static VkResult submit_image(void *context,VkQueue queue,VkImage image,uint32_t count,const VkSemaphore *waits,uint64_t *receipt)
{
   (void)waits;
   if (count) return VK_ERROR_INITIALIZATION_FAILED; /* QueuePresent consumes the batch waits exactly once. */
   struct native_swapchain *s=context;
   if (s->consumer.submit_region)
      return s->consumer.submit_region(s->consumer.context,queue,image,receipt,s->region,s->present_submit);
   return s->consumer.submit(s->consumer.context,queue,image,receipt);
}
static VkResult poll_image(void *context,uint64_t receipt)
{
   struct native_swapchain *s=context;
   return s->consumer.poll(s->consumer.context,receipt);
}
static VkResult signal_acquire(void *context,VkSemaphore sem,VkFence fence)
{
   struct vk_device *device=vk_device_from_handle(((struct native_swapchain *)context)->device);
   VkResult result;
   if (sem) {
      struct vk_semaphore *semaphore=vk_semaphore_from_handle(sem);
      if (semaphore->base.device!=device || semaphore->type!=VK_SEMAPHORE_TYPE_BINARY) return VK_ERROR_INITIALIZATION_FAILED;
      result=vk_sync_signal(device,vk_semaphore_get_active_sync(semaphore),0);
      if (result!=VK_SUCCESS) return result;
   }
   if (fence) {
      struct vk_fence *f=vk_fence_from_handle(fence);
      if (f->base.device!=device) return VK_ERROR_INITIALIZATION_FAILED;
      result=vk_sync_signal(device,vk_fence_get_active_sync(f),0);
      if (result!=VK_SUCCESS) return result;
   }
   return VK_SUCCESS;
}

VKAPI_ATTR VkResult VKAPI_CALL nvk_CreateSwapchainKHR(VkDevice device,const VkSwapchainCreateInfoKHR *info,
   const VkAllocationCallbacks *allocator,VkSwapchainKHR *output)
{
   *output=VK_NULL_HANDLE;
   struct vk_device *dev=vk_device_from_handle(device);
   if (info->oldSwapchain) {
      struct native_swapchain *old=swapchain(info->oldSwapchain);
      if (old->device!=device) return VK_ERROR_INITIALIZATION_FAILED;
      mtx_lock(&old->mutex); aluminos_wsi_chain_retire(old->chain); mtx_unlock(&old->mutex);
   }
   const VkAllocationCallbacks *alloc=allocator ? allocator : &dev->alloc;
   struct native_swapchain *s=vk_zalloc(alloc,sizeof(*s),8,VK_SYSTEM_ALLOCATION_SCOPE_OBJECT);
   if (!s) return VK_ERROR_OUT_OF_HOST_MEMORY;
   s->device=device; s->allocator=*alloc;
   if (mtx_init(&s->mutex,mtx_plain)!=thrd_success) {vk_free(alloc,s); return VK_ERROR_OUT_OF_HOST_MEMORY;}
   VkInstance instance=vk_instance_to_handle(dev->physical->instance);
   VkResult result=aluminos_wsi_surface_connect(instance,info->surface,device,info,&s->consumer);
   if (result!=VK_SUCCESS) goto fail;
   if (!s->consumer.context || !s->consumer.submit || !s->consumer.poll || !s->consumer.disconnect) {
      result=VK_ERROR_INITIALIZATION_FAILED; goto disconnect;
   }
   if((s->consumer.create_image || s->consumer.destroy_image) &&
      (!s->consumer.create_image || !s->consumer.destroy_image || !s->consumer.prepare_destroy)) {
      result=VK_ERROR_INITIALIZATION_FAILED;goto disconnect;
   }
   /* One scanned image plus two producer slots preserves CPU/GPU overlap.
    * minImageCount is a lower bound; enumeration reports the actual backing. */
   uint32_t preferred=s->consumer.create_image ? 3 : 0;
   if (preferred && s->consumer.submit_region && info->presentMode==VK_PRESENT_MODE_IMMEDIATE_KHR) preferred=4;
   struct aluminos_wsi_chain_ops ops={s,preferred,create_image,destroy_image,submit_image,poll_image,signal_acquire};
   result=aluminos_wsi_chain_create(instance,info,&ops,alloc,&s->chain);
   if (result!=VK_SUCCESS) goto disconnect;
   *output=(VkSwapchainKHR)(uintptr_t)s; return VK_SUCCESS;
disconnect:
   if (s->consumer.disconnect) s->consumer.disconnect(s->consumer.context);
fail:
   mtx_destroy(&s->mutex); vk_free(alloc,s); return result;
}

static uint64_t monotonic_ns(void);

VKAPI_ATTR void VKAPI_CALL nvk_DestroySwapchainKHR(VkDevice device,VkSwapchainKHR handle,const VkAllocationCallbacks *allocator)
{
   (void)allocator;
   if (!handle) return;
   struct native_swapchain *s=swapchain(handle);
   if (s->device!=device) return;
   if(s->consumer.prepare_destroy && s->consumer.prepare_destroy(s->consumer.context)!=VK_SUCCESS) {
      vk_device_set_lost(vk_device_from_handle(device),"direct scanout teardown failed");return;
   }
   uint64_t deadline=monotonic_ns()+UINT64_C(10000000000);
   for (;;) {
      mtx_lock(&s->mutex);
      uint64_t receipt=aluminos_wsi_chain_wait_target(s->chain);
      VkResult result=aluminos_wsi_chain_destroy(s->chain);
      mtx_unlock(&s->mutex);
      if (result==VK_SUCCESS) break;
      if (result!=VK_NOT_READY) {
         vk_device_set_lost(vk_device_from_handle(device),"native presentation retirement failed");
         /* GPU reader retirement is unknown. Preserve backing, never free it
          * underneath an active engine. Device recovery must quiesce it. */
         return;
      }
      uint64_t now=monotonic_ns();
      if (!receipt || !s->consumer.wait_retired || now>=deadline ||
          s->consumer.wait_retired(s->consumer.context,receipt,deadline-now)<0) {
         vk_device_set_lost(vk_device_from_handle(device),"native retirement notification failed");
         return;
      }
   }
   if(s->consumer.disconnect(s->consumer.context)!=VK_SUCCESS) {
      vk_device_set_lost(vk_device_from_handle(device),"native output claim remains quarantined");return;
   }
   mtx_destroy(&s->mutex);
   VkAllocationCallbacks alloc=s->allocator; vk_free(&alloc,s);
}

VKAPI_ATTR VkResult VKAPI_CALL nvk_GetSwapchainImagesKHR(VkDevice device,VkSwapchainKHR handle,uint32_t *count,VkImage *images)
{
   struct native_swapchain *s=swapchain(handle);
   if (s->device!=device) return VK_ERROR_INITIALIZATION_FAILED;
   mtx_lock(&s->mutex);
   VkResult result=aluminos_wsi_chain_images(s->chain,count,images);
   mtx_unlock(&s->mutex); return result;
}

static uint64_t monotonic_ns(void)
{
   struct timespec time;
   if (clock_gettime(CLOCK_MONOTONIC,&time)) return 0;
   return (uint64_t)time.tv_sec*1000000000ull+time.tv_nsec;
}
VKAPI_ATTR VkResult VKAPI_CALL nvk_AcquireNextImageKHR(VkDevice device,VkSwapchainKHR handle,uint64_t timeout,
   VkSemaphore semaphore,VkFence fence,uint32_t *index)
{
   struct native_swapchain *s=swapchain(handle);
   if (s->device!=device) return VK_ERROR_INITIALIZATION_FAILED;
   uint64_t start=monotonic_ns(),deadline=UINT64_MAX;
   if (timeout<UINT64_MAX-start) deadline=start+timeout;
   for (;;) {
      if (vk_device_is_lost(vk_device_from_handle(device))) return VK_ERROR_DEVICE_LOST;
      mtx_lock(&s->mutex);
      VkResult result=aluminos_wsi_chain_acquire(s->chain,semaphore,fence,index);
      uint64_t wait_receipt=result==VK_NOT_READY?aluminos_wsi_chain_wait_target(s->chain):0;
      mtx_unlock(&s->mutex);
      if (result!=VK_NOT_READY || !timeout) return result;
      uint64_t now=monotonic_ns();
      if (now>=deadline) return VK_TIMEOUT;
      uint64_t remaining=deadline-now;
      if(wait_receipt && s->consumer.wait_retired) {
         /* Window acquire waits for any released producer. The caller
          * externally synchronizes the swapchain lifetime across this wait. */
         uint64_t target=s->consumer.submit_region ? 0 : wait_receipt;
         result=s->consumer.wait_retired(s->consumer.context,target,remaining);
         if(result<0)return result;
      } else return VK_ERROR_FEATURE_NOT_PRESENT;
   }
}
VKAPI_ATTR VkResult VKAPI_CALL nvk_AcquireNextImage2KHR(VkDevice device,const VkAcquireNextImageInfoKHR *info,uint32_t *index)
{
   if (info->deviceMask!=1) return VK_ERROR_FEATURE_NOT_PRESENT;
   return nvk_AcquireNextImageKHR(device,info->swapchain,info->timeout,info->semaphore,info->fence,index);
}

VKAPI_ATTR VkResult VKAPI_CALL nvk_QueuePresentKHR(VkQueue queue,const VkPresentInfoKHR *info)
{
   struct vk_device *device=vk_queue_from_handle(queue)->base.device;
   VkDevice handle=vk_device_to_handle(device);
   VkResult overall=VK_SUCCESS;
   const VkPresentRegionsKHR *regions = NULL;
   const VkPresentIdKHR *present_ids = NULL;
   for (const VkBaseInStructure *ext = info->pNext; ext; ext = ext->pNext) {
      switch (ext->sType) {
      case VK_STRUCTURE_TYPE_PRESENT_REGIONS_KHR:
         if (regions) return VK_ERROR_INITIALIZATION_FAILED;
         regions = (const VkPresentRegionsKHR *)ext;
         break;
      case VK_STRUCTURE_TYPE_PRESENT_ID_KHR:
         if (present_ids) return VK_ERROR_INITIALIZATION_FAILED;
         present_ids = (const VkPresentIdKHR *)ext;
         break;
      default:
         return VK_ERROR_FEATURE_NOT_PRESENT;
      }
   }
   if (regions && (regions->swapchainCount != info->swapchainCount || !regions->pRegions))
      return VK_ERROR_INITIALIZATION_FAILED;
   if (present_ids && (present_ids->swapchainCount != info->swapchainCount ||
                       (present_ids->swapchainCount && !present_ids->pPresentIds)))
      return VK_ERROR_INITIALIZATION_FAILED;
   bool fuse = info->swapchainCount == 1 && swapchain(info->pSwapchains[0])->consumer.submit_region;
   VkPipelineStageFlags single_stage = VK_PIPELINE_STAGE_ALL_COMMANDS_BIT;
   VkPipelineStageFlags *stages = &single_stage;
   if (info->waitSemaphoreCount > 1) {
      stages = calloc(info->waitSemaphoreCount,sizeof(*stages));
      if (!stages) return VK_ERROR_OUT_OF_HOST_MEMORY;
      for (uint32_t i=0;i<info->waitSemaphoreCount;i++) stages[i]=VK_PIPELINE_STAGE_ALL_COMMANDS_BIT;
   }
   VkSubmitInfo submit={.sType=VK_STRUCTURE_TYPE_SUBMIT_INFO};
   if (info->waitSemaphoreCount) {
      submit.waitSemaphoreCount=info->waitSemaphoreCount;
      submit.pWaitSemaphores=info->pWaitSemaphores;
      submit.pWaitDstStageMask=stages;
      if (!fuse) overall=device->dispatch_table.QueueSubmit(queue,1,&submit,VK_NULL_HANDLE);
   }
   VkSubmitInfo empty_submit={.sType=VK_STRUCTURE_TYPE_SUBMIT_INFO};
   const VkResult submit_result=overall;
   for (uint32_t i=0;i<info->swapchainCount;i++) {
      struct native_swapchain *s=swapchain(info->pSwapchains[i]);
      uint64_t pid = present_ids ? present_ids->pPresentIds[i] : 0;
      VkResult result=submit_result<0 ? submit_result : VK_ERROR_INITIALIZATION_FAILED;
      if (submit_result>=0 && s->device==handle) {
         mtx_lock(&s->mutex);
         if (pid != 0 && pid <= s->last_present_id) {
            result = VK_ERROR_INITIALIZATION_FAILED;
         } else {
            s->present_submit = fuse ? &submit : &empty_submit;
            s->region = regions ? &regions->pRegions[i] : NULL;
            result=aluminos_wsi_chain_present(s->chain,queue,info->pImageIndices[i],0,NULL);
            s->region = NULL;
            s->present_submit = NULL;
            if (result >= 0 && pid != 0) {
               uint64_t receipt = aluminos_wsi_chain_last_receipt(s->chain);
               s->last_present_id = pid;
               s->present_ids[s->present_id_head % NATIVE_PRESENT_ID_RING] =
                  (struct present_id_entry){.present_id = pid, .receipt = receipt};
               s->present_id_head++;
            }
         }
         mtx_unlock(&s->mutex);
      }
      if (info->pResults) info->pResults[i]=result;
      if (result<0 && overall>=0) overall=result;
   }
   if (stages != &single_stage) free(stages);
   return overall;
}

VKAPI_ATTR VkResult VKAPI_CALL nvk_WaitForPresentKHR(VkDevice device, VkSwapchainKHR handle,
   uint64_t presentId, uint64_t timeout)
{
   struct native_swapchain *s = swapchain(handle);
   if (!s || s->device != device || !presentId)
      return VK_ERROR_INITIALIZATION_FAILED;
   uint64_t start = monotonic_ns(), deadline = UINT64_MAX;
   if (timeout < UINT64_MAX - start) deadline = start + timeout;
   for (;;) {
      if (vk_device_is_lost(vk_device_from_handle(device)))
         return VK_ERROR_DEVICE_LOST;
      uint64_t target_receipt = 0;
      bool already_done = false;
      bool unknown_future = false;
      mtx_lock(&s->mutex);
      if (presentId <= s->completed_present_id) {
         already_done = true;
      } else if (presentId > s->last_present_id) {
         unknown_future = true;
      } else {
         for (uint32_t i = 0; i < NATIVE_PRESENT_ID_RING; i++) {
            uint64_t eid = s->present_ids[i].present_id;
            if (eid >= presentId && (!target_receipt || s->present_ids[i].receipt < target_receipt)) {
               target_receipt = s->present_ids[i].receipt;
            }
         }
         if (!target_receipt) {
            /* Evicted older presentId: already retired if last_receipt advanced past it. */
            already_done = true;
         }
      }
      if (!already_done && !unknown_future && target_receipt) {
         VkResult polled = s->consumer.poll(s->consumer.context, target_receipt);
         if (polled == VK_SUCCESS) {
            if (presentId > s->completed_present_id) s->completed_present_id = presentId;
            already_done = true;
         } else if (polled < 0) {
            mtx_unlock(&s->mutex);
            return polled;
         }
      }
      mtx_unlock(&s->mutex);
      if (already_done) return VK_SUCCESS;
      if (!timeout) return VK_TIMEOUT;
      uint64_t now = monotonic_ns();
      if (now >= deadline) return VK_TIMEOUT;
      if (unknown_future) return VK_TIMEOUT;
      if (!s->consumer.wait_retired) return VK_ERROR_FEATURE_NOT_PRESENT;
      uint64_t remaining = deadline - now;
      VkResult waited = s->consumer.wait_retired(s->consumer.context, target_receipt, remaining);
      if (waited == VK_SUCCESS) {
         mtx_lock(&s->mutex);
         if (presentId > s->completed_present_id) s->completed_present_id = presentId;
         mtx_unlock(&s->mutex);
         return VK_SUCCESS;
      }
      if (waited == VK_TIMEOUT || waited == VK_NOT_READY) {
         if (monotonic_ns() >= deadline) return VK_TIMEOUT;
         continue;
      }
      return waited;
   }
}

/* Both Mesa entrypoint tables dispatch to the same native window implementation. */
extern __typeof__(nvk_CreateSwapchainKHR) anv_CreateSwapchainKHR __attribute__((alias("nvk_CreateSwapchainKHR")));
extern __typeof__(nvk_DestroySwapchainKHR) anv_DestroySwapchainKHR __attribute__((alias("nvk_DestroySwapchainKHR")));
extern __typeof__(nvk_GetSwapchainImagesKHR) anv_GetSwapchainImagesKHR __attribute__((alias("nvk_GetSwapchainImagesKHR")));
extern __typeof__(nvk_AcquireNextImageKHR) anv_AcquireNextImageKHR __attribute__((alias("nvk_AcquireNextImageKHR")));
extern __typeof__(nvk_AcquireNextImage2KHR) anv_AcquireNextImage2KHR __attribute__((alias("nvk_AcquireNextImage2KHR")));
extern __typeof__(nvk_QueuePresentKHR) anv_QueuePresentKHR __attribute__((alias("nvk_QueuePresentKHR")));
extern __typeof__(nvk_WaitForPresentKHR) anv_WaitForPresentKHR __attribute__((alias("nvk_WaitForPresentKHR")));
