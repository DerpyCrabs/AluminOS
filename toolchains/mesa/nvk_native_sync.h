/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_NVK_NATIVE_SYNC_H
#define ALUMINOS_NVK_NATIVE_SYNC_H
#include "vk_sync.h"
extern const struct vk_sync_type aluminos_nvk_sync_type;
/* Callback observes one stable submission receipt, returning SUCCESS,
 * NOT_READY or a terminal error. Its owner must outlive all dependent syncs;
 * it retains GPU resources independently until hardware retirement. Never
 * invoked under a sync mutex. Deferred payload follows binary sync move. */
typedef VkResult (*aluminos_nvk_completion_poll)(void *, uint64_t);
VkResult aluminos_nvk_sync_defer(struct vk_sync *, uint64_t, void *,
   aluminos_nvk_completion_poll, uint64_t);
bool aluminos_nvk_sync_qualification(void);
#endif
