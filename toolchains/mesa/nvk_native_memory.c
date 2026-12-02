/* SPDX-License-Identifier: MIT */
#include "nvk_native_memory.h"
#include "nvk_native_sync.h"
#include "nvk_native_cache.h"
#include "nvkmd/nvkmd.h"
#include "util/os_time.h"
#include "vk_object.h"
#include "vk_device.h"
#include <stdlib.h>
#include <stdio.h>
#include <stdatomic.h>

struct native_physical {
   struct nvkmd_pdev base;
   struct aluminos_nvk_compression compression;
   void *owner;
   struct aluminos_nvk_memory_ops callbacks;
   atomic_bool active, lost;
};
#define NATIVE_PENDING_CAPACITY 32
#define NATIVE_GARBAGE_COUNT 256
#define NATIVE_GARBAGE_BYTES (UINT64_C(64) * 1024 * 1024)
struct native_pending {
   uint64_t serial, cookie;
   bool video;
   struct nvkmd_mem **refs;
   size_t count;
};
/* Fixed global budget: four fully mapped 4 MiB backings, page-granular children.
 * Occupancy includes garbage until authoritative VM-idle retirement. */
#define NATIVE_SLAB_PAGES 1024
#define NATIVE_SLAB_COUNT 4
struct native_slab {
   struct aluminos_nvk_memory allocation;
   unsigned flags, request;
   bool used[NATIVE_SLAB_PAGES];
};
struct native_device {
   struct nvkmd_dev base;
   struct aluminos_nvk_event_handle event,irq_event;
   bool owns_physical;
   thrd_t irq_worker;
   atomic_bool irq_stop;
   bool irq_started;
   uint64_t irq_calls,irq_drains;
   atomic_uint_fast64_t notification_waits,notification_watchdogs;
   void *owner;
   struct aluminos_nvk_memory_ops callbacks;
   atomic_bool lost;
   atomic_uint contexts;
   mtx_t address_mutex, queue_mutex;
   bool asynchronous;
   uint64_t completed_serial, ready_serial, last_serial;
   uint64_t gr_issued, gr_ready, gr_retired;
   struct native_pending pending[NATIVE_PENDING_CAPACITY];
   unsigned pending_head, pending_length;
   struct list_head views;
   struct native_slab slabs[NATIVE_SLAB_COUNT];
   struct native_memory *garbage;
   size_t garbage_count;
   uint64_t garbage_bytes;
};
struct native_context {struct nvkmd_ctx base; uint64_t last_serial; bool video;};
struct native_memory {
   struct nvkmd_mem base;
   struct nvkmd_va address;
   struct aluminos_nvk_memory allocation;
   struct native_slab *slab;
   struct nvkmd_mem *source;
   uint64_t slab_offset;
   bool scanout, tiled;
   struct native_memory *garbage_next;
};
struct native_binding {
   uint64_t offset, size, memory_offset;
   struct nvkmd_mem *mem;
};
struct native_va {
   struct nvkmd_va base;
   struct list_head link;
   uint64_t id;
   struct native_binding *bindings;
   size_t count;
};
/* nvkmd exposes pointers to base; every native downcast depends on offset 0. */
_Static_assert(offsetof(struct native_physical,base)==0,"physical base must be first");
_Static_assert(offsetof(struct native_device,base)==0,"device base must be first");
_Static_assert(offsetof(struct native_context,base)==0,"context base must be first");
_Static_assert(offsetof(struct native_memory,base)==0,"memory base must be first");
_Static_assert(offsetof(struct native_va,base)==0,"address base must be first");
static const struct nvkmd_va_ops address_ops;
static struct native_device *device(struct nvkmd_dev *d) { return (struct native_device *)d; }
VkResult aluminos_nvk_video_class(struct nvkmd_dev *dev, uint32_t *out)
{
   struct native_device *d = device(dev);
   if (d->lost) return VK_ERROR_DEVICE_LOST;
   if (!out || !dev->pdev->dev_info.has_video || !d->callbacks.video_class) return VK_ERROR_FEATURE_NOT_PRESENT;
   return d->callbacks.video_class(d->owner, out);
}
static struct native_memory *memory(struct nvkmd_mem *m) { return (struct native_memory *)m; }
/* Lock order: address metadata -> generic memory registry -> owner callbacks.
 * The generic registry releases its mutex before final memory destruction.
 * Sync waits/signals never hold address_mutex, so a waiting queue cannot block
 * the producer of its dependency. Device destruction requires joined users. */
static void lock_views(struct native_device *d) { if (mtx_lock(&d->address_mutex) != thrd_success) abort(); }
static void unlock_views(struct native_device *d) { if (mtx_unlock(&d->address_mutex) != thrd_success) abort(); }
struct retired_refs {struct nvkmd_mem **items; size_t count;};
static void release_refs(struct native_device *d,struct retired_refs refs)
{
   // Any observer may retire hardware work before its IRQ is delivered.
   // Publish freed capacity outside queue_mutex before destructors can reenter.
   if (refs.items && d->event.ops) d->event.ops->notify(d->event.owner);
   for (size_t i = 0; i < refs.count; i++) nvkmd_mem_unref(refs.items[i]);
   free(refs.items);
}
static void lock_queue(struct native_device *d) {if (mtx_lock(&d->queue_mutex) != thrd_success) abort();}
static void unlock_queue(struct native_device *d) {if (mtx_unlock(&d->queue_mutex) != thrd_success) abort();}
/* Final unref revokes client identity, but the owner keeps VA/backing until
 * this serialized VM-idle boundary. The intrusive list needs no allocation.
 * Lost devices quarantine physical storage in the Rust owner; only dead host
 * wrappers may be released here. Never publish free capacity on a failed free. */
static VkResult reclaim_locked(struct native_device *d)
{
   assert(!d->pending_length);
   while (d->garbage) {
      struct native_memory *m=d->garbage;
      if (m->slab && !d->lost) {
         unsigned first=m->slab_offset/4096, pages=m->allocation.size/4096;
         assert(first<=NATIVE_SLAB_PAGES && pages<=NATIVE_SLAB_PAGES-first);
         for (unsigned i=0;i<pages;i++) {
            assert(m->slab->used[first+i]);
            m->slab->used[first+i]=false;
         }
      }
      if (!m->slab && !d->lost && d->callbacks.free(d->owner,m->allocation.id)!=VK_SUCCESS)
         d->lost=true;
      d->garbage=m->garbage_next;
      assert(d->garbage_count && d->garbage_bytes>=m->allocation.size);
      d->garbage_count--; d->garbage_bytes-=m->allocation.size;
      simple_mtx_destroy(&m->base.map_mutex);
      free(m);
   }
   return d->lost ? VK_ERROR_DEVICE_LOST : VK_SUCCESS;
}
static void release_slabs_locked(struct native_device *d)
{
   assert(!d->pending_length && !d->garbage);
   for (unsigned i=0;i<NATIVE_SLAB_COUNT;i++) {
      struct native_slab *s=&d->slabs[i];
      if (s->allocation.id && !d->lost) {
         for (unsigned p=0;p<NATIVE_SLAB_PAGES;p++) assert(!s->used[p]);
         if (d->callbacks.free(d->owner,s->allocation.id)!=VK_SUCCESS) d->lost=true;
      }
      s->allocation.id=0; /* A lost Rust owner retains quarantined backing. */
   }
}
static bool reclaim_pressure(struct native_device *d)
{
   return d->garbage_count>=NATIVE_GARBAGE_COUNT || d->garbage_bytes>=NATIVE_GARBAGE_BYTES;
}
/* queue_mutex covers engine selection, observation and cookie-to-Mesa mapping.
 * Cache one authoritative observation across retirement of its entire prefix. */
static VkResult refresh_gr_locked(struct native_device *d)
{
   uint64_t issued=0,ready=0,retired=0;
   VkResult result=d->callbacks.execute_progress(d->owner,&issued,&ready,&retired);
   if (result!=VK_SUCCESS || retired>ready || ready>issued ||
       issued<d->gr_issued || ready<d->gr_ready || retired<d->gr_retired) {
      d->lost=true;return VK_ERROR_DEVICE_LOST;
   }
   for (unsigned i=0;i<d->pending_length;i++) {
      struct native_pending *p=&d->pending[(d->pending_head+i)%NATIVE_PENDING_CAPACITY];
      if (p->video || !p->cookie || p->cookie>issued) {
         d->lost=true;return VK_ERROR_DEVICE_LOST;
      }
   }
   d->gr_issued=issued;d->gr_ready=ready;d->gr_retired=retired;
   for (unsigned i=0;i<d->pending_length;i++) {
      struct native_pending *p=&d->pending[(d->pending_head+i)%NATIVE_PENDING_CAPACITY];
      if (p->cookie<=ready && d->ready_serial<p->serial) d->ready_serial=p->serial;
   }
   return VK_SUCCESS;
}
/* Retire exactly the oldest receipt. Ordered completion never lets a newer
 * fence release an older command's references prematurely. On device loss the
 * owner quarantines backing; release every retained host reference once. */
static VkResult poll_queue_locked(struct native_device *d, struct retired_refs *retired,bool refresh)
{
   if (!d->pending_length) return d->lost ? VK_ERROR_DEVICE_LOST : VK_SUCCESS;
   struct native_pending *p=&d->pending[d->pending_head];
   if (!d->lost && !p->video && refresh && p->cookie>d->gr_retired)
      refresh_gr_locked(d);
   VkResult result=d->lost ? VK_ERROR_DEVICE_LOST : p->video ?
      d->callbacks.video_poll(d->owner,p->cookie) :
      p->cookie<=d->gr_retired ? VK_SUCCESS : VK_NOT_READY;
   if (result==VK_NOT_READY) return result;
   if (result==VK_SUCCESS) {
      d->completed_serial=p->serial;
      if (d->ready_serial<p->serial) d->ready_serial=p->serial;
   }
   else {d->lost=true;result=VK_ERROR_DEVICE_LOST;}
   *retired=(struct retired_refs){p->refs,p->count};
   *p=(struct native_pending){0};
   d->pending_head=(d->pending_head+1)%NATIVE_PENDING_CAPACITY;
   d->pending_length--;
   return result;
}
/* Device lifetime pins this immutable event lease across queue waits. Capture
 * before the authoritative receipt poll; wait rechecks the epoch before
 * parking. No queue mutex or retired references survive the wait.
 * The timeout is a device-loss watchdog, not normal completion polling.
 * GR and NVDEC both publish ordered host non-stall notifications. */
VkResult aluminos_nvk_completion_acquire(struct nvkmd_dev *dev,struct aluminos_nvk_event_handle *out)
{
   if (!out) return VK_ERROR_INITIALIZATION_FAILED;
   *out=(struct aluminos_nvk_event_handle){0};
   struct native_device *d=device(dev);
   if (d->lost) return VK_ERROR_DEVICE_LOST;
   if (!d->event.ops || !d->event.owner) return VK_ERROR_FEATURE_NOT_PRESENT;
   d->event.ops->retain(d->event.owner);*out=d->event;
   return VK_SUCCESS;
}
static uint64_t queue_epoch(struct native_device *d)
{ return d->event.ops ? d->event.ops->snapshot(d->event.owner) : 0; }
static void wait_queue_progress(struct native_device *d,uint64_t epoch,bool notified)
{
   if (notified) {
      uint64_t now=os_time_get_nano();
      uint64_t deadline=now>UINT64_MAX-UINT64_C(100000000) ? UINT64_MAX : now+UINT64_C(100000000);
      atomic_fetch_add(&d->notification_waits,1);
      d->event.ops->wait(d->event.owner,epoch,deadline);
      if(d->event.ops->snapshot(d->event.owner)==epoch && (uint64_t)os_time_get_nano()>=deadline)
         atomic_fetch_add(&d->notification_watchdogs,1);
   } else thrd_yield();
}
/* Success returns holding queue_mutex. Reference destructors run outside it;
 * their final unref transfers backing into the retirement list. */
static VkResult enter_idle(struct native_device *d)
{
   for (;;) {
      uint64_t epoch=queue_epoch(d);
      lock_queue(d);
      bool notified=d->event.ops && d->pending_length;
      uint64_t old_ready=d->ready_serial;
      struct retired_refs retired={0};
      VkResult result=poll_queue_locked(d,&retired,true);
      bool empty=!d->pending_length;
      if (empty && !retired.items) {
         VkResult reclaimed=reclaim_locked(d);
         if (result==VK_SUCCESS && reclaimed==VK_SUCCESS) return VK_SUCCESS;
         unlock_queue(d);return VK_ERROR_DEVICE_LOST;
      }
      bool ready_advanced=d->ready_serial!=old_ready;
      unlock_queue(d);
      if (ready_advanced && d->event.ops) d->event.ops->notify(d->event.owner);
      release_refs(d,retired);
      /* On loss, drain remaining host refs and quarantined wrappers as well. */
      if (result==VK_NOT_READY) wait_queue_progress(d,epoch,notified);
   }
}
/* GR executions may queue while capacity remains. NVDEC stays single-flight;
 * both engine transitions drain the old engine until GPU dependencies exist. */
static VkResult enter_execution(struct native_device *d,bool video)
{
   for (;;) {
      uint64_t epoch=queue_epoch(d);
      lock_queue(d);
      if (!d->pending_length) reclaim_locked(d);
      if (!d->lost && !reclaim_pressure(d) && d->pending_length<NATIVE_PENDING_CAPACITY &&
          (!d->pending_length || (!video && !d->pending[d->pending_head].video)))
         return VK_SUCCESS;
      bool notified=d->event.ops && d->pending_length;
      uint64_t old_ready=d->ready_serial;
      struct retired_refs retired={0};
      VkResult result=poll_queue_locked(d,&retired,true);
      bool empty=!d->pending_length;
      bool ready_advanced=d->ready_serial!=old_ready;
      unlock_queue(d);
      if (ready_advanced && d->event.ops) d->event.ops->notify(d->event.owner);
      release_refs(d,retired);
      if (result!=VK_SUCCESS && result!=VK_NOT_READY && empty) return result;
      if (result==VK_NOT_READY) wait_queue_progress(d,epoch,notified);
   }
}
static VkResult poll_submission(void *owner,uint64_t serial)
{
   struct native_device *d=owner;
   bool observed=false;
   for (;;) {
      struct retired_refs retired={0};
      lock_queue(d);
      uint64_t old_ready=d->ready_serial;
      VkResult result;
      if (!d->lost && (!serial || serial>d->last_serial)) result=VK_ERROR_UNKNOWN;
      else {
         /* Always service full retirement, including already-signaled fences.
          * Engine readiness cannot release a slot or its command references. */
         if (!observed && !d->lost && d->pending_length &&
             !d->pending[d->pending_head].video)
            refresh_gr_locked(d);
         observed=true;
         result=poll_queue_locked(d,&retired,false);
         if (result==VK_SUCCESS && retired.items) result=VK_INCOMPLETE;
         else if (!d->lost) {
            result=VK_SUCCESS;
            if (d->ready_serial<serial) result=VK_NOT_READY;
         }
      }
      bool lost_pending=d->lost && d->pending_length;
      bool ready_advanced=d->ready_serial!=old_ready;
      unlock_queue(d);
      if (ready_advanced && d->event.ops) d->event.ops->notify(d->event.owner);
      release_refs(d,retired);
      if (result==VK_INCOMPLETE || lost_pending) continue;
      return result;
   }
}
VkResult aluminos_nvk_enable_async(struct nvkmd_dev *dev)
{
   struct native_device *d = device(dev);
   if (!d->callbacks.execute_begin || !d->callbacks.execute_poll || !d->callbacks.execute_ready || !d->callbacks.execute_progress) return VK_ERROR_FEATURE_NOT_PRESENT;
   VkResult result = enter_idle(d);
   if (result != VK_SUCCESS) return result;
   d->asynchronous = true;
   unlock_queue(d);
   return VK_SUCCESS;
}
VkResult aluminos_nvk_pending_submission(struct nvkmd_dev *dev, uint64_t *serial, uint64_t *references)
{
   struct native_device *d = device(dev);
   lock_queue(d);
   *serial=d->pending_length ? d->pending[(d->pending_head+d->pending_length-1)%NATIVE_PENDING_CAPACITY].serial : 0;
   *references=0;
   for (unsigned i=0;i<d->pending_length;i++)
      *references+=d->pending[(d->pending_head+i)%NATIVE_PENDING_CAPACITY].count;
   VkResult result = d->lost ? VK_ERROR_DEVICE_LOST : VK_SUCCESS;
   unlock_queue(d);
   return result;
}
static void free_memory(struct nvkmd_mem *m)
{
   struct native_device *d = device(m->dev);
   if (memory(m)->source) {
      nvkmd_mem_unref(memory(m)->source);
      simple_mtx_destroy(&m->map_mutex);
      free(memory(m));
      return;
   }
   if (!d->irq_started && !memory(m)->slab) {
      /* Synchronous component users have no independently retained worker. */
      if (enter_idle(d)==VK_SUCCESS) {
         if (d->callbacks.free(d->owner,memory(m)->allocation.id)!=VK_SUCCESS) d->lost=true;
         unlock_queue(d);
      }
      simple_mtx_destroy(&m->map_mutex);free(memory(m));return;
   }
   lock_queue(d);
   struct native_memory *dead=memory(m);
   assert(UINT64_MAX-d->garbage_bytes>=dead->allocation.size);
   dead->garbage_next=d->garbage;d->garbage=dead;
   d->garbage_count++;d->garbage_bytes+=dead->allocation.size;
   unlock_queue(d);
   /* Retained worker is also woken when there will be no further submission.
    * Submission pressure closes admission; allocations already enter_idle.
    * Concurrent final-unrefs consume only already-admitted backing/objects. */
   if (d->irq_event.ops) d->irq_event.ops->notify(d->irq_event.owner);
}
static VkResult map_memory(struct nvkmd_mem *m, struct vk_object_base *log,
                          enum nvkmd_mem_map_flags flags, void *fixed, void **out)
{
   if (device(m->dev)->lost) return VK_ERROR_DEVICE_LOST;
   if (memory(m)->tiled || !(m->flags & NVKMD_MEM_CAN_MAP) || fixed || (flags & NVKMD_MEM_MAP_FIXED))
      return VK_ERROR_MEMORY_MAP_FAILED;
   *out = memory(m)->allocation.cpu;
   return VK_SUCCESS;
}
static void unmap_memory(struct nvkmd_mem *m, enum nvkmd_mem_map_flags flags, void *map)
{
   /* The native allocation retains its CPU mapping. nvkmd owns map refcounts. */
   assert(map == memory(m)->allocation.cpu);
}
static VkResult overmap_memory(struct nvkmd_mem *m, struct vk_object_base *log,
                              enum nvkmd_mem_map_flags flags, void *map)
{ return VK_ERROR_FEATURE_NOT_PRESENT; }
static VkResult export_memory(struct nvkmd_mem *m, struct vk_object_base *log, int *fd)
{ return VK_ERROR_FEATURE_NOT_PRESENT; }
static uint32_t log_handle(struct nvkmd_mem *m) { return (uint32_t)memory(m)->allocation.id; }
/* WC MMIO needs a drain on its writer CPU, never a cache-line flush. */
static void sync_to_gpu(struct nvkmd_mem *m, uint64_t offset_B, uint64_t range_B)
{
   aluminos_nvk_wc_store_fence();
}
static void sync_from_gpu(struct nvkmd_mem *m, uint64_t offset_B, uint64_t range_B)
{
   aluminos_nvk_wc_load_fence();
}
static const struct nvkmd_mem_ops memory_ops = {
   .free = free_memory, .map = map_memory, .unmap = unmap_memory,
   .overmap = overmap_memory, .sync_to_gpu = sync_to_gpu,
   .sync_from_gpu = sync_from_gpu, .export_dma_buf = export_memory,
   .log_handle = log_handle,
};
static VkResult allocate_memory_idle(struct nvkmd_dev *dev, struct vk_object_base *log,
                               uint64_t size, uint64_t alignment, enum nvkmd_mem_flags flags,
                               struct nvkmd_mem **out)
{
   struct native_device *d = device(dev);
   *out = NULL;
   if (d->lost) return VK_ERROR_DEVICE_LOST;
   if (flags & ~(NVKMD_MEM_LOCAL | NVKMD_MEM_GART | NVKMD_MEM_VRAM | NVKMD_MEM_CAN_MAP | NVKMD_MEM_COHERENT))
      return VK_ERROR_FEATURE_NOT_PRESENT;
   if ((flags & NVKMD_MEM_VRAM) && (flags & (NVKMD_MEM_GART | NVKMD_MEM_CAN_MAP | NVKMD_MEM_COHERENT)))
      return VK_ERROR_FEATURE_NOT_PRESENT;
   bool cpu_vram = (flags & NVKMD_MEM_CAN_MAP) && !(flags & (NVKMD_MEM_GART | NVKMD_MEM_COHERENT)) &&
                   (flags & NVKMD_MEM_LOCAL);
   bool vram = !cpu_vram && ((flags & NVKMD_MEM_VRAM) ||
               ((flags & NVKMD_MEM_LOCAL) && !(flags & (NVKMD_MEM_GART | NVKMD_MEM_CAN_MAP | NVKMD_MEM_COHERENT))));
   if (!size || size > UINT64_MAX - 4095 || (alignment && (alignment & (alignment - 1))))
      return VK_ERROR_OUT_OF_DEVICE_MEMORY;
   size = (size + 4095) & ~UINT64_C(4095);
   if (alignment < 4096) alignment = 4096;
   struct native_memory *m = calloc(1, sizeof(*m));
   if (!m) return VK_ERROR_OUT_OF_HOST_MEMORY;
   bool use_cpu_vram = cpu_vram && d->callbacks.allocate_cpu_vram;
   VkResult result = (use_cpu_vram ? d->callbacks.allocate_cpu_vram :
                      vram ? d->callbacks.allocate_vram : d->callbacks.allocate)(d->owner, size, alignment, &m->allocation);
   /* LOCAL is a preference; a lost device is terminal. */
   if (use_cpu_vram &&
       (result == VK_ERROR_FEATURE_NOT_PRESENT || result == VK_ERROR_OUT_OF_DEVICE_MEMORY)) {
      use_cpu_vram = false;
      result = d->callbacks.allocate(d->owner, size, alignment, &m->allocation);
   }
   if (result != VK_SUCCESS) { if (result == VK_ERROR_DEVICE_LOST) d->lost = true; free(m); return result; }
   if (!m->allocation.id || (vram ? m->allocation.cpu != NULL : m->allocation.cpu == NULL) ||
       m->allocation.size != size || !m->allocation.va || m->allocation.va % alignment ||
       m->allocation.va < dev->va_start || m->allocation.va >= dev->va_end ||
       size > dev->va_end - m->allocation.va) {
      if (m->allocation.id) d->callbacks.free(d->owner, m->allocation.id);
      free(m); d->lost = true; return VK_ERROR_DEVICE_LOST;
   }
   nvkmd_mem_init(dev, &m->base, &memory_ops,
                 vram ? NVKMD_MEM_VRAM : use_cpu_vram ? NVKMD_MEM_VRAM | NVKMD_MEM_CAN_MAP :
                 (flags & NVKMD_MEM_CAN_MAP) | NVKMD_MEM_GART | NVKMD_MEM_COHERENT, size, 4096);
   /* Implicit address belongs to this allocation; only free_memory releases it. */
   m->address = (struct nvkmd_va) { .dev = dev, .addr = m->allocation.va, .size_B = size,
                                  .flags = (vram || use_cpu_vram) ? 0 : NVKMD_VA_GART };
   m->base.va = &m->address;
   *out = &m->base;
   return VK_SUCCESS;
}
/* Dedicated image allocation: the owner creates the typed implicit VA.
 * No ordinary allocation or later kind relabel is permitted. */
static VkResult allocate_tiled_memory(struct nvkmd_dev *dev, struct vk_object_base *log,
   uint64_t size, uint64_t alignment, uint8_t kind, uint16_t tile_mode,
   enum nvkmd_mem_flags flags, struct nvkmd_mem **out)
{
   struct native_device *d = device(dev);
   *out = NULL;
   if (!d->callbacks.allocate_tiled || !(flags & NVKMD_MEM_VRAM) ||
       (flags & ~(NVKMD_MEM_VRAM | NVKMD_MEM_LOCAL)) ||
       !(kind == 8 || (kind >= 10 && kind <= 14)) ||
       (tile_mode & ~0x770u) || ((tile_mode >> 4)&7) > 5 || (tile_mode >> 8) > 5)
      return VK_ERROR_FEATURE_NOT_PRESENT;
   if (!size || size > UINT64_MAX - 65535 ||
       (alignment && (alignment & (alignment - 1))))
      return VK_ERROR_OUT_OF_DEVICE_MEMORY;
   uint64_t physical = (size + 65535) & ~UINT64_C(65535);
   if (alignment < 65536) alignment = 65536;
   struct native_memory *m = calloc(1, sizeof(*m));
   if (!m) return VK_ERROR_OUT_OF_HOST_MEMORY;
   VkResult result = enter_idle(d);
   if (result != VK_SUCCESS) { free(m); return result; }
   result = d->callbacks.allocate_tiled(d->owner, physical, alignment, kind, tile_mode, &m->allocation);
   if (result != VK_SUCCESS) {
      if (result == VK_ERROR_DEVICE_LOST) d->lost = true;
      unlock_queue(d); free(m); return result;
   }
   if (!m->allocation.id || !m->allocation.va || m->allocation.cpu ||
       m->allocation.size != physical || m->allocation.va % alignment ||
       m->allocation.va < dev->va_start || m->allocation.va > dev->va_end ||
       physical > dev->va_end - m->allocation.va) {
      /* Native owner quarantines on failed cleanup; never publish malformed VA. */
      if (m->allocation.id) d->callbacks.free(d->owner, m->allocation.id);
      d->lost = true; unlock_queue(d); free(m); return VK_ERROR_DEVICE_LOST;
   }
   nvkmd_mem_init(dev, &m->base, &memory_ops, NVKMD_MEM_VRAM, size, 65536);
   m->tiled = true;
   m->address = (struct nvkmd_va){ .dev=dev, .pte_kind=kind,
      .addr=m->allocation.va, .size_B=size };
   m->base.va = &m->address;
   *out = &m->base;
   unlock_queue(d);
   return VK_SUCCESS;
}
/* queue_mutex only: a hit neither observes hardware nor invokes the owner. */
static VkResult slab_child(struct native_device *d, uint64_t size,
   uint64_t alignment, enum nvkmd_mem_flags flags, struct nvkmd_mem **out)
{
   if (d->lost) return VK_ERROR_DEVICE_LOST;
   for (unsigned n=0;n<NATIVE_SLAB_COUNT;n++) {
      struct native_slab *s=&d->slabs[n];
      if (!s->allocation.id || s->request!=flags) continue;
      for (unsigned first=0;first+size/4096<=NATIVE_SLAB_PAGES;first++) {
         if ((s->allocation.va+first*4096ull)%alignment) continue;
         unsigned pages=size/4096, i=0;
         while (i<pages && !s->used[first+i]) i++;
         if (i!=pages) {first+=i;continue;}
         struct native_memory *m=calloc(1,sizeof(*m));
         if (!m) return VK_ERROR_OUT_OF_HOST_MEMORY;
         m->slab=s;m->slab_offset=first*4096ull;
         m->allocation=s->allocation;
         m->allocation.va+=m->slab_offset;m->allocation.size=size;
         if (m->allocation.cpu)
            m->allocation.cpu=(char *)m->allocation.cpu+m->slab_offset;
         nvkmd_mem_init(&d->base,&m->base,&memory_ops,s->flags,size,4096);
         m->address=(struct nvkmd_va){.dev=&d->base,.addr=m->allocation.va,
            .size_B=size,.flags=(s->flags&NVKMD_MEM_GART) ? NVKMD_VA_GART : 0};
         m->base.va=&m->address;
         for (i=0;i<pages;i++) s->used[first+i]=true;
         *out=&m->base;return VK_SUCCESS;
      }
   }
   return VK_NOT_READY;
}
static VkResult allocate_memory(struct nvkmd_dev *dev, struct vk_object_base *log,
   uint64_t size, uint64_t alignment, enum nvkmd_mem_flags flags, struct nvkmd_mem **out)
{
   struct native_device *d=device(dev);
   *out=NULL;
   if (!size || size>UINT64_MAX-4095 || (alignment && (alignment&(alignment-1))))
      return VK_ERROR_OUT_OF_DEVICE_MEMORY;
   /* CPU-addressable storage cannot be registered as a direct display surface.
    * Keep unmapped image/device-local allocations individually owned. */
   bool eligible=(flags&(NVKMD_MEM_CAN_MAP|NVKMD_MEM_GART|NVKMD_MEM_COHERENT)) && size<=NATIVE_SLAB_PAGES*4096ull &&
      (!alignment || !(alignment&(alignment-1))) &&
      alignment<=NATIVE_SLAB_PAGES*4096ull &&
      !(flags&~(NVKMD_MEM_LOCAL|NVKMD_MEM_GART|NVKMD_MEM_VRAM|NVKMD_MEM_CAN_MAP|NVKMD_MEM_COHERENT)) &&
      !((flags&NVKMD_MEM_VRAM) && (flags&(NVKMD_MEM_GART|NVKMD_MEM_CAN_MAP|NVKMD_MEM_COHERENT)));
   uint64_t rounded=(size+4095)&~UINT64_C(4095);
   if (alignment<4096) alignment=4096;
   if (eligible) {
      lock_queue(d);
      VkResult hit=slab_child(d,rounded,alignment,flags,out);
      unlock_queue(d);
      if (hit!=VK_NOT_READY) return hit;
   }
   VkResult result=enter_idle(d);
   if (result!=VK_SUCCESS) return result;
   if (eligible) {
      result=slab_child(d,rounded,alignment,flags,out);
      if (result!=VK_NOT_READY) {unlock_queue(d);return result;}
      for (unsigned i=0;i<NATIVE_SLAB_COUNT;i++) {
         struct native_slab *s=&d->slabs[i];
         if (s->allocation.id) continue;
         struct nvkmd_mem *backing=NULL;
         result=allocate_memory_idle(dev,log,NATIVE_SLAB_PAGES*4096ull,alignment,flags,&backing);
         if (result==VK_SUCCESS) {
            struct native_memory *m=memory(backing);
            s->allocation=m->allocation;s->flags=m->base.flags;s->request=flags;
            /* This helper has not entered the generic registry. */
            simple_mtx_destroy(&m->base.map_mutex);free(m);
            result=slab_child(d,rounded,alignment,flags,out);
         }
         if (result==VK_ERROR_OUT_OF_DEVICE_MEMORY || result==VK_ERROR_FEATURE_NOT_PRESENT) break;
         unlock_queue(d);return result;
      }
   }
   result=allocate_memory_idle(dev,log,size,alignment,flags,out);
   unlock_queue(d);return result;
}
VkResult aluminos_nvk_output_count(struct nvkmd_dev *dev, uint32_t *out)
{
   struct native_device *d = device(dev);
   if (d->lost) return VK_ERROR_DEVICE_LOST;
   if (!d->callbacks.output_count) return VK_ERROR_FEATURE_NOT_PRESENT;
   return d->callbacks.output_count(d->owner, out);
}
VkResult aluminos_nvk_output_info(struct nvkmd_dev *dev, uint32_t index, struct aluminos_nvk_scanout_info *out)
{
   struct native_device *d = device(dev);
   if (d->lost) return VK_ERROR_DEVICE_LOST;
   if (d->callbacks.output_info) return d->callbacks.output_info(d->owner, index, out);
   if (index || !d->callbacks.scanout_info) return VK_ERROR_FEATURE_NOT_PRESENT;
   return d->callbacks.scanout_info(d->owner, out);
}
VkResult aluminos_nvk_scanout_info(struct nvkmd_dev *dev, struct aluminos_nvk_scanout_info *out)
{
   return aluminos_nvk_output_info(dev, 0, out);
}
VkResult aluminos_nvk_acquire_scanout(struct nvkmd_dev *dev, struct nvkmd_mem **out)
{
   return aluminos_nvk_acquire_output(dev, 0, out);
}
VkResult aluminos_nvk_acquire_output(struct nvkmd_dev *dev, uint32_t index, struct nvkmd_mem **out)
{
   struct native_device *d = device(dev);
   *out = NULL;
   if (d->lost) return VK_ERROR_DEVICE_LOST;
   if (!d->callbacks.acquire_output && (index || !d->callbacks.acquire_scanout)) return VK_ERROR_FEATURE_NOT_PRESENT;
   struct native_memory *m = calloc(1, sizeof(*m));
   if (!m) return VK_ERROR_OUT_OF_HOST_MEMORY;
   VkResult result = enter_idle(d);
   if (result != VK_SUCCESS) {free(m); return result;}
   result = d->callbacks.acquire_output ? d->callbacks.acquire_output(d->owner, index, &m->allocation)
                                        : d->callbacks.acquire_scanout(d->owner, &m->allocation);
   unlock_queue(d);
   if (result != VK_SUCCESS) { free(m); return result; }
   if (!m->allocation.id || !m->allocation.va || !m->allocation.size || m->allocation.cpu ||
       ((m->allocation.va | m->allocation.size) & 4095)) {
      d->callbacks.free(d->owner, m->allocation.id);
      free(m); d->lost = true; return VK_ERROR_DEVICE_LOST;
   }
   nvkmd_mem_init(dev, &m->base, &memory_ops, NVKMD_MEM_VRAM, m->allocation.size, 4096);
   m->address = (struct nvkmd_va) { .dev = dev, .addr = m->allocation.va, .size_B = m->allocation.size };
   m->base.va = &m->address;
   m->scanout = true;
   // Unlike ops->alloc_mem, this native import bypasses nvkmd_dev_alloc_mem.
   // Publish it in the same device registry used by VA lookup and final unref.
   simple_mtx_lock(&dev->mems_mutex);
   list_addtail(&m->base.link, &dev->mems);
   simple_mtx_unlock(&dev->mems_mutex);
   *out = &m->base;
   return VK_SUCCESS;
}
/* Persistent scanout mappings mutate the VM only during pool setup/teardown.
 * Frame leases are generation-tagged display ownership, never mapping IDs. */
VkResult aluminos_nvk_direct_register(struct nvkmd_mem *base,uint32_t output,const struct aluminos_nvk_direct_info *info,uint32_t *context)
{
   struct native_device *d=device(base->dev);
   struct native_memory *m=memory(base);
   if (!context || !info || m->slab || (m->source && memory(m->source)->slab) || m->scanout || m->tiled || m->allocation.cpu || info->size>base->size_B)
      return VK_ERROR_FORMAT_NOT_SUPPORTED;
   *context=0;
   if (!d->callbacks.direct_register) return VK_ERROR_FEATURE_NOT_PRESENT;
   VkResult result=enter_idle(d);
   if (result!=VK_SUCCESS) return result;
   result=d->callbacks.direct_register(d->owner,output,m->allocation.id,info,context);
   if (result==VK_ERROR_DEVICE_LOST) d->lost=true;
   unlock_queue(d);return result;
}
VkResult aluminos_nvk_direct_begin(struct nvkmd_dev *dev,uint32_t output,uint32_t context,VkPresentModeKHR mode)
{
   struct native_device *d=device(dev);
   if (d->lost) return VK_ERROR_DEVICE_LOST;
   if (!d->callbacks.direct_begin) return VK_ERROR_FEATURE_NOT_PRESENT;
   VkResult result=d->callbacks.direct_begin(d->owner,output,context,mode);
   if (result==VK_ERROR_DEVICE_LOST) d->lost=true;
   return result;
}
VkResult aluminos_nvk_direct_poll(struct nvkmd_dev *dev,uint32_t output,uint64_t *stamp)
{
   struct native_device *d=device(dev);
   if (d->lost) return VK_ERROR_DEVICE_LOST;
   if (!d->callbacks.direct_poll) return VK_ERROR_FEATURE_NOT_PRESENT;
   VkResult result=d->callbacks.direct_poll(d->owner,output,stamp);
   if (result==VK_ERROR_DEVICE_LOST) d->lost=true;
   return result;
}
VkResult aluminos_nvk_direct_unregister(struct nvkmd_dev *dev,uint32_t context)
{
   struct native_device *d=device(dev);
   if (d->lost) return VK_ERROR_DEVICE_LOST;
   if (!d->callbacks.direct_unregister) return VK_ERROR_FEATURE_NOT_PRESENT;
   VkResult result=d->callbacks.direct_unregister(d->owner,context);
   if (result==VK_ERROR_DEVICE_LOST) d->lost=true;
   return result;
}
VkResult aluminos_nvk_pool_open(struct nvkmd_dev *dev,uint32_t output,uint64_t *pool,uint32_t *slots)
{
   struct native_device *d=device(dev);
   *pool=0;*slots=0;
   if (!d->callbacks.pool_open || !d->callbacks.pool_import || !d->callbacks.pool_acquire ||
       !d->callbacks.pool_begin || !d->callbacks.pool_poll || !d->callbacks.pool_cancel ||
       !d->callbacks.pool_close) return VK_ERROR_FEATURE_NOT_PRESENT;
   VkResult result=enter_idle(d);
   if (result!=VK_SUCCESS) return result;
   result=d->callbacks.pool_open(d->owner,output,pool,slots);
   if (result==VK_ERROR_DEVICE_LOST) d->lost=true;
   unlock_queue(d);return result;
}
VkResult aluminos_nvk_pool_import(struct nvkmd_dev *dev,uint64_t pool,uint32_t slot,struct nvkmd_mem **out)
{
   struct native_device *d=device(dev);
   *out=NULL;
   if (!d->callbacks.pool_import) return VK_ERROR_FEATURE_NOT_PRESENT;
   struct native_memory *m=calloc(1,sizeof(*m));
   if (!m) return VK_ERROR_OUT_OF_HOST_MEMORY;
   VkResult result=enter_idle(d);
   if (result!=VK_SUCCESS) {free(m);return result;}
   result=d->callbacks.pool_import(d->owner,pool,slot,&m->allocation);
   if (result!=VK_SUCCESS) {
      if (result==VK_ERROR_DEVICE_LOST) d->lost=true;
      unlock_queue(d);free(m);return result;
   }
   if (!m->allocation.id || !m->allocation.va || !m->allocation.size || m->allocation.cpu ||
       ((m->allocation.va|m->allocation.size)&4095)) {
      if (m->allocation.id) d->callbacks.free(d->owner,m->allocation.id);
      d->lost=true;unlock_queue(d);free(m);return VK_ERROR_DEVICE_LOST;
   }
   nvkmd_mem_init(dev,&m->base,&memory_ops,NVKMD_MEM_VRAM,m->allocation.size,4096);
   m->address=(struct nvkmd_va){.dev=dev,.addr=m->allocation.va,.size_B=m->allocation.size};
   m->base.va=&m->address;m->scanout=true;
   simple_mtx_lock(&dev->mems_mutex);
   list_addtail(&m->base.link,&dev->mems);
   simple_mtx_unlock(&dev->mems_mutex);
   *out=&m->base;
   unlock_queue(d);return VK_SUCCESS;
}
VkResult aluminos_nvk_pool_acquire(struct nvkmd_dev *dev,uint64_t pool,uint64_t *lease,uint32_t *slot)
{
   struct native_device *d=device(dev);
   *lease=0;*slot=UINT32_MAX;
   if (d->lost) return VK_ERROR_DEVICE_LOST;
   if (!d->callbacks.pool_acquire) return VK_ERROR_FEATURE_NOT_PRESENT;
   VkResult result=d->callbacks.pool_acquire(d->owner,pool,lease,slot);
   if (result==VK_ERROR_DEVICE_LOST) d->lost=true;
   return result;
}
VkResult aluminos_nvk_pool_begin(struct nvkmd_dev *dev,uint64_t lease,uint32_t mode)
{
   struct native_device *d=device(dev);
   if (d->lost) return VK_ERROR_DEVICE_LOST;
   if (!d->callbacks.pool_begin) return VK_ERROR_FEATURE_NOT_PRESENT;
   VkResult result=d->callbacks.pool_begin(d->owner,lease,mode);
   if (result!=VK_SUCCESS) {d->lost=true;return VK_ERROR_DEVICE_LOST;}
   return result;
}
VkResult aluminos_nvk_pool_poll(struct nvkmd_dev *dev,uint64_t lease,uint64_t *stamp)
{
   struct native_device *d=device(dev);
   if (d->lost) return VK_ERROR_DEVICE_LOST;
   if (!d->callbacks.pool_poll) return VK_ERROR_FEATURE_NOT_PRESENT;
   VkResult result=d->callbacks.pool_poll(d->owner,lease,stamp);
   if (result!=VK_SUCCESS && result!=VK_NOT_READY) {d->lost=true;return VK_ERROR_DEVICE_LOST;}
   return result;
}
VkResult aluminos_nvk_pool_cancel(struct nvkmd_dev *dev,uint64_t lease)
{
   struct native_device *d=device(dev);
   if (d->lost) return VK_ERROR_DEVICE_LOST;
   if (!d->callbacks.pool_cancel) return VK_ERROR_FEATURE_NOT_PRESENT;
   /* Cancellation is teardown, not frame acquisition. Exclude still-running
    * producers before revoking their write permission. */
   VkResult result=enter_idle(d);
   if (result!=VK_SUCCESS) return result;
   result=d->callbacks.pool_cancel(d->owner,lease);
   if (result!=VK_SUCCESS) {d->lost=true;result=VK_ERROR_DEVICE_LOST;}
   unlock_queue(d);return result;
}
VkResult aluminos_nvk_pool_close(struct nvkmd_dev *dev,uint64_t pool)
{
   struct native_device *d=device(dev);
   if (!d->callbacks.pool_close) return VK_ERROR_FEATURE_NOT_PRESENT;
   VkResult result=enter_idle(d);
   if (result!=VK_SUCCESS) return result;
   result=d->callbacks.pool_close(d->owner,pool);
   if (result!=VK_SUCCESS) {d->lost=true;result=VK_ERROR_DEVICE_LOST;}
   unlock_queue(d);return result;
}

VkResult aluminos_nvk_present_scanout(struct nvkmd_mem *mem, uint64_t *stamp)
{
   struct native_device *d = device(mem->dev);
   if (d->lost) return VK_ERROR_DEVICE_LOST;
   if (mem->ops != &memory_ops || !memory(mem)->scanout || !d->callbacks.present_scanout)
      return VK_ERROR_FEATURE_NOT_PRESENT;
   VkResult result = d->callbacks.present_scanout(d->owner, memory(mem)->allocation.id, stamp);
   if (result == VK_ERROR_DEVICE_LOST) d->lost = true;
   return result;
}
VkResult aluminos_nvk_begin_scanout(struct nvkmd_mem *mem)
{
   struct native_device *d = device(mem->dev);
   if (d->lost) return VK_ERROR_DEVICE_LOST;
   if (mem->ops != &memory_ops || !memory(mem)->scanout || !d->callbacks.begin_scanout)
      return VK_ERROR_FEATURE_NOT_PRESENT;
   VkResult result = d->callbacks.begin_scanout(d->owner, memory(mem)->allocation.id);
   if (result == VK_ERROR_DEVICE_LOST) d->lost = true;
   return result;
}
VkResult aluminos_nvk_begin_scanout_mode(struct nvkmd_mem *mem, VkPresentModeKHR mode)
{
   if (mode == VK_PRESENT_MODE_FIFO_KHR) return aluminos_nvk_begin_scanout(mem);
   struct native_device *d=device(mem->dev);
   if (d->lost) return VK_ERROR_DEVICE_LOST;
   if (mode != VK_PRESENT_MODE_IMMEDIATE_KHR || mem->ops != &memory_ops ||
       !memory(mem)->scanout || !d->callbacks.begin_scanout_mode) return VK_ERROR_FEATURE_NOT_PRESENT;
   VkResult result=d->callbacks.begin_scanout_mode(d->owner,memory(mem)->allocation.id,mode);
   if (result == VK_ERROR_DEVICE_LOST) d->lost=true;
   return result;
}
VkResult aluminos_nvk_poll_scanout(struct nvkmd_mem *mem, uint64_t *stamp)
{
   struct native_device *d = device(mem->dev);
   if (d->lost) return VK_ERROR_DEVICE_LOST;
   if (mem->ops != &memory_ops || !memory(mem)->scanout || !d->callbacks.poll_scanout)
      return VK_ERROR_FEATURE_NOT_PRESENT;
   VkResult result = d->callbacks.poll_scanout(d->owner, memory(mem)->allocation.id, stamp);
   if (result == VK_ERROR_DEVICE_LOST) d->lost = true;
   return result;
}
static bool valid_bind(struct nvkmd_dev *dev, struct nvkmd_va *va, uint64_t offset,
                       struct nvkmd_mem *mem, uint64_t at, uint64_t size)
{
   if (!va || va->dev != dev || va->ops != &address_ops || !size ||
       (offset | size | at) & 4095 || offset > va->size_B || size > va->size_B - offset)
      return false;
   return !mem || (mem->dev == dev && mem->ops == &memory_ops && !memory(mem)->tiled && at <= mem->size_B && size <= mem->size_B - at);
}
static void drop_bindings(struct native_binding *bindings, size_t count)
{
   for (size_t i = 0; i < count; i++) nvkmd_mem_unref(bindings[i].mem);
   free(bindings);
}
static int binding_order(const void *a, const void *b)
{
   uint64_t x = ((const struct native_binding *)a)->offset, y = ((const struct native_binding *)b)->offset;
   return (x > y) - (x < y);
}
static VkResult replace_binding_locked(struct nvkmd_va *va, uint64_t offset,
                                struct nvkmd_mem *mem, uint64_t at, uint64_t size)
{
   struct native_device *d = device(va->dev);
   if (d->lost) return VK_ERROR_DEVICE_LOST;
   if (!valid_bind(va->dev, va, offset, mem, at, size)) return VK_ERROR_UNKNOWN;
   struct native_va *v = (struct native_va *)va;
   if (v->count > SIZE_MAX / sizeof(struct native_binding) - 2) return VK_ERROR_OUT_OF_HOST_MEMORY;
   struct native_binding *next = calloc(v->count + 2, sizeof(*next));
   if (!next) return VK_ERROR_OUT_OF_HOST_MEMORY;
   size_t count = 0; uint64_t end = offset + size;
   for (size_t i = 0; i < v->count; i++) {
      struct native_binding b = v->bindings[i];
      uint64_t limit = b.offset + b.size;
      if (limit <= offset || b.offset >= end) { next[count++] = b; continue; }
      if (b.offset < offset) { next[count] = b; next[count++].size = offset - b.offset; }
      if (limit > end) {
         next[count++] = (struct native_binding) { end, limit - end, b.memory_offset + end - b.offset, b.mem };
      }
   }
   if (mem) next[count++] = (struct native_binding) { offset, size, at, mem };
   qsort(next, count, sizeof(*next), binding_order);
   for (size_t i = 0; i < count; i++) nvkmd_mem_ref(next[i].mem);
   VkResult result = enter_idle(d);
   if (result == VK_SUCCESS) {
      result = d->callbacks.bind_va(d->owner, v->id, offset, size, mem ? memory(mem)->allocation.id : 0, at + (mem ? memory(mem)->slab_offset : 0));
      unlock_queue(d);
   }
   if (result != VK_SUCCESS) {
      drop_bindings(next, count);
      /* A failed native page-table update may be partial; its owner retains
       * backing and stops admission until teardown/reset. */
      d->lost = true; return VK_ERROR_DEVICE_LOST;
   }
   /* The callback drained the VM and invalidated its PDB before old refs drop. */
   drop_bindings(v->bindings, v->count); v->bindings = next; v->count = count;
   return VK_SUCCESS;
}
static VkResult replace_binding(struct nvkmd_va *va, uint64_t offset,
                                struct nvkmd_mem *mem, uint64_t at, uint64_t size)
{
   struct native_device *locked = device(va->dev);
   lock_views(locked);
   VkResult result = replace_binding_locked(va, offset, mem, at, size);
   unlock_views(locked);
   return result;
}
static VkResult bind_address(struct nvkmd_va *va, struct vk_object_base *log, uint64_t offset,
                             struct nvkmd_mem *mem, uint64_t at, uint64_t size)
{ return mem ? replace_binding(va, offset, mem, at, size) : VK_ERROR_UNKNOWN; }
static VkResult unbind_address(struct nvkmd_va *va, struct vk_object_base *log, uint64_t offset, uint64_t size)
{ return replace_binding(va, offset, NULL, 0, size); }
static void free_address_locked(struct nvkmd_va *va)
{
   struct native_va *v = (struct native_va *)va; struct native_device *d = device(va->dev);
   if (enter_idle(d) == VK_SUCCESS) {
      if (d->callbacks.bind_va(d->owner, v->id, 0, va->size_B, 0, 0) != VK_SUCCESS) d->lost = true;
      if (d->callbacks.free_va(d->owner, v->id) != VK_SUCCESS) d->lost = true;
      unlock_queue(d);
   }
   /* On failure the poisoned native owner quarantines backing through reset. */
   list_del(&v->link); drop_bindings(v->bindings, v->count); free(v);
}
static void free_address(struct nvkmd_va *va)
{
   struct native_device *locked = device(va->dev);
   lock_views(locked);
   free_address_locked(va);
   unlock_views(locked);
}
static const struct nvkmd_va_ops address_ops = { .free = free_address, .bind_mem = bind_address, .unbind = unbind_address };
static VkResult allocate_address_locked(struct nvkmd_dev *dev, struct vk_object_base *log, enum nvkmd_va_flags flags,
                                 uint8_t kind, uint64_t size, uint64_t alignment, uint64_t fixed, struct nvkmd_va **out)
{
   *out = NULL; struct native_device *d = device(dev);
   if (d->lost) return VK_ERROR_DEVICE_LOST;
   if (flags & ~(NVKMD_VA_GART | NVKMD_VA_ALLOC_FIXED) || kind > 6) return VK_ERROR_FEATURE_NOT_PRESENT;
   if (!size || size > UINT64_MAX - 4095 || (alignment && (alignment & (alignment - 1)))) return VK_ERROR_OUT_OF_DEVICE_MEMORY;
   size = (size + 4095) & ~UINT64_C(4095); if (alignment < 4096) alignment = 4096;
   if ((flags & NVKMD_VA_ALLOC_FIXED) && (fixed < dev->va_start || fixed % alignment || fixed >= dev->va_end || size > dev->va_end - fixed))
      return VK_ERROR_OUT_OF_DEVICE_MEMORY;
   struct native_va *v = calloc(1, sizeof(*v)); if (!v) return VK_ERROR_OUT_OF_HOST_MEMORY;
   struct aluminos_nvk_va allocation = {0};
   VkResult result = d->callbacks.allocate_va(d->owner, size, alignment, kind, flags & NVKMD_VA_ALLOC_FIXED ? fixed : 0, &allocation);
   if (result != VK_SUCCESS) { free(v); return result; }
   if (!allocation.id || allocation.address < dev->va_start || allocation.address % alignment || allocation.address >= dev->va_end ||
       size > dev->va_end - allocation.address || ((flags & NVKMD_VA_ALLOC_FIXED) && allocation.address != fixed)) {
      d->callbacks.free_va(d->owner, allocation.id); free(v); d->lost = true; return VK_ERROR_DEVICE_LOST;
   }
   v->id = allocation.id;
   v->base = (struct nvkmd_va) { .ops = &address_ops, .dev = dev, .flags = flags, .pte_kind = kind, .addr = allocation.address, .size_B = size };
   list_addtail(&v->link, &d->views); *out = &v->base; return VK_SUCCESS;
}
static VkResult allocate_address(struct nvkmd_dev *dev, struct vk_object_base *log, enum nvkmd_va_flags flags,
                                 uint8_t kind, uint64_t size, uint64_t alignment, uint64_t fixed, struct nvkmd_va **out)
{
   struct native_device *locked = device(dev);
   lock_views(locked);
   VkResult result = enter_idle(locked);
   if (result == VK_SUCCESS) {
      result = allocate_address_locked(dev, log, flags, kind, size, alignment, fixed, out);
      unlock_queue(locked);
   } else *out = NULL;
   unlock_views(locked);
   return result;
}

/* Flush publishes no hidden CPU batch; sync explicitly retires GPU work. */
static VkResult context_flush(struct nvkmd_ctx *ctx, struct vk_object_base *log)
{ return device(ctx->dev)->lost ? VK_ERROR_DEVICE_LOST : VK_SUCCESS; }
static VkResult context_sync(struct nvkmd_ctx *ctx, struct vk_object_base *log)
{
   VkResult result = enter_idle(device(ctx->dev));
   if (result == VK_SUCCESS) unlock_queue(device(ctx->dev));
   return result;
}
static VkResult context_wait(struct nvkmd_ctx *ctx, struct vk_object_base *log,
                             uint32_t count, const struct vk_sync_wait *waits)
{
   if (device(ctx->dev)->lost) return VK_ERROR_DEVICE_LOST;
   if (count && !waits) return VK_ERROR_UNKNOWN;
   for (uint32_t i = 0; i < count; i++)
      if (!waits[i].sync || waits[i].sync->type != &aluminos_nvk_sync_type ||
          (!(waits[i].sync->flags & VK_SYNC_IS_TIMELINE) && waits[i].wait_value))
         return VK_ERROR_FEATURE_NOT_PRESENT;
   uint64_t deadline = os_time_get_nano() + UINT64_C(2000000000);
   for (uint32_t i = 0; i < count; i++) {
      struct native_device *d=device(ctx->dev);
      if (log && log->device && vk_device_is_lost_no_report(log->device)) {
         d->lost=true;return VK_ERROR_DEVICE_LOST;
      }
      {
         uint64_t receipt=0;
         VkResult ordered=aluminos_nvk_sync_ordered_receipt(waits[i].sync,waits[i].wait_value,d,poll_submission,true,&receipt);
         if (ordered==VK_SUCCESS) {
            /* Every execution enters the same globally serialized channel.
             * A published predecessor is already ordered before future work;
             * only CPU observers require its completion now. An empty submit
             * must carry this dependency forward to its own signals. */
            lock_queue(d);
            if (d->lost || receipt>d->last_serial) {d->lost=true;unlock_queue(d);return VK_ERROR_DEVICE_LOST;}
            struct native_context *c=(struct native_context *)ctx;
            if (receipt>c->last_serial) c->last_serial=receipt;
            unlock_queue(d);
            continue;
         }
         if (ordered!=VK_NOT_READY) return ordered;
      }
      VkResult result = aluminos_nvk_sync_type.wait(log ? log->device : NULL,
         waits[i].sync, waits[i].wait_value, VK_SYNC_WAIT_COMPLETE, deadline);
      if (result == VK_TIMEOUT || result == VK_ERROR_DEVICE_LOST) { device(ctx->dev)->lost = true; return VK_ERROR_DEVICE_LOST; }
      if (result != VK_SUCCESS) return result;
   }
   return VK_SUCCESS;
}
static VkResult context_signal(struct nvkmd_ctx *ctx, struct vk_object_base *log,
                               uint32_t count, const struct vk_sync_signal *signals)
{
   if (device(ctx->dev)->lost) return VK_ERROR_DEVICE_LOST;
   if (count && !signals) return VK_ERROR_UNKNOWN;
   for (uint32_t i = 0; i < count; i++)
      if (!signals[i].sync || signals[i].sync->type != &aluminos_nvk_sync_type ||
          (!(signals[i].sync->flags & VK_SYNC_IS_TIMELINE) && signals[i].signal_value))
         return VK_ERROR_FEATURE_NOT_PRESENT;
   struct native_device *d = device(ctx->dev);
   lock_queue(d);
   uint64_t serial = d->asynchronous ? ((struct native_context *)ctx)->last_serial : 0;
   unlock_queue(d);
   for (uint32_t i = 0; i < count; i++) {
      VkResult result = serial ? aluminos_nvk_sync_defer_event(signals[i].sync, signals[i].signal_value, d, poll_submission, serial, d->event.owner, d->event.ops) :
         vk_sync_signal(log ? log->device : NULL, signals[i].sync, signals[i].signal_value);
      /* A full timeline payload queue is the exceptional backpressure path.
       * The shared drain completes published work before retrying admission. */
      if (result==VK_NOT_READY && (signals[i].sync->flags & VK_SYNC_IS_TIMELINE)) {
         result=context_sync(ctx,log);
         if (result==VK_SUCCESS)
            result=aluminos_nvk_sync_defer_event(signals[i].sync,signals[i].signal_value,d,poll_submission,serial,d->event.owner,d->event.ops);
      }
      // Submission is already published and earlier signals may be visible. A
      // failed completion publication cannot be retried as a fresh batch.
      if (result != VK_SUCCESS) { device(ctx->dev)->lost = true; return VK_ERROR_DEVICE_LOST; }
   }
   return VK_SUCCESS;
}
static VkResult context_bind_locked(struct nvkmd_ctx *ctx, struct vk_object_base *log,
                             uint32_t count, const struct nvkmd_ctx_bind *binds)
{
   struct native_device *d = device(ctx->dev);
   if (d->lost) return VK_ERROR_DEVICE_LOST;
   if (count && !binds) return VK_ERROR_UNKNOWN;
   for (uint32_t i = 0; i < count; i++) {
      const struct nvkmd_ctx_bind *b = &binds[i];
      if ((b->op != NVKMD_BIND_OP_BIND && b->op != NVKMD_BIND_OP_UNBIND) ||
          (b->op == NVKMD_BIND_OP_BIND && !b->mem) ||
          !valid_bind(ctx->dev, b->va, b->va_offset_B, b->op == NVKMD_BIND_OP_BIND ? b->mem : NULL,
                      b->op == NVKMD_BIND_OP_BIND ? b->mem_offset_B : 0, b->range_B)) return VK_ERROR_UNKNOWN;
   }
   for (uint32_t i = 0; i < count; i++) {
      const struct nvkmd_ctx_bind *b = &binds[i];
      VkResult result = replace_binding_locked(b->va, b->va_offset_B, b->op == NVKMD_BIND_OP_BIND ? b->mem : NULL,
                                        b->op == NVKMD_BIND_OP_BIND ? b->mem_offset_B : 0, b->range_B);
      if (result != VK_SUCCESS) {
         /* Do not permit execution after an incompletely applied bind batch. */
         if (i) { d->lost = true; return VK_ERROR_DEVICE_LOST; }
         return result;
      }
   }
   return VK_SUCCESS;
}
static VkResult context_bind(struct nvkmd_ctx *ctx, struct vk_object_base *log,
                             uint32_t count, const struct nvkmd_ctx_bind *binds)
{
   struct native_device *locked = device(ctx->dev);
   lock_views(locked);
   VkResult result = context_bind_locked(ctx, log, count, binds);
   unlock_views(locked);
   return result;
}
struct native_references {
   struct nvkmd_mem **items, *local[510], *rejected;
   size_t count, capacity;
};
/* Takes one owned reference, including when allocation fails. Most submissions
 * stay on the stack; a command crossing many aliases grows only this metadata. */
static bool add_reference(struct native_references *refs, struct nvkmd_mem *mem)
{
   if (refs->count == refs->capacity) {
      if (refs->capacity > SIZE_MAX / sizeof(*refs->items) / 2) { refs->rejected = mem; return false; }
      size_t capacity = refs->capacity * 2;
      struct nvkmd_mem **items = malloc(capacity * sizeof(*items));
      if (!items) { refs->rejected = mem; return false; }
      memcpy(items, refs->items, refs->count * sizeof(*items));
      if (refs->items != refs->local) free(refs->items);
      refs->items = items; refs->capacity = capacity;
   }
   refs->items[refs->count++] = mem; return true;
}
static VkResult context_exec_locked(struct nvkmd_ctx *ctx, struct vk_object_base *log,
                             uint32_t count, const struct nvkmd_ctx_exec *execs)
{
   struct native_device *d = device(ctx->dev);
   if (d->lost) return VK_ERROR_DEVICE_LOST;
   if (!count) return VK_SUCCESS;
   if (!execs || count > 510 || execs[count - 1].incomplete) return VK_ERROR_UNKNOWN;
   struct aluminos_nvk_exec pushes[510];
   struct native_references references = { .count = 0, .capacity = 510 };
   references.items = references.local;
   bool video=((struct native_context *)ctx)->video;
   VkResult result=d->asynchronous ? enter_execution(d,video) : enter_idle(d);
   if (result != VK_SUCCESS) return result;
   result = VK_ERROR_UNKNOWN;
   /* Check the whole batch before calling the hardware owner. References stay
    * live across submission and are released only after completion or failure. */
   for (uint32_t i = 0; i < count; i++) {
      const struct nvkmd_ctx_exec *e = &execs[i];
      if (!e->size_B || (e->addr | e->size_B) & 3 ||
          e->addr >= (UINT64_C(1) << 40) || e->size_B > (UINT64_C(1) << 40) - e->addr)
         goto finish;
      uint64_t offset;
      struct nvkmd_mem *m = nvkmd_dev_lookup_mem_by_va(ctx->dev, e->addr, &offset);
      if (m) {
         if (!add_reference(&references, m)) { result = VK_ERROR_OUT_OF_HOST_MEMORY; goto finish; }
         if (e->size_B > m->size_B - offset) goto finish;
      } else {
         bool covered = false;
         list_for_each_entry(struct native_va, v, &d->views, link) {
            if (v->base.pte_kind || e->addr < v->base.addr || e->addr - v->base.addr >= v->base.size_B) continue;
            uint64_t cursor = e->addr - v->base.addr;
            if (e->size_B > v->base.size_B - cursor) break;
            uint64_t end = cursor + e->size_B;
            for (size_t j = 0; j < v->count; j++) {
               const struct native_binding *b = &v->bindings[j];
               if (b->offset + b->size <= cursor) continue;
               if (b->offset > cursor) break;
               if (!add_reference(&references, nvkmd_mem_ref(b->mem))) { result = VK_ERROR_OUT_OF_HOST_MEMORY; goto finish; }
               cursor = end < b->offset + b->size ? end : b->offset + b->size;
               if (cursor == end) { covered = true; break; }
            }
            break;
         }
         if (!covered) goto finish;
      }
      pushes[i] = (struct aluminos_nvk_exec) { .address = e->addr, .bytes = e->size_B,
                                              .incomplete = e->incomplete, .no_prefetch = e->no_prefetch };
   }
   if (d->last_serial == UINT64_MAX) {result = VK_ERROR_DEVICE_LOST; goto finish;}
   if (d->asynchronous) {
      struct nvkmd_mem **retained = malloc(references.count * sizeof(*retained));
      if (!retained) {result = VK_ERROR_OUT_OF_HOST_MEMORY; goto finish;}
      memcpy(retained, references.items, references.count * sizeof(*retained));
      uint64_t serial=0;
      uint64_t deadline=os_time_get_nano()+UINT64_C(2000000000);
      for (;;) {
         result=video ? d->callbacks.video_begin(d->owner,pushes,count,&serial) : d->callbacks.execute_begin(d->owner,pushes,count,&serial);
         if (result!=VK_NOT_READY) break;
         /* Backpressure published nothing and transferred no ownership.
          * Retain this batch locally, drain accepted work and retry. */
         if (serial) {result=VK_ERROR_DEVICE_LOST;break;}
         unlock_queue(d);
         result=enter_idle(d);
         if (result!=VK_SUCCESS) {
            free(retained);
            for (size_t i=0;i<references.count;i++) nvkmd_mem_unref(references.items[i]);
            if (references.items!=references.local) free(references.items);
            return result;
         }
         if ((uint64_t)os_time_get_nano()>=deadline) {result=VK_ERROR_DEVICE_LOST;break;}
         thrd_yield();
      }
      if (result==VK_SUCCESS && serial) {
         unsigned tail=(d->pending_head+d->pending_length)%NATIVE_PENDING_CAPACITY;
         d->pending[tail]=(struct native_pending){.serial=++d->last_serial,.cookie=serial,
            .video=video,.refs=retained,.count=references.count};
         d->pending_length++;
         ((struct native_context *)ctx)->last_serial=d->last_serial;
         references.count=0;
      } else {free(retained);d->lost=true;result=VK_ERROR_DEVICE_LOST;}
   } else if (video) {
      uint64_t cookie = 0;
      result = d->callbacks.video_begin(d->owner, pushes, count, &cookie);
      if (result == VK_SUCCESS && !cookie) result = VK_ERROR_DEVICE_LOST;
      if (result == VK_SUCCESS) {
         do {result = d->callbacks.video_poll(d->owner, cookie); if (result == VK_NOT_READY) thrd_yield();} while (result == VK_NOT_READY);
      }
   } else result = d->callbacks.execute(d->owner, pushes, count);
   if (result == VK_ERROR_DEVICE_LOST) d->lost = true;
finish:
   unlock_queue(d);
   if (references.rejected) nvkmd_mem_unref(references.rejected);
   for (size_t i = 0; i < references.count; i++) nvkmd_mem_unref(references.items[i]);
   if (references.items != references.local) free(references.items);
   return result;
}
static VkResult context_exec(struct nvkmd_ctx *ctx, struct vk_object_base *log,
                             uint32_t count, const struct nvkmd_ctx_exec *execs)
{
   struct native_device *locked = device(ctx->dev);
   lock_views(locked);
   VkResult result = context_exec_locked(ctx, log, count, execs);
   unlock_views(locked);
   return result;
}
static void context_destroy(struct nvkmd_ctx *ctx)
{
   (void)context_sync(ctx, NULL);
   assert(device(ctx->dev)->contexts > 0);
   device(ctx->dev)->contexts--; free(ctx);
}
static const struct nvkmd_ctx_ops context_ops = {
   .destroy = context_destroy, .wait = context_wait, .exec = context_exec,
   .bind = context_bind, .signal = context_signal, .flush = context_flush, .sync = context_sync,
};
static VkResult create_context(struct nvkmd_dev *dev, struct vk_object_base *log,
                              enum nvkmd_engines engines, struct nvkmd_ctx **out)
{
   *out = NULL;
   if (device(dev)->lost) return VK_ERROR_DEVICE_LOST;
   bool video = engines == NVKMD_ENGINE_VDEC;
   if (video) {
      if (!dev->pdev->dev_info.has_video || !device(dev)->callbacks.video_begin || !device(dev)->callbacks.video_poll) return VK_ERROR_FEATURE_NOT_PRESENT;
   } else if (!engines || (engines & ~(NVKMD_ENGINE_3D | NVKMD_ENGINE_COMPUTE | NVKMD_ENGINE_COPY | NVKMD_ENGINE_BIND))) return VK_ERROR_FEATURE_NOT_PRESENT;
   struct nvkmd_ctx *ctx = calloc(1, sizeof(struct native_context));
   if (!ctx) return VK_ERROR_OUT_OF_HOST_MEMORY;
   ctx->ops = &context_ops; ctx->dev = dev;
   ((struct native_context *)ctx)->video = video;
   device(dev)->contexts++; *out = ctx; return VK_SUCCESS;
}
/* Observe FIFO retirement independently of clients. Unrefs are outside the
 * queue lock, and may enqueue more garbage; loop again before deciding idle. */
static bool service_retirement(struct native_device *d)
{
   for (unsigned i=0;i<=NATIVE_PENDING_CAPACITY;i++) {
      struct retired_refs refs={0};
      lock_queue(d);
      uint64_t ready=d->ready_serial;
      (void)poll_queue_locked(d,&refs,true);
      bool pending=d->pending_length!=0;
      bool advanced=d->ready_serial!=ready;
      if (!pending && !refs.items) reclaim_locked(d);
      unlock_queue(d);
      if (advanced && d->event.ops) d->event.ops->notify(d->event.owner);
      release_refs(d,refs);
      if (!refs.items) return pending;
   }
   return true;
}
/* The worker owns no queue/address lock. It drains late source latches even
 * when clients have already observed completion and stopped polling receipts.
 * All MMIO still runs through the serialized creating-home owner callback. */
static int service_interrupts(void *context)
{
   struct native_device *d=context;
   for (;;) {
      uint64_t epoch=d->irq_event.ops->snapshot(d->irq_event.owner);
      if (atomic_load(&d->irq_stop)) return 0;
      uint32_t flags=0;
      d->irq_calls++;
      VkResult result=d->callbacks.service_irq(d->owner,&flags);
      if (result!=VK_SUCCESS) {
         atomic_store(&d->lost,true);d->event.ops->notify(d->event.owner);return 0;
      }
      if (flags){d->irq_drains++;d->event.ops->notify(d->event.owner);}
      bool pending=service_retirement(d);
      uint64_t now=os_time_get_nano();
      uint64_t deadline=pending && now<=UINT64_MAX-UINT64_C(100000000) ? now+UINT64_C(100000000) : UINT64_MAX;
      d->irq_event.ops->wait(d->irq_event.owner,epoch,deadline);
   }
}
static void stop_interrupts(struct native_device *d)
{
   if (!d->irq_started)return;
   atomic_store(&d->irq_stop,true);d->irq_event.ops->notify(d->irq_event.owner);
   int result;if(thrd_join(d->irq_worker,&result)!=thrd_success || result)abort();
   d->irq_started=false;
   fprintf(stderr,"AluminOS: IRQ owner calls=%llu drains=%llu joined=1\n",
      (unsigned long long)d->irq_calls,(unsigned long long)d->irq_drains);
}
static void destroy_device(struct nvkmd_dev *dev)
{
   if (enter_idle(device(dev)) == VK_SUCCESS) unlock_queue(device(dev));
   struct native_physical *p = (struct native_physical *)dev->pdev;
   stop_interrupts(device(dev));
   /* Joining the producer closes the final enqueue/reclaim race. */
   if (enter_idle(device(dev))==VK_SUCCESS) unlock_queue(device(dev));
   assert(list_is_empty(&dev->mems) && list_is_empty(&device(dev)->views) && device(dev)->contexts == 0);
   assert(!device(dev)->garbage && !device(dev)->garbage_count && !device(dev)->garbage_bytes);
   fprintf(stderr,"AluminOS: GPU queue notifications waits=%llu watchdogs=%llu\n",
      (unsigned long long)atomic_load(&device(dev)->notification_waits),
      (unsigned long long)atomic_load(&device(dev)->notification_watchdogs));
   lock_queue(device(dev));
   release_slabs_locked(device(dev));
   unlock_queue(device(dev));
   if (device(dev)->lost) p->lost = true;
   p->active = false;
   if (device(dev)->owns_physical) free(p);
   if (device(dev)->irq_event.ops) device(dev)->irq_event.ops->release(device(dev)->irq_event.owner);
   if (device(dev)->event.ops) device(dev)->event.ops->release(device(dev)->event.owner);
   mtx_destroy(&device(dev)->queue_mutex);
   mtx_destroy(&device(dev)->address_mutex);
   simple_mtx_destroy(&dev->mems_mutex); free(device(dev));
}
static const struct nvkmd_dev_ops device_ops = { .destroy = destroy_device, .alloc_mem = allocate_memory, .alloc_tiled_mem = allocate_tiled_memory, .alloc_va = allocate_address, .create_ctx = create_context };
/* Both Vulkan devices must dispatch into the very same retained hardware VM.
 * A consumer wrapper participates in its own queue's reference tracking. Only
 * the producer owns the backing and may eventually free the allocation. */
VkResult aluminos_nvk_import_window_memory(struct nvkmd_dev *dst, struct nvkmd_mem *src,
                                          struct nvkmd_mem **out)
{
   *out=NULL;
   if (!src || src->ops!=&memory_ops || dst->ops!=&device_ops ||
       device(src->dev)->owner!=device(dst)->owner || src->dev==dst ||
       !src->va || !(src->flags & NVKMD_MEM_VRAM) || memory(src)->scanout ||
       memory(src)->source)
      return VK_ERROR_INVALID_EXTERNAL_HANDLE;
   if (device(dst)->lost || device(src->dev)->lost) return VK_ERROR_DEVICE_LOST;
   struct native_memory *m=calloc(1,sizeof(*m));
   if (!m) return VK_ERROR_OUT_OF_HOST_MEMORY;
   nvkmd_mem_init(dst,&m->base,&memory_ops,src->flags,src->size_B,4096);
   m->allocation=memory(src)->allocation;
   m->slab_offset=memory(src)->slab_offset;
   m->tiled=memory(src)->tiled;
   m->address=*src->va;
   m->address.dev=dst;
   m->base.va=&m->address;
   m->source=nvkmd_mem_ref(src);
   simple_mtx_lock(&dst->mems_mutex);
   list_addtail(&m->base.link,&dst->mems);
   simple_mtx_unlock(&dst->mems_mutex);
   *out=&m->base;
   return VK_SUCCESS;
}
static VkResult create_device(struct nvkmd_pdev *pdev, struct vk_object_base *log, struct nvkmd_dev **out)
{
   *out = NULL; struct native_physical *p = (struct native_physical *)pdev;
   if (p->lost) return VK_ERROR_DEVICE_LOST;
   /* The borrowed owner currently provides one VM/queue, exclusively. */
   bool inactive = false;
   if (!atomic_compare_exchange_strong(&p->active, &inactive, true)) return VK_ERROR_INITIALIZATION_FAILED;
   if (p->lost) { p->active = false; return VK_ERROR_DEVICE_LOST; }
   struct native_device *d = calloc(1, sizeof(*d));
   if (!d) { p->active = false; return VK_ERROR_OUT_OF_HOST_MEMORY; }
   atomic_init(&d->lost, false); atomic_init(&d->contexts, 0);
   if (mtx_init(&d->address_mutex, mtx_plain) != thrd_success) {
      free(d); p->active = false; return VK_ERROR_OUT_OF_HOST_MEMORY;
   }
   if (mtx_init(&d->queue_mutex, mtx_plain) != thrd_success) {
      mtx_destroy(&d->address_mutex); free(d); p->active = false; return VK_ERROR_OUT_OF_HOST_MEMORY;
   }
   d->base.ops = &device_ops; d->base.pdev = pdev;
   d->base.va_start = 0x200000; d->base.va_end = UINT64_C(1) << 49;
   d->owner = p->owner; d->callbacks = p->callbacks;
   list_inithead(&d->views); list_inithead(&d->base.mems); simple_mtx_init(&d->base.mems_mutex, mtx_plain);
   if (d->callbacks.completion_event) {
      VkResult result=d->callbacks.completion_event(d->owner,0,&d->event);
      if (result!=VK_SUCCESS && result!=VK_ERROR_FEATURE_NOT_PRESENT) {
         simple_mtx_destroy(&d->base.mems_mutex);mtx_destroy(&d->queue_mutex);
         mtx_destroy(&d->address_mutex);free(d);p->active=false;return result;
      }
      if (result==VK_SUCCESS && (!d->event.owner || !d->event.ops)) abort();
   }
   atomic_init(&d->irq_stop,false);
   atomic_init(&d->notification_waits,0);atomic_init(&d->notification_watchdogs,0);
   if (d->event.ops && d->callbacks.service_irq) {
      VkResult result=d->callbacks.completion_event(d->owner,1,&d->irq_event);
      if (result!=VK_SUCCESS) {
         d->event.ops->release(d->event.owner);
         simple_mtx_destroy(&d->base.mems_mutex);mtx_destroy(&d->queue_mutex);
         mtx_destroy(&d->address_mutex);free(d);p->active=false;return result;
      }
      if (!d->irq_event.owner || !d->irq_event.ops)abort();
      if (thrd_create(&d->irq_worker,service_interrupts,d)!=thrd_success) {
         d->irq_event.ops->release(d->irq_event.owner);
         d->event.ops->release(d->event.owner);
         simple_mtx_destroy(&d->base.mems_mutex);mtx_destroy(&d->queue_mutex);
         mtx_destroy(&d->address_mutex);free(d);p->active=false;return VK_ERROR_OUT_OF_HOST_MEMORY;
      }
      d->irq_started=true;
   }
   *out = &d->base; return VK_SUCCESS;
}
static void destroy_physical(struct nvkmd_pdev *pdev)
{
   struct native_physical *p = (struct native_physical *)pdev;
   assert(!p->active); free(p);
}
static uint64_t get_vram_used(struct nvkmd_pdev *pdev)
{
   struct native_physical *p = (struct native_physical *)pdev;
   uint64_t total = 0, available = 0;
   if (p->lost || p->callbacks.memory_budget(p->owner, &total, &available) != VK_SUCCESS ||
       total != pdev->dev_info.vram_size_B || available > total) return pdev->dev_info.vram_size_B;
   return total - available;
}
static const struct nvkmd_pdev_ops physical_ops = { .destroy = destroy_physical, .create_dev = create_device, .get_vram_used = get_vram_used };
struct nvkmd_pdev *aluminos_nvk_physical_device(void *owner, const struct aluminos_nvk_memory_ops *ops, const struct aluminos_nvk_render_info *info)
{
   if (!info || !info->sm || info->sm > UINT8_MAX || !info->tpc_count || info->tpc_count > UINT16_MAX ||
       !info->mp_per_tpc || info->mp_per_tpc > UINT8_MAX || !info->max_warps_per_mp || info->max_warps_per_mp > UINT8_MAX ||
       !info->gpc_count || info->gpc_count > UINT8_MAX || !memchr(info->name, 0, sizeof(info->name))) return NULL;
   const struct aluminos_nvk_compression *compression=&info->compression;
   if (compression->mode>7 || compression->flags>31 || compression->reserved ||
       compression->ltc_count>256 || compression->lts_per_ltc>256 ||
       (compression->mode && (!compression->ltc_count || !compression->lts_per_ltc)) ||
       (compression->page_size ? (compression->page_shift<12 || compression->page_shift>30 ||
        compression->page_size!=(UINT32_C(1)<<compression->page_shift)) :
        (compression->mode || compression->page_shift))) return NULL;
   const struct aluminos_nvk_identity *id = &info->identity;
   if (!info->memory.physical || !info->memory.heap || info->memory.heap > info->memory.physical ||
       info->memory.free > info->memory.heap || info->memory.mappable > info->memory.physical || !info->native_heap || info->native_heap > info->memory.physical) return NULL;
   if (!id->chipset || id->chipset >= 0x1ff || !id->device_id || id->device_id >= UINT16_MAX ||
       id->revision > UINT8_MAX || id->domain > UINT16_MAX || id->bus > UINT8_MAX || id->device > 31 || id->function > 7)
      return NULL;
   for (unsigned i = 0; i < 6; i++)
      if (id->classes[i] > UINT16_MAX) return NULL;
   if (!owner || !ops || !ops->allocate || !ops->free || !ops->execute || !ops->allocate_va || !ops->bind_va || !ops->free_va || !ops->allocate_vram || !ops->memory_budget) return NULL;
   /* SM86's hardware carveout encodings; do not invent capabilities for
    * architectures whose native execution path has not been implemented. */
   if (info->sm != 86) return NULL;
   struct native_physical *p = calloc(1, sizeof(*p));
   if (!p) return NULL;
   atomic_init(&p->active, false); atomic_init(&p->lost, false);
   p->owner = owner; p->callbacks = *ops; p->base.ops = &physical_ops;
   p->compression=info->compression;
   /* Native callback implements owned raw-tag 64KiB allocation and scrub. */
   p->base.kmd_info.has_compression=ops->allocate_tiled && compression->mode==4 &&
      !(compression->flags&3) && compression->page_size==65536 && compression->page_shift==16;
   p->base.kmd_info.has_get_vram_used = true;
   p->base.bind_align_B = 4096;
   p->base.dev_info.type = NV_DEVICE_TYPE_DIS;
   p->base.dev_info.vram_size_B = info->native_heap;
   p->base.dev_info.chipset = id->chipset;
   p->base.dev_info.device_id = id->device_id;
   p->base.dev_info.pci.domain = id->domain;
   p->base.dev_info.pci.bus = id->bus;
   p->base.dev_info.pci.dev = id->device;
   p->base.dev_info.pci.func = id->function;
   p->base.dev_info.pci.revision_id = id->revision;
   snprintf(p->base.dev_info.chipset_name, sizeof(p->base.dev_info.chipset_name), "NV%03X", id->chipset);
   p->base.dev_info.cls_copy = id->classes[0];
   p->base.dev_info.cls_eng2d = id->classes[1];
   p->base.dev_info.cls_eng3d = id->classes[2];
   p->base.dev_info.cls_m2mf = id->classes[3];
   p->base.dev_info.cls_compute = id->classes[4];
   p->base.dev_info.cls_gpfifo = id->classes[5];
   uint32_t video_class = 0;
   if (ops->video_class && ops->video_begin && ops->video_poll && ops->video_class(owner, &video_class) == VK_SUCCESS) {
      uint32_t cls = video_class & 0xffff;
      p->base.dev_info.has_video = (cls == 0xc5b0 || cls == 0xc6b0 || cls == 0xc7b0 || cls == 0xc9b0) && (video_class >> 16) < 31;
   }
   p->base.dev_info.sm = info->sm;
   const uint16_t shared_kib[] = { 0, 8, 16, 32, 64, 100 };
   p->base.dev_info.sm_smem_size_count = ARRAY_SIZE(shared_kib);
   memcpy(p->base.dev_info.sm_smem_sizes_kB, shared_kib, sizeof(shared_kib));
   p->base.dev_info.max_smem_per_wg_kB = 100;
   p->base.dev_info.tpc_count = info->tpc_count;
   p->base.dev_info.mp_per_tpc = info->mp_per_tpc;
   p->base.dev_info.max_warps_per_mp = info->max_warps_per_mp;
   p->base.dev_info.gpc_count = info->gpc_count;
   memcpy(p->base.dev_info.device_name, info->name, sizeof(info->name));
   static const struct vk_sync_type *const sync_types[] = { &aluminos_nvk_sync_type, NULL };
   p->base.sync_types = sync_types;
   return &p->base;
}

struct nvkmd_dev *aluminos_nvk_memory_device(void *owner, const struct aluminos_nvk_memory_ops *ops, const struct aluminos_nvk_render_info *info)
{
   struct nvkmd_pdev *p = aluminos_nvk_physical_device(owner, ops, info);
   if (!p) return NULL;
   struct nvkmd_dev *d = NULL;
   if (create_device(p, NULL, &d) != VK_SUCCESS) { destroy_physical(p); return NULL; }
   device(d)->owns_physical = true; return d;
}

static bool submit_copy(struct nvkmd_ctx *ctx, struct nvkmd_mem *commands,
                        uint64_t command_address, uint64_t source, uint64_t destination, uint32_t size)
{
   volatile uint32_t *words = commands->map;
   words[0] = 0x20088100; words[1] = source >> 32; words[2] = source;
   words[3] = destination >> 32; words[4] = destination;
   words[5] = size; words[6] = size; words[7] = size; words[8] = 1;
   words[9] = 0x200180c0; words[10] = 0x386;
   struct nvkmd_ctx_exec exec = { .addr = command_address, .size_B = 44 };
   return nvkmd_ctx_exec(ctx, NULL, 1, &exec) == VK_SUCCESS;
}
static bool alias_copy(struct nvkmd_ctx *ctx, struct nvkmd_mem *commands,
                       uint64_t command_address, uint64_t source, uint32_t expected)
{
   volatile uint32_t *words = commands->map;
   words[128] = 0xa5a5a5a5;
   return submit_copy(ctx, commands, command_address, source, commands->va->addr + 512, 4) && words[128] == expected;
}

static bool qualify_vram(struct nvkmd_dev *dev, struct nvkmd_ctx *ctx)
{
   struct nvkmd_mem *commands = NULL, *local = NULL;
   struct nvkmd_va *va = NULL; bool ok = false;
   if (nvkmd_dev_alloc_mapped_mem(dev, NULL, 4096, 4096, NVKMD_MEM_GART, NVKMD_MEM_MAP_RDWR, &commands) != VK_SUCCESS) return false;
   volatile uint32_t *words = commands->map;
   for (unsigned pass = 0; pass < 2; pass++) {
      enum nvkmd_mem_flags flags = pass ? NVKMD_MEM_LOCAL : NVKMD_MEM_VRAM;
      if (nvkmd_dev_alloc_mem(dev, NULL, 65536, 65536, flags, &local) != VK_SUCCESS) goto finish;
      void *map = NULL;
      if (local->flags != NVKMD_MEM_VRAM || local->va->flags & NVKMD_VA_GART ||
          nvkmd_mem_map(local, NULL, NVKMD_MEM_MAP_RDWR, NULL, &map) != VK_ERROR_MEMORY_MAP_FAILED ||
          map || local->map_cnt || local->map) goto finish;
      if (nvkmd_dev_alloc_va(dev, NULL, 0, 0, 65536, 65536, 0, &va) != VK_SUCCESS ||
          nvkmd_va_bind_mem(va, NULL, 0, local, 0, 65536) != VK_SUCCESS) goto finish;
      for (unsigned i = 0; i < 128; i++) { words[256+i] = 0x76540000 + i + pass; words[512+i] = 0xa5a5a5a5; }
      words[256] = 0x80000040; /* resident immediate NOP */
      if (!submit_copy(ctx, commands, commands->va->addr, commands->va->addr+1024, local->va->addr, 512)) goto finish;
      struct nvkmd_ctx_exec exec = { .addr = local->va->addr, .size_B = 4 };
      if (nvkmd_ctx_exec(ctx, NULL, 1, &exec) != VK_SUCCESS) goto finish;
      /* The bound VA alone keeps the VRAM object alive after client release. */
      nvkmd_mem_unref(local); local = NULL;
      exec.addr = va->addr;
      if (nvkmd_ctx_exec(ctx, NULL, 1, &exec) != VK_SUCCESS ||
          !submit_copy(ctx, commands, commands->va->addr, va->addr, commands->va->addr+2048, 512)) goto finish;
      for (unsigned i = 0; i < 128; i++) if (words[512+i] != words[256+i]) goto finish;
      nvkmd_va_free(va); va = NULL;
   }
   /* LOCAL mapping must report its actual placement and coherence contract. */
   if (nvkmd_dev_alloc_mapped_mem(dev, NULL, 4096, 4096, NVKMD_MEM_LOCAL, NVKMD_MEM_MAP_RDWR, &local) != VK_SUCCESS) goto finish;
   ok = local->map != NULL &&
      ((local->flags == (NVKMD_MEM_VRAM|NVKMD_MEM_CAN_MAP)) ||
       (local->flags == (NVKMD_MEM_GART|NVKMD_MEM_CAN_MAP|NVKMD_MEM_COHERENT)));
   if (ok) {
      volatile uint32_t *mapped = local->map;
      mapped[0] = 0x80000040;
      mapped[1] = 0x2b719a43;
      nvkmd_mem_sync_map_to_gpu(local, 0, local->size_B);
      struct nvkmd_ctx_exec exec = { .addr=local->va->addr, .size_B=4 };
      ok = nvkmd_ctx_exec(ctx,NULL,1,&exec)==VK_SUCCESS &&
           alias_copy(ctx,commands,commands->va->addr,local->va->addr+4,0x2b719a43);
   }
   nvkmd_mem_unmap(local, 0);
finish:
   if (va) nvkmd_va_free(va);
   if (local) nvkmd_mem_unref(local);
   nvkmd_mem_unmap(commands, 0); nvkmd_mem_unref(commands);
   return ok && !device(dev)->lost && list_is_empty(&dev->mems) && list_is_empty(&device(dev)->views);
}
/* Exercise the common Mesa failure path with a deterministic map failure.
 * Keep the object in the fixture until inspection, so an incorrect direct
 * free reports a failed invariant rather than a use-after-free in the test. */
struct map_failure_fixture {
   struct nvkmd_dev dev;
   struct nvkmd_mem mem;
   struct nvkmd_va va;
   bool fail_map, freed_unlinked;
   unsigned frees;
   uint32_t storage;
};
static VkResult fixture_map(struct nvkmd_mem *mem, struct vk_object_base *log,
                            enum nvkmd_mem_map_flags flags, void *fixed, void **out)
{
   struct map_failure_fixture *f = (void *)mem->dev;
   if (f->fail_map) return VK_ERROR_MEMORY_MAP_FAILED;
   *out = &f->storage; return VK_SUCCESS;
}
static void fixture_unmap(struct nvkmd_mem *mem, enum nvkmd_mem_map_flags flags, void *map) {}
static void fixture_free(struct nvkmd_mem *mem)
{
   struct map_failure_fixture *f = (void *)mem->dev;
   f->frees++;
   f->freed_unlinked = list_is_empty(&f->dev.mems) && mem->refcnt == 0 && mem->map_cnt == 0 && !mem->map;
   simple_mtx_destroy(&mem->map_mutex);
}
static VkResult fixture_allocate(struct nvkmd_dev *dev, struct vk_object_base *log,
                                 uint64_t size, uint64_t alignment, enum nvkmd_mem_flags flags,
                                 struct nvkmd_mem **out)
{
   static const struct nvkmd_mem_ops ops = { .map = fixture_map, .unmap = fixture_unmap, .free = fixture_free };
   struct map_failure_fixture *f = (void *)dev;
   nvkmd_mem_init(dev, &f->mem, &ops, flags, size, 4096);
   f->va = (struct nvkmd_va) { .addr = 0x10000, .size_B = size };
   f->mem.va = &f->va; *out = &f->mem; return VK_SUCCESS;
}
struct tiled_fixture {
   struct native_device device;
   unsigned calls, frees;
   bool malformed, reject;
   uint64_t size, alignment;
   uint8_t kind;
   uint16_t tile_mode;
};
static VkResult fixture_tiled_allocate(void *owner, uint64_t size, uint64_t alignment,
   uint8_t kind, uint16_t tile_mode, struct aluminos_nvk_memory *out)
{
   struct tiled_fixture *f=owner;
   f->calls++; f->size=size; f->alignment=alignment; f->kind=kind; f->tile_mode=tile_mode;
   if (f->reject) return VK_ERROR_OUT_OF_DEVICE_MEMORY;
   *out=(struct aluminos_nvk_memory){.id=7,.va=0x200000,.size=size-(f->malformed?1:0)};
   return VK_SUCCESS;
}
static VkResult fixture_tiled_free(void *owner, uint64_t id)
{
   struct tiled_fixture *f=owner;
   if (id!=7) return VK_ERROR_UNKNOWN;
   f->frees++;return VK_SUCCESS;
}
static bool qualify_tiled_callback(void)
{
   struct tiled_fixture f={0};
   struct native_device *d=&f.device;
   d->base.va_start=0x200000;d->base.va_end=UINT64_C(1)<<49;
   d->owner=&f;d->callbacks.allocate_tiled=fixture_tiled_allocate;d->callbacks.free=fixture_tiled_free;
   if (mtx_init(&d->queue_mutex,mtx_plain)!=thrd_success) return false;
   struct nvkmd_mem *m=NULL;
   bool ok=allocate_tiled_memory(&d->base,NULL,65537,4096,8,0x550,NVKMD_MEM_VRAM,&m)==VK_SUCCESS;
   ok &= m && f.calls==1 && f.size==131072 && f.alignment==65536 && f.kind==8 && f.tile_mode==0x550;
   if (m) {
      void *cpu=NULL;
      struct nvkmd_va alias={.ops=&address_ops,.dev=&d->base,.addr=0x400000,.size_B=65536};
      ok &= m->size_B==65537 && m->va->pte_kind==8 && m->va->size_B==65537;
      ok &= map_memory(m,NULL,NVKMD_MEM_MAP_RDWR,NULL,&cpu)==VK_ERROR_MEMORY_MAP_FAILED;
      ok &= !valid_bind(&d->base,&alias,0,m,0,4096);
      free_memory(m);m=NULL;
   }
   ok &= f.frees==1;
   ok &= allocate_tiled_memory(&d->base,NULL,65536,65536,8,0,NVKMD_MEM_GART,&m)==VK_ERROR_FEATURE_NOT_PRESENT && !m && f.calls==1;
   ok &= allocate_tiled_memory(&d->base,NULL,UINT64_MAX,65536,8,0,NVKMD_MEM_VRAM,&m)==VK_ERROR_OUT_OF_DEVICE_MEMORY && !m && f.calls==1;
   ok &= allocate_tiled_memory(&d->base,NULL,65536,65536,7,0,NVKMD_MEM_VRAM,&m)==VK_ERROR_FEATURE_NOT_PRESENT && !m && f.calls==1;
   f.reject=true;
   ok &= allocate_tiled_memory(&d->base,NULL,65536,65536,8,0,NVKMD_MEM_VRAM,&m)==VK_ERROR_OUT_OF_DEVICE_MEMORY && !m && f.calls==2 && f.frees==1 && !d->lost;
   f.reject=false;f.malformed=true;
   ok &= allocate_tiled_memory(&d->base,NULL,65536,65536,8,0,NVKMD_MEM_VRAM,&m)==VK_ERROR_DEVICE_LOST && !m && f.calls==3 && f.frees==2 && d->lost;
   mtx_destroy(&d->queue_mutex);return ok;
}

/* Fake owner checks selection, fallback, malformed output and lifetime. */
struct cpu_vram_fixture {
   struct native_device device;
   unsigned cpu_calls, gart_calls, vram_calls, frees;
   VkResult cpu_result;
   bool malformed;
   uint8_t storage[4096];
};
static VkResult fixture_cpu_vram(void *owner, uint64_t size, uint64_t align, struct aluminos_nvk_memory *out)
{
   struct cpu_vram_fixture *f=owner; f->cpu_calls++;
   if (f->cpu_result != VK_SUCCESS) return f->cpu_result;
   *out=(struct aluminos_nvk_memory){.id=11,.va=f->malformed ? 0x200001 : 0x200000,
      .size=size,.cpu=f->storage};
   return VK_SUCCESS;
}
static VkResult fixture_cpu_gart(void *owner, uint64_t size, uint64_t align, struct aluminos_nvk_memory *out)
{
   struct cpu_vram_fixture *f=owner; f->gart_calls++;
   *out=(struct aluminos_nvk_memory){.id=12,.va=0x300000,.size=size,.cpu=f->storage};
   return VK_SUCCESS;
}
static VkResult fixture_cpu_unmapped(void *owner, uint64_t size, uint64_t align, struct aluminos_nvk_memory *out)
{
   struct cpu_vram_fixture *f=owner; f->vram_calls++;
   *out=(struct aluminos_nvk_memory){.id=13,.va=0x400000,.size=size};
   return VK_SUCCESS;
}
static VkResult fixture_cpu_free(void *owner, uint64_t id)
{
   struct cpu_vram_fixture *f=owner;
   if (id < 11 || id > 13) return VK_ERROR_UNKNOWN;
   f->frees++; return VK_SUCCESS;
}
static bool qualify_cpu_vram_callback(void)
{
   struct cpu_vram_fixture f={0}; struct native_device *d=&f.device;
   d->base.va_start=0x100000; d->base.va_end=0x800000; d->owner=&f;
   d->callbacks.allocate_cpu_vram=fixture_cpu_vram;
   d->callbacks.allocate=fixture_cpu_gart;
   d->callbacks.allocate_vram=fixture_cpu_unmapped;
   d->callbacks.free=fixture_cpu_free;
   if (mtx_init(&d->queue_mutex,mtx_plain)!=thrd_success) return false;
   struct nvkmd_mem *m=NULL; void *map=NULL;
   bool ok=allocate_memory_idle(&d->base,NULL,4096,4096,NVKMD_MEM_LOCAL|NVKMD_MEM_CAN_MAP,&m)==VK_SUCCESS;
   ok &= m && m->flags==(NVKMD_MEM_VRAM|NVKMD_MEM_CAN_MAP) &&
      !(m->va->flags & NVKMD_VA_GART) && f.cpu_calls==1 && !f.gart_calls;
   if (m) {ok &= map_memory(m,NULL,NVKMD_MEM_MAP_RDWR,NULL,&map)==VK_SUCCESS && map==f.storage;
      free_memory(m); m=NULL;}
   ok &= f.frees==1;
   f.cpu_result=VK_ERROR_OUT_OF_DEVICE_MEMORY;
   ok &= allocate_memory_idle(&d->base,NULL,4096,4096,NVKMD_MEM_LOCAL|NVKMD_MEM_CAN_MAP,&m)==VK_SUCCESS;
   ok &= m && m->flags==(NVKMD_MEM_GART|NVKMD_MEM_CAN_MAP|NVKMD_MEM_COHERENT) && f.gart_calls==1;
   if (m) {free_memory(m);m=NULL;}
   ok &= allocate_memory_idle(&d->base,NULL,4096,4096,NVKMD_MEM_VRAM|NVKMD_MEM_CAN_MAP,&m)==VK_ERROR_FEATURE_NOT_PRESENT && !m && f.gart_calls==1;
   f.cpu_result=VK_ERROR_DEVICE_LOST;
   ok &= allocate_memory_idle(&d->base,NULL,4096,4096,NVKMD_MEM_LOCAL|NVKMD_MEM_CAN_MAP,&m)==VK_ERROR_DEVICE_LOST && !m && d->lost && f.gart_calls==1;
   d->lost=false;
   f.cpu_result=VK_SUCCESS; f.malformed=true;
   ok &= allocate_memory_idle(&d->base,NULL,4096,4096,NVKMD_MEM_LOCAL|NVKMD_MEM_CAN_MAP,&m)==VK_ERROR_DEVICE_LOST && !m && d->lost && f.frees==3;
   mtx_destroy(&d->queue_mutex);
   return ok;
}
static bool qualify_map_failure(void)
{
   static const struct nvkmd_dev_ops ops = { .alloc_mem = fixture_allocate };
   struct map_failure_fixture f = { .dev.ops = &ops, .fail_map = true };
   list_inithead(&f.dev.mems); simple_mtx_init(&f.dev.mems_mutex, mtx_plain);
   struct nvkmd_mem *out = NULL;
   VkResult result = nvkmd_dev_alloc_mapped_mem(&f.dev, NULL, 4096, 4096, NVKMD_MEM_GART, NVKMD_MEM_MAP_RDWR, &out);
   bool ok = result == VK_ERROR_MEMORY_MAP_FAILED && !out && f.frees == 1 && f.freed_unlinked;
   /* Do not traverse a dangling list if the regression is present. */
   if (ok) {
      struct nvkmd_mem *found = nvkmd_dev_lookup_mem_by_va(&f.dev, 0x10000, NULL);
      ok = found == NULL;
      if (found) nvkmd_mem_unref(found);
      f.fail_map = false;
      result = nvkmd_dev_alloc_mapped_mem(&f.dev, NULL, 4096, 4096, NVKMD_MEM_GART, NVKMD_MEM_MAP_RDWR, &out);
      ok &= result == VK_SUCCESS && out == &f.mem && out->map == &f.storage && out->map_cnt == 1;
      if (result == VK_SUCCESS) {
         nvkmd_mem_unmap(out, 0); nvkmd_mem_unref(out);
      }
      ok &= f.frees == 2 && f.freed_unlinked;
   }
   simple_mtx_destroy(&f.dev.mems_mutex); return ok;
}

static bool qualify_addresses(struct nvkmd_dev *dev, struct nvkmd_ctx *ctx)
{
   struct nvkmd_mem *a = NULL, *b = NULL, *commands = NULL;
   struct nvkmd_va *va = NULL; struct nvkmd_ctx *bind = NULL; bool ok = false;
   enum nvkmd_mem_flags flags = NVKMD_MEM_GART | NVKMD_MEM_CAN_MAP | NVKMD_MEM_COHERENT;
   if (nvkmd_dev_alloc_mapped_mem(dev, NULL, 8192, 4096, flags, NVKMD_MEM_MAP_RDWR, &a) != VK_SUCCESS ||
       nvkmd_dev_alloc_mapped_mem(dev, NULL, 4096, 4096, flags, NVKMD_MEM_MAP_RDWR, &b) != VK_SUCCESS ||
       nvkmd_dev_alloc_mapped_mem(dev, NULL, 4096, 4096, flags, NVKMD_MEM_MAP_RDWR, &commands) != VK_SUCCESS ||
       nvkmd_dev_alloc_va(dev, NULL, NVKMD_VA_GART, 0, 12288, 65536, 0, &va) != VK_SUCCESS ||
       nvkmd_dev_create_ctx(dev, NULL, NVKMD_ENGINE_BIND, &bind) != VK_SUCCESS) goto finish;
   ((volatile uint32_t *)a->map)[0] = 0x11112222;
   ((volatile uint32_t *)a->map)[1024] = 0x33334444;
   ((volatile uint32_t *)b->map)[0] = 0x55556666;
   if (nvkmd_va_bind_mem(va, NULL, 0, a, 0, 8192) != VK_SUCCESS ||
       nvkmd_va_bind_mem(va, NULL, 8192, commands, 0, 4096) != VK_SUCCESS) goto finish;
   struct nvkmd_ctx_bind changes[2] = {
      { .op = NVKMD_BIND_OP_BIND, .va = va, .va_offset_B = 4096, .mem = b, .range_B = 4096 },
      { .op = NVKMD_BIND_OP_BIND, .va = va, .va_offset_B = 12288, .mem = b, .range_B = 4096 },
   };
   if (nvkmd_ctx_bind(bind, NULL, 2, changes) != VK_ERROR_UNKNOWN || a->refcnt != 2 || b->refcnt != 1 ||
       !alias_copy(ctx, commands, va->addr + 8192, va->addr + 4096, 0x33334444)) goto finish;
   if (nvkmd_ctx_bind(bind, NULL, 1, changes) != VK_SUCCESS || b->refcnt != 2 ||
       !alias_copy(ctx, commands, va->addr + 8192, va->addr, 0x11112222) ||
       !alias_copy(ctx, commands, va->addr + 8192, va->addr + 4096, 0x55556666)) goto finish;
   changes[0].op = NVKMD_BIND_OP_UNBIND; changes[0].mem = NULL;
   if (nvkmd_ctx_bind(bind, NULL, 1, changes) != VK_SUCCESS || b->refcnt != 1) goto finish;
   struct nvkmd_ctx_exec hole = { .addr = va->addr + 4096, .size_B = 4 };
   if (nvkmd_ctx_exec(ctx, NULL, 1, &hole) != VK_ERROR_UNKNOWN ||
       nvkmd_va_bind_mem(va, NULL, 4096, a, 4096, 4096) != VK_SUCCESS ||
       !alias_copy(ctx, commands, va->addr + 8192, va->addr + 4096, 0x33334444)) goto finish;
   nvkmd_mem_unmap(b, 0); nvkmd_mem_unref(b); b = NULL;
   uint64_t address = va->addr;
   nvkmd_va_free(va); va = NULL;
   if (a->refcnt != 1 || commands->refcnt != 1 ||
       nvkmd_dev_alloc_va(dev, NULL, NVKMD_VA_GART | NVKMD_VA_ALLOC_FIXED, 0, 12288, 65536, address, &va) != VK_SUCCESS ||
       va->addr != address || nvkmd_va_bind_mem(va, NULL, 0, a, 4096, 4096) != VK_SUCCESS ||
       nvkmd_va_bind_mem(va, NULL, 8192, commands, 0, 4096) != VK_SUCCESS) goto finish;
   /* Drop the caller's memory reference: the VA must retain live GPU backing. */
   nvkmd_mem_unmap(a, 0); nvkmd_mem_unref(a); a = NULL;
   if (!alias_copy(ctx, commands, va->addr + 8192, va->addr, 0x33334444)) goto finish;
   nvkmd_mem_unmap(commands, 0); nvkmd_mem_unref(commands); commands = NULL;
   nvkmd_va_free(va); va = NULL;
   ok = !device(dev)->lost && list_is_empty(&dev->mems) && list_is_empty(&device(dev)->views);
finish:
   if (va) nvkmd_va_free(va);
   if (a) { nvkmd_mem_unmap(a, 0); nvkmd_mem_unref(a); }
   if (b) { nvkmd_mem_unmap(b, 0); nvkmd_mem_unref(b); }
   if (commands) { nvkmd_mem_unmap(commands, 0); nvkmd_mem_unref(commands); }
   if (bind) nvkmd_ctx_destroy(bind);
   return ok;
}

struct creation_worker {struct nvkmd_pdev *physical; atomic_uint *attempted; atomic_bool *release; VkResult result;};
static int exercise_creation(void *ptr)
{
   struct creation_worker *w = ptr; struct nvkmd_dev *dev = NULL;
   w->result = nvkmd_pdev_create_dev(w->physical, NULL, &dev);
   atomic_fetch_add(w->attempted, 1);
   while (!atomic_load(w->release)) thrd_yield();
   if (dev) nvkmd_dev_destroy(dev);
   return 0;
}
static bool qualify_device_creation(struct nvkmd_pdev *physical)
{
   atomic_uint attempted = 0; atomic_bool release = false;
   struct creation_worker workers[3]; thrd_t threads[3]; unsigned started = 0;
   bool ok = true;
   for (; started < 3; started++) {
      workers[started] = (struct creation_worker) {.physical=physical,.attempted=&attempted,.release=&release};
      if (thrd_create(&threads[started], exercise_creation, &workers[started]) != thrd_success) {ok=false; break;}
   }
   uint64_t deadline = os_time_get_nano() + UINT64_C(1000000000);
   while (atomic_load(&attempted) < started && (uint64_t)os_time_get_nano() < deadline) thrd_yield();
   ok &= atomic_load(&attempted) == started;
   atomic_store(&release, true);
   unsigned accepted = 0;
   for (unsigned i = 0; i < started; i++) {
      int result;
      if (thrd_join(threads[i], &result) != thrd_success) abort();
      accepted += workers[i].result == VK_SUCCESS;
      ok &= workers[i].result == VK_SUCCESS || workers[i].result == VK_ERROR_INITIALIZATION_FAILED;
   }
   return ok && accepted == 1 && !((struct native_physical *)physical)->active;
}

static bool qualify_physical(void *owner, const struct aluminos_nvk_memory_ops *ops, const struct aluminos_nvk_render_info *info)
{
   struct nvkmd_pdev *p = aluminos_nvk_physical_device(owner, ops, info);
   if (!p) return false;
   bool ok = qualify_device_creation(p) && p->kmd_info.has_get_vram_used && p->dev_info.vram_size_B == info->native_heap;
   uint64_t baseline = nvkmd_pdev_get_vram_used(p);
   for (unsigned generation = 0; generation < 2 && ok; generation++) {
      struct nvkmd_dev *d = NULL, *duplicate = NULL;
      if (nvkmd_pdev_create_dev(p, NULL, &d) != VK_SUCCESS) { ok = false; break; }
      ok &= d->pdev == p && nvkmd_pdev_create_dev(p, NULL, &duplicate) == VK_ERROR_INITIALIZATION_FAILED && duplicate == NULL;
      struct nvkmd_mem *m = NULL;
      if (nvkmd_dev_alloc_mem(d, NULL, 65536, 65536, NVKMD_MEM_VRAM, &m) != VK_SUCCESS) ok = false;
      else {
         ok &= nvkmd_pdev_get_vram_used(p) == baseline + 65536;
         nvkmd_mem_unref(m);
         ok &= nvkmd_pdev_get_vram_used(p) == baseline;
      }
      nvkmd_dev_destroy(d);
      ok &= p->dev_info.vram_size_B == info->native_heap;
   }
   nvkmd_pdev_destroy(p); return ok;
}

struct metadata_worker {
   struct nvkmd_dev *dev;
   struct vk_sync *dependency;
   atomic_uint *ready;
   atomic_bool *go, *waiting;
   unsigned index, completed;
};
static int exercise_metadata(void *ptr)
{
   struct metadata_worker *w = ptr;
   atomic_fetch_add(w->ready, 1);
   while (!atomic_load(w->go)) thrd_yield();
   struct nvkmd_ctx *ctx = NULL;
   if (nvkmd_dev_create_ctx(w->dev, NULL, NVKMD_ENGINE_COPY | NVKMD_ENGINE_BIND, &ctx) != VK_SUCCESS) return 1;
   bool all = true;
   if (w->index == 0) {
      atomic_store(w->waiting, true);
      struct vk_sync_wait wait = {.sync=w->dependency,.wait_value=1,.stage_mask=~(VkPipelineStageFlags2)0};
      all = nvkmd_ctx_wait(ctx, NULL, 1, &wait) == VK_SUCCESS;
   }
   if (w->index == 1) {
      uint64_t deadline = os_time_get_nano() + UINT64_C(1000000000);
      while (!atomic_load(w->waiting) && (uint64_t)os_time_get_nano() < deadline) thrd_yield();
      all &= atomic_load(w->waiting);
      thrd_yield();
   }
   for (unsigned i = 0; i < 4 && all; i++) {
      struct nvkmd_mem *a = NULL, *b = NULL, *cmd = NULL;
      struct nvkmd_va *va = NULL;
      bool ok = false;
      const enum nvkmd_mem_flags flags = NVKMD_MEM_GART | NVKMD_MEM_CAN_MAP | NVKMD_MEM_COHERENT;
      uint32_t value = 0xa0000000 + w->index * 256 + i * 4;
      if (nvkmd_dev_alloc_mapped_mem(w->dev, NULL, 8192, 4096, flags, NVKMD_MEM_MAP_RDWR, &a) != VK_SUCCESS ||
          nvkmd_dev_alloc_mapped_mem(w->dev, NULL, 4096, 4096, flags, NVKMD_MEM_MAP_RDWR, &b) != VK_SUCCESS ||
          nvkmd_dev_alloc_mapped_mem(w->dev, NULL, 4096, 4096, flags, NVKMD_MEM_MAP_RDWR, &cmd) != VK_SUCCESS ||
          nvkmd_dev_alloc_va(w->dev, NULL, NVKMD_VA_GART, 0, 12288, 4096, 0, &va) != VK_SUCCESS) goto cleanup;
      ((volatile uint32_t *)a->map)[0] = value;
      ((volatile uint32_t *)a->map)[1024] = value + 1;
      ((volatile uint32_t *)b->map)[0] = value + 2;
      if (nvkmd_va_bind_mem(va, NULL, 0, a, 0, 8192) != VK_SUCCESS ||
          nvkmd_va_bind_mem(va, NULL, 8192, cmd, 0, 4096) != VK_SUCCESS) goto cleanup;
      thrd_yield();
      if (!alias_copy(ctx, cmd, va->addr + 8192, va->addr, value)) goto cleanup;
      struct nvkmd_ctx_bind change = {.op=NVKMD_BIND_OP_BIND,.va=va,.va_offset_B=4096,.mem=b,.range_B=4096};
      if (nvkmd_ctx_bind(ctx, NULL, 1, &change) != VK_SUCCESS) goto cleanup;
      nvkmd_mem_unmap(b, 0); nvkmd_mem_unref(b); b = NULL;
      thrd_yield();
      if (!alias_copy(ctx, cmd, va->addr + 8192, va->addr + 4096, value + 2) ||
          nvkmd_va_bind_mem(va, NULL, 4096, a, 4096, 4096) != VK_SUCCESS) goto cleanup;
      nvkmd_mem_unmap(a, 0); nvkmd_mem_unref(a); a = NULL;
      thrd_yield();
      ok = alias_copy(ctx, cmd, va->addr + 8192, va->addr + 4096, value + 1);
cleanup:
      if (va) nvkmd_va_free(va);
      if (cmd) { nvkmd_mem_unmap(cmd, 0); nvkmd_mem_unref(cmd); }
      if (b) { nvkmd_mem_unmap(b, 0); nvkmd_mem_unref(b); }
      if (a) { nvkmd_mem_unmap(a, 0); nvkmd_mem_unref(a); }
      all &= ok;
      if (all) w->completed++;
      if (w->index == 1 && i == 0 && all) {
         struct vk_sync_signal signal = {.sync=w->dependency,.signal_value=1};
         all = nvkmd_ctx_signal(ctx, NULL, 1, &signal) == VK_SUCCESS;
      }
   }
   nvkmd_ctx_destroy(ctx);
   return all ? 0 : 1;
}
static bool qualify_metadata_concurrency(struct nvkmd_dev *dev)
{
   struct vk_sync *dependency = calloc(1, aluminos_nvk_sync_type.size);
   if (!dependency) return false;
   if (vk_sync_init(NULL, dependency, &aluminos_nvk_sync_type, VK_SYNC_IS_TIMELINE, 0) != VK_SUCCESS) { free(dependency); return false; }
   atomic_uint ready = 0; atomic_bool go = false, waiting = false;
   struct metadata_worker workers[3]; thrd_t threads[3];
   unsigned started = 0; bool ok = true;
   for (; started < 3; started++) {
      workers[started] = (struct metadata_worker) {.dev=dev,.dependency=dependency,.ready=&ready,.go=&go,.waiting=&waiting,.index=started};
      if (thrd_create(&threads[started], exercise_metadata, &workers[started]) != thrd_success) { ok=false; break; }
   }
   uint64_t deadline = os_time_get_nano() + UINT64_C(1000000000);
   while (atomic_load(&ready) < started && (uint64_t)os_time_get_nano() < deadline) thrd_yield();
   ok &= atomic_load(&ready) == started;
   atomic_store(&go, true);
   for (unsigned i = 0; i < started; i++) {
      int result = 1;
      if (thrd_join(threads[i], &result) != thrd_success) abort();
      ok &= result == 0 && workers[i].completed == 4;
   }
   vk_sync_finish(NULL, dependency); free(dependency);
   ok &= !device(dev)->lost && device(dev)->contexts == 0 && list_is_empty(&dev->mems) && list_is_empty(&device(dev)->views);
   if (ok) fprintf(stderr, "AluminOS: MESA metadata-concurrency workers=3 alias-copies=36 dependency=verified reclaimed=1\n");
   return ok;
}

/* Exercise terminal synchronization failures on separate native devices. No
 * malformed GPU commands or physical faults are injected into the real owner. */
static bool qualify_context_loss(void *owner, const struct aluminos_nvk_memory_ops *ops,
                                 const struct aluminos_nvk_render_info *info)
{
   for (unsigned mode = 0; mode < 3; mode++) {
      struct nvkmd_dev *dev = aluminos_nvk_memory_device(owner, ops, info);
      if (!dev) return false;
      struct nvkmd_ctx *ctx = NULL;
      struct vk_sync *a = calloc(1, aluminos_nvk_sync_type.size), *b = calloc(1, aluminos_nvk_sync_type.size);
      struct vk_device *lost = calloc(1, sizeof(*lost));
      bool initialized_a = false, initialized_b = false, ok = false;
      if (!a || !b || !lost || create_context(dev, NULL, NVKMD_ENGINE_3D, &ctx) != VK_SUCCESS) goto finish;
      if (vk_sync_init(NULL, a, &aluminos_nvk_sync_type, VK_SYNC_IS_TIMELINE, 7) != VK_SUCCESS) goto finish;
      initialized_a = true;
      if (vk_sync_init(NULL, b, &aluminos_nvk_sync_type, VK_SYNC_IS_TIMELINE, 7) != VK_SUCCESS) goto finish;
      initialized_b = true;
      if (mode == 0) {
         struct vk_sync_signal signals[2] = {{.sync=a,.signal_value=8}, {.sync=b,.signal_value=6}};
         ok = context_signal(ctx, NULL, 2, signals) == VK_ERROR_DEVICE_LOST;
         uint64_t value = 0;
         ok &= vk_sync_get_value(NULL, a, &value) == VK_SUCCESS && value == 8;
         ok &= vk_sync_get_value(NULL, b, &value) == VK_SUCCESS && value == 7;
      } else {
         struct vk_object_base log = {.device=lost};
         if (mode == 1) p_atomic_inc(&lost->_lost.lost);
         struct vk_sync_wait wait = {.sync=a,.wait_value=8,.stage_mask=~(VkPipelineStageFlags2)0};
         uint64_t start = os_time_get_nano();
         ok = context_wait(ctx, &log, 1, &wait) == VK_ERROR_DEVICE_LOST;
         uint64_t elapsed = (uint64_t)os_time_get_nano() - start;
         ok &= elapsed < UINT64_C(4000000000);
         if (mode == 2) ok &= elapsed >= UINT64_C(2000000000);
      }
      // Even empty subsequent operations must fail; a timeout must not turn
      // into success merely because a later batch has no waits or pushes.
      ok &= context_exec(ctx, NULL, 0, NULL) == VK_ERROR_DEVICE_LOST;
      ok &= context_wait(ctx, NULL, 0, NULL) == VK_ERROR_DEVICE_LOST;
      ok &= context_signal(ctx, NULL, 0, NULL) == VK_ERROR_DEVICE_LOST;
      ok &= context_bind(ctx, NULL, 0, NULL) == VK_ERROR_DEVICE_LOST;
      ok &= context_sync(ctx, NULL) == VK_ERROR_DEVICE_LOST;
      struct nvkmd_mem *memory = NULL;
      ok &= allocate_memory(dev, NULL, 4096, 4096, NVKMD_MEM_GART, &memory) == VK_ERROR_DEVICE_LOST && !memory;
finish:
      if (initialized_b) vk_sync_finish(NULL, b);
      if (initialized_a) vk_sync_finish(NULL, a);
      free(b); free(a); free(lost);
      if (ctx) nvkmd_ctx_destroy(ctx);
      dev->ops->destroy(dev);
      if (!ok) return false;
   }
   fprintf(stderr, "AluminOS: MESA context-loss=wait-device-lost,wait-timeout,partial-signal terminal=verified\n");
   return true;
}

/* A signal-only submission on another context must retain its predecessor's
 * receipt, even though it emits no new GPU commands. */
static bool qualify_ordered_signal(struct nvkmd_ctx *producer,struct nvkmd_ctx *consumer)
{
   struct native_device *d=device(producer->dev);
   struct vk_sync *first=calloc(1,aluminos_nvk_sync_type.size),*second=calloc(1,aluminos_nvk_sync_type.size);
   bool a=false,b=false,ok=false;
   if (!first || !second) goto done;
   if (vk_sync_init(NULL,first,&aluminos_nvk_sync_type,0,0)!=VK_SUCCESS) goto done;
   a=true;
   if (vk_sync_init(NULL,second,&aluminos_nvk_sync_type,0,0)!=VK_SUCCESS) goto done;
   b=true;
   uint64_t receipt=((struct native_context *)producer)->last_serial,forwarded=0;
   struct vk_sync_signal signal={.sync=first};
   struct vk_sync_wait wait={.sync=first,.stage_mask=~(VkPipelineStageFlags2)0};
   if (context_signal(producer,NULL,1,&signal)!=VK_SUCCESS || context_wait(consumer,NULL,1,&wait)!=VK_SUCCESS) goto done;
   signal.sync=second;
   if (context_signal(consumer,NULL,1,&signal)!=VK_SUCCESS) goto done;
   ok=aluminos_nvk_sync_ordered_receipt(second,0,d,poll_submission,false,&forwarded)==VK_SUCCESS && forwarded==receipt;
   ok &= ((struct native_context *)consumer)->last_serial==receipt;
   ok &= context_sync(consumer,NULL)==VK_SUCCESS;
   ok &= vk_sync_wait(NULL,second,0,VK_SYNC_WAIT_COMPLETE,0)==VK_SUCCESS;
done:
   if (b) vk_sync_finish(NULL,second);
   if (a) vk_sync_finish(NULL,first);
   free(second);free(first);return ok;
}

/* Alternate engine-local receipts through one Vulkan completion sequence. */
static bool qualify_video_routing(struct nvkmd_dev *dev)
{
   if (!dev->pdev->dev_info.has_video) return true;
   struct native_device *d = device(dev);
   bool was_asynchronous = d->asynchronous;
   struct nvkmd_ctx *gr = NULL, *video = NULL, *mixed = NULL;
   struct nvkmd_mem *mem = NULL;
   uint32_t cls = 0;
   bool ok = false;
   if (d->callbacks.video_class(d->owner, &cls) != VK_SUCCESS ||
       create_context(dev, NULL, NVKMD_ENGINE_3D, &gr) != VK_SUCCESS ||
       create_context(dev, NULL, NVKMD_ENGINE_VDEC, &video) != VK_SUCCESS ||
       aluminos_nvk_enable_async(dev) != VK_SUCCESS) goto finish;
   if (create_context(dev, NULL, NVKMD_ENGINE_VDEC | NVKMD_ENGINE_3D, &mixed) != VK_ERROR_FEATURE_NOT_PRESENT || mixed) goto finish;
   if (nvkmd_dev_alloc_mapped_mem(dev, NULL, 4096, 4096, NVKMD_MEM_GART, NVKMD_MEM_MAP_RDWR, &mem) != VK_SUCCESS) goto finish;
   ok = true;
   for (unsigned i = 0; i < 4 && ok; i++) {
      bool decode = (i & 1) != 0;
      volatile uint32_t *words = mem->map;
      uint64_t fence = mem->va->addr + 256;
      words[64] = 0;
      words[0] = decode ? 0x20018000 : 0x80000040;
      if (decode) {
         words[1] = cls; words[2] = 0x20058017;
         words[3] = fence; words[4] = fence >> 32;
         words[5] = i + 1; words[6] = 0; words[7] = 0x100001;
      }
      struct nvkmd_ctx_exec exec = {.addr=mem->va->addr,.size_B=decode ? 32 : 4};
      uint64_t previous = d->last_serial;
      struct nvkmd_ctx *ctx = decode ? video : gr;
      ok = context_exec(ctx, NULL, 1, &exec) == VK_SUCCESS;
      ok &= d->last_serial == previous + 1 && d->pending_length && d->pending[(d->pending_head+d->pending_length-1)%NATIVE_PENDING_CAPACITY].video == decode;
      if (ok) ok = qualify_ordered_signal(ctx,decode ? gr : video);
      if (ok) ok = context_sync(ctx, NULL) == VK_SUCCESS;
      if (ok && decode) ok = words[64] == i + 1;
   }
finish:
   if (mixed) nvkmd_ctx_destroy(mixed);
   if (video) nvkmd_ctx_destroy(video);
   if (gr) nvkmd_ctx_destroy(gr);
   if (mem) nvkmd_mem_unref(mem);
   d->asynchronous = was_asynchronous;
   if (ok) fprintf(stderr, "AluminOS: MESA video-routing=gr,nvdec,gr,nvdec receipts=monotonic writes=verified\n");
   return ok;
}

/* Deterministic owner: no real GPU work. Validate the production submission,
 * retention, prefix retirement, capacity and failure paths together. */
struct queued_fixture {
   struct native_device device;
   struct nvkmd_mem commands;
   struct nvkmd_va address;
   uint64_t accepted, ready, engine_ready;
   bool separate_ready, fail_ready, progress_locked;
   unsigned rejected, polls, frees;
   bool reject_once, fail_poll, free_unlocked;
   uint64_t epoch;
   unsigned waits;
   bool notify_during_poll, wait_unlocked, raced_wait;
};
static VkResult queued_begin(void *owner,const struct aluminos_nvk_exec *execs,uint32_t count,uint64_t *receipt)
{
   struct queued_fixture *f=owner;
   *receipt=0;
   if (!count || !execs) return VK_ERROR_UNKNOWN;
   if (f->reject_once) {
      f->reject_once=false;f->rejected++;f->ready=f->accepted;
      return VK_NOT_READY;
   }
   *receipt=++f->accepted;return VK_SUCCESS;
}
static VkResult queued_poll(void *owner,uint64_t receipt)
{
   struct queued_fixture *f=owner;
   f->polls++;
   if (!receipt || receipt>f->accepted) return VK_ERROR_UNKNOWN;
   if (f->fail_poll) return VK_ERROR_DEVICE_LOST;
   if (f->notify_during_poll) {
      f->notify_during_poll=false;f->ready=f->accepted;f->epoch++;
      return VK_NOT_READY;
   }
   return receipt<=f->ready ? VK_SUCCESS : VK_NOT_READY;
}
static VkResult queued_ready(void *owner,uint64_t receipt)
{
   struct queued_fixture *f=owner;
   if (!receipt || receipt>f->accepted) return VK_ERROR_UNKNOWN;
   if (f->fail_ready) return VK_ERROR_DEVICE_LOST;
   return receipt<=(f->separate_ready ? f->engine_ready : f->ready) ? VK_SUCCESS : VK_NOT_READY;
}
static VkResult queued_progress(void *owner,uint64_t *issued,uint64_t *ready,uint64_t *retired)
{
   struct queued_fixture *f=owner;
   f->polls++;
   if (mtx_trylock(&f->device.queue_mutex)==thrd_success) {
      mtx_unlock(&f->device.queue_mutex);return VK_ERROR_UNKNOWN;
   }
   f->progress_locked=true;
   if (f->fail_poll || f->fail_ready) return VK_ERROR_DEVICE_LOST;
   *issued=f->accepted;
   *ready=f->separate_ready ? f->engine_ready : f->ready;
   *retired=f->ready;
   if (f->notify_during_poll) {
      f->notify_during_poll=false;f->ready=f->accepted;f->epoch++;
   }
   return VK_SUCCESS;
}
static void queued_notify(void *owner){((struct queued_fixture *)owner)->epoch++;}
static uint64_t queued_epoch(void *owner) {return ((struct queued_fixture *)owner)->epoch;}
static void queued_wait(void *owner,uint64_t epoch,uint64_t deadline)
{
   struct queued_fixture *f=owner;
   f->waits++;
   f->raced_wait |= epoch!=f->epoch;
   if (mtx_trylock(&f->device.queue_mutex)==thrd_success) {
      f->wait_unlocked=true;mtx_unlock(&f->device.queue_mutex);
   }
   if (deadline<(uint64_t)os_time_get_nano())f->wait_unlocked=false;
   f->ready=f->accepted;f->epoch++;
}
static void queued_free(struct nvkmd_mem *mem)
{
   struct queued_fixture *f=device(mem->dev)->owner;
   f->frees++;
   if (mtx_trylock(&f->device.queue_mutex)==thrd_success) {
      f->free_unlocked=true;mtx_unlock(&f->device.queue_mutex);
   }
   simple_mtx_destroy(&mem->map_mutex);
}
struct queued_observer {struct native_device *device; VkResult result;};
static int queued_observe(void *argument)
{
   struct queued_observer *observer=argument;
   observer->result=poll_submission(observer->device,1);
   return 0;
}
/* A video transition and GR observer contend on the production queue lock.
 * Either ordering must retire GR once and select video only after the drain. */
static bool qualify_progress_transition(void)
{
   struct queued_fixture f={0};
   struct native_device *d=&f.device;
   if (mtx_init(&d->queue_mutex,mtx_plain)!=thrd_success) return false;
   d->owner=&f;d->callbacks.execute_progress=queued_progress;
   d->callbacks.video_poll=queued_poll;
   d->last_serial=1;d->pending_length=1;
   d->pending[0]=(struct native_pending){.serial=1,.cookie=1};
   f.accepted=f.ready=1;
   struct queued_observer observer={.device=d};
   thrd_t thread;
   if (thrd_create(&thread,queued_observe,&observer)!=thrd_success) {
      mtx_destroy(&d->queue_mutex);return false;
   }
   VkResult transition=enter_execution(d,true);
   if (transition==VK_SUCCESS) {
      d->last_serial=2;
      d->pending[d->pending_head]=(struct native_pending){.serial=2,.cookie=2,.video=true};
      d->pending_length=1;
      f.accepted=f.ready=2;
      unlock_queue(d);
   }
   int joined=0;
   bool ok=thrd_join(thread,&joined)==thrd_success && !joined &&
      transition==VK_SUCCESS && observer.result==VK_SUCCESS && f.progress_locked && !d->lost;
   ok &= poll_submission(d,2)==VK_SUCCESS && !d->pending_length;
   unsigned polls=f.polls;
   ok &= poll_submission(d,1)==VK_SUCCESS && poll_submission(d,2)==VK_SUCCESS;
   ok &= f.polls==polls; /* Retired receipts never dispatch back to the owner. */
   mtx_destroy(&d->queue_mutex);
   return ok;
}
/* Pending work rejects corrupt or regressing authoritative watermarks. */
static bool qualify_progress_bounds(void)
{
   bool ok=true;
   for (unsigned fault=0;fault<5;fault++) {
      struct queued_fixture f={0};
      struct native_device *d=&f.device;
      if (mtx_init(&d->queue_mutex,mtx_plain)!=thrd_success) return false;
      d->owner=&f;d->callbacks.execute_progress=queued_progress;
      d->last_serial=d->ready_serial=1;
      d->pending_length=1;
      d->pending[0]=(struct native_pending){.serial=1,.cookie=8};
      d->gr_issued=10;d->gr_ready=8;d->gr_retired=6;
      f.accepted=10;f.engine_ready=8;f.ready=6;f.separate_ready=true;
      if (fault==0) f.ready=9; /* retired > ready */
      if (fault==1) f.engine_ready=11; /* ready > issued */
      if (fault==2) f.accepted=9; /* issued regressed */
      if (fault==3) f.engine_ready=7; /* ready regressed */
      if (fault==4) f.ready=5; /* retired regressed */
      ok &= poll_submission(d,1)==VK_ERROR_DEVICE_LOST && d->lost;
      ok &= d->gr_issued==10 && d->gr_ready==8 && d->gr_retired==6;
      mtx_destroy(&d->queue_mutex);
   }
   return ok;
}
static bool qualify_queued_callbacks(bool fail_ready)
{
   struct queued_fixture f={0};
   struct native_device *d=&f.device;
   if (mtx_init(&d->queue_mutex,mtx_plain)!=thrd_success) return false;
   if (mtx_init(&d->address_mutex,mtx_plain)!=thrd_success) {mtx_destroy(&d->queue_mutex);return false;}
   list_inithead(&d->base.mems);list_inithead(&d->views);
   simple_mtx_init(&d->base.mems_mutex,mtx_plain);
   d->owner=&f;d->asynchronous=true;
   d->callbacks.execute_begin=queued_begin;d->callbacks.execute_poll=queued_poll;
   d->callbacks.execute_ready=queued_ready;d->callbacks.execute_progress=queued_progress;
   d->callbacks.video_begin=queued_begin;d->callbacks.video_poll=queued_poll;
   static const struct nvkmd_mem_ops ops={.free=queued_free};
   nvkmd_mem_init(&d->base,&f.commands,&ops,NVKMD_MEM_GART,4096,4096);
   list_addtail(&f.commands.link,&d->base.mems);
   f.address=(struct nvkmd_va){.dev=&d->base,.addr=0x10000,.size_B=4096};
   f.commands.va=&f.address;
   struct native_context gr={.base.dev=&d->base},video={.base.dev=&d->base,.video=true};
   struct nvkmd_ctx_exec exec={.addr=0x10000,.size_B=4};
   bool ok=qualify_progress_bounds() && qualify_progress_transition();
   for (unsigned i=0;i<NATIVE_PENDING_CAPACITY;i++)
      ok &= context_exec(&gr.base,NULL,1,&exec)==VK_SUCCESS;
   uint64_t serial=0,refs=0;
   ok &= aluminos_nvk_pending_submission(&d->base,&serial,&refs)==VK_SUCCESS && serial==NATIVE_PENDING_CAPACITY && refs==NATIVE_PENDING_CAPACITY;
   ok &= f.accepted==NATIVE_PENDING_CAPACITY && !f.polls && f.commands.refcnt==NATIVE_PENDING_CAPACITY+1;
   unsigned polls_before=f.polls;
   ok &= poll_submission(d,2)==VK_NOT_READY && f.commands.refcnt==NATIVE_PENDING_CAPACITY+1 && f.polls==polls_before+1;
   ok &= poll_submission(d,0)==VK_ERROR_UNKNOWN;
   ok &= poll_submission(d,NATIVE_PENDING_CAPACITY+1)==VK_ERROR_UNKNOWN;
   f.ready=1;
   ok &= context_exec(&gr.base,NULL,1,&exec)==VK_SUCCESS && d->pending_length==NATIVE_PENDING_CAPACITY && f.accepted==NATIVE_PENDING_CAPACITY+1;
   ok &= poll_submission(d,1)==VK_SUCCESS;
   f.ready=4;
   polls_before=f.polls;
   ok &= poll_submission(d,4)==VK_SUCCESS && d->completed_serial==4 && d->pending_length==NATIVE_PENDING_CAPACITY-3 && f.commands.refcnt==NATIVE_PENDING_CAPACITY-2 && f.polls==polls_before+1;
   ok &= poll_submission(d,5)==VK_NOT_READY;
   /* Rejected begin publishes nothing; retry cannot duplicate a receipt. */
   f.reject_once=true;
   ok &= context_exec(&gr.base,NULL,1,&exec)==VK_SUCCESS && f.rejected==1 && f.accepted==NATIVE_PENDING_CAPACITY+2 && d->pending_length==1;
   f.ready=f.accepted;
   ok &= context_exec(&video.base,NULL,1,&exec)==VK_SUCCESS && d->pending_length==1 && d->pending[d->pending_head].video;
   f.ready=f.accepted;
   ok &= context_exec(&gr.base,NULL,1,&exec)==VK_SUCCESS && d->pending_length==1 && !d->pending[d->pending_head].video;
   f.ready=f.accepted;
   ok &= context_sync(&gr.base,NULL)==VK_SUCCESS && !d->pending_length && f.commands.refcnt==1;
   /* A Vulkan fence may signal when the engine finishes while FIFO GET is
    * still pending. The retained slot and references survive repeated polls. */
   f.separate_ready=true;
   ok &= context_exec(&gr.base,NULL,1,&exec)==VK_SUCCESS;
   ok &= context_exec(&gr.base,NULL,1,&exec)==VK_SUCCESS;
   uint64_t full_before=d->completed_serial;
   f.engine_ready=d->last_serial-1;
   ok &= poll_submission(d,d->last_serial)==VK_NOT_READY && d->ready_serial==f.engine_ready;
   ok &= d->completed_serial==full_before && d->pending_length==2 && f.commands.refcnt==3;
   struct vk_sync *early=calloc(1,aluminos_nvk_sync_type.size);
   bool early_initialized=early && vk_sync_init(NULL,early,&aluminos_nvk_sync_type,0,0)==VK_SUCCESS;
   ok &= early_initialized;
   f.engine_ready=d->last_serial;
   if (early_initialized) {
      ok &= aluminos_nvk_sync_defer(early,0,d,poll_submission,d->last_serial)==VK_SUCCESS;
      ok &= vk_sync_wait(NULL,early,0,VK_SYNC_WAIT_COMPLETE,0)==VK_SUCCESS;
      vk_sync_finish(NULL,early);
   }
   free(early);
   ok &= poll_submission(d,d->last_serial)==VK_SUCCESS;
   ok &= d->ready_serial==d->last_serial && d->completed_serial==full_before && d->pending_length==2 && f.commands.refcnt==3;
   f.ready=f.accepted;
   ok &= poll_submission(d,d->last_serial)==VK_SUCCESS && !d->pending_length && f.commands.refcnt==1;
   ok &= poll_submission(d,d->last_serial)==VK_SUCCESS && f.commands.refcnt==1;
   f.separate_ready=false;
   /* Another kernel client owns these cookies. Mesa serials remain contiguous. */
   f.accepted+=7;f.ready=f.accepted;
   ok &= poll_submission(d,d->last_serial)==VK_SUCCESS && !d->lost;
   ok &= context_exec(&gr.base,NULL,1,&exec)==VK_SUCCESS;
   ok &= d->pending[d->pending_head].cookie>d->last_serial;
   f.ready=f.accepted;
   ok &= poll_submission(d,d->last_serial)==VK_SUCCESS && !d->pending_length;
   /* Capacity and explicit drains park without locks. An IRQ between the
    * snapshot and NOT_READY observation must reach wait with the old epoch. */
   static const struct aluminos_nvk_completion_event event_ops={.snapshot=queued_epoch,.wait=queued_wait,.notify=queued_notify};
   d->event=(struct aluminos_nvk_event_handle){.owner=&f,.ops=&event_ops};
   for (unsigned i=0;i<NATIVE_PENDING_CAPACITY;i++) ok &= context_exec(&gr.base,NULL,1,&exec)==VK_SUCCESS;
   ok &= context_exec(&gr.base,NULL,1,&exec)==VK_SUCCESS && f.waits==1 && f.wait_unlocked;
   f.notify_during_poll=true;
   ok &= context_sync(&gr.base,NULL)==VK_SUCCESS && f.waits==2 && f.raced_wait && f.wait_unlocked;
   /* A different observer can retire a receipt before the IRQ service runs.
    * Capacity waiters must see this software transition without another IRQ. */
   ok &= context_exec(&gr.base,NULL,1,&exec)==VK_SUCCESS;
   f.ready=f.accepted;
   uint64_t before_retire=f.epoch;
   ok &= poll_submission(d,d->last_serial)==VK_SUCCESS && f.epoch>before_retire && !d->pending_length;
   d->event=(struct aluminos_nvk_event_handle){0};
   /* Loss releases every batch once, without reporting uncompleted success. */
   for (unsigned i=0;i<3;i++) ok &= context_exec(&gr.base,NULL,1,&exec)==VK_SUCCESS;
   nvkmd_mem_unref(&f.commands); /* Only in-flight batches now own it. */
   f.fail_ready=fail_ready;f.fail_poll=!fail_ready;
   uint64_t ready_before_loss=d->ready_serial;
   ok &= poll_submission(d,d->last_serial)==VK_ERROR_DEVICE_LOST && d->ready_serial==ready_before_loss;
   f.fail_ready=false;f.fail_poll=false;
   ok &= poll_submission(d,d->last_serial)==VK_ERROR_DEVICE_LOST && !d->pending_length && f.commands.refcnt==0;
   ok &= context_exec(&gr.base,NULL,1,&exec)==VK_ERROR_DEVICE_LOST;
   ok &= f.frees==1 && f.free_unlocked && list_is_empty(&d->base.mems);
   simple_mtx_destroy(&d->base.mems_mutex);
   mtx_destroy(&d->address_mutex);mtx_destroy(&d->queue_mutex);
   if (ok) fprintf(stderr,"AluminOS: MESA queued-callbacks capacity=8 prefix=verified backpressure=retry engine-switch=drained refs=retired loss=terminal\n");
   return ok;
}

/* Exercise eight immutable GR/compute/CE batches on the real owner. Each batch
 * consumes 32 client descriptors plus one completion descriptor. Four rounds
 * cross the 512-entry GPFIFO boundary twice without rewriting pending command storage. */
static bool qualify_queued_hardware(struct nvkmd_dev *dev,struct nvkmd_ctx *ctx,
                                    const struct aluminos_nvk_render_info *info)
{
   struct native_device *d=device(dev);
   struct nvkmd_mem *slots[8]={0};
   uint64_t baseline_total=0,baseline_free=0,total=0,available=0;
   bool was_async=d->asynchronous,ok=false;
   uint64_t stray=0;
   if (d->callbacks.memory_budget(d->owner,&baseline_total,&baseline_free)!=VK_SUCCESS ||
       aluminos_nvk_enable_async(dev)!=VK_SUCCESS) goto finish;
   for (unsigned i=0;i<8;i++)
      if (nvkmd_dev_alloc_mapped_mem(dev,NULL,4096,65536,NVKMD_MEM_GART,NVKMD_MEM_MAP_RDWR,&slots[i])!=VK_SUCCESS) goto finish;
   ok=true;
   for (unsigned round=0;round<4 && ok;round++) {
      /* Prewrite all slots before enqueue. No CPU writes until all retire. */
      for (unsigned i=0;i<8;i++) {
         volatile uint32_t *w=slots[i]->map;
         uint64_t va=slots[i]->va->addr;
         uint32_t tag=round*8+i;
         w[0]=0x80000040;
         w[4]=0x200406c0;w[5]=(va+128)>>32;w[6]=(uint32_t)(va+128);
         w[7]=0x12340000+tag;w[8]=(1u<<28)|(15u<<12)|(1u<<4);
         w[9]=0x20012000;w[10]=info->identity.classes[4];
         w[11]=0x20052056;w[12]=0x56780000+tag;w[13]=0;
         w[14]=(uint32_t)(va+132);w[15]=(va+132)>>32;w[16]=1u<<3;
         w[17]=0x20088100;w[18]=(va+512)>>32;w[19]=(uint32_t)(va+512);
         w[20]=(va+768)>>32;w[21]=(uint32_t)(va+768);
         w[22]=64;w[23]=64;w[24]=64;w[25]=1;
         w[26]=0x200180c0;w[27]=0x386;
         w[32]=0;w[33]=0;
         for (unsigned j=0;j<16;j++) {w[128+j]=0x9abc0000+tag*16+j;w[192+j]=0;}
      }
      uint64_t first=d->last_serial+1;
      for (unsigned i=0;i<8 && ok;i++) {
         struct nvkmd_ctx_exec execs[32];
         for (unsigned j=0;j<32;j++) execs[j]=(struct nvkmd_ctx_exec){.addr=slots[i]->va->addr,.size_B=4};
         execs[0].addr+=16;execs[0].size_B=96;
         ok=nvkmd_ctx_exec(ctx,NULL,32,execs)==VK_SUCCESS;
      }
      uint64_t serial=0,refs=0;
      ok &= aluminos_nvk_pending_submission(dev,&serial,&refs)==VK_SUCCESS && serial==first+7 && refs==256 && d->pending_length==8;
      for (unsigned i=0;i<8;i++) ok &= slots[i]->refcnt==33;
      if (!ok) break;
      /* Owner-level backpressure must not allocate a receipt or enqueue work. */
      struct aluminos_nvk_exec ninth={.address=slots[0]->va->addr,.bytes=4};
      uint64_t rejected=0;
      VkResult admission=d->callbacks.execute_begin(d->owner,&ninth,1,&rejected);
      if (admission==VK_SUCCESS) stray=rejected;
      ok &= admission==VK_NOT_READY && rejected==0;
      uint64_t deadline=os_time_get_nano()+UINT64_C(2000000000);
      VkResult result;
      do {
         result=poll_submission(d,serial);
         if (result==VK_NOT_READY) thrd_yield();
      } while (result==VK_NOT_READY && (uint64_t)os_time_get_nano()<deadline);
      ok &= result==VK_SUCCESS && context_sync(ctx,NULL)==VK_SUCCESS && !d->pending_length;
      ok &= poll_submission(d,first)==VK_SUCCESS && poll_submission(d,serial)==VK_SUCCESS;
      for (unsigned i=0;i<8;i++) {
         volatile uint32_t *w=slots[i]->map;
         uint32_t tag=round*8+i;
         ok &= slots[i]->refcnt==1 && w[32]==0x12340000+tag && w[33]==0x56780000+tag;
         for (unsigned j=0;j<16;j++) ok &= w[192+j]==0x9abc0000+tag*16+j;
      }
   }
finish:
   if (context_sync(ctx,NULL)!=VK_SUCCESS) ok=false;
   /* Keep backing alive even if a broken owner accepted the ninth batch. */
   if (stray) {
      uint64_t deadline=os_time_get_nano()+UINT64_C(2000000000);
      VkResult result;
      do {result=d->callbacks.execute_poll(d->owner,stray);if (result==VK_NOT_READY) thrd_yield();}
      while (result==VK_NOT_READY && (uint64_t)os_time_get_nano()<deadline);
      if (result!=VK_SUCCESS) d->lost=true;
   }
   for (unsigned i=0;i<8;i++) if (slots[i]) {nvkmd_mem_unmap(slots[i],0);nvkmd_mem_unref(slots[i]);}
   d->asynchronous=was_async;
   ok &= !d->lost && list_is_empty(&dev->mems) &&
      d->callbacks.memory_budget(d->owner,&total,&available)==VK_SUCCESS && total==baseline_total && available==baseline_free;
   if (ok) fprintf(stderr,"AluminOS: MESA queued-hardware batches=32 inflight=8 pushes=32 descriptors=1056 wrap=verified gr=verified compute=verified ce=verified backpressure=verified refs=baseline\n");
   return ok;
}

bool aluminos_nvk_memory_qualification(void *owner, const struct aluminos_nvk_memory_ops *ops, const struct aluminos_nvk_render_info *info)
{
   if (!qualify_queued_callbacks(false) || !qualify_queued_callbacks(true)) {fprintf(stderr,"AluminOS: MESA qualification failed: queued-callbacks\n");return false;}
   if (!qualify_tiled_callback()) {fprintf(stderr, "AluminOS: MESA qualification failed: tiled-allocation contract\n"); return false;}
   if (!qualify_cpu_vram_callback()) {fprintf(stderr, "AluminOS: MESA qualification failed: cpu-vram allocation contract\n"); return false;}
   if (!qualify_map_failure()) {fprintf(stderr, "AluminOS: MESA qualification failed: mapping-failure cleanup\n"); return false;}
   if (!qualify_physical(owner, ops, info)) {fprintf(stderr, "AluminOS: MESA qualification failed: physical-device ownership\n"); return false;}
   if (!qualify_context_loss(owner, ops, info)) {fprintf(stderr, "AluminOS: MESA qualification failed: context-loss propagation\n"); return false;}
   struct nvkmd_dev *dev = aluminos_nvk_memory_device(owner, ops, info);
   if (!dev) return false;
   if (dev->pdev->dev_info.vram_size_B != info->native_heap || dev->pdev->dev_info.bar_size_B != 0) {
      dev->ops->destroy(dev); return false;
   }
   if (dev->pdev->dev_info.sm != info->sm || dev->pdev->dev_info.tpc_count != info->tpc_count ||
       dev->pdev->dev_info.mp_per_tpc != info->mp_per_tpc || dev->pdev->dev_info.max_warps_per_mp != info->max_warps_per_mp ||
       dev->pdev->dev_info.gpc_count != info->gpc_count || memcmp(dev->pdev->dev_info.device_name, info->name, 64)) {
      dev->ops->destroy(dev); return false;
   }
   uint8_t uuid[16];
   nv_device_uuid(&dev->pdev->dev_info, uuid, sizeof(uuid), true);
   const struct aluminos_nvk_identity *id = &info->identity;
   if (dev->pdev->dev_info.type != NV_DEVICE_TYPE_DIS || uuid[0] != (id->chipset & 255) || uuid[1] != (id->chipset >> 8) ||
       uuid[2] != 0xde || uuid[3] != 0x10 || uuid[4] != (id->device_id & 255) || uuid[5] != (id->device_id >> 8) ||
       uuid[6] != (id->domain & 255) || uuid[7] != (id->domain >> 8) || uuid[8] != id->bus || uuid[9] != id->device || uuid[10] != id->function ||
       dev->pdev->dev_info.cls_eng3d != id->classes[2] || dev->pdev->dev_info.cls_compute != id->classes[4]) {
      dev->ops->destroy(dev); return false;
   }
   if (!aluminos_nvk_sync_qualification() || !qualify_metadata_concurrency(dev) || !qualify_video_routing(dev)) { dev->ops->destroy(dev); return false; }
   struct nvkmd_ctx *ctx = NULL;
   if (nvkmd_dev_create_ctx(dev, NULL, NVKMD_ENGINE_3D | NVKMD_ENGINE_COMPUTE | NVKMD_ENGINE_COPY, &ctx) != VK_SUCCESS) {
      dev->ops->destroy(dev); return false;
   }
   bool ok = qualify_queued_hardware(dev,ctx,info);
   struct nvkmd_mem *unmappable = NULL;
   if (nvkmd_dev_alloc_mem(dev, NULL, 4096, 4096, NVKMD_MEM_GART, &unmappable) != VK_SUCCESS) {
      nvkmd_ctx_destroy(ctx); dev->ops->destroy(dev); return false;
   }
   void *failed = NULL;
   ok &= nvkmd_mem_map(unmappable, NULL, NVKMD_MEM_MAP_RD, NULL, &failed) == VK_ERROR_MEMORY_MAP_FAILED;
   ok &= unmappable->map_cnt == 0 && unmappable->map == NULL;
   nvkmd_mem_unref(unmappable);
   struct nvkmd_mem *unsupported = NULL;
   const enum nvkmd_mem_flags unsupported_flags[] = { NVKMD_MEM_SHARED, NVKMD_MEM_VRAM | NVKMD_MEM_CAN_MAP,
      NVKMD_MEM_VRAM | NVKMD_MEM_GART, NVKMD_MEM_VRAM | NVKMD_MEM_COHERENT };
   for (unsigned i = 0; i < sizeof(unsupported_flags)/sizeof(unsupported_flags[0]); i++) {
      ok &= nvkmd_dev_alloc_mem(dev, NULL, 4096, 4096, unsupported_flags[i], &unsupported) == VK_ERROR_FEATURE_NOT_PRESENT;
      ok &= unsupported == NULL;
   }
   struct vk_sync *done = calloc(1, aluminos_nvk_sync_type.size);
   if (!done || vk_sync_init(NULL, done, &aluminos_nvk_sync_type, 0, 0) != VK_SUCCESS) {
      free(done); nvkmd_ctx_destroy(ctx); dev->ops->destroy(dev); return false;
   }
   for (unsigned i = 0; i < 12 && ok; i++) {
      ok &= vk_sync_reset(NULL, done) == VK_SUCCESS;
      struct nvkmd_mem *m = NULL;
      uint64_t requested = 4093 + i * 4096;
      if (nvkmd_dev_alloc_mapped_mem(dev, NULL, requested, 65536, NVKMD_MEM_GART,
                                    NVKMD_MEM_MAP_RDWR, &m) != VK_SUCCESS) { ok = false; break; }
      void *again = NULL, *client = NULL;
      ok = m->size_B == (requested + 4095) / 4096 * 4096 && m->va->addr % 65536 == 0;
      ok &= nvkmd_mem_map(m, NULL, NVKMD_MEM_MAP_RD, NULL, &again) == VK_SUCCESS;
      ok &= again == m->map && m->map_cnt == 2;
      ok &= nvkmd_mem_map(m, NULL, NVKMD_MEM_MAP_CLIENT | NVKMD_MEM_MAP_RDWR, NULL, &client) == VK_SUCCESS;
      ok &= client == m->map;
      volatile uint32_t *words = m->map;
      for (uint64_t j = 0; j < m->size_B / 4; j++) ok &= words[j] == 0;
      words[0] = 0x80000040; /* C797 NO_OPERATION, actual GPU fetch. */
      struct nvkmd_ctx_exec execs[510];
      for (unsigned j = 0; j < 510; j++)
         execs[j] = (struct nvkmd_ctx_exec) { .addr = m->va->addr, .size_B = 4 };
      words[1] = 0x20010040; words[2] = 0; /* non-immediate NOP header/data */
      /* An early GPU store makes partial acceptance of an invalid batch
       * observable, and requires a fresh GPU write for each valid batch. */
      words[4] = 0x200406c0; /* C797 REPORT_SEMAPHORE, four words */
      words[5] = (m->va->addr + 128) >> 32;
      words[6] = (uint32_t)(m->va->addr + 128);
      words[7] = 0x12340000 + i;
      words[8] = (1u << 28) | (15u << 12) | (1u << 4);
      words[9] = 0x20012000; /* bind compute on NVK subchannel 1 */
      words[10] = info->identity.classes[4];
      words[11] = 0x20052056; /* C7C0 SEMAPHORE_A..D + EXECUTE */
      words[12] = 0x56780000 + i; words[13] = 0;
      words[14] = (uint32_t)(m->va->addr + 132); words[15] = (m->va->addr + 132) >> 32;
      words[16] = 1u << 3; /* one-word release with system flush */
      /* Copy uses NVK subchannel 4, bound by the native channel before any
       * client submission. Its RM engine ID need not be zero. */
      for (unsigned j = 0; j < 16; j++) words[128 + j] = 0x9abc0000 + i * 16 + j;
      words[17] = 0x20088100; /* OFFSET_IN..LINE_COUNT */
      words[18] = (m->va->addr + 512) >> 32; words[19] = (uint32_t)(m->va->addr + 512);
      words[20] = (m->va->addr + 768) >> 32; words[21] = (uint32_t)(m->va->addr + 768);
      words[22] = 64; words[23] = 64; words[24] = 64; words[25] = 1;
      words[26] = 0x200180c0; words[27] = 0x386; /* pitched, non-pipelined SYS flush */
      execs[0].addr += 16; execs[0].size_B = 96;
      execs[508].addr += 4; execs[508].incomplete = true;
      execs[509].addr += 8; execs[509].no_prefetch = true;
      execs[200].addr = 0; /* Reject before any partial execution or leaked ref. */
      ok &= nvkmd_ctx_exec(ctx, NULL, 510, execs) == VK_ERROR_UNKNOWN;
      ok &= m->refcnt == 1 && words[32] == 0 && words[33] == 0;
      execs[200].addr = m->va->addr;
      execs[509].incomplete = true;
      ok &= nvkmd_ctx_exec(ctx, NULL, 510, execs) == VK_ERROR_UNKNOWN;
      execs[509].incomplete = false;
      ok &= words[32] == 0 && words[33] == 0 && m->refcnt == 1;
      ok &= vk_sync_wait(NULL, done, 0, VK_SYNC_WAIT_COMPLETE, 0) == VK_TIMEOUT;
      ok &= nvkmd_ctx_wait(ctx, NULL, 1, NULL) == VK_ERROR_UNKNOWN;
      ok &= nvkmd_ctx_signal(ctx, NULL, 1, NULL) == VK_ERROR_UNKNOWN;
      ok &= nvkmd_ctx_wait(ctx, NULL, 0, NULL) == VK_SUCCESS;
      ok &= nvkmd_ctx_exec(ctx, NULL, (i == 0 || i == 11) ? 510 : 1, execs) == VK_SUCCESS;
      ok &= nvkmd_ctx_flush(ctx, NULL) == VK_SUCCESS;
      ok &= nvkmd_ctx_sync(ctx, NULL) == VK_SUCCESS;
      struct vk_sync_signal completion = { .sync = done, .stage_mask = ~(VkPipelineStageFlags2)0 };
      ok &= nvkmd_ctx_signal(ctx, NULL, 1, &completion) == VK_SUCCESS;
      ok &= vk_sync_wait(NULL, done, 0, VK_SYNC_WAIT_COMPLETE, 0) == VK_SUCCESS;
      struct vk_sync_wait dependency = { .sync = done, .stage_mask = ~(VkPipelineStageFlags2)0 };
      ok &= nvkmd_ctx_wait(ctx, NULL, 1, &dependency) == VK_SUCCESS;
      ok &= m->refcnt == 1;
      ok &= words[0] == 0x80000040 && words[32] == 0x12340000 + i && words[33] == 0x56780000 + i;
      for (unsigned j = 0; j < 16; j++)
         ok &= words[128 + j] == 0x9abc0000 + i * 16 + j && words[192 + j] == words[128 + j];
      for (uint64_t j = 28; j < m->size_B / 4; j++)
         if (j != 32 && j != 33 && !(j >= 128 && j < 144) && !(j >= 192 && j < 208)) ok &= words[j] == 0;
      nvkmd_mem_unmap(m, NVKMD_MEM_MAP_CLIENT);
      nvkmd_mem_unmap(m, 0); nvkmd_mem_unmap(m, 0);
      nvkmd_mem_ref(m); nvkmd_mem_unref(m);
      ok &= m->refcnt == 1;
      nvkmd_mem_unref(m);
   }
   ok &= qualify_addresses(dev, ctx);
   ok &= qualify_vram(dev, ctx);
   for (unsigned i = 0; i < 2 && ok; i++) {
      struct nvkmd_mem *scanout = NULL;
      if (aluminos_nvk_acquire_scanout(dev, &scanout) != VK_SUCCESS) { ok = false; break; }
      uint64_t va = scanout->va->addr, offset = UINT64_MAX;
      struct nvkmd_mem *found = nvkmd_dev_lookup_mem_by_va(dev, va + 128, &offset);
      ok &= found == scanout && offset == 128 && scanout->refcnt == 2;
      if (found) nvkmd_mem_unref(found);
      void *map = NULL;
      ok &= nvkmd_mem_map(scanout, NULL, NVKMD_MEM_MAP_RD, NULL, &map) == VK_ERROR_MEMORY_MAP_FAILED;
      ok &= scanout->map_cnt == 0 && scanout->refcnt == 1;
      nvkmd_mem_unref(scanout);
      found = nvkmd_dev_lookup_mem_by_va(dev, va, &offset);
      ok &= found == NULL && list_is_empty(&dev->mems);
      if (found) nvkmd_mem_unref(found);
   }
   ok &= !device(dev)->lost && list_is_empty(&dev->mems);
   vk_sync_finish(NULL, done); free(done);
   nvkmd_ctx_destroy(ctx);
   dev->ops->destroy(dev);
   return ok;
}
