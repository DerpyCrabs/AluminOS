/* SPDX-License-Identifier: MIT */
#include "nvk_native.h"
#include "nvk_native_sync.h"
#include "nvk_native_dispatch.h"
#include "c11/threads.h"
#include <stdio.h>
#include <string.h>
#include <stdlib.h>
#include "util/os_time.h"
#include "nv_device_info.h"
#include "nak.h"
#include "fixtures/compute_store.h"

/* All physical callbacks execute on the creating device home. Application
 * workers on other homes park; callers already on that home execute inline.
 * The shared gate serializes the borrowed Rust owner, including budget reads. */
struct aluminos_nvk_owner {
   struct aluminos_nvk_dispatch *dispatch;
   void *borrowed;
   struct aluminos_nvk_memory_ops ops;
};
#define DECLARE(type, name) type name;
#define COPY(type, name) request.name = name;
#define ARG(type, name) , request->name
#define SERIAL(name, params, fields) \
struct request_##name { fields(DECLARE) }; \
static int32_t invoke_##name(void *context, void *argument) { \
   struct aluminos_nvk_owner *o = context; \
   struct request_##name *request = argument; \
   return o->ops.name(o->borrowed fields(ARG)); \
} \
static VkResult serial_##name params { \
   struct aluminos_nvk_owner *o = owner; \
   if (!o->ops.name) return VK_ERROR_FEATURE_NOT_PRESENT; \
   struct request_##name request; fields(COPY) \
   return aluminos_nvk_dispatch_call_named(o->dispatch, #name, invoke_##name, &request); \
}
#define FIELDS_allocate(X) X(uint64_t, size) X(uint64_t, align) X(struct aluminos_nvk_memory *, out)
SERIAL(allocate, (void *owner, uint64_t size, uint64_t align, struct aluminos_nvk_memory *out), FIELDS_allocate)
#undef FIELDS_allocate
#define FIELDS_free(X) X(uint64_t, id)
SERIAL(free, (void *owner, uint64_t id), FIELDS_free)
#undef FIELDS_free
#define FIELDS_execute(X) X(const struct aluminos_nvk_exec *, exec) X(uint32_t, count)
SERIAL(execute, (void *owner, const struct aluminos_nvk_exec *exec, uint32_t count), FIELDS_execute)
#undef FIELDS_execute
#define FIELDS_allocate_va(X) X(uint64_t, size) X(uint64_t, align) X(uint8_t, kind) X(uint64_t, fixed) X(struct aluminos_nvk_va *, out)
SERIAL(allocate_va, (void *owner, uint64_t size, uint64_t align, uint8_t kind, uint64_t fixed, struct aluminos_nvk_va *out), FIELDS_allocate_va)
#undef FIELDS_allocate_va
#define FIELDS_bind_va(X) X(uint64_t, id) X(uint64_t, offset) X(uint64_t, size) X(uint64_t, mem) X(uint64_t, at)
SERIAL(bind_va, (void *owner, uint64_t id, uint64_t offset, uint64_t size, uint64_t mem, uint64_t at), FIELDS_bind_va)
#undef FIELDS_bind_va
#define FIELDS_free_va(X) X(uint64_t, id)
SERIAL(free_va, (void *owner, uint64_t id), FIELDS_free_va)
#undef FIELDS_free_va
#define FIELDS_allocate_vram(X) X(uint64_t, size) X(uint64_t, align) X(struct aluminos_nvk_memory *, out)
SERIAL(allocate_vram, (void *owner, uint64_t size, uint64_t align, struct aluminos_nvk_memory *out), FIELDS_allocate_vram)
#undef FIELDS_allocate_vram
#define FIELDS_allocate_cpu_vram(X) X(uint64_t, size) X(uint64_t, align) X(struct aluminos_nvk_memory *, out)
SERIAL(allocate_cpu_vram, (void *owner, uint64_t size, uint64_t align, struct aluminos_nvk_memory *out), FIELDS_allocate_cpu_vram)
#undef FIELDS_allocate_cpu_vram
#define FIELDS_allocate_tiled(X) X(uint64_t, size) X(uint64_t, align) X(uint8_t, kind) X(uint16_t, tile_mode) X(struct aluminos_nvk_memory *, out)
SERIAL(allocate_tiled, (void *owner, uint64_t size, uint64_t align, uint8_t kind, uint16_t tile_mode, struct aluminos_nvk_memory *out), FIELDS_allocate_tiled)
#undef FIELDS_allocate_tiled
#define FIELDS_sysmem_budget(X) X(uint64_t *, total) X(uint64_t *, free)
SERIAL(sysmem_budget, (void *owner, uint64_t *total, uint64_t *free), FIELDS_sysmem_budget)
#undef FIELDS_sysmem_budget
#define FIELDS_memory_budget(X) X(uint64_t *, total) X(uint64_t *, free)
SERIAL(memory_budget, (void *owner, uint64_t *total, uint64_t *free), FIELDS_memory_budget)
#undef FIELDS_memory_budget
#define FIELDS_scanout_info(X) X(struct aluminos_nvk_scanout_info *, out)
SERIAL(scanout_info, (void *owner, struct aluminos_nvk_scanout_info *out), FIELDS_scanout_info)
#undef FIELDS_scanout_info
#define FIELDS_acquire_scanout(X) X(struct aluminos_nvk_memory *, out)
SERIAL(acquire_scanout, (void *owner, struct aluminos_nvk_memory *out), FIELDS_acquire_scanout)
#undef FIELDS_acquire_scanout
#define FIELDS_present_scanout(X) X(uint64_t, id) X(uint64_t *, stamp)
SERIAL(present_scanout, (void *owner, uint64_t id, uint64_t *stamp), FIELDS_present_scanout)
#undef FIELDS_present_scanout
#define FIELDS_begin_scanout(X) X(uint64_t, id)
SERIAL(begin_scanout, (void *owner, uint64_t id), FIELDS_begin_scanout)
#undef FIELDS_begin_scanout
#define FIELDS_begin_scanout_mode(X) X(uint64_t, id) X(uint32_t, mode)
SERIAL(begin_scanout_mode, (void *owner, uint64_t id, uint32_t mode), FIELDS_begin_scanout_mode)
#undef FIELDS_begin_scanout_mode
#define FIELDS_poll_scanout(X) X(uint64_t, id) X(uint64_t *, stamp)
SERIAL(poll_scanout, (void *owner, uint64_t id, uint64_t *stamp), FIELDS_poll_scanout)
#undef FIELDS_poll_scanout
#define FIELDS_execute_begin(X) X(const struct aluminos_nvk_exec *, exec) X(uint32_t, count) X(uint64_t *, serial)
SERIAL(execute_begin, (void *owner, const struct aluminos_nvk_exec *exec, uint32_t count, uint64_t *serial), FIELDS_execute_begin)
#undef FIELDS_execute_begin
#define FIELDS_execute_poll(X) X(uint64_t, serial)
SERIAL(execute_poll, (void *owner, uint64_t serial), FIELDS_execute_poll)
#undef FIELDS_execute_poll
#define FIELDS_output_count(X) X(uint32_t *, out)
SERIAL(output_count, (void *owner, uint32_t *out), FIELDS_output_count)
#undef FIELDS_output_count
#define FIELDS_output_info(X) X(uint32_t, index) X(struct aluminos_nvk_scanout_info *, out)
SERIAL(output_info, (void *owner, uint32_t index, struct aluminos_nvk_scanout_info *out), FIELDS_output_info)
#undef FIELDS_output_info
#define FIELDS_acquire_output(X) X(uint32_t, index) X(struct aluminos_nvk_memory *, out)
SERIAL(acquire_output, (void *owner, uint32_t index, struct aluminos_nvk_memory *out), FIELDS_acquire_output)
#undef FIELDS_acquire_output
#define FIELDS_video_class(X) X(uint32_t *, out)
SERIAL(video_class, (void *owner, uint32_t *out), FIELDS_video_class)
#undef FIELDS_video_class
#define FIELDS_video_begin(X) X(const struct aluminos_nvk_exec *, exec) X(uint32_t, count) X(uint64_t *, serial)
SERIAL(video_begin, (void *owner, const struct aluminos_nvk_exec *exec, uint32_t count, uint64_t *serial), FIELDS_video_begin)
#undef FIELDS_video_begin
#define FIELDS_video_poll(X) X(uint64_t, serial)
SERIAL(video_poll, (void *owner, uint64_t serial), FIELDS_video_poll)
#undef FIELDS_video_poll
#define FIELDS_pool_open(X) X(uint32_t, output) X(uint64_t *, pool) X(uint32_t *, slots)
SERIAL(pool_open, (void *owner, uint32_t output, uint64_t * pool, uint32_t * slots), FIELDS_pool_open)
#undef FIELDS_pool_open
#define FIELDS_pool_import(X) X(uint64_t, pool) X(uint32_t, slot) X(struct aluminos_nvk_memory *, out)
SERIAL(pool_import, (void *owner, uint64_t pool, uint32_t slot, struct aluminos_nvk_memory * out), FIELDS_pool_import)
#undef FIELDS_pool_import
#define FIELDS_pool_acquire(X) X(uint64_t, pool) X(uint64_t *, lease) X(uint32_t *, slot)
SERIAL(pool_acquire, (void *owner, uint64_t pool, uint64_t * lease, uint32_t * slot), FIELDS_pool_acquire)
#undef FIELDS_pool_acquire
#define FIELDS_pool_begin(X) X(uint64_t, lease) X(uint32_t, mode)
SERIAL(pool_begin, (void *owner, uint64_t lease, uint32_t mode), FIELDS_pool_begin)
#undef FIELDS_pool_begin
#define FIELDS_pool_poll(X) X(uint64_t, lease) X(uint64_t *, stamp)
SERIAL(pool_poll, (void *owner, uint64_t lease, uint64_t * stamp), FIELDS_pool_poll)
#undef FIELDS_pool_poll
#define FIELDS_pool_cancel(X) X(uint64_t, lease)
SERIAL(pool_cancel, (void *owner, uint64_t lease), FIELDS_pool_cancel)
#undef FIELDS_pool_cancel
#define FIELDS_pool_close(X) X(uint64_t, pool)
SERIAL(pool_close, (void *owner, uint64_t pool), FIELDS_pool_close)
#undef FIELDS_pool_close
#define FIELDS_direct_register(X) X(uint32_t, output) X(uint64_t, memory) X(const struct aluminos_nvk_direct_info *, info) X(uint32_t *, context)
SERIAL(direct_register, (void *owner, uint32_t output, uint64_t memory, const struct aluminos_nvk_direct_info * info, uint32_t * context), FIELDS_direct_register)
#undef FIELDS_direct_register
#define FIELDS_direct_begin(X) X(uint32_t, output) X(uint32_t, context) X(uint32_t, mode)
SERIAL(direct_begin, (void *owner, uint32_t output, uint32_t context, uint32_t mode), FIELDS_direct_begin)
#undef FIELDS_direct_begin
#define FIELDS_direct_poll(X) X(uint32_t, output) X(uint64_t *, stamp)
SERIAL(direct_poll, (void *owner, uint32_t output, uint64_t * stamp), FIELDS_direct_poll)
#undef FIELDS_direct_poll
#define FIELDS_direct_unregister(X) X(uint32_t, context)
SERIAL(direct_unregister, (void *owner, uint32_t context), FIELDS_direct_unregister)
#undef FIELDS_direct_unregister
#define FIELDS_completion_event(X) X(uint32_t, kind) X(struct aluminos_nvk_event_handle *, out)
SERIAL(completion_event, (void *owner, uint32_t kind, struct aluminos_nvk_event_handle *out), FIELDS_completion_event)
#undef FIELDS_completion_event
#define FIELDS_service_irq(X) X(uint32_t *, flags)
SERIAL(service_irq, (void *owner, uint32_t *flags), FIELDS_service_irq)
#undef FIELDS_service_irq
#define FIELDS_execute_ready(X) X(uint64_t, serial)
SERIAL(execute_ready, (void *owner, uint64_t serial), FIELDS_execute_ready)
#undef FIELDS_execute_ready
#define FIELDS_execute_progress(X) X(uint64_t *, issued) X(uint64_t *, ready) X(uint64_t *, retired)
SERIAL(execute_progress, (void *owner, uint64_t *issued, uint64_t *ready, uint64_t *retired), FIELDS_execute_progress)
#undef FIELDS_execute_progress
#undef SERIAL
#undef DECLARE
#undef COPY
#undef ARG
static const struct aluminos_nvk_memory_ops serialized = {
   .completion_event=serial_completion_event,.service_irq=serial_service_irq,
   .execute_ready=serial_execute_ready,.execute_progress=serial_execute_progress,
   .direct_register=serial_direct_register,.direct_begin=serial_direct_begin,
   .direct_poll=serial_direct_poll,.direct_unregister=serial_direct_unregister,
   .pool_open=serial_pool_open,
   .pool_import=serial_pool_import,
   .pool_acquire=serial_pool_acquire,
   .pool_begin=serial_pool_begin,
   .pool_poll=serial_pool_poll,
   .pool_cancel=serial_pool_cancel,
   .pool_close=serial_pool_close,

   .allocate=serial_allocate, .free=serial_free, .execute=serial_execute,
   .allocate_va=serial_allocate_va, .bind_va=serial_bind_va, .free_va=serial_free_va,
   .allocate_vram=serial_allocate_vram, .allocate_cpu_vram=serial_allocate_cpu_vram,
   .allocate_tiled=serial_allocate_tiled, .sysmem_budget=serial_sysmem_budget,
   .memory_budget=serial_memory_budget, .scanout_info=serial_scanout_info,
   .acquire_scanout=serial_acquire_scanout, .present_scanout=serial_present_scanout,
   .begin_scanout=serial_begin_scanout, .begin_scanout_mode=serial_begin_scanout_mode, .poll_scanout=serial_poll_scanout,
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
   owner->dispatch = aluminos_nvk_dispatch_create(owner);
   if (!owner->dispatch) { free(owner); return NULL; }
   return owner;
}
const struct aluminos_nvk_memory_ops *aluminos_nvk_owner_callbacks(void) { return &serialized; }
void aluminos_nvk_owner_destroy(struct aluminos_nvk_owner *owner)
{
   aluminos_nvk_dispatch_destroy(owner->dispatch); free(owner);
}

struct owner_worker { struct aluminos_nvk_owner *owner; const struct aluminos_nvk_render_info *info; unsigned index, completed; int *ready, *go; };
static int exercise_owner(void *ptr)
{
   struct owner_worker *w = ptr;
   p_atomic_inc(w->ready);
   while (!p_atomic_read(w->go)) thrd_yield();
   /* Real NAK compilation on ordinary admitted workers, including scope reuse.
    * The fixture contains no shared memory or hardware submission; device
    * generation and warp limits come from the retained GPU's description. */
   struct nv_device_info device={.sm=w->info->sm,.max_warps_per_mp=w->info->max_warps_per_mp,
                                .cls_compute=w->info->identity.classes[4]};
   for(unsigned compile=0;compile<2;compile++) {
      struct nak_shader_bin *binary=aluminos_mesa_compile_noop(&device);
      if(!binary)return 1;
      bool valid=binary->code && binary->code_size && !(binary->code_size%16) && binary->info.sm==device.sm;
      nak_shader_bin_destroy(binary);
      if(!valid)return 1;
   }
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
      uint64_t first = receipt, second = 0;
      VkResult admission = serialized.execute_begin(owner, &exec, 1, &second);
      ok &= admission == VK_SUCCESS && second > first;
      if (admission == VK_SUCCESS) receipt = second;
      ok &= serialized.execute_poll(owner, receipt + 1) != VK_SUCCESS;
      VkResult result = aluminos_nvk_sync_defer(fence, 0, owner, serialized.execute_poll, receipt);
      ok &= result == VK_SUCCESS;
      if (result == VK_SUCCESS)
         result = vk_sync_wait(NULL, fence, 0, VK_SYNC_WAIT_COMPLETE, os_time_get_nano() + UINT64_C(2000000000));
      else do { result = serialized.execute_poll(owner, receipt); if (result == VK_NOT_READY) thrd_yield(); } while (result == VK_NOT_READY);
      ok &= result == VK_SUCCESS;
      ok &= vk_sync_reset(NULL, fence) == VK_SUCCESS;
      ok &= serialized.execute_poll(owner, receipt) == VK_SUCCESS;
      ok &= serialized.execute_poll(owner, first) == VK_SUCCESS;
      if (previous) ok &= serialized.execute_poll(owner, previous) == VK_SUCCESS;
      ok &= *(volatile uint32_t *)memory.cpu == 0x80000040;
      previous = receipt;
   }
   if (fence) {vk_sync_finish(NULL, fence); free(fence);}
   if (alias.id) ok &= serialized.free_va(owner, alias.id) == VK_SUCCESS;
   ok &= serialized.free(owner, memory.id) == VK_SUCCESS;
   if (ok) fprintf(stderr, "AluminOS: MESA execute=queued submissions=8 pending-free=denied pending-bind=denied receipts=stable fence=deferred\n");
   return ok;
}

bool aluminos_nvk_owned_qualification(void *borrowed, const struct aluminos_nvk_memory_ops *ops,
                                      const struct aluminos_nvk_render_info *info)
{
   if (ops->allocate_tiled && !serialized.allocate_tiled) return false;
   struct aluminos_nvk_owner *owner = aluminos_nvk_owner_create(borrowed, ops);
   if (!owner) return false;
   int ready = 0, go = 0;
   thrd_t threads[3];
   struct owner_worker workers[3];
   unsigned started = 0;
   bool ok = true;
   for (; started < 3; started++) {
      workers[started] = (struct owner_worker) {.owner=owner,.info=info,.index=started,.ready=&ready,.go=&go};
      if (thrd_create(&threads[started], exercise_owner, &workers[started]) != thrd_success) { ok=false; break; }
   }
   uint64_t deadline = os_time_get_nano() + UINT64_C(1000000000);
   while ((unsigned)p_atomic_read(&ready) < started && (uint64_t)os_time_get_nano() < deadline) thrd_yield();
   ok &= (unsigned)p_atomic_read(&ready) == started;
   p_atomic_set(&go, 1);
   for (unsigned i = 0; i < started; i++) {
      int result = 1;
      // A failed join cannot prove that the worker stopped borrowing owner or
      // its stack descriptor. Never return and destroy those live resources.
      if (thrd_join(threads[i], &result) != thrd_success) abort();
      ok &= result == 0 && workers[i].completed == 8;
   }
   if (ok) fprintf(stderr, "AluminOS: MESA owner-concurrency workers=3 allocations=24 gpu-submissions=24 verified=1\n");
   if (ok) fprintf(stderr, "AluminOS: MESA compiler-workers=3 compilations=6 stack-admission=automatic verified=1\n");
   if (ok) ok = qualify_async_execution(owner);
   if (ok) ok = aluminos_nvk_memory_qualification(owner, &serialized, info);
   if (ok) ok = aluminos_nvk_frontend_qualification(owner, &serialized, info);
   aluminos_nvk_owner_destroy(owner);
   return ok;
}
