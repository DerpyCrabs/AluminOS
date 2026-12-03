/* SPDX-License-Identifier: MIT */
#include "anv_private.h"
#include "anv_native_queue.h"
#include "nvk_native_sync.h"
#include "anv_native_memory.h"
#include <assert.h>
#include <stdlib.h>
#include <string.h>

static unsigned waits, chains, executions, losses, signals, signal_failure;
static VkResult wait_result;
static enum anv_native_status execute_result;
static aluminos_nvk_completion_poll deferred_poll;
static void *deferred_owner;
static uint64_t deferred_receipt;
static unsigned notifications;
static void notify(void *owner) {
   assert(owner==&notifications && executions==1);
   assert(deferred_poll(deferred_owner,deferred_receipt)==(execute_result==ANV_NATIVE_OK ? VK_SUCCESS : VK_ERROR_DEVICE_LOST));
   notifications++;
}
static void release_event(void *owner) { assert(owner==&notifications && notifications==1); }
static const struct aluminos_nvk_completion_event event_ops={.notify=notify,.release=release_event};
static bool render_complete;
static unsigned irq_references=1,irq_notifications;
static void retain_irq(void *owner) { assert(owner == &render_complete && irq_references); irq_references++; }
static uint64_t snapshot_irq(void *owner) { assert(owner == &render_complete); return irq_notifications; }
static void wait_irq(void *owner,uint64_t epoch,uint64_t deadline) {
   (void)owner; (void)epoch; (void)deadline;
   abort(); /* This fixture drives the provider explicitly. */
}
static void notify_irq(void *owner) { assert(owner == &render_complete); irq_notifications++; }
static void release_irq(void *owner) { assert(owner == &render_complete && irq_references); irq_references--; }
static const struct aluminos_nvk_completion_event irq_ops = {retain_irq,release_irq,snapshot_irq,wait_irq,notify_irq};
bool aluminos_completion_event_create(struct aluminos_completion_event_handle *event) {
   notifications=0;
   *event=(struct aluminos_completion_event_handle){&notifications,&event_ops};
   return true;
}
VkResult aluminos_nvk_sync_defer_event(struct vk_sync *sync,uint64_t value,void *owner,
   aluminos_nvk_completion_poll poll,uint64_t receipt,void *event,const struct aluminos_nvk_completion_event *ops)
{
   if (ops==&irq_ops) {
      assert(event==&render_complete && value==29 && sync->flags==VK_SYNC_IS_TIMELINE);
      ops->retain(event);
      assert(poll(owner,receipt)==VK_NOT_READY);
      render_complete=true;
      assert(poll(owner,receipt)==VK_SUCCESS);
      ops->release(event);
      return VK_SUCCESS;
   }
   assert(event==&notifications && ops==&event_ops);
   assert(!executions && !value && !sync->flags && poll(owner,receipt)==VK_NOT_READY);
   deferred_poll=poll; deferred_owner=owner; deferred_receipt=receipt;
   return VK_SUCCESS;
}
VkResult aluminos_nvk_sync_ordered_receipt(struct vk_sync *sync,uint64_t value,void *owner,
   aluminos_nvk_completion_poll poll,bool consume,uint64_t *receipt)
{
   (void)sync;(void)value;(void)owner;(void)poll;(void)consume;(void)receipt;
   return VK_NOT_READY;
}
static struct aluminos_anv_owner *executing_owner;
static bool stale;
static uint64_t expected_address, expected_bytes;
uint64_t os_time_get_absolute_timeout(uint64_t ns)
{
   assert(ns == 10000000000ull);
   return 12345678900ull;
}
VkResult vk_device_set_lost(struct vk_device *device, const char *fmt, ...)
{ (void)device; (void)fmt; losses++; return VK_ERROR_DEVICE_LOST; }
VkResult vk_sync_wait_many(struct vk_device *device, uint32_t count,
                          const struct vk_sync_wait *items, unsigned flags, uint64_t timeout)
{
   (void)device;
   assert(!chains && !executions && !signals && flags == VK_SYNC_WAIT_COMPLETE);
   assert(timeout == 12345678900ull);
   if (count) assert(items && items[0].wait_value == 17);
   waits++;
   return wait_result;
}
void anv_cmd_buffer_chain_command_buffers(struct anv_cmd_buffer **cmds, uint32_t count)
{ assert(waits == 1 && !executions && !signals && count && cmds); chains++; }
VkResult vk_sync_signal(struct vk_device *device, struct vk_sync *sync, uint64_t value)
{
   (void)device;
   assert(waits == 1 && executions == (expected_bytes != 0) && execute_result == ANV_NATIVE_OK && !stale);
   signals++;
   if (signals == signal_failure) return VK_ERROR_UNKNOWN;
   sync->signals++; sync->value = value;
   return VK_SUCCESS;
}
static enum anv_native_status allocate(void *ctx, uint64_t size, uint8_t pat, struct anv_native_allocation *out)
{
   assert(pat == 3 || pat == 1);
   (void)ctx;
   void *cpu = aligned_alloc(4096, size);
   assert(cpu); memset(cpu, 0, size);
   *out = (struct anv_native_allocation){(uintptr_t)cpu, size, cpu};
   return ANV_NATIVE_OK;
}
static enum anv_native_status release(void *ctx, uint64_t token)
{ (void)ctx; free((void *)(uintptr_t)token); return ANV_NATIVE_OK; }
static enum anv_native_status bind(void *ctx, uint64_t token, uint64_t addr, uint64_t size, uint8_t pat)
{ (void)ctx; assert(token && addr && size && pat == 3); return ANV_NATIVE_OK; }
static enum anv_native_status unbind(void *ctx, uint64_t token, uint64_t addr, uint64_t size)
{ (void)ctx; assert(token && addr && size); return ANV_NATIVE_OK; }
static enum anv_native_status execute(void *ctx, uint64_t addr, uint64_t size,
                                      uint64_t sequence, struct anv_native_completion *out)
{
   (void)ctx;
   assert(waits == 1 && !signals && addr == expected_address && size == expected_bytes);
   assert(aluminos_anv_owner_device_status(executing_owner)==ANV_NATIVE_OK);
   executions++;
   if (execute_result == ANV_NATIVE_OK)
      *out = (struct anv_native_completion){sequence - stale, 0x80000001};
   return execute_result;
}
static enum anv_native_status execute_video(void *ctx, uint64_t addr, uint64_t size,
                                           uint64_t sequence, struct anv_native_completion *out)
{
   enum anv_native_status result = execute(ctx, addr, size, sequence, out);
   out->irq_identity = 0;
   return result;
}
static enum anv_native_status enqueue(void *ctx,uint64_t addr,uint64_t size,uint64_t sequence)
{
   assert(ctx==&waits && addr==expected_address && size==expected_bytes && sequence==1);
   assert(aluminos_anv_poll_render(executing_owner,sequence)==ANV_NATIVE_BUSY);
   return ANV_NATIVE_OK;
}
static enum anv_native_status poll_irq(void *ctx,uint64_t sequence,struct anv_native_completion *out)
{
   assert(ctx==&waits && sequence==1);
   if (!render_complete) return ANV_NATIVE_BUSY;
   *out=(struct anv_native_completion){sequence,0x80000001};
   return ANV_NATIVE_OK;
}
int main(void)
{
   const struct anv_native_memory_ops ops = {allocate, release, bind, unbind, execute, NULL, execute_video, NULL, NULL, NULL};
   const struct vk_sync_type sync_type = {VK_SYNC_FEATURE_CPU_WAIT | VK_SYNC_FEATURE_CPU_SIGNAL};
   const struct vk_sync_type unsupported_type = {0};
   for (unsigned test = 0; test < 39; test++) {
      waits = chains = executions = losses = signals = signal_failure = 0;
      wait_result = VK_SUCCESS; execute_result = ANV_NATIVE_OK; stale = false;
      struct anv_instance instance = {0};
      if (test==38) {
         struct anv_native_memory_ops queued_ops=ops;
         queued_ops.submit_render=enqueue;
         queued_ops.poll_render=queued_ops.retire_render=poll_irq;
         instance.native_owner=aluminos_anv_owner_create_with_event(&waits,&queued_ops,
            (struct aluminos_completion_event_handle){&render_complete,&irq_ops});
      } else {
         instance.native_owner=aluminos_anv_owner_create(&waits,&ops);
      }
      executing_owner=instance.native_owner;
      assert(instance.native_owner && aluminos_anv_owner_claim(instance.native_owner) == ANV_NATIVE_OK);
      assert(aluminos_anv_owner_device_claim(instance.native_owner) == ANV_NATIVE_OK);
      uint32_t handle; uint64_t actual;
      assert(aluminos_anv_memory_allocate(instance.native_owner, 4096, 3, &handle, &actual) == ANV_NATIVE_OK);
      assert(aluminos_anv_memory_bind(instance.native_owner, handle, 0x100000) == ANV_NATIVE_OK);
      void *map = NULL;
      assert(aluminos_anv_memory_map(instance.native_owner, handle, 0, actual, &map) == ANV_NATIVE_OK);
      struct anv_bo bo = {.offset = 0x100000, .size = actual, .map = map};
      struct anv_physical_device physical = {.instance = &instance};
      struct anv_device device = {.physical = &physical, .trivial_batch_bo = &bo};
      struct anv_queue_family family = {INTEL_ENGINE_CLASS_RENDER};
      struct vk_sync dependency = {.type = &sync_type, .flags = VK_SYNC_IS_TIMELINE},
                     done = {.type = &sync_type, .flags = VK_SYNC_IS_TIMELINE}, debug = {.type = &sync_type};
      struct anv_queue queue = {.device=&device,.family=&family,.sync=&debug};
      struct vk_sync_wait wait = {&dependency, 17};
      struct vk_sync_signal signal = {&done, 29};
      struct anv_cmd_buffer cmd = {.device = &device, .chainable = true};
      struct anv_batch_bo batch = {.bo = &bo, .length = 24};
      cmd.batch_bos.next = cmd.batch_bos.prev = &batch.link;
      batch.link.next = batch.link.prev = &cmd.batch_bos;
      struct anv_cmd_buffer cmd2 = {.device = &device, .chainable = true};
      struct anv_batch_bo batch2 = {.bo = &bo, .length = 24};
      cmd2.batch_bos.next = cmd2.batch_bos.prev = &batch2.link;
      batch2.link.next = batch2.link.prev = &cmd2.batch_bos;
      struct anv_cmd_buffer *cmds[] = {&cmd, &cmd2};
      uint32_t count = test == 1 ? 0 : test >= 18 ? 2 : 1;
      expected_address = bo.offset; expected_bytes = count ? 24 : 0;
      if (test==38) queue.sync=NULL;
      if (test==36 || test==37) {instance.native_worker_access=true;done.flags=0;signal.signal_value=0;}
      if (test == 2) wait_result = VK_TIMEOUT;
      if (test == 3 || test==37) execute_result = ANV_NATIVE_LOST;
      if (test == 4) stale = true;
      if (test == 5) signal_failure = 1;
      if (test == 35) family.engine_class = INTEL_ENGINE_CLASS_VIDEO;
      if (test == 6) family.engine_class = 1;
      if (test == 7) cmd.companion_rcs_cmd_buffer = &cmd;
      if (test == 8) done.type = &unsupported_type;
      if (test == 9) batch.length = 4100;
      if (test == 10) physical.memory.need_flush = true;
      if (test == 11) execute_result = ANV_NATIVE_BUSY;
      if (test == 12) signal_failure = 2;
      if (test == 13) dependency.type = &unsupported_type;
      if (test == 14) dependency.flags = 0;
      if (test == 15) done.flags = 0;
      if (test == 16) signal.signal_value = 0;
      if (test == 17) cmd.device = NULL;
      if (test == 19) cmd2.chainable = false;
      VkResult result;
      struct vk_sync internal = {.type = &sync_type};
      if (test < 20 || test >= 35) {
         result = aluminos_anv_queue_exec_locked(&queue, 1, &wait, count,
                                                 cmds, 1, &signal, NULL, 0, NULL);
      } else {
         struct anv_bo *bos[] = {&bo, &bo};
         struct anv_async_submit submit = {
            .queue = &queue, .signal = {.sync = &internal},
            .batch = {.status = VK_SUCCESS, .start = map, .next = (char *)map + 24},
            .batch_bos = {.data = bos, .size = sizeof(bos[0])},
         };
         expected_bytes = 24;
         if (test == 21) { submit.batch_bos.size = sizeof(bos); expected_bytes = actual; }
         if (test == 22) submit.use_companion_rcs = true;
         if (test == 23) submit.batch.status = VK_ERROR_UNKNOWN;
         if (test == 24) submit.batch_bos.size = 0;
         if (test == 25) bo.map = NULL;
         if (test == 26) submit.batch.next = (char *)map + actual + 4;
         if (test == 27) submit.batch.next = map;
         if (test == 28) internal.type = &unsupported_type;
         if (test == 29) execute_result = ANV_NATIVE_LOST;
         if (test == 30) stale = true;
         if (test == 31) signal_failure = 2;
         if (test == 32) wait_result = VK_TIMEOUT;
         if (test == 33) submit.batch.next = (char *)map + 3;
         if (test == 34) execute_result = ANV_NATIVE_BUSY;
         result = aluminos_anv_queue_exec_async(&submit, 1, &wait, 1, &signal);
         if (test == 20 || test == 21) {
            assert(result == VK_SUCCESS && executions == 1 && waits == 1 && !chains);
            assert(done.signals == 1 && internal.signals == 1 && debug.signals == 1);
         } else if (test >= 29 && test <= 32) {
            assert(result == VK_ERROR_DEVICE_LOST && losses == 1 && !internal.signals && !debug.signals);
            assert(done.signals == (test == 31));
            assert(aluminos_anv_memory_release(instance.native_owner, handle) == ANV_NATIVE_LOST);
            continue;
         } else if (test == 34) {
            assert(result == VK_ERROR_OUT_OF_DEVICE_MEMORY && executions == 1 && !signals);
         } else {
            assert(result != VK_SUCCESS && !waits && !executions && !signals);
         }
      }
      if (test==37) {
         assert(result==VK_ERROR_DEVICE_LOST && executions==1 && !done.signals && !debug.signals);
         assert(deferred_poll(deferred_owner,deferred_receipt)==VK_ERROR_DEVICE_LOST);
         assert(aluminos_anv_memory_unbind(instance.native_owner,handle)==ANV_NATIVE_LOST);
         continue;
      } else if (test==38) {
         assert(result==VK_SUCCESS && render_complete && !done.signals);
      } else if (test==36) {
         assert(result==VK_SUCCESS && !done.signals && executions==1 && debug.signals==1);
         assert(deferred_poll(deferred_owner,deferred_receipt)==VK_SUCCESS);
      } else if (test < 2 || test == 18 || test == 35) {
         assert(result == VK_SUCCESS && waits == 1 && executions == !!count && chains == !!count);
         assert(done.signals == 1 && done.value == 29 && debug.signals == 1 && debug.value == 0);
      } else if ((test >= 2 && test <= 5) || test == 12) {
         assert(result == VK_ERROR_DEVICE_LOST && losses == 1);
         assert(executions == (test != 2));
         assert(done.signals == (test == 12) && !debug.signals);
         assert(aluminos_anv_memory_unbind(instance.native_owner, handle) == ANV_NATIVE_LOST);
         continue; /* Quarantine remains until process exit. */
      } else if (test == 11) {
         assert(result == VK_ERROR_OUT_OF_DEVICE_MEMORY && executions == 1 && !signals);
      } else if (test < 20) {
         assert(result != VK_SUCCESS && !waits && !chains && !executions && !signals);
      }
      assert(aluminos_anv_memory_unbind(instance.native_owner, handle) == ANV_NATIVE_OK);
      assert(aluminos_anv_memory_release(instance.native_owner, handle) == ANV_NATIVE_OK);
      assert(aluminos_anv_owner_device_unclaim(instance.native_owner) == ANV_NATIVE_OK);
      assert(aluminos_anv_owner_unclaim(instance.native_owner) == ANV_NATIVE_OK);
      assert(aluminos_anv_owner_destroy(instance.native_owner) == ANV_NATIVE_OK);
   }
   assert(!irq_references && irq_notifications==1);
   irq_references=1;
   assert(!aluminos_anv_owner_create_with_event(NULL,&ops,
      (struct aluminos_completion_event_handle){&render_complete,&irq_ops}));
   assert(!irq_references);
   return 0;
}
