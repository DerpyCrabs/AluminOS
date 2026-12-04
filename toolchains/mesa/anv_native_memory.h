/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_ANV_NATIVE_MEMORY_H
#define ALUMINOS_ANV_NATIVE_MEMORY_H
#include "native_completion_event.h"
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
struct aluminos_anv_owner;
enum anv_native_status {
   ANV_NATIVE_OK, ANV_NATIVE_INVALID, ANV_NATIVE_NOMEM,
   ANV_NATIVE_BUSY, ANV_NATIVE_LOST,
};
struct anv_native_allocation { uint64_t token, size; void *cpu; };
struct anv_native_completion { uint64_t sequence; uint32_t irq_identity; };
/* Callbacks are serialized by the adapter. The provider must run/marshal
 * physical operations on the device home; it must not reenter this owner.
 * allocate returns zeroed, page-aligned WB RAM of exactly the requested size,
 * retained until release. Failed allocate returns an empty output.
 * bind/unbind are synchronous: success includes page-table publication and TLB
 * invalidation. They must reject outstanding GPU references with BUSY before
 * mutation. Any ambiguous partial operation returns LOST and retains backing.
 * release succeeds only after all DMA access has retired. */
struct anv_native_memory_ops {
   enum anv_native_status (*allocate)(void *, uint64_t, uint8_t, struct anv_native_allocation *);
   enum anv_native_status (*release)(void *, uint64_t);
   enum anv_native_status (*bind)(void *, uint64_t, uint64_t, uint64_t, uint8_t);
   enum anv_native_status (*unbind)(void *, uint64_t, uint64_t, uint64_t);
   /* Synchronous, bounded RCS submission. OK requires cache retirement and a
    * fresh hardware fence plus acknowledged RCS IRQ. Other results must be
    * pre-publication failures with an empty completion, or LOST. Timeout and
    * ambiguous publication are LOST. All allocations remain locked meanwhile.
    * CPU users must have joined writes before submission. */
   enum anv_native_status (*execute)(void *, uint64_t, uint64_t, uint64_t,
                                     struct anv_native_completion *);
   /* Install/remove one read-only zero-backed VA reservation. Explicit BO
    * bindings may overlay it; unbind must restore the zero PTE, not a hole.
    * Success includes quiescence, table publication and heavy invalidation.
    * Other statuses are pre-publication failures or LOST with backing held. */
   enum anv_native_status (*zero_range)(void *, uint64_t, uint64_t, bool);
   enum anv_native_status (*execute_video)(void *, uint64_t, uint64_t, uint64_t, struct anv_native_completion *);
   enum anv_native_status (*submit_render)(void *, uint64_t, uint64_t, uint64_t);
   enum anv_native_status (*retire_render)(void *, uint64_t target, struct anv_native_completion *);
   enum anv_native_status (*poll_render)(void *, uint64_t receipt, struct anv_native_completion *);
};
struct aluminos_anv_owner *aluminos_anv_owner_create(void *, const struct anv_native_memory_ops *);
/* Transfers the event lease, including on failure. The returned event is
 * immutable and borrowed for the lifetime of the owner. */
struct aluminos_anv_owner *aluminos_anv_owner_create_with_event(void *, const struct anv_native_memory_ops *,
                                                               struct aluminos_completion_event_handle);
struct aluminos_completion_event_handle aluminos_anv_render_event(const struct aluminos_anv_owner *);
/* Exactly one instance borrows the owner; unclaim requires no live buffers. */
enum anv_native_status aluminos_anv_owner_claim(struct aluminos_anv_owner *);
enum anv_native_status aluminos_anv_owner_unclaim(struct aluminos_anv_owner *);
/* One logical device borrows the already registered RCS/address space.
 * Release requires all BOs and the null reservation retired. No re-registration
 * or reset is implied. A lost device retains its claim and DMA backing. */
enum anv_native_status aluminos_anv_owner_device_claim(struct aluminos_anv_owner *);
enum anv_native_status aluminos_anv_owner_device_unclaim(struct aluminos_anv_owner *);
enum anv_native_status aluminos_anv_owner_device_status(struct aluminos_anv_owner *);
enum anv_native_status aluminos_anv_owner_mark_lost(struct aluminos_anv_owner *);
/* Process-exit reclaim for a shared desktop owner: only after all guest threads
 * and swapchains have been joined. Rejects genuinely hardware-lost owners. */
enum anv_native_status aluminos_anv_owner_reclaim(struct aluminos_anv_owner *);
/* BUSY/LOST preserve the owner and all records; no implicit draining/freeing. */
enum anv_native_status aluminos_anv_owner_destroy(struct aluminos_anv_owner *);
/* Allocation requires an active instance claim. */
enum anv_native_status aluminos_anv_memory_allocate(struct aluminos_anv_owner *, uint64_t, uint8_t, uint32_t *, uint64_t *);
enum anv_native_status aluminos_anv_memory_release(struct aluminos_anv_owner *, uint32_t);
/* Called on a shared device home while both allocation registries are locked.
 * Success transfers a newly retained, read-only token to the destination. */
typedef enum anv_native_status (*aluminos_anv_import_read_fn)(void *destination, void *source,
                                                              uint64_t token, uint64_t *alias);
enum anv_native_status aluminos_anv_memory_import_read(struct aluminos_anv_owner *destination,
   struct aluminos_anv_owner *source, uint32_t source_handle, aluminos_anv_import_read_fn, uint32_t *handle);
enum anv_native_status aluminos_anv_memory_bind(struct aluminos_anv_owner *, uint32_t, uint64_t);
enum anv_native_status aluminos_anv_memory_unbind(struct aluminos_anv_owner *, uint32_t);
enum anv_native_status aluminos_anv_memory_map(struct aluminos_anv_owner *, uint32_t, uint64_t, uint64_t, void **);
/* Exactly one reservation; removal requires exact range and no bound overlay.
 * Unclaim/destroy remain BUSY until it has been removed successfully. */
enum anv_native_status aluminos_anv_memory_zero_range(struct aluminos_anv_owner *, uint64_t, uint64_t, bool);
/* Executes a root batch contained in a bound allocation. Sequence numbers are
 * never reused, including after pre-publication failures. */
enum anv_native_status aluminos_anv_execute(struct aluminos_anv_owner *, uint64_t, uint64_t);
enum anv_native_status aluminos_anv_submit_render(struct aluminos_anv_owner *, uint64_t, uint64_t, uint64_t *);
enum anv_native_status aluminos_anv_set_render_pipeline(struct aluminos_anv_owner *, bool enabled);
bool aluminos_anv_has_render_queue(const struct aluminos_anv_owner *);
enum anv_native_status aluminos_anv_poll_render(struct aluminos_anv_owner *, uint64_t);
enum anv_native_status aluminos_anv_retire_render(struct aluminos_anv_owner *, uint64_t);
enum anv_native_status aluminos_anv_execute_video(struct aluminos_anv_owner *, uint64_t, uint64_t);
#endif
