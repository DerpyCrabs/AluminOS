/* SPDX-License-Identifier: MIT */
#include "nvk_native.h"
#include "nvk_native_sync.h"
#include "c11/threads.h"
#include <stdio.h>
#include <string.h>
#include <stdlib.h>
#include "util/os_time.h"

/* One gate encloses the borrowed Rust owner, including physical-device budget
 * queries. The scheduler-backed mutex parks contenders; it is not a spin lock
 * held across firmware or GPU completion waits. Metadata locks in nvkmd are a
 * separate responsibility. Callbacks must not re-enter this owner. */
struct aluminos_nvk_owner {
   mtx_t mutex;
   void *borrowed;
   struct aluminos_nvk_memory_ops ops;
};
#define SERIAL(name, params, args) \
static VkResult serial_##name params { \
   struct aluminos_nvk_owner *o = owner; \
   if (!o->ops.name) return VK_ERROR_FEATURE_NOT_PRESENT; \
   if (mtx_lock(&o->mutex) != thrd_success) return VK_ERROR_DEVICE_LOST; \
   VkResult result = o->ops.name args; \
   if (mtx_unlock(&o->mutex) != thrd_success) return VK_ERROR_DEVICE_LOST; \
   return result; \
}
SERIAL(allocate, (void *owner, uint64_t size, uint64_t align, struct aluminos_nvk_memory *out), (o->borrowed,size,align,out))
SERIAL(free, (void *owner, uint64_t id), (o->borrowed,id))
SERIAL(execute, (void *owner, const struct aluminos_nvk_exec *exec, uint32_t count), (o->borrowed,exec,count))
SERIAL(allocate_va, (void *owner, uint64_t size, uint64_t align, uint8_t kind, uint64_t fixed, struct aluminos_nvk_va *out), (o->borrowed,size,align,kind,fixed,out))
SERIAL(bind_va, (void *owner, uint64_t id, uint64_t offset, uint64_t size, uint64_t mem, uint64_t at), (o->borrowed,id,offset,size,mem,at))
SERIAL(free_va, (void *owner, uint64_t id), (o->borrowed,id))
SERIAL(allocate_vram, (void *owner, uint64_t size, uint64_t align, struct aluminos_nvk_memory *out), (o->borrowed,size,align,out))
SERIAL(sysmem_budget, (void *owner, uint64_t *total, uint64_t *free), (o->borrowed,total,free))
SERIAL(memory_budget, (void *owner, uint64_t *total, uint64_t *free), (o->borrowed,total,free))
SERIAL(scanout_info, (void *owner, struct aluminos_nvk_scanout_info *out), (o->borrowed,out))
SERIAL(acquire_scanout, (void *owner, struct aluminos_nvk_memory *out), (o->borrowed,out))
SERIAL(present_scanout, (void *owner, uint64_t id, uint64_t *stamp), (o->borrowed,id,stamp))
SERIAL(begin_scanout, (void *owner, uint64_t id), (o->borrowed,id))
SERIAL(poll_scanout, (void *owner, uint64_t id, uint64_t *stamp), (o->borrowed,id,stamp))
SERIAL(execute_begin, (void *owner, const struct aluminos_nvk_exec *exec, uint32_t count, uint64_t *serial), (o->borrowed,exec,count,serial))
SERIAL(execute_poll, (void *owner, uint64_t serial), (o->borrowed,serial))
SERIAL(output_count, (void *owner, uint32_t *out), (o->borrowed,out))
SERIAL(output_info, (void *owner, uint32_t index, struct aluminos_nvk_scanout_info *out), (o->borrowed,index,out))
SERIAL(acquire_output, (void *owner, uint32_t index, struct aluminos_nvk_memory *out), (o->borrowed,index,out))
SERIAL(video_class, (void *owner, uint32_t *out), (o->borrowed,out))
SERIAL(video_begin, (void *owner, const struct aluminos_nvk_exec *exec, uint32_t count, uint64_t *serial), (o->borrowed,exec,count,serial))
SERIAL(video_poll, (void *owner, uint64_t serial), (o->borrowed,serial))
#undef SERIAL
static const struct aluminos_nvk_memory_ops serialized = {
   .allocate=serial_allocate, .free=serial_free, .execute=serial_execute,
   .allocate_va=serial_allocate_va, .bind_va=serial_bind_va, .free_va=serial_free_va,
   .allocate_vram=serial_allocate_vram, .sysmem_budget=serial_sysmem_budget,
   .memory_budget=serial_memory_budget, .scanout_info=serial_scanout_info,
   .acquire_scanout=serial_acquire_scanout, .present_scanout=serial_present_scanout,
   .begin_scanout=serial_begin_scanout, .poll_scanout=serial_poll_scanout,
   .execute_begin=serial_execute_begin, .execute_poll=serial_execute_poll,
   .video_class=serial_video_class, .video_begin=serial_video_begin, .video_poll=serial_video_poll,
   .output_count=serial_output_count, .output_info=serial_output_info, .acquire_output=serial_acquire_output,
};

struct aluminos_nvk_owner *aluminos_nvk_owner_create(void *borrowed, const struct aluminos_nvk_memory_ops *ops)
{
   if (!borrowed || !ops) return NULL;
   struct aluminos_nvk_owner *owner = calloc(1, sizeof(*owner));
   if (!owner) return NULL;
   owner->borrowed = borrowed; owner->ops = *ops;
   if (mtx_init(&owner->mutex, mtx_plain) != thrd_success) { free(owner); return NULL; }
   return owner;
}
const struct aluminos_nvk_memory_ops *aluminos_nvk_owner_callbacks(void) { return &serialized; }
void aluminos_nvk_owner_destroy(struct aluminos_nvk_owner *owner)
{
   mtx_destroy(&owner->mutex); free(owner);
}

struct owner_worker { struct aluminos_nvk_owner *owner; unsigned index, completed; int *ready; };
static int exercise_owner(void *ptr)
{
   struct owner_worker *w = ptr;
   p_atomic_inc(w->ready);
   for (unsigned i = 0; i < 8; i++) {
      struct aluminos_nvk_memory memory = {0};
      if (serialized.allocate(w->owner, 65536, 4096, &memory) != VK_SUCCESS) return 1;
      bool ok = memory.cpu && memory.size == 65536;
      if (ok) {
         const unsigned char pattern = 0x40 + w->index * 8 + i;
         memset(memory.cpu, pattern, memory.size);
         *(uint32_t *)memory.cpu = 0x80000040; /* resident graphics NOP */
         struct aluminos_nvk_exec exec = {.address=memory.va,.bytes=4};
         ok = serialized.execute(w->owner, &exec, 1) == VK_SUCCESS;
         for (unsigned j = 4; j < memory.size && ok; j++)
            ok = ((volatile unsigned char *)memory.cpu)[j] == pattern;
         uint64_t total, available;
         ok &= serialized.memory_budget(w->owner, &total, &available) == VK_SUCCESS && available <= total;
      }
      if (serialized.free(w->owner, memory.id) != VK_SUCCESS) ok = false;
      if (!ok) return 1;
      w->completed++;
      thrd_yield();
   }
   return 0;
}

static bool qualify_async_execution(struct aluminos_nvk_owner *owner)
{
   struct aluminos_nvk_memory memory = {0};
   struct aluminos_nvk_va alias = {0};
   if (serialized.allocate(owner, 4096, 4096, &memory) != VK_SUCCESS) return false;
   bool ok = serialized.allocate_va(owner, 4096, 4096, 0, 0, &alias) == VK_SUCCESS;
   struct vk_sync *fence = calloc(1, aluminos_nvk_sync_type.size);
   if (!fence) ok = false;
   else if (vk_sync_init(NULL, fence, &aluminos_nvk_sync_type, 0, 0) != VK_SUCCESS) {free(fence); fence=NULL; ok=false;}
   uint64_t previous = 0;
   for (unsigned i = 0; i < 4 && ok; i++) {
      *(uint32_t *)memory.cpu = 0x80000040;
      struct aluminos_nvk_exec exec = {.address=memory.va,.bytes=4};
      uint64_t receipt = 0;
      ok = serialized.execute_begin(owner, &exec, 1, &receipt) == VK_SUCCESS && receipt > previous;
      if (!ok) break;
      // Even a physically fast completion must be observed before mutation.
      ok &= serialized.free(owner, memory.id) != VK_SUCCESS;
      ok &= serialized.bind_va(owner, alias.id, 0, 4096, memory.id, 0) != VK_SUCCESS;
      uint64_t denied = 0;
      ok &= serialized.execute_begin(owner, &exec, 1, &denied) != VK_SUCCESS;
      ok &= serialized.execute_poll(owner, receipt + 1) != VK_SUCCESS;
      VkResult result = aluminos_nvk_sync_defer(fence, 0, owner, serialized.execute_poll, receipt);
      ok &= result == VK_SUCCESS;
      if (result == VK_SUCCESS)
         result = vk_sync_wait(NULL, fence, 0, VK_SYNC_WAIT_COMPLETE, os_time_get_nano() + UINT64_C(2000000000));
      else do { result = serialized.execute_poll(owner, receipt); if (result == VK_NOT_READY) thrd_yield(); } while (result == VK_NOT_READY);
      ok &= result == VK_SUCCESS;
      ok &= vk_sync_reset(NULL, fence) == VK_SUCCESS;
      ok &= serialized.execute_poll(owner, receipt) == VK_SUCCESS;
      if (previous) ok &= serialized.execute_poll(owner, previous) == VK_SUCCESS;
      ok &= *(volatile uint32_t *)memory.cpu == 0x80000040;
      previous = receipt;
   }
   if (fence) {vk_sync_finish(NULL, fence); free(fence);}
   if (alias.id) ok &= serialized.free_va(owner, alias.id) == VK_SUCCESS;
   ok &= serialized.free(owner, memory.id) == VK_SUCCESS;
   if (ok) fprintf(stderr, "AluminOS: MESA execute=split submissions=4 pending-free=denied pending-bind=denied receipts=stable fence=deferred\n");
   return ok;
}

bool aluminos_nvk_owned_qualification(void *borrowed, const struct aluminos_nvk_memory_ops *ops,
                                      const struct aluminos_nvk_render_info *info)
{
   struct aluminos_nvk_owner *owner = aluminos_nvk_owner_create(borrowed, ops);
   if (!owner) return false;
   if (mtx_lock(&owner->mutex) != thrd_success) { aluminos_nvk_owner_destroy(owner); return false; }
   int ready = 0;
   thrd_t threads[3];
   struct owner_worker workers[3];
   unsigned started = 0;
   bool ok = true;
   for (; started < 3; started++) {
      workers[started] = (struct owner_worker) {.owner=owner,.index=started,.ready=&ready};
      if (thrd_create(&threads[started], exercise_owner, &workers[started]) != thrd_success) { ok=false; break; }
   }
   uint64_t deadline = os_time_get_nano() + UINT64_C(1000000000);
   while ((unsigned)p_atomic_read(&ready) < started && (uint64_t)os_time_get_nano() < deadline) thrd_yield();
   ok &= (unsigned)p_atomic_read(&ready) == started;
   ok &= mtx_unlock(&owner->mutex) == thrd_success;
   for (unsigned i = 0; i < started; i++) {
      int result = 1;
      // A failed join cannot prove that the worker stopped borrowing owner or
      // its stack descriptor. Never return and destroy those live resources.
      if (thrd_join(threads[i], &result) != thrd_success) abort();
      ok &= result == 0 && workers[i].completed == 8;
   }
   if (ok) fprintf(stderr, "AluminOS: MESA owner-concurrency workers=3 allocations=24 gpu-submissions=24 verified=1\n");
   if (ok) ok = qualify_async_execution(owner);
   if (ok) ok = aluminos_nvk_memory_qualification(owner, &serialized, info);
   if (ok) ok = aluminos_nvk_frontend_qualification(owner, &serialized, info);
   aluminos_nvk_owner_destroy(owner);
   return ok;
}
