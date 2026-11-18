/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_NVK_NATIVE_SYNC_H
#define ALUMINOS_NVK_NATIVE_SYNC_H
#include "vk_sync.h"
extern const struct vk_sync_type aluminos_nvk_sync_type;
/* Callback observes one stable submission receipt, returning SUCCESS,
 * NOT_READY or a terminal error. Its owner must outlive all dependent syncs;
 * it retains GPU resources independently until hardware retirement. Never
 * invoked under a sync mutex. Binary deferred payload follows sync move; timeline payloads are bounded and ordered. */
typedef VkResult (*aluminos_nvk_completion_poll)(void *, uint64_t);
/* The callback table is immutable and lives at least as long as every lease.
 * The event is owned by the producer. retain/release pin it across unlocked waits.
 * snapshot returns an epoch; wait must park only while that epoch is current.
 * All callbacks run without the sync mutex. wait uses an absolute monotonic ns deadline. */
struct aluminos_nvk_completion_event {
   void (*retain)(void *);
   void (*release)(void *);
   uint64_t (*snapshot)(void *);
   void (*wait)(void *, uint64_t observed, uint64_t deadline);
   void (*notify)(void *);
};
struct aluminos_completion_event_handle {
   void *owner;
   const struct aluminos_nvk_completion_event *ops;
};
bool aluminos_completion_event_create(struct aluminos_completion_event_handle *);
VkResult aluminos_nvk_sync_defer_event(struct vk_sync *, uint64_t, void *,
   aluminos_nvk_completion_poll, uint64_t, void *,
   const struct aluminos_nvk_completion_event *);
VkResult aluminos_nvk_sync_defer(struct vk_sync *, uint64_t, void *,
   aluminos_nvk_completion_poll, uint64_t);
/* Return an already published receipt in this backend's globally ordered
 * submission domain. This does NOT signal the sync or prove CPU completion.
 * consume_binary detaches an admitted binary GPU wait payload; the backend
 * owns its receipt independently and Mesa can reset/reuse the semaphore.
 * The caller must propagate the receipt through signal-only submissions and
 * order subsequent execution after it. NOT_READY requires a real host wait. */
VkResult aluminos_nvk_sync_ordered_receipt(struct vk_sync *, uint64_t, void *,
   aluminos_nvk_completion_poll, bool consume_binary, uint64_t *);
bool aluminos_nvk_sync_qualification(void);
#endif
