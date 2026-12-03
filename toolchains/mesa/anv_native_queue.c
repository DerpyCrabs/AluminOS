/* SPDX-License-Identifier: MIT */
#include "anv_private.h"
#include "anv_native_memory.h"
#include "anv_native_queue.h"
#include "nvk_native_sync.h"
#include "util/os_time.h"
#include <stdio.h>

static VkResult lost(struct anv_device *device, const char *reason)
{
   fprintf(stderr, "ANV queue lost: %s\n", reason);
   aluminos_anv_owner_mark_lost(device->physical->instance->native_owner);
   return vk_device_set_lost(&device->vk, "%s", reason);
}

static bool can_signal(const struct vk_sync_signal *signal)
{
   return signal->sync && (signal->sync->type->features & VK_SYNC_FEATURE_CPU_SIGNAL) &&
          (!!(signal->sync->flags & VK_SYNC_IS_TIMELINE) == !!signal->signal_value);
}

static VkResult validate_syncs(struct anv_queue *queue, uint32_t wait_count,
   const struct vk_sync_wait *waits, uint32_t signal_count, const struct vk_sync_signal *signals)
{
   if ((wait_count && !waits) || (signal_count && !signals))
      return VK_ERROR_UNKNOWN;
   for (uint32_t i = 0; i < wait_count; i++)
      if (!waits[i].sync || !(waits[i].sync->type->features & VK_SYNC_FEATURE_CPU_WAIT) ||
          (!(waits[i].sync->flags & VK_SYNC_IS_TIMELINE) && waits[i].wait_value))
         return VK_ERROR_FEATURE_NOT_PRESENT;
   for (uint32_t i = 0; i < signal_count; i++)
      if (!can_signal(&signals[i]))
         return VK_ERROR_FEATURE_NOT_PRESENT;
   if (queue->sync && (!(queue->sync->type->features & VK_SYNC_FEATURE_CPU_SIGNAL) ||
                       (queue->sync->flags & VK_SYNC_IS_TIMELINE)))
      return VK_ERROR_FEATURE_NOT_PRESENT;
   return VK_SUCCESS;
}

static VkResult poll_render(void *context,uint64_t receipt)
{
   struct anv_queue *queue=context;
   uint64_t retired=__atomic_load_n(&queue->native_retired,__ATOMIC_ACQUIRE);
   if (retired==UINT64_MAX) return VK_ERROR_DEVICE_LOST;
   return retired>=receipt ? VK_SUCCESS : VK_NOT_READY;
}

static VkResult poll_render_submission(void *owner, uint64_t receipt)
{
   enum anv_native_status status = aluminos_anv_poll_render(owner, receipt);
   if (status == ANV_NATIVE_BUSY) return VK_NOT_READY;
   return status == ANV_NATIVE_OK ? VK_SUCCESS : VK_ERROR_DEVICE_LOST;
}

static VkResult queued_render(struct anv_queue *queue, struct anv_bo *root, uint64_t bytes,
   uint32_t signal_count, const struct vk_sync_signal *signals)
{
   struct anv_device *device = queue->device;
   struct aluminos_anv_owner *owner = device->physical->instance->native_owner;
   uint64_t receipt = queue->native_last_render;
   if (root) {
      enum anv_native_status status = aluminos_anv_submit_render(owner,root->offset,bytes,&receipt);
      if (status == ANV_NATIVE_NOMEM || status == ANV_NATIVE_BUSY) return VK_ERROR_OUT_OF_DEVICE_MEMORY;
      if (status != ANV_NATIVE_OK) return lost(device,"Intel render enqueue failed");
      queue->native_last_render = receipt;
   }
   struct aluminos_completion_event_handle event = aluminos_anv_render_event(owner);
   for (uint32_t i=0;i<signal_count;i++) {
      VkResult result = receipt ? aluminos_nvk_sync_defer_event(signals[i].sync,
         signals[i].signal_value,owner,poll_render_submission,receipt,event.owner,event.ops) :
         vk_sync_signal(&device->vk,signals[i].sync,signals[i].signal_value);
      if (result == VK_NOT_READY && receipt) {
         if (aluminos_anv_retire_render(owner,receipt) != ANV_NATIVE_OK)
            return lost(device,"Intel render backpressure failed");
         result = vk_sync_signal(&device->vk,signals[i].sync,signals[i].signal_value);
      }
      if (result != VK_SUCCESS) return lost(device,"Intel render signal publication failed");
   }
   return VK_SUCCESS;
}

static VkResult execute_and_signal(struct anv_queue *queue, struct anv_bo *root, uint64_t bytes,
   uint32_t signal_count, const struct vk_sync_signal *signals, const struct vk_sync_signal *internal)
{
   struct anv_device *device = queue->device;
   VkResult result;
   struct aluminos_anv_owner *owner = device->physical->instance->native_owner;
   /* Mesa moves a binary wait's payload on the calling thread. Publish its
    * receipt before entering the synchronous engine owner so WAIT_PENDING
    * can return while WAIT_COMPLETE still tracks the actual GPU fence. */
   bool defer=root && !internal && device->physical->instance->native_worker_access;
   struct aluminos_completion_event_handle event={0};
   uint64_t receipt=0;
   if (defer) {
      receipt=__atomic_load_n(&queue->native_retired,__ATOMIC_RELAXED)+1;
      if (!receipt || receipt==UINT64_MAX) return lost(device,"Intel queue receipt exhausted");
      for (uint32_t i=0;i<signal_count;i++) {
         if (signals[i].sync->flags & VK_SYNC_IS_TIMELINE) continue;
         if (!event.owner && !aluminos_completion_event_create(&event)) return VK_ERROR_OUT_OF_HOST_MEMORY;
         result=aluminos_nvk_sync_defer_event(signals[i].sync,0,queue,poll_render,receipt,event.owner,event.ops);
         if (result!=VK_SUCCESS) {
            __atomic_store_n(&queue->native_retired,UINT64_MAX,__ATOMIC_RELEASE);
            event.ops->notify(event.owner);
            event.ops->release(event.owner);
            return lost(device,"Intel binary payload publication failed");
         }
      }
   }
   /* Every preceding submission on this queue has retired before returning.
    * A semaphore-only submit has no engine work after its waits complete. */
   enum anv_native_status status = !root ? aluminos_anv_owner_device_status(owner) :
      (queue->family->engine_class == INTEL_ENGINE_CLASS_VIDEO ?
      aluminos_anv_execute_video : aluminos_anv_execute)(
      owner, root->offset, bytes);
   if (defer) {
      __atomic_store_n(&queue->native_retired,status==ANV_NATIVE_OK ? receipt : UINT64_MAX,__ATOMIC_RELEASE);
      if (event.owner) {
         event.ops->notify(event.owner);
         event.ops->release(event.owner);
      }
      if (status!=ANV_NATIVE_OK) return lost(device,"Intel queued submission failed");
   }
   if (status == ANV_NATIVE_NOMEM || status == ANV_NATIVE_BUSY)
      return VK_ERROR_OUT_OF_DEVICE_MEMORY;
   if (status != ANV_NATIVE_OK) return lost(device, "native Intel submission failed");
   /* execute returns only after GPU cache retirement, fence and RCS IRQ.
    * Never publish Vulkan completion on a mere command enqueue. */
   for (uint32_t i = 0; i < signal_count; i++) {
      if (defer && !(signals[i].sync->flags & VK_SYNC_IS_TIMELINE)) continue;
      result = vk_sync_signal(&device->vk, signals[i].sync, signals[i].signal_value);
      if (result != VK_SUCCESS) return lost(device, "native Intel completion signal failed");
   }
   if (internal && internal->sync) {
      result = vk_sync_signal(&device->vk, internal->sync, internal->signal_value);
      if (result != VK_SUCCESS) return lost(device, "native Intel internal signal failed");
   }
   if (queue->sync) {
      result = vk_sync_signal(&device->vk, queue->sync, 0);
      if (result != VK_SUCCESS) return lost(device, "native Intel queue signal failed");
   }
   return VK_SUCCESS;
}


static bool
needs_host_cache_flush(const struct anv_physical_device *physical)
{
#ifdef SUPPORT_INTEL_INTEGRATED_GPUS
   return physical->memory.need_flush;
#else
   /* ANV rejects non-coherent host-visible memory during device discovery
    * when its integrated GPU cache-maintenance path is unavailable. */
   (void)physical;
   return false;
#endif
}

VkResult
aluminos_anv_queue_exec_locked(struct anv_queue *queue, uint32_t wait_count,
   const struct vk_sync_wait *waits, uint32_t cmd_count,
   struct anv_cmd_buffer **cmds, uint32_t signal_count,
   const struct vk_sync_signal *signals, struct anv_query_pool *perf,
   uint32_t perf_pass, struct anv_utrace_submit *utrace)
{
   struct anv_device *device = queue->device;
   (void)perf_pass;
   /* One native RCS queue; no companion engine, perf stream or tracing batch.
    * Reject unsupported work before changing chains or publishing GPU work. */
   if (!queue->family || (queue->family->engine_class != INTEL_ENGINE_CLASS_RENDER &&
                          queue->family->engine_class != INTEL_ENGINE_CLASS_VIDEO) ||
       perf || utrace || needs_host_cache_flush(device->physical))
      return VK_ERROR_FEATURE_NOT_PRESENT;
   if (cmd_count && !cmds) return VK_ERROR_UNKNOWN;
   VkResult result = validate_syncs(queue, wait_count, waits, signal_count, signals);
   if (result != VK_SUCCESS) return result;
   for (uint32_t i = 0; i < cmd_count; i++) {
      if (!cmds[i] || cmds[i]->device != device || cmds[i]->companion_rcs_cmd_buffer ||
          cmds[i]->is_companion_rcs_cmd_buffer ||
          (cmd_count > 1 && !anv_cmd_buffer_is_chainable(cmds[i])))
         return VK_ERROR_FEATURE_NOT_PRESENT;
      if (list_is_empty(&cmds[i]->batch_bos)) return VK_ERROR_UNKNOWN;
      list_for_each_entry(struct anv_batch_bo, bbo, &cmds[i]->batch_bos, link)
         if (!bbo->bo || !bbo->length || (bbo->length & 3) || bbo->length > bbo->bo->size)
            return VK_ERROR_UNKNOWN;
   }
   struct anv_bo *root = NULL;
   uint64_t bytes = 0;
   if (cmd_count) {
      struct anv_batch_bo *bbo = list_first_entry(&cmds[0]->batch_bos, struct anv_batch_bo, link);
      root = bbo->bo;
      bytes = bbo->length;
   }
   struct aluminos_anv_owner *owner = device->physical->instance->native_owner;
   bool queued = !queue->sync && queue->family->engine_class == INTEL_ENGINE_CLASS_RENDER &&
                 aluminos_anv_has_render_queue(owner);
   uint64_t deadline = os_time_get_absolute_timeout(UINT64_C(10000000000));
   if (queued) {
      for (uint32_t i=0;i<wait_count;i++) {
         uint64_t receipt=0;
         result=aluminos_nvk_sync_ordered_receipt(waits[i].sync,waits[i].wait_value,
            owner,poll_render_submission,true,&receipt);
         if (result==VK_NOT_READY)
            result=vk_sync_wait_many(&device->vk,1,&waits[i],VK_SYNC_WAIT_COMPLETE,deadline);
         if (result!=VK_SUCCESS) return lost(device,"Intel render dependency failed");
         if (receipt>queue->native_last_render) queue->native_last_render=receipt;
      }
   } else {
      result = vk_sync_wait_many(&device->vk,wait_count,waits,VK_SYNC_WAIT_COMPLETE,deadline);
      if (result != VK_SUCCESS) return lost(device,"native Intel dependency wait failed");
   }
   if (cmd_count) anv_cmd_buffer_chain_command_buffers(cmds,cmd_count);
   if (queued) return queued_render(queue,root,bytes,signal_count,signals);
   return execute_and_signal(queue, root, bytes, signal_count, signals, NULL);
}

/* Mesa's asynchronous internal-submit interface is allowed to complete
 * synchronously. Its owned sync still reports real GPU retirement. */
VkResult
aluminos_anv_queue_exec_async(struct anv_async_submit *submit, uint32_t wait_count,
   const struct vk_sync_wait *waits, uint32_t signal_count, const struct vk_sync_signal *signals)
{
   struct anv_queue *queue = submit->queue;
   struct anv_device *device = queue->device;
   if (submit->use_companion_rcs || !queue->family ||
       (queue->family->engine_class != INTEL_ENGINE_CLASS_RENDER &&
                          queue->family->engine_class != INTEL_ENGINE_CLASS_VIDEO) || needs_host_cache_flush(device->physical))
      return VK_ERROR_FEATURE_NOT_PRESENT;
   VkResult result = validate_syncs(queue, wait_count, waits, signal_count, signals);
   if (result != VK_SUCCESS) return result;
   if (submit->signal.sync && !can_signal(&submit->signal)) return VK_ERROR_FEATURE_NOT_PRESENT;
   if (submit->batch.status != VK_SUCCESS) return submit->batch.status;
   unsigned count = util_dynarray_num_elements(&submit->batch_bos, struct anv_bo *);
   if (!count) return VK_ERROR_UNKNOWN;
   util_dynarray_foreach(&submit->batch_bos, struct anv_bo *, bo)
      if (!*bo || !(*bo)->map || !(*bo)->size || ((*bo)->size & 3)) return VK_ERROR_UNKNOWN;
   struct anv_bo *first = *util_dynarray_element(&submit->batch_bos, struct anv_bo *, 0);
   struct anv_bo *last = *util_dynarray_element(&submit->batch_bos, struct anv_bo *, count - 1);
   uintptr_t start = (uintptr_t)submit->batch.start, next = (uintptr_t)submit->batch.next;
   if (start != (uintptr_t)last->map || next <= start || next - start > last->size || ((next - start) & 3))
      return VK_ERROR_UNKNOWN;
   struct aluminos_anv_owner *owner = device->physical->instance->native_owner;
   bool queued = !queue->sync && queue->family->engine_class == INTEL_ENGINE_CLASS_RENDER &&
                 aluminos_anv_has_render_queue(owner) && signal_count < 64;
   uint64_t deadline = os_time_get_absolute_timeout(UINT64_C(10000000000));
   if (queued) {
      for (uint32_t i = 0; i < wait_count; i++) {
         uint64_t receipt = 0;
         result = aluminos_nvk_sync_ordered_receipt(waits[i].sync, waits[i].wait_value,
            owner, poll_render_submission, true, &receipt);
         if (result == VK_NOT_READY)
            result = vk_sync_wait_many(&device->vk, 1, &waits[i], VK_SYNC_WAIT_COMPLETE, deadline);
         if (result != VK_SUCCESS) return lost(device, "native Intel internal dependency wait failed");
         if (receipt > queue->native_last_render) queue->native_last_render = receipt;
      }
      struct vk_sync_signal all_signals[64];
      uint32_t total = signal_count;
      for (uint32_t i = 0; i < signal_count; i++) all_signals[i] = signals[i];
      if (submit->signal.sync) all_signals[total++] = submit->signal;
      return queued_render(queue, first, count == 1 ? next - start : first->size, total, all_signals);
   }
   result = vk_sync_wait_many(&device->vk, wait_count, waits, VK_SYNC_WAIT_COMPLETE, deadline);
   if (result != VK_SUCCESS) return lost(device, "native Intel internal dependency wait failed");
   return execute_and_signal(queue, first, count == 1 ? next - start : first->size,
                              signal_count, signals, &submit->signal);
}
