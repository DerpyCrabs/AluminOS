#include <stdio.h>
/* SPDX-License-Identifier: MIT */
#include "anv_native_memory.h"
#include <pthread.h>
#include <errno.h>
#include <stdatomic.h>
#include <stdlib.h>

_Static_assert(sizeof(enum anv_native_status)==4,"native status ABI");
_Static_assert(sizeof(struct anv_native_allocation)==24 && offsetof(struct anv_native_allocation,cpu)==16,"native allocation ABI");
_Static_assert(sizeof(struct anv_native_completion)==16 && offsetof(struct anv_native_completion,irq_identity)==8,"native completion ABI");
_Static_assert(sizeof(struct anv_native_memory_ops)==80 && offsetof(struct anv_native_memory_ops,zero_range)==40,"native callbacks ABI");

#define ANV_NATIVE_HANDLE_BUCKETS 1024u
#define ANV_NATIVE_BATCH_CACHE 32u
#define ANV_NATIVE_MAX_IN_FLIGHT 16u

struct allocation {
   struct allocation *next;
   struct allocation *hash_next;
   struct anv_native_allocation memory;
   uint64_t address;
   uint32_t handle;
   uint8_t pat;
   bool bound;
};
struct aluminos_anv_owner {
   pthread_mutex_t mutex;
   void *context;
   struct anv_native_memory_ops ops;
   struct aluminos_completion_event_handle render_event;
   _Atomic bool poll_contended;
   struct allocation *allocations;
   struct allocation *by_handle[ANV_NATIVE_HANDLE_BUCKETS];
   struct allocation *batch_cache[ANV_NATIVE_BATCH_CACHE];
   unsigned batch_cache_next;
   uint32_t next_handle;
   uint64_t next_sequence, pending_render, previous_render, retired_render;
   uint64_t zero_address, zero_size;
   unsigned render_count;
   bool claimed;
   bool hw_lost;
   _Atomic bool pipeline;
   _Atomic enum anv_native_status device_status;
};
static struct allocation *
find(struct aluminos_anv_owner *owner, uint32_t handle)
{
   for (struct allocation *a = owner->by_handle[handle & (ANV_NATIVE_HANDLE_BUCKETS - 1)]; a; a = a->hash_next)
      if (a->handle == handle) return a;
   return NULL;
}
static void
insert_allocation(struct aluminos_anv_owner *owner, struct allocation *a)
{
   unsigned bucket = a->handle & (ANV_NATIVE_HANDLE_BUCKETS - 1);
   a->next = owner->allocations;
   owner->allocations = a;
   a->hash_next = owner->by_handle[bucket];
   owner->by_handle[bucket] = a;
}
static void
evict_batch_cache(struct aluminos_anv_owner *owner, struct allocation *a)
{
   for (unsigned i = 0; i < ANV_NATIVE_BATCH_CACHE; i++)
      if (owner->batch_cache[i] == a) owner->batch_cache[i] = NULL;
}
static void
unlock_owner(struct aluminos_anv_owner *owner)
{
   pthread_mutex_unlock(&owner->mutex);
   if (owner->render_event.owner && atomic_load(&owner->poll_contended) &&
       atomic_exchange(&owner->poll_contended, false))
      owner->render_event.ops->notify(owner->render_event.owner);
}
static enum anv_native_status
finish_mode(struct aluminos_anv_owner *owner, enum anv_native_status status, bool mark_hw)
{
   if (status == ANV_NATIVE_LOST || (unsigned)status > ANV_NATIVE_LOST) {
      if (mark_hw) owner->hw_lost = true;
      if (atomic_exchange(&owner->device_status, ANV_NATIVE_LOST) != ANV_NATIVE_LOST &&
          owner->render_event.owner)
         owner->render_event.ops->notify(owner->render_event.owner);
      status = ANV_NATIVE_LOST;
   }
   unlock_owner(owner);
   return status;
}
static enum anv_native_status
finish(struct aluminos_anv_owner *owner, enum anv_native_status status)
{
   return finish_mode(owner, status, true);
}
static enum anv_native_status
lock_owner(struct aluminos_anv_owner *owner)
{
   if (!owner) return ANV_NATIVE_INVALID;
   if (pthread_mutex_lock(&owner->mutex)) return ANV_NATIVE_LOST;
   if (owner->device_status == ANV_NATIVE_LOST) return finish_mode(owner, ANV_NATIVE_LOST, false);
   return ANV_NATIVE_OK;
}

static enum anv_native_status
completion_error(const struct aluminos_anv_owner *owner, const char *operation,
                 uint64_t target, enum anv_native_status status,
                 const struct anv_native_completion *completion)
{
   fprintf(stderr, "ANV %s failed: target=%llu provider=%u sequence=%llu irq=%x "
           "retired=%llu previous=%llu pending=%llu in_flight=%u\n",
           operation, (unsigned long long)target, (unsigned)status,
           (unsigned long long)completion->sequence, completion->irq_identity,
           (unsigned long long)owner->retired_render, (unsigned long long)owner->previous_render,
           (unsigned long long)owner->pending_render, (unsigned)owner->render_count);
   return ANV_NATIVE_LOST;
}

/* A receipt belongs to its submission, not to the current hardware batch.
 * Switching GPU address spaces can retire the older submission with its
 * own terminal interrupt before this client enqueues the next one. */
static enum anv_native_status
observe_completion(struct aluminos_anv_owner *owner, const char *operation,
                   uint64_t target, enum anv_native_status status,
                   const struct anv_native_completion *result)
{
   if (status == ANV_NATIVE_BUSY && !result->sequence)
      return ANV_NATIVE_BUSY;
   bool terminal = status == ANV_NATIVE_OK && result->irq_identity == UINT32_C(0x80000001);
   bool prefix = (status == ANV_NATIVE_BUSY || status == ANV_NATIVE_OK) && !result->irq_identity;
   if (!(terminal || prefix) || !result->sequence || result->sequence > owner->pending_render ||
       result->sequence < owner->retired_render)
      return completion_error(owner, operation, target, status, result);
   if (result->sequence > owner->retired_render)
      owner->retired_render = result->sequence;
   if (owner->pending_render && owner->retired_render >= owner->pending_render) {
      if (terminal) {
         owner->pending_render = 0;
         owner->render_count = 0;
      }
   } else if (owner->pending_render) {
      owner->render_count = (unsigned)(owner->pending_render - owner->retired_render);
   }
   if (owner->retired_render >= target)
      return ANV_NATIVE_OK;
   if (status == ANV_NATIVE_BUSY)
      return ANV_NATIVE_BUSY;
   return completion_error(owner, operation, target, status, result);
}

static enum anv_native_status
retire_through(struct aluminos_anv_owner *owner, uint64_t target)
{
   struct anv_native_completion completion = {0};
   enum anv_native_status status = owner->ops.retire_render(owner->context, target, &completion);
   if (status != ANV_NATIVE_OK) return completion_error(owner,"retire",target,status,&completion);
   return observe_completion(owner, "retire", target, status, &completion);
}

static enum anv_native_status poll_locked(struct aluminos_anv_owner *, uint64_t);

static enum anv_native_status
enter_for(struct aluminos_anv_owner *owner, bool enqueue)
{
   enum anv_native_status status = lock_owner(owner);
   if (status != ANV_NATIVE_OK) return status;
   if (enqueue && owner->pending_render > owner->retired_render &&
       owner->pending_render - owner->retired_render >= ANV_NATIVE_MAX_IN_FLIGHT &&
       owner->ops.poll_render) {
      uint64_t oldest_needed = owner->pending_render - (ANV_NATIVE_MAX_IN_FLIGHT - 1);
      status = poll_locked(owner, oldest_needed);
      if (status != ANV_NATIVE_OK && status != ANV_NATIVE_BUSY) return finish(owner, status);
   }
   if (owner->pending_render &&
       (!enqueue || (owner->pending_render > owner->retired_render &&
                     owner->pending_render - owner->retired_render >= ANV_NATIVE_MAX_IN_FLIGHT))) {
      uint64_t target = enqueue ? (owner->pending_render - (ANV_NATIVE_MAX_IN_FLIGHT - 1)) : owner->pending_render;
      status = retire_through(owner, target);
      if (status != ANV_NATIVE_OK) return finish(owner, status);
   }
   return ANV_NATIVE_OK;
}
static enum anv_native_status
enter(struct aluminos_anv_owner *owner)
{
   return enter_for(owner, false);
}
struct aluminos_anv_owner *
aluminos_anv_owner_create(void *context, const struct anv_native_memory_ops *ops)
{
   if (!context || !ops || !ops->allocate || !ops->release || !ops->bind || !ops->unbind ||
       (!!ops->submit_render != !!ops->retire_render))
      return NULL;
   struct aluminos_anv_owner *owner = calloc(1, sizeof(*owner));
   if (!owner) return NULL;
   if (pthread_mutex_init(&owner->mutex, NULL)) { free(owner); return NULL; }
   owner->context = context;
   owner->ops = *ops;
   atomic_init(&owner->poll_contended, false);
   atomic_init(&owner->pipeline, ops->submit_render && ops->poll_render);
   atomic_init(&owner->device_status, ANV_NATIVE_INVALID);
   owner->next_handle = 1;
   owner->next_sequence = 1;
   return owner;
}
struct aluminos_anv_owner *
aluminos_anv_owner_create_with_event(void *context, const struct anv_native_memory_ops *ops,
                                     struct aluminos_completion_event_handle event)
{
   struct aluminos_anv_owner *owner = aluminos_anv_owner_create(context, ops);
   if (owner) owner->render_event = event;
   else event.ops->release(event.owner);
   return owner;
}

struct aluminos_completion_event_handle
aluminos_anv_render_event(const struct aluminos_anv_owner *owner)
{
   return owner->render_event;
}

enum anv_native_status
aluminos_anv_owner_destroy(struct aluminos_anv_owner *owner)
{
   /* Caller has joined every client, including mapped CPU users. */
   enum anv_native_status status = enter(owner);
   if (status != ANV_NATIVE_OK) return status;
   if (owner->allocations || owner->claimed || owner->zero_size) return finish(owner, ANV_NATIVE_BUSY);
   pthread_mutex_unlock(&owner->mutex);
   if (pthread_mutex_destroy(&owner->mutex)) return ANV_NATIVE_BUSY;
   if (owner->render_event.owner) owner->render_event.ops->release(owner->render_event.owner);
   free(owner);
   return ANV_NATIVE_OK;
}
enum anv_native_status
aluminos_anv_owner_claim(struct aluminos_anv_owner *owner)
{
   enum anv_native_status status = enter(owner);
   if (status != ANV_NATIVE_OK) return status;
   if (owner->claimed || owner->allocations || owner->zero_size) return finish(owner, ANV_NATIVE_BUSY);
   owner->claimed = true;
   return finish(owner, ANV_NATIVE_OK);
}
enum anv_native_status
aluminos_anv_owner_unclaim(struct aluminos_anv_owner *owner)
{
   enum anv_native_status status = enter(owner);
   if (status != ANV_NATIVE_OK) return status;
   if (!owner->claimed) return finish(owner, ANV_NATIVE_INVALID);
   if (owner->allocations || owner->zero_size || owner->device_status == ANV_NATIVE_OK) return finish(owner, ANV_NATIVE_BUSY);
   owner->claimed = false;
   return finish(owner, ANV_NATIVE_OK);
}
enum anv_native_status
aluminos_anv_owner_device_claim(struct aluminos_anv_owner *owner)
{
   enum anv_native_status status = enter(owner);
   if (status != ANV_NATIVE_OK) return status;
   if (!owner->claimed) return finish(owner, ANV_NATIVE_INVALID);
   if (owner->device_status == ANV_NATIVE_OK || owner->allocations || owner->zero_size)
      return finish(owner, ANV_NATIVE_BUSY);
   owner->device_status = ANV_NATIVE_OK;
   return finish(owner, ANV_NATIVE_OK);
}
enum anv_native_status
aluminos_anv_owner_device_unclaim(struct aluminos_anv_owner *owner)
{
   enum anv_native_status status = enter(owner);
   if (status != ANV_NATIVE_OK) return status;
   if (owner->device_status != ANV_NATIVE_OK) return finish(owner, ANV_NATIVE_INVALID);
   if (owner->allocations || owner->zero_size) return finish(owner, ANV_NATIVE_BUSY);
   owner->device_status = ANV_NATIVE_INVALID;
   return finish(owner, ANV_NATIVE_OK);
}
enum anv_native_status
aluminos_anv_owner_device_status(struct aluminos_anv_owner *owner)
{
   /* Observing device loss must not wait for an unrelated executing batch.
    * The VkDevice holds the owner reference for the duration of this query. */
   return owner ? atomic_load_explicit(&owner->device_status,memory_order_acquire) : ANV_NATIVE_INVALID;
}
enum anv_native_status
aluminos_anv_owner_mark_lost(struct aluminos_anv_owner *owner)
{
   /* Quarantine pending allocations. The failed engine may never retire. */
   enum anv_native_status status = lock_owner(owner);
   return status == ANV_NATIVE_OK ? finish_mode(owner, ANV_NATIVE_LOST, false) : status;
}

enum anv_native_status
aluminos_anv_owner_reclaim(struct aluminos_anv_owner *owner)
{
   if (!owner) return ANV_NATIVE_INVALID;
   if (pthread_mutex_lock(&owner->mutex)) return ANV_NATIVE_LOST;
   if (owner->hw_lost) return finish_mode(owner, ANV_NATIVE_LOST, true);
   if (owner->pending_render) {
      enum anv_native_status status = retire_through(owner, owner->pending_render);
      if (status != ANV_NATIVE_OK) return finish_mode(owner, ANV_NATIVE_LOST, true);
   }
   unsigned reclaimed = 0;
   while (owner->allocations) {
      struct allocation *a = owner->allocations;
      if (a->bound) {
         enum anv_native_status status =
            owner->ops.unbind(owner->context, a->memory.token, a->address, a->memory.size);
         if (status != ANV_NATIVE_OK) return finish_mode(owner, ANV_NATIVE_LOST, true);
         a->bound = false;
         a->address = 0;
      }
      enum anv_native_status status = owner->ops.release(owner->context, a->memory.token);
      if (status != ANV_NATIVE_OK) return finish_mode(owner, ANV_NATIVE_LOST, true);
      evict_batch_cache(owner, a);
      owner->allocations = a->next;
      struct allocation **hlink = &owner->by_handle[a->handle & (ANV_NATIVE_HANDLE_BUCKETS - 1)];
      while (*hlink && *hlink != a) hlink = &(*hlink)->hash_next;
      if (*hlink == a) *hlink = a->hash_next;
      free(a);
      reclaimed++;
   }
   if (owner->zero_size && owner->ops.zero_range) {
      enum anv_native_status status =
         owner->ops.zero_range(owner->context, owner->zero_address, owner->zero_size, false);
      if (status != ANV_NATIVE_OK) return finish_mode(owner, ANV_NATIVE_LOST, true);
      owner->zero_address = 0;
      owner->zero_size = 0;
   }
   owner->claimed = false;
   atomic_store_explicit(&owner->device_status, ANV_NATIVE_INVALID, memory_order_release);
   if (reclaimed) {
      fprintf(stderr, "AluminOS: anv-owner-reclaimed leaked_allocations=%u\n", reclaimed);
   }
   unlock_owner(owner);
   return ANV_NATIVE_OK;
}

enum anv_native_status
aluminos_anv_memory_allocate(struct aluminos_anv_owner *owner, uint64_t size, uint8_t pat,
                             uint32_t *handle, uint64_t *actual_size)
{
   if ((pat != 0 && pat != 1 && pat != 3) || !handle || !actual_size || !size || size > SIZE_MAX - 4095)
      return ANV_NATIVE_INVALID;
   size = (size + 4095) & ~UINT64_C(4095);
   /* Fresh backing has no GPU virtual address until bind publishes it. */
   enum anv_native_status status = lock_owner(owner);
   if (status != ANV_NATIVE_OK) return status;
   if (!owner->claimed) return finish(owner, ANV_NATIVE_INVALID);
   if (!owner->next_handle) return finish(owner, ANV_NATIVE_NOMEM);
   struct allocation *a = calloc(1, sizeof(*a));
   if (!a) return finish(owner, ANV_NATIVE_NOMEM);
   status = owner->ops.allocate(owner->context, size, pat, &a->memory);
   if (status != ANV_NATIVE_OK && status != ANV_NATIVE_LOST &&
       (unsigned)status <= ANV_NATIVE_LOST &&
       !a->memory.token && !a->memory.cpu && !a->memory.size) {
      free(a);
      return finish(owner, status);
   }
   /* Even a malformed successful reply may own DMA backing. Quarantine it,
    * never guess a safe release and never publish its handle to ANV. */
   a->pat = pat;
   a->handle = owner->next_handle++;
   insert_allocation(owner, a);
   if (status != ANV_NATIVE_OK || !a->memory.token || !a->memory.cpu ||
       ((uintptr_t)a->memory.cpu & 4095) || a->memory.size != size ||
       (uintptr_t)a->memory.cpu > UINTPTR_MAX - size)
      return finish(owner, ANV_NATIVE_LOST);
   for (struct allocation *other = a->next; other; other = other->next) {
      uintptr_t start = (uintptr_t)a->memory.cpu, old = (uintptr_t)other->memory.cpu;
      if (a->memory.token == other->memory.token ||
          (other->memory.cpu && start < old + other->memory.size && old < start + size))
         return finish(owner, ANV_NATIVE_LOST);
   }
   *handle = a->handle;
   *actual_size = size;
   return finish(owner, ANV_NATIVE_OK);
}
enum anv_native_status
aluminos_anv_memory_import_read(struct aluminos_anv_owner *dst, struct aluminos_anv_owner *src,
                               uint32_t source_handle, aluminos_anv_import_read_fn retain, uint32_t *handle)
{
   if (!src || !dst || src == dst || !retain || !handle) return ANV_NATIVE_INVALID;
   struct aluminos_anv_owner *first = (uintptr_t)src < (uintptr_t)dst ? src : dst;
   struct aluminos_anv_owner *second = first == src ? dst : src;
   enum anv_native_status status = enter(first);
   if (status != ANV_NATIVE_OK) return status;
   status = enter(second);
   if (status != ANV_NATIVE_OK) {
      unlock_owner(first);
      return status;
   }

   struct allocation *source = find(src, source_handle);
   if (!src->claimed || !dst->claimed || !source || !source->memory.cpu) {
      status = ANV_NATIVE_INVALID;
   } else {
      struct allocation *alias = dst->next_handle ? calloc(1, sizeof(*alias)) : NULL;
      if (!alias) {
         status = ANV_NATIVE_NOMEM;
      } else {
         status = retain(dst->context, src->context, source->memory.token, &alias->memory.token);
         if (status == ANV_NATIVE_OK) {
            alias->memory.size = source->memory.size;
            alias->pat = source->pat;
            alias->handle = dst->next_handle++;
            insert_allocation(dst, alias);
            *handle = alias->handle;
         } else {
            free(alias);
         }
      }
   }
   unlock_owner(src);
   return finish(dst, status);
}
enum anv_native_status
aluminos_anv_memory_map(struct aluminos_anv_owner *owner, uint32_t handle,
                        uint64_t offset, uint64_t size, void **output)
{
   if (!output || !size) return ANV_NATIVE_INVALID;
   /* The allocation already has a CPU mapping. Synchronization of host
    * accesses to its contents belongs to the Vulkan caller. */
   enum anv_native_status status = lock_owner(owner);
   if (status != ANV_NATIVE_OK) return status;
   struct allocation *a = find(owner, handle);
   if (!a || !a->memory.cpu || a->pat == 0 || offset > a->memory.size || size > a->memory.size - offset)
      return finish(owner, ANV_NATIVE_INVALID);
   *output = (char *)a->memory.cpu + offset;
   return finish(owner, ANV_NATIVE_OK);
}
enum anv_native_status
aluminos_anv_memory_bind(struct aluminos_anv_owner *owner, uint32_t handle, uint64_t address)
{
   uint64_t raw = address & ((UINT64_C(1) << 48) - 1);
   uint64_t canonical = raw | ((raw & (UINT64_C(1) << 47)) ? UINT64_C(0xffff000000000000) : 0);
   if (!raw || (raw & 4095) || (address != raw && address != canonical))
      return ANV_NATIVE_INVALID;
   /* Populating a brand-new, non-overlapping VA range does not disturb in-flight
    * GPU batches. Only drain on provider request (BUSY: zero-range overlay or
    * full tree rebuild). */
   enum anv_native_status status = lock_owner(owner);
   if (status != ANV_NATIVE_OK) return status;
   struct allocation *a = find(owner, handle);
   if (!a || a->bound || a->memory.size > (UINT64_C(1) << 48) - raw)
      return finish(owner, ANV_NATIVE_INVALID);
   for (struct allocation *b = owner->allocations; b; b = b->next)
      if (b->bound && raw < b->address + b->memory.size && b->address < raw + a->memory.size)
         return finish(owner, ANV_NATIVE_INVALID);
   status = owner->ops.bind(owner->context, a->memory.token, raw, a->memory.size, a->pat);
   if (status == ANV_NATIVE_BUSY && owner->pending_render) {
      status = retire_through(owner, owner->pending_render);
      if (status != ANV_NATIVE_OK) return finish(owner, status);
      status = owner->ops.bind(owner->context, a->memory.token, raw, a->memory.size, a->pat);
   }
   if (status == ANV_NATIVE_OK) { a->bound = true; a->address = raw; }
   return finish(owner, status);
}
enum anv_native_status
aluminos_anv_memory_unbind(struct aluminos_anv_owner *owner, uint32_t handle)
{
   enum anv_native_status status = enter(owner);
   if (status != ANV_NATIVE_OK) return status;
   struct allocation *a = find(owner, handle);
   if (!a || !a->bound) return finish(owner, ANV_NATIVE_INVALID);
   status = owner->ops.unbind(owner->context, a->memory.token, a->address, a->memory.size);
   if (status == ANV_NATIVE_OK) { evict_batch_cache(owner, a); a->bound = false; a->address = 0; }
   return finish(owner, status);
}
enum anv_native_status
aluminos_anv_memory_release(struct aluminos_anv_owner *owner, uint32_t handle)
{
   /* Unbind already fenced this backing; other live BOs have independent leases. */
   enum anv_native_status status = lock_owner(owner);
   if (status != ANV_NATIVE_OK) return status;
   struct allocation *a = find(owner, handle);
   if (!a) return finish(owner, ANV_NATIVE_INVALID);
   if (a->bound) return finish(owner, ANV_NATIVE_BUSY);
   status = owner->ops.release(owner->context, a->memory.token);
   if (status == ANV_NATIVE_OK) {
      evict_batch_cache(owner, a);
      struct allocation **link = &owner->allocations;
      while (*link != a) link = &(*link)->next;
      *link = a->next;
      struct allocation **hlink = &owner->by_handle[a->handle & (ANV_NATIVE_HANDLE_BUCKETS - 1)];
      while (*hlink != a) hlink = &(*hlink)->hash_next;
      *hlink = a->hash_next;
      free(a);
   }
   return finish(owner, status);
}

enum anv_native_status
aluminos_anv_memory_zero_range(struct aluminos_anv_owner *owner, uint64_t address,
                                uint64_t size, bool install)
{
   uint64_t raw = address & ((UINT64_C(1) << 48) - 1);
   uint64_t canonical = raw | ((raw & (UINT64_C(1) << 47)) ? UINT64_C(0xffff000000000000) : 0);
   if (!raw || (raw & 4095) || !size || (size & 4095) ||
       size > (UINT64_C(1) << 48) - raw || (address != raw && address != canonical))
      return ANV_NATIVE_INVALID;
   enum anv_native_status status = enter(owner);
   if (status != ANV_NATIVE_OK) return status;
   if (!owner->claimed || !owner->ops.zero_range)
      return finish(owner, ANV_NATIVE_INVALID);
   if (install && owner->zero_size) return finish(owner, ANV_NATIVE_BUSY);
   if (!install && (raw != owner->zero_address || size != owner->zero_size))
      return finish(owner, ANV_NATIVE_INVALID);
   /* Never install over an existing BO, nor remove fallback under a live BO.
    * The provider must preserve every unrelated mapping during replacement. */
   for (struct allocation *a = owner->allocations; a; a = a->next)
      if (a->bound && raw < a->address + a->memory.size && a->address < raw + size)
         return finish(owner, ANV_NATIVE_BUSY);
   status = owner->ops.zero_range(owner->context, raw, size, install);
   if (status == ANV_NATIVE_OK) {
      owner->zero_address = install ? raw : 0;
      owner->zero_size = install ? size : 0;
   }
   return finish(owner, status);
}

static enum anv_native_status
execute_batch(struct aluminos_anv_owner *owner, uint64_t address, uint64_t size, bool video, uint64_t *receipt)
{
   uint64_t raw = address & ((UINT64_C(1) << 48) - 1);
   uint64_t canonical = raw | ((raw & (UINT64_C(1) << 47)) ? UINT64_C(0xffff000000000000) : 0);
   if (!raw || (raw & 7) || !size || (size & 3) ||
       (address != raw && address != canonical))
      return ANV_NATIVE_INVALID;
   enum anv_native_status status = enter_for(owner, receipt != NULL);
   if (status != ANV_NATIVE_OK) return status;
   __typeof__(owner->ops.execute) submit = video ? owner->ops.execute_video : owner->ops.execute;
   if (!owner->claimed || !submit)
      return finish(owner, ANV_NATIVE_INVALID);
   struct allocation *a = NULL;
   for (unsigned i = 0; i < ANV_NATIVE_BATCH_CACHE; i++) {
      struct allocation *c = owner->batch_cache[i];
      if (c && c->bound && raw >= c->address && raw - c->address < c->memory.size &&
          size <= c->memory.size - (raw - c->address)) { a = c; break; }
   }
   if (!a) {
      for (a = owner->allocations; a; a = a->next)
         if (a->bound && raw >= a->address && raw - a->address < a->memory.size &&
             size <= a->memory.size - (raw - a->address)) {
            owner->batch_cache[owner->batch_cache_next] = a;
            owner->batch_cache_next = (owner->batch_cache_next + 1) & (ANV_NATIVE_BATCH_CACHE - 1);
            break;
         }
   }
   if (!a) {fprintf(stderr,"ANV batch outside bound memory address=%llx bytes=%llu\n",(unsigned long long)raw,(unsigned long long)size); return finish(owner, ANV_NATIVE_INVALID);}
   if (!owner->next_sequence) return finish(owner, ANV_NATIVE_LOST);
   uint64_t sequence = owner->next_sequence++;
   if (receipt && owner->pipeline && owner->ops.submit_render) {
      status = owner->ops.submit_render(owner->context, raw, size, sequence);
      if (status == ANV_NATIVE_OK) {
         owner->previous_render = owner->pending_render;
         *receipt = owner->pending_render = sequence;
         owner->render_count++;
      }
      return finish(owner, status);
   }
   struct anv_native_completion completion = {0};
   status = submit(owner->context, raw, size, sequence, &completion);
   if (status == ANV_NATIVE_OK) {
      if (completion.sequence != sequence || completion.irq_identity != (video ? 0 : UINT32_C(0x80000001)))
         status = ANV_NATIVE_LOST;
   } else if (completion.sequence || completion.irq_identity) {
      status = ANV_NATIVE_LOST;
   }
   if (status != ANV_NATIVE_OK)
      fprintf(stderr,"ANV execute error=%u sequence=%llu completion=%llu irq=%x address=%llx\n",
              (unsigned)status,(unsigned long long)sequence,(unsigned long long)completion.sequence,
              completion.irq_identity,(unsigned long long)raw);
   if (status == ANV_NATIVE_OK && receipt)
      *receipt = owner->retired_render = sequence;
   return finish(owner, status);
}

enum anv_native_status
aluminos_anv_execute(struct aluminos_anv_owner *owner, uint64_t address, uint64_t size)
{
   return execute_batch(owner, address, size, false, NULL);
}

enum anv_native_status
aluminos_anv_execute_video(struct aluminos_anv_owner *owner, uint64_t address, uint64_t size)
{
   return execute_batch(owner, address, size, true, NULL);
}

enum anv_native_status
aluminos_anv_submit_render(struct aluminos_anv_owner *owner, uint64_t address, uint64_t size, uint64_t *receipt)
{
   if (!receipt) return ANV_NATIVE_INVALID;
   *receipt = 0;
   return execute_batch(owner, address, size, false, receipt);
}

enum anv_native_status
aluminos_anv_retire_render(struct aluminos_anv_owner *owner, uint64_t receipt)
{
   enum anv_native_status status = lock_owner(owner);
   if (status != ANV_NATIVE_OK) return status;
   if (!receipt) return finish(owner, ANV_NATIVE_INVALID);
   if (receipt <= owner->retired_render) return finish(owner, ANV_NATIVE_OK);
   if (receipt > owner->pending_render) return finish(owner, ANV_NATIVE_INVALID);
   return finish(owner, retire_through(owner, receipt));
}

enum anv_native_status
aluminos_anv_poll_render(struct aluminos_anv_owner *owner, uint64_t receipt)
{
   if (!owner || !receipt) return ANV_NATIVE_INVALID;
   int lock = pthread_mutex_trylock(&owner->mutex);
   if (lock == EBUSY && owner->render_event.owner) {
      /* A busy lock can hide an already completed receipt. Request a wake
       * on unlock, then retry in case the holder has already released it. */
      atomic_store(&owner->poll_contended, true);
      lock = pthread_mutex_trylock(&owner->mutex);
   }
   if (lock == EBUSY) return ANV_NATIVE_BUSY;
   if (lock) return ANV_NATIVE_LOST;
   if (owner->device_status == ANV_NATIVE_LOST) return finish_mode(owner, ANV_NATIVE_LOST, false);
   return finish(owner, poll_locked(owner, receipt));
}

static enum anv_native_status
poll_locked(struct aluminos_anv_owner *owner, uint64_t receipt)
{
   if (receipt <= owner->retired_render) return ANV_NATIVE_OK;
   if (!owner->pending_render || receipt > owner->pending_render) return ANV_NATIVE_INVALID;
   if (!owner->ops.poll_render) return ANV_NATIVE_BUSY;
   struct anv_native_completion completion = {0};
   enum anv_native_status status = owner->ops.poll_render(owner->context, receipt, &completion);
   return observe_completion(owner, "poll", receipt, status, &completion);
}

bool aluminos_anv_has_render_queue(const struct aluminos_anv_owner *owner)
{
   return owner && owner->pipeline;
}

enum anv_native_status aluminos_anv_set_render_pipeline(struct aluminos_anv_owner *owner, bool enabled)
{
   enum anv_native_status status = enter(owner);
   if (status != ANV_NATIVE_OK) return status;
   if (enabled && (!owner->ops.submit_render || !owner->ops.poll_render))
      return finish(owner, ANV_NATIVE_INVALID);
   owner->pipeline = enabled;
   return finish(owner, ANV_NATIVE_OK);
}
