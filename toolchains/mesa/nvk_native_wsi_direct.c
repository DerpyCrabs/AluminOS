/* SPDX-License-Identifier: MIT */
#include "nvk_native_wsi_present.h"
#include "nvk_native_swapchain.h"
#include "nvk_native_memory.h"
#include "nvk_native_sync.h"
#include "nvk_device.h"
#include "vk_queue.h"
#include "util/os_time.h"
#include "c11/threads.h"
#include <stdlib.h>
#include <stdio.h>

/* Registry lock protects connections only. Each output serializes display
 * ownership across old/new swapchains, independently of their acquire locks.
 * Pending storage is embedded in registered images: one request per image. */
struct direct_presenter;
struct direct_image {
   struct direct_image *next,*pending_next;
   struct direct_presenter *owner;
   VkImage image;
   VkDeviceMemory memory;
   VkFence fence;
   uint32_t context;
   uint64_t receipt,started;
};
struct direct_output {
   struct direct_output *next;
   VkDevice device;
   uint32_t index,users;
   mtx_t mutex;
   cnd_t wake,changed;
   thrd_t worker;
   bool stop;
   struct direct_image *head,*tail,*current,*flipping;
   bool restoring,failed;
   uint64_t flip_started;
   struct aluminos_nvk_event_handle event;
   uint64_t progress_calls,event_waits,unchanged_wakes;
   uint64_t gpu_watchdogs,display_watchdogs;
};
struct direct_presenter {
   struct direct_output *output;
   struct direct_image *images;
   VkQueue queue;
   VkPresentModeKHR mode;
   uint64_t submitted,completed,presented;
   bool closing;
};
static once_flag registry_once=ONCE_FLAG_INIT;
static mtx_t registry_mutex;
static bool registry_ready;
static struct direct_output *outputs;
static void registry_init(void) {registry_ready=mtx_init(&registry_mutex,mtx_plain)==thrd_success;}
static struct vk_device_dispatch_table *dispatch(struct direct_output *o)
{return &nvk_device_from_handle(o->device)->vk.dispatch_table;}
static VkResult fail(struct direct_output *o)
{
   o->event.ops->notify(o->event.owner);
   o->failed=true;cnd_broadcast(&o->wake);cnd_broadcast(&o->changed);
   vk_device_set_lost(&nvk_device_from_handle(o->device)->vk,"direct display ownership could not retire");
   return VK_ERROR_DEVICE_LOST;
}
static void retired(struct direct_image *image)
{
   if(image && image->receipt>image->owner->completed) {
      image->owner->completed=image->receipt;cnd_broadcast(&image->owner->output->changed);
   }
}
/* Called with output lock. Never submits Vulkan queue work: acquisition may
 * call this concurrently with rendering on the application's queue. */
static VkResult progress(struct direct_output *o)
{
   o->progress_calls++;
   if(o->failed)return VK_ERROR_DEVICE_LOST;
   struct nvkmd_dev *dev=nvk_device_from_handle(o->device)->nvkmd;
   if(o->flipping || o->restoring) {
      uint64_t stamp=0;
      VkResult r=aluminos_nvk_direct_poll(dev,o->index,&stamp);
      if(r==VK_NOT_READY) {
         if((uint64_t)os_time_get_nano()-o->flip_started>UINT64_C(2000000000))return fail(o);
         return r;
      }
      if(r!=VK_SUCCESS)return fail(o);
      retired(o->current);o->current=o->flipping;o->flipping=NULL;o->restoring=false;
      if (o->current) {
         o->current->owner->presented=o->current->receipt;
         cnd_broadcast(&o->changed);
      }
      /* Acquire may observe and acknowledge the notifier before its IRQ is
       * delivered. Publish that software progress to an already parked worker. */
      o->event.ops->notify(o->event.owner);
   }
   struct direct_image *image=o->head;
   if(!image)return VK_SUCCESS;
   VkResult r=dispatch(o)->GetFenceStatus(o->device,image->fence);
   if(r==VK_NOT_READY) {
      if((uint64_t)os_time_get_nano()-image->started>UINT64_C(2000000000))return fail(o);
      return r;
   }
   if(r!=VK_SUCCESS)return fail(o);
   /* Producer fence covers rendering and QueuePresent's semaphore waits.
    * Keep both previous and next images pinned across uncertain publication. */
   o->head=image->pending_next;if(!o->head)o->tail=NULL;image->pending_next=NULL;
   o->flipping=image;o->flip_started=os_time_get_nano();
   r=aluminos_nvk_direct_begin(dev,o->index,image->context,image->owner->mode);
   return r==VK_SUCCESS?VK_NOT_READY:fail(o);
}
/* Called with output lock. The retained notification is independent of GPU
 * owner storage. Snapshot precedes progress; epoch recheck closes an IRQ race.
 * All locks are released while parked. A bounded watchdog observes device loss
 * even if the device stops generating interrupts. */
static void wait_progress(struct direct_output *o,uint64_t epoch)
{
   uint64_t deadline=(uint64_t)os_time_get_nano()+UINT64_C(100000000);
   bool display_pending=o->flipping || o->restoring;
   o->event_waits++;
   mtx_unlock(&o->mutex);
   o->event.ops->wait(o->event.owner,epoch,deadline);
   uint64_t after=o->event.ops->snapshot(o->event.owner);
   mtx_lock(&o->mutex);
   if(after==epoch)o->unchanged_wakes++;
   if(after==epoch && (uint64_t)os_time_get_nano()>=deadline) {
      if(display_pending)o->display_watchdogs++;else o->gpu_watchdogs++;
   }
}
/* Display progress must not depend on a future Acquire/Present call. The
 * output task observes producer fences and flip notifiers; it never submits
 * Vulkan queue commands or retains a borrow of a swapchain mutex. */
static int output_worker(void *context)
{
   struct direct_output *o=context;
   mtx_lock(&o->mutex);
   while(!o->stop && !o->failed) {
      if(!o->head && !o->flipping && !o->restoring) {
         if(cnd_wait(&o->wake,&o->mutex)!=thrd_success)fail(o);
         continue;
      }
      uint64_t epoch=o->event.ops->snapshot(o->event.owner);
      if(progress(o)==VK_NOT_READY) wait_progress(o,epoch);
   }
   mtx_unlock(&o->mutex);return 0;
}
static VkResult drain(struct direct_output *o)
{
   int64_t deadline=os_time_get_nano()+INT64_C(2000000000);
   for(;;) {
      uint64_t epoch=o->event.ops->snapshot(o->event.owner);
      VkResult r=progress(o);
      if(r!=VK_NOT_READY)return r;
      if(os_time_get_nano()>=deadline)return fail(o);
      wait_progress(o,epoch);
   }
}
static VkResult create_image(void *context,const VkImageCreateInfo *info,VkImage *image,VkDeviceMemory *memory)
{
   struct direct_presenter *p=context;struct direct_output *o=p->output;
   *image=VK_NULL_HANDLE;*memory=VK_NULL_HANDLE;
   struct direct_image *i=calloc(1,sizeof(*i));if(!i)return VK_ERROR_OUT_OF_HOST_MEMORY;
   i->owner=p;
   mtx_lock(&o->mutex);
   VkResult r=drain(o);
   if(r==VK_SUCCESS)r=aluminos_nvk_swapchain_image_create_scanout(o->device,info,&i->image,&i->memory);
   VkFenceCreateInfo fence={.sType=VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
   if(r==VK_SUCCESS)r=dispatch(o)->CreateFence(o->device,&fence,NULL,&i->fence);
   if(r==VK_SUCCESS)r=aluminos_nvk_swapchain_image_direct(o->device,i->image,i->memory,o->index,&i->context);
   if(r==VK_SUCCESS || r==VK_ERROR_DEVICE_LOST) {
      /* A failed registration may already have published a hardware binding.
       * Even though creation returns no handles, this ledger retains its
       * image, fence, connection and window claim until device reset. */
      i->next=p->images;p->images=i;
      if(r==VK_SUCCESS){*image=i->image;*memory=i->memory;}else fail(o);
   } else {
      if(i->fence)dispatch(o)->DestroyFence(o->device,i->fence,NULL);
      aluminos_nvk_swapchain_image_destroy(o->device,i->image,i->memory);free(i);
   }
   mtx_unlock(&o->mutex);return r;
}
static void destroy_image(void *context,VkImage image,VkDeviceMemory memory)
{
   struct direct_presenter *p=context;struct direct_output *o=p->output;
   mtx_lock(&o->mutex);
   struct direct_image **link=&p->images;
   while(*link && (*link)->image!=image)link=&(*link)->next;
   struct direct_image *i=*link;
   if(!i || i->memory!=memory || o->failed || i==o->current || i==o->flipping ||
      i->receipt>p->completed || aluminos_nvk_direct_unregister(nvk_device_from_handle(o->device)->nvkmd,i->context)!=VK_SUCCESS) {
      fail(o);mtx_unlock(&o->mutex);return;
   }
   *link=i->next;
   dispatch(o)->DestroyFence(o->device,i->fence,NULL);
   aluminos_nvk_swapchain_image_destroy(o->device,image,memory);free(i);
   mtx_unlock(&o->mutex);
}
static VkResult submit(void *context,VkQueue queue,VkImage image,uint64_t *receipt)
{
   struct direct_presenter *p=context;struct direct_output *o=p->output;
   if(vk_queue_from_handle(queue)->base.device!=&nvk_device_from_handle(o->device)->vk)return VK_ERROR_INITIALIZATION_FAILED;
   mtx_lock(&o->mutex);
   struct direct_image *i=p->images;while(i && i->image!=image)i=i->next;
   VkResult r=VK_ERROR_INITIALIZATION_FAILED;
   if(o->failed){r=VK_ERROR_DEVICE_LOST;goto done;}
   if(!i || p->closing || (p->queue && p->queue!=queue) || i==o->current || i==o->flipping ||
      i->receipt>p->completed || p->submitted==UINT64_MAX)goto done;
   r=dispatch(o)->ResetFences(o->device,1,&i->fence);if(r!=VK_SUCCESS){r=fail(o);goto done;}
   VkSubmitInfo tail={.sType=VK_STRUCTURE_TYPE_SUBMIT_INFO};
   r=dispatch(o)->QueueSubmit(queue,1,&tail,i->fence);
   if(r!=VK_SUCCESS){r=fail(o);goto done;}
   p->queue=queue;i->receipt=++p->submitted;i->started=os_time_get_nano();
   if(o->tail)o->tail->pending_next=i;else o->head=i;o->tail=i;
   *receipt=i->receipt;
   cnd_signal(&o->wake);r=VK_SUCCESS;
done:
   mtx_unlock(&o->mutex);return r;
}
static VkResult poll(void *context,uint64_t receipt)
{
   struct direct_presenter *p=context;struct direct_output *o=p->output;
   mtx_lock(&o->mutex);
   VkResult r=(!receipt || receipt>p->submitted)?VK_ERROR_INITIALIZATION_FAILED:progress(o);
   if(r>=0)r=receipt<=p->completed?VK_SUCCESS:VK_NOT_READY;
   mtx_unlock(&o->mutex);return r;
}
static VkResult direct_wait_receipt(void *context,uint64_t receipt,uint64_t timeout,bool presentation)
{
   struct direct_presenter *p=context;struct direct_output *o=p->output;
   mtx_lock(&o->mutex);
   VkResult r=VK_SUCCESS;
   const uint64_t *progress_value=presentation ? &p->presented : &p->completed;
   if(!receipt || receipt>p->submitted)r=VK_ERROR_INITIALIZATION_FAILED;
   else if(p->closing)r=VK_ERROR_OUT_OF_DATE_KHR;
   else if(!o->failed && *progress_value<receipt && timeout) {
      struct timespec until;
      if(timespec_get(&until,TIME_UTC)!=TIME_UTC)r=fail(o);
      else {
         uint64_t ns=timeout<UINT64_C(50000000)?timeout:UINT64_C(50000000);
         until.tv_nsec+=(long)ns;
         if(until.tv_nsec>=1000000000){until.tv_nsec-=1000000000;until.tv_sec++;}
         int waited=cnd_timedwait(&o->changed,&o->mutex,&until);
         if(waited!=thrd_success && waited!=thrd_timedout)r=fail(o);
      }
   }
   if(o->failed)r=VK_ERROR_DEVICE_LOST;
   else if(r==VK_SUCCESS && *progress_value<receipt)r=VK_NOT_READY;
   mtx_unlock(&o->mutex);return r;
}
static VkResult wait_retired(void *context,uint64_t receipt,uint64_t timeout)
{return direct_wait_receipt(context,receipt,timeout,false);}
static VkResult wait_presented(void *context,uint64_t receipt,uint64_t timeout)
{return direct_wait_receipt(context,receipt,timeout,true);}
static VkResult prepare_destroy(void *context)
{
   struct direct_presenter *p=context;struct direct_output *o=p->output;
   mtx_lock(&o->mutex);p->closing=true;
   VkResult r=drain(o);
   if(r==VK_SUCCESS && o->current && o->current->owner==p) {
      o->restoring=true;o->flip_started=os_time_get_nano();
      r=aluminos_nvk_direct_begin(nvk_device_from_handle(o->device)->nvkmd,o->index,0,VK_PRESENT_MODE_FIFO_KHR);
      if(r==VK_SUCCESS)r=drain(o);else r=fail(o);
   }
   mtx_unlock(&o->mutex);return r;
}
static VkResult disconnect(void *context)
{
   struct direct_presenter *p=context;struct direct_output *o=p->output;
   mtx_lock(&o->mutex);
   bool safe=!o->failed && !p->images;
   if(!safe)fail(o);
   mtx_unlock(&o->mutex);
   if(!safe)return VK_ERROR_DEVICE_LOST; /* Keep the native window claim too. */
   mtx_lock(&registry_mutex);
   if(--o->users==0) {
      struct direct_output **link=&outputs;while(*link!=o)link=&(*link)->next;*link=o->next;
      mtx_lock(&o->mutex);o->stop=true;cnd_signal(&o->wake);mtx_unlock(&o->mutex);
      thrd_join(o->worker,NULL);
      fprintf(stderr,"AluminOS: WSI completion-notify polls=%llu waits=%llu unchanged-wakes=%llu gpu-watchdogs=%llu display-watchdogs=%llu\n",
         (unsigned long long)o->progress_calls,(unsigned long long)o->event_waits,(unsigned long long)o->unchanged_wakes,
         (unsigned long long)o->gpu_watchdogs,(unsigned long long)o->display_watchdogs);
      o->event.ops->release(o->event.owner);
      cnd_destroy(&o->changed);cnd_destroy(&o->wake);mtx_destroy(&o->mutex);free(o);
   }
   mtx_unlock(&registry_mutex);
   fprintf(stderr,"AluminOS: WSI direct-scanout submitted=%llu retired=%llu image-copies=0 teardown=verified\n",
      (unsigned long long)p->submitted,(unsigned long long)p->completed);
   free(p);return VK_SUCCESS;
}
VkResult aluminos_nvk_wsi_direct(VkDevice device,uint32_t output,const VkSwapchainCreateInfoKHR *info,
                                 struct aluminos_wsi_consumer *consumer)
{
   /* Like the scene presenter, retain GPU work through asynchronous receipts.
    * Direct presentation bypasses scene creation, so it must admit this mode
    * itself before publishing a worker or accepting application images. */
   VkResult result=aluminos_nvk_enable_async(nvk_device_from_handle(device)->nvkmd);
   if(result!=VK_SUCCESS)return result;
   call_once(&registry_once,registry_init);if(!registry_ready)return VK_ERROR_OUT_OF_HOST_MEMORY;
   struct direct_presenter *p=calloc(1,sizeof(*p));if(!p)return VK_ERROR_OUT_OF_HOST_MEMORY;
   mtx_lock(&registry_mutex);
   struct direct_output *o=outputs;
   while(o && (o->device!=device || o->index!=output))o=o->next;
   if(!o) {
      o=calloc(1,sizeof(*o));
      if(!o || mtx_init(&o->mutex,mtx_plain)!=thrd_success) {free(o);free(p);mtx_unlock(&registry_mutex);return VK_ERROR_OUT_OF_HOST_MEMORY;}
      o->device=device;o->index=output;
      if(cnd_init(&o->wake)!=thrd_success) {mtx_destroy(&o->mutex);free(o);free(p);mtx_unlock(&registry_mutex);return VK_ERROR_OUT_OF_HOST_MEMORY;}
      if(cnd_init(&o->changed)!=thrd_success) {cnd_destroy(&o->wake);mtx_destroy(&o->mutex);free(o);free(p);mtx_unlock(&registry_mutex);return VK_ERROR_OUT_OF_HOST_MEMORY;}
      result=aluminos_nvk_completion_acquire(nvk_device_from_handle(device)->nvkmd,&o->event);
      if(result!=VK_SUCCESS) {cnd_destroy(&o->changed);cnd_destroy(&o->wake);mtx_destroy(&o->mutex);free(o);free(p);mtx_unlock(&registry_mutex);return result;}
      if(thrd_create(&o->worker,output_worker,o)!=thrd_success) {o->event.ops->release(o->event.owner);cnd_destroy(&o->changed);cnd_destroy(&o->wake);mtx_destroy(&o->mutex);free(o);free(p);mtx_unlock(&registry_mutex);return VK_ERROR_OUT_OF_HOST_MEMORY;}
      o->next=outputs;outputs=o;
   }
   o->users++;p->output=o;p->mode=info->presentMode;
   mtx_unlock(&registry_mutex);
   *consumer=(struct aluminos_wsi_consumer){.context=p,.submit=submit,.poll=poll,.disconnect=disconnect,
      .create_image=create_image,.destroy_image=destroy_image,.prepare_destroy=prepare_destroy,.wait_retired=wait_retired,.wait_presented=wait_presented};
   return VK_SUCCESS;
}
