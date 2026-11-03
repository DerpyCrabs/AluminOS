/* SPDX-License-Identifier: MIT */
#include "nvk_native_sync.h"
#include "util/cnd_monotonic.h"
#include "util/timespec.h"
#include <stdint.h>

struct native_sync {
   struct vk_sync base;
   mtx_t mutex;
   struct u_cnd_monotonic changed;
   bool signaled;
};
static struct native_sync *event(struct vk_sync *sync) { return (struct native_sync *)sync; }
static VkResult init(struct vk_device *dev, struct vk_sync *sync, uint64_t value)
{
   if (sync->flags) return VK_ERROR_FEATURE_NOT_PRESENT;
   struct native_sync *s = event(sync);
   if (mtx_init(&s->mutex, mtx_plain) != thrd_success) return VK_ERROR_OUT_OF_HOST_MEMORY;
   if (u_cnd_monotonic_init(&s->changed) != thrd_success) {
      mtx_destroy(&s->mutex); return VK_ERROR_OUT_OF_HOST_MEMORY;
   }
   s->signaled = value != 0; return VK_SUCCESS;
}
static void finish(struct vk_device *dev, struct vk_sync *sync)
{
   /* Vulkan lifetime rules require all users/waiters to have released it. */
   u_cnd_monotonic_destroy(&event(sync)->changed); mtx_destroy(&event(sync)->mutex);
}
static VkResult signal_event(struct vk_device *dev, struct vk_sync *sync, uint64_t value)
{
   if (value != 0) return VK_ERROR_UNKNOWN;
   struct native_sync *s = event(sync);
   if (mtx_lock(&s->mutex) != thrd_success) return VK_ERROR_UNKNOWN;
   s->signaled = true;
   int ret = u_cnd_monotonic_broadcast(&s->changed);
   mtx_unlock(&s->mutex);
   return ret == thrd_success ? VK_SUCCESS : VK_ERROR_UNKNOWN;
}
static VkResult reset(struct vk_device *dev, struct vk_sync *sync)
{
   struct native_sync *s = event(sync);
   if (mtx_lock(&s->mutex) != thrd_success) return VK_ERROR_UNKNOWN;
   s->signaled = false; mtx_unlock(&s->mutex); return VK_SUCCESS;
}
static VkResult move(struct vk_device *dev, struct vk_sync *dst, struct vk_sync *src)
{
   if (dst == src) return VK_ERROR_UNKNOWN;
   struct native_sync *a = event(dst), *b = event(src);
   struct native_sync *first = (uintptr_t)a < (uintptr_t)b ? a : b;
   struct native_sync *second = first == a ? b : a;
   if (mtx_lock(&first->mutex) != thrd_success) return VK_ERROR_UNKNOWN;
   if (mtx_lock(&second->mutex) != thrd_success) { mtx_unlock(&first->mutex); return VK_ERROR_UNKNOWN; }
   a->signaled = b->signaled; b->signaled = false;
   int ret = u_cnd_monotonic_broadcast(&a->changed);
   mtx_unlock(&second->mutex); mtx_unlock(&first->mutex);
   return ret == thrd_success ? VK_SUCCESS : VK_ERROR_UNKNOWN;
}
static VkResult wait_event(struct vk_device *dev, struct vk_sync *sync, uint64_t value,
                           enum vk_sync_wait_flags flags, uint64_t deadline)
{
   if (value || (flags & ~VK_SYNC_WAIT_PENDING)) return VK_ERROR_UNKNOWN;
   struct native_sync *s = event(sync);
   if (mtx_lock(&s->mutex) != thrd_success) return VK_ERROR_UNKNOWN;
   VkResult result = VK_SUCCESS;
   while (!s->signaled) {
      if ((uint64_t)os_time_get_nano() >= deadline) { result = VK_TIMEOUT; break; }
      int ret;
      if (deadline == UINT64_MAX) {
         ret = u_cnd_monotonic_wait(&s->changed, &s->mutex);
      } else {
         struct timespec timeout;
         timespec_from_nsec(&timeout, deadline);
         ret = u_cnd_monotonic_timedwait(&s->changed, &s->mutex, &timeout);
      }
      if (ret != thrd_success && ret != thrd_timedout) { result = VK_ERROR_UNKNOWN; break; }
   }
   mtx_unlock(&s->mutex); return result;
}
const struct vk_sync_type aluminos_nvk_sync_type = {
   .size = sizeof(struct native_sync),
   /* exec is synchronous, so pending and completed become visible together.
    * Wait-before-signal GPU submission and timeline mode are not advertised. */
   .features = VK_SYNC_FEATURE_BINARY | VK_SYNC_FEATURE_GPU_WAIT | VK_SYNC_FEATURE_GPU_MULTI_WAIT |
               VK_SYNC_FEATURE_CPU_WAIT | VK_SYNC_FEATURE_CPU_RESET | VK_SYNC_FEATURE_CPU_SIGNAL |
               VK_SYNC_FEATURE_WAIT_PENDING,
   .init = init, .finish = finish, .signal = signal_event, .reset = reset, .move = move, .wait = wait_event,
};
static int signal_thread(void *data)
{
   struct timespec delay = { .tv_nsec = 20000000 };
   thrd_sleep(&delay, NULL);
   return vk_sync_signal(NULL, data, 0) == VK_SUCCESS ? 0 : 1;
}
bool aluminos_nvk_sync_qualification(void)
{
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
   vk_sync_finish(NULL, &b.base); vk_sync_finish(NULL, &a.base); return ok;
}
