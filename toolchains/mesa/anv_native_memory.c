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

struct allocation {
   struct allocation *next;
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
   struct allocation *allocations;
   uint32_t next_handle;
   uint64_t next_sequence, pending_render, previous_render, retired_render;
   uint64_t zero_address, zero_size;
   unsigned render_count;
   bool claimed;
   _Atomic enum anv_native_status device_status;
};
static struct allocation *
find(struct aluminos_anv_owner *owner, uint32_t handle)
{
   for (struct allocation *a = owner->allocations; a; a = a->next)
      if (a->handle == handle) return a;
   return NULL;
}
static enum anv_native_status
finish(struct aluminos_anv_owner *owner, enum anv_native_status status)
{
   if (status == ANV_NATIVE_LOST || (unsigned)status > ANV_NATIVE_LOST) {
      owner->device_status = ANV_NATIVE_LOST;
      status = ANV_NATIVE_LOST;
   }
   pthread_mutex_unlock(&owner->mutex);
   return status;
}
static enum anv_native_status
lock_owner(struct aluminos_anv_owner *owner)
{
   if (!owner) return ANV_NATIVE_INVALID;
   if (pthread_mutex_lock(&owner->mutex)) return ANV_NATIVE_LOST;
   if (owner->device_status == ANV_NATIVE_LOST) return finish(owner, ANV_NATIVE_LOST);
   return ANV_NATIVE_OK;
}

static enum anv_native_status
retire_through(struct aluminos_anv_owner *owner, uint64_t target)
{
   struct anv_native_completion completion = {0};
   enum anv_native_status status = owner->ops.retire_render(owner->context, target, &completion);
   if (status != ANV_NATIVE_OK) return ANV_NATIVE_LOST;
   if (owner->render_count == 2 && target == owner->previous_render &&
       completion.sequence == target && completion.irq_identity == 0) {
      owner->retired_render = target;
      owner->render_count = 1;
      return ANV_NATIVE_OK;
   }
   if (completion.sequence != owner->pending_render ||
       completion.irq_identity != UINT32_C(0x80000001))
      return ANV_NATIVE_LOST;
   owner->retired_render = completion.sequence;
   owner->pending_render = 0;
   owner->render_count = 0;
   return ANV_NATIVE_OK;
}

static enum anv_native_status poll_locked(struct aluminos_anv_owner *, uint64_t);

static enum anv_native_status
enter_for(struct aluminos_anv_owner *owner, bool enqueue)
{
   enum anv_native_status status = lock_owner(owner);
   if (status != ANV_NATIVE_OK) return status;
   if (enqueue && owner->render_count == 2 && owner->ops.poll_render) {
      status = poll_locked(owner, owner->previous_render);
      if (status == ANV_NATIVE_OK && owner->pending_render) owner->render_count = 1;
      if (status != ANV_NATIVE_OK && status != ANV_NATIVE_BUSY) return finish(owner, status);
   }
   if (owner->pending_render && (!enqueue || owner->render_count == 2)) {
      status = retire_through(owner, enqueue ? owner->previous_render : owner->pending_render);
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
   atomic_init(&owner->device_status, ANV_NATIVE_INVALID);
   owner->next_handle = 1;
   owner->next_sequence = 1;
   return owner;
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
   enum anv_native_status status = enter(owner);
   return status == ANV_NATIVE_OK ? finish(owner, ANV_NATIVE_LOST) : status;
}

enum anv_native_status
aluminos_anv_memory_allocate(struct aluminos_anv_owner *owner, uint64_t size, uint8_t pat,
                             uint32_t *handle, uint64_t *actual_size)
{
   if ((pat != 1 && pat != 3) || !handle || !actual_size || !size || size > SIZE_MAX - 4095)
      return ANV_NATIVE_INVALID;
   size = (size + 4095) & ~UINT64_C(4095);
   enum anv_native_status status = enter(owner);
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
   a->next = owner->allocations;
   owner->allocations = a;
   if (status != ANV_NATIVE_OK || !a->memory.token || !a->memory.cpu ||
       ((uintptr_t)a->memory.cpu & 4095) || a->memory.size != size ||
       (uintptr_t)a->memory.cpu > UINTPTR_MAX - size)
      return finish(owner, ANV_NATIVE_LOST);
   for (struct allocation *other = a->next; other; other = other->next) {
      uintptr_t start = (uintptr_t)a->memory.cpu, old = (uintptr_t)other->memory.cpu;
      if (a->memory.token == other->memory.token ||
          (start < old + other->memory.size && old < start + size))
         return finish(owner, ANV_NATIVE_LOST);
   }
   *handle = a->handle;
   *actual_size = size;
   return finish(owner, ANV_NATIVE_OK);
}
enum anv_native_status
aluminos_anv_memory_map(struct aluminos_anv_owner *owner, uint32_t handle,
                        uint64_t offset, uint64_t size, void **output)
{
   if (!output || !size) return ANV_NATIVE_INVALID;
   enum anv_native_status status = enter(owner);
   if (status != ANV_NATIVE_OK) return status;
   struct allocation *a = find(owner, handle);
   if (!a || offset > a->memory.size || size > a->memory.size - offset)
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
   enum anv_native_status status = enter(owner);
   if (status != ANV_NATIVE_OK) return status;
   struct allocation *a = find(owner, handle);
   if (!a || a->bound || a->memory.size > (UINT64_C(1) << 48) - raw)
      return finish(owner, ANV_NATIVE_INVALID);
   for (struct allocation *b = owner->allocations; b; b = b->next)
      if (b->bound && raw < b->address + b->memory.size && b->address < raw + a->memory.size)
         return finish(owner, ANV_NATIVE_INVALID);
   status = owner->ops.bind(owner->context, a->memory.token, raw, a->memory.size, a->pat);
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
   if (status == ANV_NATIVE_OK) { a->bound = false; a->address = 0; }
   return finish(owner, status);
}
enum anv_native_status
aluminos_anv_memory_release(struct aluminos_anv_owner *owner, uint32_t handle)
{
   enum anv_native_status status = enter(owner);
   if (status != ANV_NATIVE_OK) return status;
   struct allocation *a = find(owner, handle);
   if (!a) return finish(owner, ANV_NATIVE_INVALID);
   if (a->bound) return finish(owner, ANV_NATIVE_BUSY);
   status = owner->ops.release(owner->context, a->memory.token);
   if (status == ANV_NATIVE_OK) {
      struct allocation **link = &owner->allocations;
      while (*link != a) link = &(*link)->next;
      *link = a->next;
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
   struct allocation *a;
   for (a = owner->allocations; a; a = a->next)
      if (a->bound && raw >= a->address && raw - a->address < a->memory.size &&
          size <= a->memory.size - (raw - a->address)) break;
   if (!a) return finish(owner, ANV_NATIVE_INVALID);
   if (!owner->next_sequence) return finish(owner, ANV_NATIVE_LOST);
   uint64_t sequence = owner->next_sequence++;
   if (receipt && owner->ops.submit_render) {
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
   if (lock == EBUSY) return ANV_NATIVE_BUSY;
   if (lock) return ANV_NATIVE_LOST;
   if (owner->device_status == ANV_NATIVE_LOST) return finish(owner, ANV_NATIVE_LOST);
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
   if (status == ANV_NATIVE_BUSY) {
      if (completion.sequence) {
         // The first fence can signal while the group still owns both mappings.
         if (completion.sequence != receipt ||
             completion.irq_identity != 0) return ANV_NATIVE_LOST;
         owner->retired_render = receipt;
         return ANV_NATIVE_OK;
      }
      return status;
   }
   if (status != ANV_NATIVE_OK || completion.sequence != owner->pending_render ||
       completion.irq_identity != UINT32_C(0x80000001)) return ANV_NATIVE_LOST;
   owner->retired_render = completion.sequence;
   owner->pending_render = 0;
   owner->render_count = 0;
   return ANV_NATIVE_OK;
}

bool aluminos_anv_has_render_queue(const struct aluminos_anv_owner *owner)
{
   return owner && owner->ops.submit_render && owner->ops.poll_render;
}
