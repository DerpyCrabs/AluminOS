/* SPDX-License-Identifier: MIT */
#include "nvk_native_sync.h"
#include "vk_device.h"
#include "util/cnd_monotonic.h"
#include "util/timespec.h"
#include <stdint.h>
#include <stdio.h>
#include <stdatomic.h>

struct native_completion {
   atomic_uint references;
   void *owner;
   aluminos_nvk_completion_poll poll;
   uint64_t receipt, value;
};
static void unref_completion(struct native_completion *c)
{
   if (c && atomic_fetch_sub(&c->references, 1) == 1) free(c);
}
struct native_sync {
   struct vk_sync base;
   mtx_t mutex;
   struct u_cnd_monotonic changed;
   uint64_t value;
   struct native_completion *completion;
};
static struct native_sync *event(struct vk_sync *sync) { return (struct native_sync *)sync; }
static VkResult init(struct vk_device *dev, struct vk_sync *sync, uint64_t value)
{
   if (sync->flags & ~VK_SYNC_IS_TIMELINE) return VK_ERROR_FEATURE_NOT_PRESENT;
   struct native_sync *s = event(sync);
   if (mtx_init(&s->mutex, mtx_plain) != thrd_success) return VK_ERROR_OUT_OF_HOST_MEMORY;
   if (u_cnd_monotonic_init(&s->changed) != thrd_success) {
      mtx_destroy(&s->mutex); return VK_ERROR_OUT_OF_HOST_MEMORY;
   }
   s->completion = NULL;
   s->value = (sync->flags & VK_SYNC_IS_TIMELINE) ? value : (value != 0); return VK_SUCCESS;
}
static void finish(struct vk_device *dev, struct vk_sync *sync)
{
   /* Vulkan lifetime rules require all users/waiters to have released it. */
   unref_completion(event(sync)->completion);
   u_cnd_monotonic_destroy(&event(sync)->changed); mtx_destroy(&event(sync)->mutex);
}
/* Pin the payload across the unlocked hardware observation. Concurrent binary
 * move or host signal cannot apply an old observation to a different payload. */
static VkResult progress(struct native_sync *s)
{
   if (mtx_lock(&s->mutex) != thrd_success) return VK_ERROR_UNKNOWN;
   struct native_completion *c = s->completion;
   if (c) atomic_fetch_add(&c->references, 1);
   mtx_unlock(&s->mutex);
   if (!c) return VK_SUCCESS;
   VkResult result = c->poll(c->owner, c->receipt);
   if (mtx_lock(&s->mutex) != thrd_success) { unref_completion(c); return VK_ERROR_UNKNOWN; }
   if (s->completion == c && result == VK_SUCCESS) {
      if (c->value > s->value) s->value = c->value;
      s->completion = NULL;
      unref_completion(c);
      if (u_cnd_monotonic_broadcast(&s->changed) != thrd_success) result = VK_ERROR_UNKNOWN;
   }
   mtx_unlock(&s->mutex);
   unref_completion(c);
   return result;
}
VkResult aluminos_nvk_sync_defer(struct vk_sync *sync, uint64_t value, void *owner,
   aluminos_nvk_completion_poll poll, uint64_t receipt)
{
   if (!sync || sync->type != &aluminos_nvk_sync_type || !owner || !poll || !receipt ||
       (!(sync->flags & VK_SYNC_IS_TIMELINE) && value)) return VK_ERROR_UNKNOWN;
   struct native_sync *s = event(sync);
   VkResult result = progress(s);
   if (result != VK_SUCCESS) return result;
   struct native_completion *c = malloc(sizeof(*c));
   if (!c) return VK_ERROR_OUT_OF_HOST_MEMORY;
   atomic_init(&c->references, 1);
   c->owner = owner; c->poll = poll; c->receipt = receipt;
   c->value = sync->flags & VK_SYNC_IS_TIMELINE ? value : 1;
   if (mtx_lock(&s->mutex) != thrd_success) { unref_completion(c); return VK_ERROR_UNKNOWN; }
   if (s->completion || c->value < s->value || (!(sync->flags & VK_SYNC_IS_TIMELINE) && s->value)) {
      mtx_unlock(&s->mutex); unref_completion(c); return VK_ERROR_UNKNOWN;
   }
   s->completion = c;
   int ret = u_cnd_monotonic_broadcast(&s->changed);
   mtx_unlock(&s->mutex);
   return ret == thrd_success ? VK_SUCCESS : VK_ERROR_UNKNOWN;
}
VkResult aluminos_nvk_sync_ordered_receipt(struct vk_sync *sync,uint64_t value,void *owner,
   aluminos_nvk_completion_poll poll,bool consume_binary,uint64_t *receipt)
{
   if (!sync || sync->type!=&aluminos_nvk_sync_type || !owner || !poll || !receipt ||
       (!(sync->flags & VK_SYNC_IS_TIMELINE) && value)) return VK_ERROR_UNKNOWN;
   struct native_sync *s=event(sync);
   uint64_t target=(sync->flags & VK_SYNC_IS_TIMELINE) ? value : 1;
   if (mtx_lock(&s->mutex)!=thrd_success) return VK_ERROR_UNKNOWN;
   VkResult result=VK_NOT_READY;
   if (s->value>=target) { *receipt=0;result=VK_SUCCESS; }
   else if (s->completion && s->completion->owner==owner && s->completion->poll==poll &&
            s->completion->value>=target) {
      *receipt=s->completion->receipt;result=VK_SUCCESS;
   }
   if (result==VK_SUCCESS && consume_binary && !(sync->flags & VK_SYNC_IS_TIMELINE)) {
      struct native_completion *c=s->completion;
      s->completion=NULL;s->value=0;
      unref_completion(c);
   }
   mtx_unlock(&s->mutex);
   return result;
}
static VkResult signal_event(struct vk_device *dev, struct vk_sync *sync, uint64_t value)
{
   if (!(sync->flags & VK_SYNC_IS_TIMELINE) && value) return VK_ERROR_UNKNOWN;
   if (dev && vk_device_is_lost_no_report(dev)) return VK_ERROR_DEVICE_LOST;
   struct native_sync *s = event(sync);
   if (mtx_lock(&s->mutex) != thrd_success) return VK_ERROR_UNKNOWN;
   if (sync->flags & VK_SYNC_IS_TIMELINE) {
      if (value < s->value) { mtx_unlock(&s->mutex); return VK_ERROR_UNKNOWN; }
      s->value = value;
   } else s->value = 1;
   int ret = u_cnd_monotonic_broadcast(&s->changed);
   mtx_unlock(&s->mutex);
   return ret == thrd_success ? VK_SUCCESS : VK_ERROR_UNKNOWN;
}
static VkResult get_value(struct vk_device *dev, struct vk_sync *sync, uint64_t *value)
{
   if (!(sync->flags & VK_SYNC_IS_TIMELINE)) return VK_ERROR_UNKNOWN;
   if (dev && vk_device_is_lost_no_report(dev)) return VK_ERROR_DEVICE_LOST;
   struct native_sync *s = event(sync);
   VkResult result = progress(s);
   if (result != VK_SUCCESS && result != VK_NOT_READY) return result;
   if (mtx_lock(&s->mutex) != thrd_success) return VK_ERROR_UNKNOWN;
   *value = s->value;
   mtx_unlock(&s->mutex); return VK_SUCCESS;
}
static VkResult reset(struct vk_device *dev, struct vk_sync *sync)
{
   if (sync->flags & VK_SYNC_IS_TIMELINE) return VK_ERROR_UNKNOWN;
   struct native_sync *s = event(sync);
   VkResult result = progress(s);
   if (result != VK_SUCCESS) return result == VK_NOT_READY ? VK_ERROR_UNKNOWN : result;
   if (mtx_lock(&s->mutex) != thrd_success) return VK_ERROR_UNKNOWN;
   if (s->completion) { mtx_unlock(&s->mutex); return VK_ERROR_UNKNOWN; }
   s->value = 0; mtx_unlock(&s->mutex); return VK_SUCCESS;
}
static VkResult move(struct vk_device *dev, struct vk_sync *dst, struct vk_sync *src)
{
   if (dst == src || ((dst->flags | src->flags) & VK_SYNC_IS_TIMELINE)) return VK_ERROR_UNKNOWN;
   struct native_sync *a = event(dst), *b = event(src);
   struct native_sync *first = (uintptr_t)a < (uintptr_t)b ? a : b;
   struct native_sync *second = first == a ? b : a;
   if (mtx_lock(&first->mutex) != thrd_success) return VK_ERROR_UNKNOWN;
   if (mtx_lock(&second->mutex) != thrd_success) { mtx_unlock(&first->mutex); return VK_ERROR_UNKNOWN; }
   if (a->completion) { mtx_unlock(&second->mutex); mtx_unlock(&first->mutex); return VK_ERROR_UNKNOWN; }
   a->value = b->value; b->value = 0;
   a->completion = b->completion; b->completion = NULL;
   int ret = u_cnd_monotonic_broadcast(&a->changed);
   mtx_unlock(&second->mutex); mtx_unlock(&first->mutex);
   return ret == thrd_success ? VK_SUCCESS : VK_ERROR_UNKNOWN;
}
static VkResult wait_event(struct vk_device *dev, struct vk_sync *sync, uint64_t value,
                           enum vk_sync_wait_flags flags, uint64_t deadline)
{
   if ((!(sync->flags & VK_SYNC_IS_TIMELINE) && value) || (flags & ~VK_SYNC_WAIT_PENDING)) return VK_ERROR_UNKNOWN;
   uint64_t target = (sync->flags & VK_SYNC_IS_TIMELINE) ? value : 1;
   struct native_sync *s = event(sync);
   while (true) {
      if (dev && vk_device_is_lost_no_report(dev)) return VK_ERROR_DEVICE_LOST;
      if (flags & VK_SYNC_WAIT_PENDING) {
         if (mtx_lock(&s->mutex) != thrd_success) return VK_ERROR_UNKNOWN;
         bool pending = s->value >= target || (s->completion && s->completion->value >= target);
         mtx_unlock(&s->mutex);
         if (pending) return VK_SUCCESS;
      }
      VkResult result = progress(s);
      if (result != VK_SUCCESS && result != VK_NOT_READY) return result;
      if (mtx_lock(&s->mutex) != thrd_success) return VK_ERROR_UNKNOWN;
      if (s->value >= target || ((flags & VK_SYNC_WAIT_PENDING) && s->completion && s->completion->value >= target)) {
         mtx_unlock(&s->mutex); return VK_SUCCESS;
      }
      uint64_t now = os_time_get_nano();
      if (now >= deadline) { mtx_unlock(&s->mutex); return VK_TIMEOUT; }
      // Native GPU dependencies get bounded observations; ordinary host events
      // retain condition wakeups and bounded device-loss detection. Polling
      // never holds the sync mutex while it enters the GPU owner.
      uint64_t interval = s->completion ? UINT64_C(1000000) : UINT64_C(100000000);
      uint64_t check = now > UINT64_MAX - interval ? UINT64_MAX : now + interval;
      struct timespec timeout;
      timespec_from_nsec(&timeout, MIN2(deadline, check));
      int ret = u_cnd_monotonic_timedwait(&s->changed, &s->mutex, &timeout);
      mtx_unlock(&s->mutex);
      if (ret != thrd_success && ret != thrd_timedout) return VK_ERROR_UNKNOWN;
   }
}
const struct vk_sync_type aluminos_nvk_sync_type = {
   .size = sizeof(struct native_sync),
   /* A deferred receipt is pending before its hardware completion. No native
    * wait-before-signal submission is advertised; Mesa may assist timelines. */
   .features = VK_SYNC_FEATURE_BINARY | VK_SYNC_FEATURE_TIMELINE | VK_SYNC_FEATURE_GPU_WAIT | VK_SYNC_FEATURE_GPU_MULTI_WAIT |
               VK_SYNC_FEATURE_CPU_WAIT | VK_SYNC_FEATURE_CPU_RESET | VK_SYNC_FEATURE_CPU_SIGNAL |
               VK_SYNC_FEATURE_WAIT_PENDING,
   .init = init, .finish = finish, .signal = signal_event, .get_value = get_value, .reset = reset, .move = move, .wait = wait_event,
};
static int signal_thread(void *data)
{
   struct timespec delay = { .tv_nsec = 20000000 };
   thrd_sleep(&delay, NULL);
   return vk_sync_signal(NULL, data, 0) == VK_SUCCESS ? 0 : 1;
}
struct timeline_worker { struct vk_sync *sync; struct vk_device *lose; uint64_t value; };
static int advance_timeline(void *data)
{
   struct timeline_worker *worker = data;
   struct timespec delay = { .tv_nsec = 20000000 };
   thrd_sleep(&delay, NULL);
   if (worker->lose) { p_atomic_inc(&worker->lose->_lost.lost); return 0; }
   return vk_sync_signal(NULL, worker->sync, worker->value) == VK_SUCCESS ? 0 : 1;
}
static bool qualify_timeline(void)
{
   struct native_sync timeline;
   const uint64_t first = UINT64_C(0x100000001), last = first + 8;
   if (vk_sync_init(NULL, &timeline.base, &aluminos_nvk_sync_type, VK_SYNC_IS_TIMELINE, first) != VK_SUCCESS) return false;
   uint64_t value = 0;
   bool ok = vk_sync_get_value(NULL, &timeline.base, &value) == VK_SUCCESS && value == first;
   ok &= vk_sync_wait(NULL, &timeline.base, first, VK_SYNC_WAIT_COMPLETE, 0) == VK_SUCCESS;
   ok &= vk_sync_wait(NULL, &timeline.base, first + 1, VK_SYNC_WAIT_PENDING, 0) == VK_TIMEOUT;
   ok &= vk_sync_signal(NULL, &timeline.base, first - 1) == VK_ERROR_UNKNOWN;
   ok &= vk_sync_get_value(NULL, &timeline.base, &value) == VK_SUCCESS && value == first;
   ok &= reset(NULL, &timeline.base) == VK_ERROR_UNKNOWN;
   struct timeline_worker data = { .sync = &timeline.base, .value = last };
   thrd_t worker;
   if (thrd_create(&worker, advance_timeline, &data) != thrd_success) ok = false;
   else {
      ok &= vk_sync_wait(NULL, &timeline.base, first + 2, VK_SYNC_WAIT_COMPLETE,
                         os_time_get_nano() + UINT64_C(1000000000)) == VK_SUCCESS;
      int result = 1;
      ok &= thrd_join(worker, &result) == thrd_success && result == 0;
      ok &= vk_sync_get_value(NULL, &timeline.base, &value) == VK_SUCCESS && value == last;
      ok &= vk_sync_wait(NULL, &timeline.base, last, VK_SYNC_WAIT_PENDING, 0) == VK_SUCCESS;
   }
   struct vk_device *lost = calloc(1, sizeof(*lost));
   if (!lost) ok = false;
   else {
      data.lose = lost;
      if (thrd_create(&worker, advance_timeline, &data) != thrd_success) ok = false;
      else {
         uint64_t start = os_time_get_nano();
         ok &= wait_event(lost, &timeline.base, last + 1, VK_SYNC_WAIT_COMPLETE, UINT64_MAX) == VK_ERROR_DEVICE_LOST;
         ok &= (uint64_t)os_time_get_nano() - start < UINT64_C(1000000000);
         int result = 1;
         ok &= thrd_join(worker, &result) == thrd_success && result == 0;
         ok &= get_value(lost, &timeline.base, &value) == VK_ERROR_DEVICE_LOST;
      }
      free(lost);
   }
   vk_sync_finish(NULL, &timeline.base); return ok;
}
struct deferred_probe { struct native_sync *sync; uint64_t receipt; atomic_int result; unsigned polls; };
static VkResult poll_probe(void *ptr, uint64_t receipt)
{
   struct deferred_probe *p = ptr;
   if (receipt != p->receipt || mtx_trylock(&p->sync->mutex) != thrd_success) return VK_ERROR_UNKNOWN;
   mtx_unlock(&p->sync->mutex);
   p->polls++;
   return atomic_load(&p->result);
}
static bool qualify_deferred(void)
{
   struct native_sync a, b, timeline;
   if (vk_sync_init(NULL, &a.base, &aluminos_nvk_sync_type, 0, 0) != VK_SUCCESS) return false;
   if (vk_sync_init(NULL, &b.base, &aluminos_nvk_sync_type, 0, 0) != VK_SUCCESS) {
      vk_sync_finish(NULL, &a.base); return false;
   }
   if (vk_sync_init(NULL, &timeline.base, &aluminos_nvk_sync_type, VK_SYNC_IS_TIMELINE, 7) != VK_SUCCESS) {
      vk_sync_finish(NULL, &b.base); vk_sync_finish(NULL, &a.base); return false;
   }
   struct deferred_probe p = {.sync=&a,.receipt=19};
   atomic_init(&p.result, VK_NOT_READY);
   bool ok = aluminos_nvk_sync_defer(&a.base, 0, &p, poll_probe, p.receipt) == VK_SUCCESS;
   uint64_t ordered=0;
   unsigned before_polls=p.polls;
   ok &= aluminos_nvk_sync_ordered_receipt(&a.base,0,&p,poll_probe,false,&ordered)==VK_SUCCESS && ordered==19;
   ok &= p.polls==before_polls; /* No completion poll and no premature host signal. */
   ok &= aluminos_nvk_sync_ordered_receipt(&a.base,0,&b,poll_probe,false,&ordered)==VK_NOT_READY;
   ok &= vk_sync_wait(NULL, &a.base, 0, VK_SYNC_WAIT_PENDING, 0) == VK_SUCCESS;
   ok &= vk_sync_wait(NULL, &a.base, 0, VK_SYNC_WAIT_COMPLETE, 0) == VK_TIMEOUT;
   ok &= vk_sync_reset(NULL, &a.base) == VK_ERROR_UNKNOWN;
   ok &= aluminos_nvk_sync_defer(&a.base, 0, &p, poll_probe, p.receipt) == VK_NOT_READY;
   ok &= vk_sync_move(NULL, &b.base, &a.base) == VK_SUCCESS;
   p.sync = &b;
   ok &= vk_sync_wait(NULL, &a.base, 0, VK_SYNC_WAIT_PENDING, 0) == VK_TIMEOUT;
   ok &= vk_sync_wait(NULL, &b.base, 0, VK_SYNC_WAIT_PENDING, 0) == VK_SUCCESS;
   ok &= vk_sync_wait(NULL, &b.base, 0, VK_SYNC_WAIT_COMPLETE, 0) == VK_TIMEOUT;
   ok &= aluminos_nvk_sync_ordered_receipt(&b.base,0,&p,poll_probe,true,&ordered)==VK_SUCCESS && ordered==19;
   ok &= vk_sync_reset(NULL,&b.base)==VK_SUCCESS;
   ok &= vk_sync_wait(NULL,&b.base,0,VK_SYNC_WAIT_COMPLETE,0)==VK_TIMEOUT;
   /* Reusing the binary semaphore must install a fresh payload. */
   ok &= aluminos_nvk_sync_defer(&b.base,0,&p,poll_probe,p.receipt)==VK_SUCCESS;
   atomic_store(&p.result, VK_SUCCESS);
   ok &= vk_sync_wait(NULL, &b.base, 0, VK_SYNC_WAIT_COMPLETE, 0) == VK_SUCCESS;
   unsigned polls = p.polls;
   ok &= vk_sync_wait(NULL, &b.base, 0, VK_SYNC_WAIT_COMPLETE, 0) == VK_SUCCESS && p.polls == polls;
   ok &= vk_sync_reset(NULL, &b.base) == VK_SUCCESS;
   p.sync = &timeline; p.receipt++;
   atomic_store(&p.result, VK_NOT_READY);
   const uint64_t target = UINT64_C(0x100000003);
   ok &= aluminos_nvk_sync_defer(&timeline.base, target, &p, poll_probe, p.receipt) == VK_SUCCESS;
   uint64_t value = 0;
   ok &= vk_sync_get_value(NULL, &timeline.base, &value) == VK_SUCCESS && value == 7;
   ok &= vk_sync_wait(NULL, &timeline.base, target, VK_SYNC_WAIT_PENDING, 0) == VK_SUCCESS;
   ok &= vk_sync_wait(NULL, &timeline.base, target, VK_SYNC_WAIT_COMPLETE, 0) == VK_TIMEOUT;
   ok &= aluminos_nvk_sync_ordered_receipt(&timeline.base,target,&p,poll_probe,false,&ordered)==VK_SUCCESS && ordered==p.receipt;
   ok &= aluminos_nvk_sync_ordered_receipt(&timeline.base,target+1,&p,poll_probe,false,&ordered)==VK_NOT_READY;
   ok &= aluminos_nvk_sync_ordered_receipt(&timeline.base,7,&p,poll_probe,false,&ordered)==VK_SUCCESS && ordered==0;
   atomic_store(&p.result, VK_SUCCESS);
   ok &= vk_sync_get_value(NULL, &timeline.base, &value) == VK_SUCCESS && value == target;
   ok &= aluminos_nvk_sync_defer(&timeline.base, target - 1, &p, poll_probe, p.receipt) == VK_ERROR_UNKNOWN;
   p.sync = &a; p.receipt++;
   atomic_store(&p.result, VK_ERROR_DEVICE_LOST);
   ok &= aluminos_nvk_sync_defer(&a.base, 0, &p, poll_probe, p.receipt) == VK_SUCCESS;
   ok &= vk_sync_wait(NULL, &a.base, 0, VK_SYNC_WAIT_COMPLETE, UINT64_MAX) == VK_ERROR_DEVICE_LOST;
   vk_sync_finish(NULL, &timeline.base); vk_sync_finish(NULL, &b.base); vk_sync_finish(NULL, &a.base);
   if (ok) fprintf(stderr, "AluminOS: MESA sync-deferred pending=separate binary-move=retained timeline64=verified poll-lock=free lost=propagated\n");
   return ok;
}

bool aluminos_nvk_sync_qualification(void)
{
   if (!qualify_timeline() || !qualify_deferred()) return false;
   struct native_sync a, b;
   if (vk_sync_init(NULL, &a.base, &aluminos_nvk_sync_type, 0, 0) != VK_SUCCESS) return false;
   if (vk_sync_init(NULL, &b.base, &aluminos_nvk_sync_type, 0, 0) != VK_SUCCESS) {
      vk_sync_finish(NULL, &a.base); return false;
   }
   bool ok = vk_sync_wait(NULL, &a.base, 0, VK_SYNC_WAIT_COMPLETE, 0) == VK_TIMEOUT;
   uint64_t deadline = os_time_get_nano() + UINT64_C(2000000);
   ok &= vk_sync_wait(NULL, &a.base, 0, VK_SYNC_WAIT_COMPLETE, deadline) == VK_TIMEOUT;
   ok &= (uint64_t)os_time_get_nano() >= deadline;
   ok &= vk_sync_signal(NULL, &a.base, 0) == VK_SUCCESS;
   ok &= vk_sync_wait(NULL, &a.base, 0, VK_SYNC_WAIT_PENDING, 0) == VK_SUCCESS;
   ok &= vk_sync_move(NULL, &b.base, &a.base) == VK_SUCCESS;
   ok &= vk_sync_wait(NULL, &a.base, 0, VK_SYNC_WAIT_COMPLETE, 0) == VK_TIMEOUT;
   ok &= vk_sync_wait(NULL, &b.base, 0, VK_SYNC_WAIT_COMPLETE, 0) == VK_SUCCESS;
   ok &= vk_sync_reset(NULL, &b.base) == VK_SUCCESS;
   ok &= vk_sync_wait(NULL, &b.base, 0, VK_SYNC_WAIT_COMPLETE, 0) == VK_TIMEOUT;
   thrd_t worker;
   if (thrd_create(&worker, signal_thread, &a.base) != thrd_success) ok = false;
   else {
      ok &= vk_sync_wait(NULL, &a.base, 0, VK_SYNC_WAIT_COMPLETE, os_time_get_nano() + UINT64_C(1000000000)) == VK_SUCCESS;
      int result = 1;
      ok &= thrd_join(worker, &result) == thrd_success && result == 0;
   }
   vk_sync_finish(NULL, &b.base); vk_sync_finish(NULL, &a.base);
   if (ok) fprintf(stderr, "AluminOS: MESA sync=timeline64 monotonic=verified wake=verified lost-wait=bounded binary=preserved\n");
   return ok;
}
